//! Lightweight UI localization (`ZhCn` / `EnUs`) and platform-aware shortcut formatting.

/// Active UI locale for GitVein's interface strings (aliased directly to `gitvein_config::Locale`).
pub use gitvein_config::Locale as UiLocale;

/// Primary command modifier label for the current platform (`"⌘"` on macOS, `"Ctrl+"` elsewhere).
pub const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};

/// Secondary option/alt modifier label for the current platform.
pub const ALT_KEY: &str = if cfg!(target_os = "macos") {
    "⌥"
} else {
    "Alt+"
};

/// Shift modifier label for the current platform.
pub const SHIFT_KEY: &str = if cfg!(target_os = "macos") {
    "⇧"
} else {
    "Shift+"
};

/// Formats a primary-modifier keyboard shortcut for the current platform.
///
/// Examples:
/// - `shortcut("S")` -> `"⌘S"` on macOS, `"Ctrl+S"` on Linux/Windows
/// - `shortcut("P")` -> `"⌘P"` on macOS, `"Ctrl+P"` on Linux/Windows
/// - `shortcut("Shift+F")` -> `"⌘⇧F"` on macOS, `"Ctrl+Shift+F"` on Linux/Windows
/// - `shortcut("Alt+F")` -> `"⌘⌥F"` on macOS, `"Ctrl+Alt+F"` on Linux/Windows
pub fn shortcut(keys: &str) -> String {
    fmt_shortcut(keys)
}

/// Formats a primary-modifier keyboard shortcut for the current platform.
pub fn fmt_shortcut(keys: &str) -> String {
    fmt_shortcut_for_platform(keys, cfg!(target_os = "macos"))
}

/// Formats a primary-modifier keyboard shortcut for an explicit platform (`is_macos`).
pub fn fmt_shortcut_for_platform(keys: &str, is_macos: bool) -> String {
    let mut rest = keys.trim();
    let mut has_shift = false;
    let mut has_alt = false;

    loop {
        if let Some(next) = rest
            .strip_prefix("Shift+")
            .or_else(|| rest.strip_prefix("shift+"))
        {
            has_shift = true;
            rest = next;
        } else if let Some(next) = rest
            .strip_prefix("Alt+")
            .or_else(|| rest.strip_prefix("alt+"))
        {
            has_alt = true;
            rest = next;
        } else {
            break;
        }
    }

    if is_macos {
        let mut out = String::from("⌘");
        if has_alt {
            out.push('⌥');
        }
        if has_shift {
            out.push('⇧');
        }
        out.push_str(rest);
        out
    } else {
        let mut out = String::from("Ctrl+");
        if has_shift {
            out.push_str("Shift+");
        }
        if has_alt {
            out.push_str("Alt+");
        }
        out.push_str(rest);
        out
    }
}

/// Titlebar UI strings.
#[derive(Debug, Clone, Copy)]
pub struct TitlebarStrings {
    pub app_name: &'static str,
    pub toggle_sidebar: &'static str,
    pub toggle_graph: &'static str,
    pub toggle_split: &'static str,
    pub quick_open: &'static str,
    pub content_search: &'static str,
    pub settings: &'static str,
    pub switch_theme: &'static str,
    pub add_workspace: &'static str,
}

/// Sidebar & workspace explorer UI strings.
#[derive(Debug, Clone, Copy)]
pub struct SidebarStrings {
    pub explorer: &'static str,
    pub search_files: &'static str,
    pub refresh_workspace: &'static str,
    pub no_workspaces_hint: &'static str,
    pub open_settings_or_add: &'static str,
    pub edit_config_toml: &'static str,
    pub empty_workbench_hint: &'static str,
    pub open_git_graph: &'static str,
    pub open_in_split: &'static str,
}

