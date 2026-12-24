//! Color tokens and theme synchronization matching `docs/ui-prototype.html`.

use gpui::{App, Hsla, Window, rgb};
use gpui_component::{Theme, ThemeMode as ComponentThemeMode};
use gitvein_config::ThemeMode;

#[derive(Debug, Clone, Copy)]
pub struct GitVeinColors {
    pub is_dark: bool,
    pub background: u32,
    pub sidebar: u32,
    pub card: u32,
    pub border: u32,
    pub foreground: u32,
    pub muted_foreground: u32,
    pub placeholder: u32,
    pub primary: u32,
    pub primary_foreground: u32,
    pub secondary: u32,
    pub accent: u32,
    pub link: u32,
    pub success: u32,
    pub warning: u32,
    pub error: u32,
    pub graph_colors: [u32; 8],
}

pub const DARK_COLORS: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x14161b,
    sidebar: 0x191c23,
    card: 0x1f232c,
    border: 0x2c3240,
    foreground: 0xe5e9f2,
    muted_foreground: 0x8f98ab,
    placeholder: 0x687185,
    primary: 0x5b9cf6,
    primary_foreground: 0x0c111a,
    secondary: 0x262c38,
    accent: 0x2a3140,
    link: 0x75b3ff,
    success: 0x4cc38a,
    warning: 0xe5a93c,
    error: 0xef6b73,
    graph_colors: [
        0x5b9cf6, // chart-1 blue
        0x4cc38a, // chart-2 green
        0xb084f5, // chart-3 purple
        0xe5a93c, // chart-4 amber
        0xf0719b, // chart-5 pink
        0x39c5cf, // chart-6 cyan
        0xf78c6c, // orange
        0x89ddff, // sky
    ],
};

pub const LIGHT_COLORS: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xf8f9fb,
    sidebar: 0xf0f2f6,
    card: 0xffffff,
    border: 0xd8dde8,
    foreground: 0x1b202b,
    muted_foreground: 0x5f697d,
    placeholder: 0x8a94a8,
    primary: 0x2563eb,
    primary_foreground: 0xffffff,
    secondary: 0xe7ebf3,
    accent: 0xe9eef7,
    link: 0x1d4ed8,
    success: 0x15803d,
    warning: 0xb45309,
    error: 0xdc2626,
    graph_colors: [
        0x2563eb,
        0x16a34a,
        0x7c3aed,
        0xd97706,
        0xdb2777,
        0x0891b2,
        0xea580c,
        0x0284c7,
    ],
};

impl GitVeinColors {
    pub fn for_dark(is_dark: bool) -> Self {
        if is_dark { DARK_COLORS } else { LIGHT_COLORS }
    }

    pub fn with_alpha(hex: u32, alpha: f32) -> Hsla {
        let mut c: Hsla = rgb(hex).into();
        c.a = alpha;
        c
    }
}

pub fn apply_theme_mode(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) -> GitVeinColors {
    let is_dark = match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => window
            .as_deref()
            .map(|w| matches!(w.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark))
            .unwrap_or(true),
    };
    let comp_mode = if is_dark {
        ComponentThemeMode::Dark
    } else {
        ComponentThemeMode::Light
    };
    Theme::change(comp_mode, window, cx);
    GitVeinColors::for_dark(is_dark)
}
