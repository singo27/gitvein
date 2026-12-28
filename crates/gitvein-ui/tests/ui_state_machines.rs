//! Headless UI state-machine integration tests for `gitvein-ui`.
//!
//! Runs deterministically without a display server on Linux, macOS, and Windows CI
//! (`cargo test -p gitvein-ui --test ui_state_machines`), covering every high-regression
//! UI state machine and presentation invariant across the workbench:
//!
//! 1. Command Palette registry, bilingual fuzzy search, highlight ranges, context gating & keyboard nav
//! 2. Multi-Repo Overview filtering, deterministic sorting, multi-token search & path formatting
//! 3. Dirty-document Save Prompt transition state machine
//! 4. File-system modal dialog validation, stem selection & Trash/Permanent fallback state machine
//! 5. Dock layout persistence, `PanelRegistryIndex` deduplication & revision-snapshot exclusion
//! 6. Context Menu host defaults, target distinctness, clipboard formatting & tab batch-close planning
//! 7. Diagnostics snapshot privacy & sanitization invariants (zero path/secret leakage)
//! 8. Diff syntax + intraline span merging, UTF-8 boundary safety & per-mode hunk row mapping
//! 9. Theme preset dark/light parity, appearance scaling/typography & bilingual `i18n` completeness
//! 10. Content Search row flattening & Editor image/revision/language helpers

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gitvein_config::{
    AppConfig, DiffMode, Locale, PersistedTab, ResolvedRoot, ThemeMode, ThemePreset, UiDensity,
    WorkspaceConfig, WorkspaceSessionState, MAX_UI_SCALE, MIN_UI_SCALE,
};
use gitvein_git::{
    compute_text_diff, DiffDocument, DiffHunk, DiffLine, DiffLineKind, INDEX_REVISION,
    WORKING_TREE_REVISION,
};
use gitvein_search::{ContentSearchResult, FileSearchGroup, LineMatch};
use gitvein_workspace::RepoId;
use gpui::{px, Axis, ImageFormat};
use gpui_component::dock::{DockAreaState, PanelId, PanelInfo, PanelState};

use gitvein_ui::context_menu::{
    format_commit_summary, format_path_line, format_unified_file_diff, format_unified_hunk,
    plan_tab_batch_close, strip_diff_line_prefix, ContextMenuHost, ContextTarget, TabCloseItem,
    TabCloseScope,
};
use gitvein_ui::editor::{
    clamp_image_zoom, detect_image_format, detect_language, format_file_size,
    format_revision_tab_title, is_supported_image_path, short_revision_hash, step_image_zoom_in,
    step_image_zoom_out, DEFAULT_IMAGE_ZOOM_PCT, MAX_IMAGE_ZOOM_PCT, MIN_IMAGE_ZOOM_PCT,
};
use gitvein_ui::git_graph::diff_view::{
    build_line_highlight_runs, find_syntax_for_path, has_hidden_context, highlight_single_line,
    intraline_emphasis_bg, resolve_highlight_style, FlatDiffRow, HighlightedDiff,
};
use gitvein_ui::i18n::{
    fmt_shortcut, fmt_shortcut_for_platform, shortcut, strings, UiLocale, ALT_KEY, MOD_KEY,
    SHIFT_KEY,
};
use gitvein_ui::search::{
    compute_highlight_ranges, filter_commands, first_enabled_index, flatten_search_rows,
    resolve_selected_command, step_selection, CommandContextFlags, CommandId, FlatSearchRow,
};
use gitvein_ui::settings::DiagnosticsSnapshot;
use gitvein_ui::theme::{resolve_is_dark, AppearanceSettings, GitVeinColors, DARK_COLORS};
use gitvein_ui::workbench::fs_dialog::{
    rename_stem_selection_range, validate_dialog_entry_name, FsDeleteMode, FsDialogEvent,
    FsDialogState, FsDirtyDocNotice, FsEntryKind, NameValidationError,
};
use gitvein_ui::workbench::{
    collect_persisted_doc_paths, compute_repo_overview_counts, filter_and_sort_repos,
    format_repo_relative_path, legacy_tabs_to_layout, parse_dock_area_state,
    strip_non_persisted_panel_states, DirtyDocSummary, PanelKey, PanelRegistryIndex,
    PendingDirtyAction, RepoOverviewCounts, RepoOverviewFilter, RepoOverviewItem,
    RestoredLayoutNode, RestoredPanelSpec, RevisionSnapshotKey, SaveProgressOutcome,
    SavePromptState,
};

/* ========================================================================= */
/* 1. Command Palette State Machine                                          */
/* ========================================================================= */

#[test]
fn command_palette_registry_has_complete_bilingual_metadata_and_platform_shortcuts() {
    assert_eq!(CommandId::ALL.len(), CommandId::REGISTRY.len());
    assert_eq!(CommandId::ALL.len(), 23);

    let mut seen = HashSet::new();
    for (idx, &cmd) in CommandId::ALL.iter().enumerate() {
        assert!(seen.insert(cmd), "duplicate CommandId in ALL: {cmd:?}");
        let desc = cmd.descriptor();
        assert_eq!(desc.id, cmd);
        assert_eq!(CommandId::REGISTRY[idx].id, cmd);
        assert!(!desc.aliases.trim().is_empty(), "empty aliases for {cmd:?}");

        for locale in UiLocale::ALL {
            assert!(
                !cmd.label(locale).trim().is_empty(),
                "empty label for {cmd:?} in {locale:?}"
            );
            assert!(
                !cmd.category_label(locale).trim().is_empty(),
                "empty category label for {cmd:?} in {locale:?}"
            );
        }

        match (
            cmd.shortcut_hint_for_platform(true),
            cmd.shortcut_hint_for_platform(false),
        ) {
            (Some(mac), Some(other)) => {
                assert!(
                    mac.starts_with('⌘') || mac.starts_with('⌥'),
                    "unexpected macOS shortcut {mac:?} for {cmd:?}"
                );
                assert!(
                    other.starts_with("Ctrl+") || other.starts_with("Alt+"),
                    "unexpected non-macOS shortcut {other:?} for {cmd:?}"
                );
                assert!(cmd.shortcut_hint().is_some());
            }
            (None, None) => {
                assert!(cmd.shortcut_hint().is_none());
            }
            (mac, other) => {
                panic!("asymmetric platform shortcut for {cmd:?}: {mac:?} vs {other:?}")
            }
        }
    }

    assert_eq!(
        CommandId::QuickOpen
            .shortcut_hint_for_platform(true)
            .as_deref(),
        Some("⌘P")
    );
    assert_eq!(
        CommandId::QuickOpen
            .shortcut_hint_for_platform(false)
            .as_deref(),
        Some("Ctrl+P")
    );
    assert_eq!(
        CommandId::PrevDiffHunk
            .shortcut_hint_for_platform(true)
            .as_deref(),
        Some("⌥↑")
    );
    assert_eq!(
        CommandId::NextDiffHunk
            .shortcut_hint_for_platform(false)
            .as_deref(),
        Some("Alt+↓")
    );
}

