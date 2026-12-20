use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const SIDEBAR_OPEN_ICON: &str = "icons/sidebar-open.svg";
pub const SIDEBAR_CLOSED_ICON: &str = "icons/sidebar-closed.svg";
pub const SUN_ICON: &str = "icons/sun.svg";
pub const PAPER_ICON: &str = "icons/paper.svg";
pub const DIMMED_ICON: &str = "icons/dimmed.svg";
pub const MOON_ICON: &str = "icons/moon.svg";
pub const CHEVRON_DOWN_ICON: &str = "icons/chevron-down.svg";
pub const ARROW_LEFT_ICON: &str = "icons/arrow-left.svg";
pub const ARROW_RIGHT_ICON: &str = "icons/arrow-right.svg";
pub const PLAY_ICON: &str = "icons/play.svg";
pub const EXTERNAL_LINK_ICON: &str = "icons/external-link.svg";
pub const CHECK_ICON: &str = "icons/check.svg";
pub const SPINNER_ICON: &str = "icons/spinner.svg";

const SIDEBAR_OPEN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="black" stroke-width="1.3"/>
  <path d="M5.75 2.5V13.5" stroke="black" stroke-width="1.3"/>
  <rect x="2.6" y="3.6" width="2.4" height="8.8" rx="0.8" fill="black"/>
</svg>"#;

const SIDEBAR_CLOSED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="black" stroke-width="1.3"/>
  <path d="M5.75 2.5V13.5" stroke="black" stroke-width="1.3"/>
</svg>"#;

const SUN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="2.75" stroke="black" stroke-width="1.3"/>
  <path d="M8 1.75V3.15M8 12.85V14.25M1.75 8H3.15M12.85 8H14.25M3.58 3.58L4.57 4.57M11.43 11.43L12.42 12.42M12.42 3.58L11.43 4.57M4.57 11.43L3.58 12.42" stroke="black" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

const PAPER_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M3.5 2.5H9.75L12.5 5.25V13.5H3.5V2.5Z" stroke="black" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M9.5 2.5V5.5H12.5" stroke="black" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M5.75 8H10.25M5.75 10.5H8.75" stroke="black" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

const DIMMED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="5.5" stroke="black" stroke-width="1.3"/>
  <path d="M8 2.5A5.5 5.5 0 0 1 8 13.5V2.5Z" fill="black"/>
</svg>"#;

const MOON_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M13.25 9.65A5.45 5.45 0 0 1 6.35 2.75a5.5 5.5 0 1 0 6.9 6.9Z" stroke="black" stroke-width="1.3" stroke-linejoin="round"/>
</svg>"#;

const CHEVRON_DOWN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M4.25 6.25L8 10L11.75 6.25" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

const ARROW_LEFT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M12.5 8H3.75M7.5 4.25L3.75 8L7.5 11.75" stroke="black" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

const ARROW_RIGHT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M3.5 8H12.25M8.5 4.25L12.25 8L8.5 11.75" stroke="black" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

const PLAY_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M5 3.5L13 8L5 12.5V3.5Z" fill="black"/>
</svg>"#;

const EXTERNAL_LINK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M9.5 2.75H13.25V6.5M13 3L7.25 8.75M11.5 9V12.25C11.5 12.8 11.05 13.25 10.5 13.25H3.75C3.2 13.25 2.75 12.8 2.75 12.25V5.5C2.75 4.95 3.2 4.5 3.75 4.5H7" stroke="black" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

const CHECK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <path d="M3.5 8.25L6.5 11.25L12.75 4.75" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

const SPINNER_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="5.5" stroke="black" stroke-opacity="0.22" stroke-width="1.6"/>
  <path d="M13.5 8a5.5 5.5 0 0 0-5.5-5.5" stroke="black" stroke-width="1.6" stroke-linecap="round"/>
</svg>"#;

pub struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            SIDEBAR_OPEN_ICON => Some(SIDEBAR_OPEN_SVG.as_bytes()),
            SIDEBAR_CLOSED_ICON => Some(SIDEBAR_CLOSED_SVG.as_bytes()),
            SUN_ICON => Some(SUN_SVG.as_bytes()),
            PAPER_ICON => Some(PAPER_SVG.as_bytes()),
            DIMMED_ICON => Some(DIMMED_SVG.as_bytes()),
            MOON_ICON => Some(MOON_SVG.as_bytes()),
            CHEVRON_DOWN_ICON => Some(CHEVRON_DOWN_SVG.as_bytes()),
            ARROW_LEFT_ICON => Some(ARROW_LEFT_SVG.as_bytes()),
            ARROW_RIGHT_ICON => Some(ARROW_RIGHT_SVG.as_bytes()),
            PLAY_ICON => Some(PLAY_SVG.as_bytes()),
            EXTERNAL_LINK_ICON => Some(EXTERNAL_LINK_SVG.as_bytes()),
            CHECK_ICON => Some(CHECK_SVG.as_bytes()),
            SPINNER_ICON => Some(SPINNER_SVG.as_bytes()),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "icons" || path == "icons/" {
            Ok(vec![
                SIDEBAR_OPEN_ICON.into(),
                SIDEBAR_CLOSED_ICON.into(),
                SUN_ICON.into(),
                PAPER_ICON.into(),
                DIMMED_ICON.into(),
                MOON_ICON.into(),
                CHEVRON_DOWN_ICON.into(),
                ARROW_LEFT_ICON.into(),
                ARROW_RIGHT_ICON.into(),
                PLAY_ICON.into(),
                EXTERNAL_LINK_ICON.into(),
                CHECK_ICON.into(),
                SPINNER_ICON.into(),
            ])
        } else {
            Ok(Vec::new())
        }
    }
}
