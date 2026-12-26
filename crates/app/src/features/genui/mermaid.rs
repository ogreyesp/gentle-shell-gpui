//! A Mermaid diagram of an answer, away from it. Its picture stays in the
//! answer; this is the same source as a surface of the app's own (as the
//! task board is), read-only, on the canvas the diagram-like kinds share. It
//! draws the source itself and keeps the picture, so it stays as it was
//! opened whatever becomes of the answer.

use std::sync::Arc;

use gentle_core::genui::Snapshot;
use gentle_core::genui::layout::{Point, Rect};
use gpui_kit::component::{Size, v_flex};
use gpui_kit::*;
use resvg::{tiny_skia, usvg};

use super::canvas::{Canvas, Drawn};
use super::panel::{Body, PanelView};
use super::pointer::ZOOM_STEP;
use crate::features::files;
use crate::shared::{language, themes, ui};

/// Starts the id of a diagram's surface; the rest is its block's key
/// (`gentle_core::markdown::mermaid_keys`).
pub const MERMAID: &str = "app:mermaid:";

/// What a diagram is called: its kind, and its own title when it has one.
pub fn mermaid_title(source: &str, cx: &App) -> String {
    let (kind, own) = gentle_core::markdown::mermaid_title(source);
    let kind = language::text(cx, kind);
    own.map_or_else(|| kind.clone(), |own| format!("{kind} · {own}"))
}

/// The pixels of a part of the picture (`at`, in the picture's own units).
pub(super) struct Shot {
    image: Arc<RenderImage>,
    pub at: Rect,
    /// Pixels per unit.
    pub scale: f32,
}

impl Shot {
    /// `at` of `tree` at `scale` pixels per unit.
    fn take(tree: &usvg::Tree, at: Rect, scale: f32) -> Option<Self> {
        let (w, h) = ((at.w * scale).ceil(), (at.h * scale).ceil());
        let mut pixmap = tiny_skia::Pixmap::new(w as u32, h as u32)?;
        let place =
            tiny_skia::Transform::from_row(scale, 0., 0., scale, -at.x * scale, -at.y * scale);
        resvg::render(tree, place, &mut pixmap.as_mut());
        // GPUI reads BGRA, not multiplied by its alpha.
        let pixels = pixmap.pixels().iter().flat_map(|pixel| {
            let c = pixel.demultiply();
            [c.blue(), c.green(), c.red(), c.alpha()]
        });
        let buffer = image::RgbaImage::from_raw(w as u32, h as u32, pixels.collect())?;
        Some(Self {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
            at: Rect {
                w: w / scale,
                h: h / scale,
                ..at
            },
            scale,
        })
    }
}

struct Picture {
    svg: String,
    tree: Arc<usvg::Tree>,
    all: Rect,
    /// All of it, for where nothing sharper is ready.
    whole: Shot,
}

impl Picture {
    /// Draw `job`, off the UI thread.
    fn draw(job: &files::MermaidJob) -> Result<Self, String> {
        let svg = files::draw_mermaid(job)?;
        let options = usvg::Options {
            fontdb: files::DiagramRendererState::fonts(),
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_data(&svg, &options).map_err(|e| e.to_string())?;
        let size = tree.size();
        let all = Rect {
            x: 0.,
            y: 0.,
            w: size.width(),
            h: size.height(),
        };
        let scale = (2048. / all.w.max(all.h)).min(2.);
        let whole = Shot::take(&tree, all, scale).ok_or("the picture has no size")?;
        Ok(Self {
            svg: String::from_utf8_lossy(&svg).into_owned(),
            tree: Arc::new(tree),
            all,
            whole,
        })
    }
}

/// The longest side of a picture's pixels: what every graphics card takes.
const LONGEST: f32 = 8192.;

/// Where `a` and `b` meet, if they do.
fn meet(a: &Rect, b: &Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    a.intersects(b).then(|| Rect {
        x,
        y,
        w: a.right().min(b.right()) - x,
        h: a.bottom().min(b.bottom()) - y,
    })
}

/// Whether `shot` has every part of `seen`, but for a rounding.
fn covers(shot: &Rect, seen: &Rect) -> bool {
    let shot = shot.inflate(0.01);
    let corners = [(seen.x, seen.y), (seen.right(), seen.bottom())];
    corners.map(|(x, y)| shot.contains(Point { x, y })) == [true; 2]
}

pub(super) struct MermaidState {
    source: String,
    pub canvas: Canvas,
    picture: Option<Result<Picture, String>>,
    /// What was in sight last, as sharp as the screen can show it.
    pub sharp: Option<Shot>,
    drawing: Task<()>,
    /// The next `sharp` one, on its way.
    sharpening: Option<Task<()>>,
    /// The theme it is drawn for, or is being drawn.
    dark: Option<bool>,
    _follow: [Subscription; 2],
}

impl MermaidState {
    /// What an export starts from.
    pub fn spec(&self) -> serde_json::Value {
        let svg = self.picture.as_ref().and_then(|p| p.as_ref().ok());
        serde_json::json!({"source": self.source, "svg": svg.map(|p| &p.svg)})
    }

