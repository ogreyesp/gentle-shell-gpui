//! The canvas the diagram-like surfaces and the database's diagram share: the
//! dotted grid, pan, zoom, fit, the minimap and the controls over it, and
//! the lines and boxes painted under each one's cards ([`Shape`], [`Scene`]).
//! What they look like is in [`look`].

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gentle_core::genui::layout::{self, EdgePath, Rect};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::*;

use self::motion::ViewTween;
use self::paint::{MiniMap, minimap_fit};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

pub mod look;
pub mod motion;
pub mod paint;
pub mod picture;

/// Zoom limits, as a factor of the interface size.
pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 2.5;
/// The automatic fit doesn't go below this: labels stay readable.
pub const READABLE_ZOOM: f32 = 0.6;
/// Dragged and added nodes snap to this grid (diagram units); the
/// background's dots mark it.
pub const GRID: f32 = 20.;
/// Zoom buttons' step.
pub const ZOOM_STEP: f32 = 1.25;
/// The smallest zoom of a picture ([`Canvas::picture`]) that is seen whole
/// before it.
const PICTURE_ZOOM: f32 = 0.05;
const MINIMAP_W: f32 = 168.;
const MINIMAP_H: f32 = 108.;
/// A press that moves less than this (px) is a click, not a drag.
pub const CLICK_SLOP: f32 = 3.;

/// Pan, zoom and what the pointer does to them.
pub struct Canvas {
    /// Px from the canvas' top-left.
    pub pan: Point<f32>,
    /// × the interface size.
    pub zoom: f32,
    fitted_for: Option<Size<Pixels>>,
    /// The user panned or zoomed: a resize no longer refits.
    touched: bool,
    tween: Option<ViewTween>,
    /// The canvas' and the minimap's bounds last frame.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    minimap: Rc<Cell<Bounds<Pixels>>>,
    /// What the kind drew last frame (diagram units).
    content: Rect,
    /// Panning: where the press was, the pan then, whether it moved.
    panning: Option<(Point<Pixels>, Point<f32>, bool)>,
    minimap_drag: bool,
    /// A rename in progress.
    pub edit: Option<CanvasEdit>,
    /// The smallest zoom, and the smallest of the automatic fit.
    least: (f32, f32),
    /// See [`Canvas::picture`].
    picture: bool,
    /// What the fit leaves free at the foot (px), for what floats there.
    pub foot: f32,
}

/// A text field over the canvas: `target` says what it renames (the kind
/// reads it), `at` where it sits (diagram units).
pub struct CanvasEdit {
    pub target: String,
    pub at: Rect,
    pub input: Entity<InputState>,
    pub _subscription: Subscription,
}

impl Canvas {
    pub fn new() -> Self {
        Self {
            pan: Point::default(),
            zoom: 1.,
            fitted_for: None,
            touched: false,
            tween: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            minimap: Rc::new(Cell::new(Bounds::default())),
            content: Rect::default(),
            panning: None,
            minimap_drag: false,
            edit: None,
            least: (MIN_ZOOM, READABLE_ZOOM),
            picture: false,
            foot: 0.,
        }
    }

    /// One for a picture, which is seen whole at first however big it is.
    pub fn picture() -> Self {
        Self {
            least: (PICTURE_ZOOM, PICTURE_ZOOM),
            picture: true,
            ..Self::new()
        }
    }

    /// Pixels per diagram unit.
    pub fn scale(&self, rem: Pixels) -> f32 {
        self.zoom * f32::from(rem) / 16.
    }

    /// A window point in diagram units.
    pub fn to_world(&self, position: Point<Pixels>, rem: Pixels) -> layout::Point {
        let local = position - self.bounds.get().origin;
        let s = self.scale(rem);
        layout::Point {
            x: (f32::from(local.x) - self.pan.x) / s,
            y: (f32::from(local.y) - self.pan.y) / s,
        }
    }

    /// A diagram point on the canvas (px from its top-left).
    pub fn at(&self, x: f32, y: f32, rem: Pixels) -> (Pixels, Pixels) {
        let s = self.scale(rem);
        (px(x * s + self.pan.x), px(y * s + self.pan.y))
    }

    /// The canvas in diagram units.
    pub fn visible(&self, rem: Pixels) -> Rect {
        let s = self.scale(rem);
        let size = self.bounds.get().size;
        Rect {
            x: -self.pan.x / s,
            y: -self.pan.y / s,
            w: f32::from(size.width) / s,
            h: f32::from(size.height) / s,
        }
    }

