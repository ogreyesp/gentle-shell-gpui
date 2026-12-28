//! Reading the text of a CSV: how it separates its cells, where a record
//! ends, and its cells one by one, each row that can't be read with its line.
//! It takes any part of a file that begins and ends with a record, so several
//! are read at once.

use super::{
    Kind, Unread, Why,
    kinds::{Guess, settle},
};
use std::{borrow::Cow, collections::HashSet, ops::Range};

/// How a file is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    /// What separates the cells, or [`NONE`].
    pub delimiter: u8,
    /// What ends a line: a line feed, or a return in files of old.
    pub end: u8,
    /// Its first record names the columns.
    pub header: bool,
    /// It begins with a mark of UTF-8.
    pub mark: bool,
    /// One for each column, all different.
    pub names: Vec<String>,
}

/// Why a row with a quote that never ends is not read, for [`Why::Other`].
pub const OPEN_QUOTE: &str = "open quote";

/// The bytes aren't those of a text (or of UTF-16, that isn't read).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotText;

/// The delimiter of a file of one column: each line is a cell, whatever it
/// has. No text has this byte.
pub const NONE: u8 = 0;

const QUOTE: u8 = b'"';
const MARK: &[u8] = b"\xef\xbb\xbf";
/// How far the quote that closes another is looked for: past it, that one was
/// never closed.
pub const LONGEST: usize = 64 << 20;
/// The unread rows that are kept, and how much of each.
pub const KEPT: usize = 100;
const SHOWN: usize = 400;
/// The records that say how a file is written.
const LOOKED: usize = 1000;

/// How the file that begins so is written. `whole` when there is no more.
pub fn look(sample: &[u8], whole: bool) -> Result<Format, NotText> {
    if sample.starts_with(b"\xff\xfe") || sample.starts_with(b"\xfe\xff") || sample.contains(&0) {
        return Err(NotText);
    }
    let mark = sample.starts_with(MARK);
    let text = if mark { &sample[MARK.len()..] } else { sample };
    let end = if !text.contains(&b'\n') && text.contains(&b'\r') {
        b'\r'
    } else {
        b'\n'
    };
    let mut format = Format {
        delimiter: NONE,
        end,
        header: true,
        mark: false,
        names: Vec::new(),
    };
    // The most rows alike, and among nearly as many the most cells.
    let mut best = (0., 1);
    for delimiter in *b",;\t|" {
        let tried = Format {
            delimiter,
            ..format.clone()
        };
        let (counts, strays): (Vec<usize>, Vec<bool>) = records(text, &tried, whole)
            .map(|(row, stray)| (row.len(), stray))
            .unzip();
        let (width, alike) = usual(&counts);
        if !separates(delimiter, width, &counts) {
            continue;
        }
        // A quote closed before something else says that it isn't this one.
        let strays = counts.iter().zip(strays);
        let strays = strays.filter(|&(count, stray)| stray && *count == width);
        let alike = alike as f64 - strays.count() as f64 / 2.;
        let share = alike / counts.len().max(1) as f64;
        if share > best.0 * 1.1 || share > best.0 * 0.9 && width > best.1 {
            best = (share, width);
            format.delimiter = delimiter;
        }
    }

    let rows = |format: &Format| -> Vec<Vec<String>> {
        records(text, format, whole).map(|(row, _)| row).collect()
    };
    let mut found = rows(&format);
    if format.delimiter == b',' && are_decimals(&found) {
        format.delimiter = NONE;
        found = rows(&format);
    }
    let rows = found;
    let Some((first, rest)) = rows.split_first() else {
        return Ok(Format { mark, ..format });
    };
    let counts: Vec<usize> = rest.iter().map(Vec::len).collect();
    let (rest_width, alike) = usual(&counts);
    format.header = names_columns(first, rest, format.delimiter);
    let mut width = first.len();
    if 2 * alike > rest.len() {
        // The names end where the last one does: a delimiter too many at the
        // end of the header is no column, unless the rows have it too.
        let named = first.iter().rposition(|name| !name.trim().is_empty());
        let named = if format.header {
            named.map_or(0, |at| at + 1)
        } else {
            0
        };
        width = rest_width.max(named);
    }
    let written = if format.header { &first[..] } else { &[] };
    format.names = names(written, width);
    Ok(Format { mark, ..format })
}