#[test]
fn command_palette_context_flags_gate_every_contextual_command() {
    let empty = CommandContextFlags::default();
    assert!(!CommandId::QuickOpen.is_enabled(&empty));
    assert!(!CommandId::WorkspaceSearch.is_enabled(&empty));
    assert!(!CommandId::RefreshWorkspace.is_enabled(&empty));
    assert!(!CommandId::ToggleGitGraph.is_enabled(&empty));
    assert!(!CommandId::ToggleRepoOverview.is_enabled(&empty));
    assert!(!CommandId::CloseActiveTab.is_enabled(&empty));
    assert!(!CommandId::SaveDocument.is_enabled(&empty));
    assert!(!CommandId::ToggleMarkdownPreview.is_enabled(&empty));
    assert!(!CommandId::PrevDiffHunk.is_enabled(&empty));
    assert!(!CommandId::NextDiffHunk.is_enabled(&empty));

    // Global commands stay enabled even with zero workspaces
    for global in [
        CommandId::ToggleSplitPane,
        CommandId::ToggleSidebar,
        CommandId::ToggleWorkspacePanel,
        CommandId::OpenSettings,
        CommandId::ThemeDark,
        CommandId::ThemeLight,
        CommandId::ThemeSystem,
        CommandId::CycleThemePreset,
        CommandId::ToggleLocale,
        CommandId::ZoomIn,
        CommandId::ZoomOut,
        CommandId::ZoomReset,
        CommandId::ExportDiagnostics,
    ] {
        assert!(
            global.is_enabled(&empty),
            "{global:?} should be globally enabled"
        );
    }

    // Active workspace with no repos
    let ws_no_repos = CommandContextFlags {
        has_active_workspace: true,
        repo_count: 0,
        ..Default::default()
    };
    assert!(CommandId::QuickOpen.is_enabled(&ws_no_repos));
    assert!(CommandId::WorkspaceSearch.is_enabled(&ws_no_repos));
    assert!(CommandId::RefreshWorkspace.is_enabled(&ws_no_repos));
    assert!(!CommandId::ToggleGitGraph.is_enabled(&ws_no_repos));
    assert!(!CommandId::ToggleRepoOverview.is_enabled(&ws_no_repos));

    // Active workspace with repos
    let ws_with_repos = CommandContextFlags {
        has_active_workspace: true,
        repo_count: 2,
        ..Default::default()
    };
    assert!(CommandId::ToggleGitGraph.is_enabled(&ws_with_repos));
    assert!(CommandId::ToggleRepoOverview.is_enabled(&ws_with_repos));

    // Active plain-text document vs Markdown document
    let plain_doc = CommandContextFlags {
        has_active_document: true,
        active_document_is_markdown: false,
        ..Default::default()
    };
    assert!(CommandId::SaveDocument.is_enabled(&plain_doc));
    assert!(CommandId::CloseActiveTab.is_enabled(&plain_doc));
    assert!(!CommandId::ToggleMarkdownPreview.is_enabled(&plain_doc));

    let md_doc = CommandContextFlags {
        has_active_document: true,
        active_document_is_markdown: true,
        ..Default::default()
    };
    assert!(CommandId::ToggleMarkdownPreview.is_enabled(&md_doc));

    // Active Git Graph unlocks hunk navigation and close tab
    let graph = CommandContextFlags {
        has_active_git_graph: true,
        ..Default::default()
    };
    assert!(CommandId::PrevDiffHunk.is_enabled(&graph));
    assert!(CommandId::NextDiffHunk.is_enabled(&graph));
    assert!(CommandId::CloseActiveTab.is_enabled(&graph));
    assert!(CommandId::ToggleGitGraph.is_enabled(&graph));
}

#[test]
fn command_palette_bilingual_fuzzy_search_category_and_aliases() {
    let all_on = CommandContextFlags {
        has_active_document: true,
        active_document_is_markdown: true,
        has_active_git_graph: true,
        has_active_workspace: true,
        repo_count: 3,
    };

    // Empty / whitespace query preserves canonical registry order
    let empty_hits = filter_commands("   ", UiLocale::EnUs, &all_on);
    let ids: Vec<CommandId> = empty_hits.iter().map(|m| m.id).collect();
    assert_eq!(ids.as_slice(), CommandId::ALL);
    assert!(empty_hits
        .iter()
        .all(|m| m.enabled && m.title_highlight_ranges.is_empty()));

    // English title query
    let dark_en = filter_commands("Dark Theme", UiLocale::EnUs, &all_on);
    assert_eq!(dark_en.first().map(|m| m.id), Some(CommandId::ThemeDark));
    assert!(!dark_en[0].title_highlight_ranges.is_empty());

    // Chinese title query while active locale is ZhCn
    let overview_zh = filter_commands("多仓总览", UiLocale::ZhCn, &all_on);
    assert_eq!(
        overview_zh.first().map(|m| m.id),
        Some(CommandId::ToggleRepoOverview)
    );

    // Cross-locale search: Chinese query while active locale is EnUs
    let export_cross = filter_commands("导出诊断", UiLocale::EnUs, &all_on);
    assert_eq!(
        export_cross.first().map(|m| m.id),
        Some(CommandId::ExportDiagnostics)
    );

    // Cross-locale search: English query while active locale is ZhCn
    let hunk_cross = filter_commands("Next Diff Hunk", UiLocale::ZhCn, &all_on);
    assert_eq!(
        hunk_cross.first().map(|m| m.id),
        Some(CommandId::NextDiffHunk)
    );

    // Category queries (English & Chinese)
    let zoom_hits = filter_commands("Zoom", UiLocale::EnUs, &all_on);
    assert!(zoom_hits.iter().any(|m| m.id == CommandId::ZoomIn));
    assert!(zoom_hits.iter().any(|m| m.id == CommandId::ZoomOut));
    assert!(zoom_hits.iter().any(|m| m.id == CommandId::ZoomReset));

    let diff_zh_hits = filter_commands("差异", UiLocale::ZhCn, &all_on);
    assert!(diff_zh_hits.iter().any(|m| m.id == CommandId::PrevDiffHunk));
    assert!(diff_zh_hits.iter().any(|m| m.id == CommandId::NextDiffHunk));

    // Alias-only matches (theme preset names & ripgrep)
    let preset_alias = filter_commands("catppuccin", UiLocale::EnUs, &all_on);
    assert_eq!(
        preset_alias.first().map(|m| m.id),
        Some(CommandId::CycleThemePreset)
    );
    let rg_alias = filter_commands("ripgrep", UiLocale::ZhCn, &all_on);
    assert_eq!(
        rg_alias.first().map(|m| m.id),
        Some(CommandId::WorkspaceSearch)
    );

    // Nonsense query yields zero matches
    assert!(filter_commands("zzzz_nonexistent_cmd_999", UiLocale::EnUs, &all_on).is_empty());
}

#[test]
fn command_palette_highlight_ranges_and_keyboard_navigation_invariants() {
    // Highlight ranges: contiguous, subsequence, multi-token merge, UTF-8 CJK safety
    let en_title = CommandId::ExportDiagnostics.label(UiLocale::EnUs);
    let ranges = compute_highlight_ranges(en_title, "export diag");
    assert!(!ranges.is_empty());
    for pair in ranges.windows(2) {
        assert!(
            pair[0].end < pair[1].start,
            "overlapping ranges: {ranges:?}"
        );
    }
    for r in &ranges {
        assert!(en_title.is_char_boundary(r.start) && en_title.is_char_boundary(r.end));
    }

    let zh_title = CommandId::ToggleMarkdownPreview.label(UiLocale::ZhCn);
    let zh_ranges = compute_highlight_ranges(zh_title, "切换 预览");
    assert_eq!(zh_ranges.len(), 2);
    for r in &zh_ranges {
        assert!(zh_title.is_char_boundary(r.start) && zh_title.is_char_boundary(r.end));
    }
    assert_eq!(&zh_title[zh_ranges[0].clone()], "切换");
    assert_eq!(&zh_title[zh_ranges[1].clone()], "预览");

    assert!(compute_highlight_ranges("", "abc").is_empty());
    assert!(compute_highlight_ranges("Toggle Sidebar", "   ").is_empty());

    // Keyboard navigation skips disabled entries and wraps both directions
    let restricted = CommandContextFlags::default();
    let matches = filter_commands("", UiLocale::EnUs, &restricted);
    let first = first_enabled_index(&matches).expect("global commands exist");
    assert!(matches[first].enabled);
    // Registry index 0..4 are workspace/repo commands (disabled under default flags)
    assert!(first > 0);
    assert_eq!(
        resolve_selected_command(&matches, Some(0)),
        None,
        "disabled entry must not resolve as executable"
    );
    assert_eq!(
        resolve_selected_command(&matches, Some(first)),
        Some(matches[first].id)
    );

    // Step backward from first enabled wraps to last enabled
    let last = step_selection(&matches, Some(first), -1).expect("wrap backward");
    assert!(last > first);
    assert!(matches[last].enabled);

    // Step forward from last enabled wraps back to first enabled
    let wrapped_first = step_selection(&matches, Some(last), 1).expect("wrap forward");
    assert_eq!(wrapped_first, first);

    // delta == 0 preserves enabled selection and repairs disabled selection
    assert_eq!(step_selection(&matches, Some(last), 0), Some(last));
    assert_eq!(step_selection(&matches, Some(0), 0), Some(first));
    assert_eq!(step_selection(&matches, Some(999), 0), Some(first));

    // All-disabled match list yields None for navigation and execution
    let mut all_disabled = filter_commands("Save Active Document", UiLocale::EnUs, &restricted);
    all_disabled.retain(|m| !m.enabled);
    assert!(!all_disabled.is_empty());
    assert_eq!(first_enabled_index(&all_disabled), None);
    assert_eq!(step_selection(&all_disabled, Some(0), 1), None);
    assert_eq!(step_selection(&all_disabled, None, -1), None);
    assert_eq!(resolve_selected_command(&all_disabled, Some(0)), None);
}

