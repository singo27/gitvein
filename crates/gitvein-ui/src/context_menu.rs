//! Window-level single-instance context menu host (`ContextMenuHost`),
//! unified `ContextTarget` descriptors covering all 9 SDD-08 interactive surfaces,
//! and pure GPUI-free helper utilities for clipboard formatting and Dock tab batch-closing.

use std::path::PathBuf;

use gitvein_git::{DiffDocument, DiffHunk, DiffLineKind};
use gitvein_workspace::RepoId;
use gpui::{
    anchored, deferred, div, px, Context, DismissEvent, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point, Styled,
    Subscription, Window,
};
use gpui_component::menu::PopupMenu;

/// Shared builder closure used by sub-views and event requests to construct a themed
/// [`PopupMenu`] hosted by `WorkbenchWindow`'s single-instance [`ContextMenuHost`].
pub type ContextMenuBuilder =
    std::rc::Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>;

/// Window-unique context menu target identifier covering all 9 SDD-08 surfaces.
///
/// Used both for action dispatch and for non-destructive right-click row highlighting
/// that remains orthogonal to left-click selection state (e.g., dual-commit comparison).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    // 1. Workspace Rail
    WorkspaceRailItem {
        workspace_id: String,
    },
    WorkspaceRailEmpty,
    // 2. File Tree Sidebar
    FileTreeFile {
        root: PathBuf,
        path: PathBuf,
        repo_id: Option<RepoId>,
    },
    FileTreeDir {
        root: PathBuf,
        path: PathBuf,
        is_root: bool,
        repo_id: Option<RepoId>,
    },
    FileTreeEmpty {
        root: Option<PathBuf>,
    },
    // 3. Dock Tabs
    DockDocTab {
        path: PathBuf,
    },
    DockGraphTab {
        repo_id: RepoId,
    },
    // 4. Code Editor & Markdown Preview
    EditorText {
        path: PathBuf,
        line: Option<usize>,
        is_markdown: bool,
        is_dirty: bool,
    },
    MarkdownPreview {
        path: PathBuf,
    },
    // 5. Git Graph Commits & Uncommitted Row
    GitGraphCommit {
        repo_id: RepoId,
        commit_hash: String,
    },
    GitGraphUncommitted {
        repo_id: RepoId,
    },
    // 6. Git Graph Inspector
    GitInspectorFile {
        repo_id: RepoId,
        repo_root: PathBuf,
        rel_path: String,
        is_deleted: bool,
    },
    // 7. Git Diff View
    GitDiffLine {
        repo_id: RepoId,
        repo_root: PathBuf,
        rel_path: String,
        new_lineno: Option<usize>,
        hunk_index: usize,
    },
    // 8. Global Content Search
    SearchFileGroup {
        path: PathBuf,
    },
    SearchMatchRow {
        path: PathBuf,
        line_number: usize,
    },
    // 9. Auxiliary Surfaces (Status Bar & Settings)
    StatusBarRepo {
        repo_id: RepoId,
    },
    SettingsPathCard {
        path: PathBuf,
    },
}

/// Trait implemented by the window coordinator (e.g. `WorkbenchWindow`) that owns a
/// [`ContextMenuHost`] so `DismissEvent` and backdrop listeners can close it cleanly
/// and synchronize non-destructive highlights across child views.
pub trait ContextMenuOwner: Sized + 'static {
    fn context_menu_host_mut(&mut self) -> &mut ContextMenuHost;

    /// Called after the context menu is dismissed via `DismissEvent` or the overlay
    /// backdrop (outside click or wheel scroll) so the owner can clear child-view highlights.
    fn on_context_menu_dismissed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// Single-instance window-level context menu coordinator backed by `gpui-component`'s
/// themed [`PopupMenu`].
#[derive(Default)]
pub struct ContextMenuHost {
    menu: Option<Entity<PopupMenu>>,
    menu_focus: Option<FocusHandle>,
    position: Point<Pixels>,
    target: Option<ContextTarget>,
    previous_focus: Option<FocusHandle>,
    _dismiss_sub: Option<Subscription>,
}

impl ContextMenuOwner for ContextMenuHost {
    fn context_menu_host_mut(&mut self) -> &mut ContextMenuHost {
        self
    }
}

