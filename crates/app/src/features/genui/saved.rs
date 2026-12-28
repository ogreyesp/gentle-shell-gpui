//! A surface and the project's library (`features/artifacts`), which goes one
//! way: the conversation tells what it shows now ([`Told`]), and the library
//! keeps that. Nothing comes back from there to a conversation or its agent.
//!
//! One opened from the library is a pane in a state of its own, only looked
//! at: a view built from the record, never joined to anything live, that
//! can't be changed ([`Env::saved`](super::share::Env)). It says from when it
//! is and offers the conversation, whose live view takes its place once a tab
//! has it.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use gentle_core::artifacts::{self as records, Artifact, Key, Unsent};
use gentle_core::genui::{self, Snapshot};
use gentle_core::transcript::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::pane::Shown;
use super::panel::{Body, PanelView, versions};
use super::{DiagramEvent, GenUi, Surface, SurfacePane, SurfacePaneEvent};
use crate::features::artifacts::{self, Conversation, store as library};
use crate::shared::button::ActionButton;
use crate::shared::pane::close_button;
use crate::shared::{language, ui};

/// Under this width (px at 100 %) the button is its icon.
const NARROW: f32 = 420.;

/// How often a pane looks whether what the library has of it is written.
const WRITTEN: Duration = Duration::from_millis(50);

/// How often one that is open looks whether its conversation is still there.
const THERE: Duration = Duration::from_secs(2);

// ── From the conversation ───────────────────────────────────────────────────

/// A surface as its conversation would show it if it were opened now: the
/// agent's last version, and what the conversation keeps of the user's.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub seen: Snapshot,
    /// The changes not sent, as `unsent.rs` keeps them.
    unsent: Option<Value>,
    /// The versions the agent showed since those were kept.
    newer: Vec<(u64, Value)>,
    /// The agent closed it after that, and the conversation doesn't show it.
    /// What it kept of the user's may have gone with it, before anybody could
    /// tell.
    pub closed: bool,
}

fn details(item: &Item) -> &Value {
    match item {
        Item::Tool { name, details, .. } if name == genui::TOOL => details,
        Item::Custom { kind, details, .. } if kind == genui::EVENT_MESSAGE => details,
        _ => &Value::Null,
    }
}

/// The surfaces that `items` show, but for those the agent closed.
pub fn shown_ids(items: &[Item]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for details in items.iter().map(details) {
        let Some(id) = details["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        match details["closed"] == true {
            true => ids.remove(id),
            false => ids.insert(id.to_string()),
        };
    }
    ids
}

impl Told {
    /// One that has nothing of the user's.
    pub fn new(seen: Snapshot) -> Self {
        Self {
            seen,
            unsent: None,
            newer: Vec::new(),
            closed: false,
        }
    }

    /// The surface `id` as `items` last show it, with the user's `unsent`
    /// changes.
    pub fn of(items: &[Item], id: &str, unsent: Option<&Value>) -> Option<Self> {
        let last = |closed: bool| {
            let is_it = |item: &Item| {
                let details = details(item);
                details["id"] == id && (details["closed"] == true) == closed
            };
            items.iter().rposition(is_it)
        };
        let at = last(false).filter(|_| !id.is_empty())?;
        let seen = genui::snapshot(details(&items[at]))?;
        let since = unsent.and_then(|unsent| unsent["version"].as_u64());
        let newer = since.map_or_else(Vec::new, |since| {
            let all = versions(&items[..=at], id).into_iter();
            let newer = all.filter(|(version, _)| *version > since);
            newer
                .map(|(version, spec)| (version, spec.clone()))
                .collect()
        });
        Some(Self {
            seen,
            unsent: unsent.cloned(),
            newer,
            closed: last(true) > Some(at),
        })
    }

    /// What it holds with the changes that weren't sent, put back as when its
    /// conversation is opened; `None` when there are none.
    pub fn changed(&self) -> Option<Value> {
        let unsent = self.unsent.as_ref()?;
        if unsent["kind"] != self.seen.kind {
            return None;
        }
        let mut body = Body::read(&self.seen.kind, &self.seen.spec).ok()??;
        if !body.keeps_edits() {
            return None;
        }
        let newer: Vec<_> = self.newer.iter().map(|(at, spec)| (*at, spec)).collect();
        body.restore(unsent, &newer, false);
        (body.pending() > 0).then(|| body.spec())
    }
}

impl GenUi {
    /// The surface `id` as the conversation whose live end is `items` has it.
    pub fn told(&mut self, id: &str, items: &[Item], cx: &App) -> Option<Told> {
        self.note_edits(cx);
        Told::of(items, id, self.unsent.kept.get(id))
    }

