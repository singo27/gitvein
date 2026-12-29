//! Color palettes, typography, density, and `gpui-component` theme synchronization.

use gitvein_config::{
    Locale, ThemeMode, ThemePreset, UiConfig, UiDensity, DEFAULT_UI_SCALE, MAX_UI_SCALE,
    MIN_UI_SCALE,
};
use gpui::{px, rgb, App, Hsla, SharedString, Window};
use gpui_component::{Colorize as _, Theme, ThemeColor, ThemeMode as ComponentThemeMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Snapshot of active visual appearance settings broadcast to all workbench views.
#[derive(Debug, Clone)]
pub struct AppearanceSettings {
    pub colors: GitVeinColors,
    pub ui_scale: f32,
    pub font_size: f32,
    pub effective_code_px: f32,
    pub code_line_height_px: f32,
    pub ui_font_family: Option<SharedString>,
    pub mono_font_family: Option<SharedString>,
    pub density: UiDensity,
    pub locale: Locale,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self::from_metrics(
            DARK_COLORS,
            DEFAULT_UI_SCALE,
            13.0,
            None,
            None,
            UiDensity::Comfortable,
        )
    }
}

impl AppearanceSettings {
    pub fn from_metrics(
        colors: GitVeinColors,
        ui_scale: f32,
        font_size: f32,
        ui_font_family: Option<SharedString>,
        mono_font_family: Option<SharedString>,
        density: UiDensity,
    ) -> Self {
        let ui_scale = if ui_scale.is_finite() {
            (ui_scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE) * 100.0).round() / 100.0
        } else {
            DEFAULT_UI_SCALE
        };
        let font_size = if font_size.is_finite() {
            font_size.clamp(10.0, 24.0)
        } else {
            13.0
        };
        let effective_code_px = (font_size * ui_scale).clamp(9.0, 36.0).round();
        let code_line_height_px = (effective_code_px * 1.48)
            .round()
            .max(effective_code_px + 4.0);
        Self {
            colors,
            ui_scale,
            font_size,
            effective_code_px,
            code_line_height_px,
            ui_font_family,
            mono_font_family,
            density,
            locale: Locale::default(),
        }
    }

    #[inline]
    pub fn scale(&self, base_px: f32) -> f32 {
        (base_px * self.ui_scale).round()
    }

    #[inline]
    pub fn rem_px(&self) -> f32 {
        (16.0 * self.ui_scale).round()
    }

    #[inline]
    pub fn titlebar_height(&self) -> f32 {
        self.scale(32.0).max(30.0)
    }

    #[inline]
    pub fn rail_width(&self) -> f32 {
        self.scale(48.0).max(40.0)
    }

    #[inline]
    pub fn statusbar_height(&self) -> f32 {
        self.scale(24.0).max(20.0)
    }

    #[inline]
    pub fn tree_row_height(&self) -> f32 {
        let ui_text_px = 13.0 * self.ui_scale;
        self.scale(self.density.tree_row_height())
            .max((ui_text_px + 10.0).round())
    }

    #[inline]
    pub fn graph_row_height(&self) -> f32 {
        let ui_text_px = 13.0 * self.ui_scale;
        self.scale(self.density.graph_row_height())
            .max((ui_text_px + 12.0).round())
    }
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
        0x5b9cf6, // blue
        0x4cc38a, // green
        0xb084f5, // purple
        0xe5a93c, // amber
        0xf0719b, // pink
        0x39c5cf, // cyan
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
        0x2563eb, 0x16a34a, 0x7c3aed, 0xd97706, 0xdb2777, 0x0891b2, 0xea580c, 0x0284c7,
    ],
};

const TOKYO_NIGHT_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x1a1b26,
    sidebar: 0x16161e,
    card: 0x24283b,
    border: 0x3b4261,
    foreground: 0xc0caf5,
    muted_foreground: 0x7aa2f7,
    placeholder: 0x565f89,
    primary: 0x7aa2f7,
    primary_foreground: 0x15161e,
    secondary: 0x292e42,
    accent: 0x33467c,
    link: 0x7dcfff,
    success: 0x9ece6a,
    warning: 0xe0af68,
    error: 0xf7768e,
    graph_colors: [
        0x7aa2f7, 0x9ece6a, 0xbb9af7, 0xe0af68, 0xf7768e, 0x7dcfff, 0xff9e64, 0x73daca,
    ],
};

