<p align="center">
  <img src="assets/icon/GitVein.svg" alt="GitVein icon" width="112" height="112" />
</p>

# GitVein

A fast, lightweight, read-only Git graph viewer and multi-workspace code/Markdown workbench built with Rust, [GPUI](https://github.com/zed-industries/gpui), and [`gitoxide`](https://github.com/GitoxideLabs/gitoxide) (`gix`).

GitVein is designed for daily multi-repo inspection and lightweight document editing with **zero repository pollution** — it never writes config, cache, or metadata files into your repositories.

## Features

- **Multi-Workspace Switching & Single-Instance CLI**: Dockable workspace list (`right` sidebar or stacked `top` of the file tree; `Ctrl+1`–`9` / `Cmd+1`–`9`) supporting multi-root folders and VS Code `.code-workspace` (JSON5/JSONC) files, plus cross-platform single-instance CLI reuse (pass `--new-window` / `-n` to force a fresh window).
- **Nested Git Repository Discovery & Multi-Repo Overview**: Bounded BFS discovery detects both root and nested Git repositories (including worktrees and submodules), showing live branch, ahead/behind (`↑`/`↓`), and dirty-count pills in the file tree and a workspace-wide Multi-Repo Overview modal (`Ctrl+Shift+G` / `Cmd+Shift+G`).
- **Read-Only Git Graph Engine**: Powered by pure-Rust `git-graph-core` (`gix` + `imara-diff`) with GPU-rendered anti-aliased Bezier commit graphs, uncommitted working-tree row, incremental history pagination, branch/remote/author filtering, full repository history search (`search_history`), auto compact-list mode during commit filtering, keyboard navigation (`Up`/`Down`, `j`/`k`, `Home`/`End`, `PageUp`/`PageDown`), Tag Details popover, file history, and commit-to-commit comparison.
- **Rich Syntax-Highlighted Diff & Historical Snapshots**: Virtualized `syntect`-highlighted Inline & Side-by-Side Diff with intraline word-level highlighting, Hunk navigation (`Alt+Up`/`Alt+Down` or `F7`/`Shift+F7`), dynamic context expansion, Open File at Revision (read-only historical snapshots), and multi-encoding support (UTF-8, UTF-16 BOM, GB18030, Windows-1252).
- **Cross-Platform Context Menu System & Safe File Operations**: Unified window-level context menus (SDD-08) across all 9 interactive workbench surfaces (including `Shift+F10` / `Menu` keyboard dispatch) and root-confined, symlink-safe file tree operations (New File, New Folder, Rename, Move to Trash with permanent-delete confirmation fallback).
- **Draggable Dock Workbench, Command Palette & Lightweight Editor**: Arbitrary horizontal/vertical split-pane docking (`gpui-component` `DockArea`) with persisted dock layout, fuzzy Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`), unsaved-changes confirmation when switching workspaces or closing tabs/windows, async syntax-highlighted code editing (`syntect`), Markdown preview/edit toggle, read-only image preview (PNG, JPEG, WebP, GIF, BMP, SVG), and external file-change conflict protection.
- **Fast Search & Replace**: Async fuzzy Quick Open (`nucleo-matcher` + `ignore`) and virtualized workspace-wide ripgrep content search (`grep-searcher` + `grep-regex`) with root-confined, symlink-safe atomic replacement.
- **Visual Settings Center, Themes, Bilingual UI & Diagnostics (`Cmd+,` / `Ctrl+,`)**: Modal settings center with built-in Chinese / English localization (`zh_cn` / `en_us`), 8 built-in dark/light theme presets (`GitVein`, `Tokyo Night`, `Catppuccin`, `Nord`, `One Dark`, `Gruvbox`, `GitHub`, `Rosé Pine`), live OS appearance sync (`Dark` / `Light` / `System`), UI scale (`80%–150%`), font & density controls, native folder / `.code-workspace` pickers, and privacy-safe Diagnostics summary copy/JSON export in **Settings → Advanced**.
- **Symlink-Safe External Config**: Static config lives in `~/.config/gitvein/config.toml` (override via `GITVEIN_CONFIG_PATH`) and volatile session state in `~/.local/state/gitvein/state.json`. Atomic writes preserve symlinks for dotfiles management.
- **CI Guardrails & Distribution Packaging**: Automated `cargo fmt` formatting check and `cargo-deny` license/advisory/ban audit (`deny.toml`), plus release-generated Homebrew Cask (`gitvein.rb`), Scoop (`gitvein.json`), AUR (`PKGBUILD`) manifests and optional Linux AppImage packaging (`scripts/package-appimage.sh`).

## Keyboard Shortcuts

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| Quick Open file | `Ctrl+P` | `Cmd+P` |
| Command Palette | `Ctrl+Shift+P` | `Cmd+Shift+P` |
| Workspace content search | `Ctrl+Shift+F` | `Cmd+Shift+F` |
| Toggle Git Graph | `Ctrl+G` | `Cmd+G` |
| Multi-Repo Overview | `Ctrl+Shift+G` | `Cmd+Shift+G` |
| Toggle split pane | `Ctrl+\` | `Cmd+\` |
| Toggle file-tree sidebar | `Ctrl+B` | `Cmd+B` |
| Close active tab | `Ctrl+W` | `Cmd+W` |
| Switch workspace 1–9 | `Ctrl+1` … `Ctrl+9` | `Cmd+1` … `Cmd+9` |
| Save active document | `Ctrl+S` | `Cmd+S` |
| Find in document / filter Git Graph | `Ctrl+F` | `Cmd+F` |
| Replace in document | `Ctrl+H` | `Cmd+Opt+F` |
| Prev / Next Diff Hunk | `Alt+Up` / `Alt+Down` or `Shift+F7` / `F7` | `Opt+Up` / `Opt+Down` or `Shift+F7` / `F7` |
| Commit Graph row navigation *(when table focused)* | `Up`/`Down`, `j`/`k`, `Home`/`End`, `PageUp`/`PageDown` | `Up`/`Down`, `j`/`k`, `Home`/`End`, `PageUp`/`PageDown` |
| Toggle Markdown preview/edit | `Ctrl+Shift+V` | `Cmd+Shift+V` |
| Open Settings Center | `Ctrl+,` | `Cmd+,` |
| Zoom In / Out / Reset UI | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | `Cmd+=` / `Cmd+-` / `Cmd+0` |
| Dismiss modal / dropdown | `Esc` | `Esc` |

## Build & Run

Requires Rust `1.96+` (stable toolchain).

```bash
# Build release binary
cargo build --release -p gitvein-app

# Run with configured workspaces (reuses an existing running instance via local IPC)
./target/release/gitvein

# Open a directory, .code-workspace, or file(s) directly in the active instance
./target/release/gitvein /path/to/workspace-or-repo
./target/release/gitvein /path/to/project.code-workspace
./target/release/gitvein /path/to/file.rs

# Launch a separate fresh window instead of reusing an existing instance
./target/release/gitvein --new-window /path/to/workspace-or-repo
./target/release/gitvein -n /path/to/workspace-or-repo
```

### Packaging & Releases

```bash
# macOS (.app + ad-hoc signed .dmg; auto-falls back to runtime_shaders if Xcode Metal toolchain is absent)
./scripts/package-macos.sh

# Linux (.tar.gz + .deb)
./scripts/package-linux.sh

# Linux optional AppImage (requires appimagetool, or pass --stage-only to assemble AppDir)
./scripts/package-appimage.sh

# Windows (portable .zip)
pwsh -File scripts/package-windows.ps1

# Generate Homebrew Cask (gitvein.rb), Scoop (gitvein.json), and AUR (PKGBUILD) manifests from SHA256SUMS.txt
./scripts/generate-manifests.sh --checksums release-artifacts/SHA256SUMS.txt --out-dir release-artifacts
```

Pushing a `v*` tag triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to build and publish macOS (Apple Silicon / ARM64, ad-hoc signed `.dmg`), Linux (`.tar.gz` + `.deb`), and Windows (`.zip`) release artifacts alongside `SHA256SUMS.txt` and generated Homebrew (`gitvein.rb`), Scoop (`gitvein.json`), and AUR (`PKGBUILD`) package manifests.

### Run Tests & Lints

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
```

## Configuration

On first launch, GitVein creates `~/.config/gitvein/config.toml` (or the path specified by `GITVEIN_CONFIG_PATH`):

```toml
version = 1

[ui]
theme = "dark"                      # "dark" | "light" | "system"
theme_preset = "gitvein"            # "gitvein" | "tokyo_night" | "catppuccin" | "nord" | "one_dark" | "gruvbox" | "github" | "rose_pine"
locale = "zh_cn"                    # "zh_cn" | "en_us"
ui_scale = 1.0                      # 0.80..=1.50 (80%..150%)
font_size = 13.0                    # Base code/Diff/Markdown font size (10..=24)
density = "comfortable"             # "compact" | "comfortable" | "spacious"
default_diff_mode = "side_by_side"  # "side_by_side" | "inline"
default_inspector_pos = "bottom"    # "bottom" | "right"
workspace_panel_pos = "right"       # "right" | "top"
sidebar_width = 280.0

[discovery]
max_depth = 4
max_dirs = 4000
follow_symlinks = false
exclude_dirs = [".git", "node_modules", "target", "dist", "build"]

[[workspaces]]
id = "my-workspace"
name = "My Workspace"
roots = ["~/projects/my-workspace"]
exclude_dirs = ["logs"]

[[workspaces]]
id = "code-ws"
name = "Code Workspace"
code_workspace = "~/projects/app.code-workspace"
```

## Architecture

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the full architecture guide, dependency DAG, zero-main-thread-I/O concurrency model, core invariants, UI module map, and upstream vendoring policy.

| Crate | Responsibility |
| --- | --- |
| `vendor/git-graph-core` | Pure-Rust read-only Git engine (vendored from `vscode-git-graph-rs`) |
| `crates/gitvein-config` | `config.toml`, `state.json`, `.code-workspace` parsing, symlink-safe atomic writes |
| `crates/gitvein-workspace` | Bounded BFS repo discovery, lazy cycle-safe file tree, overflow-resilient watcher, root-confined `fs_ops` |
| `crates/gitvein-git` | Read-only Git service, LRU engine pool, commit paging, intraline `imara-diff` & context expansion, history search, revision snapshots & multi-encoding decode |
| `crates/gitvein-graph` | Pure commit graph lane layout, incremental pagination, and compact list mode |
| `crates/gitvein-search` | Fuzzy file index (`nucleo-matcher`) and ripgrep content search/replace |
| `crates/gitvein-ui` | GPUI `DockArea` workbench, SDD-08 context menus, GPU commit graph canvas, `syntect` Diff, async editor/image/snapshot viewer, Command Palette, Multi-Repo Overview, virtualized search, diagnostics & `i18n/` |
| `crates/gitvein-app` | Desktop application entrypoint (`gitvein` binary), CLI flags & single-instance local IPC |

## License & Third-Party Notices

GitVein is dual-licensed under **Apache-2.0 OR MIT**. See [LICENSE](LICENSE) and [NOTICE](NOTICE) for full details and third-party attributions:

- **git-graph-core** (`neophack/vscode-git-graph-rs`, native Rust engine only) — MIT License
- **GitHalo** (`chobitsX/githalo`, adapted nested repo discovery, GPU commit graph rendering, and Linux Wayland/CSD window helpers) — Apache-2.0 License
- **GPUI** (`zed-industries/gpui`) & **gpui-component** (`longbridge/gpui-kit`) — Apache-2.0 License
