# SDD-02：纯只读 Git 引擎（`git-graph-core`）与 GPU Canvas Graph 渲染规范

> 对应 Crate：`vendor/git-graph-core`、`crates/viewer-git`、`crates/viewer-graph`

---

## 1. `git-graph-core` Vendor 接入与裁剪策略

直接 vendor `neophack/vscode-git-graph-rs/native/core`（MIT 协议，基于 `gix 0.91`）及 `third_party/{gix-commitgraph,gix-index}` 补丁到本仓库 `vendor/` 目录：

- **保留模块**：`api`、`blob`、`config`、`details`、`diff`、`error`、`graph`、`log`、`refs`、`repository`、`stash`、`status`、`submodule`、`text`、`types`。
- **可裁剪/禁用的无用模块**：`gerrit.rs`、`dispatch.rs`（JSON-RPC 分发仅用于 Node NAPI）、`stats.rs`（若不展示作者统计热力图可暂保留不调用）、`base64` 依赖。
- **核心优势**：
  1. `Engine::open(path)` 内部维护进程级 `RepoManager` 热句柄池且线程安全，无需重复解析 packfile 与 `.git/config`。
  2. 彻底零 `git` 子进程，读性能对标 `git-graph-rs` 实测（单仓 `commit_details` ~3ms、`file_diff` ~4ms、`refs` ~13ms）。
  3. 原生支持 `encoding_rs`（非 UTF-8 历史提交解码）、`mailmap`、重命名检测与 `UNCOMMITTED = "*"` 虚拟行约定。

---

## 2. `viewer-git` 门面接口契约

`viewer-git` 屏蔽 `git-graph-core` 底层类型变动，向上层提供强类型、面向多仓工作台的只读服务 `GitService`：

```rust
pub struct GitService {
    engines: RwLock<HashMap<RepoId, Arc<git_graph_core::Engine>>>,
    max_diff_file_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct RepoSummary {
    pub repo_id: RepoId,
    pub head_label: String,       // 分支名或 7 位短 SHA (detached)
    pub is_detached: bool,
    pub ahead: u32,               // 相对 upstream（无 upstream 时为 0）
    pub behind: u32,
    pub dirty_count: usize,       // staged + unstaged + untracked 总数
    pub is_in_conflict_state: bool, // 仅检测 MERGE_HEAD/REBASE_HEAD 用于弱提示徽章
}

#[derive(Debug, Clone, Default)]
pub struct GraphQuery {
    pub branch: Option<String>,        // None = 全部分支
    pub show_remote_branches: bool,    // 默认 true
    pub show_tags: bool,               // 默认 true
    pub text_filter: String,           // 过滤消息 / 作者 / SHA / 文件路径
    pub path_filter: Option<String>,   // 单文件历史模式（映射至 GraphOptions.paths）
    pub max_commits: u32,              // 首批 500，触底每次 +1000
}

#[derive(Debug, Clone)]
pub struct GraphPage {
    pub repo_id: RepoId,
    pub branches: Vec<String>,
    pub head_hash: Option<String>,
    pub uncommitted: Option<UncommittedRow>, // dirty_count > 0 且无过滤条件时挂在第 0 行
    pub commits: Vec<CommitRow>,
    pub more_available: bool,
}
```

### 2.1 核心方法与底层映射表

| `GitService` 方法 | 底层 `git-graph-core::Engine` 调用 | 备注 |
| :--- | :--- | :--- |
| `repo_summary(repo)` | `current_branch()` + `upstream_of_current_branch()` + `status()` | 并发刷新工作区全部仓库的文件树 `[⎇ main ~2]` 胶囊 |
| `load_graph_page(repo, query)` | `info(&opts)` + `graph(&opts)` + `status()` | 当 `query.text_filter` 非空时在内存/引擎层对 `message / author / hash` 做大小写不敏感匹配；当 `path_filter` 设定时传入 `GraphOptions.paths` |
| `commit_details(repo, hash)` | `commit(hash)` + `commit_files(hash)` | 获取完整 body、author/committer、parents 与变动文件列表（含 `additions/deletions`） |
| `uncommitted_details(repo)` | `status()` | 返回工作区未提交变动文件列表（只读展示，不区分复杂暂存操作） |
| `compare_commits(repo, from, to)` | `diff(from, to)` | 直接驱动 `Shift+Click` 双提交对比视图 |
| `file_diff(repo, target, path)` | `file_diff(hash, path)` / `blob` + `imara-diff` | 统一输出结构化 `DiffDocument`，供 Inline 与 Side-by-Side 两种视图零重复计算切换 |

