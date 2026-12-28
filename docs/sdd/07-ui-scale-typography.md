# SDD-07：全局 UI 缩放与字体大小体系

> 对应 Crate：`crates/gitvein-config`、`crates/gitvein-ui`、`crates/gitvein-app`  
> 核心原则：**采用两层正交控制（全局 `ui_scale` + 独立内容基准 `font_size`），以 GPUI 原生 `1rem = 16px × ui_scale` 为统一缩放锚点，消除硬编码 `px` 裁切与行高打架。**

---

## 1. 设计原则与心智模型（方案 A：整窗联动 + 独立代码字号）

1. **三维度正交、零冗余**：
   - **`ui_scale`（`0.80..=1.50`，默认 `1.0`，步进 `0.05`）**：全局窗口缩放比例，统一缩放 UI 文字、间距、按钮、行高、弹窗、Git Graph 泳道与节点，并同步按比例缩放代码/Diff/Markdown 渲染字号。
   - **`font_size`（`10.0..=24.0`，默认 `13.0`）**：代码编辑器、Diff 与 Markdown 预览的基准字号；实际渲染字号为 `effective_code_px = (font_size * ui_scale).clamp(9.0, 36.0)`，动态行高 `code_line_height_px = (effective_code_px * 1.48).round()`。
   - **`density`（`Compact | Comfortable | Spacious`）**：独立控制文件树与 Commit 列表行高疏密；每档行高按 `ui_scale` 缩放且下限保护永不小于文字高度 + 最小内边距。
2. **恢复 GPUI / `gpui-component` 标准 `1rem = 16px` 基准**：
   - `gpui-component` 的 `Root` 每帧执行 `window.set_rem_size(cx.theme().font_size)`；将 `theme.font_size` 设为 `px(16.0 * ui_scale)`（同时在 `apply_appearance` 中立即调用 `window.set_rem_size` 消除首帧延迟）。
   - `100%` 下的标准字号层级：
     - 标题/弹窗头：`0.875rem`（`14px`）
     - 主内容列表（文件树、Commit 主题、标签页、搜索命中、表单标签）：`0.8125rem`（`13px`）
     - 次要元信息（顶栏路径、作者/时间、分支胶囊、SHA、状态栏、按钮）：`0.75rem`（`12px`）
     - 微型角标与说明副文：`0.6875rem`（`11px`），全面取代固定 `px(10.0)` / `px(11.0)`。
3. **缩放快捷键与防误触**：
   - 绑定 `ZoomIn`（`Cmd+=` / `Cmd++` / `Ctrl+=` / `Ctrl++`）、`ZoomOut`（`Cmd+-` / `Ctrl+-`）、`ResetZoom`（`Cmd+0` / `Ctrl+0`），并在 macOS 原生菜单栏增加 `View → Zoom In / Zoom Out / Reset Zoom`。
   - 默认不绑定 `Cmd/Ctrl + 滚轮`，避免触控板惯性滚动期间按快捷键引发误缩放。
   - 触发缩放后以 Toast 提示百分比并原子保存至 `config.toml`。

---

## 2. 配置契约扩展（`crates/gitvein-config`）

保持 `CONFIG_VERSION = 1`，新增字段带 `#[serde(default)]`，完全向后兼容既有 `config.toml`：

```rust
pub const DEFAULT_UI_SCALE: f32 = 1.0;
pub const MIN_UI_SCALE: f32 = 0.80;
pub const MAX_UI_SCALE: f32 = 1.50;
pub const UI_SCALE_STEP: f32 = 0.05;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: ThemeMode,
    pub theme_preset: ThemePreset,
    pub ui_scale: f32,
    pub ui_font_family: Option<String>,
    pub font_family: Option<String>,
    pub font_size: f32,
    pub density: UiDensity,
    pub default_diff_mode: DiffMode,
    pub default_inspector_pos: InspectorPos,
    pub workspace_panel_pos: WorkspacePanelPos,
    pub sidebar_width: f32,
}
```

- `AppConfig::sanitize(&mut self)`：对 `ui_scale` 执行非有限值容错（`!is_finite() => 1.0`）、夹紧 `0.80..=1.50` 并规整到两位小数（避免浮点尾数污染 TOML）；`font_size` 夹紧至 `10.0..=24.0`。

---

## 3. 缩放渲染规范（`crates/gitvein-ui`）

- `AppearanceSettings` 封装 `ui_scale`、`font_size`、`effective_code_px`、`code_line_height_px` 与统一缩放方法：
  - `scale(base_px)`、`titlebar_height()`、`rail_width()`、`statusbar_height()`、`tree_row_height()`、`graph_row_height()`。
- macOS 交通灯动态居中：`apply_appearance` 在 macOS 下按 `titlebar_height()` 实时调用 `window.set_traffic_light_position(...)`；顶栏左侧留空取 `78.0_f32.max(scale(78.0))`，缩小界面时绝不与红黄绿按钮重叠。
- `graph_canvas.rs` 按 `ui_scale` 等比缩放泳道间距（`LANE_SPACING * ui_scale`）、左边距、线宽与 Commit 节点半径，同时保持 `LaneStroke` 物理设备像素对齐。
- Diff 渲染器移除写死的 `.line_height(px(19.0))`，改用 `px(self.appearance.code_line_height_px)`。
- `ContentSearchView`、`QuickOpenModal`、`SettingsModal` 全部消费 `AppearanceSettings`，确保宽高、行高与字体全链路同步缩放。

---

## 4. 验收门禁
- `cargo test --workspace` 全绿（含 `ui_scale` 向后兼容、`NaN`/越界夹紧、缩放行高下限保护、`graph_canvas` 多倍率像素对齐测试）。
- `cargo clippy --workspace --all-targets -- -D warnings` 零警告。
- 运行 `./scripts/package-macos.sh` 生成并冒烟验证新 `.dmg`。
