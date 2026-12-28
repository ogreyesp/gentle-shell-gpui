//! A random walk over all that a user, the agent and the app can do with one
//! surface that the library keeps. The rule is that the library is a copy:
//! what the conversation shows is what the same steps give without a library,
//! so each walk is taken twice, and what is seen of the conversation is the
//! same both times. And the copy is right: once all is written, the record is
//! what the conversation would show.
//!
//! A walk is a list of steps drawn from a seed, and so is the order in which
//! what waits runs. One that fails is cut down to the fewest steps that still
//! do, and printed. Without GENUI_WALKS it takes those of [`SEEDS`]; with it,
//! that many from GENUI_SEED on. GENUI_STEPS says how long they are;
//! GENUI_KIND, only of that kind.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use gentle_core::artifacts::Unsent;
use gpui::TestDispatcher;

use super::*;
use crate::features::genui::Surface;
use crate::features::genui::probe::{self, Act, State};

const ID: &str = "plan";
/// Chosen among 128 by the faults put in on purpose that they catch: of 26,
/// the 23 that all of them did, and in the shortest walks.
const SEEDS: [u64; 10] = [
    20_298_228, 20_309_228, 20_367_228, 20_377_228, 20_285_228, 20_276_228, 20_273_228, 20_271_228,
    20_344_228, 20_365_228,
];

const KINDS: [&str; 4] = ["kanban", "checklist", "table", "diagram"];

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn of(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn once_in(&mut self, n: usize) -> bool {
        self.of(n) == 0
    }

    fn pick<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.of(all.len())]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    OpenPane,
    OpenWindow,
    /// The conversation's own tool.
    ToPane,
    ClosePane,
    Edit,
    Undo,
    Discard,
    OpenConversation,
    Load,
    CloseConversation,
    Send,
    SendAndClose,
    SendRefused,
    AgentGoesOn,
    AgentCloses,
    AgentShowsAgain,
    AgentChangesKind,
    Older,
    Delete,
    OtherWrites,
    TakeOut,
    Pin,
    Keep,
    Quit,
    Crash,
    CrashNow,
    Fail,
    Heal,
    Tick,
    Look,
}

/// How often each is done.
const OPS: [(Op, usize); 30] = [
    (Op::OpenPane, 9),
    (Op::OpenWindow, 3),
    (Op::ToPane, 4),
    (Op::ClosePane, 6),
    (Op::Edit, 30),
    (Op::Undo, 3),
    (Op::Discard, 5),
    (Op::OpenConversation, 12),
    (Op::Load, 16),
    (Op::CloseConversation, 7),
    (Op::Send, 5),
    (Op::SendAndClose, 2),
    (Op::SendRefused, 3),
    (Op::AgentGoesOn, 9),
    (Op::AgentCloses, 3),
    (Op::AgentShowsAgain, 4),
    (Op::AgentChangesKind, 2),
    (Op::Older, 4),
    (Op::Delete, 1),
    (Op::OtherWrites, 2),
    (Op::TakeOut, 2),
    (Op::Pin, 3),
    (Op::Keep, 3),
    (Op::Quit, 3),
    (Op::Crash, 2),
    (Op::CrashNow, 1),
    (Op::Fail, 2),
    (Op::Heal, 3),
    (Op::Tick, 8),
    (Op::Look, 9),
];

#[derive(Clone, Copy, Debug)]
struct Step {
    op: Op,
    r: u64,
}

fn steps(seed: u64, n: usize) -> Vec<Step> {
    let mut dice = Dice(seed);
    let total: usize = OPS.iter().map(|(_, weight)| weight).sum();
    let one = |dice: &mut Dice| {
        let mut at = dice.of(total);
        let op = OPS.iter().find(|(_, weight)| {
            let here = at < *weight;
            at = at.wrapping_sub(*weight);
            here
        });
        Step {
            op: op.unwrap().0,
            r: dice.next(),
        }
    };
    let mut all = Vec::new();
    while all.len() < n {
        let step = one(&mut dice);
        all.push(step);
        // What comes at once after it is where things are lost.
        let then: &[Op] = match step.op {
            Op::Edit | Op::Discard | Op::AgentGoesOn => &[
                Op::AgentCloses,
                Op::CloseConversation,
                Op::Quit,
                Op::AgentGoesOn,
                Op::SendRefused,
                Op::Older,
            ],
            Op::CloseConversation | Op::Quit => &[Op::OpenPane, Op::OpenConversation],
            Op::OpenConversation => &[Op::Load],
            _ => &[],
        };
        if !then.is_empty() && dice.once_in(3) {
            all.push(Step {
                op: *dice.pick(then),
                r: dice.next(),
            });
        }
    }
    all
}

