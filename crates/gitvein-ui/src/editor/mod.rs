//! Minimal document viewer & code editor (`gpui-component` `Editor` + `syntect`),
//! read-only image preview, read-only historical revision snapshots, and basic
//! read-only Markdown preview (`TextView::markdown`).

mod context_menus;
mod preview;

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gitvein_config::write_file_atomic_preserving_symlink;
use gitvein_git::{
    decode_text_bytes, DiscoveredRepo, GitService, RevisionFileContent, INDEX_REVISION,
    WORKING_TREE_REVISION,
};
use gitvein_workspace::RepoId;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, App, AppContext as _, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Image, ImageFormat, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window,
};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position,
};
use gpui_component::menu::PopupMenu;
use gpui_component::native_menu::NativeMenu;

use crate::context_menu::ContextTarget;
use crate::i18n::{fmt_shortcut, strings, UiLocale};
use crate::theme::{AppearanceSettings, GitVeinColors};

struct HighlightLineProvider {
    row_zero_based: usize,
    primary_hex: u32,
}

impl LineDecorationProvider for HighlightLineProvider {
    fn line_decorations(&self, rows: Range<usize>, _cx: &App) -> Vec<LineDecoration> {
        if rows.contains(&self.row_zero_based) {
            vec![LineDecoration::new(self.row_zero_based)
                .with_background(GitVeinColors::with_alpha(self.primary_hex, 0.22))]
        } else {
            Vec::new()
        }
    }
}

pub const MAX_EDITABLE_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_IMAGE_FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const TRUNCATED_PREVIEW_BYTES: usize = 64 * 1024;
pub const MIN_IMAGE_ZOOM_PCT: u16 = 25;
pub const MAX_IMAGE_ZOOM_PCT: u16 = 400;
pub const IMAGE_ZOOM_STEP_PCT: u16 = 25;
pub const DEFAULT_IMAGE_ZOOM_PCT: u16 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentSource {
    WorkspaceFile(PathBuf),
    RevisionSnapshot {
        repo: DiscoveredRepo,
        revision: String,
        rel_path: String,
        short_hash: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocViewMode {
    Preview,
    Edit,
}

#[derive(Debug, Clone)]
pub enum DocLoadState {
    Loading,
    Loaded,
    Image {
        size_bytes: u64,
        format: ImageFormat,
        format_label: String,
        zoom_pct: u16,
        fit_mode: bool,
        image: Arc<Image>,
    },
    Binary {
        size_bytes: u64,
    },
    TooLarge {
        size_bytes: u64,
        truncated_preview: Option<String>,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum DocumentEvent {
    Saved { path: PathBuf },
    OpenRepoGraph(RepoId),
    Toast(String),
}

/// Separate typed request emitted by a read-only revision snapshot's toolbar
/// ("Open Live File") so the workbench can jump straight to the workspace file.
#[derive(Debug, Clone)]
pub struct DocumentOpenWorkspaceFileRequest(pub PathBuf);

/// Separate typed close request emitted by the dock panel tab `×` button so
/// close handling can intercept dirty documents without modifying `DocumentEvent`.
#[derive(Debug, Clone)]
pub struct DocumentCloseRequest(pub PathBuf);

/// Separate typed save-completion event emitted after an asynchronous save finishes,
/// allowing dirty-save confirmation dialogs to resume workspace switches or tab closes.
#[derive(Debug, Clone)]
pub struct DocumentSaveResult {
    pub path: PathBuf,
    pub ok: bool,
}

/// Menu builder closure type used by [`DocumentContextMenuRequest`].
pub type DocumentContextMenuBuilder =
    Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>;

/// Request to open the window-level single-instance themed `PopupMenu` for the Code Editor
/// or Markdown Preview surface (SDD-08 §2.3 & §3.4).
pub struct DocumentContextMenuRequest {
    pub position: Point<Pixels>,
    pub target: ContextTarget,
    pub builder: DocumentContextMenuBuilder,
}

/// Request to open the window-level themed `PopupMenu` for this Document Dock tab (SDD-08 §3.3).
#[derive(Debug, Clone)]
pub struct DocumentTabContextMenuRequest {
    pub path: PathBuf,
    pub position: Point<Pixels>,
}

/// Request to open Git File History for this document inside its owning repository.
#[derive(Debug, Clone)]
pub struct DocumentOpenFileHistoryRequest {
    pub repo_id: RepoId,
    pub rel_path: String,
}

/// Localized toast notification request emitted by editor/preview context menu actions.
#[derive(Debug, Clone)]
pub struct DocumentToastRequest(pub String);

pub struct DocumentView {
    source: DocumentSource,
    path: PathBuf,
    rel_path: String,
    title: String,
    repo_id: Option<RepoId>,
    repo_name: Option<String>,
    language: String,
    is_markdown: bool,
    view_mode: DocViewMode,
    load_state: DocLoadState,

    editor_state: Entity<EditorState>,
    highlight_decorations: Option<LineDecorationCollection>,

    saved_content: String,
    last_disk_hash: u64,
    is_dirty: bool,
    saving: bool,
    loading_preview: bool,
    load_generation: u64,
    soft_wrap: bool,
    external_conflict: bool,
    highlight_line: Option<usize>,

    appearance: AppearanceSettings,
    colors: GitVeinColors,
    preview_scroll: ScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocumentEvent> for DocumentView {}
impl EventEmitter<DocumentOpenWorkspaceFileRequest> for DocumentView {}
impl EventEmitter<DocumentCloseRequest> for DocumentView {}
impl EventEmitter<DocumentSaveResult> for DocumentView {}
impl EventEmitter<DocumentContextMenuRequest> for DocumentView {}
impl EventEmitter<DocumentTabContextMenuRequest> for DocumentView {}
impl EventEmitter<DocumentOpenFileHistoryRequest> for DocumentView {}
impl EventEmitter<DocumentToastRequest> for DocumentView {}
impl EventEmitter<PanelEvent> for DocumentView {}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for DocumentView {
    fn panel_name(&self) -> &'static str {
        "DocumentView"
    }

    fn closable(&self, _cx: &App) -> bool {
        // Prevent DockArea / DockSkin from bypassing dirty-save prompts.
        false
    }

    fn zoomable(&self, _cx: &App) -> bool {
        true
    }

    fn dump(&self, _cx: &App) -> PanelState {
        dump_panel_state_for_source(&self.source)
    }
}

impl Panel for DocumentView {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn title_bar(&self, _cx: &App) -> bool {
        true
    }

    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let is_snapshot = self.is_revision_snapshot();
        let is_img = self.is_image() || detect_image_format(&self.path).is_some();
        let icon = if is_img {
            "▣"
        } else if self.is_markdown {
            "◈"
        } else {
            "◇"
        };
        let close_id = SharedString::from(format!("doc-tab-close-{}", self.tab_element_key()));
        let close_path = self.path.clone();
        let tab_path = self.path.clone();
        let ro_badge = strings(self.appearance.locale).editor.readonly_badge;
        let show_dirty = self.is_dirty();

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(DocumentTabContextMenuRequest {
                        path: tab_path.clone(),
                        position: ev.position,
                    });
                }),
            )
            .child(div().text_color(rgb(c.muted_foreground)).child(icon))
            .child(
                div()
                    .text_color(rgb(c.foreground))
                    .child(self.title.clone()),
            )
            .when(is_snapshot, |this| {
                this.child(
                    div()
                        .px_1()
                        .rounded(px(3.0))
                        .bg(GitVeinColors::with_alpha(c.foreground, 0.08))
                        .text_color(rgb(c.muted_foreground))
                        .text_size(px(10.0))
                        .child(ro_badge),
                )
            })
            .when(show_dirty, |this| {
                this.child(div().text_color(rgb(c.warning)).child("●"))
            })
            .child(
                div()
                    .id(close_id)
                    .px_1()
                    .rounded(px(3.0))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |s| {
                        s.bg(GitVeinColors::with_alpha(c.foreground, 0.12))
                            .text_color(rgb(c.foreground))
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DocumentCloseRequest(close_path.clone()));
                    }))
                    .child("×"),
            )
    }
}

