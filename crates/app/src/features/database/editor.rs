//! The kit's code editor with what a query needs: its colors, what may come
//! next as it is written, and the place of an error. What is offered is
//! `gentle_core::db::complete`'s; the kit's own menu shows it, with its keys.

use std::ops::Range;

use gentle_core::db::complete::{self, What};
use gentle_core::db::model::{Catalog, Engine};
use gpui_kit::base::input::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::{EditorState, Enter, RopeExt as _};
use gpui_kit::*;
use serde_json::json;

pub fn new(
    text: String,
    engine: Engine,
    hint: String,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> EditorState {
    let language = match engine {
        Engine::Mongo => "json",
        _ => "sql",
    };
    EditorState::new(window, cx)
        .language(language)
        .line_number(true)
        .folding(false)
        .soft_wrap(true)
        .placeholder(hint)
        .default_value(text)
}

/// How the kit's menu names each kind, in the numbers of its protocol.
fn kind(what: What) -> u8 {
    match what {
        What::Schema => 9,
        What::Table => 7,
        What::Column => 5,
        What::Word => 14,
    }
}

/// Offer what may come next where the cursor is: as one writes only when
/// there is something to say, and always when it is `asked` for.
pub fn offer(state: &Entity<EditorState>, catalog: &Catalog, asked: bool, cx: &mut App) {
    state.update(cx, |state, cx| {
        let selected = state.selected_range();
        let text = state.value();
        let cursor = state.cursor();
        let found = complete::complete(catalog, &text, cursor);
        let shown = asked || found.by_itself;
        if !shown || found.items.is_empty() || !selected.is_empty() {
            return state.dismiss_completion_overlay(cx);
        }
        let from = state.text().offset_to_position(found.range.start);
        let to = state.text().offset_to_position(found.range.end);
        let items = found.items.iter().map(|item| {
            json!({
                "label": item.label,
                "detail": item.detail,
                "kind": kind(item.what),
                // The kit marks as many letters of the label as this has.
                "filterText": "",
                "textEdit": {
                    "range": { "start": from, "end": to },
                    "newText": item.insert,
                },
            })
        });
        let items = serde_json::Value::from_iter(items);
        let typed = text[found.range.start..cursor].to_string();
        // Its type is of a crate that the kit doesn't give.
        if let Ok(items) = serde_json::from_value(items) {
            state.present_completion_items(found.range.start, typed, items, cx);
        }
    });
}

/// Take what is chosen in the menu, as Enter does: whether there was one.
pub fn accept(state: &Entity<EditorState>, window: &mut Window, cx: &mut App) -> bool {
    state.update(cx, |state, cx| {
        let enter = Enter {
            secondary: false,
            shift: false,
        };
        state.completion_menu_state().open
            && state.route_overlay_action(Box::new(enter), window, cx)
    })
}

/// Underline `range`, saying `why` over it.
pub fn mark(state: &Entity<EditorState>, range: Range<usize>, why: &str, cx: &mut App) {
    state.update(cx, |state, cx| {
        let text = state.text().clone();
        let place = text.offset_to_position(range.start)..text.offset_to_position(range.end);
        if let Some(marks) = state.diagnostics_mut() {
            marks.reset(&text);
            let error = Diagnostic::new(place, why.to_string());
            marks.push(error.with_severity(DiagnosticSeverity::Error));
        }
        cx.notify();
    });
}

pub fn unmark(state: &Entity<EditorState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        let Some(marks) = state.diagnostics_mut().filter(|marks| !marks.is_empty()) else {
            return;
        };
        marks.clear();
        cx.notify();
    });
}