    /// The zoom at which all of `content` is in sight.
    fn whole_zoom(&self, rem: Pixels) -> f32 {
        self.zoom_for(self.content.inflate(24.), rem)
    }

    /// The zoom at which `content` takes all the canvas.
    pub fn zoom_for(&self, content: Rect, rem: Pixels) -> f32 {
        let size = self.bounds.get().size;
        let (w, h) = (f32::from(size.width), f32::from(size.height) - self.foot);
        if content.w <= 0. || content.h <= 0. {
            return 1.;
        }
        (w / content.w).min(h / content.h) / (f32::from(rem) / 16.)
    }

    /// The pan and zoom fitting `content`, at most 100 % and at least
    /// `floor`; past the floor the view starts at the content's top-left.
    fn fit_target(&self, floor: f32, rem: Pixels) -> Option<(Point<f32>, f32)> {
        let whole = self.whole_zoom(rem).clamp(floor, 1.);
        self.target_at(self.content.inflate(24.), whole, rem)
    }

    /// The pan that has `content` in the middle at `zoom`, or from its
    /// top-left when it doesn't fit.
    fn target_at(&self, content: Rect, zoom: f32, rem: Pixels) -> Option<(Point<f32>, f32)> {
        let size = self.bounds.get().size;
        let (w, h) = (f32::from(size.width), f32::from(size.height) - self.foot);
        if w < 1. || h < 1. {
            return None;
        }
        let s = zoom * f32::from(rem) / 16.;
        let axis = |view: f32, start: f32, length: f32| {
            if length * s <= view {
                view / 2. - (start + length / 2.) * s
            } else {
                -start * s
            }
        };
        Some((
            point(axis(w, content.x, content.w), axis(h, content.y, content.h)),
            zoom,
        ))
    }

    /// Each frame, before drawing `content`: advance the view's tween, fit
    /// the first frame and on resizes the user didn't override. Whether
    /// the view still eases.
    pub fn prepare(&mut self, content: Rect, rem: Pixels) -> bool {
        self.content = content;
        let mut tweening = false;
        if let Some(tween) = &self.tween {
            let ((pan, zoom), done) = tween.at(Instant::now());
            (self.pan, self.zoom) = (pan, zoom);
            if done {
                self.tween = None;
            }
            tweening = !done;
        }
        let size = self.bounds.get().size;
        if self.picture && size.width > px(1.) && size.height > px(1.) {
            let least = self.whole_zoom(rem).min(PICTURE_ZOOM);
            self.least = (least, least);
        }
        let refit = self.fitted_for.is_none()
            || (!self.touched && self.tween.is_none() && self.fitted_for != Some(size));
        if refit
            && size.width > px(1.)
            && size.height > px(1.)
            && let Some((pan, zoom)) = self.fit_target(self.least.1, rem)
        {
            (self.pan, self.zoom) = (pan, zoom);
            self.fitted_for = Some(size);
        }
        tweening
    }

    fn ease_to(&mut self, target: (Point<f32>, f32), cx: &App) {
        if cx.reduce_motion() {
            self.tween = None;
            (self.pan, self.zoom) = target;
        } else {
            self.tween = Some(ViewTween::new(
                (self.pan, self.zoom),
                target,
                Instant::now(),
            ));
        }
    }

    pub fn fit_animated(&mut self, rem: Pixels, cx: &App) {
        if let Some(target) = self.fit_target(self.least.0, rem) {
            self.touched = false;
            self.fitted_for = Some(self.bounds.get().size);
            self.ease_to(target, cx);
        }
    }

    /// Ease to where `part` is in the middle, at `zoom`.
    pub fn show(&mut self, part: Rect, zoom: f32, rem: Pixels, cx: &App) {
        if let Some(target) = self.target_at(part, zoom, rem) {
            self.keep();
            self.fitted_for = Some(self.bounds.get().size);
            self.ease_to(target, cx);
        }
    }

    /// The view stays where it is: a resize no longer refits.
    pub fn keep(&mut self) {
        self.touched = true;
    }

