use std::collections::HashMap;
use std::time::Instant;

use super::layout::{Layout, Placement, Rows, place, place_along, place_around};
use super::*;
use crate::db::model::{Engine, Field, ForeignKey, Index};
use crate::genui::layout::{Point, Rect};
use crate::table_query::Kind;

mod samples {
    use super::*;
    include!("samples.rs");
}
use samples::{catalog, collections, many, shop, table};

fn ix(catalog: &Catalog, name: &str) -> usize {
    let found = catalog.tables.iter().position(|t| t.id.name == name);
    found.unwrap_or_else(|| panic!("no {name}"))
}

fn names(catalog: &Catalog, tables: &[usize]) -> Vec<String> {
    let name = |&t: &usize| catalog.tables[t].id.name.clone();
    tables.iter().map(name).collect()
}

fn laid(catalog: &Catalog, whole: bool) -> (Graph, Layout) {
    laid_with(catalog, whole, &HashMap::new())
}

fn laid_with(catalog: &Catalog, whole: bool, places: &HashMap<usize, Point>) -> (Graph, Layout) {
    let graph = Graph::new(catalog);
    let only: Vec<usize> = (0..catalog.tables.len()).collect();
    let rows = Rows::new(catalog, &graph, |_| whole);
    let placement = place(&graph, &only, &rows);
    let layout = Layout::new(&graph, &placement, rows, places);
    (graph, layout)
}

// ── Relations ──────────────────────────────────────────────────────────────

#[test]
fn a_key_of_several_columns_is_one_relation() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let (lines, items) = (ix(&shop, "shipment_items"), ix(&shop, "order_items"));
    let between: Vec<&Relation> = graph
        .relations
        .iter()
        .filter(|r| r.from == lines && r.to == items)
        .collect();
    assert_eq!(between.len(), 1);
    let pair = |c: &str| (c.to_string(), c.to_string());
    assert_eq!(between[0].columns, [pair("order_id"), pair("line")]);
    assert!(between[0].many && !between[0].optional);
}

#[test]
fn who_has_one_and_who_has_many() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let of = |from: &str, to: &str| {
        let (from, to) = (ix(&shop, from), ix(&shop, to));
        let found = graph
            .relations
            .iter()
            .find(|r| (r.from, r.to) == (from, to));
        let r = found.expect("a relation");
        (r.many, r.optional)
    };
    assert_eq!(of("orders", "users"), (true, false));
    // Its key is the user's: one profile each.
    assert_eq!(of("profiles", "users"), (false, false));
    assert_eq!(of("brands", "countries"), (true, true));
    // Part of a key of two isn't unique by itself.
    assert_eq!(of("product_tags", "tags"), (true, false));
}

#[test]
fn a_unique_index_makes_it_one_each() {
    let mut tables = vec![
        table("", "users", "id!"),
        table("", "cards", "id! | user_id! > users.id"),
    ];
    let index = |unique| Index {
        name: "i".into(),
        columns: vec!["user_id".into()],
        unique,
    };
    tables[1].indexes = vec![index(false)];
    let many = |tables: &[TableInfo]| {
        Graph::new(&catalog(Engine::Sqlite, tables.to_vec())).relations[0].many
    };
    assert!(many(&tables));
    tables[1].indexes = vec![index(true)];
    assert!(!many(&tables));
}

#[test]
fn a_key_without_columns_or_in_another_case_finds_its_table() {
    let mut tables = vec![
        table("", "Users", "id!"),
        table(
            "",
            "orders",
            "id! | user_id > users.id | gone_id > nowhere.id",
        ),
    ];
    tables[1].foreign[0].to_columns.clear();
    let catalog = catalog(Engine::Sqlite, tables);
    let graph = Graph::new(&catalog);
    assert_eq!(graph.relations.len(), 1, "none to a table that isn't here");
    let r = &graph.relations[0];
    assert_eq!(names(&catalog, &[r.from, r.to]), ["orders", "Users"]);
    assert_eq!(r.columns, [("user_id".to_string(), "id".to_string())]);
}

#[test]
fn guesses_are_told_apart() {
    let graph = Graph::new(&collections());
    assert_eq!(graph.relations.len(), 2);
    assert!(graph.relations.iter().all(|r| r.guessed));
    assert!(Graph::new(&shop()).relations.iter().all(|r| !r.guessed));
}

