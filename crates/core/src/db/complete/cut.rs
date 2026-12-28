//! A text cut in its words, whatever it lacks: what has no end goes to the
//! end of the text.

use crate::db::model::Engine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A name or a word of the language, without quotes.
    Word,
    /// A name in quotes.
    Name,
    Text,
    Number,
    /// One character of anything else.
    Mark,
    Comment,
}

#[derive(Clone, Copy, Debug)]
pub struct Piece<'a> {
    pub kind: Kind,
    pub text: &'a str,
    /// Where it begins, in bytes.
    pub at: usize,
    /// It is in quotes, or a comment, and has its end.
    pub closed: bool,
}

impl Piece<'_> {
    pub fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// Whether it is this word or mark.
    pub fn is(&self, what: &str) -> bool {
        matches!(self.kind, Kind::Word | Kind::Mark) && self.text.eq_ignore_ascii_case(what)
    }

    /// The name it gives, without its quotes.
    pub fn name(&self) -> Option<String> {
        match self.kind {
            Kind::Word => Some(self.text.into()),
            Kind::Name => {
                let open = self.text.chars().next()?;
                let close = if open == '[' { ']' } else { open };
                let inside = &self.text[open.len_utf8()..];
                let inside = match self.closed {
                    true => inside.strip_suffix(close).unwrap_or(inside),
                    false => inside,
                };
                Some(inside.replace(&format!("{close}{close}"), &close.to_string()))
            }
            _ => None,
        }
    }
}

fn in_word(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}

pub fn pieces(engine: Engine, text: &str) -> Vec<Piece<'_>> {
    let mut all: Vec<Piece<'_>> = Vec::new();
    let mut at = 0;
    while let Some(first) = text[at..].chars().next() {
        if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        }
        // An `E` against its text, which is a word already.
        let escaped = all
            .last()
            .is_some_and(|last| last.end() == at && last.is("e"));
        let (kind, end) = one(engine, &text[at..], first, escaped);
        let length = end.unwrap_or(text.len() - at);
        all.push(Piece {
            kind,
            text: &text[at..at + length],
            at,
            closed: end.is_some(),
        });
        at += length;
    }
    all
}

/// The kind of what `rest` begins with, and its length when it has an end.
fn one(engine: Engine, rest: &str, first: char, escaped: bool) -> (Kind, Option<usize>) {
    let (mysql, postgres) = (engine == Engine::MySql, engine == Engine::Postgres);
    let mongo = engine == Engine::Mongo;
    let run = |from: usize, of: fn(char) -> bool| {
        let long = rest[from..].find(|c| !of(c));
        Some(long.map_or(rest.len(), |long| from + long))
    };
    // A comment to the end of the line has an end wherever it is: at the end
    // of the text the cursor is still in it.
    let line = rest.find('\n');
    match first {
        '"' if mongo => (Kind::Text, quoted(rest, '"', true)),
        '-' if rest.starts_with("--") && !mongo => (Kind::Comment, line),
        '#' if mysql => (Kind::Comment, line),
        '/' if rest.starts_with("/*") => (Kind::Comment, comment(rest, postgres)),
        '\'' if !mongo => (Kind::Text, quoted(rest, '\'', mysql || postgres && escaped)),
        '"' if mysql => (Kind::Text, quoted(rest, '"', true)),
        '"' => (Kind::Name, quoted(rest, '"', false)),
        '`' if !postgres => (Kind::Name, quoted(rest, '`', false)),
        '[' if engine == Engine::Sqlite => (Kind::Name, rest.find(']').map(|end| end + 1)),
        '$' if postgres => match dollars(rest) {
            Some(mark) => {
                let end = rest[mark..].find(&rest[..mark]);
                (Kind::Text, end.map(|end| end + mark * 2))
            }
            None => (Kind::Mark, Some(1)),
        },
        c if c.is_ascii_digit() => (Kind::Number, run(0, |c| c == '.' || in_word(c))),
        c if in_word(c) => (Kind::Word, run(0, in_word)),
        c => (Kind::Mark, Some(c.len_utf8())),
    }
}

/// The length of the `$tag$` that `rest` begins with, if it does.
fn dollars(rest: &str) -> Option<usize> {
    let tag = rest[1..].find('$')?;
    let inside = &rest[1..1 + tag];
    let is_tag = inside.chars().all(in_word) && !inside.starts_with(|c: char| c.is_ascii_digit());
    is_tag.then_some(tag + 2)
}

/// Twice the quote is the quote.
fn quoted(rest: &str, quote: char, backslashes: bool) -> Option<usize> {
    let mut letters = rest.char_indices().skip(1).peekable();
    while let Some((at, c)) = letters.next() {
        if c == '\\' && backslashes {
            letters.next();
        } else if c == quote && letters.next_if(|(_, next)| *next == quote).is_none() {
            return Some(at + quote.len_utf8());
        }
    }
    None
}

fn comment(rest: &str, nested: bool) -> Option<usize> {
    let (mut deep, mut at) = (1, 2);
    loop {
        let close = rest[at..].find("*/")?;
        let open = rest[at..].find("/*").filter(|open| nested && *open < close);
        match open {
            Some(open) => (deep, at) = (deep + 1, at + open + 2),
            None => (deep, at) = (deep - 1, at + close + 2),
        }
        if deep == 0 {
            return Some(at);
        }
    }
}
