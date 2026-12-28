# GitVein Architecture

> **Single Source of Truth** for GitVein's workspace topology, concurrency model, core invariants, UI architecture, and vendoring policy.
>
> This document supersedes the outdated `viewer-*` crate names and early prototype notes in [`docs/sdd/00-architecture.md`](sdd/00-architecture.md). Historical SDD files under `docs/sdd/` remain preserved as design context.

---

## 1. Cargo Workspace Topology

GitVein is a pure-Rust native desktop application (no WebView, no external `git` subprocesses, no `tokio` runtime). All domain, Git, graph, search, and workspace crates are strictly decoupled from GPUI so they can be tested headlessly via `cargo test`.

### 1.1 Crate Dependency DAG

```mermaid
flowchart TD
    App["gitvein-app (Desktop binary)"]
    UI["gitvein-ui (GPUI + gpui-component)"]
    Config["gitvein-config (config.toml, state.json)"]
    Ws["gitvein-workspace (Discovery, tree, watcher)"]
    Git["gitvein-git (GitService, imara-diff, decode)"]
    Graph["gitvein-graph (DAG lanes & compact list)"]
    Search["gitvein-search (ripgrep & nucleo index)"]
    Core["vendor/git-graph-core (MIT gix engine)"]

    App --> UI
    App --> Config
    App --> Ws

    UI --> Config
    UI --> Ws
    UI --> Git
    UI --> Graph
    UI --> Search

    Ws --> Config
    Git --> Ws
    Git --> Core
    Graph --> Git
    Search --> Config
    Search --> Ws
```

### 1.2 Crate Responsibilities

| Crate / Path | GPUI Dep | Responsibility |
| --- | :---: | --- |
| `vendor/git-graph-core` | No | Vendored MIT read-only Git engine on `gix 0.91` (ODB, index, refs, status, diff, log, bounded `RepoManager`). |
| `crates/gitvein-config` | No | `config.toml` (`AppConfig`, `Locale`, themes, discovery/git tuning), `state.json` (`AppSessionState`, `dock_layout`), JSON5 `.code-workspace` parsing, and symlink-preserving atomic writes. |
| `crates/gitvein-workspace` | No | Deterministic `RepoId`, bounded BFS root & nested repo discovery (including worktrees/submodules), lazy cycle-safe file tree, overflow-resilient debounced watcher, and root-confined symlink-safe file operations (`fs_ops`). |
| `crates/gitvein-git` | No | Multi-repo `GitService` with bounded LRU engine cache, ahead/behind summaries, incremental commit paging (`load_graph_commits_slice`), commit details/comparison, unified `imara-diff` with intraline word-level spans & dynamic context expansion (`file_diff_with_context` / `diff_context_lines`), `file_at_revision`, `search_history`, `tag_details`, `repo_authors`, and `encoding_rs` multi-encoding decoding. |
| `crates/gitvein-graph` | No | Pure DAG lane allocator (`GraphLayout`), `Uncommitted` virtual row with dashed edge to `HEAD`, `LaneStateSnapshot` incremental pagination (`extend_commits`), and flat `compact_list` mode. |
| `crates/gitvein-search` | No | Parallel `ignore` + `grep-searcher`/`grep-regex` workspace search, root-confined atomic replace (`replace_in_files_within_roots`), and `nucleo-matcher` fuzzy Quick Open index. |
| `crates/gitvein-ui` | Yes | GPUI (`=0.3.0`) + `gpui-component` (`1.1.0`) workbench, `DockArea` + `DockSkin` workspace, unified SDD-08 `ContextMenuHost`, GPU commit graph canvas, `syntect`-highlighted Diff (intraline + hunk nav + context expansion), async editor/image/Markdown/revision-snapshot viewer, virtualized search, Command Palette, Multi-Repo Overview, settings + privacy-safe diagnostics export, themes, and modular `i18n/`. |
| `crates/gitvein-app` | Yes | `gitvein` binary entrypoint, CLI parsing (`--new-window` / `-n`, `-h`, `-V`) & ephemeral workspace injection, single-instance local IPC (`ipc.rs`), menu/keybinding bootstrap, window bounds restore, and `on_window_should_close` dirty-save hook. |