const TOKYO_NIGHT_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xe1e2e7,
    sidebar: 0xd5d6db,
    card: 0xf1f2f5,
    border: 0xb4b5b9,
    foreground: 0x3760bf,
    muted_foreground: 0x6172b0,
    placeholder: 0x848cb5,
    primary: 0x2e7de9,
    primary_foreground: 0xffffff,
    secondary: 0xc4c8da,
    accent: 0xd0d5e3,
    link: 0x007197,
    success: 0x587539,
    warning: 0x8c6c3e,
    error: 0xf52a65,
    graph_colors: [
        0x2e7de9, 0x587539, 0x9854f1, 0x8c6c3e, 0xf52a65, 0x007197, 0xb15c00, 0x387068,
    ],
};

const CATPPUCCIN_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x1e1e2e,
    sidebar: 0x181825,
    card: 0x262637,
    border: 0x313244,
    foreground: 0xcdd6f4,
    muted_foreground: 0xa6adc8,
    placeholder: 0x6c7086,
    primary: 0x89b4fa,
    primary_foreground: 0x11111b,
    secondary: 0x313244,
    accent: 0x45475a,
    link: 0x89dceb,
    success: 0xa6e3a1,
    warning: 0xf9e2af,
    error: 0xf38ba8,
    graph_colors: [
        0x89b4fa, 0xa6e3a1, 0xcba6f7, 0xf9e2af, 0xf38ba8, 0x94e2d5, 0xfab387, 0x74c7ec,
    ],
};

const CATPPUCCIN_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xeff1f5,
    sidebar: 0xe6e9ef,
    card: 0xffffff,
    border: 0xccd0da,
    foreground: 0x4c4f69,
    muted_foreground: 0x6c6f85,
    placeholder: 0x8c8fa1,
    primary: 0x1e66f5,
    primary_foreground: 0xffffff,
    secondary: 0xdce0e8,
    accent: 0xe4e8f0,
    link: 0x04a5e5,
    success: 0x40a02b,
    warning: 0xdf8e1d,
    error: 0xd20f39,
    graph_colors: [
        0x1e66f5, 0x40a02b, 0x8839ef, 0xdf8e1d, 0xea76cb, 0x179299, 0xfe640b, 0x209fb5,
    ],
};

const NORD_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x2e3440,
    sidebar: 0x272c36,
    card: 0x3b4252,
    border: 0x4c566a,
    foreground: 0xeceff4,
    muted_foreground: 0xd8dee9,
    placeholder: 0x7b88a1,
    primary: 0x88c0d0,
    primary_foreground: 0x242933,
    secondary: 0x434c5e,
    accent: 0x4c566a,
    link: 0x81a1c1,
    success: 0xa3be8c,
    warning: 0xebcb8b,
    error: 0xbf616a,
    graph_colors: [
        0x88c0d0, 0xa3be8c, 0xb48ead, 0xebcb8b, 0xbf616a, 0x8fbcbb, 0xd08770, 0x81a1c1,
    ],
};

const NORD_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xeceff4,
    sidebar: 0xe5e9f0,
    card: 0xf8fafc,
    border: 0xcbd5e1,
    foreground: 0x2e3440,
    muted_foreground: 0x4c566a,
    placeholder: 0x7b88a1,
    primary: 0x5e81ac,
    primary_foreground: 0xffffff,
    secondary: 0xd8dee9,
    accent: 0xe0e6f0,
    link: 0x4c6f9c,
    success: 0x5c8549,
    warning: 0xb78428,
    error: 0xb04853,
    graph_colors: [
        0x5e81ac, 0x5c8549, 0x8f6188, 0xb78428, 0xb04853, 0x3b8686, 0xb86649, 0x4b779e,
    ],
};

const ONE_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x21252b,
    sidebar: 0x1b1e24,
    card: 0x282c34,
    border: 0x3a404c,
    foreground: 0xabb2bf,
    muted_foreground: 0x828997,
    placeholder: 0x5c6370,
    primary: 0x61afef,
    primary_foreground: 0x181a1f,
    secondary: 0x2c313c,
    accent: 0x353b45,
    link: 0x56b6c2,
    success: 0x98c379,
    warning: 0xe5c07b,
    error: 0xe06c75,
    graph_colors: [
        0x61afef, 0x98c379, 0xc678dd, 0xe5c07b, 0xe06c75, 0x56b6c2, 0xd19a66, 0x73c2fb,
    ],
};

