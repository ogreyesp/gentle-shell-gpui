//! A connection has a thread of its own, ends with the screen, and says when
//! it is lost.

use super::*;

#[gpui_kit::test]
fn a_connection_has_one_thread_that_isnt_the_one_that_draws(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    s.click("database-tab-data");
    s.until("its rows", |s| s.cells().len() == 3);
    s.new_query("SELECT 1");
    s.click("database-run");
    s.until("its rows", |s| s.fake.ran().len() == 2);
    let threads = s.fake.threads.lock().unwrap().clone();
    assert_eq!(threads.len(), 1);
    assert!(!threads.contains(&std::thread::current().id()));
}

/// Until `done`, with nobody to draw any more.
fn until(said: &str, done: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < limit, "never: {said}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn closing_it_stops_what_runs_and_leaves_the_database(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT pg_sleep(9)");
    s.fake.hold();
    s.click("database-run");
    s.until("it runs", |s| s.fake.ran().len() == 1);
    let fake = s.fake.clone();
    let Screen {
        view, cx: mut own, ..
    } = s;
    let began = Instant::now();
    gone(view, &mut own);
    assert!(began.elapsed() < Duration::from_secs(2), "it waited for it");
    // It is still held: only stopping it ends it.
    until("left", || fake.is_open() == 0);
}

/// Closed while it connects, it is left as soon as it is there.
#[gpui_kit::test]
fn closing_it_while_it_connects_leaves_nothing_open(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-connect-c-1");
    let fake = s.fake.clone();
    let Screen {
        view, cx: mut own, ..
    } = s;
    gone(view, &mut own);
    until("it connected and left", || {
        !fake.connects.lock().unwrap().is_empty() && fake.is_open() == 0
    });
}

#[gpui_kit::test]
fn one_lost_says_so_and_runs_nothing_again(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT 1");
    *s.fake.fails.lock().unwrap() = Some(DbProblem::Lost("server closed the connection".into()));
    s.click("database-run");
    s.until("it says so", |s| s.shows("database-problem"));
    let said = s.says("database-problem");
    assert!(said.starts_with("Se ha perdido la conexión."), "{said}");
    assert!(said.contains("server closed the connection"), "{said}");
    s.until("nothing is open", |s| s.fake.is_open() == 0);
    // What was read stays to look at.
    assert!(s.shows("database-row-0"));
    s.click("database-connect");
    s.until("again", |s| s.shows("database-disconnect"));
    s.wait(1_000);
    assert_eq!(s.fake.ran(), ["SELECT 1"]);
    assert!(!s.shows("database-problem"));
}

/// Far from here, the server takes a while to hear that it has to stop.
#[gpui_kit::test]
fn quitting_waits_for_what_runs_to_stop(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT pg_sleep(9)");
    s.fake.hold();
    *s.fake.slow.lock().unwrap() = Duration::from_millis(600);
    s.click("database-run");
    s.until("it runs", |s| s.fake.ran().len() == 1);
    let began = Instant::now();
    s.cx.cx.quit();
    let left = s.fake.runs.load(Ordering::SeqCst);
    assert_eq!(left, 0, "it still runs there");
    assert!(began.elapsed() < Duration::from_millis(2_000));
}

#[gpui_kit::test]
fn quitting_waits_no_longer_than_two_seconds(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT pg_sleep(9)");
    s.fake.hold();
    // It never hears.
    *s.fake.slow.lock().unwrap() = Duration::from_secs(5);
    s.click("database-run");
    s.until("it runs", |s| s.fake.ran().len() == 1);
    let began = Instant::now();
    s.cx.cx.quit();
    let took = began.elapsed();
    assert!(
        took > Duration::from_millis(1_500) && took < Duration::from_millis(2_600),
        "{took:?}"
    );
    s.fake.let_go();
}

/// With nothing on its way there is nothing to wait for.
#[gpui_kit::test]
fn quitting_with_nothing_running_is_at_once(cx: &mut TestAppContext) {
    let s = connected(cx);
    let began = Instant::now();
    s.cx.cx.quit();
    assert!(began.elapsed() < Duration::from_millis(500));
    until("left", || s.fake.is_open() == 0);
}

/// One that waits its turn is stopped without touching what has it.
#[gpui_kit::test]
fn stopping_one_that_waits_leaves_what_runs(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.fake.hold_catalog();
    s.click("database-refresh");
    s.until("it reads the tables", |s| s.fake.is_reading());
    s.new_query("SELECT 1");
    s.click("database-run");
    s.click("database-stop");
    s.wait(500);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.fake.stops(), 0, "it stopped the tables");
    s.fake.let_go();
    s.until("it is over", |s| !s.shows("database-stop"));
    assert_eq!(
        s.says("database-ended"),
        "La paraste antes de que terminara."
    );
    assert!(s.fake.ran().is_empty(), "it never began");
    assert!(!s.shows("database-said"), "the tables were read");
}

/// The tables of another server aren't of this one, though its name is.
#[gpui_kit::test]
fn going_to_another_server_leaves_nothing_of_the_one_before(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    s.click("database-tab-data");
    s.until("its rows", |s| s.cells().len() == 3);
    s.new_query("SELECT 1");
    s.click("database-run");
    s.until("its rows", |s| {
        s.fake.ran().len() == 2 && s.cells().len() == 3
    });
    // Only its name: all of it stays to look at.
    let edit = |s: &mut Screen, what: &str, text: &str| {
        s.click("database-list");
        s.click("database-edit-c-1");
        s.fill(what, text);
        s.click("database-save");
        s.until("saved", |s| !s.shows("database-save"));
    };
    edit(&mut s, "name", "Otra");
    assert!(s.shows("database-row-0"));
    assert_eq!(s.cells().len(), 3);
    edit(&mut s, "host", "otro.example");
    assert!(!s.shows("database-row-0"));
    assert!(s.cells().is_empty());
    // What was written is the user's.
    let tree = s.tree().to_string();
    assert!(tree.contains("SELECT 1"), "{tree}");
    s.click("database-tab-data");
    assert!(s.cells().is_empty() && !s.shows("database-table-name"));
    s.click("database-tab-diagram");
    assert!(s.shows("database-diagram-off"));
}
