//! Dirty-save confirmation guards and pending-action resumption for `WorkbenchWindow`.

use std::collections::HashSet;
use std::path::PathBuf;

use gitvein_config::AppConfig;
use gpui::{Context, Window};
use gpui_component::dock::PanelId;

use super::dock_manager::PanelEntry;
use super::save_prompt::{
    DirtyDocSummary, PendingDirtyAction, SaveProgressOutcome, SavePromptState,
};
use super::WorkbenchWindow;
use crate::context_menu::{plan_tab_batch_close, TabCloseScope};
use crate::i18n::UiLocale;

impl WorkbenchWindow {
    fn request_close_document_by_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty_doc = self
            .dock
            .panel_id_for_path(&path)
            .and_then(|pid| self.dock.entry(pid))
            .and_then(|entry| match entry {
                PanelEntry::Document {
                    canonical_path,
                    title,
                    view,
                    ..
                } if view.read(cx).is_dirty() => Some(DirtyDocSummary {
                    path: canonical_path.clone(),
                    title: title.clone(),
                }),
                _ => None,
            });

        if let Some(summary) = dirty_doc {
            self.dismiss_context_menu(window, cx);
            self.pending_batch_close = None;
            self.save_prompt = SavePromptState::new(
                PendingDirtyAction::CloseDocument {
                    path: summary.path.clone(),
                },
                vec![summary],
            );
            cx.notify();
        } else {
            self.close_document_unchecked(&path, window, cx);
        }
    }

    pub(super) fn request_batch_close_tabs(
        &mut self,
        anchor: PanelId,
        scope: TabCloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.dock.tab_items_in_group_containing(anchor, cx);
        let plan = plan_tab_batch_close(&items, &anchor, scope);
        if plan.is_empty() {
            return;
        }

        if !plan.has_dirty() {
            for pid in plan.targets {
                self.dock.remove_panel(pid, window, cx);
            }
            self.sync_watcher_open_files();
            cx.notify();
            return;
        }

        let dirty_summaries: Vec<DirtyDocSummary> = plan
            .dirty_targets
            .iter()
            .filter_map(|pid| match self.dock.entry(*pid) {
                Some(PanelEntry::Document {
                    canonical_path,
                    title,
                    ..
                }) => Some(DirtyDocSummary {
                    path: canonical_path.clone(),
                    title: title.clone(),
                }),
                _ => None,
            })
            .collect();

        if let Some(first_dirty) = dirty_summaries.first() {
            self.dismiss_context_menu(window, cx);
            self.pending_batch_close = Some(plan.targets);
            self.save_prompt = SavePromptState::new(
                PendingDirtyAction::CloseDocument {
                    path: first_dirty.path.clone(),
                },
                dirty_summaries,
            );
            cx.notify();
        } else {
            for pid in plan.targets {
                self.dock.remove_panel(pid, window, cx);
            }
            self.sync_watcher_open_files();
            cx.notify();
        }
    }

    pub(super) fn request_close_panel_by_id(
        &mut self,
        pid: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.dock.entry(pid) else {
            return;
        };
        match entry {
            PanelEntry::GitGraph { .. } | PanelEntry::RevisionSnapshot { .. } => {
                self.dock.remove_panel(pid, window, cx);
                cx.notify();
            }
            PanelEntry::Document { canonical_path, .. } => {
                let path = canonical_path.clone();
                self.request_close_document_by_path(path, window, cx);
            }
        }
    }

    pub(super) fn request_close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_id) = self.dock.resolve_active_panel(window, cx) else {
            return;
        };
        self.request_close_panel_by_id(active_id, window, cx);
    }

    pub(super) fn request_switch_workspace(
        &mut self,
        ws_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        if self.active_workspace_id == ws_id {
            return;
        }
        let dirty_docs = self.dock.dirty_documents(cx);
        if let Some(prompt) = SavePromptState::new(
            PendingDirtyAction::SwitchWorkspace {
                workspace_id: ws_id.clone(),
            },
            dirty_docs,
        ) {
            self.pending_batch_close = None;
            self.save_prompt = Some(prompt);
            cx.notify();
        } else {
            self.perform_switch_workspace(ws_id, window, cx);
        }
    }

    /// Guard called by `on_window_should_close` (macOS/Linux/Windows) and CSD close button.
    /// Returns `true` to allow immediate close (after persisting session state), or `false`
    /// to veto close and display the dirty-save confirmation dialog.
    pub(super) fn request_close_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_context_menu(window, cx);
        if self.force_close_window {
            self.persist_current_workspace_session(window, cx);
            return true;
        }
        let dirty_docs = self.dock.dirty_documents(cx);
        if let Some(prompt) = SavePromptState::new(PendingDirtyAction::CloseWindow, dirty_docs) {
            self.settings_modal = None;
            self._settings_subs.clear();
            self.quick_open = None;
            self._quick_open_sub = None;
            self.command_palette = None;
            self._command_palette_sub = None;
            self.repo_overview = None;
            self._repo_overview_sub = None;
            self.fs_dialog = None;
            self._fs_dialog_sub = None;
            self.pending_batch_close = None;
            self.save_prompt = Some(prompt);
            cx.notify();
            false
        } else {
            self.persist_current_workspace_session(window, cx);
            true
        }
    }

    pub(super) fn request_apply_config_from_settings(
        &mut self,
        new_cfg: AppConfig,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaving_active_ws = {
            let new_ids: HashSet<&str> = new_cfg.workspaces.iter().map(|w| w.id.as_str()).collect();
            let active_removed = !self.active_workspace_id.is_empty()
                && !new_ids.contains(self.active_workspace_id.as_str());
            let switching_to_other = activate_workspace_id
                .as_deref()
                .is_some_and(|id| id != self.active_workspace_id);
            active_removed || switching_to_other
        };

        if leaving_active_ws {
            self.dismiss_context_menu(window, cx);
            let dirty_docs = self.dock.dirty_documents(cx);
            if let Some(prompt) =
                SavePromptState::new(PendingDirtyAction::ApplyPendingConfig, dirty_docs)
            {
                self.pending_config_change =
                    Some((new_cfg, reload_active_workspace, activate_workspace_id));
                self.settings_modal = None;
                self._settings_subs.clear();
                self.pending_batch_close = None;
                self.save_prompt = Some(prompt);
                cx.notify();
                return;
            }
        }

        self.apply_and_save_config(
            new_cfg,
            reload_active_workspace,
            activate_workspace_id,
            window,
            cx,
        );
    }

    pub(super) fn cancel_save_prompt(&mut self, cx: &mut Context<Self>) {
        self.save_prompt = None;
        self.pending_batch_close = None;
        self.pending_config_change = None;
        self.pending_post_switch_files.clear();
        cx.notify();
    }

    pub(super) fn confirm_save_prompt_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.save_prompt.take() else {
            return;
        };
        self.execute_pending_dirty_action(prompt.action, window, cx);
    }

    pub(super) fn confirm_save_prompt_save_all(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths_to_save = match self.save_prompt.as_mut() {
            Some(prompt) => prompt.begin_save_all(),
            None => return,
        };
        if paths_to_save.is_empty() {
            return;
        }
        cx.notify();

        for path in paths_to_save {
            let doc_view = self
                .dock
                .panel_id_for_path(&path)
                .and_then(|pid| self.dock.entry(pid))
                .and_then(|entry| match entry {
                    PanelEntry::Document { view, .. } => Some(view.clone()),
                    _ => None,
                });
            if let Some(view) = doc_view {
                view.update(cx, |doc, cx| doc.save_with_result(window, cx));
            } else {
                // Document was closed in the meantime; treat as failure to be safe
                self.handle_document_save_result(path, false, window, cx);
                return;
            }
        }
    }

    pub(super) fn handle_document_save_result(
        &mut self,
        path: PathBuf,
        ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = match self.save_prompt.as_mut() {
            Some(prompt) => prompt.record_save_result(&path, ok),
            None => return,
        };
        match outcome {
            SaveProgressOutcome::InProgress => {
                cx.notify();
            }
            SaveProgressOutcome::AllSaved(action) => {
                self.save_prompt = None;
                self.execute_pending_dirty_action(action, window, cx);
            }
            SaveProgressOutcome::Failed { failed_path } => {
                self.save_prompt = None;
                self.pending_batch_close = None;
                self.pending_config_change = None;
                let file_name = failed_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| failed_path.display().to_string());
                let msg = match self.appearance.locale {
                    UiLocale::ZhCn => format!("保存 {file_name} 失败，已取消操作"),
                    UiLocale::EnUs => format!("Failed to save {file_name}; action cancelled"),
                };
                self.show_toast(msg, window, cx);
            }
        }
    }

    fn execute_pending_dirty_action(
        &mut self,
        action: PendingDirtyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingDirtyAction::CloseDocument { path } => {
                if let Some(batch) = self.pending_batch_close.take() {
                    for pid in batch {
                        self.dock.remove_panel(pid, window, cx);
                    }
                    self.sync_watcher_open_files();
                    cx.notify();
                } else {
                    self.close_document_unchecked(&path, window, cx);
                }
            }
            PendingDirtyAction::SwitchWorkspace { workspace_id } => {
                self.dismiss_context_menu(window, cx);
                self.perform_switch_workspace(workspace_id, window, cx);
            }
            PendingDirtyAction::CloseWindow => {
                self.force_close_window = true;
                self.persist_current_workspace_session(window, cx);
                window.remove_window();
            }
            PendingDirtyAction::ApplyPendingConfig => {
                self.dismiss_context_menu(window, cx);
                if let Some((cfg, reload, activate)) = self.pending_config_change.take() {
                    self.apply_and_save_config(cfg, reload, activate, window, cx);
                }
            }
        }
    }
}
