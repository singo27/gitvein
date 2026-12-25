//! Reusable themed modal dialogs for lightweight file-tree management
//! (`NewFile`, `NewFolder`, `Rename`, `Delete`).
//!
//! Styled to match `save_prompt.rs` and kept strictly UI-only: validated names and
//! deletion confirmations are emitted via [`FsDialogEvent`] so the caller (`WorkbenchWindow`)
//! executes background filesystem mutations through `gitvein_workspace::fs_ops`.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, App, AppContext as _, Context, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable as _;

use crate::i18n::{strings, FsDialogStrings};
use crate::theme::{AppearanceSettings, GitVeinColors};

/// Kind of filesystem entry targeted by Rename or Delete dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsEntryKind {
    File,
    Folder,
    Symlink,
}

/// Deletion mode confirmed by the user in the Delete dialog.
///
/// Mirrors `gitvein_workspace::fs_ops::DeleteMode` without coupling the UI modal
/// directly to filesystem I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsDeleteMode {
    /// Default: move entry to OS Trash / Recycle Bin.
    Trash,
    /// Explicit fallback when Trash is unavailable and the user confirms permanent deletion.
    Permanent,
}

/// Lightweight descriptor of an open dirty document affected by a pending delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsDirtyDocNotice {
    pub path: PathBuf,
    pub title: String,
}

/// Validation failure reason for create/rename entry names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameValidationError {
    Empty,
    DotOrParent,
    PathSeparator,
    ControlChar,
    ProtectedGit,
    TrailingDotOrSpace,
    WindowsReserved,
    Unchanged,
}

impl NameValidationError {
    /// Maps this validation error to its localized label in [`FsDialogStrings`].
    pub const fn message(self, s: &FsDialogStrings) -> &'static str {
        match self {
            Self::Empty => s.err_empty_name,
            Self::DotOrParent => s.err_dot_name,
            Self::PathSeparator => s.err_path_separator,
            Self::ControlChar => s.err_control_char,
            Self::ProtectedGit => s.err_reserved_git,
            Self::TrailingDotOrSpace => s.err_trailing_dot_or_space,
            Self::WindowsReserved => s.err_windows_reserved,
            Self::Unchanged => s.err_unchanged_name,
        }
    }
}

/// Active variant of the file-management modal dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsDialogKind {
    NewFile {
        parent_dir: PathBuf,
        display_parent: String,
    },
    NewFolder {
        parent_dir: PathBuf,
        display_parent: String,
    },
    Rename {
        target: PathBuf,
        current_name: String,
        entry_kind: FsEntryKind,
        display_path: String,
    },
    Delete {
        target: PathBuf,
        entry_kind: FsEntryKind,
        display_path: String,
        dirty_docs: Vec<FsDirtyDocNotice>,
        trash_unavailable: bool,
        trash_unavailable_reason: Option<String>,
        confirm_permanent: bool,
    },
}

/// Events emitted by [`FsDialogView`] to its host (`WorkbenchWindow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsDialogEvent {
    ConfirmCreateFile { parent_dir: PathBuf, name: String },
    ConfirmCreateFolder { parent_dir: PathBuf, name: String },
    ConfirmRename { target: PathBuf, new_name: String },
    ConfirmDelete { target: PathBuf, mode: FsDeleteMode },
    Cancel,
}

/// Pure, GPUI-free state machine for [`FsDialogView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsDialogState {
    pub kind: FsDialogKind,
    pub input_value: String,
    pub touched: bool,
    pub validation_error: Option<NameValidationError>,
    pub backend_error: Option<String>,
    pub submitting: bool,
}

impl FsDialogState {
    /// Creates state for the "New File" dialog inside `parent_dir`.
    pub fn new_file(parent_dir: PathBuf, display_parent: impl Into<String>) -> Self {
        Self {
            kind: FsDialogKind::NewFile {
                parent_dir,
                display_parent: display_parent.into(),
            },
            input_value: String::new(),
            touched: false,
            validation_error: Some(NameValidationError::Empty),
            backend_error: None,
            submitting: false,
        }
    }

