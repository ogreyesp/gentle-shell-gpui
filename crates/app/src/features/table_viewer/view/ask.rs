//! What is done with the rows: copying them, exporting them, and the
//! question about them that a composer gets. All off the UI thread, one at a
//! time, and each can be left halfway.

use std::ops::Range;

use gentle_core::table_ask::{About, SAMPLE, SUMMED, counted, goes_whole};

use super::*;

/// The rows copied at once, at most, and how many are read each time.
const COPIED: u64 = 100_000;
const TAKEN: u64 = 5_000;
/// How many times a stopped question is asked again.
const TRIES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Work {
    Copy,
    Ask,
    Export,
}

/// What is under way, and gone with it.
pub(super) struct Doing {
    pub what: Work,
    _task: Task<()>,
}

/// The rows something is done with.
#[derive(Clone)]
struct Taken {
    query: Query,
    runs: Vec<Range<u64>>,
    rows: u64,
    selected: bool,
}

impl Taken {
    /// The first `most` of them.
    fn cut(&self, most: u64) -> Vec<Range<u64>> {
        let mut left = most;
        let mut runs = Vec::new();
        for run in &self.runs {
            let taken = left.min(run.end - run.start);
            left -= taken;
            if taken > 0 {
                runs.push(run.start..run.start + taken);
            }
        }
        runs
    }
}

/// Ask until nothing stops it: a page on its way when this began may.
async fn insist<R: Send + 'static>(
    this: &WeakEntity<TableView>,
    cx: &mut AsyncApp,
    call: impl Fn(&dyn TableData) -> Result<R, Problem> + Clone + Send + 'static,
) -> Result<R, Problem> {
    for _ in 0..TRIES {
        let call = call.clone();
        let asked = this.update(cx, |this, cx| this.ask(cx, move |data| call(data)));
        let Ok(asked) = asked else { break };
        match asked.await {
            Err(Problem::Superseded) => cx.background_executor().timer(AGAIN).await,
            answer => return answer,
        }
    }
    Err(Problem::Superseded)
}

/// Read `runs` of the rows of `query`. Two readings at once would stop each
/// other: the grid's wait until it ends.
async fn take(
    this: &WeakEntity<TableView>,
    cx: &mut AsyncApp,
    query: &Query,
    runs: Vec<Range<u64>>,
) -> Result<Vec<Row>, Problem> {
    let _ = this.update(cx, |this, _| (this.taking, this.reading) = (true, None));
    let rows = take_all(this, cx, query, runs).await;
    let _ = this.update(cx, |this, cx| {
        this.taking = false;
        cx.notify();
    });
    rows
}

/// Some each time; the pages that come in sight meanwhile go between.
async fn take_all(
    this: &WeakEntity<TableView>,
    cx: &mut AsyncApp,
    query: &Query,
    runs: Vec<Range<u64>>,
) -> Result<Vec<Row>, Problem> {
    let mut rows = Vec::new();
    for run in runs {
        let mut from = run.start;
        while from < run.end {
            while let Ok(Some((seen, page))) = this.update(cx, |this, _| this.wanted()) {
                let of = seen.clone();
                let call = move |data: &dyn TableData| data.rows(&seen, page * PAGE, PAGE as usize);
                let came = insist(this, cx, call).await?;
                let _ = this.update(cx, |this, cx| {
                    // Another order or filter may have come since.
                    if this.query == of {
                        this.page_came(page, came);
                        cx.notify();
                    }
                });
            }
            let (query, count) = (query.clone(), (run.end - from).min(TAKEN) as usize);
            let some = insist(this, cx, move |data| data.rows(&query, from, count)).await?;
            if some.is_empty() {
                break;
            }
            from += some.len() as u64;
            rows.extend(some);
        }
    }
    Ok(rows)
}

impl TableView {
    /// The rows selected, or else all that the filters leave.
    fn taken(&self) -> Option<Taken> {
        let runs = self.grid.picked.all();
        let selected = !runs.is_empty();
        let left = self.left?;
        Some(Taken {
            query: self.query.clone(),
            rows: if selected {
                self.grid.picked.count()
            } else {
                left
            },
            runs: if selected {
                runs
            } else {
                std::iter::once(0..left).collect()
            },
            selected,
        })
    }

