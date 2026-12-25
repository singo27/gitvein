# SDD-08：跨平台统一右键菜单体系与文件树轻量文件管理

> 对应 Crate：`crates/gitvein-workspace`、`crates/gitvein-ui`  
> 核心原则：**全平台统一采用 `gpui-component` 主题化 `PopupMenu`（不引入 OS 原生菜单分叉），通过窗口级单实例托管层覆盖全部 9 大交互表面；Git Graph 严格坚守纯只读审阅边界，文件树补充受根目录围栏保护的轻量文件管理操作；明确不包含鼠标中键关闭标签页。**

---

## 1. 设计目标与产品边界

### 1.1 已确认的产品决策
1. **统一 `PopupMenu` 视觉体系**：Linux / macOS / Windows 全部渲染 `gpui-component 1.1.0` 的 `PopupMenu` / `PopupMenuItem`，天然跟随 GitVein 的 16 套暗/亮主题预设、`ui_scale` 全局缩放与中英双语（`zh_cn` / `en_us`）。
2. **文件树加入轻量文件管理**：在「打开 / 分屏 / 复制路径 / 系统定位 / 查看 Git 历史」之外，新增 **新建文件、新建文件夹、重命名、删除（优先移入系统回收站）** 4 项高频文件管理操作，全部受根目录围栏、软链接安全、脏编辑器联动与异步后台执行保护。
3. **显式排除项（Non-Goals）**：
   - **不添加鼠标中键点击关闭标签页**。
   - **不在 Git Graph 右键引入任何 Git 写操作**（无 `checkout` / `reset` / `commit` / `cherry-pick` / `rebase` / `stash` 写入，恪守 `git-graph-core` 纯只读定位）。
   - **不向用户仓库写入任何元数据/配置/索引文件**（零仓库污染铁律）。
   - **不做 OS 原生 `NSMenu` / Win32 `TrackPopupMenu` 双轨实现**（包括代码编辑器内也统一收口到主题化 `PopupMenu`）。

---

## 2. 统一右键宿主架构（`crates/gitvein-ui/src/context_menu.rs`）

### 2.1 为什么不给所有虚拟行直接套 `ContextMenuExt`
GitVein 存在 5 个高频虚拟滚动列表（`uniform_list`）：文件树、Git Graph 提交列表、Inspector 变动文件、Diff 视图行、全局搜索结果。若为每个虚拟行套用 `ContextMenuExt`：
- 虚拟滚动期间行组件会回收/复用，容易造成弹出态丢失或重复闭包分配；
- 不同视图各自维护菜单状态会导致多个右键菜单同时叠层；
- 右键点击未选中行时，不易维持「右键临时焦点高亮」与「左键原有选中态」的正交分离（例如 Git Graph 正在进行双提交对比时，右键第三行复制其 Hash 不应破坏当前对比态）。

### 2.2 窗口级单实例 `ContextMenuHost` 设计

在 `WorkbenchWindow` 中持有唯一的 `context_menu: ContextMenuHost`，所有子视图（`GitGraphView`、`DocumentView`、`ContentSearchView`、`SettingsModal` 等）通过事件或统一回调向宿主请求打开菜单：

```rust
/// 全窗口唯一右键菜单目标标识（用于渲染非破坏性右键高亮与分发动作）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    WorkspaceRailItem { workspace_id: String },
    WorkspaceRailEmpty,
    FileTreeFile { root: PathBuf, path: PathBuf, repo_id: Option<RepoId> },
    FileTreeDir { root: PathBuf, path: PathBuf, is_root: bool, repo_id: Option<RepoId> },
    FileTreeEmpty { root: Option<PathBuf> },
    DockDocTab { path: PathBuf },
    DockGraphTab { repo_id: RepoId },
    EditorText { path: PathBuf, line: Option<usize>, is_markdown: bool, is_dirty: bool },
    MarkdownPreview { path: PathBuf },
    GitGraphCommit { repo_id: RepoId, commit_hash: String },
    GitGraphUncommitted { repo_id: RepoId },
    GitInspectorFile { repo_id: RepoId, repo_root: PathBuf, rel_path: String, is_deleted: bool },
    GitDiffLine { repo_id: RepoId, repo_root: PathBuf, rel_path: String, new_lineno: Option<usize>, hunk_index: usize },
    SearchFileGroup { path: PathBuf },
    SearchMatchRow { path: PathBuf, line_number: usize },
    StatusBarRepo { repo_id: RepoId },
    SettingsPathCard { path: PathBuf },
}

pub struct ContextMenuHost {
    menu: Option<Entity<PopupMenu>>,
    position: Point<Pixels>,
    target: Option<ContextTarget>,
    _dismiss_sub: Option<Subscription>,
}
```

