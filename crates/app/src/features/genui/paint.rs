//! Paints what sits under a diagram's nodes: the dotted grid, group boxes
//! (tinted containers), the edges with their open chevron arrowheads (async
//! and data ones with marching dashes), the connection being drawn and the
//! selection box; and the minimap. Nodes, group tags and labels are elements
//! on top (text, hover, clicks). Only what the canvas shows is painted.

use gentle_core::genui::diagram::EdgeStyle;
use gentle_core::genui::layout::{self, EdgePath, Rect};
use gpui_kit::*;

use super::look;
pub(super) use crate::shared::canvas::paint::{MiniMap, dash_polyline, grid};
use crate::shared::ui;

/// Points per Bézier segment when an edge is dashed by hand.
const FLATTEN: usize = 16;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum EdgeLook {
    Normal,
    Hovered,
    Selected,
}

pub(super) struct EdgeDraw {
    pub path: EdgePath,
    pub style: EdgeStyle,
    /// The edge's `color` tone, which overrides its style's.
    pub tone: Option<Hsla>,
    pub alpha: f32,
    pub look: EdgeLook,
}

/// What one frame paints, captured when the view renders.
pub(super) struct Frame {
    /// Group boxes: where, in which tone, and whether selected.
    pub groups: Vec<(Rect, Hsla, bool)>,
    pub edges: Vec<EdgeDraw>,
    /// Pixels per diagram unit, and the pan (px).
    pub scale: f32,
    pub pan: Point<f32>,
    /// How far marching dashes have marched (diagram units), when they move.
    pub march: Option<f32>,
    /// From a node's handle to the pointer (diagram units).
    pub connect: Option<(layout::Point, layout::Point)>,
    /// The shift-drag selection box (diagram units).
    pub select: Option<Rect>,
}

/// Whether async/data edges march.
pub(super) fn animated(style: EdgeStyle) -> bool {
    matches!(style, EdgeStyle::Async | EdgeStyle::Data)
}

impl Frame {
    fn at(&self, origin: Point<Pixels>, p: layout::Point) -> Point<Pixels> {
        point(
            origin.x + px(p.x * self.scale + self.pan.x),
            origin.y + px(p.y * self.scale + self.pan.y),
        )
    }

    /// The canvas in diagram units, to skip what's off screen.
    fn visible(&self, bounds: Bounds<Pixels>) -> Rect {
        Rect {
            x: -self.pan.x / self.scale,
            y: -self.pan.y / self.scale,
            w: f32::from(bounds.size.width) / self.scale,
            h: f32::from(bounds.size.height) / self.scale,
        }
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let origin = bounds.origin;
        let visible = self.visible(bounds);
        let s = self.scale;
        grid(bounds, self.scale, self.pan, window);
        for (rect, tone, selected) in &self.groups {
            if !rect.intersects(&visible) {
                continue;
            }
            window.paint_quad(quad(
                Bounds::new(
                    self.at(
                        origin,
                        layout::Point {
                            x: rect.x,
                            y: rect.y,
                        },
                    ),
                    size(px(rect.w * s), px(rect.h * s)),
                ),
                px(look::GROUP_RADIUS * s),
                look::group_fill(*tone),
                px(1.5),
                if *selected {
                    ui::accent()
                } else {
                    look::group_border(*tone)
                },
                BorderStyle::Solid,
            ));
        }
        for edge in &self.edges {
            if edge.alpha <= 0.01 || !edge.path.bounds().inflate(12.).intersects(&visible) {
                continue;
            }
            self.edge(origin, edge, window);
        }
        if let Some((from, to)) = self.connect {
            let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
            path.move_to(self.at(origin, from));
            path.line_to(self.at(origin, to));
            if let Ok(path) = path.build() {
                window.paint_path(path, ui::accent());
            }
        }
        if let Some(r) = self.select {
            window.paint_quad(quad(
                Bounds::new(
                    self.at(origin, layout::Point { x: r.x, y: r.y }),
                    size(px(r.w * s), px(r.h * s)),
                ),
                px(4.),
                ui::accent().opacity(0.08),
                px(1.),
                ui::accent().opacity(0.6),
                BorderStyle::Dashed,
            ));
        }
    }

    fn edge(&self, origin: Point<Pixels>, edge: &EdgeDraw, window: &mut Window) {
        let s = self.scale.max(0.4);
        // Strokes and the arrowhead stop growing past 150 %.
        let k = s.min(1.5);
        // The style keeps its meaning (async, data, dependency); an edge's
        // `color` recolors it without losing the dashes.
        let (color, width, dash): (Hsla, f32, Option<[f32; 2]>) = match edge.style {
            EdgeStyle::Sync => (look::line(), look::EDGE_WIDTH, None),
            EdgeStyle::Async => (ui::warning(), look::EDGE_WIDTH, Some([6., 4.])),
            EdgeStyle::Data => (ui::info(), look::EDGE_WIDTH * 1.5, Some([10., 5.])),
            EdgeStyle::Dependency => (ui::faint(), look::EDGE_WIDTH, Some([2., 4.])),
        };
        let color = match edge.look {
            EdgeLook::Selected => ui::accent(),
            EdgeLook::Hovered => ui::accent().opacity(0.75),
            EdgeLook::Normal => edge.tone.unwrap_or(color),
        }
        .opacity(edge.alpha);
        let width = match edge.look {
            EdgeLook::Normal => width,
            _ => width + 1.,
        } * k;
        let mut path = PathBuilder::stroke(px(width));
        match dash {
            None => {
                path.move_to(self.at(origin, edge.path.start()));
                for seg in &edge.path.segments {
                    path.cubic_bezier_to(
                        self.at(origin, seg.to),
                        self.at(origin, seg.c1),
                        self.at(origin, seg.c2),
                    );
                }
            }
            Some([on, off]) => {
                // Dashed by hand: GPUI's dashes can't be offset, and
                // animated edges march by shifting where the pattern starts.
                let mut points: Vec<Point<Pixels>> = Vec::new();
                for (i, seg) in edge.path.segments.iter().enumerate() {
                    let start = if i == 0 { 0 } else { 1 };
                    for k in start..=FLATTEN {
                        let t = k as f32 / FLATTEN as f32;
                        let u = 1. - t;
                        let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                        let p = layout::Point {
                            x: a * seg.from.x + b * seg.c1.x + c * seg.c2.x + d * seg.to.x,
                            y: a * seg.from.y + b * seg.c1.y + c * seg.c2.y + d * seg.to.y,
                        };
                        points.push(self.at(origin, p));
                    }
                }
                let shift = if animated(edge.style) {
                    self.march.unwrap_or(0.) * self.scale
                } else {
                    0.
                };
                dash_polyline(&mut path, &points, on * s, off * s, shift);
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        // An open chevron at the end: the line runs into its tip, so the
        // two read as one stroke.
        let dir = edge.path.end_direction();
        let [left, tip, right] = look::chevron(self.at(origin, edge.path.end()), (dir.x, dir.y), k);
        let mut arrow = PathBuilder::stroke(px(width));
        arrow.move_to(left);
        arrow.line_to(tip);
        arrow.line_to(right);
        if let Ok(arrow) = arrow.build() {
            window.paint_path(arrow, color);
        }
    }
}