    /// Say how each one that the library has is now. `items` are the live end
    /// of the conversation; without them, it is as the agent last showed it.
    /// The tab goes when it is the `last` time: then, also those nobody had
    /// the time to look for.
    pub fn tell_library(&mut self, items: Option<&[Item]>, last: bool, cx: &App) {
        self.note_edits(cx);
        let mut ids: HashSet<String> = self.kept.followed().cloned().collect();
        if last && self.kept.is_looking() {
            ids.extend(self.surfaces.keys().cloned());
            ids.extend(items.map(shown_ids).unwrap_or_default());
        }
        for id in ids {
            let unsent = self.unsent.kept.get(&id);
            let ended = self.ended.contains(&id);
            let told = match items.and_then(|items| Told::of(items, &id, unsent)) {
                // Its changes went as it was closed: it was told then. It has
                // others when an older page of it was changed since.
                Some(told) if told.closed && ended && unsent.is_none() => continue,
                Some(told) => told,
                // In a window or a pane, it can be out of the loaded part.
                None => match self.kept.told(&id) {
                    Some(told) if !ended => Told {
                        unsent: unsent.cloned(),
                        ..told.clone()
                    },
                    _ => continue,
                },
            };
            self.kept.follow(told);
        }
    }

    /// The agent closed `id`: its record stays as it was until then, with the
    /// changes that go from the conversation now. `here`: it was shown until
    /// now, so all it had is known; as it is for one that was told.
    pub(super) fn tell_closed(&mut self, id: &str, here: bool, items: &[Item]) {
        if let Some(told) = Told::of(items, id, self.unsent.kept.get(id)) {
            let closed = told.closed && !here && self.kept.told(id).is_none();
            self.kept.follow(Told { closed, ..told });
        }
    }
}

// ── From the library ────────────────────────────────────────────────────────

pub(super) struct Saved {
    artifact: Artifact,
    pub surface: Surface,
    conversation: Conversation,
    _heard: Subscription,
    _looks: Task<()>,
}

impl Surface {
    /// The view of what the library keeps in `artifact`, to look at it.
    fn of(artifact: &Artifact, cx: &mut App) -> Self {
        let surface = if artifact.kind == records::MERMAID {
            let spec = &artifact.spec;
            let source = spec.as_str().or(spec["source"].as_str());
            let (id, source) = (artifact.id.clone(), source.unwrap_or_default());
            Self::Panel(cx.new(|cx| PanelView::mermaid(id, source, cx)))
        } else {
            let snapshot = Snapshot {
                id: artifact.id.clone(),
                version: artifact.version,
                kind: artifact.kind.clone(),
                title: artifact.title.clone(),
                spec: artifact.spec.clone(),
                closed: false,
            };
            Self::new(&snapshot, cx)
        };
        match &surface {
            Self::Diagram(view) => view.update(cx, |view, _| {
                (view.env.saved, view.locked) = (true, true);
            }),
            Self::Panel(view) => view.update(cx, |view, _| view.env.saved = true),
            Self::Html(view) => view.update(cx, |view, _| view.env.saved = true),
        }
        surface
    }
}

impl SurfacePane {
    fn which(&self) -> Option<Key> {
        let name = self.file.as_deref().and_then(Path::file_name);
        Some(Key {
            folder: self.folder.clone()?,
            file: name.map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            id: self.id.clone(),
        })
    }

    /// Whether it is the surface the library keeps as `which`.
    pub fn is_of(&self, which: &Key) -> bool {
        // Its conversation can go on in another folder.
        let own = self.which();
        own.is_some_and(|own| (own.id, own.file) == (which.id.clone(), which.file.clone()))
    }

    /// Whether what is shown is the library's.
    pub fn is_saved(&self) -> bool {
        matches!(self.shown, Shown::Saved(_))
    }

    /// Draw what the library keeps of the surface: whether it has it.
    pub fn show_saved(&mut self, cx: &mut Context<Self>) -> bool {
        let data = library::data_dir(cx);
        let kept = data.zip(self.which());
        let kept = kept.and_then(|(data, which)| library::get(&data, &which));
        let found = kept.is_some();
        if let Some(artifact) = kept {
            self.draw(artifact, cx);
        }
        found
    }