// ── What a surface is made of ───────────────────────────────────────────────

fn first(kind: &str) -> Value {
    match kind {
        "kanban" => json!({"columns": ["Todo", "Doing", "Done"], "cards": [
            {"id": "one", "title": "One", "column": "todo"},
            {"id": "two", "title": "Two", "column": "todo"},
            {"id": "three", "title": "Three", "column": "done"}]}),
        "checklist" => json!({"items": [{"id": "one", "label": "One", "done": true},
            {"id": "two", "label": "Two", "done": false},
            {"id": "three", "label": "Three", "done": false}]}),
        "table" => json!({"columns": [{"key": "n", "type": "number"},
                {"key": "m", "type": "number"}],
            "editable": true, "rows": [{"id": "one", "cells": {"n": 1, "m": 2}},
            {"id": "two", "cells": {"n": 1, "m": 2}}, {"id": "three", "cells": {"n": 1, "m": 2}}]}),
        _ => json!({"nodes": [{"id": "one", "label": "One", "x": 0, "y": 0},
            {"id": "two", "label": "Two", "x": 400, "y": 0},
            {"id": "three", "label": "Three", "x": 0, "y": 400}],
            "edges": [{"id": "e", "from": "one", "to": "two"}]}),
    }
}

fn list_of(kind: &str) -> &'static str {
    match kind {
        "kanban" => "cards",
        "checklist" => "items",
        "table" => "rows",
        _ => "nodes",
    }
}

fn values(kind: &str) -> &'static [&'static str] {
    match kind {
        "kanban" => &["todo", "doing", "done"],
        "checklist" => &["true", "false"],
        "table" => &["10", "20", "30", "40"],
        _ => &["100,100", "200,200", "300,300", "40,60"],
    }
}

/// A change that can be made in what `now` shows.
fn a_change(kind: &str, now: &Value, dice: &mut Dice) -> Option<Act> {
    let list = now[list_of(kind)].as_array()?;
    let ids: Vec<&str> = list.iter().filter_map(|one| one["id"].as_str()).collect();
    let to = dice.pick(values(kind)).to_string();
    let turn = dice.of(10);
    let new = ["x1", "x2", "x3"].into_iter().find(|id| !ids.contains(id));
    if kind != "table" && turn < 2 {
        return new.map(|id| Act::Add(id.into(), to));
    }
    let id = (!ids.is_empty()).then(|| dice.pick(&ids).to_string())?;
    Some(match turn {
        _ if kind == "table" => Act::Put(format!("{id}.{}", dice.pick(&["n", "m"])), to),
        2 if ids.len() > 1 => Act::Remove(id),
        3 | 4 => Act::Rename(id, format!("Title {}", dice.of(1000))),
        _ => Act::Put(id, to),
    })
}

/// The agent's own hand on its spec.
fn agents_hand(kind: &str, spec: &mut Value, dice: &mut Dice) {
    let list = spec[list_of(kind)].as_array_mut().unwrap();
    if !list.is_empty() {
        let at = dice.of(list.len());
        let one = &mut list[at];
        let value = dice.pick(values(kind)).to_string();
        let name = json!(format!("Agent {}", dice.of(1000)));
        match (kind, dice.of(6)) {
            (_, 0) => {
                list.remove(at);
            }
            ("kanban", 1..=3) => one["column"] = json!(value),
            ("kanban", _) => one["title"] = name,
            ("checklist", 1..=3) => {
                one["done"] = json!(value == "true");
                one.as_object_mut().unwrap().remove("status");
            }
            ("table", _) => one["cells"][*dice.pick(&["n", "m"])] = json!(dice.of(50)),
            ("diagram", 1..=3) => {
                let (x, y) = value.split_once(',').unwrap();
                one["x"] = json!(x.parse::<i64>().unwrap() + 7);
                one["y"] = json!(y.parse::<i64>().unwrap());
            }
            _ => one["label"] = name,
        }
    }
    if dice.once_in(3) {
        let id = format!("a{}", dice.of(100_000));
        list.push(match kind {
            "kanban" => json!({"id": id, "title": "Agent's", "column": "todo"}),
            "checklist" => json!({"id": id, "label": "Agent's", "done": false}),
            "table" => json!({"id": id, "cells": {"n": 5, "m": 6}}),
            _ => json!({"id": id, "label": "Agent's", "x": 900, "y": 900}),
        });
    }
    if kind == "diagram" {
        let there: Vec<Value> = list.iter().map(|it| it["id"].clone()).collect();
        if let Some(edges) = spec["edges"].as_array_mut() {
            edges.retain(|edge| there.contains(&edge["from"]) && there.contains(&edge["to"]));
        }
    }
}

// ── The walk ────────────────────────────────────────────────────────────────

