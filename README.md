# devtools-mcp

An MCP server that gives an agent the browser's DevTools. It talks to any Chromium-based browser (Chrome, Chromium, Brave, Edge) over the Chrome DevTools Protocol and is built on the official Rust SDK, [rmcp](https://github.com/modelcontextprotocol/rust-sdk). The only network code is a small WebSocket client in `src/cdp.rs`.

## Tools

| Tool | What it does |
| --- | --- |
| `list_pages`, `select_page`, `new_page`, `close_page` | Manage tabs |
| `navigate` | Load a URL, reload, back, forward; waits for `load` |
| `evaluate` | Run JavaScript like the console (top-level await works) |
| `console` | `console.*` calls, uncaught exceptions, browser log entries |
| `network`, `network_request` | The request list, then headers and bodies for one request |
| `dom` | Outer HTML of an element from the live DOM |
| `styles` | Matched CSS rules and computed values for an element |
| `screenshot` | Viewport, full page or one element |
| `storage` | localStorage, sessionStorage, cookies |
| `performance` | DevTools metrics plus navigation and paint timing |
| `accessibility` | The accessibility tree |
| `emulate` | Viewport, pixel ratio, mobile, CPU and network throttling, user agent |
| `cdp` | Any raw protocol command, for everything else |

Every tool takes an optional `page` (an index from `list_pages` or an id prefix). Console and network capture start the first time a page is used by any tool, so call `list_pages` or `select_page` before the page does anything you want to see.

## Browser

Any Chromium-based browser works, because they all speak the DevTools Protocol. Firefox does not, and is not supported. I have only tested it against one Chromium-based browser.

The server attaches to a browser listening on `127.0.0.1:9222`, so start your browser with `--remote-debugging-port=9222`:

```sh
google-chrome-stable --remote-debugging-port=9222 --user-data-dir="$HOME/.config/chrome-debug"
chromium --remote-debugging-port=9222 --user-data-dir="$HOME/.config/chromium-debug"
brave --remote-debugging-port=9222 --user-data-dir="$HOME/.config/brave-debug"
helium-browser --remote-debugging-port=9222
```

Chrome 136 and later ignore the flag when it points at the default profile directory, so Chrome needs its own `--user-data-dir`. That profile starts without your usual logins and extensions. Other builds may honour the flag on their default profile. To check a browser, start it with the flag and open `http://127.0.0.1:9222/json/version`. If that returns JSON, the server can attach.

To avoid typing the flag, put it wherever your browser reads its startup flags. Many Linux packages read a `*-flags.conf` file in `~/.config`, such as `chrome-flags.conf` or `chromium-flags.conf`. A desktop entry or shell alias also works.

If nothing is listening, the server starts the browser named in `DEVTOOLS_MCP_BROWSER` with the port flag, so set it to your browser's command, such as `google-chrome-stable`. If that browser is already running without the flag, the launch just opens a window in that process and the port never appears. Quit the browser fully and start it again.

The port gives every local process full control of the browser, tabs and logins included. It listens on localhost only.

Set `DEVTOOLS_MCP_PROFILE` to a directory to use a separate profile. The server then starts its own browser instance there with that `--user-data-dir`.

| Variable | Default |
| --- | --- |
| `DEVTOOLS_MCP_URL` | `127.0.0.1:9222` |
| `DEVTOOLS_MCP_BROWSER` | the command used to start a browser when none is listening |
| `DEVTOOLS_MCP_PROFILE` | unset, so the browser's default profile |
| `DEVTOOLS_MCP_HEADLESS` | unset; `1` starts the browser headless |
| `DEVTOOLS_MCP_LAUNCH` | on; `0` never starts a browser |

## Build and register

```sh
cargo build --release
claude mcp add -s user devtools -- "$PWD/target/release/devtools-mcp"
```

Set `RUST_LOG=devtools_mcp=debug` to see connection problems on stderr.
