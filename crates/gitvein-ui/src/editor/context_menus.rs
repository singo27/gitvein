//! Context menus for the code editor and read-only Markdown preview.

use std::rc::Rc;

use gpui::{ClipboardItem, Context, Focusable, Pixels, Point, Window};
use gpui_component::input::{Copy, Cut, Paste, SelectAll};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::{
    DocLoadState, DocViewMode, DocumentContextMenuRequest, DocumentOpenFileHistoryRequest,
    DocumentToastRequest, DocumentView,
};
use crate::context_menu::{format_path_line, ContextTarget};
use crate::i18n::strings;

impl DocumentView {
    /// Opens the appropriate themed context menu (Markdown Preview or Code Editor) at `position`
    /// for keyboard (`Shift+F10`) or programmatic invocation.
    pub fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }
        if self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.open_markdown_preview_context_menu(position, window, cx);
        } else {
            self.open_editor_context_menu(position, cx);
        }
    }

    pub(super) fn open_editor_context_menu(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }

        let (capabilities, hit, editor_focus) = {
            let state = self.editor_state.read(cx);
            let hit = state
                .hit_test(position)
                .or_else(|| state.context_menu_hit());
            (
                state.context_menu_capabilities(),
                hit,
                state.focus_handle(cx),
            )
        };
        let line = hit.and_then(|h| h.row).map(|r| r + 1);

        let target = ContextTarget::EditorText {
            path: self.path.clone(),
            line,
            is_markdown: self.is_markdown,
            is_dirty: self.is_dirty,
        };

        let locale = self.appearance.locale;
        let is_readonly = self.is_read_only();
        let is_dirty = self.is_dirty();
        let is_saving = self.saving;
        let is_markdown = self.is_markdown;
        let path = self.path.clone();
        let rel_path = self.rel_path.clone();
        let repo_id = self.repo_id.clone();
        let doc = cx.weak_entity();
        let editor_state = self.editor_state.clone();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                // Keep the editor's selection visibly highlighted while our themed PopupMenu is focused.
                let menu_focus = menu.focus_handle(cx);
                editor_state.update(cx, |state, cx| {
                    state.set_selection_focus(Some(menu_focus), cx);
                });

                let editable = capabilities.is_editable() && !is_readonly;
                let copyable = capabilities.is_copyable();
                let disabled = capabilities.is_disabled();

                let mut menu = menu
                    .action_context(editor_focus.clone())
                    .menu_with_disabled(cm.cut, Box::new(Cut), !(editable && copyable))
                    .menu_with_disabled(cm.copy, Box::new(Copy), !copyable)
                    .menu_with_disabled(cm.paste, Box::new(Paste), !editable)
                    .menu_with_disabled(cm.select_all, Box::new(SelectAll), disabled)
                    .separator();

                // Save (omitted in read-only revision snapshot mode)
                if !is_readonly {
                    let doc_save = doc.clone();
                    menu = menu.item(
                        PopupMenuItem::new(cm.save)
                            .disabled(!is_dirty || is_saving)
                            .on_click(move |_, _, cx| {
                                let _ = doc_save.update(cx, |this, cx| this.save(cx));
                            }),
                    );
                }

                // Find
                let doc_find = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.find).on_click(move |_, window, cx| {
                    let _ = doc_find.update(cx, |this, cx| {
                        this.open_find_bar(false, window, cx);
                    });
                }));

                // Replace (omitted in read-only revision snapshot mode)
                if !is_readonly {
                    let doc_replace = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.replace).on_click(
                        move |_, window, cx| {
                            let _ = doc_replace.update(cx, |this, cx| {
                                this.open_find_bar(true, window, cx);
                            });
                        },
                    ));
                }

                // Markdown: Switch to Preview Mode
                if is_markdown {
                    let doc_preview = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.switch_to_preview).on_click(
                        move |_, _, cx| {
                            let _ = doc_preview.update(cx, |this, cx| {
                                this.view_mode = DocViewMode::Preview;
                                cx.notify();
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // Copy path:line reference when cursor/click hit a line
                if let Some(line_no) = line {
                    let ref_text = format_path_line(&rel_path, line_no);
                    let doc_toast = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.copy_path_line).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(ref_text.clone()));
                            let _ = doc_toast.update(cx, |_, cx| {
                                cx.emit(DocumentToastRequest(
                                    cm.toast_copied_path_line.to_string(),
                                ));
                            });
                        },
                    ));
                }

                // View File Git History (when document belongs to a Git repository)
                if let Some(rid) = repo_id.clone() {
                    let history_rel = rel_path.clone();
                    let doc_hist = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.view_file_git_history).on_click(
                        move |_, _, cx| {
                            let _ = doc_hist.update(cx, |_, cx| {
                                cx.emit(DocumentOpenFileHistoryRequest {
                                    repo_id: rid.clone(),
                                    rel_path: history_rel.clone(),
                                });
                            });
                        },
                    ));
                }

                // Copy Relative Path
                let rel_copy = rel_path.clone();
                let doc_rel = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_relative_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        let _ = doc_rel.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Copy Absolute Path
                let abs_copy = path.to_string_lossy().into_owned();
                let doc_abs = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_absolute_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        let _ = doc_abs.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Reveal in System
                let reveal_path = path.clone();
                menu = menu.item(PopupMenuItem::new(cm.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&reveal_path);
                    },
                ));

                menu
            },
        );

        cx.emit(DocumentContextMenuRequest {
            position,
            target,
            builder,
        });
    }

    pub(super) fn open_markdown_preview_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }

        let target = ContextTarget::MarkdownPreview {
            path: self.path.clone(),
        };

        // Preserve focus on TextView (when inside this DocumentView) so dispatching `Copy`
        // copies the user's current Markdown preview selection without leaking to another pane.
        let copy_action_target = window
            .focused(cx)
            .filter(|_| self.focus_handle.contains_focused(window, cx))
            .unwrap_or_else(|| self.focus_handle.clone());

        let locale = self.appearance.locale;
        let path = self.path.clone();
        let rel_path = self.rel_path.clone();
        let repo_id = self.repo_id.clone();
        let doc = cx.weak_entity();
        let editor_state = self.editor_state.clone();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                let mut menu = menu
                    .action_context(copy_action_target.clone())
                    .menu(cm.copy_selected_text, Box::new(Copy));

                // Copy All Markdown Source
                let ed_copy = editor_state.clone();
                let doc_copy = doc.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(cm.copy_all_markdown).on_click(move |_, _, cx| {
                            let source = ed_copy.read(cx).value().to_string();
                            cx.write_to_clipboard(ClipboardItem::new_string(source));
                            let _ = doc_copy.update(cx, |_, cx| {
                                cx.emit(DocumentToastRequest(cm.toast_copied.to_string()));
                            });
                        }),
                    )
                    .separator();

                // Switch to Source Editor
                let doc_edit = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.switch_to_source).on_click(
                    move |_, window, cx| {
                        let _ = doc_edit.update(cx, |this, cx| {
                            this.view_mode = DocViewMode::Edit;
                            this.editor_state.update(cx, |st, cx| st.focus(window, cx));
                            cx.notify();
                        });
                    },
                ));

                // View File Git History (when document belongs to a Git repository)
                if let Some(rid) = repo_id.clone() {
                    let history_rel = rel_path.clone();
                    let doc_hist = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.view_file_git_history).on_click(
                        move |_, _, cx| {
                            let _ = doc_hist.update(cx, |_, cx| {
                                cx.emit(DocumentOpenFileHistoryRequest {
                                    repo_id: rid.clone(),
                                    rel_path: history_rel.clone(),
                                });
                            });
                        },
                    ));
                }

                // Copy Relative Path
                let rel_copy = rel_path.clone();
                let doc_rel = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_relative_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        let _ = doc_rel.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Copy Absolute Path
                let abs_copy = path.to_string_lossy().into_owned();
                let doc_abs = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_absolute_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        let _ = doc_abs.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Reveal in System
                let reveal_path = path.clone();
                menu = menu.item(PopupMenuItem::new(cm.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&reveal_path);
                    },
                ));

                menu
            },
        );

        cx.emit(DocumentContextMenuRequest {
            position,
            target,
            builder,
        });
    }
}