    /// Creates state for the "New Folder" dialog inside `parent_dir`.
    pub fn new_folder(parent_dir: PathBuf, display_parent: impl Into<String>) -> Self {
        Self {
            kind: FsDialogKind::NewFolder {
                parent_dir,
                display_parent: display_parent.into(),
            },
            input_value: String::new(),
            touched: false,
            validation_error: Some(NameValidationError::Empty),
            backend_error: None,
            submitting: false,
        }
    }

    /// Creates state for the "Rename" dialog, pre-filling `current_name`.
    pub fn rename(
        target: PathBuf,
        current_name: impl Into<String>,
        entry_kind: FsEntryKind,
        display_path: impl Into<String>,
    ) -> Self {
        let current_name = current_name.into();
        let initial_input = current_name.clone();
        Self {
            kind: FsDialogKind::Rename {
                target,
                current_name,
                entry_kind,
                display_path: display_path.into(),
            },
            input_value: initial_input,
            touched: false,
            validation_error: Some(NameValidationError::Unchanged),
            backend_error: None,
            submitting: false,
        }
    }

    /// Creates state for the "Delete" confirmation dialog.
    pub fn delete(
        target: PathBuf,
        entry_kind: FsEntryKind,
        display_path: impl Into<String>,
        dirty_docs: Vec<FsDirtyDocNotice>,
    ) -> Self {
        Self {
            kind: FsDialogKind::Delete {
                target,
                entry_kind,
                display_path: display_path.into(),
                dirty_docs,
                trash_unavailable: false,
                trash_unavailable_reason: None,
                confirm_permanent: false,
            },
            input_value: String::new(),
            touched: false,
            validation_error: None,
            backend_error: None,
            submitting: false,
        }
    }

    /// Returns `true` when this dialog displays a single-line name input.
    pub fn has_name_input(&self) -> bool {
        !matches!(self.kind, FsDialogKind::Delete { .. })
    }

    /// Updates the current input value and refreshes live validation.
    pub fn set_input_value(&mut self, value: String) {
        self.input_value = value;
        self.touched = true;
        self.backend_error = None;
        self.validation_error = validate_for_kind(&self.kind, &self.input_value).err();
    }

    /// Returns the validation error to display inline (suppressed prior to user interaction).
    pub fn visible_validation_error(&self) -> Option<NameValidationError> {
        if self.touched {
            self.validation_error
        } else {
            None
        }
    }

    /// Returns `true` if the confirm action is currently allowed.
    pub fn can_confirm(&self) -> bool {
        if self.submitting {
            return false;
        }
        match &self.kind {
            FsDialogKind::NewFile { .. }
            | FsDialogKind::NewFolder { .. }
            | FsDialogKind::Rename { .. } => {
                validate_for_kind(&self.kind, &self.input_value).is_ok()
            }
            FsDialogKind::Delete {
                trash_unavailable,
                confirm_permanent,
                ..
            } => !*trash_unavailable || *confirm_permanent,
        }
    }

    /// Attempts to confirm the dialog, transitioning into `submitting = true` and returning
    /// the [`FsDialogEvent`] to emit on success.
    pub fn try_confirm(&mut self) -> Option<FsDialogEvent> {
        if self.submitting {
            return None;
        }
        self.touched = true;
        match &self.kind {
            FsDialogKind::NewFile { parent_dir, .. } => {
                if let Err(err) = validate_for_kind(&self.kind, &self.input_value) {
                    self.validation_error = Some(err);
                    return None;
                }
                self.validation_error = None;
                self.backend_error = None;
                self.submitting = true;
                Some(FsDialogEvent::ConfirmCreateFile {
                    parent_dir: parent_dir.clone(),
                    name: self.input_value.clone(),
                })
            }
            FsDialogKind::NewFolder { parent_dir, .. } => {
                if let Err(err) = validate_for_kind(&self.kind, &self.input_value) {
                    self.validation_error = Some(err);
                    return None;
                }
                self.validation_error = None;
                self.backend_error = None;
                self.submitting = true;
                Some(FsDialogEvent::ConfirmCreateFolder {
                    parent_dir: parent_dir.clone(),
                    name: self.input_value.clone(),
                })
            }
            FsDialogKind::Rename { target, .. } => {
                if let Err(err) = validate_for_kind(&self.kind, &self.input_value) {
                    self.validation_error = Some(err);
                    return None;
                }
                self.validation_error = None;
                self.backend_error = None;
                self.submitting = true;
                Some(FsDialogEvent::ConfirmRename {
                    target: target.clone(),
                    new_name: self.input_value.clone(),
                })
            }
            FsDialogKind::Delete {
                target,
                trash_unavailable,
                confirm_permanent,
                ..
            } => {
                if *trash_unavailable && !*confirm_permanent {
                    return None;
                }
                let mode = if *trash_unavailable {
                    FsDeleteMode::Permanent
                } else {
                    FsDeleteMode::Trash
                };
                self.backend_error = None;
                self.submitting = true;
                Some(FsDialogEvent::ConfirmDelete {
                    target: target.clone(),
                    mode,
                })
            }
        }
    }

