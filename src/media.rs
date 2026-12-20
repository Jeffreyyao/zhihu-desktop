use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{Image, ImageFormat};
use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, HeaderMap, HeaderValue, REFERER};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

use crate::auth::{AuthSession, load_session};

pub const MEDIA_PLAYER_FLAG: &str = "--media-player";
const ZHIHU_BASE_URL: &str = "https://www.zhihu.com";
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaPlayerLaunch {
    pub title: String,
    pub page_url: String,
    pub play_url: Option<String>,
    pub poster_url: Option<String>,
    pub lens_id: Option<String>,
}

fn build_media_client(session: Option<&AuthSession>) -> Result<Client, String> {
    let jar = Arc::new(Jar::default());
    let base_url = Url::parse(ZHIHU_BASE_URL).expect("static Zhihu URL is valid");

    if let Some(session) = session {
        if !session.cookie_header.trim().is_empty() {
            for part in session.cookie_header.split(';') {
                let trimmed = part.trim();
                if trimmed.contains('=') {
                    jar.add_cookie_str(trimmed, &base_url);
                }
            }
        } else if !session.z_c0.trim().is_empty() {
            jar.add_cookie_str(&format!("z_c0={}", session.z_c0.trim()), &base_url);
        }
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static(
            "image/webp,image/png,image/jpeg,image/gif,image/svg+xml,*/*;q=0.8",
        ),
    );
    headers.insert(
        ACCEPT_LANGUAGE,
        HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
    );
    headers.insert(REFERER, HeaderValue::from_static("https://www.zhihu.com/"));

    Client::builder()
        .cookie_provider(jar)
        .user_agent(DESKTOP_USER_AGENT)
        .default_headers(headers)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|err| format!("Failed to initialize media client: {err}"))
}

pub fn fetch_remote_image(
    url: &str,
    session: Option<&AuthSession>,
) -> Result<Arc<Image>, String> {
    let client = build_media_client(session)?;
    let resp = client
        .get(url)
        .send()
        .map_err(|err| format!("Image request failed: {err}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Image HTTP {status}"));
    }

    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let bytes = resp
        .bytes()
        .map_err(|err| format!("Failed to read image bytes: {err}"))?;
    if bytes.is_empty() {
        return Err("Empty image payload".to_string());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("Image exceeds 20 MB limit".to_string());
    }

    let format = detect_image_format(&bytes, content_type.as_deref(), url)
        .ok_or_else(|| "Unsupported image format".to_string())?;

    Ok(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

pub fn detect_image_format(
    bytes: &[u8],
    content_type: Option<&str>,
    url: &str,
) -> Option<ImageFormat> {
    if let Some(fmt) = detect_image_format_from_bytes(bytes) {
        return Some(fmt);
    }

    if let Some(ct) = content_type {
        let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if let Some(fmt) = ImageFormat::from_mime_type(&mime) {
            return Some(fmt);
        }
    }

    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".png") {
        Some(ImageFormat::Png)
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        Some(ImageFormat::Jpeg)
    } else if path.ends_with(".webp") {
        Some(ImageFormat::Webp)
    } else if path.ends_with(".gif") {
        Some(ImageFormat::Gif)
    } else if path.ends_with(".svg") {
        Some(ImageFormat::Svg)
    } else if path.ends_with(".bmp") {
        Some(ImageFormat::Bmp)
    } else if path.ends_with(".tif") || path.ends_with(".tiff") {
        Some(ImageFormat::Tiff)
    } else {
        None
    }
}

fn detect_image_format_from_bytes(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(ImageFormat::Bmp);
    }
    if bytes.len() >= 4
        && (&bytes[..4] == b"II*\0" || &bytes[..4] == b"MM\0*")
    {
        return Some(ImageFormat::Tiff);
    }
    let prefix_len = bytes.len().min(256);
    if let Ok(head) = std::str::from_utf8(&bytes[..prefix_len]) {
        let trimmed = head.trim_start();
        if trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg")) {
            return Some(ImageFormat::Svg);
        }
    }
    None
}

pub fn resolve_zhihu_video_play_url(
    lens_id: &str,
    session: Option<&AuthSession>,
) -> Option<String> {
    let client = build_media_client(session).ok()?;
    let api_url = format!("https://lens.zhihu.com/api/v4/videos/{lens_id}");
    let resp = client
        .get(&api_url)
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(REFERER, format!("{ZHIHU_BASE_URL}/video/{lens_id}"))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: Value = resp.json().ok()?;
    for quality in ["fhd", "hd", "sd", "ld"] {
        if let Some(url) = json
            .pointer(&format!("/playlist/{quality}/play_url"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        {
            return Some(url.to_string());
        }
    }
    None
}

pub fn parse_media_player_arg() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == MEDIA_PLAYER_FLAG
            && let Some(path) = iter.next()
        {
            return Some(PathBuf::from(path));
        }
    }
    None
}