---

## 2. Concurrency & Zero-Main-Thread-I/O Model

GitVein runs exclusively on GPUI's built-in executors plus dedicated OS threads for filesystem notifications and single-instance local IPC—there is no `tokio` runtime.

```text
+-----------------------------------------------------------------------------+
| GPUI Main Thread (60–120 FPS UI loop)                                       |
| - Entity<T> state, DockArea layout, uniform_list & GPU canvas painting      |
| - Zero blocking disk I/O, directory traversal, Git reads, or regex search   |
| - Uses cached canonical paths on hot paths (no fs::canonicalize per event)  |
+--------------------------------------+--------------------------------------+
                                       | cx.background_executor().spawn(...)
                                       v
+-----------------------------------------------------------------------------+
| GPUI Background Executor Threadpool                                         |
| - GitService queries, paging, history search, intraline diff & syntect hl   |
| - Bounded BFS discovery, lazy dir expansion, safe fs_ops & tree refresh     |
| - Async DocumentView load / image / snapshot / save & async config.toml I/O |
| - Parallel ripgrep search/replace, debounced file index, nucleo fuzzy match |
+--------------------------------------+--------------------------------------+
                                       ^
                                       | async_channel::bounded(256 / 64)
+--------------------------------------+--------------------------------------+
| Dedicated OS Threads                                                        |
| - Watcher thread (notify + notify-debouncer-mini, default 250ms):           |
|   GitMetaChanged / WorktreeChanged / TreeChanged / OpenFileModified         |
| - Single-instance IPC accept thread (gitvein-app/src/ipc.rs, pure std):     |
|   Unix domain socket or Windows loopback TCP -> OpenRequest delivery        |
+-----------------------------------------------------------------------------+
```

### Key Concurrency Mechanisms

- **`AtomicU64` Generation Tokens**: Every asynchronous data pipeline (commit graph, commit details, file diff, content search, file index, document load) owns a monotonically increasing generation counter (`Arc<AtomicU64>` or entity generation). Workers check `counter.load(Ordering::Relaxed) != my_gen` to abort early, and UI callbacks re-verify `my_gen == current_gen` before applying results—eliminating stale-response races.
- **Debounced File Index**: Quick Open file-index rebuilds (`refresh_active_file_index`) are debounced by `2.5s` so rapid edits or build output do not trigger repeated full-workspace walks.
- **Overflow-Resilient Watcher & `GitOnlyFallback`**:
  - `WorkspaceWatcher` emits `WatchSignal` batches over a bounded `async-channel` (`256`). If `try_send` hits `Full`, it sets an `AtomicBool` overflow flag instead of silently dropping events and emits a coalesced rescan (`GitMetaChanged` for all repos + `TreeChanged` for roots) on the next batch/flush.
  - Watch planning skips `.git` and `exclude_dirs` before registering OS watches. When newly created subdirectories appear under `NonRecursive`-watched parents, `watch_new_subdirs` dynamically registers them in the background while honoring `DEFAULT_MAX_WATCH_DIRS` (`8,000`) and `exclude_dirs`.
  - If directory counts exceed `DEFAULT_MAX_WATCH_DIRS` or watch registration fails (`ENOSPC` / `MaxFilesWatch`), the watcher cleanly degrades to `WatchMode::GitOnlyFallback`, watching only each discovered repo's `git_dir` (non-recursively) and `git_dir/refs` (recursively)—never `.git/objects`—to protect Linux `inotify` limits.

---

## 3. Core Invariants

