//! The diagram drawn in a headless window over made-up catalogs, driven by
//! the pointer and the keys as a person would.

use std::sync::{Arc, Mutex};

use gentle_core::db::model::{
    Catalog, Engine, Field, ForeignKey, Index, TableId, TableInfo, TableKind,
};
use gentle_core::genui::layout::Rect;
use gentle_core::table_query::Kind;
// Not a glob, nor `super::*`: GPUI exports a `test` attribute that would
// shadow `#[test]`.
use gpui_kit::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};

use super::{DiagramEvent, DiagramState, DiagramView, Only, Pick};
use crate::shared::language;

/// The same made-up databases as the core's tests.
mod samples {
    use super::*;
    include!("../../../../../core/src/db/graph/samples.rs");
}
use samples::{collections, many, shop};

/// Eleven tables in two schemas, all of them related.
fn eleven() -> Catalog {
    let tables = [
        (
            "public",
            "clientes",
            "id! | nombre! | email! | pais | creado_at!",
        ),
        (
            "public",
            "direcciones",
            "id! | cliente_id! > clientes.id | calle! | ciudad",
        ),
        (
            "public",
            "categorias",
            "id! | nombre! | padre_id > categorias.id",
        ),
        (
            "public",
            "productos",
            "id! | categoria_id! > categorias.id | nombre! | price! | descripcion",
        ),
        (
            "public",
            "pedidos",
            "id! | cliente_id! > clientes.id | direccion_id > direcciones.id | estado! | creado_at!",
        ),
        (
            "public",
            "lineas",
            "pedido_id! > pedidos.id | producto_id! > productos.id | unidades! | price!",
        ),
        (
            "public",
            "resenas",
            "id! | cliente_id! > clientes.id | producto_id! > productos.id | texto",
        ),
        ("almacen", "almacenes", "id! | nombre! | ciudad"),
        (
            "almacen",
            "existencias",
            "almacen_id! > almacenes.id | producto_id! > public.productos.id | unidades!",
        ),
        (
            "almacen",
            "envios",
            "id! | pedido_id! > public.pedidos.id | almacen_id! > almacenes.id | enviado_at",
        ),
        (
            "almacen",
            "movimientos",
            "id! | almacen_id! > almacenes.id | producto_id! > public.productos.id | unidades! | hecho_at!",
        ),
    ];
    let tables = tables.map(|(schema, name, columns)| samples::table(schema, name, columns));
    samples::catalog(Engine::Postgres, tables.into())
}

struct Screen {
    catalog: Arc<Catalog>,
    view: Entity<DiagramView>,
    heard: Arc<Mutex<Vec<DiagramEvent>>>,
    cx: VisualTestContext,
}

fn opened(catalog: Catalog, cx: &mut TestAppContext) -> Screen {
    opened_with(catalog, DiagramState::default(), cx)
}

fn opened_with(catalog: Catalog, saved: DiagramState, cx: &mut TestAppContext) -> Screen {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::shared::themes::init(cx);
        cx.set_reduce_motion(true);
        language::use_for_test("es", cx);
    });
    let catalog = Arc::new(catalog);
    let own = catalog.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|cx| DiagramView::new(own, saved, cx))
        })
    });
    let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    let heard: Arc<Mutex<Vec<DiagramEvent>>> = Arc::default();
    let hears = heard.clone();
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&view.read(cx).focus.clone(), cx);
        cx.subscribe(&view, move |_, event: &DiagramEvent, _| {
            hears.lock().unwrap().push(event.clone())
        })
        .detach();
    });
    let mut screen = Screen {
        catalog,
        view,
        heard,
        cx,
    };
    screen.width(1100.);
    screen
}

