//! What a file declares: its functions, its classes, its names and where each
//! one is seen, what it brings from other files and what it gives them.

use std::collections::HashMap;
use std::ops::Range;

use super::tokens::{ASKS, Bad, Kind, NONE, Tokens};

pub(super) struct Function {
    /// The tokens each parameter takes.
    pub params: Vec<Range<usize>>,
    pub body: Range<usize>,
    /// Its body is a value, not a block.
    pub value: bool,
}

pub(super) struct Class {
    /// What it goes on from, when it does.
    pub parent: Option<Range<usize>>,
    /// Between its brackets.
    pub body: Range<usize>,
}

/// What a name stands for.
#[derive(Clone, Debug)]
pub(super) enum What {
    Param {
        function: usize,
        index: usize,
    },
    Function(usize),
    Class(usize),
    /// What these tokens come to.
    Value(Range<usize>),
    /// Each of what these tokens come to.
    Each(Range<usize>),
    Import {
        from: String,
        name: String,
    },
    /// Not known: an `enum`, what `catch` gets, a `let` with nothing yet.
    Other,
}

#[derive(Clone, Debug)]
pub(super) struct Name {
    /// Where it is declared.
    pub at: usize,
    pub seen: Range<usize>,
    pub what: What,
    /// The property of it that it takes, in `{ a: { b } } = …`.
    pub path: Vec<String>,
    /// It may change: what it stands for is only what it had first.
    pub changes: bool,
}

/// What a file gives by a name.
#[derive(Clone, Debug)]
pub(super) enum Export {
    /// Its own, by the token that declares or names it.
    Own(usize),
    Value(Range<usize>),
    From {
        from: String,
        name: String,
    },
}

/// All of a file, as `import * as` and `require` have it.
pub(super) const WHOLE: &str = "*";

pub(super) struct Source {
    pub tokens: Tokens,
    pub functions: Vec<Function>,
    pub classes: Vec<Class>,
    /// By the token each one starts at.
    pub function_at: HashMap<usize, usize>,
    pub class_at: HashMap<usize, usize>,
    pub names: Vec<Name>,
    named: HashMap<String, Vec<usize>>,
    /// The names of each `const`, `let` or `var`.
    together: HashMap<usize, Range<usize>>,
    pub exports: HashMap<String, Export>,
    /// The files whose every name it gives too.
    pub all_of: Vec<String>,
}

impl Source {
    pub fn read(text: String) -> Result<Self, Bad> {
        let mut source = Self {
            tokens: Tokens::read(text)?,
            functions: Vec::new(),
            classes: Vec::new(),
            function_at: HashMap::new(),
            class_at: HashMap::new(),
            names: Vec::new(),
            named: HashMap::new(),
            together: HashMap::new(),
            exports: HashMap::new(),
            all_of: Vec::new(),
        };
        for at in 0..source.tokens.list.len() {
            source.function(at);
        }
        for at in 0..source.tokens.list.len() {
            source.declaration(at);
        }
        for at in 0..source.tokens.list.len() {
            source.export(at);
        }
        for function in 0..source.functions.len() {
            source.params(function);
        }
        Ok(source)
    }

    fn len(&self) -> usize {
        self.tokens.list.len()
    }

    fn within(&self, at: usize) -> usize {
        self.tokens.list[at].within
    }

    /// Whether the token at `at` is a property of what is before it.
    pub fn is_property(&self, at: usize) -> bool {
        at > 0 && self.tokens.any(at - 1, &[".", "?."])
    }

    /// The name that `at` is, as it is seen there.
    pub fn resolve(&self, at: usize) -> Option<usize> {
        let seen = self.named.get(self.tokens.at(at))?;
        let seen = seen.iter().copied();
        seen.filter(|name| self.names[*name].seen.contains(&at))
            .min_by_key(|name| self.names[*name].seen.len())
    }

