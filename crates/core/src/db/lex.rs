//! The words of a statement as each engine cuts them: what is inside a text,
//! a name in quotes or a comment is never taken for a word of the language.

use super::model::Engine;
use std::borrow::Cow;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    /// Where it begins, in bytes.
    pub at: usize,
}

impl Token<'_> {
    pub fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// Whether it is this word, given in capitals.
    pub fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    pub fn is_mark(&self, mark: &str) -> bool {
        self.kind == Kind::Mark && self.text == mark
    }

    /// The name it gives, small and without its quotes.
    pub fn name(&self) -> Option<String> {
        match self.kind {
            Kind::Word => Some(self.text.to_lowercase()),
            Kind::Name => {
                let mut inside = self.text.chars();
                let open = inside.next()?;
                inside.next_back();
                let close = if open == '[' { ']' } else { open };
                let twice = format!("{close}{close}");
                let name = inside.as_str().replace(&twice, &close.to_string());
                Some(name.to_lowercase())
            }
            _ => None,
        }
    }
}

/// Whether the word at that place, among the ones that aren't comments, is a
/// name because of the dot before it. For MySQL only when it touches it: in
/// `@a. INTO` the variable is `a.`, and the word is one of the language.
pub fn after_dot(engine: Engine, words: &[Token<'_>], at: usize) -> bool {
    let before = at.checked_sub(1).map(|at| &words[at]);
    before.is_some_and(|dot| {
        dot.is_mark(".") && (engine != Engine::MySql || dot.end() == words[at].at)
    })
}

/// A text, a name or a comment that has no end: where it begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unclosed(pub usize);

fn in_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

/// Cuts a statement, comments among its words. MySQL is taken with its
/// backslashes and its `"` for texts, SQLite and PostgreSQL as the standard:
/// the drivers leave their sessions so.
pub fn tokens(engine: Engine, text: &str) -> Result<Vec<Token<'_>>, Unclosed> {
    let bytes = text.as_bytes();
    let mysql = engine == Engine::MySql;
    let postgres = engine == Engine::Postgres;
    let mut all: Vec<Token<'_>> = Vec::new();
    // Where the last `E` text ended, while only comments came after it.
    let mut escapes: Option<usize> = None;
    let mut at = 0;
    while at < bytes.len() {
        let next = bytes.get(at + 1).copied();
        // An `E` against its text, which is a word already.
        let escaped = all.last().is_some_and(|before| {
            before.kind == Kind::Word && before.end() == at && before.text.eq_ignore_ascii_case("e")
        });
        let escaped = escaped || goes_on(text, escapes, at)?;
        let (kind, end) = match bytes[at] {
            byte if byte.is_ascii_whitespace() || byte == 0x0b => {
                at += 1;
                continue;
            }
            // The mark of a file's beginning, for it a blank anywhere.
            0xef if engine == Engine::Sqlite && bytes[at..].starts_with(b"\xef\xbb\xbf") => {
                at += 3;
                continue;
            }
            b'-' if next == Some(b'-') && (!mysql || dashes_comment(bytes, at)) => {
                (Kind::Comment, line_end(bytes, at, postgres))
            }
            b'#' if mysql => (Kind::Comment, line_end(bytes, at, false)),
            b'/' if next == Some(b'*') => {
                let end = comment_end(bytes, at, postgres).ok_or(Unclosed(at))?;
                (Kind::Comment, end)
            }
            quote @ b'\'' => {
                let backslashes = mysql || postgres && escaped;
                let end = quoted_end(bytes, at, quote, backslashes);
                (Kind::Text, end.ok_or(Unclosed(at))?)
            }
            quote @ b'"' => {
                let end = quoted_end(bytes, at, quote, mysql).ok_or(Unclosed(at))?;
                (if mysql { Kind::Text } else { Kind::Name }, end)
            }
            quote @ b'`' if !postgres => {
                let end = quoted_end(bytes, at, quote, false).ok_or(Unclosed(at))?;
                (Kind::Name, end)
            }
            b'[' if engine == Engine::Sqlite => {
                let close = bytes[at..].iter().position(|byte| *byte == b']');
                (Kind::Name, at + close.ok_or(Unclosed(at))? + 1)
            }
            b'$' if postgres && let Some(end) = dollar_end(text, at)? => (Kind::Text, end),
            // Its `NULL`, which ends there: `\NINTO` is two words.
            b'\\' if mysql && next == Some(b'N') => (Kind::Number, at + 2),
            byte if byte.is_ascii_digit() => (Kind::Number, number_end(bytes, at, !mysql)),
            byte if in_word(byte) && byte != b'$' => {
                let long = bytes[at..].iter().position(|byte| !in_word(*byte));
                (Kind::Word, at + long.unwrap_or(bytes.len() - at))
            }
            _ => (Kind::Mark, at + 1),
        };
        if kind != Kind::Comment {
            escapes = (postgres && escaped && kind == Kind::Text).then_some(end);
        }
        all.push(Token {
            kind,
            text: &text[at..end],
            at,
        });
        at = end;
    }
    Ok(all)
}

