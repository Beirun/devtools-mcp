mod browser;
mod cdp;
mod input;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::*,
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
};
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

use browser::{Browser, Config, Page, remote_object_text};

const LOAD_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct DevTools {
    browser: Arc<Browser>,
    #[allow(dead_code)]
    tool_router: ToolRouter<DevTools>,
}

// ---------------------------------------------------------------- arguments

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct PageArg {
    /// Page index from list_pages, or a target id prefix. Defaults to the selected page.
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct SelectArgs {
    /// Page index from list_pages, or a target id prefix
    page: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct NewPageArgs {
    /// URL to open. Defaults to about:blank.
    url: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum NavAction {
    Reload,
    Back,
    Forward,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct NavigateArgs {
    /// URL to load. Leave empty when using an action.
    url: Option<String>,
    /// reload, back or forward. Ignored when a url is given.
    action: Option<NavAction>,
    /// For reload: bypass the cache
    ignore_cache: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct EvaluateArgs {
    /// JavaScript to run in the page. Top-level await works and let/const may be redeclared.
    expression: String,
    /// Wait for a returned promise to settle. Defaults to true.
    await_promise: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ConsoleArgs {
    /// Only this level: log, info, warning, error, debug or exception. "error" also matches uncaught exceptions.
    level: Option<String>,
    /// Most recent N messages. Defaults to 50.
    limit: Option<usize>,
    /// Empty the buffer after reading
    clear: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct NetworkArgs {
    /// Only requests whose URL contains this text
    url_contains: Option<String>,
    /// Only this resource type, such as Document, XHR, Fetch, Script, Stylesheet, Image
    resource_type: Option<String>,
    /// Only requests that failed or returned HTTP 400 and above
    failed_only: Option<bool>,
    /// Most recent N requests. Defaults to 50.
    limit: Option<usize>,
    /// Empty the buffer after reading
    clear: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct NetworkRequestArgs {
    /// Request id from the network tool
    id: String,
    /// Cap on the response body, in characters. Defaults to 20000.
    max_chars: Option<usize>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DomArgs {
    /// CSS selector. Defaults to html.
    selector: Option<String>,
    /// Cap on the output, in characters. Defaults to 20000.
    max_chars: Option<usize>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct StylesArgs {
    /// CSS selector of the element
    selector: String,
    /// Computed properties to read, such as ["display", "color"]. Omit to skip computed values.
    properties: Option<Vec<String>>,
    /// Also list the browser's default (user agent) rules
    include_user_agent: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ImageFormat {
    Png,
    Jpeg,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ScreenshotArgs {
    /// Capture just this element
    selector: Option<String>,
    /// Capture the whole scrollable page
    full_page: Option<bool>,
    /// png (default) or jpeg
    format: Option<ImageFormat>,
    /// JPEG quality, 0 to 100
    quality: Option<u8>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum StorageKind {
    Local,
    Session,
    Cookies,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct StorageArgs {
    /// local, session or cookies
    kind: StorageKind,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum NetworkProfile {
    Offline,
    #[serde(rename = "slow-3g")]
    Slow3g,
    #[serde(rename = "fast-3g")]
    Fast3g,
    None,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct EmulateArgs {
    /// Viewport width in CSS pixels. Set together with height.
    width: Option<u32>,
    /// Viewport height in CSS pixels
    height: Option<u32>,
    /// Device pixel ratio. Defaults to 1.
    device_scale_factor: Option<f64>,
    /// Emulate a mobile device (touch, overlay scrollbars)
    mobile: Option<bool>,
    /// CPU slowdown factor: 1 is normal, 4 is four times slower
    cpu_throttle: Option<f64>,
    /// offline, slow-3g, fast-3g or none
    network: Option<NetworkProfile>,
    /// Override the user agent string
    user_agent: Option<String>,
    /// Undo every override first
    reset: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct CdpArgs {
    /// Protocol method, such as Page.getResourceTree
    method: String,
    /// Method parameters as a JSON object
    params: Option<Value>,
    /// Send to the browser itself instead of a page, for Target.* and Browser.* methods
    browser_level: Option<bool>,
    /// Cap on the output, in characters. Defaults to 20000.
    max_chars: Option<usize>,
    page: Option<String>,
}

// ------------------------------------------------------------------ helpers

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    fn name(&self) -> &'static str {
        match self {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
        }
    }
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ClickArgs {
    /// CSS selector of the element to click. It is scrolled into view first.
    selector: String,
    /// Double click
    double_click: Option<bool>,
    /// left (default), right or middle
    button: Option<MouseButton>,
    /// Click even if another element covers the target's centre
    force: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ClickAtArgs {
    /// X in CSS pixels from the left of the viewport
    x: f64,
    /// Y in CSS pixels from the top of the viewport
    y: f64,
    /// Double click
    double_click: Option<bool>,
    /// left (default), right or middle
    button: Option<MouseButton>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct HoverArgs {
    /// CSS selector of the element to hover
    selector: String,
    /// Hover even if another element covers the target's centre
    force: Option<bool>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct FillArgs {
    /// CSS selector of an input, textarea, select or contenteditable element
    selector: String,
    /// The value. For a select, an option's value or visible text.
    value: String,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct FormField {
    /// CSS selector of the field
    selector: String,
    /// The value to set
    value: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct FillFormArgs {
    /// Fields to fill, in order
    fields: Vec<FormField>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct TypeTextArgs {
    /// Text to type
    text: String,
    /// CSS selector to focus first. Without it, the text goes to the element that already has focus.
    selector: Option<String>,
    /// Select the existing contents first so the typed text replaces them. Needs a selector.
    clear: Option<bool>,
    /// A key to press afterwards, such as Enter
    submit_key: Option<String>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct PressKeyArgs {
    /// A key or combination: Enter, Tab, Escape, ArrowDown, F5, a, Control+A, Shift+Tab, Control+Shift+R
    key: String,
    /// CSS selector to focus first. Without it, the key goes to the element that already has focus.
    selector: Option<String>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DragArgs {
    /// CSS selector of the element to pick up
    from: String,
    /// CSS selector of the element to drop on
    to: String,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct UploadArgs {
    /// CSS selector of an input[type=file]
    selector: String,
    /// Paths of files on this machine
    paths: Vec<String>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum DialogAction {
    Accept,
    Dismiss,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct DialogArgs {
    /// accept (OK) or dismiss (Cancel)
    action: DialogAction,
    /// Text to enter when the dialog is a prompt
    prompt_text: Option<String>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct WaitForArgs {
    /// Text that must appear somewhere in the page's visible text
    text: Option<String>,
    /// CSS selector that must match an element
    selector: Option<String>,
    /// Wait for the text or selector to disappear instead
    gone: Option<bool>,
    /// Give up after this many milliseconds. Defaults to 10000, at most 60000.
    timeout_ms: Option<u64>,
    page: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ScrollArgs {
    /// Scroll this element into view
    selector: Option<String>,
    /// Pixels to scroll right, negative for left. Used without a selector.
    delta_x: Option<f64>,
    /// Pixels to scroll down, negative for up. Used without a selector.
    delta_y: Option<f64>,
    page: Option<String>,
}

fn text(s: impl Into<String>) -> ContentBlock {
    ContentBlock::text(s.into())
}

fn done(result: Result<Vec<ContentBlock>>) -> Result<CallToolResult, McpError> {
    Ok(match result {
        Ok(blocks) => CallToolResult::success(blocks),
        Err(err) => CallToolResult::error(vec![text(format!("{err:#}"))]),
    })
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[truncated, {} more bytes]", &s[..end], s.len() - end)
}

fn exception_text(details: &Value) -> String {
    details["exception"]["description"]
        .as_str()
        .or_else(|| details["text"].as_str())
        .unwrap_or("exception")
        .to_string()
}

impl DevTools {
    fn new(browser: Browser) -> Self {
        Self {
            browser: Arc::new(browser),
            tool_router: Self::tool_router(),
        }
    }

    async fn page(&self, which: &Option<String>) -> Result<Page> {
        self.browser.page(which.as_deref()).await
    }

    /// Runtime.evaluate with by-value results, falling back to a description
    /// for objects that cannot be serialised (DOM nodes, windows).
    async fn eval(&self, page: &Page, expression: &str, await_promise: bool) -> Result<Value> {
        let run = |by_value: bool| {
            page.send(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": by_value,
                    "awaitPromise": await_promise,
                    "generatePreview": true,
                    "userGesture": true,
                    "replMode": true,
                }),
            )
        };
        let reply = match run(true).await {
            Err(e)
                if e.to_string().contains("by value")
                    || e.to_string().contains("reference chain") =>
            {
                run(false).await?
            }
            other => other?,
        };
        if let Some(details) = reply.get("exceptionDetails") {
            bail!("{}", exception_text(details));
        }
        Ok(reply["result"].clone())
    }

    /// Evaluate and require a string result.
    async fn eval_string(&self, page: &Page, expression: &str) -> Result<String> {
        let result = self.eval(page, expression, true).await?;
        result["value"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("expected a string from {expression}"))
    }

    async fn wait_load(&self, target: &str, start: u64) -> bool {
        let Some(mut rx) = self.browser.load_watch(target) else {
            return false;
        };
        tokio::time::timeout(LOAD_TIMEOUT, rx.wait_for(|n| *n > start))
            .await
            .is_ok_and(|r| r.is_ok())
    }

    async fn summary(&self, page: &Page, loaded: bool) -> String {
        let info = self
            .eval(page, "({title: document.title, url: location.href})", false)
            .await
            .map(|r| r["value"].clone())
            .unwrap_or(Value::Null);
        format!(
            "{}\n{}{}",
            info["title"].as_str().unwrap_or(""),
            info["url"].as_str().unwrap_or(""),
            if loaded {
                ""
            } else {
                "\n(no load event within 15s; the page may still be loading, or the change stayed on the same document)"
            }
        )
    }

    fn open_dialog(&self, page: &Page) -> Option<browser::Dialog> {
        self.browser
            .with_state(&page.target, |s| s.dialog.clone())
            .flatten()
    }

    /// Run an input action. A click that opens an alert or confirm blocks the page
    /// until the dialog is handled, so a long wait with a dialog open counts as done.
    async fn act(&self, page: &Page, action: impl std::future::Future<Output = Result<()>>) -> Result<()> {
        match tokio::time::timeout(Duration::from_secs(5), action).await {
            Ok(result) => result,
            Err(_) if self.open_dialog(page).is_some() => Ok(()),
            Err(_) => bail!("the page did not respond to the input within 5s"),
        }
    }

    /// After an action: give the page a moment, wait out a navigation it may have
    /// started, and report an open dialog.
    async fn settle(&self, page: &Page) -> String {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.open_dialog(page).is_none() && tokio::time::Instant::now() < deadline {
            let ready = tokio::time::timeout(
                Duration::from_millis(1500),
                self.eval(page, "document.readyState", false),
            )
            .await
            .is_ok_and(|r| r.is_ok_and(|v| v["value"] == "complete"));
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        match self.open_dialog(page) {
            Some(d) => format!(
                "\nA {} dialog is open: {:?}{}. Call handle_dialog to accept or dismiss it.",
                d.kind,
                d.message,
                if d.kind == "prompt" {
                    format!(" (default {:?})", d.default_prompt)
                } else {
                    String::new()
                }
            ),
            None => String::new(),
        }
    }

    /// Scroll a selector's element into view and focus it.
    async fn focus_selector(&self, page: &Page, selector: &str, select_all: bool) -> Result<i64> {
        let node = page.query(selector).await?;
        page.send("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": node }))
            .await
            .ok();
        input::focus(page, node, select_all).await?;
        Ok(node)
    }
}

// -------------------------------------------------------------------- tools

#[tool_router]
impl DevTools {
    #[tool(
        description = "List the browser's open pages with their index, title and URL. Starts the browser if none is running."
    )]
    async fn list_pages(&self) -> Result<CallToolResult, McpError> {
        done(async {
            let pages = self.browser.list_pages().await?;
            let selected = self.browser.inner.lock().unwrap().selected.clone();
            if pages.is_empty() {
                return Ok(vec![text("no open pages")]);
            }
            let lines: Vec<String> = pages
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let current = match &selected {
                        Some(s) => *s == p.id,
                        None => i == 0,
                    };
                    format!(
                        "{} [{i}] {}  {}  ({})",
                        if current { "*" } else { " " },
                        p.title,
                        p.url,
                        &p.id[..p.id.len().min(8)]
                    )
                })
                .collect();
            Ok(vec![text(lines.join("\n"))])
        }
        .await)
    }

    #[tool(
        description = "Make a page the default for the other tools. Console and network capture start the first time a page is used."
    )]
    async fn select_page(
        &self,
        Parameters(a): Parameters<SelectArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.browser.page(Some(&a.page)).await?;
            self.browser.select(&page.target);
            let summary = self.summary(&page, true).await;
            Ok(vec![text(format!("selected\n{summary}"))])
        }
        .await)
    }

    #[tool(description = "Open a new tab, optionally at a URL, and select it.")]
    async fn new_page(
        &self,
        Parameters(a): Parameters<NewPageArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let cdp = self.browser.cdp().await?;
            let created = cdp
                .send("Target.createTarget", json!({ "url": "about:blank" }), None)
                .await?;
            let target = created["targetId"].as_str().context("no target id")?;
            let page = self.browser.attach(target).await?;
            self.browser.select(target);
            let mut loaded = true;
            if let Some(url) = a.url.filter(|u| u != "about:blank") {
                let start = self.browser.load_watch(target).map_or(0, |rx| *rx.borrow());
                let reply = page.send("Page.navigate", json!({ "url": url })).await?;
                if let Some(e) = reply["errorText"].as_str() {
                    bail!("navigation failed: {e}");
                }
                loaded = self.wait_load(target, start).await;
            }
            Ok(vec![text(self.summary(&page, loaded).await)])
        }
        .await)
    }

    #[tool(description = "Close a page.")]
    async fn close_page(
        &self,
        Parameters(a): Parameters<PageArg>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            page.cdp
                .send(
                    "Target.closeTarget",
                    json!({ "targetId": page.target }),
                    None,
                )
                .await?;
            Ok(vec![text("closed")])
        }
        .await)
    }

    #[tool(
        description = "Load a URL, or reload / go back / go forward, and wait for the load event (15s limit). Returns the resulting title and URL."
    )]
    async fn navigate(
        &self,
        Parameters(a): Parameters<NavigateArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let start = self
                .browser
                .load_watch(&page.target)
                .map_or(0, |rx| *rx.borrow());
            if let Some(url) = &a.url {
                let reply = page.send("Page.navigate", json!({ "url": url })).await?;
                if let Some(e) = reply["errorText"].as_str() {
                    bail!("navigation failed: {e}");
                }
            } else {
                match a.action {
                    Some(NavAction::Reload) => {
                        page.send(
                            "Page.reload",
                            json!({ "ignoreCache": a.ignore_cache.unwrap_or(false) }),
                        )
                        .await?;
                    }
                    Some(step @ (NavAction::Back | NavAction::Forward)) => {
                        let history = page.send("Page.getNavigationHistory", json!({})).await?;
                        let current = history["currentIndex"].as_i64().unwrap_or(0);
                        let wanted = if matches!(step, NavAction::Back) {
                            current - 1
                        } else {
                            current + 1
                        };
                        let entry = history["entries"]
                            .get(usize::try_from(wanted).unwrap_or(usize::MAX))
                            .context("no history entry in that direction")?;
                        page.send(
                            "Page.navigateToHistoryEntry",
                            json!({ "entryId": entry["id"] }),
                        )
                        .await?;
                    }
                    None => bail!("give a url or an action"),
                }
            }
            let loaded = self.wait_load(&page.target, start).await;
            Ok(vec![text(self.summary(&page, loaded).await)])
        }
        .await)
    }

    #[tool(
        description = "Run JavaScript in the page like the DevTools console and return the result. Objects come back as JSON; DOM nodes and other unserialisable values come back as a description."
    )]
    async fn evaluate(
        &self,
        Parameters(a): Parameters<EvaluateArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let result = self
                .eval(&page, &a.expression, a.await_promise.unwrap_or(true))
                .await?;
            let out = if result["type"] == "undefined" {
                "undefined".to_string()
            } else {
                match result.get("value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => pretty(other),
                    None => remote_object_text(&result),
                }
            };
            Ok(vec![text(clip(&out, 30000))])
        }
        .await)
    }

    #[tool(
        description = "Read the page's console: console.* calls, uncaught exceptions and browser log entries (CSP, CORS, deprecations). Capture begins when the page is first used by any tool."
    )]
    async fn console(
        &self,
        Parameters(a): Parameters<ConsoleArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let limit = a.limit.unwrap_or(50);
            let clear = a.clear.unwrap_or(false);
            let level = a.level.as_deref();
            let (total, lines) = self
                .browser
                .with_state(&page.target, |state| {
                    let matching: Vec<String> = state
                        .console
                        .iter()
                        .filter(|e| match level {
                            None => true,
                            Some("error") => e.level == "error" || e.level == "exception",
                            Some(l) => e.level == l,
                        })
                        .map(|e| match &e.location {
                            Some(loc) => format!("[{}] {}  ({loc})", e.level, e.text),
                            None => format!("[{}] {}", e.level, e.text),
                        })
                        .collect();
                    if clear {
                        state.console.clear();
                    }
                    (matching.len(), matching)
                })
                .context("page is not attached")?;
            if lines.is_empty() {
                return Ok(vec![text("no console messages")]);
            }
            let shown = &lines[lines.len().saturating_sub(limit)..];
            Ok(vec![text(format!(
                "{} of {total} messages\n{}",
                shown.len(),
                shown.join("\n")
            ))])
        }
        .await)
    }

    #[tool(
        description = "List recent network requests with status, type, timing and size, like the Network panel. Use network_request with an id for headers and the response body."
    )]
    async fn network(
        &self,
        Parameters(a): Parameters<NetworkArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let limit = a.limit.unwrap_or(50);
            let clear = a.clear.unwrap_or(false);
            let failed_only = a.failed_only.unwrap_or(false);
            let (total, lines) = self
                .browser
                .with_state(&page.target, |state| {
                    let matching: Vec<String> = state
                        .network
                        .iter()
                        .filter(|e| {
                            a.url_contains.as_ref().is_none_or(|s| e.url.contains(s.as_str()))
                                && a.resource_type
                                    .as_ref()
                                    .is_none_or(|t| e.resource_type.eq_ignore_ascii_case(t))
                                && (!failed_only
                                    || e.failure.is_some()
                                    || e.status.is_some_and(|s| s >= 400))
                        })
                        .map(|e| {
                            let status = match (&e.failure, e.status) {
                                (Some(f), _) => format!("FAILED({f})"),
                                (None, Some(s)) => s.to_string(),
                                (None, None) => "pending".to_string(),
                            };
                            let ms = e
                                .finished
                                .map_or("-".to_string(), |f| format!("{:.0}ms", (f - e.started) * 1000.0));
                            let size = e
                                .bytes
                                .map_or("-".to_string(), |b| format!("{:.1}KB", b / 1024.0));
                            format!(
                                "{}  {status}  {}  {}  {ms}  {size}  {}",
                                e.id, e.method, e.resource_type, e.url
                            )
                        })
                        .collect();
                    if clear {
                        state.network.clear();
                    }
                    (matching.len(), matching)
                })
                .context("page is not attached")?;
            if lines.is_empty() {
                return Ok(vec![text("no matching requests")]);
            }
            let shown = &lines[lines.len().saturating_sub(limit)..];
            Ok(vec![text(format!(
                "{} of {total} requests\nid  status  method  type  time  size  url\n{}",
                shown.len(),
                shown.join("\n")
            ))])
        }
        .await)
    }

    #[tool(
        description = "Full detail for one network request: request and response headers, request body, and the response body."
    )]
    async fn network_request(
        &self,
        Parameters(a): Parameters<NetworkRequestArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let entry = self
                .browser
                .with_state(&page.target, |state| {
                    state.network.iter().find(|e| e.id == a.id).map(|e| {
                        (
                            format!("{} {}", e.method, e.url),
                            e.status,
                            e.failure.clone(),
                            e.mime.clone(),
                            e.request_headers.clone(),
                            e.response_headers.clone(),
                            e.post_data.clone(),
                        )
                    })
                })
                .flatten()
                .with_context(|| format!("no request {:?}; call network first", a.id))?;
            let (line, status, failure, mime, req_h, res_h, post) = entry;

            let mut out = vec![line];
            match (failure, status) {
                (Some(f), _) => out.push(format!("failed: {f}")),
                (None, Some(s)) => out.push(format!("status: {s}  {}", mime.unwrap_or_default())),
                _ => out.push("no response yet".to_string()),
            }
            out.push(format!("request headers:\n{}", pretty(&req_h)));
            if !res_h.is_null() {
                out.push(format!("response headers:\n{}", pretty(&res_h)));
            }
            if let Some(post) = post {
                out.push(format!("request body:\n{}", clip(&post, 5000)));
            }
            match page
                .send("Network.getResponseBody", json!({ "requestId": a.id }))
                .await
            {
                Ok(body) => {
                    let data = body["body"].as_str().unwrap_or_default();
                    if body["base64Encoded"] == true {
                        out.push(format!("response body: binary, {} bytes as base64", data.len()));
                    } else {
                        out.push(format!(
                            "response body:\n{}",
                            clip(data, a.max_chars.unwrap_or(20000))
                        ));
                    }
                }
                Err(e) => out.push(format!("response body unavailable: {e}")),
            }
            Ok(vec![text(out.join("\n\n"))])
        }
        .await)
    }

    #[tool(
        description = "Outer HTML of the first element matching a CSS selector, read from the live DOM (after scripts have run)."
    )]
    async fn dom(&self, Parameters(a): Parameters<DomArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let node = page.query(a.selector.as_deref().unwrap_or("html")).await?;
            let html = page.send("DOM.getOuterHTML", json!({ "nodeId": node })).await?;
            Ok(vec![text(clip(
                html["outerHTML"].as_str().unwrap_or_default(),
                a.max_chars.unwrap_or(20000),
            ))])
        }
        .await)
    }

    #[tool(
        description = "CSS for one element like the Styles pane: the matching rules with their properties, plus computed values for the properties you name."
    )]
    async fn styles(
        &self,
        Parameters(a): Parameters<StylesArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let node = page.query(&a.selector).await?;
            page.send("CSS.enable", json!({})).await?;
            let matched = page
                .send("CSS.getMatchedStylesForNode", json!({ "nodeId": node }))
                .await?;

            let props = |style: &Value| -> String {
                // CDP follows each written shorthand with bare entries for its
                // longhands (no `text`, no `range`). Drop those, and keep the
                // first of any property that still appears twice.
                let all = || style["cssProperties"].as_array().into_iter().flatten();
                let expanded: std::collections::HashSet<&str> = all()
                    .flat_map(|p| p["longhandProperties"].as_array().into_iter().flatten())
                    .filter_map(|l| l["name"].as_str())
                    .collect();
                let mut seen = std::collections::HashSet::new();
                all()
                    .filter(|p| {
                        let name = p["name"].as_str().unwrap_or("?");
                        let bare = p.get("text").is_none() && p.get("range").is_none();
                        p["disabled"] != true
                            && p["value"].is_string()
                            && !(bare && expanded.contains(name))
                            && seen.insert(name.to_string())
                    })
                    .map(|p| {
                        format!(
                            "  {}: {}{};",
                            p["name"].as_str().unwrap_or("?"),
                            p["value"].as_str().unwrap_or(""),
                            if p["important"] == true { " !important" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };

            let mut out = Vec::new();
            let inline = props(&matched["inlineStyle"]);
            if !inline.is_empty() {
                out.push(format!("element.style {{\n{inline}\n}}"));
            }
            let include_ua = a.include_user_agent.unwrap_or(false);
            // CDP lists rules from least to most specific; show the strongest first.
            for m in matched["matchedCSSRules"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
            {
                let rule = &m["rule"];
                let origin = rule["origin"].as_str().unwrap_or("regular");
                if origin == "user-agent" && !include_ua {
                    continue;
                }
                out.push(format!(
                    "{} {{  /* {origin} */\n{}\n}}",
                    rule["selectorList"]["text"].as_str().unwrap_or("?"),
                    props(&rule["style"])
                ));
            }
            if let Some(wanted) = &a.properties {
                let computed = page
                    .send("CSS.getComputedStyleForNode", json!({ "nodeId": node }))
                    .await?;
                let values: Vec<String> = computed["computedStyle"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| {
                        p["name"]
                            .as_str()
                            .is_some_and(|n| wanted.iter().any(|w| w == n))
                    })
                    .map(|p| {
                        format!(
                            "  {}: {};",
                            p["name"].as_str().unwrap_or("?"),
                            p["value"].as_str().unwrap_or("")
                        )
                    })
                    .collect();
                out.push(format!("computed {{\n{}\n}}", values.join("\n")));
            }
            if out.is_empty() {
                out.push("no matching rules".to_string());
            }
            Ok(vec![text(clip(&out.join("\n\n"), 30000))])
        }
        .await)
    }

    #[tool(
        description = "Screenshot the viewport, the full page, or one element. Returns an image."
    )]
    async fn screenshot(
        &self,
        Parameters(a): Parameters<ScreenshotArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let jpeg = matches!(a.format, Some(ImageFormat::Jpeg));
            let mut params = json!({ "format": if jpeg { "jpeg" } else { "png" } });
            if jpeg {
                params["quality"] = json!(a.quality.unwrap_or(80));
            }
            if let Some(selector) = &a.selector {
                let node = page.query(selector).await?;
                let model = page.send("DOM.getBoxModel", json!({ "nodeId": node })).await?;
                let quad: Vec<f64> = model["model"]["border"]
                    .as_array()
                    .context("element has no box (display: none?)")?
                    .iter()
                    .filter_map(Value::as_f64)
                    .collect();
                if quad.len() < 8 {
                    bail!("element has no box");
                }
                let xs = quad.iter().step_by(2).copied();
                let ys = quad.iter().skip(1).step_by(2).copied();
                let (x0, x1) = xs.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
                let (y0, y1) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
                // Box coordinates are viewport-relative; the clip is document-relative.
                let metrics = page.send("Page.getLayoutMetrics", json!({})).await?;
                let px = metrics["cssVisualViewport"]["pageX"].as_f64().unwrap_or(0.0);
                let py = metrics["cssVisualViewport"]["pageY"].as_f64().unwrap_or(0.0);
                params["clip"] = json!({
                    "x": x0 + px, "y": y0 + py,
                    "width": x1 - x0, "height": y1 - y0, "scale": 1
                });
                params["captureBeyondViewport"] = json!(true);
            } else if a.full_page.unwrap_or(false) {
                let metrics = page.send("Page.getLayoutMetrics", json!({})).await?;
                let size = &metrics["cssContentSize"];
                params["clip"] = json!({
                    "x": 0, "y": 0,
                    "width": size["width"], "height": size["height"], "scale": 1
                });
                params["captureBeyondViewport"] = json!(true);
            }
            let shot = page.send("Page.captureScreenshot", params).await?;
            let data = shot["data"].as_str().context("no image data")?;
            Ok(vec![ContentBlock::image(
                data,
                if jpeg { "image/jpeg" } else { "image/png" },
            )])
        }
        .await)
    }

    #[tool(description = "Read localStorage, sessionStorage or cookies for the page's origin.")]
    async fn storage(
        &self,
        Parameters(a): Parameters<StorageArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let out = match a.kind {
                StorageKind::Local => {
                    self.eval_string(
                        &page,
                        "JSON.stringify(Object.fromEntries(Object.entries(localStorage)), null, 2)",
                    )
                    .await?
                }
                StorageKind::Session => {
                    self.eval_string(
                        &page,
                        "JSON.stringify(Object.fromEntries(Object.entries(sessionStorage)), null, 2)",
                    )
                    .await?
                }
                StorageKind::Cookies => {
                    let reply = page.send("Network.getCookies", json!({})).await?;
                    let lines: Vec<String> = reply["cookies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| {
                            let mut flags = Vec::new();
                            if c["httpOnly"] == true {
                                flags.push("HttpOnly");
                            }
                            if c["secure"] == true {
                                flags.push("Secure");
                            }
                            if let Some(s) = c["sameSite"].as_str() {
                                flags.push(s);
                            }
                            format!(
                                "{}={}  domain={} path={}  {}",
                                c["name"].as_str().unwrap_or(""),
                                c["value"].as_str().unwrap_or(""),
                                c["domain"].as_str().unwrap_or(""),
                                c["path"].as_str().unwrap_or(""),
                                flags.join(" ")
                            )
                        })
                        .collect();
                    if lines.is_empty() {
                        "no cookies".to_string()
                    } else {
                        lines.join("\n")
                    }
                }
            };
            Ok(vec![text(clip(&out, 30000))])
        }
        .await)
    }

    #[tool(
        description = "Performance numbers for the page: DevTools metrics (heap, DOM nodes, listeners, layout and script time) plus navigation and paint timing."
    )]
    async fn performance(
        &self,
        Parameters(a): Parameters<PageArg>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            page.send("Performance.enable", json!({})).await?;
            let metrics = page.send("Performance.getMetrics", json!({})).await?;
            let mut lines: Vec<String> = metrics["metrics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["value"].as_f64().is_some_and(|v| v != 0.0))
                .map(|m| {
                    format!(
                        "{}: {}",
                        m["name"].as_str().unwrap_or("?"),
                        m["value"].as_f64().map_or("?".to_string(), |v| format!("{v:.3}"))
                    )
                })
                .collect();
            lines.sort();
            lines.push("(zero-valued metrics omitted; durations are seconds)".to_string());
            let timing = self
                .eval_string(
                    &page,
                    "(() => { const n = performance.getEntriesByType('navigation')[0]?.toJSON() ?? {}; const keep = ['name','type','duration','domainLookupEnd','connectEnd','responseStart','responseEnd','domInteractive','domContentLoadedEventEnd','loadEventEnd','transferSize','encodedBodySize','decodedBodySize']; return JSON.stringify({navigation: Object.fromEntries(keep.filter(k => k in n).map(k => [k, n[k]])), paint: performance.getEntriesByType('paint').map(e => ({name: e.name, startTime: e.startTime}))}, null, 2); })()",
                )
                .await
                .unwrap_or_else(|e| format!("timing unavailable: {e}"));
            Ok(vec![text(format!("{}\n\n{timing}", lines.join("\n")))])
        }
        .await)
    }

    #[tool(
        description = "The accessibility tree: roles, names and values as assistive tech sees them. Skips ignored and anonymous generic nodes."
    )]
    async fn accessibility(
        &self,
        Parameters(a): Parameters<PageArg>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let tree = page.send("Accessibility.getFullAXTree", json!({})).await?;
            let nodes = tree["nodes"].as_array().context("no accessibility nodes")?;
            // Nodes arrive in no particular order, so walk the tree from the root.
            // Depth counts only printed nodes, so hidden wrappers add no indent.
            let by_id: std::collections::HashMap<&str, &Value> = nodes
                .iter()
                .filter_map(|n| Some((n["nodeId"].as_str()?, n)))
                .collect();
            let root = nodes[0]["nodeId"].as_str().unwrap_or_default();
            let mut stack = vec![(root, 0usize, "")];
            let mut lines = Vec::new();
            while let Some((id, d, parent_name)) = stack.pop() {
                let Some(n) = by_id.get(id) else { continue };
                let role = n["role"]["value"].as_str().unwrap_or("");
                let name = n["name"]["value"].as_str().unwrap_or("");
                let skip = n["ignored"] == true
                    || role == "InlineTextBox"
                    || (matches!(role, "generic" | "none" | "") && name.is_empty())
                    || (role == "StaticText" && name == parent_name);
                let (next_depth, next_parent) = if skip { (d, parent_name) } else { (d + 1, name) };
                for child in n["childIds"].as_array().into_iter().flatten().rev() {
                    if let Some(c) = child.as_str() {
                        stack.push((c, next_depth, next_parent));
                    }
                }
                if skip {
                    continue;
                }
                let value = n["value"]["value"]
                    .as_str()
                    .map(|v| format!(" = {v:?}"))
                    .unwrap_or_default();
                lines.push(format!("{}{role} {name:?}{value}", "  ".repeat(d.min(12))));
                if lines.len() >= 500 {
                    lines.push("[stopped at 500 nodes]".to_string());
                    break;
                }
            }
            Ok(vec![text(lines.join("\n"))])
        }
        .await)
    }

    #[tool(
        description = "Emulate a device or conditions on a page: viewport size, device pixel ratio, mobile mode, CPU throttling, network profile, user agent. Overrides last until reset or the page closes."
    )]
    async fn emulate(
        &self,
        Parameters(a): Parameters<EmulateArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let mut done_steps = Vec::new();
            if a.reset.unwrap_or(false) {
                page.send("Emulation.clearDeviceMetricsOverride", json!({})).await?;
                page.send("Emulation.setCPUThrottlingRate", json!({ "rate": 1 })).await?;
                page.send(
                    "Network.emulateNetworkConditions",
                    json!({ "offline": false, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1 }),
                )
                .await?;
                page.send("Emulation.setUserAgentOverride", json!({ "userAgent": "" })).await?;
                done_steps.push("reset");
            }
            if let (Some(width), Some(height)) = (a.width, a.height) {
                page.send(
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": width, "height": height,
                        "deviceScaleFactor": a.device_scale_factor.unwrap_or(1.0),
                        "mobile": a.mobile.unwrap_or(false),
                    }),
                )
                .await?;
                done_steps.push("viewport");
            } else if a.width.is_some() || a.height.is_some() {
                bail!("set width and height together");
            }
            if let Some(rate) = a.cpu_throttle {
                page.send("Emulation.setCPUThrottlingRate", json!({ "rate": rate })).await?;
                done_steps.push("cpu");
            }
            if let Some(profile) = &a.network {
                // Throughput is in bytes per second.
                let conditions = match profile {
                    NetworkProfile::Offline => json!({ "offline": true, "latency": 0, "downloadThroughput": 0, "uploadThroughput": 0 }),
                    NetworkProfile::Slow3g => json!({ "offline": false, "latency": 2000, "downloadThroughput": 51200, "uploadThroughput": 51200 }),
                    NetworkProfile::Fast3g => json!({ "offline": false, "latency": 563, "downloadThroughput": 209715, "uploadThroughput": 96000 }),
                    NetworkProfile::None => json!({ "offline": false, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1 }),
                };
                page.send("Network.emulateNetworkConditions", conditions).await?;
                done_steps.push("network");
            }
            if let Some(ua) = &a.user_agent {
                page.send("Emulation.setUserAgentOverride", json!({ "userAgent": ua })).await?;
                done_steps.push("user agent");
            }
            if done_steps.is_empty() {
                bail!("nothing to change; pass at least one option");
            }
            Ok(vec![text(format!("applied: {}", done_steps.join(", ")))])
        }
        .await)
    }

    #[tool(
        description = "Send any Chrome DevTools Protocol command and return the raw JSON reply. Use it for domains the other tools do not cover, such as DOMDebugger, Audits, Memory or Tracing."
    )]
    async fn cdp(&self, Parameters(a): Parameters<CdpArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let params = a.params.unwrap_or_else(|| json!({}));
            let reply = if a.browser_level.unwrap_or(false) {
                self.browser.cdp().await?.send(&a.method, params, None).await?
            } else {
                self.page(&a.page).await?.send(&a.method, params).await?
            };
            Ok(vec![text(clip(&pretty(&reply), a.max_chars.unwrap_or(20000)))])
        }
        .await)
    }

    #[tool(
        description = "Click an element by CSS selector. It is scrolled into view and clicked at its centre with real mouse events. Refuses, and names the culprit, when another element such as a modal covers it. Acts on the live page. Waits for any navigation the click starts and reports an open dialog."
    )]
    async fn click(&self, Parameters(a): Parameters<ClickArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let (node, x, y) = input::locate(&page, &a.selector, a.force.unwrap_or(false)).await?;
            let label = input::describe(&page, node).await;
            let count = if a.double_click.unwrap_or(false) { 2 } else { 1 };
            let button = a.button.as_ref().unwrap_or(&MouseButton::Left).name();
            self.act(&page, input::click_point(&page, x, y, button, count))
                .await?;
            let note = self.settle(&page).await;
            Ok(vec![text(format!("clicked {label}{note}"))])
        }
        .await)
    }

    #[tool(
        description = "Click at viewport coordinates (CSS pixels from the top left). For canvases and anything a selector cannot reach."
    )]
    async fn click_at(
        &self,
        Parameters(a): Parameters<ClickAtArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let count = if a.double_click.unwrap_or(false) { 2 } else { 1 };
            let button = a.button.as_ref().unwrap_or(&MouseButton::Left).name();
            self.act(&page, input::click_point(&page, a.x, a.y, button, count))
                .await?;
            let note = self.settle(&page).await;
            Ok(vec![text(format!("clicked at ({}, {}){note}", a.x, a.y))])
        }
        .await)
    }

    #[tool(
        description = "Move the pointer over an element so hover menus and tooltips appear."
    )]
    async fn hover(&self, Parameters(a): Parameters<HoverArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let (node, x, y) = input::locate(&page, &a.selector, a.force.unwrap_or(false)).await?;
            let label = input::describe(&page, node).await;
            self.act(&page, input::move_to(&page, x, y)).await?;
            tokio::time::sleep(Duration::from_millis(150)).await;
            Ok(vec![text(format!("hovering over {label}"))])
        }
        .await)
    }

    #[tool(
        description = "Set the value of a text input, textarea, select (by option value or visible text) or contenteditable element, firing the input and change events so frameworks notice. Acts on the live page."
    )]
    async fn fill(&self, Parameters(a): Parameters<FillArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let node = page.query(&a.selector).await?;
            page.send("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": node }))
                .await
                .ok();
            let kind = input::fill(&page, node, &a.value).await?;
            let label = input::describe(&page, node).await;
            Ok(vec![text(format!("filled {label} ({kind})"))])
        }
        .await)
    }

    #[tool(
        description = "Fill several form fields in one call. Stops at the first field that fails and says how many were filled."
    )]
    async fn fill_form(
        &self,
        Parameters(a): Parameters<FillFormArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let total = a.fields.len();
            let mut lines = Vec::new();
            for (i, field) in a.fields.iter().enumerate() {
                let step = async {
                    let node = page.query(&field.selector).await?;
                    page.send("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": node }))
                        .await
                        .ok();
                    let kind = input::fill(&page, node, &field.value).await?;
                    let label = input::describe(&page, node).await;
                    Ok::<_, anyhow::Error>(format!("filled {label} ({kind})"))
                }
                .await;
                match step {
                    Ok(line) => lines.push(line),
                    Err(e) => bail!(
                        "field {} of {total} ({}): {e:#}\n{} filled before it",
                        i + 1,
                        field.selector,
                        lines.len()
                    ),
                }
            }
            Ok(vec![text(lines.join("\n"))])
        }
        .await)
    }

    #[tool(
        description = "Type text with real input events into an element (focused first when a selector is given) or into whatever has focus. Optionally replace the existing contents and press a key such as Enter afterwards. Acts on the live page."
    )]
    async fn type_text(
        &self,
        Parameters(a): Parameters<TypeTextArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let clear = a.clear.unwrap_or(false);
            let target = match &a.selector {
                Some(selector) => {
                    let node = self.focus_selector(&page, selector, clear).await?;
                    input::describe(&page, node).await
                }
                None if clear => bail!("clear needs a selector"),
                None => "the focused element".to_string(),
            };
            if clear {
                // The selection is active; typing replaces it. Delete first so an empty text clears too.
                self.act(&page, input::press(&page, "Delete")).await?;
            }
            self.act(&page, input::insert_text(&page, &a.text)).await?;
            if let Some(key) = &a.submit_key {
                self.act(&page, input::press(&page, key)).await?;
            }
            let note = self.settle(&page).await;
            Ok(vec![text(format!(
                "typed {} characters into {target}{note}",
                a.text.chars().count()
            ))])
        }
        .await)
    }

    #[tool(
        description = "Press a key or combination such as Enter, Tab, Escape, ArrowDown, F5, Control+A or Shift+Tab, with real key events. Optionally focus an element first. Acts on the live page."
    )]
    async fn press_key(
        &self,
        Parameters(a): Parameters<PressKeyArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            if let Some(selector) = &a.selector {
                self.focus_selector(&page, selector, false).await?;
            }
            self.act(&page, input::press(&page, &a.key)).await?;
            let note = self.settle(&page).await;
            Ok(vec![text(format!("pressed {}{note}", a.key))])
        }
        .await)
    }

    #[tool(
        description = "Drag one element onto another with a mouse press, glide and release. Works for pointer-driven widgets such as sliders and sortable lists. Chromium's native HTML5 drag and drop needs drag events that this does not send, so it will not trigger those."
    )]
    async fn drag(&self, Parameters(a): Parameters<DragArgs>) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let (from_node, fx, fy) = input::locate(&page, &a.from, false).await?;
            let (to_node, tx, ty) = input::locate(&page, &a.to, true).await?;
            let from_label = input::describe(&page, from_node).await;
            let to_label = input::describe(&page, to_node).await;
            self.act(&page, input::drag(&page, (fx, fy), (tx, ty))).await?;
            let note = self.settle(&page).await;
            Ok(vec![text(format!("dragged {from_label} onto {to_label}{note}"))])
        }
        .await)
    }

    #[tool(
        description = "Attach files from this machine to an input[type=file]. The page can read the files, so only use paths the user asked for."
    )]
    async fn upload_file(
        &self,
        Parameters(a): Parameters<UploadArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            if a.paths.is_empty() {
                bail!("give at least one path");
            }
            let mut files = Vec::new();
            for path in &a.paths {
                let full = std::fs::canonicalize(path)
                    .with_context(|| format!("cannot read {path:?}"))?;
                if !full.is_file() {
                    bail!("{path:?} is not a file");
                }
                files.push(full.to_string_lossy().into_owned());
            }
            let node = page.query(&a.selector).await?;
            page.send(
                "DOM.setFileInputFiles",
                json!({ "nodeId": node, "files": files }),
            )
            .await?;
            Ok(vec![text(format!(
                "attached {} file(s) to {}",
                files.len(),
                input::describe(&page, node).await
            ))])
        }
        .await)
    }

    #[tool(
        description = "Accept or dismiss the JavaScript dialog (alert, confirm, prompt, beforeunload) that is blocking a page. Input tools report when a dialog opens."
    )]
    async fn handle_dialog(
        &self,
        Parameters(a): Parameters<DialogArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            let dialog = self
                .open_dialog(&page)
                .context("no dialog is open on this page")?;
            let accept = matches!(a.action, DialogAction::Accept);
            let mut params = json!({ "accept": accept });
            if let Some(prompt) = &a.prompt_text {
                params["promptText"] = json!(prompt);
            }
            page.send("Page.handleJavaScriptDialog", params).await?;
            Ok(vec![text(format!(
                "{} the {} dialog: {:?}",
                if accept { "accepted" } else { "dismissed" },
                dialog.kind,
                dialog.message
            ))])
        }
        .await)
    }

    #[tool(
        description = "Wait until text appears in the page, an element matching a selector exists, or (with gone) either disappears. Polls every 200ms. Use it after a click or navigation that loads content."
    )]
    async fn wait_for(
        &self,
        Parameters(a): Parameters<WaitForArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            if a.text.is_none() && a.selector.is_none() {
                bail!("give text, a selector, or both");
            }
            let page = self.page(&a.page).await?;
            let gone = a.gone.unwrap_or(false);
            let limit = Duration::from_millis(a.timeout_ms.unwrap_or(10_000).min(60_000));
            let expression = format!(
                "(() => {{ const t = {}; const s = {}; return (t === null || document.body.innerText.includes(t)) && (s === null || document.querySelector(s) !== null); }})()",
                serde_json::to_string(&a.text)?,
                serde_json::to_string(&a.selector)?
            );
            let started = tokio::time::Instant::now();
            loop {
                if let Some(d) = self.open_dialog(&page) {
                    bail!("a {} dialog is open: {:?}; call handle_dialog", d.kind, d.message);
                }
                let present = tokio::time::timeout(
                    Duration::from_secs(2),
                    self.eval(&page, &expression, false),
                )
                .await
                .is_ok_and(|r| r.is_ok_and(|v| v["value"] == true));
                if present != gone {
                    return Ok(vec![text(format!(
                        "{} after {}ms",
                        if gone { "gone" } else { "found" },
                        started.elapsed().as_millis()
                    ))]);
                }
                if started.elapsed() >= limit {
                    bail!(
                        "timed out after {}ms waiting for {}{}",
                        limit.as_millis(),
                        if gone { "disappearance of " } else { "" },
                        [
                            a.text.as_ref().map(|t| format!("text {t:?}")),
                            a.selector.as_ref().map(|s| format!("selector {s:?}")),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" and ")
                    );
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        .await)
    }

    #[tool(
        description = "Scroll an element into view, or scroll the page by a number of pixels with the mouse wheel."
    )]
    async fn scroll(
        &self,
        Parameters(a): Parameters<ScrollArgs>,
    ) -> Result<CallToolResult, McpError> {
        done(async {
            let page = self.page(&a.page).await?;
            if let Some(selector) = &a.selector {
                let node = page.query(selector).await?;
                page.send("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": node }))
                    .await?;
                return Ok(vec![text(format!(
                    "scrolled {} into view",
                    input::describe(&page, node).await
                ))]);
            }
            let (dx, dy) = (a.delta_x.unwrap_or(0.0), a.delta_y.unwrap_or(0.0));
            if dx == 0.0 && dy == 0.0 {
                bail!("give a selector, or delta_x and delta_y");
            }
            let metrics = page.send("Page.getLayoutMetrics", json!({})).await?;
            let view = &metrics["cssVisualViewport"];
            let (cx, cy) = (
                view["clientWidth"].as_f64().unwrap_or(400.0) / 2.0,
                view["clientHeight"].as_f64().unwrap_or(300.0) / 2.0,
            );
            self.act(&page, input::wheel(&page, cx, cy, dx, dy)).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let position = self
                .eval(&page, "({x: Math.round(scrollX), y: Math.round(scrollY)})", false)
                .await
                .map(|r| r["value"].clone())
                .unwrap_or(Value::Null);
            Ok(vec![text(format!(
                "scrolled by ({dx}, {dy}); now at ({}, {})",
                position["x"], position["y"]
            ))])
        }
        .await)
    }
}

#[tool_handler]
impl ServerHandler for DevTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "devtools-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Browser DevTools over the Chrome DevTools Protocol: console, network, DOM, \
                 CSS, storage, performance, accessibility, screenshots, emulation and a raw \
                 CDP escape hatch. The browser starts on first use with its own profile. \
                 Every tool takes an optional `page`; call list_pages to see them."
                    .to_string(),
            )
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let service = DevTools::new(Browser::new(Config::from_env()))
        .serve(stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {e:?}"))?;
    service.waiting().await?;
    Ok(())
}
