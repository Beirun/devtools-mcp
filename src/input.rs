//! Pointer and keyboard input, and the element lookups they need.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::browser::Page;

/// Short description of `this`: tag, id, first class and a snippet of its text.
const DESCRIBE_FN: &str = r#"function () {
  const secret = this.type === 'password';
  const text = secret ? '' : (this.innerText || this.value || this.getAttribute('aria-label') || '')
    .trim().replace(/\s+/g, ' ').slice(0, 40);
  const cls = typeof this.className === 'string' && this.className.trim()
    ? '.' + this.className.trim().split(/\s+/)[0] : '';
  return this.tagName.toLowerCase() + (this.id ? '#' + this.id : '') + cls
    + (text ? ' "' + text + '"' : '');
}"#;

/// Returns null when `this` receives a click at (x, y), otherwise a
/// description of the element that would receive it instead.
const HIT_TEST_FN: &str = r#"function (x, y) {
  const top = document.elementFromPoint(x, y);
  if (!top) return 'nothing (the point is outside the viewport)';
  if (top === this || this.contains(top)) return null;
  const text = (top.innerText || top.getAttribute('aria-label') || '')
    .trim().replace(/\s+/g, ' ').slice(0, 40);
  const cls = typeof top.className === 'string' && top.className.trim()
    ? '.' + top.className.trim().split(/\s+/)[0] : '';
  return top.tagName.toLowerCase() + (top.id ? '#' + top.id : '') + cls
    + (text ? ' "' + text + '"' : '');
}"#;

/// Sets a form control's value the way a user would, so frameworks notice.
const FILL_FN: &str = r#"function (v) {
  const el = this;
  if (el.focus) el.focus();
  if (el.isContentEditable) {
    document.execCommand('selectAll', false);
    document.execCommand('insertText', false, v);
    return 'contenteditable';
  }
  const tag = el.tagName;
  if (tag === 'SELECT') {
    const options = [...el.options];
    const match = options.find(o => o.value === v)
      || options.find(o => o.label === v || o.text.trim() === v);
    if (!match) {
      throw new Error('no option ' + JSON.stringify(v) + '; options are: '
        + options.map(o => JSON.stringify(o.text.trim())).join(', '));
    }
    el.value = match.value;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return 'select';
  }
  if (tag === 'INPUT' && ['checkbox', 'radio', 'file', 'button', 'submit', 'image', 'reset'].includes(el.type)) {
    throw new Error('cannot fill an input of type ' + el.type
      + (el.type === 'file' ? '; use upload_file' : '; use click'));
  }
  if (tag !== 'INPUT' && tag !== 'TEXTAREA') {
    throw new Error('a ' + tag.toLowerCase() + ' element cannot be filled');
  }
  const proto = tag === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
  return tag.toLowerCase();
}"#;

const SELECT_ALL_FN: &str = r#"function () {
  this.focus();
  if (typeof this.select === 'function') this.select();
  else document.execCommand('selectAll', false);
}"#;

/// Resolve a DOM node id to a remote object id.
async fn object_id(page: &Page, node: i64) -> Result<String> {
    let reply = page.send("DOM.resolveNode", json!({ "nodeId": node })).await?;
    reply["object"]["objectId"]
        .as_str()
        .map(str::to_string)
        .context("the element has no script object")
}

/// Call a function with `this` set to the node and return its value.
pub async fn call_on(page: &Page, node: i64, function: &str, args: Vec<Value>) -> Result<Value> {
    let reply = page
        .send(
            "Runtime.callFunctionOn",
            json!({
                "objectId": object_id(page, node).await?,
                "functionDeclaration": function,
                "arguments": args.into_iter().map(|v| json!({ "value": v })).collect::<Vec<_>>(),
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )
        .await?;
    if let Some(details) = reply.get("exceptionDetails") {
        let text = details["exception"]["description"]
            .as_str()
            .or_else(|| details["text"].as_str())
            .unwrap_or("script error");
        bail!("{}", text.lines().next().unwrap_or(text));
    }
    Ok(reply["result"]["value"].clone())
}

pub async fn describe(page: &Page, node: i64) -> String {
    call_on(page, node, DESCRIBE_FN, vec![])
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "element".to_string())
}

/// Scroll an element into view and return the centre of its box in viewport
/// coordinates, refusing when something else covers that point.
pub async fn locate(page: &Page, selector: &str, force: bool) -> Result<(i64, f64, f64)> {
    let node = page.query(selector).await?;
    page.send("DOM.scrollIntoViewIfNeeded", json!({ "nodeId": node }))
        .await
        .ok();
    let (x, y) = center(page, node, selector).await?;
    if !force {
        if let Some(cover) = call_on(page, node, HIT_TEST_FN, vec![json!(x), json!(y)])
            .await?
            .as_str()
        {
            bail!(
                "{selector:?} is covered by {cover} at ({x:.0}, {y:.0}); close the overlay or scroll it away, or set force to click anyway"
            );
        }
    }
    Ok((node, x, y))
}

async fn center(page: &Page, node: i64, selector: &str) -> Result<(f64, f64)> {
    let model = page
        .send("DOM.getBoxModel", json!({ "nodeId": node }))
        .await
        .with_context(|| format!("{selector:?} has no box on screen"))?;
    let quad: Vec<f64> = model["model"]["content"]
        .as_array()
        .context("the element has no box")?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if quad.len() < 8 {
        bail!("{selector:?} has no box on screen");
    }
    let x = quad.iter().step_by(2).sum::<f64>() / 4.0;
    let y = quad.iter().skip(1).step_by(2).sum::<f64>() / 4.0;
    Ok((x, y))
}

async fn mouse(page: &Page, kind: &str, x: f64, y: f64, button: &str, count: i64) -> Result<()> {
    let buttons = if kind == "mousePressed" {
        match button {
            "left" => 1,
            "right" => 2,
            "middle" => 4,
            _ => 0,
        }
    } else {
        0
    };
    page.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": kind, "x": x, "y": y, "button": button,
            "buttons": buttons, "clickCount": count,
        }),
    )
    .await?;
    Ok(())
}