/// The same statement of MySQL with a blank between a `/` or a `-` and the
/// quote that touches it. The driver looks for `:names` to give a value to, and
/// there it doesn't see that a text begins: `6/'3:pm'`.
pub fn apart(text: &str) -> Cow<'_, str> {
    let all = tokens(Engine::MySql, text).unwrap_or_default();
    let mut out = Cow::Borrowed(text);
    // From the end: the places of the others stay.
    for two in all.windows(2).rev() {
        let (mark, next) = (&two[0], &two[1]);
        let quote = matches!(next.kind, Kind::Text | Kind::Name);
        // `--` too, or with its blank it would be a comment.
        let dashes = || mark.is_mark("-") && next.is_mark("-");
        if mark.end() == next.at && (quote && (mark.is_mark("/") || mark.is_mark("-")) || dashes())
        {
            out.to_mut().insert(next.at, ' ');
        }
    }
    out
}

/// `--` is a comment for MySQL only before a blank; `1--1` is a sum.
fn dashes_comment(bytes: &[u8], at: usize) -> bool {
    bytes
        .get(at + 2)
        .is_none_or(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
}

/// Whether a text that begins there is more of the `E` one that ended at
/// `escapes`: PostgreSQL joins two with a new line between them, and the
/// backslashes of the first are the second's too. Any other two together are
/// wrong there: nobody guesses how they are cut.
fn goes_on(text: &str, escapes: Option<usize>, at: usize) -> Result<bool, Unclosed> {
    let Some(from) = escapes.filter(|_| text.as_bytes()[at] == b'\'') else {
        return Ok(false);
    };
    let between = &text[from..at];
    let joined = between.contains(['\n', '\r']) && !between.contains("/*");
    joined.then_some(true).ok_or(Unclosed(at))
}

/// PostgreSQL ends a line at a lone return too; the others go on.
fn line_end(bytes: &[u8], at: usize, returns: bool) -> usize {
    let ends = |byte: &u8| *byte == b'\n' || returns && *byte == b'\r';
    let long = bytes[at..].iter().position(ends);
    at + long.unwrap_or(bytes.len() - at)
}

fn comment_end(bytes: &[u8], at: usize, nested: bool) -> Option<usize> {
    let mut deep = 1;
    let mut at = at + 2;
    loop {
        match (bytes.get(at)?, bytes.get(at + 1)?) {
            (b'*', b'/') => {
                deep -= 1;
                at += 2;
                if deep == 0 {
                    return Some(at);
                }
            }
            (b'/', b'*') if nested => {
                deep += 1;
                at += 2;
            }
            _ => at += 1,
        }
    }
}

/// Twice the quote is the quote.
fn quoted_end(bytes: &[u8], at: usize, quote: u8, backslashes: bool) -> Option<usize> {
    let mut at = at + 1;
    loop {
        match *bytes.get(at)? {
            b'\\' if backslashes => at += 2,
            byte if byte == quote => {
                if bytes.get(at + 1) != Some(&quote) {
                    return Some(at + 1);
                }
                at += 2;
            }
            _ => at += 1,
        }
    }
}

/// The end of a `$tag$ … $tag$` that begins there, if one does.
fn dollar_end(text: &str, at: usize) -> Result<Option<usize>, Unclosed> {
    let rest = &text[at + 1..];
    let Some(tag) = rest.find('$') else {
        return Ok(None);
    };
    let bytes = &rest.as_bytes()[..tag];
    let is_tag = bytes.iter().all(|byte| in_word(*byte) && *byte != b'$')
        && !bytes.first().is_some_and(u8::is_ascii_digit);
    if !is_tag {
        return Ok(None);
    }
    let mark = &text[at..at + tag + 2];
    let from = at + mark.len();
    match text[from..].find(mark) {
        Some(end) => Ok(Some(from + end + mark.len())),
        None => Err(Unclosed(at)),
    }
}

/// Only what is of the number: `1INTO` is a number and a word. With `groups`,
/// `1_000` is one too, as for PostgreSQL 16 and SQLite 3.46: the dot of
/// `1_000. INTO` would make a name of the word otherwise.
fn number_end(bytes: &[u8], at: usize, groups: bool) -> usize {
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let digits = |from: usize| {
        let mut end = from;
        loop {
            if digit(end) {
                end += 1;
            } else if groups && end > from && bytes.get(end) == Some(&b'_') && digit(end + 1) {
                end += 2;
            } else {
                return end;
            }
        }
    };
    let mut end = digits(at);
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        if digit(end + 1 + sign) {
            end = digits(end + 1 + sign);
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(engine: Engine, text: &str) -> Vec<(Kind, &str)> {
        let all = tokens(engine, text).unwrap();
        for token in &all {
            assert_eq!(&text[token.at..token.end()], token.text);
        }
        all.iter().map(|token| (token.kind, token.text)).collect()
    }

    #[test]
    fn what_is_in_quotes_is_no_word() {
        use Engine::*;
        use Kind::*;
        assert_eq!(
            cut(Postgres, "a'b;''c' \"d;\"\"e\" $x$ ; $y$ $x$ $$;$$ $1"),
            [
                (Word, "a"),
                (Text, "'b;''c'"),
                (Name, "\"d;\"\"e\""),
                (Text, "$x$ ; $y$ $x$"),
                (Text, "$$;$$"),
                (Mark, "$"),
                (Number, "1"),
            ]
        );
        // A backslash is one more letter, but after an `E` or for MySQL.
        assert_eq!(
            cut(Postgres, r"'\' ; E'\' ;'"),
            [(Text, r"'\'"), (Mark, ";"), (Word, "E"), (Text, r"'\' ;'")]
        );
        assert_eq!(cut(MySql, r#"'\' ;' "\" ;""#).len(), 2);
        assert_eq!(cut(MySql, "`a;``b`"), [(Name, "`a;``b`")]);
        assert_eq!(cut(Sqlite, "[a;b] `c;`"), [(Name, "[a;b]"), (Name, "`c;`")]);
        // With a dollar in the middle it is a name.
        assert_eq!(cut(Postgres, "a$b$c"), [(Word, "a$b$c")]);
    }

    #[test]
    fn comments_end_where_each_engine_says() {
        use Engine::*;
        let kinds = |engine, text| -> Vec<Kind> {
            cut(engine, text)
                .into_iter()
                .map(|(kind, _)| kind)
                .collect()
        };
        use Kind::*;
        assert_eq!(kinds(Postgres, "/* a /* b */ ; */ x"), [Comment, Word]);
        assert_eq!(kinds(Sqlite, "/* a /* b */ x"), [Comment, Word]);
        assert_eq!(kinds(MySql, "1--1"), [Number, Mark, Mark, Number]);
        assert_eq!(kinds(MySql, "1-- 1"), [Number, Comment]);
        assert_eq!(kinds(Postgres, "1--1\n2"), [Number, Comment, Number]);
        assert_eq!(kinds(MySql, "# ;\nx"), [Comment, Word]);
        assert_eq!(kinds(Postgres, "a # b"), [Word, Mark, Word]);
    }

    /// The rules of its own lexer (`scan.l`) that could part from these.
    #[test]
    fn postgres_is_cut_as_its_own_lexer_does() {
        let cut = |text| -> Vec<&str> {
            cut(Engine::Postgres, text)
                .into_iter()
                .map(|(_, text)| text)
                .collect()
        };
        for (text, words) in [
            // An operator ends where a comment begins inside of it.
            (
                "1 @--\n2*/*x*/3",
                &["1", "@", "--", "2", "*", "/*x*/", "3"][..],
            ),
            ("--a\rb--c\r\nd", &["--a", "b", "--c", "d"]),
            ("/*/ */ x", &["/*/ */", "x"]),
            ("/* /*/ */ */ x", &["/* /*/ */ */", "x"]),
            ("/***/ x", &["/***/", "x"]),
            // A dollar goes on a name, and never on a number.
            ("a$b$'$b$'", &["a$b$", "'$b$'"]),
            ("1$a$ ' $a$", &["1", "$a$ ' $a$"]),
            ("$1$a$ ' $a$", &["$", "1", "$a$ ' $a$"]),
            ("$a$ $b$a$ x", &["$a$ $b$a$", "x"]),
            ("$é$ $$ ' $é$", &["$é$ $$ ' $é$"]),
            // Only an `E` by itself keeps the backslashes of its text.
            (r"aE'\' x", &["aE", r"'\'", "x"]),
            (r"0x1E'\' x", &["0", "x1E", r"'\'", "x"]),
            (r"U&'\' x", &["U", "&", r"'\'", "x"]),
            (r"n'\' x", &["n", r"'\'", "x"]),
            (r"E'\\' x", &["E", r"'\\'", "x"]),
            ("E'a'\n'\\'' x", &["E", "'a'", "'\\''", "x"]),
            ("E'a', '\\' x", &["E", "'a'", ",", "'\\'", "x"]),
            ("\u{feff}a", &["\u{feff}a"]),
        ] {
            assert_eq!(cut(text), words, "{text:?}");
        }
    }

    #[test]
    fn the_others_have_their_own_blanks_and_lines() {
        use Kind::*;
        // One of the marks of a file is a blank for SQLite, where a word
        // could begin, and a letter for the rest.
        assert_eq!(cut(Engine::Sqlite, "\u{feff}a"), [(Word, "a")]);
        assert_eq!(cut(Engine::Sqlite, "a\u{feff}"), [(Word, "a\u{feff}")]);
        assert_eq!(cut(Engine::MySql, "\u{feff}a"), [(Word, "\u{feff}a")]);
        for engine in [Engine::Sqlite, Engine::MySql] {
            assert_eq!(cut(engine, "-- a\rb"), [(Comment, "-- a\rb")]);
        }
        assert_eq!(cut(Engine::MySql, "--\u{7f}a"), [(Comment, "--\u{7f}a")]);
    }

    #[test]
    fn what_has_no_end_says_where_it_begins() {
        for (engine, text, at) in [
            (Engine::Postgres, "a 'b", 2),
            (Engine::Postgres, "a /* /* */", 2),
            (Engine::Postgres, "$a$ b $$", 0),
            (Engine::MySql, r"'a\'", 0),
            (Engine::Sqlite, "x [a", 2),
        ] {
            assert_eq!(tokens(engine, text), Err(Unclosed(at)), "{text}");
        }
    }

    #[test]
    fn a_number_lets_go_of_the_word_after_it() {
        let words = |text| -> Vec<&str> {
            cut(Engine::Postgres, text)
                .into_iter()
                .map(|(_, text)| text)
                .collect()
        };
        assert_eq!(words("1INTO"), ["1", "INTO"]);
        assert_eq!(words("1.5e-3into"), ["1.5e-3", "into"]);
        assert_eq!(words("1.into"), ["1.", "into"]);
        assert_eq!(words("1e"), ["1", "e"]);
        assert_eq!(words("1_000.into"), ["1_000.", "into"]);
        assert_eq!(words("1_0.0_1e1_0into"), ["1_0.0_1e1_0", "into"]);
        assert_eq!(words("1_a 1__0 1_"), ["1", "_a", "1", "__0", "1", "_"]);
        // There it is a name.
        let mysql = cut(Engine::MySql, "1_000");
        assert_eq!(mysql, [(Kind::Number, "1"), (Kind::Word, "_000")]);
    }

    #[test]
    fn a_dot_makes_a_name_of_the_word_after_it() {
        for (text, others, mysql) in [
            ("a.b", true, true),
            ("a .b", true, true),
            ("a. b", true, false),
            ("a./**/b", true, false),
            ("a b", false, false),
        ] {
            for (engine, is) in [
                (Engine::Postgres, others),
                (Engine::Sqlite, others),
                (Engine::MySql, mysql),
            ] {
                let mut words = tokens(engine, text).unwrap();
                words.retain(|token| token.kind != Kind::Comment);
                let last = words.len() - 1;
                assert_eq!(after_dot(engine, &words, last), is, "{engine:?} {text}");
            }
        }
        assert!(!after_dot(
            Engine::Postgres,
            &tokens(Engine::Postgres, "a").unwrap(),
            0
        ));
    }

    #[test]
    fn a_quote_is_set_apart_from_its_mark() {
        for (text, is) in [
            ("SELECT 6/'3:pm'", "SELECT 6/ '3:pm'"),
            ("6-\"a\"-`b`", "6- \"a\"- `b`"),
            // Never a comment that wasn't there.
            ("6--'a'", "6- - 'a'"),
            ("6---'a'", "6- - - 'a'"),
        ] {
            assert_eq!(apart(text), is);
            let marks = |text| cut(Engine::MySql, text).len();
            assert_eq!(marks(text), marks(is));
        }
        for same in ["6 / 'a'", "6/*'a'*/", "'6/''a'", "6-- 'a'", "'a", "ñ-1/a"] {
            assert_eq!(apart(same), same);
        }
    }

    #[test]
    fn a_name_loses_its_quotes() {
        let name = |engine, text| tokens(engine, text).unwrap()[0].name().unwrap();
        assert_eq!(name(Engine::Postgres, "\"A\"\"b\""), "a\"b");
        assert_eq!(name(Engine::Sqlite, "[A b]"), "a b");
        assert_eq!(name(Engine::MySql, "`ñ`"), "ñ");
    }
}