/* ========================================================================= */
/* 2. Multi-Repo Overview State Machine                                      */
/* ========================================================================= */

fn sample_repo(
    id: &str,
    name: &str,
    rel: &str,
    is_root: bool,
    head: &str,
    status: (u32, u32, usize),
) -> RepoOverviewItem {
    let (ahead, behind, dirty_count) = status;
    RepoOverviewItem {
        repo_id: RepoId(id.to_string()),
        name: name.to_string(),
        relative_path: rel.to_string(),
        is_root,
        head_label: head.to_string(),
        ahead,
        behind,
        dirty_count,
        is_open_in_dock: false,
    }
}

#[test]
fn repo_overview_counts_filtering_sorting_and_multi_token_queries() {
    let items = vec![
        sample_repo("r-clean-z", "zeta", "libs/zeta", false, "main", (0, 0, 0)),
        sample_repo("r-clean-a", "alpha", "libs/alpha", false, "main", (0, 0, 0)),
        sample_repo(
            "r-dirty-2",
            "web-ui",
            "apps/web",
            false,
            "feat/palette",
            (0, 0, 2),
        ),
        sample_repo(
            "r-dirty-5",
            "api-core",
            "services/api",
            false,
            "feat/diff",
            (3, 1, 5),
        ),
        sample_repo(
            "r-ahead",
            "cli-tool",
            "tools/cli",
            false,
            "release/0.3",
            (4, 0, 0),
        ),
        sample_repo("r-behind", "docs-site", "docs", false, "main", (0, 2, 0)),
        sample_repo("r-root-clean", "monorepo", ".", true, "main", (0, 0, 0)),
        sample_repo(
            "r-root-dirty",
            "root-app",
            "app/",
            true,
            "develop",
            (1, 0, 1),
        ),
    ];

    let counts = compute_repo_overview_counts(&items);
    assert_eq!(
        counts,
        RepoOverviewCounts {
            total: 8,
            dirty: 3,
            ahead_behind: 4,
        }
    );
    assert_eq!(
        compute_repo_overview_counts(&[]),
        RepoOverviewCounts::default()
    );

    // Filter::All — deterministic priority:
    // roots first (dirty root before clean root), then nested dirty (higher dirty first),
    // then nested ahead/behind (higher ahead+behind first), then clean alphabetical.
    let all = filter_and_sort_repos(&items, RepoOverviewFilter::All, "");
    let all_ids: Vec<&str> = all.iter().map(|r| r.repo_id.0.as_str()).collect();
    assert_eq!(
        all_ids,
        vec![
            "r-root-dirty",
            "r-root-clean",
            "r-dirty-5",
            "r-dirty-2",
            "r-ahead",
            "r-behind",
            "r-clean-a",
            "r-clean-z",
        ]
    );

    // Filter::Dirty
    let dirty = filter_and_sort_repos(&items, RepoOverviewFilter::Dirty, "");
    let dirty_ids: Vec<&str> = dirty.iter().map(|r| r.repo_id.0.as_str()).collect();
    assert_eq!(dirty_ids, vec!["r-root-dirty", "r-dirty-5", "r-dirty-2"]);
    assert!(dirty.iter().all(RepoOverviewItem::is_dirty));

    // Filter::AheadBehind
    let diverged = filter_and_sort_repos(&items, RepoOverviewFilter::AheadBehind, "");
    let diverged_ids: Vec<&str> = diverged.iter().map(|r| r.repo_id.0.as_str()).collect();
    assert_eq!(
        diverged_ids,
        vec!["r-root-dirty", "r-dirty-5", "r-ahead", "r-behind"]
    );
    assert!(diverged.iter().all(RepoOverviewItem::has_ahead_or_behind));

    // Multi-token case-insensitive query across name + path + branch
    let multi = filter_and_sort_repos(&items, RepoOverviewFilter::All, "SERVICES FEAT/DIFF");
    assert_eq!(multi.len(), 1);
    assert_eq!(multi[0].repo_id.0, "r-dirty-5");

    // Combined filter pill + query
    let combined = filter_and_sort_repos(&items, RepoOverviewFilter::AheadBehind, "release");
    assert_eq!(combined.len(), 1);
    assert_eq!(combined[0].repo_id.0, "r-ahead");

    // No match returns empty
    assert!(filter_and_sort_repos(&items, RepoOverviewFilter::Dirty, "release").is_empty());
}

#[test]
fn repo_overview_relative_path_formatting_handles_single_and_multi_root() {
    let single_root = vec![ResolvedRoot {
        path: PathBuf::from("/workspace/core"),
        display_name: "core".to_string(),
    }];
    assert_eq!(
        format_repo_relative_path(&single_root, Path::new("/workspace/core")),
        "."
    );
    assert_eq!(
        format_repo_relative_path(&single_root, Path::new("/workspace/core/crates/ui")),
        "crates/ui"
    );

    let multi_roots = vec![
        ResolvedRoot {
            path: PathBuf::from("/ws/frontend"),
            display_name: "frontend".to_string(),
        },
        ResolvedRoot {
            path: PathBuf::from("/ws/backend"),
            display_name: "backend".to_string(),
        },
        // Nested more-specific root should win when matching its descendants
        ResolvedRoot {
            path: PathBuf::from("/ws/backend/services"),
            display_name: "services".to_string(),
        },
    ];
    assert_eq!(
        format_repo_relative_path(&multi_roots, Path::new("/ws/frontend")),
        "frontend/"
    );
    assert_eq!(
        format_repo_relative_path(&multi_roots, Path::new("/ws/frontend/packages/web")),
        "frontend/packages/web"
    );
    assert_eq!(
        format_repo_relative_path(&multi_roots, Path::new("/ws/backend/services/auth")),
        "services/auth"
    );
    assert_eq!(
        format_repo_relative_path(&multi_roots, Path::new("/external/other-repo")),
        "/external/other-repo"
    );
}

/* ========================================================================= */
/* 3. Dirty-Document Save Prompt State Machine                               */
/* ========================================================================= */

#[test]
fn save_prompt_state_machine_handles_multi_doc_save_failure_and_retry() {
    assert!(SavePromptState::new(PendingDirtyAction::CloseWindow, Vec::new()).is_none());

    let docs = vec![
        DirtyDocSummary {
            path: PathBuf::from("/ws/src/lib.rs"),
            title: "lib.rs".to_string(),
        },
        DirtyDocSummary {
            path: PathBuf::from("/ws/README.md"),
            title: "README.md".to_string(),
        },
    ];
    let action = PendingDirtyAction::SwitchWorkspace {
        workspace_id: "ws-next".to_string(),
    };
    let mut state = SavePromptState::new(action.clone(), docs).expect("prompt opens");

    // Stray save event prior to begin_save_all does not complete transition
    assert_eq!(
        state.record_save_result(Path::new("/ws/src/lib.rs"), true),
        SaveProgressOutcome::InProgress
    );

    // Begin save all -> idempotent on second call
    let targets = state.begin_save_all();
    assert_eq!(targets.len(), 2);
    assert!(state.saving);
    assert!(state.begin_save_all().is_empty());

    // Unrelated file completion is ignored
    assert_eq!(
        state.record_save_result(Path::new("/ws/unrelated.txt"), true),
        SaveProgressOutcome::InProgress
    );

    // First doc fails -> aborts immediately and unlocks retry
    assert_eq!(
        state.record_save_result(Path::new("/ws/src/lib.rs"), false),
        SaveProgressOutcome::Failed {
            failed_path: PathBuf::from("/ws/src/lib.rs"),
        }
    );
    assert!(!state.saving);
    assert!(state.pending_saves.is_empty());

    // Retry save all -> both succeed -> AllSaved(action)
    let retry_targets = state.begin_save_all();
    assert_eq!(retry_targets.len(), 2);
    assert_eq!(
        state.record_save_result(Path::new("/ws/README.md"), true),
        SaveProgressOutcome::InProgress
    );
    assert_eq!(
        state.record_save_result(Path::new("/ws/src/lib.rs"), true),
        SaveProgressOutcome::AllSaved(action)
    );
    assert!(!state.saving);
    assert!(state.pending_saves.is_empty());
}