    /// A page in sight that isn't here.
    fn wanted(&self) -> Option<(Query, u64)> {
        let (mut seen, _) = self.grid.pages(self.total());
        let page = seen.find(|page| !self.pages.0.contains_key(page))?;
        Some((self.query.clone(), page))
    }

    /// A question to the agent is being made: it asks for summaries.
    pub(super) fn asking(&self) -> bool {
        let doing = self.doing.as_ref();
        doing.is_some_and(|doing| doing.what == Work::Ask)
    }

    fn begin(&mut self, what: Work, task: Task<()>, cx: &mut Context<Self>) {
        self.said = None;
        self.doing = Some(Doing { what, _task: task });
        cx.notify();
    }

    /// It ended, saying what came of it.
    fn end(&mut self, said: Result<Option<String>, Problem>, cx: &mut Context<Self>) {
        self.doing = None;
        self.taking = false;
        self.said = match said {
            Ok(said) => said.map(Into::into),
            Err(problem) => Some(problem_said(&problem, cx).into()),
        };
        self.read_panel(cx);
        cx.notify();
    }

    /// Leave what is under way.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        self.end(Ok(None), cx);
    }

    /// Copy the rows selected, for a spreadsheet.
    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(taken) = self.taken().filter(|taken| taken.selected) else {
            return;
        };
        if self.waits() || self.doing.is_some() {
            return;
        }
        if taken.rows > COPIED {
            let most = figures(cx).count(COPIED);
            self.said = Some(said(cx, "tables.copy.too_many", &[("n", &most)]).into());
            return cx.notify();
        }
        let task = cx.spawn(async move |this, cx| {
            let rows = take(&this, cx, &taken.query, taken.runs).await;
            let _ = this.update(cx, |this, cx| {
                let copied = rows.map(|rows| {
                    let text = this.tabbed(&rows);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    let (one, many) = ("tables.copied.one", "tables.copied.many");
                    let text = |key| language::text(cx, key);
                    Some(counted(rows.len() as u64, one, many, &text))
                });
                this.end(copied, cx);
            });
        });
        self.begin(Work::Copy, task, cx);
    }

    /// How the rows go with a question, said before it is made.
    pub(super) fn ask_goes(&self, cx: &App) -> Option<String> {
        let taken = self.taken().filter(|taken| taken.rows > 0)?;
        let rows = rows_said(taken.rows, cx);
        if goes_whole(taken.rows, self.grid.shown().len()) {
            return Some(said(cx, "tables.ask.goes.whole", &[("rows", &rows)]));
        }
        if taken.selected {
            let sample = figures(cx).count(SAMPLE as u64);
            let values = [("n", sample.as_str()), ("rows", rows.as_str())];
            return Some(said(cx, "tables.ask.goes.first", &values));
        }
        Some(said(cx, "tables.ask.goes.some", &[("rows", &rows)]))
    }

    /// Leave a question about the rows for a composer: whole when they are
    /// few, else a summary and the first ones.
    pub(super) fn ask_agent(&mut self, cx: &mut Context<Self>) {
        let Some(taken) = self.taken().filter(|taken| taken.rows > 0) else {
            return;
        };
        if self.waits() || self.doing.is_some() {
            return;
        }
        let shown = self.grid.shown();
        self.panel.pause();
        let task = cx.spawn(async move |this, cx| {
            let made = question(&this, cx, &taken, &shown).await;
            let _ = this.update(cx, |this, cx| {
                let made = made.map(|(text, shorter)| {
                    cx.emit(TableEvent::Ask(text));
                    shorter.then(|| language::text(cx, "tables.ask.shorter"))
                });
                this.end(made, cx);
            });
        });
        self.begin(Work::Ask, task, cx);
    }

    fn question_with(
        &self,
        taken: &Taken,
        shown: &[usize],
        summaries: Option<&[(usize, Summary)]>,
        rows: &[Row],
        cx: &App,
    ) -> Option<String> {
        let about = About {
            title: &self.title,
            path: self.path.as_deref(),
            table: self.meta.as_ref().map_or(0, |meta| meta.rows),
            columns: &self.columns,
            shown,
            query: &taken.query,
            rows: taken.rows,
            selected: taken.selected,
        };
        let text = |key| language::text(cx, key);
        match summaries {
            Some(summaries) => Some(about.some(summaries, rows, &text)),
            None => about.whole(rows, &text),
        }
    }

    /// Export the rows, those the filters leave or all of them, where the
    /// user says: never over the file itself.
    pub(super) fn export(&mut self, some: bool, cx: &mut Context<Self>) {
        self.close(cx);
        if self.waits() || self.doing.is_some() {
            return;
        }
        let query = match some {
            true => self.query.clone(),
            false => Query {
                sort: self.query.sort,
                ..Default::default()
            },
        };
        let folder = dirs::download_dir().or_else(dirs::home_dir);
        let folder = folder.unwrap_or_else(std::env::temp_dir);
        let stem = Path::new(self.title.as_ref()).file_stem();
        let stem = stem.map(|stem| stem.to_string_lossy().into_owned());
        let safe = |c: char| match c {
            ' ' | '-' | '_' | '.' => c,
            c if c.is_alphanumeric() => c,
            _ => '-',
        };
        let stem = stem.unwrap_or_default();
        let stem: String = stem.chars().map(safe).take(80).collect();
        let chosen = cx.prompt_for_new_path(&folder, Some(&format!("{stem}-export.csv")));
        let own = self.path.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(to))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.export_to(query, own, to, cx));
        })
        .detach();
    }

    fn export_to(
        &mut self,
        query: Query,
        own: Option<PathBuf>,
        to: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.waits() || self.doing.is_some() {
            return;
        }
        let place = to.clone();
        let exporting = self.ask(cx, move |data| {
            // The same file may have another name, by a link or its capitals.
            let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            if own.is_some_and(|own| own == to || real(&own) == real(&to)) {
                return Ok(None);
            }
            data.export(&query, &to).map(Some)
        });
        let task = cx.spawn(async move |this, cx| {
            let done = exporting.await;
            let _ = this.update(cx, |this, cx| {
                let done = done.map(|rows| {
                    let Some(rows) = rows else {
                        return Some(language::text(cx, "tables.export.same"));
                    };
                    let (folder, name) = ui::split_path(&place);
                    let (rows, path) = (rows_said(rows, cx), format!("{folder}{name}"));
                    let values = [("rows", rows.as_str()), ("path", path.as_str())];
                    Some(said(cx, "tables.exported", &values))
                });
                this.end(done, cx);
            });
        });
        self.begin(Work::Export, task, cx);
    }
}

