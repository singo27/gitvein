//! Anti-aliased GPU Canvas commit graph cell renderer.
//!
//! Adapted from GitHalo (`client/src/ui/graph.rs`, Apache-2.0):
//! - Snaps lane centers and stroke widths to physical device pixels (`LaneStroke`)
//! - Renders straight vertical segments with `window.paint_quad(fill(...))`
//! - Renders cross-lane Bezier curves via offscreen anti-aliased `BranchSprite` (`RenderImage`)
//!   with `PathBuilder::stroke` immediate fallback on cache miss
//! - Extended for GitVein with dashed `Uncommitted` edge, `merge_in_lanes` top curves,
//!   and distinct `Uncommitted` / `Merge` / `Head` / `Normal` node markers.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use gitvein_graph::{GraphLayout, GraphNodeKind};
use gpui::{
    canvas, fill, point, px, rgb, size, App, Asset, Bounds, Corners, DevicePixels, Global, Hsla,
    IntoElement, Path, PathBuilder, Pixels, Point, RenderImage, Size, Styled, SvgRenderer, SvgSize,
    Window,
};

use crate::theme::GitVeinColors;

pub const LANE_SPACING: f32 = 14.0;
pub const LANE_INSET: f32 = 10.0;
pub const MIN_GRAPH_COL_WIDTH: f32 = 64.0;
pub const ROW_HEIGHT_PX: f32 = 28.0;

pub fn graph_column_width(layout: &GraphLayout) -> f32 {
    graph_column_width_scaled(layout, 1.0)
}

pub fn graph_column_width_scaled(layout: &GraphLayout, ui_scale: f32) -> f32 {
    layout.column_width(
        LANE_INSET * ui_scale,
        LANE_SPACING * ui_scale,
        MIN_GRAPH_COL_WIDTH * ui_scale,
    )
}

struct LaneStroke {
    scale: f32,
    width: Pixels,
}

impl LaneStroke {
    fn new(scale: f32, ui_scale: f32) -> Self {
        Self {
            scale,
            width: px((1.6 * ui_scale * scale).round().max(1.0) / scale),
        }
    }

    fn snap(&self, position: Pixels) -> Pixels {
        px(self.device_pixels(position) as f32 / self.scale)
    }

    fn device_pixels(&self, length: Pixels) -> i32 {
        (f32::from(length) * self.scale).round() as i32
    }

    fn center(&self, position: Pixels) -> Pixels {
        let half = self.width / 2.0;
        self.snap(position - half) + half
    }

    fn paint_vertical(
        &self,
        window: &mut Window,
        x: Pixels,
        top: Pixels,
        bottom: Pixels,
        color: u32,
    ) {
        let half = self.width / 2.0;
        window.paint_quad(fill(
            Bounds::from_corners(point(x - half, top), point(x + half, bottom)),
            rgb(color),
        ));
    }

    fn paint_dashed_vertical(
        &self,
        window: &mut Window,
        x: Pixels,
        top: Pixels,
        bottom: Pixels,
        color: u32,
    ) {
        let half = self.width / 2.0;
        let dash = px(3.0);
        let gap = px(2.5);
        let mut y = top;
        while y < bottom {
            let seg_end = (y + dash).min(bottom);
            window.paint_quad(fill(
                Bounds::from_corners(point(x - half, y), point(x + half, seg_end)),
                rgb(color),
            ));
            y = seg_end + gap;
        }
    }

    fn branch_path(&self, start: Point<Pixels>, end: Point<Pixels>) -> Option<Path> {
        let curve_end = end.y - (end.y - start.y) * 0.1;
        let handle = (curve_end - start.y) / 2.0;
        let mut branch = PathBuilder::stroke(self.width);
        branch.move_to(start);
        branch.cubic_bezier_to(
            point(end.x, curve_end),
            point(start.x, start.y + handle),
            point(end.x, curve_end - handle),
        );
        branch.line_to(end);
        branch.build().ok()
    }

    fn paint_branch(
        &self,
        window: &mut Window,
        cx: &mut App,
        start: Point<Pixels>,
        end: Point<Pixels>,
        color: u32,
    ) {
        let image_top = self.snap(start.y);
        let sprite = BranchSprite {
            span: self.device_pixels(end.x - start.x),
            height: self.device_pixels(end.y - image_top),
            stroke: self.device_pixels(self.width),
            color,
        };
        if let Some(image) = sprite.image(window, cx) {
            let left = start.x.min(end.x) - self.width / 2.0 - px(1.0 / self.scale);
            let bounds = Bounds::new(point(left, image_top), sprite.size().to_pixels(self.scale));
            if window
                .paint_image(bounds, bounds, Default::default(), image, 0, false)
                .is_ok()
            {
                return;
            }
        }
        if let Some(path) = self.branch_path(start, end) {
            window.paint_path(path, rgb(color));
        }
    }
}