impl ContextMenuHost {
    /// Creates an idle (closed) context menu host.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when a context menu is currently open.
    pub fn is_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Returns the active [`ContextTarget`] while a menu is open, or `None` when closed.
    pub fn active_target(&self) -> Option<&ContextTarget> {
        self.target.as_ref()
    }

    /// Returns `true` when a menu is open and its active target matches `target`.
    ///
    /// Views use this to paint non-destructive right-click focus rings without
    /// altering left-click selection state.
    pub fn is_target(&self, target: &ContextTarget) -> bool {
        self.target.as_ref() == Some(target)
    }

    /// Returns the current anchor position in window coordinates.
    pub fn position(&self) -> Point<Pixels> {
        self.position
    }

    /// Closes any currently open menu, clears the active target highlight, and drops
    /// its `DismissEvent` subscription. Returns `true` if a menu was open.
    pub fn dismiss<V: 'static>(&mut self, cx: &mut Context<V>) -> bool {
        let was_open = self.menu.is_some() || self.target.is_some();
        self.menu = None;
        self.menu_focus = None;
        self.target = None;
        self.previous_focus = None;
        self._dismiss_sub = None;
        if was_open {
            cx.notify();
        }
        was_open
    }

    /// Closes any currently open menu and restores `previous_focus` when window focus is
    /// still on or inside the menu (or absent), avoiding stealing focus from newly opened dialogs.
    ///
    /// Uses the cached `menu_focus` handle instead of calling `menu.focus_handle(cx)` (which
    /// calls `Entity::read(cx)`), so calling `dismiss_in` synchronously from inside a
    /// `PopupMenuItem::on_click` callback never triggers a GPUI double-lease panic.
    pub fn dismiss_in<V: 'static>(&mut self, window: &mut Window, cx: &mut Context<V>) -> bool {
        let focus_still_on_menu = match self.menu_focus.as_ref() {
            Some(menu_focus) => {
                window.focused(cx).is_none()
                    || menu_focus.is_focused(window)
                    || menu_focus.contains_focused(window, cx)
            }
            None => false,
        };
        let restore = if focus_still_on_menu {
            self.previous_focus.clone()
        } else {
            None
        };

        let was_open = self.dismiss(cx);

        if let Some(handle) = restore {
            window.focus(&handle, cx);
        }
        was_open
    }

    /// Opens a single-instance themed [`PopupMenu`] at `position` for `target`.
    ///
    /// Any previously open menu is dismissed first. If `builder` produces an empty
    /// menu, nothing is opened and the host remains closed.
    pub fn open_at<V, F>(
        &mut self,
        position: Point<Pixels>,
        target: ContextTarget,
        builder: F,
        window: &mut Window,
        cx: &mut Context<V>,
    ) where
        V: ContextMenuOwner,
        F: FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
    {
        // Preserve the focus handle from before any menu opened so dismissing via
        // Escape or outside click restores focus without stealing it from newly opened dialogs.
        let prev_focus = if self.is_open() {
            self.previous_focus.clone()
        } else {
            window.focused(cx)
        };

        self.dismiss(cx);

        let menu = PopupMenu::build(window, cx, builder);
        if menu.read(cx).is_empty() {
            return;
        }

        let focus_handle = menu.focus_handle(cx);
        window.focus(&focus_handle, cx);

        let expected_id = menu.entity_id();
        let sub = cx.subscribe_in(
            &menu,
            window,
            move |owner: &mut V, emitter, _: &DismissEvent, window, cx| {
                let host = owner.context_menu_host_mut();
                let is_current = host.menu.as_ref().map(|m| m.entity_id()) == Some(expected_id)
                    || host.menu.as_ref() == Some(emitter);
                if !is_current {
                    return;
                }

                if host.dismiss_in(window, cx) {
                    owner.on_context_menu_dismissed(window, cx);
                }
            },
        );

        self.menu = Some(menu);
        self.menu_focus = Some(focus_handle);
        self.position = position;
        self.target = Some(target);
        self.previous_focus = prev_focus;
        self._dismiss_sub = Some(sub);
        cx.notify();
    }

    /// Renders the window-level deferred overlay when a menu is open.
    ///
    /// Uses `deferred(...).with_priority(1)` and `gpui::anchored().position(...).snap_to_window_with_margin(px(8.0))`
    /// so menus opened near window edges never clip, while a full-window transparent
    /// backdrop dismisses the menu on outside clicks or wheel scrolling.
    pub fn render_overlay<V: ContextMenuOwner>(
        &self,
        cx: &mut Context<V>,
    ) -> Option<impl IntoElement> {
        let menu = self.menu.clone()?;
        let position = self.position;

        let backdrop = div()
            .id("gitvein-context-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut V, _, window, cx| {
                    if this.context_menu_host_mut().dismiss_in(window, cx) {
                        this.on_context_menu_dismissed(window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this: &mut V, _, window, cx| {
                    if this.context_menu_host_mut().dismiss_in(window, cx) {
                        this.on_context_menu_dismissed(window, cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|this: &mut V, _, window, cx| {
                if this.context_menu_host_mut().dismiss_in(window, cx) {
                    this.on_context_menu_dismissed(window, cx);
                }
            }));

        Some(
            deferred(
                div()
                    .id("gitvein-context-menu-overlay")
                    .absolute()
                    .inset_0()
                    .child(backdrop)
                    .child(
                        anchored()
                            .position(position)
                            .snap_to_window_with_margin(px(8.0))
                            .child(menu),
                    ),
            )
            .with_priority(1),
        )
    }
}

/* ---------- Pure Formatting & Batch-Close Helpers ---------- */

/// Formats a Git commit summary as `<short_hash> <subject>` (using the first line of `subject`).
pub fn format_commit_summary(short_hash: &str, subject: &str) -> String {
    let hash = short_hash.trim();
    let subj = subject.lines().next().unwrap_or_default().trim();
    match (hash.is_empty(), subj.is_empty()) {
        (true, true) => String::new(),
        (true, false) => subj.to_string(),
        (false, true) => hash.to_string(),
        (false, false) => format!("{hash} {subj}"),
    }
}

/// Formats a `<path>:<line>` editor/search reference using a 1-based line number (clamped to >= 1).
pub fn format_path_line(path: &str, line: usize) -> String {
    format!("{}:{}", path, line.max(1))
}

/// Strips a single leading unified-diff prefix (`+`, `-`, or ` `) from a diff code line
/// while preserving all subsequent code indentation verbatim.
pub fn strip_diff_line_prefix(line: &str) -> &str {
    if let Some(first) = line.as_bytes().first() {
        if matches!(first, b'+' | b'-' | b' ') {
            return &line[1..];
        }
    }
    line
}

/// Formats a [`DiffHunk`] into a standard unified diff hunk string including its `@@ ... @@` header.
pub fn format_unified_hunk(hunk: &DiffHunk) -> String {
    let mut out = String::new();
    out.push_str(hunk.header.trim_end_matches(&['\r', '\n'][..]));
    for line in &hunk.lines {
        out.push('\n');
        let prefix = match line.kind {
            DiffLineKind::Context => ' ',
            DiffLineKind::Added => '+',
            DiffLineKind::Deleted => '-',
        };
        out.push(prefix);
        out.push_str(line.content.trim_end_matches(&['\r', '\n'][..]));
    }
    out
}

/// Formats an entire [`DiffDocument`] into a unified patch string, returning `None` for
/// binary, oversized, or hunk-less documents.
pub fn format_unified_file_diff(doc: &DiffDocument) -> Option<String> {
    let DiffDocument::Text { path, hunks, .. } = doc else {
        return None;
    };
    if hunks.is_empty() {
        return None;
    }

    let mut out = format!("--- a/{path}\n+++ b/{path}");
    for hunk in hunks {
        out.push('\n');
        out.push_str(&format_unified_hunk(hunk));
    }
    Some(out)
}

/// Scope for Dock tab batch-close commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabCloseScope {
    /// Close every tab in the pane except the anchor tab.
    Others,
    /// Close every tab strictly to the right of the anchor tab.
    ToRight,
    /// Close every tab in the pane.
    All,
}

/// Descriptor of an open tab in a Dock pane used to plan batch closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabCloseItem<Id> {
    pub id: Id,
    pub is_dirty: bool,
}

/// Pure batch-close plan partitioning targeted tabs into clean and dirty subsets
/// while preserving pane order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBatchClosePlan<Id> {
    pub targets: Vec<Id>,
    pub dirty_targets: Vec<Id>,
    pub clean_targets: Vec<Id>,
}

