use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, Bounds, Pixels, Size, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};

use crate::theme::ThemeMode;

pub const DEFAULT_WINDOW_WIDTH: f32 = 1040.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 700.0;
pub const MIN_WINDOW_WIDTH: f32 = 760.0;
pub const MIN_WINDOW_HEIGHT: f32 = 520.0;

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 300.0;
pub const MIN_SIDEBAR_WIDTH: f32 = 200.0;
pub const MAX_SIDEBAR_WIDTH: f32 = 520.0;

const APP_CONFIG_DIR_NAME: &str = "zhihu-desktop";
const WINDOW_STATE_FILE_NAME: &str = "window_state.json";

fn default_sidebar_width() -> f32 {
    DEFAULT_SIDEBAR_WIDTH
}

fn default_sidebar_visible() -> bool {
    true
}

pub fn clamp_sidebar_width(width: f32) -> f32 {
    if !width.is_finite() {
        return DEFAULT_SIDEBAR_WIDTH;
    }
    width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarConfig {
    pub width: f32,
    pub visible: bool,
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self {
            width: DEFAULT_SIDEBAR_WIDTH,
            visible: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersistedWindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub mode: WindowMode,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_sidebar_visible")]
    pub sidebar_visible: bool,
    #[serde(default)]
    pub theme_mode: ThemeMode,
}

impl PersistedWindowState {
    pub fn from_window_bounds(
        window_bounds: WindowBounds,
        sidebar: SidebarConfig,
        theme_mode: ThemeMode,
    ) -> Self {
        let (mode, bounds) = match window_bounds {
            WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
            WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
            WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
        };

        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width).max(MIN_WINDOW_WIDTH),
            height: f32::from(bounds.size.height).max(MIN_WINDOW_HEIGHT),
            mode,
            sidebar_width: clamp_sidebar_width(sidebar.width),
            sidebar_visible: sidebar.visible,
            theme_mode,
        }
    }

    pub fn sidebar_config(&self) -> SidebarConfig {
        SidebarConfig {
            width: clamp_sidebar_width(self.sidebar_width),
            visible: self.sidebar_visible,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
            && self.sidebar_width.is_finite()
    }

    pub fn to_window_bounds(self, displays: &[Bounds<Pixels>]) -> Option<WindowBounds> {
        if !self.is_valid() {
            return None;
        }

        let clamped_width = self.width.max(MIN_WINDOW_WIDTH);
        let clamped_height = self.height.max(MIN_WINDOW_HEIGHT);
        let candidate = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(clamped_width), px(clamped_height)),
        );

        let resolved_bounds = if displays.is_empty() {
            candidate
        } else if displays
            .iter()
            .any(|display| intersects_visibly(candidate, *display))
        {
            candidate
        } else {
            let primary = displays[0];
            let max_w = f32::from(primary.size.width).max(MIN_WINDOW_WIDTH);
            let max_h = f32::from(primary.size.height).max(MIN_WINDOW_HEIGHT);
            let width = clamped_width.min(max_w);
            let height = clamped_height.min(max_h);
            let origin_x =
                f32::from(primary.origin.x) + (f32::from(primary.size.width) - width) * 0.5;
            let origin_y =
                f32::from(primary.origin.y) + (f32::from(primary.size.height) - height) * 0.5;
            Bounds::new(
                point(px(origin_x), px(origin_y)),
                size(px(width), px(height)),
            )
        };

        Some(match self.mode {
            WindowMode::Windowed => WindowBounds::Windowed(resolved_bounds),
            WindowMode::Maximized => WindowBounds::Maximized(resolved_bounds),
            WindowMode::Fullscreen => WindowBounds::Fullscreen(resolved_bounds),
        })
    }

    pub fn approx_eq(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.sidebar_visible == other.sidebar_visible
            && self.theme_mode == other.theme_mode
            && (self.sidebar_width - other.sidebar_width).abs() < 0.5
            && (self.x - other.x).abs() < 0.5
            && (self.y - other.y).abs() < 0.5
            && (self.width - other.width).abs() < 0.5
            && (self.height - other.height).abs() < 0.5
    }
}

fn intersects_visibly(window: Bounds<Pixels>, display: Bounds<Pixels>) -> bool {
    let win_left = f32::from(window.origin.x);
    let win_top = f32::from(window.origin.y);
    let win_right = win_left + f32::from(window.size.width);
    let win_bottom = win_top + f32::from(window.size.height);

    let disp_left = f32::from(display.origin.x);
    let disp_top = f32::from(display.origin.y);
    let disp_right = disp_left + f32::from(display.size.width);
    let disp_bottom = disp_top + f32::from(display.size.height);

    let overlap_x = (win_right.min(disp_right) - win_left.max(disp_left)).max(0.0);
    let overlap_y = (win_bottom.min(disp_bottom) - win_top.max(disp_top)).max(0.0);

    overlap_x >= 100.0 && overlap_y >= 60.0
}

pub fn default_window_size() -> Size<Pixels> {
    size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT))
}

pub fn min_window_size() -> Size<Pixels> {
    size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))
}

pub fn state_file_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(APP_CONFIG_DIR_NAME).join(WINDOW_STATE_FILE_NAME))
}

pub fn load_window_state() -> Option<PersistedWindowState> {
    let path = state_file_path()?;
    load_from_path(&path)
}

pub fn load_sidebar_config() -> SidebarConfig {
    load_window_state()
        .map(|state| state.sidebar_config())
        .unwrap_or_default()
}