/// What is seen of the conversation.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    /// Its kind, version, the agent's, the user's, and how much isn't sent.
    shows: Option<(String, u64, Value, Value, usize)>,
    /// What it keeps of the changes that weren't sent.
    keeps: Value,
}

struct Walk {
    /// Whether anything is ever in the library.
    library: bool,
    t: Option<Test>,
    /// The app is of the last one; the others are kept until the end.
    lives: Vec<TestAppContext>,
    seed: u64,
    kind: String,
    /// The agent's.
    spec: Value,
    version: u64,
    shown: Vec<Value>,
    closed: bool,
    text: Vec<u8>,
    exists: bool,
    in_library: bool,
    /// Pinned as the app died: it goes in once its conversation is read.
    owed: bool,
    session: Option<Entity<SessionView>>,
    loaded: bool,
    older: bool,
    failing: bool,
    /// The record may be behind until the conversation is read again: it
    /// couldn't be written, the app died, or the agent went on without it.
    behind: bool,
    /// What the record has to be, when the conversation doesn't say it.
    last: Option<Artifact>,
    seen: Vec<Seen>,
    log: Vec<String>,
}

fn world(seed: u64, dir: crate::TestDir) -> (Test, TestAppContext) {
    let mut cx = TestAppContext::build(TestDispatcher::new(seed), None);
    let (ws, vcx, _, agent) = agent_window(&mut cx);
    let mut t = Test {
        ws,
        cx: vcx,
        agent,
        fake: Fake::new(),
        dir,
    };
    let data = t.data();
    std::fs::create_dir_all(t.folder()).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    t.cx.update(|_, cx| {
        language::use_for_test("es", cx);
        cx.set_global(StoreDir(data.clone()));
        cx.set_global(DataDir(data));
    });
    // In front it would ask the music player every second.
    t.cx.deactivate_window();
    (t, cx)
}

fn copy_all(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (own, there) = (entry.path(), to.join(entry.file_name()));
        if own.is_dir() {
            copy_all(&own, &there);
        } else {
            std::fs::copy(&own, &there).unwrap();
        }
    }
}

