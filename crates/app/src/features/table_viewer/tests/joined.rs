//! The screen over the real engine and a real file.

use std::time::{Duration, Instant};

use super::super::engine;
use super::*;

impl Screen {
    /// Until `what` says so: the engine answers from threads of its own.
    fn until(&mut self, said: &str, done: impl Fn(&mut Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(30);
        while !done(self) {
            assert!(Instant::now() < limit, "never: {said}");
            std::thread::sleep(Duration::from_millis(10));
            self.wait(50);
        }
    }
}

#[gpui::test]
fn a_file_is_read_sorted_filtered_and_left_as_it_was(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("tables-joined-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pedidos.csv");
    let text = "Pedido;Total;Ciudad\nP-1;12,50;Málaga\nP-2;7,00;Oporto\nP-3;112,00;Málaga\n";
    std::fs::write(&path, text).unwrap();
    let source = Source::File(path.clone());
    let mut s = opened_with(source, engine::open, Fake::new(), cx);
    s.until("the rows are read", |s| {
        s.first_cells() == ["P-1", "P-2", "P-3"]
    });
    s.click("table-head-1");
    s.until("sorted by the number", |s| {
        s.first_cells() == ["P-2", "P-1", "P-3"]
    });
    s.click("table-search");
    s.write("malaga");
    s.until("without the accent", |s| s.first_cells() == ["P-1", "P-3"]);
    assert_eq!(s.says("table-count"), "2 de 3 filas");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::remove_dir_all(&dir).unwrap();
}
