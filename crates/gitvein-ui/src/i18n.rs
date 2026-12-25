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

/// Context menu items, submenus, and clipboard/action toast feedback across all 9 SDD-08 surfaces.
#[derive(Debug, Clone, Copy)]
pub struct ContextMenuStrings {
    // 1. Workspace Rail
    pub switch_workspace: &'static str,
    pub rescan_workspace: &'static str,
    pub copy_root_path: &'static str,
    pub reveal_root_in_file_manager: &'static str,
    pub edit_workspace_in_settings: &'static str,
    pub move_workspace_up: &'static str,
    pub move_workspace_down: &'static str,
    pub remove_workspace: &'static str,
    pub add_folder_workspace: &'static str,
    pub import_code_workspace: &'static str,
    pub open_settings: &'static str,

    // 2. File Tree Sidebar
    pub open: &'static str,
    pub open_in_split: &'static str,
    pub open_markdown_preview: &'static str,
    pub open_markdown_source: &'static str,
    pub view_file_git_history: &'static str,
    pub new_file: &'static str,
    pub new_folder: &'static str,
    pub new_file_in_dir: &'static str,
    pub new_folder_in_dir: &'static str,
    pub rename: &'static str,
    pub delete: &'static str,
    pub copy_relative_path: &'static str,
    pub copy_absolute_path: &'static str,
    pub copy_file_name: &'static str,
    pub reveal_in_file_manager: &'static str,
    pub open_with_system: &'static str,
    pub expand: &'static str,
    pub collapse: &'static str,
    pub collapse_subtree: &'static str,
    pub collapse_all_folders: &'static str,
    pub expand_all_folders: &'static str,
    pub search_in_directory: &'static str,
    pub search_in_root: &'static str,
    pub open_git_graph: &'static str,
    pub refresh_repo_status: &'static str,
    pub refresh_file_tree: &'static str,
    pub edit_workspace_settings: &'static str,

    // 3. Dock Tabs
    pub close_tab: &'static str,
    pub close_other_tabs: &'static str,
    pub close_tabs_to_right: &'static str,
    pub close_all_tabs: &'static str,
    pub move_to_split: &'static str,
    pub save: &'static str,
    pub toggle_markdown_preview: &'static str,
    pub refresh_commit_graph: &'static str,
    pub inspector_position_bottom: &'static str,
    pub inspector_position_right: &'static str,
    pub copy_repo_path: &'static str,
    pub reveal_repo_in_file_manager: &'static str,

    // 4. Code Editor & Markdown Preview
    pub cut: &'static str,
    pub copy: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
    pub find: &'static str,
    pub replace: &'static str,
    pub switch_to_preview: &'static str,
    pub switch_to_source: &'static str,
    pub copy_path_line: &'static str,
    pub copy_selected_text: &'static str,
    pub copy_all_markdown: &'static str,

    // 5. Git Graph Commits & Uncommitted Row
    pub copy_full_hash: &'static str,
    pub copy_short_hash: &'static str,
    pub copy_commit_subject: &'static str,
    pub copy_commit_message: &'static str,
    pub copy_commit_summary: &'static str,
    pub set_as_compare_base: &'static str,
    pub compare_with_selected: &'static str,
    pub clear_compare: &'static str,
    pub filter_by_author: &'static str,
    pub refs_submenu: &'static str,
    pub filter_by_ref: &'static str,
    pub copy_ref_name: &'static str,
    pub jump_to_parent: &'static str,
    pub clear_all_filters: &'static str,
    pub review_working_tree: &'static str,
    pub refresh_working_tree: &'static str,

    // 6. Git Graph Inspector
    pub open_workspace_file: &'static str,
    pub filter_file_history: &'static str,
    pub copy_repo_relative_path: &'static str,
    pub copy_author_and_email: &'static str,

    // 7. Git Diff View
    pub copy_diff_line: &'static str,
    pub copy_diff_hunk: &'static str,
    pub copy_file_diff: &'static str,
    pub jump_to_editor_line: &'static str,
    pub switch_diff_side_by_side: &'static str,
    pub switch_diff_inline: &'static str,

    // 8. Global Content Search
    pub collapse_file_results: &'static str,
    pub expand_file_results: &'static str,
    pub collapse_all_results: &'static str,
    pub expand_all_results: &'static str,
    pub open_and_jump_to_line: &'static str,
    pub open_split_and_jump_to_line: &'static str,
    pub copy_match_line: &'static str,

    // 9. Status Bar & Settings Path Card
    pub copy_branch_name: &'static str,
    pub refresh_repo: &'static str,
    pub copy_path: &'static str,
    pub copy_symlink_target: &'static str,

