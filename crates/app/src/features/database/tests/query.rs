//! The queries: writing them, running one each time, what comes, and their
//! history.

use super::super::view::{editor_text, marks, offered};
use super::*;

impl Screen {
    fn text(&mut self) -> String {
        self.settle();
        self.view.read_with(&self.cx, editor_text)
    }

    /// What the menu of the editor offers.
    fn offers(&mut self) -> Vec<String> {
        self.settle();
        self.view.read_with(&self.cx, offered)
    }

    fn run(&mut self, keys: &str) {
        let before = self.fake.ran().len();
        self.keys(keys);
        self.until("it runs", |s| s.fake.ran().len() > before);
        self.until("it ends", |s| !s.shows("database-stop"));
    }
}

#[gpui_kit::test]
fn the_keys_run_the_statement_under_the_cursor_or_the_selection(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT 1; SELECT 2");
    s.run("secondary-enter");
    assert_eq!(s.fake.ran(), ["SELECT 2"]);
    s.until("its rows", |s| s.cells() == ["1", "2", "3"]);
    s.click("database-editor");
    s.keys(if cfg!(target_os = "macos") {
        "cmd-up"
    } else {
        "ctrl-home"
    });
    s.run("secondary-enter");
    assert_eq!(s.fake.ran()[1], "SELECT 1");
    s.keys("shift-right shift-right shift-right shift-right shift-right shift-right");
    s.run("secondary-enter");
    assert_eq!(s.fake.ran()[2], "SELECT", "only what is selected");
    assert_eq!(s.text(), "SELECT 1; SELECT 2", "the text is as it was");
    // One with nothing in it runs nothing.
    s.new_query("  ");
    s.keys("secondary-enter");
    s.wait(100);
    assert_eq!(s.fake.ran().len(), 3);
}

#[gpui_kit::test]
fn one_runs_each_time_says_how_long_and_can_be_stopped(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT pg_sleep(9)");
    s.fake.hold();
    s.click("database-run");
    s.until("it runs", |s| s.fake.ran().len() == 1);
    for _ in 0..3 {
        s.wait(1_000);
    }
    let said = s.says("database-running");
    assert!(said.starts_with("En marcha · "), "{said}");
    let seconds: u64 = said
        .trim_start_matches("En marcha · ")
        .trim_end_matches(" s")
        .parse()
        .expect("seconds");
    assert!(seconds >= 3, "{said}");
    // Nothing waits for it: the rest of the screen answers.
    s.click("database-row-1");
    assert_eq!(s.says("database-table-name"), "clientes");
    s.new_query("SELECT 2");
    s.click("database-run");
    s.keys("secondary-enter");
    s.wait(200);
    assert_eq!(s.fake.ran().len(), 1, "the other one isn't over");
    s.click("database-tab-query-1");
    s.click("database-stop");
    s.until("it stops", |s| !s.shows("database-stop"));
    assert_eq!(
        s.says("database-ended"),
        "La paraste antes de que terminara."
    );
    s.fake.let_go();
    // The connection is as good as before.
    s.run("secondary-enter");
    s.until("its rows", |s| s.cells().len() == 3);
}

#[gpui_kit::test]
fn an_error_says_why_and_marks_its_place(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    let said = "column \"nmbre\" does not exist";
    *s.fake.fails.lock().unwrap() = Some(DbProblem::Query {
        said: said.into(),
        at: Some(7),
    });
    s.new_query("SELECT 1;\nSELECT nmbre FROM clientes");
    s.run("secondary-enter");
    s.until("why", |s| s.shows("database-problem"));
    let told = s.says("database-problem");
    assert!(told.contains(said), "{told}");
    assert!(told.contains("Línea 2, columna 8"), "{told}");
    assert_eq!(s.view.read_with(&s.cx, marks), ["nmbre"]);
    // Going on writing takes the mark away.
    s.click("database-editor");
    s.write("x");
    assert!(s.view.read_with(&s.cx, marks).is_empty());
}

