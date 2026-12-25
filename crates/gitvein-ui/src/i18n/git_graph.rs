//! Git Graph, commit inspector, and diff view localization strings.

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

pub(super) const ZH_CN: GitGraphStrings = GitGraphStrings {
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
};

pub(super) const EN_US: GitGraphStrings = GitGraphStrings {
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
};

#[cfg(test)]
pub(super) fn assert_non_empty(s: &GitGraphStrings, label: &str) {
    super::assert_entries_non_empty(
        &[
            ("git_graph.filter_placeholder", s.filter_placeholder),
            ("git_graph.all_branches", s.all_branches),
            ("git_graph.col_graph", s.col_graph),
            ("git_graph.col_description", s.col_description),
            ("git_graph.col_date", s.col_date),
            ("git_graph.col_author", s.col_author),
            ("git_graph.col_commit", s.col_commit),
            ("git_graph.loading_graph", s.loading_graph),
            ("git_graph.no_matching_commits", s.no_matching_commits),
            ("git_graph.load_more", s.load_more),
            ("git_graph.parents_label", s.parents_label),
            ("git_graph.read_only_review", s.read_only_review),
            ("git_graph.file_history", s.file_history),
            ("git_graph.open_to_edit", s.open_to_edit),
            ("git_graph.loading_diff", s.loading_diff),
            ("git_graph.select_file_for_diff", s.select_file_for_diff),
            ("git_graph.no_text_diff_changes", s.no_text_diff_changes),
            ("git_graph.uncommitted_changes", s.uncommitted_changes),
        ],
        label,
    );
}
