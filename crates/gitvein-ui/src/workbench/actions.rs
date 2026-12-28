//! Global keyboard action handlers, appearance toggling, modals, and cross-panel commands.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gitvein_config::{
    shorten_home_path, Locale, ThemeMode, ThemePreset, WorkspaceConfig, DEFAULT_UI_SCALE,
    MAX_UI_SCALE, MIN_UI_SCALE, UI_SCALE_STEP,
};
use gitvein_workspace::{RepoId, WatchMode};
use gpui::{
    App, AppContext as _, Context, InteractiveElement as _, PathPromptOptions, Stateful, Window,
};
use gpui_component::menu::ShowContextMenu;

use super::dock_manager::PanelEntry;
use super::repo_overview::{
    format_repo_relative_path, RepoOverviewEvent, RepoOverviewItem, RepoOverviewModal,
};
use super::{SidebarMode, WorkbenchWindow};
use crate::i18n::{strings, UiLocale};
use crate::search::{
    CommandContextFlags, CommandId, CommandPaletteEvent, CommandPaletteModal, QuickOpenEvent,
    QuickOpenModal,
};
use crate::settings::{
    DiagnosticsSnapshot, SettingsEvent, SettingsModal, SettingsPathContextMenuRequest,
    SettingsSection,
};
use crate::theme::apply_appearance;
use crate::{
    CloseActiveTab, DismissOverlay, FindInDocument, FocusGraphFilter, NextDiffHunk,
    OpenCommandPalette, OpenContentSearch, OpenSettings, PrevDiffHunk, QuickOpenFile,
    ReplaceInDocument, ResetZoom, SaveDocument, SwitchWorkspace1, SwitchWorkspace2,
    SwitchWorkspace3, SwitchWorkspace4, SwitchWorkspace5, SwitchWorkspace6, SwitchWorkspace7,
    SwitchWorkspace8, SwitchWorkspace9, ToggleGitGraph, ToggleMarkdownMode, ToggleRepoOverview,
    ToggleSidebar, ToggleSplitPane, ZoomIn, ZoomOut,
};

impl WorkbenchWindow {
    pub(super) fn set_theme_mode(
        &mut self,
        mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.config.ui.theme == mode {
            return;
        }
        let mut new_cfg = self.config.clone();
        new_cfg.ui.theme = mode;
        self.apply_and_save_config(new_cfg, false, None, window, cx);
        if let Some(modal) = &self.settings_modal {
            let cfg = self.config.clone();
            let app = self.appearance.clone();
            modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
        }
    }

