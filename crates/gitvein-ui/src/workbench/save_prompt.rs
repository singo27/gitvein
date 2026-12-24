//! Dirty-document confirmation state machine and modal dialog UI.
//!
//! Guards destructive actions (closing a dirty document tab, switching workspaces,
//! deleting the active workspace, or closing the window) so unsaved edits cannot be
//! silently lost.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px, rgb,
};

use crate::i18n::{UiLocale, strings};
use crate::theme::GitVeinColors;

use super::WorkbenchWindow;

/// Action deferred until all targeted dirty documents are saved or explicitly discarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingDirtyAction {
    CloseDocument { path: PathBuf },
    SwitchWorkspace { workspace_id: String },
    CloseWindow,
    ApplyPendingConfig,
}

/// Lightweight descriptor of a dirty document displayed inside the confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyDocSummary {
    pub path: PathBuf,
    pub title: String,
}

/// Transition outcome after receiving a `DocumentSaveResult` while saving all dirty docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveProgressOutcome {
    /// Still waiting on other pending saves (or result did not belong to this batch).
    InProgress,
    /// Every targeted dirty document saved successfully; caller should execute the action.
    AllSaved(PendingDirtyAction),
    /// At least one document failed to save; caller should abort the pending action.
    Failed { failed_path: PathBuf },
}

/// Pure state machine tracking the active dirty-save confirmation modal.
#[derive(Debug, Clone)]
pub struct SavePromptState {
    pub action: PendingDirtyAction,
    pub dirty_docs: Vec<DirtyDocSummary>,
    pub saving: bool,
    pub pending_saves: HashSet<PathBuf>,
}

impl SavePromptState {
    /// Creates a new prompt state if `dirty_docs` is non-empty.
    pub fn new(action: PendingDirtyAction, dirty_docs: Vec<DirtyDocSummary>) -> Option<Self> {
        if dirty_docs.is_empty() {
            return None;
        }
        Some(Self {
            action,
            dirty_docs,
            saving: false,
            pending_saves: HashSet::new(),
        })
    }

    /// Transitions into the "saving all" phase and returns the list of document paths
    /// that must be saved. Idempotent while already saving.
    pub fn begin_save_all(&mut self) -> Vec<PathBuf> {
        if self.saving {
            return Vec::new();
        }
        self.saving = true;
        self.pending_saves = self.dirty_docs.iter().map(|d| d.path.clone()).collect();
        self.dirty_docs.iter().map(|d| d.path.clone()).collect()
    }

    /// Records the asynchronous save result for `path` and returns the next transition.
    pub fn record_save_result(&mut self, path: &Path, ok: bool) -> SaveProgressOutcome {
        if !self.saving {
            return SaveProgressOutcome::InProgress;
        }
        if !self.pending_saves.remove(path) {
            return SaveProgressOutcome::InProgress;
        }
        if !ok {
            self.saving = false;
            self.pending_saves.clear();
            return SaveProgressOutcome::Failed {
                failed_path: path.to_path_buf(),
            };
        }
        if self.pending_saves.is_empty() {
            self.saving = false;
            return SaveProgressOutcome::AllSaved(self.action.clone());
        }
        SaveProgressOutcome::InProgress
    }
}

impl WorkbenchWindow {
    pub(super) fn render_save_prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let prompt = self.save_prompt.as_ref()?;
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let saving = prompt.saving;

        let message = match (&prompt.action, locale) {
            (PendingDirtyAction::CloseDocument { .. }, _) => s.dialog.unsaved_message.to_string(),
            (PendingDirtyAction::SwitchWorkspace { .. }, UiLocale::ZhCn) => {
                "切换工作区前，是否保存当前未保存的文档更改？".to_string()
            }
            (PendingDirtyAction::SwitchWorkspace { .. }, UiLocale::EnUs) => {
                "Save unsaved document changes before switching workspaces?".to_string()
            }
            (PendingDirtyAction::CloseWindow, UiLocale::ZhCn) => {
                "关闭窗口前，是否保存以下未保存的文档更改？".to_string()
            }
            (PendingDirtyAction::CloseWindow, UiLocale::EnUs) => {
                "Save unsaved document changes before closing the window?".to_string()
            }
            (PendingDirtyAction::ApplyPendingConfig, UiLocale::ZhCn) => {
                "移除或切换当前工作区前，是否保存未保存的文档更改？".to_string()
            }
            (PendingDirtyAction::ApplyPendingConfig, UiLocale::EnUs) => {
                "Save unsaved document changes before leaving the active workspace?".to_string()
            }
        };

        let save_label = if saving {
            match locale {
                UiLocale::ZhCn => "保存中...",
                UiLocale::EnUs => "Saving...",
            }
        } else {
            match locale {
                UiLocale::ZhCn => "保存并继续",
                UiLocale::EnUs => "Save & Continue",
            }
        };

        let discard_label = match locale {
            UiLocale::ZhCn => "放弃修改",
            UiLocale::EnUs => s.dialog.discard_changes,
        };

        let docs = prompt.dirty_docs.clone();