    // Toast feedback
    pub toast_copied: &'static str,
    pub toast_copied_full_hash: &'static str,
    pub toast_copied_short_hash: &'static str,
    pub toast_copied_summary: &'static str,
    pub toast_copied_path: &'static str,
    pub toast_copied_path_line: &'static str,
    pub toast_copied_hunk: &'static str,
    pub toast_copied_file_diff: &'static str,
    pub toast_copied_branch: &'static str,
    pub toast_moved_to_trash: &'static str,
    pub toast_deleted_permanently: &'static str,
    pub toast_created_file: &'static str,
    pub toast_created_folder: &'static str,
    pub toast_renamed: &'static str,
}

/// File-tree create / rename / delete modal dialog strings.
#[derive(Debug, Clone, Copy)]
pub struct FsDialogStrings {
    pub new_file_title: &'static str,
    pub new_folder_title: &'static str,
    pub rename_title: &'static str,
    pub delete_title: &'static str,
    pub new_file_placeholder: &'static str,
    pub new_folder_placeholder: &'static str,
    pub rename_placeholder: &'static str,
    pub parent_dir_label: &'static str,
    pub target_path_label: &'static str,
    pub entry_kind_file: &'static str,
    pub entry_kind_folder: &'static str,
    pub entry_kind_symlink: &'static str,
    pub trash_notice: &'static str,
    pub symlink_notice: &'static str,
    pub dirty_docs_warning: &'static str,
    pub trash_unavailable_notice: &'static str,
    pub permanent_delete_toggle: &'static str,
    pub permanent_delete_warning: &'static str,
    pub create_button: &'static str,
    pub rename_button: &'static str,
    pub move_to_trash_button: &'static str,
    pub delete_permanently_button: &'static str,
    pub cancel_button: &'static str,
    pub working_button: &'static str,
    pub enter_confirm_hint: &'static str,
    pub err_empty_name: &'static str,
    pub err_dot_name: &'static str,
    pub err_path_separator: &'static str,
    pub err_control_char: &'static str,
    pub err_reserved_git: &'static str,
    pub err_trailing_dot_or_space: &'static str,
    pub err_windows_reserved: &'static str,
    pub err_unchanged_name: &'static str,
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
    pub context_menu: ContextMenuStrings,
    pub fs_dialog: FsDialogStrings,
}