### 2.2 结构化 Diff 模型与安全护栏

```rust
pub enum DiffTarget {
    Commit(String),
    Uncommitted,
    Compare { from: String, to: String },
}

pub enum DiffDocument {
    Text {
        path: String,
        hunks: Vec<DiffHunk>,
        total_additions: usize,
        total_deletions: usize,
    },
    Binary { path: String, size_bytes: Option<u64> },
    TooLarge { path: String, size_bytes: u64, limit_bytes: usize },
}

pub struct DiffHunk {
    pub header: String,           // 如 "@@ -41,9 +41,19 @@ pub fn verify_session..."
    pub lines: Vec<DiffLine>,
}

pub struct DiffLine {
    pub kind: DiffLineKind,       // Context | Added | Deleted
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub content: String,
}
```

- **Side-by-Side 对齐规则**：在 `viewer-git` 内将每个 `DiffHunk` 中连续的 `Deleted` 与紧随的 `Added` 块配对成 `Vec<SplitDiffRow { left: Option<DiffCell>, right: Option<DiffCell> }>`，较短一侧补空槽，确保左右行号严格对齐且无需在 GPUI `render()` 里做任何字符串解析。
- **嵌套仓库边界验证（针对 `~/Share/lib` 与 `~/Share/lib/proxy`）**：`gix::status` 在扫描 `lib` 时，若发现 `lib/proxy/.git` 被识别为 nested git repo（untracked dir containing `.git`），必须在 `viewer-git` 的 `status()` 适配层确认过滤掉属于已知子仓路径前缀的误报条目，确保父仓 `lib` 的 `dirty_count` 绝不被子仓 `lib/proxy` 的修改污染。

---

## 3. 纯算法泳道引擎（`viewer-graph`，借鉴 `githalo/ui/graph.rs`）

将 `githalo/client/src/ui/graph.rs` 的核心算法剥离 GPUI 依赖，沉淀到纯 Rust `crates/viewer-graph` 中以便 100% 单元测试覆盖：

### 3.1 数据结构与顶部虚拟行注入

```rust
pub const COLOR_COUNT: usize = 8;

#[derive(Debug, Clone)]
pub struct GraphLayout {
    pub rows: Vec<GraphRowLayout>,
    pub max_lanes: usize,
}

#[derive(Debug, Clone)]
pub struct GraphRowLayout {
    pub row_kind: GraphNodeKind,      // Uncommitted | Normal | Merge | Head
    pub lane: usize,                  // 本节点所在泳道列
    pub color_idx: usize,             // 0..COLOR_COUNT
    pub incoming_from_top: bool,      // 是否有从上一行直连入本节点的竖线
    pub merge_in_lanes: Vec<(usize, usize)>, // 其他泳道在本行汇入本节点 (lane, color_idx)
    pub through_lanes: Vec<(usize, usize)>,  // 垂直贯穿本行的其他活跃泳道
    pub parent_edges: Vec<ParentEdge>,       // 本节点向下连往父提交的边
}

#[derive(Debug, Clone)]
pub struct ParentEdge {
    pub to_lane: usize,
    pub color_idx: usize,
    pub dashed: bool,                 // Uncommitted Changes -> HEAD 连线为虚线
}
```

