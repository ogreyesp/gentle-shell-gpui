//! What the viewer of tables puts in words: numbers and days as the app's
//! language writes them, each filter and order, rows copied to another
//! program, and what goes with a question to the agent, with its limits.

use std::path::Path;

use crate::digits::group_digits;
use crate::table_query::{Cell, Column, Filter, Kind, Query, Row, Shape, Sort, Summary};
use crate::usage::time::{civil_from_days, days_from_civil};

/// A text of the app's language, by its key.
pub type Text<'a> = &'a dyn Fn(&'static str) -> String;

/// Up to this many rows go whole with a question...
pub const WHOLE_ROWS: u64 = 200;
/// ...with up to this many cells...
pub const WHOLE_CELLS: u64 = 4_000;
/// ...written in up to this many bytes. Some 10,000 tokens: what a question
/// about a table may take of the context.
pub const WHOLE_BYTES: usize = 32 * 1024;
/// How many rows go as a sample when they don't go whole.
pub const SAMPLE: usize = 20;
/// Up to this many columns go with their summary; the others, by name.
pub const SUMMED: usize = 40;
/// A cell of the sample is cut at this many letters.
const SAMPLE_CELL: usize = 120;
/// The names of columns without a summary, at most.
const NAMED: usize = 60;
/// The most repeated values told of a column.
const TOP: usize = 5;

/// `template` with each `{name}` in the place of its value, read once: a
/// value that looks like a name stays as it is.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = values.iter().find_map(|(name, value)| {
            let after = rest[1..].strip_prefix(name)?.strip_prefix('}')?;
            Some((value, after))
        });
        match known {
            Some((value, after)) => {
                out.push_str(value);
                rest = after;
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// How the app's language writes numbers and days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Figures {
    decimal: String,
    group: String,
    day_first: bool,
}

impl Figures {
    pub fn new(text: Text) -> Self {
        Self {
            decimal: text("tables.decimal"),
            group: text("tables.group"),
            day_first: text("tables.days") == "dmy",
        }
    }

    pub fn count(&self, n: u64) -> String {
        group_digits(&n.to_string(), &self.group)
    }

    /// A figure worked out (an average, a sum): two decimals, or three
    /// digits of one under 1.
    pub fn number(&self, n: f64) -> String {
        let under = n.abs();
        let decimals = match under {
            _ if under == 0. || under >= 1. => 2,
            // Three digits after the zeros.
            _ => (2. - under.log10().floor()).min(12.) as usize,
        };
        self.written(n, decimals)
    }

    /// A figure someone chose (the end of a range), with all its decimals but
    /// not a computer's last ones.
    pub fn exact(&self, n: f64) -> String {
        let whole = n.abs().log10().floor().max(0.) as usize;
        self.written(n, 12usize.saturating_sub(whole))
    }

    /// A figure for another program: only its decimals are the language's.
    pub fn plain(&self, n: f64) -> String {
        n.to_string().replace('.', &self.decimal)
    }

    /// `YYYY-MM-DD` as the language writes it; anything else, as it is.
    pub fn day(&self, day: &str) -> String {
        let mut parts = day.splitn(3, '-');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(year), Some(month), Some(of)) if self.day_first && day_number(day).is_some() => {
                format!("{of}/{month}/{year}")
            }
            _ => day.to_string(),
        }
    }

    /// A number typed in the language's way or with a plain point.
    pub fn read_number(&self, typed: &str) -> Option<f64> {
        let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
        let (sign, typed) = match typed.strip_prefix('-') {
            Some(rest) => ("-", rest),
            None => ("", typed.as_str()),
        };
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let grouped = |text: &str, by: &str| {
            let mut groups = text.split(by);
            let first = groups.next().unwrap_or_default();
            digits(first)
                && (1..=3).contains(&first.len())
                && groups.all(|group| digits(group) && group.len() == 3)
        };
        let other = if self.decimal == "," { "." } else { "," };
        let (whole, part) = match typed.split_once(self.decimal.as_str()) {
            Some((whole, part)) => (whole, Some(part)),
            // The other language's decimals, when they can't be thousands.
            None if !typed.contains(other) || grouped(typed, other) => (typed, None),
            None => typed
                .split_once(other)
                .map(|(whole, part)| (whole, Some(part)))?,
        };
        if !(digits(whole) || grouped(whole, other)) || !part.is_none_or(digits) {
            return None;
        }
        let whole = whole.replace(other, "");
        format!("{sign}{whole}.{}", part.unwrap_or("0"))
            .parse()
            .ok()
    }

    /// The `YYYY-MM-DD` of a day typed that way, or as the language does.
    pub fn read_day(&self, typed: &str) -> Option<String> {
        let typed = typed.trim();
        let day = match typed.split('/').collect::<Vec<_>>()[..] {
            [day, month, year] if self.day_first && year.len() == 4 => {
                format!("{year}-{month:0>2}-{day:0>2}")
            }
            _ => typed.to_string(),
        };
        day_number(&day).map(|_| day)
    }

    /// A size in bytes.
    pub fn size(&self, bytes: u64) -> String {
        crate::attachments::human_size(bytes).replace('.', &self.decimal)
    }

    fn written(&self, n: f64, decimals: usize) -> String {
        if !n.is_finite() {
            return "\u{2013}".into();
        }
        if n.abs() >= 1e15 {
            return format!("{n:e}").replace('.', &self.decimal);
        }
        let plain = format!("{:.decimals$}", n.abs());
        let (whole, part) = plain.split_once('.').unwrap_or((&plain, ""));
        let (whole, part) = (group_digits(whole, &self.group), part.trim_end_matches('0'));
        let sign = if n < 0. && plain.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            "-"
        } else {
            ""
        };
        let point = if part.is_empty() { "" } else { &self.decimal };
        format!("{sign}{whole}{point}{part}")
    }
}

