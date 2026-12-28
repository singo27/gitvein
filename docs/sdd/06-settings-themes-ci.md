# SDD-06：主题外观、弹窗式设置中心与跨平台自动化打包

> 对应 Crate：`crates/gitvein-config`、`crates/gitvein-ui`、`crates/gitvein-app`  
> 配套工程资产：`assets/`、`scripts/`、`.github/workflows/`  
> 核心原则：**GUI 设置中心作为主交互入口，`config.toml` 仍是唯一事实源（Single Source of Truth），继续严守软链接安全与零仓库污染约束。**

---

## 1. 配置数据契约扩展（`crates/gitvein-config`）

保持 `CONFIG_VERSION = 1`，所有新增字段均声明 `#[serde(default)]`，保证既有 `config.toml` 无缝向后兼容。

### 1.1 `ThemePreset`、`UiDensity` 与 `UiConfig`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Gitvein,
    TokyoNight,
    Catppuccin,
    Nord,
    OneDark,
    Gruvbox,
    Github,
    RosePine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: ThemeMode,                    // Dark | Light | System
    pub theme_preset: ThemePreset,           // 默认 Gitvein
    pub ui_font_family: Option<String>,      // 可选 UI 字体
    pub font_family: Option<String>,         // 可选代码/Diff 等宽字体
    pub font_size: f32,                      // 代码/正文基础字号，默认 13.0（10.0..=22.0）
    pub density: UiDensity,                  // 默认 Comfortable
    pub default_diff_mode: DiffMode,         // SideBySide | Inline
    pub default_inspector_pos: InspectorPos, // Bottom | Right
    pub workspace_panel_pos: WorkspacePanelPos, // Right | Top (默认 Right)
    pub sidebar_width: f32,                  // 默认 280.0（180.0..=520.0）
}
```

### 1.2 辅助校验与安全重置契约
- `AppConfig::sanitize(&mut self)`：夹紧数值字段到安全区间（`font_size: 10.0..=22.0`、`sidebar_width: 180.0..=520.0`、`max_depth: 1..=12`、`max_dirs: 100..=100_000`、`initial_commit_batch: 50..=5_000`、`commit_page_size: 50..=5_000`、`watch_debounce_ms: 50..=5_000`、`max_diff_file_bytes: 65_536..=52_428_800`），并清理仅含空白的字体名与排除目录项。
- `WorkspaceConfig::unique_id(name: &str, existing: &HashSet<String>) -> String`：将工作区名规范化为小写 ASCII slug，重名时追加 `-2`、`-3`… 保证唯一性。
- `AppConfig::reset_preferences_keep_workspaces(&mut self)`：重置 `ui`、`discovery`、`git` 为默认值，保留 `workspaces` 列表。

---

## 2. 主题与外观引擎（`crates/gitvein-ui/src/theme.rs`）

### 2.1 正交调色板矩阵（8 预设 × 暗/亮 = 16 套调色板）
- `ThemeMode`（`Dark` / `Light` / `System`）与 `ThemePreset`（8 套）完全正交：每个预设同时提供暗色与亮色两套高对比度 `GitVeinColors`（15 个语义颜色 token + 8 色 Git Graph 泳道色板）。
- 当 `ThemeMode::System` 启用时，`WorkbenchWindow` 订阅 `cx.observe_window_appearance(window, ...)`，操作系统切换暗/亮模式时自动切换当前预设的对应变体。
- 左侧 Workspace Rail 底部 `◐` 快捷切换按钮在切换明暗时同步写回 `config.toml`，不再仅停留在内存。

### 2.2 全量外观同步（`apply_appearance`）
`apply_appearance(ui: &UiConfig, window: Option<&mut Window>, cx: &mut App) -> AppearanceSettings`：
1. 根据 `ui.theme` 与窗口外观解析 `is_dark`，调用 `gpui_component::Theme::change(comp_mode, window, cx)` 初始化组件库与 `syntect` 语法高亮基调。
2. 调用 `gpui_component::Theme::update(cx, |theme| { ... })` 将当前预设语义色（背景、前景色、侧栏、卡片、边框、主色、强调色、输入框、滚动条等）、`ui_font_family`、`font_family`（映射到 `mono_font_family`）与 `font_size` 同步到全局 `gpui_component::Theme`。
3. 返回 `AppearanceSettings { colors, font_size, mono_font_family, density }` 并广播至 `WorkbenchWindow`、`ContentSearchView`、`GitGraphView`、`DocumentView` 与 `SettingsModal`：
   - 文件树行高：`Compact = 24px`、`Comfortable = 26px`、`Spacious = 30px`。
   - Git Graph 虚拟列表行高：`Compact = 24px`、`Comfortable = 28px`、`Spacious = 32px`。
   - 编辑器、Diff 与搜索结果同步应用 `font_size` 与等宽字体。

---

## 3. 弹窗式设置中心（`crates/gitvein-ui/src/settings/mod.rs`）

### 3.1 入口与快捷键
- 新增全局 Action `OpenSettings`，绑定 `Cmd+,`（macOS）/ `Ctrl+,`（Linux & Windows），并写入 macOS 原生应用菜单（`GitVein → Settings…`）。
- Workspace Rail 底部 `⚙` 按钮打开设置中心弹窗；工作区图标列表底部新增 `+` 按钮，直接呼起系统原生文件夹选择器（`cx.prompt_for_paths`）一键添加并切换到新工作区。
- 空工作区引导态主按钮改为打开设置中心，保留「编辑 `config.toml`」次按钮。
- 按 `Esc`、点击半透明遮罩或右上角 `×` / 底部「完成」关闭弹窗。

### 3.2 分区结构与实时保存流
弹窗尺寸 `820px × 600px`（响应式约束在窗口 92% × 88% 内），左侧 176px 分类导航 + 右侧滚动表单：
1. **外观与主题**：明暗模式分段器、8 套主题色卡网格（2×4 预览卡片）、界面密度分段器、字号步进器（10–22px）、等宽字体/UI 字体输入、默认 Diff 模式与 Inspector 位置。
2. **工作区管理**：系统原生「添加文件夹」/「导入 `.code-workspace`」、工作区列表（展示 `⌘1..9` 索引、排序上移/下移、删除）、选中项内联编辑器（名称、2 字符缩写、多根目录增删、`.code-workspace` 选择/清除、`max_depth` 覆盖、工作区级 `exclude_dirs` Chip 标签增删）。
3. **扫描与排除**：`max_depth`、`max_dirs`、`follow_symlinks`、全局 `exclude_dirs` Chip 标签增删与默认恢复。
4. **Git 与性能**：`initial_commit_batch`、`commit_page_size`、`watch_debounce_ms`、`max_diff_file_bytes`（MiB/KiB 展示）。
5. **高级与关于**：展示 `config.toml` / `state.json` 绝对路径及软链接解析目标、在编辑器中打开 `config.toml`、重新从磁盘加载、重置默认偏好（保留工作区）、版本与许可信息。

所有变更通过 `SettingsEvent` 交由 `WorkbenchWindow::apply_and_save_config` 统一校验、原子写盘（保留软链）并实时刷新整窗。

---

## 4. 跨平台资产、打包脚本与 GitHub Actions CI/CD

### 4.1 资产与打包脚本布局
- `assets/icon/`：跨平台可复现软件图标全套资产：
  - `generate_icons.py`：跨平台图标生成流水线（自动调用 Chrome/Chromium、`resvg` 或 `rsvg-convert`）。
  - `GitVein.svg`（跨平台紧边距超椭圆主图标）、`GitVein-macos.svg`（macOS HIG 规范内边距主图标）、`GitVein-small.svg`（16–32px 小尺寸光学优化源）、`GitVein-mark.svg`（透明彩色品牌标志）、`GitVein-mono.svg`（`currentColor` 单色模板标志）。
  - `GitVein-1024.png`、`png/{16,24,32,48,64,128,256,512}x*.png`、`GitVein.icns`（macOS 全尺寸 @1x/@2x 图标集）、`GitVein.ico`（Windows 16–256px 多分辨率图标）。
- `assets/macos/Info.plist.template`、`assets/linux/gitvein.desktop`、`assets/windows/gitvein.rc`：三平台桌面与可执行资源元数据模板（Windows 构建由 `crates/gitvein-app/build.rs` 通过 `embed-resource` 将 `GitVein.ico` 与版本信息嵌入 `gitvein.exe`）。
- `scripts/package-macos.sh`：构建 macOS `.app`、执行 ad-hoc 签名（`codesign --force --deep --sign -`）、生成并校验 `.dmg`；支持 `--runtime-shaders`（本地无完整 Xcode 时兜底，GitHub Actions macOS Runner 默认使用自带 Xcode 预编译 Metal shaders）及 `--target <triple>`（支持交叉编译 `x86_64-apple-darwin`）。
- `scripts/package-linux.sh`：构建 `.tar.gz` 与免外部插件的 `.deb`（基于 `dpkg-deb`，完整安装 `hicolor` `16x16`–`512x512` PNG 与 `scalable/apps/gitvein.svg`）。
- `scripts/package-windows.ps1`：构建内置图标的便携 `.zip`。

### 4.2 GitHub Actions 工作流
- `.github/workflows/ci.yml`（Push `main` / PR）：在 `ubuntu-22.04`、`macos-15`、`windows-latest` 上运行 `cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings`，配合 `Swatinem/rust-cache@v2`。
- `.github/workflows/release.yml`（Tag `v*` / `workflow_dispatch`）：并行构建 macOS ARM64 `.dmg`、macOS x86_64 `.dmg`（均 ad-hoc 签名）、Linux x86_64 `.tar.gz`/`.deb`、Windows x86_64 `.zip`，汇总生成 `SHA256SUMS.txt` 并发布 GitHub Release（附带 macOS ad-hoc 首次打开指引）。

---

## 5. 验收门禁
- `cargo test --workspace` 全部通过（含旧版 `config.toml` 向后兼容、`sanitize`、`unique_id`、16 套主题调色板完整性等新增单测）。
- `cargo clippy --workspace --all-targets -- -D warnings` 零警告。
- 本机执行 `scripts/package-macos.sh --runtime-shaders` 成功生成 `.dmg`，通过 `codesign --verify`、`hdiutil verify` 与启动冒烟验证。
