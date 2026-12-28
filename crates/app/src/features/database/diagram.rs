//! The diagram of a database: its tables and how they point to each other,
//! only to look. It knows nothing of drivers: it takes a catalog and gives
//! back which table to open and what to keep ([`DiagramState`]).
//!
//! Here is the state and what the pointer and the keyboard do;
//! `diagram/render.rs` draws the screen, `diagram/paint.rs` what is on the
//! canvas, `diagram/details.rs` the panel at the side, `diagram/out.rs` takes
//! it out as an image or as text. Where everything goes is worked out in
//! [`gentle_core::db::graph`], off the UI thread; until it comes, the last one
//! stays.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

pub use gentle_core::db::graph::DiagramState;
use gentle_core::db::graph::layout::{
    HEADER, Layout, Placement, Rows, place, place_along, place_around,
};
use gentle_core::db::graph::{Graph, Hit, Place, Way, find};
use gentle_core::db::model::{Catalog, TableId};
use gentle_core::genui::layout::{Point as At, Rect};
use gentle_core::table_ask;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use crate::shared::canvas::{self, Canvas, OnCanvas, ZOOM_STEP};
use crate::shared::language;

mod details;
mod out;
mod paint;
mod render;
#[cfg(test)]
mod tests;

/// From this zoom on a card shows its columns; before, only its name. Under
/// it their letters, of less than 5 px, aren't read even on a Retina screen.
const DETAIL: f32 = 0.4;
/// From this one on they are read at ease: going to a table comes nearer
/// until then, and a card's name isn't made bigger than its columns.
const EASY: f32 = 0.6;
/// How near it comes to what has to be read.
const NEARER: f32 = 0.85;
/// How near (px) the pointer must be to a relation.
const NEAR: f32 = 6.;
/// The part of a card's header that folds it, from its right side.
const FOLD: f32 = 28.;

/// What the diagram asks of whoever holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum DiagramEvent {
    /// Show the rows of a table.
    Open(TableId),
    /// Something of what is kept changed.
    Changed(DiagramState),
}

/// What is chosen, or under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Table(usize),
    /// A table and one of its columns.
    Column(usize, usize),
    /// Of the graph's.
    Relation(usize),
}

impl Pick {
    fn table(self) -> Option<usize> {
        match self {
            Self::Table(table) | Self::Column(table, _) => Some(table),
            Self::Relation(_) => None,
        }
    }
}

/// Only some of the tables.
#[derive(Clone, Debug, PartialEq)]
enum Only {
    /// One and those at so many relations from it.
    Near { table: usize, steps: usize },
    /// The way between two; none when nothing joins them.
    Way {
        from: usize,
        to: usize,
        way: Option<Way>,
    },
}

/// What to do once everything is in its new place.
#[derive(Clone, Copy, Debug)]
enum Then {
    Stay,
    /// The table stays where it was on screen.
    Hold(usize),
    Fit,
    /// What the cards show is seen: all of them, or else this one, where it
    /// was or nearer.
    Read(Option<Pick>),
    Go(Pick),
}

/// A table that follows the pointer.
struct Drag {
    table: usize,
    /// The pointer from the table's corner.
    grab: At,
    from: Point<Pixels>,
    moved: bool,
}

/// What lights up: the rest goes dim.
#[derive(Debug, Default, PartialEq)]
struct Lit {
    tables: HashSet<usize>,
    relations: HashSet<usize>,
}

/// A line at the foot: what the last thing done came to.
#[derive(Clone, Debug, PartialEq)]
struct Said {
    text: String,
    failed: bool,
}

struct Search {
    window: WindowId,
    input: Entity<InputState>,
    _typed: Subscription,
}

type Placed = ((Vec<usize>, bool, Option<Only>), Arc<Placement>);

