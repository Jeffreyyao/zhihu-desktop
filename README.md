# zhihu-desktop

A minimalist Zhihu desktop reader built with Rust and [GPUI](https://gpui.rs), styled after GitHub Desktop.

## Features

- **GitHub Desktop aesthetic**: Dark top context toolbar (`#24292f`), clean two-pane master-detail split, 1px hairline borders, restrained Primer light/dark theme toggle, and compact bottom status bar.
- **Native window controls**:
  - Uses each OS's standard native titlebar and window control buttons (`appears_transparent: false`, `WindowDecorations::Server`) across macOS, Windows, and Linux — preserving native macOS fullscreen menu-bar behavior, traffic light controls, and Windows 11 Snap Layouts.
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