    pub(super) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_mode = if self.colors.is_dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.set_theme_mode(next_mode, window, cx);
    }

    pub(super) fn cycle_theme_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = ThemePreset::ALL;
        let current_idx = all
            .iter()
            .position(|&p| p == self.config.ui.theme_preset)
            .unwrap_or(0);
        let next_preset = all[(current_idx + 1) % all.len()];
        let mut new_cfg = self.config.clone();
        new_cfg.ui.theme_preset = next_preset;
        self.apply_and_save_config(new_cfg, false, None, window, cx);
        if let Some(modal) = &self.settings_modal {
            let cfg = self.config.clone();
            let app = self.appearance.clone();
            modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
        }
        let msg = match self.appearance.locale {
            UiLocale::ZhCn => format!("主题配色：{}", next_preset.display_name()),
            UiLocale::EnUs => format!("Theme Preset: {}", next_preset.display_name()),
        };
        self.show_toast(msg, window, cx);
    }

    pub(super) fn toggle_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_locale = match self.config.ui.locale {
            Locale::ZhCn => Locale::EnUs,
            Locale::EnUs => Locale::ZhCn,
        };
        let mut new_cfg = self.config.clone();
        new_cfg.ui.locale = next_locale;
        self.apply_and_save_config(new_cfg, false, None, window, cx);
        if let Some(modal) = &self.settings_modal {
            let cfg = self.config.clone();
            let app = self.appearance.clone();
            modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
        }
        let msg = match next_locale {
            Locale::ZhCn => "界面语言已切换为简体中文",
            Locale::EnUs => "Interface language switched to English",
        };
        self.show_toast(msg, window, cx);
    }

    pub(super) fn build_diagnostics_snapshot(&self) -> DiagnosticsSnapshot {
        let mut snapshot = DiagnosticsSnapshot::from_config(&self.config);
        snapshot.discovered_repo_count = self
            .active_runtime()
            .map_or(0, |rt| rt.discovery.repos.len());
        snapshot.watcher_mode = match self.watcher_mode {
            Some(WatchMode::Full) => "Normal",
            Some(WatchMode::GitOnlyFallback) => "GitOnlyFallback",
            None => "Inactive",
        }
        .to_string();
        snapshot.cached_git_engines = self.git_service.cached_engine_count();
        snapshot.config_is_symlink = self.config_is_symlink;
        snapshot
    }

    pub(super) fn sync_settings_diagnostics(&self, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            let snapshot = self.build_diagnostics_snapshot();
            modal.update(cx, |m, cx| m.set_diagnostics(snapshot, cx));
        }
    }

    pub(super) fn command_context_flags(&self, window: &Window, cx: &App) -> CommandContextFlags {
        let active_entry = self.dock.active_entry(window, cx);
        let has_active_document = matches!(
            active_entry,
            Some(PanelEntry::Document { .. } | PanelEntry::RevisionSnapshot { .. })
        );
        let active_document_is_markdown = match active_entry {
            Some(PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. }) => {
                view.read(cx).is_markdown()
            }
            _ => false,
        };
        let has_active_git_graph = matches!(active_entry, Some(PanelEntry::GitGraph { .. }));
        let has_active_workspace = !self.active_workspace_id.is_empty();
        let repo_count = self
            .active_runtime()
            .map_or(0, |rt| rt.discovery.repos.len());

        CommandContextFlags {
            has_active_document,
            active_document_is_markdown,
            has_active_git_graph,
            has_active_workspace,
            repo_count,
        }
    }

    pub(super) fn sync_command_palette_flags(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.command_palette {
            let flags = self.command_context_flags(window, cx);
            palette.update(cx, |p, cx| p.update_flags(flags, cx));
        }
    }

    pub(super) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_context_menu(window, cx);
        if self.fs_dialog.is_some() || self.save_prompt.is_some() {
            return;
        }
        self.quick_open = None;
        self._quick_open_sub = None;
        self.repo_overview = None;
        self._repo_overview_sub = None;
        self.settings_modal = None;
        self._settings_subs.clear();

        let flags = self.command_context_flags(window, cx);
        if let Some(existing) = &self.command_palette {
            let app = self.appearance.clone();
            existing.update(cx, |cp, cx| {
                cp.set_appearance(app, cx);
                cp.update_flags(flags, cx);
                cp.focus(window, cx);
            });
            cx.notify();
            return;
        }

        let app = self.appearance.clone();
        let modal = cx.new(|cx| CommandPaletteModal::new(app, flags, window, cx));
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            CommandPaletteEvent::Dismiss => {
                wb.close_command_palette(window, cx);
            }
            CommandPaletteEvent::Execute(cmd) => {
                wb.close_command_palette(window, cx);
                wb.execute_command(*cmd, window, cx);
            }
        });
        self.command_palette = Some(modal);
        self._command_palette_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_palette = None;
        self._command_palette_sub = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn execute_command(
        &mut self,
        cmd: CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            CommandId::QuickOpen => self.open_quick_open(window, cx),
            CommandId::WorkspaceSearch => self.open_content_search(window, cx),
            CommandId::ToggleGitGraph => self.toggle_global_graph(window, cx),
            CommandId::ToggleRepoOverview => self.toggle_repo_overview(window, cx),
            CommandId::ToggleSplitPane => self.toggle_split(window, cx),
            CommandId::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                cx.notify();
            }
            CommandId::ToggleWorkspacePanel => {
                self.toggle_workspace_panel_pos(window, cx);
            }
            CommandId::CloseActiveTab => self.request_close_active_tab(window, cx),
            CommandId::OpenSettings => {
                self.open_settings(SettingsSection::Appearance, window, cx);
            }
            CommandId::ThemeDark => self.set_theme_mode(ThemeMode::Dark, window, cx),
            CommandId::ThemeLight => self.set_theme_mode(ThemeMode::Light, window, cx),
            CommandId::ThemeSystem => self.set_theme_mode(ThemeMode::System, window, cx),
            CommandId::CycleThemePreset => self.cycle_theme_preset(window, cx),
            CommandId::ToggleLocale => self.toggle_locale(window, cx),
            CommandId::ZoomIn => self.adjust_ui_scale(Some(UI_SCALE_STEP), window, cx),
            CommandId::ZoomOut => self.adjust_ui_scale(Some(-UI_SCALE_STEP), window, cx),
            CommandId::ZoomReset => self.adjust_ui_scale(None, window, cx),
            CommandId::SaveDocument => {
                if let Some(PanelEntry::Document { view, .. }) = self.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.save(cx));
                }
            }
            CommandId::ToggleMarkdownPreview => {
                if let Some(
                    PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. },
                ) = self.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
                }
            }
            CommandId::PrevDiffHunk => self.jump_active_graph_hunk(false, window, cx),
            CommandId::NextDiffHunk => self.jump_active_graph_hunk(true, window, cx),
            CommandId::RefreshWorkspace => {
                let id = self.active_workspace_id.clone();
                if !id.is_empty() {
                    self.load_workspace(id, false, window, cx);
                    let msg = match self.appearance.locale {
                        UiLocale::ZhCn => "已重新扫描工作区与 Git 状态",
                        UiLocale::EnUs => "Rescanned workspace files & Git status",
                    };
                    self.show_toast(msg, window, cx);
                }
            }
            CommandId::ExportDiagnostics => {
                self.open_settings(SettingsSection::Advanced, window, cx);
                if let Some(modal) = self.settings_modal.clone() {
                    modal.update(cx, |m, cx| m.export_diagnostics_report(window, cx));
                }
            }
        }
    }

    pub(super) fn jump_active_graph_hunk(
        &mut self,
        next: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(PanelEntry::GitGraph { view, .. }) = self.dock.active_entry(window, cx) {
            let view = view.clone();
            view.update(cx, |gv, cx| {
                if next {
                    gv.next_hunk(cx);
                } else {
                    gv.prev_hunk(cx);
                }
            });
        }
    }

    pub(super) fn build_repo_overview_items(&self) -> (String, Vec<RepoOverviewItem>) {
        let ws_name = self
            .active_ws_config()
            .map(|w| w.name.clone())
            .unwrap_or_default();
        let Some(rt) = self.active_runtime() else {
            return (ws_name, Vec::new());
        };
        let items = rt
            .discovery
            .repos
            .iter()
            .map(|repo| {
                let summary = rt.repo_summaries.get(&repo.id);
                let head_label = summary
                    .map(|sum| sum.head_label.clone())
                    .unwrap_or_else(|| "HEAD".to_string());
                let is_root = rt.discovery.root_repo_id.as_ref() == Some(&repo.id)
                    || rt.roots.iter().any(|r| r.path == repo.root_path);
                RepoOverviewItem {
                    repo_id: repo.id.clone(),
                    name: repo.name.clone(),
                    relative_path: format_repo_relative_path(&rt.roots, &repo.root_path),
                    is_root,
                    head_label,
                    ahead: summary.map_or(0, |sum| sum.ahead),
                    behind: summary.map_or(0, |sum| sum.behind),
                    dirty_count: summary.map_or(0, |sum| sum.dirty_count),
                    is_open_in_dock: self.dock.panel_id_for_repo(&repo.id).is_some(),
                }
            })
            .collect();
        (ws_name, items)
    }

    pub(super) fn sync_repo_overview_items(&self, cx: &mut Context<Self>) {
        if let Some(modal) = &self.repo_overview {
            let (ws_name, items) = self.build_repo_overview_items();
            modal.update(cx, |m, cx| m.update_items(ws_name, items, cx));
        }
    }

    pub(super) fn toggle_repo_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.repo_overview.is_some() {
            self.close_repo_overview(window, cx);
            return;
        }
        self.dismiss_context_menu(window, cx);
        if self.fs_dialog.is_some() || self.save_prompt.is_some() {
            return;
        }
        self.command_palette = None;
        self._command_palette_sub = None;
        self.quick_open = None;
        self._quick_open_sub = None;
        self.settings_modal = None;
        self._settings_subs.clear();

        let (ws_name, items) = self.build_repo_overview_items();
        if items.is_empty() {
            let msg = match self.appearance.locale {
                UiLocale::ZhCn => "当前工作区未发现 Git 仓库",
                UiLocale::EnUs => "No Git repositories found in the active workspace",
            };
            self.show_toast(msg, window, cx);
            return;
        }

        let app = self.appearance.clone();
        let modal = cx.new(|cx| RepoOverviewModal::new(ws_name, items, app, window, cx));
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            RepoOverviewEvent::OpenRepo {
                repo_id,
                split_right,
            } => {
                let rid = repo_id.clone();
                let split = *split_right;
                wb.close_repo_overview(window, cx);
                wb.open_repo_graph(rid, split, window, cx);
            }
            RepoOverviewEvent::Refresh => {
                wb.refresh_repo_summaries(Vec::new(), true, window, cx);
            }
            RepoOverviewEvent::Close => {
                wb.close_repo_overview(window, cx);
            }
        });
        self.repo_overview = Some(modal);
        self._repo_overview_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn close_repo_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repo_overview = None;
        self._repo_overview_sub = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn adjust_ui_scale(
        &mut self,
        delta: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match delta {
            Some(d) => ((self.config.ui.ui_scale + d) * 100.0).round() / 100.0,
            None => DEFAULT_UI_SCALE,
        }
        .clamp(MIN_UI_SCALE, MAX_UI_SCALE);
        let pct = (next * 100.0).round() as i32;
        if (next - self.config.ui.ui_scale).abs() > 0.001 {
            let mut new_cfg = self.config.clone();
            new_cfg.ui.ui_scale = next;
            self.apply_and_save_config(new_cfg, false, None, window, cx);
            if let Some(modal) = &self.settings_modal {
                let cfg = self.config.clone();
                let app = self.appearance.clone();
                modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
            }
        }
        let msg = match self.appearance.locale {
            UiLocale::ZhCn => format!("UI 缩放：{pct}%"),
            UiLocale::EnUs => format!("UI Scale: {pct}%"),
        };
        self.show_toast(msg, window, cx);
    }

    pub(super) fn apply_appearance_everywhere(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.appearance = apply_appearance(&self.config.ui, Some(window), cx);
        self.colors = self.appearance.colors;
        let app = self.appearance.clone();
        self.search_view
            .update(cx, |sv, cx| sv.set_appearance(app.clone(), cx));
        if let Some(qo) = &self.quick_open {
            qo.update(cx, |q, cx| q.set_appearance(app.clone(), cx));
        }
        if let Some(cp) = &self.command_palette {
            cp.update(cx, |p, cx| p.set_appearance(app.clone(), cx));
        }
        if let Some(ro) = &self.repo_overview {
            ro.update(cx, |r, cx| r.set_appearance(app.clone(), cx));
        }
        let entries_views: Vec<_> =
            self.dock
                .entries()
                .map(|(_, entry)| match entry {
                    PanelEntry::GitGraph { view, .. } => (Some(view.clone()), None),
                    PanelEntry::Document { view, .. }
                    | PanelEntry::RevisionSnapshot { view, .. } => (None, Some(view.clone())),
                })
                .collect();
        for (gv, dv) in entries_views {
            if let Some(v) = gv {
                v.update(cx, |view, cx| view.set_appearance(app.clone(), cx));
            }
            if let Some(v) = dv {
                v.update(cx, |view, cx| view.set_appearance(app.clone(), cx));
            }
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |m, cx| m.set_appearance(app.clone(), window, cx));
        }
        if let Some(dlg) = &self.fs_dialog {
            dlg.update(cx, |d, cx| d.set_appearance(app, cx));
        }
        cx.notify();
    }

    pub(super) fn open_settings(
        &mut self,
        initial_section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        self.quick_open = None;
        self._quick_open_sub = None;
        self.command_palette = None;
        self._command_palette_sub = None;
        self.repo_overview = None;
        self._repo_overview_sub = None;
        let cfg = self.config.clone();
        let cfg_path = self.config_path.clone();
        let state_path = self.state_path.clone();
        let app = self.appearance.clone();
        let diagnostics = self.build_diagnostics_snapshot();
        let modal = cx.new(|cx| {
            let mut m =
                SettingsModal::new(initial_section, cfg, cfg_path, state_path, app, window, cx);
            m.set_diagnostics(diagnostics, cx);
            m
        });
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            SettingsEvent::ConfigChanged {
                config,
                reload_active_workspace,
                activate_workspace_id,
            } => {
                wb.request_apply_config_from_settings(
                    (**config).clone(),
                    *reload_active_workspace,
                    activate_workspace_id.clone(),
                    window,
                    cx,
                );
            }
            SettingsEvent::OpenRawConfig => {
                wb.dismiss_context_menu(window, cx);
                wb.settings_modal = None;
                wb._settings_subs.clear();
                let p = wb.canonical_config_path.clone();
                wb.open_document(p, false, true, None, window, cx);
            }
            SettingsEvent::ReloadFromDisk => {
                wb.hot_reload_config(window, cx);
            }
            SettingsEvent::Close => {
                wb.dismiss_context_menu(window, cx);
                wb.settings_modal = None;
                wb._settings_subs.clear();
                window.focus(&wb.focus_handle, cx);
                cx.notify();
            }
        });
        let path_ctx_sub = cx.subscribe_in(
            &modal,
            window,
            |wb, _, req: &SettingsPathContextMenuRequest, window, cx| {
                wb.open_settings_path_context_menu(req.clone(), window, cx);
            },
        );
        self.settings_modal = Some(modal);
        self._settings_subs = vec![sub, path_ctx_sub];
        cx.notify();
    }

    pub(super) fn open_settings_for_workspace(
        &mut self,
        workspace_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(SettingsSection::Workspaces, window, cx);
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |m, cx| {
                m.select_workspace_by_id(&workspace_id, window, cx);
            });
        }
    }

    pub(super) fn prompt_import_code_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = match self.appearance.locale {
            UiLocale::ZhCn => "选择 VS Code .code-workspace 文件",
            UiLocale::EnUs => "Select VS Code .code-workspace File",
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt_title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |wb, window, cx| {
                        let mut new_cfg = wb.config.clone();
                        let existing: HashSet<String> =
                            new_cfg.workspaces.iter().map(|w| w.id.clone()).collect();
                        let name = path
                            .file_stem()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Code Workspace".to_string());
                        let id = WorkspaceConfig::unique_id(&name, &existing);
                        new_cfg.workspaces.push(WorkspaceConfig {
                            id: id.clone(),
                            name,
                            short_label: None,
                            roots: Vec::new(),
                            code_workspace: Some(shorten_home_path(&path)),
                            max_depth: None,
                            exclude_dirs: Vec::new(),
                            ephemeral: false,
                        });
                        wb.request_apply_config_from_settings(new_cfg, true, Some(id), window, cx);
                        let msg = match wb.appearance.locale {
                            UiLocale::ZhCn => "已导入 .code-workspace 并保存至 config.toml",
                            UiLocale::EnUs => "Imported .code-workspace and saved to config.toml",
                        };
                        wb.show_toast(msg, window, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn prompt_quick_add_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = match self.appearance.locale {
            UiLocale::ZhCn => "选择工作区文件夹",
            UiLocale::EnUs => "Select Workspace Folder",
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(prompt_title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |wb, window, cx| {
                    let mut new_cfg = wb.config.clone();
                    let mut existing: HashSet<String> =
                        new_cfg.workspaces.iter().map(|w| w.id.clone()).collect();
                    let mut last_id = None;
                    for path in paths {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Workspace".to_string());
                        let id = WorkspaceConfig::unique_id(&name, &existing);
                        existing.insert(id.clone());
                        new_cfg.workspaces.push(WorkspaceConfig {
                            id: id.clone(),
                            name,
                            short_label: None,
                            roots: vec![shorten_home_path(&path)],
                            code_workspace: None,
                            max_depth: None,
                            exclude_dirs: Vec::new(),
                            ephemeral: false,
                        });
                        last_id = Some(id);
                    }
                    if let Some(id) = last_id {
                        wb.request_apply_config_from_settings(new_cfg, true, Some(id), window, cx);
                        let msg = match wb.appearance.locale {
                            UiLocale::ZhCn => "已添加工作区并保存至 config.toml",
                            UiLocale::EnUs => "Workspace added and saved to config.toml",
                        };
                        wb.show_toast(msg, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_context_menu(window, cx);
        if self.fs_dialog.is_some() || self.save_prompt.is_some() {
            return;
        }
        self.command_palette = None;
        self._command_palette_sub = None;
        self.repo_overview = None;
        self._repo_overview_sub = None;
        self.settings_modal = None;
        self._settings_subs.clear();
        let files = self
            .active_runtime()
            .map(|rt| Arc::clone(&rt.file_index))
            .unwrap_or_else(|| Arc::new(Vec::new()));
        let appearance = self.appearance.clone();
        let modal = cx.new(|cx| QuickOpenModal::new(files, appearance, window, cx));
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            QuickOpenEvent::Close => {
                wb.quick_open = None;
                wb._quick_open_sub = None;
                cx.notify();
            }
            QuickOpenEvent::SelectFile { path, split_right } => {
                wb.quick_open = None;
                wb._quick_open_sub = None;
                wb.open_document(path.clone(), *split_right, false, None, window, cx);
            }
        });
        self.quick_open = Some(modal);
        self._quick_open_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn open_content_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.sidebar_mode = SidebarMode::ContentSearch;
        self.search_view
            .update(cx, |sv, cx| sv.focus_query(window, cx));
        cx.notify();
    }

    pub(super) fn open_content_search_in_dir(
        &mut self,
        include_glob: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = true;
        self.sidebar_mode = SidebarMode::ContentSearch;
        self.search_view
            .update(cx, |sv, cx| sv.set_include_filter(include_glob, window, cx));
        cx.notify();
    }

    pub(super) fn open_document_markdown_mode(
        &mut self,
        path: PathBuf,
        edit_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_document(path, false, edit_mode, None, window, cx);
    }

    pub(super) fn open_file_git_history(
        &mut self,
        repo_id: RepoId,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_repo_graph(repo_id.clone(), false, window, cx);
        if let Some(pid) = self.dock.panel_id_for_repo(&repo_id) {
            if let Some(PanelEntry::GitGraph { view, .. }) = self.dock.entry(pid) {
                let gv = view.clone();
                let filter_path = rel_path.clone();
                gv.update(cx, |v, cx| v.filter_file_history(filter_path, window, cx));
            }
        }
        let label = strings(self.appearance.locale).git_graph.file_history;
        self.show_toast(format!("{label}: {rel_path}"), window, cx);
    }

    /* ---------- Unified Context Menu Host & Dock Tab Menus (SDD-08) ---------- */

    pub(super) fn switch_workspace_by_index(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.config.workspaces.get(index) {
            let id = ws.id.clone();
            self.request_switch_workspace(id, window, cx);
        }
    }

    pub(super) fn handle_dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Esc dismissal priority: ContextMenu -> FsDialog -> SavePrompt -> CommandPalette ->
        // RepoOverview -> QuickOpen -> Settings -> Graph popups -> Document find bar.
        if self.dismiss_context_menu(window, cx) {
            return;
        }
        if let Some(dlg) = &self.fs_dialog {
            if !dlg.read(cx).state().submitting {
                self.close_fs_dialog(window, cx);
            }
            return;
        }
        if let Some(prompt) = &self.save_prompt {
            if !prompt.saving {
                self.cancel_save_prompt(cx);
            }
            return;
        }
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        if self.repo_overview.is_some() {
            self.close_repo_overview(window, cx);
            return;
        }
        if self.quick_open.is_some() {
            self.quick_open = None;
            self._quick_open_sub = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if self.settings_modal.is_some() {
            self.settings_modal = None;
            self._settings_subs.clear();
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        let graphs: Vec<_> = self
            .dock
            .entries()
            .filter_map(|(_, e)| match e {
                PanelEntry::GitGraph { view, .. } => Some(view.clone()),
                _ => None,
            })
            .collect();
        let mut dismissed_graph_popup = false;
        for gv in graphs {
            if gv.update(cx, |view, cx| view.dismiss_popups(cx)) {
                dismissed_graph_popup = true;
            }
        }
        if dismissed_graph_popup {
            return;
        }
        if let Some(PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. }) =
            self.dock.active_entry(window, cx)
        {
            let view = view.clone();
            view.update(cx, |doc, cx| {
                doc.close_find_bar(cx);
            });
        }
    }

    pub(super) fn attach_workbench_actions(
        root: Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        root.on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
            this.open_settings(SettingsSection::Appearance, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ZoomIn, window, cx| {
            this.adjust_ui_scale(Some(UI_SCALE_STEP), window, cx);
        }))
        .on_action(cx.listener(|this, _: &ZoomOut, window, cx| {
            this.adjust_ui_scale(Some(-UI_SCALE_STEP), window, cx);
        }))
        .on_action(cx.listener(|this, _: &ResetZoom, window, cx| {
            this.adjust_ui_scale(None, window, cx);
        }))
        .on_action(cx.listener(|this, _: &QuickOpenFile, window, cx| {
            this.open_quick_open(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
            this.open_command_palette(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenContentSearch, window, cx| {
            this.open_content_search(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleGitGraph, window, cx| {
            this.toggle_global_graph(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleRepoOverview, window, cx| {
            this.toggle_repo_overview(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleSplitPane, window, cx| {
            this.toggle_split(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
            this.sidebar_open = !this.sidebar_open;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
            this.request_close_active_tab(window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace1, window, cx| {
            this.switch_workspace_by_index(0, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace2, window, cx| {
            this.switch_workspace_by_index(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace3, window, cx| {
            this.switch_workspace_by_index(2, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace4, window, cx| {
            this.switch_workspace_by_index(3, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace5, window, cx| {
            this.switch_workspace_by_index(4, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace6, window, cx| {
            this.switch_workspace_by_index(5, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace7, window, cx| {
            this.switch_workspace_by_index(6, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace8, window, cx| {
            this.switch_workspace_by_index(7, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SwitchWorkspace9, window, cx| {
            this.switch_workspace_by_index(8, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SaveDocument, window, cx| {
            if let Some(PanelEntry::Document { view, .. }) = this.dock.active_entry(window, cx) {
                let view = view.clone();
                view.update(cx, |doc, cx| doc.save(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &FindInDocument, window, cx| {
            match this.dock.active_entry(window, cx) {
                Some(
                    PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. },
                ) => {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.open_find_bar(false, window, cx));
                }
                Some(PanelEntry::GitGraph { view, .. }) => {
                    let view = view.clone();
                    view.update(cx, |gv, cx| gv.focus_filter(window, cx));
                }
                None => {}
            }
        }))
        .on_action(cx.listener(|this, _: &ReplaceInDocument, window, cx| {
            if let Some(PanelEntry::Document { view, .. }) = this.dock.active_entry(window, cx) {
                let view = view.clone();
                view.update(cx, |doc, cx| doc.open_find_bar(true, window, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &FocusGraphFilter, window, cx| {
            if let Some(PanelEntry::GitGraph { view, .. }) = this.dock.active_entry(window, cx) {
                let view = view.clone();
                view.update(cx, |gv, cx| gv.focus_filter(window, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &PrevDiffHunk, window, cx| {
            this.jump_active_graph_hunk(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NextDiffHunk, window, cx| {
            this.jump_active_graph_hunk(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleMarkdownMode, window, cx| {
            if let Some(
                PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. },
            ) = this.dock.active_entry(window, cx)
            {
                let view = view.clone();
                view.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
            }
        }))
        .on_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
            this.handle_show_context_menu_action(window, cx);
        }))
        .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
            this.handle_dismiss_overlay(window, cx);
        }))
    }
}