impl DocumentView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: PathBuf,
        rel_path: String,
        repo_id: Option<RepoId>,
        repo_name: Option<String>,
        appearance: AppearanceSettings,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let language = detect_language(&path);
        let is_markdown = language == "markdown";
        let view_mode = if is_markdown && !force_edit && jump_line.is_none() {
            DocViewMode::Preview
        } else {
            DocViewMode::Edit
        };

        let lang_clone = language.clone();
        let editor_state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang_clone)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
        });

        let sub = cx.subscribe_in(&editor_state, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change)
                && !this.is_read_only()
                && matches!(this.load_state, DocLoadState::Loaded)
            {
                let current = state.read(cx).value();
                let dirty = current.as_ref() != this.saved_content.as_str();
                if this.is_dirty != dirty {
                    this.is_dirty = dirty;
                    cx.notify();
                }
            }
        });

        let source = DocumentSource::WorkspaceFile(path.clone());
        let load_generation = 1u64;
        let load_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&load_path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != load_generation {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                    if let Some(ln) = doc.highlight_line {
                        doc.apply_highlight_line_decoration(ln, cx);
                        let pos = Position::new(ln.saturating_sub(1) as u32, 0);
                        doc.editor_state.update(cx, |state, cx| {
                            state.set_cursor_position(pos, window, cx);
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();

        Self {
            source,
            path,
            rel_path,
            title,
            repo_id,
            repo_name,
            language,
            is_markdown,
            view_mode,
            load_state: DocLoadState::Loading,
            editor_state,
            highlight_decorations: None,
            saved_content: String::new(),
            last_disk_hash: 0,
            is_dirty: false,
            saving: false,
            loading_preview: false,
            load_generation,
            soft_wrap: false,
            external_conflict: false,
            highlight_line: jump_line,
            appearance,
            colors,
            preview_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![sub],
        }
    }

    /// Creates a read-only document tab displaying a file's contents at a specific Git revision.
    #[allow(clippy::too_many_arguments)]
    pub fn new_revision_snapshot(
        repo: DiscoveredRepo,
        git_service: Arc<GitService>,
        revision: String,
        rel_path: String,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let path = repo.root_path.join(&rel_path);
        let file_name = Path::new(&rel_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let short_hash = short_revision_hash(&revision);
        let title = format_revision_tab_title(&file_name, &short_hash);
        let language = detect_language(Path::new(&rel_path));
        let is_markdown = language == "markdown";
        let view_mode = if is_markdown {
            DocViewMode::Preview
        } else {
            DocViewMode::Edit
        };
        let repo_id = Some(repo.id.clone());
        let repo_name = Some(repo.name.clone());

        let lang_clone = language.clone();
        let editor_state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang_clone)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
        });

        let source = DocumentSource::RevisionSnapshot {
            repo: repo.clone(),
            revision: revision.clone(),
            rel_path: rel_path.clone(),
            short_hash,
        };

        let load_generation = 1u64;
        let load_rel_path = rel_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (text, load_state) = cx
                .background_executor()
                .spawn(async move {
                    load_revision_snapshot_safely(&git_service, &repo, &revision, &load_rel_path)
                })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != load_generation {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = text.clone();
                doc.last_disk_hash = 0;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(text, window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();

        Self {
            source,
            path,
            rel_path,
            title,
            repo_id,
            repo_name,
            language,
            is_markdown,
            view_mode,
            load_state: DocLoadState::Loading,
            editor_state,
            highlight_decorations: None,
            saved_content: String::new(),
            last_disk_hash: 0,
            is_dirty: false,
            saving: false,
            loading_preview: false,
            load_generation,
            soft_wrap: false,
            external_conflict: false,
            highlight_line: None,
            appearance,
            colors,
            preview_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: Vec::new(),
        }
    }

    pub fn source(&self) -> &DocumentSource {
        &self.source
    }

    pub fn is_revision_snapshot(&self) -> bool {
        matches!(self.source, DocumentSource::RevisionSnapshot { .. })
    }

    pub fn revision_key(&self) -> Option<(RepoId, &str, &str)> {
        match &self.source {
            DocumentSource::WorkspaceFile(_) => None,
            DocumentSource::RevisionSnapshot {
                repo,
                revision,
                rel_path,
                ..
            } => Some((repo.id.clone(), revision.as_str(), rel_path.as_str())),
        }
    }

    pub fn is_image(&self) -> bool {
        matches!(self.load_state, DocLoadState::Image { .. })
    }

    pub fn is_read_only(&self) -> bool {
        is_readonly_document(&self.source, &self.load_state)
    }

    pub(super) fn tab_element_key(&self) -> String {
        match &self.source {
            DocumentSource::WorkspaceFile(p) => p.display().to_string(),
            DocumentSource::RevisionSnapshot {
                repo,
                revision,
                rel_path,
                ..
            } => format!("rev:{}:{revision}:{rel_path}", repo.id.0),
        }
    }

    pub fn image_zoom_in(&mut self, cx: &mut Context<Self>) {
        if let DocLoadState::Image {
            zoom_pct, fit_mode, ..
        } = &mut self.load_state
        {
            *fit_mode = false;
            *zoom_pct = step_image_zoom_in(*zoom_pct);
            cx.notify();
        }
    }

    pub fn image_zoom_out(&mut self, cx: &mut Context<Self>) {
        if let DocLoadState::Image {
            zoom_pct, fit_mode, ..
        } = &mut self.load_state
        {
            *fit_mode = false;
            *zoom_pct = step_image_zoom_out(*zoom_pct);
            cx.notify();
        }
    }

    pub fn image_zoom_actual(&mut self, cx: &mut Context<Self>) {
        if let DocLoadState::Image {
            zoom_pct, fit_mode, ..
        } = &mut self.load_state
        {
            *fit_mode = false;
            *zoom_pct = DEFAULT_IMAGE_ZOOM_PCT;
            cx.notify();
        }
    }

    pub fn image_zoom_fit(&mut self, cx: &mut Context<Self>) {
        if let DocLoadState::Image { fit_mode, .. } = &mut self.load_state {
            *fit_mode = true;
            cx.notify();
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn rel_path(&self) -> &str {
        &self.rel_path
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn repo_id(&self) -> Option<&RepoId> {
        self.repo_id.as_ref()
    }

    pub fn is_dirty(&self) -> bool {
        effective_is_dirty(&self.source, &self.load_state, self.is_dirty)
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn is_markdown(&self) -> bool {
        self.is_markdown
    }

    pub fn view_mode(&self) -> DocViewMode {
        self.view_mode
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self.load_state, DocLoadState::Loaded)
    }

    /// Migrates this open document to a new path after a File Tree rename while preserving
    /// its in-memory text buffer, dirty flag, cursor/selection, and Undo history.
    pub fn relocate_path(
        &mut self,
        new_path: PathBuf,
        new_rel_path: String,
        new_repo_id: Option<RepoId>,
        new_repo_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.is_revision_snapshot() {
            return;
        }
        let new_title = new_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| new_rel_path.clone());
        let new_language = detect_language(&new_path);
        let new_is_markdown = new_language == "markdown";

        self.source = DocumentSource::WorkspaceFile(new_path.clone());
        self.path = new_path;
        self.rel_path = new_rel_path;
        self.title = new_title;
        self.repo_id = new_repo_id;
        self.repo_name = new_repo_name;

        if self.language != new_language {
            self.language = new_language.clone();
            self.editor_state.update(cx, |state, cx| {
                state.set_highlighter(new_language, cx);
            });
        }

        self.is_markdown = new_is_markdown;
        if !self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.view_mode = DocViewMode::Edit;
        }
        cx.notify();
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        if matches!(self.load_state, DocLoadState::Loaded) {
            if let Some(ln) = self.highlight_line {
                self.apply_highlight_line_decoration(ln, cx);
            }
        }
        cx.notify();
    }

    pub fn toggle_markdown_mode(&mut self, cx: &mut Context<Self>) {
        if !self.is_markdown {
            return;
        }
        self.view_mode = match self.view_mode {
            DocViewMode::Preview => DocViewMode::Edit,
            DocViewMode::Edit => DocViewMode::Preview,
        };
        cx.notify();
    }

    /// Opens `gpui-component`'s native built-in Find / Replace overlay inside `Editor`
    /// (with live match highlighting, Next/Prev navigation, case/word toggles, and Replace).
    /// In read-only revision snapshot mode, Replace is disabled and only Find is opened.
    pub fn open_find_bar(
        &mut self,
        replace_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }
        let effective_replace = replace_mode && !self.is_read_only();
        if self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.view_mode = DocViewMode::Edit;
        }
        self.editor_state.update(cx, |st, cx| {
            st.focus(window, cx);
            st.open_search(effective_replace, cx);
        });
        cx.notify();
    }

    pub fn close_find_bar(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.editor_state.read(cx).search_session().open;
        if was_open {
            self.editor_state.update(cx, |st, cx| st.close_search(cx));
            cx.notify();
            return true;
        }
        false
    }

    fn apply_highlight_line_decoration(&mut self, line_no: usize, cx: &mut Context<Self>) {
        let provider: Rc<dyn LineDecorationProvider> = Rc::new(HighlightLineProvider {
            row_zero_based: line_no.saturating_sub(1),
            primary_hex: self.colors.primary,
        });
        if let Some(coll) = &self.highlight_decorations {
            coll.set_provider(provider, cx);
        } else {
            let coll = self.editor_state.update(cx, |st, cx| {
                st.create_line_decorations_collection(provider, cx)
            });
            self.highlight_decorations = Some(coll);
        }
    }

    pub fn jump_to_line(
        &mut self,
        line_no: usize,
        force_edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if force_edit || self.is_markdown {
            self.view_mode = DocViewMode::Edit;
        }
        self.highlight_line = Some(line_no);
        if matches!(self.load_state, DocLoadState::Loaded) {
            self.apply_highlight_line_decoration(line_no, cx);
            let pos = Position::new(line_no.saturating_sub(1) as u32, 0);
            self.editor_state.update(cx, |state, cx| {
                state.set_cursor_position(pos, window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// Applies an in-memory regex replacement (used by workspace Replace All on open dirty buffers).
    pub fn apply_in_memory_replace(
        &mut self,
        re: &regex::Regex,
        replacement: &str,
        use_regex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.is_read_only() || !matches!(self.load_state, DocLoadState::Loaded) {
            return 0;
        }
        let current = self.editor_state.read(cx).value().to_string();
        let count = re.find_iter(&current).count();
        if count == 0 {
            return 0;
        }
        let next = if use_regex {
            re.replace_all(&current, replacement).into_owned()
        } else {
            re.replace_all(&current, regex::NoExpand(replacement))
                .into_owned()
        };
        self.editor_state.update(cx, |state, cx| {
            state.set_value(next, window, cx);
        });
        self.is_dirty = true;
        cx.notify();
        count
    }

    /// Saves the document asynchronously on a background thread and emits both
    /// `DocumentEvent::Saved` (on success) and `DocumentSaveResult`.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !can_save_document(&self.source, &self.load_state, self.saving) {
            if !self.saving {
                cx.emit(DocumentSaveResult {
                    path: self.path.clone(),
                    ok: false,
                });
            }
            return;
        }
        let content = self.editor_state.read(cx).value().to_string();
        let new_hash = hash_str(&content);
        let path = self.path.clone();
        let bytes = content.as_bytes().to_vec();
        self.saving = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let write_res = cx
                .background_executor()
                .spawn(async move { write_file_atomic_preserving_symlink(&path, &bytes) })
                .await;

            let _ = this.update(cx, |doc, cx| {
                doc.saving = false;
                let locale = doc.appearance.locale;
                match write_res {
                    Ok(()) => {
                        let current_now = doc.editor_state.read(cx).value();
                        doc.saved_content = content;
                        doc.last_disk_hash = new_hash;
                        doc.is_dirty = current_now.as_ref() != doc.saved_content.as_str();
                        doc.external_conflict = false;
                        cx.emit(DocumentEvent::Saved {
                            path: doc.path.clone(),
                        });
                        cx.emit(DocumentSaveResult {
                            path: doc.path.clone(),
                            ok: true,
                        });
                        let toast = match locale {
                            UiLocale::ZhCn => format!("已保存 {}", doc.title),
                            UiLocale::EnUs => format!("Saved {}", doc.title),
                        };
                        cx.emit(DocumentEvent::Toast(toast));
                    }
                    Err(err) => {
                        cx.emit(DocumentSaveResult {
                            path: doc.path.clone(),
                            ok: false,
                        });
                        let toast = match locale {
                            UiLocale::ZhCn => format!("保存失败: {err}"),
                            UiLocale::EnUs => format!("Save failed: {err}"),
                        };
                        cx.emit(DocumentEvent::Toast(toast));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Convenience alias for `save` accepting `&mut Window` for callers holding a window reference.
    pub fn save_with_result(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
    }

    /// Handles `WatchSignal::OpenFileModified` for this document on a background thread.
    pub fn handle_external_disk_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.is_revision_snapshot() {
            return;
        }
        let path = self.path.clone();
        let gen = self.load_generation;
        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.saving || doc.is_revision_snapshot() {
                    return;
                }
                let unchanged_text = disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(load_state, DocLoadState::Loaded);
                let unchanged_image = disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Image { .. })
                    && matches!(load_state, DocLoadState::Image { .. });
                if unchanged_text || unchanged_image {
                    return;
                }
                if !doc.is_dirty() {
                    let prev_image_view = match &doc.load_state {
                        DocLoadState::Image {
                            zoom_pct, fit_mode, ..
                        } => Some((*zoom_pct, *fit_mode)),
                        _ => None,
                    };
                    let mut next_state = load_state;
                    if let (
                        Some((prev_zoom, prev_fit)),
                        DocLoadState::Image {
                            zoom_pct, fit_mode, ..
                        },
                    ) = (prev_image_view, &mut next_state)
                    {
                        *zoom_pct = prev_zoom;
                        *fit_mode = prev_fit;
                    }
                    doc.load_state = next_state;
                    doc.saved_content = disk_text.clone();
                    doc.last_disk_hash = disk_hash;
                    doc.external_conflict = false;
                    if matches!(doc.load_state, DocLoadState::Loaded) {
                        doc.editor_state.update(cx, |state, cx| {
                            state.set_value(disk_text, window, cx);
                        });
                    }
                    cx.notify();
                } else {
                    doc.external_conflict = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reloads the file asynchronously from disk when the buffer is clean (used by workspace
    /// Replace All to refresh open clean editors immediately even in `GitOnlyFallback` mode).
    pub fn reload_if_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty() || self.saving || self.is_revision_snapshot() {
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        let path = self.path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen
                    || doc.is_dirty()
                    || doc.saving
                    || doc.is_revision_snapshot()
                {
                    return;
                }
                let unchanged_text = disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(load_state, DocLoadState::Loaded);
                let unchanged_image = disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Image { .. })
                    && matches!(load_state, DocLoadState::Image { .. });
                if unchanged_text || unchanged_image {
                    return;
                }
                let prev_image_view = match &doc.load_state {
                    DocLoadState::Image {
                        zoom_pct, fit_mode, ..
                    } => Some((*zoom_pct, *fit_mode)),
                    _ => None,
                };
                let mut next_state = load_state;
                if let (
                    Some((prev_zoom, prev_fit)),
                    DocLoadState::Image {
                        zoom_pct, fit_mode, ..
                    },
                ) = (prev_image_view, &mut next_state)
                {
                    *zoom_pct = prev_zoom;
                    *fit_mode = prev_fit;
                }
                doc.load_state = next_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_revision_snapshot() {
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        let path = self.path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.is_revision_snapshot() {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                }
                let toast = match doc.appearance.locale {
                    UiLocale::ZhCn => format!("已重新加载 {}", doc.title),
                    UiLocale::EnUs => format!("Reloaded {}", doc.title),
                };
                cx.emit(DocumentEvent::Toast(toast));
                cx.notify();
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let is_snapshot = self.is_revision_snapshot();
        let is_dirty = self.is_dirty();
        let is_saving = self.saving;
        let is_edit = self.view_mode == DocViewMode::Edit;
        let repo_badge = self.repo_id.clone().zip(self.repo_name.clone());
        let save_shortcut = fmt_shortcut("S");
        let snapshot_short_hash = match &self.source {
            DocumentSource::RevisionSnapshot { short_hash, .. } => Some(short_hash.clone()),
            DocumentSource::WorkspaceFile(_) => None,
        };
        let image_controls = match &self.load_state {
            DocLoadState::Image {
                format_label,
                zoom_pct,
                fit_mode,
                ..
            } => Some((format_label.clone(), *zoom_pct, *fit_mode)),
            _ => None,
        };

        let type_badge_label = image_controls
            .as_ref()
            .map(|(fmt, _, _)| fmt.clone())
            .unwrap_or_else(|| self.language.clone());

        let status_label = if matches!(self.load_state, DocLoadState::Loading) {
            match locale {
                UiLocale::ZhCn => "加载中...".to_string(),
                UiLocale::EnUs => "Loading...".to_string(),
            }
        } else if is_snapshot {
            s.editor.readonly_badge.to_string()
        } else if image_controls.is_some() {
            s.editor.image_preview_badge.to_string()
        } else if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else if is_dirty {
            format!("● {}", s.editor.unsaved_indicator)
        } else {
            match locale {
                UiLocale::ZhCn => "已保存".to_string(),
                UiLocale::EnUs => "Saved".to_string(),
            }
        };

        let save_btn_label = if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else {
            format!("{} {save_shortcut}", s.editor.save)
        };
        let live_path = self.path.clone();

        div()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.card))
            .border_b_1()
            .border_color(rgb(c.border))
            .px_2p5()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(c.muted_foreground))
                            .child(self.rel_path.clone()),
                    )
                    .when_some(snapshot_short_hash, |this, sh| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.primary, 0.4))
                                .text_color(rgb(c.foreground))
                                .flex_shrink_0()
                                .child(format!("@{sh}")),
                        )
                    })
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .flex_shrink_0()
                            .child(type_badge_label),
                    )
                    .when_some(repo_badge, |this, (rid, rname)| {
                        this.child(
                            div()
                                .id("doc-open-repo-graph")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.muted_foreground))
                                .hover(move |st| {
                                    st.border_color(rgb(c.primary))
                                        .text_color(rgb(c.foreground))
                                })
                                .flex_shrink_0()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DocumentEvent::OpenRepoGraph(rid.clone()));
                                }))
                                .child(format!("⎇ {rname}")),
                        )
                    })
                    .when_some(self.highlight_line, |this, ln| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .text_color(rgb(c.foreground))
                                .flex_shrink_0()
                                .child(format!("Ln {ln}")),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(if is_dirty {
                                rgb(c.warning)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when(is_snapshot, |this| {
                        let open_path = live_path.clone();
                        this.child(
                            div()
                                .id("doc-open-live-file")
                                .h(px(self.appearance.scale(24.0)))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .hover(move |st| st.border_color(rgb(c.primary)))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DocumentOpenWorkspaceFileRequest(open_path.clone()));
                                }))
                                .child(s.editor.open_live_file),
                        )
                    })
                    .when_some(image_controls, |this, (_fmt, zoom_pct, fit_mode)| {
                        let is_actual = !fit_mode && zoom_pct == DEFAULT_IMAGE_ZOOM_PCT;
                        let zoom_readout = if fit_mode {
                            s.editor.image_fit.to_string()
                        } else {
                            format!("{zoom_pct}%")
                        };
                        let can_zoom_out = fit_mode || zoom_pct > MIN_IMAGE_ZOOM_PCT;
                        let can_zoom_in = fit_mode || zoom_pct < MAX_IMAGE_ZOOM_PCT;
                        let btn_h = px(self.appearance.scale(24.0));
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .id("doc-img-fit")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if fit_mode {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if fit_mode {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if fit_mode {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_fit(cx);
                                        }))
                                        .child(s.editor.image_fit),
                                )
                                .child(
                                    div()
                                        .id("doc-img-actual")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_actual {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if is_actual {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if is_actual {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_actual(cx);
                                        }))
                                        .child(s.editor.image_actual_size),
                                )
                                .child(
                                    div()
                                        .id("doc-img-zoom-out")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(if can_zoom_out {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_out(cx);
                                        }))
                                        .child(format!("− {}", s.editor.image_zoom_out)),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .text_color(rgb(c.muted_foreground))
                                        .child(zoom_readout),
                                )
                                .child(
                                    div()
                                        .id("doc-img-zoom-in")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(if can_zoom_in {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_in(cx);
                                        }))
                                        .child(format!("+ {}", s.editor.image_zoom_in)),
                                ),
                        )
                    })
                    .when(
                        self.is_markdown && matches!(self.load_state, DocLoadState::Loaded),
                        |this| {
                            let is_prev = self.view_mode == DocViewMode::Preview;
                            this.child(
                                div()
                                    .flex()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id("doc-mode-preview")
                                            .px_2()
                                            .py_0p5()
                                            .bg(if is_prev {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.background)
                                            })
                                            .text_color(if is_prev {
                                                rgb(c.primary_foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.view_mode = DocViewMode::Preview;
                                                cx.notify();
                                            }))
                                            .child(s.editor.basic_preview),
                                    )
                                    .child(
                                        div()
                                            .id("doc-mode-edit")
                                            .px_2()
                                            .py_0p5()
                                            .bg(if !is_prev {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.background)
                                            })
                                            .text_color(if !is_prev {
                                                rgb(c.primary_foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.view_mode = DocViewMode::Edit;
                                                cx.notify();
                                            }))
                                            .child(s.editor.source_edit),
                                    ),
                            )
                        },
                    )
                    .when(
                        is_edit && matches!(self.load_state, DocLoadState::Loaded),
                        |this| {
                            let wrap = self.soft_wrap;
                            this.child(
                                div()
                                    .id("doc-toggle-wrap")
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(if wrap {
                                        GitVeinColors::with_alpha(c.primary, 0.16)
                                    } else {
                                        rgb(c.background).into()
                                    })
                                    .border_1()
                                    .border_color(if wrap { rgb(c.primary) } else { rgb(c.border) })
                                    .text_color(if wrap {
                                        rgb(c.foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.soft_wrap = !this.soft_wrap;
                                        let wrap = this.soft_wrap;
                                        this.editor_state.update(cx, |st, cx| {
                                            st.set_soft_wrap(wrap, window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(s.editor.word_wrap),
                            )
                            .child({
                                let search_open = self.editor_state.read(cx).search_session().open;
                                let find_label = if is_snapshot {
                                    s.editor.find_only
                                } else {
                                    s.editor.find_replace
                                };
                                div()
                                    .id("doc-toggle-find")
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if search_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.border_color(rgb(c.primary))
                                            .text_color(rgb(c.foreground))
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.editor_state.read(cx).search_session().open {
                                            this.close_find_bar(cx);
                                        } else {
                                            this.open_find_bar(!is_snapshot, window, cx);
                                        }
                                    }))
                                    .child(find_label)
                            })
                            .when(!is_snapshot, |d| {
                                d.child(
                                    div()
                                        .id("doc-save-btn")
                                        .h(px(self.appearance.scale(24.0)))
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_dirty {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if is_dirty {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if is_dirty {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                                        .child(save_btn_label),
                                )
                            })
                        },
                    ),
            )
    }

    fn render_conflict_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
        div()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_1p5()
            .bg(GitVeinColors::with_alpha(c.warning, 0.16))
            .border_b_1()
            .border_color(GitVeinColors::with_alpha(c.warning, 0.55))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .text_color(rgb(c.foreground))
                    .child(s.editor.external_conflict_banner),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("doc-conflict-reload")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.warning))
                            .text_color(rgb(c.primary_foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_from_disk(window, cx);
                            }))
                            .child(s.editor.reload_discard_local),
                    )
                    .child(
                        div()
                            .id("doc-conflict-keep")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.external_conflict = false;
                                cx.notify();
                            }))
                            .child(s.editor.ignore_keep_local),
                    ),
            )
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let current_text = self.editor_state.read(cx).value();
        let is_readonly = self.is_read_only();
        let show_conflict = self.external_conflict && !self.is_revision_snapshot();

        div()
            .id("document-view-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_toolbar(cx))
            .when(show_conflict, |this| {
                this.child(self.render_conflict_banner(cx))
            })
            .child(match &self.load_state {
                DocLoadState::Loading => self.render_loading_state(),
                DocLoadState::Image {
                    size_bytes,
                    format_label,
                    zoom_pct,
                    fit_mode,
                    image,
                    ..
                } => self.render_image_preview(
                    preview::ImagePreviewView {
                        size_bytes: *size_bytes,
                        format_label,
                        zoom_pct: *zoom_pct,
                        fit_mode: *fit_mode,
                        image,
                    },
                    window,
                    cx,
                ),
                DocLoadState::Binary { size_bytes } => self.render_binary_state(*size_bytes),
                DocLoadState::TooLarge {
                    size_bytes,
                    truncated_preview,
                } => self.render_too_large_preview(*size_bytes, truncated_preview, cx),
                DocLoadState::Error(msg) => self.render_error_state(msg),
                DocLoadState::Loaded => {
                    if self.is_markdown && self.view_mode == DocViewMode::Preview {
                        self.render_markdown_preview(current_text, cx)
                    } else {
                        div()
                            .id("code-editor-container")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_editor_context_menu(ev.position, cx);
                                }),
                            )
                            .child(
                                Editor::new(&self.editor_state)
                                    .h(gpui::relative(1.0))
                                    .bordered(false)
                                    .readonly(is_readonly)
                                    .context_menu(|_, _, _| NativeMenu::new()),
                            )
                            .into_any_element()
                    }
                }
            })
    }
}