fn branch_segments(
    start: Point<Pixels>,
    end: Point<Pixels>,
) -> [(Point<Pixels>, Point<Pixels>); 2] {
    let curve_end = end.y - (end.y - start.y) * 0.1;
    let handle = (curve_end - start.y) / 4.0;
    [
        (
            point(start.x, start.y + handle),
            point((start.x + end.x) / 2.0, (start.y + curve_end) / 2.0),
        ),
        (point(end.x, curve_end - handle), point(end.x, curve_end)),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BranchSprite {
    span: i32,
    height: i32,
    stroke: i32,
    color: u32,
}

impl BranchSprite {
    fn size(self) -> Size<DevicePixels> {
        size(
            DevicePixels(self.span.abs() + self.stroke + 2),
            DevicePixels(self.height),
        )
    }

    fn image(self, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        if self.span.unsigned_abs() > 160
            || !(1..=96).contains(&self.height)
            || !(1..=8).contains(&self.stroke)
        {
            return None;
        }
        if cx.try_global::<BranchSpriteBudget>().is_none() {
            cx.set_global(BranchSpriteBudget::default());
        }
        if !cx.global::<BranchSpriteBudget>().admit(self) {
            return None;
        }
        window.use_asset::<Self>(&self, cx).flatten()
    }

    fn rasterize(self, renderer: &SvgRenderer) -> Option<Arc<RenderImage>> {
        let padding = 1.0 + self.stroke as f32 / 2.0;
        let start_x = padding + (-self.span).max(0) as f32;
        let end_x = padding + self.span.max(0) as f32;
        let height = self.height;
        let [(control_a, mid), (control_b, turn_end)] = branch_segments(
            point(px(start_x), px(0.0)),
            point(px(end_x), px(height as f32)),
        );
        let [a, mx, my, b, ty] =
            [control_a.y, mid.x, mid.y, control_b.y, turn_end.y].map(f32::from);
        let dimensions = self.size();
        let width = i32::from(dimensions.width);
        let stroke = self.stroke;
        let color = self.color;
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">
                <path d="M {start_x} 0 C {start_x} {a} {start_x} {a} {mx} {my} C {end_x} {b} {end_x} {b} {end_x} {ty} L {end_x} {height}"
                    fill="none" stroke="#{color:06x}" stroke-width="{stroke}"/>
            </svg>"##
        );
        let svg = renderer.parse_svg(svg.as_bytes()).ok()?;
        renderer
            .render_parsed(&svg, SvgSize::ExactSize(dimensions))
            .ok()
    }
}

impl Asset for BranchSprite {
    type Source = Self;
    type Output = Option<Arc<RenderImage>>;

    fn load(source: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        let in_flight = cx.global::<BranchSpriteBudget>().in_flight.clone();
        in_flight.fetch_add(1, Ordering::Relaxed);
        async move {
            let image = source.rasterize(&renderer);
            in_flight.fetch_sub(1, Ordering::Relaxed);
            image
        }
    }
}

#[derive(Default)]
struct BranchSpriteBudget {
    admitted: RefCell<HashSet<BranchSprite>>,
    pixels: Cell<i32>,
    in_flight: Arc<AtomicUsize>,
}

impl Global for BranchSpriteBudget {}

impl BranchSpriteBudget {
    fn admit(&self, sprite: BranchSprite) -> bool {
        let mut admitted = self.admitted.borrow_mut();
        if admitted.contains(&sprite) {
            return true;
        }
        let sz = sprite.size();
        let pixels = self.pixels.get() + i32::from(sz.width) * i32::from(sz.height);
        if admitted.len() >= 192
            || pixels > 512 * 1024
            || self.in_flight.load(Ordering::Relaxed) >= 8
        {
            return false;
        }
        admitted.insert(sprite);
        self.pixels.set(pixels);
        true
    }

    fn reset(&self) {
        self.admitted.borrow_mut().clear();
        self.pixels.set(0);
    }
}

/// Clears the admitted branch sprite budget so newly colored or scaled sprites can be cached
/// after a theme or UI scale update.
pub fn reset_branch_sprite_budget(cx: &mut App) {
    if let Some(budget) = cx.try_global::<BranchSpriteBudget>() {
        budget.reset();
    }
}

fn paint_dot(window: &mut Window, center: Point<Pixels>, diameter: Pixels, color: Hsla) {
    let radius = diameter / 2.0;
    let bounds = Bounds::new(
        point(center.x - radius, center.y - radius),
        size(diameter, diameter),
    );
    window.paint_quad(gpui::PaintQuad {
        bounds,
        corner_radii: Corners::all(radius),
        background: color.into(),
        border_widths: Default::default(),
        border_color: gpui::transparent_black(),
        border_style: gpui::BorderStyle::Solid,
    });
}

fn paint_ring(
    window: &mut Window,
    center: Point<Pixels>,
    diameter: Pixels,
    fill_color: Hsla,
    stroke_color: Hsla,
    stroke_width: Pixels,
    dashed: bool,
) {
    let radius = diameter / 2.0;
    let bounds = Bounds::new(
        point(center.x - radius, center.y - radius),
        size(diameter, diameter),
    );
    window.paint_quad(gpui::PaintQuad {
        bounds,
        corner_radii: Corners::all(radius),
        background: fill_color.into(),
        border_widths: gpui::Edges::all(stroke_width),
        border_color: stroke_color,
        border_style: if dashed {
            gpui::BorderStyle::Dashed
        } else {
            gpui::BorderStyle::Solid
        },
    });
}

/// Renders one scaled graph lane cell for `row_index` inside `uniform_list`.
pub fn render_graph_cell(
    layout: Arc<GraphLayout>,
    row_index: usize,
    width: f32,
    ui_scale: f32,
    colors: GitVeinColors,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let Some(row) = layout.rows.get(row_index) else {
                return;
            };
            let palette = colors.graph_colors;
            let mid = bounds.center().y;
            let stroke = LaneStroke::new(window.scale_factor(), ui_scale);
            let top = stroke.snap(bounds.top());
            let bottom = stroke.snap(bounds.bottom());

            let lane_spacing = LANE_SPACING * ui_scale;
            let lane_inset = LANE_INSET * ui_scale;
            let natural_span =
                ((layout.max_lanes.saturating_sub(1)) as f32 * lane_spacing).max(1.0);
            let avail_span = (width - lane_inset * 2.0 - 8.0 * ui_scale).max(1.0);
            let spacing = px(lane_spacing * (avail_span / natural_span).min(1.0));
            let at =
                |lane: usize| stroke.center(bounds.left() + px(lane_inset) + spacing * lane as f32);

            let row_color = palette[row.color_idx % palette.len()];
            let x = at(row.lane);

            // 1. Vertical pass-through lanes
            for &(lane, idx) in &row.through_lanes {
                stroke.paint_vertical(window, at(lane), top, bottom, palette[idx % palette.len()]);
            }

            // 2. Incoming vertical line from previous row into this node
            if row.incoming_from_top {
                stroke.paint_vertical(window, x, top, mid, row_color);
            }

            // 3. Converging lanes from top merging into this node
            for &(from_lane, idx) in &row.merge_in_lanes {
                let from_x = at(from_lane);
                let color = palette[idx % palette.len()];
                stroke.paint_branch(window, cx, point(from_x, top), point(x, mid), color);
            }

            // 4. Outgoing edges to parent commits
            for edge in &row.parent_edges {
                let color = if edge.dashed {
                    colors.warning
                } else {
                    palette[edge.color_idx % palette.len()]
                };
                let parent_x = at(edge.to_lane);
                if parent_x == x {
                    if edge.dashed {
                        stroke.paint_dashed_vertical(window, x, mid, bottom, color);
                    } else {
                        stroke.paint_vertical(window, x, mid, bottom, color);
                    }
                } else {
                    stroke.paint_branch(window, cx, point(x, mid), point(parent_x, bottom), color);
                }
            }

            // 5. Commit node circle
            let bg: Hsla = rgb(colors.background).into();
            match row.row_kind {
                GraphNodeKind::Uncommitted => {
                    paint_ring(
                        window,
                        point(x, mid),
                        px(9.5 * ui_scale),
                        bg,
                        rgb(colors.warning).into(),
                        px(1.8 * ui_scale),
                        true,
                    );
                }
                GraphNodeKind::Merge => {
                    paint_ring(
                        window,
                        point(x, mid),
                        px(9.2 * ui_scale),
                        bg,
                        rgb(row_color).into(),
                        px(2.0 * ui_scale),
                        false,
                    );
                }
                GraphNodeKind::Head => {
                    paint_dot(
                        window,
                        point(x, mid),
                        px(10.5 * ui_scale),
                        rgb(row_color).into(),
                    );
                    paint_dot(window, point(x, mid), px(6.8 * ui_scale), bg);
                    paint_dot(
                        window,
                        point(x, mid),
                        px(3.8 * ui_scale),
                        rgb(row_color).into(),
                    );
                }
                GraphNodeKind::Normal => {
                    paint_dot(window, point(x, mid), px(9.0 * ui_scale), bg);
                    paint_dot(
                        window,
                        point(x, mid),
                        px(6.6 * ui_scale),
                        rgb(row_color).into(),
                    );
                }
            }
        },
    )
    .w(px(width))
    .h_full()
    .flex_shrink_0()
}