pub struct DiagramView {
    catalog: Arc<Catalog>,
    graph: Arc<Graph>,
    /// By table: whether it has more than its keys.
    foldable: Arc<Vec<bool>>,
    state: DiagramState,
    canvas: Canvas,
    focus: FocusHandle,
    laid: Option<Arc<Layout>>,
    /// Who stands beside whom, by which tables and whether they were whole.
    placed: Option<Placed>,
    working: Option<Task<()>>,
    then: Then,
    only: Option<Only>,
    /// The tables moved by hand while only some show.
    moved: HashMap<usize, At>,
    picked: Option<Pick>,
    hover: Option<Pick>,
    /// Where the pointer was over the canvas, from its corner.
    pointer: Point<Pixels>,
    drag: Option<Drag>,
    /// The table of the last press, for a second one.
    pressed: Option<usize>,
    /// The first of the two tables a way is asked between.
    way_from: Option<usize>,
    /// To take the view there once it is drawn, near enough to be read or as
    /// near as now; or to see it all.
    go: Option<(Pick, bool)>,
    fit: bool,
    /// Whether the panel was there in the last frame, which measured the
    /// canvas.
    beside: bool,
    /// The interface size it was drawn with last.
    rem: Pixels,
    search: Option<Search>,
    /// What the search found, and for which text.
    hits: Vec<Hit>,
    asked: String,
    /// The one of `hits` the arrows are on.
    at: usize,
    /// The list under the search shows.
    listing: bool,
    list: UniformListScrollHandle,
    schemas_open: bool,
    said: Option<Said>,
    exporting: Option<Task<()>>,
    texts: Rc<RefCell<paint::Texts>>,
}

impl EventEmitter<DiagramEvent> for DiagramView {}

impl OnCanvas for DiagramView {
    fn the_canvas(&mut self) -> Option<&mut Canvas> {
        Some(&mut self.canvas)
    }
}

impl Focusable for DiagramView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiagramView {
    pub fn new(catalog: Arc<Catalog>, saved: DiagramState, cx: &mut Context<Self>) -> Self {
        let graph = Arc::new(Graph::new(&catalog));
        let foldable = (0..catalog.tables.len()).map(|table| {
            let keys = graph.keys(&catalog, table);
            let mut fields = catalog.tables[table].fields.iter();
            fields.any(|field| !keys.contains(&field.name))
        });
        let mut view = Self {
            foldable: Arc::new(foldable.collect()),
            hits: find(&catalog, ""),
            asked: String::new(),
            graph,
            catalog,
            state: saved,
            canvas: Canvas::picture(),
            focus: cx.focus_handle(),
            laid: None,
            placed: None,
            working: None,
            then: Then::Stay,
            only: None,
            moved: HashMap::new(),
            picked: None,
            hover: None,
            pointer: Point::default(),
            drag: None,
            pressed: None,
            way_from: None,
            go: None,
            fit: false,
            beside: false,
            rem: px(16.),
            search: None,
            at: 0,
            listing: false,
            list: UniformListScrollHandle::new(),
            schemas_open: false,
            said: None,
            exporting: None,
            texts: Rc::default(),
        };
        view.lay_out(Then::Stay, cx);
        view
    }

    /// Choose a table and take the view to it.
    pub fn show(&mut self, table: &TableId, cx: &mut Context<Self>) {
        let found = self.catalog.tables.iter().position(|t| t.id == *table);
        if let Some(table) = found {
            self.go_to(Pick::Table(table), cx);
        }
    }

    // ── Where everything is ────────────────────────────────────────────────

    /// The tables of now, those of a hidden schema too: they keep their
    /// place, so nothing moves when one is hidden.
    fn shown(&self) -> Vec<usize> {
        match &self.only {
            None => (0..self.catalog.tables.len()).collect(),
            Some(Only::Near { table, steps }) => {
                let mut near = self.graph.neighbours(*table, *steps);
                near.sort_unstable();
                near
            }
            Some(Only::Way { from, to, way }) => match way {
                Some(way) => way.tables.clone(),
                None => vec![*from, *to],
            },
        }
    }

    /// Whether a table isn't drawn: some tables chosen by the user always
    /// are.
    fn is_hidden(&self, table: usize) -> bool {
        self.only.is_none() && {
            let schema = &self.catalog.tables[table].id.schema;
            self.state.hidden.contains(schema)
        }
    }

    fn is_whole(&self, table: usize) -> bool {
        let id = &self.catalog.tables[table].id;
        self.state.is_whole(&self.catalog, id)
    }