/// The day that is `days` after 1970-01-01, as `YYYY-MM-DD`.
pub fn day_of(days: f64) -> String {
    let (year, month, day) = civil_from_days(days.floor() as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The days from 1970-01-01 to `YYYY-MM-DD`; none when there was no such day.
pub fn day_number(day: &str) -> Option<i64> {
    let shaped = day.len() == 10
        && day.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let (year, month, of) = (
        day[..4].parse().ok()?,
        day[5..7].parse::<u32>().ok()?,
        day[8..].parse::<u32>().ok()?,
    );
    let days = days_from_civil(year, month.into(), of.into());
    (civil_from_days(days) == (year, month, of)).then_some(days)
}

/// The first and the last day of `YYYY-MM`, or of `YYYY-MM-DD` twice that
/// one; none when it isn't either.
pub fn days_of(group: &str) -> Option<(String, String)> {
    if day_number(group).is_some() {
        return Some((group.to_string(), group.to_string()));
    }
    let first = format!("{group}-01");
    let start = day_number(&first)?;
    // Some day of the next month, whose first one is a day after the last.
    let next = day_of(start as f64 + 31.);
    let last = day_number(&format!("{}-01", &next[..7]))? - 1;
    Some((first, day_of(last as f64)))
}

/// `n` of something that has a text for one and another for several.
pub fn counted(n: u64, one: &'static str, many: &'static str, text: Text) -> String {
    let template = text(if n == 1 { one } else { many });
    fill(&template, &[("n", &Figures::new(text).count(n))])
}

pub fn rows_said(n: u64, text: Text) -> String {
    counted(n, "tables.rows.one", "tables.rows.many", text)
}

pub fn columns_said(n: u64, text: Text) -> String {
    counted(n, "tables.columns.one", "tables.columns.many", text)
}

/// A filter as its chip says it.
pub fn filter_said(filter: &Filter, columns: &[Column], text: Text) -> String {
    let figures = Figures::new(text);
    let name = columns
        .get(filter.column())
        .map_or("", |column| column.name.as_str());
    let said = |key: &'static str, values: &[(&str, &str)]| {
        let named = [&[("column", name)], values].concat();
        fill(&text(key), &named)
    };
    let between = |both: &'static str, from: Option<String>, to: Option<String>| match (from, to) {
        (Some(from), Some(to)) => said(both, &[("from", &from), ("to", &to)]),
        (Some(from), None) => said("tables.filter.from", &[("from", &from)]),
        (None, to) => said("tables.filter.to", &[("to", &to.unwrap_or_default())]),
    };
    match filter {
        Filter::Contains { text, .. } => said("tables.filter.contains", &[("text", text)]),
        Filter::Numbers { from, to, .. } => between(
            "tables.filter.range",
            from.map(|n| figures.exact(n)),
            to.map(|n| figures.exact(n)),
        ),
        Filter::Dates { from, to, .. } => between(
            "tables.filter.days",
            from.as_deref().map(|day| figures.day(day)),
            to.as_deref().map(|day| figures.day(day)),
        ),
        Filter::OneOf { values, .. } => {
            let value = |cell: &Cell| cell.clone().unwrap_or_else(|| text("tables.empties"));
            let values = match &values[..] {
                [one] => value(one),
                [a, b] => fill(
                    &text("tables.filter.or"),
                    &[("a", &value(a)), ("b", &value(b))],
                ),
                many => {
                    let n = figures.count(many.len() as u64);
                    return said("tables.filter.values.many", &[("n", &n)]);
                }
            };
            said("tables.filter.values", &[("values", &values)])
        }
        Filter::Empty { .. } => said("tables.filter.empty", &[]),
    }
}