/// A name that lives as long as the tests: `debug_bounds` asks for it.
fn name(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

impl Screen {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
        self.cx.run_until_parked();
    }

    fn width(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(800.)));
        self.settle();
    }

    fn zoom(&mut self, percent: u16) {
        self.cx
            .update(|_, cx| crate::shared::themes::set_interface_size(percent, cx));
        self.settle();
    }

    fn shows(&mut self, what: &str) -> bool {
        self.settle();
        self.cx.debug_bounds(name(what)).is_some()
    }

    fn at(&mut self, what: &str) -> Bounds<Pixels> {
        self.settle();
        let found = self.cx.debug_bounds(name(what));
        found.unwrap_or_else(|| panic!("{what} isn't drawn"))
    }

    fn click(&mut self, what: &str) {
        let at = self.at(what).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn types(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.settle();
    }

    fn see<R>(&mut self, look: impl FnOnce(&DiagramView) -> R) -> R {
        self.cx.update(|_, cx| look(self.view.read(cx)))
    }

    fn ix(&self, table: &str) -> usize {
        let tables = &self.catalog.tables;
        let found = tables.iter().position(|t| t.id.name == table);
        found.unwrap_or_else(|| panic!("no {table}"))
    }

    fn named(&self, table: Option<usize>) -> &str {
        table.map_or("", |table| &self.catalog.tables[table].id.name)
    }

    /// Where a table is in the window.
    fn card(&mut self, table: &str) -> Bounds<Pixels> {
        let ix = self.ix(table);
        self.settle();
        self.cx.update(|window, cx| {
            let view = self.view.read(cx);
            let laid = view.laid.as_ref().expect("laid out");
            let rect = laid.rects[laid.slot(ix).expect("shown")];
            on_window(view, rect, window.rem_size())
        })
    }

    /// Where a column of a table is.
    fn row(&mut self, table: &str, column: &str) -> Bounds<Pixels> {
        let ix = self.ix(table);
        let fields = &self.catalog.tables[ix].fields;
        let column = fields.iter().position(|f| f.name == column).unwrap();
        self.settle();
        self.cx.update(|window, cx| {
            let view = self.view.read(cx);
            let laid = view.laid.as_ref().expect("laid out");
            let slot = laid.slot(ix).expect("shown");
            let row = laid.row_rect(slot, column).expect("a row");
            on_window(view, row, window.rem_size())
        })
    }

    /// Press a table by its header.
    fn press(&mut self, table: &str) {
        let at = self.card(table).origin + point(px(6.), px(4.));
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    /// Press Keys or Columns.
    fn press_fold(&mut self, columns: bool) {
        let folds = self.at("db-diagram-folds");
        let x = match columns {
            true => folds.right() - px(12.),
            false => folds.left() + px(12.),
        };
        self.cx
            .simulate_click(point(x, folds.center().y), Modifiers::none());
        self.settle();
    }

    /// Which of the two looks pressed.
    fn pressed_fold(&mut self) -> Option<String> {
        self.settle();
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: serde_json::Value = serde_json::from_str(&tree.expect("a tree")).unwrap();
        let nodes = tree["nodes"].as_object().expect("nodes").values();
        let folds: Vec<_> = nodes
            .map(|node| &node["aria"])
            .filter(|aria| ["Claves", "Columnas"].contains(&aria["label"].as_str().unwrap_or("")))
            .collect();
        assert_eq!(folds.len(), 2);
        let on = folds.iter().find(|aria| aria["selected"] == true)?;
        on["label"].as_str().map(Into::into)
    }

    /// Whether a column of a table is drawn in sight, as the pointer finds it.
    fn finds(&mut self, table: &str, column: &str) -> bool {
        let row = self.row(table, column).center();
        let canvas = self.at("db-diagram-canvas");
        self.point_at(row);
        let own = self.ix(table);
        let hover = self.see(|view| view.hover);
        canvas.contains(&row) && matches!(hover, Some(Pick::Column(table, _)) if table == own)
    }

    /// See it all, with the middle of `table` in the middle.
    fn far_over(&mut self, table: &str) {
        self.keys("0");
        let by = self.at("db-diagram-canvas").center() - self.card(table).center();
        self.cx
            .update(|_, cx| self.view.update(cx, |view, _| view.canvas.pan_by(by)));
        self.settle();
    }

    fn double(&mut self, table: &str) {
        let position = self.card(table).origin + point(px(6.), px(4.));
        for click_count in [1, 2] {
            let button = MouseButton::Left;
            self.cx.simulate_event(MouseDownEvent {
                button,
                position,
                click_count,
                ..Default::default()
            });
            self.cx.simulate_event(MouseUpEvent {
                button,
                position,
                click_count,
                ..Default::default()
            });
        }
        self.settle();
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.settle();
    }

    fn drag(&mut self, from: Point<Pixels>, by: Point<Pixels>) {
        let button = MouseButton::Left;
        self.cx.simulate_mouse_down(from, button, Modifiers::none());
        for step in 1..=4 {
            let at = from + by * (step as f32 / 4.);
            self.cx
                .simulate_mouse_move(at, Some(button), Modifiers::none());
            self.cx.run_until_parked();
        }
        self.cx
            .simulate_mouse_up(from + by, button, Modifiers::none());
        self.settle();
    }

    /// What it asked of whoever holds it since the last time.
    fn heard(&mut self) -> Vec<DiagramEvent> {
        self.settle();
        std::mem::take(&mut self.heard.lock().unwrap())
    }

    /// The last state it asked to keep.
    fn kept(&mut self) -> DiagramState {
        let kept = self
            .heard()
            .into_iter()
            .rev()
            .find_map(|event| match event {
                DiagramEvent::Changed(state) => Some(state),
                DiagramEvent::Open(_) => None,
            });
        kept.expect("something to keep")
    }

    fn shown(&mut self) -> Vec<String> {
        let shown = self.see(|view| view.shown());
        let name = |table: usize| self.catalog.tables[table].id.name.clone();
        shown.into_iter().map(name).collect()
    }

    fn picked(&mut self) -> String {
        let picked = self.see(DiagramView::picked_table);
        self.named(picked).to_string()
    }
}

fn on_window(view: &DiagramView, rect: Rect, rem: Pixels) -> Bounds<Pixels> {
    let canvas = &view.canvas;
    let (x, y) = canvas.at(rect.x, rect.y, rem);
    let s = canvas.scale(rem);
    Bounds::new(
        canvas.bounds.get().origin + point(x, y),
        size(px(rect.w * s), px(rect.h * s)),
    )
}

// ── Canvas ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn it_is_seen_whole_at_first(cx: &mut TestAppContext) {
    let mut s = opened(many(300, 400, 1), cx);
    let canvas = s.at("db-diagram-canvas");
    let content = s.see(|view| view.content());
    let content =
        s.cx.update(|window, cx| on_window(s.view.read(cx), content, window.rem_size()));
    assert!(canvas.contains(&content.origin));
    assert!(canvas.contains(&content.bottom_right()));
    assert!(s.shows("db-diagram-count"));
}