### 2.3 生命周期、定位与交互规范
- **单实例互斥**：调用 `open_at(position, target, builder, window, cx)` 时先关闭前一个菜单（释放订阅与高亮态），再创建新 `Entity<PopupMenu>` 并订阅 `DismissEvent`。
- **视口防裁切渲染**：在 `WorkbenchWindow::render` 顶层叠加 `deferred(...).with_priority(1)` 浮层，内部使用 `gpui::anchored().position(pos).snap_to_window_with_margin(px(8.0))`，确保在窗口右下边缘右键时菜单自动贴边/翻转，永不裁切。
- **统一收起时机**：点击菜单外任意位置、按 `Esc`（`DismissOverlay` 优先关闭右键菜单，不穿透关闭下方弹窗或搜索条）、开始滚轮滚动虚拟列表、切换工作区或打开模态弹窗时自动关闭并清空 `target`。
- **非破坏性右键高亮**：当 `target` 匹配某虚拟行时，该行渲染细边框高亮（如 `primary` 55% 描边 + 8% 浅底），菜单关闭后立即恢复，**不篡改左键选中状态**。
- **键盘无障碍唤起**：支持 `Shift+F10`（`ShowContextMenu`）在当前焦点面板的活动项处弹出对应 `PopupMenu`。
- **代码编辑器 (`Editor`) 统一收口**：
  - `gpui-component 1.1.0` 的 `Editor` 默认触发 `NativeMenu`。通过 `.context_menu(|_, _, _| NativeMenu::new())` 屏蔽默认 `NativeMenu`，在编辑器容器上监听 `MouseButton::Right`，结合 `EditorState::context_menu_capabilities()` 与 `EditorState::context_menu_hit()`（可精确取得行号 `row` 与行号槽/正文区域）打开统一主题化 `PopupMenu`；
  - 顶部保留标准编辑项（剪切 / 复制 / 粘贴 / 全选，通过 `action_context(editor_focus_handle)` 分发给 `EditorState` 原生动作），下方通过分隔线追加 GitVein 业务操作。

---

## 3. 全应用 9 大交互表面菜单矩阵

所有菜单项均按「主动作 → 视图/导航 → 复制/外部 → 危险/移除」分组，组间用 `separator()` 清晰分隔。

### 3.1 Workspace Rail（`crates/gitvein-ui/src/workbench/workspace_rail.rs`）
- **工作区图标**：
  1. 切换到此工作区（当前已激活时禁用）
  2. 重新扫描工作区与仓库
  3. ---
  4. 复制根目录路径（多根目录时为子菜单）
  5. 在系统文件管理器中显示（多根目录时为子菜单）
  6. ---
  7. 在设置中编辑此工作区（直达 `SettingsSection::Workspaces` 并预选该项）
  8. 上移 / 下移工作区顺序（首/尾项自动禁用）
  9. 移除工作区（`danger()`，仅从 `config.toml` 移除配置，**绝不删除磁盘目录**；若为当前活跃工作区且存在脏文档，先走保存确认流）
- **Rail 空白区**：添加文件夹工作区、导入 `.code-workspace`、打开设置中心。

