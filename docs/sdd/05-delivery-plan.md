# SDD-05：分阶段交付计划与验收标准（M0 -> M2）

> 目标：依托 `git-graph-core`（MIT）、`gpui-component 1.1.0` 与 `githalo` 精华模块，最快速度交付日常可用的原生桌面版 `viewer`。

---

## M0：环境验坑与垂直 Spike（预计 1~2 天）

### 任务清单
- **M0.1 工具链与依赖核查**：
  - 检查 `/usr/bin/rustc 1.85.1` 能否编译 `gpui 0.3.0` + `gpui-component 1.1.0` + `gix 0.91`；若遇 MSRV 报错，安装 `rustup` 并通过 `rust-toolchain.toml` 锁定最新 `stable`。
  - 验证 Linux Wayland 编译依赖（确认 `libxkbcommon-dev` / `libxkbcommon-x11-dev` / Vulkan 链接是否完整）。
- **M0.2 初始化 Cargo Workspace 与 Vendor `git-graph-core`**：
  - 创建根目录 `Cargo.toml`、`NOTICE`、`.gitignore` 与 7 个 crate 骨架（`viewer-{config,workspace,git,graph,search,ui,app}`）。
  - 将 `neophack/vscode-git-graph-rs` 的 MIT 协议 `native/core` 与 `third_party/{gix-commitgraph,gix-index}` 迁入 `vendor/`，裁剪掉 `gerrit.rs` 与 `dispatch.rs`，确保 `cargo test -p git-graph-core` 全绿。
- **M0.3 GPUI + `gpui-component` Wayland 最小窗口验证**：
  - 跑通 32px 极简标题栏 + `DockArea` 左右分屏 + `InputState`（`syntect` 高亮）+ `TextView::markdown` + 简单 `gpui::canvas` 贝塞尔曲线 demo。
  - 人工在当前 Wayland 桌面实测：**中文字体回退（CJK）显示**与 **Fcitx5/IBus 中文输入法**在输入框/编辑器内正常工作。
- **M0.4 `~/Share` 真实数据引擎基准**：
  - 跑通 `viewer-workspace` 嵌套发现 + `viewer-git` 对 `~/Share/repo/e-commerce/fusion`（6 仓）、`~/Share/repo/ginko-workspace`（`.code-workspace`）、`~/Share/lib`（含嵌套 `lib/proxy`）的读取基准。

### M0 退出门禁（全部通过方可进入 M1）
- [ ] `cargo check --workspace` 与 `cargo test -p git-graph-core` 零错误通过。
- [ ] Linux Wayland 下 GPUI 窗口秒开、中文渲染清晰、中文 IME 可正常输入。
- [ ] `fusion` 6 仓并发 `repo_summary` 总耗时 < 200ms；单仓 500 条提交读取 + 泳道布局 < 30ms；`lib` 父仓状态不被 `lib/proxy` 脏文件污染。

---

## M1：核心工作台 MVP（纯文件树 + 只读 Git Graph + 极简编辑）

### 任务清单
- **M1.1 `viewer-config` 完整实现**：`config.toml`、`~` 展开、`VIEWER_CONFIG_PATH`、`json5` 解析 `.code-workspace`、缺省配置引导 + 全部单元测试。
- **M1.2 `viewer-workspace` 完整实现**：基于 `githalo/nested.rs` 改造的递归/嵌套多仓发现、`resolve_repo_for_path`、懒加载纯文件树、`notify` 250ms 防抖监听与 `inotify` 上限降级 + 全部单元测试。
- **M1.3 `viewer-git` + `viewer-graph` 完整实现**：`GitService` 全部只读接口、`DiffDocument` 与 Side-by-Side 对齐、二进制/大文件安全拦截、`GraphLayout`（含顶部 `Uncommitted Changes` 虚拟行与增量分页）+ 全部单元测试。
- **M1.4 `viewer-ui` 主框架与纯文件树**：32px 极简顶栏（仅左路径 + 右 `⎇`/`◫`）、48px Workspace Rail（含脏点提示与 `[⚙]` 打开 `config.toml` 热重载）、纯文件树（行尾 `[⎇ branch ~N]` 开关胶囊 + `◫` 分屏按钮 + 根仓顶行胶囊）、`DockArea` 多标签与可拖拽左右分屏。
- **M1.5 `viewer-ui` Git Graph 完整视图**：移植 `githalo/ui/graph.rs` 设备像素对齐 `LaneStroke` + `BranchSprite` 缓存绘制；完整工具栏（仓库 ▾ / 分支 ▾ / 远端 / 过滤 / 详情位置）；`uniform_list` 虚拟滚动；单击选中、顶部 `Uncommitted Changes` 只读审阅、`Shift+Click` 双提交对比、底部/右侧 Commit Inspector、Inline/并排 Diff、单文件历史与「对侧分屏打开编辑」。
- **M1.6 `viewer-ui` 极简编辑器与 Markdown 预览**：接入 `gpui-component` `InputState`（`syntect` ~200 语言、行号、`Ctrl+F`/`Ctrl+H`、`Ctrl+S` 软链安全保存、外部修改冲突横幅）与 `.md` 默认 `TextView::markdown` 基础只读预览切换。

### M1 退出门禁
- [ ] 可完全替代日常只读 `git-graph-rs` 巡检 `~/Share` 下全部 4 类工作区（`fusion` / `ginko` / `lib` / `mirageo`）。
- [ ] 多标签、双仓 Graph 分屏对比、Graph + 文档并排编辑全链路流畅无卡顿。
- [ ] 外部终端或 Agent 修改代码/提交后，250ms 内自动刷新对应仓库 `[⎇]` 胶囊、Graph 与打开文档。

---

## M2：类 VS Code 内容搜索、会话持久化与跨平台打磨

### 任务清单
- **M2.1 `viewer-search` 完整实现**：ripgrep 管线（`ignore::WalkParallel` + `grep-searcher` + `grep-regex`）实现工作区文件内容搜索（`Aa`/`ab`/`.*`、include/exclude Glob、`generation` 实时取消、5000 条截断、超长行裁剪）与全局安全替换；`nucleo-matcher` 实现 `Ctrl+P` 模糊文件快开 + 全部单元测试。
- **M2.2 内容搜索面板与 `Ctrl+P` UI**：按 `Ctrl+Shift+F` 将左侧栏平滑切换为类 VS Code 搜索面板（按文件分组折叠、行号与关键字高亮、点击直达编辑器高亮目标行、悬停 `◫` 右侧分屏、一键「文件树」切回并保留结果）；接入 `Ctrl+P` 覆盖弹窗。
- **M2.3 `state.json` 会话态持久化**：启动恢复窗口几何尺寸、上次工作区及每个工作区独立的 `DockAreaState` 布局；切换工作区自动保存与恢复。
- **M2.4 快捷键补全与跨平台构建**：补全 SDD-04 全套快捷键与 macOS `Cmd` 映射；验证 Linux Release 打包（及 macOS/Windows CI 构建配置），完成内存与帧率剖析。

### M2 退出门禁
- [ ] `Ctrl+Shift+F` 在 `fusion` 6 仓工作区内搜索耗时 < 100ms，快速连续键入零卡顿、结果零乱序。
- [ ] 重启软件后完整恢复上次工作区、所有分屏与已开标签。
- [ ] `cargo test --workspace` 全部通过，`cargo clippy --workspace -- -D warnings` 零警告。