### 3.2 泳道分配算法步骤（单趟 $O(N \cdot L)$）
1. 维护 `active_lanes: Vec<Option<(String, usize)>>`（记录每条泳道正在等待的下一个 Commit Hash 及颜色槽位）与循环色板 `(0..COLOR_COUNT).cycle()`。
2. 若存在 `UncommittedRow`：插入第 `0` 行，分配泳道 `0`，向 `head_hash` 生成一条 `dashed: true` 的 `ParentEdge`，并将 `active_lanes[0] = Some((head_hash, 0))`。
3. 依次遍历每个 `CommitRow`：
   - 查找第一个等待 `commit.hash` 的泳道作为 `lane`；若不存在则取首个空闲槽 `free_lane(&mut active_lanes)` 并分配新色槽；
   - 若多条泳道同时等待 `commit.hash`（分叉后合流），将其余泳道记入 `merge_in_lanes` 并清空槽位；
   - 当前剩余非空泳道记入 `through_lanes`；
   - 对 `commit.parents`：第 0 父提交沿用本 `lane` 与 `color_idx`（若该父提交已在其他泳道被等待，则直接汇入那条泳道）；第 1+ 父提交（Merge Parent）若尚未在活跃泳道中，则分配空闲泳道与新颜色；
   - 裁剪尾部连续 `None` 槽位，更新 `max_lanes`。
4. **增量分页扩展**：保留末尾的 `LaneStateSnapshot`，触底加载下一页 `1000` 条提交时直接续算，无需重算前序行。

---

## 4. GPUI Canvas 抗锯齿渲染管线（借鉴 `githalo/ui/graph.rs`）

在 `crates/viewer-ui/src/git_graph/graph_canvas.rs` 中移植 GitHalo 的设备像素对齐 + 缓存渲染方案：

1. **虚拟列表固定行高**：每行固定 `28px`（`uniform_list`），仅绘制视口可见的 ~35 行；Graph 列宽动态取 `max(64px, INSET * 2 + (max_lanes - 1) * SPACING + 16px)`（`SPACING = 14px`, `INSET = 10px`），表头与数据行共享同一宽度。
2. **设备像素对齐（`LaneStroke`）**：
   - `stroke_width = px((1.6 * scale).round().max(1.0) / scale)`；
   - 垂直直线走 `window.paint_quad(fill(...))`（零锯齿、GPU 合批极快）；
   - 跨泳道分支/合并曲线使用双三次贝塞尔控制点（保证连接处曲率连续为 0），按 `(span_px, height_px, stroke_px, color)` 缓存为离屏抗锯齿 `BranchSprite`（`RenderImage`）；首次未命中缓存时降级为 `PathBuilder::stroke` 立即绘制，保证首帧零空白。
3. **节点区分**：
   - `Uncommitted`：空心虚线圆环（`--warning` 描边）；
   - `Merge`（`parents.len() > 1`）：空心实线圆环（`--background` 填充 + 泳道色描边）；
   - `Head` / 普通 Commit：实心圆点（`Head` 外加柔和光环或加粗边框）。

---

## 5. 单元测试与性能基准清单（`viewer-git` + `viewer-graph`）

1. `graph_lane_assignment_linear_branch_and_merge`：构造线性、双分支合并、多路合流、含 `Uncommitted` 虚拟行的测试 DAG，断言无泳道冲突、无悬空边、颜色连续。
2. `split_diff_alignment_and_binary_guard`：验证连续删改块左右对齐、空槽补齐、含 NUL 二进制文件返回 `DiffDocument::Binary`、超 2 MiB 文件返回 `DiffDocument::TooLarge`。
3. `real_repo_benchmark_on_share`（`#[ignore]` 本机基准测试）：直连 `~/Share/repo/e-commerce/fusion`（6 仓）与 `~/Share/lib`（含 `lib/proxy`），验证：
   - 6 仓并发 `repo_summary` < 200ms；
   - 单仓 500 条提交 `load_graph_page` + `GraphLayout::from_page` < 30ms；
   - `lib` 的 `dirty_count` 不受 `lib/proxy` 改动影响。