#[gpui::test]
fn the_wheel_zooms_and_a_trackpad_moves_it(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let before = s.see(|view| (view.canvas.zoom, view.canvas.pan));
    let position = s.card("orders").center();
    let scroll = |s: &mut Screen, delta| {
        s.cx.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        s.settle();
    };
    scroll(&mut s, ScrollDelta::Pixels(point(px(30.), px(-20.))));
    let moved = s.see(|view| (view.canvas.zoom, view.canvas.pan));
    assert_eq!(moved.0, before.0);
    assert_eq!(moved.1, before.1 + point(30., -20.));
    let kept = s.card("orders").center();
    scroll(&mut s, ScrollDelta::Lines(point(0., 3.)));
    assert!(s.see(|view| view.canvas.zoom) > before.0);
    // Around the pointer.
    assert!(s.card("orders").contains(&kept));
    s.click("genui-canvas-fit");
    assert_eq!(s.see(|view| view.canvas.zoom), before.0);
    s.keys("+");
    assert!(s.see(|view| view.canvas.zoom) > before.0);
    s.keys("0");
    assert_eq!(s.see(|view| view.canvas.zoom), before.0);
    // The background moves it too.
    let corner = s.at("db-diagram-canvas").top_right() + point(px(-8.), px(8.));
    s.drag(corner, point(px(-40.), px(60.)));
    let pan = s.see(|view| view.canvas.pan);
    assert_eq!(pan, before.1 + point(-40., 60.));
}

#[gpui::test]
fn the_minimap_takes_the_view_there(cx: &mut TestAppContext) {
    let mut s = opened(many(300, 400, 1), cx);
    s.cx.update(|_, cx| s.view.update(cx, |view, _| view.canvas.zoom = 1.));
    let canvas = s.at("db-diagram-canvas");
    // Its bottom-right corner, 8 px in.
    let map = canvas.bottom_right() - point(px(8. + 84.), px(8. + 54.));
    s.cx.simulate_click(map, Modifiers::none());
    s.settle();
    let (seen, content) = s.see(|view| (view.canvas.visible(px(16.)), view.content()));
    assert!(content.contains(seen.center()), "{seen:?} {content:?}");
}

