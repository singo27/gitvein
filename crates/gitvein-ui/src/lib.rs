//! GPUI + `gpui-component` user interface crate for GitVein.

pub mod brand;
pub mod context_menu;
pub mod editor;
pub mod git_graph;
pub mod i18n;
pub mod linux_window;
pub mod search;
pub mod settings;
pub mod theme;
pub mod workbench;

use gpui::{actions, App, KeyBinding};

actions!(
    gitvein,
    [
        QuickOpenFile,
        OpenCommandPalette,
        OpenContentSearch,
        ToggleGitGraph,
        ToggleRepoOverview,
        ToggleSplitPane,
        ToggleSidebar,
        CloseActiveTab,
        SwitchWorkspace1,
        SwitchWorkspace2,
        SwitchWorkspace3,
        SwitchWorkspace4,
        SwitchWorkspace5,
        SwitchWorkspace6,
        SwitchWorkspace7,
        SwitchWorkspace8,
        SwitchWorkspace9,
        SaveDocument,
        FindInDocument,
        ReplaceInDocument,
        ToggleMarkdownMode,
        FocusGraphFilter,
        PrevDiffHunk,
        NextDiffHunk,
        OpenSettings,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        DismissOverlay,
    ]
);

/// Registers GitVein global and contextual keybindings (Linux/Windows `ctrl-*` and macOS `cmd-*`).
pub fn init(cx: &mut App) {
    cx.bind_keys([
        // Linux / Windows
        KeyBinding::new("ctrl-p", QuickOpenFile, None),
        KeyBinding::new("ctrl-shift-p", OpenCommandPalette, None),
        KeyBinding::new("ctrl-shift-p", OpenCommandPalette, Some("Input")),
        KeyBinding::new("ctrl-shift-f", OpenContentSearch, None),
        KeyBinding::new("ctrl-shift-f", OpenContentSearch, Some("Input")),
        KeyBinding::new("ctrl-g", ToggleGitGraph, None),
        KeyBinding::new("ctrl-shift-g", ToggleRepoOverview, None),
        KeyBinding::new("ctrl-shift-g", ToggleRepoOverview, Some("Input")),
        KeyBinding::new("ctrl-\\", ToggleSplitPane, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-w", CloseActiveTab, None),
        KeyBinding::new("ctrl-1", SwitchWorkspace1, None),
        KeyBinding::new("ctrl-2", SwitchWorkspace2, None),
        KeyBinding::new("ctrl-3", SwitchWorkspace3, None),
        KeyBinding::new("ctrl-4", SwitchWorkspace4, None),
        KeyBinding::new("ctrl-5", SwitchWorkspace5, None),
        KeyBinding::new("ctrl-6", SwitchWorkspace6, None),
        KeyBinding::new("ctrl-7", SwitchWorkspace7, None),
        KeyBinding::new("ctrl-8", SwitchWorkspace8, None),
        KeyBinding::new("ctrl-9", SwitchWorkspace9, None),
        KeyBinding::new("ctrl-s", SaveDocument, None),
        KeyBinding::new("ctrl-s", SaveDocument, Some("Input")),
        KeyBinding::new("ctrl-f", FindInDocument, None),
        KeyBinding::new("ctrl-f", FocusGraphFilter, Some("GitGraph")),
        KeyBinding::new("ctrl-h", ReplaceInDocument, None),
        KeyBinding::new("ctrl-shift-v", ToggleMarkdownMode, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ResetZoom, None),
        KeyBinding::new("escape", DismissOverlay, None),
        // Cross-platform diff hunk navigation
        KeyBinding::new("alt-up", PrevDiffHunk, None),
        KeyBinding::new("shift-f7", PrevDiffHunk, None),
        KeyBinding::new("alt-down", NextDiffHunk, None),
        KeyBinding::new("f7", NextDiffHunk, None),
        // macOS
        KeyBinding::new("cmd-p", QuickOpenFile, None),
        KeyBinding::new("cmd-shift-p", OpenCommandPalette, None),
        KeyBinding::new("cmd-shift-p", OpenCommandPalette, Some("Input")),
        KeyBinding::new("cmd-shift-f", OpenContentSearch, None),
        KeyBinding::new("cmd-shift-f", OpenContentSearch, Some("Input")),
        KeyBinding::new("cmd-g", ToggleGitGraph, None),
        KeyBinding::new("cmd-shift-g", ToggleRepoOverview, None),
        KeyBinding::new("cmd-shift-g", ToggleRepoOverview, Some("Input")),
        KeyBinding::new("cmd-\\", ToggleSplitPane, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-w", CloseActiveTab, None),
        KeyBinding::new("cmd-1", SwitchWorkspace1, None),
        KeyBinding::new("cmd-2", SwitchWorkspace2, None),
        KeyBinding::new("cmd-3", SwitchWorkspace3, None),
        KeyBinding::new("cmd-4", SwitchWorkspace4, None),
        KeyBinding::new("cmd-5", SwitchWorkspace5, None),
        KeyBinding::new("cmd-6", SwitchWorkspace6, None),
        KeyBinding::new("cmd-7", SwitchWorkspace7, None),
        KeyBinding::new("cmd-8", SwitchWorkspace8, None),
        KeyBinding::new("cmd-9", SwitchWorkspace9, None),
        KeyBinding::new("cmd-s", SaveDocument, None),
        KeyBinding::new("cmd-s", SaveDocument, Some("Input")),
        KeyBinding::new("cmd-f", FindInDocument, None),
        KeyBinding::new("cmd-f", FocusGraphFilter, Some("GitGraph")),
        KeyBinding::new("cmd-alt-f", ReplaceInDocument, None),
        KeyBinding::new("cmd-shift-v", ToggleMarkdownMode, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ResetZoom, None),
    ]);
}

pub use workbench::WorkbenchWindow;