pub fn detect_image_format(path: &Path) -> Option<(ImageFormat, &'static str)> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some((ImageFormat::Png, "PNG")),
        Some("jpg" | "jpeg") => Some((ImageFormat::Jpeg, "JPEG")),
        Some("webp") => Some((ImageFormat::Webp, "WEBP")),
        Some("gif") => Some((ImageFormat::Gif, "GIF")),
        Some("bmp") => Some((ImageFormat::Bmp, "BMP")),
        Some("svg") => Some((ImageFormat::Svg, "SVG")),
        _ => None,
    }
}

pub fn is_supported_image_path(path: &Path) -> bool {
    detect_image_format(path).is_some()
}

pub fn clamp_image_zoom(zoom_pct: u16) -> u16 {
    zoom_pct.clamp(MIN_IMAGE_ZOOM_PCT, MAX_IMAGE_ZOOM_PCT)
}

pub fn step_image_zoom_in(zoom_pct: u16) -> u16 {
    clamp_image_zoom(zoom_pct.saturating_add(IMAGE_ZOOM_STEP_PCT))
}

pub fn step_image_zoom_out(zoom_pct: u16) -> u16 {
    clamp_image_zoom(zoom_pct.saturating_sub(IMAGE_ZOOM_STEP_PCT))
}

pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn short_revision_hash(revision: &str) -> String {
    let trimmed = revision.trim();
    if trimmed == WORKING_TREE_REVISION {
        return "WORK".to_string();
    }
    if trimmed == INDEX_REVISION {
        return "INDEX".to_string();
    }
    if trimmed.len() > 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        trimmed[..7].to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn format_revision_tab_title(file_name: &str, short_hash: &str) -> String {
    let sh = short_hash.trim().trim_start_matches('@');
    if sh.is_empty() {
        file_name.to_string()
    } else {
        format!("{file_name} @{sh}")
    }
}

fn is_readonly_document(source: &DocumentSource, load_state: &DocLoadState) -> bool {
    matches!(source, DocumentSource::RevisionSnapshot { .. })
        || matches!(load_state, DocLoadState::Image { .. })
}

fn effective_is_dirty(
    source: &DocumentSource,
    load_state: &DocLoadState,
    buffer_dirty: bool,
) -> bool {
    if is_readonly_document(source, load_state) {
        false
    } else {
        buffer_dirty
    }
}

fn can_save_document(source: &DocumentSource, load_state: &DocLoadState, saving: bool) -> bool {
    !saving
        && !is_readonly_document(source, load_state)
        && matches!(load_state, DocLoadState::Loaded)
}

fn dump_panel_state_for_source(source: &DocumentSource) -> PanelState {
    match source {
        DocumentSource::WorkspaceFile(path) => PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({
                "path": path.to_string_lossy()
            })),
        },
        DocumentSource::RevisionSnapshot { .. } => PanelState {
            panel_name: "RevisionSnapshot".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({})),
        },
    }
}