const ONE_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xfafafa,
    sidebar: 0xf0f0f1,
    card: 0xffffff,
    border: 0xd8d9dc,
    foreground: 0x383a42,
    muted_foreground: 0x696c77,
    placeholder: 0xa0a1a7,
    primary: 0x4078f2,
    primary_foreground: 0xffffff,
    secondary: 0xeaeaeb,
    accent: 0xe5e7ee,
    link: 0x0184bc,
    success: 0x50a14f,
    warning: 0xc18401,
    error: 0xe45649,
    graph_colors: [
        0x4078f2, 0x50a14f, 0xa626a4, 0xc18401, 0xe45649, 0x0184bc, 0x986801, 0x3b82f6,
    ],
};

const GRUVBOX_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x282828,
    sidebar: 0x1d2021,
    card: 0x32302f,
    border: 0x504945,
    foreground: 0xebdbb2,
    muted_foreground: 0xbdae93,
    placeholder: 0x928374,
    primary: 0x83a598,
    primary_foreground: 0x1d2021,
    secondary: 0x3c3836,
    accent: 0x504945,
    link: 0x8ec07c,
    success: 0xb8bb26,
    warning: 0xfabd2f,
    error: 0xfb4934,
    graph_colors: [
        0x83a598, 0xb8bb26, 0xd3869b, 0xfabd2f, 0xfb4934, 0x8ec07c, 0xfe8019, 0x458588,
    ],
};

const GRUVBOX_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xfbf1c7,
    sidebar: 0xf2e5bc,
    card: 0xf9f5d7,
    border: 0xd5c4a1,
    foreground: 0x3c3836,
    muted_foreground: 0x665c54,
    placeholder: 0x928374,
    primary: 0x076678,
    primary_foreground: 0xfbf1c7,
    secondary: 0xebdbb2,
    accent: 0xe6d6ad,
    link: 0x427b58,
    success: 0x79740e,
    warning: 0xb57614,
    error: 0x9d0006,
    graph_colors: [
        0x076678, 0x79740e, 0x8f3f71, 0xb57614, 0x9d0006, 0x427b58, 0xaf3a03, 0x458588,
    ],
};

const GITHUB_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x0d1117,
    sidebar: 0x161b22,
    card: 0x1c2128,
    border: 0x30363d,
    foreground: 0xe6edf3,
    muted_foreground: 0x8b949e,
    placeholder: 0x6e7681,
    primary: 0x2f81f7,
    primary_foreground: 0xffffff,
    secondary: 0x21262d,
    accent: 0x283240,
    link: 0x58a6ff,
    success: 0x3fb950,
    warning: 0xd29922,
    error: 0xf85149,
    graph_colors: [
        0x58a6ff, 0x3fb950, 0xbc8cff, 0xd29922, 0xf778ba, 0x39c5cf, 0xffa657, 0x79c0ff,
    ],
};

const GITHUB_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xffffff,
    sidebar: 0xf6f8fa,
    card: 0xffffff,
    border: 0xd0d7de,
    foreground: 0x1f2328,
    muted_foreground: 0x656d76,
    placeholder: 0x8c959f,
    primary: 0x0969da,
    primary_foreground: 0xffffff,
    secondary: 0xeef1f5,
    accent: 0xeaf2fb,
    link: 0x0969da,
    success: 0x1a7f37,
    warning: 0x9a6700,
    error: 0xcf222e,
    graph_colors: [
        0x0969da, 0x1a7f37, 0x8250df, 0x9a6700, 0xbf3989, 0x1b7c83, 0xbc4c00, 0x0550ae,
    ],
};

const ROSE_PINE_DARK: GitVeinColors = GitVeinColors {
    is_dark: true,
    background: 0x191724,
    sidebar: 0x1f1d2e,
    card: 0x26233a,
    border: 0x403d52,
    foreground: 0xe0def4,
    muted_foreground: 0x908caa,
    placeholder: 0x6e6a86,
    primary: 0xc4a7e7,
    primary_foreground: 0x191724,
    secondary: 0x2a273f,
    accent: 0x393552,
    link: 0x9ccfd8,
    success: 0x31748f,
    warning: 0xf6c177,
    error: 0xeb6f92,
    graph_colors: [
        0xc4a7e7, 0x9ccfd8, 0xebbcba, 0xf6c177, 0xeb6f92, 0x31748f, 0xea9a97, 0x908caa,
    ],
};