    fn places(&self) -> HashMap<usize, At> {
        if self.only.is_some() {
            return self.moved.clone();
        }
        let tables = self.catalog.tables.iter().enumerate();
        let known: HashMap<&TableId, usize> = tables.map(|(ix, t)| (&t.id, ix)).collect();
        let places = self.state.places.iter();
        places
            .filter_map(|p| Some((*known.get(&p.table)?, At { x: p.x, y: p.y })))
            .collect()
    }

    /// Work out where everything goes, off the UI thread.
    fn lay_out(&mut self, then: Then, cx: &mut Context<Self>) {
        self.then = then;
        let shown = self.shown();
        let all_whole = self.state.all_whole(&self.catalog);
        let whole: Vec<bool> = (0..self.catalog.tables.len())
            .map(|table| self.is_whole(table))
            .collect();
        let key = (shown, all_whole, self.only.clone());
        let known = self.placed.as_ref().filter(|(known, _)| *known == key);
        let known = known.map(|(_, placement)| placement.clone());
        let places = self.places();
        let (catalog, graph) = (self.catalog.clone(), self.graph.clone());
        let only = self.only.clone();
        self.working = Some(cx.spawn(async move |this, cx| {
            let made = cx.background_spawn(async move {
                // Decided as if none was turned: turning one moves no other
                // to another column.
                let placement = known.unwrap_or_else(|| {
                    let rows = Rows::new(&catalog, &graph, |_| key.1);
                    Arc::new(match &only {
                        Some(Only::Near { table, .. }) => {
                            place_around(&graph, *table, &key.0, &rows)
                        }
                        Some(Only::Way { .. }) => place_along(&key.0),
                        None => place(&graph, &key.0, &rows),
                    })
                });
                let rows = Rows::new(&catalog, &graph, |table| whole[table]);
                let layout = Layout::new(&graph, &placement, rows, &places);
                ((key, placement), layout)
            });
            let (placed, layout) = made.await;
            let _ = this.update(cx, |this, cx| {
                this.placed = Some(placed);
                this.working = None;
                this.arrive(layout, cx);
            });
        }));
        cx.notify();
    }

    fn arrive(&mut self, layout: Layout, cx: &mut Context<Self>) {
        let before = self.laid.replace(Arc::new(layout));
        match std::mem::replace(&mut self.then, Then::Stay) {
            Then::Stay => {}
            Then::Fit => self.fit = true,
            Then::Go(pick) => self.go = Some((pick, true)),
            Then::Hold(table) => self.hold(table, before.as_deref()),
            Then::Read(pick) => {
                let table = pick.and_then(Pick::table);
                let (Some(pick), Some(table)) = (pick, table) else {
                    self.fit = true;
                    return cx.notify();
                };
                let unit = f32::from(self.rem) / 16.;
                let whole = self.canvas.zoom_for(self.content().inflate(24.), self.rem);
                if reaches(whole.min(1.) * unit, DETAIL, unit) {
                    self.fit = true;
                    return cx.notify();
                }
                self.hold(table, before.as_deref());
                self.canvas.keep();
                let seen = self.canvas.visible(self.rem);
                let there = self.rect(table).is_some_and(|rect| rect.intersects(&seen));
                if !there || !self.detailed(self.rem) {
                    self.go = Some((pick, true));
                }
            }
        }
        cx.notify();
    }

    /// Where a table is, if it is laid out.
    fn rect(&self, table: usize) -> Option<Rect> {
        let laid = self.laid.as_ref()?;
        Some(laid.rects[laid.slot(table)?])
    }

    /// Leave a table where it was on screen in the layout of `before`.
    fn hold(&mut self, table: usize, before: Option<&Layout>) {
        let old = before.and_then(|laid| Some(laid.rects[laid.slot(table)?]));
        if let Some((old, new)) = old.zip(self.rect(table)) {
            let s = self.canvas.scale(self.rem);
            self.canvas.pan.x += (old.x - new.x) * s;
            self.canvas.pan.y += (old.y - new.y) * s;
        }
    }

