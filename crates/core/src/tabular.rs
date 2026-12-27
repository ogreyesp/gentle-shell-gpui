//! Tables as files of text: which files hold one, and how a table of a
//! conversation is written to one and read back.

use std::path::Path;

use serde_json::Value;

use crate::genui::export::csv_field;
use crate::genui::table::{Table, cell_text};

/// The endings of the files the viewer of tables opens.
const ENDINGS: [&str; 4] = ["csv", "tsv", "tab", "psv"];

/// Whether the viewer of tables opens the file at `path`, by its name.
pub fn is_tabular(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| ENDINGS.iter().any(|one| one.eq_ignore_ascii_case(ending)))
}

/// A table of a conversation: plain text, and as many cells in each row as
/// columns there are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plain {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Plain {
    /// A row can have fewer cells than the header, or more: what is missing
    /// is empty, and nothing is left out.
    pub fn new(mut columns: Vec<String>, mut rows: Vec<Vec<String>>) -> Self {
        let widest = rows.iter().map(Vec::len).max().unwrap_or(0);
        columns.resize(columns.len().max(widest), String::new());
        for row in &mut rows {
            row.resize(columns.len(), String::new());
        }
        Self { columns, rows }
    }

    /// The rows of an agent's surface as it has them now; a link is its text.
    pub fn of_surface(table: &Table) -> Self {
        let columns = table.columns.iter();
        let rows = table.rows.iter().map(|row| {
            let cells = table.columns.iter().map(|column| &column.key);
            let text = |key| match row.cells.get(key) {
                // The surface shows four decimals; the value has them all.
                Some(Value::Number(n)) if n.as_f64().is_some_and(|n| n.fract() != 0.) => {
                    n.to_string()
                }
                Some(value) => cell_text(value),
                None => String::new(),
            };
            cells.map(text).collect()
        });
        Self::new(
            columns.map(|column| column.label.clone()).collect(),
            rows.collect(),
        )
    }

    /// As CSV (RFC 4180): the names of the columns, and a line each row.
    pub fn to_csv(&self) -> String {
        let alone = self.columns.len() == 1;
        let mut out = String::new();
        for cells in std::iter::once(&self.columns).chain(&self.rows) {
            let cells = cells.iter().map(|cell| match cell.as_str() {
                // The whole line, and an empty one is no row.
                "" if alone => "\"\"".into(),
                // Who reads it may take these for what is between cells.
                cell if cell.contains([';', '\t', '|']) => {
                    format!("\"{}\"", cell.replace('"', "\"\""))
                }
                cell => csv_field(cell),
            });
            out.push_str(&cells.collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        out
    }

    /// What [`Self::to_csv`] wrote; none when `text` isn't that.
    pub fn from_csv(text: &str) -> Option<Self> {
        let mut lines = Vec::new();
        let mut line = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let cell;
            (cell, rest) = read_cell(rest)?;
            line.push(cell);
            // Every line ends with its break, the last one too.
            if let Some(next) = rest.strip_prefix('\n') {
                lines.push(std::mem::take(&mut line));
                rest = next;
            } else {
                rest = rest.strip_prefix(',')?;
                if rest.is_empty() {
                    return None;
                }
            }
        }
        let mut lines = lines.into_iter();
        let columns = lines.next()?;
        let rows: Vec<_> = lines.collect();
        let even = rows.iter().all(|row| row.len() == columns.len());
        even.then_some(Self { columns, rows })
    }
}

/// The first cell of `text`, and what follows it.
fn read_cell(text: &str) -> Option<(String, &str)> {
    let Some(mut rest) = text.strip_prefix('"') else {
        let end = text.find([',', '\n'])?;
        return Some((text[..end].into(), &text[end..]));
    };
    let mut cell = String::new();
    loop {
        let end = rest.find('"')?;
        cell.push_str(&rest[..end]);
        rest = &rest[end + 1..];
        match rest.strip_prefix('"') {
            Some(after) => {
                cell.push('"');
                rest = after;
            }
            None => return Some((cell, rest)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plain(columns: &[&str], rows: &[&[&str]]) -> Plain {
        let texts = |cells: &[&str]| cells.iter().map(|cell| cell.to_string()).collect();
        Plain::new(texts(columns), rows.iter().map(|row| texts(row)).collect())
    }

    #[test]
    fn a_table_is_told_by_the_end_of_its_name() {
        for name in ["a.csv", "/tmp/A.CSV", "a.b.tsv", "x.tab", "x.psv"] {
            assert!(is_tabular(Path::new(name)), "{name}");
        }
        for name in ["csv", ".csv", "a.csv.gz", "a.txt", "a.xlsx", "csv/a", ""] {
            assert!(!is_tabular(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn every_row_has_a_cell_for_each_column() {
        let table = plain(&["a", "b"], &[&["1"], &[], &["1", "2", "3"]]);
        assert_eq!(table.columns, ["a", "b", ""]);
        assert_eq!(
            table.rows,
            [["1", "", ""], ["", "", ""], ["1", "2", "3"]].map(|row| row.map(String::from))
        );
    }

    #[test]
    fn what_is_written_is_read_back_as_it_was() {
        let odd = plain(
            &["name", "", "a, b"],
            &[
                &["one\ntwo", "say \"hi\"", "a,b;c\td|e"],
                &[" edges ", "", "\r\n"],
                &["", "", ""],
                &["ñ · 日本", "\"", "=1+1"],
            ],
        );
        // An empty line would be no row at all.
        let one = plain(&["only"], &[&[""], &["x"], &[""]]);
        let bare = plain(&["a", "b"], &[]);
        for table in [odd, one, bare] {
            assert_eq!(Plain::from_csv(&table.to_csv()), Some(table));
        }
        assert_eq!(
            plain(&["a", "b"], &[&["1,5", "x;y"], &["", "z"]]).to_csv(),
            "a,b\n\"1,5\",\"x;y\"\n,z\n"
        );
        assert_eq!(plain(&["a"], &[&[""]]).to_csv(), "a\n\"\"\n");
    }

    #[test]
    fn what_this_did_not_write_is_not_read() {
        for text in ["", "a,b", "a,b\n1\n", "a\n\"open\n", "a\n\"x\"y\n"] {
            assert_eq!(Plain::from_csv(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_surface_goes_with_its_names_and_the_text_of_its_links() {
        let table = Table::parse(&json!({
            "columns": [{"key": "name", "label": "Name"}, {"key": "n", "type": "number"},
                {"key": "ok"}, {"key": "log", "label": "Log", "type": "link"}],
            "rows": [
                {"id": "x", "name": "a, \"b\"\nc", "n": 1300.0, "ok": true,
                    "log": {"text": "see it", "url": "https://example.com/1"}},
                {"id": "y", "n": 0.123456, "log": {"url": "https://example.com/2"}}
            ]
        }));
        assert_eq!(
            Plain::of_surface(&table.unwrap()),
            plain(
                &["Name", "n", "ok", "Log"],
                &[
                    &["a, \"b\"\nc", "1300", "yes", "see it"],
                    &["", "0.123456", "", "https://example.com/2"],
                ]
            )
        );
    }
}
