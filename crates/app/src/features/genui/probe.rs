//! What the tests of the library need of a surface's view: what it shows, and
//! a change made as the user makes it.

use gentle_core::genui::changes::{Change as Drawn, NodePatch};
use gentle_core::genui::diagram::{Node, NodeKind};
use gentle_core::genui::{Outcome, Snapshot, checklist, kanban, table};
use gpui_kit::App;
use serde_json::{Value, json};

use super::diagram::SendState;
use super::pane::Shown;
use super::panel::Body;
use super::{Surface, SurfacePane};

/// What a view shows: the agent's and the user's.
#[derive(Clone, Debug)]
pub struct State {
    pub kind: String,
    pub base: Value,
    pub working: Value,
    pub version: u64,
    pub sending: bool,
    /// How many of the user's changes weren't sent.
    pub pending: usize,
}

/// The surface `pane` draws, and whether it is the library's.
pub fn of_pane(pane: &SurfacePane) -> Option<(Surface, bool)> {
    match &pane.shown {
        Shown::Live(surface, _) => Some((surface.clone(), false)),
        Shown::Saved(saved) => Some((saved.surface.clone(), true)),
        Shown::Waiting | Shown::Missing => None,
    }
}

pub fn state(surface: &Surface, cx: &App) -> Option<State> {
    match surface {
        Surface::Panel(view) => {
            let view = view.read(cx);
            let body = view.body.as_ref()?;
            Some(State {
                kind: view.kind.clone(),
                base: body.base_value(),
                working: body.spec(),
                version: view.version,
                sending: matches!(view.send, SendState::Sending { .. }),
                pending: view.pending(),
            })
        }
        Surface::Diagram(view) => {
            let view = view.read(cx);
            Some(State {
                kind: "diagram".into(),
                base: view.base.to_value(),
                working: view.working.to_value(),
                version: view.version,
                sending: matches!(view.send, SendState::Sending { .. }),
                pending: view.pending,
            })
        }
        Surface::Html(_) => None,
    }
}

/// What a view of `spec` shows.
pub fn shown(kind: &str, spec: &Value, cx: &mut App) -> Value {
    let snapshot = Snapshot {
        id: "probe".into(),
        version: 1,
        kind: kind.into(),
        title: String::new(),
        spec: spec.clone(),
        closed: false,
    };
    let surface = Surface::new(&snapshot, cx);
    state(&surface, cx)
        .expect("a surface that can be read")
        .working
}

/// A change of the user.
#[derive(Clone, Debug)]
pub enum Act {
    /// Its column, whether it is done, its cell or its place.
    Put(String, String),
    Rename(String, String),
    Add(String, String),
    Remove(String),
}

fn text(id: &str) -> String {
    id.to_string()
}

fn place(to: &str) -> (f32, f32) {
    let (x, y) = to.split_once(',').unwrap();
    (x.parse().unwrap(), y.parse().unwrap())
}

fn in_body(body: &mut Body, act: &Act) -> Option<Result<(), String>> {
    Some(match body {
        Body::Kanban(s) => {
            let change = match act {
                Act::Put(card, column) => {
                    let mut cards = s.edits.working().ids(column);
                    cards.retain(|own| own != card);
                    cards.push(text(card));
                    kanban::Change::Order {
                        column: text(column),
                        cards,
                    }
                }
                Act::Rename(card, title) => kanban::Change::UpdateCard {
                    card: text(card),
                    patch: kanban::CardPatch {
                        title: Some(text(title)),
                        ..Default::default()
                    },
                },
                Act::Add(card, column) => kanban::Change::AddCard {
                    card: kanban::Card {
                        id: text(card),
                        title: format!("New {card}"),
                        column: text(column),
                        description: None,
                        tags: Vec::new(),
                        assignee: None,
                        code_ref: None,
                        agent: None,
                        agent_id: None,
                    },
                },
                Act::Remove(card) => kanban::Change::RemoveCard { card: text(card) },
            };
            s.edits.edit(&change)
        }
        Body::Checklist(s) => {
            let change = match act {
                Act::Put(item, done) => checklist::Change::Toggle {
                    item: text(item),
                    done: done == "true",
                },
                Act::Rename(item, label) => checklist::Change::Edit {
                    item: text(item),
                    label: Some(text(label)),
                    note: None,
                },
                Act::Add(item, _) => checklist::Change::Add {
                    item: checklist::Item::new(text(item), format!("New {item}")),
                    parent: None,
                },
                Act::Remove(item) => checklist::Change::Remove { item: text(item) },
            };
            s.edits.edit(&change)
        }
        Body::Table(s) => {
            let Act::Put(cell, value) = act else {
                return None;
            };
            let (row, column) = cell.split_once('.').unwrap();
            s.edits.edit(&table::Change::EditCell {
                row: text(row),
                column: text(column),
                value: json!(value.parse::<i64>().unwrap()),
            })
        }
        _ => return None,
    })
}

/// Make `act` in `surface`: whether it could.
pub fn act(surface: &Surface, act: &Act, cx: &mut App) -> bool {
    match surface {
        Surface::Panel(view) => {
            view.update(cx, |view, cx| view.edit_with(cx, |body| in_body(body, act)))
        }
        Surface::Diagram(view) => {
            let change = match act {
                Act::Put(node, to) => {
                    let (x, y) = place(to);
                    Drawn::Move {
                        node: text(node),
                        x,
                        y,
                    }
                }
                Act::Rename(node, label) => Drawn::UpdateNode {
                    node: text(node),
                    patch: NodePatch {
                        label: Some(text(label)),
                        ..Default::default()
                    },
                },
                Act::Add(node, to) => {
                    let mut new = Node::new(text(node), format!("New {node}"), NodeKind::Service);
                    let (x, y) = place(to);
                    (new.x, new.y) = (Some(x), Some(y));
                    Drawn::AddNode { node: new }
                }
                Act::Remove(node) => Drawn::RemoveNode { node: text(node) },
            };
            view.update(cx, |view, cx| view.edit(change, cx))
        }
        Surface::Html(_) => false,
    }
}

pub fn discard(surface: &Surface, cx: &mut App) {
    match surface {
        Surface::Panel(view) => view.update(cx, |view, cx| view.discard(cx)),
        Surface::Diagram(view) => view.update(cx, |view, cx| view.discard(cx)),
        Surface::Html(_) => {}
    }
}

pub fn undo(surface: &Surface, cx: &mut App) {
    match surface {
        Surface::Panel(view) => view.update(cx, |view, cx| view.undo(cx)),
        Surface::Diagram(view) => view.update(cx, |view, cx| view.undo(cx)),
        Surface::Html(_) => {}
    }
}

/// Press Send; with `answer`, the extension says that at once.
pub fn send(surface: &Surface, answer: Option<Result<u64, String>>, cx: &mut App) {
    let version = state(surface, cx).map_or(0, |state| state.version);
    let id = surface.id(cx);
    let outcome = answer.map(|result| Outcome {
        id,
        version,
        result,
    });
    match surface {
        Surface::Panel(view) => view.update(cx, |view, cx| {
            view.send(cx);
            if let Some(outcome) = &outcome {
                view.outcome(outcome, cx);
            }
        }),
        Surface::Diagram(view) => view.update(cx, |view, cx| {
            view.send(cx);
            if let Some(outcome) = &outcome {
                view.outcome(outcome, cx);
            }
        }),
        Surface::Html(_) => {}
    }
}