/// Which way a column goes, in the words of its kind.
pub fn way_said(kind: Kind, descending: bool, text: Text) -> String {
    text(match (kind, descending) {
        (Kind::Text | Kind::List, false) => "tables.way.text.up",
        (Kind::Text | Kind::List, true) => "tables.way.text.down",
        (Kind::Number, false) => "tables.way.number.up",
        (Kind::Number, true) => "tables.way.number.down",
        (Kind::Date, false) => "tables.way.date.up",
        (Kind::Date, true) => "tables.way.date.down",
    })
}

pub fn kind_said(kind: Kind, text: Text) -> String {
    text(match kind {
        Kind::Text => "tables.kind.text",
        Kind::Number => "tables.kind.number",
        Kind::Date => "tables.kind.date",
        Kind::List => "tables.kind.list",
    })
}

pub fn order_said(sort: Sort, columns: &[Column], text: Text) -> String {
    let Some(column) = columns.get(sort.column) else {
        return String::new();
    };
    let way = way_said(column.kind, sort.descending, text);
    fill(
        &text("tables.order"),
        &[("column", &column.name), ("way", &way)],
    )
}

/// Rows for a spreadsheet: their names and values between tabs, a line each.
pub fn tabbed(columns: &[Column], shown: &[usize], rows: &[Row]) -> String {
    let names = shown.iter().map(|at| name_of(columns, *at));
    let mut out = line(names);
    for row in rows {
        out.push('\n');
        out.push_str(&line(shown.iter().map(|at| cell_of(row, *at))));
    }
    out
}

fn name_of(columns: &[Column], at: usize) -> &str {
    columns.get(at).map_or("", |column| column.name.as_str())
}

fn cell_of(row: &Row, at: usize) -> &str {
    row.cells.get(at).and_then(Option::as_deref).unwrap_or("")
}

/// Values between tabs; one that would break the line or the count of them
/// goes in quotes, as spreadsheets read it.
fn line<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let quoted = |value: &str| {
        if value.contains(['\t', '\n', '\r', '"']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_string()
        }
    };
    values.map(quoted).collect::<Vec<_>>().join("\t")
}

/// Where `needle` is in `text`, whatever its capitals and accents: from and
/// to, in bytes of `text`.
pub fn found(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let fold = crate::command_center::plain;
    let needle = fold(needle.trim());
    if needle.is_empty() {
        return None;
    }
    // Where each byte of the folded text comes from.
    let (mut folded, mut from) = (String::new(), Vec::new());
    for (at, letter) in text.char_indices() {
        // Most letters, and this runs for each cell on screen as it is drawn.
        if letter.is_ascii() {
            folded.push(letter.to_ascii_lowercase());
        } else {
            folded.push_str(&fold(letter.encode_utf8(&mut [0; 4])));
        }
        from.resize(folded.len(), (at, at + letter.len_utf8()));
    }
    let at = folded.find(&needle)?;
    Some(from[at].0..from[at + needle.len() - 1].1)
}

/// Whether so many rows go whole with a question, as far as can be told
/// before reading them.
pub fn goes_whole(rows: u64, columns: usize) -> bool {
    rows <= WHOLE_ROWS && rows.saturating_mul(columns as u64) <= WHOLE_CELLS
}