/* ========================================================================= */
/* 4. File System Dialog Validation & State Machine                          */
/* ========================================================================= */

#[test]
fn fs_dialog_name_validation_stem_selection_and_state_transitions() {
    // Valid names (ASCII, dotfiles, CJK)
    for valid in [
        "notes.md",
        ".gitignore",
        ".env.local",
        "说明文档.md",
        "v1.2.3",
    ] {
        assert_eq!(
            validate_dialog_entry_name(valid),
            Ok(()),
            "should allow {valid:?}"
        );
    }

    // Rejected names mapped to exact error variants
    assert_eq!(
        validate_dialog_entry_name(""),
        Err(NameValidationError::Empty)
    );
    assert_eq!(
        validate_dialog_entry_name("   \t"),
        Err(NameValidationError::Empty)
    );
    assert_eq!(
        validate_dialog_entry_name("."),
        Err(NameValidationError::DotOrParent)
    );
    assert_eq!(
        validate_dialog_entry_name(".."),
        Err(NameValidationError::DotOrParent)
    );
    assert_eq!(
        validate_dialog_entry_name("a/b.rs"),
        Err(NameValidationError::PathSeparator)
    );
    assert_eq!(
        validate_dialog_entry_name("a\\b.rs"),
        Err(NameValidationError::PathSeparator)
    );
    assert_eq!(
        validate_dialog_entry_name("bad\0name"),
        Err(NameValidationError::ControlChar)
    );
    assert_eq!(
        validate_dialog_entry_name("bad\nname"),
        Err(NameValidationError::ControlChar)
    );
    assert_eq!(
        validate_dialog_entry_name(".git"),
        Err(NameValidationError::ProtectedGit)
    );
    assert_eq!(
        validate_dialog_entry_name(".GIT"),
        Err(NameValidationError::ProtectedGit)
    );
    assert_eq!(
        validate_dialog_entry_name("trail "),
        Err(NameValidationError::TrailingDotOrSpace)
    );
    assert_eq!(
        validate_dialog_entry_name("trail."),
        Err(NameValidationError::TrailingDotOrSpace)
    );
    assert_eq!(
        validate_dialog_entry_name("CON"),
        Err(NameValidationError::WindowsReserved)
    );
    assert_eq!(
        validate_dialog_entry_name("nul.txt"),
        Err(NameValidationError::WindowsReserved)
    );
    assert_eq!(
        validate_dialog_entry_name("COM1.rs"),
        Err(NameValidationError::WindowsReserved)
    );

    // All validation errors have non-empty bilingual strings
    let all_errs = [
        NameValidationError::Empty,
        NameValidationError::DotOrParent,
        NameValidationError::PathSeparator,
        NameValidationError::ControlChar,
        NameValidationError::ProtectedGit,
        NameValidationError::TrailingDotOrSpace,
        NameValidationError::WindowsReserved,
        NameValidationError::Unchanged,
    ];
    for locale in UiLocale::ALL {
        let fs_s = &strings(locale).fs_dialog;
        for err in all_errs {
            assert!(!err.message(fs_s).trim().is_empty());
        }
    }

    // Rename stem pre-selection ranges
    assert_eq!(
        rename_stem_selection_range("main.rs", FsEntryKind::File),
        0..4
    );
    assert_eq!(
        rename_stem_selection_range("archive.tar.gz", FsEntryKind::File),
        0..11
    );
    assert_eq!(
        rename_stem_selection_range(".gitignore", FsEntryKind::File),
        0..10
    );
    assert_eq!(
        rename_stem_selection_range("Makefile", FsEntryKind::File),
        0..8
    );
    assert_eq!(
        rename_stem_selection_range("v1.0.0", FsEntryKind::Folder),
        0..6
    );
    let cjk = "说明文档.md";
    let cjk_range = rename_stem_selection_range(cjk, FsEntryKind::File);
    assert_eq!(&cjk[cjk_range], "说明文档");

    // NewFile flow: untouched -> invalid confirm -> valid confirm -> backend error recovery
    let mut create = FsDialogState::new_file(PathBuf::from("/ws/docs"), "docs");
    assert!(create.has_name_input());
    assert!(create.visible_validation_error().is_none());
    assert!(!create.can_confirm());
    assert_eq!(create.try_confirm(), None);
    assert_eq!(
        create.visible_validation_error(),
        Some(NameValidationError::Empty)
    );

    create.set_input_value("design.md".to_string());
    assert!(create.can_confirm());
    assert_eq!(
        create.try_confirm(),
        Some(FsDialogEvent::ConfirmCreateFile {
            parent_dir: PathBuf::from("/ws/docs"),
            name: "design.md".to_string(),
        })
    );
    assert!(create.submitting);
    assert!(!create.can_confirm());
    assert_eq!(create.try_confirm(), None);

    create.set_backend_error("already exists");
    assert!(!create.submitting);
    assert_eq!(create.backend_error.as_deref(), Some("already exists"));
    assert!(create.can_confirm());

    // Rename flow: unchanged blocked until changed
    let mut rename = FsDialogState::rename(
        PathBuf::from("/ws/old.rs"),
        "old.rs",
        FsEntryKind::File,
        "old.rs",
    );
    assert!(!rename.can_confirm());
    assert!(rename.visible_validation_error().is_none());
    assert_eq!(rename.try_confirm(), None);
    assert_eq!(
        rename.visible_validation_error(),
        Some(NameValidationError::Unchanged)
    );

    rename.set_input_value("new.rs".to_string());
    assert_eq!(
        rename.try_confirm(),
        Some(FsDialogEvent::ConfirmRename {
            target: PathBuf::from("/ws/old.rs"),
            new_name: "new.rs".to_string(),
        })
    );

    // Delete flow: Trash default -> Trash unavailable fallback requires explicit opt-in
    let mut del = FsDialogState::delete(
        PathBuf::from("/ws/temp.log"),
        FsEntryKind::File,
        "temp.log",
        vec![FsDirtyDocNotice {
            path: PathBuf::from("/ws/temp.log"),
            title: "temp.log".to_string(),
        }],
    );
    assert!(!del.has_name_input());
    assert!(del.can_confirm());
    assert_eq!(
        del.try_confirm(),
        Some(FsDialogEvent::ConfirmDelete {
            target: PathBuf::from("/ws/temp.log"),
            mode: FsDeleteMode::Trash,
        })
    );

    del.mark_trash_unavailable(Some("network mount".to_string()));
    assert!(!del.submitting);
    assert!(!del.can_confirm());
    assert_eq!(del.try_confirm(), None);

    del.toggle_confirm_permanent();
    assert!(del.can_confirm());
    assert_eq!(
        del.try_confirm(),
        Some(FsDialogEvent::ConfirmDelete {
            target: PathBuf::from("/ws/temp.log"),
            mode: FsDeleteMode::Permanent,
        })
    );
}

/* ========================================================================= */
/* 5. Dock Layout Persistence, Panel Registry & Revision-Snapshot Exclusion  */
/* ========================================================================= */