#[cfg(unix)]
fn allow(dir: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if on { 0o755 } else { 0o555 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn allow(_: &Path, _: bool) {}

impl Walk {
    fn new(seed: u64, library: bool) -> Self {
        let mut dice = Dice(seed ^ 0x5eed);
        let kind = std::env::var("GENUI_KIND").unwrap_or_else(|_| dice.pick(&KINDS).to_string());
        let in_library = !dice.once_in(5) && library;
        let (t, cx) = world(seed, crate::TestDir::new());
        let mut walk = Self {
            library,
            t: Some(t),
            lives: vec![cx],
            seed,
            spec: first(&kind),
            kind,
            version: 1,
            shown: Vec::new(),
            closed: false,
            text: Vec::new(),
            exists: true,
            in_library,
            owed: false,
            session: None,
            loaded: false,
            older: false,
            failing: false,
            behind: false,
            last: None,
            seen: Vec::new(),
            log: Vec::new(),
        };
        walk.show();
        // The pins of before are looked for once, in the first start.
        walk.still();
        if in_library {
            let mut kept = artifact(ID, &walk.kind, "Plan", "pagos", 3600);
            let t = walk.t.as_ref().unwrap();
            (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
            kept.spec = walk.spec.clone();
            t.keep_this(&kept);
            walk.last = Some(kept);
        }
        walk
    }

    fn t(&mut self) -> &mut Test {
        self.t.as_mut().unwrap()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.log.push(text.into());
    }

    fn details(&self) -> Value {
        json!({"id": ID, "version": self.version, "kind": self.kind, "title": "Plan",
            "spec": self.spec, "closed": self.closed})
    }

    /// The agent shows what it has now: Gentle Shell writes it.
    fn show(&mut self) {
        let details = self.details();
        self.shown.push(details);
        let file = self.t().file("pagos");
        conversation_of(&file, &self.shown);
        self.text = std::fs::read(file).unwrap();
    }

    fn park(&mut self) {
        self.t().cx.run_until_parked();
    }

    fn tick(&mut self, ms: u64) {
        let t = self.t();
        t.cx.executor().advance_clock(Duration::from_millis(ms));
    }

    fn still(&mut self) {
        for _ in 0..3 {
            self.park();
            self.tick(1000);
        }
        self.park();
    }

    /// The pane or the window with it.
    fn pane(&mut self) -> Option<(Entity<SurfacePane>, Option<PaneId>)> {
        let t = self.t();
        t.ws.read_with(&t.cx, |ws, _| {
            let mut panes = ws.panes.iter();
            let own = panes.find_map(|(id, pane)| Some((pane.surface_view()?, Some(*id))));
            let apart = || ws.libraries.apart.first().map(|it| (it.view.clone(), None));
            own.or_else(apart)
        })
    }

    /// The surface as the conversation shows it, in older pages too.
    fn live(&mut self) -> Option<Surface> {
        let session = self.session.clone().filter(|_| self.loaded)?;
        session.read_with(&self.t().cx, |view, _| view.surface_of(ID))
    }

    fn state(&mut self, surface: &Surface) -> State {
        let surface = surface.clone();
        let state = self.t().cx.update(|_, cx| probe::state(&surface, cx));
        state.expect("a surface that is drawn")
    }

    fn record(&mut self) -> Option<Artifact> {
        let which = Key {
            folder: self.t().folder(),
            file: "pagos.jsonl".into(),
            id: ID.into(),
        };
        store::get(&self.t().data(), &which)
    }

    // ── What is looked at ───────────────────────────────────────────────────

    /// Everything is still: is all as it should?
    fn look(&mut self, why: &str) {
        self.still();
        let file = self.t().file("pagos");
        if self.exists {
            let now = std::fs::read(&file).unwrap();
            assert!(now == self.text, "{why}: the conversation's file changed");
        } else {
            assert!(!file.exists(), "{why}: the conversation is back");
        }
        let live = self.live();
        let state = live.map(|live| self.state(&live));
        if let Some(state) = &state {
            assert!(!state.sending, "{why}: it is being sent");
        }
        let own = std::fs::read_to_string(self.t().data().join("genui-edits.json"));
        let own: Value = serde_json::from_str(&own.unwrap_or_default()).unwrap_or_default();
        self.seen.push(Seen {
            shows: state
                .clone()
                .map(|it| (it.kind, it.version, it.base, it.working, it.pending)),
            keeps: own["sessions"][file.to_string_lossy().as_ref()].clone(),
        });
        let record = self.record();
        if self.owed && record.is_some() {
            (self.in_library, self.owed) = (true, false);
        }
        assert_eq!(record.is_some(), self.in_library, "{why}: in the library");
        let drawn = self.pane().map(|(pane, _)| pane);
        let drawn = drawn.and_then(|pane| pane.read_with(&self.t().cx, |it, _| probe::of_pane(it)));
        if let Some((surface, saved)) = drawn {
            assert!(
                !saved || state.is_none() || self.older,
                "{why}: two of them"
            );
            if let Some(record) = record.as_ref().filter(|_| saved && !self.failing) {
                let shows = self.state(&surface);
                assert_eq!(shows.pending, 0, "{why}: nothing to send in the library");
                let kept = self.reads(record);
                assert_eq!(shows.working, kept, "{why}: the pane and the record");
            }
        }
        let Some(record) = record.filter(|_| !self.failing && !self.behind) else {
            return;
        };
        if !self.older {
            match state {
                Some(state) => self.check(&record, &state, why),
                None => self.check_last(&record, why),
            }
        }
        self.last = Some(record);
    }

    fn reads(&mut self, record: &Artifact) -> Value {
        let (kind, spec) = (record.kind.clone(), record.spec.clone());
        self.t().cx.update(|_, cx| probe::shown(&kind, &spec, cx))
    }

    /// `record` is what the conversation, which shows `state`, would show if
    /// it were opened now: it doesn't keep what is changed in a diagram.
    fn check(&mut self, record: &Artifact, state: &State, why: &str) {
        let kept = self.reads(record);
        let (shows, pending) = match state.kind == "diagram" {
            true => (&state.base, 0),
            false => (&state.working, state.pending),
        };
        assert_eq!(
            (&record.kind, record.version, &kept),
            (&state.kind, state.version, shows),
            "{why}: the record is what the conversation shows"
        );
        let unsent = (pending > 0).then_some(Unsent::Here);
        assert_eq!(record.unsent, unsent, "{why}: whether something isn't sent");
    }

    /// Nothing changed it since.
    fn check_last(&mut self, record: &Artifact, why: &str) {
        let Some(last) = self.last.clone() else {
            return;
        };
        let of = |it: &Artifact| (it.kind.clone(), it.version, it.unsent);
        assert_eq!(of(record), of(&last), "{why}: the record stays");
        let (now, then) = (self.reads(record), self.reads(&last));
        assert_eq!(now, then, "{why}: the record stays");
    }

    // ── What is done ────────────────────────────────────────────────────────

    /// What the record has to be from now on: what the conversation shows.
    fn note_last(&mut self) {
        let Some(live) = self.live().filter(|_| !self.older) else {
            self.last = None;
            return;
        };
        let state = self.state(&live);
        let diagram = state.kind == "diagram";
        let mut last = artifact(ID, &state.kind, "Plan", "pagos", 0);
        last.version = state.version;
        last.unsent = (state.pending > 0 && !diagram).then_some(Unsent::Here);
        last.spec = if diagram { state.base } else { state.working };
        self.last = Some(last);
    }

    /// The tab goes: its record is written with all it showed.
    fn note_going(&mut self) {
        if self.loaded {
            if !self.closed {
                self.note_last();
            }
            self.behind = self.failing;
        }
    }

    /// What is opened from the library takes no change.
    fn try_in_library(&mut self, dice: &mut Dice) {
        let pane = self.pane().map(|(pane, _)| pane);
        let drawn = pane.and_then(|pane| pane.read_with(&self.t().cx, |it, _| probe::of_pane(it)));
        let Some((surface, true)) = drawn else {
            return;
        };
        let state = self.state(&surface);
        if let Some(act) = a_change(&state.kind, &state.working, dice) {
            let done = self.t().cx.update(|_, cx| probe::act(&surface, &act, cx));
            assert!(!done, "changed in the library: {act:?}");
        }
    }

    fn asks(&mut self) -> bool {
        let t = self.t();
        t.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn close_pane(&mut self) {
        let Some((_, pane)) = self.pane() else {
            return;
        };
        let t = self.t();
        match pane {
            Some(pane) => t.ws.update_in(&mut t.cx, |ws, window, cx| {
                ws.reveal_pane(pane, window, cx);
                ws.close_pane(pane, window, cx)
            }),
            None => {
                // Its window is still on its way.
                self.park();
                let t = self.t();
                let own = t.ws.read_with(&t.cx, |ws, _| ws.libraries.apart[0].window);
                t.cx.update(|_, cx| crate::features::genui::close_window(own.unwrap(), cx));
                self.park();
            }
        }
        assert!(!self.asks(), "closing it asks");
        assert!(self.pane().is_none(), "it closes");
    }

    fn close_conversation(&mut self) {
        if self.session.is_none() {
            return;
        }
        self.note_going();
        (self.loaded, self.older) = (false, false);
        let session = self.session.take();
        let t = self.t();
        let pane = t.ws.read_with(&t.cx, |ws, _| {
            let mut panes = ws.panes.iter();
            let own = panes.find(|(_, pane)| pane.session == session);
            *own.unwrap().0
        });
        drop(session);
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx);
            ws.close_pane(pane, window, cx)
        });
        assert!(!self.asks(), "closing its tab asks");
    }

    /// The agent's new version is heard by the tab, if there is one.
    fn hear(&mut self) {
        let details = self.details();
        let Some(session) = self.session.clone() else {
            self.behind = true;
            return;
        };
        let t = self.t();
        session.update_in(&mut t.cx, |view, window, cx| {
            view.show_surface(details, window, cx)
        });
    }

    /// Whether the agent can go on: it is heard, or it is another program
    /// that does, now and then.
    fn agent_can(&self, dice: &mut Dice) -> bool {
        let heard = self.session.is_some();
        self.exists && !self.older && heard == self.loaded && (heard || dice.once_in(3))
    }

    /// Another life of the app on the same files.
    fn born_again(&mut self, dir: crate::TestDir, state: Option<String>) {
        self.seed = self.seed.wrapping_add(1);
        let (t, cx) = world(self.seed, dir);
        self.t = Some(t);
        self.lives.push(cx);
        self.session = None;
        (self.loaded, self.older) = (false, false);
        let Some(state) = state else { return };
        let t = self.t();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            let state: SavedState = serde_json::from_str(&state).unwrap();
            for (space, mut saved) in state.workspaces.into_iter().enumerate() {
                // Its agent starts when the walk says.
                saved.tabs.retain(|tab| {
                    let panes = tab.layout.leaves();
                    panes.iter().all(|pane| pane.kind == PaneKind::Surface)
                });
                for saved in saved.tabs {
                    let id = ws.alloc_id();
                    ws.spaces[space].tabs.push(Tab {
                        id,
                        pinned: false,
                        state: TabState::Unbuilt(saved),
                    });
                }
            }
            let last = ws.spaces[ws.current].tabs.len() - 1;
            ws.activate(last, window, cx);
        });
    }

    fn quit(&mut self, panes: bool) {
        let t = self.t();
        let state = t.ws.update(&mut t.cx, |ws, cx| {
            serde_json::to_string(&ws.snapshot(cx)).unwrap()
        });
        self.note_going();
        self.lives.last().unwrap().quit();
        let Test { dir, .. } = self.t.take().unwrap();
        self.born_again(dir, panes.then_some(state));
    }

    fn step(&mut self, step: Step) {
        let mut dice = Dice(step.r);
        let live = !self.older && self.live().is_some();
        match step.op {
            Op::OpenPane | Op::OpenWindow if self.in_library => {
                let place = match step.op {
                    Op::OpenWindow => Some(Where::Window),
                    _ if dice.once_in(2) => Some(Where::Pane),
                    _ => None,
                };
                self.say(format!("open from the library {place:?}"));
                if let Some(record) = self.record() {
                    let t = self.t();
                    t.ws.update_in(&mut t.cx, |ws, window, cx| {
                        ws.open_artifact(&record.key(), place, None, window, cx)
                    });
                }
                if dice.once_in(2) {
                    self.park();
                }
            }
            Op::ToPane if live => {
                self.say("the conversation's own tool: in a pane");
                let live = self.live().unwrap();
                self.t()
                    .cx
                    .update(|_, cx| live.emit(DiagramEvent::Pane, cx));
            }
            Op::ClosePane => {
                self.say("close the pane");
                self.close_pane();
            }
            Op::Edit => {
                let Some(surface) = self.live() else {
                    return self.try_in_library(&mut dice);
                };
                let state = self.state(&surface);
                let Some(act) = a_change(&state.kind, &state.working, &mut dice) else {
                    return;
                };
                self.say(format!("the user: {act:?}"));
                if self.closed {
                    // In older pages, on one that isn't there any more.
                    self.last = None;
                }
                self.t().cx.update(|_, cx| probe::act(&surface, &act, cx));
            }
            Op::Undo | Op::Discard => {
                let Some(surface) = self.live() else { return };
                self.say(format!("{:?}", step.op));
                self.t().cx.update(|_, cx| match step.op {
                    Op::Undo => probe::undo(&surface, cx),
                    _ => probe::discard(&surface, cx),
                });
            }
            Op::OpenConversation if self.session.is_none() && self.exists => {
                self.say("go to the conversation");
                let from = self.pane().and_then(|(_, pane)| pane);
                let t = self.t();
                let (file, folder) = (t.file("pagos"), t.folder());
                t.ws.update_in(&mut t.cx, |ws, window, cx| {
                    ws.go_to_conversation(file, folder, from, window, cx)
                });
                let session = t.ws.read_with(&t.cx, |ws, _| {
                    let mut panes = ws.panes.iter();
                    panes
                        .find(|(id, pane)| **id != t.agent && pane.session.is_some())
                        .and_then(|(_, pane)| pane.session.clone())
                });
                self.session = Some(session.expect("the conversation's tab"));
            }
            Op::Load if self.session.is_some() && !self.loaded => {
                let looks = dice.once_in(2);
                if looks {
                    self.look("before it is loaded");
                }
                self.say("the conversation is loaded");
                let session = self.session.clone().unwrap();
                let file = self.t().file("pagos");
                session.update(&mut self.t().cx, |view, cx| view.load_saved(file, cx));
                self.loaded = true;
                self.park();
                let known = looks && self.in_library && !self.behind && !self.failing;
                let record = self.last.clone().filter(|_| known);
                if let (Some(record), Some(live)) = (record, self.live()) {
                    // As the record had it, before it could follow.
                    let state = self.state(&live);
                    self.check(&record, &state, "as it is opened");
                }
                if self.behind {
                    self.last = None;
                }
                self.behind = self.failing;
            }
            Op::CloseConversation => {
                self.say("close the conversation's tab");
                self.close_conversation();
            }
            Op::Send | Op::SendAndClose | Op::SendRefused if live => {
                let surface = self.live().unwrap();
                let state = self.state(&surface);
                if state.pending == 0 {
                    return;
                }
                self.say(format!("{:?}", step.op));
                let next = self.version + 1;
                let answer = match step.op {
                    Op::SendRefused => Some(Err("busy".to_string())),
                    Op::Send => Some(Ok(next)),
                    _ => None,
                };
                self.t()
                    .cx
                    .update(|_, cx| probe::send(&surface, answer, cx));
                if step.op == Op::SendRefused {
                    return;
                }
                if step.op == Op::SendAndClose {
                    // Nobody heard whether it was taken.
                    self.close_conversation();
                }
                self.version = next;
                self.spec = state.working;
                self.show();
                self.hear();
            }
            Op::AgentGoesOn if !self.closed && self.agent_can(&mut dice) => {
                agents_hand(&self.kind.clone(), &mut self.spec, &mut dice);
                self.version += 1;
                self.say(format!("the agent shows version {}", self.version));
                self.show();
                self.hear();
            }
            Op::AgentCloses if !self.closed && self.agent_can(&mut dice) => {
                self.say("the agent closes it");
                if self.loaded {
                    self.note_last();
                }
                self.closed = true;
                self.version += 1;
                self.show();
                self.hear();
            }
            Op::AgentShowsAgain if self.closed && self.agent_can(&mut dice) => {
                self.say("the agent shows it again");
                self.closed = false;
                self.version += 1;
                self.show();
                self.hear();
            }
            Op::AgentChangesKind if !self.closed && live => {
                self.kind = dice.pick(&KINDS).to_string();
                self.say(format!("the agent shows it as a {}", self.kind));
                self.spec = first(&self.kind);
                self.version += 1;
                self.show();
                self.hear();
            }
            Op::Older if self.loaded => {
                // In a pane it would stay as it was, and only one of the two
                // walks may have it there.
                self.close_pane();
                let session = self.session.clone().unwrap();
                self.older = !self.older;
                let page = self.older.then(|| match dice.of(3) {
                    0 => json!({"id": "another", "version": 1, "kind": "checklist",
                        "title": "A", "spec": {"items": ["x"]}}),
                    _ => self.shown[0].clone(),
                });
                self.say(match &page {
                    Some(page) => format!("older pages, with {}", page["id"]),
                    None => "the live end again".into(),
                });
                session.update(&mut self.t().cx, |view, cx| view.read_older(page, cx));
            }
            Op::Delete if self.exists && self.session.is_none() => {
                self.look("before it is deleted");
                self.say("delete the conversation");
                self.exists = false;
                std::fs::remove_file(self.t().file("pagos")).unwrap();
            }
            Op::OtherWrites => {
                self.say("another copy of the app writes its conversation's changes");
                let t = self.t();
                std::fs::write(t.file("other"), "").unwrap();
                let path = t.data().join("genui-edits.json");
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let all: Value = serde_json::from_str(&text).unwrap_or_default();
                let mut all = all["sessions"].as_object().cloned().unwrap_or_default();
                let other = t.file("other").to_string_lossy().into_owned();
                all.insert(other, json!({"x": {"kind": "kanban"}}));
                all.retain(|file, _| Path::new(file).exists());
                std::fs::write(&path, json!({"sessions": all}).to_string()).unwrap();
            }
            Op::TakeOut if self.in_library && !self.failing => {
                // The list only offers what is written.
                self.park();
                let Some(record) = self.record() else { return };
                self.say("take it out of the library");
                let t = self.t();
                store::remove(&t.data(), &record.key()).unwrap();
                t.cx.update(|_, cx| store::changed(cx));
                self.in_library = false;
                self.last = None;
            }
            Op::Pin | Op::Keep if live && self.library && !self.failing => {
                self.say(format!("{:?}", step.op));
                let live = self.live().unwrap();
                let event = match step.op {
                    Op::Pin => DiagramEvent::Pin(true),
                    _ => DiagramEvent::Keep,
                };
                self.in_library = true;
                self.t().cx.update(|_, cx| live.emit(event, cx));
            }
            Op::Quit => {
                let panes = dice.once_in(2);
                self.say(format!("quit and open again, with its panes: {panes}"));
                self.quit(panes);
            }
            Op::Crash | Op::CrashNow if !self.failing => {
                if step.op == Op::Crash {
                    self.look("before it dies");
                }
                self.say(format!("the app dies: {:?}", step.op));
                let dir = crate::TestDir::new();
                let old = self.t().dir.0.clone();
                copy_all(&old, &dir.0);
                self.lives.last().unwrap().quit();
                let Test { dir: own, .. } = self.t.take().unwrap();
                // As it was when it died, whatever it wrote on its way out.
                std::fs::remove_dir_all(old.join("data")).unwrap();
                copy_all(&dir.0.join("data"), &old.join("data"));
                self.born_again(own, None);
                self.behind |= step.op == Op::CrashNow;
                let was = std::mem::replace(&mut self.in_library, false);
                self.in_library = self.record().is_some();
                self.owed |= was && !self.in_library;
            }
            Op::Fail if !self.failing => {
                self.say("the records can't be written");
                self.still();
                self.failing = true;
                self.shelves(false);
            }
            Op::Heal if self.failing => {
                self.say("they can again");
                self.shelves(true);
                self.failing = false;
                self.behind = true;
            }
            Op::Tick => {
                let ms = *dice.pick(&[0, 100, 350, 500]);
                self.say(format!("{ms} ms pass"));
                self.tick(ms);
                self.park();
            }
            Op::Look => {
                self.say("look");
                self.look("on the way");
            }
            _ => {}
        }
    }

    fn shelves(&mut self, on: bool) {
        let root = self.t().data().join("artifacts");
        for shelf in std::fs::read_dir(root).into_iter().flatten().flatten() {
            if shelf.path().is_dir() {
                allow(&shelf.path(), on);
            }
        }
    }

    /// The end: look from everywhere it can be looked at.
    fn end(&mut self) {
        self.step(Step { op: Op::Heal, r: 1 });
        self.say("the end");
        if self.older {
            self.step(Step {
                op: Op::Older,
                r: 1,
            });
        }
        self.look("at the end");
        self.close_conversation();
        self.look("at the end, with its tab closed");
        self.step(Step {
            op: Op::OpenPane,
            r: 1,
        });
        self.look("at the end, from the library");
        self.step(Step {
            op: Op::OpenConversation,
            r: 1,
        });
        // One whose dice look at it first.
        let r = (0..).find(|r| Dice(*r).once_in(2)).unwrap();
        self.step(Step { op: Op::Load, r });
        self.look("at the end, in its conversation");
        self.quit(true);
        self.look("at the end, once it quit");
    }
}

