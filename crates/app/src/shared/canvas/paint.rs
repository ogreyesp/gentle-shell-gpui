//! What every canvas paints: the dotted grid, dashes and the minimap.

use gentle_core::genui::layout::{self, Rect};
use gpui_kit::*;

use super::GRID;
use crate::shared::ui;

/// Dots closer than this (px) are thinned out to every other line.
const MIN_DOT_GAP: f32 = 10.;

/// React Flow's dotted background: one dot per grid crossing, moving and
/// scaling with the view (`scale` px per diagram unit, `pan` px).
pub fn grid(bounds: Bounds<Pixels>, scale: f32, pan: Point<f32>, window: &mut Window) {
    let mut gap = GRID * scale;
    while gap < MIN_DOT_GAP {
        gap *= 2.;
    }
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let dot = (1.6 * scale.min(1.)).max(1.);
    let color = ui::border_strong();
    let mut y = pan.y.rem_euclid(gap);
    while y < h {
        let mut x = pan.x.rem_euclid(gap);
        while x < w {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(px(x - dot / 2.), px(y - dot / 2.)),
                    size(px(dot), px(dot)),
                ),
                color,
            ));
            x += gap;
        }
        y += gap;
    }
}

/// Dashes `on` long every `on + off` along `points`, the pattern shifted
/// forward by `shift` (px).
pub fn dash_polyline(
    path: &mut PathBuilder,
    points: &[Point<Pixels>],
    on: f32,
    off: f32,
    shift: f32,
) {
    let period = on + off;
    if period <= 0. || points.len() < 2 {
        return;
    }
    // Distance into the pattern at the start of the line.
    let mut phase = (-shift).rem_euclid(period);
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
        let len = dx.hypot(dy);
        if len <= f32::EPSILON {
            continue;
        }
        let at = |d: f32| point(a.x + px(dx * d / len), a.y + px(dy * d / len));
        let mut d = 0.;
        while d < len {
            let (in_dash, left) = if phase < on {
                (true, on - phase)
            } else {
                (false, period - phase)
            };
            let step = left.min(len - d);
            if in_dash {
                path.move_to(at(d));
                path.line_to(at(d + step));
            }
            d += step;
            phase = (phase + step) % period;
        }
    }
}

/// The scale and offset (px) that fit `content` (diagram units) in a
/// minimap of `size`, centered with a small margin.
pub fn minimap_fit(content: Rect, size: Size<Pixels>) -> (f32, layout::Point) {
    const MARGIN: f32 = 6.;
    let (w, h) = (
        f32::from(size.width) - 2. * MARGIN,
        f32::from(size.height) - 2. * MARGIN,
    );
    if w <= 0. || h <= 0. || content.w <= 0. || content.h <= 0. {
        return (0., layout::Point::default());
    }
    let k = (w / content.w).min(h / content.h);
    (
        k,
        layout::Point {
            x: MARGIN + (w - content.w * k) / 2. - content.x * k,
            y: MARGIN + (h - content.h * k) / 2. - content.y * k,
        },
    )
}

/// The minimap: the diagram's nodes as small boxes and the canvas' view.
pub struct MiniMap {
    pub nodes: Vec<(Rect, Hsla)>,
    pub view: Rect,
    pub content: Rect,
}

impl MiniMap {
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let (k, offset) = minimap_fit(self.content, bounds.size);
        if k <= 0. {
            return;
        }
        let at = |r: &Rect| {
            Bounds::new(
                bounds.origin + point(px(r.x * k + offset.x), px(r.y * k + offset.y)),
                size(px((r.w * k).max(2.)), px((r.h * k).max(2.))),
            )
        };
        for (rect, color) in &self.nodes {
            window.paint_quad(fill(at(rect), *color).corner_radii(px(2.)));
        }
        window.paint_quad(quad(
            at(&self.view),
            px(3.),
            ui::accent().opacity(0.08),
            px(1.),
            ui::accent().opacity(0.7),
            BorderStyle::Solid,
        ));
    }
}

#[cfg(test)]
mod tests {
    use gentle_core::genui::layout::Rect;
    use gpui_kit::{px, size};

    use super::minimap_fit;

    #[test]
    fn minimap_fits_and_centers_content() {
        let content = Rect {
            x: -100.,
            y: 0.,
            w: 400.,
            h: 100.,
        };
        let (k, offset) = minimap_fit(content, size(px(212.), px(112.)));
        assert_eq!(k, 0.5);
        // Left edge at the margin, vertically centered.
        assert_eq!(content.x * k + offset.x, 6.);
        assert_eq!(content.y * k + offset.y, 6. + (100. - 50.) / 2.);
        assert_eq!(minimap_fit(Rect::default(), size(px(10.), px(10.))).0, 0.);
    }
}