    /// The function `at` is in, the closest one.
    pub fn function_of(&self, at: usize) -> Option<usize> {
        (0..self.functions.len())
            .filter(|function| self.functions[*function].body.contains(&at))
            .min_by_key(|function| self.functions[*function].body.len())
    }

    pub fn class_of(&self, at: usize) -> Option<usize> {
        (0..self.classes.len())
            .filter(|class| self.classes[*class].body.contains(&at))
            .min_by_key(|class| self.classes[*class].body.len())
    }

    /// The method, or the function in a property, called `name` between the
    /// brackets of a class or an object.
    pub fn member(&self, body: &Range<usize>, name: &str) -> Option<Range<usize>> {
        let mut at = body.start;
        while at < body.end {
            let named = self.tokens.is(at, name) || self.tokens.text(at) == Some(name);
            if named && !self.is_property(at) {
                if self.function_at.contains_key(&at) {
                    return Some(at..at + 1);
                }
                let mut value = at + 1;
                // In a class what follows is a type.
                let mut classes = self.classes.iter();
                if self.tokens.is(value, ":") && classes.any(|class| class.body.start == body.start)
                {
                    value = self.after_type(value + 1);
                }
                if self.tokens.any(value, &[":", "="]) {
                    return Some(value + 1..self.value_end(value + 1));
                }
                if self.tokens.any(value, &[",", "}"]) {
                    return Some(at..at + 1);
                }
            }
            at = self.tokens.pair(at).max(at) + 1;
        }
        None
    }

    /// The parts of what is between `open` and its pair, by its commas.
    pub fn parts(&self, open: usize) -> Vec<Range<usize>> {
        let close = self.tokens.pair(open);
        let mut parts = Vec::new();
        let (mut from, mut at) = (open + 1, open + 1);
        while at < close {
            // The commas of a generic type aren't its own.
            if self.tokens.is(at, "<")
                && let Some(after) = self.after_angles(at)
                && !self.tokens.ends_value(after)
            {
                at = after;
                continue;
            }
            if self.tokens.is(at, ",") {
                parts.push(from..at);
                from = at + 1;
            }
            at = self.tokens.pair(at).max(at) + 1;
        }
        if from < close {
            parts.push(from..close);
        }
        parts
    }

    /// Where the value that starts at `from` ends. A line that can't go on
    /// from the one before ends it, as in the language.
    pub fn value_end(&self, from: usize) -> usize {
        let mut at = from;
        while at < self.len() {
            if self.tokens.is(at, "<")
                && let Some(after) = self.after_angles(at)
                && self.tokens.is(after, "(")
            {
                at = after;
            }
            if self.tokens.any(at, &[",", ";", ")", "]", "}"]) {
                break;
            }
            let goes_on = ["instanceof", "in", "of", "as", "satisfies"];
            let starts = self.tokens.list[at].kind != Kind::Sign || self.tokens.is(at, "{");
            if at > from
                && self.tokens.list[at].first
                && starts
                && self.tokens.ends_value(at - 1)
                && !self.tokens.any(at, &goes_on)
            {
                break;
            }
            at = self.tokens.pair(at).max(at) + 1;
        }
        at
    }