/// A walk that failed: why, and what was done.
type Failed = (String, Vec<String>);

/// Take `all`: what was seen of the conversation, and what was done.
fn go(seed: u64, all: &[Step], library: bool) -> Result<(Vec<Seen>, Vec<String>), Failed> {
    let mut walk = Walk::new(seed, library);
    let kind = walk.kind.clone();
    let done = catch_unwind(AssertUnwindSafe(|| {
        for step in all {
            walk.step(*step);
        }
        walk.end();
    }));
    let seen = std::mem::take(&mut walk.seen);
    let mut log = std::mem::take(&mut walk.log);
    log.insert(0, format!("a {kind}, with a library: {library}"));
    // Its windows go before their app.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if walk.failing {
            walk.shelves(true);
        }
        for life in &walk.lives {
            life.quit();
        }
    }));
    let _ = catch_unwind(AssertUnwindSafe(move || drop(walk)));
    match done {
        Ok(()) => Ok((seen, log)),
        Err(why) => {
            let text = why.downcast_ref::<String>().cloned();
            let text = text.or_else(|| why.downcast_ref::<&str>().map(|text| text.to_string()));
            Err((text.unwrap_or_default(), log))
        }
    }
}

/// The same steps without a library and with one.
fn take(seed: u64, all: &[Step]) -> Result<(), Failed> {
    let (without, _) = go(seed, all, false)?;
    let (with, log) = go(seed, all, true)?;
    let another = with.iter().zip(&without).position(|(a, b)| a != b);
    match another {
        Some(at) => Err((
            format!(
                "the conversation is another with a library, at look {at}:\n  with    {:?}\n  without {:?}",
                with[at], without[at]
            ),
            log,
        )),
        None if with.len() != without.len() => Err(("another number of looks".into(), log)),
        None => Ok(()),
    }
}