// ── Lighting up, choosing and opening ──────────────────────────────────────

#[gpui::test]
fn a_table_under_the_pointer_lights_up_its_neighbours(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    assert!(s.see(|view| view.lit()).is_none());
    let at = s.card("payments").origin + point(px(6.), px(4.));
    s.point_at(at);
    let lit = s.see(|view| view.lit()).expect("something lit");
    let mut names: Vec<&str> = lit.tables.iter().map(|&t| s.named(Some(t))).collect();
    names.sort_unstable();
    assert_eq!(names, ["invoices", "payments", "refunds"]);
    assert_eq!(lit.relations.len(), 2);
    let away = s.at("db-diagram-canvas").top_right() + point(px(-4.), px(4.));
    s.point_at(away);
    assert!(s.see(|view| view.lit()).is_none());
    // Chosen, it stays.
    s.press("payments");
    s.point_at(away);
    assert_eq!(s.see(|view| view.lit()), Some(lit));
}

#[gpui::test]
fn a_relation_says_its_columns_under_the_pointer(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let (orders, users) = (s.ix("orders"), s.ix("users"));
    let middle = |s: &mut Screen| {
        s.cx.update(|window, cx| {
            let view = s.view.read(cx);
            let laid = view.laid.as_ref().unwrap();
            let line = laid.lines.iter().find(|line| {
                let r = &view.graph.relations[line.relation];
                (r.from, r.to) == (orders, users)
            });
            let end = line.unwrap().points[0];
            let dir = line.unwrap().from_dir;
            let at = Rect {
                x: end.x + dir * 30.,
                y: end.y,
                w: 0.,
                h: 0.,
            };
            on_window(view, at, window.rem_size()).origin
        })
    };
    let at = middle(&mut s);
    s.point_at(at);
    assert!(s.shows("db-diagram-tip"));
    let said = s.cx.update(|_, cx| {
        let view = s.view.read(cx);
        let Some(Pick::Relation(r)) = view.hover else {
            panic!("no relation there");
        };
        view.relation_said(r, cx)
    });
    assert_eq!(said[0], "orders.user_id → users.id");
    assert_eq!(said[1], "Cada fila de users puede tener muchas de orders");
    // Pressed, its details.
    s.cx.simulate_click(at, Modifiers::none());
    assert!(s.shows("db-diagram-to-users") && s.shows("db-diagram-by-orders"));
}

#[gpui::test]
fn a_press_chooses_and_a_double_one_or_enter_opens(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let id = |name: &str| TableId {
        schema: "public".into(),
        name: name.into(),
    };
    s.press("orders");
    assert_eq!(s.picked(), "orders");
    assert!(s.shows("db-diagram-details"));
    assert_eq!(s.heard(), [], "only to look");
    s.keys("enter");
    assert_eq!(s.heard(), [DiagramEvent::Open(id("orders"))]);
    s.keys("escape");
    assert_eq!(s.picked(), "");
    s.double("users");
    assert_eq!(s.heard(), [DiagramEvent::Open(id("users"))]);
    s.click("db-diagram-open");
    assert_eq!(s.heard(), [DiagramEvent::Open(id("users"))]);
}

#[gpui::test]
fn the_details_go_from_table_to_table(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let orders = s.catalog.tables[s.ix("orders")].id.clone();
    s.cx.update(|_, cx| s.view.update(cx, |view, cx| view.show(&orders, cx)));
    assert!(s.shows("db-diagram-column-status"));
    // With its schema when it is another.
    assert!(s.shows("db-diagram-by-billing.invoices"));
    s.click("db-diagram-to-users");
    assert_eq!(s.picked(), "users");
    let (canvas, card) = (s.at("db-diagram-canvas"), s.card("users"));
    assert!(canvas.contains(&card.center()), "and the view with it");
    s.click("db-diagram-close");
    assert_eq!(s.picked(), "");
    assert!(!s.shows("db-diagram-details"));
}

