//! Workbench shell, titlebar, sidebar, statusbar, and modal dialog localization strings.

/// Titlebar UI strings.
#[derive(Debug, Clone, Copy)]
pub struct TitlebarStrings {
    pub app_name: &'static str,
    pub toggle_sidebar: &'static str,
    pub toggle_graph: &'static str,
    pub toggle_split: &'static str,
    pub quick_open: &'static str,
    pub command_palette: &'static str,
    pub repo_overview: &'static str,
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
    pub workspace_panel_to_right: &'static str,
    pub workspace_panel_to_top: &'static str,
    pub open_git_graph: &'static str,
    pub open_in_split: &'static str,
    pub repo_overview_title: &'static str,
    pub repo_overview_search_placeholder: &'static str,
    pub repo_overview_filter_all: &'static str,
    pub repo_overview_filter_dirty: &'static str,
    pub repo_overview_filter_ahead_behind: &'static str,
    pub repo_overview_refresh: &'static str,
    pub repo_overview_root_badge: &'static str,
    pub repo_overview_open_badge: &'static str,
    pub repo_overview_clean_badge: &'static str,
    pub repo_overview_empty: &'static str,
    pub repo_overview_no_match: &'static str,
    pub repo_overview_footer_hint: &'static str,
}

/// Status bar UI strings.
#[derive(Debug, Clone, Copy)]
pub struct StatusbarStrings {
    pub readonly_engine: &'static str,
    pub watcher_degraded: &'static str,
    pub git_graph_readonly: &'static str,
    pub document_utf8: &'static str,
    pub revision_snapshot_readonly: &'static str,
    pub ready: &'static str,
    pub live_file_missing_prefix: &'static str,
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

pub(super) const TITLEBAR_ZH_CN: TitlebarStrings = TitlebarStrings {
    app_name: "GitVein",
    toggle_sidebar: "切换侧边栏",
    toggle_graph: "切换 Git Graph",
    toggle_split: "切换分屏",
    quick_open: "快速打开文件",
    command_palette: "命令面板",
    repo_overview: "多仓总览",
    content_search: "全局内容搜索",
    settings: "设置中心",
    switch_theme: "切换明暗主题",
    add_workspace: "添加工作区",
};

pub(super) const TITLEBAR_EN_US: TitlebarStrings = TitlebarStrings {
    app_name: "GitVein",
    toggle_sidebar: "Toggle Sidebar",
    toggle_graph: "Toggle Git Graph",
    toggle_split: "Toggle Split Pane",
    quick_open: "Quick Open File",
    command_palette: "Command Palette",
    repo_overview: "Repository Overview",
    content_search: "Search in Workspace",
    settings: "Settings",
    switch_theme: "Toggle Light/Dark Theme",
    add_workspace: "Add Workspace",
};

pub(super) const SIDEBAR_ZH_CN: SidebarStrings = SidebarStrings {
    explorer: "资源管理器",
    search_files: "搜索工作区内容",
    refresh_workspace: "重新扫描工作区",
    no_workspaces_hint: "尚未配置工作区，点击左侧 + 或打开设置中心添加文件夹 / .code-workspace",
    open_settings_or_add: "打开设置 / 添加工作区",
    edit_config_toml: "编辑 config.toml",
    empty_workbench_hint: "点击左侧文件打开查看/编辑，或打开 Git Graph 查看提交图谱",
    workspace_panel_to_right: "移至右侧",
    workspace_panel_to_top: "移至上方",
    open_git_graph: "打开 Git Graph",
    open_in_split: "右侧分屏打开",
    repo_overview_title: "多仓状态总览",
    repo_overview_search_placeholder: "筛选仓库名、路径或分支...",
    repo_overview_filter_all: "全部",
    repo_overview_filter_dirty: "有未提交更改",
    repo_overview_filter_ahead_behind: "领先 / 落后",
    repo_overview_refresh: "刷新",
    repo_overview_root_badge: "根仓",
    repo_overview_open_badge: "已打开",
    repo_overview_clean_badge: "干净",
    repo_overview_empty: "当前工作区未发现 Git 仓库",
    repo_overview_no_match: "没有符合当前筛选条件的仓库",
    repo_overview_footer_hint: "↑↓ 导航 · Enter 打开 Graph · Esc 关闭",
};

pub(super) const SIDEBAR_EN_US: SidebarStrings = SidebarStrings {
    explorer: "Explorer",
    search_files: "Search Workspace Content",
    refresh_workspace: "Rescan Workspace",
    no_workspaces_hint: "No workspaces configured yet. Click + on the rail or open Settings to add a folder or .code-workspace.",
    open_settings_or_add: "Open Settings / Add Workspace",
    edit_config_toml: "Edit config.toml",
    empty_workbench_hint: "Select a file from the sidebar to view or edit, or open Git Graph to inspect commit history.",
    workspace_panel_to_right: "Move to Right",
    workspace_panel_to_top: "Move Above Files",
    open_git_graph: "Open Git Graph",
    open_in_split: "Open in Split Pane",
    repo_overview_title: "Multi-Repository Overview",
    repo_overview_search_placeholder: "Filter by repo name, path, or branch...",
    repo_overview_filter_all: "All",
    repo_overview_filter_dirty: "Dirty",
    repo_overview_filter_ahead_behind: "Ahead / Behind",
    repo_overview_refresh: "Refresh",
    repo_overview_root_badge: "Root",
    repo_overview_open_badge: "Open",
    repo_overview_clean_badge: "Clean",
    repo_overview_empty: "No Git repositories discovered in the active workspace",
    repo_overview_no_match: "No repositories match the current filter",
    repo_overview_footer_hint: "↑↓ Navigate · Enter Open Graph · Esc Close",
};

pub(super) const STATUSBAR_ZH_CN: StatusbarStrings = StatusbarStrings {
    readonly_engine: "gix 只读引擎",
    watcher_degraded: "监听已降级为 .git 元数据模式",
    git_graph_readonly: "Git Graph (只读)",
    document_utf8: "文档 · UTF-8",
    revision_snapshot_readonly: "历史快照 · 只读",
    ready: "就绪",
    live_file_missing_prefix: "工作区中不存在该文件：",
};

pub(super) const STATUSBAR_EN_US: StatusbarStrings = StatusbarStrings {
    readonly_engine: "gix read-only engine",
    watcher_degraded: "Watcher degraded to .git metadata mode",
    git_graph_readonly: "Git Graph (read-only)",
    document_utf8: "Document · UTF-8",
    revision_snapshot_readonly: "Revision Snapshot · Read-only",
    ready: "Ready",
    live_file_missing_prefix: "Workspace file no longer exists: ",
};

pub(super) const DIALOG_ZH_CN: DialogStrings = DialogStrings {
    unsaved_title: "存在未保存的更改",
    unsaved_message: "关闭前是否保存当前文档的修改？",
    save_and_close: "保存并关闭",
    discard_changes: "放弃更改",
    cancel: "取消",
    confirm: "确认",
};

pub(super) const DIALOG_EN_US: DialogStrings = DialogStrings {
    unsaved_title: "Unsaved Changes",
    unsaved_message: "Do you want to save your changes before closing this document?",
    save_and_close: "Save & Close",
    discard_changes: "Discard",
    cancel: "Cancel",
    confirm: "Confirm",
};

pub(super) const FS_DIALOG_ZH_CN: FsDialogStrings = FsDialogStrings {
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
};

pub(super) const FS_DIALOG_EN_US: FsDialogStrings = FsDialogStrings {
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
    symlink_notice:
        "Only removes the symbolic link itself; the target file or directory will not be touched.",
    dirty_docs_warning:
        "The following open documents have unsaved changes and will be closed upon deletion:",
    trash_unavailable_notice:
        "System Trash is unavailable for this volume; only permanent deletion is supported.",
    permanent_delete_toggle: "I understand this cannot be undone — delete permanently",
    permanent_delete_warning:
        "Permanent deletion removes items directly from disk and cannot be undone.",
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
};

#[cfg(test)]
pub(super) fn assert_titlebar_non_empty(s: &TitlebarStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("titlebar.app_name", s.app_name),
            ("titlebar.toggle_sidebar", s.toggle_sidebar),
            ("titlebar.toggle_graph", s.toggle_graph),
            ("titlebar.toggle_split", s.toggle_split),
            ("titlebar.quick_open", s.quick_open),
            ("titlebar.command_palette", s.command_palette),
            ("titlebar.repo_overview", s.repo_overview),
            ("titlebar.content_search", s.content_search),
            ("titlebar.settings", s.settings),
            ("titlebar.switch_theme", s.switch_theme),
            ("titlebar.add_workspace", s.add_workspace),
        ],
        label,
    );
}