/// Whether what makes `width` cells of most records separates them, and isn't
/// a sign of what a column of sentences says: its first record, the header if
/// there is one, has more than one cell too, or nearly all the others do.
fn separates(delimiter: u8, width: usize, counts: &[usize]) -> bool {
    let Some((first, rest)) = counts.split_first().filter(|_| width > 1) else {
        return false;
    };
    let alike = rest.iter().filter(|count| **count == width).count();
    let most = match delimiter {
        // The only one that sentences are full of.
        b',' if *first == 1 => 10 * alike >= 9 * rest.len(),
        _ => 2 * alike > rest.len(),
    };
    *first == width || most
}

/// Whether a header of one name is over numbers with a decimal comma.
fn are_decimals(rows: &[Vec<String>]) -> bool {
    let Some((first, rest)) = rows.split_first() else {
        return false;
    };
    let mut guess = Guess::default();
    rest.iter().for_each(|row| guess.see(&row.join(",")));
    first.len() == 1 && settle(&[guess], b';')[0].kind() == Kind::Number
}

/// The first records of a sample, as text and whatever their cells, and
/// whether they have a stray quote.
fn records<'a>(
    text: &'a [u8],
    format: &'a Format,
    whole: bool,
) -> impl Iterator<Item = (Vec<String>, bool)> + 'a {
    // A record longer than the sample is read as far as it goes.
    let end = match cut(text, format, false) {
        _ if whole => text.len(),
        0 => text.len(),
        end => end,
    };
    let mut scan = Scan::new(&text[..end], format);
    std::iter::from_fn(move || {
        let stray = scan.next()?.open_quote;
        let cell = |cell: &Found| decoded(&cell.written(scan.text)).into_owned();
        Some((scan.cells.iter().map(cell).collect(), stray))
    })
    .take(LOOKED)
}

/// The most usual count, the largest of them if several are, and how usual.
fn usual(counts: &[usize]) -> (usize, usize) {
    let mut sorted = counts.to_vec();
    sorted.sort_unstable();
    let alike = sorted.chunk_by(|a, b| a == b);
    alike
        .map(|same| (same[0], same.len()))
        .max_by_key(|&(width, times)| (times, width))
        .unwrap_or((0, 0))
}

/// Whether the first record names the columns: one of its cells isn't the
/// number or the day that the ones under it are, or none is any, or they are
/// years.
fn names_columns(first: &[String], rest: &[Vec<String>], delimiter: u8) -> bool {
    let see = |guess: &mut Guess, cell: &String| {
        if !cell.trim().is_empty() {
            guess.see(cell);
        }
    };
    let typed = |guesses: &[Guess]| -> Vec<bool> {
        let how = settle(guesses, delimiter);
        how.iter().map(|how| !how.is_text()).collect()
    };
    let mut under = vec![Guess::default(); first.len()];
    let mut own = under.clone();
    let mut with = under.clone();
    for (at, cell) in first.iter().enumerate() {
        see(&mut own[at], cell);
        see(&mut with[at], cell);
        for row in rest.iter().filter(|row| row.len() == first.len()) {
            see(&mut under[at], &row[at]);
            see(&mut with[at], &row[at]);
        }
    }
    let (under, own, with) = (typed(&under), typed(&own), typed(&with));
    let named = |at: usize| under[at] && !with[at] && !first[at].trim().is_empty();
    // One column for each year, in a row, is a header too.
    let numbers = (0..first.len()).filter(|&at| own[at]);
    let years: Option<Vec<u32>> = numbers.map(|at| first[at].trim().parse().ok()).collect();
    let years = years.is_some_and(|years| {
        years.len() > 1
            && years.iter().all(|year| (1900..2100).contains(year))
            && years.windows(2).all(|two| two[0] + 1 == two[1])
    });
    (0..first.len()).any(named) || years || !own.contains(&true)
}

/// Names for all the columns: letters for the ones without a name, a number
/// after the repeated ones.
pub fn names(written: &[String], width: usize) -> Vec<String> {
    let clean = |name: &String| name.split_whitespace().collect::<Vec<_>>().join(" ");
    let wanted: Vec<String> = (0..width)
        .map(|at| {
            let name = written.get(at).map(clean).unwrap_or_default();
            if name.is_empty() { letters(at) } else { name }
        })
        .collect();
    let written: HashSet<&String> = wanted.iter().collect();
    let mut used = HashSet::new();
    wanted
        .iter()
        .map(|name| {
            let mut own = name.clone();
            let mut after = 2;
            while used.contains(&own) || own != *name && written.contains(&own) {
                own = format!("{name} {after}");
                after += 1;
            }
            used.insert(own.clone());
            own
        })
        .collect()
}