1. **Zero Repository Pollution & Single-Instance Local IPC**: GitVein never writes config, cache, index, IPC, or metadata files into any user repository or workspace root. Static configuration lives in `~/.config/gitvein/config.toml` (override via `GITVEIN_CONFIG_PATH`; platform equivalents via `directories::ProjectDirs`), and volatile session state lives in `~/.local/state/gitvein/state.json`. Single-instance local IPC (`crates/gitvein-app/src/ipc.rs`) uses a per-user Unix domain socket (`$XDG_RUNTIME_DIR/gitvein/ipc.sock` with `0o700`/`0o600` permissions, or `<state_dir>/ipc.sock` fallback) with serialized stale-socket recovery and inode-verified RAII cleanup, or on Windows a loopback `127.0.0.1:0` `TcpListener` authenticated via an OS-CSPRNG (`getrandom`) 128-bit hex token in `<state_dir>/ipc.lock`. Secondary CLI launches forward paths to the active window unless `--new-window` / `-n` is specified.
2. **Symlink- & Permission-Preserving Atomic Writes**: `gitvein_config::write_file_atomic_preserving_symlink` resolves symlink chains (including chained and dangling relative symlinks while rejecting symlink cycles), creates temporary files privately (`0o600`) when overwriting existing targets, preserves original Unix file permissions (`fchmod`), and atomically commits via `fs::rename`. Config saves, session state saves, editor saves, diagnostics exports, and workspace search-replace all use this helper so dotfile symlinks and script/private permissions are never lost.
3. **Ephemeral CLI Workspace Isolation**: Launching `gitvein <dir-or-.code-workspace>` for an unconfigured path injects a `WorkspaceConfig` marked `#[serde(skip)] ephemeral: true`. `save_config` strips ephemeral entries via `AppConfig::without_ephemeral_workspaces()`, ensuring ad-hoc CLI sessions never pollute `config.toml`.
4. **Root-Confined, Symlink-Safe File Operations (`fs_ops`) & Replace**:
   - `gitvein_workspace::fs_ops` (`create_file_safe`, `create_dir_safe`, `rename_entry_safe`, `delete_entry_safe`) enforces cross-platform entry-name validation (rejecting `.`/`..`, separators, control characters, trailing dots/spaces, Windows reserved DOS device names, and `.git`), canonical workspace-root confinement (`ensure_within_roots`), protection of workspace roots and nested `.git` metadata, non-destructive creation, case-only-safe renaming, symlink-only deletion, and OS-trash default (`DeleteMode::Trash` via `trash`, with explicit `DeleteMode::Permanent` confirmation fallback).
   - `gitvein_search::replace_in_files_within_roots` canonicalizes both `allowed_roots` and every target file before modifying disk; any symlink whose canonical target escapes the active workspace roots is refused and recorded in `ReplaceSummary.failed_files`. Open dirty buffers are skipped on disk and updated in-memory to preserve Undo, while `modified_paths` enables immediate `reload_if_clean` on open clean editors even in `GitOnlyFallback` mode.
