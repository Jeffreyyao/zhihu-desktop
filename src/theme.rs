use gpui::{Hsla, rgb};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Light,
    Paper,
    Dimmed,
    Dark,
}

impl ThemeMode {
    pub const ALL: [Self; 4] = [Self::Light, Self::Paper, Self::Dimmed, Self::Dark];

    pub fn next(self) -> Self {
        match self {
            Self::Light => Self::Paper,
            Self::Paper => Self::Dimmed,
            Self::Dimmed => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Paper => "Paper",
            Self::Dimmed => "Dark Dimmed",
            Self::Dark => "Dark",
        }
    }

    pub fn swatch_colors(self) -> (Hsla, Hsla) {
        let theme = Theme::from_mode(self);
        (theme.bg, theme.border)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    // Signature GitHub Desktop dark toolbar
    pub toolbar_bg: Hsla,
    pub toolbar_border: Hsla,
    pub toolbar_divider: Hsla,
    pub toolbar_hover: Hsla,
    pub toolbar_text: Hsla,
    pub toolbar_muted: Hsla,

    // Main canvas & sidebar surfaces
    pub bg: Hsla,
    pub sidebar_bg: Hsla,
    pub subtle_bg: Hsla,
    pub hover_bg: Hsla,
    pub selected_bg: Hsla,

    // Borders
    pub border: Hsla,
    pub border_muted: Hsla,

    // Typography
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,

    // Accents (GitHub blue / Zhihu blue harmony)
    pub accent: Hsla,
    pub accent_subtle: Hsla,
    pub accent_border: Hsla,
    pub accent_text: Hsla,
    pub hot_badge_bg: Hsla,
    pub hot_badge_text: Hsla,
    pub success: Hsla,

    // Controls
    pub button_bg: Hsla,
    pub button_hover_bg: Hsla,
    pub button_border: Hsla,
}

impl Theme {
    pub fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Paper => Self::paper(),
            ThemeMode::Dimmed => Self::dimmed(),
            ThemeMode::Dark => Self::dark(),
        }
    }

    pub fn light() -> Self {
        Self {
            // Iconic GitHub Desktop dark charcoal header bar
            toolbar_bg: rgb(0x24292f).into(),
            toolbar_border: rgb(0x1b1f23).into(),
            toolbar_divider: rgb(0x3b434b).into(),
            toolbar_hover: rgb(0x32383f).into(),
            toolbar_text: rgb(0xf0f6fc).into(),
            toolbar_muted: rgb(0x8b949e).into(),

            bg: rgb(0xffffff).into(),
            sidebar_bg: rgb(0xf6f8fa).into(),
            subtle_bg: rgb(0xf6f8fa).into(),
            hover_bg: rgb(0xedf1f5).into(),
            selected_bg: rgb(0xe7f1fd).into(),

            border: rgb(0xd0d7de).into(),
            border_muted: rgb(0xe4e8ec).into(),

            text_primary: rgb(0x1f2328).into(),
            text_secondary: rgb(0x424a53).into(),
            text_muted: rgb(0x656d76).into(),

            accent: rgb(0x0969da).into(),
            accent_subtle: rgb(0xddf4ff).into(),
            accent_border: rgb(0x54aeff).into(),
            accent_text: rgb(0x0969da).into(),
            hot_badge_bg: rgb(0xfff1e5).into(),
            hot_badge_text: rgb(0xbc4c00).into(),
            success: rgb(0x1a7f37).into(),

            button_bg: rgb(0xf6f8fa).into(),
            button_hover_bg: rgb(0xebeff3).into(),
            button_border: rgb(0xd0d7de).into(),
        }
    }

    pub fn paper() -> Self {
        Self {
            // Warm espresso-charcoal header bar paired with matte book paper
            toolbar_bg: rgb(0x2d2824).into(),
            toolbar_border: rgb(0x201c19).into(),
            toolbar_divider: rgb(0x453e38).into(),
            toolbar_hover: rgb(0x3a342e).into(),
            toolbar_text: rgb(0xf7f2e8).into(),
            toolbar_muted: rgb(0xa69b8e).into(),

            bg: rgb(0xf8f4ec).into(),
            sidebar_bg: rgb(0xf1ebe0).into(),
            subtle_bg: rgb(0xede6d8).into(),
            hover_bg: rgb(0xe6dece).into(),
            selected_bg: rgb(0xe4ebf2).into(),

            border: rgb(0xd8cebd).into(),
            border_muted: rgb(0xe6dfd1).into(),

            text_primary: rgb(0x2b251e).into(),
            text_secondary: rgb(0x52493f).into(),
            text_muted: rgb(0x7b7165).into(),

            accent: rgb(0x1d5fa7).into(),
            accent_subtle: rgb(0xe4eef7).into(),
            accent_border: rgb(0x7aa7d6).into(),
            accent_text: rgb(0x1a5699).into(),
            hot_badge_bg: rgb(0xf6e6d5).into(),
            hot_badge_text: rgb(0xa84300).into(),
            success: rgb(0x2b6e3f).into(),

            button_bg: rgb(0xf2ece0).into(),
            button_hover_bg: rgb(0xe8e0d0).into(),
            button_border: rgb(0xd3c8b6).into(),
        }
    }

    pub fn dimmed() -> Self {
        Self {
            // GitHub Primer Dark Dimmed (softer, lighter dark slate)
            toolbar_bg: rgb(0x1c2128).into(),
            toolbar_border: rgb(0x373e47).into(),
            toolbar_divider: rgb(0x373e47).into(),
            toolbar_hover: rgb(0x2d333b).into(),
            toolbar_text: rgb(0xcdd9e5).into(),
            toolbar_muted: rgb(0x768390).into(),

            bg: rgb(0x22272e).into(),
            sidebar_bg: rgb(0x1c2128).into(),
            subtle_bg: rgb(0x282e36).into(),
            hover_bg: rgb(0x2d333b).into(),
            selected_bg: rgb(0x253549).into(),

            border: rgb(0x444c56).into(),
            border_muted: rgb(0x373e47).into(),

            text_primary: rgb(0xcdd9e5).into(),
            text_secondary: rgb(0xadbac7).into(),
            text_muted: rgb(0x768390).into(),

            accent: rgb(0x316dca).into(),
            accent_subtle: rgb(0x1f314a).into(),
            accent_border: rgb(0x539bf5).into(),
            accent_text: rgb(0x539bf5).into(),
            hot_badge_bg: rgb(0x3d2817).into(),
            hot_badge_text: rgb(0xf69d50).into(),
            success: rgb(0x57ab5a).into(),

            button_bg: rgb(0x373e47).into(),
            button_hover_bg: rgb(0x444c56).into(),
            button_border: rgb(0x444c56).into(),
        }
    }

    pub fn dark() -> Self {
        Self {
            toolbar_bg: rgb(0x161b22).into(),
            toolbar_border: rgb(0x30363d).into(),
            toolbar_divider: rgb(0x30363d).into(),
            toolbar_hover: rgb(0x21262d).into(),
            toolbar_text: rgb(0xe6edf3).into(),
            toolbar_muted: rgb(0x8b949e).into(),

            bg: rgb(0x0d1117).into(),
            sidebar_bg: rgb(0x161b22).into(),
            subtle_bg: rgb(0x161b22).into(),
            hover_bg: rgb(0x1f242c).into(),
            selected_bg: rgb(0x17263a).into(),

            border: rgb(0x30363d).into(),
            border_muted: rgb(0x21262d).into(),

            text_primary: rgb(0xe6edf3).into(),
            text_secondary: rgb(0xb1bac4).into(),
            text_muted: rgb(0x8b949e).into(),

            accent: rgb(0x2f81f7).into(),
            accent_subtle: rgb(0x13233a).into(),
            accent_border: rgb(0x388bfd).into(),
            accent_text: rgb(0x58a6ff).into(),
            hot_badge_bg: rgb(0x311d0f).into(),
            hot_badge_text: rgb(0xf0883e).into(),
            success: rgb(0x3fb950).into(),

            button_bg: rgb(0x21262d).into(),
            button_hover_bg: rgb(0x30363d).into(),
            button_border: rgb(0x30363d).into(),
        }
    }
}