/// `A`, `B`, … `Z`, `AA`, as a spreadsheet does.
fn letters(at: usize) -> String {
    let own = char::from(b'A' + (at % 26) as u8);
    match at / 26 {
        0 => own.into(),
        more => letters(more - 1) + &own.to_string(),
    }
}

/// Why a quote that opens a cell isn't closed.
enum Open {
    /// Nothing closes it: it is one more letter.
    Stray,
    /// What comes after the text would say.
    Unknown,
}

/// Where the quote at `from` is closed. What closes it ends its cell: another
/// quote with anything else after it says that this one opened none, and the
/// rows between them aren't its. `more` when the text goes on.
fn closing(text: &[u8], from: usize, ends: (u8, u8), more: bool) -> Result<usize, Open> {
    let (delimiter, end) = ends;
    let furthest = from + LONGEST;
    let mut at = from + 1;
    loop {
        let rest = text.get(at..furthest.min(text.len())).unwrap_or_default();
        let Some(next) = rest.iter().position(|&byte| byte == QUOTE) else {
            let unknown = more && text.len() < furthest;
            return Err(if unknown { Open::Unknown } else { Open::Stray });
        };
        at += next;
        match &text[at + 1..] {
            [QUOTE, ..] => at += 2,
            [byte, ..] if *byte == delimiter || *byte == end => return Ok(at),
            [b'\r', byte, ..] if *byte == end => return Ok(at),
            [] | [b'\r'] if more => return Err(Open::Unknown),
            [] | [b'\r'] => return Ok(at),
            _ => return Err(Open::Stray),
        }
    }
}

/// How many bytes of `text`, which begins with a record, are whole records.
/// `first` when it is the beginning of the file.
pub fn cut(text: &[u8], format: &Format, first: bool) -> usize {
    let begin = if first && format.mark { MARK.len() } else { 0 };
    let mut whole = 0;
    let mut at = begin.min(text.len());
    loop {
        let quote = text[at..].iter().position(|&byte| byte == QUOTE);
        let open = &text[at..quote.map_or(text.len(), |quote| at + quote)];
        if let Some(end) = open.iter().rposition(|&byte| byte == format.end) {
            whole = at + end + 1;
        }
        let Some(quote) = quote.map(|quote| at + quote) else {
            return whole;
        };
        // Only at the beginning of a cell does it open one.
        let before = (quote > begin).then(|| text[quote - 1]);
        let opens = before.is_none_or(|byte| byte == format.delimiter || byte == format.end);
        if !opens {
            at = quote + 1;
            continue;
        }
        at = match closing(text, quote, (format.delimiter, format.end), true) {
            Ok(close) => close + 1,
            Err(Open::Unknown) => return whole,
            Err(Open::Stray) => quote + 1,
        };
    }
}

/// A cell in the text it comes from.
struct Found {
    /// Without its quotes.
    at: Range<usize>,
    /// What follows its last quote, that goes with it.
    tail: Range<usize>,
    /// Some of its quotes are written twice.
    doubled: bool,
}

impl Found {
    fn written<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        let own = &text[self.at.clone()];
        if !self.doubled && self.tail.is_empty() {
            return own.into();
        }
        let mut cell = Vec::with_capacity(own.len() + self.tail.len());
        let mut rest = own.iter();
        while let Some(&byte) = rest.next() {
            cell.push(byte);
            if byte == QUOTE {
                rest.next();
            }
        }
        cell.extend_from_slice(&text[self.tail.clone()]);
        cell.into()
    }
}

/// Goes through whole records, one after another.
struct Scan<'a> {
    text: &'a [u8],
    delimiter: u8,
    end: u8,
    at: usize,
    /// The lines gone by.
    lines: u64,
    cells: Vec<Found>,
}

/// Where a record is and the line it begins at.
struct Record {
    at: Range<usize>,
    line: u64,
    open_quote: bool,
}

impl<'a> Scan<'a> {
    fn new(text: &'a [u8], format: &Format) -> Self {
        Self {
            text,
            delimiter: format.delimiter,
            end: format.end,
            at: 0,
            lines: 0,
            cells: Vec::new(),
        }
    }

    /// Where the cell that goes on at `from` ends.
    fn until(&self, from: usize) -> usize {
        let ends = |&byte: &u8| byte == self.delimiter || byte == self.end;
        let rest = &self.text[from..];
        from + rest.iter().position(ends).unwrap_or(rest.len())
    }