5. **Bounded LRU Git Handle Cache**: To keep memory-mapped packfiles and index descriptors bounded in multi-repo workspaces, `vendor/git-graph-core::RepoManager` caps open `ThreadSafeRepository` handles at `DEFAULT_MAX_OPEN_REPOS = 24` (`MAX_OPEN_REPOS = 24` budget), and `gitvein-git::GitService` enforces a matching LRU cap (`MAX_CACHED_ENGINES = 24`) plus `retain_repos` eviction on workspace switch/removal.
6. **Unified `imara-diff`, Intraline Highlighting, Context Expansion & `encoding_rs` Pipeline**: Commit diffs, working-tree diffs, and commit-to-commit comparisons all flow through `diff_bytes_structured` / `diff_bytes_structured_with_context` and `compute_text_diff_with_context` (`imara-diff` `Algorithm::Histogram` + `postprocess_lines`, producing unified hunks, aligned `SplitDiffRow`s, and word-level intraline ranges via `compute_intraline_ranges` capped at `MAX_INTRALINE_DIFF_BYTES = 2,048`, under a hot-updatable `AtomicUsize` size guard defaulting to `2 MiB`). On-demand context expansion runs through `GitService::diff_context_lines` / `extract_context_lines`. Additional read-only Git queries (`file_at_revision`, `search_history`, `tag_details`, `repo_authors`, and ahead/behind counts in `repo_summary`) share the same LRU `Engine` pool. `decode_text_bytes` decodes text in a deterministic, binary-safe order shared by Diff, historical revision snapshots, and `DocumentView`:
   1. UTF-16LE (`FF FE`) / UTF-16BE (`FE FF`) BOM (checked *before* NUL-byte sniffing, verifying even byte length, error-free decoding, and no embedded NUL code points).
   2. Binary guard (`is_binary_bytes`: NUL byte within the first 8,000 bytes returns `None`).
   3. UTF-8 with BOM (`EF BB BF`, tracked as `TextEncoding::Utf8Bom` and restored on save) and plain UTF-8 fast path.
   4. Legacy fallback: `GB18030` (strict superset of GBK/GB2312) if error-free, otherwise lossless `WINDOWS_1252` (all preserved on save via `encode_text_bytes`, with clean UTF-8 fallback if unmappable characters are inserted).
7. **Deterministic FNV-1a `RepoId`**: `RepoId::from_canonical_path` hashes canonical UTF-8 path bytes using 64-bit FNV-1a (`repo-{hash:016x}`), producing stable IDs across Rust versions, operating systems, and sessions for `state.json` layout restoration and LRU indexing.
8. **Discovery & Tree Safety**: Bounded BFS discovery (`max_depth`, `max_dirs`) detects root and nested repositories (normal, worktree, submodule), requires a valid `HEAD` file, always skips `.git`, and lets `exclude_dirs` govern other dot-prefixed directories. Lazy file-tree loading caps per-directory entries (`MAX_DIR_CHILDREN = 5,000`) and tracks canonical ancestor paths to prevent symlink cycles.
9. **Dependency, License & Privacy Guardrails**: Root [`deny.toml`](../deny.toml) is enforced in CI via `cargo-deny` (`license-audit` job alongside `cargo fmt --all -- --check`): it explicitly bans `tokio` and `git2`, denies wildcard dependencies and unknown registries/git sources, and allows only Apache-2.0/MIT-compatible licenses (with audited `MPL-2.0` exceptions). Diagnostics exports (`DiagnosticsSnapshot` in **Settings → Advanced**) strictly exclude repository paths, workspace names, file contents, commit messages, author emails, and environment variables.

---

## 4. UI Architecture

### 4.1 `DockArea` + `DockSkin` Workspace & Dirty-Save Protection

- The center workspace uses `gpui-component 1.1.0` `DockArea` + `DockSkin` configured with `PanelStyle::TabBar`, `set_close_button_visible(false)`, and `set_center_emptiable(true)`, enabling native drag-and-drop tabs and arbitrary horizontal/vertical splits.
- Both `GitGraphView` and `DocumentView` implement `BasePanel` (`closable() -> false`) and `Panel`, wrapped via `panel_handle(entity)`:
  - `BasePanel::dump` serializes `repo_id` (for `GitGraphView`) or `path` (for `DocumentView`) into `PanelInfo::panel(...)`.
  - `Panel::title` renders custom `×` close buttons that emit typed `GitGraphCloseRequest` / `DocumentCloseRequest` events so close actions always pass through workbench dirty-save interception.
- `DockManager` enforces single-instance tabs per `RepoId` and canonical `PathBuf`, tracks the active panel for shortcut dispatch, and persists/restores the `DockAreaState` split tree in `WorkspaceSessionState.dock_layout` (`state.json`) with clean fallback to legacy `left_tabs`/`right_tabs`.
- `save_prompt.rs` intercepts workspace switches, dirty tab closes, and window close (`on_window_should_close` in `gitvein-app` + CSD close button in `titlebar.rs`), coordinating async `save_with_result` / `DocumentSaveResult` completion across multiple dirty documents before executing the pending action.

