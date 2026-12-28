//! The canvas the diagram-like panel kinds share (sequence, erd, state,
//! timeline), in the diagram card's React Flow look: the dotted grid,
//! pan (drag the background, scroll when expanded), zoom (⌘/Ctrl-scroll,
//! pinch, the controls), fit, the minimap, the details island, and a
//! floating text field for renames. Each kind paints its lines as
//! [`Shape`]s and puts its cards on top as elements. The canvas itself is
//! `shared/canvas.rs`; here is what a panel does on it.

use crate::shared::button::ActionButton;

use gentle_core::genui::layout::Rect;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _, v_flex};
use gpui_kit::*;

use super::look;
use super::motion;
use super::panel::{Body, PanelView};
use crate::shared::canvas::{self, Scene};
pub(super) use crate::shared::canvas::{
    Canvas, CanvasEdit, Head, OnCanvas, Shape, moved, straight,
};
use crate::shared::{backdrop, language, ui};

/// The canvas' height in the conversation card (px at 100 %): with the
/// header and footer, the diagram card's 460.
pub(super) const CANVAS_HEIGHT: f32 = 384.;

/// What a kind hands the canvas each frame.
pub(super) struct Drawn {
    pub shapes: Vec<Shape>,
    /// Cards, labels and handles, placed with [`Canvas::at`].
    pub children: Vec<AnyElement>,
    /// The minimap's boxes.
    pub minimap: Vec<(Rect, Hsla)>,
    /// The selection's details, top-right.
    pub details: Option<AnyElement>,
    pub cursor: Option<CursorStyle>,
    /// The key of the text shown when there's nothing to draw.
    pub empty: Option<&'static str>,
}

impl OnCanvas for PanelView {
    fn the_canvas(&mut self) -> Option<&mut Canvas> {
        self.canvas_mut()
    }
}

impl PanelView {
    pub(super) fn canvas(&self) -> Option<&Canvas> {
        match &self.body {
            Some(Body::Sequence(s)) => Some(&s.canvas),
            Some(Body::Erd(s)) => Some(&s.canvas),
            Some(Body::State(s)) => Some(&s.canvas),
            Some(Body::Timeline(s)) => Some(&s.canvas),
            Some(Body::Mermaid(s)) => Some(&s.canvas),
            _ => None,
        }
    }

    pub(super) fn canvas_mut(&mut self) -> Option<&mut Canvas> {
        match &mut self.body {
            Some(Body::Sequence(s)) => Some(&mut s.canvas),
            Some(Body::Erd(s)) => Some(&mut s.canvas),
            Some(Body::State(s)) => Some(&mut s.canvas),
            Some(Body::Timeline(s)) => Some(&mut s.canvas),
            Some(Body::Mermaid(s)) => Some(&mut s.canvas),
            _ => None,
        }
    }

    /// Ask for the next frame while the view eases.
    pub(super) fn canvas_frames(&self, tweening: bool, window: &mut Window, cx: &mut App) {
        if let Some(delay) = motion::frame_delay(
            tweening,
            false,
            backdrop::window_lets_move(window, cx),
            cx.reduce_motion(),
            backdrop::motion_now(cx),
        ) {
            ui::request_frame_in(delay, window, cx);
        }
    }

