//! Finds or launches a Chromium browser, attaches to its pages, and keeps a
//! rolling record of each page's console output and network traffic.

use std::collections::{HashMap, VecDeque};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use crate::cdp::{Cdp, Event};

const MAX_CONSOLE: usize = 1000;
const MAX_NETWORK: usize = 500;

#[derive(Clone)]
pub struct Config {
    /// DevTools HTTP endpoint, `host:port`.
    pub endpoint: String,
    pub launch: bool,
    /// Command that starts the browser. `None` means look for a common one on PATH.
    pub executable: Option<String>,
    /// A dedicated profile directory. `None` means the browser's own default
    /// profile, so launching starts the user's everyday browser.
    pub profile: Option<PathBuf>,
    pub headless: bool,
}

impl Config {
    pub fn from_env() -> Self {
        let endpoint = std::env::var("DEVTOOLS_MCP_URL")
            .unwrap_or_else(|_| "127.0.0.1:9222".to_string())
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string();
        Config {
            endpoint,
            launch: std::env::var("DEVTOOLS_MCP_LAUNCH").map_or(true, |v| v != "0"),
            executable: std::env::var("DEVTOOLS_MCP_BROWSER").ok(),
            profile: std::env::var("DEVTOOLS_MCP_PROFILE").ok().map(PathBuf::from),
            headless: std::env::var("DEVTOOLS_MCP_HEADLESS").is_ok_and(|v| v == "1"),
        }
    }

    fn port(&self) -> &str {
        self.endpoint.rsplit(':').next().unwrap_or("9222")
    }

    /// The configured browser command, or the first common one found on PATH
    /// (and, on Windows, in the usual install folders).
    fn browser_command(&self) -> Result<String> {
        if let Some(exe) = &self.executable {
            return Ok(exe.clone());
        }
        let dirs: Vec<PathBuf> =
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
        for name in KNOWN_BROWSERS {
            if dirs.iter().any(|dir| is_program(dir, name)) {
                return Ok(name.to_string());
            }
        }
        #[cfg(windows)]
        for (var, relative) in WINDOWS_INSTALLS {
            if let Some(base) = std::env::var_os(var) {
                let candidate = PathBuf::from(base).join(relative);
                if candidate.is_file() {
                    return Ok(candidate.to_string_lossy().into_owned());
                }
            }
        }
        bail!(
            "no Chromium-based browser found (looked on PATH for {}{}); set DEVTOOLS_MCP_BROWSER to its command",
            KNOWN_BROWSERS.join(", "),
            if cfg!(windows) { " and in the usual install folders" } else { "" }
        )
    }
}

/// Whether `dir` holds a program called `name`; Windows programs end in `.exe`.
fn is_program(dir: &Path, name: &str) -> bool {
    dir.join(name).is_file() || (cfg!(windows) && dir.join(format!("{name}.exe")).is_file())
}

/// Commands tried, in order, when DEVTOOLS_MCP_BROWSER is not set.
#[cfg(unix)]
const KNOWN_BROWSERS: &[&str] = &[
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "brave",
    "brave-browser",
    "microsoft-edge-stable",
    "helium-browser",
];

#[cfg(windows)]
const KNOWN_BROWSERS: &[&str] = &["chrome", "msedge", "brave", "chromium", "helium-browser"];

