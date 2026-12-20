use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue, ORIGIN, REFERER};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::login_webview::CapturedCookies;

const APP_CONFIG_DIR_NAME: &str = "zhihu-desktop";
const SESSION_FILE_NAME: &str = "session.json";
const ZHIHU_BASE_URL: &str = "https://www.zhihu.com";
const ZHIHU_ME_URL: &str = "https://www.zhihu.com/api/v4/me";
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    pub user_id: String,
    pub name: String,
    pub headline: String,
    pub url_token: String,
}

impl UserProfile {
    pub fn initials(&self) -> String {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return "ZH".to_string();
        }
        let mut chars = trimmed.chars();
        let first = chars.next().unwrap();
        if !first.is_ascii() {
            return first.to_string();
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2 {
            let a = parts[0].chars().next().unwrap_or('Z');
            let b = parts[1].chars().next().unwrap_or('H');
            format!("{}{}", a.to_ascii_uppercase(), b.to_ascii_uppercase())
        } else {
            trimmed
                .chars()
                .take(2)
                .map(|ch| ch.to_ascii_uppercase())
                .collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    pub profile: UserProfile,
    pub z_c0: String,
    pub cookie_header: String,
}

pub fn session_file_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(APP_CONFIG_DIR_NAME).join(SESSION_FILE_NAME))
}

pub fn load_session() -> Option<AuthSession> {
    let path = session_file_path()?;
    load_session_from_path(&path)
}

pub fn save_session(session: &AuthSession) -> io::Result<()> {
    let Some(path) = session_file_path() else {
        return Ok(());
    };
    save_session_to_path(&path, session)
}

pub fn clear_session() {
    if let Some(path) = session_file_path() {
        let _ = fs::remove_file(path);
    }
}

pub fn load_session_from_path(path: &Path) -> Option<AuthSession> {
    let content = fs::read_to_string(path).ok()?;
    let session: AuthSession = serde_json::from_str(&content).ok()?;
    if session.z_c0.trim().is_empty() && session.cookie_header.trim().is_empty() {
        return None;
    }
    Some(session)
}

pub fn save_session_to_path(path: &Path, session: &AuthSession) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let serialized = serde_json::to_string_pretty(session)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, serialized)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn build_http_client(cookie_jar: Arc<Jar>) -> Result<Client, String> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json, text/plain, */*"));
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"));
    headers.insert(ORIGIN, HeaderValue::from_static(ZHIHU_BASE_URL));
    headers.insert(REFERER, HeaderValue::from_static("https://www.zhihu.com/"));

    Client::builder()
        .cookie_provider(cookie_jar)
        .user_agent(DESKTOP_USER_AGENT)
        .default_headers(headers)
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|err| format!("Failed to initialize HTTP client: {err}"))
}

fn zhihu_url() -> Url {
    Url::parse(ZHIHU_BASE_URL).expect("static Zhihu URL is valid")
}

fn cookie_jar_from_header(cookie_header: &str, z_c0: &str) -> Arc<Jar> {
    let cookie_jar = Arc::new(Jar::default());
    let base_url = zhihu_url();

    if !cookie_header.trim().is_empty() {
        for part in cookie_header.split(';') {
            let trimmed = part.trim();
            if trimmed.contains('=') {
                cookie_jar.add_cookie_str(trimmed, &base_url);
            }
        }
    } else if !z_c0.trim().is_empty() {
        cookie_jar.add_cookie_str(&format!("z_c0={}", z_c0.trim()), &base_url);
    }

    cookie_jar
}

fn cookie_header_from_jar(jar: &Jar) -> String {
    jar.cookies(&zhihu_url())
        .and_then(|value| value.to_str().ok().map(str::to_owned))
        .unwrap_or_default()
}

pub fn complete_webview_login(captured: CapturedCookies) -> AuthSession {
    let cookie_jar = cookie_jar_from_header(&captured.cookie_header, &captured.z_c0);
    let profile = build_http_client(cookie_jar.clone())
        .and_then(|client| fetch_profile_with_client(&client))
        .unwrap_or_else(|_| UserProfile {
            user_id: "zhihu-user".to_string(),
            name: "知乎用户".to_string(),
            headline: "Signed in via Zhihu".to_string(),
            url_token: String::new(),
        });

    let cookie_header = {
        let updated = cookie_header_from_jar(&cookie_jar);
        if updated.is_empty() {
            captured.cookie_header
        } else {
            updated
        }
    };

    AuthSession {
        profile,
        z_c0: captured.z_c0,
        cookie_header,
    }
}

pub fn refresh_session_profile(session: &AuthSession) -> Result<AuthSession, String> {
    let cookie_jar = cookie_jar_from_header(&session.cookie_header, &session.z_c0);
    let client = build_http_client(cookie_jar.clone())?;
    let profile = fetch_profile_with_client(&client)?;
    let cookie_header = {
        let updated = cookie_header_from_jar(&cookie_jar);
        if updated.is_empty() {
            session.cookie_header.clone()
        } else {
            updated
        }
    };

    Ok(AuthSession {
        profile,
        z_c0: session.z_c0.clone(),
        cookie_header,
    })
}

fn fetch_profile_with_client(client: &Client) -> Result<UserProfile, String> {
    let response = client
        .get(ZHIHU_ME_URL)
        .header("x-requested-with", "fetch")
        .send()
        .map_err(|err| format!("Failed to fetch Zhihu profile: {err}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "Zhihu profile request failed (HTTP {})",
            response.status()
        ));
    }

    let payload: Value = response
        .json()
        .map_err(|err| format!("Failed to parse Zhihu profile: {err}"))?;

    let user_id = payload
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("zhihu-user")
        .to_string();
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("知乎用户")
        .to_string();
    let headline = payload
        .get("headline")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let url_token = payload
        .get("url_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    Ok(UserProfile {
        user_id,
        name,
        headline,
        url_token,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_session_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("zhihu-desktop-auth-{label}-{nanos}"))
            .join(SESSION_FILE_NAME)
    }

    #[test]
    fn round_trips_auth_session() {
        let path = temp_session_path("roundtrip");
        let session = AuthSession {
            profile: UserProfile {
                user_id: "hash_001".to_string(),
                name: "林致远".to_string(),
                headline: "Rust & GPUI".to_string(),
                url_token: "lin-zhiyuan".to_string(),
            },
            z_c0: "2|1:0|demo_token".to_string(),
            cookie_header: "d_c0=abc; z_c0=2|1:0|demo_token".to_string(),
        };

        save_session_to_path(&path, &session).expect("save should succeed");
        let loaded = load_session_from_path(&path).expect("load should succeed");
        assert_eq!(loaded, session);
        assert_eq!(loaded.profile.initials(), "林");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
