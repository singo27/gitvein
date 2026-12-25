//! Global content search and Quick Open localization strings.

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

pub(super) const ZH_CN: SearchStrings = SearchStrings {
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
};

pub(super) const EN_US: SearchStrings = SearchStrings {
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
};

#[cfg(test)]
pub(super) fn assert_non_empty(s: &SearchStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("search.content_search_title", s.content_search_title),
            ("search.search_placeholder", s.search_placeholder),
            ("search.replace_placeholder", s.replace_placeholder),
            ("search.include_placeholder", s.include_placeholder),
            ("search.exclude_placeholder", s.exclude_placeholder),
            ("search.toggle_replace", s.toggle_replace),
            ("search.back_to_tree", s.back_to_tree),
            ("search.replace_all", s.replace_all),
            ("search.searching_parallel", s.searching_parallel),
            ("search.search_empty_hint", s.search_empty_hint),
            ("search.quick_open_placeholder", s.quick_open_placeholder),
            ("search.quick_open_footer_hint", s.quick_open_footer_hint),
            ("search.no_results", s.no_results),
        ],
        label,
    );
}