    fn draw(&mut self, artifact: Artifact, cx: &mut Context<Self>) {
        let surface = Surface::of(&artifact, cx);
        surface.set_apart(true, !self.in_window, cx);
        self.machine = artifact.machine.as_ref().map(|it| it.key.clone());
        if self.title.is_empty() {
            self.title = artifacts::title(&artifact, cx);
        }
        let saved = Saved {
            _heard: match &surface {
                Surface::Panel(view) => hear(view, cx),
                Surface::Diagram(view) => hear(view, cx),
                Surface::Html(view) => hear(view, cx),
            },
            conversation: artifacts::conversation(&artifact),
            _looks: Self::look_for_conversation(&artifact, cx),
            surface,
            artifact,
        };
        self.change(Shown::Saved(Box::new(saved)), cx);
    }

    /// Say when the conversation of `artifact` goes, or comes back, off the
    /// UI thread: nothing else tells.
    fn look_for_conversation(artifact: &Artifact, cx: &mut Context<Self>) -> Task<()> {
        // Another machine's isn't seen from here.
        if artifact.machine.is_some() {
            return Task::ready(());
        }
        let mut artifact = artifact.clone();
        artifact.spec = Value::Null;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(THERE).await;
                let artifact = artifact.clone();
                let look = async move { artifacts::conversation(&artifact) };
                let now = cx.background_executor().spawn(look).await;
                let told = this.update(cx, |this, cx| {
                    if let Shown::Saved(saved) = &mut this.shown
                        && saved.conversation != now
                    {
                        saved.conversation = now;
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
            }
        })
    }

    /// The library may have another version of what is shown, or have it now.
    pub(super) fn read_again(&mut self, cx: &mut Context<Self>) {
        if !self.waits() {
            return;
        }
        let (Some(data), Some(which)) = (library::data_dir(cx), self.which()) else {
            return self.read(None, cx);
        };
        // Another machine's goes without its record, which can be on its way.
        let writer = self.expected.clone().filter(|_| self.machine.is_some());
        cx.spawn(async move |this, cx| {
            while writer.as_ref().is_some_and(|writer| !writer.is_done()) {
                cx.background_executor().timer(WRITTEN).await;
            }
            let read = cx
                .background_executor()
                .spawn(async move { library::get(&data, &which) });
            let read = read.await;
            let _ = this.update(cx, |this, cx| this.read(read, cx));
        })
        .detach();
    }

    fn read(&mut self, artifact: Option<Artifact>, cx: &mut Context<Self>) {
        let expected = std::mem::take(&mut self.expected);
        if !self.waits() {
            return;
        }
        let same = |artifact: &Artifact| match &self.shown {
            Shown::Saved(saved) => saved.artifact == *artifact,
            _ => false,
        };
        match artifact {
            Some(artifact) if !same(&artifact) => self.draw(artifact, cx),
            // Another machine's isn't opened from here.
            None if expected.is_some() && self.machine.is_some() => self.gone(cx),
            _ => cx.notify(),
        }
    }

    /// Go to its conversation, if it is still there.
    fn go(&mut self, cx: &mut Context<Self>) {
        if let Shown::Saved(saved) = &mut self.shown {
            saved.conversation = artifacts::conversation(&saved.artifact);
            match saved.conversation {
                Conversation::Here => cx.emit(SurfacePaneEvent::Open),
                _ => cx.notify(),
            }
        }
    }

    /// Its surface asks `event`.
    #[cfg(test)]
    pub fn ask(&mut self, event: DiagramEvent, cx: &mut Context<Self>) {
        self.on_saved_event(&event, cx);
    }

    fn on_saved_event(&mut self, event: &DiagramEvent, cx: &mut Context<Self>) {
        cx.emit(match event {
            DiagramEvent::Apart(true) => SurfacePaneEvent::ToWindow,
            DiagramEvent::Pane => SurfacePaneEvent::ToPane,
            // A page asks to be closed.
            DiagramEvent::Apart(false) => SurfacePaneEvent::Gone,
            DiagramEvent::Table(rows) => SurfacePaneEvent::Table(rows.clone()),
            DiagramEvent::OpenWeb(url) => SurfacePaneEvent::Web(url.clone()),
            DiagramEvent::Notice(result) => SurfacePaneEvent::Say(result.clone()),
            // The rest is for a conversation or its agent.
            _ => return,
        });
    }