### 4.2 Virtualization, Graph Rendering & Incremental Pagination

All potentially large lists are virtualized with GPUI `uniform_list` for O(viewport) rendering:

| Surface | Element ID | Data Model / Strategy |
| --- | --- | --- |
| Workspace File Tree | `file-tree-list` | Flattened visible `FileTreeNode` rows with inline `[⎇ branch ↑/↓ ~N]` repo pills |
| Commit Graph | `git-graph-rows` | `GraphPage` + `Arc<GraphLayout>` + GPU `canvas` cell renderer |
| Full History Search | `git-history-search-rows` | Flat `Vec<HistorySearchHit>` from `GitService::search_history` |
| Changed Files List | `inspector-files-list` | Commit / working-tree / compare `FileChangeItem` list |
| Syntax-Highlighted Diff | `git-diff-rows` | Background-built `HighlightedDiff` (`inline_rows` & `split_rows` with intraline spans & expandable context gaps) via `syntect 5.3` + `two-face 0.4.5` (~200 syntaxes; capped at 2,048 B/line and 12,000 lines/diff) mapped to semantic capture names for instant theme switching |
| Content Search Results | `ws-search-results` | Flattened `FlatSearchRow::FileHeader` / `FlatSearchRow::MatchRow` |

- **Auto Compact List Mode**: Whenever Commit Graph text filtering or full history search is active, `GitGraphView` collapses the graph lane column (`GraphLayout::compact_list(...)`, `max_lanes == 0`, `column_width() == 0.0`) so disconnected filtered commits never cause orphaned lane explosion.
- **Incremental Graph Pagination**: Loading older history calls `GitService::load_graph_commits_slice` and appends the delta via `GraphLayout::extend_commits`, resuming from `LaneStateSnapshot` in O(K × L) without re-laying out existing rows.
- **`BranchSpriteBudget` & Appearance Reset**: Cross-lane cubic Bezier curves are rasterized into cached anti-aliased `RenderImage` sprites bounded by a global `BranchSpriteBudget` (192 sprites, 512K pixels, 8 concurrent rasterizations) with immediate `PathBuilder::stroke` fallback on miss. `apply_appearance` invokes `reset_branch_sprite_budget` on theme, preset, or `ui_scale` updates so newly styled sprites re-enter the cache cleanly.

### 4.3 Localization, Context Menus & Platform Shortcuts

- `crates/gitvein-ui/src/i18n/` organizes typed static `ZhCn` / `EnUs` string tables by domain (`workbench`, `git_graph`, `editor`, `search`, `settings`, `context_menu`), aliasing `UiLocale = gitvein_config::Locale` (`"zh_cn"` / `"en_us"` in `config.toml`).
- `crates/gitvein-ui/src/context_menu.rs` provides a window-level single-instance `ContextMenuHost` and unified `ContextTarget` enum across all 9 SDD-08 interactive surfaces, keeping right-click row highlighting orthogonal to left-click selection state.
- `fmt_shortcut` / `shortcut` formats keyboard hints per platform (`⌘`, `⇧`, `⌥` on macOS; `Ctrl+`, `Shift+`, `Alt+` on Linux and Windows).

---

## 5. Module Map of `crates/gitvein-ui/src/`