impl<Id> TabBatchClosePlan<Id> {
    pub fn empty() -> Self {
        Self {
            targets: Vec::new(),
            dirty_targets: Vec::new(),
            clean_targets: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn has_dirty(&self) -> bool {
        !self.dirty_targets.is_empty()
    }
}

/// Plans a Dock tab batch-close (`Others`, `ToRight`, or `All`) relative to `anchor_id`,
/// collecting both dirty tabs (for save-guard prompts) and clean tabs in pane order.
pub fn plan_tab_batch_close<Id: Clone + PartialEq>(
    tabs: &[TabCloseItem<Id>],
    anchor_id: &Id,
    scope: TabCloseScope,
) -> TabBatchClosePlan<Id> {
    let selected: Vec<&TabCloseItem<Id>> = match scope {
        TabCloseScope::Others => {
            if !tabs.iter().any(|t| &t.id == anchor_id) {
                return TabBatchClosePlan::empty();
            }
            tabs.iter().filter(|t| &t.id != anchor_id).collect()
        }
        TabCloseScope::ToRight => {
            let Some(anchor_idx) = tabs.iter().position(|t| &t.id == anchor_id) else {
                return TabBatchClosePlan::empty();
            };
            tabs.iter().skip(anchor_idx + 1).collect()
        }
        TabCloseScope::All => tabs.iter().collect(),
    };

    let mut plan = TabBatchClosePlan::empty();
    for tab in selected {
        plan.targets.push(tab.id.clone());
        if tab.is_dirty {
            plan.dirty_targets.push(tab.id.clone());
        } else {
            plan.clean_targets.push(tab.id.clone());
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_git::DiffLine;

    #[test]
    fn commit_summary_formats_hash_and_first_subject_line() {
        assert_eq!(
            format_commit_summary("a1b2c3d", "feat: add context menu"),
            "a1b2c3d feat: add context menu"
        );
        assert_eq!(
            format_commit_summary("  a1b2c3d  ", "  fix: trim\nbody line  "),
            "a1b2c3d fix: trim"
        );
        assert_eq!(format_commit_summary("a1b2c3d", "   "), "a1b2c3d");
        assert_eq!(format_commit_summary("", "only subject"), "only subject");
        assert_eq!(format_commit_summary(" ", " "), "");
    }

    #[test]
    fn path_line_formats_one_based_reference() {
        assert_eq!(format_path_line("src/main.rs", 42), "src/main.rs:42");
        assert_eq!(format_path_line("docs/README.md", 1), "docs/README.md:1");
        assert_eq!(format_path_line("src/lib.rs", 0), "src/lib.rs:1");
    }

    #[test]
    fn strip_diff_line_prefix_removes_only_single_diff_marker() {
        assert_eq!(strip_diff_line_prefix("+    let x = 1;"), "    let x = 1;");
        assert_eq!(strip_diff_line_prefix("-old_call()"), "old_call()");
        assert_eq!(strip_diff_line_prefix("     indented"), "    indented");
        assert_eq!(strip_diff_line_prefix("+"), "");
        assert_eq!(strip_diff_line_prefix("+ "), " ");
        assert_eq!(strip_diff_line_prefix("++double_plus"), "+double_plus");
        assert_eq!(strip_diff_line_prefix("plain_code()"), "plain_code()");
        assert_eq!(strip_diff_line_prefix(""), "");
    }

    #[test]
    fn format_unified_hunk_and_file_diff_preserve_prefixes_and_header() {
        let hunk = DiffHunk {
            header: "@@ -10,3 +10,4 @@".to_string(),
            old_start: 10,
            old_count: 3,
            new_start: 10,
            new_count: 4,
            lines: vec![
                DiffLine {
                    kind: DiffLineKind::Context,
                    old_lineno: Some(10),
                    new_lineno: Some(10),
                    content: "fn main() {".to_string(),
                    emphasized_ranges: Vec::new(),
                },
                DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_lineno: Some(11),
                    new_lineno: None,
                    content: "    println!(\"old\");".to_string(),
                    emphasized_ranges: Vec::new(),
                },
                DiffLine {
                    kind: DiffLineKind::Added,
                    old_lineno: None,
                    new_lineno: Some(11),
                    content: "    println!(\"new\");".to_string(),
                    emphasized_ranges: Vec::new(),
                },
                DiffLine {
                    kind: DiffLineKind::Added,
                    old_lineno: None,
                    new_lineno: Some(12),
                    content: "    println!(\"extra\");".to_string(),
                    emphasized_ranges: Vec::new(),
                },
            ],
            split_rows: Vec::new(),
        };

        let expected_hunk = concat!(
            "@@ -10,3 +10,4 @@\n",
            " fn main() {\n",
            "-    println!(\"old\");\n",
            "+    println!(\"new\");\n",
            "+    println!(\"extra\");"
        );
        assert_eq!(format_unified_hunk(&hunk), expected_hunk);

        let doc = DiffDocument::Text {
            path: "src/main.rs".to_string(),
            hunks: vec![hunk],
            total_additions: 2,
            total_deletions: 1,
            old_line_count: 12,
            new_line_count: 13,
        };
        assert_eq!(
            format_unified_file_diff(&doc).as_deref(),
            Some(format!("--- a/src/main.rs\n+++ b/src/main.rs\n{expected_hunk}").as_str())
        );

        let binary_doc = DiffDocument::Binary {
            path: "logo.png".to_string(),
            size_bytes: Some(128),
        };
        assert!(format_unified_file_diff(&binary_doc).is_none());
    }

    #[test]
    fn plan_tab_batch_close_handles_others_right_all_and_dirty_split() {
        let tabs = vec![
            TabCloseItem {
                id: "a",
                is_dirty: true,
            },
            TabCloseItem {
                id: "b",
                is_dirty: false,
            },
            TabCloseItem {
                id: "c",
                is_dirty: true,
            },
            TabCloseItem {
                id: "d",
                is_dirty: false,
            },
        ];

        // Others around "b"
        let others = plan_tab_batch_close(&tabs, &"b", TabCloseScope::Others);
        assert_eq!(others.targets, vec!["a", "c", "d"]);
        assert_eq!(others.dirty_targets, vec!["a", "c"]);
        assert_eq!(others.clean_targets, vec!["d"]);
        assert!(others.has_dirty());

        // Right of "b"
        let right = plan_tab_batch_close(&tabs, &"b", TabCloseScope::ToRight);
        assert_eq!(right.targets, vec!["c", "d"]);
        assert_eq!(right.dirty_targets, vec!["c"]);
        assert_eq!(right.clean_targets, vec!["d"]);

        // Right of last tab -> empty
        let right_last = plan_tab_batch_close(&tabs, &"d", TabCloseScope::ToRight);
        assert!(right_last.is_empty());
        assert!(!right_last.has_dirty());

        // All tabs
        let all = plan_tab_batch_close(&tabs, &"b", TabCloseScope::All);
        assert_eq!(all.targets, vec!["a", "b", "c", "d"]);
        assert_eq!(all.dirty_targets, vec!["a", "c"]);
        assert_eq!(all.clean_targets, vec!["b", "d"]);

        // Missing anchor for Others / ToRight -> empty (safe no-op)
        assert!(plan_tab_batch_close(&tabs, &"missing", TabCloseScope::Others).is_empty());
        assert!(plan_tab_batch_close(&tabs, &"missing", TabCloseScope::ToRight).is_empty());
        // Missing anchor for All still plans closing every tab
        assert_eq!(
            plan_tab_batch_close(&tabs, &"missing", TabCloseScope::All).targets,
            vec!["a", "b", "c", "d"]
        );
    }

    #[test]
    fn context_menu_host_starts_closed_and_matches_no_target() {
        let host = ContextMenuHost::new();
        assert!(!host.is_open());
        assert!(host.active_target().is_none());
        assert!(!host.is_target(&ContextTarget::WorkspaceRailEmpty));
    }
}