// ── Search ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_search_goes_to_a_table_or_a_column(cx: &mut TestAppContext) {
    let mut s = opened(many(300, 400, 1), cx);
    let wanted = s.catalog.tables[s.ix("invoice_lines_13")].id.clone();
    s.press("report_3");
    s.keys("/");
    assert!(s.shows("db-diagram-list") && s.shows("db-diagram-hit-0"));
    s.types("invoice_lines_13");
    s.keys("enter");
    assert_eq!(s.picked(), wanted.name);
    assert!(!s.shows("db-diagram-list"));
    let left = s.see(|view| view.search.as_ref().map(|field| field.input.clone()));
    let left = left.map(|input| s.cx.read(|cx| input.read(cx).value().to_string()));
    assert_eq!(left.as_deref(), Some(""), "ready for the next one");
    let (canvas, card) = (s.at("db-diagram-canvas"), s.card(&wanted.name));
    assert!(canvas.contains(&card.origin) && canvas.contains(&card.bottom_right()));
    assert!(card.size.width > px(200.), "big enough to be read");
    let off = (card.center().x - canvas.center().x).abs();
    assert!(
        off < px(3.),
        "in the middle of what the panel leaves: {off}"
    );

    // A column that its table doesn't show, folded to its keys.
    s.keys("/");
    s.types("report_3.column_1");
    s.keys("enter");
    assert_eq!(s.picked(), "report_3");
    let column = s.see(|view| view.picked);
    assert!(matches!(column, Some(Pick::Column(..))), "{column:?}");
    let row = s.row("report_3", "column_1");
    assert!(s.at("db-diagram-canvas").contains(&row.center()));
}

/// Typed at once and with Enter: what was typed is what is found, and the
/// list doesn't come back.
#[gpui::test]
fn a_fast_search_goes_to_what_was_typed(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.cx.simulate_keystrokes("/ o r d e r s enter");
    s.settle();
    assert_eq!(s.picked(), "orders");
    assert!(!s.shows("db-diagram-list"));
}

#[gpui::test]
fn the_list_is_for_the_keyboard_and_for_who_doesnt_see(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.keys("/");
    s.types("order");
    s.keys("down down up enter");
    assert_eq!(s.picked(), "order_items", "the second one");
    // On the canvas the arrows go on in that order.
    s.keys("home");
    assert_eq!(s.picked(), "orders");
    s.keys("down");
    assert_eq!(s.picked(), "order_items");
    s.keys("/");
    s.types("no such thing");
    assert!(s.shows("db-diagram-found-none"));
    s.keys("escape");
    assert!(!s.shows("db-diagram-list"));
    // A press on the list too.
    s.keys("/");
    s.types("coupons");
    s.click("db-diagram-hit-0");
    assert_eq!(s.picked(), "coupons");
}

// ── Only some of them ──────────────────────────────────────────────────────

#[gpui::test]
fn only_one_and_its_neighbours_and_back(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.press("payments");
    s.click("db-diagram-near");
    assert_eq!(s.shown(), ["invoices", "payments", "refunds"]);
    assert!(s.shows("db-diagram-only"));
    let steps = s.at("db-diagram-steps");
    let two = point(steps.right() - px(12.), steps.center().y);
    s.cx.simulate_click(two, Modifiers::none());
    s.settle();
    assert_eq!(s.shown(), ["invoices", "payments", "refunds", "orders"]);
    // One that isn't there: back to all of them, and to it.
    s.keys("/");
    s.types("settings");
    s.keys("enter");
    assert_eq!(s.shown().len(), 25);
    assert_eq!(s.picked(), "settings");
    s.keys("0");
    s.press("payments");
    s.click("db-diagram-near");
    s.click("db-diagram-all");
    assert_eq!(s.shown().len(), 25);
    assert!(!s.shows("db-diagram-only"));
    assert_eq!(s.heard(), [], "nothing of it is kept");
}

#[gpui::test]
fn the_way_between_two_tables(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.press("refunds");
    s.click("db-diagram-way");
    assert!(s.shows("db-diagram-way-ask"));
    s.keys("0");
    s.press("users");
    assert_eq!(
        s.shown(),
        ["refunds", "payments", "invoices", "orders", "users"]
    );
    s.click("db-diagram-all");
    // The other one by the search, and nothing joins them.
    s.press("refunds");
    s.click("db-diagram-way");
    s.keys("/");
    s.types("settings");
    s.keys("enter");
    assert_eq!(s.shown(), ["refunds", "settings"]);
    let none = s.see(|view| matches!(view.only, Some(Only::Way { way: None, .. })));
    assert!(none);
    s.keys("escape");
    assert_eq!(s.shown().len(), 25);
    s.press("refunds");
    s.click("db-diagram-way");
    s.click("db-diagram-way-cancel");
    assert!(!s.shows("db-diagram-way-ask"));
}