/// The text of a question, and whether its rows were to go whole and didn't
/// fit.
async fn question(
    this: &WeakEntity<TableView>,
    cx: &mut AsyncApp,
    taken: &Taken,
    shown: &[usize],
) -> Result<(String, bool), Problem> {
    let gone = Problem::Superseded;
    let whole = goes_whole(taken.rows, shown.len());
    let mut rows = Vec::new();
    if whole {
        rows = take(this, cx, &taken.query, taken.runs.clone()).await?;
        let text = this.update(cx, |this, cx| {
            this.question_with(taken, shown, None, &rows, cx)
        });
        if let Some(text) = text.map_err(|_| gone.clone())? {
            return Ok((text, false));
        }
        rows.truncate(SAMPLE);
    }
    let mut summaries = Vec::new();
    // The figures are of a query, and rows chosen one by one aren't one.
    if !taken.selected {
        let query = Query {
            sort: None,
            ..taken.query.clone()
        };
        for column in shown.iter().take(SUMMED).copied() {
            let query = query.clone();
            let told = insist(this, cx, move |data| data.summary(&query, column)).await?;
            summaries.push((column, told));
        }
    }
    if rows.is_empty() {
        rows = take(this, cx, &taken.query, taken.cut(SAMPLE as u64)).await?;
    }
    let text = this.update(cx, |this, cx| {
        this.question_with(taken, shown, Some(&summaries), &rows, cx)
    });
    let text = text.map_err(|_| gone.clone())?.ok_or(gone)?;
    Ok((text, whole))
}