// ── Neighbours, ways and parts ─────────────────────────────────────────────

#[test]
fn neighbours_at_one_and_two_steps() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let near = |table: &str, steps| names(&shop, &graph.neighbours(ix(&shop, table), steps));
    assert_eq!(near("payments", 0), ["payments"]);
    assert_eq!(near("payments", 1), ["payments", "invoices", "refunds"]);
    assert_eq!(
        near("payments", 2),
        ["payments", "invoices", "refunds", "orders"]
    );
    // One that points to itself is itself once.
    assert_eq!(near("categories", 1), ["categories", "products"]);
    assert_eq!(near("settings", 2), ["settings"]);
}

#[test]
fn the_shortest_way_between_two_tables() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let way = |a: &str, b: &str| graph.way(ix(&shop, a), ix(&shop, b));
    let found = way("refunds", "users").expect("a way");
    assert_eq!(
        names(&shop, &found.tables),
        ["refunds", "payments", "invoices", "orders", "users"]
    );
    for (pair, &relation) in found.tables.windows(2).zip(&found.relations) {
        assert_eq!(graph.relations[relation].other(pair[0]), pair[1]);
    }
    let back = way("users", "refunds").expect("a way back");
    assert_eq!(back.tables.len(), found.tables.len());
    assert_eq!(way("users", "settings"), None);
    let alone = way("users", "users").expect("itself");
    assert_eq!((alone.tables.len(), alone.relations.len()), (1, 0));
}

#[test]
fn of_two_ways_as_short_the_one_said_by_the_database() {
    let mut tables = vec![
        table("", "a", "id! | b_id > b.id | c_id > c.id"),
        table("", "b", "id! | d_id > d.id"),
        table("", "c", "id! | d_id > d.id"),
        table("", "d", "id!"),
    ];
    tables[0].foreign[0].guessed = true;
    let catalog = catalog(Engine::Sqlite, tables);
    let way = Graph::new(&catalog).way(0, 3).unwrap();
    assert_eq!(names(&catalog, &way.tables), ["a", "c", "d"]);
}

#[test]
fn schemas_and_parts() {
    let shop = shop();
    let graph = Graph::new(&shop);
    assert_eq!(graph.schemas, ["billing", "public"]);
    let schema = |table: &str| graph.schemas[graph.schema[ix(&shop, table)]].as_str();
    assert_eq!((schema("rates"), schema("users")), ("billing", "public"));
    let all: Vec<usize> = (0..shop.tables.len()).collect();
    let parts = graph.parts(&all);
    let sizes: Vec<usize> = parts.iter().map(Vec::len).collect();
    assert_eq!(sizes, [22, 1, 1, 1]);
    let alone: Vec<usize> = parts[1..].concat();
    assert_eq!(names(&shop, &alone), ["rates", "migrations", "settings"]);
    // Only through the tables asked for.
    let some = [ix(&shop, "refunds"), ix(&shop, "invoices")];
    assert_eq!(graph.parts(&some).len(), 2);
}

// ── Search ─────────────────────────────────────────────────────────────────

#[test]
fn a_search_finds_tables_and_then_columns() {
    let shop = shop();
    let said = |query: &str| -> Vec<String> {
        let say = |hit: &Hit| {
            let table = &shop.tables[hit.table];
            match hit.column {
                Some(column) => format!("{}.{}", table.id.name, table.fields[column].name),
                None => table.id.name.clone(),
            }
        };
        find(&shop, query).iter().map(say).collect()
    };
    assert_eq!(said("").len(), 25);
    assert_eq!(said("ORDER")[..2], ["orders", "order_items"]);
    assert_eq!(said("sku"), ["variants.sku"]);
    assert_eq!(said("orders.status"), ["orders.status"]);
    assert_eq!(said("billing.pay"), ["payments"]);
    assert_eq!(said("nothing like this").len(), 0);
    let user = said("user");
    assert_eq!(user[0], "users");
    assert!(user.contains(&"orders.user_id".to_string()));
}

// ── Where everything goes ──────────────────────────────────────────────────

fn overlaps(layout: &Layout) -> usize {
    let rects = &layout.rects;
    let mut count = 0;
    for (i, a) in rects.iter().enumerate() {
        count += rects[i + 1..].iter().filter(|b| a.intersects(b)).count();
    }
    count
}