#[gpui_kit::test]
fn the_limit_is_chosen_and_said_when_it_cuts(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.fake.rows.store(1_500, Ordering::SeqCst);
    s.new_query("SELECT * FROM pedidos");
    s.run("secondary-enter");
    assert_eq!(*s.fake.limits.lock().unwrap(), [10_000]);
    let plain = |text: String| text.replace(['.', ' '], "");
    let said = plain(s.says("database-ended"));
    assert!(said.starts_with("1500filasen"), "{said}");
    s.click("database-limit");
    s.click("database-limit-1000");
    s.run("secondary-enter");
    assert_eq!(s.fake.limits.lock().unwrap()[1], 1_000);
    let said = plain(s.says("database-ended"));
    assert!(
        said.contains("Haymás:solosetrajeronlas1000primeras"),
        "{said}"
    );
}

/// Cut by all that its rows take up, and not by how many they are.
#[gpui_kit::test]
fn a_result_cut_by_its_size_says_so(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.fake.rows.store(7, Ordering::SeqCst);
    *s.fake.too_much.lock().unwrap() = true;
    s.new_query("SELECT * FROM pedidos");
    s.run("secondary-enter");
    let said = s.says("database-ended");
    // Without the time it took, which may have any figure.
    let (_, more) = said.split_once("Hay más").expect(&said);
    assert!(!more.contains("10"), "{said}");
    assert!(more.contains("ocupan demasiado"), "{said}");
    s.click("database-row-1");
    s.click("database-tab-data");
    s.until("its rows", |s| {
        s.fake.ran().len() == 2 && s.shows("database-ended")
    });
    let said = s.says("database-ended");
    assert!(
        said.contains("ocupan demasiado") && !said.contains("1000"),
        "{said}"
    );
}

#[gpui_kit::test]
fn the_rows_are_in_the_viewer_of_tables_whole(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT 1");
    s.run("secondary-enter");
    s.until("its rows", |s| s.cells() == ["1", "2", "3"]);
    s.click("table-head-0");
    s.click("table-head-0");
    s.until("sorted", |s| s.cells() == ["3", "2", "1"]);
    s.click("table-search");
    s.write("fila 2");
    s.wait(300);
    s.until("searched", |s| s.cells() == ["2"]);
    assert!(s.shows("table-export") && s.shows("table-panel-toggle"));
    assert_eq!(s.fake.ran().len(), 1, "without asking the database again");
    // In a window of its own, and back.
    s.click("table-to-window");
    s.until("its window", |s| s.cx.windows().len() == 2);
    assert!(!s.shows("table"));
    assert!(s.shows("database-result-back"));
    s.click("database-result-back");
    s.until("back", |s| s.cx.windows().len() == 1 && s.shows("table"));
    assert_eq!(s.cells(), ["2"], "as it was left");
}

/// The grid of a result never offers to read it again, which would run it: a
/// table of a conversation still does.
#[gpui_kit::test]
fn a_result_left_halfway_isnt_read_again(cx: &mut TestAppContext) {
    use crate::features::table_viewer::TableView;
    use crate::features::table_viewer::tests::Fake as Rows;
    use gentle_core::table_query::{Progress, Source};

    let s = screen(cx);
    let source = || Source::Rows {
        title: "Consulta 1".into(),
        columns: Vec::new(),
        rows: Vec::new(),
    };
    for result in [true, false] {
        let rows = Rows::new();
        let door = rows.door();
        let opening = s.cx.cx.update(|cx| {
            gpui_kit::open_window(Default::default(), cx, move |_, cx| {
                cx.new(|cx| match result {
                    true => {
                        let open = |told| door(source(), told);
                        TableView::of_result("Consulta 1".into(), open, cx)
                    }
                    false => TableView::new(source(), door, cx),
                })
            })
        });
        let (window, _view) = s.cx.foreground_executor().block_test(opening).unwrap();
        let mut own = VisualTestContext::from_window(window, &s.cx.cx);
        rows.tell(rows.first());
        rows.tell(Progress::Stopped(rows.meta()));
        for _ in 0..3 {
            own.run_until_parked();
            own.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
        }
        assert!(own.debug_bounds("table-stopped").is_some(), "{result}");
        let again = own.debug_bounds("table-resume").is_some();
        assert_eq!(again, !result);
    }
}