pub async fn move_to(page: &Page, x: f64, y: f64) -> Result<()> {
    mouse(page, "mouseMoved", x, y, "none", 0).await
}

/// Click at a point: move there, then press and release `count` times.
pub async fn click_point(page: &Page, x: f64, y: f64, button: &str, count: i64) -> Result<()> {
    move_to(page, x, y).await?;
    for n in 1..=count {
        mouse(page, "mousePressed", x, y, button, n).await?;
        mouse(page, "mouseReleased", x, y, button, n).await?;
    }
    Ok(())
}

/// Press at one point, glide to another, release.
pub async fn drag(page: &Page, from: (f64, f64), to: (f64, f64)) -> Result<()> {
    move_to(page, from.0, from.1).await?;
    mouse(page, "mousePressed", from.0, from.1, "left", 1).await?;
    const STEPS: i32 = 10;
    for i in 1..=STEPS {
        let t = f64::from(i) / f64::from(STEPS);
        let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        page.send(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y, "button": "left", "buttons": 1 }),
        )
        .await?;
    }
    mouse(page, "mouseReleased", to.0, to.1, "left", 1).await
}

pub async fn wheel(page: &Page, x: f64, y: f64, dx: f64, dy: f64) -> Result<()> {
    page.send(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy }),
    )
    .await?;
    Ok(())
}

/// Fill a form control, returning what kind of control it was.
pub async fn fill(page: &Page, node: i64, value: &str) -> Result<String> {
    let kind = call_on(page, node, FILL_FN, vec![json!(value)]).await?;
    Ok(kind.as_str().unwrap_or("field").to_string())
}

/// Focus an element, optionally selecting its current contents so typing replaces them.
pub async fn focus(page: &Page, node: i64, select_all: bool) -> Result<()> {
    if select_all {
        call_on(page, node, SELECT_ALL_FN, vec![]).await?;
    } else {
        page.send("DOM.focus", json!({ "nodeId": node })).await?;
    }
    Ok(())
}

pub async fn insert_text(page: &Page, text: &str) -> Result<()> {
    page.send("Input.insertText", json!({ "text": text })).await?;
    Ok(())
}

// ------------------------------------------------------------------- keys

const ALT: i64 = 1;
const CONTROL: i64 = 2;
const META: i64 = 4;
const SHIFT: i64 = 8;

struct Key {
    key: String,
    code: String,
    vk: i64,
    text: Option<String>,
}

struct Modifier {
    flag: i64,
    key: &'static str,
    code: &'static str,
    vk: i64,
}

fn modifier(name: &str) -> Option<Modifier> {
    let (flag, key, code, vk) = match name.to_ascii_lowercase().as_str() {
        "control" | "ctrl" => (CONTROL, "Control", "ControlLeft", 17),
        "shift" => (SHIFT, "Shift", "ShiftLeft", 16),
        "alt" | "option" => (ALT, "Alt", "AltLeft", 18),
        "meta" | "cmd" | "command" | "super" | "win" => (META, "Meta", "MetaLeft", 91),
        _ => return None,
    };
    Some(Modifier { flag, key, code, vk })
}