/// Settings center UI strings.
#[derive(Debug, Clone, Copy)]
pub struct SettingsStrings {
    pub title: &'static str,
    pub live_autosave_hint: &'static str,
    pub edit_config_toml: &'static str,
    pub config_file_prefix: &'static str,
    pub done: &'static str,
    pub section_appearance: &'static str,
    pub section_workspaces: &'static str,
    pub section_discovery: &'static str,
    pub section_git: &'static str,
    pub section_advanced: &'static str,
    pub theme_mode_title: &'static str,
    pub theme_mode_desc: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub theme_system: &'static str,
    pub theme_presets_title: &'static str,
    pub theme_presets_desc: &'static str,
    pub scale_typography_title: &'static str,
    pub scale_typography_desc: &'static str,
    pub ui_scale_label: &'static str,
    pub reset_scale: &'static str,
    pub font_size_label: &'static str,
    pub font_size_desc: &'static str,
    pub density_label: &'static str,
    pub density_desc: &'static str,
    pub mono_font_label: &'static str,
    pub ui_font_label: &'static str,
    pub apply: &'static str,
    pub git_layout_title: &'static str,
    pub git_layout_desc: &'static str,
    pub diff_mode_label: &'static str,
    pub diff_side_by_side: &'static str,
    pub diff_inline: &'static str,
    pub inspector_pos_label: &'static str,
    pub inspector_bottom: &'static str,
    pub inspector_right: &'static str,
    pub add_folder: &'static str,
    pub import_code_workspace: &'static str,
    pub delete: &'static str,
    pub reload_from_disk: &'static str,
    pub reset_preferences: &'static str,
    pub open_in_editor: &'static str,
    pub symlink_target: &'static str,
    pub about_title: &'static str,
    pub about_desc: &'static str,
}

/// Git Graph view UI strings.
#[derive(Debug, Clone, Copy)]
pub struct GitGraphStrings {
    pub filter_placeholder: &'static str,
    pub all_branches: &'static str,
    pub col_graph: &'static str,
    pub col_description: &'static str,
    pub col_date: &'static str,
    pub col_author: &'static str,
    pub col_commit: &'static str,
    pub loading_graph: &'static str,
    pub no_matching_commits: &'static str,
    pub load_more: &'static str,
    pub parents_label: &'static str,
    pub read_only_review: &'static str,
    pub file_history: &'static str,
    pub open_to_edit: &'static str,
    pub loading_diff: &'static str,
    pub select_file_for_diff: &'static str,
    pub no_text_diff_changes: &'static str,
    pub uncommitted_changes: &'static str,
}

/// Document editor & Markdown preview UI strings.
#[derive(Debug, Clone, Copy)]
pub struct EditorStrings {
    pub basic_preview: &'static str,
    pub source_edit: &'static str,
    pub word_wrap: &'static str,
    pub find_replace: &'static str,
    pub save: &'static str,
    pub external_conflict_banner: &'static str,
    pub reload_discard_local: &'static str,
    pub ignore_keep_local: &'static str,
    pub truncated_readonly_preview: &'static str,
    pub unsaved_indicator: &'static str,
}

/// Content search & quick open UI strings.
#[derive(Debug, Clone, Copy)]
pub struct SearchStrings {
    pub content_search_title: &'static str,
    pub search_placeholder: &'static str,
    pub replace_placeholder: &'static str,
    pub include_placeholder: &'static str,
    pub exclude_placeholder: &'static str,
    pub toggle_replace: &'static str,
    pub back_to_tree: &'static str,
    pub replace_all: &'static str,
    pub searching_parallel: &'static str,
    pub search_empty_hint: &'static str,
    pub quick_open_placeholder: &'static str,
    pub quick_open_footer_hint: &'static str,
    pub no_results: &'static str,
}

/// Status bar UI strings.
#[derive(Debug, Clone, Copy)]
pub struct StatusbarStrings {
    pub readonly_engine: &'static str,
    pub watcher_degraded: &'static str,
    pub git_graph_readonly: &'static str,
    pub document_utf8: &'static str,
    pub ready: &'static str,
}

