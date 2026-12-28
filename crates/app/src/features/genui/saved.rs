//! A surface drawn from the project's library (`features/artifacts`), without
//! its conversation: its pane in a state of its own. It is a view built from
//! what the library keeps of it, never joined to anything live: no jobs,
//! files or commands are read, and nothing it is asked to send leaves it. It
//! says from when it is and offers the conversation.
//!
//! Once a tab has the conversation, its live view takes this one's place
//! ([`SurfacePane::hand_over`]). What the user changes here is left for the
//! library's record, always (`artifacts/store/desk.rs`), and the live one
//! takes it from there (`lent.rs`). The conversation's own edits are read to
//! start from them, and never written: only looking at one changes nothing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gentle_core::artifacts::{self as records, Artifact, Key};
use gentle_core::genui::changes;
use gentle_core::genui::diagram::Diagram;
use gentle_core::genui::form::Field;
use gentle_core::genui::{EVENT_MESSAGE, Snapshot};
use gentle_core::transcript::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::form::TextField;
use super::pane::Shown;
use super::panel::{Body, PanelView};
use super::{DiagramEvent, Surface, SurfacePane, SurfacePaneEvent, store};
use crate::features::artifacts::store::desk::{self, Mark};
use crate::features::artifacts::{self, Conversation, store as library};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

/// How long after an edit it is written, once for a burst of them.
const DELAY: Duration = Duration::from_millis(400);

/// Under this width (px at 100 %) the button is its icon.
const NARROW: f32 = 420.;

pub(super) struct Saved {
    artifact: Artifact,
    pub surface: Surface,
    conversation: Conversation,
    /// What there was before the user changed it here: the conversation's own
    /// edits are in it. `None` for one whose edits are never written.
    from: Option<Value>,
    /// What it had when it was last left for the record.
    kept: Option<Value>,
    mark: Mark,
    /// A look at whether it has to be left is on its way.
    scheduled: bool,
    _heard: [Subscription; 2],
}

fn typed_text(field: &TextField, cx: &App) -> String {
    match field {
        TextField::Line(input) => input.read(cx).value().to_string(),
        TextField::Area(input) => input.read(cx).value().to_string(),
    }
}

/// The fields of a form with an answer nobody was sent.
fn answers(surface: &Surface, cx: &App) -> Vec<Field> {
    let Surface::Panel(view) = surface else {
        return Vec::new();
    };
    let Some(Body::Form(state)) = &view.read(cx).body else {
        return Vec::new();
    };
    let form = state.edits.working();
    let text = |value: &Value| match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let answered = |field: &&Field| {
        let id = &field.id;
        let given = form.value(id);
        let (chosen, own) = field.split_custom(&given);
        let typed = state.texts.get(id);
        let slid = state.sliders.get(id);
        typed.is_some_and(|typed| typed_text(typed, cx) != text(&given))
            || slid.is_some_and(|slid| {
                let now = slid.read(cx).value().start();
                given.as_f64().is_some_and(|given| given as f32 != now)
            })
            || (state.choices.get(id)).is_some_and(|choice| *choice != chosen)
            || (state.customs.get(id)).is_some_and(|input| *input.read(cx).value() != own)
    };
    form.fields.iter().filter(answered).cloned().collect()
}

