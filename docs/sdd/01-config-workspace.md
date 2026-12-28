# SDD-01：配置持久化、工作区模型、嵌套仓发现与文件监听

> 对应 Crate：`crates/viewer-config`、`crates/viewer-workspace`

---

## 1. 配置与会话态分离契约（`viewer-config`）

核心硬约束：**绝不在任何用户业务仓库或工作区目录下创建配置文件、数据库或缓存目录。**

### 1.1 文件路径解析优先级

| 文件 | 路径解析规则 | 用途 |
| :--- | :--- | :--- |
| **`config.toml`**（静态配置） | 1. 环境变量 `VIEWER_CONFIG_PATH`（若设置）<br>2. Linux: `$XDG_CONFIG_HOME/viewer/config.toml`（回退 `~/.config/viewer/config.toml`）<br>3. macOS: `~/Library/Application Support/viewer/config.toml`<br>4. Windows: `%APPDATA%\viewer\config.toml` | 工作区定义、排除规则、UI 偏好；天然支持软链接至 `~/Share/lib/` 跨机同步 |
| **`state.json`**（易变会话态） | 1. Linux: `$XDG_STATE_HOME/viewer/state.json`（回退 `~/.local/state/viewer/state.json`）<br>2. macOS: `~/Library/Application Support/viewer/state.json`<br>3. Windows: `%LOCALAPPDATA%\viewer\state.json` | 窗口几何位置、活跃工作区 ID、各工作区 `DockAreaState` 布局、各工作区最近查看的 `repo_id` |

### 1.2 `config.toml` Rust 数据契约

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_version")]
    pub version: u32, // 当前为 1
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub discovery: DiscoveryConfig,
    #[serde(default)]
    pub git: GitViewConfig,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    pub theme: ThemeMode,                // Dark | Light | System (默认 Dark)
    pub font_family: Option<String>,     // 编辑器/Diff 等宽字体
    pub font_size: f32,                  // 默认 13.0
    pub default_diff_mode: DiffMode,     // SideBySide | Inline (默认 SideBySide)
    pub default_inspector_pos: InspectorPos, // Bottom | Right (默认 Bottom)
    pub workspace_panel_pos: WorkspacePanelPos, // Right | Top (默认 Right)
    pub sidebar_width: f32,              // 默认 280.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConfig {
    pub max_depth: usize,                // 默认 4
    pub max_dirs: usize,                 // 默认 4_000（借鉴 githalo）
    pub follow_symlinks: bool,           // 默认 false
    pub exclude_dirs: Vec<String>,       // 全局排除目录名列表
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitViewConfig {
    pub initial_commit_batch: u32,       // 默认 500
    pub commit_page_size: u32,           // 默认 1000
    pub watch_debounce_ms: u64,          // 默认 250
    pub max_diff_file_bytes: usize,      // 默认 2 * 1024 * 1024 (2 MiB)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    pub id: String,                      // 唯一标识，如 "fusion"
    pub name: String,                    // 展示名，如 "Fusion"
    pub short_label: Option<String>,     // 左侧 Rail 2 字符缩写，缺省自动取 name 前 2 字符
    #[serde(default)]
    pub roots: Vec<String>,              // 支持 "~/" 展开
    pub code_workspace: Option<String>,  // 可选绑定 .code-workspace 文件路径
    pub max_depth: Option<usize>,        // 覆盖全局 max_depth
    #[serde(default)]
    pub exclude_dirs: Vec<String>,       // 追加排除目录（与全局合并，如 ["dev-data", "logs", "temp"]）
}
```

### 1.3 `.code-workspace` 解析规则
- 使用 `json5::from_str` 解析（兼容 VS Code 常见的 `//` 注释与尾逗号）。
- 提取 `folders: Vec<{ path: String, name: Option<String> }>`，以 `.code-workspace` 所在目录为基准解析相对路径并 `canonicalize`。
- 若配置中同时包含 `roots` 与 `code_workspace`，合并去重；若某 `folder.path` 是父目录且包含了其他子项（例如 `ginko.code-workspace` 里既有 `"."` 又有 `"ginko"`），构建文件树时只保留最顶层根，避免同一文件在树中重复出现。
- `config.toml` 不存在时自动生成含默认排除规则的空配置，不崩溃；保存 `state.json` 一律采用「写入同目录 `.tmp` + `fs::rename`」原子替换。