```text
crates/gitvein-ui/src/
├── lib.rs                      # Global GPUI actions & macOS/Linux/Windows keybindings
├── brand.rs                    # Embedded GitVein brand icon assets (zero runtime disk I/O)
├── context_menu.rs             # Window-level ContextMenuHost, 9-surface ContextTarget & tab-close helpers
├── theme.rs                    # 8 dark/light theme presets, typography scale, gpui-component sync
├── linux_window.rs             # Wayland/CSD window chrome, resize edges, titlebar controls
├── i18n/
│   ├── mod.rs                  # UiLocale (ZhCn / EnUs), domain string bundle & shortcut formatting
│   ├── workbench.rs            # Titlebar, sidebar, statusbar, repo overview & modal dialog strings
│   ├── git_graph.rs            # Git Graph, commit inspector, tag popover & diff view strings
│   ├── editor.rs               # Document editor, image preview, revision snapshot & Markdown strings
│   ├── search.rs               # Content search, Quick Open & Command Palette strings
│   ├── settings.rs             # Settings Center & diagnostics strings
│   └── context_menu.rs         # SDD-08 context menu items & clipboard/action toast strings
├── workbench/
│   ├── mod.rs                  # WorkbenchWindow coordinator, Render & window-close hook
│   ├── actions.rs              # Global keyboard action handlers, appearance toggling & modal commands
│   ├── context_menus.rs        # Dock tab / settings path context menus & Shift+F10 / Menu dispatch
│   ├── dirty_guard.rs          # Dirty-save prompt coordination across tab/workspace/window/settings actions
│   ├── dock_manager.rs         # DockArea + DockSkin lifecycle, panel registry, DockAreaState I/O
│   ├── external_targets.rs     # CLI / IPC external target classification, workspace matching & ephemeral plans
│   ├── fs_dialog.rs            # Themed modal dialogs for New File, New Folder, Rename & Delete
│   ├── fs_ops.rs               # Background fs_ops orchestration, open-tab path migration & refresh
│   ├── overlays.rs             # Toast notifications & empty-workbench center overlay helpers
│   ├── panels.rs               # Panel entity builders, DockArea layout restore & split/document/graph openers
│   ├── repo_overview.rs        # Multi-Repo Overview modal (Ctrl/Cmd+Shift+G) with ahead/behind & filters
│   ├── save_prompt.rs          # Dirty-save confirmation state machine & modal dialog
│   ├── session.rs              # Workspace loading, watcher dispatch, hot-reload & state persistence
│   ├── statusbar.rs            # Active repo/file metrics, watcher fallback badge, zoom & repo pills
│   ├── titlebar.rs             # Minimal 32px titlebar, drag region, CSD controls
│   ├── workspace_rail.rs       # Workspace list (left stacked / right sidebar), dirty-dot indicators & SDD-08 menus
│   └── file_tree/
│       ├── mod.rs              # Virtualized file tree sidebar, repo pills & truncation row
│       └── context_menus.rs    # File, directory & workspace-root context menus
├── git_graph/
│   ├── mod.rs                  # GitGraphView Panel, filters, keyboard nav & hunk actions
│   ├── helpers.rs              # Pure nav-index, hunk-step, author-dedup, revision & timestamp helpers
│   ├── loaders.rs              # Async graph/paging/details/compare/diff/history-search/author/tag loaders
│   ├── toolbar.rs              # Graph toolbar, repo/branch/author dropdowns & search controls
│   ├── table.rs                # Virtualized commit graph & history-search table rows + ref badges
│   ├── graph_canvas.rs         # Physical-pixel LaneStroke, BranchSpriteBudget, Bezier GPU painter
│   ├── inspector.rs            # Commit metadata header, parent pills & virtualized changed-files list
│   ├── context_menus.rs        # Commit row & uncommitted-changes row context menus
│   ├── tag_popover.rs          # Annotated/lightweight Tag Details popover & jump-to-commit
│   └── diff_view/
│       ├── mod.rs              # Virtualized Diff pane, hunk nav, context expansion & revision action
│       ├── highlight.rs        # Background syntect/two-face highlighter, intraline & row flattening
│       └── context_menus.rs    # Diff row context menu (copy line/hunk/file diff, jump to editor)
├── editor/
│   ├── mod.rs                  # Async DocumentView Panel, code editor, revision snapshot & image state
│   ├── loader.rs               # Encoding-preserving load/save, language/image detection & pure helpers
│   ├── toolbar.rs              # Editor toolbar (encoding/language/repo/zoom/mode pills) & conflict banner
│   ├── preview.rs              # Read-only image preview, Markdown preview & large-file preview
│   └── context_menus.rs        # Code editor & Markdown preview context menus
├── search/
│   ├── mod.rs                  # Search module exports & shared helpers
│   ├── content_search.rs       # Virtualized workspace-wide ripgrep search & replace panel
│   ├── quick_open.rs           # Async nucleo fuzzy Quick Open modal (Ctrl/Cmd+P)
│   └── command_palette.rs      # Declarative bilingual fuzzy Command Palette modal (Ctrl/Cmd+Shift+P)
└── settings/
    ├── mod.rs                  # Modal Settings Center shell & async symlink lookup
    ├── appearance.rs           # Theme mode/preset, locale, UI scale, fonts, density
    ├── workspaces.rs           # Workspace CRUD & native folder / .code-workspace pickers
    ├── discovery.rs            # max_depth, max_dirs, follow_symlinks, exclude_dirs
    ├── git.rs                  # Commit batch/page size, watcher debounce, max_diff_file_bytes
    └── advanced.rs             # Config/state paths, symlink status, privacy-safe diagnostics & about
```