/// Take the answers typed in the form `from` to `to`, field by field: how
/// many have no place there any more, or another answer.
fn move_answers(from: &Surface, to: &Surface, cx: &mut App) -> usize {
    let ours = answers(from, cx);
    if ours.is_empty() {
        return 0;
    }
    let theirs = answers(to, cx);
    if theirs.is_empty() && move_body(from, to, cx) {
        return 0;
    }
    let (Surface::Panel(from), Surface::Panel(to)) = (from, to) else {
        return ours.len();
    };
    let Some(Body::Form(mut old)) = from.update(cx, |view, _| view.body.take()) else {
        return ours.len();
    };
    to.update(cx, |view, cx| {
        let Some(Body::Form(new)) = &mut view.body else {
            return ours.len();
        };
        let form = new.edits.working();
        let fits = |field: &&Field| {
            let now = form.field(&field.id);
            !form.submitted
                && now.is_some_and(|now| now.kind == field.kind && now.custom == field.custom)
                && theirs.iter().all(|other| other.id != field.id)
        };
        let moved: Vec<&String> = ours.iter().filter(fits).map(|field| &field.id).collect();
        for id in &moved {
            let id = id.as_str();
            new.texts.extend(old.texts.remove_entry(id));
            new.customs.extend(old.customs.remove_entry(id));
            new.choices.extend(old.choices.remove_entry(id));
            if let Some((id, slider)) = old.sliders.remove_entry(id) {
                cx.observe(&slider, |_, _, cx| cx.notify()).detach();
                new.sliders.insert(id, slider);
            }
        }
        // Its fields are made again where it is drawn next, with their text.
        view.moved = true;
        cx.notify();
        ours.len() - moved.len()
    })
}

/// The note being written to the agent in the panel `from` goes to `to`,
/// unless it has one.
fn move_note(from: &Surface, to: &Surface, cx: &mut App) {
    if let (Surface::Panel(from), Surface::Panel(to)) = (from, to) {
        let note = from.update(cx, |view, _| view.note.take());
        to.update(cx, |view, cx| {
            view.note = view.note.take().or(note);
            view.moved = true;
            cx.notify();
        });
    }
}

/// Draw `entry`, kept as `unsent.rs` or the record keeps it, in `surface`.
fn put(surface: &Surface, entry: &Value, cx: &mut App) {
    match surface {
        Surface::Panel(view) => view.update(cx, |view, cx| {
            // What the agent did since, for what it took already.
            let base = view.body.as_ref().map(Body::base_value);
            let now = Item::Custom {
                kind: EVENT_MESSAGE.into(),
                text: String::new(),
                details: json!({"id": view.id, "version": view.version, "spec": base}),
            };
            view.restore(entry, &[now], false, cx);
        }),
        Surface::Diagram(view) => view.update(cx, |view, cx| {
            let [base, working] = ["base", "working"].map(|part| Diagram::parse(&entry[part]));
            let (Ok(base), Ok(working)) = (base, working) else {
                return;
            };
            let mut next = view.base.clone();
            for change in &changes::diff(&base, &working) {
                // One this version makes impossible is dropped.
                let _ = changes::apply(&mut next, change);
            }
            view.put(next, cx);
        }),
        Surface::Html(_) => {}
    }
}

/// Take all that was being done in the panel `from` to `to`, when both show
/// the same version: its edits with their undo, a form's answers, what was
/// being typed.
fn move_body(from: &Surface, to: &Surface, cx: &mut App) -> bool {
    let (Surface::Panel(from), Surface::Panel(to)) = (from, to) else {
        return false;
    };
    let shows = |view: &PanelView| {
        let body = view.body.as_ref();
        let body = body.filter(|body| !matches!(body, Body::Chart(_) | Body::Mermaid(_)))?;
        Some((view.kind.clone(), view.version, body.base_value()))
    };
    let shown = shows(from.read(cx));
    if shown.is_none() || shown != shows(to.read(cx)) {
        return false;
    }
    let (body, note) = from.update(cx, |view, _| (view.body.take(), view.note.take()));
    to.update(cx, |view, cx| {
        view.body = body;
        view.note = view.note.take().or(note);
        // Its fields are made again where it is drawn next, but for these.
        if let Some(Body::Form(form)) = &view.body {
            for slider in form.sliders.values().cloned().collect::<Vec<_>>() {
                cx.observe(&slider, |_, _, cx| cx.notify()).detach();
            }
        }
        cx.notify();
    });
    true
}