/// Windows install locations, as (environment variable, path under it).
#[cfg(windows)]
const WINDOWS_INSTALLS: &[(&str, &str)] = &[
    ("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
    ("ProgramFiles(x86)", r"Google\Chrome\Application\chrome.exe"),
    ("LOCALAPPDATA", r"Google\Chrome\Application\chrome.exe"),
    ("ProgramFiles", r"Microsoft\Edge\Application\msedge.exe"),
    ("ProgramFiles(x86)", r"Microsoft\Edge\Application\msedge.exe"),
    ("ProgramFiles", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
    ("LOCALAPPDATA", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
    ("LOCALAPPDATA", r"Chromium\Application\chrome.exe"),
];

#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub location: Option<String>,
}

pub struct NetEntry {
    pub id: String,
    pub url: String,
    pub method: String,
    pub resource_type: String,
    pub status: Option<i64>,
    pub mime: Option<String>,
    pub started: f64,
    pub finished: Option<f64>,
    pub bytes: Option<f64>,
    pub failure: Option<String>,
    pub request_headers: Value,
    pub response_headers: Value,
    pub post_data: Option<String>,
}

/// A JavaScript dialog (alert, confirm, prompt, beforeunload) that is blocking a page.
#[derive(Clone)]
pub struct Dialog {
    pub kind: String,
    pub message: String,
    pub default_prompt: String,
}

pub struct PageState {
    pub session: String,
    pub console: VecDeque<ConsoleEntry>,
    pub network: VecDeque<NetEntry>,
    /// Counts `load` events; navigation waits for it to move.
    pub loads: watch::Sender<u64>,
    /// The dialog currently open on the page, if any.
    pub dialog: Option<Dialog>,
}

#[derive(Default)]
pub struct Inner {
    pub pages: HashMap<String, PageState>,
    by_session: HashMap<String, String>,
    pub selected: Option<String>,
}

pub struct PageInfo {
    pub id: String,
    pub title: String,
    pub url: String,
}

/// A page the caller can send commands to.
pub struct Page {
    pub cdp: Arc<Cdp>,
    pub target: String,
    pub session: String,
}

impl Page {
    pub async fn send(&self, method: &str, params: Value) -> Result<Value> {
        self.cdp.send(method, params, Some(&self.session)).await
    }

    /// Resolve a CSS selector to a DOM node id.
    pub async fn query(&self, selector: &str) -> Result<i64> {
        let doc = self.send("DOM.getDocument", json!({ "depth": 0 })).await?;
        let root = doc["root"]["nodeId"].as_i64().context("no document node")?;
        let found = self
            .send(
                "DOM.querySelector",
                json!({ "nodeId": root, "selector": selector }),
            )
            .await?;
        match found["nodeId"].as_i64() {
            Some(id) if id != 0 => Ok(id),
            _ => bail!("no element matches {selector:?}"),
        }
    }
}

pub struct Browser {
    config: Config,
    cdp: tokio::sync::Mutex<Option<Arc<Cdp>>>,
    pub inner: Arc<Mutex<Inner>>,
}

impl Browser {
    pub fn new(config: Config) -> Self {
        Browser {
            config,
            cdp: tokio::sync::Mutex::new(None),
            inner: Arc::default(),
        }
    }

    /// The browser-level connection, opened (and the browser launched) on first use.
    pub async fn cdp(&self) -> Result<Arc<Cdp>> {
        let mut slot = self.cdp.lock().await;
        if let Some(cdp) = slot.as_ref().filter(|c| !c.is_closed()) {
            return Ok(cdp.clone());
        }
        *self.inner.lock().unwrap() = Inner::default();

        let ws_url = match self.discover().await {
            Some(url) => url,
            None if self.config.launch => {
                let exe = self.config.browser_command()?;
                self.launch(&exe)?;
                self.wait_for_endpoint(&exe).await?
            }
            None => bail!(
                "no browser is listening on {}; start one with --remote-debugging-port={}, or remove DEVTOOLS_MCP_LAUNCH=0 so the server can start one",
                self.config.endpoint,
                self.config.port()
            ),
        };
        let (cdp, events) = Cdp::connect(&ws_url).await?;
        let inner = self.inner.clone();
        tokio::spawn(pump_events(inner, events));
        *slot = Some(cdp.clone());
        Ok(cdp)
    }

    async fn discover(&self) -> Option<String> {
        let body = match tokio::time::timeout(
            Duration::from_millis(1500),
            http_get(&self.config.endpoint, "/json/version"),
        )
        .await
        {
            Ok(Ok(body)) => body,
            Ok(Err(e)) => {
                tracing::debug!("discover: {e:#}");
                return None;
            }
            Err(_) => {
                tracing::debug!("discover: timed out");
                return None;
            }
        };
        let version: Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                tracing::debug!("discover: bad JSON ({e}): {body:?}");
                return None;
            }
        };
        version["webSocketDebuggerUrl"].as_str().map(str::to_string)
    }

    fn launch(&self, exe: &str) -> Result<()> {
        let mut cmd = Command::new(exe);
        cmd.arg(format!("--remote-debugging-port={}", self.config.port()));
        if let Some(profile) = &self.config.profile {
            std::fs::create_dir_all(profile)?;
            cmd.arg(format!("--user-data-dir={}", profile.display()))
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("about:blank");
        }
        if self.config.headless {
            cmd.arg("--headless=new");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Detach the browser so it outlives this server.
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        cmd.spawn()
            .with_context(|| format!("cannot start {exe}"))?;
        Ok(())
    }

    async fn wait_for_endpoint(&self, exe: &str) -> Result<String> {
        for _ in 0..60 {
            if let Some(url) = self.discover().await {
                return Ok(url);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(anyhow!(
            "nothing answered on {} within 15s after starting {}. If that browser was already \
             running, it was started without --remote-debugging-port={}: quit it fully and \
             start it again with that flag.",
            self.config.endpoint,
            exe,
            self.config.port()
        ))
    }

    pub async fn list_pages(&self) -> Result<Vec<PageInfo>> {
        let cdp = self.cdp().await?;
        let targets = cdp.send("Target.getTargets", json!({}), None).await?;
        let pages: Vec<PageInfo> = targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["type"] == "page")
            .map(|t| PageInfo {
                id: t["targetId"].as_str().unwrap_or_default().to_string(),
                title: t["title"].as_str().unwrap_or_default().to_string(),
                url: t["url"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        // Forget pages that no longer exist.
        let mut inner = self.inner.lock().unwrap();
        let live: Vec<&str> = pages.iter().map(|p| p.id.as_str()).collect();
        inner.pages.retain(|id, _| live.contains(&id.as_str()));
        let Inner {
            pages: state,
            by_session,
            selected,
        } = &mut *inner;
        by_session.retain(|_, target| state.contains_key(target));
        if selected.as_ref().is_some_and(|s| !live.contains(&s.as_str())) {
            *selected = None;
        }
        Ok(pages)
    }

    /// Pick a page by index, id prefix, or the current selection, and attach to it.
    pub async fn page(&self, which: Option<&str>) -> Result<Page> {
        let pages = self.list_pages().await?;
        if pages.is_empty() {
            bail!("the browser has no open pages; use new_page");
        }
        let chosen = match which {
            Some(w) => match w.parse::<usize>() {
                Ok(i) => pages.get(i),
                Err(_) => pages.iter().find(|p| p.id.starts_with(w)),
            }
            .ok_or_else(|| anyhow!("no page {w:?}; call list_pages"))?,
            None => {
                let selected = self.inner.lock().unwrap().selected.clone();
                selected
                    .and_then(|s| pages.iter().find(|p| p.id == s))
                    .unwrap_or(&pages[0])
            }
        };
        self.attach(&chosen.id).await
    }

    pub async fn attach(&self, target: &str) -> Result<Page> {
        let cdp = self.cdp().await?;
        let known = self
            .inner
            .lock()
            .unwrap()
            .pages
            .get(target)
            .map(|p| p.session.clone());
        if let Some(session) = known {
            return Ok(Page {
                cdp,
                target: target.to_string(),
                session,
            });
        }
        let attached = cdp
            .send(
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
                None,
            )
            .await?;
        let session = attached["sessionId"]
            .as_str()
            .context("attach returned no session")?
            .to_string();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.by_session.insert(session.clone(), target.to_string());
            inner.pages.insert(
                target.to_string(),
                PageState {
                    session: session.clone(),
                    console: VecDeque::new(),
                    network: VecDeque::new(),
                    loads: watch::channel(0).0,
                    dialog: None,
                },
            );
        }
        for domain in ["Runtime", "Log", "Network", "Page", "DOM"] {
            cdp.send(&format!("{domain}.enable"), json!({}), Some(&session))
                .await?;
        }
        Ok(Page {
            cdp,
            target: target.to_string(),
            session,
        })
    }

    pub fn select(&self, target: &str) {
        self.inner.lock().unwrap().selected = Some(target.to_string());
    }

    /// Subscribe to a page's load counter.
    pub fn load_watch(&self, target: &str) -> Option<watch::Receiver<u64>> {
        self.inner
            .lock()
            .unwrap()
            .pages
            .get(target)
            .map(|p| p.loads.subscribe())
    }

    pub fn with_state<T>(&self, target: &str, f: impl FnOnce(&mut PageState) -> T) -> Option<T> {
        self.inner.lock().unwrap().pages.get_mut(target).map(f)
    }
}

async fn http_get(endpoint: &str, path: &str) -> Result<String> {
    let mut stream = TcpStream::connect(endpoint).await?;
    // Chromium ignores HTTP/1.0, and it sends Content-Length rather than chunking,
    // so read to the declared length instead of waiting for EOF.
    stream
        .write_all(format!("GET {path} HTTP/1.1\r\nHost: {endpoint}\r\nConnection: close\r\n\r\n").as_bytes())
        .await?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
            let wanted = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok());
            if let Some(len) = wanted {
                if raw.len() >= split + 4 + len {
                    break;
                }
            }
        }
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("malformed HTTP reply")?;
    Ok(String::from_utf8_lossy(&raw[split + 4..]).to_string())
}

async fn pump_events(inner: Arc<Mutex<Inner>>, mut events: mpsc::UnboundedReceiver<Event>) {
    while let Some(event) = events.recv().await {
        let mut inner = inner.lock().unwrap();
        if event.method == "Target.detachedFromTarget" {
            if let Some(session) = event.params["sessionId"].as_str() {
                if let Some(target) = inner.by_session.remove(session) {
                    inner.pages.remove(&target);
                }
            }
            continue;
        }
        let Some(session) = event.session.as_deref() else {
            continue;
        };
        let Some(target) = inner.by_session.get(session).cloned() else {
            continue;
        };
        if let Some(page) = inner.pages.get_mut(&target) {
            record(page, &event.method, &event.params);
        }
    }
}

fn record(page: &mut PageState, method: &str, p: &Value) {
    match method {
        "Runtime.consoleAPICalled" => {
            let text = p["args"]
                .as_array()
                .into_iter()
                .flatten()
                .map(remote_object_text)
                .collect::<Vec<_>>()
                .join(" ");
            let location = p["stackTrace"]["callFrames"]
                .get(0)
                .map(|f| frame_location(f));
            push(
                &mut page.console,
                MAX_CONSOLE,
                ConsoleEntry {
                    level: p["type"].as_str().unwrap_or("log").to_string(),
                    text,
                    location,
                },
            );
        }
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            let text = d["exception"]["description"]
                .as_str()
                .or_else(|| d["text"].as_str())
                .unwrap_or("uncaught exception")
                .to_string();
            let location = d["url"]
                .as_str()
                .filter(|u| !u.is_empty())
                .map(|u| format!("{u}:{}", d["lineNumber"].as_i64().unwrap_or(0) + 1));
            push(
                &mut page.console,
                MAX_CONSOLE,
                ConsoleEntry {
                    level: "exception".into(),
                    text,
                    location,
                },
            );
        }
        "Log.entryAdded" => {
            let e = &p["entry"];
            push(
                &mut page.console,
                MAX_CONSOLE,
                ConsoleEntry {
                    level: e["level"].as_str().unwrap_or("info").to_string(),
                    text: e["text"].as_str().unwrap_or_default().to_string(),
                    location: e["url"].as_str().filter(|u| !u.is_empty()).map(str::to_string),
                },
            );
        }
        "Network.requestWillBeSent" => {
            let r = &p["request"];
            push(
                &mut page.network,
                MAX_NETWORK,
                NetEntry {
                    id: p["requestId"].as_str().unwrap_or_default().to_string(),
                    url: r["url"].as_str().unwrap_or_default().to_string(),
                    method: r["method"].as_str().unwrap_or("GET").to_string(),
                    resource_type: p["type"].as_str().unwrap_or("Other").to_string(),
                    status: None,
                    mime: None,
                    started: p["timestamp"].as_f64().unwrap_or(0.0),
                    finished: None,
                    bytes: None,
                    failure: None,
                    request_headers: r["headers"].clone(),
                    response_headers: Value::Null,
                    post_data: r["postData"].as_str().map(str::to_string),
                },
            );
        }
        "Network.responseReceived" => {
            if let Some(e) = net_entry(page, p) {
                e.status = p["response"]["status"].as_i64();
                e.mime = p["response"]["mimeType"].as_str().map(str::to_string);
                e.response_headers = p["response"]["headers"].clone();
            }
        }
        "Network.loadingFinished" => {
            if let Some(e) = net_entry(page, p) {
                e.finished = p["timestamp"].as_f64();
                e.bytes = p["encodedDataLength"].as_f64();
            }
        }
        "Network.loadingFailed" => {
            if let Some(e) = net_entry(page, p) {
                e.finished = p["timestamp"].as_f64();
                e.failure = Some(if p["canceled"] == true {
                    "canceled".to_string()
                } else {
                    p["errorText"].as_str().unwrap_or("failed").to_string()
                });
            }
        }
        "Page.loadEventFired" => page.loads.send_modify(|n| *n += 1),
        "Page.javascriptDialogOpening" => {
            page.dialog = Some(Dialog {
                kind: p["type"].as_str().unwrap_or("alert").to_string(),
                message: p["message"].as_str().unwrap_or_default().to_string(),
                default_prompt: p["defaultPrompt"].as_str().unwrap_or_default().to_string(),
            });
        }
        "Page.javascriptDialogClosed" => page.dialog = None,
        _ => {}
    }
}

fn net_entry<'a>(page: &'a mut PageState, p: &Value) -> Option<&'a mut NetEntry> {
    let id = p["requestId"].as_str()?;
    page.network.iter_mut().rev().find(|e| e.id == id)
}