#[test]
fn dock_panel_registry_deduplicates_migrates_and_isolates_revision_snapshots() {
    let mut idx = PanelRegistryIndex::default();
    assert!(idx.is_empty());

    let p_graph = PanelId::from_u64(1);
    let p_doc = PanelId::from_u64(2);
    let p_rev = PanelId::from_u64(3);
    let p_sibling = PanelId::from_u64(4);

    let repo_a = RepoId("repo-a".into());
    let repo_b = RepoId("repo-b".into());
    let live_path = PathBuf::from("/ws/src/main.rs");
    let sibling_path = PathBuf::from("/ws/src2/other.rs");
    let rev_key = RevisionSnapshotKey {
        repo_id: repo_a.clone(),
        revision: "abcdef123456".into(),
        rel_path: "src/main.rs".into(),
    };

    idx.register(p_graph, PanelKey::GitGraph(repo_a.clone()));
    idx.register(p_doc, PanelKey::Document(live_path.clone()));
    idx.register(p_rev, PanelKey::RevisionSnapshot(rev_key.clone()));
    idx.register(p_sibling, PanelKey::Document(sibling_path.clone()));
    idx.set_active_panel(Some(p_rev));

    assert_eq!(idx.len(), 4);
    assert_eq!(idx.id_for_repo(&repo_a), Some(p_graph));
    assert_eq!(idx.id_for_path(&live_path), Some(p_doc));
    assert_eq!(idx.id_for_revision(&rev_key), Some(p_rev));
    assert_eq!(idx.active_panel(), Some(p_rev));

    // Directory rename migrates /ws/src/main.rs without touching /ws/src2/other.rs or revision snapshot
    let moved = idx.migrate_document_paths(Path::new("/ws/src"), Path::new("/ws/core"));
    assert_eq!(moved.len(), 1);
    assert_eq!(idx.id_for_path(&live_path), None);
    assert_eq!(idx.id_for_path(Path::new("/ws/core/main.rs")), Some(p_doc));
    assert_eq!(idx.id_for_path(&sibling_path), Some(p_sibling));
    assert_eq!(idx.id_for_revision(&rev_key), Some(p_rev));

    // Repo switch updates lookup cleanly
    assert!(idx.update_graph_repo(p_graph, repo_b.clone()));
    assert_eq!(idx.id_for_repo(&repo_a), None);
    assert_eq!(idx.id_for_repo(&repo_b), Some(p_graph));

    // retain_live prunes dead panels and repairs active panel
    let live: HashSet<PanelId> = [p_graph, p_doc].into_iter().collect();
    let pruned = idx.retain_live(&live);
    assert_eq!(pruned.len(), 2);
    assert_eq!(idx.len(), 2);
    assert_eq!(idx.id_for_revision(&rev_key), None);
    assert!(idx.active_panel().is_some_and(|p| live.contains(&p)));

    idx.clear();
    assert!(idx.is_empty());
    assert_eq!(idx.active_panel(), None);
}

#[test]
fn dock_layout_strips_revision_snapshots_and_round_trips_persisted_splits() {
    // Build a split DockAreaState mixing live documents, GitGraph, and ephemeral RevisionSnapshots
    let mut left_tabs = PanelState::new("TabPanel");
    left_tabs.info = PanelInfo::tabs(2); // points at DocumentView after two earlier tabs
    left_tabs.add_child(PanelState {
        panel_name: "RevisionSnapshot".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({ "revision": "deadbeef" })),
    });
    left_tabs.add_child(PanelState {
        panel_name: "GitGraphView".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({ "repo_id": "r1" })),
    });
    left_tabs.add_child(PanelState {
        panel_name: "DocumentView".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({ "path": "/ws/a.rs" })),
    });

    let mut snap_only_pane = PanelState::new("TabPanel");
    snap_only_pane.info = PanelInfo::tabs(0);
    snap_only_pane.add_child(PanelState {
        panel_name: "RevisionSnapshot".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({})),
    });

    let mut right_tabs = PanelState::new("TabPanel");
    right_tabs.info = PanelInfo::tabs(0);
    right_tabs.add_child(PanelState {
        panel_name: "DocumentView".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({ "path": "/ws/b.md" })),
    });

    let mut center = PanelState::new("StackPanel");
    center.info = PanelInfo::stack(vec![px(420.0), px(300.0), px(380.0)], Axis::Horizontal);
    center.add_child(left_tabs);
    center.add_child(snap_only_pane);
    center.add_child(right_tabs);

    // Stripping non-persisted panels removes snapshot leaves, drops snapshot-only pane & its size,
    // and shifts left_tabs active_index from 2 -> 1.
    assert!(strip_non_persisted_panel_states(&mut center));
    assert_eq!(center.children.len(), 2);
    assert!(matches!(
        &center.info,
        PanelInfo::Stack { sizes, .. } if sizes.len() == 2
    ));
    assert!(matches!(
        center.children[0].info,
        PanelInfo::Tabs { active_index: 1 }
    ));

    let state = DockAreaState {
        version: Some(1),
        center,
        left_dock: None,
        right_dock: None,
        bottom_dock: None,
    };
    let json_val = serde_json::to_value(&state).expect("serialize dock state");

    // collect_persisted_doc_paths extracts unique document paths from dock_layout
    let ws_session = WorkspaceSessionState {
        dock_layout: Some(json_val.clone()),
        left_tabs: vec![
            PersistedTab::Document {
                path: PathBuf::from("/ws/a.rs"),
            },
            PersistedTab::Document {
                path: PathBuf::from("/ws/legacy.txt"),
            },
        ],
        ..Default::default()
    };
    let collected = collect_persisted_doc_paths(&ws_session);
    assert_eq!(
        collected,
        vec![
            PathBuf::from("/ws/a.rs"),
            PathBuf::from("/ws/b.md"),
            PathBuf::from("/ws/legacy.txt"),
        ]
    );

    // parse_dock_area_state restores split layout with adjusted active index
    let restored = parse_dock_area_state(
        &json_val,
        |rid| rid.0 == "r1",
        |p| p == Path::new("/ws/a.rs") || p == Path::new("/ws/b.md"),
    )
    .expect("valid dock state should restore");

    assert_eq!(
        restored,
        RestoredLayoutNode::Split {
            axis: Axis::Horizontal,
            children: vec![
                (
                    RestoredLayoutNode::Tabs {
                        panels: vec![
                            RestoredPanelSpec::GitGraph {
                                repo_id: RepoId("r1".into()),
                            },
                            RestoredPanelSpec::Document {
                                path: PathBuf::from("/ws/a.rs"),
                            },
                        ],
                        active_index: 1,
                    },
                    Some(420.0),
                ),
                (
                    RestoredLayoutNode::Tabs {
                        panels: vec![RestoredPanelSpec::Document {
                            path: PathBuf::from("/ws/b.md"),
                        }],
                        active_index: 0,
                    },
                    Some(380.0),
                ),
            ],
        }
    );

    // Legacy fallback merges right tabs into left when split_open == false
    let merged_legacy = legacy_tabs_to_layout(
        &WorkspaceSessionState {
            split_open: false,
            left_tabs: vec![PersistedTab::GitGraph {
                repo_id: "r1".into(),
            }],
            left_active_tab: Some(0),
            right_tabs: vec![
                PersistedTab::GitGraph {
                    repo_id: "r1".into(), // duplicate should be skipped
                },
                PersistedTab::Document {
                    path: PathBuf::from("/ws/b.md"),
                },
            ],
            ..Default::default()
        },
        |rid| rid.0 == "r1",
        |p| p == Path::new("/ws/b.md"),
    )
    .expect("legacy tabs should convert");

    assert_eq!(
        merged_legacy,
        RestoredLayoutNode::Tabs {
            panels: vec![
                RestoredPanelSpec::GitGraph {
                    repo_id: RepoId("r1".into()),
                },
                RestoredPanelSpec::Document {
                    path: PathBuf::from("/ws/b.md"),
                },
            ],
            active_index: 0,
        }
    );

    // Snapshot-only root returns false from strip_non_persisted_panel_states
    let mut only_snap = PanelState {
        panel_name: "RevisionSnapshot".into(),
        children: vec![],
        info: PanelInfo::panel(serde_json::json!({})),
    };
    assert!(!strip_non_persisted_panel_states(&mut only_snap));
}

/* ========================================================================= */
/* 6. Context Menu Host, Formatting & Tab Batch Close                        */
/* ========================================================================= */

