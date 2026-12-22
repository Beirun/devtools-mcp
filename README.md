# devtools-mcp

An MCP server that gives an agent the browser's DevTools. It talks to Chromium over the Chrome DevTools Protocol and is built on the official Rust SDK, [rmcp](https://github.com/modelcontextprotocol/rust-sdk). The only network code is a small WebSocket client in `src/cdp.rs`.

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

The server attaches to a browser listening on `127.0.0.1:9222`, so your browser has to be started with `--remote-debugging-port=9222`. For Helium, put that line in `~/.config/helium-browser-flags.conf` and every launch has it. Helium honours the flag on its default profile, so your tabs, logins and extensions are what the tools see.

If nothing is listening, the server starts `helium-browser --remote-debugging-port=9222` on the default profile. If Helium is already running without the flag, the launch just opens a window in that process and the port never appears. Quit Helium fully and start it again.

The port gives every local process full control of the browser, tabs and logins included. It listens on localhost only.

Set `DEVTOOLS_MCP_PROFILE` to use a separate profile directory instead. The server then starts its own browser instance there.

| Variable | Default |
| --- | --- |
| `DEVTOOLS_MCP_URL` | `127.0.0.1:9222` |
| `DEVTOOLS_MCP_BROWSER` | `helium-browser` |
| `DEVTOOLS_MCP_PROFILE` | unset, so the browser's default profile |
| `DEVTOOLS_MCP_HEADLESS` | unset; `1` starts the browser headless |
| `DEVTOOLS_MCP_LAUNCH` | on; `0` never starts a browser |

## Build and register

```sh
cargo build --release
claude mcp add -s user devtools -- "$PWD/target/release/devtools-mcp"
```

Set `RUST_LOG=devtools_mcp=debug` to see connection problems on stderr.
