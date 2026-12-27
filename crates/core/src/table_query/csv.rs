//! Reading the text of a CSV: how it separates its cells, where a record
//! ends, and its cells one by one, each row that can't be read with its line.
//! It takes any part of a file that begins and ends with a record, so several
//! are read at once.

use super::{
    Unread, Why,
    kinds::{Guess, settle},
};
use std::{borrow::Cow, collections::HashSet, ops::Range};

/// How a file is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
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

const QUOTE: u8 = b'"';
const MARK: &[u8] = b"\xef\xbb\xbf";
/// A cell between quotes is no longer than this: past it, its first quote is
/// one that was never closed.
const LONGEST: usize = 4 << 20;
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
        delimiter: b',',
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
        let counts: Vec<usize> = records(text, &tried, whole).map(|row| row.len()).collect();
        let (width, alike) = usual(&counts);
        let share = alike as f64 / counts.len().max(1) as f64;
        if width > 1 && (share > best.0 * 1.1 || share > best.0 * 0.9 && width > best.1) {
            best = (share, width);
            format.delimiter = delimiter;
        }
    }

    let rows: Vec<Vec<String>> = records(text, &format, whole).collect();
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

/// The first records of a sample, as text and whatever their cells.
fn records<'a>(
    text: &'a [u8],
    format: &'a Format,
    whole: bool,
) -> impl Iterator<Item = Vec<String>> + 'a {
    // A record longer than the sample is read as far as it goes.
    let end = match cut(text, format, false) {
        _ if whole => text.len(),
        0 => text.len(),
        end => end,
    };
    let mut scan = Scan::new(&text[..end], format);
    std::iter::from_fn(move || {
        scan.next()?;
        let cell = |cell: &Found| decoded(&cell.written(scan.text)).into_owned();
        Some(scan.cells.iter().map(cell).collect())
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

/// Where the quote at `from` is closed, if it is.
fn closing(text: &[u8], from: usize) -> Option<usize> {
    let end = text.len().min(from + LONGEST);
    let mut at = from + 1;
    loop {
        at += text.get(at..end)?.iter().position(|&byte| byte == QUOTE)?;
        if text.get(at + 1) != Some(&QUOTE) {
            return Some(at);
        }
        at += 2;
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
        at = match closing(text, quote) {
            _ if !opens => quote + 1,
            // Its other half, or what closes it, may come next.
            Some(close) if close + 1 == text.len() => return whole,
            Some(close) => close + 1,
            None if text.len() < quote + LONGEST => return whole,
            None => quote + 1,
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
            let quoted = (text.get(begin) == Some(&QUOTE)).then(|| closing(text, begin));
            open_quote |= quoted == Some(None);
            let (at, tail) = match quoted.flatten() {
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
            let cell = match quoted.flatten() {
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
        let why = if record.open_quote {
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
        let text = b"id,note\r\n1,\"two\r\nlines, and \"\"more\"\"\"\r\n2,5\" wide\r\n3,\"\"\r\n4,\"a\"b\r\n";
        assert_eq!(
            all(text),
            [
                ["1", "two\r\nlines, and \"more\""],
                ["2", "5\" wide"],
                ["3", ""],
                ["4", "ab"]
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