pub fn spawn_media_player_process(launch: &MediaPlayerLaunch) -> io::Result<Child> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let config_path = std::env::temp_dir().join(format!(
        "zhihu-desktop-video-{}-{nanos}.json",
        std::process::id()
    ));
    let serialized = serde_json::to_string(launch)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    fs::write(&config_path, serialized)?;

    let exe = std::env::current_exe()?;
    Command::new(exe)
        .arg(MEDIA_PLAYER_FLAG)
        .arg(&config_path)
        .spawn()
}

pub fn open_external_url(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd").args(["/C", "start", "", url]).spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(url).spawn()?;
        Ok(())
    }
}

pub fn run_media_player(config_path: PathBuf) -> Result<(), String> {
    let content = fs::read_to_string(&config_path)
        .map_err(|err| format!("Failed to read media player config: {err}"))?;
    let _ = fs::remove_file(&config_path);
    let mut launch: MediaPlayerLaunch = serde_json::from_str(&content)
        .map_err(|err| format!("Invalid media player config: {err}"))?;

    if launch.play_url.is_none()
        && let Some(ref lens_id) = launch.lens_id
    {
        let session = load_session();
        launch.play_url = resolve_zhihu_video_play_url(lens_id, session.as_ref());
    }

    let event_loop = EventLoop::new();
    let window_title = if launch.title.trim().is_empty() {
        "Zhihu Video Player".to_string()
    } else {
        format!("{} — Zhihu Desktop", launch.title.trim())
    };
    let window = WindowBuilder::new()
        .with_title(window_title)
        .with_inner_size(LogicalSize::new(920.0, 560.0))
        .with_min_inner_size(LogicalSize::new(560.0, 360.0))
        .build(&event_loop)
        .map_err(|err| format!("Failed to create video window: {err}"))?;

    let mut builder = WebViewBuilder::new()
        .with_user_agent(DESKTOP_USER_AGENT)
        .with_autoplay(true);

    builder = if let Some(ref play_url) = launch.play_url {
        let html = build_video_player_html(
            &launch.title,
            play_url,
            launch.poster_url.as_deref(),
            &launch.page_url,
        );
        builder.with_html(html)
    } else {
        builder.with_url(&launch.page_url)
    };

    let _webview = builder
        .build(&window)
        .map_err(|err| format!("Failed to initialize video webview: {err}"))?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}

fn escape_html_attr(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn build_video_player_html(
    title: &str,
    play_url: &str,
    poster_url: Option<&str>,
    page_url: &str,
) -> String {
    let title_esc = escape_html_attr(title);
    let play_esc = escape_html_attr(play_url);
    let page_esc = escape_html_attr(page_url);
    let poster_attr = poster_url
        .map(|p| format!(r#" poster="{}""#, escape_html_attr(p)))
        .unwrap_or_default();

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>{title_esc}</title>
<style>
  html, body {{
    margin: 0; padding: 0; width: 100%; height: 100%;
    background: #0d1117; color: #e6edf3;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    display: flex; flex-direction: column; overflow: hidden;
  }}
  .stage {{
    flex: 1; min-height: 0; display: flex;
    align-items: center; justify-content: center; background: #000;
  }}
  video {{
    width: 100%; height: 100%; max-height: 100%; object-fit: contain; outline: none;
  }}
  .bar {{
    display: flex; align-items: center; justify-content: space-between;
    padding: 8px 14px; font-size: 12px; background: #161b22;
    border-top: 1px solid #30363d; gap: 12px;
  }}
  .title {{
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: #c9d1d9;
  }}
  a {{
    color: #58a6ff; text-decoration: none; flex-shrink: 0;
  }}
  a:hover {{ text-decoration: underline; }}
</style>
</head>
<body>
  <div class="stage">
    <video controls autoplay playsinline{poster_attr} src="{play_esc}"></video>
  </div>
  <div class="bar">
    <div class="title">{title_esc}</div>
    <a href="{page_esc}">Open Zhihu Video Page</a>
  </div>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_image_formats_from_magic_bytes_and_fallbacks() {
        assert_eq!(
            detect_image_format(
                &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0],
                None,
                "https://pic1.zhimg.com/v2-abc"
            ),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            detect_image_format(&[0xFF, 0xD8, 0xFF, 0xE0], None, "https://pic1.zhimg.com/x"),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(
            detect_image_format(b"RIFF1234WEBPVP8 ", None, "https://pic1.zhimg.com/x"),
            Some(ImageFormat::Webp)
        );
        assert_eq!(
            detect_image_format(b"GIF89a...", None, "https://pic1.zhimg.com/x"),
            Some(ImageFormat::Gif)
        );
        assert_eq!(
            detect_image_format(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>", None, "x"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(
            detect_image_format(b"unknown", Some("image/webp; charset=utf-8"), "https://x/a"),
            Some(ImageFormat::Webp)
        );
        assert_eq!(
            detect_image_format(b"unknown", None, "https://picx.zhimg.com/v2-abc_720w.jpg?source=1"),
            Some(ImageFormat::Jpeg)
        );
    }
}