    /// From when it is, whose it is and the way to its conversation, over the
    /// surface itself.
    pub(super) fn render_saved(&self, saved: &Saved, cx: &mut Context<Self>) -> AnyElement {
        let text = |key: &'static str| language::text(cx, key);
        let day = artifacts::written_on(saved.artifact.updated, cx);
        let from = text("genui.saved.from").replace("{day}", &day);
        let unsent = saved.artifact.unsent.map(|unsent| match unsent {
            Unsent::Here => text("genui.saved.unsent"),
            Unsent::LeftOut => text("genui.saved.unsent_left_out"),
        });
        let live = !saved.artifact.spec["live"].is_null();
        let live = live.then(|| text("genui.saved.not_live"));
        let there = saved.conversation == Conversation::Here;
        let gone = match &saved.conversation {
            Conversation::Here => None,
            Conversation::Gone => Some(text("genui.saved.gone")),
            Conversation::Unseen => Some(text("genui.saved.unseen")),
            Conversation::Elsewhere(machine) => {
                Some(text("genui.saved.elsewhere").replace("{machine}", machine))
            }
        };
        let whose = Some(saved.artifact.conversation.trim()).filter(|whose| !whose.is_empty());
        let whose = whose.map(str::to_string);
        let said = [Some(from), unsent, live, gone, whose]
            .into_iter()
            .flatten();
        let said = SharedString::from(said.collect::<Vec<_>>().join(" · "));
        let go = text("genui.pane.go");
        let pane = cx.weak_entity();
        let note = container_query(move |size, window, cx| {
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
                        let _ = pane.update(cx, |pane, cx| pane.go(cx));
                    }))
                })
                .children(close_button(pane.entity_id(), cx).map(|button| button.xsmall()))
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

fn hear<V: EventEmitter<DiagramEvent>>(
    view: &Entity<V>,
    cx: &mut Context<SurfacePane>,
) -> Subscription {
    cx.subscribe(view, |this, _, event: &DiagramEvent, cx| {
        this.on_saved_event(event, cx)
    })
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use gentle_core::transcript::Item;
    use serde_json::{Value, json};

    use super::Told;

    fn list(labels: &[&str]) -> Value {
        let items = labels.iter().enumerate();
        let items = items.map(|(at, label)| json!({"id": at.to_string(), "label": label}));
        json!({"items": items.collect::<Vec<_>>()})
    }

    fn shown(version: u64, spec: Value) -> Item {
        Item::Custom {
            kind: gentle_core::genui::EVENT_MESSAGE.into(),
            text: String::new(),
            details: json!({"id": "plan", "version": version, "kind": "checklist", "spec": spec}),
        }
    }

    fn closed(version: u64) -> Item {
        let mut item = shown(version, Value::Null);
        if let Item::Custom { details, .. } = &mut item {
            details["closed"] = json!(true);
        }
        item
    }

    fn labels(told: &Told) -> Option<Vec<String>> {
        let changed = told.changed()?;
        let items = changed["items"].as_array()?.iter();
        let label = |item: &Value| item["label"].as_str().unwrap().to_string();
        Some(items.map(label).collect())
    }

    /// The changes are put back as the conversation does it when it opens:
    /// what the agent took since isn't pending, and what it did stays.
    #[test]
    fn it_is_what_the_conversation_would_show() {
        let unsent = json!({"kind": "checklist", "version": 1, "base": list(&["a", "b"]),
            "working": list(&["A", "B"]), "sent": [list(&["A", "b"])]});
        let first = shown(1, list(&["a", "b"]));
        let told = |items: &[Item]| Told::of(items, "plan", Some(&unsent)).unwrap();
        assert_eq!(
            labels(&told(std::slice::from_ref(&first))),
            Some(vec!["A".into(), "B".into()])
        );
        // The agent took what was sent, and went on over it.
        let items = [
            first.clone(),
            shown(2, list(&["A", "b"])),
            shown(3, list(&["by the agent", "b", "c"])),
        ];
        let expected = ["by the agent", "B", "c"].map(String::from).to_vec();
        assert_eq!(labels(&told(&items)), Some(expected));
        // And then all of it.
        let items = [first.clone(), shown(2, list(&["A", "B"]))];
        assert_eq!(labels(&told(&items)), None);
        // As another kind, they are nobody's.
        let mut other = told(&items[..1]);
        other.seen.kind = "kanban".into();
        assert_eq!(other.changed(), None);
        assert_eq!(Told::of(&items, "another", None), None);
    }

    /// One the agent closed is as it was before that, until it is shown again.
    #[test]
    fn one_that_was_closed_is_as_it_was() {
        let items = [
            shown(1, list(&["a"])),
            shown(2, list(&["b"])),
            closed(3),
            shown(1, list(&["c"])),
        ];
        let told = |to: usize| Told::of(&items[..to], "plan", None).unwrap();
        assert_eq!((told(3).seen.version, told(3).closed), (2, true));
        assert_eq!((told(4).seen.version, told(4).closed), (1, false));
        assert_eq!(told(4).seen.spec, list(&["c"]));
    }
}