/// The agent gets the rows, and not a word of where they are from.
#[gpui_kit::test]
fn a_question_has_the_rows_and_nothing_of_the_connection(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT 1");
    s.run("secondary-enter");
    s.until("its rows", |s| s.cells().len() == 3);
    s.click("table-ask");
    s.until("the question", |s| !s.heard.lock().unwrap().is_empty());
    let heard = s.heard();
    let [DatabaseEvent::Ask(text)] = &heard[..] else {
        panic!("{heard:?}");
    };
    assert!(
        text.contains("Fila 2") && text.contains("Consulta 1"),
        "{text}"
    );
    let own = saved();
    for secret in [&own.host, &own.user, &own.name, "tienda", "5432", PASSWORD] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
}

#[gpui_kit::test]
fn what_ran_is_in_the_history_by_its_text_only(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT uno");
    s.run("secondary-enter");
    s.until("its rows", |s| s.cells().len() == 3);
    s.query("SELECT dos");
    s.run("secondary-enter");
    s.click("database-history");
    assert_eq!(s.says("database-past-0"), "SELECT dos");
    assert_eq!(s.says("database-past-1"), "SELECT uno");
    s.click("database-history-search");
    s.write("UNO");
    s.until("found", |s| s.says("database-past-0") == "SELECT uno");
    // Chosen, it takes no other's place.
    s.click("database-past-0");
    assert_eq!(s.text(), "SELECT uno");
    assert!(s.shows("database-tab-query-2"));
    s.click("database-tab-query-1");
    assert_eq!(s.text(), "SELECT dos");
    s.wait(1_000);
    assert!(s.files().contains("SELECT uno"));
    assert!(!s.files().contains("Fila 2"), "never a row");
}

#[gpui_kit::test]
fn what_is_written_is_there_the_next_time_and_nothing_runs(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-2");
    s.new_query("SELECT uno");
    s.new_query("SELECT dos");
    let mut s = s.again(cx);
    // Closed at once, without waiting for anything.
    assert_eq!(s.text(), "SELECT dos");
    assert!(s.shows("database-connect"), "and to connect");
    assert_eq!(s.fake.connects.lock().unwrap().len(), 1);
    s.keys("secondary-enter");
    s.wait(1_000);
    assert!(s.fake.ran().is_empty());
    s.click("database-tab-query-1");
    assert_eq!(s.text(), "SELECT uno");
    s.click("database-connect");
    s.until("its tables", |s| s.shows("database-row-0"));
    assert!(s.fake.ran().is_empty(), "connecting runs nothing");
    s.click("database-tab-structure");
    assert_eq!(s.says("database-table-name"), "pedidos");
    // One closed goes to the history: it can be there again.
    s.click("database-tab-query-2");
    s.click("database-query-close-2");
    assert!(!s.shows("database-tab-query-2"));
    s.click("database-tab-query-1");
    s.click("database-history");
    assert_eq!(s.says("database-past-0"), "SELECT dos");
}

/// Another copy of the app, in the same folder, does `what` and saves.
fn elsewhere(s: &Screen, what: impl FnOnce(&mut kept::Work)) {
    let mut there = kept::read(&s.dir.0);
    let mut was = there.work.clone();
    what(there.work.get_mut("c-1").unwrap());
    kept::save(&s.dir.0, &mut there, &mut was).unwrap();
}

