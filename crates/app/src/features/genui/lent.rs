//! What the user changed in the library, taken by the live surface it is of.
//! The rule is `artifacts/store/desk.rs`'s: the record has it until the live
//! one has taken it and the conversation's own file has it (`unsent.rs`),
//! which is when it is crossed out there. The conversation keeps nothing of a
//! diagram, so the record of one that is in the library goes on having it:
//! this keeps it up to date.
//!
//! It is taken as what was done, over what there is: what the conversation
//! has that the library didn't show stays as it is.

use gentle_core::genui::changes;
use gentle_core::genui::diagram::Diagram;
use gpui_kit::*;
use serde_json::{Value, json};

use super::{DiagramView, GenUi, Surface};
use crate::features::artifacts::store::desk::{self, Mark};

/// What the user has done in a surface whose changes can be kept.
pub(super) struct Doing {
    kind: String,
    version: u64,
    pub base: Value,
    pub working: Value,
    /// The ones sent that got no answer, as `unsent.rs` keeps them.
    sent: Value,
}

impl Doing {
    /// As the record keeps it, done over `from`.
    pub fn entry(&self, from: &Value, mark: &Mark) -> Value {
        let mut entry = json!({"kind": self.kind, "version": self.version,
            "base": self.base, "working": self.working});
        if *from != self.base {
            entry["from"] = from.clone();
        }
        if !self.sent.is_null() {
            entry["sent"] = self.sent.clone();
        }
        mark.write_in(&mut entry);
        entry
    }
}

impl Surface {
    /// `None` for one whose changes are never written: a form, one with live
    /// data, a page.
    pub(super) fn doing(&self, cx: &App) -> Option<Doing> {
        match self {
            Self::Panel(view) => {
                let view = view.read(cx);
                let body = view.body.as_ref();
                let body = body.filter(|body| !view.read_only && body.keeps_edits())?;
                let sent = view
                    .kept()
                    .map_or(Value::Null, |mut kept| kept["sent"].take());
                Some(Doing {
                    kind: view.kind.clone(),
                    version: view.version,
                    base: body.base_value(),
                    working: body.spec(),
                    sent,
                })
            }
            Self::Diagram(view) => {
                let view = view.read(cx);
                Some(Doing {
                    kind: "diagram".into(),
                    version: view.version,
                    base: view.base.to_value(),
                    working: view.working.to_value(),
                    sent: Value::Null,
                })
            }
            Self::Html(_) => None,
        }
    }

    /// Do here what turned `from` into `to`: how much of it can't be.
    fn redo(&self, from: &Value, to: &Value, cx: &mut App) -> usize {
        match self {
            Self::Panel(view) => view.update(cx, |view, cx| view.redo_steps(from, to, cx)),
            Self::Diagram(view) => view.update(cx, |view, cx| view.redo_steps(from, to, cx)),
            Self::Html(_) => 0,
        }
    }
}

impl DiagramView {
    fn redo_steps(&mut self, from: &Value, to: &Value, cx: &mut Context<Self>) -> usize {
        let (Ok(from), Ok(to)) = (Diagram::parse(from), Diagram::parse(to)) else {
            return 1;
        };
        let (mut done, mut next) = (from.clone(), self.working.clone());
        let mut lost = 0;
        for change in changes::diff(&from, &to) {
            let _ = changes::apply(&mut done, &change);
            let refused = changes::apply(&mut next, &change);
            // One that is already here is refused as where it was made.
            let again = changes::apply(&mut done.clone(), &change);
            lost += usize::from(refused.is_err() && refused != again);
        }
        self.put(next, cx);
        lost
    }

    /// `next` is what the user has from now on, one step from what he had.
    pub(super) fn put(&mut self, next: Diagram, cx: &mut Context<Self>) {
        if self.working != next {
            let before = std::mem::replace(&mut self.working, next);
            self.remember(before);
            self.edited();
            self.relayout();
            cx.notify();
        }
    }
}

/// What a live surface took from its record.
pub(super) struct Took {
    /// The record's.
    name: String,
    title: String,
    mark: Mark,
    /// What the user had in the library by then.
    working: Value,
    /// The record stays with it: it is a diagram's.
    diagram: bool,
    settled: bool,
}

impl GenUi {
    /// Take what was left in the library for the surfaces here since the last
    /// time: the titles of those with something that can't be done any more.
    pub fn take_left(&mut self, cx: &mut App) -> Vec<String> {
        let name = |id: &String| Some((id.clone(), self.kept.name_of(id)?));
        let here: Vec<_> = self.surfaces.keys().filter_map(name).collect();
        let wanted = |name: &str| here.iter().any(|(_, own)| own == name);
        let left = desk::left_since(&mut self.unsent.seen, wanted, cx);
        let mut lost = Vec::new();
        for (name, edits) in left {
            if let Some((id, name)) = here.iter().find(|(_, own)| *own == name) {
                lost.extend(self.take(id, name, &edits, cx));
            }
        }
        lost
    }

    /// The same with what a look at the records found.
    pub fn take_found(&mut self, cx: &mut App) -> Vec<String> {
        let mut lost = Vec::new();
        for (id, read) in self.kept.take_found() {
            let Some(name) = self.kept.name_of(&id) else {
                continue;
            };
            if matches!(self.surfaces.get(&id), Some(Surface::Diagram(_))) {
                self.edited(id.clone());
            }
            let edits = desk::current(&name, read, cx);
            if let Some(own) = self.kept.take_orphan(&id) {
                self.adopt(&id, &name, own, edits, cx);
            } else if let Some(edits) = edits {
                lost.extend(self.take(&id, &name, &edits, cx));
            }
        }
        lost
    }