/// How many times a relation goes over a table, of those not moved by hand.
fn crossed(layout: &Layout) -> usize {
    let mut count = 0;
    for line in &layout.lines {
        for pair in line.points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let run = Rect {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                w: (a.x - b.x).abs(),
                h: (a.y - b.y).abs(),
            };
            let over = |rect: &&Rect| rect.inflate(-1.).intersects(&run.inflate(0.1));
            count += layout.rects.iter().filter(over).count();
        }
    }
    count
}

#[test]
fn nothing_goes_over_another_thing() {
    for (what, catalog) in [
        ("shop", shop()),
        ("300", many(300, 400, 1)),
        ("300 in 5", many(300, 400, 5)),
        ("collections", collections()),
    ] {
        for whole in [true, false] {
            let (graph, layout) = laid(&catalog, whole);
            assert_eq!(layout.rects.len(), catalog.tables.len(), "{what}");
            assert_eq!(layout.lines.len(), graph.relations.len(), "{what}");
            assert_eq!(overlaps(&layout), 0, "{what} {whole}: tables");
            assert_eq!(crossed(&layout), 0, "{what} {whole}: relations");
            for rect in &layout.rects {
                let corner = Point {
                    x: rect.right(),
                    y: rect.bottom(),
                };
                assert!(layout.bounds.contains(corner), "{what}");
            }
        }
    }
}

#[test]
fn a_relation_goes_from_its_column_to_the_other() {
    let shop = shop();
    let (graph, layout) = laid(&shop, true);
    assert!(!layout.lines.is_empty());
    for line in &layout.lines {
        let r = &graph.relations[line.relation];
        for (table, column, p, dir) in [
            (r.from, &r.columns[0].0, line.points[0], line.from_dir),
            (
                r.to,
                &r.columns[0].1,
                line.points[line.points.len() - 1],
                line.to_dir,
            ),
        ] {
            let info = &shop.tables[table];
            let field = info.fields.iter().position(|f| f.name == *column).unwrap();
            let slot = layout.slot(table).unwrap();
            let rect = layout.rects[slot];
            let row = layout.row_rect(slot, field).unwrap();
            assert!(
                p.y > row.y && p.y < row.bottom(),
                "{} {column}",
                info.id.name
            );
            let side = if dir > 0. { rect.right() } else { rect.x };
            assert_eq!(p.x, side, "{} {column}", info.id.name);
        }
        // Along the axes, always.
        for pair in line.points.windows(2) {
            let (dx, dy) = (pair[0].x - pair[1].x, pair[0].y - pair[1].y);
            assert!(dx.abs() < 0.01 || dy.abs() < 0.01, "{:?}", line.points);
        }
    }
}

#[test]
fn where_several_arrive_one_mark_is_drawn() {
    let shop = shop();
    let (graph, layout) = laid(&shop, true);
    let countries = ix(&shop, "countries");
    let there = |line: &&layout::Line| graph.relations[line.relation].to == countries;
    let mut marks: HashMap<String, BTreeSet<bool>> = HashMap::new();
    for line in layout.lines.iter().filter(there) {
        let end = format!("{:?}", line.points.last());
        marks.entry(end).or_default().insert(line.optional);
    }
    assert!(!marks.is_empty());
    assert!(marks.values().all(|marks| marks.len() == 1), "{marks:?}");
}

/// A key that points somewhere and is pointed to: its marks go apart.
#[test]
fn what_leaves_a_column_and_what_arrives_go_apart() {
    for whole in [true, false] {
        let (_, layout) = laid(&shop(), whole);
        for a in &layout.lines {
            for b in &layout.lines {
                let (from, to) = (a.points[0], b.points[b.points.len() - 1]);
                let same_side = from.x == to.x && a.from_dir == b.to_dir;
                assert!(!same_side || (from.y - to.y).abs() > 12., "{from:?} {to:?}");
            }
        }
    }
}