        Some(
            div()
                .id("save-prompt-backdrop")
                .absolute()
                .inset_0()
                .bg(GitVeinColors::with_alpha(0x000000, 0.52))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !saving {
                        this.cancel_save_prompt(cx);
                    }
                }))
                .child(
                    div()
                        .id("save-prompt-dialog")
                        .w(px(self.appearance.scale(440.0)))
                        .max_w(px(520.0))
                        .rounded(px(10.0))
                        .bg(rgb(c.card))
                        .border_1()
                        .border_color(rgb(c.border))
                        .shadow_lg()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(rgb(c.warning))
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(c.foreground))
                                        .child(s.dialog.unsaved_title),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(c.muted_foreground))
                                .child(message),
                        )
                        .child(
                            div()
                                .id("save-prompt-doc-list")
                                .max_h(px(self.appearance.scale(160.0)))
                                .overflow_y_scroll()
                                .rounded(px(6.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(docs.into_iter().map(|doc| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(rgb(c.foreground))
                                        .child(div().text_color(rgb(c.warning)).child("●"))
                                        .child(div().truncate().child(doc.title))
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .pt_1()
                                .child(
                                    div()
                                        .id("save-prompt-cancel")
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !saving {
                                                this.cancel_save_prompt(cx);
                                            }
                                        }))
                                        .child(s.dialog.cancel),
                                )
                                .child(
                                    div()
                                        .id("save-prompt-discard")
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .bg(GitVeinColors::with_alpha(c.error, 0.14))
                                        .border_1()
                                        .border_color(GitVeinColors::with_alpha(c.error, 0.55))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(c.error))
                                        .hover(move |st| {
                                            st.bg(GitVeinColors::with_alpha(c.error, 0.24))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if !saving {
                                                this.confirm_save_prompt_discard(window, cx);
                                            }
                                        }))
                                        .child(discard_label),
                                )
                                .child(
                                    div()
                                        .id("save-prompt-save")
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .bg(rgb(c.primary))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(c.primary_foreground))
                                        .when(!saving, |d| {
                                            d.cursor_pointer().on_click(cx.listener(
                                                |this, _, window, cx| {
                                                    this.confirm_save_prompt_save_all(window, cx);
                                                },
                                            ))
                                        })
                                        .child(save_label),
                                ),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(name: &str) -> DirtyDocSummary {
        DirtyDocSummary {
            path: PathBuf::from(format!("/ws/{name}")),
            title: name.to_string(),
        }
    }

    #[test]
    fn empty_dirty_docs_does_not_open_prompt() {
        assert!(SavePromptState::new(PendingDirtyAction::CloseWindow, Vec::new()).is_none());
    }

    #[test]
    fn multi_file_save_all_succeed_resumes_action() {
        let action = PendingDirtyAction::SwitchWorkspace {
            workspace_id: "ws-2".into(),
        };
        let mut state = SavePromptState::new(action.clone(), vec![doc("a.rs"), doc("b.md")])
            .expect("prompt should open");

        let to_save = state.begin_save_all();
        assert_eq!(to_save.len(), 2);
        assert!(state.saving);
        // Second click while saving is a no-op
        assert!(state.begin_save_all().is_empty());

        // Unrelated file save is ignored
        assert_eq!(
            state.record_save_result(Path::new("/ws/other.txt"), true),
            SaveProgressOutcome::InProgress
        );

        // First target succeeds -> still waiting on second
        assert_eq!(
            state.record_save_result(Path::new("/ws/a.rs"), true),
            SaveProgressOutcome::InProgress
        );
        assert_eq!(state.pending_saves.len(), 1);

        // Second target succeeds -> AllSaved(action)
        assert_eq!(
            state.record_save_result(Path::new("/ws/b.md"), true),
            SaveProgressOutcome::AllSaved(action)
        );
        assert!(!state.saving);
        assert!(state.pending_saves.is_empty());
    }

    #[test]
    fn multi_file_save_one_failure_aborts_pending_action() {
        let mut state = SavePromptState::new(
            PendingDirtyAction::CloseWindow,
            vec![doc("a.rs"), doc("b.rs")],
        )
        .unwrap();
        let _ = state.begin_save_all();

        assert_eq!(
            state.record_save_result(Path::new("/ws/a.rs"), true),
            SaveProgressOutcome::InProgress
        );
        assert_eq!(
            state.record_save_result(Path::new("/ws/b.rs"), false),
            SaveProgressOutcome::Failed {
                failed_path: PathBuf::from("/ws/b.rs"),
            }
        );
        assert!(!state.saving);
        assert!(state.pending_saves.is_empty());
    }

    #[test]
    fn single_file_close_prompt_and_discard_or_cancel_semantics() {
        let action = PendingDirtyAction::CloseDocument {
            path: PathBuf::from("/ws/notes.md"),
        };
        let mut state = SavePromptState::new(action.clone(), vec![doc("notes.md")]).unwrap();
        // Before begin_save_all, stray save events do not complete the prompt
        assert_eq!(
            state.record_save_result(Path::new("/ws/notes.md"), true),
            SaveProgressOutcome::InProgress
        );
        // Discard / cancel are represented by dropping the state and either running or aborting `state.action`
        let discarded_action = state.action.clone();
        assert_eq!(discarded_action, action);

        let _ = state.begin_save_all();
        assert_eq!(
            state.record_save_result(Path::new("/ws/notes.md"), true),
            SaveProgressOutcome::AllSaved(action)
        );
    }
}
