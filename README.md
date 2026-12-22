# devtools-mcp

An MCP server that gives an agent the browser's DevTools. It talks to any Chromium-based browser (Chrome, Chromium, Brave, Edge) over the Chrome DevTools Protocol, so the agent can read the console and network panels, inspect the DOM and CSS, take screenshots, run JavaScript in a page, click, type and fill in forms, and throttle or resize the browser to test conditions.

It is written in Rust on the official SDK, [rmcp](https://github.com/modelcontextprotocol/rust-sdk). The only network code besides the SDK is a small WebSocket client in `src/cdp.rs`. The server speaks MCP over stdio, so any MCP client can run it.

## Contents

- [What it can do](#what-it-can-do)
- [Requirements](#requirements)
- [Installation](#installation)
- [Browser setup](#browser-setup)
- [Registering the server](#registering-the-server)
- [Configuration](#configuration)
- [Tool reference](#tool-reference)
- [Example prompts](#example-prompts)
- [How it works](#how-it-works)
- [Security](#security)
- [Troubleshooting](#troubleshooting)
- [Limitations](#limitations)
- [Development](#development)

## What it can do

| Area | Tools |
| --- | --- |
| Tabs | `list_pages`, `select_page`, `new_page`, `close_page` |
| Navigation | `navigate` (load a URL, reload, back, forward) |
| Console panel | `console`, `evaluate` |
| Network panel | `network`, `network_request` |
| Elements panel | `dom`, `styles`, `accessibility` |
| Application panel | `storage` (localStorage, sessionStorage, cookies) |
| Performance | `performance` |
| Rendering | `screenshot`, `emulate` |
| Interaction | `click`, `click_at`, `hover`, `fill`, `fill_form`, `type_text`, `press_key`, `drag`, `upload_file`, `handle_dialog`, `scroll`, `wait_for` |
| Everything else | `cdp`, which sends any raw protocol command |

## Requirements

- Linux, macOS or Windows 10 and 11. It has only been run on Linux. The Windows build compiles, but I have not run it on Windows. macOS should work, but I have not tried it, and automatic browser detection does not look inside `/Applications`, so set `DEVTOOLS_MCP_BROWSER` there.
- Rust 1.89 or newer. The crate uses the 2024 edition, and one dependency needs 1.89. Install Rust with [rustup](https://rustup.rs). On Windows, Rust's default toolchain also needs the Visual Studio Build Tools with the "Desktop development with C++" workload.
- A Chromium-based browser that you can start with `--remote-debugging-port`. Firefox does not speak the DevTools Protocol and is not supported.
- An MCP client such as Claude Code.

## Installation

Clone the repository and build a release binary:

```sh
git clone https://github.com/Beirun/devtools-mcp.git
cd devtools-mcp
cargo build --release
```

The binary is `target/release/devtools-mcp`, or `target\release\devtools-mcp.exe` on Windows. The same commands work in PowerShell. To put it on your `PATH` instead, run `cargo install --path .`, which installs it to `~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows).

Running the binary by hand does nothing visible. It waits for an MCP client to talk to it over stdin, so register it with a client as described below.

## Browser setup

The server attaches to a browser that is listening on `127.0.0.1:9222`, so start your browser with `--remote-debugging-port=9222`:

```sh
google-chrome-stable --remote-debugging-port=9222 --user-data-dir="$HOME/.config/chrome-debug"
chromium --remote-debugging-port=9222 --user-data-dir="$HOME/.config/chromium-debug"
brave --remote-debugging-port=9222 --user-data-dir="$HOME/.config/brave-debug"
helium-browser --remote-debugging-port=9222
```

On Windows, in PowerShell:

```powershell
& "C:\Program Files\Google\Chrome\Application\chrome.exe" --remote-debugging-port=9222 --user-data-dir="$env:LOCALAPPDATA\chrome-debug"
& "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --remote-debugging-port=9222 --user-data-dir="$env:LOCALAPPDATA\edge-debug"
```

Chrome 136 and later ignore the flag when it points at the default profile directory, so Chrome needs its own `--user-data-dir`. That profile starts without your usual logins and extensions. Other builds may honour the flag on their default profile. To check a browser, start it with the flag and open `http://127.0.0.1:9222/json/version`. If that returns JSON, the server can attach.

To avoid typing the flag every time, put it wherever your browser reads its startup flags. Many Linux packages read a `*-flags.conf` file in `~/.config`, such as `chrome-flags.conf` or `chromium-flags.conf`. A desktop entry or shell alias also works. On Windows, add the flag to the end of the Target field in the browser's shortcut properties.

### Letting the server start the browser

If nothing is listening on the port, the server starts a browser with the port flag. It uses the command in `DEVTOOLS_MCP_BROWSER` if you set it, such as `google-chrome-stable`. Otherwise it takes the first of these found on your `PATH`: `google-chrome-stable`, `google-chrome`, `chromium`, `chromium-browser`, `brave`, `brave-browser`, `microsoft-edge-stable`, `helium-browser`. On Windows the names are `chrome`, `msedge`, `brave`, `chromium` and `helium-browser`, and the server then also checks the usual install folders for Chrome, Edge, Brave and Chromium under `Program Files`, `Program Files (x86)` and `%LOCALAPPDATA%`. This only works if the browser is not already running. A browser that is already running without the flag will receive the launch as a request to open a new window, and the debugging port never appears. Quit the browser fully and try again.

By default the server launches the browser on its default profile. Set `DEVTOOLS_MCP_PROFILE` to a directory to use a separate profile. The server then passes `--user-data-dir` with that directory, which Chrome 136 and later need.

## Registering the server

### Claude Code

```sh
claude mcp add -s user devtools -- "$PWD/target/release/devtools-mcp"
```

`-s user` makes the server available in every project. To pass settings, add `-e` options before the `--`:

```sh
claude mcp add -s user devtools \
  -e DEVTOOLS_MCP_BROWSER=google-chrome-stable \
  -e DEVTOOLS_MCP_PROFILE="$HOME/.config/chrome-debug" \
  -- "$PWD/target/release/devtools-mcp"
```

On Windows, in PowerShell:

```powershell
claude mcp add -s user devtools `
  -e DEVTOOLS_MCP_BROWSER=chrome `
  -e DEVTOOLS_MCP_PROFILE="$env:LOCALAPPDATA\chrome-debug" `
  -- "$PWD\target\release\devtools-mcp.exe"
```

Restart Claude Code or open `/mcp` to see the server connect. A quick check is to ask "list my browser pages", which should call `list_pages`.

### Other MCP clients

Any client that can run a stdio server works. Most take a JSON entry like this:

```json
{
  "mcpServers": {
    "devtools": {
      "command": "/absolute/path/to/devtools-mcp",
      "env": {
        "DEVTOOLS_MCP_URL": "127.0.0.1:9222"
      }
    }
  }
}
```

On Windows, write the path with forward slashes or doubled backslashes, for example `"C:/tools/devtools-mcp.exe"`.

### Trying it without a client

The MCP Inspector lets you call the tools from a web page:

```sh
npx @modelcontextprotocol/inspector ./target/release/devtools-mcp
```

On Windows, point it at `.\target\release\devtools-mcp.exe`.

## Configuration

All settings are environment variables. Every one is optional.

| Variable | Default | Meaning |
| --- | --- | --- |
| `DEVTOOLS_MCP_URL` | `127.0.0.1:9222` | The browser's DevTools endpoint as `host:port`. A leading `http://` is accepted. |
| `DEVTOOLS_MCP_BROWSER` | unset | The command used to start a browser when none is listening. When unset, the server uses the first common browser it finds on `PATH`. |
| `DEVTOOLS_MCP_PROFILE` | unset | A profile directory. When set, a browser started by the server uses it through `--user-data-dir`. When unset, the browser uses its default profile. |
| `DEVTOOLS_MCP_HEADLESS` | unset | Set to `1` to start the browser with `--headless=new` |
| `DEVTOOLS_MCP_LAUNCH` | on | Set to `0` so the server never starts a browser and only attaches |
| `RUST_LOG` | unset | Log filter. `devtools_mcp=debug` shows connection problems on stderr. |

## Tool reference

Every tool except `list_pages` and `select_page` takes an optional `page`. It is either the index shown by `list_pages` or a prefix of the page's target id. Without it, the tool uses the page chosen with `select_page`, or the first page if none was chosen. Pages are tabs only. Extensions and service workers are not listed.

### Tabs and navigation

| Tool | Parameters | Result |
| --- | --- | --- |
| `list_pages` | none | One line per tab: index, title, URL and a short id. A `*` marks the default page. Starts the browser if none is running. |
| `select_page` | `page` (required) | Makes a page the default for later calls. It does not bring the tab to the front. |
| `new_page` | `url` | Opens a tab, selects it, and waits for it to load. |
| `close_page` | `page` | Closes the tab. |
| `navigate` | `url`, `action` (`reload`, `back` or `forward`), `ignore_cache`, `page` | Loads the URL or performs the action, waits up to 15 seconds for the `load` event, then returns the title and URL. `url` wins over `action`. |

### Console

| Tool | Parameters | Result |
| --- | --- | --- |
| `evaluate` | `expression` (required), `await_promise` (default true), `page` | Runs JavaScript in the page like the console. Top-level `await` works and `let` or `const` can be redeclared. Objects come back as JSON. Values that cannot be serialized, such as DOM nodes, come back as a description. Output is capped at 30,000 characters. |
| `console` | `level`, `limit` (default 50), `clear`, `page` | Console calls, uncaught exceptions and browser log entries (CSP, CORS, deprecations), newest last. `level` is one of `log`, `info`, `warning`, `error`, `debug` or `exception`, and `error` also matches exceptions. Each page keeps its latest 1,000 entries. |

### Network

| Tool | Parameters | Result |
| --- | --- | --- |
| `network` | `url_contains`, `resource_type`, `failed_only`, `limit` (default 50), `clear`, `page` | One line per request: id, status, method, type, time, size and URL. `resource_type` is a DevTools type such as `Document`, `XHR`, `Fetch`, `Script`, `Stylesheet` or `Image`. `failed_only` keeps failed requests and HTTP 400 and above. Each page keeps its latest 500 requests. |
| `network_request` | `id` (required), `max_chars` (default 20,000), `page` | Request and response headers, the request body, and the response body for one request id from `network`. Binary bodies are reported by size, not shown. |

### Elements

| Tool | Parameters | Result |
| --- | --- | --- |
| `dom` | `selector` (default `html`), `max_chars` (default 20,000), `page` | Outer HTML of the first matching element, read from the live DOM after scripts have run. |
| `styles` | `selector` (required), `properties`, `include_user_agent`, `page` | The CSS rules that match an element, strongest first, with inline styles on top. Give `properties` (for example `["display", "color"]`) to add computed values. Browser default rules are hidden unless `include_user_agent` is true. |
| `accessibility` | `page` | The accessibility tree as an indented list of roles, names and values. Ignored nodes and anonymous generic nodes are skipped. Output stops at 500 nodes. |

### Storage and performance

| Tool | Parameters | Result |
| --- | --- | --- |
| `storage` | `kind` (required: `local`, `session` or `cookies`), `page` | The page's localStorage or sessionStorage as JSON, or its cookies with domain, path and flags. |
| `performance` | `page` | DevTools metrics (heap size, DOM nodes, listeners, script and layout time) with zero values left out, plus navigation and paint timing. |

### Rendering

| Tool | Parameters | Result |
| --- | --- | --- |
| `screenshot` | `selector`, `full_page`, `format` (`png` or `jpeg`), `quality` (default 80), `page` | An image of the viewport, the whole scrollable page, or one element. |
| `emulate` | `width` and `height` (set together), `device_scale_factor`, `mobile`, `cpu_throttle`, `network`, `user_agent`, `reset`, `page` | Applies overrides. `cpu_throttle` is a slowdown factor, where 1 is normal and 4 is four times slower. `network` is `offline`, `slow-3g`, `fast-3g` or `none`. `reset` clears every override first. Overrides last until reset or until the tab closes. |

### Interaction

These tools send real input events through the DevTools `Input` domain, so pages see them as a user's clicks and keystrokes. They act on the live page, and in a logged-in session they can submit forms and trigger purchases. Elements are found with CSS selectors. Clicks and hovers scroll the element into view first.

| Tool | Parameters | Result |
| --- | --- | --- |
| `click` | `selector` (required), `double_click`, `button` (`left`, `right` or `middle`), `force`, `page` | Clicks the centre of an element. If another element, such as a modal, covers that point, it refuses and names the covering element. `force` clicks anyway. Afterwards it waits for any navigation the click started, up to 10 seconds. |
| `click_at` | `x`, `y` (required, CSS pixels from the top left of the viewport), `double_click`, `button`, `page` | Clicks a point. For canvases and anything a selector cannot reach. |
| `hover` | `selector` (required), `force`, `page` | Moves the pointer over an element so menus and tooltips appear. |
| `fill` | `selector` (required), `value` (required), `page` | Sets a text input, textarea, select or contenteditable element and fires the `input` and `change` events, so framework-controlled fields update. For a select, `value` is an option's value or its visible text. Checkboxes and file inputs are refused, with a hint to use `click` or `upload_file`. Password fields are never echoed back in the result. |
| `fill_form` | `fields` (required, a list of `selector` and `value`), `page` | Fills several fields in order. It stops at the first failure and says how many were filled before it. |
| `type_text` | `text` (required), `selector`, `clear`, `submit_key`, `page` | Types text with real input events into an element, or into whatever has focus when no selector is given. `clear` replaces the existing contents. `submit_key`, for example `Enter`, is pressed afterwards. |
| `press_key` | `key` (required), `selector`, `page` | Presses a key or combination: `Enter`, `Tab`, `Escape`, the arrow keys, `Home`, `End`, `PageUp`, `PageDown`, `Delete`, `Backspace`, `F1` to `F12`, a single character, or a combination such as `Control+A`, `Shift+Tab` or `Control+Shift+R`. `Control+A`, `C`, `V`, `X`, `Z` and `Y` also run their editing commands. |
| `drag` | `from`, `to` (required selectors), `page` | Presses on one element, glides to another and releases, with real mouse events. |
| `upload_file` | `selector` (required, an `input[type=file]`), `paths` (required), `page` | Attaches files from this machine. The paths must exist. |
| `handle_dialog` | `action` (required, `accept` or `dismiss`), `prompt_text`, `page` | Answers the `alert`, `confirm`, `prompt` or `beforeunload` dialog that is blocking the page. |
| `scroll` | `selector`, `delta_x`, `delta_y`, `page` | Scrolls an element into view, or scrolls the page with the mouse wheel by the given pixels. |
| `wait_for` | `text`, `selector`, `gone`, `timeout_ms` (default 10,000, at most 60,000), `page` | Polls every 200 ms until the text appears in the page, the selector matches an element, or, with `gone`, until they disappear. Fails on timeout. |

A JavaScript dialog freezes its page until someone answers it. When a click, key press or typed text opens one, the tool reports it, and the next step is `handle_dialog`.

### Raw protocol access

| Tool | Parameters | Result |
| --- | --- | --- |
| `cdp` | `method` (required), `params`, `browser_level`, `max_chars` (default 20,000), `page` | Sends any [DevTools Protocol](https://chromedevtools.github.io/devtools-protocol/) command and returns the JSON reply. Set `browser_level` for `Browser.*` and `Target.*` methods, which go to the browser instead of a page. |

The `cdp` tool is the way to do anything the other tools do not cover, such as the DOMDebugger, Audits, Memory and Tracing domains.

## Example prompts

- "List my open tabs and tell me which one is the staging site."
- "Reload the page and show me any console errors."
- "Which requests on this page failed, and what did the server send back?"
- "Why is the heading on this page red? Show me the CSS rules."
- "Take a screenshot of the checkout form."
- "Throttle the network to slow 3G and check how long the page takes to load."
- "Resize to a phone viewport and screenshot the navigation menu."
- "Which images on this page are missing alt text?"
- "Fill in the sign-up form with test data, submit it, and tell me what the page says afterwards."
- "Click Add to cart, wait for the cart count to change, and screenshot the result."
- "Click the menu button. If nothing happens, tell me what is covering it."

## How it works

The server is an MCP server over stdio, built with `#[tool_router]` from rmcp. On the first tool call it asks `http://<endpoint>/json/version` for the browser's WebSocket address and opens one connection to the browser. If nothing answers and launching is allowed, it starts the browser first.

Each tab is attached with `Target.attachToTarget` in flat mode, so every command carries a session id over the single connection. The server enables the Runtime, Log, Network, Page and DOM domains on the tab and keeps a rolling record of its console entries and network requests. Tools read from that record or send fresh protocol commands. The interaction tools send mouse and key events through the `Input` domain, and the server also tracks the page's JavaScript dialogs, because an open dialog blocks every other command until it is answered.

Commands time out after 30 seconds. Capture for a tab begins the first time any tool touches it. The browser replays console messages that already exist, but requests made before that moment are not recorded. Call `list_pages` and `select_page` early, then do whatever you want observed.

The server never closes the browser it started. The browser runs in its own process group and keeps running after the server exits, and the next session reconnects to it.

## Security

The debugging port gives every program on your machine full control of the browser: every tab, every logged-in session, every cookie. It listens on localhost only, but that is still a large amount of access, so consider these points.

- Open the port only when you want to use the tools. Starting the browser by hand with the flag is safer than adding it to a permanent flags file.
- Tools act on live tabs. `navigate`, `evaluate`, `emulate`, `cdp` and every interaction tool can change pages and trigger actions in your logged-in sessions, such as sending a message or placing an order.
- `upload_file` hands local files to a web page. Only attach paths you chose.
- Use a separate browser profile for work that does not need your accounts.
- Review which MCP tool calls your client approves automatically.

## Troubleshooting

**"nothing answered on 127.0.0.1:9222 within 15s".** The browser was probably already running without the debugging flag, so the launch only opened a new window. Quit the browser completely, including background processes, and start it with `--remote-debugging-port=9222`. On Windows, Chrome and Edge often keep running in the system tray after you close the window. End them in Task Manager first.

**The port never opens with Chrome.** Chrome 136 and later ignore the flag on the default profile. Add `--user-data-dir` with a new directory.

**"no browser is listening" and no browser starts.** `DEVTOOLS_MCP_LAUNCH=0` is set. Remove it, or start the browser yourself with the flag.

**"no Chromium-based browser found".** None of the commands listed under [Letting the server start the browser](#letting-the-server-start-the-browser) exists on your `PATH`, or in the install folders on Windows. Set `DEVTOOLS_MCP_BROWSER` to your browser's command or full path.

**Another program already uses port 9222.** Choose a different port, start the browser with that port, and set `DEVTOOLS_MCP_URL` to match.

**Console errors named `ERR_BLOCKED_BY_CLIENT`.** A content blocker in the browser stopped a request, usually analytics. The page did not fail.

**The console or network list is empty.** Capture starts when a tool first uses the page, so earlier requests are not recorded. Reload the page with `navigate`, then read again.

**Connection problems you cannot explain.** Run with `RUST_LOG=devtools_mcp=debug` and read the server's stderr.

## Limitations

- Chromium-based browsers only.
- The Windows build has been cross-compiled from Linux but never run on Windows.
- `dom`, `styles`, `screenshot` and the interaction tools select elements with `querySelector` on the top-level document. They do not reach into iframes or shadow roots. Use `evaluate`, or `click_at` with coordinates, for those.
- `drag` uses mouse events. Chromium's native HTML5 drag and drop needs drag events that it does not send, so it will not trigger `draggable` elements that listen for `dragstart` and `drop`.
- Interaction tools are addressed by CSS selector. There is no snapshot of numbered elements to pick from.
- Only tabs are exposed. Extension pages and service workers are not.
- Network capture covers requests made after attaching to a tab.

## Development

```sh
cargo build            # debug build
cargo build --release  # release build
```

The code is in three files. `src/cdp.rs` is the protocol client. `src/browser.rs` finds or starts the browser, attaches to tabs, and records console and network events. `src/main.rs` defines the tools.

To exercise a change without an MCP client, use the MCP Inspector command from the installation section against your debug binary, or write a small script that sends JSON-RPC messages to the binary's stdin.