/// Save-prompt and confirmation dialog UI strings.
#[derive(Debug, Clone, Copy)]
pub struct DialogStrings {
    pub unsaved_title: &'static str,
    pub unsaved_message: &'static str,
    pub save_and_close: &'static str,
    pub discard_changes: &'static str,
    pub cancel: &'static str,
    pub confirm: &'static str,
}

/// Complete localized UI string catalog.
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub titlebar: TitlebarStrings,
    pub sidebar: SidebarStrings,
    pub settings: SettingsStrings,
    pub git_graph: GitGraphStrings,
    pub editor: EditorStrings,
    pub search: SearchStrings,
    pub statusbar: StatusbarStrings,
    pub dialog: DialogStrings,
}

static ZH_CN: Strings = Strings {
    titlebar: TitlebarStrings {
        app_name: "GitVein",
        toggle_sidebar: "切换侧边栏",
        toggle_graph: "切换 Git Graph",
        toggle_split: "切换分屏",
        quick_open: "快速打开文件",
        content_search: "全局内容搜索",
        settings: "设置中心",
        switch_theme: "切换明暗主题",
        add_workspace: "添加工作区",
    },
    sidebar: SidebarStrings {
        explorer: "资源管理器",
        search_files: "搜索工作区内容",
        refresh_workspace: "重新扫描工作区",
        no_workspaces_hint: "尚未配置工作区，点击左侧 + 或打开设置中心添加文件夹 / .code-workspace",
        open_settings_or_add: "打开设置 / 添加工作区",
        edit_config_toml: "编辑 config.toml",
        empty_workbench_hint: "点击左侧文件打开查看/编辑，或打开 Git Graph 查看提交图谱",
        open_git_graph: "打开 Git Graph",
        open_in_split: "右侧分屏打开",
    },
    settings: SettingsStrings {
        title: "设置中心",
        live_autosave_hint: "即时生效 · 自动保存",
        edit_config_toml: "编辑 config.toml",
        config_file_prefix: "配置文件：",
        done: "完成",
        section_appearance: "外观与主题",
        section_workspaces: "工作区管理",
        section_discovery: "扫描与排除",
        section_git: "Git 与性能",
        section_advanced: "高级与关于",
        theme_mode_title: "外观模式",
        theme_mode_desc: "选择暗色、亮色或自动跟随操作系统外观实时切换",
        theme_dark: "暗色 Dark",
        theme_light: "亮色 Light",
        theme_system: "跟随系统 System",
        theme_presets_title: "配色主题预设",
        theme_presets_desc: "每套主题均内置暗色与亮色两套高对比度调色板，同步驱动界面、编辑器与 Git Graph 泳道",
        scale_typography_title: "UI 缩放、字号与界面密度",
        scale_typography_desc: "UI 缩放等比缩放整窗界面与代码；代码字号独立控制编辑器、Diff 与 Markdown 基准大小",
        ui_scale_label: "全局 UI 缩放 (ui_scale)",
        reset_scale: "重置 100%",
        font_size_label: "代码 / Diff 基准字号 (font_size)",
        font_size_desc: "基准 10–24 px，实际渲染按当前 UI 缩放比例联动",
        density_label: "列表行高密度",
        density_desc: "控制文件树与 Commit 图谱列表行距疏密",
        mono_font_label: "等宽字体",
        ui_font_label: "界面字体",
        apply: "应用",
        git_layout_title: "Git Graph 默认布局",
        git_layout_desc: "设置新打开仓库视图的默认 Diff 展示方式与提交详情面板停靠位置",
        diff_mode_label: "Diff 模式",
        diff_side_by_side: "并排 Side-by-Side",
        diff_inline: "行内 Inline",
        inspector_pos_label: "详情位置",
        inspector_bottom: "底部",
        inspector_right: "右侧",
        add_folder: "+ 添加文件夹",
        import_code_workspace: "+ 导入 .code-workspace",
        delete: "删除",
        reload_from_disk: "从磁盘重新加载",
        reset_preferences: "恢复默认偏好（保留工作区）",
        open_in_editor: "在编辑器中打开 config.toml",
        symlink_target: "软链接目标",
        about_title: "关于 GitVein",
        about_desc: "纯 Rust 原生 GPU 加速多工作区 Git Graph 与轻量文档工作台",
    },
    git_graph: GitGraphStrings {
        filter_placeholder: "过滤本仓提交...",
        all_branches: "全部分支",
        col_graph: "Graph",
        col_description: "Description",
        col_date: "Date",
        col_author: "Author",
        col_commit: "Commit",
        loading_graph: "正在读取 Git 提交图谱...",
        no_matching_commits: "没有匹配当前筛选条件的提交记录",
        load_more: "加载更多提交",
        parents_label: "Parents:",
        read_only_review: "只读审阅",
        file_history: "文件历史",
        open_to_edit: "打开编辑",
        loading_diff: "正在计算结构化 Diff...",
        select_file_for_diff: "选择变动文件查看 Diff",
        no_text_diff_changes: "（文件内容无文本行变更）",
        uncommitted_changes: "未提交更改",
    },
    editor: EditorStrings {
        basic_preview: "基础预览",
        source_edit: "源码编辑",
        word_wrap: "换行",
        find_replace: "查找/替换",
        save: "保存",
        external_conflict_banner: "磁盘文件已被外部修改（本地存在未保存改动）",
        reload_discard_local: "重新加载放弃本地改动",
        ignore_keep_local: "忽略并保留当前编辑",
        truncated_readonly_preview: "只读截断预览前 64KB",
        unsaved_indicator: "未保存",
    },
    search: SearchStrings {
        content_search_title: "内容搜索",
        search_placeholder: "搜索当前工作区文件内容...",
        replace_placeholder: "替换为...",
        include_placeholder: "包含路径，如 *.rs, docs/",
        exclude_placeholder: "额外排除，如 *.lock, test",
        toggle_replace: "替换",
        back_to_tree: "文件树",
        replace_all: "全部替换",
        searching_parallel: "正在并行搜索...",
        search_empty_hint: "输入关键字在工作区文件内搜索",
        quick_open_placeholder: "模糊搜索当前工作区文件（含非 Git 共享文档）...",
        quick_open_footer_hint: "Enter 打开 · 右侧分屏打开",
        no_results: "没有匹配结果",
    },
    statusbar: StatusbarStrings {
        readonly_engine: "gix 只读引擎",
        watcher_degraded: "监听已降级为 .git 元数据模式",
        git_graph_readonly: "Git Graph (只读)",
        document_utf8: "文档 · UTF-8",
        ready: "就绪",
    },
    dialog: DialogStrings {
        unsaved_title: "存在未保存的更改",
        unsaved_message: "关闭前是否保存当前文档的修改？",
        save_and_close: "保存并关闭",
        discard_changes: "放弃更改",
        cancel: "取消",
        confirm: "确认",
    },
};

