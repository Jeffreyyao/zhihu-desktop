# zhihu-desktop

A minimalist Zhihu desktop reader built with Rust and [GPUI](https://gpui.rs), styled after GitHub Desktop.

## Features

- **GitHub Desktop aesthetic**: Dark top context toolbar, clean two-pane master-detail split, 1px hairline borders, 4 themes (**Light**, **Paper**, **Dark Dimmed**, **Dark**) with a toolbar theme picker and persistent selection, and a compact bottom status bar.
- **Native window controls**:
  - macOS: native traffic light buttons integrated inline in the top toolbar (`appears_transparent: true`).
  - Windows / Linux: standard native OS titlebar and window control buttons (`WindowDecorations::Server`).
- **Persistent window sizing**: Starts centered at a mid-sized default (`1040 × 700`, minimum `760 × 520`) and persists resized bounds and window state (`windowed` / `maximized` / `fullscreen`) across restarts in the OS config directory (`zhihu-desktop/window_state.json`), with safe fallback re-centering if a previous display is disconnected.
- **Zhihu QR code login (Native WebView)**: Click **Sign in** in the top toolbar (or press `Cmd/Ctrl+L`) to open Zhihu's official sign-in page inside a native OS WebView window (`WKWebView` on macOS / `WebView2` on Windows). Scan the QR code (and complete any Zhihu verification directly if prompted); once authenticated, `zhihu-desktop` captures the `z_c0` session cookie automatically, loads your profile from `/api/v4/me`, and persists the session locally in `zhihu-desktop/session.json` (`0600` on Unix).

## Run

```bash
cargo run
```

## Build macOS `.app` Bundle

```bash
./scripts/bundle-macos.sh
open "dist/Zhihu Desktop.app"
```

## Test

```bash
cargo test
```