---

## 2. 递归多仓与嵌套仓发现算法（`viewer-workspace`）

直接借鉴 `chobitsX/githalo/client/src/nested.rs` 的有界 BFS 骨架，但做 **2 项关键改造**以适配 `~/Share` 的全部 4 种目录形态：

### 2.1 与 GitHalo `nested.rs` 的关键差异改造
1. **包含根目录自身**：GitHalo 的 `scan_nested_repos` 跳过 `root` 本身；而我们的工作区既可能是非 Git 容器（`fusion`、`ginko-workspace`），也可能是根即仓库（`mirageo`、`lib`）。因此首先检测 `root/.git` 是否存在（支持 `.git` 目录与 `.git` 指针文件）。
2. **发现 `.git` 后继续下探至 `max_depth`**：GitHalo 在遇到 `.git` 后立即停止向下递归；但在 `~/Share/lib` 下，`lib/.git` 内部还嵌套了独立仓库 `lib/proxy/.git`。因此发现一个仓后记录 `parent_repo = current_enclosing_repo`，然后继续将该目录的非排除子目录压入 BFS 队列（只要 `depth < max_depth` 且 `visited_dirs < max_dirs`）。

### 2.2 发现输出结构与默认排除清单

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoKind {
    Normal,     // .git 是目录
    Worktree,   // .git 是文件且 gitdir 指向 .../worktrees/...
    Submodule,  // .git 是文件且 gitdir 指向 .../modules/...
}

#[derive(Debug, Clone)]
pub struct DiscoveredRepo {
    pub id: RepoId,                   // canonical root_path 的稳定哈希
    pub name: String,                 // 相对工作区展示名，如 "fusion-server"、"lib"、"lib/proxy"
    pub root_path: PathBuf,           // 规范化绝对路径
    pub git_dir: PathBuf,             // 解析 .git 指针后的真实 gitdir（供 Watcher 监听）
    pub kind: RepoKind,
    pub parent_repo: Option<RepoId>,  // 嵌套仓指向父仓（如 lib/proxy -> Some(lib)）
}

