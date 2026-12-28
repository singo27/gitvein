//! `nucleo`-powered fuzzy Command Palette modal (`Ctrl+Shift+P` / `⌘⇧P`, SDD-09 §4.1).

use std::ops::Range;
use std::path::PathBuf;

use gitvein_search::{fuzzy_search_files, IndexedFile};
use gpui::{
    div, px, rems, rgb, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable;

use crate::i18n::{fmt_shortcut, fmt_shortcut_for_platform, strings, UiLocale, ALT_KEY};
use crate::theme::{AppearanceSettings, GitVeinColors};

/// Declarative identifier for every workbench command surfaced in the Command Palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    QuickOpen,
    WorkspaceSearch,
    ToggleGitGraph,
    ToggleRepoOverview,
    ToggleSplitPane,
    ToggleSidebar,
    ToggleWorkspacePanel,
    CloseActiveTab,
    OpenSettings,
    ThemeDark,
    ThemeLight,
    ThemeSystem,
    CycleThemePreset,
    ToggleLocale,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SaveDocument,
    ToggleMarkdownPreview,
    PrevDiffHunk,
    NextDiffHunk,
    RefreshWorkspace,
    ExportDiagnostics,
}

/// Logical grouping for Command Palette category pills and filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandCategory {
    Navigation,
    View,
    Appearance,
    Zoom,
    Document,
    Diff,
    Workspace,
}

impl CommandCategory {
    /// Returns the localized category pill text for `locale`.
    pub const fn label(self, locale: UiLocale) -> &'static str {
        let s = &strings(locale).search;
        match self {
            Self::Navigation => s.cmd_cat_navigation,
            Self::View => s.cmd_cat_view,
            Self::Appearance => s.cmd_cat_appearance,
            Self::Zoom => s.cmd_cat_zoom,
            Self::Document => s.cmd_cat_document,
            Self::Diff => s.cmd_cat_diff,
            Self::Workspace => s.cmd_cat_workspace,
        }
    }
}

/// Live workbench state flags determining which contextual commands are enabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommandContextFlags {
    pub has_active_document: bool,
    pub active_document_is_markdown: bool,
    pub has_active_git_graph: bool,
    pub has_active_workspace: bool,
    pub repo_count: usize,
}

/// Static declarative metadata for a single Command Palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub id: CommandId,
    pub category: CommandCategory,
    /// Bilingual search aliases/keywords matched alongside title and category.
    pub aliases: &'static str,
}

