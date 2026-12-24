# SDD-00：系统总架构、Cargo Workspace 与开源复用规范

> 状态：Draft v1.0（已确认技术方向）  
> 关联基准：定稿 UI 原型 [ui-prototype.html](../ui-prototype.html)

---

## 1. 设计目标与工程原则

1. **纯 Rust 原生极速体验**：零 WebView、零外部 `git` 子进程、零 `tokio` 双运行时冲突；所有后台计算运行于 GPUI 内置 `cx.background_executor()` 线程池。
2. **最大化复用已验证开源内核（合规优先）**：
   - Git 只读核心直接复用 MIT 协议的 `git-graph-core`（来自 `neophack/vscode-git-graph-rs/native/core`），不重写 `gix` 底层 plumbing。
   - GPUI 图谱绘制、高速多仓发现、Linux Wayland 窗口适配借鉴 Apache-2.0 协议的 `chobitsX/githalo` 独立小模块。
   - 桌面 Dock 多标签分屏、轻量代码编辑器与 Markdown 基础渲染直接复用 `longbridge/gpui-component 1.1.0`。
3. **严格分层、可独立测试**：除 `viewer-ui` 与 `viewer-app` 外，所有业务与算法 Crate（`viewer-config`、`viewer-workspace`、`viewer-git`、`viewer-graph`、`viewer-search`）均**零 GPUI 依赖**，支持纯 `cargo test` 离线单元测试与基准测试。

---

## 2. Cargo Workspace 拓扑与依赖矩阵

```text
viewer/
├── Cargo.toml                     # Workspace root + 统一依赖版本与 profile
├── Cargo.lock                     # 锁定 gpui / gpui-component / gix 组合
├── LICENSE                        # 本项目许可
├── NOTICE                         # Apache-2.0 (GitHalo) 与 MIT (git-graph-core) 署名声明
├── docs/
│   ├── DESIGN.md                  # 总览索引
│   ├── ui-prototype.html          # 定稿交互原型
│   └── sdd/                       # Spec-Driven Development 规格文档集
├── vendor/
│   ├── git-graph-core/            # Vendor 自 vscode-git-graph-rs/native/core (MIT)
│   └── gix-patches/               # Vendor 自 vscode-git-graph-rs/third_party/{gix-commitgraph,gix-index}
└── crates/
    ├── viewer-config/             # config.toml, state.json, .code-workspace
    ├── viewer-workspace/          # 多工作区、递归/嵌套多仓发现、纯文件树、Watcher
    ├── viewer-git/                # git-graph-core 薄封装、多仓热句柄池、结构化 Diff 解析
    ├── viewer-graph/              # 纯算法：DAG 泳道分配、Uncommitted 虚拟行、贝塞尔控制点
    ├── viewer-search/             # ripgrep 全局内容搜索与替换、Ctrl+P 模糊匹配
    ├── viewer-ui/                 # GPUI + gpui-component 全部界面视图与状态
    └── viewer-app/                # 可执行入口、窗口初始化、全局快捷键与日志
```

### 2.1 Crate 依赖关系图（严格无环 DAG）

```mermaid
flowchart TD
    App["viewer-app"] --> Ui["viewer-ui"]
    App --> Config["viewer-config"]
    App --> Ws["viewer-workspace"]
    App --> Git["viewer-git"]
    App --> Search["viewer-search"]

    Ui --> Config
    Ui --> Ws
    Ui --> Git
    Ui --> Graph["viewer-graph"]
    Ui --> Search

    Ws --> Config
    Git --> Core["vendor/git-graph-core (MIT)"]
    Graph --> Git
    Search --> Ws
```

### 2.2 核心第三方依赖锁定清单

| 类别 | Crate 与建议版本 | 选型理由 |
| :--- | :--- | :--- |
| **原生 GUI 底座** | `gpui = "=0.3.0"`, `gpui_platform = "=0.3.0"` | 与 `gpui-component 1.1.0` 精确对齐 |
| **桌面组件库** | `gpui-component = { version = "1.1.0", features = ["syntect"] }` | 提供 `DockArea`、`InputState`（代码编辑）、`TextView::markdown`；启用 `syntect`（基于 `syntect` + `two-face`，纯 Rust 零 C 编译，一步覆盖 ~200 种语言高亮，比编译 15+ C Tree-sitter grammar 更轻量、构建更快） |
| **Git 只读引擎** | `git-graph-core`（vendor，内部 `gix = "0.91"`） | 进程内热句柄直读 ODB/Index/Refs/Status/Diff/Compare，MIT 许可 |
| **Diff 行级算法** | `imara-diff = "0.2"`（或复用 `git-graph-core` 输出的 unified diff 解析） | 补齐工作区与提交文件结构化并排 Diff 行对齐 |
| **全文搜索与遍历** | `ignore = "0.4"`, `grep-searcher = "0.1"`, `grep-regex = "0.1"`, `nucleo-matcher = "0.5"` | ripgrep 原厂搜索管线 + Helix 同源 `nucleo` 极速路径模糊匹配 |
| **文件系统监听** | `notify = "8"`, `notify-debouncer-mini = "0.6"` | 跨平台文件系统与 `.git` 防抖事件推送 |
| **异步通信** | `async-channel = "2"` | 配合 GPUI 原生 `cx.background_executor()`，零 `tokio` 引入 |
| **配置与路径** | `serde = "1"`, `toml = "0.8"`, `serde_json = "1"`, `json5 = "0.4"`, `directories = "6"` | `json5` 容错解析带注释/尾逗号的 `.code-workspace` |
| **错误处理与日志** | `thiserror = "2"`, `anyhow = "1"`, `tracing = "0.1"`, `tracing-subscriber = "0.3"` | 分层类型化错误 + 可排查结构化日志 |