// ── Folds, schemas, places ─────────────────────────────────────────────────

#[gpui::test]
fn one_folds_to_its_keys_or_all_do(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.press("orders");
    let before = s.card("orders");
    s.click("db-diagram-fold");
    let after = s.card("orders");
    assert!(after.size.height < before.size.height);
    // It stays under the hand.
    assert!((after.origin.y - before.origin.y).abs() < px(1.));
    let kept = s.kept();
    assert_eq!(kept.turned.len(), 1);
    let folds = s.at("db-diagram-folds");
    s.cx.simulate_click(
        point(folds.left() + px(12.), folds.center().y),
        Modifiers::none(),
    );
    let kept = s.kept();
    assert_eq!((kept.whole, kept.turned.len()), (Some(false), 0));
    let folded = s.see(|view| {
        view.laid
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .all(|r| r.fields.len() < 5)
    });
    assert!(folded);
    // By its header, once its columns can be read.
    s.cx.update(|_, cx| s.view.update(cx, |view, _| view.canvas.zoom = 1.));
    let card = s.card("users");
    s.cx.simulate_click(
        point(card.right() - px(14.), card.top() + px(16.)),
        Modifiers::none(),
    );
    assert_eq!(s.kept().turned.len(), 1);
}

/// As they are first seen in a pane, at half their size.
#[gpui::test]
fn a_few_tables_show_their_columns_at_first(cx: &mut TestAppContext) {
    let mut s = opened(eleven(), cx);
    s.width(780.);
    let zoom = s.see(|view| view.canvas.zoom);
    assert!((0.4..0.6).contains(&zoom), "{zoom}");
    assert!(s.finds("pedidos", "estado"));
    assert_eq!(s.pressed_fold().as_deref(), Some("Columnas"));
    // All of it still fits: it is seen whole.
    s.press_fold(false);
    assert_eq!(s.pressed_fold().as_deref(), Some("Claves"));
    assert!(s.finds("pedidos", "id"));
    s.press_fold(true);
    assert_eq!(s.see(|view| view.canvas.zoom), zoom);
    assert!(s.finds("pedidos", "estado"));
}

#[gpui::test]
fn asked_for_the_columns_are_always_shown(cx: &mut TestAppContext) {
    let mut s = opened(many(300, 400, 1), cx);
    for (columns, name) in [(true, "Columnas"), (false, "Claves")] {
        // From far none shows, and none looks pressed.
        s.far_over("report_3");
        assert!(!s.finds("report_3", "id"));
        assert_eq!(s.pressed_fold(), None, "{name}");
        // What was in the middle comes near.
        s.press_fold(columns);
        assert_eq!(s.pressed_fold().as_deref(), Some(name));
        assert!(s.finds("report_3", "id"), "{name}");
        // What is chosen goes before what is in the middle.
        let chosen = s.catalog.tables[s.ix("invoice_lines_13")].id.clone();
        s.cx.update(|_, cx| s.view.update(cx, |view, cx| view.show(&chosen, cx)));
        s.far_over("report_3");
        s.press_fold(columns);
        assert_eq!(s.pressed_fold().as_deref(), Some(name));
        assert!(s.finds("invoice_lines_13", "id"), "{name}");
        // Near enough already, it stays where it is.
        s.keys("- -");
        let near = |s: &mut Screen| {
            let zoom = s.see(|view| view.canvas.zoom);
            (s.card("invoice_lines_13").origin, zoom)
        };
        let before = near(&mut s);
        s.press_fold(!columns);
        s.press_fold(columns);
        let after = near(&mut s);
        assert_eq!(after.1, before.1);
        let off = after.0 - before.0;
        assert!(off.x.abs() < px(1.) && off.y.abs() < px(1.), "{off:?}");
        s.keys("escape");
    }
    // One of them the other way: neither is what all show.
    s.press("invoice_lines_13");
    s.click("db-diagram-fold");
    assert_eq!(s.pressed_fold(), None);
}

