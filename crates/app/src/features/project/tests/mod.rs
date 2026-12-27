//! The screen drawn in a headless window over files of its own, driven by
//! clicks and keys as a person would; [`Fake`] stands for [`super::data`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gentle_core::project_inventory::reasons::{Cause, Problem, Refusal};
use gentle_core::project_inventory::{
    Brings, Change, Context as Usage, Fixed, Inventory, Item, Kind, Origin, Part, PartKind, Scope,
    State, Uses,
};
use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use super::data::{Details, Text, Trust};
use super::view::{Files, Hooks};
use super::{Conversation, ProjectEvent, ProjectView};
use crate::shared::language;

mod changes;
mod conversations;
mod details;
mod hooks;
mod list;
mod reasons;
mod trust;

/// The files of a project that exist only here: what is in them, and what was
/// asked of them.
pub(crate) struct Fake {
    pub inventory: Mutex<Option<Inventory>>,
    pub uses: Mutex<HashMap<String, Uses>>,
    /// When each item's extensions act.
    pub hooks: Mutex<Hooks>,
    pub trust: Mutex<Trust>,
    pub fails: Mutex<Option<Refusal>>,
    pub trust_fails: Mutex<Option<Refusal>>,
    pub reads: AtomicUsize,
    pub trusted: AtomicUsize,
    pub applied: Mutex<Vec<(Vec<Change>, Scope)>>,
    pub contexts: Mutex<Vec<(String, usize, usize)>>,
    /// What there is of each item besides its row.
    pub details: Mutex<HashMap<String, Details>>,
}

impl Fake {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inventory: Mutex::new(Some(inventory())),
            uses: Mutex::new(
                [(
                    "docs".to_string(),
                    Uses {
                        times: 3,
                        last: None,
                    },
                )]
                .into(),
            ),
            hooks: Mutex::default(),
            trust: Mutex::new(Trust::Given),
            fails: Mutex::default(),
            trust_fails: Mutex::default(),
            reads: AtomicUsize::new(0),
            trusted: AtomicUsize::new(0),
            applied: Mutex::default(),
            contexts: Mutex::default(),
            details: Mutex::new([("docs".to_string(), document(SKILL))].into()),
        })
    }

    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    pub fn applied(&self) -> Vec<(Vec<Change>, Scope)> {
        self.applied.lock().unwrap().clone()
    }

    pub fn files(self: &Arc<Self>) -> Files {
        let own = || self.clone();
        let (read, used, talked, written, asked, given, looked, acts) =
            (own(), own(), own(), own(), own(), own(), own(), own());
        Files {
            inventory: Arc::new(move |_| {
                read.reads.fetch_add(1, Ordering::SeqCst);
                read.inventory.lock().unwrap().clone()
            }),
            uses: Arc::new(move |_| used.uses.lock().unwrap().clone()),
            hooks: Arc::new(move |_| acts.hooks.lock().unwrap().clone()),
            context: Arc::new(move |file, used, window| {
                let file = file.display().to_string();
                talked.contexts.lock().unwrap().push((file, used, window));
                let mut parts = inventory().parts;
                parts.push(part(PartKind::Conversation, used.saturating_sub(49_600)));
                Some(Usage {
                    used,
                    window,
                    parts,
                })
            }),
            details: Arc::new(move |_, id| {
                let details = looked.details.lock().unwrap();
                details.get(id).cloned().unwrap_or_default()
            }),
            with_changes: Arc::new(changed),
            apply: Arc::new(move |inventory, changes, scope| {
                if let Some(why) = written.fails.lock().unwrap().clone() {
                    return Err(why);
                }
                let mut applied = written.applied.lock().unwrap();
                applied.push((changes.to_vec(), scope));
                *written.inventory.lock().unwrap() = Some(changed(inventory, changes));
                Ok(())
            }),
            trust: Arc::new(move |_| asked.trust.lock().unwrap().clone()),
            give_trust: Arc::new(move |_| {
                given.trusted.fetch_add(1, Ordering::SeqCst);
                if let Some(why) = given.trust_fails.lock().unwrap().clone() {
                    return Err(why);
                }
                *given.trust.lock().unwrap() = Trust::Given;
                Ok(())
            }),
        }
    }
}

const SKILL: &str = "---\nname: docs\ndescription: Writes them\n---\n# Docs\n\nWrite them.\n";

/// A file that has `text`.
fn document(text: &str) -> Details {
    Details {
        text: Text::Is(text.into()),
        file: true,
        ..Default::default()
    }
}

fn part(kind: PartKind, tokens: usize) -> Part {
    Part { kind, tokens }
}

pub(crate) fn item(id: &str, kind: Kind, always: usize) -> Item {
    Item {
        id: id.into(),
        kind,
        name: id.into(),
        origin: Origin::User,
        path: Some(format!("/skills/{id}/SKILL.md").into()),
        settings: None,
        always,
        would_take: always,
        on_use: None,
        twin: None,
        state: State::On,
        fixed: None,
        brings: Brings::default(),
    }
}