impl CommandId {
    /// Canonical ordered list of all workbench commands.
    pub const ALL: &'static [CommandId] = &[
        Self::QuickOpen,
        Self::WorkspaceSearch,
        Self::ToggleGitGraph,
        Self::ToggleRepoOverview,
        Self::ToggleSplitPane,
        Self::ToggleSidebar,
        Self::ToggleWorkspacePanel,
        Self::CloseActiveTab,
        Self::OpenSettings,
        Self::ThemeDark,
        Self::ThemeLight,
        Self::ThemeSystem,
        Self::CycleThemePreset,
        Self::ToggleLocale,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::SaveDocument,
        Self::ToggleMarkdownPreview,
        Self::PrevDiffHunk,
        Self::NextDiffHunk,
        Self::RefreshWorkspace,
        Self::ExportDiagnostics,
    ];

    /// Declarative descriptor table in canonical display order.
    pub const REGISTRY: &'static [CommandDescriptor] = &[
        CommandDescriptor {
            id: Self::QuickOpen,
            category: CommandCategory::Navigation,
            aliases: "file open fuzzy goto jump quickopen 文件 跳转 打开",
        },
        CommandDescriptor {
            id: Self::WorkspaceSearch,
            category: CommandCategory::Navigation,
            aliases: "find grep ripgrep content replace search 全局 查找 搜索 替换",
        },
        CommandDescriptor {
            id: Self::ToggleGitGraph,
            category: CommandCategory::View,
            aliases: "git graph commit log history branch 提交 图谱 历史 分支",
        },
        CommandDescriptor {
            id: Self::ToggleRepoOverview,
            category: CommandCategory::View,
            aliases: "multi repo overview dashboard status ahead behind 多仓 仓库 总览 概览 状态",
        },
        CommandDescriptor {
            id: Self::ToggleSplitPane,
            category: CommandCategory::View,
            aliases: "split pane layout side by side dock 分屏 拆分 布局",
        },
        CommandDescriptor {
            id: Self::ToggleSidebar,
            category: CommandCategory::View,
            aliases: "sidebar explorer tree panel 侧边栏 资源管理器 文件树",
        },
        CommandDescriptor {
            id: Self::ToggleWorkspacePanel,
            category: CommandCategory::View,
            aliases: "workspace panel sidebar right top layout dock 工作区 右侧栏 布局 停靠",
        },
        CommandDescriptor {
            id: Self::CloseActiveTab,
            category: CommandCategory::View,
            aliases: "close tab editor panel 关闭 标签页 窗口",
        },
        CommandDescriptor {
            id: Self::OpenSettings,
            category: CommandCategory::View,
            aliases: "settings preferences config options toml 设置 偏好 配置",
        },
        CommandDescriptor {
            id: Self::ThemeDark,
            category: CommandCategory::Appearance,
            aliases: "dark mode night theme color 暗色 深色 夜间 主题",
        },
        CommandDescriptor {
            id: Self::ThemeLight,
            category: CommandCategory::Appearance,
            aliases: "light mode day theme color 亮色 浅色 日间 主题",
        },
        CommandDescriptor {
            id: Self::ThemeSystem,
            category: CommandCategory::Appearance,
            aliases: "system auto os appearance theme 跟随 系统 自动 外观 主题",
        },
        CommandDescriptor {
            id: Self::CycleThemePreset,
            category: CommandCategory::Appearance,
            aliases:
                "preset palette color scheme tokyo catppuccin nord onedark gruvbox github rose pine 配色 主题 皮肤 预设",
        },
        CommandDescriptor {
            id: Self::ToggleLocale,
            category: CommandCategory::Appearance,
            aliases: "locale language i18n chinese english zh en 语言 中文 英文 切换",
        },
        CommandDescriptor {
            id: Self::ZoomIn,
            category: CommandCategory::Zoom,
            aliases: "zoom in scale larger bigger increase font 放大 缩放 字体",
        },
        CommandDescriptor {
            id: Self::ZoomOut,
            category: CommandCategory::Zoom,
            aliases: "zoom out scale smaller decrease font 缩小 缩放 字体",
        },
        CommandDescriptor {
            id: Self::ZoomReset,
            category: CommandCategory::Zoom,
            aliases: "zoom reset default 100 scale 重置 恢复 默认 缩放",
        },
        CommandDescriptor {
            id: Self::SaveDocument,
            category: CommandCategory::Document,
            aliases: "save write file buffer document 保存 写入 文档",
        },
        CommandDescriptor {
            id: Self::ToggleMarkdownPreview,
            category: CommandCategory::Document,
            aliases: "markdown md preview render source edit 预览 源码 渲染",
        },
        CommandDescriptor {
            id: Self::PrevDiffHunk,
            category: CommandCategory::Diff,
            aliases: "previous prev hunk diff change jump up 上一处 上一个 变更 差异 跳转",
        },
        CommandDescriptor {
            id: Self::NextDiffHunk,
            category: CommandCategory::Diff,
            aliases: "next hunk diff change jump down 下一处 下一个 变更 差异 跳转",
        },
        CommandDescriptor {
            id: Self::RefreshWorkspace,
            category: CommandCategory::Workspace,
            aliases: "refresh rescan reload workspace repos watcher 刷新 重新扫描 工作区",
        },
        CommandDescriptor {
            id: Self::ExportDiagnostics,
            category: CommandCategory::Workspace,
            aliases: "diagnostics export report debug support log json 诊断 报告 导出 调试 日志",
        },
    ];

    /// Returns the static descriptor for this command.
    pub fn descriptor(self) -> &'static CommandDescriptor {
        Self::REGISTRY
            .iter()
            .find(|d| d.id == self)
            .expect("every CommandId must exist in CommandId::REGISTRY")
    }

    /// Returns the logical category of this command.
    pub fn category(self) -> CommandCategory {
        self.descriptor().category
    }

    /// Returns the localized category pill label.
    pub fn category_label(self, locale: UiLocale) -> &'static str {
        self.category().label(locale)
    }

    /// Returns the localized command display title.
    pub const fn label(self, locale: UiLocale) -> &'static str {
        let s = &strings(locale).search;
        match self {
            Self::QuickOpen => s.cmd_quick_open,
            Self::WorkspaceSearch => s.cmd_workspace_search,
            Self::ToggleGitGraph => s.cmd_toggle_git_graph,
            Self::ToggleRepoOverview => s.cmd_toggle_repo_overview,
            Self::ToggleSplitPane => s.cmd_toggle_split_pane,
            Self::ToggleSidebar => s.cmd_toggle_sidebar,
            Self::ToggleWorkspacePanel => s.cmd_toggle_workspace_panel,
            Self::CloseActiveTab => s.cmd_close_active_tab,
            Self::OpenSettings => s.cmd_open_settings,
            Self::ThemeDark => s.cmd_theme_dark,
            Self::ThemeLight => s.cmd_theme_light,
            Self::ThemeSystem => s.cmd_theme_system,
            Self::CycleThemePreset => s.cmd_cycle_theme_preset,
            Self::ToggleLocale => s.cmd_toggle_locale,
            Self::ZoomIn => s.cmd_zoom_in,
            Self::ZoomOut => s.cmd_zoom_out,
            Self::ZoomReset => s.cmd_zoom_reset,
            Self::SaveDocument => s.cmd_save_document,
            Self::ToggleMarkdownPreview => s.cmd_toggle_markdown_preview,
            Self::PrevDiffHunk => s.cmd_prev_diff_hunk,
            Self::NextDiffHunk => s.cmd_next_diff_hunk,
            Self::RefreshWorkspace => s.cmd_refresh_workspace,
            Self::ExportDiagnostics => s.cmd_export_diagnostics,
        }
    }

    /// Returns the bilingual search aliases/keywords for this command.
    pub fn aliases(self) -> &'static str {
        self.descriptor().aliases
    }

    /// Returns the platform-aware keyboard shortcut hint for the current OS, if bound.
    pub fn shortcut_hint(self) -> Option<String> {
        match self {
            Self::QuickOpen => Some(fmt_shortcut("P")),
            Self::WorkspaceSearch => Some(fmt_shortcut("Shift+F")),
            Self::ToggleGitGraph => Some(fmt_shortcut("G")),
            Self::ToggleSplitPane => Some(fmt_shortcut("\\")),
            Self::ToggleSidebar => Some(fmt_shortcut("B")),
            Self::CloseActiveTab => Some(fmt_shortcut("W")),
            Self::OpenSettings => Some(fmt_shortcut(",")),
            Self::ZoomIn => Some(fmt_shortcut("+")),
            Self::ZoomOut => Some(fmt_shortcut("-")),
            Self::ZoomReset => Some(fmt_shortcut("0")),
            Self::SaveDocument => Some(fmt_shortcut("S")),
            Self::ToggleMarkdownPreview => Some(fmt_shortcut("Shift+V")),
            Self::PrevDiffHunk => Some(format!("{ALT_KEY}↑")),
            Self::NextDiffHunk => Some(format!("{ALT_KEY}↓")),
            Self::ToggleRepoOverview
            | Self::ToggleWorkspacePanel
            | Self::ThemeDark
            | Self::ThemeLight
            | Self::ThemeSystem
            | Self::CycleThemePreset
            | Self::ToggleLocale
            | Self::RefreshWorkspace
            | Self::ExportDiagnostics => None,
        }
    }

    /// Returns the keyboard shortcut hint for an explicit platform (`is_macos`).
    pub fn shortcut_hint_for_platform(self, is_macos: bool) -> Option<String> {
        let alt = if is_macos { "⌥" } else { "Alt+" };
        match self {
            Self::QuickOpen => Some(fmt_shortcut_for_platform("P", is_macos)),
            Self::WorkspaceSearch => Some(fmt_shortcut_for_platform("Shift+F", is_macos)),
            Self::ToggleGitGraph => Some(fmt_shortcut_for_platform("G", is_macos)),
            Self::ToggleSplitPane => Some(fmt_shortcut_for_platform("\\", is_macos)),
            Self::ToggleSidebar => Some(fmt_shortcut_for_platform("B", is_macos)),
            Self::CloseActiveTab => Some(fmt_shortcut_for_platform("W", is_macos)),
            Self::OpenSettings => Some(fmt_shortcut_for_platform(",", is_macos)),
            Self::ZoomIn => Some(fmt_shortcut_for_platform("+", is_macos)),
            Self::ZoomOut => Some(fmt_shortcut_for_platform("-", is_macos)),
            Self::ZoomReset => Some(fmt_shortcut_for_platform("0", is_macos)),
            Self::SaveDocument => Some(fmt_shortcut_for_platform("S", is_macos)),
            Self::ToggleMarkdownPreview => Some(fmt_shortcut_for_platform("Shift+V", is_macos)),
            Self::PrevDiffHunk => Some(format!("{alt}↑")),
            Self::NextDiffHunk => Some(format!("{alt}↓")),
            Self::ToggleRepoOverview
            | Self::ToggleWorkspacePanel
            | Self::ThemeDark
            | Self::ThemeLight
            | Self::ThemeSystem
            | Self::CycleThemePreset
            | Self::ToggleLocale
            | Self::RefreshWorkspace
            | Self::ExportDiagnostics => None,
        }
    }

    /// Evaluates whether this command is currently executable under `flags`.
    pub const fn is_enabled(self, flags: &CommandContextFlags) -> bool {
        match self {
            Self::QuickOpen | Self::WorkspaceSearch | Self::RefreshWorkspace => {
                flags.has_active_workspace
            }
            Self::ToggleGitGraph => {
                flags.has_active_git_graph || (flags.has_active_workspace && flags.repo_count > 0)
            }
            Self::ToggleRepoOverview => flags.has_active_workspace && flags.repo_count > 0,
            Self::CloseActiveTab => flags.has_active_document || flags.has_active_git_graph,
            Self::SaveDocument => flags.has_active_document,
            Self::ToggleMarkdownPreview => {
                flags.has_active_document && flags.active_document_is_markdown
            }
            Self::PrevDiffHunk | Self::NextDiffHunk => flags.has_active_git_graph,
            Self::ToggleSplitPane
            | Self::ToggleSidebar
            | Self::ToggleWorkspacePanel
            | Self::OpenSettings
            | Self::ThemeDark
            | Self::ThemeLight
            | Self::ThemeSystem
            | Self::CycleThemePreset
            | Self::ToggleLocale
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::ZoomReset
            | Self::ExportDiagnostics => true,
        }
    }
}

