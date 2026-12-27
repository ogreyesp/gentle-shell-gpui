//! The Markdown tables of the answers, opened in the viewer of tables: a
//! quiet button under each one, which gives the window its text as it is
//! then. The table stays in the answer.

use gentle_core::tabular::Plain;
use gentle_core::transcript::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::*;

use crate::features::session::agents::THREAD_BLOCK;
use crate::features::session::{SessionEvent, SessionView};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

impl SessionView {
    /// Whether the tables of the block `at` of the item `ix` have the button:
    /// an answer's do. A helper's thread and the cards don't.
    pub(super) fn has_table_buttons(&self, (ix, at): (usize, usize)) -> bool {
        let answer = matches!(self.transcript.items.get(ix), Some(Item::Assistant { .. }));
        answer && at != THREAD_BLOCK
    }
}

/// `text` with the button under each of its tables. It is the part that
/// starts at `start` of the block `key`.
pub(super) fn table_buttons(
    text: TextView,
    view: WeakEntity<SessionView>,
    key: (usize, usize),
    start: usize,
) -> TextView {
    text.table_actions(move |table, window, cx| {
        // This runs as each frame is drawn, and the rows are only at hand
        // here: a press asks for them, and the next frame copies them.
        let at = start + table.span.as_ref().map_or(0, |span| span.start);
        let name = SharedString::from(format!("answer-table-{}-{}-{at}", key.0, key.1));
        let pressed = window.use_keyed_state(name.clone(), cx, |_, _| false);
        if pressed.update(cx, |pressed, _| std::mem::take(pressed)) {
            let table = Plain::new(table.headers.clone(), table.rows.clone());
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |_, cx| cx.emit(SessionEvent::OpenTable(table)));
            });
        }
        let button = ActionButton::new("open-table")
            .ghost()
            .xsmall()
            .text_color(ui::muted())
            .icon(Icon::new(IconName::Table))
            .label(language::text(cx, "session.view.open_table"))
            .debug_selector(move || name.to_string())
            .on_click(move |event, _, cx| {
                // Each press makes a copy: a double one, no two.
                if event.click_count() < 2 {
                    pressed.update(cx, |pressed, cx| {
                        *pressed = true;
                        cx.notify();
                    });
                }
            });
        h_flex().child(ui::tab_stop(button))
    })
}