#[test]
fn context_menu_host_targets_formatting_and_tab_batch_close_invariants() {
    let host = ContextMenuHost::new();
    assert!(!host.is_open());
    assert!(host.active_target().is_none());

    // Distinctness across surfaces, lines, and hunks prevents highlight aliasing
    let diff_line_a = ContextTarget::GitDiffLine {
        repo_id: RepoId("r1".into()),
        repo_root: PathBuf::from("/ws/r1"),
        rel_path: "src/lib.rs".into(),
        new_lineno: Some(12),
        hunk_index: 0,
    };
    let diff_line_b = ContextTarget::GitDiffLine {
        repo_id: RepoId("r1".into()),
        repo_root: PathBuf::from("/ws/r1"),
        rel_path: "src/lib.rs".into(),
        new_lineno: Some(12),
        hunk_index: 1,
    };
    assert_ne!(diff_line_a, diff_line_b);
    assert!(!host.is_target(&diff_line_a));

    // Commit summary & path:line formatting
    assert_eq!(
        format_commit_summary("  9f8e7d6 ", "feat: command palette\n\ndetails"),
        "9f8e7d6 feat: command palette"
    );
    assert_eq!(format_commit_summary("", "only subject"), "only subject");
    assert_eq!(format_commit_summary("9f8e7d6", ""), "9f8e7d6");
    assert_eq!(format_commit_summary("  ", "  "), "");
    assert_eq!(
        format_path_line("crates/ui/src/lib.rs", 0),
        "crates/ui/src/lib.rs:1"
    );
    assert_eq!(format_path_line("docs/中文.md", 42), "docs/中文.md:42");

    // Diff prefix stripping preserves real indentation & UTF-8
    assert_eq!(strip_diff_line_prefix("+    let a = 1;"), "    let a = 1;");
    assert_eq!(strip_diff_line_prefix("-    旧代码()"), "    旧代码()");
    assert_eq!(
        strip_diff_line_prefix("  keep_one_space"),
        " keep_one_space"
    );
    assert_eq!(strip_diff_line_prefix("++counter"), "+counter");
    assert_eq!(strip_diff_line_prefix("no_prefix"), "no_prefix");

    // Unified hunk & full file diff formatting (including CRLF sanitization)
    let hunk1 = DiffHunk {
        header: "@@ -1,2 +1,2 @@\r\n".to_string(),
        old_start: 1,
        old_count: 2,
        new_start: 1,
        new_count: 2,
        lines: vec![
            DiffLine {
                kind: DiffLineKind::Context,
                old_lineno: Some(1),
                new_lineno: Some(1),
                content: "line1\r\n".to_string(),
                emphasized_ranges: Vec::new(),
            },
            DiffLine {
                kind: DiffLineKind::Deleted,
                old_lineno: Some(2),
                new_lineno: None,
                content: "old\r\n".to_string(),
                emphasized_ranges: Vec::new(),
            },
            DiffLine {
                kind: DiffLineKind::Added,
                old_lineno: None,
                new_lineno: Some(2),
                content: "new\r\n".to_string(),
                emphasized_ranges: Vec::new(),
            },
        ],
        split_rows: Vec::new(),
    };
    let expected_hunk = "@@ -1,2 +1,2 @@\n line1\n-old\n+new";
    assert_eq!(format_unified_hunk(&hunk1), expected_hunk);

    let text_doc = DiffDocument::Text {
        path: "src/app.rs".to_string(),
        hunks: vec![hunk1],
        total_additions: 1,
        total_deletions: 1,
        old_line_count: 2,
        new_line_count: 2,
    };
    assert_eq!(
        format_unified_file_diff(&text_doc).as_deref(),
        Some(format!("--- a/src/app.rs\n+++ b/src/app.rs\n{expected_hunk}").as_str())
    );
    assert!(format_unified_file_diff(&DiffDocument::Text {
        path: "empty.rs".into(),
        hunks: Vec::new(),
        total_additions: 0,
        total_deletions: 0,
        old_line_count: 0,
        new_line_count: 0,
    })
    .is_none());
    assert!(format_unified_file_diff(&DiffDocument::Binary {
        path: "icon.png".into(),
        size_bytes: Some(512),
    })
    .is_none());
    assert!(format_unified_file_diff(&DiffDocument::TooLarge {
        path: "bundle.js".into(),
        size_bytes: 10_000_000,
        limit_bytes: 2_000_000,
    })
    .is_none());

    // Batch close planning preserves order and clean/dirty split
    let tabs = vec![
        TabCloseItem {
            id: 1u64,
            is_dirty: true,
        },
        TabCloseItem {
            id: 2u64,
            is_dirty: false,
        },
        TabCloseItem {
            id: 3u64,
            is_dirty: true,
        },
        TabCloseItem {
            id: 4u64,
            is_dirty: false,
        },
    ];
    let others = plan_tab_batch_close(&tabs, &2, TabCloseScope::Others);
    assert_eq!(others.targets, vec![1, 3, 4]);
    assert_eq!(others.dirty_targets, vec![1, 3]);
    assert_eq!(others.clean_targets, vec![4]);
    assert!(others.has_dirty());

    let to_right = plan_tab_batch_close(&tabs, &2, TabCloseScope::ToRight);
    assert_eq!(to_right.targets, vec![3, 4]);
    assert_eq!(to_right.dirty_targets, vec![3]);
    assert_eq!(to_right.clean_targets, vec![4]);

    assert!(plan_tab_batch_close(&tabs, &4, TabCloseScope::ToRight).is_empty());
    assert!(plan_tab_batch_close(&tabs, &99, TabCloseScope::Others).is_empty());
    assert!(plan_tab_batch_close(&tabs, &99, TabCloseScope::ToRight).is_empty());
    assert_eq!(
        plan_tab_batch_close(&tabs, &99, TabCloseScope::All).targets,
        vec![1, 2, 3, 4]
    );
}

/* ========================================================================= */
/* 7. Diagnostics Snapshot Privacy & Serialization Invariants                */
/* ========================================================================= */

#[test]
fn diagnostics_snapshot_zero_path_or_secret_leak_in_json_and_markdown() {
    let sensitive_markers = [
        "SecretClientCorp",
        "ws-confidential-99",
        "/Users/alice/private/top-secret-repo",
        "/home/bob/client.code-workspace",
        "proprietary_vault",
        "/tmp/ephemeral-cli-target",
        "EphemeralCliWorkspace",
    ];

    let mut cfg = AppConfig::default();
    cfg.ui.theme = ThemeMode::Dark;
    cfg.ui.theme_preset = ThemePreset::Catppuccin;
    cfg.ui.locale = Locale::ZhCn;
    cfg.ui.ui_scale = 1.25;
    cfg.ui.font_size = 15.0;
    cfg.ui.density = UiDensity::Spacious;
    cfg.workspaces.push(WorkspaceConfig {
        id: "ws-confidential-99".to_string(),
        name: "SecretClientCorp".to_string(),
        short_label: Some("SC".to_string()),
        roots: vec!["/Users/alice/private/top-secret-repo".to_string()],
        code_workspace: Some("/home/bob/client.code-workspace".to_string()),
        max_depth: Some(4),
        exclude_dirs: vec!["proprietary_vault".to_string()],
        ephemeral: false,
    });
    cfg.workspaces.push(WorkspaceConfig {
        id: "ephemeral-1".to_string(),
        name: "EphemeralCliWorkspace".to_string(),
        short_label: None,
        roots: vec!["/tmp/ephemeral-cli-target".to_string()],
        code_workspace: None,
        max_depth: None,
        exclude_dirs: Vec::new(),
        ephemeral: true,
    });

    let mut snap = DiagnosticsSnapshot::from_config(&cfg);
    snap.discovered_repo_count = 11;
    snap.watcher_mode = "GitOnlyFallback".to_string();
    snap.cached_git_engines = 5;
    snap.config_is_symlink = true;

    // refresh_from_config updates config fields while preserving live runtime telemetry
    cfg.ui.theme = ThemeMode::Light;
    cfg.ui.theme_preset = ThemePreset::RosePine;
    cfg.ui.locale = Locale::EnUs;
    snap.refresh_from_config(&cfg);
    assert_eq!(snap.discovered_repo_count, 11);
    assert_eq!(snap.watcher_mode, "GitOnlyFallback");
    assert_eq!(snap.cached_git_engines, 5);
    assert!(snap.config_is_symlink);

    let json = snap.to_sanitized_json().expect("serialize sanitized JSON");
    let md = snap.to_markdown_summary();

    for secret in sensitive_markers {
        assert!(
            !json.contains(secret),
            "JSON leaked sensitive value: {secret}"
        );
        assert!(
            !md.contains(secret),
            "Markdown leaked sensitive value: {secret}"
        );
    }

    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    let obj = parsed.as_object().expect("JSON object");
    assert_eq!(obj.len(), 15);
    assert_eq!(obj["theme_mode"], "light");
    assert_eq!(obj["theme_preset"], "rose_pine");
    assert_eq!(obj["locale"], "en-US");
    assert_eq!(obj["ui_scale_pct"], 125);
    assert_eq!(obj["font_size"], 15.0);
    assert_eq!(obj["density"], "spacious");
    // Ephemeral workspace must NOT inflate configured_workspace_count
    assert_eq!(obj["configured_workspace_count"], 1);
    assert_eq!(obj["discovered_repo_count"], 11);
    assert_eq!(obj["watcher_mode"], "GitOnlyFallback");
    assert_eq!(obj["cached_git_engines"], 5);
    assert_eq!(obj["config_is_symlink"], true);
    assert!(obj["generated_at_utc"]
        .as_str()
        .is_some_and(|s| s.ends_with('Z') && s.contains('T')));

    assert!(md.contains("GitVein Diagnostics Summary"));
    assert!(md.contains("rose_pine"));
    assert!(md.contains("GitOnlyFallback"));
    assert!(md.contains("configured_workspaces=`1`"));

    // Non-finite config numbers still produce valid JSON (no NaN/null failure)
    cfg.ui.ui_scale = f32::NAN;
    cfg.ui.font_size = f32::INFINITY;
    let non_finite_snap = DiagnosticsSnapshot::from_config(&cfg);
    let safe_json = non_finite_snap
        .to_sanitized_json()
        .expect("non-finite metrics must serialize safely");
    let safe_val: serde_json::Value = serde_json::from_str(&safe_json).expect("valid JSON");
    assert_eq!(safe_val["ui_scale_pct"], 100);
    assert_eq!(safe_val["font_size"], 13.0);
}

