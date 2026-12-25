//! Lightweight UI localization (`ZhCn` / `EnUs`) and platform-aware shortcut formatting.

mod context_menu;
mod editor;
mod git_graph;
mod search;
mod settings;
mod workbench;

/// Active UI locale for GitVein's interface strings (aliased directly to `gitvein_config::Locale`).
pub use gitvein_config::Locale as UiLocale;

pub use context_menu::ContextMenuStrings;
pub use editor::EditorStrings;
pub use git_graph::GitGraphStrings;
pub use search::SearchStrings;
pub use settings::SettingsStrings;
pub use workbench::{
    DialogStrings, FsDialogStrings, SidebarStrings, StatusbarStrings, TitlebarStrings,
};

/// Primary command modifier label for the current platform (`"⌘"` on macOS, `"Ctrl+"` elsewhere).
pub const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};

/// Secondary option/alt modifier label for the current platform.
pub const ALT_KEY: &str = if cfg!(target_os = "macos") {
    "⌥"
} else {
    "Alt+"
};

/// Shift modifier label for the current platform.
pub const SHIFT_KEY: &str = if cfg!(target_os = "macos") {
    "⇧"
} else {
    "Shift+"
};

/// Formats a primary-modifier keyboard shortcut for the current platform.
///
/// Examples:
/// - `shortcut("S")` -> `"⌘S"` on macOS, `"Ctrl+S"` on Linux/Windows
/// - `shortcut("P")` -> `"⌘P"` on macOS, `"Ctrl+P"` on Linux/Windows
/// - `shortcut("Shift+F")` -> `"⌘⇧F"` on macOS, `"Ctrl+Shift+F"` on Linux/Windows
/// - `shortcut("Alt+F")` -> `"⌘⌥F"` on macOS, `"Ctrl+Alt+F"` on Linux/Windows
pub fn shortcut(keys: &str) -> String {
    fmt_shortcut(keys)
}

/// Formats a primary-modifier keyboard shortcut for the current platform.
pub fn fmt_shortcut(keys: &str) -> String {
    fmt_shortcut_for_platform(keys, cfg!(target_os = "macos"))
}

/// Formats a primary-modifier keyboard shortcut for an explicit platform (`is_macos`).
pub fn fmt_shortcut_for_platform(keys: &str, is_macos: bool) -> String {
    let mut rest = keys.trim();
    let mut has_shift = false;
    let mut has_alt = false;

    loop {
        if let Some(next) = rest
            .strip_prefix("Shift+")
            .or_else(|| rest.strip_prefix("shift+"))
        {
            has_shift = true;
            rest = next;
        } else if let Some(next) = rest
            .strip_prefix("Alt+")
            .or_else(|| rest.strip_prefix("alt+"))
        {
            has_alt = true;
            rest = next;
        } else {
            break;
        }
    }

    if is_macos {
        let mut out = String::from("⌘");
        if has_alt {
            out.push('⌥');
        }
        if has_shift {
            out.push('⇧');
        }
        out.push_str(rest);
        out
    } else {
        let mut out = String::from("Ctrl+");
        if has_shift {
            out.push_str("Shift+");
        }
        if has_alt {
            out.push_str("Alt+");
        }
        out.push_str(rest);
        out
    }
}

/// Complete localized UI string catalog.
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub titlebar: TitlebarStrings,
    pub sidebar: SidebarStrings,
    pub settings: SettingsStrings,
    pub git_graph: GitGraphStrings,
    pub editor: EditorStrings,
    pub search: SearchStrings,
    pub statusbar: StatusbarStrings,
    pub dialog: DialogStrings,
    pub context_menu: ContextMenuStrings,
    pub fs_dialog: FsDialogStrings,
}

/// Alias matching SDD-08 naming (`UiStrings`).
pub type UiStrings = Strings;

static ZH_CN: Strings = Strings {
    titlebar: workbench::TITLEBAR_ZH_CN,
    sidebar: workbench::SIDEBAR_ZH_CN,
    settings: settings::ZH_CN,
    git_graph: git_graph::ZH_CN,
    editor: editor::ZH_CN,
    search: search::ZH_CN,
    statusbar: workbench::STATUSBAR_ZH_CN,
    dialog: workbench::DIALOG_ZH_CN,
    context_menu: context_menu::ZH_CN,
    fs_dialog: workbench::FS_DIALOG_ZH_CN,
};

