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