/* ========================================================================= */
/* 8. Diff Highlighting, Intraline Span Merging & Hunk Mapping               */
/* ========================================================================= */

#[test]
fn diff_highlighting_hunk_indices_hidden_context_and_intraline_merge() {
    // Build a multi-hunk Rust diff with hidden context between hunks
    let mut old_lines: Vec<String> = (1..=30).map(|i| format!("let line_{i} = {i};")).collect();
    let mut new_lines = old_lines.clone();
    old_lines[2] = "let greeting = \"hello world\";".to_string();
    new_lines[2] = "let greeting = \"hello gitvein\";".to_string();
    old_lines[25] = "let count = old_compute(10);".to_string();
    new_lines[25] = "let count = new_compute(20);".to_string();

    let old_text = format!("{}\n", old_lines.join("\n"));
    let new_text = format!("{}\n", new_lines.join("\n"));
    let doc = compute_text_diff("src/lib.rs", &old_text, &new_text);

    assert!(has_hidden_context(&doc));
    assert!(!has_hidden_context(&DiffDocument::Binary {
        path: "a.bin".into(),
        size_bytes: Some(16),
    }));

    let hl = HighlightedDiff::from_document(&doc);
    let inline_hunks = hl.hunk_row_indices(DiffMode::Inline);
    let split_hunks = hl.hunk_row_indices(DiffMode::SideBySide);
    assert_eq!(inline_hunks.len(), 2);
    assert_eq!(split_hunks.len(), 2);

    for (expected_idx, &row_idx) in inline_hunks.iter().enumerate() {
        assert!(matches!(
            hl.rows(DiffMode::Inline).get(row_idx),
            Some(FlatDiffRow::HunkHeader { hunk_index, .. }) if *hunk_index == expected_idx
        ));
    }
    for (expected_idx, &row_idx) in split_hunks.iter().enumerate() {
        assert!(matches!(
            hl.rows(DiffMode::SideBySide).get(row_idx),
            Some(FlatDiffRow::HunkHeader { hunk_index, .. }) if *hunk_index == expected_idx
        ));
    }

    // Verify syntax + intraline intersection on UTF-8 / CJK / emoji content,
    // including deliberately misaligned and out-of-bounds emphasized ranges.
    let line = "let label = \"你好 🚀 gitvein\";";
    let syntax_spans = highlight_single_line("src/lib.rs", line);
    assert!(!syntax_spans.is_empty());

    let cjk_start = line.find("你好").expect("cjk present");
    let raw_emph = vec![
        // Misaligned inside multi-byte CJK char + overlapping range + out-of-bounds end
        (cjk_start + 1)..(cjk_start + 5),
        (cjk_start + 4)..(line.len() + 20),
    ];

    let runs = build_line_highlight_runs(
        line,
        &syntax_spans,
        &raw_emph,
        DiffLineKind::Added,
        DARK_COLORS,
        None,
    );
    assert!(!runs.is_empty());
    let expected_bg = intraline_emphasis_bg(DiffLineKind::Added, DARK_COLORS);
    assert!(expected_bg.is_some());
    assert!(runs
        .iter()
        .any(|(_, st)| st.background_color == expected_bg));
    // Syntax foreground color must be preserved underneath intraline emphasis background
    assert!(runs
        .iter()
        .any(|(_, st)| st.background_color == expected_bg && st.color.is_some()));

    for pair in runs.windows(2) {
        assert!(
            pair[0].0.end <= pair[1].0.start,
            "overlapping highlight runs: {:?} vs {:?}",
            pair[0].0,
            pair[1].0
        );
    }
    for (range, _) in &runs {
        assert!(range.start < range.end && range.end <= line.len());
        assert!(line.is_char_boundary(range.start));
        assert!(line.is_char_boundary(range.end));
    }

    // Context lines must never receive intraline emphasis backgrounds
    assert!(intraline_emphasis_bg(DiffLineKind::Context, DARK_COLORS).is_none());
    let ctx_runs = build_line_highlight_runs(
        line,
        &syntax_spans,
        &raw_emph,
        DiffLineKind::Context,
        DARK_COLORS,
        None,
    );
    assert!(ctx_runs.iter().all(|(_, st)| st.background_color.is_none()));

    // Syntax lookup aliases & plain-text exclusion
    assert!(find_syntax_for_path("src/main.rs").is_some());
    assert!(find_syntax_for_path("config.json5").is_some());
    assert!(find_syntax_for_path("Dockerfile").is_some());
    assert!(find_syntax_for_path("Cargo.lock").is_some());
    assert!(find_syntax_for_path("notes.txt").is_none());
    assert!(find_syntax_for_path("app.log").is_none());

    // resolve_highlight_style produces distinct colors across all 8 presets × dark/light
    for preset in ThemePreset::ALL {
        for is_dark in [true, false] {
            let colors = GitVeinColors::for_preset(preset, is_dark);
            let kw = resolve_highlight_style("keyword", colors, None);
            let comment = resolve_highlight_style("comment", colors, None);
            assert!(kw.color.is_some());
            assert!(comment.color.is_some());
            assert_ne!(kw.color, comment.color);
            assert!(intraline_emphasis_bg(DiffLineKind::Added, colors).is_some());
            assert!(intraline_emphasis_bg(DiffLineKind::Deleted, colors).is_some());
        }
    }
}

/* ========================================================================= */
/* 9. Theme Presets, Appearance Scaling & Bilingual i18n Parity              */
/* ========================================================================= */