/// Ranked command match produced by [`filter_commands`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandMatch {
    pub id: CommandId,
    pub category: CommandCategory,
    pub enabled: bool,
    pub score: u32,
    /// UTF-8 byte ranges within `id.label(locale)` to emphasize in the UI.
    pub title_highlight_ranges: Vec<Range<usize>>,
}

const fn other_locale(locale: UiLocale) -> UiLocale {
    match locale {
        UiLocale::ZhCn => UiLocale::EnUs,
        UiLocale::EnUs => UiLocale::ZhCn,
    }
}

fn synthetic_indexed_file(registry_idx: usize, haystack: String) -> IndexedFile {
    IndexedFile {
        path: PathBuf::new(),
        rel_path: haystack,
        file_name: registry_idx.to_string(),
        repo_id: None,
    }
}

/// Fuzzy-filters and ranks all registered commands against `query` using `nucleo-matcher`
/// (via `gitvein_search::fuzzy_search_files`, consistent with `QuickOpenModal`).
///
/// Matches across the active locale's title & category, the alternate locale's title & category,
/// and bilingual keyword aliases so queries in either English or Chinese always work.
pub fn filter_commands(
    query: &str,
    locale: UiLocale,
    flags: &CommandContextFlags,
) -> Vec<CommandMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return CommandId::REGISTRY
            .iter()
            .map(|desc| CommandMatch {
                id: desc.id,
                category: desc.category,
                enabled: desc.id.is_enabled(flags),
                score: 0,
                title_highlight_ranges: Vec::new(),
            })
            .collect();
    }

    let alt_locale = other_locale(locale);
    let count = CommandId::REGISTRY.len();

    let mut title_candidates = Vec::with_capacity(count);
    let mut cat_title_candidates = Vec::with_capacity(count);
    let mut alt_cat_title_candidates = Vec::with_capacity(count);
    let mut full_candidates = Vec::with_capacity(count);

    for (idx, desc) in CommandId::REGISTRY.iter().enumerate() {
        let active_title = desc.id.label(locale);
        let active_cat = desc.category.label(locale);
        let alt_title = desc.id.label(alt_locale);
        let alt_cat = desc.category.label(alt_locale);

        title_candidates.push(synthetic_indexed_file(idx, active_title.to_string()));
        cat_title_candidates.push(synthetic_indexed_file(
            idx,
            format!("{active_cat}: {active_title}"),
        ));
        alt_cat_title_candidates.push(synthetic_indexed_file(
            idx,
            format!("{alt_cat}: {alt_title}"),
        ));
        full_candidates.push(synthetic_indexed_file(
            idx,
            format!(
                "{active_cat} {active_title} {alt_cat} {alt_title} {}",
                desc.aliases
            ),
        ));
    }

    // Score across specificity tiers so direct title/category hits outrank alias-only hits.
    let mut best_scores: Vec<Option<u32>> = vec![None; count];

    let apply_tier = |candidates: &[IndexedFile], bonus: u32, scores: &mut [Option<u32>]| {
        for hit in fuzzy_search_files(candidates, trimmed, count) {
            if let Ok(idx) = hit.file.file_name.parse::<usize>() {
                if idx < scores.len() {
                    let weighted = hit.score.saturating_add(bonus);
                    scores[idx] = Some(scores[idx].map_or(weighted, |prev| prev.max(weighted)));
                }
            }
        }
    };

    apply_tier(&title_candidates, 20_000, &mut best_scores);
    apply_tier(&cat_title_candidates, 12_000, &mut best_scores);
    apply_tier(&alt_cat_title_candidates, 8_000, &mut best_scores);
    apply_tier(&full_candidates, 0, &mut best_scores);

    let mut ranked: Vec<(usize, CommandMatch)> = best_scores
        .into_iter()
        .enumerate()
        .filter_map(|(idx, maybe_score)| {
            let score = maybe_score?;
            let desc = &CommandId::REGISTRY[idx];
            let active_title = desc.id.label(locale);
            Some((
                idx,
                CommandMatch {
                    id: desc.id,
                    category: desc.category,
                    enabled: desc.id.is_enabled(flags),
                    score,
                    title_highlight_ranges: compute_highlight_ranges(active_title, trimmed),
                },
            ))
        })
        .collect();

    ranked.sort_by(|(idx_a, a), (idx_b, b)| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.enabled.cmp(&a.enabled))
            .then_with(|| idx_a.cmp(idx_b))
    });

    ranked.into_iter().map(|(_, m)| m).collect()
}

