//! TypeScript and JavaScript as a list of tokens, without comments and with
//! each bracket next to its pair. Nothing is run.

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A name or a keyword.
    Word,
    /// A string with nothing worked out in it.
    Text,
    /// A number or a regular expression.
    Other,
    Sign,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Token {
    pub kind: Kind,
    from: usize,
    to: usize,
    /// It starts a line.
    pub first: bool,
    /// Its pair, for a bracket; itself for the rest.
    pub pair: usize,
    /// The bracket it is in; [`NONE`] outside every one.
    pub within: usize,
}

pub(super) const NONE: usize = usize::MAX;

/// Why a file has no tokens to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bad {
    /// Its brackets or its strings don't end: it isn't what it seems.
    Broken,
    Minified,
}

/// The most code a line has when a person writes it; strings apart, for a
/// picture kept in one is long too.
const LONGEST_LINE: usize = 3_000;

pub(super) struct Tokens {
    text: String,
    pub list: Vec<Token>,
}

/// The longest first: each is read whole.
const SIGNS: [&str; 24] = [
    "...", "===", "!==", "&&=", "||=", "??=", "=>", "?.", "==", "!=", "<=", ">=", "&&", "||", "??",
    "++", "--", "+=", "-=", "*=", "/=", "%=", "|=", "&=",
];

/// The words an expression goes on after, so a `/` there starts a regular
/// expression and a `(` groups.
pub(super) const OPERATORS: [&str; 17] = [
    "return",
    "typeof",
    "await",
    "case",
    "in",
    "of",
    "void",
    "delete",
    "yield",
    "throw",
    "else",
    "do",
    "default",
    "instanceof",
    "new",
    "extends",
    "export",
];

/// The words whose parentheses hold what they ask.
pub(super) const ASKS: [&str; 6] = ["if", "while", "for", "switch", "with", "catch"];

struct Lexer {
    tokens: Tokens,
    at: usize,
    first: bool,
    open: Vec<usize>,
    /// The code of this line so far.
    line: usize,
}

impl Tokens {
    pub fn read(text: String) -> Result<Self, Bad> {
        let mut lexer = Lexer {
            tokens: Self {
                text,
                list: Vec::new(),
            },
            at: 0,
            first: true,
            open: Vec::new(),
            line: 0,
        };
        lexer.run()?;
        Ok(lexer.tokens)
    }

    /// What it says; nothing past the end.
    pub fn at(&self, at: usize) -> &str {
        self.list
            .get(at)
            .map_or("", |token| &self.text[token.from..token.to])
    }

    pub fn is(&self, at: usize, sign: &str) -> bool {
        self.list
            .get(at)
            .is_some_and(|token| token.kind != Kind::Text)
            && self.at(at) == sign
    }

    pub fn any(&self, at: usize, signs: &[&str]) -> bool {
        signs.iter().any(|sign| self.is(at, sign))
    }

    pub fn is_word(&self, at: usize) -> bool {
        self.list
            .get(at)
            .is_some_and(|token| token.kind == Kind::Word)
    }

    /// A string's own text. None for one with escapes, or for no string.
    pub fn text(&self, at: usize) -> Option<&str> {
        let token = self.list.get(at)?;
        let text = self.at(at);
        (token.kind == Kind::Text && !text.contains('\\')).then(|| &text[1..text.len() - 1])
    }

    /// What closes the bracket at `at`.
    pub fn pair(&self, at: usize) -> usize {
        self.list[at].pair
    }

    /// Whether what ends at `at` is a value, so a `(` after it calls it.
    pub fn ends_value(&self, at: usize) -> bool {
        let Some(token) = self.list.get(at) else {
            return false;
        };
        match token.kind {
            Kind::Word => !OPERATORS.contains(&self.at(at)) && !ASKS.contains(&self.at(at)),
            Kind::Text | Kind::Other => true,
            Kind::Sign => {
                let closes = matches!(self.at(at), ")" | "]" | "}" | "`");
                closes && token.pair < at
            }
        }
    }
}

impl Lexer {
    fn rest(&self) -> &str {
        &self.tokens.text[self.at..]
    }

    fn push(&mut self, kind: Kind, to: usize) -> Result<(), Bad> {
        let at = self.tokens.list.len();
        self.line = if self.first { 0 } else { self.line };
        if kind != Kind::Text {
            self.line += to - self.at;
        }
        self.tokens.list.push(Token {
            kind,
            from: self.at,
            to,
            first: std::mem::take(&mut self.first),
            pair: at,
            within: self.open.last().copied().unwrap_or(NONE),
        });
        self.at = to;
        if self.line > LONGEST_LINE {
            return Err(Bad::Minified);
        }
        Ok(())
    }

    fn open(&mut self, length: usize) -> Result<(), Bad> {
        self.push(Kind::Sign, self.at + length)?;
        self.open.push(self.tokens.list.len() - 1);
        Ok(())
    }

    /// Close the last bracket open, which has to be `with`.
    fn close(&mut self, with: &str) -> Result<(), Bad> {
        let pair = self.open.pop().ok_or(Bad::Broken)?;
        if self.tokens.at(pair) != with {
            return Err(Bad::Broken);
        }
        self.push(Kind::Sign, self.at + 1)?;
        let at = self.tokens.list.len() - 1;
        self.tokens.list[at].pair = pair;
        self.tokens.list[pair].pair = at;
        Ok(())
    }