fn named_key(name: &str) -> Option<Key> {
    let lower = name.to_ascii_lowercase();
    let (key, code, vk, text): (&str, &str, i64, Option<&str>) = match lower.as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
        "tab" => ("Tab", "Tab", 9, None),
        "escape" | "esc" => ("Escape", "Escape", 27, None),
        "backspace" => ("Backspace", "Backspace", 8, None),
        "delete" | "del" => ("Delete", "Delete", 46, None),
        "insert" => ("Insert", "Insert", 45, None),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
        "home" => ("Home", "Home", 36, None),
        "end" => ("End", "End", 35, None),
        "pageup" => ("PageUp", "PageUp", 33, None),
        "pagedown" => ("PageDown", "PageDown", 34, None),
        "space" => (" ", "Space", 32, Some(" ")),
        _ => {
            let n = lower.strip_prefix('f')?.parse::<i64>().ok()?;
            if !(1..=12).contains(&n) {
                return None;
            }
            return Some(Key {
                key: format!("F{n}"),
                code: format!("F{n}"),
                vk: 111 + n,
                text: None,
            });
        }
    };
    Some(Key {
        key: key.into(),
        code: code.into(),
        vk,
        text: text.map(str::to_string),
    })
}

fn char_key(c: char, shift: bool) -> Key {
    if c.is_ascii_alphabetic() {
        let upper = c.to_ascii_uppercase();
        // A real keyboard reports the lowercase letter unless Shift is held.
        let shown = if shift { upper } else { c.to_ascii_lowercase() };
        Key {
            key: shown.to_string(),
            code: format!("Key{upper}"),
            vk: upper as i64,
            text: Some(shown.to_string()),
        }
    } else if c.is_ascii_digit() {
        Key {
            key: c.to_string(),
            code: format!("Digit{c}"),
            vk: c as i64,
            text: Some(c.to_string()),
        }
    } else {
        Key {
            key: c.to_string(),
            code: String::new(),
            vk: 0,
            text: Some(c.to_string()),
        }
    }
}

/// Split "Control+Shift+A" into modifiers and the final key. A trailing "+"
/// is the plus key itself.
fn split_combo(spec: &str) -> Result<(Vec<Modifier>, &str)> {
    let (mods, last) = if spec == "+" {
        ("", "+")
    } else if let Some(rest) = spec.strip_suffix('+') {
        (rest, "+")
    } else {
        spec.rsplit_once('+').unwrap_or(("", spec))
    };
    let mut parsed = Vec::new();
    for name in mods.split('+').filter(|m| !m.is_empty()) {
        parsed.push(modifier(name).ok_or_else(|| {
            anyhow!("unknown modifier {name:?}; use Control, Shift, Alt or Meta")
        })?);
    }
    Ok((parsed, last))
}

/// Editing commands that Chromium only runs when asked for them explicitly.
fn editing_commands(key: &str, flags: i64) -> Vec<&'static str> {
    if flags & (CONTROL | META) == 0 || flags & ALT != 0 {
        return vec![];
    }
    match key.to_ascii_lowercase().as_str() {
        "a" => vec!["selectAll"],
        "c" => vec!["copy"],
        "v" => vec!["paste"],
        "x" => vec!["cut"],
        "z" if flags & SHIFT != 0 => vec!["redo"],
        "z" => vec!["undo"],
        "y" => vec!["redo"],
        _ => vec![],
    }
}

/// Press and release a key or combination such as `Enter`, `Control+A` or `Shift+Tab`.
pub async fn press(page: &Page, spec: &str) -> Result<()> {
    let (mods, last) = split_combo(spec)?;
    let shift = mods.iter().any(|m| m.flag == SHIFT);
    let key = match named_key(last) {
        Some(k) => k,
        None if last.chars().count() == 1 => char_key(last.chars().next().unwrap(), shift),
        None => bail!(
            "unknown key {last:?}; use a name such as Enter, Tab, Escape, ArrowDown, F5, or a single character"
        ),
    };

    let mut flags = 0;
    for m in &mods {
        flags |= m.flag;
        send_key(page, "rawKeyDown", m.key, m.code, m.vk, flags, None, &[]).await?;
    }
    let printable = key.text.is_some() && flags & (ALT | CONTROL | META) == 0;
    let commands = editing_commands(&key.key, flags);
    send_key(
        page,
        if printable { "keyDown" } else { "rawKeyDown" },
        &key.key,
        &key.code,
        key.vk,
        flags,
        if printable { key.text.as_deref() } else { None },
        &commands,
    )
    .await?;
    send_key(page, "keyUp", &key.key, &key.code, key.vk, flags, None, &[]).await?;
    for m in mods.iter().rev() {
        flags &= !m.flag;
        send_key(page, "keyUp", m.key, m.code, m.vk, flags, None, &[]).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn send_key(
    page: &Page,
    kind: &str,
    key: &str,
    code: &str,
    vk: i64,
    modifiers: i64,
    text: Option<&str>,
    commands: &[&str],
) -> Result<()> {
    let mut params = json!({
        "type": kind, "key": key, "code": code, "modifiers": modifiers,
        "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk,
    });
    if let Some(text) = text {
        params["text"] = json!(text);
        params["unmodifiedText"] = json!(text);
    }
    if !commands.is_empty() {
        params["commands"] = json!(commands);
    }
    page.send("Input.dispatchKeyEvent", params).await?;
    Ok(())
}