### 3.2 文件树侧边栏（`crates/gitvein-ui/src/workbench/file_tree.rs`）
- **文件行**：
  1. 打开 / 在对侧分屏打开
  2. *(Markdown 文件)* 以预览模式打开 / 以源码编辑模式打开
  3. *(归属某 Git 仓)* 查看文件 Git 历史
  4. ---
  5. 在同目录新建文件 / 在同目录新建文件夹
  6. 重命名…
  7. 删除…（`danger()`，弹出确认框，优先移入系统回收站）
  8. ---
  9. 复制相对路径 / 复制绝对路径 / 复制文件名
  10. ---
  11. 在系统文件管理器中显示（`cx.reveal_path`）
  12. 使用系统默认程序打开（`cx.open_with_system`）
- **目录行（非工作区根目录）**：
  1. 展开 / 折叠 / 折叠当前子树
  2. 在此目录下搜索内容（打开 `ContentSearchView` 并预填相对路径过滤）
  3. *(Git 仓库根或含仓库标识)* 打开 Git Graph / 刷新仓库状态
  4. ---
  5. 新建文件… / 新建文件夹…
  6. 重命名…（`.git` 目录强制禁用）
  7. 删除…（`danger()`，`.git` 目录强制禁用，弹出确认框）
  8. ---
  9. 复制相对路径 / 复制绝对路径
  10. 在系统文件管理器中显示
- **工作区根目录顶栏 / 树空白区**：
  1. 新建文件… / 新建文件夹…（创建在该根目录下）
  2. 在此根目录搜索内容
  3. *(根目录本身为 Git 仓)* 打开 Git Graph
  4. ---
  5. 刷新文件树 / 全部折叠目录
  6. 复制根目录路径 / 在系统文件管理器中显示
  7. 编辑工作区设置

### 3.3 Dock 标签页（`DocumentView::title` & `GitGraphView::title`）
> 通过 `Panel::title()` 根元素捕获右键事件并交由 `WorkbenchWindow` 构建菜单；**不实现鼠标中键关闭**。所有批量关闭严格复用 `request_close_*` 脏文档保存守卫。

- **文档标签页**：
  1. 关闭（`Ctrl+W` / `Cmd+W`）
  2. 关闭其他标签页
  3. 关闭右侧标签页
  4. 关闭全部标签页
  5. ---
  6. 在对侧分屏打开 / 移至对侧分屏
  7. *(已修改)* 保存（`Ctrl+S` / `Cmd+S`）
  8. *(Markdown)* 切换预览 / 编辑（`Ctrl+Shift+V` / `Cmd+Shift+V`）
  9. *(归属 Git 仓)* 查看文件 Git 历史
  10. ---
  11. 复制相对路径 / 复制绝对路径 / 复制文件名
  12. 在系统文件管理器中显示
- **Git Graph 标签页**：
  1. 关闭 / 关闭其他标签页 / 关闭右侧标签页 / 关闭全部标签页
  2. ---
  3. 刷新提交图
  4. 切换详情面板位置（底部 ↔ 右侧）
  5. ---
  6. 复制仓库路径 / 在系统文件管理器中显示仓库根目录

### 3.4 代码编辑器 & Markdown 预览区（`crates/gitvein-ui/src/editor/mod.rs`）
- **源码编辑态（统一 `PopupMenu`）**：
  1. 剪切 / 复制 / 粘贴 / 全选（禁用态与 `EditorState::context_menu_capabilities()` 同步）
  2. ---
  3. 保存（`Ctrl+S` / `Cmd+S`）
  4. 查找（`Ctrl+F` / `Cmd+F`）/ 替换（`Ctrl+H` / `Cmd+Opt+F`）
  5. *(Markdown)* 切换到预览模式
  6. ---
  7. *(命中行号时)* 复制 `path:line` 引用
  8. *(归属 Git 仓)* 查看当前文件 Git 历史
  9. 复制相对路径 / 复制绝对路径 / 在系统文件管理器中显示