/// Two relations to different columns never run one over the other.
#[test]
fn lines_can_be_followed() {
    for catalog in [shop(), many(300, 400, 1)] {
        let (graph, layout) = laid(&catalog, false);
        let mut runs: Vec<(bool, f32, f32, f32, usize)> = Vec::new();
        for line in &layout.lines {
            let to = graph.relations[line.relation].to;
            for pair in line.points.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let upright = (a.x - b.x).abs() < 0.01;
                let (at, lo, hi) = if upright {
                    (a.x, a.y.min(b.y), a.y.max(b.y))
                } else {
                    (a.y, a.x.min(b.x), a.x.max(b.x))
                };
                runs.push((upright, at, lo, hi, to));
            }
        }
        assert!(runs.len() > 50);
        let mut over = 0;
        for (i, a) in runs.iter().enumerate() {
            over += runs[i + 1..]
                .iter()
                .filter(|b| a.0 == b.0 && a.4 != b.4 && (a.1 - b.1).abs() < 1.5)
                .filter(|b| a.3.min(b.3) - a.2.max(b.2) > 4.)
                .count();
        }
        // Of all of them, a few may in the tightest places.
        assert!(over * 50 <= runs.len(), "{over} of {}", runs.len());
    }
}

#[test]
fn schemas_go_apart_and_those_alone_in_a_grid() {
    let catalog = many(300, 400, 5);
    let (graph, layout) = laid(&catalog, false);
    assert_eq!(layout.boxes.len(), 5);
    for (i, (schema, rect)) in layout.boxes.iter().enumerate() {
        for (_, other) in &layout.boxes[i + 1..] {
            assert!(!rect.intersects(other));
        }
        for (slot, &table) in layout.tables.iter().enumerate() {
            let inside = rect.contains(layout.rects[slot].center());
            assert_eq!(inside, graph.schema[table] == *schema);
        }
    }
    // One alone has no box.
    assert!(laid(&many(30, 20, 1), true).1.boxes.is_empty());
    // Thirty alone: several across, never a long row.
    let alone = many(30, 0, 1);
    let (_, layout) = laid(&alone, false);
    let columns: BTreeSet<i32> = layout.rects.iter().map(|r| r.x as i32).collect();
    assert!((3..=12).contains(&columns.len()), "{columns:?}");
}

/// It is seen whole on a screen: neither a strip nor a tower.
#[test]
fn it_has_the_shape_of_a_screen() {
    for (catalog, whole) in [
        (shop(), true),
        (many(300, 400, 1), false),
        (many(300, 400, 5), false),
        (many(1000, 1400, 1), false),
    ] {
        let (_, layout) = laid(&catalog, whole);
        let shape = layout.bounds.w / layout.bounds.h;
        let cards: f32 = layout.rects.iter().map(|r| r.w * r.h).sum();
        let full = cards / (layout.bounds.w * layout.bounds.h);
        assert!((0.6..=3.).contains(&shape), "{shape}");
        assert!(full > 0.15, "{full} of it is tables");
    }
}

#[test]
fn the_same_catalog_gives_the_same_diagram() {
    let catalog = many(300, 400, 3);
    let (_, one) = laid(&catalog, false);
    let (_, two) = laid(&catalog, false);
    assert_eq!(one, two);
}

#[test]
fn a_table_moved_by_hand_moves_no_other() {
    let shop = shop();
    let (_, before) = laid(&shop, true);
    let orders = ix(&shop, "orders");
    assert!(before.slot(orders).is_some());
    let to = Point { x: -500., y: 40. };
    let places = HashMap::from([(orders, to)]);
    let (graph, after) = laid_with(&shop, true, &places);
    for (slot, &table) in before.tables.iter().enumerate() {
        let now = after.rects[after.slot(table).unwrap()];
        if table == orders {
            assert_eq!((now.x, now.y), (to.x, to.y));
        } else {
            assert_eq!(now, before.rects[slot]);
        }
    }
    // Its relations go with it, the rest stay.
    for (a, b) in before.lines.iter().zip(&after.lines) {
        let r = &graph.relations[a.relation];
        assert_eq!(a.points == b.points, r.from != orders && r.to != orders);
    }
    // The same while it is dragged.
    let mut dragged = before.clone();
    dragged.move_table(&graph, orders, to);
    assert_eq!(dragged.rects, after.rects);
    assert_eq!(dragged.lines, after.lines);
    assert_eq!(dragged.bounds, after.bounds);
}