#[cfg(test)]
pub(super) fn assert_sidebar_non_empty(s: &SidebarStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("sidebar.explorer", s.explorer),
            ("sidebar.search_files", s.search_files),
            ("sidebar.refresh_workspace", s.refresh_workspace),
            ("sidebar.no_workspaces_hint", s.no_workspaces_hint),
            ("sidebar.open_settings_or_add", s.open_settings_or_add),
            ("sidebar.edit_config_toml", s.edit_config_toml),
            ("sidebar.empty_workbench_hint", s.empty_workbench_hint),
            (
                "sidebar.workspace_panel_to_right",
                s.workspace_panel_to_right,
            ),
            ("sidebar.workspace_panel_to_top", s.workspace_panel_to_top),
            ("sidebar.open_git_graph", s.open_git_graph),
            ("sidebar.open_in_split", s.open_in_split),
            ("sidebar.repo_overview_title", s.repo_overview_title),
            (
                "sidebar.repo_overview_search_placeholder",
                s.repo_overview_search_placeholder,
            ),
            (
                "sidebar.repo_overview_filter_all",
                s.repo_overview_filter_all,
            ),
            (
                "sidebar.repo_overview_filter_dirty",
                s.repo_overview_filter_dirty,
            ),
            (
                "sidebar.repo_overview_filter_ahead_behind",
                s.repo_overview_filter_ahead_behind,
            ),
            ("sidebar.repo_overview_refresh", s.repo_overview_refresh),
            (
                "sidebar.repo_overview_root_badge",
                s.repo_overview_root_badge,
            ),
            (
                "sidebar.repo_overview_open_badge",
                s.repo_overview_open_badge,
            ),
            (
                "sidebar.repo_overview_clean_badge",
                s.repo_overview_clean_badge,
            ),
            ("sidebar.repo_overview_empty", s.repo_overview_empty),
            ("sidebar.repo_overview_no_match", s.repo_overview_no_match),
            (
                "sidebar.repo_overview_footer_hint",
                s.repo_overview_footer_hint,
            ),
        ],
        label,
    );
}