/// Computes merged, UTF-8 char-boundary-safe byte ranges in `text` matching whitespace-separated
/// tokens of `query` (prefers contiguous case-insensitive substrings, falls back to subsequence).
pub fn compute_highlight_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    if text.is_empty() || query.trim().is_empty() {
        return Vec::new();
    }

    let text_chars: Vec<(usize, usize, String)> = text
        .char_indices()
        .map(|(start, ch)| (start, start + ch.len_utf8(), ch.to_lowercase().to_string()))
        .collect();

    let mut ranges: Vec<Range<usize>> = Vec::new();

    for token in query.split_whitespace() {
        let token_chars: Vec<String> = token
            .chars()
            .map(|ch| ch.to_lowercase().to_string())
            .collect();
        if token_chars.is_empty() || token_chars.len() > text_chars.len() {
            continue;
        }

        // 1) Prefer contiguous case-insensitive match.
        let mut found_contiguous = false;
        for start_i in 0..=(text_chars.len() - token_chars.len()) {
            let matched = token_chars
                .iter()
                .enumerate()
                .all(|(offset, t)| text_chars[start_i + offset].2 == *t);
            if matched {
                let byte_start = text_chars[start_i].0;
                let byte_end = text_chars[start_i + token_chars.len() - 1].1;
                ranges.push(byte_start..byte_end);
                found_contiguous = true;
                break;
            }
        }

        // 2) Fallback: greedy subsequence match within `text`.
        if !found_contiguous {
            let mut subseq = Vec::with_capacity(token_chars.len());
            let mut cursor = 0usize;
            for t in &token_chars {
                let mut hit = None;
                while cursor < text_chars.len() {
                    if text_chars[cursor].2 == *t {
                        hit = Some(text_chars[cursor].0..text_chars[cursor].1);
                        cursor += 1;
                        break;
                    }
                    cursor += 1;
                }
                if let Some(r) = hit {
                    subseq.push(r);
                } else {
                    subseq.clear();
                    break;
                }
            }
            ranges.extend(subseq);
        }
    }

    if ranges.is_empty() {
        return ranges;
    }

    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if r.start >= r.end
            || r.end > text.len()
            || !text.is_char_boundary(r.start)
            || !text.is_char_boundary(r.end)
        {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if r.start <= last.end {
                last.end = last.end.max(r.end);
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

/// Returns the first enabled match index, if any.
pub fn first_enabled_index(matches: &[CommandMatch]) -> Option<usize> {
    matches.iter().position(|m| m.enabled)
}

/// Moves the keyboard selection by `delta` (`+1` down / `-1` up), wrapping around and skipping
/// disabled commands. Returns `None` when no enabled command exists in `matches`.
pub fn step_selection(
    matches: &[CommandMatch],
    current: Option<usize>,
    delta: isize,
) -> Option<usize> {
    let len = matches.len();
    if len == 0 || !matches.iter().any(|m| m.enabled) {
        return None;
    }

    if delta == 0 {
        return current
            .filter(|&idx| idx < len && matches[idx].enabled)
            .or_else(|| first_enabled_index(matches));
    }

    let step: isize = if delta > 0 { 1 } else { -1 };
    let mut idx = match current {
        Some(i) if i < len => i as isize,
        _ => {
            return if delta > 0 {
                first_enabled_index(matches)
            } else {
                matches.iter().rposition(|m| m.enabled)
            };
        }
    };

    let len_isize = len as isize;
    for _ in 0..len {
        idx = (idx + step).rem_euclid(len_isize);
        let candidate = idx as usize;
        if matches[candidate].enabled {
            return Some(candidate);
        }
    }

    None
}

/// Resolves the executable [`CommandId`] at `selected`, returning `None` if absent or disabled.
pub fn resolve_selected_command(
    matches: &[CommandMatch],
    selected: Option<usize>,
) -> Option<CommandId> {
    let idx = selected?;
    let hit = matches.get(idx)?;
    hit.enabled.then_some(hit.id)
}

/// Events emitted by [`CommandPaletteModal`] back to `WorkbenchWindow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPaletteEvent {
    Execute(CommandId),
    Dismiss,
}

/// Single-instance modal Command Palette (`Ctrl+Shift+P` / `⌘⇧P`).
pub struct CommandPaletteModal {
    flags: CommandContextFlags,
    query: String,
    matches: Vec<CommandMatch>,
    selected_idx: Option<usize>,
    input: Entity<InputState>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CommandPaletteEvent> for CommandPaletteModal {}

impl CommandPaletteModal {
    pub fn new(
        appearance: AppearanceSettings,
        flags: CommandContextFlags,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let locale = appearance.locale;
        let s = strings(locale);

        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s.search.command_palette_placeholder)
        });
        input.update(cx, |inp, cx| inp.focus(window, cx));

        let matches = filter_commands("", locale, &flags);
        let selected_idx = first_enabled_index(&matches);

        let sub = cx.subscribe_in(&input, window, |this, inp, ev, _window, cx| match ev {
            InputEvent::Change => {
                let q = inp.read(cx).value().to_string();
                this.apply_query(q, cx);
            }
            InputEvent::PressEnter { .. } => {
                this.execute_selected(cx);
            }
            _ => {}
        });

        Self {
            flags,
            query: String::new(),
            matches,
            selected_idx,
            input,
            appearance,
            colors,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![sub],
        }
    }

    /// Updates live workbench context flags and refreshes command availability while preserving
    /// selection when possible.
    pub fn update_flags(&mut self, flags: CommandContextFlags, cx: &mut Context<Self>) {
        if self.flags == flags {
            return;
        }
        let prev_selected_id = resolve_selected_command(&self.matches, self.selected_idx);
        self.flags = flags;
        self.matches = filter_commands(&self.query, self.appearance.locale, &self.flags);
        self.selected_idx = prev_selected_id
            .and_then(|id| self.matches.iter().position(|m| m.id == id && m.enabled))
            .or_else(|| first_enabled_index(&self.matches));
        cx.notify();
    }

    /// Updates theme colors, scaling, and active locale.
    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        let locale_changed = self.appearance.locale != appearance.locale;
        self.colors = appearance.colors;
        self.appearance = appearance;
        if locale_changed {
            let prev_selected_id = resolve_selected_command(&self.matches, self.selected_idx);
            self.matches = filter_commands(&self.query, self.appearance.locale, &self.flags);
            self.selected_idx = prev_selected_id
                .and_then(|id| self.matches.iter().position(|m| m.id == id && m.enabled))
                .or_else(|| first_enabled_index(&self.matches));
        }
        cx.notify();
    }

    /// Focuses the palette search input.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |inp, cx| inp.focus(window, cx));
    }

    /// Moves keyboard selection by `delta` (`+1` / `-1`), skipping disabled items with wraparound.
    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next = step_selection(&self.matches, self.selected_idx, delta);
        if next != self.selected_idx {
            self.selected_idx = next;
            if let Some(idx) = self.selected_idx {
                self.scroll_handle.scroll_to_item(idx);
            }
            cx.notify();
        }
    }

    /// Emits [`CommandPaletteEvent::Execute`] for the currently selected enabled command.
    pub fn execute_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = resolve_selected_command(&self.matches, self.selected_idx) {
            cx.emit(CommandPaletteEvent::Execute(id));
        }
    }

    fn apply_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.matches = filter_commands(&self.query, self.appearance.locale, &self.flags);
        self.selected_idx = first_enabled_index(&self.matches);
        if let Some(idx) = self.selected_idx {
            self.scroll_handle.scroll_to_item(idx);
        }
        cx.notify();
    }
}