#[gpui::test]
fn a_schema_is_hidden_and_nothing_moves(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let rects = |s: &mut Screen| s.see(|view| view.laid.as_ref().unwrap().rects.clone());
    let before = rects(&mut s);
    s.click("db-diagram-schemas");
    let check = s.at("db-diagram-schema-billing");
    let check = point(check.left() + px(24.), check.center().y);
    s.cx.simulate_click(check, Modifiers::none());
    assert_eq!(s.kept().hidden, ["billing".to_string()].into());
    assert_eq!(rects(&mut s), before);
    let invoices = s.ix("invoices");
    assert!(s.see(|view| view.is_hidden(invoices)));
    s.keys("escape");
    // Going to one of its tables shows it again.
    s.keys("/");
    s.types("invoices");
    s.keys("enter");
    assert!(s.kept().hidden.is_empty());
}

#[gpui::test]
fn a_table_is_dragged_and_kept_there(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    let (orders, users) = (s.card("orders"), s.card("users"));
    let by = point(px(60.), px(45.));
    s.drag(orders.origin + point(px(6.), px(4.)), by);
    let moved = s.card("orders");
    assert!((moved.origin - orders.origin - by).x.abs() < px(2.));
    assert!((moved.origin - orders.origin - by).y.abs() < px(2.));
    assert_eq!(s.card("users"), users);
    let kept = s.kept();
    assert_eq!(kept.places.len(), 1);
    // Opened again with what was kept.
    let there = s.see(|view| view.laid.clone().unwrap());
    let mut again = opened_with(shop(), kept, cx);
    let laid = again.see(|view| view.laid.clone().unwrap());
    assert_eq!(laid.rects, there.rects);
    again.click("db-diagram-tidy");
    assert!(again.kept().places.is_empty());
    let laid = again.see(|view| view.laid.clone().unwrap());
    assert_ne!(laid.rects, there.rects);
}

// ── Out of the app ─────────────────────────────────────────────────────────

