//! The Markdown tables of the answers: under each one a quiet button that
//! opens it in the viewer of tables, whose window gets its text as it is
//! then, and one that keeps it in the project's library. The table stays in
//! the answer.

use std::sync::PoisonError;

use gentle_core::artifacts::table_id;
use gentle_core::tabular::Plain;
use gentle_core::transcript::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::*;

use crate::features::genui;
use crate::features::session::agents::THREAD_BLOCK;
use crate::features::session::{SessionEvent, SessionView};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

/// What was pressed under a table.
#[derive(Clone, Copy)]
enum Press {
    Open,
    Keep,
}

impl SessionView {
    /// Whether the tables of the block `at` of the item `ix` have the button:
    /// an answer's do. A helper's thread and the cards don't.
    pub(super) fn has_table_buttons(&self, (ix, at): (usize, usize)) -> bool {
        let answer = matches!(self.transcript.items.get(ix), Some(Item::Assistant { .. }));
        answer && at != THREAD_BLOCK
    }

    /// `text` with the buttons under each of its tables. It is the part that
    /// starts at `start` of the block `key`.
    pub(super) fn table_buttons(
        &self,
        text: TextView,
        key: (usize, usize),
        start: usize,
        cx: &Context<Self>,
    ) -> TextView {
        let (view, shelf) = (cx.weak_entity(), self.genui.kept.shelf());
        text.table_actions(move |table, window, cx| {
            // This runs as each frame is drawn, and the rows are only at hand
            // here: a press asks for them, and the next frame copies them.
            let span = table.span.as_ref();
            let at = start + span.map_or(0, |span| span.start);
            let name = SharedString::from(format!("answer-table-{}-{}-{at}", key.0, key.1));
            let rows = || Plain::new(table.headers.clone(), table.rows.clone());
            let pressed = window.use_keyed_state(name.clone(), cx, |_, _| None::<Press>);
            if let Some(press) = pressed.update(cx, |pressed, _| pressed.take()) {
                let (table, view) = (rows(), view.clone());
                cx.defer(move |cx| {
                    let _ = view.update(cx, |this, cx| match press {
                        Press::Open => cx.emit(SessionEvent::OpenTable(table)),
                        Press::Keep => this.keep_table(&table, cx),
                    });
                });
            }
            // Its id is made of all of it: once, and again while it grows.
            let size = (span.map_or(0, |span| span.len()), table.rows.len());
            let known = SharedString::from(format!("{name}-id"));
            let known = window.use_keyed_state(known, cx, |_, _| (size, String::new()));
            let id = known.update(cx, |known, _| {
                if known.0 != size || known.1.is_empty() {
                    *known = (size, table_id(&rows().to_csv()));
                }
                known.1.clone()
            });
            let shelf = shelf.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = shelf.has(&id);
            drop(shelf);
            let press = |press: Press| {
                let pressed = pressed.clone();
                move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                    // Each press makes a copy: a double one, no two.
                    if event.click_count() < 2 {
                        pressed.update(cx, |pressed, cx| {
                            *pressed = Some(press);
                            cx.notify();
                        });
                    }
                }
            };
            let selector = name.clone();
            let open = ActionButton::new("open-table")
                .ghost()
                .xsmall()
                .text_color(ui::muted())
                .icon(Icon::new(IconName::Table))
                .label(language::text(cx, "session.view.open_table"))
                .debug_selector(move || selector.to_string())
                .on_click(press(Press::Open));
            let keep = genui::library_tool(kept, cx).on_click(press(Press::Keep));
            let keep = div()
                .debug_selector(move || format!("{name}-library"))
                .child(ui::tab_stop(keep));
            h_flex().gap_0p5().child(ui::tab_stop(open)).child(keep)
        })
    }
}