---

## 6. Upstream Vendoring & Maintenance Policy

### 6.1 `vendor/git-graph-core` (MIT)

- **Origin**: Vendored from `neophack/vscode-git-graph-rs` (`./native/core` only; Copyright (c) 2026 penghongxia, MIT License). Unused `gerrit` and JSON-RPC `dispatch` modules are stripped.
- **License Boundary**: Never copy `./src/` or `./web/` TypeScript/webview files from upstream (governed by a non-derivative license). Keep `vendor/git-graph-core/LICENSE` and root `NOTICE` intact.
- **Local Extensions**: Maintains `DEFAULT_MAX_OPEN_REPOS = 24`, `RepoManager::get_exact`, `Engine::open_exact`, and `GraphOptions.include_uncommitted`. When pulling upstream updates or upgrading `gix`, preserve these APIs and re-run `cargo test -p git-graph-core`.

### 6.2 `vendor/gix-patches/` (`gix-commitgraph`, `gix-index`)

- **Purpose**: Applied via `[patch.crates-io]` in root `Cargo.toml` for `gix-commitgraph 0.43.0` and `gix-index 0.59.0` (originating from `vscode-git-graph-rs/third_party`, MIT OR Apache-2.0).
- **Patch Scope**: Replaces `memmap2::MmapOptions::map_copy_read_only` with plain read-only `MmapOptions::new().map(&file)` in `gix-commitgraph/src/file/init.rs` and `gix-index/src/file/init.rs`. On Windows, `map_copy_read_only` uses `PAGE_WRITECOPY`, charging the entire file size against the system commit limit (upstream issue #19) and causing allocation failures across large multi-repo workspaces.
- **Removal Criteria**: Remove `vendor/gix-patches/` and the `[patch.crates-io]` entries in root `Cargo.toml` once:
  1. Upstream `gitoxide` releases `gix-commitgraph` and `gix-index` versions that use non-commit-charging read-only mappings on Windows;
  2. `vendor/git-graph-core` upgrades to the corresponding `gix` release; and
  3. Windows verification confirms multi-repo commit-graph and index loading without commit-limit exhaustion.

### 6.3 Adapted Apache-2.0 Components

- Discovery (`crates/gitvein-workspace/src/discovery.rs`), pure graph layout + GPU Bezier rendering (`crates/gitvein-graph/` & `crates/gitvein-ui/src/git_graph/graph_canvas.rs`), and Linux CSD helpers (`crates/gitvein-ui/src/linux_window.rs`) incorporate adaptations from GitHalo (Apache-2.0), attributed in [`NOTICE`](../NOTICE) and each file header.