- **Markdown 预览态（`TextView::markdown` 区域）**：
  1. 复制选中文本 / 复制全部 Markdown 源码
  2. ---
  3. 切换到源码编辑模式
  4. *(归属 Git 仓)* 查看当前文件 Git 历史
  5. 复制相对路径 / 复制绝对路径 / 在系统文件管理器中显示

### 3.5 Git Graph 提交行（`crates/gitvein-ui/src/git_graph/mod.rs`，纯只读）
- **普通 Commit 行**：
  1. 复制完整 Hash（40 位）
  2. 复制短 Hash
  3. 复制提交标题 / 复制完整提交信息（含 Body）
  4. 复制摘要（`<short_hash> <subject>`）
  5. ---
  6. 设为对比基准（`Set as Compare Base`）
  7. *(当前已选中其他 Commit 时)* 与当前选中提交对比（`Compare with <short_hash>`）
  8. *(处于对比态时)* 清除对比
  9. ---
  10. 按此作者筛选提交
  11. *(该提交包含分支/Tag Ref 时)* 子菜单：按 Ref 筛选 / 复制 Ref 名称
  12. *(存在父提交时)* 跳转到父提交（Merge Commit 多父提交展开为子菜单）
  13. *(存在筛选条件时)* 清除所有筛选
- **顶部 `Uncommitted Changes` 虚拟行**：
  1. 审阅工作树改动（选中并聚焦 Inspector）
  2. 刷新工作树状态
  3. 在系统文件管理器中显示仓库根目录

### 3.6 Git Graph Inspector（`crates/gitvein-ui/src/git_graph/inspector.rs`）
- **变动文件行**：
  1. 打开工作区文件编辑 / 在对侧分屏打开（已删除文件时自动禁用）
  2. 筛选此文件的提交历史
  3. ---
  4. 复制仓库相对路径 / 复制绝对路径 / 复制文件名
  5. 在系统文件管理器中显示（文件存在时启用）
- **Commit 元信息区（Hash / Author / Parents）**：
  1. 复制完整 Hash / 复制作者与邮箱 / 跳转父提交

### 3.7 Git Diff 视图（`crates/gitvein-ui/src/git_graph/diff_view.rs`）
- **Diff 代码行 / Hunk 标题行**：
  1. 复制当前行代码（自动去除 `+`/`-`/` ` Diff 前缀）
  2. 复制当前 Hunk（标准 Unified Diff 格式，含 `@@ ... @@` 头部）
  3. 复制整个文件 Diff
  4. ---
  5. *(存在 `new_lineno` 且工作区文件存在)* 在编辑器中跳转到第 N 行（自动打开文件并 `jump_line`）
  6. 切换 Diff 视图模式（并排 ↔ Inline）

### 3.8 全局内容搜索结果（`crates/gitvein-ui/src/search/mod.rs`）
- **文件分组行**：
  1. 打开文件 / 在对侧分屏打开
  2. 折叠 / 展开此文件结果 / 全部折叠 / 全部展开
  3. *(归属 Git 仓)* 查看文件 Git 历史
  4. ---
  5. 复制相对路径 / 复制绝对路径 / 在系统文件管理器中显示
- **匹配行**：
  1. 打开并跳转到该行 / 在对侧分屏打开并跳转
  2. ---
  3. 复制匹配行文本
  4. 复制 `path:line` 引用

### 3.9 辅助交互面
- **状态栏仓库/分支区域（`statusbar.rs`）**：复制当前分支名、打开 Git Graph、刷新仓库。
- **设置中心路径卡片（`settings/advanced.rs`）**：复制 `config.toml` / `state.json` / 软链接目标路径、在系统文件管理器中显示。

---

## 4. 文件树轻量文件管理详细契约（安全与一致性设计）

### 4.1 纯 Rust 无 UI 领域层（`crates/gitvein-workspace/src/fs_ops.rs`）
所有文件系统写操作下沉到 `gitvein-workspace`（无 GPUI 依赖，支持完整无头单测），提供强类型接口与错误枚举：