#[gpui_kit::test]
fn what_another_copy_writes_or_closes_is_so_here(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT uno");
    s.run("secondary-enter");
    s.new_query("SELECT dos");
    s.wait(1_000);
    elsewhere(&s, |work| {
        assert_eq!(work.queries.len(), 2);
        work.queries.remove(0);
        work.queries[0].text = "SELECT dos, tres".into();
        work.queries
            .push(kept::Written::new(3, "SELECT de otra".into()));
    });
    // Something of here, and it is saved.
    s.click("database-row-1");
    s.wait(1_000);
    assert!(!s.shows("database-tab-query-1"));
    s.click("database-tab-query-3");
    assert_eq!(s.text(), "SELECT de otra");
    s.click("database-tab-query-2");
    assert_eq!(s.text(), "SELECT dos, tres", "the editor has it too");
    s.click("database-editor");
    s.write("9");
    s.wait(1_000);
    let there = kept::read(&s.dir.0);
    let texts: Vec<_> = there.work["c-1"]
        .queries
        .iter()
        .map(|one| &*one.text)
        .collect();
    assert_eq!(texts.len(), 2);
    assert!(
        texts[0].contains('9') && texts[0].contains("dos, tres"),
        "{texts:?}"
    );
    // One that takes the number of the closed one has nothing of its own.
    s.click("database-query-close-3");
    s.click("database-query-close-2");
    s.new_query("SELECT nueva");
    assert!(s.shows("database-tab-query-1"));
    assert_eq!(s.text(), "SELECT nueva");
    assert!(s.cells().is_empty(), "the rows of another");
}

/// The editor is where it was while nobody else writes in it.
#[gpui_kit::test]
fn saving_leaves_the_keyboard_where_it_was(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT ");
    for letter in ["u", "n", "o"] {
        s.write(letter);
        s.wait(1_000);
        elsewhere(&s, |work| work.remember(letter, 5));
    }
    assert_eq!(s.text(), "SELECT uno");
}

/// A query of MongoDB as its console takes it says how it goes here, and
/// where.
#[gpui_kit::test]
fn what_isnt_json_says_how_to_write_it(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    let at = 1;
    let so = "\"collection\":".to_string();
    *s.fake.fails.lock().unwrap() = Some(DbProblem::Json { so, at: Some(at) });
    s.new_query("{collection: \"a\"}");
    s.run("secondary-enter");
    s.until("why", |s| s.shows("database-problem"));
    let told = s.says("database-problem");
    assert!(
        told.contains("es JSON") && told.contains("\"collection\":"),
        "{told}"
    );
    assert_eq!(s.view.read_with(&s.cx, marks), ["collection"]);
}

/// Pasted by mistake where the queries go, or inside of one.
#[gpui_kit::test]
fn the_password_of_an_address_in_a_query_gets_to_no_file(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    let address = format!("postgres://ana:{PASSWORD}@casa.example/libros");
    let inside = format!("SELECT dblink('host=casa user=ana password={PASSWORD}', 'x')");
    for text in [&address, &inside] {
        s.new_query(text);
        s.run("secondary-enter");
        assert_eq!(s.fake.ran().last(), Some(text), "it runs as it is written");
        assert_eq!(s.text(), *text);
    }
    s.click("database-query-close-2");
    s.wait(1_000);
    let files = s.files();
    assert!(!files.contains(PASSWORD), "{files}");
    assert!(files.contains("casa.example/libros") && files.contains("SELECT dblink"));
    let mut s = s.again(cx);
    s.click("database-tab-query-1");
    assert_eq!(s.text(), "postgres://ana:•••@casa.example/libros");
}

#[gpui_kit::test]
fn the_editor_offers_tables_and_columns_as_one_writes(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-query-new");
    s.click("database-editor");
    s.write("SELECT * FROM cli");
    assert_eq!(s.offers()[0], "clientes");
    s.keys("enter");
    assert_eq!(s.text(), "SELECT * FROM clientes");
    assert!(s.offers().is_empty());
    s.write(" c WHERE c.");
    assert_eq!(s.offers(), ["id", "nombre", "pais"]);
    s.keys("down enter");
    assert_eq!(s.text(), "SELECT * FROM clientes c WHERE c.nombre");
    // A name that needs its quotes gets them.
    s.query("SELECT * FROM l");
    s.write("í");
    assert_eq!(s.offers()[0], "Líneas");
    s.keys("enter");
    assert_eq!(s.text(), "SELECT * FROM ventas.\"Líneas\"");
    // Asked for, it comes without a letter.
    s.query("SELECT ");
    s.write(" ");
    assert!(s.offers().is_empty());
    s.keys("ctrl-space");
    assert!(s.offers().contains(&"DISTINCT".to_string()));
}

