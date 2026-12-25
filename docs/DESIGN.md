# GitVein — 设计总览与 SDD 规格索引

> 本软件是一款**跨平台（Linux / macOS / Windows）、本地优先、纯 Rust 原生 GPU 加速**的多工作区多仓库 Git Graph 与轻量文档工作台。  
> 核心原则：**最大化借鉴并合规复用 `git-graph-rs`（MIT `git-graph-core`）与 `githalo`（Apache-2.0 精华模块）+ `gpui-component`，极简聚焦、快速交付。**

---

## 1. 定稿交互原型

- 独立浏览器交互原型（可直接用浏览器打开体验）：[ui-prototype.html](./ui-prototype.html)

## 2. SDD（Spec-Driven Development）规格文档集

全部技术实现细节、接口契约、状态流与测试验收标准已按模块拆分为 10 份正式 SDD 文档（现行架构总览以 [ARCHITECTURE.md](./ARCHITECTURE.md) 为准）：

| 文档 | 核心内容 |
| :--- | :--- |
| [00-architecture.md](./sdd/00-architecture.md) | Cargo Workspace 拓扑、依赖锁定（`gpui 0.3` / `gpui-component 1.1` `syntect` / `git-graph-core`）、开源许可边界（MIT / Apache-2.0）、零 `tokio` 并发线程模型与编译加速 |
| [01-config-workspace.md](./sdd/01-config-workspace.md) | `config.toml` / `state.json` / `.code-workspace` 精确 Schema、基于 `githalo/nested.rs` 改造的递归与嵌套仓发现算法、纯文件树模型、250ms 防抖 Watcher 与 `inotify` 降级保护 |
| [02-git-graph-engine.md](./sdd/02-git-graph-engine.md) | Vendor `git-graph-core` 只读封装（`GitService`）、结构化 Inline/并排 Diff 与安全拦截、纯算法 DAG 泳道引擎与基于 `githalo/ui/graph.rs` 的 GPU Canvas 抗锯齿渲染管线 |
| [03-editor-search.md](./sdd/03-editor-search.md) | 极简代码编辑器（`syntect` ~200 语言高亮、外部变更冲突横幅）、Markdown 基础只读预览、ripgrep 类 VS Code 全局内容搜索与替换（`Ctrl+Shift+F`）、`nucleo` 文件快开（`Ctrl+P`） |
| [04-ui-layout-state.md](./sdd/04-ui-layout-state.md) | 32px 极简快捷键驱动顶栏、纯文件树 + 三位一体 Git Graph 开关（行内 `[⎇]` / `Ctrl+G` / Graph 内仓库下拉）、GPUI Entity 状态树、`DockArea` 多标签分屏与全套快捷键 |
| [05-delivery-plan.md](./sdd/05-delivery-plan.md) | M0（环境验坑与垂直 Spike）→ M1（核心工作台 MVP）→ M2（全局内容搜索、会话持久化与跨平台打磨）逐项任务与退出门禁 |
| [06-settings-themes-ci.md](./sdd/06-settings-themes-ci.md) | 主题与外观系统（8 套暗/亮双态预设 + 字体/字号/密度 + 系统跟随）、弹窗式设置中心（原生文件选择器 + 原子写回 `config.toml`）与跨平台 GitHub Actions 自动打包 |
| [07-ui-scale-typography.md](./sdd/07-ui-scale-typography.md) | 全局 UI 缩放（`ui_scale` 80%–150% + `Cmd/Ctrl` 缩放快捷键）、独立代码/Diff 字号、标准 `1rem=16px` 字号层级、动态行高与 Graph Canvas 等比缩放 |
| [08-context-menu-system.md](./sdd/08-context-menu-system.md) | 跨平台统一 `PopupMenu` 右键体系（9 大交互表面、单实例托管层与非破坏性虚拟行高亮、Editor 统一收口、文件树轻量新建/重命名/删除安全契约与分波次交付规划） |
| [09-v0.3-enhancements.md](./sdd/09-v0.3-enhancements.md) | v0.3 演进规格：行内词级 Diff / Hunk 导航 / 上下文展开 / 历史版本只读打开、全量历史搜索 / 多仓总览与 Ahead-Behind / 图谱键盘导航 / 作者筛选与 Tag 详情、命令面板 / 只读图片预览 / 单实例 IPC、UI 模块化 / 无头 GPUI 测试 / 性能回归 / 诊断导出 / CI 门禁与多包管理器分发 |

---

## 3. 核心共识速览

- **Git 边界**：纯只读 `git-graph-rs` 审阅（零子进程、零 Git 写操作复杂度）。
- **左侧视角**：默认 100% 纯工作区文件树；`Ctrl+Shift+F` 临时切为类 VS Code 内容搜索面板。
- **文档边界**：极简文本编辑（语法高亮 + 查找替换 + 保存）+ 基础 Markdown 只读预览（不做分屏同步、Mermaid、TOC、PDF、LSP）。
- **配置边界**：静态配置 `config.toml` 独立存于系统配置目录（支持 `GITVEIN_CONFIG_PATH` 或通过软链接接入个人 dotfiles 同步），绝不向业务仓库写入任何文件。
