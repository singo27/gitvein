//! Global keyboard action handlers, appearance toggling, modals, and cross-panel commands.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gitvein_config::{
    shorten_home_path, ThemeMode, WorkspaceConfig, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE,
    UI_SCALE_STEP,
};
use gitvein_workspace::RepoId;
use gpui::{
    AppContext as _, Context, InteractiveElement as _, PathPromptOptions, Stateful, Window,
};
use gpui_component::menu::ShowContextMenu;

use super::dock_manager::PanelEntry;
use super::{SidebarMode, WorkbenchWindow};
use crate::i18n::{strings, UiLocale};
use crate::search::{QuickOpenEvent, QuickOpenModal};
use crate::settings::{
    SettingsEvent, SettingsModal, SettingsPathContextMenuRequest, SettingsSection,
};
use crate::theme::apply_appearance;
use crate::{
    CloseActiveTab, DismissOverlay, FindInDocument, FocusGraphFilter, OpenContentSearch,
    OpenSettings, QuickOpenFile, ReplaceInDocument, ResetZoom, SaveDocument, SwitchWorkspace1,
    SwitchWorkspace2, SwitchWorkspace3, SwitchWorkspace4, SwitchWorkspace5, SwitchWorkspace6,
    SwitchWorkspace7, SwitchWorkspace8, SwitchWorkspace9, ToggleGitGraph, ToggleMarkdownMode,
    ToggleSidebar, ToggleSplitPane, ZoomIn, ZoomOut,
};

impl WorkbenchWindow {
    pub(super) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_mode = if self.colors.is_dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let mut new_cfg = self.config.clone();
        new_cfg.ui.theme = next_mode;
        self.apply_and_save_config(new_cfg, false, None, window, cx);
        if let Some(modal) = &self.settings_modal {
            let cfg = self.config.clone();
            let app = self.appearance.clone();
            modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
        }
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
        let entries_views: Vec<_> = self
            .dock
            .entries()
            .map(|(_, entry)| match entry {
                PanelEntry::GitGraph { view, .. } => (Some(view.clone()), None),
                PanelEntry::Document { view, .. } => (None, Some(view.clone())),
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
            modal.update(cx, |m, cx| m.set_appearance(app.clone(), cx));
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
        let cfg = self.config.clone();
        let cfg_path = self.config_path.clone();
        let state_path = self.state_path.clone();
        let app = self.appearance.clone();
        let modal = cx.new(|cx| {
            SettingsModal::new(initial_section, cfg, cfg_path, state_path, app, window, cx)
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
        // Esc always closes an open context menu first before modals or search bars.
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
        if self.settings_modal.is_some() {
            self.settings_modal = None;
            self._settings_subs.clear();
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if self.quick_open.is_some() {
            self.quick_open = None;
            self._quick_open_sub = None;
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
        if let Some(PanelEntry::Document { view, .. }) = self.dock.active_entry(window, cx) {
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
        .on_action(cx.listener(|this, _: &OpenContentSearch, window, cx| {
            this.open_content_search(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleGitGraph, window, cx| {
            this.toggle_global_graph(window, cx);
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
                Some(PanelEntry::Document { view, .. }) => {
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
        .on_action(cx.listener(|this, _: &ToggleMarkdownMode, window, cx| {
            if let Some(PanelEntry::Document { view, .. }) = this.dock.active_entry(window, cx) {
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