```rust
#[derive(Debug, thiserror::Error)]
pub enum FsOpError {
    #[error("invalid entry name: {0}")]
    InvalidName(String),
    #[error("path escapes workspace roots: {0}")]
    OutsideWorkspaceRoots(PathBuf),
    #[error("refusing to modify protected git metadata: {0}")]
    ProtectedGitPath(PathBuf),
    #[error("target already exists: {0}")]
    AlreadyExists(PathBuf),
    #[error("cannot modify workspace root directly: {0}")]
    WorkspaceRootProtected(PathBuf),
    #[error("trash unavailable: {0}")]
    TrashUnavailable(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub enum DeleteMode {
    /// 默认：移入操作系统回收站（Linux FreeDesktop Trash / macOS Trash / Windows Recycle Bin）
    Trash,
    /// 仅在用户显式二次确认（例如回收站不可用时）允许永久删除
    Permanent,
}

pub fn validate_entry_name(name: &str) -> Result<(), FsOpError>;
pub fn ensure_within_roots(path: &Path, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsOpError>;
pub fn create_file_safe(parent_dir: &Path, name: &str, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsOpError>;
pub fn create_dir_safe(parent_dir: &Path, name: &str, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsOpError>;
pub fn rename_entry_safe(target: &Path, new_name: &str, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsOpError>;
pub fn delete_entry_safe(target: &Path, allowed_roots: &[PathBuf], mode: DeleteMode) -> Result<(), FsOpError>;
```

