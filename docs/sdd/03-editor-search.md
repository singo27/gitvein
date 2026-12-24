# SDD-03：极简文档编辑器、Markdown 预览与类 VS Code 全局内容搜索

> 对应 Crate：`crates/viewer-search`、`crates/viewer-ui`（`editor/` 与 `search/` 模块）

---

## 1. 极简文档查看与编辑规格

严格守住「简单文档查看、编辑」边界，避免将软件膨胀成重型 IDE 或笔记工具。

### 1.1 支持的文件模式与保护策略

| 文件类型 | 默认打开形态 | 支持的操作 | 明确不做（Non-Goals） |
| :--- | :--- | :--- | :--- |
| **普通文本 / 代码 / 配置文件**（`.rs`, `.ts`, `.py`, `.go`, `.toml`, `.json`, `.yaml`, `.sh`, `Makefile` 等） | `gpui-component` `InputState` 代码编辑模式 + `syntect`（`two-face` ~200 语言高亮） | 行号、软换行切换、文件内查找替换（`Ctrl+F` / `Ctrl+H`）、Undo/Redo、脏状态标记、`Ctrl+S` 原子保存、跳转并高亮指定行号（来自全局搜索点击） | 不做 LSP 补全、不做语义跳转、不做代码折叠、不做格式化插件 |
| **Markdown（`.md`）** | 默认进入**基础只读预览**（`gpui-component::text::TextView::markdown`，内嵌代码块使用 `syntect` 着色） | 顶部一键切换「基础预览 ↔ 源码编辑」；编辑态能力同普通代码文件 | 不做左右分屏同步滚动、不做 Mermaid、不做 TOC 大纲、不做 WYSIWYG |
| **二进制 / 超大文件（> 5 MiB）** | 安全拦截占位页 | 展示文件大小、路径及「只读截断预览前 64KB」或「使用系统外部应用打开」提示 | 不强制加载进编辑器造成 UI 卡死 |

### 1.2 文档状态机与外部变更冲突保护

每个打开的文档在 `EditorTabState` 中维护以下状态：

```rust
pub struct DocumentBufferState {
    pub path: PathBuf,
    pub repo_id: Option<RepoId>,       // 最长路径前缀解析出的所属仓库（驱动 Ctrl+G 与顶部 [⎇] 快捷跳转）
    pub language: String,              // 根据扩展名/文件名映射到 syntect 语法名
    pub view_mode: DocViewMode,        // Preview (仅 .md 默认) | Edit
    pub is_dirty: bool,
    pub last_disk_mtime: Option<SystemTime>,
    pub last_disk_hash: u64,           // 快速内容哈希，避免仅 touch 触发误提示
    pub external_conflict: bool,       // true 时顶部显示非阻塞横幅
    pub highlight_line: Option<usize>, // 来自 Ctrl+Shift+F 跳转的目标行高亮
}
```

- **外部写入事件处理（`WatchSignal::OpenFileModified`）**：
  1. 后台读取磁盘新内容并比对 `last_disk_hash`；若哈希相同（例如我们自己刚 `Ctrl+S` 触发的回环事件）直接忽略。
  2. 若 `!is_dirty`（本地无未保存改动）：静默更新编辑器内容与 `last_disk_hash`，保持滚动位置。
  3. 若 `is_dirty`（本地有未保存修改）：置 `external_conflict = true`，编辑器顶部展示温和横幅：**「磁盘文件已被外部修改：[重新加载放弃本地改动] / [忽略并保留当前编辑]」**。
- **保存策略（`Ctrl+S`）**：写入前更新 `last_disk_hash`，采用临时文件同目录写入 + `rename`（或保持原权限写回，兼容软链接文件如 `~/Share/lib` 下可能存在的符号链接，遇到 symlink 时写向 `fs::canonicalize` 目标以免破坏软链！）。

---

## 2. 类 VS Code 工作区文件内容搜索与替换（`viewer-search`，`Ctrl+Shift+F`）

### 2.1 输入查询契约