/// Alias matching SDD-08 naming (`UiStrings`).
pub type UiStrings = Strings;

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
        theme_presets_desc:
            "每套主题均内置暗色与亮色两套高对比度调色板，同步驱动界面、编辑器与 Git Graph 泳道",
        scale_typography_title: "UI 缩放、字号与界面密度",
        scale_typography_desc:
            "UI 缩放等比缩放整窗界面与代码；代码字号独立控制编辑器、Diff 与 Markdown 基准大小",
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
    context_menu: ContextMenuStrings {
        switch_workspace: "切换到此工作区",
        rescan_workspace: "重新扫描工作区与仓库",
        copy_root_path: "复制根目录路径",
        reveal_root_in_file_manager: "在系统文件管理器中显示根目录",
        edit_workspace_in_settings: "在设置中编辑此工作区",
        move_workspace_up: "上移工作区",
        move_workspace_down: "下移工作区",
        remove_workspace: "移除工作区",
        add_folder_workspace: "添加文件夹工作区",
        import_code_workspace: "导入 .code-workspace",
        open_settings: "打开设置中心",

        open: "打开",
        open_in_split: "在对侧分屏打开",
        open_markdown_preview: "以预览模式打开",
        open_markdown_source: "以源码编辑模式打开",
        view_file_git_history: "查看文件 Git 历史",
        new_file: "新建文件…",
        new_folder: "新建文件夹…",
        new_file_in_dir: "在同目录新建文件…",
        new_folder_in_dir: "在同目录新建文件夹…",
        rename: "重命名…",
        delete: "删除…",
        copy_relative_path: "复制相对路径",
        copy_absolute_path: "复制绝对路径",
        copy_file_name: "复制文件名",
        reveal_in_file_manager: "在系统文件管理器中显示",
        open_with_system: "使用系统默认程序打开",
        expand: "展开",
        collapse: "折叠",
        collapse_subtree: "折叠当前子树",
        collapse_all_folders: "全部折叠目录",
        expand_all_folders: "全部展开目录",
        search_in_directory: "在此目录下搜索内容",
        search_in_root: "在此根目录搜索内容",
        open_git_graph: "打开 Git Graph",
        refresh_repo_status: "刷新仓库状态",
        refresh_file_tree: "刷新文件树",
        edit_workspace_settings: "编辑工作区设置",

        close_tab: "关闭",
        close_other_tabs: "关闭其他标签页",
        close_tabs_to_right: "关闭右侧标签页",
        close_all_tabs: "关闭全部标签页",
        move_to_split: "移至对侧分屏",
        save: "保存",
        toggle_markdown_preview: "切换预览 / 编辑",
        refresh_commit_graph: "刷新提交图",
        inspector_position_bottom: "详情面板移至底部",
        inspector_position_right: "详情面板移至右侧",
        copy_repo_path: "复制仓库路径",
        reveal_repo_in_file_manager: "在系统文件管理器中显示仓库根目录",

        cut: "剪切",
        copy: "复制",
        paste: "粘贴",
        select_all: "全选",
        find: "查找",
        replace: "替换",
        switch_to_preview: "切换到预览模式",
        switch_to_source: "切换到源码编辑模式",
        copy_path_line: "复制路径与行号引用",
        copy_selected_text: "复制选中文本",
        copy_all_markdown: "复制全部 Markdown 源码",

        copy_full_hash: "复制完整 Hash",
        copy_short_hash: "复制短 Hash",
        copy_commit_subject: "复制提交标题",
        copy_commit_message: "复制完整提交信息",
        copy_commit_summary: "复制摘要",
        set_as_compare_base: "设为对比基准",
        compare_with_selected: "与当前选中提交对比",
        clear_compare: "清除对比",
        filter_by_author: "按此作者筛选提交",
        refs_submenu: "分支与标签 Ref",
        filter_by_ref: "按 Ref 筛选",
        copy_ref_name: "复制 Ref 名称",
        jump_to_parent: "跳转到父提交",
        clear_all_filters: "清除所有筛选",
        review_working_tree: "审阅工作树改动",
        refresh_working_tree: "刷新工作树状态",

        open_workspace_file: "打开工作区文件编辑",
        filter_file_history: "筛选此文件的提交历史",
        copy_repo_relative_path: "复制仓库相对路径",
        copy_author_and_email: "复制作者与邮箱",

        copy_diff_line: "复制当前行代码",
        copy_diff_hunk: "复制当前 Hunk",
        copy_file_diff: "复制整个文件 Diff",
        jump_to_editor_line: "在编辑器中跳转到该行",
        switch_diff_side_by_side: "切换为并排 Diff 视图",
        switch_diff_inline: "切换为行内 Diff 视图",

        collapse_file_results: "折叠此文件结果",
        expand_file_results: "展开此文件结果",
        collapse_all_results: "全部折叠",
        expand_all_results: "全部展开",
        open_and_jump_to_line: "打开并跳转到该行",
        open_split_and_jump_to_line: "在对侧分屏打开并跳转",
        copy_match_line: "复制匹配行文本",

        copy_branch_name: "复制当前分支名",
        refresh_repo: "刷新仓库",
        copy_path: "复制路径",
        copy_symlink_target: "复制软链接目标路径",

        toast_copied: "已复制到剪贴板",
        toast_copied_full_hash: "已复制完整 Hash",
        toast_copied_short_hash: "已复制短 Hash",
        toast_copied_summary: "已复制提交摘要",
        toast_copied_path: "已复制路径",
        toast_copied_path_line: "已复制路径与行号引用",
        toast_copied_hunk: "已复制 Unified Diff Hunk",
        toast_copied_file_diff: "已复制整文件 Diff",
        toast_copied_branch: "已复制当前分支名",
        toast_moved_to_trash: "已移入系统回收站",
        toast_deleted_permanently: "已永久删除",
        toast_created_file: "已新建文件",
        toast_created_folder: "已新建文件夹",
        toast_renamed: "已重命名",
    },
    fs_dialog: FsDialogStrings {
        new_file_title: "新建文件",
        new_folder_title: "新建文件夹",
        rename_title: "重命名",
        delete_title: "确认删除",
        new_file_placeholder: "输入文件名（例如 notes.md）",
        new_folder_placeholder: "输入文件夹名称（例如 docs）",
        rename_placeholder: "输入新名称",
        parent_dir_label: "目标目录：",
        target_path_label: "目标路径：",
        entry_kind_file: "文件",
        entry_kind_folder: "文件夹",
        entry_kind_symlink: "符号链接",
        trash_notice: "将优先移入系统回收站，可在回收站中恢复。",
        symlink_notice: "仅删除符号链接本身，不会影响其指向的目标文件或目录。",
        dirty_docs_warning: "以下已打开的文档存在未保存更改，删除后这些标签页将被关闭：",
        trash_unavailable_notice: "当前磁盘或挂载点不支持系统回收站，仅支持永久删除。",
        permanent_delete_toggle: "我了解此操作不可撤销，改为永久删除",
        permanent_delete_warning: "永久删除将直接从磁盘移除，无法通过回收站恢复。",
        create_button: "创建",
        rename_button: "重命名",
        move_to_trash_button: "移入回收站",
        delete_permanently_button: "永久删除",
        cancel_button: "取消",
        working_button: "处理中...",
        enter_confirm_hint: "Enter 确认 · Esc 取消",
        err_empty_name: "名称不能为空",
        err_dot_name: "名称不能为 . 或 ..",
        err_path_separator: "名称不能包含路径分隔符 / 或 \\",
        err_control_char: "名称不能包含空字符或控制字符",
        err_reserved_git: "不能使用受保护的 .git 名称",
        err_trailing_dot_or_space: "名称不能以空格或点结尾",
        err_windows_reserved: "名称不能使用系统保留文件名",
        err_unchanged_name: "新名称与当前名称相同",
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
    context_menu: ContextMenuStrings {
        switch_workspace: "Switch to Workspace",
        rescan_workspace: "Rescan Workspace & Repositories",
        copy_root_path: "Copy Root Path",
        reveal_root_in_file_manager: "Reveal Root in File Manager",
        edit_workspace_in_settings: "Edit Workspace in Settings",
        move_workspace_up: "Move Workspace Up",
        move_workspace_down: "Move Workspace Down",
        remove_workspace: "Remove Workspace",
        add_folder_workspace: "Add Folder Workspace",
        import_code_workspace: "Import .code-workspace",
        open_settings: "Open Settings",

        open: "Open",
        open_in_split: "Open in Split Pane",
        open_markdown_preview: "Open in Preview Mode",
        open_markdown_source: "Open in Source Mode",
        view_file_git_history: "View File Git History",
        new_file: "New File…",
        new_folder: "New Folder…",
        new_file_in_dir: "New File in Directory…",
        new_folder_in_dir: "New Folder in Directory…",
        rename: "Rename…",
        delete: "Delete…",
        copy_relative_path: "Copy Relative Path",
        copy_absolute_path: "Copy Absolute Path",
        copy_file_name: "Copy File Name",
        reveal_in_file_manager: "Reveal in File Manager",
        open_with_system: "Open with System Default",
        expand: "Expand",
        collapse: "Collapse",
        collapse_subtree: "Collapse Subtree",
        collapse_all_folders: "Collapse All Folders",
        expand_all_folders: "Expand All Folders",
        search_in_directory: "Search in This Directory",
        search_in_root: "Search in This Root",
        open_git_graph: "Open Git Graph",
        refresh_repo_status: "Refresh Repository Status",
        refresh_file_tree: "Refresh File Tree",
        edit_workspace_settings: "Edit Workspace Settings",

        close_tab: "Close",
        close_other_tabs: "Close Other Tabs",
        close_tabs_to_right: "Close Tabs to the Right",
        close_all_tabs: "Close All Tabs",
        move_to_split: "Move to Split Pane",
        save: "Save",
        toggle_markdown_preview: "Toggle Preview / Source",
        refresh_commit_graph: "Refresh Commit Graph",
        inspector_position_bottom: "Move Inspector to Bottom",
        inspector_position_right: "Move Inspector to Right",
        copy_repo_path: "Copy Repository Path",
        reveal_repo_in_file_manager: "Reveal Repository Root in File Manager",

        cut: "Cut",
        copy: "Copy",
        paste: "Paste",
        select_all: "Select All",
        find: "Find",
        replace: "Replace",
        switch_to_preview: "Switch to Preview Mode",
        switch_to_source: "Switch to Source Mode",
        copy_path_line: "Copy Path:Line Reference",
        copy_selected_text: "Copy Selected Text",
        copy_all_markdown: "Copy Full Markdown Source",

        copy_full_hash: "Copy Full Hash",
        copy_short_hash: "Copy Short Hash",
        copy_commit_subject: "Copy Commit Subject",
        copy_commit_message: "Copy Full Commit Message",
        copy_commit_summary: "Copy Summary",
        set_as_compare_base: "Set as Compare Base",
        compare_with_selected: "Compare with Selected Commit",
        clear_compare: "Clear Comparison",
        filter_by_author: "Filter Commits by Author",
        refs_submenu: "Branches & Tags",
        filter_by_ref: "Filter by Ref",
        copy_ref_name: "Copy Ref Name",
        jump_to_parent: "Jump to Parent Commit",
        clear_all_filters: "Clear All Filters",
        review_working_tree: "Review Working Tree Changes",
        refresh_working_tree: "Refresh Working Tree Status",

        open_workspace_file: "Open File in Editor",
        filter_file_history: "Filter History for This File",
        copy_repo_relative_path: "Copy Repo-Relative Path",
        copy_author_and_email: "Copy Author & Email",

        copy_diff_line: "Copy Line Code",
        copy_diff_hunk: "Copy Current Hunk",
        copy_file_diff: "Copy Full File Diff",
        jump_to_editor_line: "Jump to Line in Editor",
        switch_diff_side_by_side: "Switch to Side-by-Side Diff",
        switch_diff_inline: "Switch to Inline Diff",

        collapse_file_results: "Collapse File Results",
        expand_file_results: "Expand File Results",
        collapse_all_results: "Collapse All",
        expand_all_results: "Expand All",
        open_and_jump_to_line: "Open & Jump to Line",
        open_split_and_jump_to_line: "Open in Split & Jump to Line",
        copy_match_line: "Copy Matched Line",

        copy_branch_name: "Copy Current Branch Name",
        refresh_repo: "Refresh Repository",
        copy_path: "Copy Path",
        copy_symlink_target: "Copy Symlink Target Path",

        toast_copied: "Copied to clipboard",
        toast_copied_full_hash: "Copied full commit hash",
        toast_copied_short_hash: "Copied short commit hash",
        toast_copied_summary: "Copied commit summary",
        toast_copied_path: "Copied path",
        toast_copied_path_line: "Copied path:line reference",
        toast_copied_hunk: "Copied unified diff hunk",
        toast_copied_file_diff: "Copied full file diff",
        toast_copied_branch: "Copied branch name",
        toast_moved_to_trash: "Moved to system Trash",
        toast_deleted_permanently: "Deleted permanently",
        toast_created_file: "Created file",
        toast_created_folder: "Created folder",
        toast_renamed: "Renamed",
    },
    fs_dialog: FsDialogStrings {
        new_file_title: "New File",
        new_folder_title: "New Folder",
        rename_title: "Rename",
        delete_title: "Confirm Delete",
        new_file_placeholder: "Enter file name (e.g. notes.md)",
        new_folder_placeholder: "Enter folder name (e.g. docs)",
        rename_placeholder: "Enter new name",
        parent_dir_label: "Target folder:",
        target_path_label: "Target path:",
        entry_kind_file: "File",
        entry_kind_folder: "Folder",
        entry_kind_symlink: "Symbolic Link",
        trash_notice: "Will be moved to the system Trash so it can be restored if needed.",
        symlink_notice: "Only removes the symbolic link itself; the target file or directory will not be touched.",
        dirty_docs_warning: "The following open documents have unsaved changes and will be closed upon deletion:",
        trash_unavailable_notice: "System Trash is unavailable for this volume; only permanent deletion is supported.",
        permanent_delete_toggle: "I understand this cannot be undone — delete permanently",
        permanent_delete_warning: "Permanent deletion removes items directly from disk and cannot be undone.",
        create_button: "Create",
        rename_button: "Rename",
        move_to_trash_button: "Move to Trash",
        delete_permanently_button: "Delete Permanently",
        cancel_button: "Cancel",
        working_button: "Working...",
        enter_confirm_hint: "Enter to confirm · Esc to cancel",
        err_empty_name: "Name cannot be empty",
        err_dot_name: "Name cannot be '.' or '..'",
        err_path_separator: "Name cannot contain path separators '/' or '\\'",
        err_control_char: "Name cannot contain NUL or control characters",
        err_reserved_git: "Cannot use protected '.git' name",
        err_trailing_dot_or_space: "Name cannot end with a space or dot",
        err_windows_reserved: "Name cannot use a reserved system device name",
        err_unchanged_name: "New name is the same as the current name",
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
            ("settings.live_autosave_hint", s.settings.live_autosave_hint),
            ("settings.edit_config_toml", s.settings.edit_config_toml),
            ("settings.config_file_prefix", s.settings.config_file_prefix),
            ("settings.done", s.settings.done),
            ("settings.section_appearance", s.settings.section_appearance),
            ("settings.section_workspaces", s.settings.section_workspaces),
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
            ("settings.theme_presets_desc", s.settings.theme_presets_desc),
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
            ("editor.reload_discard_local", s.editor.reload_discard_local),
            ("editor.ignore_keep_local", s.editor.ignore_keep_local),
            (
                "editor.truncated_readonly_preview",
                s.editor.truncated_readonly_preview,
            ),
            ("editor.unsaved_indicator", s.editor.unsaved_indicator),
            ("search.content_search_title", s.search.content_search_title),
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
            (
                "context_menu.switch_workspace",
                s.context_menu.switch_workspace,
            ),
            (
                "context_menu.rescan_workspace",
                s.context_menu.rescan_workspace,
            ),
            ("context_menu.copy_root_path", s.context_menu.copy_root_path),
            (
                "context_menu.reveal_root_in_file_manager",
                s.context_menu.reveal_root_in_file_manager,
            ),
            (
                "context_menu.edit_workspace_in_settings",
                s.context_menu.edit_workspace_in_settings,
            ),
            (
                "context_menu.move_workspace_up",
                s.context_menu.move_workspace_up,
            ),
            (
                "context_menu.move_workspace_down",
                s.context_menu.move_workspace_down,
            ),
            (
                "context_menu.remove_workspace",
                s.context_menu.remove_workspace,
            ),
            (
                "context_menu.add_folder_workspace",
                s.context_menu.add_folder_workspace,
            ),
            (
                "context_menu.import_code_workspace",
                s.context_menu.import_code_workspace,
            ),
            ("context_menu.open_settings", s.context_menu.open_settings),
            ("context_menu.open", s.context_menu.open),
            ("context_menu.open_in_split", s.context_menu.open_in_split),
            (
                "context_menu.open_markdown_preview",
                s.context_menu.open_markdown_preview,
            ),
            (
                "context_menu.open_markdown_source",
                s.context_menu.open_markdown_source,
            ),
            (
                "context_menu.view_file_git_history",
                s.context_menu.view_file_git_history,
            ),
            ("context_menu.new_file", s.context_menu.new_file),
            ("context_menu.new_folder", s.context_menu.new_folder),
            (
                "context_menu.new_file_in_dir",
                s.context_menu.new_file_in_dir,
            ),
            (
                "context_menu.new_folder_in_dir",
                s.context_menu.new_folder_in_dir,
            ),
            ("context_menu.rename", s.context_menu.rename),
            ("context_menu.delete", s.context_menu.delete),
            (
                "context_menu.copy_relative_path",
                s.context_menu.copy_relative_path,
            ),
            (
                "context_menu.copy_absolute_path",
                s.context_menu.copy_absolute_path,
            ),
            ("context_menu.copy_file_name", s.context_menu.copy_file_name),
            (
                "context_menu.reveal_in_file_manager",
                s.context_menu.reveal_in_file_manager,
            ),
            (
                "context_menu.open_with_system",
                s.context_menu.open_with_system,
            ),
            ("context_menu.expand", s.context_menu.expand),
            ("context_menu.collapse", s.context_menu.collapse),
            (
                "context_menu.collapse_subtree",
                s.context_menu.collapse_subtree,
            ),
            (
                "context_menu.collapse_all_folders",
                s.context_menu.collapse_all_folders,
            ),
            (
                "context_menu.expand_all_folders",
                s.context_menu.expand_all_folders,
            ),
            (
                "context_menu.search_in_directory",
                s.context_menu.search_in_directory,
            ),
            ("context_menu.search_in_root", s.context_menu.search_in_root),
            ("context_menu.open_git_graph", s.context_menu.open_git_graph),
            (
                "context_menu.refresh_repo_status",
                s.context_menu.refresh_repo_status,
            ),
            (
                "context_menu.refresh_file_tree",
                s.context_menu.refresh_file_tree,
            ),
            (
                "context_menu.edit_workspace_settings",
                s.context_menu.edit_workspace_settings,
            ),
            ("context_menu.close_tab", s.context_menu.close_tab),
            (
                "context_menu.close_other_tabs",
                s.context_menu.close_other_tabs,
            ),
            (
                "context_menu.close_tabs_to_right",
                s.context_menu.close_tabs_to_right,
            ),
            ("context_menu.close_all_tabs", s.context_menu.close_all_tabs),
            ("context_menu.move_to_split", s.context_menu.move_to_split),
            ("context_menu.save", s.context_menu.save),
            (
                "context_menu.toggle_markdown_preview",
                s.context_menu.toggle_markdown_preview,
            ),
            (
                "context_menu.refresh_commit_graph",
                s.context_menu.refresh_commit_graph,
            ),
            (
                "context_menu.inspector_position_bottom",
                s.context_menu.inspector_position_bottom,
            ),
            (
                "context_menu.inspector_position_right",
                s.context_menu.inspector_position_right,
            ),
            ("context_menu.copy_repo_path", s.context_menu.copy_repo_path),
            (
                "context_menu.reveal_repo_in_file_manager",
                s.context_menu.reveal_repo_in_file_manager,
            ),
            ("context_menu.cut", s.context_menu.cut),
            ("context_menu.copy", s.context_menu.copy),
            ("context_menu.paste", s.context_menu.paste),
            ("context_menu.select_all", s.context_menu.select_all),
            ("context_menu.find", s.context_menu.find),
            ("context_menu.replace", s.context_menu.replace),
            (
                "context_menu.switch_to_preview",
                s.context_menu.switch_to_preview,
            ),
            (
                "context_menu.switch_to_source",
                s.context_menu.switch_to_source,
            ),
            ("context_menu.copy_path_line", s.context_menu.copy_path_line),
            (
                "context_menu.copy_selected_text",
                s.context_menu.copy_selected_text,
            ),
            (
                "context_menu.copy_all_markdown",
                s.context_menu.copy_all_markdown,
            ),
            ("context_menu.copy_full_hash", s.context_menu.copy_full_hash),
            (
                "context_menu.copy_short_hash",
                s.context_menu.copy_short_hash,
            ),
            (
                "context_menu.copy_commit_subject",
                s.context_menu.copy_commit_subject,
            ),
            (
                "context_menu.copy_commit_message",
                s.context_menu.copy_commit_message,
            ),
            (
                "context_menu.copy_commit_summary",
                s.context_menu.copy_commit_summary,
            ),
            (
                "context_menu.set_as_compare_base",
                s.context_menu.set_as_compare_base,
            ),
            (
                "context_menu.compare_with_selected",
                s.context_menu.compare_with_selected,
            ),
            ("context_menu.clear_compare", s.context_menu.clear_compare),
            (
                "context_menu.filter_by_author",
                s.context_menu.filter_by_author,
            ),
            ("context_menu.refs_submenu", s.context_menu.refs_submenu),
            ("context_menu.filter_by_ref", s.context_menu.filter_by_ref),
            ("context_menu.copy_ref_name", s.context_menu.copy_ref_name),
            ("context_menu.jump_to_parent", s.context_menu.jump_to_parent),
            (
                "context_menu.clear_all_filters",
                s.context_menu.clear_all_filters,
            ),
            (
                "context_menu.review_working_tree",
                s.context_menu.review_working_tree,
            ),
            (
                "context_menu.refresh_working_tree",
                s.context_menu.refresh_working_tree,
            ),
            (
                "context_menu.open_workspace_file",
                s.context_menu.open_workspace_file,
            ),
            (
                "context_menu.filter_file_history",
                s.context_menu.filter_file_history,
            ),
            (
                "context_menu.copy_repo_relative_path",
                s.context_menu.copy_repo_relative_path,
            ),
            (
                "context_menu.copy_author_and_email",
                s.context_menu.copy_author_and_email,
            ),
            ("context_menu.copy_diff_line", s.context_menu.copy_diff_line),
            ("context_menu.copy_diff_hunk", s.context_menu.copy_diff_hunk),
            ("context_menu.copy_file_diff", s.context_menu.copy_file_diff),
            (
                "context_menu.jump_to_editor_line",
                s.context_menu.jump_to_editor_line,
            ),
            (
                "context_menu.switch_diff_side_by_side",
                s.context_menu.switch_diff_side_by_side,
            ),
            (
                "context_menu.switch_diff_inline",
                s.context_menu.switch_diff_inline,
            ),
            (
                "context_menu.collapse_file_results",
                s.context_menu.collapse_file_results,
            ),
            (
                "context_menu.expand_file_results",
                s.context_menu.expand_file_results,
            ),
            (
                "context_menu.collapse_all_results",
                s.context_menu.collapse_all_results,
            ),
            (
                "context_menu.expand_all_results",
                s.context_menu.expand_all_results,
            ),
            (
                "context_menu.open_and_jump_to_line",
                s.context_menu.open_and_jump_to_line,
            ),
            (
                "context_menu.open_split_and_jump_to_line",
                s.context_menu.open_split_and_jump_to_line,
            ),
            (
                "context_menu.copy_match_line",
                s.context_menu.copy_match_line,
            ),
            (
                "context_menu.copy_branch_name",
                s.context_menu.copy_branch_name,
            ),
            ("context_menu.refresh_repo", s.context_menu.refresh_repo),
            ("context_menu.copy_path", s.context_menu.copy_path),
            (
                "context_menu.copy_symlink_target",
                s.context_menu.copy_symlink_target,
            ),
            ("context_menu.toast_copied", s.context_menu.toast_copied),
            (
                "context_menu.toast_copied_full_hash",
                s.context_menu.toast_copied_full_hash,
            ),
            (
                "context_menu.toast_copied_short_hash",
                s.context_menu.toast_copied_short_hash,
            ),
            (
                "context_menu.toast_copied_summary",
                s.context_menu.toast_copied_summary,
            ),
            (
                "context_menu.toast_copied_path",
                s.context_menu.toast_copied_path,
            ),
            (
                "context_menu.toast_copied_path_line",
                s.context_menu.toast_copied_path_line,
            ),
            (
                "context_menu.toast_copied_hunk",
                s.context_menu.toast_copied_hunk,
            ),
            (
                "context_menu.toast_copied_file_diff",
                s.context_menu.toast_copied_file_diff,
            ),
            (
                "context_menu.toast_copied_branch",
                s.context_menu.toast_copied_branch,
            ),
            (
                "context_menu.toast_moved_to_trash",
                s.context_menu.toast_moved_to_trash,
            ),
            (
                "context_menu.toast_deleted_permanently",
                s.context_menu.toast_deleted_permanently,
            ),
            (
                "context_menu.toast_created_file",
                s.context_menu.toast_created_file,
            ),
            (
                "context_menu.toast_created_folder",
                s.context_menu.toast_created_folder,
            ),
            ("context_menu.toast_renamed", s.context_menu.toast_renamed),
            ("fs_dialog.new_file_title", s.fs_dialog.new_file_title),
            ("fs_dialog.new_folder_title", s.fs_dialog.new_folder_title),
            ("fs_dialog.rename_title", s.fs_dialog.rename_title),
            ("fs_dialog.delete_title", s.fs_dialog.delete_title),
            (
                "fs_dialog.new_file_placeholder",
                s.fs_dialog.new_file_placeholder,
            ),
            (
                "fs_dialog.new_folder_placeholder",
                s.fs_dialog.new_folder_placeholder,
            ),
            (
                "fs_dialog.rename_placeholder",
                s.fs_dialog.rename_placeholder,
            ),
            ("fs_dialog.parent_dir_label", s.fs_dialog.parent_dir_label),
            ("fs_dialog.target_path_label", s.fs_dialog.target_path_label),
            ("fs_dialog.entry_kind_file", s.fs_dialog.entry_kind_file),
            ("fs_dialog.entry_kind_folder", s.fs_dialog.entry_kind_folder),
            (
                "fs_dialog.entry_kind_symlink",
                s.fs_dialog.entry_kind_symlink,
            ),
            ("fs_dialog.trash_notice", s.fs_dialog.trash_notice),
            ("fs_dialog.symlink_notice", s.fs_dialog.symlink_notice),
            (
                "fs_dialog.dirty_docs_warning",
                s.fs_dialog.dirty_docs_warning,
            ),
            (
                "fs_dialog.trash_unavailable_notice",
                s.fs_dialog.trash_unavailable_notice,
            ),
            (
                "fs_dialog.permanent_delete_toggle",
                s.fs_dialog.permanent_delete_toggle,
            ),
            (
                "fs_dialog.permanent_delete_warning",
                s.fs_dialog.permanent_delete_warning,
            ),
            ("fs_dialog.create_button", s.fs_dialog.create_button),
            ("fs_dialog.rename_button", s.fs_dialog.rename_button),
            (
                "fs_dialog.move_to_trash_button",
                s.fs_dialog.move_to_trash_button,
            ),
            (
                "fs_dialog.delete_permanently_button",
                s.fs_dialog.delete_permanently_button,
            ),
            ("fs_dialog.cancel_button", s.fs_dialog.cancel_button),
            ("fs_dialog.working_button", s.fs_dialog.working_button),
            (
                "fs_dialog.enter_confirm_hint",
                s.fs_dialog.enter_confirm_hint,
            ),
            ("fs_dialog.err_empty_name", s.fs_dialog.err_empty_name),
            ("fs_dialog.err_dot_name", s.fs_dialog.err_dot_name),
            (
                "fs_dialog.err_path_separator",
                s.fs_dialog.err_path_separator,
            ),
            ("fs_dialog.err_control_char", s.fs_dialog.err_control_char),
            ("fs_dialog.err_reserved_git", s.fs_dialog.err_reserved_git),
            (
                "fs_dialog.err_trailing_dot_or_space",
                s.fs_dialog.err_trailing_dot_or_space,
            ),
            (
                "fs_dialog.err_windows_reserved",
                s.fs_dialog.err_windows_reserved,
            ),
            (
                "fs_dialog.err_unchanged_name",
                s.fs_dialog.err_unchanged_name,
            ),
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