    /// The next record that isn't an empty line; its cells, in `cells`.
    fn next(&mut self) -> Option<Record> {
        let text = self.text;
        loop {
            match text.get(self.at..)? {
                [] => return None,
                [byte, ..] if *byte == self.end => self.at += 1,
                [b'\r', byte, ..] if *byte == self.end => self.at += 2,
                [b'\r'] => return None,
                _ => break,
            }
            self.lines += 1;
        }
        let (from, line) = (self.at, self.lines);
        let mut open_quote = false;
        self.cells.clear();
        loop {
            let begin = self.at;
            let ends = (self.delimiter, self.end);
            let quoted = text.get(begin) == Some(&QUOTE);
            let close = quoted
                .then(|| closing(text, begin, ends, false).ok())
                .flatten();
            open_quote |= quoted && close.is_none();
            let (at, tail) = match close {
                Some(close) => (begin + 1..close, close + 1..self.until(close + 1)),
                None => {
                    let end = self.until(begin);
                    (begin..end, end..end)
                }
            };
            let end = tail.end;
            let last = text.get(end) != Some(&self.delimiter);
            // Of the return and the line feed that end it.
            let shorter = last && self.end == b'\n' && text[begin..end].ends_with(b"\r");
            let trim =
                |range: Range<usize>| range.start..(range.end - shorter as usize).max(range.start);
            let cell = match close {
                Some(_) => {
                    let own = &text[at.clone()];
                    self.lines += own.iter().filter(|&&byte| byte == self.end).count() as u64;
                    Found {
                        doubled: own.contains(&QUOTE),
                        at,
                        tail: trim(tail),
                    }
                }
                None => Found {
                    at: trim(at),
                    tail,
                    doubled: false,
                },
            };
            self.cells.push(cell);
            self.at = (end + 1).min(text.len());
            if last {
                self.lines += 1;
                let end = end - shorter as usize;
                return Some(Record {
                    at: from..end,
                    line,
                    open_quote,
                });
            }
        }
    }
}

/// The text these bytes are: UTF-8, or else the Latin of Windows, which has
/// all of Latin-1.
fn decoded(bytes: &[u8]) -> Cow<'_, str> {
    str::from_utf8(bytes).map_or_else(
        |_| {
            bytes
                .iter()
                .map(|&byte| latin(byte))
                .collect::<String>()
                .into()
        },
        Cow::Borrowed,
    )
}