---

## 3. 开源借鉴与合规边界（必守约束）

| 上游仓库 | 协议 | 允许复用范围 | 合规义务 |
| :--- | :--- | :--- | :--- |
| `neophack/vscode-git-graph-rs` | **仅 `./native/` 与 `./third_party/` 为 MIT** | 可直接 vendor `./native/core`（裁去不需要的 `gerrit.rs`、`dispatch.rs`）及 Windows mmap 补丁 | 在 `vendor/git-graph-core/LICENSE` 与根 `NOTICE` 保留 `Copyright (c) 2026 penghongxia` 与 MIT 全文；**严禁复制其 `./src/` 或 `./web/` 代码**（受 mhutchie 非派生发布许可限制） |
| `chobitsX/githalo` | **Apache-2.0** | 借鉴/移植 `client/src/ui/graph.rs`（泳道与双三次贝塞尔缓存绘制）、`client/src/nested.rs`（有界 BFS 发现）、`client/src/ui/linux_window.rs`（Wayland CSD 窗口框架） | 在根 `NOTICE` 与对应移植文件头注明源自 GitHalo（Apache-2.0）及修改说明 |
| `longbridge/gpui-component` | **Apache-2.0** | 正常 crates.io 依赖；参考其 `examples/{dock,editor,markdown,tig}` 写法 | 遵守 crates.io 正常依赖协议 |

---

## 4. 并发与线程模型

```text
+-----------------------------------------------------------------------+
|  GPUI Main Thread (UI Thread, 60~120 FPS)                             |
|  - 所有 Entity<T> 读写、DockArea 渲染、uniform_list & canvas 绘制      |
|  - 严禁执行任何同步磁盘 IO、目录遍历、Git 读取或正则全文搜索             |
+-----------------------------------+-----------------------------------+
                                    | cx.background_executor().spawn(...)
                                    v
+-----------------------------------------------------------------------+
|  GPUI Background Threadpool (无 tokio)                                |
|  1. Git Worker: 调用 git-graph-core::Engine (内部线程安全锁)            |
|  2. Workspace Scanner: 有界 BFS 仓库发现 & 文件树子节点展开             |
|  3. Search Worker: ignore::WalkParallel + grep-searcher (可取消)       |
+-----------------------------------+-----------------------------------+
                                    ^
+-----------------------------------+-----------------------------------+
|  Dedicated OS Thread (notify watcher)                                 |
|  - 监听活跃工作区 -> 250ms 防抖 -> async_channel::Sender<WatchBatch>   |
+-----------------------------------------------------------------------+
```

### 4.1 乱序防护与任务取消规范
- **Generation Token**：每个异步数据源（工作区刷新、单个仓库状态、单仓 Graph 加载、Commit 详情加载、全文搜索）均持有单调递增 `Arc<AtomicU64>`（`generation`）。
- 发起新请求时 `let gen = counter.fetch_add(1, Ordering::SeqCst) + 1;`；后台任务关键循环检查 `counter.load(Ordering::Relaxed) != gen` 即刻提前退出；结果回到主线程更新 UI 前再次校验 `gen == current_gen`，彻底杜绝慢任务覆盖新结果。

---

## 5. 编译加速与环境前置要求

### 5.1 Root `Cargo.toml` 推荐编译 Profile（借鉴 GitHalo）
```toml
[profile.dev.package."*"]
debug = false          # 关闭第三方依赖 debug 符号，大幅减小 target/debug 并提速链接

[profile.release]
opt-level = "s"
lto = "thin"
codegen-units = 1
strip = "symbols"
```

### 5.2 本机（Linux Wayland）前置环境检查点（M0 第一步执行）
1. **Rust 工具链**：当前系统 `/usr/bin/rustc` 为 `1.85.1`（无 `rustup`）。若 `gpui 0.3.0` 或 `gpui-component 1.1.0` 要求更新稳定版 Rust，M0 需先安装 `rustup` 并切至最新 `stable`（在项目根写 `rust-toolchain.toml` 锁定通道）。
2. **Linux 系统依赖**：Vulkan ICD 已就绪；若 `gpui_platform` 启用 `x11` feature 报缺 `xkbcommon-x11`，优先补装 `libxkbcommon-x11-dev`（或在纯 Wayland 测试阶段通过 feature 验证仅启用 `wayland` 的可行性）。