#[test]
fn folding_one_leaves_the_columns_as_they_were() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let only: Vec<usize> = (0..shop.tables.len()).collect();
    let rows = Rows::new(&shop, &graph, |_| true);
    let placement: Placement = place(&graph, &only, &rows);
    let whole = Layout::new(&graph, &placement, rows, &HashMap::new());
    let products = ix(&shop, "products");
    let rows = Rows::new(&shop, &graph, |table| table != products);
    let folded = Layout::new(&graph, &placement, rows, &HashMap::new());
    let slot = whole.slot(products).unwrap();
    assert!(folded.rects[slot].h < whole.rects[slot].h);
    assert_eq!(overlaps(&folded), 0);
    // Its keys, and how many more it has.
    let shown = &folded.rows[slot];
    let fields = &shop.tables[products].fields;
    let shown_names: Vec<&str> = shown
        .fields
        .iter()
        .map(|&f| fields[f].name.as_str())
        .collect();
    assert_eq!(shown_names, ["id", "category_id", "brand_id"]);
    assert_eq!(shown.more, 4);
    assert_eq!(whole.rows[slot].more, 0);
}

#[test]
fn only_some_tables_have_only_their_relations() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let near = graph.neighbours(ix(&shop, "payments"), 1);
    let rows = Rows::new(&shop, &graph, |_| true);
    let placement = place(&graph, &near, &rows);
    let layout = Layout::new(&graph, &placement, rows, &HashMap::new());
    assert_eq!(layout.tables.len(), 3);
    assert_eq!(layout.lines.len(), 2);
    assert_eq!(layout.slot(ix(&shop, "users")), None);
}

#[test]
fn a_table_goes_in_the_middle_of_its_neighbours() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let orders = ix(&shop, "orders");
    for steps in [1, 2] {
        let near = graph.neighbours(orders, steps);
        let rows = Rows::new(&shop, &graph, |_| true);
        let placement = place_around(&graph, orders, &near, &rows);
        let layout = Layout::new(&graph, &placement, rows, &HashMap::new());
        assert_eq!(layout.tables.len(), near.len());
        assert_eq!((overlaps(&layout), crossed(&layout)), (0, 0));
        assert!(layout.boxes.is_empty());
        let x = |name: &str| layout.rects[layout.slot(ix(&shop, name)).unwrap()].x;
        assert!(x("users") < x("orders") && x("orders") < x("invoices"));
        if steps == 2 {
            assert!(x("countries") < x("users") && x("invoices") < x("payments"));
        }
    }
    // One with many neighbours isn't a tower.
    let star: String = "id!".into();
    let mut tables = vec![table("", "hub", &star)];
    let leaves = (0..60).map(|i| table("", &format!("leaf_{i}"), "id! | hub_id! > hub.id"));
    tables.extend(leaves);
    let star = catalog(Engine::Sqlite, tables);
    let graph = Graph::new(&star);
    let hub = ix(&star, "hub");
    let rows = Rows::new(&star, &graph, |_| true);
    let placement = place_around(&graph, hub, &graph.neighbours(hub, 1), &rows);
    let layout = Layout::new(&graph, &placement, rows, &HashMap::new());
    assert!(
        layout.bounds.h < layout.bounds.w * 1.5,
        "{:?}",
        layout.bounds
    );
    assert_eq!((overlaps(&layout), crossed(&layout)), (0, 0));
}

#[test]
fn a_way_goes_from_left_to_right() {
    let shop = shop();
    let graph = Graph::new(&shop);
    let way = graph.way(ix(&shop, "refunds"), ix(&shop, "users")).unwrap();
    let rows = Rows::new(&shop, &graph, |_| false);
    let layout = Layout::new(&graph, &place_along(&way.tables), rows, &HashMap::new());
    assert_eq!(layout.tables, way.tables);
    assert!(layout.rects.windows(2).all(|two| two[0].right() < two[1].x));
}

#[test]
fn what_is_under_the_pointer() {
    let shop = shop();
    let (graph, layout) = laid(&shop, true);
    let orders = ix(&shop, "orders");
    let slot = layout.slot(orders).unwrap();
    let rect = layout.rects[slot];
    let header = Point {
        x: rect.x + 20.,
        y: rect.y + 10.,
    };
    assert_eq!(layout.table_at(header), Some(orders));
    assert_eq!(layout.field_at(slot, header), None);
    let row = layout.row_rect(slot, 4).unwrap().center();
    assert_eq!(layout.field_at(slot, row), Some(4));
    let line = &layout.lines[0];
    let middle = Point {
        x: (line.points[0].x + line.points[1].x) / 2.,
        y: line.points[0].y + 2.,
    };
    let found = layout.line_at(middle, 4.).expect("a relation");
    let r = &graph.relations[layout.lines[found].relation];
    let same = &graph.relations[line.relation];
    assert_eq!((r.from, r.to), (same.from, same.to));
    assert_eq!(layout.line_at(Point { x: -9e4, y: 0. }, 4.), None);
}