    /// Toggles the explicit permanent-delete checkbox when Trash is unavailable.
    pub fn toggle_confirm_permanent(&mut self) {
        if let FsDialogKind::Delete {
            trash_unavailable,
            confirm_permanent,
            ..
        } = &mut self.kind
        {
            if *trash_unavailable && !self.submitting {
                *confirm_permanent = !*confirm_permanent;
                self.backend_error = None;
            }
        }
    }

    /// Transitions a Delete dialog into Trash-unavailable fallback mode so the user can
    /// explicitly opt into permanent deletion.
    pub fn mark_trash_unavailable(&mut self, reason: Option<String>) {
        if let FsDialogKind::Delete {
            trash_unavailable,
            trash_unavailable_reason,
            confirm_permanent,
            ..
        } = &mut self.kind
        {
            *trash_unavailable = true;
            *trash_unavailable_reason = reason;
            *confirm_permanent = false;
            self.submitting = false;
            self.backend_error = None;
        }
    }

    /// Records a backend failure message returned by the caller and re-enables editing.
    pub fn set_backend_error(&mut self, message: impl Into<String>) {
        self.backend_error = Some(message.into());
        self.submitting = false;
    }
}

/// Validates a single filesystem entry name according to SDD-08 Section 4.2 invariants.
pub fn validate_dialog_entry_name(name: &str) -> Result<(), NameValidationError> {
    if name.trim().is_empty() {
        return Err(NameValidationError::Empty);
    }
    if name == "." || name == ".." {
        return Err(NameValidationError::DotOrParent);
    }
    if name.contains('/') || name.contains('\\') {
        return Err(NameValidationError::PathSeparator);
    }
    if name.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(NameValidationError::ControlChar);
    }
    if name.eq_ignore_ascii_case(".git") {
        return Err(NameValidationError::ProtectedGit);
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(NameValidationError::TrailingDotOrSpace);
    }
    if is_windows_reserved_name(name) {
        return Err(NameValidationError::WindowsReserved);
    }
    Ok(())
}