#[derive(Debug, Clone)]
pub struct WorkspaceDiscovery {
    pub root_repo_id: Option<RepoId>, // 若工作区根本身就是 Git 仓（lib/mirageo），绑定顶行胶囊
    pub repos: Vec<DiscoveredRepo>,
    pub truncated: bool,              // 超过 max_dirs 时标记
}
```

**默认 `SKIP_DIRS`**（合并自 GitHalo `nested.rs` + `~/Share` 实测）：
`[".git", ".hg", ".svn", "node_modules", "target", "dist", "build", "out", ".next", ".nuxt", "vendor", "Pods", "venv", ".venv", "__pycache__", ".gradle", ".idea", ".vscode", ".cache", ".cargo", ".turbo", ".parcel-cache", "coverage", "DerivedData", "tmp"]`

### 2.3 文件到仓库的归属解析（`resolve_repo_for_path`）
- 将工作区所有 `DiscoveredRepo` 按 `root_path.components().count()` **降序**排列；
- 给定工作区任意文件路径 `p`，返回第一个满足 `p.starts_with(&repo.root_path)` 的 `RepoId`；
- 效果保证：
  - `~/Share/lib/proxy/VPS.md` → `lib/proxy`（最内层嵌套仓，不误判给 `lib`）
  - `~/Share/lib/DEBIAN.md` → `lib`
  - `~/Share/repo/e-commerce/fusion/docs/architecture.md` → `None`（非 Git 共享文档）

---

## 3. 纯文件树模型（懒加载 + 行内仓库绑定）

```rust
#[derive(Debug, Clone)]
pub struct FileTreeNode {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub repo_root: Option<RepoId>,    // 若此目录正好是某个 DiscoveredRepo 的根，则渲染行尾 [⎇ branch ~N]
    pub expanded: bool,
    pub children_loaded: bool,        // 懒加载：目录未展开前不读磁盘子项
    pub children: Vec<FileTreeNode>,
}
```

- **排序规则**：同级目录排在文件前；各自按名称大小写不敏感字典序排序；隐藏文件默认可见（如 `.gitignore`、`.env.example`，但 `.git` 始终隐藏），命中 `exclude_dirs` 的目录默认不进入文件树。
- **性能保护**：单目录超过 `5,000` 个直接子项时截断并追加占位节点提示「目录包含过多文件，请使用 Ctrl+P 搜索」。

---

## 4. 文件系统与 `.git` 防抖监听契约

### 4.1 生命周期与资源隔离
- **仅监听当前活跃工作区**：切换工作区时立即销毁旧 `Debouncer` 并为新工作区建立监听，避免后台休眠工作区空耗 Linux `inotify` watches。
- **双轨监听 + 降级保护**：
  1. 优先尝试对工作区根及已发现目录注册非排除路径的监听（启动前统计目录数，若预计超过阈值 `8_000` 目录或 `notify::watch` 返回 `ENOSPC` / `MaxFilesWatch`，自动降级为**「仅监听每个已发现仓库的 `.git` 关键文件（`HEAD`、`index`、`packed-refs`、`refs/`） + 窗口重新获得焦点时轻量刷新工作树」**，并在状态栏给出温和提示）。

### 4.2 事件分类与精准防抖路由（`250ms` 窗口）

```rust
pub enum WatchSignal {
    /// 某仓库的 HEAD / refs / index / stash 发生变更 -> 重算该仓 RepoSummary + 已打开的 Graph Tab
    GitMetaChanged { repo_ids: Vec<RepoId> },
    /// 某仓库工作树文件修改 -> 刷新该仓 dirty 计数（+ 已打开的 Uncommitted 视图）
    WorktreeChanged { repo_ids: Vec<RepoId>, paths: Vec<PathBuf> },
    /// 工作区目录增删 -> 局部刷新文件树受影响的父目录 + 检查是否有新 .git 仓增删
    TreeChanged { parent_dirs: Vec<PathBuf> },
    /// 当前编辑器已打开的文件在磁盘变动 -> 通知编辑器执行自动重载或冲突横幅
    OpenFileModified { paths: Vec<PathBuf> },
}
```

- **严格过滤噪音**：所有命中 `.git/objects/**`、`.git/logs/HEAD` 临时锁文件（`*.lock`）以及 `exclude_dirs` 的事件在 Watcher 线程直接丢弃，不进入防抖缓冲。

---

## 5. 单元测试验收清单（`viewer-config` + `viewer-workspace`）

1. `config_toml_roundtrip_and_tilde_expansion`：验证 `~/` 展开、`VIEWER_CONFIG_PATH` 优先级、缺省值补全与 `state.json` 原子写入。
2. `code_workspace_jsonc_parsing`：验证含注释和尾逗号的 `ginko.code-workspace` 解析及重叠父子目录去重。
3. `nested_repo_discovery_and_longest_prefix`：用 `tempfile` 构造 `lib/.git` + `lib/proxy/.git` + `fusion/{docs,a/.git,b/.git,node_modules/x/.git}`，验证 `lib/proxy` 被识别且 `parent_repo == Some(lib)`、`node_modules/x` 被剪枝、`resolve_repo_for_path` 精确命中内层仓。
4. `worktree_and_submodule_git_file_parsing`：验证 `.git` 为 `gitdir: ...` 指针文件时能正确解析真实 `git_dir` 并判定 `RepoKind`。
5. `watcher_debounce_and_lockfile_filter`：验证高频连续写入合并为单次 `WatchSignal`，且 `.git/index.lock` 与 `.git/objects/*` 被完全屏蔽。