const ROSE_PINE_LIGHT: GitVeinColors = GitVeinColors {
    is_dark: false,
    background: 0xfaf4ed,
    sidebar: 0xfffaf3,
    card: 0xf2e9e1,
    border: 0xdfdad9,
    foreground: 0x575279,
    muted_foreground: 0x797593,
    placeholder: 0x9893a5,
    primary: 0x907aa9,
    primary_foreground: 0xfaf4ed,
    secondary: 0xeee5dc,
    accent: 0xe7dcd3,
    link: 0x286983,
    success: 0x56949f,
    warning: 0xea9d34,
    error: 0xb4637a,
    graph_colors: [
        0x907aa9, 0x286983, 0xd7827e, 0xea9d34, 0xb4637a, 0x56949f, 0xc4755b, 0x6e6a86,
    ],
};

impl GitVeinColors {
    pub fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            DARK_COLORS
        } else {
            LIGHT_COLORS
        }
    }

    pub fn for_preset(preset: ThemePreset, is_dark: bool) -> Self {
        match (preset, is_dark) {
            (ThemePreset::Gitvein, true) => DARK_COLORS,
            (ThemePreset::Gitvein, false) => LIGHT_COLORS,
            (ThemePreset::TokyoNight, true) => TOKYO_NIGHT_DARK,
            (ThemePreset::TokyoNight, false) => TOKYO_NIGHT_LIGHT,
            (ThemePreset::Catppuccin, true) => CATPPUCCIN_DARK,
            (ThemePreset::Catppuccin, false) => CATPPUCCIN_LIGHT,
            (ThemePreset::Nord, true) => NORD_DARK,
            (ThemePreset::Nord, false) => NORD_LIGHT,
            (ThemePreset::OneDark, true) => ONE_DARK,
            (ThemePreset::OneDark, false) => ONE_LIGHT,
            (ThemePreset::Gruvbox, true) => GRUVBOX_DARK,
            (ThemePreset::Gruvbox, false) => GRUVBOX_LIGHT,
            (ThemePreset::Github, true) => GITHUB_DARK,
            (ThemePreset::Github, false) => GITHUB_LIGHT,
            (ThemePreset::RosePine, true) => ROSE_PINE_DARK,
            (ThemePreset::RosePine, false) => ROSE_PINE_LIGHT,
        }
    }

    pub fn with_alpha(hex: u32, alpha: f32) -> Hsla {
        let mut c: Hsla = rgb(hex).into();
        c.a = alpha;
        c
    }
}

pub fn resolve_is_dark(mode: ThemeMode, window: Option<&Window>) -> bool {
    match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => window
            .map(|w| {
                matches!(
                    w.appearance(),
                    gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
                )
            })
            .unwrap_or(true),
    }
}

/// Maps GitVein's UI locale to the locale tag used by `gpui-component`'s built-in translations.
pub fn component_locale_code(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "zh-CN",
        Locale::EnUs => "en",
    }
}