static EN_US: Strings = Strings {
    titlebar: TitlebarStrings {
        app_name: "GitVein",
        toggle_sidebar: "Toggle Sidebar",
        toggle_graph: "Toggle Git Graph",
        toggle_split: "Toggle Split Pane",
        quick_open: "Quick Open File",
        content_search: "Search in Workspace",
        settings: "Settings",
        switch_theme: "Toggle Light/Dark Theme",
        add_workspace: "Add Workspace",
    },
    sidebar: SidebarStrings {
        explorer: "Explorer",
        search_files: "Search Workspace Content",
        refresh_workspace: "Rescan Workspace",
        no_workspaces_hint: "No workspaces configured yet. Click + on the rail or open Settings to add a folder or .code-workspace.",
        open_settings_or_add: "Open Settings / Add Workspace",
        edit_config_toml: "Edit config.toml",
        empty_workbench_hint: "Select a file from the sidebar to view or edit, or open Git Graph to inspect commit history.",
        open_git_graph: "Open Git Graph",
        open_in_split: "Open in Split Pane",
    },
    settings: SettingsStrings {
        title: "Settings",
        live_autosave_hint: "Live preview · Auto-saved",
        edit_config_toml: "Edit config.toml",
        config_file_prefix: "Config file: ",
        done: "Done",
        section_appearance: "Appearance & Theme",
        section_workspaces: "Workspaces",
        section_discovery: "Discovery & Excludes",
        section_git: "Git & Performance",
        section_advanced: "Advanced & About",
        theme_mode_title: "Appearance Mode",
        theme_mode_desc: "Choose Dark, Light, or follow your operating system appearance automatically",
        theme_dark: "Dark",
        theme_light: "Light",
        theme_system: "System",
        theme_presets_title: "Color Theme Presets",
        theme_presets_desc: "Each preset includes high-contrast dark and light palettes for UI, editor, and Git Graph lanes",
        scale_typography_title: "UI Scale, Font Size & Density",
        scale_typography_desc: "UI scale resizes the entire window proportionally; code font size controls the editor, Diff, and Markdown base size",
        ui_scale_label: "Global UI Scale (ui_scale)",
        reset_scale: "Reset 100%",
        font_size_label: "Code / Diff Base Font Size (font_size)",
        font_size_desc: "Base 10–24 px, scaled automatically with the active UI scale",
        density_label: "List Row Density",
        density_desc: "Controls row height in the file tree and commit graph list",
        mono_font_label: "Monospace Font",
        ui_font_label: "UI Font",
        apply: "Apply",
        git_layout_title: "Default Git Graph Layout",
        git_layout_desc: "Set the default diff layout and commit inspector dock position for newly opened repositories",
        diff_mode_label: "Diff Mode",
        diff_side_by_side: "Side-by-Side",
        diff_inline: "Inline",
        inspector_pos_label: "Inspector Position",
        inspector_bottom: "Bottom",
        inspector_right: "Right",
        add_folder: "+ Add Folder",
        import_code_workspace: "+ Import .code-workspace",
        delete: "Delete",
        reload_from_disk: "Reload from Disk",
        reset_preferences: "Reset Preferences (Keep Workspaces)",
        open_in_editor: "Open config.toml in Editor",
        symlink_target: "Symlink Target",
        about_title: "About GitVein",
        about_desc: "Pure Rust native GPU-accelerated multi-workspace Git Graph and lightweight document workbench",
    },
    git_graph: GitGraphStrings {
        filter_placeholder: "Filter commits in this repository...",
        all_branches: "All Branches",
        col_graph: "Graph",
        col_description: "Description",
        col_date: "Date",
        col_author: "Author",
        col_commit: "Commit",
        loading_graph: "Loading Git commit graph...",
        no_matching_commits: "No commits match the current filter",
        load_more: "Load More Commits",
        parents_label: "Parents:",
        read_only_review: "Read-Only Review",
        file_history: "File History",
        open_to_edit: "Open to Edit",
        loading_diff: "Computing structured diff...",
        select_file_for_diff: "Select a changed file to inspect its diff",
        no_text_diff_changes: "(No textual line changes)",
        uncommitted_changes: "Uncommitted Changes",
    },
    editor: EditorStrings {
        basic_preview: "Preview",
        source_edit: "Source",
        word_wrap: "Wrap",
        find_replace: "Find/Replace",
        save: "Save",
        external_conflict_banner: "File changed on disk while you have unsaved edits",
        reload_discard_local: "Reload & Discard Local",
        ignore_keep_local: "Ignore & Keep Local",
        truncated_readonly_preview: "Read-only truncated preview (first 64KB)",
        unsaved_indicator: "Unsaved",
    },
    search: SearchStrings {
        content_search_title: "Content Search",
        search_placeholder: "Search workspace file contents...",
        replace_placeholder: "Replace with...",
        include_placeholder: "Include paths, e.g. *.rs, docs/",
        exclude_placeholder: "Extra excludes, e.g. *.lock, test",
        toggle_replace: "Replace",
        back_to_tree: "Files",
        replace_all: "Replace All",
        searching_parallel: "Searching in parallel...",
        search_empty_hint: "Type a query to search across workspace files",
        quick_open_placeholder: "Fuzzy search workspace files (including non-Git shared docs)...",
        quick_open_footer_hint: "Enter to open · Open in split pane",
        no_results: "No matching results",
    },
    statusbar: StatusbarStrings {
        readonly_engine: "gix read-only engine",
        watcher_degraded: "Watcher degraded to .git metadata mode",
        git_graph_readonly: "Git Graph (read-only)",
        document_utf8: "Document · UTF-8",
        ready: "Ready",
    },
    dialog: DialogStrings {
        unsaved_title: "Unsaved Changes",
        unsaved_message: "Do you want to save your changes before closing this document?",
        save_and_close: "Save & Close",
        discard_changes: "Discard",
        cancel: "Cancel",
        confirm: "Confirm",
    },
};