impl Surface {
    /// The view of what the library keeps in `artifact`.
    fn of(artifact: &Artifact, cx: &mut App) -> Self {
        if artifact.kind == records::MERMAID {
            let spec = &artifact.spec;
            let source = spec.as_str().or(spec["source"].as_str());
            let (id, source) = (artifact.id.clone(), source.unwrap_or_default());
            return Self::Panel(cx.new(|cx| PanelView::mermaid(id, source, cx)));
        }
        let snapshot = Snapshot {
            id: artifact.id.clone(),
            version: artifact.version,
            kind: artifact.kind.clone(),
            title: artifact.title.clone(),
            spec: artifact.spec.clone(),
            closed: false,
        };
        Self::new(&snapshot, cx)
    }

    /// What is being typed in it is applied, as when it changes windows.
    fn settle(&self, cx: &mut App) {
        match self {
            Self::Panel(view) => view.update(cx, |view, cx| view.leave_window(cx)),
            Self::Diagram(view) => view.update(cx, |view, cx| view.leave_window(cx)),
            Self::Html(_) => {}
        }
    }

    /// Whether the user has changes in it that are never written: those of one
    /// with live data, or a note to the agent.
    fn has_unkept(&self, cx: &App) -> bool {
        let written = |note: &Option<Entity<InputState>>| {
            let note = note.as_ref();
            note.is_some_and(|note| !note.read(cx).value().trim().is_empty())
        };
        match self {
            Self::Panel(view) => {
                let view = view.read(cx);
                written(&view.note) || (view.pending() > 0 && self.doing(cx).is_none())
            }
            Self::Diagram(view) => written(&view.read(cx).note),
            Self::Html(_) => false,
        }
    }
}

/// Whether the `/gentle-ui:event` line `command` is only what a page wants
/// the agent to know, which it says by itself.
fn says_by_itself(command: &str) -> bool {
    let json = command.split_once(' ').map_or("", |(_, json)| json);
    let event: Value = serde_json::from_str(json).unwrap_or_default();
    event["changes"][0]["op"] == "context"
}

impl SurfacePane {
    pub(super) fn which(&self) -> Option<Key> {
        let name = self.file.as_deref().and_then(Path::file_name);
        Some(Key {
            folder: self.folder.clone()?,
            file: name.map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            id: self.id.clone(),
        })
    }

    /// Whether what is shown is the library's.
    pub fn is_saved(&self) -> bool {
        matches!(self.shown, Shown::Saved(_))
    }

    /// The name of its record.
    fn record(&self) -> Option<String> {
        let which = self.which()?;
        Some(library::record_name(&which.file, &which.id))
    }

    /// Whether closing it would lose what the user did: a form's answers and
    /// what else is never written, and what couldn't be.
    pub fn unsaved(&self, cx: &App) -> bool {
        let Shown::Saved(saved) = &self.shown else {
            return false;
        };
        !answers(&saved.surface, cx).is_empty()
            || saved.surface.has_unkept(cx)
            || self
                .record()
                .is_some_and(|name| desk::has_failed(&name, cx))
    }

    /// Draw what the library keeps of the surface: whether it has it.
    pub fn show_saved(&mut self, cx: &mut Context<Self>) -> bool {
        self.take_from(None, cx)
    }

    /// The same as `live` goes, with what was being done in it.
    pub(super) fn take_from(&mut self, live: Option<&Surface>, cx: &mut Context<Self>) -> bool {
        let read = |this: &Self, cx: &App| {
            let data = library::data_dir(cx)?;
            library::get(&data, &this.which()?)
        };
        let Some(artifact) = read(self, cx) else {
            return false;
        };
        self.draw(artifact, live, cx);
        true
    }