fn load_revision_snapshot_safely(
    git_service: &GitService,
    repo: &DiscoveredRepo,
    revision: &str,
    rel_path: &str,
) -> (String, DocLoadState) {
    match git_service.file_at_revision(repo, revision, rel_path) {
        Ok(content) => revision_content_to_load_state(rel_path, content),
        Err(err) => (String::new(), DocLoadState::Error(err.to_string())),
    }
}

fn revision_content_to_load_state(
    rel_path: &str,
    content: RevisionFileContent,
) -> (String, DocLoadState) {
    let path_for_ext = Path::new(rel_path);
    match content {
        RevisionFileContent::Text { content, .. } => {
            if let Some((format, format_label)) = detect_image_format(path_for_ext) {
                let bytes = content.into_bytes();
                let size_bytes = bytes.len() as u64;
                if size_bytes > MAX_IMAGE_FILE_BYTES {
                    return (
                        String::new(),
                        DocLoadState::TooLarge {
                            size_bytes,
                            truncated_preview: None,
                        },
                    );
                }
                return (
                    String::new(),
                    DocLoadState::Image {
                        size_bytes,
                        format,
                        format_label: format_label.to_string(),
                        zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                        fit_mode: true,
                        image: Arc::new(Image::from_bytes(format, bytes)),
                    },
                );
            }
            (content, DocLoadState::Loaded)
        }
        RevisionFileContent::Binary { bytes } => {
            let size_bytes = bytes.len() as u64;
            if let Some((format, format_label)) = detect_image_format(path_for_ext) {
                if size_bytes > MAX_IMAGE_FILE_BYTES {
                    return (
                        String::new(),
                        DocLoadState::TooLarge {
                            size_bytes,
                            truncated_preview: None,
                        },
                    );
                }
                return (
                    String::new(),
                    DocLoadState::Image {
                        size_bytes,
                        format,
                        format_label: format_label.to_string(),
                        zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                        fit_mode: true,
                        image: Arc::new(Image::from_bytes(format, bytes)),
                    },
                );
            }
            (String::new(), DocLoadState::Binary { size_bytes })
        }
        RevisionFileContent::TooLarge { size_bytes } => (
            String::new(),
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None,
            },
        ),
    }
}