    /// The table in the middle of the view, or the nearest to it.
    fn middle(&self) -> Option<usize> {
        let laid = self.laid.as_ref()?;
        let at = self.canvas.visible(self.rem).center();
        let far = |rect: &Rect| {
            let x = (rect.x - at.x).max(at.x - rect.right()).max(0.);
            let y = (rect.y - at.y).max(at.y - rect.bottom()).max(0.);
            x.hypot(y)
        };
        let tables = laid.tables.iter().zip(&laid.rects);
        let tables = tables.filter(|(table, _)| !self.is_hidden(**table));
        let nearest = tables.min_by(|(_, a), (_, b)| far(a).total_cmp(&far(b)));
        nearest.map(|(&table, _)| table)
    }

    /// Around everything drawn.
    fn content(&self) -> Rect {
        let Some(laid) = &self.laid else {
            return Rect::default();
        };
        if self.only.is_some() || self.state.hidden.is_empty() {
            return laid.bounds;
        }
        let tables = laid.tables.iter().zip(&laid.rects);
        let tables = tables.filter(|(table, _)| !self.is_hidden(**table));
        let boxes = laid.boxes.iter().filter(|(schema, _)| {
            let name = &self.graph.schemas[*schema];
            !self.state.hidden.contains(name)
        });
        let all = tables
            .map(|(_, rect)| *rect)
            .chain(boxes.map(|(_, rect)| *rect));
        all.reduce(|a, b| a.union(&b)).unwrap_or_default()
    }

    /// Whether the cards show their columns.
    fn detailed(&self, rem: Pixels) -> bool {
        reaches(self.canvas.scale(rem), DETAIL, f32::from(rem) / 16.)
    }

    // ── What is chosen ─────────────────────────────────────────────────────

    fn pick(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        if self.picked != pick {
            self.picked = pick;
            // Its details take some of the canvas: the view doesn't move for
            // that, unless they would leave it out of sight.
            self.canvas.keep();
            self.go = pick.map(|pick| (pick, false));
            cx.notify();
        }
    }

    /// Choose something and take the view to it, wherever it is.
    fn go_to(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.picked = Some(pick);
        self.canvas.keep();
        self.hover = None;
        self.listing = false;
        let tables = match pick {
            Pick::Relation(r) => {
                let r = &self.graph.relations[r];
                vec![r.from, r.to]
            }
            Pick::Table(table) | Pick::Column(table, _) => vec![table],
        };
        let mut again = false;
        if self.only.is_some() {
            let shown = self.shown();
            if tables.iter().any(|table| !shown.contains(table)) {
                self.only = None;
                self.moved.clear();
                again = true;
            }
        }
        for &table in &tables {
            if self.is_hidden(table) {
                let schema = self.catalog.tables[table].id.schema.clone();
                self.state.hidden.remove(&schema);
                self.changed(cx);
            }
        }
        // A column that isn't in sight: its table shows them all.
        if let Pick::Column(table, column) = pick {
            let slot = self.laid.as_ref().and_then(|laid| {
                let slot = laid.slot(table)?;
                Some(laid.row_rect(slot, column).is_some())
            });
            if slot != Some(true) && !self.is_whole(table) {
                self.turn(table);
                self.changed(cx);
                again = true;
            }
        }
        match again || self.working.is_some() {
            true => self.lay_out(Then::Go(pick), cx),
            false => self.go = Some((pick, true)),
        }
        cx.notify();
    }

    /// Take the view to what was asked for, now that it can be measured.
    fn arrive_at(&mut self, rem: Pixels, cx: &App) {
        if self.working.is_some() || f32::from(self.canvas.bounds.get().size.width) < 1. {
            return;
        }
        let (Some((pick, near)), Some(laid)) = (self.go.take(), &self.laid) else {
            return;
        };
        let rect = |table: usize| laid.slot(table).map(|slot| laid.rects[slot]);
        let part = match pick {
            Pick::Table(table) => rect(table),
            Pick::Column(table, column) => laid
                .slot(table)
                .and_then(|slot| laid.row_rect(slot, column))
                .or(rect(table)),
            Pick::Relation(r) => {
                let r = &self.graph.relations[r];
                rect(r.from).zip(rect(r.to)).map(|(a, b)| a.union(&b))
            }
        };
        let Some(part) = part else { return };
        let seen = self.canvas.visible(rem).inflate(-8.);
        let whole = seen.union(&part) == seen;
        let easy = reaches(self.canvas.scale(rem), EASY, f32::from(rem) / 16.);
        if whole && (!near || easy) {
            return;
        }
        let now = self.canvas.zoom;
        let part = part.inflate(48.);
        let zoom = match (pick, near) {
            (_, false) => now,
            // Both of its tables, however far.
            (Pick::Relation(_), _) => self.canvas.zoom_for(part, rem).min(1.),
            _ => now.max(NEARER),
        };
        self.canvas.show(part, zoom, rem, cx);
    }