#[test]
fn a_database_without_tables() {
    let empty = catalog(Engine::Postgres, Vec::new());
    let (graph, layout) = laid(&empty, true);
    assert!(graph.relations.is_empty() && layout.rects.is_empty());
    assert_eq!(layout.bounds, Rect::default());
}

/// The time said in the task, in a release build: a test build says it too,
/// with room for being slower.
#[test]
fn three_hundred_tables_are_laid_out_at_once() {
    let times = if cfg!(debug_assertions) { 40 } else { 1 };
    for (count, relations, limit) in [(300, 400, 200), (1000, 1400, 2000)] {
        let catalog = many(count, relations, 1);
        let started = Instant::now();
        laid(&catalog, false);
        let took = started.elapsed().as_millis();
        println!("{count} tables, {relations} relations: {took} ms");
        assert!(took < limit * times, "{count} tables took {took} ms");
    }
}

// ── What is kept, the picture and the text ─────────────────────────────────

#[test]
fn what_is_kept_goes_by_the_tables_names() {
    let shop = shop();
    let orders = shop.tables[ix(&shop, "orders")].id.clone();
    let mut state = DiagramState::default();
    assert!(state.is_whole(&shop, &orders), "few tables are whole");
    assert!(!state.is_whole(&many(300, 0, 1), &orders));
    state.turned.insert(orders.clone());
    assert!(!state.is_whole(&shop, &orders));
    state.places.push(Place {
        table: orders,
        x: 12.,
        y: -4.5,
    });
    state.hidden.insert("billing".into());
    let kept = serde_json::to_string(&state).unwrap();
    assert_eq!(serde_json::from_str::<DiagramState>(&kept).unwrap(), state);
    // One of an older version, or with nothing.
    let none: DiagramState = serde_json::from_str("{}").unwrap();
    assert_eq!(none, DiagramState::default());
}

#[test]
fn the_picture_has_every_table_whatever_their_names() {
    let mut shop = shop();
    shop.tables[0].fields[1].name = "a<b>&\"c\"".into();
    let (graph, layout) = laid(&shop, true);
    let words = picture::Words {
        more: &|n| format!("{n} more"),
        guessed: "guessed".into(),
    };
    let hidden = [0].into();
    let (svg, size) = picture::svg(&shop, &graph, &layout, &hidden, &Default::default(), &words);
    let public = shop.tables.iter().filter(|t| t.id.schema == "public");
    for table in public {
        assert!(
            svg.contains(&format!(">{}<", table.id.name)),
            "{}",
            table.id.name
        );
    }
    assert!(!svg.contains(">refunds<"), "its schema isn't shown");
    assert!(!svg.contains("a<b>"));
    assert!(size.0 > 100. && size.1 > 100.);
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
}

#[test]
fn a_big_picture_is_made_smaller() {
    assert_eq!(picture::scale_for((1000., 800.)), 2.);
    let big = (30_000., 20_000.);
    let scale = picture::scale_for(big);
    assert!(scale < 1. && big.0 * scale <= picture::LONGEST + 1.);
    assert!(big.0 * scale * big.1 * scale <= picture::PIXELS * 1.01);
}

#[test]
fn as_mermaid() {
    let text = picture::mermaid(&collections(), &[0, 1, 2, 3]);
    assert!(text.starts_with("erDiagram\n"), "{text}");
    assert!(
        text.contains("  customers {\n    bigint _id PK\n"),
        "{text}"
    );
    assert!(
        text.contains("  purchases }o..o| customers : \"customer_id → _id\"\n"),
        "{text}"
    );
    let shop = shop();
    let all: Vec<usize> = (0..shop.tables.len()).collect();
    let text = picture::mermaid(&shop, &all);
    assert!(text.contains(
        "  public_shipment_items }o--|| public_order_items : \"order_id, line → order_id, line\"\n"
    ));
    assert!(text.contains("  public_profiles |o--|| public_users"));
    // Only what is asked for.
    let some = picture::mermaid(&shop, &[ix(&shop, "users"), ix(&shop, "orders")]);
    assert_eq!(some.matches(" {\n").count(), 2);
    assert_eq!(some.matches(" : ").count(), 1);
}