/// Projects a [`GitVeinColors`] palette onto `gpui-component`'s [`ThemeColor`] table so all
/// built-in widgets (`SearchPanel`, `Input`, `Button`, `DockArea`/`TabBar`, `PopupMenu`,
/// `Scrollbar`, `TextView`) stay visually consistent across every preset and dark/light mode.
fn sync_component_theme_colors(colors: GitVeinColors, c: &mut ThemeColor) {
    let bg: Hsla = rgb(colors.background).into();
    let fg: Hsla = rgb(colors.foreground).into();
    let muted_fg: Hsla = rgb(colors.muted_foreground).into();
    let card: Hsla = rgb(colors.card).into();
    let sidebar: Hsla = rgb(colors.sidebar).into();
    let border: Hsla = rgb(colors.border).into();
    let primary: Hsla = rgb(colors.primary).into();
    let primary_fg: Hsla = rgb(colors.primary_foreground).into();
    let secondary: Hsla = rgb(colors.secondary).into();
    let accent: Hsla = rgb(colors.accent).into();
    let link: Hsla = rgb(colors.link).into();
    let success: Hsla = rgb(colors.success).into();
    let warning: Hsla = rgb(colors.warning).into();
    let danger: Hsla = rgb(colors.error).into();
    let active_darken = if colors.is_dark { 0.2 } else { 0.1 };

    c.background = bg;
    c.foreground = fg;
    c.sidebar = sidebar;
    c.sidebar_foreground = fg;
    c.sidebar_border = border;
    c.sidebar_accent = accent;
    c.sidebar_accent_foreground = fg;
    c.sidebar_primary = primary;
    c.sidebar_primary_foreground = primary_fg;
    c.border = border;
    c.input = border;
    c.ring = primary;
    c.caret = primary;

    c.button = card;
    c.button_foreground = fg;
    c.button_hover = accent;
    c.button_active = accent.darken(active_darken);

    c.primary = primary;
    c.primary_foreground = primary_fg;
    c.primary_hover = bg.blend(primary.opacity(0.9));
    c.primary_active = primary.darken(active_darken);
    c.button_primary = c.primary;
    c.button_primary_foreground = primary_fg;
    c.button_primary_hover = c.primary_hover;
    c.button_primary_active = c.primary_active;

    c.secondary = secondary;
    c.secondary_foreground = fg;
    c.secondary_hover = accent;
    c.secondary_active = if colors.is_dark {
        accent.lighten(0.08)
    } else {
        accent.darken(0.06)
    };
    c.button_secondary = c.secondary;
    c.button_secondary_foreground = fg;
    c.button_secondary_hover = c.secondary_hover;
    c.button_secondary_active = c.secondary_active;

    c.accent = accent;
    c.accent_foreground = fg;
    c.accordion = bg;
    c.group_box = card;
    c.group_box_foreground = fg;
    c.muted = secondary;
    c.muted_foreground = muted_fg;
    c.popover = card;
    c.popover_foreground = fg;

    c.list = bg;
    c.list_even = bg;
    c.list_head = sidebar;
    c.list_hover = accent;
    c.list_active = accent;
    c.list_active_border = primary;
    c.list_highlight_foreground = primary;

    c.link = link;
    c.link_hover = if colors.is_dark {
        link.lighten(0.1)
    } else {
        link.darken(0.1)
    };
    c.link_active = link.darken(active_darken);

    c.success = success;
    c.success_foreground = primary_fg;
    c.warning = warning;
    c.warning_foreground = primary_fg;
    c.danger = danger;
    c.danger_foreground = primary_fg;
    c.danger_hover = bg.blend(danger.opacity(0.9));
    c.danger_active = danger.darken(active_darken);

    c.tab_bar = sidebar;
    c.tab_bar_segmented = secondary;
    c.tab = gpui::transparent_black();
    c.tab_active = bg;
    c.tab_foreground = muted_fg;
    c.tab_active_foreground = fg;
    c.drag_border = primary.opacity(0.65);
    c.drop_target = primary.opacity(0.2);

    c.scrollbar = gpui::transparent_black();
    c.scrollbar_thumb = GitVeinColors::with_alpha(colors.muted_foreground, 0.35);
    c.scrollbar_thumb_hover = GitVeinColors::with_alpha(colors.muted_foreground, 0.58);

    c.title_bar = sidebar;
    c.title_bar_border = border;
    c.status_bar = sidebar;
    c.status_bar_border = border;
    c.window_border = border;
    c.selection = GitVeinColors::with_alpha(colors.primary, 0.28);
}