fn read_document_safely(path: &Path) -> (String, DocLoadState, u64) {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(err) => return (String::new(), DocLoadState::Error(err.to_string()), 0),
    };
    let size = meta.len();

    if let Some((format, format_label)) = detect_image_format(path) {
        if size > MAX_IMAGE_FILE_BYTES {
            return (
                String::new(),
                DocLoadState::TooLarge {
                    size_bytes: size,
                    truncated_preview: None,
                },
                0,
            );
        }
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(err) => return (String::new(), DocLoadState::Error(err.to_string()), 0),
        };
        let h = hash_bytes(&bytes);
        let image = Arc::new(Image::from_bytes(format, bytes));
        return (
            String::new(),
            DocLoadState::Image {
                size_bytes: size,
                format,
                format_label: format_label.to_string(),
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                fit_mode: true,
                image,
            },
            h,
        );
    }

    if size > MAX_EDITABLE_FILE_BYTES {
        return (
            String::new(),
            DocLoadState::TooLarge {
                size_bytes: size,
                truncated_preview: None,
            },
            0,
        );
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(err) => return (String::new(), DocLoadState::Error(err.to_string()), 0),
    };
    match decode_text_bytes(&bytes) {
        Some(text) => {
            let h = hash_str(&text);
            (text, DocLoadState::Loaded, h)
        }
        None => (String::new(), DocLoadState::Binary { size_bytes: size }, 0),
    }
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