static EN_US: Strings = Strings {
    titlebar: workbench::TITLEBAR_EN_US,
    sidebar: workbench::SIDEBAR_EN_US,
    settings: settings::EN_US,
    git_graph: git_graph::EN_US,
    editor: editor::EN_US,
    search: search::EN_US,
    statusbar: workbench::STATUSBAR_EN_US,
    dialog: workbench::DIALOG_EN_US,
    context_menu: context_menu::EN_US,
    fs_dialog: workbench::FS_DIALOG_EN_US,
};

/// Returns the static localized string table for `locale`.
pub const fn strings(locale: UiLocale) -> &'static Strings {
    match locale {
        UiLocale::ZhCn => &ZH_CN,
        UiLocale::EnUs => &EN_US,
    }
}

#[cfg(test)]
pub(super) fn assert_entries_non_empty(entries: &[(&str, &str)], label: &str) {
    for &(key, value) in entries {
        assert!(
            !value.trim().is_empty(),
            "locale {label} has empty string for {key}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_all_non_empty(s: &Strings, label: &str) {
        workbench::assert_titlebar_non_empty(&s.titlebar, label);
        workbench::assert_sidebar_non_empty(&s.sidebar, label);
        settings::assert_non_empty(&s.settings, label);
        git_graph::assert_non_empty(&s.git_graph, label);
        editor::assert_non_empty(&s.editor, label);
        search::assert_non_empty(&s.search, label);
        workbench::assert_statusbar_non_empty(&s.statusbar, label);
        workbench::assert_dialog_non_empty(&s.dialog, label);
        context_menu::assert_non_empty(&s.context_menu, label);
        workbench::assert_fs_dialog_non_empty(&s.fs_dialog, label);
    }

    #[test]
    fn all_locales_have_non_empty_strings() {
        for locale in UiLocale::ALL {
            assert!(!locale.code().is_empty());
            assert!(!locale.display_name().is_empty());
            assert_all_non_empty(strings(locale), locale.code());
        }
        assert_all_non_empty(strings(UiLocale::ZhCn), "zh-CN");
        assert_all_non_empty(strings(UiLocale::EnUs), "en-US");
        assert_ne!(
            strings(UiLocale::ZhCn).settings.title,
            strings(UiLocale::EnUs).settings.title
        );
        assert_eq!(strings(UiLocale::EnUs).settings.format_depth(1), "1 level");
        assert_eq!(strings(UiLocale::EnUs).settings.format_depth(4), "4 levels");
        assert_eq!(strings(UiLocale::ZhCn).settings.format_depth(1), "1 层");
        assert_eq!(strings(UiLocale::ZhCn).settings.format_depth(4), "4 层");
        assert_eq!(UiLocale::from_code("en-US"), UiLocale::EnUs);
        assert_eq!(UiLocale::from_code("zh-CN"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_code("unknown"), UiLocale::ZhCn);
    }

    #[test]
    fn shortcut_formatting_for_macos_and_other_platforms() {
        assert_eq!(fmt_shortcut_for_platform("S", true), "⌘S");
        assert_eq!(fmt_shortcut_for_platform("S", false), "Ctrl+S");
        assert_eq!(fmt_shortcut_for_platform("P", true), "⌘P");
        assert_eq!(fmt_shortcut_for_platform("P", false), "Ctrl+P");
        assert_eq!(fmt_shortcut_for_platform("Shift+F", true), "⌘⇧F");
        assert_eq!(fmt_shortcut_for_platform("Shift+F", false), "Ctrl+Shift+F");
        assert_eq!(fmt_shortcut_for_platform("Alt+F", true), "⌘⌥F");
        assert_eq!(fmt_shortcut_for_platform("Alt+F", false), "Ctrl+Alt+F");
        assert_eq!(fmt_shortcut_for_platform("+", true), "⌘+");
        assert_eq!(fmt_shortcut_for_platform("+", false), "Ctrl++");
        assert_eq!(fmt_shortcut_for_platform(",", true), "⌘,");
        assert_eq!(fmt_shortcut_for_platform(",", false), "Ctrl+,");

        let expected_s = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        assert_eq!(shortcut("S"), expected_s);
        assert_eq!(fmt_shortcut("S"), expected_s);
        assert!(shortcut("S").starts_with(MOD_KEY));
    }
}