/// Renders continuous vertical graph pass-through rails spanning the height of an expanded
/// inline commit preview drawer beneath `row_index`, seamlessly connecting `row_index`'s
/// outgoing edges to `row_index + 1`.
pub fn render_graph_passthrough_cell(
    layout: Arc<GraphLayout>,
    row_index: usize,
    width: f32,
    ui_scale: f32,
    colors: GitVeinColors,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _cx| {
            let Some(row) = layout.rows.get(row_index) else {
                return;
            };
            let palette = colors.graph_colors;
            let stroke = LaneStroke::new(window.scale_factor(), ui_scale);
            let top = stroke.snap(bounds.top());
            let bottom = stroke.snap(bounds.bottom());

            let lane_spacing = LANE_SPACING * ui_scale;
            let lane_inset = LANE_INSET * ui_scale;
            let natural_span =
                ((layout.max_lanes.saturating_sub(1)) as f32 * lane_spacing).max(1.0);
            let avail_span = (width - lane_inset * 2.0 - 8.0 * ui_scale).max(1.0);
            let spacing = px(lane_spacing * (avail_span / natural_span).min(1.0));
            let at =
                |lane: usize| stroke.center(bounds.left() + px(lane_inset) + spacing * lane as f32);

            let mut painted_lanes = HashSet::<usize>::new();

            // 1. Existing pass-through lanes that continue past this row
            for &(lane, idx) in &row.through_lanes {
                if painted_lanes.insert(lane) {
                    stroke.paint_vertical(
                        window,
                        at(lane),
                        top,
                        bottom,
                        palette[idx % palette.len()],
                    );
                }
            }

            // 2. Outgoing edges leaving the bottom of `row_index` at `edge.to_lane`
            for edge in &row.parent_edges {
                if painted_lanes.insert(edge.to_lane) {
                    let color = if edge.dashed {
                        colors.warning
                    } else {
                        palette[edge.color_idx % palette.len()]
                    };
                    if edge.dashed {
                        stroke.paint_dashed_vertical(window, at(edge.to_lane), top, bottom, color);
                    } else {
                        stroke.paint_vertical(window, at(edge.to_lane), top, bottom, color);
                    }
                }
            }
        },
    )
    .w(px(width))
    .h_full()
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_land_on_pixel_aligned_edges() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            for ui_scale in [0.8_f32, 1.0, 1.25, 1.5] {
                let stroke = LaneStroke::new(scale, ui_scale);
                let seam = stroke.snap(px(71.3));
                let left = stroke.center(px(18.35));
                let right = stroke.center(px(41.6));
                for (start_x, end_x) in [(left, right), (right, left)] {
                    let path = stroke
                        .branch_path(point(start_x, px(54.3)), point(end_x, seam))
                        .unwrap();
                    let half = stroke.width / 2.0;
                    for edge in [end_x - half, end_x + half] {
                        let device_x = f32::from(edge) * scale;
                        assert!((device_x - device_x.round()).abs() < 0.001);
                    }
                    let _ = path;
                }
            }
        }
    }

    #[test]
    fn branch_sprite_budget_bounds_entries() {
        let budget = BranchSpriteBudget::default();
        let sprite = BranchSprite {
            span: 14,
            height: 14,
            stroke: 2,
            color: 0x5b9cf6,
        };
        assert!(budget.admit(sprite));
        budget.in_flight.store(8, Ordering::Relaxed);
        assert!(!budget.admit(BranchSprite { span: 28, ..sprite }));
        assert!(budget.admit(sprite));
    }

    #[test]
    fn branch_sprite_budget_reset_restores_capacity_after_limit() {
        let budget = BranchSpriteBudget::default();
        for i in 0..192_u32 {
            let sprite = BranchSprite {
                span: 14,
                height: 14,
                stroke: 2,
                color: 0x100000 + i,
            };
            assert!(budget.admit(sprite), "sprite {i} should be admitted");
        }
        assert_eq!(budget.admitted.borrow().len(), 192);
        assert!(budget.pixels.get() > 0);

        let overflow = BranchSprite {
            span: 14,
            height: 14,
            stroke: 2,
            color: 0x200000,
        };
        assert!(
            !budget.admit(overflow),
            "193rd unique sprite must be rejected once budget reaches 192"
        );

        budget.reset();
        assert!(budget.admitted.borrow().is_empty());
        assert_eq!(budget.pixels.get(), 0);

        assert!(
            budget.admit(overflow),
            "previously rejected sprite must be admitted after reset"
        );
        for i in 1..192_u32 {
            let fresh = BranchSprite {
                span: 28,
                height: 16,
                stroke: 2,
                color: 0x300000 + i,
            };
            assert!(
                budget.admit(fresh),
                "fresh sprite {i} should be admitted after reset"
            );
        }
        assert_eq!(budget.admitted.borrow().len(), 192);
    }
}