```rust
#[derive(Debug, Clone, Default)]
pub struct ContentSearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,          // Aa
    pub whole_word: bool,              // ab
    pub use_regex: bool,               // .*
    pub include_globs: String,         // 逗号分隔，如 "*.rs, docs/"
    pub exclude_globs: String,         // 逗号分隔，叠加工作区默认 exclude_dirs
    pub max_matches: usize,            // 默认 5_000，防海量命中撑爆内存
    pub max_file_bytes: u64,           // 默认 2 MiB，跳过超大单文件
}

#[derive(Debug, Clone)]
pub struct FileSearchGroup {
    pub path: PathBuf,
    pub relative_path: String,         // 相对工作区根
    pub file_name: String,
    pub repo_id: Option<RepoId>,
    pub matches: Vec<LineMatch>,
}

#[derive(Debug, Clone)]
pub struct LineMatch {
    pub line_number: usize,            // 1-based
    pub line_preview: String,          // 超长压缩行自动围绕首命中截断至 240 字符
    pub highlight_ranges: Vec<Range<usize>>, // line_preview 内的 UTF-8 字节高亮区间
}

#[derive(Debug, Clone)]
pub struct ContentSearchResult {
    pub groups: Vec<FileSearchGroup>,
    pub total_matches: usize,
    pub truncated: bool,
    pub elapsed_ms: u64,
}
```

### 2.2 Ripgrep 后台并发管线设计
1. **正则编译（`grep-regex::RegexMatcherBuilder`）**：
   - `case_insensitive(!query.case_sensitive)`
   - `word(query.whole_word)`
   - `fixed_strings(!query.use_regex)`
   - 正则语法错误时立即返回 `SearchError::InvalidRegex(msg)` 供搜索栏红色 inline 提示，不崩溃。
2. **并行目录遍历（`ignore::WalkBuilder`）**：
   - 从工作区所有去重根路径出发，开启 `git_ignore(true)`、`hidden(false)`（支持搜 `.env.example` 等配置文件，同时在 `filter_entry` 中硬屏蔽 `.git` 与 `workspace.exclude_dirs`）；
   - 应用 `include_globs` / `exclude_globs`（使用 `ignore::overrides::OverrideBuilder`）；
   - 通过 `WalkParallel` 多线程并行扫描，每个文件使用 `grep_searcher::SearcherBuilder::new().binary_detection(BinaryDetection::quit(b'\x00'))` 自动跳过二进制文件。
3. **实时取消与上限控制**：
   - 每个文件开始前检查 `cancel_generation.load(Ordering::Relaxed) != my_gen` 立刻返回 `WalkState::Quit`；
   - 原子累加 `total_matches`，达到 `max_matches` 时置 `truncated = true` 并停止遍历；
   - 最终结果按 `relative_path` 稳定排序后一次性或分批推送给 UI。

### 2.3 工作区全局替换安全契约
- 仅在用户显式点击「全部替换」（且 `total_matches > 0`）时执行；
- 对已打开在编辑器中的脏文档，直接替换内存草稿（保留 Undo 能力与未保存状态，不绕过用户强制落盘）；
- 对未打开的磁盘文件，按与搜索完全一致的正则逐文件读取 -> 替换 -> 校验无二进制异常 -> 写回磁盘（妥善解析软链接目标），返回汇总统计 `ReplaceSummary { files_modified, replacements, failed_files }`。

---

## 3. 工作区文件名快开（`Ctrl+P`）

- 维护当前工作区经 `exclude_dirs` 过滤后的内存路径索引 `Vec<IndexedFile { path, rel_path, file_name, repo_id }>`，工作区切换或收到 `WatchSignal::TreeChanged` 时后台异步刷新。
- 使用 `nucleo_matcher::Matcher`（Helix 编辑器同源极速模糊匹配器）对 `rel_path` 打分排序，返回 Top 50 命中项；
- 选中回车在当前活跃分屏打开文档，按 `Ctrl+Enter` 或点击右侧 `◫` 在右侧分屏打开文档。

---

## 4. 单元测试验收清单（`viewer-search`）

1. `content_search_case_word_regex_options`：验证 `Aa`、`ab`、`.*` 以及非法正则返回清晰错误。
2. `content_search_skips_binary_and_excluded_dirs`：验证含 `\0` 的二进制文件与 `node_modules/`、`target/` 下文件被跳过。
3. `content_search_respects_include_exclude_globs_and_truncation`：验证 `*.rs` 过滤、`max_matches` 截断与 `generation` 取消机制。
4. `content_search_long_minified_line_excerpt`：验证 50KB 单行压缩 JS 命中时 `line_preview` 正确裁剪且 `highlight_ranges` 不越界、不切裂 UTF-8 字符。
5. `quick_open_fuzzy_ranking`：验证 `fus/auth` 优先命中 `fusion-server/src/auth.rs` 且非 Git 共享文档 `docs/architecture.md` 正常纳入检索。
