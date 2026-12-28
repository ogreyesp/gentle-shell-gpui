//! A surface drawn from the project's library (`features/artifacts`), without
//! its conversation: its pane in a state of its own. It is a view built from
//! what the library keeps of it, never joined to anything live: no jobs,
//! files or commands are read, and nothing it is asked to send leaves it. It
//! says from when it is and offers the conversation.
//!
//! Once a tab has the conversation, its live view takes this one's place
//! ([`SurfacePane::hand_over`]) with what the user changed here. Those edits
//! are kept where the conversation keeps its own (`unsent.rs`) while it can
//! have them, and in the library's record when it is gone, when it is open
//! without the surface, or for a diagram, which the conversation doesn't
//! keep.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gentle_core::artifacts::{self as records, Artifact, Key};
use gentle_core::genui::changes;
use gentle_core::genui::diagram::Diagram;
use gentle_core::genui::{EVENT_MESSAGE, Snapshot};
use gentle_core::transcript::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::form::TextField;
use super::pane::Shown;
use super::panel::{Body, PanelView};
use super::{DiagramEvent, DiagramView, Surface, SurfacePane, SurfacePaneEvent, store};
use crate::features::artifacts::{self, store as library};
use crate::shared::button::ActionButton;
use crate::shared::{language, ui};

/// How long after an edit it is written, once for a burst of them.
const DELAY: Duration = Duration::from_millis(400);

/// Under this width (px at 100 %) the button is its icon.
const NARROW: f32 = 420.;

pub(super) struct Saved {
    artifact: Artifact,
    pub surface: Surface,
    /// The conversation's file, while it can be opened.
    conversation: Option<PathBuf>,
    /// A tab has the conversation, without the surface: what it writes of its
    /// edits doesn't know of these.
    loaded: bool,
    /// The edits it was made with, and those last written.
    first: Option<Value>,
    kept: Option<Value>,
    /// The record has some.
    in_record: bool,
    /// They aren't where they should be, whatever they are.
    unwritten: bool,
    /// A write is on its way.
    scheduled: bool,
    _heard: [Subscription; 2],
}

/// Whether two of [`edits`] are the same, whatever the version.
fn same(a: &Option<Value>, b: &Option<Value>) -> bool {
    let part = |of: &Option<Value>, name: &str| of.as_ref().map(|entry| entry[name].clone());
    ["base", "working"]
        .iter()
        .all(|name| part(a, name) == part(b, name))
}

/// What the user changed in `surface` and didn't send, as `unsent.rs` keeps
/// it; a diagram's too. A form's answers are never written ([`answered`]).
fn edits(surface: &Surface, cx: &App) -> Option<Value> {
    match surface {
        Surface::Panel(view) => view.read(cx).kept(),
        Surface::Diagram(view) => {
            let view = view.read(cx);
            (view.pending > 0).then(|| {
                json!({"kind": "diagram", "version": view.version,
                    "base": view.base.to_value(), "working": view.working.to_value()})
            })
        }
        Surface::Html(_) => None,
    }
}

fn typed_text(field: &TextField, cx: &App) -> String {
    match field {
        TextField::Line(input) => input.read(cx).value().to_string(),
        TextField::Area(input) => input.read(cx).value().to_string(),
    }
}

/// Whether a form has answers nobody was sent.
fn answered(surface: &Surface, cx: &App) -> bool {
    let Surface::Panel(view) = surface else {
        return false;
    };
    let Some(Body::Form(state)) = &view.read(cx).body else {
        return false;
    };
    let form = state.edits.working();
    let text = |value: &Value| match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    state.edits.pending() > 0
        || form.fields.iter().any(|field| {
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
        })
}

/// Put `entry` of [`edits`] in `surface`: in place of the ones it has or,
/// with `under`, under them.
fn put(surface: &Surface, entry: &Value, under: bool, cx: &mut App) {
    match surface {
        Surface::Panel(view) => view.update(cx, |view, cx| {
            // What the agent did since, for what it took already.
            let base = view.body.as_ref().map(Body::base_value);
            let now = Item::Custom {
                kind: EVENT_MESSAGE.into(),
                text: String::new(),
                details: json!({"id": view.id, "version": view.version, "spec": base}),
            };
            view.restore(entry, &[now], under, cx);
        }),
        Surface::Diagram(view) => view.update(cx, |view, cx| {
            let [base, working] = ["base", "working"].map(|part| Diagram::parse(&entry[part]));
            let (Ok(base), Ok(working)) = (base, working) else {
                return;
            };
            let own = changes::diff(&view.base, &view.working);
            let mut next = view.base.clone();
            let own = own.iter().filter(|_| under);
            for change in changes::diff(&base, &working).iter().chain(own) {
                // One this version makes impossible is dropped.
                let _ = changes::apply(&mut next, change);
            }
            put_diagram(view, next, cx);
        }),
        Surface::Html(_) => {}
    }
}

