//! Document editor and Markdown preview localization strings.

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

pub(super) const ZH_CN: EditorStrings = EditorStrings {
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
};

pub(super) const EN_US: EditorStrings = EditorStrings {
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
};

#[cfg(test)]
pub(super) fn assert_non_empty(s: &EditorStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("editor.basic_preview", s.basic_preview),
            ("editor.source_edit", s.source_edit),
            ("editor.word_wrap", s.word_wrap),
            ("editor.find_replace", s.find_replace),
            ("editor.save", s.save),
            (
                "editor.external_conflict_banner",
                s.external_conflict_banner,
            ),
            ("editor.reload_discard_local", s.reload_discard_local),
            ("editor.ignore_keep_local", s.ignore_keep_local),
            (
                "editor.truncated_readonly_preview",
                s.truncated_readonly_preview,
            ),
            ("editor.unsaved_indicator", s.unsaved_indicator),
        ],
        label,
    );
}
