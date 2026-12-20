use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{PageLoadEvent, WebViewBuilder};

pub const LOGIN_WEBVIEW_FLAG: &str = "--login-webview";
pub const RESULT_FILE_FLAG: &str = "--result-file";
const ZHIHU_SIGNIN_URL: &str = "https://www.zhihu.com/signin";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedCookies {
    pub z_c0: String,
    pub cookie_header: String,
}

#[derive(Debug)]
enum LoginEvent {
    CheckCookies,
}

/// Checks CLI arguments for `--login-webview --result-file <path>`.
/// Returns `Some(result_path)` if this process was launched as the native WebView login window.
pub fn parse_login_webview_arg() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|arg| arg == LOGIN_WEBVIEW_FLAG) {
        return None;
    }

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == RESULT_FILE_FLAG
            && let Some(path) = iter.next()
        {
            return Some(PathBuf::from(path));
        }
    }

    None
}

pub fn create_result_file_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "zhihu-desktop-login-{}-{nanos}.json",
        std::process::id()
    ))
}

pub fn spawn_login_webview_process(result_path: &Path) -> io::Result<Child> {
    let exe = std::env::current_exe()?;
    Command::new(exe)
        .arg(LOGIN_WEBVIEW_FLAG)
        .arg(RESULT_FILE_FLAG)
        .arg(result_path)
        .spawn()
}

pub fn read_and_remove_captured_cookies(result_path: &Path) -> Option<CapturedCookies> {
    let content = fs::read_to_string(result_path).ok()?;
    let _ = fs::remove_file(result_path);
    let captured: CapturedCookies = serde_json::from_str(&content).ok()?;
    if captured.z_c0.trim().is_empty() {
        return None;
    }
    Some(captured)
}

fn save_captured_cookies(path: &Path, captured: &CapturedCookies) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_string(captured)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serialized)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn extract_zhihu_cookies<'a>(
    cookies: impl IntoIterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> Option<CapturedCookies> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();

    for (name, value, domain) in cookies {
        let is_zhihu = domain
            .map(|d| {
                let normalized = d.trim().trim_start_matches('.').to_ascii_lowercase();
                normalized == "zhihu.com" || normalized.ends_with(".zhihu.com")
            })
            .unwrap_or(false);

        if is_zhihu && !name.trim().is_empty() && !value.trim().is_empty() {
            map.insert(name.trim().to_string(), value.trim().to_string());
        }
    }

    let z_c0 = map.get("z_c0")?.clone();
    if z_c0.len() < 8 {
        return None;
    }

    let cookie_header = map
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");

    Some(CapturedCookies {
        z_c0,
        cookie_header,
    })
}

pub fn run_login_webview(result_path: PathBuf) -> Result<(), String> {
    let event_loop = EventLoopBuilder::<LoginEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Sign in to Zhihu")
        .with_inner_size(LogicalSize::new(920.0, 680.0))
        .with_min_inner_size(LogicalSize::new(460.0, 560.0))
        .build(&event_loop)
        .map_err(|err| format!("Failed to create login window: {err}"))?;

    window.set_focus();

    let page_load_proxy = event_loop.create_proxy();
    let builder = WebViewBuilder::new()
        .with_url(ZHIHU_SIGNIN_URL)
        .with_incognito(true)
        .with_on_page_load_handler(move |event, _url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = page_load_proxy.send_event(LoginEvent::CheckCookies);
            }
        });

    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    let webview = builder
        .build(&window)
        .map_err(|err| format!("Failed to initialize native WebView: {err}"))?;

    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    )))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| "Failed to obtain GTK container for WebView".to_string())?;
        builder
            .build_gtk(vbox)
            .map_err(|err| format!("Failed to initialize WebKitGTK WebView: {err}"))?
    };

    let stop_ticker = Arc::new(AtomicBool::new(false));
    let ticker_flag = stop_ticker.clone();
    std::thread::spawn(move || {
        while !ticker_flag.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(900));
            if ticker_flag.load(Ordering::Relaxed) {
                break;
            }
            if proxy.send_event(LoginEvent::CheckCookies).is_err() {
                break;
            }
        }
    });

    let mut captured_once = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                stop_ticker.store(true, Ordering::Relaxed);
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(LoginEvent::CheckCookies) if !captured_once => {
                if let Ok(cookies) = webview.cookies() {
                    let captured = extract_zhihu_cookies(
                        cookies
                            .iter()
                            .map(|cookie| (cookie.name(), cookie.value(), cookie.domain())),
                    );
                    if let Some(captured) = captured {
                        captured_once = true;
                        stop_ticker.store(true, Ordering::Relaxed);
                        let _ = save_captured_cookies(&result_path, &captured);
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_zhihu_cookies_and_ignores_unrelated_domains() {
        let cookies = [
            ("d_c0", "device_cookie_1", Some(".zhihu.com")),
            ("z_c0", "2|1:0|10:1700000000|4:z_c0|abcdef", Some(".zhihu.com")),
            ("_xsrf", "xsrf_val", Some("www.zhihu.com")),
            ("other", "ignore_me", Some(".example.com")),
        ];

        let captured = extract_zhihu_cookies(cookies).expect("should capture Zhihu cookies");
        assert_eq!(captured.z_c0, "2|1:0|10:1700000000|4:z_c0|abcdef");
        assert!(captured.cookie_header.contains("d_c0=device_cookie_1"));
        assert!(captured.cookie_header.contains("_xsrf=xsrf_val"));
        assert!(!captured.cookie_header.contains("ignore_me"));
    }

    #[test]
    fn returns_none_until_z_c0_is_present() {
        let cookies = [
            ("d_c0", "device_cookie_1", Some(".zhihu.com")),
            ("_xsrf", "xsrf_val", Some("www.zhihu.com")),
        ];
        assert!(extract_zhihu_cookies(cookies).is_none());
    }
}