fn render_highlighted_title(
    title: &str,
    ranges: &[Range<usize>],
    base_color: gpui::Hsla,
    highlight_color: gpui::Hsla,
) -> gpui::Div {
    if ranges.is_empty() {
        return div()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .text_color(base_color)
            .child(title.to_string());
    }

    let mut container = div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .text_color(base_color);

    let mut cursor = 0usize;
    for r in ranges {
        if r.start > cursor && title.is_char_boundary(cursor) && title.is_char_boundary(r.start) {
            container = container.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title[cursor..r.start].to_string()),
            );
        }
        if r.end > r.start && title.is_char_boundary(r.start) && title.is_char_boundary(r.end) {
            container = container.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(highlight_color)
                    .child(title[r.start..r.end].to_string()),
            );
        }
        cursor = r.end;
    }

    if cursor < title.len() && title.is_char_boundary(cursor) {
        container = container.child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(title[cursor..].to_string()),
        );
    }

    container
}

impl Render for CommandPaletteModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let total = self.matches.len();
        let enabled_count = self.matches.iter().filter(|m| m.enabled).count();
        let selected_idx = self.selected_idx;
        let palette_badge = fmt_shortcut("Shift+P");

        let count_label = if total == 0 {
            s.search.command_palette_empty.to_string()
        } else if enabled_count == total {
            match locale {
                UiLocale::ZhCn => format!("{total} 条命令"),
                UiLocale::EnUs => format!("{total} commands"),
            }
        } else {
            match locale {
                UiLocale::ZhCn => format!("{enabled_count}/{total} 可用"),
                UiLocale::EnUs => format!("{enabled_count}/{total} available"),
            }
        };

        let list_body = if self.matches.is_empty() {
            div()
                .id("command-palette-empty")
                .py_6()
                .px_4()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(rgb(c.muted_foreground))
                .child(s.search.command_palette_empty)
                .into_any_element()
        } else {
            div()
                .id("command-palette-list")
                .track_scroll(&self.scroll_handle)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_1p5()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(self.matches.iter().enumerate().map(|(i, m)| {
                    let is_sel = m.enabled && selected_idx == Some(i);
                    let cmd_id = m.id;
                    let enabled = m.enabled;
                    let title = cmd_id.label(locale);
                    let category = m.category.label(locale);
                    let shortcut = cmd_id.shortcut_hint();

                    let title_color = if enabled {
                        rgb(c.foreground).into()
                    } else {
                        GitVeinColors::with_alpha(c.muted_foreground, 0.72)
                    };
                    let highlight_color = if enabled {
                        rgb(c.primary).into()
                    } else {
                        GitVeinColors::with_alpha(c.muted_foreground, 0.85)
                    };
                    let pill_bg = if is_sel {
                        GitVeinColors::with_alpha(c.primary, 0.22)
                    } else if enabled {
                        rgb(c.secondary).into()
                    } else {
                        GitVeinColors::with_alpha(c.secondary, 0.55)
                    };
                    let pill_fg = if is_sel {
                        rgb(c.primary).into()
                    } else if enabled {
                        rgb(c.muted_foreground).into()
                    } else {
                        GitVeinColors::with_alpha(c.muted_foreground, 0.65)
                    };

                    let mut row = div()
                        .id(("cmd-palette-item", i))
                        .px_2()
                        .py_1p5()
                        .text_size(rems(0.8125))
                        .rounded(px(4.0))
                        .bg(if is_sel {
                            GitVeinColors::with_alpha(c.primary, 0.18)
                        } else {
                            gpui::transparent_black()
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs();

                    if enabled {
                        row = row
                            .cursor_pointer()
                            .hover(move |st| {
                                if !is_sel {
                                    st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                } else {
                                    st
                                }
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(CommandPaletteEvent::Execute(cmd_id));
                            }));
                    }

                    let mut right_meta = div().flex().items_center().gap_1p5().flex_shrink_0();
                    if !enabled {
                        right_meta = right_meta.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(3.0))
                                .bg(GitVeinColors::with_alpha(c.border, 0.45))
                                .text_color(GitVeinColors::with_alpha(c.muted_foreground, 0.78))
                                .child(s.search.command_palette_unavailable),
                        );
                    }
                    if let Some(hint) = shortcut {
                        right_meta = right_meta.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(3.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(if enabled {
                                    rgb(c.border).into()
                                } else {
                                    GitVeinColors::with_alpha(c.border, 0.55)
                                })
                                .text_color(if enabled {
                                    rgb(c.muted_foreground).into()
                                } else {
                                    GitVeinColors::with_alpha(c.muted_foreground, 0.55)
                                })
                                .child(hint),
                        );
                    }

                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(pill_bg)
                                    .text_color(pill_fg)
                                    .font_weight(FontWeight::MEDIUM)
                                    .flex_shrink_0()
                                    .child(category),
                            )
                            .child(render_highlighted_title(
                                title,
                                &m.title_highlight_ranges,
                                title_color,
                                highlight_color,
                            )),
                    )
                    .child(right_meta)
                }))
                .into_any_element()
        };

        div()
            .id("command-palette-backdrop")
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.72))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.0))
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(CommandPaletteEvent::Dismiss)),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "down" => {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "up" => {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "escape" => {
                        cx.emit(CommandPaletteEvent::Dismiss);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("command-palette-card")
                    .w(px(self.appearance.scale(640.0)))
                    .max_w(gpui::relative(0.92))
                    .max_h(gpui::relative(0.80))
                    .rounded(px(8.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p_2p5()
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.primary))
                                    .text_color(rgb(c.primary_foreground))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .flex_shrink_0()
                                    .child(palette_badge),
                            )
                            .child(div().flex_1().child(Input::new(&self.input).small()))
                            .child(
                                div()
                                    .id("command-palette-esc")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(CommandPaletteEvent::Dismiss);
                                    }))
                                    .child("ESC"),
                            ),
                    )
                    .child(list_body)
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(c.muted_foreground))
                            .child(s.search.command_palette_footer_hint)
                            .child(count_label),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn full_flags() -> CommandContextFlags {
        CommandContextFlags {
            has_active_document: true,
            active_document_is_markdown: true,
            has_active_git_graph: true,
            has_active_workspace: true,
            repo_count: 2,
        }
    }

    #[test]
    fn every_command_id_has_unique_registry_entry_and_bilingual_labels() {
        assert_eq!(CommandId::ALL.len(), CommandId::REGISTRY.len());

        let mut seen = HashSet::new();
        for &id in CommandId::ALL {
            assert!(seen.insert(id), "duplicate CommandId in ALL: {id:?}");
            assert_eq!(id.descriptor().id, id);
            assert!(
                !id.aliases().trim().is_empty(),
                "command {id:?} has empty aliases"
            );

            for locale in UiLocale::ALL {
                let title = id.label(locale);
                let cat = id.category_label(locale);
                assert!(
                    !title.trim().is_empty(),
                    "command {id:?} has empty title in {locale:?}"
                );
                assert!(
                    !cat.trim().is_empty(),
                    "command {id:?} has empty category in {locale:?}"
                );
            }

            // ZhCn and EnUs command labels should be distinct localized strings.
            assert_ne!(
                id.label(UiLocale::ZhCn),
                id.label(UiLocale::EnUs),
                "command {id:?} should have distinct zh-CN and en-US titles"
            );
        }
    }

    #[test]
    fn platform_shortcuts_format_cleanly_for_macos_and_non_macos() {
        assert_eq!(
            CommandId::QuickOpen
                .shortcut_hint_for_platform(true)
                .as_deref(),
            Some("⌘P")
        );
        assert_eq!(
            CommandId::QuickOpen
                .shortcut_hint_for_platform(false)
                .as_deref(),
            Some("Ctrl+P")
        );
        assert_eq!(
            CommandId::WorkspaceSearch
                .shortcut_hint_for_platform(true)
                .as_deref(),
            Some("⌘⇧F")
        );
        assert_eq!(
            CommandId::WorkspaceSearch
                .shortcut_hint_for_platform(false)
                .as_deref(),
            Some("Ctrl+Shift+F")
        );
        assert_eq!(
            CommandId::PrevDiffHunk
                .shortcut_hint_for_platform(true)
                .as_deref(),
            Some("⌥↑")
        );
        assert_eq!(
            CommandId::NextDiffHunk
                .shortcut_hint_for_platform(false)
                .as_deref(),
            Some("Alt+↓")
        );
        assert_eq!(CommandId::ThemeDark.shortcut_hint_for_platform(true), None);
    }

    #[test]
    fn fuzzy_search_ranks_english_chinese_and_category_queries() {
        let flags = full_flags();

        // Empty query returns every command in canonical registry order.
        let all = filter_commands("", UiLocale::EnUs, &flags);
        assert_eq!(all.len(), CommandId::ALL.len());
        assert_eq!(all[0].id, CommandId::QuickOpen);
        assert_eq!(all.last().unwrap().id, CommandId::ExportDiagnostics);

        // English title query in EnUs ranks exact/direct match first.
        let dark_hits = filter_commands("Dark Theme", UiLocale::EnUs, &flags);
        assert!(!dark_hits.is_empty());
        assert_eq!(dark_hits[0].id, CommandId::ThemeDark);
        assert!(!dark_hits[0].title_highlight_ranges.is_empty());

        // Chinese query works in ZhCn locale.
        let zh_hits = filter_commands("多仓总览", UiLocale::ZhCn, &flags);
        assert!(!zh_hits.is_empty());
        assert_eq!(zh_hits[0].id, CommandId::ToggleRepoOverview);
        assert!(!zh_hits[0].title_highlight_ranges.is_empty());

        // Cross-language search: Chinese query works even when UI locale is EnUs.
        let cross_zh = filter_commands("诊断报告", UiLocale::EnUs, &flags);
        assert!(!cross_zh.is_empty());
        assert_eq!(cross_zh[0].id, CommandId::ExportDiagnostics);

        // Cross-language search: English query works even when UI locale is ZhCn.
        let cross_en = filter_commands("markdown preview", UiLocale::ZhCn, &flags);
        assert!(!cross_en.is_empty());
        assert_eq!(cross_en[0].id, CommandId::ToggleMarkdownPreview);

        // Category query surfaces commands in that category.
        let zoom_hits = filter_commands("Zoom", UiLocale::EnUs, &flags);
        assert!(zoom_hits.len() >= 3);
        let top_three: HashSet<CommandId> = zoom_hits.iter().take(3).map(|m| m.id).collect();
        assert!(top_three.contains(&CommandId::ZoomIn));
        assert!(top_three.contains(&CommandId::ZoomOut));
        assert!(top_three.contains(&CommandId::ZoomReset));

        // Chinese category + keyword query.
        let diff_hits = filter_commands("差异 上一处", UiLocale::ZhCn, &flags);
        assert!(!diff_hits.is_empty());
        assert_eq!(diff_hits[0].id, CommandId::PrevDiffHunk);

        // Unmatched query returns empty list.
        let none = filter_commands("zzzz_nonexistent_cmd_999", UiLocale::EnUs, &flags);
        assert!(none.is_empty());
    }

    #[test]
    fn context_flags_control_command_availability() {
        let empty = CommandContextFlags::default();

        // Contextual commands are disabled with default/empty flags.
        assert!(!CommandId::QuickOpen.is_enabled(&empty));
        assert!(!CommandId::WorkspaceSearch.is_enabled(&empty));
        assert!(!CommandId::ToggleGitGraph.is_enabled(&empty));
        assert!(!CommandId::ToggleRepoOverview.is_enabled(&empty));
        assert!(!CommandId::CloseActiveTab.is_enabled(&empty));
        assert!(!CommandId::SaveDocument.is_enabled(&empty));
        assert!(!CommandId::ToggleMarkdownPreview.is_enabled(&empty));
        assert!(!CommandId::PrevDiffHunk.is_enabled(&empty));
        assert!(!CommandId::NextDiffHunk.is_enabled(&empty));
        assert!(!CommandId::RefreshWorkspace.is_enabled(&empty));

        // Global commands stay enabled even without an active workspace or tab.
        assert!(CommandId::ToggleSidebar.is_enabled(&empty));
        assert!(CommandId::ToggleWorkspacePanel.is_enabled(&empty));
        assert!(CommandId::ToggleSplitPane.is_enabled(&empty));
        assert!(CommandId::OpenSettings.is_enabled(&empty));
        assert!(CommandId::ThemeDark.is_enabled(&empty));
        assert!(CommandId::ThemeLight.is_enabled(&empty));
        assert!(CommandId::ThemeSystem.is_enabled(&empty));
        assert!(CommandId::CycleThemePreset.is_enabled(&empty));
        assert!(CommandId::ToggleLocale.is_enabled(&empty));
        assert!(CommandId::ZoomIn.is_enabled(&empty));
        assert!(CommandId::ZoomOut.is_enabled(&empty));
        assert!(CommandId::ZoomReset.is_enabled(&empty));
        assert!(CommandId::ExportDiagnostics.is_enabled(&empty));

        // Workspace without git repos enables workspace file actions, not repo-only actions.
        let ws_no_repo = CommandContextFlags {
            has_active_workspace: true,
            repo_count: 0,
            ..Default::default()
        };
        assert!(CommandId::QuickOpen.is_enabled(&ws_no_repo));
        assert!(CommandId::WorkspaceSearch.is_enabled(&ws_no_repo));
        assert!(CommandId::RefreshWorkspace.is_enabled(&ws_no_repo));
        assert!(!CommandId::ToggleGitGraph.is_enabled(&ws_no_repo));
        assert!(!CommandId::ToggleRepoOverview.is_enabled(&ws_no_repo));

        // Non-markdown document enables Save & CloseActiveTab, but not Markdown preview.
        let rust_doc = CommandContextFlags {
            has_active_document: true,
            active_document_is_markdown: false,
            ..ws_no_repo
        };
        assert!(CommandId::SaveDocument.is_enabled(&rust_doc));
        assert!(CommandId::CloseActiveTab.is_enabled(&rust_doc));
        assert!(!CommandId::ToggleMarkdownPreview.is_enabled(&rust_doc));

        // Markdown document enables ToggleMarkdownPreview.
        let md_doc = CommandContextFlags {
            active_document_is_markdown: true,
            ..rust_doc
        };
        assert!(CommandId::ToggleMarkdownPreview.is_enabled(&md_doc));

        // Active Git Graph enables Diff hunk navigation and CloseActiveTab.
        let graph_flags = CommandContextFlags {
            has_active_git_graph: true,
            has_active_workspace: true,
            repo_count: 1,
            ..Default::default()
        };
        assert!(CommandId::PrevDiffHunk.is_enabled(&graph_flags));
        assert!(CommandId::NextDiffHunk.is_enabled(&graph_flags));
        assert!(CommandId::ToggleGitGraph.is_enabled(&graph_flags));
        assert!(CommandId::ToggleRepoOverview.is_enabled(&graph_flags));
        assert!(CommandId::CloseActiveTab.is_enabled(&graph_flags));
    }

    #[test]
    fn keyboard_selection_navigation_skips_disabled_and_wraps_around() {
        let flags = CommandContextFlags::default();
        let all = filter_commands("", UiLocale::EnUs, &flags);

        // First two entries (QuickOpen, WorkspaceSearch) are disabled without a workspace;
        // initial selection must skip directly to the first enabled entry (ToggleSplitPane).
        let first = first_enabled_index(&all);
        assert!(first.is_some());
        let first_idx = first.unwrap();
        assert!(all[first_idx].enabled);
        assert_eq!(all[first_idx].id, CommandId::ToggleSplitPane);

        // Stepping backward from first enabled wraps around to the last enabled item (ExportDiagnostics).
        let wrapped_back = step_selection(&all, Some(first_idx), -1);
        assert_eq!(
            resolve_selected_command(&all, wrapped_back),
            Some(CommandId::ExportDiagnostics)
        );

        // Stepping forward from the last enabled item wraps right back to the first enabled item.
        let wrapped_fwd = step_selection(&all, wrapped_back, 1);
        assert_eq!(wrapped_fwd, Some(first_idx));

        // Every single step in a full forward cycle lands on an enabled item.
        let enabled_total = all.iter().filter(|m| m.enabled).count();
        let mut cursor = Some(first_idx);
        let mut visited = HashSet::new();
        for _ in 0..enabled_total {
            let idx = cursor.expect("selection should remain valid");
            assert!(all[idx].enabled, "step_selection landed on disabled item");
            visited.insert(idx);
            cursor = step_selection(&all, cursor, 1);
        }
        assert_eq!(visited.len(), enabled_total);
        assert_eq!(cursor, Some(first_idx));

        // When all matching items are disabled, selection & execution resolve to None.
        let disabled_only = filter_commands("Markdown Preview", UiLocale::EnUs, &flags);
        assert!(!disabled_only.is_empty());
        assert!(disabled_only.iter().all(|m| !m.enabled));
        assert_eq!(first_enabled_index(&disabled_only), None);
        assert_eq!(step_selection(&disabled_only, None, 1), None);
        assert_eq!(step_selection(&disabled_only, Some(0), -1), None);
        assert_eq!(resolve_selected_command(&disabled_only, Some(0)), None);
    }

    #[test]
    fn highlight_ranges_preserve_utf8_boundaries_for_cjk_and_ascii() {
        let zh = "切换 Markdown 预览";
        let ranges = compute_highlight_ranges(zh, "md 预览");
        assert!(!ranges.is_empty());
        for r in &ranges {
            assert!(zh.is_char_boundary(r.start));
            assert!(zh.is_char_boundary(r.end));
            assert!(r.start < r.end);
        }

        let en = "Toggle Git Graph";
        let en_ranges = compute_highlight_ranges(en, "git");
        assert_eq!(en_ranges, vec![7..10]);
        assert_eq!(&en[en_ranges[0].clone()], "Git");
    }
}