fn latin(byte: u8) -> char {
    const FROM_128: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => FROM_128[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// The rows of a part of the file.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    /// The text, and after it the cells it doesn't write as they are.
    pub text: String,
    /// Where each cell is in it, a row after another.
    pub cells: Vec<(u32, u32)>,
    /// The place of each row in this part, from 0, counting the unread ones.
    pub places: Vec<u32>,
    /// The first rows that couldn't be read, their lines from 0.
    pub unread: Vec<Unread>,
    pub unread_total: u64,
    /// The records there were, read or not, without the header.
    pub records: u64,
    pub lines: u64,
}

/// Reads whole records, less than 4 GB of them. `first` when they are the
/// first ones of the file.
pub fn read(mut text: Vec<u8>, format: &Format, first: bool) -> Rows {
    let mut rows = Rows::default();
    let mut extra: Vec<u8> = Vec::new();
    // The records that aren't UTF-8.
    let mut others = Vec::new();
    let begin = if first && format.mark { MARK.len() } else { 0 };
    let body = &text[begin..];
    let utf8 = str::from_utf8(body).is_ok();
    let mut scan = Scan::new(body, format);
    let mut header = first && format.header;
    while let Some(record) = scan.next() {
        let written = &body[record.at.clone()];
        // A row is all of one or all of the other.
        let other = !utf8 && str::from_utf8(written).is_err();
        if other {
            others.push(record.at.clone());
        }
        if std::mem::take(&mut header) {
            continue;
        }
        let place = rows.records as u32;
        rows.records += 1;
        // With one column a quote is a sign as any other: there is no doubt of
        // where its cell ends.
        let why = if record.open_quote && format.delimiter != NONE {
            Some(Why::Other(OPEN_QUOTE.into()))
        } else if scan.cells.len() != format.names.len() {
            Some(Why::Cells(scan.cells.len()))
        } else {
            None
        };
        if let Some(why) = why {
            rows.unread_total += 1;
            if rows.unread.len() < KEPT {
                rows.unread.push(Unread {
                    line: record.line,
                    text: decoded(written).chars().take(SHOWN).collect(),
                    why,
                });
            }
            continue;
        }
        rows.places.push(place);
        for cell in &scan.cells {
            let at = if other || cell.doubled || !cell.tail.is_empty() {
                let from = body.len() + extra.len();
                let bytes = cell.written(body);
                if other {
                    let text: String = bytes.iter().map(|&byte| latin(byte)).collect();
                    extra.extend_from_slice(text.as_bytes());
                } else {
                    extra.extend_from_slice(&bytes);
                }
                from..body.len() + extra.len()
            } else {
                cell.at.clone()
            };
            let place = |at: usize| (begin + at) as u32;
            rows.cells.push((place(at.start), place(at.end)));
        }
    }
    rows.lines = scan.lines;
    // Their cells are written again after the text; there, they are in the way.
    for other in others {
        for byte in &mut text[begin..][other] {
            if !byte.is_ascii() {
                *byte = b'?';
            }
        }
    }
    text.extend_from_slice(&extra);
    rows.text = String::from_utf8(text).unwrap_or_default();
    rows
}

/// A record as it is written in a file.
pub fn write(cells: &[Option<&str>], delimiter: u8, out: &mut Vec<u8>) {
    for (at, cell) in cells.iter().enumerate() {
        if at > 0 {
            out.push(delimiter);
        }
        let cell = cell.unwrap_or_default();
        let quoted = |byte: u8| byte == delimiter || matches!(byte, QUOTE | b'\n' | b'\r');
        // An only column without a value would be an empty line, no row.
        if cell.bytes().any(quoted) || cell.is_empty() && cells.len() == 1 {
            out.push(QUOTE);
            out.extend_from_slice(cell.replace('"', "\"\"").as_bytes());
            out.push(QUOTE);
        } else {
            out.extend_from_slice(cell.as_bytes());
        }
    }
    out.push(b'\n');
}

#[cfg(test)]
mod tests {
    use super::super::Why;
    use super::*;

    fn format(text: &[u8]) -> Format {
        look(text, true).unwrap()
    }

    /// Every row's cells, as text.
    fn cells(text: &[u8], format: &Format) -> (Vec<Vec<String>>, Rows) {
        let rows = read(text.to_vec(), format, true);
        let of = |&(from, to): &(u32, u32)| rows.text[from as usize..to as usize].to_string();
        let width = format.names.len().max(1);
        let all = rows
            .cells
            .chunks(width)
            .map(|row| row.iter().map(of).collect());
        let all = all.collect();
        (all, rows)
    }

    fn all(text: &[u8]) -> Vec<Vec<String>> {
        cells(text, &format(text)).0
    }

    #[test]
    fn the_delimiter_is_the_one_that_makes_the_same_cells_in_every_row() {
        assert_eq!(format(b"a,b\n1,2\n").delimiter, b',');
        assert_eq!(format(b"a\tb\n1\t2\n").delimiter, b'\t');
        assert_eq!(format(b"a|b\n1|2\n").delimiter, b'|');
        // Decimal commas and commas in a text don't fool it.
        let spain = b"n;amount;note\n1;1,5;a, b, c\n2;2,5;x\n3;4,5;y\n";
        assert_eq!(format(spain).delimiter, b';');
        assert_eq!(format(b"a,b\n1,\"x;y;z\"\n2,\"x;y;z\"\n").delimiter, b',');
        assert_eq!(format(b"only\none\ncolumn\n").names, ["only"]);
        // Nor do the ones between quotes, as many as they are in every row.
        let quoted = String::from("name;x\n") + &"\"a, b, c\";1\n".repeat(30);
        let quoted = format(quoted.as_bytes());
        assert_eq!(quoted.names, ["name", "x"]);
        // With all its quotes wrong it still isn't one column.
        assert_eq!(format(b"a;b\n\"1\" ;x\n\"2\" ;y\n").names, ["a", "b"]);
    }

    #[test]
    fn a_column_of_sentences_is_one() {
        let one = |text: &str| {
            let format = format(text.as_bytes());
            let (rows, read) = cells(text.as_bytes(), &format);
            assert_eq!(read.unread_total, 0, "{text:?}");
            assert_eq!((format.names.len(), rows.len() as u64), (1, read.records));
        };
        one("note\nhello, world\nyes\nno\n");
        one("note\nhello, world\ngood, bye\na, b, c\nyes; no\nwell\n");
        one("note\n\"Hi,\" she said, and left\nyes\nno\n");
        // Its decimals.
        one("price\n1,5\n2,5\n1.200,75\n");
        // A title over a table, or a header without a name, are no column.
        let titled = format(b"Report\nid;name\n1;Ana\n2;Eva\n3;Leo\n");
        assert_eq!(titled.delimiter, b';');
        assert_eq!(format(b"x\n1,a\n2,b\n").names, ["x", "B"]);
    }

    #[test]
    fn a_row_with_other_cells_never_makes_one_column() {
        let mut text = String::from("id;name;amount\n");
        for n in 1..=300 {
            text += &match n {
                120 => format!("{n};row {n}\n"),
                200 => format!("{n};row {n};{n},5;one too many\n"),
                _ => format!("{n};row {n};{n},5\n"),
            };
        }
        let format = format(text.as_bytes());
        assert_eq!(format.names, ["id", "name", "amount"]);
        let (rows, read) = cells(text.as_bytes(), &format);
        assert_eq!((rows.len(), read.records, read.unread_total), (298, 300, 2));
        assert_eq!(read.unread[0].line, 120);
        assert_eq!(read.unread[0].text, "120;row 120");
        assert_eq!(read.unread[0].why, Why::Cells(2));
        assert_eq!(read.unread[1].why, Why::Cells(4));
        assert_eq!((read.places[118], read.places[119]), (118, 120));
    }

    #[test]
    fn a_first_record_that_names_is_a_header() {
        assert!(format(b"id,name\n1,Ana\n").header);
        assert!(format(b"name,city\nAna,Lima\n").header);
        assert!(format(b"id,name\n").header);
        let none = format(b"1,Ana,2026-01-02\n2,Eva,2026-01-03\n");
        assert_eq!(
            (none.header, &none.names[..]),
            (false, &["A", "B", "C"].map(String::from)[..])
        );
        assert_eq!(all(b"1,Ana\n2,Eva\n").len(), 2);
        // A column for each year, and not a person's.
        assert!(format(b"country,2019,2020,2021\nPeru,1,2,3\n").header);
        assert!(!format(b"Ana,1987\nEva,1990\n").header);
    }

    #[test]
    fn names_are_all_there_and_all_different() {
        let named = |names: &[&str], width| {
            names_of(
                &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
                width,
            )
        };
        fn names_of(written: &[String], width: usize) -> Vec<String> {
            names(written, width)
        }
        assert_eq!(
            named(&["a", "", "a", "A", " a\nb "], 6),
            ["a", "B", "a 2", "A", "a b", "F"]
        );
        assert_eq!(named(&["B", ""], 2), ["B", "B 2"]);
        assert_eq!(named(&["a", "a", "a 2"], 3), ["a", "a 3", "a 2"]);
        let many = named(&[], 28);
        assert_eq!((&*many[25], &*many[26], &*many[27]), ("Z", "AA", "AB"));
        // A header with fewer or more names than there are cells.
        assert_eq!(format(b"a,b\n1,2,3\n4,5,6\n").names, ["a", "b", "C"]);
        assert_eq!(format(b"a,b,\n1,2\n4,5\n").names, ["a", "b"]);
    }

    #[test]
    fn cells_with_quotes_and_line_breaks() {
        let text =
            b"id,note\r\n1,\"two\r\nlines, and \"\"more\"\"\"\r\n2,5\" wide\r\n3,\"\"\r\n4,\"a\"";
        assert_eq!(
            all(text),
            [
                ["1", "two\r\nlines, and \"more\""],
                ["2", "5\" wide"],
                ["3", ""],
                ["4", "a"]
            ]
        );
        let broken = b"id,note\n1,\"a\nb\"\n\n2\n3,x\n";
        let (rows, read) = cells(broken, &format(broken));
        assert_eq!(rows.len(), 2);
        // Lines: header 0, the first row 1 and 2, an empty one 3.
        assert_eq!((read.unread[0].line, read.lines), (4, 6));
        assert_eq!(read.records, 3);
    }

    #[test]
    fn a_quote_that_never_ends_takes_one_row_and_not_the_rest() {
        let text = b"id,note\n1,x\n2,\"open\n3,y\n4,z\n";
        let (rows, read) = cells(text, &format(text));
        assert_eq!(rows.len(), 3);
        assert_eq!(read.unread[0].why, Why::Other(OPEN_QUOTE.into()));
        assert_eq!(
            (read.unread[0].line, &*read.unread[0].text),
            (2, "2,\"open")
        );
    }

    /// Each of these rows is told, alone, and the ones after it are all there.
    #[test]
    fn a_stray_quote_never_takes_the_rows_after_it() {
        let read = |text: &str| {
            let format = Format {
                delimiter: b',',
                end: b'\n',
                header: true,
                mark: false,
                names: vec!["id".into(), "note".into()],
            };
            let (rows, read) = cells(text.as_bytes(), &format);
            let told: Vec<_> = read
                .unread
                .iter()
                .map(|row| (row.line, &*row.text))
                .collect();
            assert!(
                read.unread
                    .iter()
                    .all(|row| row.why == Why::Other(OPEN_QUOTE.into()))
            );
            let ids: Vec<_> = rows.iter().map(|row| row[0].clone()).collect();
            (format!("{told:?}"), ids.join(" "), read.records)
        };
        let told = |row: &str| format!("{:?}", [(1, row)]);
        for (row, after) in [
            ("1,\"open", "2,y\n3,\"z\"\n"),
            ("1,\"open", "2,y\r\n3,\"z\"\r\n"),
            ("1,\"open", "2,\"\"\n3,\"z\""),
            ("1,\"open", "2,\"y\"\"y\"\n3,z"),
            ("\"open,1", "2,y\n3,z"),
            ("\"1\" ,b", "2,y\n3,\"z\"\n"),
            ("\"5\" pipe\",x", "2,y\n3,\"z\"\n"),
            ("1,\"a\"b", "2,y\n3,\"z\"\n"),
            ("1,\"a\" ", "2,y\n3,\"z\"\n"),
            ("1,\"a\"\rb", "2,y\n3,\"z\"\n"),
        ] {
            let text = format!("id,note\n{row}\n{after}");
            assert_eq!(read(&text), (told(row), "2 3".into(), 3), "{text:?}");
        }
        // Good ones, with their line breaks.
        let good = "id,note\n1,\"a\n,\"\"b\"\"\n\"\r\n\"2\",\"\"\n3,\"c\"";
        assert_eq!(read(good), ("[]".into(), "1 2 3".into(), 3));
    }

    #[test]
    fn a_part_is_cut_by_the_quotes_as_they_are_read() {
        let format = format(b"a,b\n1,2\n");
        // The stray one is known by the next, however little there is.
        assert_eq!(cut(b"1,\"x\n2,y\n3,\"z", &format, false), 9);
        assert_eq!(cut(b"1,\"x\" \n2,y\n", &format, false), 11);
        // Not yet if that return ends the line.
        assert_eq!(cut(b"0,0\n1,\"x\n2,\"\r", &format, false), 4);
        assert_eq!(cut(b"0,0\n1,\"x\n2,\"\r\n", &format, false), 14);
    }

    /// Any bytes, by parts of any size, are the rows of the whole.
    #[test]
    fn whatever_is_written_the_parts_are_the_whole() {
        let (mut seed, format) = (7u64, format(b"a,b\n1,2\n"));
        let mut next = |most: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % most
        };
        for _ in 0..3000 {
            let length = 1 + next(60);
            let text: Vec<u8> = (0..length)
                .map(|_| b"\"\"\"\n\n,,ab\r "[next(11) as usize])
                .collect();
            let whole = read(text.clone(), &format, false);
            let say = |rows: &Rows| -> Vec<String> {
                let cells = rows.cells.iter();
                cells
                    .map(|&(from, to)| rows.text[from as usize..to as usize].into())
                    .collect()
            };
            let (mut from, mut cells, mut unread, mut lines) = (0, vec![], 0, 0);
            while from < text.len() {
                let mut to = from;
                let end = loop {
                    to += 1 + next(12) as usize;
                    if to >= text.len() {
                        break text.len();
                    }
                    match cut(&text[from..to], &format, false) {
                        0 => {}
                        end => break from + end,
                    }
                };
                let part = read(text[from..end].to_vec(), &format, false);
                cells.extend(say(&part));
                unread += part.unread_total;
                lines += part.lines;
                from = end;
            }
            let all = (say(&whole), whole.unread_total, whole.lines);
            assert_eq!(
                (cells, unread, lines),
                all,
                "{:?}",
                String::from_utf8_lossy(&text)
            );
        }
    }

    #[test]
    fn rows_that_are_not_utf8_are_read_as_latin() {
        let text = b"id,city\n1,M\xe1laga\n2,Le\xf3n \x80\n3,\xc3\x91u\n";
        assert_eq!(all(text), [["1", "Málaga"], ["2", "León €"], ["3", "Ñu"]]);
        assert_eq!(all(b"a,b\n\"M\xe1\"\"l\",2\n"), [["Má\"l", "2"]]);
        assert_eq!(format(b"a\xf1o,b\n1,2\n").names, ["año", "b"]);
    }

    #[test]
    fn marks_old_ends_and_what_is_no_text() {
        let marked = b"\xef\xbb\xbfid,name\n1,Ana\n";
        assert_eq!(
            (format(marked).mark, &*format(marked).names[0]),
            (true, "id")
        );
        assert_eq!(all(marked), [["1", "Ana"]]);
        let quoted = b"\xef\xbb\xbf\"id\",name\n1,Ana\n";
        assert_eq!(format(quoted).names, ["id", "name"]);
        assert_eq!(all(b"id,name\r1,Ana\r2,Eva"), [["1", "Ana"], ["2", "Eva"]]);
        assert_eq!(look(b"\x89PNG\0\0\0\x0d", true), Err(NotText));
        assert_eq!(look(b"\xff\xfea\0,\0b\0", true), Err(NotText));
    }

    #[test]
    fn nothing_and_only_a_header() {
        assert!(format(b"").names.is_empty());
        assert!(format(b"\xef\xbb\xbf\n\n").names.is_empty());
        let (rows, read) = cells(b"id,name", &format(b"id,name"));
        assert_eq!((rows.len(), read.records), (0, 0));
    }

    #[test]
    fn a_part_ends_where_a_record_does() {
        let format = format(b"a,b\n1,2\n");
        assert_eq!(cut(b"1,2\n3,\"x\ny\"\n4,5", &format, false), 12);
        assert_eq!(cut(b"1,2\n3,\"x\ny", &format, false), 4);
        // It isn't known yet if that quote is the last one.
        assert_eq!(cut(b"1,2\n3,\"x\ny\"", &format, false), 4);
        assert_eq!(cut(b"1,5\"\n2,3\n", &format, false), 9);
        assert_eq!(cut(b"1,2", &format, false), 0);
    }

    #[test]
    fn a_file_read_by_parts_is_the_same_file() {
        let mut text = String::from("id,note,x\n");
        for n in 0..400 {
            text += &match n % 7 {
                0 => format!("{n},\"a\n{n}\"\"\",1\n"),
                3 => format!("{n},5\",2\n"),
                5 => format!("{n}\n"),
                _ => format!("{n},plain,\n"),
            };
        }
        let format = format(text.as_bytes());
        let (whole, read_whole) = cells(text.as_bytes(), &format);
        for size in [64, 333, 1000] {
            let (mut rest, mut rows, mut lines, mut unread) =
                (text.as_bytes(), Vec::new(), 0, Vec::new());
            while !rest.is_empty() {
                let end = if rest.len() <= size {
                    rest.len()
                } else {
                    cut(&rest[..size], &format, false)
                };
                assert!(end > 0);
                let part = rest[..end].to_vec();
                let read = read(part, &format, rest.len() == text.len());
                rows.extend(read.cells.chunks(3).map(|row| {
                    row.iter()
                        .map(|&(a, b)| read.text[a as usize..b as usize].to_string())
                        .collect::<Vec<_>>()
                }));
                unread.extend(read.unread.iter().map(|row| row.line + lines));
                lines += read.lines;
                rest = &rest[end..];
            }
            assert_eq!(rows, whole);
            assert_eq!(lines, read_whole.lines);
            assert_eq!(
                unread,
                read_whole
                    .unread
                    .iter()
                    .map(|row| row.line)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn what_is_written_is_read_back() {
        let rows = [
            [Some("a,b"), Some("\"q\""), None],
            [Some("two\nlines"), Some(" x "), Some("ñ")],
        ];
        let mut out = b"x,y,z\n".to_vec();
        rows.iter().for_each(|row| write(row, b',', &mut out));
        assert_eq!(
            all(&out),
            [["a,b", "\"q\"", ""], ["two\nlines", " x ", "ñ"]]
        );
        // A column alone and empty isn't an empty line, that is no row.
        let mut one = b"x\n".to_vec();
        write(&[None], b',', &mut one);
        assert_eq!(all(&one).len(), 1);
    }
}