    fn draw(&mut self, artifact: Artifact, live: Option<&Surface>, cx: &mut Context<Self>) {
        let surface = Surface::of(&artifact, cx);
        let conversation = artifacts::conversation(&artifact);
        self.machine = artifact.machine.as_ref().map(|it| it.key.clone());
        let name = self.record().unwrap_or_default();
        let made = desk::current(&name, artifact.edits.clone(), cx);
        let shown = |cx: &App| surface.doing(cx).map(|doing| doing.working);
        let base = shown(cx);
        let mut from = base.clone();
        let mut mark = Mark::new();
        let own = || {
            let (dir, file) = (store::dir(cx)?, self.file.as_ref()?);
            store::edits(&dir, file).remove(&self.id)
        };
        let last = made.clone().or_else(own);
        if let Some(made) = &made {
            mark = Mark::of(made).unwrap_or(mark);
            if !made["from"].is_null() {
                let mut before = made.clone();
                before["working"] = before["from"].take();
                put(&surface, &before, cx);
                from = shown(cx);
            }
        }
        if let Some(last) = &last {
            put(&surface, last, cx);
        }
        if made.is_none() {
            from = shown(cx);
        }
        let mut kept = shown(cx);
        // What the live one couldn't leave anywhere is the record's now.
        let done = live.and_then(|live| live.doing(cx));
        let done = done.filter(|done| done.base != done.working);
        if let Some(done) = done
            && last.is_none_or(|last| last["working"] != done.working)
        {
            put(&surface, &done.entry(&done.base, &mark), cx);
            (from, kept) = (base, None);
        }
        let mut lost = 0;
        if let Some(live) = live {
            lost = move_answers(live, &surface, cx);
        }
        surface.set_apart(true, !self.in_window, cx);
        surface.set_kept(true, cx);
        let heard = match &surface {
            Surface::Panel(view) => watch(view, cx),
            Surface::Diagram(view) => watch(view, cx),
            Surface::Html(view) => watch(view, cx),
        };
        if self.title.is_empty() {
            self.title = artifacts::title(&artifact, cx);
        }
        let saved = Saved {
            artifact,
            surface,
            conversation,
            from,
            kept,
            mark,
            scheduled: false,
            _heard: heard,
        };
        self.change(Shown::Saved(Box::new(saved)), cx);
        self.say_lost(lost, cx);
        self.keep_soon(cx);
    }

    /// Part of what was being done has no place in the one drawn now.
    fn say_lost(&self, lost: usize, cx: &mut Context<Self>) {
        if lost > 0 {
            let text = language::text(cx, "genui.saved.dropped");
            let text = text.replace("{name}", &self.title(cx));
            cx.emit(SurfacePaneEvent::Say(Err(text)));
        }
    }

    /// `live` is drawn instead from now on. What was changed here is left for
    /// it; what is never written goes to it from here, and so does its undo.
    pub(super) fn hand_over(&mut self, live: &Surface, cx: &mut Context<Self>) {
        let Shown::Saved(saved) = &self.shown else {
            self.title = self.own_title(cx);
            return;
        };
        let (from, before) = (saved.from.clone(), saved.kept.clone());
        saved.surface.clone().settle(cx);
        self.title = self.own_title(cx);
        self.keep(cx);
        let Shown::Saved(saved) = std::mem::replace(&mut self.shown, Shown::Waiting) else {
            return;
        };
        let lost = move_answers(&saved.surface, live, cx);
        let theirs = live.doing(cx).map(|doing| doing.working);
        // As it was here before the last changes, nothing else was done to it.
        let same = theirs.is_some() && (theirs == from || theirs == before);
        if same && saved.kept != from && move_body(&saved.surface, live, cx) {
            live.emit(DiagramEvent::Edited, cx);
        } else {
            move_note(&saved.surface, live, cx);
        }
        self.say_lost(lost, cx);
    }

    /// The agent closed the surface, and the library keeps it: what the
    /// conversation had of the user's goes with it, so it is the record's.
    pub(super) fn ended(&mut self, cx: &mut Context<Self>) {
        self.own_all(cx);
        self.keep(cx);
        self.missing(cx);
    }