    /// The agent closed `id`, with the user's changes `own`: the library, which
    /// goes on having it, has them. What was made there has them already.
    fn adopt(&mut self, id: &str, name: &str, own: Value, made: Option<Value>, cx: &mut App) {
        let Some(title) = self.kept.title_of(id) else {
            return;
        };
        let mark = made.as_ref().and_then(Mark::of);
        let mark = mark.map_or_else(Mark::new, |mark| mark.next());
        let mut edits = match made {
            Some(made) if made["from"].is_null() => return,
            Some(made) => made,
            None => own,
        };
        if let Some(edits) = edits.as_object_mut() {
            edits.remove("from");
        }
        mark.write_in(&mut edits);
        desk::leave(name, &title, Some(edits), &mark, cx);
    }

    /// Do on the live `id` what `edits` say was done in the library.
    fn take(&mut self, id: &str, name: &str, edits: &Value, cx: &mut App) -> Option<String> {
        // Older pages don't tell what there is now: they are asked again.
        let surface = self.surfaces.get(id).filter(|_| !self.older)?.clone();
        let (mark, now) = (Mark::of(edits)?, surface.doing(cx)?);
        let before = self.unsent.took.get(id);
        let before = before.filter(|took| took.mark.series == mark.series);
        if edits["kind"] != now.kind || before.is_some_and(|took| mark.is_in(&took.mark)) {
            return None;
        }
        // What was done to one the agent closed isn't for another by its name.
        if self.anew.contains(id) && before.is_none() && edits["base"] != now.base {
            return None;
        }
        let working = &edits["working"];
        let from = match before {
            Some(took) => &took.working,
            None if edits["from"].is_null() => &edits["base"],
            None => &edits["from"],
        };
        let lost = match now.working == *working {
            true => 0,
            false => surface.redo(from, working, cx),
        };
        let title = surface.title(cx);
        let took = Took {
            name: name.to_string(),
            title: title.clone(),
            mark,
            working: working.clone(),
            diagram: matches!(surface, Surface::Diagram(_)),
            settled: false,
        };
        self.unsent.took.insert(id.to_string(), took);
        self.edited(id.to_string());
        (lost > 0).then_some(title)
    }

    /// Whether something was taken that the records still have.
    pub(super) fn has_taken(&self) -> bool {
        let mut took = self.unsent.took.values();
        took.any(|took| !took.diagram && !took.settled)
    }

    /// The conversation's own file has what was taken: the records don't need
    /// it any more.
    pub(super) fn settle_taken(&mut self, cx: &mut App) {
        for took in self.unsent.took.values_mut() {
            if !took.diagram && !std::mem::replace(&mut took.settled, true) {
                desk::settle(&took.name, &took.mark, cx);
            }
        }
    }

    /// Bring the records of the diagrams changed since up to date.
    pub(super) fn leave_diagrams(&mut self, cx: &mut App) {
        // What a record has already is taken first.
        if self.kept.is_looking() {
            return;
        }
        for (id, name) in std::mem::take(&mut self.unsent.drawn) {
            let Some(surface @ Surface::Diagram(_)) = self.surfaces.get(&id) else {
                continue;
            };
            let Some(now) = surface.doing(cx) else {
                continue;
            };
            let title = surface.title(cx);
            let before = self.unsent.took.remove(&id);
            if now.working == now.base {
                // Discarded, undone or taken by the agent.
                if let Some(took) = before {
                    desk::leave(&took.name, &title, None, &took.mark, cx);
                }
                continue;
            }
            let same = |took: &Took| took.name == name && took.working == now.working;
            if before.as_ref().is_some_and(same) {
                self.unsent.took.extend(before.map(|took| (id, took)));
                continue;
            }
            let before = before.filter(|took| took.name == name);
            let mark = before.map_or_else(Mark::new, |took| took.mark.next());
            let entry = now.entry(&now.base, &mark);
            desk::leave(&name, &title, Some(entry), &mark, cx);
            let took = Took {
                name,
                title,
                mark,
                working: now.working,
                diagram: true,
                settled: false,
            };
            self.unsent.took.insert(id, took);
        }
    }

    /// The agent closed `id`: what is kept of it here goes, and the library,
    /// if it has it, gets it.
    pub(super) fn closed_with(&mut self, id: &str, cx: &mut App) {
        let own = self.unsent.forget(id);
        let took = self.unsent.took.remove(id);
        // What the agent was sent last is its own by now.
        let own = own.filter(|own| {
            let sent = own["sent"].as_array().and_then(|sent| sent.last());
            sent.is_none_or(|sent| *sent != own["working"])
        });
        match (own, took) {
            (Some(mut own), Some(took)) => {
                let mark = took.mark.next();
                mark.write_in(&mut own);
                desk::leave(&took.name, &took.title, Some(own), &mark, cx);
            }
            (None, Some(took)) if !took.diagram && !took.settled => {
                desk::settle(&took.name, &took.mark, cx);
            }
            (Some(own), None) if !self.older => self.kept.orphan(id, own),
            _ => {}
        }
    }

    /// Another conversation takes this one's place: what its diagrams left in
    /// their records doesn't go with it.
    pub(super) fn drop_diagrams(&mut self, cx: &mut App) {
        for (id, _) in self.unsent.took.iter().filter(|(_, took)| took.diagram) {
            if let Some(Surface::Diagram(view)) = self.surfaces.get(id) {
                view.update(cx, |view, cx| view.drop_edits(cx));
            }
        }
    }
}