pub fn detect_language(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "makefile" | "gnumakefile" => return "makefile".to_string(),
            "dockerfile" => return "dockerfile".to_string(),
            "cargo.lock" => return "toml".to_string(),
            _ => {}
        }
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("rs") => "rust",
        Some("md" | "markdown") => "markdown",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("go") => "go",
        Some("toml") => "toml",
        Some("json" | "code-workspace") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("html" | "htm") => "html",
        Some("css") => "css",
        Some("scss") => "scss",
        Some("sql") => "sql",
        Some("c" | "h") => "c",
        Some("cc" | "cpp" | "cxx" | "hpp") => "cpp",
        Some("java") => "java",
        Some("kt" | "kts") => "kotlin",
        Some("xml" | "svg") => "xml",
        Some("ini" | "cfg" | "conf") => "ini",
        Some("diff" | "patch") => "diff",
        _ => "plaintext",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitvein-editor-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_document_safely_handles_utf8_gb18030_utf16_binary_and_too_large() {
        let dir = unique_temp_dir("encodings");

        // 1. UTF-8
        let utf8_path = dir.join("utf8.txt");
        fs::write(&utf8_path, "Hello, GitVein!\n中文 UTF-8\n").unwrap();
        let (text, state, hash) = read_document_safely(&utf8_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "Hello, GitVein!\n中文 UTF-8\n");
        assert_ne!(hash, 0);

        // 2. GB18030 ("中文测试")
        let gb_path = dir.join("gb18030.txt");
        let gb_bytes: &[u8] = &[0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
        fs::write(&gb_path, gb_bytes).unwrap();
        let (text, state, hash) = read_document_safely(&gb_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "中文测试");
        assert_ne!(hash, 0);

        // 3. UTF-16LE BOM ("Hi\n")
        let utf16le_path = dir.join("utf16le.txt");
        let utf16le_bytes: &[u8] = &[0xFF, 0xFE, b'H', 0x00, b'i', 0x00, b'\n', 0x00];
        fs::write(&utf16le_path, utf16le_bytes).unwrap();
        let (text, state, _) = read_document_safely(&utf16le_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "Hi\n");

        // 4. UTF-16BE BOM ("OK")
        let utf16be_path = dir.join("utf16be.txt");
        let utf16be_bytes: &[u8] = &[0xFE, 0xFF, 0x00, b'O', 0x00, b'K'];
        fs::write(&utf16be_path, utf16be_bytes).unwrap();
        let (text, state, _) = read_document_safely(&utf16be_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "OK");

        // 5. Image file (.png) enters read-only image preview state
        let png_path = dir.join("image.png");
        let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        fs::write(&png_path, png_bytes).unwrap();
        let (text, state, hash) = read_document_safely(&png_path);
        assert!(text.is_empty());
        assert_ne!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::Image {
                size_bytes,
                format: ImageFormat::Png,
                ref format_label,
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                fit_mode: true,
                ..
            } if size_bytes == png_bytes.len() as u64 && format_label == "PNG"
        ));

        // 5b. Non-image NUL binary file enters Binary state
        let bin_path = dir.join("payload.bin");
        let bin_bytes: &[u8] = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00";
        fs::write(&bin_path, bin_bytes).unwrap();
        let (text, state, hash) = read_document_safely(&bin_path);
        assert!(text.is_empty());
        assert_eq!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::Binary { size_bytes } if size_bytes == bin_bytes.len() as u64
        ));

        // 5c. Oversized image file (>20 MiB) enters TooLarge guard
        let huge_img_path = dir.join("giant.webp");
        let huge_img_size = MAX_IMAGE_FILE_BYTES + 1;
        let file = fs::File::create(&huge_img_path).unwrap();
        file.set_len(huge_img_size).unwrap();
        drop(file);
        let (text, state, hash) = read_document_safely(&huge_img_path);
        assert!(text.is_empty());
        assert_eq!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None
            } if size_bytes == huge_img_size
        ));

        // 6. >5 MiB TooLarge guard for text files
        let large_path = dir.join("huge.log");
        let large_size = MAX_EDITABLE_FILE_BYTES + 1;
        let file = fs::File::create(&large_path).unwrap();
        file.set_len(large_size).unwrap();
        drop(file);
        let (text, state, hash) = read_document_safely(&large_path);
        assert!(text.is_empty());
        assert_eq!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None
            } if size_bytes == large_size
        ));

        // 7. Missing file returns Error
        let missing_path = dir.join("does-not-exist.rs");
        let (_, state, _) = read_document_safely(&missing_path);
        assert!(matches!(state, DocLoadState::Error(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_language_recognizes_filenames_and_extensions() {
        assert_eq!(detect_language(Path::new("Makefile")), "makefile");
        assert_eq!(detect_language(Path::new("/tmp/GNUmakefile")), "makefile");
        assert_eq!(detect_language(Path::new("Dockerfile")), "dockerfile");
        assert_eq!(detect_language(Path::new("Cargo.lock")), "toml");
        assert_eq!(detect_language(Path::new("src/main.rs")), "rust");
        assert_eq!(detect_language(Path::new("README.MD")), "markdown");
        assert_eq!(detect_language(Path::new("index.tsx")), "tsx");
        assert_eq!(detect_language(Path::new("script.py")), "python");
        assert_eq!(detect_language(Path::new("app.code-workspace")), "json");
        assert_eq!(detect_language(Path::new("patch.diff")), "diff");
        assert_eq!(detect_language(Path::new("notes.unknownext")), "plaintext");
    }

    #[test]
    fn revision_snapshot_tab_title_and_short_hash_formatting() {
        assert_eq!(
            short_revision_hash("abcdef1234567890abcdef1234567890abcdef12"),
            "abcdef1"
        );
        assert_eq!(short_revision_hash("HEAD"), "HEAD");
        assert_eq!(short_revision_hash(WORKING_TREE_REVISION), "WORK");
        assert_eq!(short_revision_hash(INDEX_REVISION), "INDEX");

        assert_eq!(
            format_revision_tab_title("mod.rs", "abcdef1"),
            "mod.rs @abcdef1"
        );
        assert_eq!(
            format_revision_tab_title("README.md", "@1a2b3c4"),
            "README.md @1a2b3c4"
        );
        assert_eq!(format_revision_tab_title("lib.rs", ""), "lib.rs");
    }

    #[test]
    fn readonly_dirty_save_guards_and_panel_dump() {
        let ws_source = DocumentSource::WorkspaceFile(PathBuf::from("/repo/src/lib.rs"));
        let snap_source = DocumentSource::RevisionSnapshot {
            repo: DiscoveredRepo {
                id: RepoId("repo-1".to_string()),
                name: "demo".to_string(),
                root_path: PathBuf::from("/repo"),
                git_dir: PathBuf::from("/repo/.git"),
                kind: gitvein_workspace::RepoKind::Normal,
                parent_repo: None,
            },
            revision: "0123456789abcdef".to_string(),
            rel_path: "src/lib.rs".to_string(),
            short_hash: "0123456".to_string(),
        };
        let img_state = DocLoadState::Image {
            size_bytes: 16,
            format: ImageFormat::Png,
            format_label: "PNG".to_string(),
            zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
            fit_mode: true,
            image: Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3])),
        };

        // Editable workspace text file
        assert!(!is_readonly_document(&ws_source, &DocLoadState::Loaded));
        assert!(effective_is_dirty(&ws_source, &DocLoadState::Loaded, true));
        assert!(can_save_document(&ws_source, &DocLoadState::Loaded, false));
        assert!(!can_save_document(&ws_source, &DocLoadState::Loaded, true));

        // Image file is strictly read-only, never dirty, never saveable
        assert!(is_readonly_document(&ws_source, &img_state));
        assert!(!effective_is_dirty(&ws_source, &img_state, true));
        assert!(!can_save_document(&ws_source, &img_state, false));

        // Revision snapshot is strictly read-only, never dirty, never saveable
        assert!(is_readonly_document(&snap_source, &DocLoadState::Loaded));
        assert!(!effective_is_dirty(
            &snap_source,
            &DocLoadState::Loaded,
            true
        ));
        assert!(!can_save_document(
            &snap_source,
            &DocLoadState::Loaded,
            false
        ));

        // PanelState dump: workspace file persists path; revision snapshot is ephemeral
        let ws_dump = dump_panel_state_for_source(&ws_source);
        assert_eq!(ws_dump.panel_name, "DocumentView");
        assert!(matches!(ws_dump.info, PanelInfo::Panel(ref v) if v.get("path").is_some()));

        let snap_dump = dump_panel_state_for_source(&snap_source);
        assert_eq!(snap_dump.panel_name, "RevisionSnapshot");
        assert!(matches!(snap_dump.info, PanelInfo::Panel(ref v) if v.get("path").is_none()));
    }

    #[test]
    fn revision_content_maps_text_image_binary_and_too_large() {
        let (text, state) = revision_content_to_load_state(
            "src/main.rs",
            RevisionFileContent::Text {
                content: "fn main() {}".to_string(),
                encoding: "UTF-8".to_string(),
                line_count: 1,
            },
        );
        assert_eq!(text, "fn main() {}");
        assert!(matches!(state, DocLoadState::Loaded));

        // SVG returned as Text still enters Image preview state
        let (text, state) = revision_content_to_load_state(
            "assets/logo.svg",
            RevisionFileContent::Text {
                content: "<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_string(),
                encoding: "UTF-8".to_string(),
                line_count: 1,
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::Image {
                format: ImageFormat::Svg,
                ref format_label,
                fit_mode: true,
                zoom_pct: DEFAULT_IMAGE_ZOOM_PCT,
                ..
            } if format_label == "SVG"
        ));

        // Binary PNG enters Image preview state
        let (text, state) = revision_content_to_load_state(
            "assets/screenshot.PNG",
            RevisionFileContent::Binary {
                bytes: b"\x89PNG\r\n\x1a\n".to_vec(),
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::Image {
                format: ImageFormat::Png,
                ref format_label,
                size_bytes: 8,
                ..
            } if format_label == "PNG"
        ));

        // Non-image Binary stays Binary
        let (text, state) = revision_content_to_load_state(
            "bin/tool.dat",
            RevisionFileContent::Binary {
                bytes: vec![0, 1, 2, 3],
            },
        );
        assert!(text.is_empty());
        assert!(matches!(state, DocLoadState::Binary { size_bytes: 4 }));

        // TooLarge stays TooLarge
        let (text, state) = revision_content_to_load_state(
            "big.log",
            RevisionFileContent::TooLarge {
                size_bytes: 9_999_999,
            },
        );
        assert!(text.is_empty());
        assert!(matches!(
            state,
            DocLoadState::TooLarge {
                size_bytes: 9_999_999,
                truncated_preview: None
            }
        ));
    }
}