/// Returns the static localized string table for `locale`.
pub const fn strings(locale: UiLocale) -> &'static Strings {
    match locale {
        UiLocale::ZhCn => &ZH_CN,
        UiLocale::EnUs => &EN_US,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_all_non_empty(s: &Strings, label: &str) {
        let entries: &[(&str, &str)] = &[
            ("titlebar.app_name", s.titlebar.app_name),
            ("titlebar.toggle_sidebar", s.titlebar.toggle_sidebar),
            ("titlebar.toggle_graph", s.titlebar.toggle_graph),
            ("titlebar.toggle_split", s.titlebar.toggle_split),
            ("titlebar.quick_open", s.titlebar.quick_open),
            ("titlebar.content_search", s.titlebar.content_search),
            ("titlebar.settings", s.titlebar.settings),
            ("titlebar.switch_theme", s.titlebar.switch_theme),
            ("titlebar.add_workspace", s.titlebar.add_workspace),
            ("sidebar.explorer", s.sidebar.explorer),
            ("sidebar.search_files", s.sidebar.search_files),
            ("sidebar.refresh_workspace", s.sidebar.refresh_workspace),
            ("sidebar.no_workspaces_hint", s.sidebar.no_workspaces_hint),
            (
                "sidebar.open_settings_or_add",
                s.sidebar.open_settings_or_add,
            ),
            ("sidebar.edit_config_toml", s.sidebar.edit_config_toml),
            (
                "sidebar.empty_workbench_hint",
                s.sidebar.empty_workbench_hint,
            ),
            ("sidebar.open_git_graph", s.sidebar.open_git_graph),
            ("sidebar.open_in_split", s.sidebar.open_in_split),
            ("settings.title", s.settings.title),
            (
                "settings.live_autosave_hint",
                s.settings.live_autosave_hint,
            ),
            ("settings.edit_config_toml", s.settings.edit_config_toml),
            ("settings.config_file_prefix", s.settings.config_file_prefix),
            ("settings.done", s.settings.done),
            (
                "settings.section_appearance",
                s.settings.section_appearance,
            ),
            (
                "settings.section_workspaces",
                s.settings.section_workspaces,
            ),
            ("settings.section_discovery", s.settings.section_discovery),
            ("settings.section_git", s.settings.section_git),
            ("settings.section_advanced", s.settings.section_advanced),
            ("settings.theme_mode_title", s.settings.theme_mode_title),
            ("settings.theme_mode_desc", s.settings.theme_mode_desc),
            ("settings.theme_dark", s.settings.theme_dark),
            ("settings.theme_light", s.settings.theme_light),
            ("settings.theme_system", s.settings.theme_system),
            (
                "settings.theme_presets_title",
                s.settings.theme_presets_title,
            ),
            (
                "settings.theme_presets_desc",
                s.settings.theme_presets_desc,
            ),
            (
                "settings.scale_typography_title",
                s.settings.scale_typography_title,
            ),
            (
                "settings.scale_typography_desc",
                s.settings.scale_typography_desc,
            ),
            ("settings.ui_scale_label", s.settings.ui_scale_label),
            ("settings.reset_scale", s.settings.reset_scale),
            ("settings.font_size_label", s.settings.font_size_label),
            ("settings.font_size_desc", s.settings.font_size_desc),
            ("settings.density_label", s.settings.density_label),
            ("settings.density_desc", s.settings.density_desc),
            ("settings.mono_font_label", s.settings.mono_font_label),
            ("settings.ui_font_label", s.settings.ui_font_label),
            ("settings.apply", s.settings.apply),
            ("settings.git_layout_title", s.settings.git_layout_title),
            ("settings.git_layout_desc", s.settings.git_layout_desc),
            ("settings.diff_mode_label", s.settings.diff_mode_label),
            ("settings.diff_side_by_side", s.settings.diff_side_by_side),
            ("settings.diff_inline", s.settings.diff_inline),
            (
                "settings.inspector_pos_label",
                s.settings.inspector_pos_label,
            ),
            ("settings.inspector_bottom", s.settings.inspector_bottom),
            ("settings.inspector_right", s.settings.inspector_right),
            ("settings.add_folder", s.settings.add_folder),
            (
                "settings.import_code_workspace",
                s.settings.import_code_workspace,
            ),
            ("settings.delete", s.settings.delete),
            ("settings.reload_from_disk", s.settings.reload_from_disk),
            ("settings.reset_preferences", s.settings.reset_preferences),
            ("settings.open_in_editor", s.settings.open_in_editor),
            ("settings.symlink_target", s.settings.symlink_target),
            ("settings.about_title", s.settings.about_title),
            ("settings.about_desc", s.settings.about_desc),
            (
                "git_graph.filter_placeholder",
                s.git_graph.filter_placeholder,
            ),
            ("git_graph.all_branches", s.git_graph.all_branches),
            ("git_graph.col_graph", s.git_graph.col_graph),
            ("git_graph.col_description", s.git_graph.col_description),
            ("git_graph.col_date", s.git_graph.col_date),
            ("git_graph.col_author", s.git_graph.col_author),
            ("git_graph.col_commit", s.git_graph.col_commit),
            ("git_graph.loading_graph", s.git_graph.loading_graph),
            (
                "git_graph.no_matching_commits",
                s.git_graph.no_matching_commits,
            ),
            ("git_graph.load_more", s.git_graph.load_more),
            ("git_graph.parents_label", s.git_graph.parents_label),
            ("git_graph.read_only_review", s.git_graph.read_only_review),
            ("git_graph.file_history", s.git_graph.file_history),
            ("git_graph.open_to_edit", s.git_graph.open_to_edit),
            ("git_graph.loading_diff", s.git_graph.loading_diff),
            (
                "git_graph.select_file_for_diff",
                s.git_graph.select_file_for_diff,
            ),
            (
                "git_graph.no_text_diff_changes",
                s.git_graph.no_text_diff_changes,
            ),
            (
                "git_graph.uncommitted_changes",
                s.git_graph.uncommitted_changes,
            ),
            ("editor.basic_preview", s.editor.basic_preview),
            ("editor.source_edit", s.editor.source_edit),
            ("editor.word_wrap", s.editor.word_wrap),
            ("editor.find_replace", s.editor.find_replace),
            ("editor.save", s.editor.save),
            (
                "editor.external_conflict_banner",
                s.editor.external_conflict_banner,
            ),
            (
                "editor.reload_discard_local",
                s.editor.reload_discard_local,
            ),
            ("editor.ignore_keep_local", s.editor.ignore_keep_local),
            (
                "editor.truncated_readonly_preview",
                s.editor.truncated_readonly_preview,
            ),
            ("editor.unsaved_indicator", s.editor.unsaved_indicator),
            (
                "search.content_search_title",
                s.search.content_search_title,
            ),
            ("search.search_placeholder", s.search.search_placeholder),
            ("search.replace_placeholder", s.search.replace_placeholder),
            ("search.include_placeholder", s.search.include_placeholder),
            ("search.exclude_placeholder", s.search.exclude_placeholder),
            ("search.toggle_replace", s.search.toggle_replace),
            ("search.back_to_tree", s.search.back_to_tree),
            ("search.replace_all", s.search.replace_all),
            ("search.searching_parallel", s.search.searching_parallel),
            ("search.search_empty_hint", s.search.search_empty_hint),
            (
                "search.quick_open_placeholder",
                s.search.quick_open_placeholder,
            ),
            (
                "search.quick_open_footer_hint",
                s.search.quick_open_footer_hint,
            ),
            ("search.no_results", s.search.no_results),
            ("statusbar.readonly_engine", s.statusbar.readonly_engine),
            ("statusbar.watcher_degraded", s.statusbar.watcher_degraded),
            (
                "statusbar.git_graph_readonly",
                s.statusbar.git_graph_readonly,
            ),
            ("statusbar.document_utf8", s.statusbar.document_utf8),
            ("statusbar.ready", s.statusbar.ready),
            ("dialog.unsaved_title", s.dialog.unsaved_title),
            ("dialog.unsaved_message", s.dialog.unsaved_message),
            ("dialog.save_and_close", s.dialog.save_and_close),
            ("dialog.discard_changes", s.dialog.discard_changes),
            ("dialog.cancel", s.dialog.cancel),
            ("dialog.confirm", s.dialog.confirm),
        ];

        for &(key, value) in entries {
            assert!(
                !value.trim().is_empty(),
                "locale {label} has empty string for {key}"
            );
        }
    }

    #[test]
    fn all_locales_have_non_empty_strings() {
        for locale in UiLocale::ALL {
            assert!(!locale.code().is_empty());
            assert!(!locale.display_name().is_empty());
            assert_all_non_empty(strings(locale), locale.code());
        }
        assert_ne!(
            strings(UiLocale::ZhCn).settings.title,
            strings(UiLocale::EnUs).settings.title
        );
        assert_eq!(UiLocale::from_code("en-US"), UiLocale::EnUs);
        assert_eq!(UiLocale::from_code("zh-CN"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_code("unknown"), UiLocale::ZhCn);
    }

    #[test]
    fn shortcut_formatting_for_macos_and_other_platforms() {
        assert_eq!(fmt_shortcut_for_platform("S", true), "⌘S");
        assert_eq!(fmt_shortcut_for_platform("S", false), "Ctrl+S");
        assert_eq!(fmt_shortcut_for_platform("P", true), "⌘P");
        assert_eq!(fmt_shortcut_for_platform("P", false), "Ctrl+P");
        assert_eq!(fmt_shortcut_for_platform("Shift+F", true), "⌘⇧F");
        assert_eq!(fmt_shortcut_for_platform("Shift+F", false), "Ctrl+Shift+F");
        assert_eq!(fmt_shortcut_for_platform("Alt+F", true), "⌘⌥F");
        assert_eq!(fmt_shortcut_for_platform("Alt+F", false), "Ctrl+Alt+F");
        assert_eq!(fmt_shortcut_for_platform("+", true), "⌘+");
        assert_eq!(fmt_shortcut_for_platform("+", false), "Ctrl++");
        assert_eq!(fmt_shortcut_for_platform(",", true), "⌘,");
        assert_eq!(fmt_shortcut_for_platform(",", false), "Ctrl+,");

        let expected_s = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        assert_eq!(shortcut("S"), expected_s);
        assert_eq!(fmt_shortcut("S"), expected_s);
        assert!(shortcut("S").starts_with(MOD_KEY));
    }
}