    /// The canvas element: grid and shapes painted, the kind's elements on
    /// top, the rename field, controls, minimap and details.
    pub(super) fn render_canvas(
        &self,
        drawn: Drawn,
        rem: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(c) = self.canvas() else {
            return div().into_any_element();
        };
        let scene = Scene {
            shapes: drawn.shapes,
            scale: c.scale(rem),
            pan: c.pan,
        };
        let painter = canvas::painter(c.bounds.clone(), scene);
        let panning = c.is_panning();
        let mut body = div()
            .id("genui-canvas")
            .debug_selector(|| "genui-canvas".into())
            .relative()
            .flex_1()
            .min_h_0()
            .h(rems(CANVAS_HEIGHT / 16.))
            .overflow_hidden()
            .bg(ui::well())
            .cursor(if panning {
                CursorStyle::ClosedHand
            } else {
                drawn.cursor.unwrap_or(CursorStyle::OpenHand)
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::canvas_down))
            .on_mouse_move(cx.listener(Self::canvas_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.canvas_up(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.canvas_up(window, cx)),
            )
            .on_scroll(cx.listener(Self::canvas_scroll))
            .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| {
                let rem = window.rem_size();
                if let Some(c) = this.canvas_mut() {
                    c.zoom_at(1. + event.delta, event.position, rem);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(painter)
            .children(drawn.children);
        if let Some(edit) = &c.edit {
            let (x, y) = c.at(edit.at.x, edit.at.y + edit.at.h / 2., rem);
            body = body.child(
                div()
                    .absolute()
                    .left(x)
                    .top(y - rems(15. / 16.).to_pixels(rem))
                    .w(px(edit.at.w * c.scale(rem)).max(rems(160. / 16.).to_pixels(rem)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        ui::field()
                            .h(rems(30. / 16.))
                            .bg(ui::popover_bg())
                            .border_color(ui::accent().opacity(0.6))
                            .child(Input::new(&edit.input).appearance(false).small()),
                    ),
            );
        }
        if let Some(empty) = drawn.empty {
            body = body.child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(Icon::new(IconName::Workflow).text_color(ui::faint()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(ui::muted())
                            .child(language::text(cx, empty)),
                    ),
            );
        }
        let minimap =
            (!drawn.minimap.is_empty()).then(|| canvas::minimap(c, drawn.minimap, rem, cx));
        body.child(canvas::controls(cx))
            .children(minimap)
            .children(drawn.details.map(|details| {
                div()
                    .absolute()
                    .top_2()
                    .right_2()
                    .w(rems(232. / 16.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(details)
            }))
            .into_any_element()
    }

    /// A press on the background: the kind's (a lifeline, a link) or a pan.
    fn canvas_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.finish_canvas_edit(true, cx);
        let handled = match &self.body {
            Some(Body::Sequence(_)) => self.sequence_down(event, window, cx),
            Some(Body::Erd(_)) => self.erd_down(event, window, cx),
            Some(Body::State(_)) => self.state_down(event, window, cx),
            Some(Body::Timeline(_)) => self.timeline_down(event, window, cx),
            _ => false,
        };
        if !handled && let Some(c) = self.canvas_mut() {
            c.start_pan(event.position);
        }
        cx.notify();
    }

    fn canvas_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rem = window.rem_size();
        let Some(c) = self.canvas_mut() else { return };
        if c.follow(event.position, rem) {
            cx.notify();
            return;
        }
        let pressed = event.pressed_button == Some(MouseButton::Left);
        match &self.body {
            Some(Body::Sequence(_)) => self.sequence_move(event, pressed, window, cx),
            Some(Body::Erd(_)) => self.erd_move(event, pressed, window, cx),
            Some(Body::State(_)) => self.state_move(event, pressed, window, cx),
            Some(Body::Timeline(_)) => self.timeline_move(event, pressed, window, cx),
            _ => {}
        }
    }

    fn canvas_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.canvas_mut() else { return };
        if let Some(moving) = c.release() {
            // A click on the background clears the selection.
            if !moving {
                self.canvas_select(None, cx);
            }
            cx.notify();
            return;
        }
        match &self.body {
            Some(Body::Sequence(_)) => self.sequence_up(window, cx),
            Some(Body::Erd(_)) => self.erd_up(window, cx),
            Some(Body::State(_)) => self.state_up(window, cx),
            Some(Body::Timeline(_)) => self.timeline_up(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn canvas_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rem = window.rem_size();
        let delta = event.delta.pixel_delta(rem);
        let expanded = self.expanded;
        let zoom = event.modifiers.secondary(cx);
        let Some(c) = self.canvas_mut() else { return };
        if zoom {
            c.zoom_at(canvas::wheel_factor(delta), event.position, rem);
        } else if expanded {
            c.pan_by(delta);
        } else {
            // In the conversation a plain wheel scrolls the conversation.
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The selection, as the kind's key (`None`: nothing).
    pub(super) fn canvas_select(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        match &mut self.body {
            Some(Body::Sequence(s)) => s.selected = key,
            Some(Body::Erd(s)) => s.selected = key,
            Some(Body::State(s)) => s.selected = key,
            Some(Body::Timeline(s)) => s.selected = key,
            _ => return,
        }
        cx.notify();
    }

    /// Open the rename field for `target` (the kind's key) over `at`.
    pub(super) fn start_canvas_edit(
        &mut self,
        target: String,
        text: String,
        at: Rect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() {
            return cx.notify();
        }
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.finish_canvas_edit(true, cx);
                    window.focus(&this.focus, cx);
                }
                InputEvent::Blur => this.finish_canvas_edit(true, cx),
                _ => {}
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        if let Some(c) = self.canvas_mut() {
            c.edit = Some(CanvasEdit {
                target,
                at,
                input,
                _subscription: subscription,
            });
        }
        cx.notify();
    }

    /// Close the rename field, applying it when `keep`.
    pub(super) fn finish_canvas_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.canvas_mut().and_then(|c| c.edit.take()) else {
            return;
        };
        cx.notify();
        if !keep {
            return;
        }
        let text = edit.input.read(cx).value().trim().to_string();
        match &self.body {
            Some(Body::Sequence(_)) => self.sequence_text(&edit.target, text, cx),
            Some(Body::Erd(_)) => self.erd_text(&edit.target, text, cx),
            Some(Body::State(_)) => self.state_text(&edit.target, text, cx),
            Some(Body::Timeline(_)) => self.timeline_text(&edit.target, text, cx),
            _ => {}
        }
    }

    /// The pointer over what is dragged, unless it can only be looked at.
    pub(super) fn grab_cursor(&self) -> CursorStyle {
        match self.locked() {
            true => CursorStyle::PointingHand,
            false => CursorStyle::OpenHand,
        }
    }

    /// The choices of a detail, or only the one it has when it can't be
    /// changed. See [`pills`].
    pub(super) fn pills(
        &self,
        id: &'static str,
        choices: &[&'static str],
        current: &str,
        on_pick: impl Fn(&mut PanelView, &'static str, &mut Context<PanelView>) + Clone + 'static,
        cx: &mut Context<PanelView>,
    ) -> AnyElement {
        if !self.locked() {
            return pills(id, choices, current, on_pick, cx);
        }
        let own = choices.iter().find(|choice| **choice == current);
        let chip = own.map(|own| ui::chip(*own, ui::muted()));
        gpui_kit::component::h_flex()
            .children(chip)
            .into_any_element()
    }

    /// The island's actions: secondary buttons in a row; none in one that is
    /// only looked at.
    pub(super) fn actions(&self, buttons: Vec<ActionButton>) -> Option<AnyElement> {
        (!self.locked()).then(|| {
            gpui_kit::component::h_flex()
                .flex_wrap()
                .gap_1()
                .children(buttons)
                .into_any_element()
        })
    }

    /// Keys the canvas kinds share: Escape closes a rename or clears the
    /// selection; ⌘/Ctrl-0 fits. Whether it was handled.
    pub(super) fn canvas_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let editing = self.canvas().is_some_and(|c| c.edit.is_some());
        match keystroke.key.as_str() {
            "escape" if editing => {
                self.finish_canvas_edit(false, cx);
                window.focus(&self.focus, cx);
                true
            }
            "0" if keystroke.modifiers.secondary(cx) && !self.typing(window, cx) => {
                let rem = window.rem_size();
                if let Some(c) = self.canvas_mut() {
                    c.fit_animated(rem, cx);
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }
}

/// The details island's frame: a title row (an icon badge in `tone`, as on
/// the element's card), then `rows`.
pub(super) fn details(
    icon: IconName,
    tone: Hsla,
    title: String,
    rows: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    ui::island(cx)
        .flex()
        .flex_col()
        .p_2()
        .gap_1p5()
        .text_size(rems(12. / 16.))
        .child(
            gpui_kit::component::h_flex()
                .gap_1p5()
                .min_w_0()
                .child(look::badge(tone, icon, 20., 1.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::fg())
                        .child(title),
                ),
        )
        .children(rows)
        .into_any_element()
}

/// A row of choice pills (the current one in `accent`), each with its
/// `debug_selector` `"{id}-{value}"`.
fn pills(
    id: &'static str,
    choices: &[&'static str],
    current: &str,
    on_pick: impl Fn(&mut PanelView, &'static str, &mut Context<PanelView>) + Clone + 'static,
    cx: &mut Context<PanelView>,
) -> AnyElement {
    gpui_kit::component::h_flex()
        .flex_wrap()
        .gap_1()
        .children(choices.iter().map(|&choice| {
            let on = choice == current;
            let pick = on_pick.clone();
            div()
                .id((id, choice.as_ptr() as usize))
                .debug_selector(move || format!("{id}-{choice}"))
                .px_1p5()
                .rounded_full()
                .cursor_pointer()
                .border_1()
                .border_color(if on {
                    ui::accent().opacity(0.6)
                } else {
                    ui::border()
                })
                .bg(if on {
                    ui::accent().opacity(0.14)
                } else {
                    ui::surface()
                })
                .text_size(rems(11. / 16.))
                .text_color(if on { ui::accent() } else { ui::muted() })
                .hover(|d| d.text_color(ui::fg()))
                .child(choice)
                .on_click(cx.listener(move |this, _, _, cx| pick(this, choice, cx)))
                .role(Role::ListBoxOption)
                .aria_label(choice)
                .aria_selected(on)
                .test_support()
        }))
        .into_any_element()
}

/// A secondary button for [`PanelView::actions`].
pub(super) fn action(
    id: &'static str,
    icon: IconName,
    label: impl Into<SharedString>,
) -> ActionButton {
    ActionButton::new(id)
        .debug_selector(|| id.into())
        .secondary()
        .xsmall()
        .icon(Icon::new(icon))
        .label(label)
}