fn put_diagram(view: &mut DiagramView, next: Diagram, cx: &mut Context<DiagramView>) {
    if view.working != next {
        let before = std::mem::replace(&mut view.working, next);
        view.remember(before);
        view.edited();
        view.relayout();
        cx.notify();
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

    fn discard(&self, cx: &mut App) {
        match self {
            Self::Panel(view) => view.update(cx, |view, cx| view.discard(cx)),
            Self::Diagram(view) => view.update(cx, |view, cx| view.discard(cx)),
            Self::Html(_) => {}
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

    /// Whether closing it would lose what the user did: a form's answers,
    /// which are never written.
    pub fn unsaved(&self, cx: &App) -> bool {
        matches!(&self.shown, Shown::Saved(saved) if answered(&saved.surface, cx))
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
        let conversation = artifacts::conversation(self.file.as_deref(), &artifact.folder);
        let in_session = || {
            let (dir, file) = (store::dir(cx)?, self.file.as_ref()?);
            store::edits(&dir, file).remove(&self.id)
        };
        let done = live.and_then(|live| edits(live, cx));
        let in_record = artifact.edits.is_some();
        // The live one's go first; then those of the record, made when the
        // conversation couldn't have them.
        let (first, unwritten) = match (done, artifact.edits.clone()) {
            (Some(done), _) => (Some(done), true),
            (None, Some(kept)) => (Some(kept), conversation.is_some()),
            (None, None) => (in_session(), conversation.is_none()),
        };
        if let Some(entry) = &first {
            put(&surface, entry, false, cx);
        }
        if let Some(live) = live.filter(|live| answered(live, cx)) {
            move_body(live, &surface, cx);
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
        let unwritten = unwritten && first.is_some();
        let saved = Saved {
            artifact,
            surface,
            conversation,
            loaded: false,
            kept: first.clone(),
            first,
            in_record,
            unwritten,
            scheduled: false,
            _heard: heard,
        };
        self.change(Shown::Saved(Box::new(saved)), cx);
        if unwritten {
            self.keep_soon(cx);
        }
    }

    /// `live` is drawn instead from now on, with what was done here.
    pub(super) fn hand_over(&mut self, live: &Surface, cx: &mut Context<Self>) {
        self.title = self.own_title(cx);
        let shown = std::mem::replace(&mut self.shown, Shown::Waiting);
        let Shown::Saved(saved) = shown else {
            self.shown = shown;
            return;
        };
        saved.surface.settle(cx);
        let (ours, theirs) = (edits(&saved.surface, cx), edits(live, cx));
        // Some made in the conversation since: ours go under them.
        let own = theirs.is_some() && !same(&theirs, &saved.first) && !same(&theirs, &saved.kept);
        let changed = if same(&ours, &theirs) && !answered(&saved.surface, cx) {
            false
        } else if !own && move_body(&saved.surface, live, cx) {
            true
        } else {
            match &ours {
                Some(entry) => put(live, entry, own, cx),
                None if own => {}
                None => live.discard(cx),
            }
            true
        };
        if changed && matches!(live, Surface::Panel(_)) {
            live.emit(DiagramEvent::Edited, cx);
        }
        if saved.in_record
            && let (Some(data), Some(which)) = (library::data_dir(cx), self.which())
            && let Err(error) = library::keep_edits(&data, &which, None)
        {
            eprintln!("gentle-shell-gpui: could not move edits out of the library: {error}");
        }
    }

    /// A tab has the conversation loaded without the surface, or none has it
    /// any more.
    pub(super) fn set_loaded(&mut self, loaded: bool) {
        if let Shown::Saved(saved) = &mut self.shown {
            saved.loaded = loaded;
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

    /// Write the edits that aren't yet. A live diagram's go in the record
    /// (its conversation doesn't keep them).
    pub(super) fn keep(&mut self, cx: &App) {
        let (Some(which), Some(data)) = (self.which(), library::data_dir(cx)) else {
            return;
        };
        let saved = match &mut self.shown {
            Shown::Saved(saved) => saved,
            Shown::Live(live @ Surface::Diagram(_), _) => {
                // None of it was kept, unless the library has it.
                let _ = library::keep_edits(&data, &which, edits(live, cx));
                return;
            }
            _ => return,
        };
        saved.scheduled = false;
        let now = edits(&saved.surface, cx);
        if !saved.unwritten && same(&now, &saved.kept) {
            return;
        }
        saved.conversation = artifacts::conversation(self.file.as_deref(), &which.folder);
        let panel = matches!(saved.surface, Surface::Panel(_));
        let session = saved.conversation.as_ref();
        let session = session.filter(|_| panel && !saved.loaded);
        let written = match (session, store::dir(cx)) {
            (Some(file), Some(dir)) => {
                let mut all = store::edits(&dir, file);
                match &now {
                    Some(entry) => all.insert(self.id.clone(), entry.clone()),
                    None => all.remove(&self.id),
                };
                let written = store::set_edits(&dir, file, &all);
                if written.is_ok() && saved.in_record {
                    saved.in_record = library::keep_edits(&data, &which, None).is_err();
                }
                written
            }
            _ => {
                let written = library::keep_edits(&data, &which, now.clone());
                saved.in_record |= written.is_ok() && now.is_some();
                written
            }
        };
        saved.unwritten = written.is_err();
        match written {
            Ok(()) => saved.kept = now,
            Err(error) => eprintln!("gentle-shell-gpui: could not save unsent edits: {error}"),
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
        let there = saved.conversation.is_some();
        let refused = |cx: &App| {
            let text = if there {
                "genui.saved.open_to_send"
            } else {
                "genui.saved.nobody"
            };
            language::text(cx, text)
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
        let there = saved.conversation.is_some();
        let gone = (!there).then(|| language::text(cx, "genui.saved.gone"));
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
