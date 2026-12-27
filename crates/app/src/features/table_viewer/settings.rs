//! Whether a viewer opens with its summary: as the last one was left, saved
//! in the app's `settings.json` (`tableSummary`). Closed until it is opened.

use gpui_kit::{App, Global};

use super::snapshots;
use crate::shared::themes;

const FILE: &str = "settings.json";
const KEY: &str = "tableSummary";

struct Shown(bool);

impl Global for Shown {}

/// Read the saved choice.
pub fn init(cx: &mut App) {
    let saved = snapshots::data(cx).and_then(|data| themes::read_key(&data.join(FILE), KEY));
    let open = saved.and_then(|value| value.as_bool()).unwrap_or(false);
    cx.set_global(Shown(open));
}

/// Whether the next viewer opens with it.
pub fn summary(cx: &App) -> bool {
    cx.try_global::<Shown>().is_some_and(|shown| shown.0)
}

/// The user opened or closed it. Written at once (a click, a small file), so
/// writes can't land out of order.
pub fn keep_summary(open: bool, cx: &mut App) {
    if summary(cx) == open {
        return;
    }
    cx.set_global(Shown(open));
    let Some(data) = snapshots::data(cx) else {
        return;
    };
    if let Err(err) = themes::write_key(&data.join(FILE), KEY, open.into()) {
        eprintln!("gentle-shell-gpui: could not save how a table's summary opens: {err}");
    }
}