fn validate_for_kind(kind: &FsDialogKind, value: &str) -> Result<(), NameValidationError> {
    validate_dialog_entry_name(value)?;
    if let FsDialogKind::Rename { current_name, .. } = kind {
        if value == current_name {
            return Err(NameValidationError::Unchanged);
        }
    }
    Ok(())
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Computes the UTF-8 byte range to pre-select when renaming an entry:
/// - Files / Symlinks: stem before the last `.` (preserving dotfiles like `.gitignore` whole).
/// - Folders: entire name.
pub fn rename_stem_selection_range(name: &str, entry_kind: FsEntryKind) -> Range<usize> {
    if matches!(entry_kind, FsEntryKind::Folder) {
        return 0..name.len();
    }
    match name.rfind('.') {
        Some(0) | None => 0..name.len(),
        Some(dot_idx) => 0..dot_idx,
    }
}

/* ---------- Reusable Themed Modal Entity (`FsDialogView`) ---------- */

/// Reusable themed modal view for file creation, folder creation, renaming, and deletion.
pub struct FsDialogView {
    state: FsDialogState,
    input: Option<Entity<InputState>>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FsDialogEvent> for FsDialogView {}

impl Focusable for FsDialogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl FsDialogView {
    /// Constructs a new themed file-management modal dialog and focuses its primary control.
    pub fn new(
        state: FsDialogState,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let s = &strings(appearance.locale).fs_dialog;
        let focus_handle = cx.focus_handle();
        let mut subscriptions = Vec::new();

        let input = match &state.kind {
            FsDialogKind::NewFile { .. } => {
                let placeholder = s.new_file_placeholder;
                let inp = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                inp.update(cx, |i, cx| i.focus(window, cx));
                Some(inp)
            }
            FsDialogKind::NewFolder { .. } => {
                let placeholder = s.new_folder_placeholder;
                let inp = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                inp.update(cx, |i, cx| i.focus(window, cx));
                Some(inp)
            }
            FsDialogKind::Rename {
                current_name,
                entry_kind,
                ..
            } => {
                let placeholder = s.rename_placeholder;
                let initial = current_name.clone();
                let sel_range = rename_stem_selection_range(&initial, *entry_kind);
                let inp = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                inp.update(cx, |i, cx| {
                    i.set_value(initial, window, cx);
                    i.focus(window, cx);
                    i.set_selected_range(sel_range, cx);
                });
                Some(inp)
            }
            FsDialogKind::Delete { .. } => {
                window.focus(&focus_handle, cx);
                None
            }
        };

        if let Some(inp) = &input {
            let sub = cx.subscribe_in(inp, window, |this, inp, ev, _window, cx| match ev {
                InputEvent::Change => {
                    let value = inp.read(cx).value().to_string();
                    this.state.set_input_value(value);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.submit(cx);
                }
                _ => {}
            });
            subscriptions.push(sub);
        }

        Self {
            state,
            input,
            appearance,
            colors,
            focus_handle,
            _subscriptions: subscriptions,
        }
    }

    /// Returns a read-only view of the dialog's current state.
    pub fn state(&self) -> &FsDialogState {
        &self.state
    }

    /// Updates theme/locale/scale dynamically while the modal is open.
    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    /// Displays an inline error message returned by a background `fs_ops` call.
    pub fn set_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.state.set_backend_error(message);
        cx.notify();
    }

    /// Switches an open Delete dialog into Trash-unavailable permanent-delete fallback mode.
    pub fn mark_trash_unavailable(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        self.state.mark_trash_unavailable(reason);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.state.try_confirm() {
            cx.notify();
            cx.emit(event);
        } else {
            cx.notify();
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.state.submitting {
            cx.emit(FsDialogEvent::Cancel);
        }
    }
}

impl Render for FsDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = &strings(self.appearance.locale).fs_dialog;
        let submitting = self.state.submitting;
        let can_confirm = self.state.can_confirm();

        let is_delete = matches!(self.state.kind, FsDialogKind::Delete { .. });
        let (title, accent_color) = match &self.state.kind {
            FsDialogKind::NewFile { .. } => (s.new_file_title, c.primary),
            FsDialogKind::NewFolder { .. } => (s.new_folder_title, c.primary),
            FsDialogKind::Rename { .. } => (s.rename_title, c.primary),
            FsDialogKind::Delete { .. } => (s.delete_title, c.error),
        };

        let confirm_label = if submitting {
            s.working_button
        } else {
            match &self.state.kind {
                FsDialogKind::NewFile { .. } | FsDialogKind::NewFolder { .. } => s.create_button,
                FsDialogKind::Rename { .. } => s.rename_button,
                FsDialogKind::Delete {
                    trash_unavailable, ..
                } => {
                    if *trash_unavailable {
                        s.delete_permanently_button
                    } else {
                        s.move_to_trash_button
                    }
                }
            }
        };

        let entry_kind_label = |kind: FsEntryKind| match kind {
            FsEntryKind::File => s.entry_kind_file,
            FsEntryKind::Folder => s.entry_kind_folder,
            FsEntryKind::Symlink => s.entry_kind_symlink,
        };

        let inline_error: Option<String> = self.state.backend_error.clone().or_else(|| {
            self.state
                .visible_validation_error()
                .map(|err| err.message(s).to_string())
        });

        let body = match &self.state.kind {
            FsDialogKind::NewFile { display_parent, .. }
            | FsDialogKind::NewFolder { display_parent, .. } => {
                let input = self.input.clone();
                let parent_text = format!("{} {}", s.parent_dir_label, display_parent);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(c.muted_foreground))
                            .truncate()
                            .child(parent_text),
                    )
                    .when_some(input, |this, inp| this.child(Input::new(&inp).small()))
                    .child(render_feedback_line(inline_error, s.enter_confirm_hint, c))
                    .into_any_element()
            }
            FsDialogKind::Rename {
                entry_kind,
                display_path,
                ..
            } => {
                let input = self.input.clone();
                let kind_tag = entry_kind_label(*entry_kind);
                let path_text = display_path.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(GitVeinColors::with_alpha(c.primary, 0.14))
                                    .text_color(rgb(c.primary))
                                    .flex_shrink_0()
                                    .child(kind_tag),
                            )
                            .child(
                                div()
                                    .text_color(rgb(c.muted_foreground))
                                    .truncate()
                                    .child(path_text),
                            ),
                    )
                    .when_some(input, |this, inp| this.child(Input::new(&inp).small()))
                    .child(render_feedback_line(inline_error, s.enter_confirm_hint, c))
                    .into_any_element()
            }
            FsDialogKind::Delete {
                entry_kind,
                display_path,
                dirty_docs,
                trash_unavailable,
                trash_unavailable_reason,
                confirm_permanent,
                ..
            } => {
                let kind_tag = entry_kind_label(*entry_kind);
                let path_text = display_path.clone();
                let is_symlink = matches!(entry_kind, FsEntryKind::Symlink);
                let trash_unavailable = *trash_unavailable;
                let trash_reason = trash_unavailable_reason.clone();
                let confirm_permanent = *confirm_permanent;
                let dirty_docs = dirty_docs.clone();
                let list_max_h = px(self.appearance.scale(140.0));

                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .rounded(px(6.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .px_2p5()
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(GitVeinColors::with_alpha(c.error, 0.14))
                                    .text_color(rgb(c.error))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex_shrink_0()
                                    .child(kind_tag),
                            )
                            .child(
                                div()
                                    .text_color(rgb(c.foreground))
                                    .truncate()
                                    .child(path_text),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(c.muted_foreground)).child(
                        if is_symlink {
                            s.symlink_notice
                        } else if trash_unavailable {
                            s.permanent_delete_warning
                        } else {
                            s.trash_notice
                        },
                    ))
                    .when(!dirty_docs.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(c.warning))
                                        .child(s.dirty_docs_warning),
                                )
                                .child(
                                    div()
                                        .id("fs-dialog-dirty-doc-list")
                                        .max_h(list_max_h)
                                        .overflow_y_scroll()
                                        .rounded(px(6.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(GitVeinColors::with_alpha(c.warning, 0.45))
                                        .p_2()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(dirty_docs.into_iter().map(|doc| {
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_xs()
                                                .text_color(rgb(c.foreground))
                                                .child(div().text_color(rgb(c.warning)).child("●"))
                                                .child(div().truncate().child(doc.title))
                                        })),
                                ),
                        )
                    })
                    .when(trash_unavailable, |this| {
                        this.child(
                            div()
                                .rounded(px(6.0))
                                .bg(GitVeinColors::with_alpha(c.error, 0.08))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.error, 0.4))
                                .p_2p5()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(c.error))
                                        .child(s.trash_unavailable_notice),
                                )
                                .when_some(trash_reason, |box_div, reason| {
                                    box_div.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(c.muted_foreground))
                                            .child(reason),
                                    )
                                })
                                .child(
                                    div()
                                        .id("fs-dialog-permanent-toggle")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.toggle_confirm_permanent();
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .size(px(14.0))
                                                .rounded(px(3.0))
                                                .border_1()
                                                .border_color(rgb(if confirm_permanent {
                                                    c.error
                                                } else {
                                                    c.border
                                                }))
                                                .bg(if confirm_permanent {
                                                    rgb(c.error)
                                                } else {
                                                    rgb(c.background)
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(rgb(c.primary_foreground))
                                                .flex_shrink_0()
                                                .child(if confirm_permanent { "✓" } else { "" }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(rgb(c.foreground))
                                                .child(s.permanent_delete_toggle),
                                        ),
                                ),
                        )
                    })
                    .when_some(inline_error, |this, err| {
                        this.child(div().text_xs().text_color(rgb(c.error)).child(err))
                    })
                    .into_any_element()
            }
        };

        div()
            .id("fs-dialog-backdrop")
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(0x000000, 0.52))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.cancel(cx);
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.cancel(cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "enter" if !this.state.has_name_input() => {
                        this.submit(cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("fs-dialog-card")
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
                                    .bg(rgb(accent_color))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(title),
                            ),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(
                                div()
                                    .id("fs-dialog-cancel")
                                    .px_3()
                                    .py_1p5()
                                    .rounded(px(6.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .when(!submitting, |d| {
                                        d.hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.cancel(cx);
                                            }),
                                        )
                                    })
                                    .child(s.cancel_button),
                            )
                            .child(if is_delete {
                                div()
                                    .id("fs-dialog-confirm")
                                    .px_3()
                                    .py_1p5()
                                    .rounded(px(6.0))
                                    .bg(GitVeinColors::with_alpha(
                                        c.error,
                                        if can_confirm { 0.16 } else { 0.06 },
                                    ))
                                    .border_1()
                                    .border_color(GitVeinColors::with_alpha(
                                        c.error,
                                        if can_confirm { 0.65 } else { 0.25 },
                                    ))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if can_confirm {
                                        rgb(c.error)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .when(can_confirm, |d| {
                                        d.hover(move |st| {
                                            st.bg(GitVeinColors::with_alpha(c.error, 0.26))
                                        })
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.submit(cx);
                                            }),
                                        )
                                    })
                                    .child(confirm_label)
                            } else {
                                div()
                                    .id("fs-dialog-confirm")
                                    .px_3()
                                    .py_1p5()
                                    .rounded(px(6.0))
                                    .bg(if can_confirm {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.background)
                                    })
                                    .border_1()
                                    .border_color(if can_confirm {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if can_confirm {
                                        rgb(c.primary_foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .when(can_confirm, |d| {
                                        d.cursor_pointer().on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.submit(cx);
                                            },
                                        ))
                                    })
                                    .child(confirm_label)
                            }),
                    ),
            )
    }
}