#[test]
fn theme_presets_appearance_scaling_and_bilingual_i18n_parity() {
    assert_eq!(ThemePreset::ALL.len(), 8);
    assert!(resolve_is_dark(ThemeMode::Dark, None));
    assert!(!resolve_is_dark(ThemeMode::Light, None));
    assert!(resolve_is_dark(ThemeMode::System, None));

    for preset in ThemePreset::ALL {
        let dark = GitVeinColors::for_preset(preset, true);
        let light = GitVeinColors::for_preset(preset, false);
        assert!(dark.is_dark);
        assert!(!light.is_dark);
        assert_ne!(dark.background, dark.foreground);
        assert_ne!(light.background, light.foreground);
        assert_ne!(dark.background, light.background);
        assert_ne!(dark.primary, 0);
        assert_ne!(light.primary, 0);
        assert!(dark.graph_colors.iter().all(|&c| c != 0));
        assert!(light.graph_colors.iter().all(|&c| c != 0));
        let translucent = GitVeinColors::with_alpha(dark.primary, 0.25);
        assert!((translucent.a - 0.25).abs() < 1e-6);
    }

    // Scale & typography clamping + NaN/Inf resilience + density ordering
    let clamped_low =
        AppearanceSettings::from_metrics(DARK_COLORS, 0.1, 4.0, None, None, UiDensity::Compact);
    assert_eq!(clamped_low.ui_scale, MIN_UI_SCALE);
    assert_eq!(clamped_low.font_size, 10.0);
    assert!(clamped_low.titlebar_height() >= 30.0);
    assert!(clamped_low.rail_width() >= 40.0);
    assert!(clamped_low.statusbar_height() >= 20.0);
    assert!(clamped_low.code_line_height_px >= clamped_low.effective_code_px + 4.0);

    let clamped_high =
        AppearanceSettings::from_metrics(DARK_COLORS, 9.0, 99.0, None, None, UiDensity::Spacious);
    assert_eq!(clamped_high.ui_scale, MAX_UI_SCALE);
    assert_eq!(clamped_high.font_size, 24.0);
    assert!(clamped_high.code_line_height_px >= clamped_high.effective_code_px + 4.0);

    let non_finite = AppearanceSettings::from_metrics(
        DARK_COLORS,
        f32::NAN,
        f32::NEG_INFINITY,
        None,
        None,
        UiDensity::Comfortable,
    );
    assert_eq!(non_finite.ui_scale, 1.0);
    assert_eq!(non_finite.font_size, 13.0);

    let compact =
        AppearanceSettings::from_metrics(DARK_COLORS, 1.0, 13.0, None, None, UiDensity::Compact);
    let comfortable = AppearanceSettings::from_metrics(
        DARK_COLORS,
        1.0,
        13.0,
        None,
        None,
        UiDensity::Comfortable,
    );
    let spacious =
        AppearanceSettings::from_metrics(DARK_COLORS, 1.0, 13.0, None, None, UiDensity::Spacious);
    assert!(compact.tree_row_height() <= comfortable.tree_row_height());
    assert!(comfortable.tree_row_height() <= spacious.tree_row_height());
    assert!(compact.graph_row_height() <= comfortable.graph_row_height());
    assert!(comfortable.graph_row_height() <= spacious.graph_row_height());

    // Bilingual i18n completeness and genuine zh-CN vs en-US divergence
    let zh = strings(UiLocale::ZhCn);
    let en = strings(UiLocale::EnUs);
    for (zh_str, en_str) in [
        (zh.titlebar.command_palette, en.titlebar.command_palette),
        (zh.titlebar.repo_overview, en.titlebar.repo_overview),
        (
            zh.sidebar.repo_overview_title,
            en.sidebar.repo_overview_title,
        ),
        (zh.settings.diagnostics_title, en.settings.diagnostics_title),
        (zh.git_graph.prev_hunk, en.git_graph.prev_hunk),
        (
            zh.git_graph.tag_details_title,
            en.git_graph.tag_details_title,
        ),
        (zh.editor.open_live_file, en.editor.open_live_file),
        (zh.editor.image_preview_badge, en.editor.image_preview_badge),
        (
            zh.search.cmd_export_diagnostics,
            en.search.cmd_export_diagnostics,
        ),
        (
            zh.statusbar.revision_snapshot_readonly,
            en.statusbar.revision_snapshot_readonly,
        ),
        (zh.dialog.unsaved_title, en.dialog.unsaved_title),
        (
            zh.context_menu.close_other_tabs,
            en.context_menu.close_other_tabs,
        ),
        (
            zh.fs_dialog.move_to_trash_button,
            en.fs_dialog.move_to_trash_button,
        ),
    ] {
        assert!(!zh_str.trim().is_empty());
        assert!(!en_str.trim().is_empty());
        assert_ne!(
            zh_str, en_str,
            "expected distinct localization for {en_str:?}"
        );
    }

    // Platform shortcut formatting helpers
    assert!(!MOD_KEY.is_empty() && !ALT_KEY.is_empty() && !SHIFT_KEY.is_empty());
    assert_eq!(fmt_shortcut_for_platform("Shift+P", true), "⌘⇧P");
    assert_eq!(fmt_shortcut_for_platform("Shift+P", false), "Ctrl+Shift+P");
    assert_eq!(fmt_shortcut_for_platform("Alt+Shift+F", true), "⌘⌥⇧F");
    assert_eq!(
        fmt_shortcut_for_platform("Alt+Shift+F", false),
        "Ctrl+Shift+Alt+F"
    );
    assert_eq!(shortcut("G"), fmt_shortcut("G"));
}

/* ========================================================================= */
/* 10. Content Search Row Flattening & Editor Image/Revision Helpers         */
/* ========================================================================= */

#[test]
fn content_search_flatten_and_editor_preview_revision_helpers() {
    let result = ContentSearchResult {
        groups: vec![
            FileSearchGroup {
                path: PathBuf::from("/ws/src/a.rs"),
                relative_path: "src/a.rs".into(),
                file_name: "a.rs".into(),
                repo_id: None,
                matches: vec![
                    LineMatch {
                        line_number: 10,
                        line_preview: "fn foo() {}".into(),
                        highlight_ranges: std::iter::once(3..6).collect(),
                    },
                    LineMatch {
                        line_number: 22,
                        line_preview: "foo();".into(),
                        highlight_ranges: std::iter::once(0..3).collect(),
                    },
                ],
            },
            FileSearchGroup {
                path: PathBuf::from("/ws/src/b.rs"),
                relative_path: "src/b.rs".into(),
                file_name: "b.rs".into(),
                repo_id: None,
                matches: vec![LineMatch {
                    line_number: 5,
                    line_preview: "use foo;".into(),
                    highlight_ranges: std::iter::once(4..7).collect(),
                }],
            },
        ],
        total_matches: 3,
        truncated: false,
        cancelled: false,
        elapsed_ms: 1,
    };

    let expanded = flatten_search_rows(&result, &HashSet::new());
    assert_eq!(
        expanded,
        vec![
            FlatSearchRow::FileHeader { group_idx: 0 },
            FlatSearchRow::MatchRow {
                group_idx: 0,
                match_idx: 0
            },
            FlatSearchRow::MatchRow {
                group_idx: 0,
                match_idx: 1
            },
            FlatSearchRow::FileHeader { group_idx: 1 },
            FlatSearchRow::MatchRow {
                group_idx: 1,
                match_idx: 0
            },
        ]
    );

    let mut collapsed = HashSet::new();
    collapsed.insert(PathBuf::from("/ws/src/a.rs"));
    let partially_collapsed = flatten_search_rows(&result, &collapsed);
    assert_eq!(
        partially_collapsed,
        vec![
            FlatSearchRow::FileHeader { group_idx: 0 },
            FlatSearchRow::FileHeader { group_idx: 1 },
            FlatSearchRow::MatchRow {
                group_idx: 1,
                match_idx: 0
            },
        ]
    );

    // Editor image format detection (all supported formats, case-insensitive)
    for (file, expected_fmt, expected_label) in [
        ("logo.png", ImageFormat::Png, "PNG"),
        ("photo.JPG", ImageFormat::Jpeg, "JPEG"),
        ("banner.jpeg", ImageFormat::Jpeg, "JPEG"),
        ("hero.webp", ImageFormat::Webp, "WEBP"),
        ("anim.gif", ImageFormat::Gif, "GIF"),
        ("bitmap.BMP", ImageFormat::Bmp, "BMP"),
        ("icon.svg", ImageFormat::Svg, "SVG"),
    ] {
        assert!(is_supported_image_path(Path::new(file)));
        assert_eq!(
            detect_image_format(Path::new(file)),
            Some((expected_fmt, expected_label))
        );
    }
    assert!(!is_supported_image_path(Path::new("main.rs")));

    // Image zoom stepping & clamping
    assert_eq!(clamp_image_zoom(1), MIN_IMAGE_ZOOM_PCT);
    assert_eq!(clamp_image_zoom(999), MAX_IMAGE_ZOOM_PCT);
    assert_eq!(step_image_zoom_in(DEFAULT_IMAGE_ZOOM_PCT), 125);
    assert_eq!(step_image_zoom_out(DEFAULT_IMAGE_ZOOM_PCT), 75);
    assert_eq!(step_image_zoom_out(MIN_IMAGE_ZOOM_PCT), MIN_IMAGE_ZOOM_PCT);
    assert_eq!(step_image_zoom_in(MAX_IMAGE_ZOOM_PCT), MAX_IMAGE_ZOOM_PCT);

    // Revision snapshot title & file size & language detection
    assert_eq!(
        short_revision_hash("0123456789abcdef0123456789abcdef"),
        "0123456"
    );
    assert_eq!(short_revision_hash(WORKING_TREE_REVISION), "WORK");
    assert_eq!(short_revision_hash(INDEX_REVISION), "INDEX");
    assert_eq!(
        format_revision_tab_title("lib.rs", "@0123456"),
        "lib.rs @0123456"
    );
    assert_eq!(format_revision_tab_title("lib.rs", ""), "lib.rs");
    assert_eq!(format_file_size(512), "512 B");
    assert_eq!(format_file_size(2048), "2.0 KB");
    assert_eq!(format_file_size(3 * 1024 * 1024), "3.00 MB");
    assert!(!detect_language(Path::new("src/main.rs")).is_empty());
}