    /// Take the pictures out, to free what the graphics card keeps of them.
    fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let whole = self.picture.take().and_then(Result::ok);
        let shots = whole.map(|p| p.whole).into_iter().chain(self.sharp.take());
        shots.map(|shot| shot.image).collect()
    }
}

impl PanelView {
    /// The diagram of `source`, as the surface `id`.
    pub fn mermaid(id: String, source: &str, cx: &mut Context<Self>) -> Self {
        let snapshot = Snapshot {
            id,
            version: 0,
            kind: "mermaid".into(),
            title: mermaid_title(source, cx),
            spec: serde_json::Value::Null,
            closed: false,
        };
        let state = MermaidState {
            source: source.to_string(),
            canvas: Canvas::picture(),
            picture: None,
            sharp: None,
            drawing: Task::ready(()),
            sharpening: None,
            dark: None,
            // A renderer just installed draws it; another theme, again.
            _follow: [
                cx.observe_global::<files::DiagramRendererState>(Self::draw_mermaid),
                cx.observe_global::<themes::Themes>(Self::draw_mermaid),
            ],
        };
        cx.on_release(|view, cx| {
            let state = view.mermaid_state();
            for image in state.map(MermaidState::take_images).unwrap_or_default() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let mut view = Self {
            body: Some(Body::Mermaid(state)),
            error: None,
            read_only: true,
            ..Self::new(&snapshot, cx)
        };
        view.draw_mermaid(cx);
        view
    }

    #[cfg(test)]
    pub fn mermaid_source(&self) -> String {
        match &self.body {
            Some(Body::Mermaid(s)) => s.source.clone(),
            _ => String::new(),
        }
    }

    fn mermaid_state(&mut self) -> Option<&mut MermaidState> {
        match &mut self.body {
            Some(Body::Mermaid(s)) => Some(s),
            _ => None,
        }
    }

    /// Draw it for the theme of now, with the last picture in its place until
    /// the new one is there.
    fn draw_mermaid(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let (dark, cli) = (files::mermaid_dark(cx), files::diagram_renderer_cli(cx));
        let Some((s, cli)) = self.mermaid_state().zip(cli) else {
            return;
        };
        if s.dark.replace(dark) == Some(dark) {
            return;
        }
        let job = files::MermaidJob::new(&s.source, dark, cli);
        s.drawing = cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move { Picture::draw(&job) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = this.mermaid_state() {
                    let old = s.take_images();
                    s.picture = Some(drawn);
                    s.sharpening = None;
                    for image in old {
                        cx.drop_image(image, None);
                    }
                    cx.notify();
                }
            });
        });
    }

    /// Take what is in sight at the screen's own pixels, off the UI thread,
    /// with some of what is around it so that it can be moved.
    fn sharpen(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (rem, screen) = (window.rem_size(), window.scale_factor());
        let Some(s) = self.mermaid_state() else {
            return;
        };
        let (Some(Ok(picture)), None) = (&s.picture, &s.sharpening) else {
            return;
        };
        let scale = s.canvas.scale(rem) * screen;
        let visible = s.canvas.visible(rem);
        let Some(seen) = meet(&visible, &picture.all) else {
            return;
        };
        let ready = |shot: &Shot| shot.scale == scale && covers(&shot.at, &seen);
        if s.sharp.as_ref().is_some_and(ready) {
            return;
        }
        let longest = visible.w.max(visible.h);
        let around = (LONGEST / scale - longest).clamp(0., longest / 2.) / 2.;
        let at = meet(&visible.inflate(around), &picture.all).unwrap_or(seen);
        let tree = picture.tree.clone();
        s.sharpening = Some(cx.spawn(async move |this, cx| {
            let shot = cx.background_spawn(async move { Shot::take(&tree, at, scale) });
            let shot = shot.await;
            let _ = this.update(cx, |this, cx| {
                let Some(s) = this.mermaid_state() else {
                    return;
                };
                s.sharpening = None;
                if let Some(shot) = shot {
                    if let Some(old) = s.sharp.replace(shot) {
                        cx.drop_image(old.image, None);
                    }
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn mermaid_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.canvas_key(keystroke, window, cx) {
            return true;
        }
        let held = &keystroke.modifiers;
        if held.control || held.alt || held.platform {
            return false;
        }
        let Some(c) = self.canvas_mut() else {
            return false;
        };
        match keystroke.key.as_str() {
            "+" | "=" => c.zoom_center(ZOOM_STEP, window.rem_size(), cx),
            "-" => c.zoom_center(1. / ZOOM_STEP, window.rem_size(), cx),
            "0" => c.fit_animated(window.rem_size(), cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// What the answer shows while it isn't drawn: its source, and why.
    fn mermaid_undrawn(&self, cx: &App) -> AnyElement {
        let Some(Body::Mermaid(s)) = &self.body else {
            return div().into_any_element();
        };
        let refused = s.picture.as_ref().and_then(|p| p.as_ref().err());
        let banner = files::mermaid_banner(1, "mermaid-install", cx);
        if refused.is_none() && banner.is_none() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(ui::spinner(Size::Small, ui::info()))
                .into_any_element();
        }
        let source = div()
            .id("mermaid-source")
            .debug_selector(|| "mermaid-source".into())
            .font_family(ui::mono())
            .text_size(ui::code_rems(12.))
            .text_color(ui::muted())
            .whitespace_normal()
            .child(s.source.clone());
        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(super::apart::scrolled(source, &self.scroll)),
            )
            .children(refused.map(|error| {
                div()
                    .debug_selector(|| "mermaid-refused".into())
                    .flex_none()
                    .text_size(rems(12. / 16.))
                    .text_color(ui::danger())
                    .child(files::DiagramRendererState::refusal(error))
            }))
            .children(banner.map(|banner| {
                banner
                    .debug_selector(|| "mermaid-install".into())
                    .flex_none()
            }))
            .into_any_element()
    }

    pub(super) fn render_mermaid(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (rem, title) = (window.rem_size(), self.title.clone());
        let Some(s) = self.mermaid_state() else {
            return div().into_any_element();
        };
        let Some(Ok(picture)) = &s.picture else {
            return self.mermaid_undrawn(cx);
        };
        let all = picture.all;
        let tweening = s.canvas.prepare(all, rem);
        let scale = s.canvas.scale(rem);
        let place = |at: &Rect| {
            let origin = s.canvas.at(at.x, at.y, rem);
            div()
                .absolute()
                .left(origin.0)
                .top(origin.1)
                .w(px(at.w * scale))
                .h(px(at.h * scale))
        };
        // Where the sharp one falls short, all of it until the next is there.
        let seen = meet(&s.canvas.visible(rem), &all);
        let sharp = s.sharp.as_ref().zip(seen);
        let shot = sharp
            .filter(|(shot, seen)| covers(&shot.at, seen))
            .map_or(&picture.whole, |(shot, _)| shot);
        let children = vec![
            place(&shot.at)
                .child(img(shot.image.clone()).size_full())
                .into_any_element(),
            // All of it, for screen readers.
            place(&all)
                .id("mermaid-picture")
                .debug_selector(|| "mermaid-picture".into())
                .role(Role::Image)
                .aria_label(title)
                .into_any_element(),
        ];
        self.canvas_frames(tweening, window, cx);
        if !tweening {
            self.sharpen(window, cx);
        }
        let drawn = Drawn {
            shapes: Vec::new(),
            children,
            minimap: Vec::new(),
            details: None,
            cursor: None,
            empty: None,
        };
        self.render_canvas(drawn, rem, cx)
    }
}