    /// After the `<…>` at `at`. None when it compares.
    pub fn after_angles(&self, at: usize) -> Option<usize> {
        let (mut at, mut depth) = (at, 0);
        while at < self.len() {
            match self.tokens.at(at) {
                _ if self.tokens.list[at].kind == Kind::Text => {}
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at + 1);
                    }
                }
                ";" | ")" | "]" | "}" | "&&" | "||" => return None,
                _ => {}
            }
            at = self.tokens.pair(at).max(at) + 1;
        }
        None
    }

    /// After the type at `at`.
    pub fn after_type(&self, at: usize) -> usize {
        const BEFORE: [&str; 9] = [
            "keyof", "readonly", "typeof", "infer", "unique", "asserts", "abstract", "new", "|",
        ];
        let mut at = at;
        loop {
            while self.tokens.any(at, &BEFORE) || self.tokens.is(at, "&") {
                at += 1;
            }
            let Some(token) = self.tokens.list.get(at) else {
                return at;
            };
            match self.tokens.at(at) {
                "(" => {
                    at = token.pair + 1;
                    if self.tokens.is(at, "=>") {
                        at += 1;
                        continue;
                    }
                }
                "<" => match self.after_angles(at) {
                    Some(after) => {
                        at = after;
                        continue;
                    }
                    None => return at,
                },
                "{" | "[" | "`" => at = token.pair + 1,
                "-" => at += 2,
                _ if token.kind == Kind::Sign => return at,
                _ => at += 1,
            }
            loop {
                let here = self.tokens.list.get(at).is_some_and(|token| !token.first);
                if self.tokens.is(at, ".") {
                    at += 2;
                } else if here && self.tokens.is(at, "[")
                    || self.tokens.is(at, "(") && self.tokens.is(at.wrapping_sub(1), "import")
                {
                    at = self.tokens.pair(at) + 1;
                } else if here
                    && self.tokens.is(at, "<")
                    && let Some(after) = self.after_angles(at)
                {
                    at = after;
                } else {
                    break;
                }
            }
            if self.tokens.any(at, &["|", "&", "is"]) {
                at += 1;
                continue;
            }
            if self.tokens.is(at, "extends") {
                at = self.after_type(at + 1);
                for sign in ["?", ":"] {
                    if self.tokens.is(at, sign) {
                        at = self.after_type(at + 1);
                    }
                }
            }
            return at;
        }
    }

    /// Whether a function or a class starts at `at`, to keep it.
    fn function(&mut self, at: usize) {
        let after_name = |from: usize| match self.tokens.is(from, "<") {
            true => self.after_angles(from).unwrap_or(from),
            false => from,
        };
        if self.is_property(at) {
            return;
        }
        if self.tokens.is(at, "class") {
            let named =
                self.tokens.is_word(at + 1) && !self.tokens.any(at + 1, &["extends", "implements"]);
            let mut head = after_name(at + 1 + usize::from(named));
            let mut parent = None;
            if self.tokens.is(head, "extends") {
                let from = head + 1;
                head = self.after_type(from);
                // What it is called with.
                while self.tokens.is(head, "(") {
                    head = self.tokens.pair(head) + 1;
                }
                parent = Some(from..head);
            }
            while head < self.len() && !self.tokens.is(head, "{") {
                head = self.after_type(head).max(head + 1);
            }
            if head < self.len() {
                self.class_at.insert(at, self.classes.len());
                let body = head + 1..self.tokens.pair(head);
                self.classes.push(Class { parent, body });
            }
            return;
        }
        let is_function = self.tokens.is(at, "function");
        let mut open = at;
        if is_function {
            open += 1;
            open += usize::from(self.tokens.is(open, "*"));
            open += usize::from(self.tokens.is_word(open));
            open = after_name(open);
        } else if self.tokens.is_word(at) {
            if self.tokens.is(at + 1, "=>") {
                let alone = at..at + 1;
                self.arrow(at, vec![alone], at + 2);
                return;
            }
            if self.tokens.any(at, &ASKS) || (at > 0 && self.tokens.any(at - 1, &["new"])) {
                return;
            }
            // `function name(` was kept by its first word.
            let before = at.checked_sub(1);
            let star = before.filter(|at| self.tokens.is(*at, "*")).or(Some(at));
            let before = star.and_then(|at| at.checked_sub(1));
            if before.is_some_and(|at| self.tokens.is(at, "function")) {
                return;
            }
            open = after_name(at + 1);
        } else if self.tokens.list[at].kind == Kind::Text {
            open = at + 1;
        } else if self.tokens.is(at, "<") {
            // `<T>(x: T) => …`
            let after = self.after_angles(at).filter(|after| {
                self.tokens.is(*after, "(") && !self.tokens.ends_value(at.wrapping_sub(1))
            });
            let Some(after) = after else { return };
            open = after;
        }
        if !self.tokens.is(open, "(") {
            return;
        }
        let params = self.parts(open);
        let mut after = self.tokens.pair(open) + 1;
        if self.tokens.is(after, ":") {
            after = self.after_type(after + 1);
        }
        let block = self.tokens.is(after, "{");
        if open == at || self.tokens.is(at, "<") {
            let before = at.wrapping_sub(1);
            let called = self.tokens.ends_value(before) && !self.tokens.is(before, "async");
            if self.tokens.is(after, "=>") && !called {
                self.arrow(at, params, after + 1);
            }
        } else if block {
            let body = after + 1..self.tokens.pair(after);
            self.keep(at, params, body, false);
        }
    }

    fn arrow(&mut self, at: usize, params: Vec<Range<usize>>, from: usize) {
        if self.tokens.is(from, "{") {
            let body = from + 1..self.tokens.pair(from);
            self.keep(at, params, body, false);
        } else {
            let body = from..self.value_end(from);
            self.keep(at, params, body, true);
        }
    }

    fn keep(&mut self, at: usize, params: Vec<Range<usize>>, body: Range<usize>, value: bool) {
        self.function_at.insert(at, self.functions.len());
        self.functions.push(Function {
            params,
            body,
            value,
        });
    }

    /// Where what is declared at `at` is seen: its block.
    fn block(&self, at: usize) -> Range<usize> {
        match self.within(at) {
            NONE => 0..self.len(),
            open => open..self.tokens.pair(open) + 1,
        }
    }

    fn name(&mut self, at: usize, seen: Range<usize>, what: What, path: Vec<String>) {
        let named = self.named.entry(self.tokens.at(at).to_string());
        named.or_default().push(self.names.len());
        self.names.push(Name {
            at,
            seen,
            what,
            path,
            changes: false,
        });
    }

    /// The names that `pattern` declares: one, or those of a `{…}`.
    fn pattern(
        &mut self,
        pattern: Range<usize>,
        seen: &Range<usize>,
        what: &What,
        path: &[String],
    ) {
        const MARKS: [&str; 6] = [
            "public",
            "private",
            "protected",
            "readonly",
            "override",
            "...",
        ];
        let mut at = pattern.start;
        while at + 1 < pattern.end
            && self.tokens.any(at, &MARKS)
            && (self.tokens.is_word(at + 1) || self.tokens.any(at + 1, &["{", "["]))
        {
            at += 1;
        }
        if self.tokens.is_word(at) {
            self.name(at, seen.clone(), what.clone(), path.to_vec());
        } else if self.tokens.is(at, "[") {
            for part in self.parts(at) {
                self.pattern(part, seen, &What::Other, &[]);
            }
        } else if self.tokens.is(at, "{") {
            for part in self.parts(at) {
                if self.tokens.is(part.start, "...") {
                    self.pattern(part, seen, what, path);
                    continue;
                }
                let key = match self.tokens.text(part.start) {
                    Some(key) => key.to_string(),
                    None => self.tokens.at(part.start).to_string(),
                };
                let mut path = path.to_vec();
                path.push(key);
                let from = part.start + 2 * usize::from(self.tokens.is(part.start + 1, ":"));
                self.pattern(from..part.end, seen, what, &path);
            }
        }
    }

    fn params(&mut self, function: usize) {
        let (params, body) = {
            let function = &self.functions[function];
            (function.params.clone(), function.body.clone())
        };
        let Some(from) = params.first().map(|param| param.start) else {
            return;
        };
        for (index, param) in params.into_iter().enumerate() {
            let what = What::Param { function, index };
            self.pattern(param, &(from..body.end), &what, &[]);
        }
    }

    fn declaration(&mut self, at: usize) {
        if !self.tokens.is_word(at) || self.is_property(at) {
            return;
        }
        match self.tokens.at(at) {
            "function" if self.function_at.contains_key(&at) => {
                let name = at + 1 + usize::from(self.tokens.is(at + 1, "*"));
                if self.tokens.is_word(name) {
                    let what = What::Function(self.function_at[&at]);
                    self.name(name, self.block(at), what, Vec::new());
                }
            }
            "class" if self.class_at.contains_key(&at) => {
                if self.tokens.is_word(at + 1) && !self.tokens.is(at + 1, "extends") {
                    let what = What::Class(self.class_at[&at]);
                    self.name(at + 1, self.block(at), what, Vec::new());
                }
            }
            "enum" if self.tokens.is(at + 2, "{") => {
                self.name(at + 1, self.block(at), What::Other, Vec::new());
            }
            "catch" if self.tokens.is(at + 1, "(") => {
                let open = at + 1;
                let block = self.tokens.pair(open) + 1;
                if self.tokens.is(block, "{") {
                    let seen = open..self.tokens.pair(block);
                    self.pattern(open + 1..block - 1, &seen, &What::Other, &[]);
                }
            }
            "const" | "let" | "var" if !self.tokens.any(at + 1, &["enum", ":", "=", ",", ")"]) => {
                self.values(at);
            }
            "import" => self.import(at),
            _ => {}
        }
    }

    /// `const a = …, { b } = …`, also in a `for`.
    fn values(&mut self, at: usize) {
        let open = self.within(at);
        let of_for = open != NONE
            && self.tokens.is(open, "(")
            && open > 0
            && (self.tokens.is(open - 1, "for")
                || open > 1
                    && self.tokens.is(open - 1, "await")
                    && self.tokens.is(open - 2, "for"));
        let seen = if of_for {
            let body = self.tokens.pair(open) + 1;
            let end = match self.tokens.is(body, "{") {
                true => self.tokens.pair(body),
                false => self.value_end(body),
            };
            open..end + 1
        } else if self.tokens.is(at, "var") {
            let inner = (self.within(at) != NONE).then(|| self.function_of(at));
            match inner.flatten() {
                Some(function) => self.functions[function].body.clone(),
                None => 0..self.len(),
            }
        } else {
            self.block(at)
        };
        let changes = self.tokens.is(at, "let");
        let before = self.names.len();
        let mut from = at + 1;
        while from < self.len() {
            let mut next = self.tokens.pair(from).max(from) + 1;
            let pattern = from..next;
            next += usize::from(self.tokens.is(next, "!"));
            if self.tokens.is(next, ":") {
                next = self.after_type(next + 1);
            }
            let (what, end) = if self.tokens.is(next, "=") {
                let end = self.value_end(next + 1);
                (What::Value(next + 1..end), end)
            } else if of_for && self.tokens.is(next, "of") {
                let end = self.tokens.pair(open);
                (What::Each(next + 1..end), end)
            } else {
                (What::Other, next)
            };
            let first = self.names.len();
            self.pattern(pattern, &seen, &what, &[]);
            for name in &mut self.names[first..] {
                name.changes = changes;
            }
            if !self.tokens.is(end, ",") {
                break;
            }
            from = end + 1;
        }
        self.together.insert(at, before..self.names.len());
    }

    /// `import a, { b as c } from "…"` and `import * as d from "…"`.
    fn import(&mut self, at: usize) {
        if self.tokens.any(at + 1, &["(", "."]) || self.tokens.list[at + 1..].is_empty() {
            return;
        }
        let mut from = at + 1;
        while from < self.len() && !self.tokens.any(from, &["from", ";"]) {
            from = self.tokens.pair(from) + 1;
        }
        // `import from from "…"` and `import "…"` give no name of use.
        let Some(file) = self.tokens.text(from + 1).map(str::to_string) else {
            return;
        };
        if self.tokens.is(at + 1, "type") && !self.tokens.any(at + 2, &["from", ","]) {
            return;
        }
        let mut one = at + 1;
        while one < from {
            let gives = |name: &str| What::Import {
                from: file.clone(),
                name: name.to_string(),
            };
            if self.tokens.is(one, "{") {
                for (name, own) in self.listed(one) {
                    let what = gives(&name);
                    self.name(own, 0..self.len(), what, Vec::new());
                }
            } else if self.tokens.is(one, "*") {
                self.name(one + 2, 0..self.len(), gives(WHOLE), Vec::new());
                one += 2;
            } else if self.tokens.is_word(one) {
                self.name(one, 0..self.len(), gives("default"), Vec::new());
            }
            one = self.tokens.pair(one) + 1;
        }
    }

    /// The names in the `{ a, b as c, type D }` of an import or an export:
    /// each one's first, and the token of its last.
    fn listed(&self, open: usize) -> Vec<(String, usize)> {
        let parts = self.parts(open).into_iter();
        parts
            .filter(|part| !(self.tokens.is(part.start, "type") && part.len() % 2 == 0))
            .map(|part| {
                let first = self.tokens.text(part.start);
                let first = first.unwrap_or(self.tokens.at(part.start));
                (first.to_string(), part.end - 1)
            })
            .collect()
    }

    fn export(&mut self, at: usize) {
        if !self.tokens.is_word(at) || self.within(at) != NONE {
            return;
        }
        if self.tokens.is(at, "export") {
            return self.exported(at + 1);
        }
        // `module.exports = …`, `exports.name = …`.
        let mut end = at + 1;
        if self.tokens.is(at, "module") && self.tokens.is(at + 2, "exports") {
            end = at + 3;
        } else if !self.tokens.is(at, "exports") || self.is_property(at) {
            return;
        }
        let mut name = "default".to_string();
        if self.tokens.is(end, ".") {
            name = self.tokens.at(end + 1).to_string();
            end += 2;
        }
        if self.tokens.is(end, "=") {
            let value = end + 1..self.value_end(end + 1);
            self.exports.insert(name, Export::Value(value));
        }
    }

    fn exported(&mut self, at: usize) {
        if self.tokens.is(at, "default") {
            let value = at + 1..self.value_end(at + 1);
            self.exports.insert("default".into(), Export::Value(value));
            return;
        }
        if self.tokens.is(at, "{") {
            let after = self.tokens.pair(at) + 1;
            let from = self.tokens.is(after, "from").then_some(after + 1);
            let from = from
                .and_then(|from| self.tokens.text(from))
                .map(str::to_string);
            for part in self.parts(at) {
                let given = match self.tokens.text(part.end - 1) {
                    Some(name) => name.to_string(),
                    None => self.tokens.at(part.end - 1).to_string(),
                };
                let own = part.start;
                let export = match &from {
                    Some(from) => Export::From {
                        from: from.clone(),
                        name: self.tokens.at(own).to_string(),
                    },
                    None => Export::Own(own),
                };
                self.exports.insert(given, export);
            }
            return;
        }
        if self.tokens.is(at, "*") {
            let named = self.tokens.is(at + 1, "as");
            let from = at + 2 + 2 * usize::from(named);
            let Some(from) = self.tokens.text(from).map(str::to_string) else {
                return;
            };
            if named {
                let given = self.tokens.at(at + 2).to_string();
                let name = WHOLE.to_string();
                self.exports.insert(given, Export::From { from, name });
            } else {
                self.all_of.push(from);
            }
            return;
        }
        let mut at = at;
        while self.tokens.any(at, &["async", "abstract", "declare"]) {
            at += 1;
        }
        if self.tokens.any(at, &["function", "class"]) {
            let name = at + 1 + usize::from(self.tokens.is(at + 1, "*"));
            let given = self.tokens.at(name).to_string();
            self.exports.insert(given, Export::Own(name));
        } else if let Some(names) = self.together.get(&at) {
            for name in &self.names[names.clone()] {
                let given = self.tokens.at(name.at).to_string();
                self.exports.insert(given, Export::Own(name.at));
            }
        }
    }
}
