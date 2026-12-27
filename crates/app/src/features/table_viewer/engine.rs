//! The one place that knows who reads the tables. There is no engine yet:
//! every table says so, in the place of its rows.

use std::path::Path;
use std::sync::{Arc, Mutex};

use gentle_core::table_query::{
    Cell, Groups, Measure, Problem, Progress, Query, Row, Source, Summary,
};

use super::{TableData, Told};

/// Open the table of `source`, telling `told` how its reading goes.
pub fn open(_source: Source, told: Told) -> Arc<dyn TableData> {
    let none = NoEngine(Mutex::new(told));
    none.resume();
    Arc::new(none)
}

struct NoEngine(Mutex<Told>);

fn none<T>() -> Result<T, Problem> {
    Err(Problem::Other("this build can't read tables yet".into()))
}

impl TableData for NoEngine {
    fn cancel(&self) {}

    fn resume(&self) {
        if let (Ok(told), Err(problem)) = (self.0.lock(), none::<()>()) {
            told(Progress::Failed(problem));
        }
    }

    fn rows(&self, _: &Query, _: u64, _: usize) -> Result<Vec<Row>, Problem> {
        none()
    }

    fn count(&self, _: &Query) -> Result<u64, Problem> {
        none()
    }

    fn summary(&self, _: &Query, _: usize) -> Result<Summary, Problem> {
        none()
    }

    fn groups(&self, _: &Query, _: usize, _: Measure, _: usize) -> Result<Groups, Problem> {
        none()
    }

    fn values(&self, _: usize, _: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        none()
    }

    fn export(&self, _: &Query, _: &Path) -> Result<u64, Problem> {
        none()
    }

    fn changed(&self) -> bool {
        false
    }
}