### 4.2 强制安全不变量
1. **名称合法性校验（`validate_entry_name`）**：
   - 拒绝空字符串/纯空白、`.`、`..`、包含路径分隔符 `/` 或 `\`、包含 NUL/控制字符，以及 Windows 非法保留名与末尾点/空格；
   - 拒绝名称为 `.git`（避免破坏仓库元数据）。
2. **根目录围栏与软链接逃逸防护（`ensure_within_roots`）**：
   - 校验操作目标的**父目录**经 `fs::canonicalize` 后必须位于当前活跃工作区的 `allowed_roots`（规范化后）之下；
   - 禁止对工作区根目录本身以及 `.git` 目录（或其内部任意子路径）执行重命名与删除。
3. **非破坏性创建**：
   - `create_file_safe` 使用 `OpenOptions::new().write(true).create_new(true)`，内核级防竞态覆写；
   - `create_dir_safe` 使用 `fs::create_dir`，已存在直接返回 `FsOpError::AlreadyExists`。
4. **重命名冲突与大小写兼容**：
   - 检测目标路径是否已存在；在 macOS/Windows 大小写不敏感文件系统上，若原路径与新路径仅大小写不同（`same_file` / 规范化等价），通过临时中转名或直接允许重命名而不误报 `AlreadyExists`。
5. **删除安全与软链接保护**：
   - 默认优先走系统回收站（推荐引入轻量无守护进程的 `trash` crate，支持 Linux / macOS / Windows 三端标准回收站）；若目标挂载点不支持回收站，弹窗明确说明原因，仅当用户显式勾选/确认后才允许 `DeleteMode::Permanent`。
   - **软链接删除原则**：使用 `fs::symlink_metadata` 判定，若目标自身是符号链接，**仅移除链接本身**，绝不跟随并递归删除指向的目标目录。
6. **零主线程 I/O**：全部 4 项操作均通过 `cx.background_executor().spawn(...)` 异步执行，失败时以 Toast / 对话框内联报错展示，不阻塞 UI。

### 4.3 弹窗交互与已打开编辑器联动
- **输入弹窗（新建文件 / 新建文件夹 / 重命名）**：
  - 复用 `save_prompt.rs` 的轻量居中模态框视觉规范，内置单行 `Input`、实时校验提示、回车确认 / `Esc` 取消；
  - 重命名文件时自动预填原名并优先选中主干名（不含扩展名）。
- **删除确认弹窗**：
  - 明确展示目标类型（文件 / 文件夹 / 符号链接）、相对路径与「移入系统回收站」提示；
  - 自动扫描 `DockManager::open_document_paths()`：若被删文件（或被删目录前缀下）存在**已打开且未保存的脏文档**，在确认框中以警告色列出受影响文档名。
- **操作完成后状态同步**：
  - **新建文件**：自动展开父目录 → 异步刷新父目录节点 → 自动在当前 Dock 组打开该新文件。
  - **新建文件夹**：自动展开父目录 → 异步刷新父目录节点（若 Watcher 处于 `NonRecursive` 模式，自动触发 `watch_new_subdirs` 挂载新目录监听）。
  - **重命名**：若文件或其子目录内文件已在 Dock 打开，原地迁移 `DockManager` 索引及 `DocumentView` 的 `path` / `rel_path` / `title` / 语言高亮（**保留未保存内容与 Undo 历史**），随后异步刷新父目录节点。
  - **删除**：关闭已删除路径（含目录前缀）对应的已打开文档标签页并清理 `DockManager` 映射，异步刷新父目录节点；若影响 Git 仓工作树则触发对应仓库状态刷新。

---

## 5. 双语 i18n 契约（`crates/gitvein-ui/src/i18n.rs`）

在 `UiStrings` 中新增 `pub context_menu: ContextMenuStrings` 与 `pub fs_dialog: FsDialogStrings`，所有右键菜单项标签、子菜单名、确认框文案、校验错误与操作成功 Toast（如「已复制完整 Hash」「已移入回收站」）全部提供完整的 `zh_cn` / `en_us` 译文，禁止在渲染代码中硬编码单语字符串。

---

## 6. 分波次交付规划与验收门禁

### Wave A：统一基础设施 + 三大高频核心面
- 新增 `crates/gitvein-ui/src/context_menu.rs`（`ContextMenuHost`、`ContextTarget`、锚点防裁切渲染、单实例互斥、`Esc`/滚动自动收起、非破坏性右键高亮）。
- 扩展 `crates/gitvein-ui/src/i18n.rs` 右键与文件操作双语字典。
- 落地 **文件树（含 `crates/gitvein-workspace/src/fs_ops.rs` + 新建/重命名/删除弹窗 + 编辑器路径联动）**、**Dock 标签页（不含中键关闭，批量关闭走脏保存守卫）**、**Git Graph 提交行 & Uncommitted 行**。

### Wave B：审阅与编辑深度联动
- 落地 **Inspector 变动文件 & 元信息**、**Diff 视图（复制行 / 复制 Unified Hunk / 复制整文件 Diff / 跳转编辑器对应行）**、**代码编辑器统一 `PopupMenu`（屏蔽 `NativeMenu`，融合原生剪切/复制/粘贴/全选 + GitVein 业务项） & Markdown 预览区**、**全局搜索结果（文件组 + 匹配行 `path:line` 复制）**。

### Wave C：边角入口、键盘唤起与验收收尾
- 落地 **Workspace Rail**、**状态栏**、**设置中心路径卡片** 及 `Shift+F10` 键盘唤起支持。
- 补充纯逻辑单元测试覆盖：
  - `gitvein-workspace::fs_ops`：合法/非法名称、`.git` 保护、根目录围栏与软链接逃逸拦截、冲突防覆盖、符号链接本身删除不伤目标目录、大小写重命名兼容。
  - `gitvein-ui`：Dock 批量关闭计划（其他/右侧/全部）与脏文档收集、Diff Hunk 统一补丁格式化与行前缀剥离、Commit 摘要与 `path:line` 格式化、双语 i18n 字段非空校验。

### 退出验收门禁
1. `cargo test --workspace` 全部通过（含新增 `fs_ops` 与右键辅助逻辑单元测试）。
2. `cargo clippy --workspace --all-targets -- -D warnings` 零警告。
3. 人工/冒烟验证：在暗/亮主题与 `80%–150%` 缩放下，全 9 大区域右键菜单样式一致、窗口四边不裁切、任意时刻至多弹出 1 个菜单、Git Graph 右键不破坏双提交对比态、文件树新建/重命名/删除与已打开编辑器联动无残留且零主线程卡顿。
