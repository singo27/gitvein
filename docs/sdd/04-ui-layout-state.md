# SDD-04：UI 组件树、GPUI Entity 状态流与交互规范

> 对应 Crate：`crates/viewer-ui`、`crates/viewer-app`  
> 视觉与交互基准：已定稿的 [ui-prototype.html](../ui-prototype.html)

---

## 1. 整体窗口几何结构（严格还原定稿原型）

```text
+-------------------------------------------------------------------------------------+
| 32px TitleBar: [◧] Viewer / Fusion  ~/Share/repo/e-commerce/fusion         [⎇] [◫] |
+-----+----------------------+--------------------------------------------------------+
| 48px| 280px LeftSidebar    | Central DockArea (gpui_component::dock::DockArea)      |
|Rail | (可折叠 / 可调宽)     | 支持自由多标签与左右分屏（中缝可拖拽）                   |
|     | 默认: 纯工作区文件树  |                                                        |
| Fu• |   顶行: 根名 + 根[⎇] |  Tab 类型 1: GitGraphPanel (git-graph-rs 只读视图)      |
| Gi• |         + 🔍 + ↻     |    - 工具栏: 仓库▾ | 分支▾ | 远端 | 过滤 | 详情位置     |
| Lb• |   主体: 树 + 行尾[⎇] |    - 上/左: 虚拟列表 Graph 表格 (28px 固定行高)         |
| Mi  |   底行: 排除数·仓数   |    - 下/右: 可折叠 Commit / Compare / Uncommitted 详情  |
|     |                      |                                                        |
|     | Ctrl+Shift+F 切换为: |  Tab 类型 2: DocumentPanel (极简编辑 / MD 基础预览)     |
| [⚙] |   类 VS Code 内容搜索 |    - 工具栏: 相对路径 | 语言 | 所属仓[⎇] | 预览/编辑    |
+-----+----------------------+--------------------------------------------------------+
| 24px StatusBar: ● gix 只读引擎   快捷键提示                        工作区/文件统计   |
+-------------------------------------------------------------------------------------+
```

- **32px 极简标题栏**：彻底杜绝搜索框、大按钮和快捷键文字污染顶栏；Linux Wayland/X11 CSD 窗口控制结合 `gpui-component` 标题栏与 `githalo/client/src/ui/linux_window.rs` 经验实现。
- **48px Workspace Rail**：每个工作区渲染 2 字符方圆角图标；若工作区内任意仓库 `dirty_count > 0`，右上角亮起极小警告圆点；底部单按钮 `[⚙]` 直接以可编辑标签页打开 `config.toml`（保存后热重载工作区列表）。

---

## 2. GPUI Entity 状态树设计

采用**单向数据流 + 局部 Entity 隔离渲染**，避免改一个搜索字符或选一行 Commit 导致整棵树重绘：

```text
WorkbenchWindow (Root View)
├── AppState (Global / Entity<AppState>)
│   ├── config: AppConfig
│   ├── active_workspace_id: String
│   ├── workspace_cache: HashMap<WorkspaceId, WorkspaceRuntime>
│   │   ├── discovery: WorkspaceDiscovery
│   │   ├── repo_summaries: HashMap<RepoId, RepoSummary>
│   │   ├── last_repo_id: Option<RepoId>
│   │   └── file_index: Arc<Vec<IndexedFile>>
│   └── services: Arc<AppServices> (GitService, SearchService, WatcherHandle)
├── TitleBarView (监听 active_workspace & active_tab_kind 刷新 [⎇]/[◫] 激活态)
├── WorkspaceRailView (监听 active_workspace & 各区汇总 dirty 点)
├── LeftSidebarView (sidebar_open: bool, mode: Files | ContentSearch)
│   ├── FileTreeView (Entity<FileTreeState>, 仅订阅树变更与 repo_summaries)
│   └── ContentSearchView (Entity<ContentSearchState>, 切换视图时保留查询与结果)
├── DockArea (Entity<gpui_component::dock::DockArea>)
│   ├── Panel: GitGraphPanel (每个打开的仓库 Graph Tab 独立 Entity，互不干扰)
│   │   ├── query: GraphQuery
│   │   ├── layout: Arc<GraphLayout>
│   │   ├── selection: GraphSelection (Single(hash) | Compare(h1, h2))
│   │   ├── inspector_pos: Bottom | Right
│   │   ├── inspector_open: bool
│   │   └── diff_mode: Inline | SideBySide
│   └── Panel: DocumentPanel (每个打开的文档 Tab 独立 Entity)
│       ├── buffer: DocumentBufferState
│       ├── editor: Entity<gpui_component::input::InputState>
│       └── find_bar_open: bool
└── QuickOpenModal (Entity<QuickOpenState>, 仅在 Ctrl+P 打开时挂载覆盖层)
```

---

## 3. 核心交互状态流转规范