#[gpui::test]
fn the_image_is_saved_where_the_user_says(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("gs-db-diagram-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("shop.png");
    let mut s = opened(shop(), cx);
    s.cx.update(|_, cx| s.view.update(cx, |view, cx| view.save_image(cx)));
    let to = path.clone();
    s.cx.simulate_new_path_selection(move |_| Some(to));
    s.settle();
    let image = std::fs::read(&path).unwrap();
    assert_eq!(&image[..4], b"\x89PNG");
    let said = s.see(|view| view.said.clone()).expect("what it came to");
    assert!(
        said.text.starts_with("Guardada en ") && !said.failed,
        "{said:?}"
    );
    assert!(s.shows("db-diagram-said"));
    // Where it can't be.
    s.cx.update(|_, cx| s.view.update(cx, |view, cx| view.save_image(cx)));
    let nowhere = folder.join("no").join("shop.png");
    s.cx.simulate_new_path_selection(move |_| Some(nowhere));
    s.settle();
    assert!(s.see(|view| view.said.clone()).unwrap().failed);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn it_is_copied_as_mermaid(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.press("payments");
    s.click("db-diagram-near");
    s.cx.update(|_, cx| s.view.update(cx, |view, cx| view.copy_mermaid(cx)));
    let copied = s.cx.read_from_clipboard().and_then(|item| item.text());
    let copied = copied.expect("some text");
    assert!(copied.starts_with("erDiagram\n"));
    assert_eq!(copied.matches(" {\n").count(), 3, "what shows");
    let said = s.see(|view| view.said.clone()).unwrap();
    assert_eq!(said.text, "Copiado como Mermaid: 3 tablas");
}

// ── What it says of the database ───────────────────────────────────────────

#[gpui::test]
fn an_empty_database_one_without_relations_and_one_with_guesses(cx: &mut TestAppContext) {
    let mut s = opened(samples::catalog(Engine::Postgres, Vec::new()), cx);
    assert!(s.shows("db-diagram-empty") && !s.shows("db-diagram-canvas"));
    let mut s = opened(many(12, 0, 1), cx);
    assert!(s.shows("db-diagram-note") && s.shows("db-diagram-canvas"));
    let mut s = opened(shop(), cx);
    assert!(!s.shows("db-diagram-note"));
    let mut s = opened(collections(), cx);
    assert!(s.shows("db-diagram-note"));
    s.press("purchases");
    assert!(s.shows("db-diagram-to-customers"));
    // One whose fields aren't known says it.
    s.press("logs");
    assert!(s.shows("db-diagram-details"));
}

#[gpui::test]
fn everything_is_there_at_every_width_and_size(cx: &mut TestAppContext) {
    let mut s = opened(shop(), cx);
    s.press("orders");
    for percent in [80, 100, 150] {
        s.zoom(percent);
        for width in [1400., 1000., 720., 520., 320.] {
            // At 150 % the smallest pane is 480.
            if percent == 150 && width == 320. {
                continue;
            }
            s.width(width);
            for control in [
                "db-diagram-search",
                "db-diagram-folds",
                "db-diagram-schemas",
                "db-diagram-tidy",
                "db-diagram-export",
                "db-diagram-panel",
                "db-diagram-close",
                "db-diagram-count",
                "genui-canvas-fit",
            ] {
                let at = s.at(control);
                assert!(
                    at.left() >= px(0.) && at.right() <= px(width) && at.bottom() <= px(800.),
                    "{control} at {width} and {percent} %: {at:?}"
                );
            }
            let canvas = s.at("db-diagram-canvas").size;
            assert!(canvas.height > px(200.), "{width} {percent} %: {canvas:?}");
            assert!(canvas.width >= px(320.), "{width} {percent} %: {canvas:?}");
        }
    }
    // Under the canvas where there is no room beside it; Escape closes it.
    s.zoom(100);
    s.width(320.);
    let (panel, canvas) = (s.at("db-diagram-panel"), s.at("db-diagram-canvas"));
    assert!(panel.top() >= canvas.bottom());
    s.keys("escape");
    assert!(!s.shows("db-diagram-panel"));
}

// Apart: GPUI exports a `test` attribute that would shadow `#[test]`.
mod texts {
    use std::collections::BTreeSet;

    /// Its texts are asked for by functions of its own, which the check of the
    /// catalogs doesn't follow.
    #[test]
    fn every_text_it_asks_for_is_written_and_every_one_written_is_asked_for() {
        let sources = [
            include_str!("../diagram.rs"),
            include_str!("details.rs"),
            include_str!("out.rs"),
            include_str!("paint.rs"),
            include_str!("render.rs"),
        ];
        let mut asked = BTreeSet::new();
        for source in sources {
            let mut rest = source;
            while let Some(at) = rest.find("\"database.diagram.") {
                let key = &rest[at + 1..];
                let end = key.find('"').unwrap();
                asked.insert(key[..end].to_string());
                rest = &key[end + 1..];
            }
        }
        let written: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../core/locales/es.json")).unwrap();
        let written = written.as_object().unwrap().keys();
        let written: BTreeSet<String> = written
            .filter(|key| key.starts_with("database.diagram."))
            .cloned()
            .collect();
        assert_eq!(asked, written);
    }
}

/// How long a frame takes while the view is moved, in a release build:
/// `cargo test --release ... frames -- --ignored --nocapture`.
#[gpui::test]
#[ignore = "a measure, for a release build"]
fn frames_while_it_is_moved(cx: &mut TestAppContext) {
    let mut s = opened(many(300, 400, 1), cx);
    // At their tallest.
    s.press_fold(true);
    for (width, height, zoom) in [
        (1600., 800., 0.2),
        (1600., 800., 0.35),
        (1600., 800., 0.4),
        (1600., 800., 0.6),
        (1600., 800., 1.),
        // All of a big screen.
        (2560., 1400., 0.4),
    ] {
        s.cx.simulate_resize(size(px(width), px(height)));
        s.settle();
        s.cx.update(|_, cx| s.view.update(cx, |view, _| view.canvas.zoom = zoom));
        s.settle();
        let mut times = Vec::new();
        for _ in 0..120 {
            s.cx.update(|window, cx| {
                s.view.update(cx, |view, cx| {
                    view.canvas.pan_by(point(px(-3.), px(-2.)));
                    cx.notify();
                });
                let started = std::time::Instant::now();
                let _ = window.draw(cx);
                times.push(started.elapsed().as_secs_f64() * 1000.);
            });
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{width} px, zoom {zoom}: {:.2} ms, worst {:.2} ms",
            times[60], times[119]
        );
        if !cfg!(debug_assertions) {
            assert!(times[60] < 8., "{} ms", times[60]);
        }
    }
}