/// Tab takes what is offered, as Enter does, and only then.
#[gpui_kit::test]
fn tab_takes_what_the_editor_offers(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-query-new");
    s.click("database-editor");
    s.write("SELECT * FROM cli");
    // The keyboard stays in the text, and so does what it has.
    s.keys("shift-tab");
    assert_eq!(s.text(), "SELECT * FROM cli");
    s.write("e");
    assert_eq!(s.offers()[0], "clientes");
    s.keys("tab");
    assert_eq!(s.text(), "SELECT * FROM clientes");
    assert!(s.offers().is_empty());
    s.write(" c WHERE c.");
    s.keys("down tab");
    let whole = "SELECT * FROM clientes c WHERE c.nombre";
    assert_eq!(s.text(), whole);
    // With nothing on offer it goes on writing its spaces.
    s.keys("tab");
    s.write("x");
    let text = s.text();
    let spaces = text.strip_prefix(whole).and_then(|it| it.strip_suffix('x'));
    assert!(
        spaces.is_some_and(|it| !it.is_empty() && it.trim().is_empty()),
        "{text:?}"
    );
    // Told to go away, what was on offer isn't taken.
    s.query("SELECT * FROM cli");
    s.keys("tab");
    assert!(s.text().starts_with("SELECT * FROM cli "), "{}", s.text());
}

#[gpui_kit::test]
fn tab_takes_what_is_offered_for_mongo_too(cx: &mut TestAppContext) {
    let mut s = mongo(cx);
    s.click("database-query-new");
    s.click("database-editor");
    s.keys("secondary-a backspace");
    s.write("{\"coll");
    assert_eq!(s.offers(), ["collection"]);
    s.keys("tab");
    assert!(s.text().starts_with("{\"collection\""), "{}", s.text());
}

/// Connected to one of MongoDB.
fn mongo(cx: &mut TestAppContext) -> Screen {
    let s = screen(cx);
    let mut catalog = s.fake.catalog.lock().unwrap();
    catalog.engine = Engine::Mongo;
    catalog.tables = vec![TableInfo {
        id: id("", "pedidos"),
        kind: TableKind::Collection,
        ..Default::default()
    }];
    drop(catalog);
    let mongo = Connection {
        engine: Some(Engine::Mongo),
        ..saved()
    };
    store::save_connection(&s.dir.0, &mongo).unwrap();
    let mut s = s.again(cx);
    s.click("database-connect-c-1");
    s.until("its collections", |s| s.shows("database-row-0"));
    s
}

#[gpui_kit::test]
fn a_query_of_mongo_begins_with_an_example(cx: &mut TestAppContext) {
    let mut s = mongo(cx);
    s.click("database-query-new");
    let text = s.text();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["collection"], "pedidos");
    s.click("database-editor");
    s.run("secondary-enter");
    assert_eq!(s.fake.ran(), [text.trim()]);
}

/// A new one is for writing in it at once, however it was asked for.
#[gpui_kit::test]
fn a_new_query_takes_the_keyboard(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-query-new");
    s.keys("7");
    s.until("what was written", |s| s.tree().to_string().contains('7'));
    s.click("database-tab-structure");
    s.click("database-row-1");
    s.click("database-see-query");
    let begun = "PEEK public.clientes";
    s.until("its text", |s| s.tree().to_string().contains(begun));
    s.keys("9");
    s.until("what was added", |s| {
        s.tree().to_string().contains(&format!("9{begun}"))
    });
}

/// Its first rows are said to be only those: what one filters are these.
#[gpui_kit::test]
fn a_table_says_that_there_is_more_than_its_first_rows(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.fake.rows.store(20_000, Ordering::SeqCst);
    s.click("database-row-1");
    s.click("database-tab-data");
    s.until("its rows", |s| s.shows("database-ended"));
    let said = s.says("database-ended");
    let words: String = said.split_whitespace().collect();
    let first = "Sololas1000primeras,deunas1200filas";
    assert!(words.starts_with(first), "{said}");
}