/// `text` in one line, cut at `most` letters.
fn clipped(text: &str, most: usize) -> String {
    let mut letters = text.chars().map(|c| if c.is_control() { ' ' } else { c });
    let cut: String = letters.by_ref().take(most).collect();
    if letters.next().is_some() {
        cut + "…"
    } else {
        cut
    }
}

/// `lines` as a code block that nothing in them can close.
fn fenced(lines: &str) -> String {
    let ticks = lines.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((ticks + 1).max(3));
    format!("{fence}tsv\n{lines}\n{fence}")
}

/// What a question is about.
pub struct About<'a> {
    pub title: &'a str,
    pub path: Option<&'a Path>,
    /// How many rows the table has.
    pub table: u64,
    pub columns: &'a [Column],
    /// The columns in sight, in their order.
    pub shown: &'a [usize],
    pub query: &'a Query,
    /// How many rows it is about.
    pub rows: u64,
    /// They were chosen one by one, instead of by the filters.
    pub selected: bool,
}

impl About<'_> {
    /// The message with all its rows; none when they are too long.
    pub fn whole(&self, rows: &[Row], text: Text) -> Option<String> {
        let key = match (self.selected, self.query.narrows()) {
            (true, _) => "tables.ask.text.whole.selected",
            (false, true) => "tables.ask.text.whole",
            (false, false) => "tables.ask.text.whole.all",
        };
        let n = Figures::new(text).count(self.rows);
        let mut said = self.opening(text);
        said.push_str(&fill(&text(key), &[("n", &n)]));
        said.push_str("\n\n");
        said.push_str(&fenced(&self.lines(rows, text, str::to_string).join("\n")));
        said.push_str("\n\n");
        said.push_str(&text("tables.ask.text.question"));
        (said.len() <= WHOLE_BYTES).then_some(said)
    }

    /// The message with a summary of each column, when it has one, and the
    /// first rows.
    pub fn some(&self, summaries: &[(usize, Summary)], rows: &[Row], text: Text) -> String {
        let key = match (self.selected, self.query.narrows()) {
            (true, _) => "tables.ask.text.some.selected",
            (false, true) => "tables.ask.text.some",
            (false, false) => "tables.ask.text.some.all",
        };
        let ending = format!("\n\n{}", text("tables.ask.text.question"));
        let opening = self.opening(text);
        let mut summary = String::new();
        if !summaries.is_empty() {
            summary.push_str("\n\n");
            summary.push_str(&text("tables.ask.text.summary"));
            for (column, told) in summaries {
                let line = self.summed(*column, told, text);
                // Half of the room at most: the rest is for the rows.
                if opening.len() + summary.len() + line.len() > WHOLE_BYTES / 2 {
                    break;
                }
                summary.push_str(&line);
            }
            summary.push_str(&self.others(summaries, text));
        }
        let mut lines = self.lines(rows, text, |cell| clipped(cell, SAMPLE_CELL));
        // The rows that fit; without room for the names there are none.
        let room = WHOLE_BYTES.saturating_sub(opening.len() + summary.len() + ending.len() + 1024);
        let mut taken = 0;
        let fit = lines.iter().take_while(|line| {
            taken += line.len() + 1;
            taken <= room
        });
        let fit = fit.count();
        lines.truncate(fit);
        let sample = Figures::new(text).count(fit.saturating_sub(1) as u64);
        let said = [("rows", &*rows_said(self.rows, text)), ("n", &sample)];
        let mut out = opening + &fill(&text(key), &said) + &summary;
        if !lines.is_empty() {
            out.push_str("\n\n");
            out.push_str(&fenced(&lines.join("\n")));
        }
        out + &ending
    }

    /// What table it is and what was asked of it.
    fn opening(&self, text: Text) -> String {
        let mut said = fill(
            &text("tables.ask.text.table"),
            &[
                ("title", &clipped(self.title, SAMPLE_CELL)),
                ("rows", &rows_said(self.table, text)),
                ("columns", &columns_said(self.columns.len() as u64, text)),
            ],
        );
        said.push('\n');
        if let Some(path) = self.path {
            let path = path.display().to_string();
            said.push_str(&fill(&text("tables.ask.text.file"), &[("path", &path)]));
            said.push('\n');
        }
        let search = (!self.query.search.is_empty()).then(|| {
            fill(
                &text("tables.filter.search"),
                &[("text", &self.query.search)],
            )
        });
        let filters = self.query.filters.iter();
        let filters = filters.map(|filter| filter_said(filter, self.columns, text));
        let filters: Vec<String> = search
            .into_iter()
            .chain(filters)
            .map(|filter| clipped(&filter, SAMPLE_CELL))
            .collect();
        // Only what fits a line of a message.
        if !filters.is_empty() {
            let filters = clipped(&filters.join("; "), 20 * SAMPLE_CELL);
            said.push_str(&fill(
                &text("tables.ask.text.filters"),
                &[("filters", &filters)],
            ));
            said.push('\n');
        }
        if let Some(sort) = self.query.sort {
            said.push_str(&clipped(
                &order_said(sort, self.columns, text),
                2 * SAMPLE_CELL,
            ));
            said.push_str(".\n");
        }
        said
    }

    /// The names and then the rows, each with its place in the file.
    fn lines(&self, rows: &[Row], text: Text, cell: impl Fn(&str) -> String) -> Vec<String> {
        let row = |first: String, values: Vec<String>| {
            let all = std::iter::once(first).chain(values).collect::<Vec<_>>();
            line(all.iter().map(String::as_str))
        };
        let names = self.shown.iter();
        let names = names.map(|at| cell(name_of(self.columns, *at)));
        let head = row(text("tables.row"), names.collect());
        let rows = rows.iter().map(|one| {
            let cells = self.shown.iter().map(|at| cell(cell_of(one, *at)));
            row(one.number.to_string(), cells.collect())
        });
        std::iter::once(head).chain(rows).collect()
    }

    /// The line of a column's summary.
    fn summed(&self, column: usize, summary: &Summary, text: Text) -> String {
        let figures = Figures::new(text);
        let said = |key: &'static str, name: &str, value: &str| fill(&text(key), &[(name, value)]);
        let value = |cell: &str| clipped(cell, SAMPLE_CELL);
        let mut parts = vec![
            said("tables.ask.text.empty", "n", &figures.count(summary.empty)),
            said(
                "tables.ask.text.different",
                "n",
                &figures.count(summary.different),
            ),
        ];
        if let Some(least) = &summary.least {
            parts.push(said("tables.ask.text.least", "value", &value(least)));
        }
        if let Some(most) = &summary.most {
            parts.push(said("tables.ask.text.most", "value", &value(most)));
        }
        if let Some(average) = summary.average {
            let average = figures.number(average);
            parts.push(said("tables.ask.text.average", "value", &average));
        }
        if let Shape::Values(values) = &summary.shape
            && !values.is_empty()
        {
            let top = values.iter().take(TOP).map(|(cell, n)| {
                let cell = cell.as_deref().map(value);
                let cell = cell.unwrap_or_else(|| text("tables.empties"));
                format!("{cell} ({})", figures.count(*n))
            });
            let top = top.collect::<Vec<_>>().join(", ");
            parts.push(said("tables.ask.text.top", "values", &top));
        }
        let name = clipped(name_of(self.columns, column), SAMPLE_CELL);
        let kind = self.columns.get(column).map(|column| column.kind);
        let kind = kind.map_or(String::new(), |kind| kind_said(kind, text));
        format!("\n- {name} ({kind}): {}", parts.join(", "))
    }

    /// The names of the columns without a summary.
    fn others(&self, summaries: &[(usize, Summary)], text: Text) -> String {
        let summed = |at: &usize| summaries.iter().any(|(column, _)| column == at);
        let others: Vec<usize> = (0..self.columns.len()).filter(|at| !summed(at)).collect();
        if others.is_empty() {
            return String::new();
        }
        let named = others.iter().take(NAMED);
        let named = named.map(|at| clipped(name_of(self.columns, *at), SAMPLE_CELL / 3));
        let mut names = named.collect::<Vec<_>>().join(", ");
        if others.len() > NAMED {
            let n = Figures::new(text).count((others.len() - NAMED) as u64);
            let more = text("tables.ask.text.and_more");
            names = fill(&more, &[("names", &names), ("n", &n)]);
        }
        let said = fill(&text("tables.ask.text.other"), &[("names", &names)]);
        format!("\n{said}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::Catalog;
    use crate::table_query::Bar;

    fn spanish(key: &'static str) -> String {
        Catalog::builtin().text("es", key).to_string()
    }

    fn english(key: &'static str) -> String {
        Catalog::builtin().text("en", key).to_string()
    }

    fn columns() -> Vec<Column> {
        let kinds = [
            ("Pedido", Kind::Text),
            ("Fecha", Kind::Date),
            ("Total", Kind::Number),
            ("Estado", Kind::List),
        ];
        kinds
            .map(|(name, kind)| Column {
                name: name.into(),
                kind,
            })
            .into()
    }

    fn row(number: u64, cells: [&str; 4]) -> Row {
        let cell = |cell: &str| (!cell.is_empty()).then(|| cell.to_string());
        Row {
            number,
            cells: cells.map(cell).into(),
        }
    }

    #[test]
    fn a_value_is_put_once_even_when_it_looks_like_a_name() {
        let said = fill("{a} y {b} {c}", &[("a", "{b}"), ("b", "2")]);
        assert_eq!(said, "{b} y 2 {c}");
    }

    #[test]
    fn numbers_and_days_are_written_as_the_language_does() {
        let (es, en) = (Figures::new(&spanish), Figures::new(&english));
        assert_eq!(es.count(1_248_310), "1\u{a0}248\u{a0}310");
        assert_eq!(en.count(1_248_310), "1,248,310");
        assert_eq!(es.number(1234.567), "1\u{a0}234,57");
        assert_eq!(en.number(-1234.5), "-1,234.5");
        assert_eq!(en.number(12.0), "12");
        assert_eq!(en.number(0.012345), "0.0123");
        assert_eq!(es.exact(49.905), "49,905");
        assert_eq!(es.exact(100f64.next_down()), "100");
        assert_eq!(en.number(f64::NAN), "–");
        assert_eq!(en.number(1e300), "1e300");
        assert_eq!(es.plain(1234.5), "1234,5");
        assert_eq!(es.day("2026-11-14"), "14/11/2026");
        assert_eq!(en.day("2026-11-14"), "2026-11-14");
        assert_eq!(es.day("ayer"), "ayer");
        assert_eq!(es.size(224_395_264), "214,0 MB");
    }

    #[test]
    fn a_number_typed_in_either_way_is_read_and_a_word_is_not() {
        let (es, en) = (Figures::new(&spanish), Figures::new(&english));
        for (typed, is) in [
            ("49,90", 49.9),
            ("49.90", 49.9),
            ("1.234", 1234.),
            ("1.234.567,5", 1_234_567.5),
            ("1 234,5", 1234.5),
            ("-3", -3.),
        ] {
            assert_eq!(es.read_number(typed), Some(is), "{typed}");
        }
        for (typed, is) in [("1,234.5", 1234.5), ("49.90", 49.9), ("1,234", 1234.)] {
            assert_eq!(en.read_number(typed), Some(is), "{typed}");
        }
        for typed in ["", "abc", "1,2,3", "nan", "inf", "12 €"] {
            assert_eq!(es.read_number(typed), None, "{typed}");
        }
    }

    #[test]
    fn a_day_typed_in_either_way_is_read_and_one_that_never_was_is_not() {
        let (es, en) = (Figures::new(&spanish), Figures::new(&english));
        assert_eq!(es.read_day("4/11/2026").as_deref(), Some("2026-11-04"));
        assert_eq!(es.read_day(" 2026-11-04 ").as_deref(), Some("2026-11-04"));
        assert_eq!(es.read_day("29/02/2028").as_deref(), Some("2028-02-29"));
        assert_eq!(es.read_day("29/02/2026"), None);
        assert_eq!(es.read_day("mañana"), None);
        // Which of the two is the month can't be told.
        assert_eq!(en.read_day("4/11/2026"), None);
        assert_eq!(en.read_day("2026-13-01"), None);
    }

    #[test]
    fn a_month_is_all_its_days_and_a_bar_of_days_starts_on_one() {
        let days = |from: &str, to: &str| Some((from.to_string(), to.to_string()));
        assert_eq!(days_of("2028-02"), days("2028-02-01", "2028-02-29"));
        assert_eq!(days_of("2026-12"), days("2026-12-01", "2026-12-31"));
        assert_eq!(days_of("2026-12-05"), days("2026-12-05", "2026-12-05"));
        assert_eq!(days_of("Madrid"), None);
        assert_eq!(day_of(0.), "1970-01-01");
        assert_eq!(day_of(20_454.4), "2026-01-01");
    }

    #[test]
    fn a_filter_and_an_order_are_said_in_the_words_of_their_kind() {
        let said = |filter| filter_said(&filter, &columns(), &spanish);
        let text = |text: &str| Some(text.to_string());
        let contains = Filter::Contains {
            column: 0,
            text: "PED".into(),
        };
        assert_eq!(said(contains), "Pedido contiene «PED»");
        let numbers = |from, to| Filter::Numbers {
            column: 2,
            from,
            to,
        };
        let numbers = [
            (numbers(Some(50.), Some(400.)), "Total: de 50 a 400"),
            (numbers(Some(50.5), None), "Total: desde 50,5"),
            (numbers(None, Some(3.)), "Total: hasta 3"),
        ];
        for (filter, is) in numbers {
            assert_eq!(said(filter), is);
        }
        let days = Filter::Dates {
            column: 1,
            from: text("2026-01-02"),
            to: text("2026-03-04"),
        };
        assert_eq!(said(days), "Fecha: del 02/01/2026 al 04/03/2026");
        let one_of = |values: &[Cell]| Filter::OneOf {
            column: 3,
            values: values.to_vec(),
        };
        let (sent, back) = (text("Enviado"), text("Devuelto"));
        assert_eq!(said(one_of(std::slice::from_ref(&sent))), "Estado: Enviado");
        assert_eq!(
            said(one_of(&[sent.clone(), None])),
            "Estado: Enviado o vacías"
        );
        assert_eq!(said(one_of(&[sent, back, None])), "Estado: 3 valores");
        assert_eq!(said(Filter::Empty { column: 3 }), "Estado: solo vacías");
        // A column that isn't there any more never brings the screen down.
        assert_eq!(said(Filter::Empty { column: 9 }), ": solo vacías");
        let order = |column, descending| {
            let sort = Sort { column, descending };
            order_said(sort, &columns(), &spanish)
        };
        assert_eq!(order(1, true), "Orden: Fecha, más nuevas primero");
        assert_eq!(order(2, false), "Orden: Total, de menor a mayor");
        assert_eq!(order(3, false), "Orden: Estado, de la A a la Z");
    }

    #[test]
    fn rows_are_copied_with_their_names_and_a_cell_of_several_lines_stays_one() {
        let rows = [
            row(1, ["A-1", "2026-01-02", "3,50", ""]),
            row(2, ["A\t2", "dos\nlíneas", "\"5\"", "x"]),
        ];
        assert_eq!(
            tabbed(&columns(), &[2, 0, 1, 3], &rows),
            "Total\tPedido\tFecha\tEstado\n\
             3,50\tA-1\t2026-01-02\t\n\
             \"\"\"5\"\"\"\t\"A\t2\"\t\"dos\nlíneas\"\tx"
        );
    }

    #[test]
    fn what_is_searched_is_found_whatever_its_accents_and_capitals() {
        let text = "La DEVOLUCIÓN";
        assert_eq!(
            found(text, "devolucion").map(|at| &text[at]),
            Some("DEVOLUCIÓN")
        );
        assert_eq!(found("cancion", "ción"), Some(3..7));
        assert_eq!(found(text, "zz"), None);
        assert_eq!(found(text, ""), None);
    }

    #[test]
    fn few_rows_go_whole_and_many_do_not() {
        assert!(goes_whole(WHOLE_ROWS, 12));
        assert!(!goes_whole(WHOLE_ROWS + 1, 1));
        assert!(!goes_whole(WHOLE_ROWS, 21));
    }

    fn about<'a>(columns: &'a [Column], query: &'a Query, rows: u64) -> About<'a> {
        About {
            title: "pedidos.csv",
            path: Some(Path::new("/tienda/pedidos.csv")),
            table: 1_248_310,
            columns,
            shown: &[0, 2],
            query,
            rows,
            selected: false,
        }
    }

    #[test]
    fn a_question_about_few_rows_takes_them_whole_with_what_was_asked_for() {
        let columns = columns();
        let query = Query {
            search: "PED".into(),
            filters: vec![Filter::Empty { column: 3 }],
            sort: Some(Sort {
                column: 2,
                descending: true,
            }),
        };
        let rows = [
            row(7, ["PED-1", "", "9", ""]),
            row(3, ["```PED-2", "", "", ""]),
        ];
        let about = about(&columns, &query, 2);
        assert_eq!(
            about.whole(&rows, &spanish).unwrap(),
            "Tabla «pedidos.csv»: 1\u{a0}248\u{a0}310 filas, 4 columnas.\n\
             Archivo: /tienda/pedidos.csv\n\
             Filtros: Buscar: «PED»; Estado: solo vacías.\n\
             Orden: Total, de mayor a menor.\n\
             Enteras, las filas que dejan los filtros: 2.\n\n\
             ````tsv\n\
             Fila\tPedido\tTotal\n\
             7\tPED-1\t9\n\
             3\t```PED-2\t\n\
             ````\n\n\
             Mi pregunta: "
        );
        let selected = About {
            selected: true,
            ..about
        };
        let said = selected.whole(&rows, &spanish).unwrap();
        assert!(said.contains("Enteras, las filas que seleccioné: 2."));
        // Too long, whatever its number of rows.
        let long = "x".repeat(WHOLE_BYTES);
        let rows = [row(1, [&long, "", "", ""])];
        assert_eq!(selected.whole(&rows, &spanish), None);
    }

    #[test]
    fn a_question_about_many_rows_takes_a_summary_and_some_of_them() {
        let columns = columns();
        let query = Query::default();
        let numbers = Summary {
            empty: 3,
            different: 38_114,
            least: Some("0,50".into()),
            most: Some("1368,27".into()),
            average: Some(128.4),
            shape: Shape::Bars(vec![Bar {
                from: 0.,
                to: 1.,
                count: 1,
            }]),
        };
        let words = Summary {
            empty: 0,
            different: 9,
            least: None,
            most: None,
            average: None,
            shape: Shape::Values(vec![(Some("A".into()), 1_000), (None, 2)]),
        };
        let about = about(&columns, &query, 1_248_310);
        let rows = [
            row(1, ["PED-1", "", "9", ""]),
            row(2, ["PED-2", "", "8", ""]),
        ];
        assert_eq!(
            about.some(&[(0, words), (2, numbers)], &rows, &spanish),
            "Tabla «pedidos.csv»: 1\u{a0}248\u{a0}310 filas, 4 columnas.\n\
             Archivo: /tienda/pedidos.csv\n\
             Tiene demasiadas filas para ir enteras. Van un resumen y las 2 primeras.\n\n\
             Resumen por columna:\n\
             - Pedido (Texto): 0 vacías, 9 distintas, más repetidas: A (1\u{a0}000), vacías (2)\n\
             - Total (Número): 3 vacías, 38\u{a0}114 distintas, mínimo 0,50, máximo 1368,27, media 128,4\n\
             Otras columnas: Fecha, Estado.\n\n\
             ```tsv\n\
             Fila\tPedido\tTotal\n\
             1\tPED-1\t9\n\
             2\tPED-2\t8\n\
             ```\n\n\
             Mi pregunta: "
        );
    }

    #[test]
    fn a_question_never_passes_its_limit_however_wide_the_table_is() {
        let columns: Vec<Column> = (0..3_000)
            .map(|n| Column {
                name: format!("{n}{}", "n".repeat(300)),
                kind: Kind::Text,
            })
            .collect();
        let shown: Vec<usize> = (0..columns.len()).collect();
        let query = Query::default();
        let rows: Vec<Row> = (0..SAMPLE as u64)
            .map(|number| Row {
                number,
                cells: vec![Some("ñ".repeat(5_000)); columns.len()],
            })
            .collect();
        let about = About {
            shown: &shown,
            ..about(&columns, &query, 5_000)
        };
        let value = |n: usize| (Some(format!("{n}{}", "v".repeat(9_000))), 1);
        let long = Summary {
            empty: 0,
            different: 1,
            least: Some("l".repeat(9_000)),
            most: None,
            average: None,
            shape: Shape::Values((0..50).map(value).collect()),
        };
        let summaries: Vec<_> = (0..SUMMED).map(|n| (n, long.clone())).collect();
        let said = about.some(&summaries, &rows, &spanish);
        assert!(said.len() <= WHOLE_BYTES, "{}", said.len());
        assert!(said.ends_with("Mi pregunta: "));
    }
}