    /// The conversation doesn't have its own edits any more: all there is here
    /// is for the record.
    fn own_all(&mut self, cx: &App) {
        let Shown::Saved(saved) = &mut self.shown else {
            return;
        };
        let base = saved.surface.doing(cx).map(|doing| doing.base);
        if saved.from != base {
            (saved.from, saved.kept) = (base, None);
        }
    }

    fn keep_soon(&mut self, cx: &mut Context<Self>) {
        let Shown::Saved(saved) = &mut self.shown else {
            return;
        };
        if std::mem::replace(&mut saved.scheduled, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let _ = this.update(cx, |this, cx| this.keep(cx));
        })
        .detach();
    }

    /// Leave what was changed here since the last time for the record.
    pub(super) fn keep(&mut self, cx: &mut App) {
        let gone = |file: &PathBuf| self.machine.is_none() && artifacts::is_deleted(file);
        if self.file.as_ref().is_some_and(gone) {
            self.own_all(cx);
        }
        let (Some(name), title) = (self.record(), self.title(cx)) else {
            return;
        };
        let Shown::Saved(saved) = &mut self.shown else {
            return;
        };
        saved.scheduled = false;
        let Some(now) = saved.surface.doing(cx) else {
            return;
        };
        if saved.kept.as_ref() == Some(&now.working) {
            return;
        }
        saved.conversation = artifacts::conversation(&saved.artifact);
        saved.mark = saved.mark.next();
        let from = saved.from.as_ref().unwrap_or(&now.base);
        let edits = (now.working != *from).then(|| now.entry(from, &saved.mark));
        saved.kept = Some(now.working);
        desk::leave(&name, &title, edits, &saved.mark, cx);
    }

    /// The pane is being closed.
    pub(super) fn leave_saved(&mut self, cx: &mut App) {
        if let Shown::Saved(saved) = &self.shown {
            saved.surface.clone().settle(cx);
        }
        let name = self.record().unwrap_or_default();
        // The user knows, and closes it.
        let known = desk::has_failed(&name, cx);
        self.keep(cx);
        if known {
            desk::try_last(&name, cx);
        }
    }

    /// Its surface asks `event`.
    #[cfg(test)]
    pub fn ask(&mut self, event: DiagramEvent, cx: &mut Context<Self>) {
        self.on_saved_event(&event, cx);
    }

    fn on_saved_event(&mut self, event: &DiagramEvent, cx: &mut Context<Self>) {
        let Shown::Saved(saved) = &self.shown else {
            return;
        };
        let page = matches!(saved.surface, Surface::Html(_));
        let there = saved.conversation == Conversation::Here;
        let refused = |cx: &App| match &saved.conversation {
            Conversation::Here => language::text(cx, "genui.saved.open_to_send"),
            Conversation::Gone => language::text(cx, "genui.saved.nobody"),
            Conversation::Unseen => language::text(cx, "genui.saved.unseen_to_send"),
            Conversation::Elsewhere(machine) => {
                language::text(cx, "genui.saved.send_there").replace("{machine}", machine)
            }
        };
        let asks = match event {
            DiagramEvent::Send(command) => {
                let result = match page && says_by_itself(command) {
                    true => Ok(()),
                    false => Err(refused(cx)),
                };
                return saved.surface.clone().sent(result, cx);
            }
            DiagramEvent::Ask(_) | DiagramEvent::Request(_) | DiagramEvent::CancelSubagent(_) => {
                SurfacePaneEvent::Say(Err(refused(cx)))
            }
            DiagramEvent::Apart(true) => SurfacePaneEvent::ToWindow,
            DiagramEvent::Pane => SurfacePaneEvent::ToPane,
            // A page can ask this by itself, and it opens nobody's agent.
            DiagramEvent::Apart(false) if page => SurfacePaneEvent::Gone,
            DiagramEvent::Apart(false) if there => SurfacePaneEvent::Open,
            DiagramEvent::Apart(false) => SurfacePaneEvent::Say(Err(refused(cx))),
            DiagramEvent::Table(rows) => SurfacePaneEvent::Table(rows.clone()),
            DiagramEvent::OpenWeb(url) => SurfacePaneEvent::Web(url.clone()),
            DiagramEvent::Notice(result) => SurfacePaneEvent::Say(result.clone()),
            // The code it links to isn't looked at, and the rest is about a
            // conversation.
            _ => return,
        };
        cx.emit(asks);
    }

    /// From when it is, whose it is and the way to its conversation, over the
    /// surface itself.
    pub(super) fn render_saved(&self, saved: &Saved, cx: &mut Context<Self>) -> AnyElement {
        let day = artifacts::written_on(saved.artifact.updated, cx);
        let from = language::text(cx, "genui.saved.from").replace("{day}", &day);
        let live = !saved.artifact.spec["live"].is_null();
        let live = live.then(|| language::text(cx, "genui.saved.not_live"));
        let there = saved.conversation == Conversation::Here;
        let gone = match &saved.conversation {
            Conversation::Here => None,
            Conversation::Gone => Some(language::text(cx, "genui.saved.gone")),
            Conversation::Unseen => Some(language::text(cx, "genui.saved.unseen")),
            Conversation::Elsewhere(machine) => {
                let there = language::text(cx, "genui.saved.elsewhere");
                Some(there.replace("{machine}", machine))
            }
        };
        let whose = Some(saved.artifact.conversation.trim()).filter(|whose| !whose.is_empty());
        let whose = whose.map(str::to_string);
        let said: Vec<String> = [Some(from), live, gone, whose]
            .into_iter()
            .flatten()
            .collect();
        let said = SharedString::from(said.join(" · "));
        let go = language::text(cx, "genui.pane.go");
        let pane = cx.weak_entity();
        let note = container_query(move |size, window, _| {
            let narrow = size.width < rems(NARROW / 16.).to_pixels(window.rem_size());
            let tip = said.clone();
            h_flex()
                .size_full()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .child(
                    Icon::new(IconName::Library)
                        .xsmall()
                        .flex_none()
                        .text_color(ui::info()),
                )
                .child(
                    div()
                        .id("genui-saved-said")
                        .debug_selector(|| "genui-saved-said".into())
                        .role(Role::Status)
                        .aria_label(said.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(said.clone())
                        .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx)),
                )
                .when(there, |d| {
                    let button = ActionButton::new("genui-saved-open")
                        .debug_selector(|| "genui-saved-open".into())
                        .secondary()
                        .xsmall()
                        .icon(Icon::new(IconName::MessageSquare));
                    let button = match narrow {
                        true => button.tooltip(go.clone()),
                        false => button.label(go.clone()),
                    };
                    let pane = pane.clone();
                    d.child(ui::tab_stop(button).on_click(move |_, _, cx| {
                        let _ = pane.update(cx, |_, cx| cx.emit(SurfacePaneEvent::Open));
                    }))
                })
        });
        v_flex()
            .debug_selector(|| "genui-saved".into())
            .size_full()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px_1()
                    .child(note.h(rems(24. / 16.))),
            )
            .child(div().flex_1().min_h_0().child(saved.surface.view()))
            .into_any_element()
    }
}

/// Hear what `view` asks, and that it changed.
fn watch<V: EventEmitter<DiagramEvent>>(
    view: &Entity<V>,
    cx: &mut Context<SurfacePane>,
) -> [Subscription; 2] {
    [
        cx.subscribe(view, |this, _, event: &DiagramEvent, cx| {
            this.on_saved_event(event, cx)
        }),
        cx.observe(view, |this, _, cx| this.keep_soon(cx)),
    ]
}