    /// The zoom buttons: around the canvas' center, from where a running
    /// tween was heading.
    pub fn zoom_center(&mut self, factor: f32, rem: Pixels, cx: &App) {
        let (pan, zoom) = self
            .tween
            .as_ref()
            .map_or((self.pan, self.zoom), ViewTween::target);
        let size = self.bounds.get().size;
        let anchor = point(f32::from(size.width) / 2., f32::from(size.height) / 2.);
        let unit = f32::from(rem) / 16.;
        let world = point(
            (anchor.x - pan.x) / (zoom * unit),
            (anchor.y - pan.y) / (zoom * unit),
        );
        let zoom = (zoom * factor).clamp(self.least.0, MAX_ZOOM);
        let s = zoom * unit;
        self.touched = true;
        self.ease_to(
            (point(anchor.x - world.x * s, anchor.y - world.y * s), zoom),
            cx,
        );
    }

    /// Zoom by `factor` keeping the point under `position` still.
    pub fn zoom_at(&mut self, factor: f32, position: Point<Pixels>, rem: Pixels) {
        self.tween = None;
        let before = self.to_world(position, rem);
        self.zoom = (self.zoom * factor).clamp(self.least.0, MAX_ZOOM);
        let s = self.scale(rem);
        let local = position - self.bounds.get().origin;
        self.pan = point(
            f32::from(local.x) - before.x * s,
            f32::from(local.y) - before.y * s,
        );
        self.touched = true;
    }

    pub fn navigate_minimap(&mut self, position: Point<Pixels>, rem: Pixels) {
        let map = self.minimap.get();
        let content = self.content.union(&self.visible(rem));
        let (k, offset) = minimap_fit(content, map.size);
        if k <= 0. {
            return;
        }
        let local = position - map.origin;
        let world = layout::Point {
            x: (f32::from(local.x) - offset.x) / k,
            y: (f32::from(local.y) - offset.y) / k,
        };
        let s = self.scale(rem);
        let size = self.bounds.get().size;
        self.tween = None;
        self.pan = point(
            f32::from(size.width) / 2. - world.x * s,
            f32::from(size.height) / 2. - world.y * s,
        );
        self.touched = true;
    }
}

impl Canvas {
    /// A press on the background: the view follows the pointer.
    pub fn start_pan(&mut self, position: Point<Pixels>) {
        self.tween = None;
        self.panning = Some((position, self.pan, false));
    }

    /// The pointer moved: the view follows it, when the background or the
    /// minimap is held. Whether one was.
    pub fn follow(&mut self, position: Point<Pixels>, rem: Pixels) -> bool {
        if let Some((from, pan, moving)) = &mut self.panning {
            *moving |= moved(*from, position);
            let d = position - *from;
            self.pan = point(pan.x + f32::from(d.x), pan.y + f32::from(d.y));
            self.touched = true;
            return true;
        }
        if self.minimap_drag {
            self.navigate_minimap(position, rem);
            return true;
        }
        false
    }

    /// Let go of what was held; for the background, whether it had moved.
    pub fn release(&mut self) -> Option<bool> {
        self.minimap_drag = false;
        self.panning.take().map(|(_, _, moving)| moving)
    }

    /// Whether the background is being dragged.
    pub fn is_panning(&self) -> bool {
        self.panning.is_some_and(|(_, _, moved)| moved)
    }

    /// Move the view by what a wheel or a trackpad scrolled.
    pub fn pan_by(&mut self, delta: Point<Pixels>) {
        self.tween = None;
        self.pan.x += f32::from(delta.x);
        self.pan.y += f32::from(delta.y);
        self.touched = true;
    }
}

/// How much a wheel or a trackpad zooms for `delta`.
pub fn wheel_factor(delta: Point<Pixels>) -> f32 {
    (1. + f32::from(delta.y) / 300.).clamp(0.5, 2.)
}

/// Whether the pointer moved past a click since `from`.
pub fn moved(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let d = to - from;
    f32::from(d.x).hypot(f32::from(d.y)) >= CLICK_SLOP
}

// ── Shapes ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
pub enum Head {
    None,
    /// An open chevron (`look::chevron`), stroked at the curve's width:
    /// every arrow on the canvases ends this way, as on the diagram; a
    /// message's kind shows in its color and dash instead.
    Arrow,
}