/// The fewest of `all` that fail.
fn cut(seed: u64, mut all: Vec<Step>) -> Vec<Step> {
    let mut size = all.len() / 2;
    while size > 0 {
        let mut at = 0;
        while at < all.len() {
            let mut fewer = all.clone();
            fewer.drain(at..(at + size).min(all.len()));
            match take(seed, &fewer) {
                Err(_) => all = fewer,
                Ok(()) => at += size,
            }
        }
        size /= 2;
    }
    all
}

fn number(name: &str, or: u64) -> u64 {
    let said = std::env::var(name).ok().and_then(|text| text.parse().ok());
    said.unwrap_or(or)
}

#[test]
fn a_library_changes_nothing_and_is_a_right_copy() {
    let (walks, long) = (number("GENUI_WALKS", 0), number("GENUI_STEPS", 45) as usize);
    let from = number("GENUI_SEED", SEEDS[0]);
    let most = number("GENUI_FAILURES", 1) as usize;
    let seeds: Vec<u64> = match walks {
        0 => SEEDS.to_vec(),
        walks => (0..walks)
            .map(|nth| from.wrapping_add(nth.wrapping_mul(1_000)))
            .collect(),
    };
    let next = Mutex::new(seeds.into_iter());
    let failures = Mutex::new(Vec::new());
    let walk = || {
        loop {
            let seed = next.lock().unwrap().next();
            let Some(seed) = seed.filter(|_| failures.lock().unwrap().len() < most) else {
                return;
            };
            let all = steps(seed, long);
            if let Err(failed) = take(seed, &all) {
                let fewest = cut(seed, all);
                let (why, log) = take(seed, &fewest).err().unwrap_or(failed);
                let told = format!("seed {seed}: {why}\n    {}", log.join("\n    "));
                failures.lock().unwrap().push(told);
            }
        }
    };
    // They mostly wait: each window asks how the music player is.
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(walk);
        }
    });
    let failures = failures.into_inner().unwrap();
    let told = failures.join("\n");
    assert!(failures.is_empty(), "{} failed:\n{told}", failures.len());
}