fn push<T>(queue: &mut VecDeque<T>, cap: usize, item: T) {
    if queue.len() >= cap {
        queue.pop_front();
    }
    queue.push_back(item);
}

fn frame_location(frame: &Value) -> String {
    format!(
        "{}:{}",
        frame["url"].as_str().unwrap_or("?"),
        frame["lineNumber"].as_i64().unwrap_or(0) + 1
    )
}

/// Render a CDP RemoteObject the way the console would show it.
pub fn remote_object_text(obj: &Value) -> String {
    if let Some(value) = obj.get("value") {
        return match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    if let Some(v) = obj["unserializableValue"].as_str() {
        return v.to_string();
    }
    if let Some(props) = obj["preview"]["properties"].as_array() {
        let is_array = obj["subtype"] == "array";
        let parts: Vec<String> = props
            .iter()
            .map(|p| {
                let value = p["value"].as_str().unwrap_or("?");
                let value = if p["type"] == "string" {
                    format!("{value:?}")
                } else {
                    value.to_string()
                };
                if is_array {
                    value
                } else {
                    format!("{}: {value}", p["name"].as_str().unwrap_or("?"))
                }
            })
            .collect();
        let more = if obj["preview"]["overflow"] == true { ", ..." } else { "" };
        return if is_array {
            format!("[{}{more}]", parts.join(", "))
        } else {
            let class = obj["className"].as_str().unwrap_or("Object");
            let prefix = if class == "Object" { String::new() } else { format!("{class} ") };
            format!("{prefix}{{{}{more}}}", parts.join(", "))
        };
    }
    obj["description"]
        .as_str()
        .or_else(|| obj["type"].as_str())
        .unwrap_or("?")
        .to_string()
}
