//! Minimal document viewer & code editor (`gpui-component` `Editor` + `syntect`),
//! read-only image preview, read-only historical revision snapshots, and basic
//! read-only Markdown preview (`TextView::markdown`).

mod context_menus;
mod loader;
mod preview;
mod toolbar;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gitvein_git::{DiscoveredRepo, GitService, TextEncoding};
use gitvein_workspace::RepoId;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, App, AppContext as _, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Image, ImageFormat, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window,
};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelState};
use gpui_component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position,
};
use gpui_component::menu::PopupMenu;
use gpui_component::native_menu::NativeMenu;

use crate::context_menu::ContextTarget;
use crate::i18n::{strings, UiLocale};
use crate::theme::{AppearanceSettings, GitVeinColors};

pub use loader::{
    clamp_image_zoom, detect_image_format, detect_language, format_file_size,
    format_revision_tab_title, is_supported_image_path, short_revision_hash, step_image_zoom_in,
    step_image_zoom_out,
};

use loader::{
    can_save_document, dump_panel_state_for_source, effective_is_dirty, is_readonly_document,
    load_revision_snapshot_safely, read_document_safely, save_document_bytes_preserving_encoding,
};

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
    encoding: TextEncoding,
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
            let loaded = cx
                .background_executor()
                .spawn(async move { read_document_safely(&load_path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != load_generation {
                    return;
                }
                doc.load_state = loaded.load_state;
                doc.encoding = loaded.encoding;
                doc.saved_content = loaded.text.clone();
                doc.last_disk_hash = loaded.disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(loaded.text, window, cx);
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
            encoding: TextEncoding::Utf8,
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
            let (text, encoding, load_state) = cx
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
                doc.encoding = encoding;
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
            encoding: TextEncoding::Utf8,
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

    pub fn encoding(&self) -> TextEncoding {
        self.encoding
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

    /// Saves the document asynchronously on a background thread while preserving its
    /// original text encoding (UTF-8, UTF-16LE/BE BOM, GB18030, WINDOWS-1252), symlinks,
    /// and Unix file permissions.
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
        let content_for_write = content.clone();
        let path = self.path.clone();
        let prev_encoding = self.encoding;
        self.saving = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let write_res = cx
                .background_executor()
                .spawn(async move {
                    save_document_bytes_preserving_encoding(&path, &content_for_write, prev_encoding)
                })
                .await;

            let _ = this.update(cx, |doc, cx| {
                doc.saving = false;
                let locale = doc.appearance.locale;
                match write_res {
                    Ok(outcome) => {
                        let current_now = doc.editor_state.read(cx).value();
                        doc.encoding = outcome.encoding;
                        doc.saved_content = content;
                        doc.last_disk_hash = outcome.disk_hash;
                        doc.is_dirty = current_now.as_ref() != doc.saved_content.as_str();
                        doc.external_conflict = false;
                        cx.emit(DocumentEvent::Saved {
                            path: doc.path.clone(),
                        });
                        cx.emit(DocumentSaveResult {
                            path: doc.path.clone(),
                            ok: true,
                        });
                        let toast = if outcome.fell_back_to_utf8 {
                            match locale {
                                UiLocale::ZhCn => format!(
                                    "已保存 {}（含 {} 无法表示的字符，已转为 UTF-8）",
                                    doc.title,
                                    prev_encoding.name()
                                ),
                                UiLocale::EnUs => format!(
                                    "Saved {} (converted from {} to UTF-8 for unsupported characters)",
                                    doc.title,
                                    prev_encoding.name()
                                ),
                            }
                        } else {
                            match locale {
                                UiLocale::ZhCn => format!("已保存 {}", doc.title),
                                UiLocale::EnUs => format!("Saved {}", doc.title),
                            }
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
            let loaded = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.saving || doc.is_revision_snapshot() {
                    return;
                }
                let unchanged_text = loaded.disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(loaded.load_state, DocLoadState::Loaded);
                let unchanged_image = loaded.disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Image { .. })
                    && matches!(loaded.load_state, DocLoadState::Image { .. });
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
                    let mut next_state = loaded.load_state;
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
                    doc.encoding = loaded.encoding;
                    doc.saved_content = loaded.text.clone();
                    doc.last_disk_hash = loaded.disk_hash;
                    doc.external_conflict = false;
                    if matches!(doc.load_state, DocLoadState::Loaded) {
                        doc.editor_state.update(cx, |state, cx| {
                            state.set_value(loaded.text, window, cx);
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
            let loaded = cx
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
                let unchanged_text = loaded.disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(loaded.load_state, DocLoadState::Loaded);
                let unchanged_image = loaded.disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Image { .. })
                    && matches!(loaded.load_state, DocLoadState::Image { .. });
                if unchanged_text || unchanged_image {
                    return;
                }
                let prev_image_view = match &doc.load_state {
                    DocLoadState::Image {
                        zoom_pct, fit_mode, ..
                    } => Some((*zoom_pct, *fit_mode)),
                    _ => None,
                };
                let mut next_state = loaded.load_state;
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
                doc.encoding = loaded.encoding;
                doc.saved_content = loaded.text.clone();
                doc.last_disk_hash = loaded.disk_hash;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(loaded.text, window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_revision_snapshot() {
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        let path = self.path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.is_revision_snapshot() {
                    return;
                }
                doc.load_state = loaded.load_state;
                doc.encoding = loaded.encoding;
                doc.saved_content = loaded.text.clone();
                doc.last_disk_hash = loaded.disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(loaded.text, window, cx);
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