/// The artboard's project, with one row for each state.
pub(crate) fn inventory() -> Inventory {
    let instructions = Item {
        origin: Origin::GentleShell,
        fixed: Some(Fixed::BuiltIn),
        name: "Gentle Shell".into(),
        ..item("shell", Kind::Instructions, 19_300)
    };
    let confluence = Item {
        state: State::Connected,
        ..item("confluence", Kind::Mcp, 4_600)
    };
    let engram = Item {
        fixed: Some(Fixed::Kind),
        ..item("engram", Kind::Package, 4_100)
    };
    let docs = Item {
        on_use: Some(310),
        ..item("docs", Kind::Skill, 365)
    };
    let chained = Item {
        twin: Some("ai-chained".into()),
        ..item("chained", Kind::Skill, 94)
    };
    let ai_chained = Item {
        twin: Some("chained".into()),
        origin: Origin::Package("gentle-ai".into()),
        ..item("ai-chained", Kind::Skill, 94)
    };
    let off = Item {
        always: 0,
        would_take: 500,
        state: State::Off,
        ..item("zeta", Kind::Skill, 0)
    };
    let broken = Item {
        state: State::Failed(Problem::NoDescription),
        ..item("broken", Kind::Skill, 0)
    };
    let covered = Item {
        would_take: 80,
        state: State::Shadowed("/other/covered/SKILL.md".into()),
        ..item("covered", Kind::Skill, 0)
    };
    Inventory {
        folder: std::env::temp_dir(),
        items: vec![
            off,
            docs,
            chained,
            confluence,
            broken,
            instructions,
            ai_chained,
            covered,
            engram,
        ],
        parts: vec![
            part(PartKind::Skills, 5_000),
            part(PartKind::Tools, 23_700),
            part(PartKind::GentleShell, 19_300),
            part(PartKind::Instructions, 1_600),
        ],
        measured: true,
    }
}

/// What the real one does: the item's figures and its part follow.
fn changed(inventory: &Inventory, changes: &[Change]) -> Inventory {
    let mut inventory = inventory.clone();
    for change in changes {
        let mut items = inventory.items.iter_mut();
        let item = items.find(|item| item.id == change.id).unwrap();
        let kind = match item.kind {
            Kind::Mcp => PartKind::Tools,
            _ => PartKind::Skills,
        };
        let mut parts = inventory.parts.iter_mut();
        let part = parts.find(|part| part.kind == kind).unwrap();
        part.tokens -= item.always;
        (item.state, item.always) = match change.on {
            true => (State::On, item.would_take),
            false => (State::Off, 0),
        };
        part.tokens += item.always;
    }
    inventory
}

struct Screen {
    fake: Arc<Fake>,
    view: Entity<ProjectView>,
    /// What it asked of the workspace.
    asked: Arc<Mutex<Vec<ProjectEvent>>>,
    cx: VisualTestContext,
}

fn screen(cx: &mut TestAppContext) -> Screen {
    screen_with(Fake::new(), cx)
}

fn screen_with(fake: Arc<Fake>, cx: &mut TestAppContext) -> Screen {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::shared::themes::init(cx);
        cx.set_reduce_motion(true);
        language::use_for_test("es", cx);
    });
    let files = fake.files();
    let folder = std::env::temp_dir().join("gentle-shell-gpui");
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|cx| ProjectView::with_files(folder, files, cx))
        })
    });
    let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    let asked: Arc<Mutex<Vec<ProjectEvent>>> = Arc::default();
    let heard = asked.clone();
    cx.update(|window, cx| {
        window.activate_window();
        cx.subscribe(&view, move |_, event: &ProjectEvent, _| {
            heard.lock().unwrap().push(event.clone())
        })
        .detach();
    });
    let mut screen = Screen {
        fake,
        view,
        asked,
        cx,
    };
    screen.width(1100.);
    screen
}

impl Screen {
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
        self.cx.run_until_parked();
    }

    fn width(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(900.)));
        self.settle();
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        self.settle();
        let at = self.cx.debug_bounds(selector).expect(selector).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    /// What a screen reader hears.
    fn tree(&mut self) -> serde_json::Value {
        self.settle();
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        serde_json::from_str(&tree.expect("a tree")).unwrap()
    }

    /// The id of what has the keyboard.
    fn focused(&mut self) -> String {
        let tree = self.tree();
        let node = tree["gpui_focus"].as_str().map(|key| &tree["nodes"][key]);
        let id = node.and_then(|node| node["element_id"].as_str());
        id.unwrap_or_default().to_string()
    }

    /// The nodes of it whose id has `id`.
    fn nodes(&mut self, id: &str) -> Vec<serde_json::Value> {
        let tree = self.tree();
        let nodes = tree["nodes"].as_object().expect("nodes").values();
        let named = |node: &&serde_json::Value| {
            let own = node["element_id"].as_str();
            own.is_some_and(|own| own.contains(id))
        };
        nodes.filter(named).cloned().collect()
    }

    /// What `id` is called, its spaces plain.
    fn says(&mut self, id: &str) -> String {
        let nodes = self.nodes(id);
        let label = nodes.iter().find_map(|node| node["aria"]["label"].as_str());
        label.unwrap_or_default().replace('\u{a0}', " ")
    }

    /// The ids of the rows drawn, from top to bottom.
    fn rows(&mut self) -> Vec<&'static str> {
        const ROWS: [(&str, &str); 9] = [
            ("shell", "project-row-shell"),
            ("confluence", "project-row-confluence"),
            ("engram", "project-row-engram"),
            ("docs", "project-row-docs"),
            ("chained", "project-row-chained"),
            ("ai-chained", "project-row-ai-chained"),
            ("zeta", "project-row-zeta"),
            ("broken", "project-row-broken"),
            ("covered", "project-row-covered"),
        ];
        self.settle();
        let mut rows: Vec<_> = ROWS
            .iter()
            .filter_map(|(id, row)| Some((self.cx.debug_bounds(row)?.top(), *id)))
            .collect();
        rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        rows.into_iter().map(|(_, id)| id).collect()
    }

    fn applied_told(&self) -> usize {
        let asked = self.asked.lock().unwrap();
        let applied = |event: &&ProjectEvent| matches!(event, ProjectEvent::Applied(_));
        asked.iter().filter(applied).count()
    }
}
