//! Document editor, image preview, revision snapshot, and Markdown preview localization strings.

/// Document editor, image preview, and Markdown preview UI strings.
#[derive(Debug, Clone, Copy)]
pub struct EditorStrings {
    pub basic_preview: &'static str,
    pub source_edit: &'static str,
    pub word_wrap: &'static str,
    pub find_replace: &'static str,
    pub find_only: &'static str,
    pub save: &'static str,
    pub external_conflict_banner: &'static str,
    pub reload_discard_local: &'static str,
    pub ignore_keep_local: &'static str,
    pub truncated_readonly_preview: &'static str,
    pub unsaved_indicator: &'static str,
    pub readonly_badge: &'static str,
    pub open_live_file: &'static str,
    pub image_fit: &'static str,
    pub image_actual_size: &'static str,
    pub image_zoom_in: &'static str,
    pub image_zoom_out: &'static str,
    pub image_preview_badge: &'static str,
    pub image_decode_failed: &'static str,
}

pub(super) const ZH_CN: EditorStrings = EditorStrings {
    basic_preview: "基础预览",
    source_edit: "源码编辑",
    word_wrap: "换行",
    find_replace: "查找/替换",
    find_only: "查找",
    save: "保存",
    external_conflict_banner: "磁盘文件已被外部修改（本地存在未保存改动）",
    reload_discard_local: "重新加载放弃本地改动",
    ignore_keep_local: "忽略并保留当前编辑",
    truncated_readonly_preview: "只读截断预览前 64KB",
    unsaved_indicator: "未保存",
    readonly_badge: "只读",
    open_live_file: "打开工作区文件",
    image_fit: "适应",
    image_actual_size: "100%",
    image_zoom_in: "放大",
    image_zoom_out: "缩小",
    image_preview_badge: "图片预览",
    image_decode_failed: "无法解码该图片文件",
};

pub(super) const EN_US: EditorStrings = EditorStrings {
    basic_preview: "Preview",
    source_edit: "Source",
    word_wrap: "Wrap",
    find_replace: "Find/Replace",
    find_only: "Find",
    save: "Save",
    external_conflict_banner: "File changed on disk while you have unsaved edits",
    reload_discard_local: "Reload & Discard Local",
    ignore_keep_local: "Ignore & Keep Local",
    truncated_readonly_preview: "Read-only truncated preview (first 64KB)",
    unsaved_indicator: "Unsaved",
    readonly_badge: "Read-Only",
    open_live_file: "Open Live File",
    image_fit: "Fit",
    image_actual_size: "100%",
    image_zoom_in: "Zoom In",
    image_zoom_out: "Zoom Out",
    image_preview_badge: "Image Preview",
    image_decode_failed: "Unable to decode image file",
};

#[cfg(test)]
pub(super) fn assert_non_empty(s: &EditorStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("editor.basic_preview", s.basic_preview),
            ("editor.source_edit", s.source_edit),
            ("editor.word_wrap", s.word_wrap),
            ("editor.find_replace", s.find_replace),
            ("editor.find_only", s.find_only),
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
            ("editor.readonly_badge", s.readonly_badge),
            ("editor.open_live_file", s.open_live_file),
            ("editor.image_fit", s.image_fit),
            ("editor.image_actual_size", s.image_actual_size),
            ("editor.image_zoom_in", s.image_zoom_in),
            ("editor.image_zoom_out", s.image_zoom_out),
            ("editor.image_preview_badge", s.image_preview_badge),
            ("editor.image_decode_failed", s.image_decode_failed),
        ],
        label,
    );
}