### 3.1 Git Graph 三位一体开关规则（零冗余）
1. **文件树行尾 `[⎇ branch ~N]` 胶囊点击**：
   - 点击目录名本身 -> **仅展开/折叠目录**，绝不触发 Graph 切换；
   - 点击行尾 `[⎇ ...]` 胶囊 -> 若当前焦点分屏的活跃标签**正是**该仓库 Graph，则**关闭该标签**（真正开关语义）；否则在当前焦点分屏**打开或激活**该仓库 Graph 标签；
   - 点击行尾悬停出现的 `◫` -> 确保右侧分屏打开，并在右侧分屏打开/激活该仓库 Graph；
   - 当工作区根目录本身是仓库（如 `lib/`、`mirageo/`）时，文件树顶行右侧展示相同的 `[⎇ branch ~N]` + `◫` 控件。
2. **全局 `Ctrl+G`（或顶栏右侧 `⎇` 图标）**：
   - 若当前焦点分屏的活跃标签已是某个 `GitGraphPanel` -> 关闭该标签（回到其下方的文档标签）；
   - 否则按上下文解析目标仓库：`active_doc.repo_id`（最长前缀最内层仓，如 `lib/proxy/VPS.md` -> `lib/proxy`）`→ fallback` `workspace.last_repo_id` `→ fallback` `workspace.repos[0]`，打开/激活该仓 Graph。
3. **Graph 工具栏最左侧「仓库 ▾」下拉**：
   - 列出当前工作区所有已发现仓库（格式 `name · branch (~dirty)`）；
   - 切换选项时：若目标仓库的 Graph 标签已在当前分屏打开则直接聚焦它，否则原地将当前 Graph 标签切换至目标仓库（并更新 `workspace.last_repo_id`）。

### 3.2 `git-graph-rs` 只读审阅交互细节
- **单击某行 Commit**：选中并刷新下方/右侧 Commit Inspector（元信息、可点击跳转的 Parent SHA、变动文件列表与首个文件 Diff）。
- **单击顶部 `Uncommitted Changes (N)` 行**：在同一个 Inspector 中展示工作区改动文件与只读工作树 Diff。
- **`Shift + 单击` 另一条 Commit**：进入 `Compare(base, target)` 模式，两行分别用主色与警告色高亮；工具栏出现 `对比 sha1 ↔ sha2 ×` 退出胶囊；Inspector 文件列表切换为 `git_service.compare_commits(base, target)` 结果。
- **变动文件快捷按钮**：
  - `[文件历史 / 史]`：将 `GraphQuery.path_filter` 设为该文件相对路径，工具栏显示可关闭胶囊 `文件历史: src/auth.rs ×`，列表立即刷新为该文件提交历史。
  - `[打开编辑 / 编]`：在**对侧分屏**（若当前在左屏则开在右屏，自动展开分屏）以编辑态打开该文件当前工作区版本，方便边看历史 Diff 边改文件。

### 3.3 类 VS Code 内容搜索（`Ctrl+Shift+F`）流转
- 按 `Ctrl+Shift+F` 或点文件树顶行小放大镜：若侧边栏已折叠则先自动展开，然后将左侧视图切为 `ContentSearchView` 并聚焦输入框、全选旧关键字。
- 点右上角「文件树」或再点顶行返回：切回 `FileTreeView`，**保留** `ContentSearchState`（下次按 `Ctrl+Shift+F` 立即看到上次结果）。
- 点击任意命中行：在当前活跃分屏打开该文件（Markdown 自动切至源码编辑态便于定位），滚动并高亮目标行号；悬停点 `◫` 则在右侧分屏打开。

### 3.4 工作区切换与布局持久化
- 切换工作区前，将当前 `DockArea::dump()` 序列化写入内存 `state.workspace_layouts[old_ws_id]`，并异步原子保存 `state.json`；
- 切入新工作区时：
  1. 停止旧工作区 `Watcher`，启动新工作区 `Watcher`；
  2. 若 `state.workspace_layouts` 存在该工作区历史布局且引用的路径仍有效，调用 `DockArea::load()` 恢复；否则默认在主分屏打开首个仓库的 Git Graph（无仓库的纯文档工作区则打开根目录首个 Markdown/文件）。

---

## 4. 全量快捷键绑定表

| Action Name（GPUI Action） | Linux / Windows | macOS | 作用域 |
| :--- | :--- | :--- | :--- |
| `QuickOpenFile` | `ctrl-p` | `cmd-p` | Global |
| `OpenContentSearch` | `ctrl-shift-f` | `cmd-shift-f` | Global |
| `ToggleGitGraph` | `ctrl-g` | `cmd-g` | Global |
| `ToggleSplitPane` | `ctrl-\` | `cmd-\` | Global |
| `ToggleSidebar` | `ctrl-b` | `cmd-b` | Global |
| `CloseActiveTab` | `ctrl-w` | `cmd-w` | Global |
| `SwitchWorkspace1..9` | `ctrl-1` .. `ctrl-9` | `cmd-1` .. `cmd-9` | Global |
| `SaveDocument` | `ctrl-s` | `cmd-s` | `DocumentPanel` |
| `FindInDocument` | `ctrl-f` | `cmd-f` | `DocumentPanel` |
| `ReplaceInDocument` | `ctrl-h` | `cmd-alt-f` | `DocumentPanel` |
| `ToggleMarkdownMode` | `ctrl-shift-v` | `cmd-shift-v` | `DocumentPanel` (`.md`) |
| `FocusGraphFilter` | `ctrl-f` | `cmd-f` | `GitGraphPanel` |
| `DismissOverlay` | `escape` | `escape` | Modal / Filter |