/// What a kind paints under its elements (diagram units; stroke widths
/// in px at 100 %).
pub enum Shape {
    Box {
        rect: Rect,
        fill: Hsla,
        border: Option<Hsla>,
        /// The border's width in px (a hairline is 1, a container's 1.5).
        border_width: f32,
        radius: f32,
        dashed: bool,
    },
    Line {
        from: layout::Point,
        to: layout::Point,
        color: Hsla,
        width: f32,
        dash: Option<[f32; 2]>,
    },
    Curve {
        path: EdgePath,
        color: Hsla,
        width: f32,
        dash: Option<[f32; 2]>,
        head: Head,
    },
    /// Filled.
    Polygon {
        points: Vec<layout::Point>,
        color: Hsla,
    },
    /// A connection being drawn, pointer-following.
    Rubber {
        from: layout::Point,
        to: layout::Point,
    },
}

/// The shapes on the grid, at a pan and a scale.
pub struct Scene {
    pub shapes: Vec<Shape>,
    pub scale: f32,
    pub pan: Point<f32>,
}

impl Scene {
    fn at(&self, origin: Point<Pixels>, p: layout::Point) -> Point<Pixels> {
        point(
            origin.x + px(p.x * self.scale + self.pan.x),
            origin.y + px(p.y * self.scale + self.pan.y),
        )
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let origin = bounds.origin;
        let s = self.scale;
        let stroke = s.clamp(0.4, 1.5);
        paint::grid(bounds, s, self.pan, window);
        for shape in &self.shapes {
            match shape {
                Shape::Box {
                    rect,
                    fill,
                    border,
                    border_width,
                    radius,
                    dashed,
                } => window.paint_quad(quad(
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
                    px(radius * s),
                    *fill,
                    px(if border.is_some() { *border_width } else { 0. }),
                    border.unwrap_or(*fill),
                    if *dashed {
                        BorderStyle::Dashed
                    } else {
                        BorderStyle::Solid
                    },
                )),
                Shape::Line {
                    from,
                    to,
                    color,
                    width,
                    dash,
                } => {
                    let points = [self.at(origin, *from), self.at(origin, *to)];
                    let mut path = PathBuilder::stroke(px(width * stroke));
                    match dash {
                        Some([on, off]) => {
                            paint::dash_polyline(&mut path, &points, on * stroke, off * stroke, 0.)
                        }
                        None => {
                            path.move_to(points[0]);
                            path.line_to(points[1]);
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, *color);
                    }
                }
                Shape::Curve {
                    path,
                    color,
                    width,
                    dash,
                    head,
                } => self.curve(origin, path, *color, width * stroke, *dash, *head, window),
                Shape::Polygon { points, color } => {
                    let points: Vec<Point<Pixels>> =
                        points.iter().map(|p| self.at(origin, *p)).collect();
                    let mut path = PathBuilder::fill();
                    path.add_polygon(&points, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, *color);
                    }
                }
                Shape::Rubber { from, to } => {
                    let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                    path.move_to(self.at(origin, *from));
                    path.line_to(self.at(origin, *to));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ui::accent());
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn curve(
        &self,
        origin: Point<Pixels>,
        path: &EdgePath,
        color: Hsla,
        width: f32,
        dash: Option<[f32; 2]>,
        head: Head,
        window: &mut Window,
    ) {
        let stroke = self.scale.clamp(0.4, 1.5);
        let dir = path.end_direction();
        let end = path.end();
        let mut points: Vec<Point<Pixels>> = Vec::new();
        for (i, seg) in path.segments.iter().enumerate() {
            for k in usize::from(i > 0)..=16 {
                let t = k as f32 / 16.;
                let u = 1. - t;
                let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                points.push(self.at(
                    origin,
                    layout::Point {
                        x: a * seg.from.x + b * seg.c1.x + c * seg.c2.x + d * seg.to.x,
                        y: a * seg.from.y + b * seg.c1.y + c * seg.c2.y + d * seg.to.y,
                    },
                ));
            }
        }
        let mut line = PathBuilder::stroke(px(width));
        match dash {
            Some([on, off]) => {
                paint::dash_polyline(&mut line, &points, on * stroke, off * stroke, 0.)
            }
            None => {
                line.move_to(points[0]);
                for p in &points[1..] {
                    line.line_to(*p);
                }
            }
        }
        if let Ok(line) = line.build() {
            window.paint_path(line, color);
        }
        if head == Head::Arrow {
            let [left, tip, right] = look::chevron(self.at(origin, end), (dir.x, dir.y), stroke);
            let mut arrow = PathBuilder::stroke(px(width));
            arrow.move_to(left);
            arrow.line_to(tip);
            arrow.line_to(right);
            if let Ok(arrow) = arrow.build() {
                window.paint_path(arrow, color);
            }
        }
    }
}

/// A straight path from `a` to `b` (one cubic), for [`Shape::Curve`].
pub fn straight(a: layout::Point, b: layout::Point) -> EdgePath {
    EdgePath {
        segments: vec![layout::Cubic {
            from: a,
            c1: a,
            c2: b,
            to: b,
        }],
    }
}

/// The nearest grid line.
pub fn snap(v: f32) -> f32 {
    (v / GRID).round() * GRID
}

// ── Over the canvas ────────────────────────────────────────────────────────

/// A view with a canvas, which its controls and its minimap move.
pub trait OnCanvas: Sized + 'static {
    fn the_canvas(&mut self) -> Option<&mut Canvas>;
}

/// What paints `scene` and keeps where the canvas is in `bounds`.
pub fn painter(bounds: Rc<Cell<Bounds<Pixels>>>, scene: Scene) -> impl IntoElement {
    canvas(
        move |now, window, _| {
            let old = bounds.get();
            bounds.set(now);
            if (old.size.width - now.size.width).abs() > px(1.)
                || (old.size.height - now.size.height).abs() > px(1.)
            {
                ui::request_animation_frame(window);
            }
        },
        move |bounds, _, window, _| scene.paint(bounds, window),
    )
    .absolute()
    .size_full()
}

/// Zoom in, out and fit, floating bottom-left.
pub fn controls<V: OnCanvas>(cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let control = |id: &'static str, icon: IconName, tip: String| {
        ActionButton::new(id)
            .debug_selector(|| id.into())
            .ghost()
            .xsmall()
            .text_color(ui::muted())
            .icon(Icon::new(icon))
            .tooltip(tip)
    };
    let zoom_in = language::text(cx, "genui.canvas.zoom_in");
    let zoom_out = language::text(cx, "genui.canvas.zoom_out");
    let fit = language::text(cx, "genui.canvas.fit");
    v_flex()
        .absolute()
        .left_2()
        .bottom_2()
        .p_0p5()
        .gap_0p5()
        .rounded_lg()
        .bg(ui::popover_bg())
        .border_1()
        .border_color(ui::border())
        .shadow_sm()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            control("genui-canvas-zoom-in", IconName::ZoomIn, zoom_in).on_click(cx.listener(
                |this, _, window, cx| {
                    let rem = window.rem_size();
                    if let Some(c) = this.the_canvas() {
                        c.zoom_center(ZOOM_STEP, rem, cx);
                    }
                    cx.notify();
                },
            )),
        )
        .child(
            control("genui-canvas-zoom-out", IconName::ZoomOut, zoom_out).on_click(cx.listener(
                |this, _, window, cx| {
                    let rem = window.rem_size();
                    if let Some(c) = this.the_canvas() {
                        c.zoom_center(1. / ZOOM_STEP, rem, cx);
                    }
                    cx.notify();
                },
            )),
        )
        .child(
            control("genui-canvas-fit", IconName::Scan, fit).on_click(cx.listener(
                |this, _, window, cx| {
                    let rem = window.rem_size();
                    if let Some(c) = this.the_canvas() {
                        c.fit_animated(rem, cx);
                    }
                    cx.notify();
                },
            )),
        )
}

/// The minimap of `boxes`, bottom-right: press or drag to move the view
/// there.
pub fn minimap<V: OnCanvas>(
    c: &Canvas,
    boxes: Vec<(Rect, Hsla)>,
    rem: Pixels,
    cx: &mut Context<V>,
) -> AnyElement {
    let view = c.visible(rem);
    let map = MiniMap {
        nodes: boxes,
        content: c.content.union(&view),
        view,
    };
    let cell = c.minimap.clone();
    div()
        .id("genui-canvas-minimap")
        .absolute()
        .right_2()
        .bottom_2()
        .w(rems(MINIMAP_W / 16.))
        .h(rems(MINIMAP_H / 16.))
        .rounded_lg()
        .bg(ui::popover_bg())
        .border_1()
        .border_color(ui::border())
        .shadow_sm()
        .overflow_hidden()
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let rem = window.rem_size();
                if let Some(c) = this.the_canvas() {
                    c.navigate_minimap(event.position, rem);
                    c.minimap_drag = true;
                }
                cx.notify();
            }),
        )
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .child(
            canvas(
                move |bounds, _, _| cell.set(bounds),
                move |bounds, _, window, _| map.paint(bounds, window),
            )
            .size_full(),
        )
        .into_any_element()
}