#[cfg(test)]
pub(super) fn assert_statusbar_non_empty(s: &StatusbarStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("statusbar.readonly_engine", s.readonly_engine),
            ("statusbar.watcher_degraded", s.watcher_degraded),
            ("statusbar.git_graph_readonly", s.git_graph_readonly),
            ("statusbar.document_utf8", s.document_utf8),
            (
                "statusbar.revision_snapshot_readonly",
                s.revision_snapshot_readonly,
            ),
            ("statusbar.ready", s.ready),
            (
                "statusbar.live_file_missing_prefix",
                s.live_file_missing_prefix,
            ),
        ],
        label,
    );
}

#[cfg(test)]
pub(super) fn assert_dialog_non_empty(s: &DialogStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("dialog.unsaved_title", s.unsaved_title),
            ("dialog.unsaved_message", s.unsaved_message),
            ("dialog.save_and_close", s.save_and_close),
            ("dialog.discard_changes", s.discard_changes),
            ("dialog.cancel", s.cancel),
            ("dialog.confirm", s.confirm),
        ],
        label,
    );
}

#[cfg(test)]
pub(super) fn assert_fs_dialog_non_empty(s: &FsDialogStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("fs_dialog.new_file_title", s.new_file_title),
            ("fs_dialog.new_folder_title", s.new_folder_title),
            ("fs_dialog.rename_title", s.rename_title),
            ("fs_dialog.delete_title", s.delete_title),
            ("fs_dialog.new_file_placeholder", s.new_file_placeholder),
            ("fs_dialog.new_folder_placeholder", s.new_folder_placeholder),
            ("fs_dialog.rename_placeholder", s.rename_placeholder),
            ("fs_dialog.parent_dir_label", s.parent_dir_label),
            ("fs_dialog.target_path_label", s.target_path_label),
            ("fs_dialog.entry_kind_file", s.entry_kind_file),
            ("fs_dialog.entry_kind_folder", s.entry_kind_folder),
            ("fs_dialog.entry_kind_symlink", s.entry_kind_symlink),
            ("fs_dialog.trash_notice", s.trash_notice),
            ("fs_dialog.symlink_notice", s.symlink_notice),
            ("fs_dialog.dirty_docs_warning", s.dirty_docs_warning),
            (
                "fs_dialog.trash_unavailable_notice",
                s.trash_unavailable_notice,
            ),
            (
                "fs_dialog.permanent_delete_toggle",
                s.permanent_delete_toggle,
            ),
            (
                "fs_dialog.permanent_delete_warning",
                s.permanent_delete_warning,
            ),
            ("fs_dialog.create_button", s.create_button),
            ("fs_dialog.rename_button", s.rename_button),
            ("fs_dialog.move_to_trash_button", s.move_to_trash_button),
            (
                "fs_dialog.delete_permanently_button",
                s.delete_permanently_button,
            ),
            ("fs_dialog.cancel_button", s.cancel_button),
            ("fs_dialog.working_button", s.working_button),
            ("fs_dialog.enter_confirm_hint", s.enter_confirm_hint),
            ("fs_dialog.err_empty_name", s.err_empty_name),
            ("fs_dialog.err_dot_name", s.err_dot_name),
            ("fs_dialog.err_path_separator", s.err_path_separator),
            ("fs_dialog.err_control_char", s.err_control_char),
            ("fs_dialog.err_reserved_git", s.err_reserved_git),
            (
                "fs_dialog.err_trailing_dot_or_space",
                s.err_trailing_dot_or_space,
            ),
            ("fs_dialog.err_windows_reserved", s.err_windows_reserved),
            ("fs_dialog.err_unchanged_name", s.err_unchanged_name),
        ],
        label,
    );
}