fn render_feedback_line(
    error: Option<String>,
    hint: &'static str,
    c: GitVeinColors,
) -> impl IntoElement {
    match error {
        Some(msg) => div().text_xs().text_color(rgb(c.error)).child(msg),
        None => div()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(hint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_entry_names_against_sdd08_invariants() {
        assert_eq!(validate_dialog_entry_name("notes.md"), Ok(()));
        assert_eq!(validate_dialog_entry_name(".gitignore"), Ok(()));
        assert_eq!(validate_dialog_entry_name("中文文档.md"), Ok(()));
        assert_eq!(validate_dialog_entry_name("console.rs"), Ok(()));

        assert_eq!(
            validate_dialog_entry_name(""),
            Err(NameValidationError::Empty)
        );
        assert_eq!(
            validate_dialog_entry_name("   \t "),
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
            validate_dialog_entry_name("a/b.txt"),
            Err(NameValidationError::PathSeparator)
        );
        assert_eq!(
            validate_dialog_entry_name("a\\b.txt"),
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
            validate_dialog_entry_name("file. "),
            Err(NameValidationError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_dialog_entry_name("file."),
            Err(NameValidationError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_dialog_entry_name("CON"),
            Err(NameValidationError::WindowsReserved)
        );
        assert_eq!(
            validate_dialog_entry_name("CON .txt"),
            Err(NameValidationError::WindowsReserved)
        );
        assert_eq!(
            validate_dialog_entry_name("nul.txt"),
            Err(NameValidationError::WindowsReserved)
        );
        assert_eq!(
            validate_dialog_entry_name("nul  .md"),
            Err(NameValidationError::WindowsReserved)
        );
        assert_eq!(
            validate_dialog_entry_name("lpt9.log"),
            Err(NameValidationError::WindowsReserved)
        );
    }

    #[test]
    fn rename_stem_selection_selects_stem_for_files_and_full_name_for_folders_and_dotfiles() {
        assert_eq!(
            rename_stem_selection_range("main.rs", FsEntryKind::File),
            0..4
        );
        assert_eq!(
            rename_stem_selection_range("archive.tar.gz", FsEntryKind::File),
            0..11
        );
        assert_eq!(
            rename_stem_selection_range("README", FsEntryKind::File),
            0..6
        );
        assert_eq!(
            rename_stem_selection_range(".gitignore", FsEntryKind::File),
            0..10
        );
        assert_eq!(
            rename_stem_selection_range(".env.local", FsEntryKind::File),
            0..4
        );
        assert_eq!(
            rename_stem_selection_range("中文文件.md", FsEntryKind::File),
            0.."中文文件".len()
        );
        assert_eq!(
            rename_stem_selection_range("release-v1.2", FsEntryKind::Folder),
            0.."release-v1.2".len()
        );
    }

    #[test]
    fn create_and_rename_state_machines_enforce_validation_and_submission() {
        let mut create = FsDialogState::new_file(PathBuf::from("/ws/src"), "src");
        assert!(!create.can_confirm());
        assert!(create.visible_validation_error().is_none());

        create.set_input_value(".git".into());
        assert!(!create.can_confirm());
        assert_eq!(
            create.visible_validation_error(),
            Some(NameValidationError::ProtectedGit)
        );
        assert!(create.try_confirm().is_none());

        create.set_input_value("mod.rs".into());
        assert!(create.can_confirm());
        assert_eq!(
            create.try_confirm(),
            Some(FsDialogEvent::ConfirmCreateFile {
                parent_dir: PathBuf::from("/ws/src"),
                name: "mod.rs".into(),
            })
        );
        assert!(create.submitting);
        assert!(!create.can_confirm());

        let mut rename = FsDialogState::rename(
            PathBuf::from("/ws/src/old.rs"),
            "old.rs",
            FsEntryKind::File,
            "src/old.rs",
        );
        assert_eq!(rename.input_value, "old.rs");
        assert!(!rename.can_confirm());
        assert!(rename.try_confirm().is_none());
        assert_eq!(
            rename.visible_validation_error(),
            Some(NameValidationError::Unchanged)
        );

        rename.set_input_value("OLD.rs".into());
        assert!(rename.can_confirm(), "case-only rename should be allowed");

        rename.set_input_value("new.rs".into());
        assert!(rename.can_confirm());
        assert_eq!(
            rename.try_confirm(),
            Some(FsDialogEvent::ConfirmRename {
                target: PathBuf::from("/ws/src/old.rs"),
                new_name: "new.rs".into(),
            })
        );
    }

    #[test]
    fn delete_state_machine_supports_trash_and_permanent_fallback_toggle() {
        let mut del = FsDialogState::delete(
            PathBuf::from("/ws/docs"),
            FsEntryKind::Folder,
            "docs",
            vec![FsDirtyDocNotice {
                path: PathBuf::from("/ws/docs/notes.md"),
                title: "notes.md".into(),
            }],
        );
        assert!(del.can_confirm());
        assert_eq!(
            del.try_confirm(),
            Some(FsDialogEvent::ConfirmDelete {
                target: PathBuf::from("/ws/docs"),
                mode: FsDeleteMode::Trash,
            })
        );

        // Backend reports Trash unavailable -> switches to fallback mode requiring explicit toggle
        del.mark_trash_unavailable(Some("cross-device mount".into()));
        assert!(!del.submitting);
        assert!(!del.can_confirm());
        assert!(del.try_confirm().is_none());

        del.toggle_confirm_permanent();
        assert!(del.can_confirm());
        assert_eq!(
            del.try_confirm(),
            Some(FsDialogEvent::ConfirmDelete {
                target: PathBuf::from("/ws/docs"),
                mode: FsDeleteMode::Permanent,
            })
        );
    }
}