    fn run(&mut self) -> Result<(), Bad> {
        if self.rest().starts_with("#!") {
            self.at += self.rest().find('\n').unwrap_or(self.rest().len());
        }
        while let Some(c) = self.rest().chars().next() {
            match c {
                '\n' => {
                    self.first = true;
                    self.at += 1;
                }
                c if c.is_whitespace() || c == '\u{feff}' => self.at += c.len_utf8(),
                '/' if self.rest().starts_with("//") => {
                    self.at += self.rest().find('\n').unwrap_or(self.rest().len());
                }
                '/' if self.rest().starts_with("/*") => {
                    let end = self.rest().find("*/").ok_or(Bad::Broken)?;
                    self.first |= self.rest()[..end].contains('\n');
                    self.at += end + 2;
                }
                '/' if self.starts_expression() => self.regex()?,
                '"' | '\'' => {
                    let end = self.string_end(self.at + 1, c)?;
                    self.push(Kind::Text, end + 1)?;
                }
                '`' => self.template()?,
                '(' | '[' | '{' => self.open(1)?,
                ')' => self.close("(")?,
                ']' => self.close("[")?,
                '}' => {
                    let worked_out = self.open.last().is_some_and(|at| self.tokens.is(*at, "${"));
                    self.close(if worked_out { "${" } else { "{" })?;
                    if worked_out {
                        self.template_text()?;
                    }
                }
                c if c.is_ascii_digit() => {
                    let more = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.');
                    let end = self.rest().find(more).unwrap_or(self.rest().len());
                    self.push(Kind::Other, self.at + end)?;
                }
                c if starts_word(c) => {
                    let end = self.rest()[c.len_utf8()..].find(|c| !goes_on(c));
                    let end = end.map_or(self.rest().len(), |end| end + c.len_utf8());
                    self.push(Kind::Word, self.at + end)?;
                }
                c => {
                    let rest = self.rest();
                    let sign = SIGNS.iter().find(|sign| rest.starts_with(**sign));
                    // `a?.5:b` chooses.
                    let digit = rest.as_bytes().get(2).is_some_and(u8::is_ascii_digit);
                    let length = match sign {
                        Some(&"?.") if digit => 1,
                        Some(sign) => sign.len(),
                        None => c.len_utf8(),
                    };
                    self.push(Kind::Sign, self.at + length)?;
                }
            }
        }
        match self.open.is_empty() {
            true => Ok(()),
            false => Err(Bad::Broken),
        }
    }

    /// Whether a `/` here can't divide.
    fn starts_expression(&self) -> bool {
        let list = &self.tokens.list;
        let Some(last) = list.len().checked_sub(1) else {
            return true;
        };
        match self.tokens.at(last) {
            // `if (x) /re/`, and a statement after a block.
            ")" => {
                let asks = list[last].pair.checked_sub(1);
                asks.is_some_and(|at| self.tokens.any(at, &ASKS))
            }
            "}" => self.first,
            _ => !self.tokens.ends_value(last),
        }
    }

    fn regex(&mut self) -> Result<(), Bad> {
        let (mut escaped, mut class) = (false, false);
        for (at, c) in self.rest().char_indices().skip(1) {
            match c {
                '\n' => return Err(Bad::Broken),
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '[' => class = true,
                ']' => class = false,
                '/' if !class => {
                    let flags = self.rest()[at + 1..].find(|c| !goes_on(c));
                    let end = flags.map_or(self.rest().len(), |flags| at + 1 + flags);
                    return self.push(Kind::Other, self.at + end);
                }
                _ => {}
            }
        }
        Err(Bad::Broken)
    }

    /// Where the string that `quote` started ends, from `at` on.
    fn string_end(&self, at: usize, quote: char) -> Result<usize, Bad> {
        let mut escaped = false;
        for (more, c) in self.tokens.text[at..].char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '\n' => return Err(Bad::Broken),
                c if c == quote => return Ok(at + more),
                _ => {}
            }
        }
        Err(Bad::Broken)
    }

    /// Where the text of a template stops from `at` on: at its end, or at
    /// something worked out.
    fn template_stop(&self, at: usize) -> Result<(usize, bool), Bad> {
        let bytes = self.tokens.text.as_bytes();
        let mut at = at;
        while let Some(byte) = bytes.get(at) {
            match byte {
                b'\\' => at += 1,
                b'`' => return Ok((at, true)),
                b'$' if bytes.get(at + 1) == Some(&b'{') => return Ok((at, false)),
                _ => {}
            }
            at += 1;
        }
        Err(Bad::Broken)
    }

    fn template(&mut self) -> Result<(), Bad> {
        let (end, whole) = self.template_stop(self.at + 1)?;
        if whole {
            return self.push(Kind::Text, end + 1);
        }
        self.open(1)?;
        self.template_text()
    }

    /// The text of a template up to what is worked out in it, or to its end.
    fn template_text(&mut self) -> Result<(), Bad> {
        let (stop, whole) = self.template_stop(self.at)?;
        self.at = stop;
        if whole { self.close("`") } else { self.open(2) }
    }
}

fn starts_word(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '$' | '#')
}

fn goes_on(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '\u{200c}' | '\u{200d}')
}