/// Applies theme mode, color preset, locale, UI scale, typography, and density to `gpui-component`
/// and returns the resolved appearance snapshot for GitVein's custom views.
pub fn apply_appearance(
    ui: &UiConfig,
    mut window: Option<&mut Window>,
    cx: &mut App,
) -> AppearanceSettings {
    gpui_component::set_locale(component_locale_code(ui.locale));

    let is_dark = resolve_is_dark(ui.theme, window.as_deref());
    let comp_mode = if is_dark {
        ComponentThemeMode::Dark
    } else {
        ComponentThemeMode::Light
    };

    let colors = GitVeinColors::for_preset(ui.theme_preset, is_dark);
    let ui_font = ui
        .ui_font_family
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| SharedString::from(s.to_string()));
    let mono_font = ui
        .font_family
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| SharedString::from(s.to_string()));

    let mut settings = AppearanceSettings::from_metrics(
        colors,
        ui.ui_scale,
        ui.font_size,
        ui_font.clone(),
        mono_font.clone(),
        ui.density,
    );
    settings.locale = ui.locale;

    if let Some(win) = window.as_deref_mut() {
        win.set_rem_size(px(settings.rem_px()));
        #[cfg(target_os = "macos")]
        {
            let y = ((settings.titlebar_height() - 14.0) * 0.5).max(6.0);
            win.set_traffic_light_position(gpui::point(px(12.0), px(y)));
        }
    }

    Theme::change(comp_mode, window, cx);
    let rem_px = settings.rem_px();
    let effective_code_px = settings.effective_code_px;
    Theme::update(cx, |theme| {
        sync_component_theme_colors(colors, &mut theme.colors);

        theme.font_size = px(rem_px);
        theme.mono_font_size = px(effective_code_px);
        if let Some(f) = ui_font {
            theme.font_family = f;
        }
        if let Some(f) = mono_font {
            theme.mono_font_family = f;
        }
    });

    crate::git_graph::graph_canvas::reset_branch_sprite_budget(cx);

    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_have_valid_dark_and_light_palettes() {
        for preset in ThemePreset::ALL {
            let dark = GitVeinColors::for_preset(preset, true);
            let light = GitVeinColors::for_preset(preset, false);
            assert!(dark.is_dark);
            assert!(!light.is_dark);
            assert_ne!(dark.background, dark.foreground);
            assert_ne!(light.background, light.foreground);
            assert_ne!(dark.background, light.background);
            for color in dark.graph_colors.iter().chain(light.graph_colors.iter()) {
                assert_ne!(*color, 0);
            }
        }
    }

    #[test]
    fn appearance_scaling_bounds_and_row_height_safety() {
        let base = AppearanceSettings::from_metrics(
            DARK_COLORS,
            1.0,
            13.0,
            None,
            None,
            UiDensity::Comfortable,
        );
        assert_eq!(base.rem_px(), 16.0);
        assert_eq!(base.effective_code_px, 13.0);
        assert!(base.code_line_height_px >= base.effective_code_px + 4.0);
        assert_eq!(base.tree_row_height(), 26.0);
        assert_eq!(base.graph_row_height(), 28.0);

        let zoomed = AppearanceSettings::from_metrics(
            DARK_COLORS,
            1.5,
            20.0,
            None,
            None,
            UiDensity::Compact,
        );
        assert_eq!(zoomed.rem_px(), 24.0);
        assert_eq!(zoomed.effective_code_px, 30.0);
        assert!(zoomed.code_line_height_px >= 44.0);
        assert!(zoomed.tree_row_height() >= 30.0);
        assert!(zoomed.graph_row_height() >= 32.0);

        let small = AppearanceSettings::from_metrics(
            DARK_COLORS,
            0.8,
            12.0,
            None,
            None,
            UiDensity::Compact,
        );
        assert_eq!(small.titlebar_height(), 30.0);
        assert_eq!(small.effective_code_px, 10.0);
    }

    #[test]
    fn component_locale_code_maps_all_supported_locales() {
        assert_eq!(component_locale_code(Locale::ZhCn), "zh-CN");
        assert_eq!(component_locale_code(Locale::EnUs), "en");
    }

    #[test]
    fn sync_component_theme_colors_keeps_button_tab_and_drag_tokens_in_sync() {
        for preset in ThemePreset::ALL {
            for is_dark in [true, false] {
                let palette = GitVeinColors::for_preset(preset, is_dark);
                let mut theme_colors = if is_dark {
                    *ThemeColor::dark()
                } else {
                    *ThemeColor::light()
                };
                sync_component_theme_colors(palette, &mut theme_colors);

                let expected_card: Hsla = rgb(palette.card).into();
                let expected_fg: Hsla = rgb(palette.foreground).into();
                let expected_sidebar: Hsla = rgb(palette.sidebar).into();
                let expected_bg: Hsla = rgb(palette.background).into();
                let expected_accent: Hsla = rgb(palette.accent).into();
                let expected_border: Hsla = rgb(palette.border).into();

                assert_eq!(theme_colors.button, expected_card);
                assert_eq!(theme_colors.button_foreground, expected_fg);
                assert_eq!(theme_colors.button_hover, expected_accent);
                assert_eq!(theme_colors.secondary_hover, expected_accent);
                assert_ne!(theme_colors.secondary_active, expected_card);
                assert_eq!(theme_colors.tab_bar, expected_sidebar);
                assert_eq!(theme_colors.tab_active, expected_bg);
                assert_eq!(theme_colors.tab_active_foreground, expected_fg);
                assert_eq!(theme_colors.window_border, expected_border);
            }
        }
    }
}