    /// The table chosen, or the one of the column chosen.
    fn picked_table(&self) -> Option<usize> {
        self.picked.and_then(Pick::table)
    }

    fn open(&mut self, table: usize, cx: &mut Context<Self>) {
        cx.emit(DiagramEvent::Open(self.catalog.tables[table].id.clone()));
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiagramEvent::Changed(self.state.clone()));
        cx.notify();
    }

    /// What lights up: what is under the pointer, else what is chosen, with
    /// what it points to and what points to it.
    fn lit(&self) -> Option<Lit> {
        let pick = self.hover.or(self.picked)?;
        let mut lit = Lit::default();
        match pick {
            Pick::Relation(r) => {
                lit.relations.insert(r);
            }
            Pick::Table(table) => lit.relations.extend(&self.graph.of[table]),
            Pick::Column(table, column) => {
                let name = &self.catalog.tables[table].fields[column].name;
                let own = self.graph.of[table].iter().filter(|&&r| {
                    let r = &self.graph.relations[r];
                    let mut columns = r.columns.iter();
                    columns.any(|(from, to)| {
                        (r.from == table && from == name) || (r.to == table && to == name)
                    })
                });
                lit.relations.extend(own);
                // One that joins nothing: its table's.
                if lit.relations.is_empty() {
                    lit.relations.extend(&self.graph.of[table]);
                }
            }
        }
        lit.tables.extend(pick.table());
        for &r in &lit.relations {
            let r = &self.graph.relations[r];
            lit.tables.extend([r.from, r.to]);
        }
        Some(lit)
    }

    // ── Folds, schemas and places ──────────────────────────────────────────

    fn turn(&mut self, table: usize) {
        let id = self.catalog.tables[table].id.clone();
        if !self.state.turned.remove(&id) {
            self.state.turned.insert(id);
        }
    }

    /// Fold a table to its keys, or show all its columns.
    fn fold(&mut self, table: usize, cx: &mut Context<Self>) {
        self.turn(table);
        self.changed(cx);
        self.lay_out(Then::Hold(table), cx);
    }

    /// Every table shows its keys, or all its columns, and they are seen:
    /// around what is chosen, or what is in the middle.
    fn fold_all(&mut self, whole: bool, cx: &mut Context<Self>) {
        self.state.whole = Some(whole);
        self.state.turned.clear();
        self.changed(cx);
        let chosen = self.picked.map(|pick| match pick {
            Pick::Relation(r) => Pick::Table(self.graph.relations[r].from),
            pick => pick,
        });
        let around = chosen.or_else(|| self.middle().map(Pick::Table));
        self.lay_out(Then::Read(around), cx);
    }

    fn show_schema(&mut self, schema: usize, shown: bool, cx: &mut Context<Self>) {
        let name = self.graph.schemas[schema].clone();
        match shown {
            true => self.state.hidden.remove(&name),
            false => self.state.hidden.insert(name),
        };
        if self
            .picked_table()
            .is_some_and(|table| self.is_hidden(table))
        {
            self.picked = None;
        }
        self.hover = None;
        self.fit = true;
        self.changed(cx);
    }

    /// Leave every table where it goes by itself.
    fn tidy(&mut self, cx: &mut Context<Self>) {
        match self.only {
            Some(_) => self.moved.clear(),
            None => {
                self.state.places.clear();
                self.changed(cx);
            }
        }
        self.lay_out(Then::Fit, cx);
    }

    /// Whether some table was moved by hand.
    fn untidy(&self) -> bool {
        !self.places().is_empty()
    }

    /// Keep where a table was left.
    fn place(&mut self, table: usize, to: At, cx: &mut Context<Self>) {
        if self.only.is_some() {
            self.moved.insert(table, to);
            return;
        }
        let id = self.catalog.tables[table].id.clone();
        self.state.places.retain(|place| place.table != id);
        self.state.places.push(Place {
            table: id,
            x: to.x,
            y: to.y,
        });
        self.changed(cx);
    }

    // ── Only some of them ──────────────────────────────────────────────────

    fn only(&mut self, only: Option<Only>, cx: &mut Context<Self>) {
        self.only = only;
        self.way_from = None;
        self.moved.clear();
        self.hover = None;
        self.said = None;
        let left = self.shown();
        if self.picked_table().is_some_and(|t| !left.contains(&t)) {
            self.picked = None;
        }
        self.lay_out(Then::Fit, cx);
    }

    fn only_near(&mut self, table: usize, steps: usize, cx: &mut Context<Self>) {
        self.only(Some(Only::Near { table, steps }), cx);
    }

    /// The next table chosen is the other end of a way from this one.
    fn ask_way(&mut self, from: usize, cx: &mut Context<Self>) {
        self.way_from = Some(from);
        self.picked = Some(Pick::Table(from));
        cx.notify();
    }

    /// Choose a table, which may be the other end of a way.
    fn choose(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let other = pick.table().filter(|&to| self.way_from != Some(to));
        match (self.way_from, other) {
            (Some(from), Some(to)) => {
                let way = self.graph.way(from, to);
                self.picked = None;
                self.only(Some(Only::Way { from, to, way }), cx);
            }
            _ => self.pick(Some(pick), cx),
        }
    }

    // ── Search ─────────────────────────────────────────────────────────────

    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let here = window.window_handle().window_id();
        let known = self.search.take().filter(|field| field.window == here);
        let field = known.unwrap_or_else(|| {
            let hint = language::text(cx, "database.diagram.search");
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let _typed = cx.subscribe_in(
                &input,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    match event {
                        // It may come once the keyboard is elsewhere.
                        InputEvent::Change => {
                            this.look_for(&input.read(cx).value());
                            this.listing = this.is_searching(window, cx);
                        }
                        InputEvent::Focus => this.listing = true,
                        InputEvent::Blur => this.listing = false,
                        _ => return,
                    }
                    cx.notify();
                },
            );
            Search {
                window: here,
                input,
                _typed,
            }
        });
        self.search.insert(field).input.clone()
    }

    /// What the search finds now.
    fn look_for(&mut self, text: &str) {
        if self.asked != text {
            self.asked = text.to_string();
            self.hits = find(&self.catalog, text);
            self.at = 0;
            self.list.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key can come before the field says what was typed.
        if let Some(search) = &self.search {
            let text = search.input.read(cx).value();
            self.look_for(&text);
        }
        let last = self.hits.len().saturating_sub(1);
        match event.keystroke.key.as_str() {
            "down" => self.at = (self.at + 1).min(last),
            "up" => self.at = self.at.saturating_sub(1),
            "enter" => match self.hits.get(self.at).copied() {
                Some(hit) => self.find(hit, window, cx),
                None => return,
            },
            "escape" => self.leave_search(window, cx),
            _ => return,
        }
        self.list.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = false;
        window.focus(&self.focus, cx);
    }

    /// Go to what the search found.
    fn find(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_search(window, cx);
        // What was typed has been found: the field is for the next one.
        if let Some(search) = &self.search {
            let input = search.input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let pick = match hit.column {
            Some(column) => Pick::Column(hit.table, column),
            None => Pick::Table(hit.table),
        };
        match self.way_from {
            Some(_) => self.choose(pick, cx),
            None => self.go_to(pick, cx),
        }
    }

    // ── Pointer ────────────────────────────────────────────────────────────

    /// What is at a point of the window.
    fn under(&self, position: Point<Pixels>, rem: Pixels) -> Option<Pick> {
        let laid = self.laid.as_ref()?;
        let at = self.canvas.to_world(position, rem);
        if let Some(table) = laid.table_at(at).filter(|&table| !self.is_hidden(table)) {
            let row = laid.slot(table).filter(|_| self.detailed(rem));
            let row = row.and_then(|slot| laid.field_at(slot, at));
            return Some(match row {
                Some(column) => Pick::Column(table, column),
                None => Pick::Table(table),
            });
        }
        let line = laid.line_at(at, NEAR / self.canvas.scale(rem))?;
        let relation = laid.lines[line].relation;
        let r = &self.graph.relations[relation];
        let hidden = self.is_hidden(r.from) || self.is_hidden(r.to);
        (!hidden).then_some(Pick::Relation(relation))
    }

    /// Whether a point is where a card is folded.
    fn on_fold(&self, table: usize, position: Point<Pixels>, rem: Pixels) -> bool {
        let there = self.detailed(rem) && self.foldable[table];
        let Some(laid) = self.laid.as_ref().filter(|_| there) else {
            return false;
        };
        let at = self.canvas.to_world(position, rem);
        laid.slot(table).is_some_and(|slot| {
            let rect = laid.rects[slot];
            at.y < rect.y + HEADER && at.x > rect.right() - FOLD
        })
    }

    fn down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let rem = window.rem_size();
        cx.notify();
        if event.click_count > 1
            && let Some(table) = self.pressed
        {
            // The first press chose it, and may have moved the view.
            self.open(table, cx);
            return;
        }
        self.pressed = None;
        let Some(pick) = self.under(event.position, rem) else {
            self.canvas.start_pan(event.position);
            return;
        };
        let Some(table) = pick.table() else {
            self.pick(Some(pick), cx);
            return;
        };

        if self.on_fold(table, event.position, rem) {
            self.fold(table, cx);
            return;
        }
        let asked = self.way_from.is_some();
        self.pressed = (!asked).then_some(table);
        self.choose(pick, cx);
        let Some(laid) = self.laid.as_ref().filter(|_| !asked) else {
            return;
        };
        if let Some(slot) = laid.slot(table) {
            let at = self.canvas.to_world(event.position, rem);
            let rect = laid.rects[slot];
            self.drag = Some(Drag {
                table,
                grab: At {
                    x: at.x - rect.x,
                    y: at.y - rect.y,
                },
                from: event.position,
                moved: false,
            });
        }
    }

    fn moved_to(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rem = window.rem_size();
        if self.canvas.follow(event.position, rem) {
            self.hover = None;
            cx.notify();
            return;
        }
        let at = self.canvas.to_world(event.position, rem);
        if let Some(drag) = &mut self.drag {
            drag.moved |= canvas::moved(drag.from, event.position);
            if !drag.moved {
                return;
            }
            let to = At {
                x: (at.x - drag.grab.x).round(),
                y: (at.y - drag.grab.y).round(),
            };
            self.hover = None;
            if let Some(laid) = &mut self.laid {
                Arc::make_mut(laid).move_table(&self.graph, drag.table, to);
            }
            cx.notify();
            return;
        }
        let hover = self.under(event.position, rem);
        let origin = self.canvas.bounds.get().origin;
        if hover != self.hover {
            self.hover = hover;
            self.pointer = event.position - origin;
            cx.notify();
        }
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.canvas.release() == Some(false) {
            // A press on the background.
            self.pick(None, cx);
        }
        if let Some(drag) = self.drag.take().filter(|drag| drag.moved) {
            let rect = self.laid.as_ref().and_then(|laid| {
                let slot = laid.slot(drag.table)?;
                Some(laid.rects[slot])
            });
            if let Some(rect) = rect {
                let to = At {
                    x: rect.x,
                    y: rect.y,
                };
                self.place(drag.table, to, cx);
            }
        }
        cx.notify();
    }

    /// A mouse's wheel zooms and a trackpad moves the view, as in a map; with
    /// ⌘ or Ctrl both zoom.
    fn scrolled(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rem = window.rem_size();
        let delta = event.delta.pixel_delta(rem);
        let wheel = matches!(event.delta, ScrollDelta::Lines(_)) && !event.modifiers.shift;
        if wheel || event.modifiers.secondary(cx) {
            let factor = canvas::wheel_factor(delta);
            self.canvas.zoom_at(factor, event.position, rem);
        } else {
            self.canvas.pan_by(delta);
        }
        self.hover = None;
        cx.stop_propagation();
        cx.notify();
    }

    fn pinched(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let factor = 1. + event.delta;
        self.canvas
            .zoom_at(factor, event.position, window.rem_size());
        cx.stop_propagation();
        cx.notify();
    }

    // ── Keyboard ───────────────────────────────────────────────────────────

    /// With the keyboard on the canvas: the arrows go through the tables in
    /// the order of the search.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rem = window.rem_size();
        let keystroke = &event.keystroke;
        let held = &keystroke.modifiers;
        let find = match held.secondary(cx) {
            true => keystroke.key == "f",
            false => keystroke.key == "/" && !held.modified() && !self.is_searching(window, cx),
        };
        if find {
            self.focus_search(window, cx);
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) || held.control || held.alt || held.platform {
            return;
        }
        match keystroke.key.as_str() {
            "down" | "right" => self.step(1, cx),
            "up" | "left" => self.step(-1, cx),
            "home" => self.step(isize::MIN, cx),
            "end" => self.step(isize::MAX, cx),
            "enter" => match self.picked_table() {
                Some(table) => self.open(table, cx),
                None => return,
            },
            "space" => match self.picked {
                Some(pick) => self.go = Some((pick, true)),
                None => return,
            },
            "+" | "=" => self.canvas.zoom_center(ZOOM_STEP, rem, cx),
            "-" => self.canvas.zoom_center(1. / ZOOM_STEP, rem, cx),
            "0" => self.canvas.fit_animated(rem, cx),
            "escape" => {
                if !self.step_back(cx) {
                    return;
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn is_searching(&self, window: &Window, cx: &App) -> bool {
        let search = self.search.as_ref();
        search.is_some_and(|search| {
            let focus = search.input.read(cx).focus_handle(cx);
            focus.is_focused(window)
        })
    }

    /// `act`, and the keyboard back on the canvas: what was pressed may go.
    fn and_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        window.focus(&self.focus, cx);
        act(self, cx);
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.search_field(window, cx);
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.listing = true;
        cx.notify();
    }

    /// Leave the last thing begun; whether there was one.
    fn step_back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.way_from.take().is_some() {
        } else if self.picked.is_some() {
            self.picked = None;
        } else if self.only.is_some() {
            self.only(None, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// The tables in the order of the search, those that show.
    fn in_order(&self) -> Vec<usize> {
        let mut known = BTreeSet::new();
        let shown: HashSet<usize> = self.shown().into_iter().collect();
        let tables = self.hits.iter().map(|hit| hit.table);
        let tables = tables.filter(|&table| shown.contains(&table) && !self.is_hidden(table));
        tables.filter(|&table| known.insert(table)).collect()
    }

    /// So many tables on from the chosen one.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let order = self.in_order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let now = self.picked_table();
        let now = now.and_then(|table| order.iter().position(|&own| own == table));
        let next = match (now, by) {
            (_, isize::MIN) => 0,
            (_, isize::MAX) => last,
            (None, by) => {
                if by > 0 {
                    0
                } else {
                    last
                }
            }
            (Some(at), by) => at.saturating_add_signed(by).min(last),
        };
        self.go_to(Pick::Table(order[next]), cx);
    }
}

/// Whether `scale` is as near as the zoom `from`, for an interface of `unit`:
/// a small one has to come nearer, until its text can be read.
fn reaches(scale: f32, from: f32, unit: f32) -> bool {
    scale >= from * unit.max(1.)
}

/// The text of `key` with `values` in it.
fn say(cx: &App, key: &'static str, values: &[(&str, &str)]) -> String {
    table_ask::fill(&language::text(cx, key), values)
}

fn count(cx: &App, n: usize, one: &'static str, many: &'static str) -> String {
    table_ask::counted(n as u64, one, many, &|key| language::text(cx, key))
}