pub fn load_theme_mode() -> ThemeMode {
    load_window_state()
        .map(|state| state.theme_mode)
        .unwrap_or_default()
}

pub fn save_window_state(state: PersistedWindowState) {
    if !state.is_valid() {
        return;
    }
    if let Some(path) = state_file_path() {
        let _ = save_to_path(&path, state);
    }
}

/// Persists updated window bounds while keeping the existing saved sidebar and theme settings intact.
pub fn save_window_bounds_preserving_sidebar(window_bounds: WindowBounds) {
    let existing = load_window_state();
    let sidebar = existing
        .map(|state| state.sidebar_config())
        .unwrap_or_default();
    let theme_mode = existing.map(|state| state.theme_mode).unwrap_or_default();
    save_window_state(PersistedWindowState::from_window_bounds(
        window_bounds,
        sidebar,
        theme_mode,
    ));
}

pub fn resolve_initial_window_bounds(cx: &App) -> WindowBounds {
    let display_bounds: Vec<Bounds<Pixels>> =
        cx.displays().into_iter().map(|display| display.bounds()).collect();

    if let Some(saved) = load_window_state()
        && let Some(bounds) = saved.to_window_bounds(&display_bounds)
    {
        return bounds;
    }

    WindowBounds::centered(default_window_size(), cx)
}

pub fn load_from_path(path: &Path) -> Option<PersistedWindowState> {
    let content = fs::read_to_string(path).ok()?;
    let mut state: PersistedWindowState = serde_json::from_str(&content).ok()?;
    state.sidebar_width = clamp_sidebar_width(state.sidebar_width);
    state.is_valid().then_some(state)
}

pub fn save_to_path(path: &Path, state: PersistedWindowState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let serialized = serde_json::to_string_pretty(&state)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, serialized)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_state_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("zhihu-desktop-test-{label}-{nanos}"))
            .join(WINDOW_STATE_FILE_NAME)
    }

    #[test]
    fn round_trips_saved_window_and_sidebar_state() {
        let path = temp_state_path("roundtrip");
        let original = PersistedWindowState {
            x: 180.0,
            y: 120.0,
            width: 1180.0,
            height: 780.0,
            mode: WindowMode::Windowed,
            sidebar_width: 392.0,
            sidebar_visible: false,
            theme_mode: ThemeMode::Paper,
        };

        save_to_path(&path, original).expect("save should succeed");
        let loaded = load_from_path(&path).expect("load should succeed");
        assert_eq!(loaded, original);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn round_trips_all_theme_modes_and_detects_theme_change() {
        let path = temp_state_path("themes");
        let base = PersistedWindowState {
            x: 100.0,
            y: 100.0,
            width: 1040.0,
            height: 700.0,
            mode: WindowMode::Windowed,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_visible: true,
            theme_mode: ThemeMode::Light,
        };

        for mode in ThemeMode::ALL {
            let state = PersistedWindowState {
                theme_mode: mode,
                ..base
            };
            save_to_path(&path, state).expect("theme save should succeed");
            let loaded = load_from_path(&path).expect("theme load should succeed");
            assert_eq!(loaded.theme_mode, mode);
            if mode != ThemeMode::Light {
                assert!(!base.approx_eq(&loaded));
            }
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn migrates_legacy_json_without_sidebar_fields() {
        let path = temp_state_path("legacy");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"x":100.0,"y":80.0,"width":1100.0,"height":720.0,"mode":"windowed"}"#,
        )
        .unwrap();

        let loaded = load_from_path(&path).expect("legacy json should load");
        assert_eq!(loaded.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(loaded.sidebar_visible);
        assert_eq!(loaded.theme_mode, ThemeMode::Light);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn clamps_sidebar_width_within_bounds() {
        assert_eq!(clamp_sidebar_width(50.0), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(900.0), MAX_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(360.0), 360.0);
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
    }

    #[test]
    fn clamps_sizes_below_minimum() {
        let state = PersistedWindowState {
            x: 40.0,
            y: 40.0,
            width: 300.0,
            height: 200.0,
            mode: WindowMode::Windowed,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_visible: true,
            theme_mode: ThemeMode::Dimmed,
        };
        let displays = [Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(1920.0), px(1080.0)),
        )];
        let resolved = state.to_window_bounds(&displays).expect("should resolve");
        let bounds = resolved.get_bounds();

        assert_eq!(f32::from(bounds.size.width), MIN_WINDOW_WIDTH);
        assert_eq!(f32::from(bounds.size.height), MIN_WINDOW_HEIGHT);
    }

    #[test]
    fn recenters_offscreen_window_while_preserving_size() {
        let state = PersistedWindowState {
            x: 3200.0,
            y: 120.0,
            width: 1120.0,
            height: 740.0,
            mode: WindowMode::Maximized,
            sidebar_width: 280.0,
            sidebar_visible: true,
            theme_mode: ThemeMode::Dark,
        };
        let displays = [Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(1920.0), px(1080.0)),
        )];
        let resolved = state.to_window_bounds(&displays).expect("should resolve");

        match resolved {
            WindowBounds::Maximized(bounds) => {
                assert_eq!(f32::from(bounds.size.width), 1120.0);
                assert_eq!(f32::from(bounds.size.height), 740.0);
                assert_eq!(f32::from(bounds.origin.x), 400.0);
                assert_eq!(f32::from(bounds.origin.y), 170.0);
            }
            other => panic!("expected Maximized, got {other:?}"),
        }
    }

    #[test]
    fn ignores_corrupt_json() {
        let path = temp_state_path("corrupt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ not valid json").unwrap();

        assert!(load_from_path(&path).is_none());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
