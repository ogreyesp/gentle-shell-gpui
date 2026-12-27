//! Pi's object through the code of an extension, from the function it is given
//! to. It goes by the names, not by running: a value that may be one of
//! several is all of them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::source::{Export, Source, WHOLE, What};
use super::tokens::{ASKS, Bad, Kind, NONE};
use super::{Code, Hooks, Unread, order};
use crate::project_inventory::sources;

/// The most that is read for the extensions of one folder.
pub(super) const MOST_FILES: usize = 400;
pub(super) const MOST_BYTES: usize = 24 * 1024 * 1024;
/// The most places it is followed to in one extension.
const MOST_STEPS: usize = 20_000;
/// The most values looked at to find what is called, and how deep in others
/// Pi's object is still looked for: `this.own = this` has no end.
const MOST_LOOKS: usize = 50_000;
const INNERMOST: usize = 6;
/// How far a name is looked for from another.
const DEEPEST: usize = 24;

/// Reads the extensions of one folder, each file once.
pub struct Reader<'a> {
    root: PathBuf,
    code: Box<dyn FnMut(&Path) -> Code + 'a>,
    files: Vec<(PathBuf, Rc<Source>)>,
    known: HashMap<PathBuf, Option<Result<usize, Unread>>>,
    bytes: usize,
}

impl<'a> Reader<'a> {
    /// For what is in `root`, whose files `code` gives.
    pub fn new(root: &Path, code: impl FnMut(&Path) -> Code + 'a) -> Self {
        Self {
            root: root.to_path_buf(),
            code: Box::new(code),
            files: Vec::new(),
            known: HashMap::new(),
            bytes: 0,
        }
    }

    /// What the extension that starts at the file `entry` says.
    pub fn extension(&mut self, entry: &Path) -> Hooks {
        let mut follow = Follow {
            reader: self,
            events: BTreeSet::new(),
            unread: BTreeSet::new(),
            done: HashSet::new(),
            left: Vec::new(),
            fields: Vec::new(),
            made: Vec::new(),
            kin: Vec::new(),
            looks: 0,
        };
        follow.run(entry);
        let mut events: Vec<String> = follow.events.into_iter().collect();
        events.sort_by_key(|event| order(event));
        Hooks {
            events,
            unread: follow.unread.into_iter().collect(),
        }
    }

    /// The file at `path`. None when there is none.
    fn file(&mut self, path: &Path) -> Option<Result<usize, Unread>> {
        if let Some(known) = self.known.get(path) {
            return *known;
        }
        let full = self.files.len() >= MOST_FILES || self.bytes >= MOST_BYTES;
        let read = match (self.code)(path) {
            Code::None => None,
            Code::Elsewhere => Some(Err(Unread::Elsewhere)),
            Code::Unreadable => Some(Err(Unread::Unreadable)),
            Code::TooLarge => Some(Err(Unread::TooLarge)),
            Code::Is(_) if full => Some(Err(Unread::TooLarge)),
            Code::Is(text) => {
                self.bytes += text.len();
                Some(match Source::read(text) {
                    Ok(source) => {
                        self.files.push((path.to_path_buf(), Rc::new(source)));
                        Ok(self.files.len() - 1)
                    }
                    Err(Bad::Minified) => Err(Unread::Minified),
                    Err(Bad::Broken) => Err(Unread::Unreadable),
                })
            }
        };
        self.known.insert(path.to_path_buf(), read);
        read
    }

    /// The file that `from` names in an import of `file`, as Pi's loader
    /// looks for it.
    fn module(&mut self, file: usize, from: &str) -> Result<usize, Unread> {
        let folder = self.files[file].0.parent().unwrap_or(Path::new(""));
        let near = from.starts_with("./") || from.starts_with("../") || from == "." || from == "..";
        let path = sources::resolve(from, folder, Path::new(""));
        let inside = path.strip_prefix(&self.root);
        let own = |inside: &Path| !inside.iter().any(|part| part == "node_modules");
        if !near || !inside.is_ok_and(own) {
            return Err(Unread::Elsewhere);
        }
        let mut tries = vec![path.clone()];
        let kind = path.extension().and_then(|kind| kind.to_str());
        // What is imported as `.js` may be there as it was written.
        for (js, ts) in [("js", "ts"), ("mjs", "mts"), ("cjs", "cts")] {
            if kind == Some(js) {
                tries.push(path.with_extension(ts));
            }
        }
        const KINDS: [&str; 6] = ["ts", "js", "mts", "mjs", "cts", "cjs"];
        for kind in KINDS {
            let mut whole = path.clone().into_os_string();
            whole.push(format!(".{kind}"));
            tries.push(whole.into());
        }
        tries.extend(KINDS.map(|kind| path.join(format!("index.{kind}"))));
        tries
            .iter()
            .find_map(|path| self.file(path))
            .unwrap_or(Err(Unread::Unreadable))
    }
}

/// Pi's object, or something that has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Value {
    /// Where it has it: its property, that one's, and so on.
    path: Vec<String>,
    /// It isn't Pi's object but its `on`.
    on: bool,
    /// It is an instance that keeps it for itself: where one ends up says
    /// nothing, only what its class does.
    kept: bool,
}

/// What an expression comes to, as far as it matters here.
#[derive(Clone, Debug)]
enum Thing {
    Function(usize, usize),
    Class(usize, usize),
    Instance(usize, usize),
    /// An object written there, by its bracket.
    Object(usize, usize),
    Module(usize),
    /// It is in code that isn't read, and why.
    Unread(Unread),
    Unknown,
}

/// A value still to be followed, by the name or the class that has it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Step {
    Name(usize, usize, Value),
    This(usize, usize, Value),
}

struct Follow<'r, 'a> {
    reader: &'r mut Reader<'a>,
    events: BTreeSet<String>,
    unread: BTreeSet<Unread>,
    done: HashSet<Step>,
    left: Vec<Step>,
    /// The classes whose instances have it, and where in them.
    fields: Vec<(usize, usize, Value)>,
    /// The instances made with it: of which class, and the tokens they take.
    made: Vec<(usize, usize, usize, Range<usize>)>,
    /// The classes given it through one another: what an instance of one
    /// has, it has as the other too.
    kin: Vec<[(usize, usize); 2]>,
    looks: usize,
}

impl Follow<'_, '_> {
    fn run(&mut self, entry: &Path) {
        let file = match self.reader.file(entry) {
            Some(Ok(file)) => file,
            Some(Err(why)) => {
                self.unread.insert(why);
                return;
            }
            None => {
                self.unread.insert(Unread::Unreadable);
                return;
            }
        };
        let given = self.given(file, "default", DEEPEST);
        self.enter(given, 0, &Value::default());
        let mut steps = 0;
        while let Some(step) = self.left.pop() {
            steps += 1;
            if steps > MOST_STEPS {
                self.unread.insert(Unread::TooLarge);
                return;
            }
            match step {
                Step::Name(file, name, value) => self.uses(file, name, &value),
                Step::This(file, class, value) => self.own_uses(file, class, &value),
            }
        }
    }

    fn source(&self, file: usize) -> Rc<Source> {
        self.reader.files[file].1.clone()
    }

    fn step(&mut self, step: Step) {
        let (Step::Name(_, _, value) | Step::This(_, _, value)) = &step;
        if value.path.len() > INNERMOST {
            return;
        }
        if self.done.insert(step.clone()) {
            self.left.push(step);
        }
    }

    /// `value` goes where it can't be followed.
    fn lost(&mut self, value: &Value, why: Unread) {
        if !value.kept {
            self.unread.insert(why);
        }
    }

    /// Everything done with a name that has it.
    fn uses(&mut self, file: usize, name: usize, value: &Value) {
        let source = self.source(file);
        let tokens = &source.tokens;
        let own = &source.names[name];
        let shared = source
            .exports
            .values()
            .any(|export| matches!(export, Export::Own(at) if source.resolve(*at) == Some(name)));
        if shared || matches!(own.what, What::Import { .. }) {
            // Another file may take it from there.
            self.lost(value, Unread::Written);
        }
        let said = tokens.at(own.at);
        for at in own.seen.clone() {
            let it = at != own.at && tokens.is(at, said) && is_used(&source, at);
            if it && source.resolve(at) == Some(name) {
                self.value(file, at..at + 1, value.clone());
            }
        }
    }

    /// Everything a class does with its own.
    fn own_uses(&mut self, file: usize, class: usize, value: &Value) {
        let source = self.source(file);
        for at in source.classes[class].body.clone() {
            if source.tokens.is(at, "this") && source.class_of(at) == Some(class) {
                self.value(file, at..at + 1, value.clone());
            }
        }
    }

    /// The property `path` of `name` is `value`, or `name` itself is.
    fn bind(&mut self, file: usize, name: usize, value: &Value) {
        let source = self.source(file);
        let mut value = value.clone();
        for key in &source.names[name].path {
            if !value.property(key) {
                return;
            }
        }
        self.step(Step::Name(file, name, value));
    }

    /// Follow `value`, which is what the tokens `it` come to.
    fn value(&mut self, file: usize, it: Range<usize>, mut value: Value) {
        let source = self.source(file);
        let tokens = &source.tokens;
        let (mut from, mut to) = (it.start, it.end);
        loop {
            // What is taken of it.
            if tokens.is(to, "!") {
                to += 1;
                continue;
            }
            if tokens.any(to, &["as", "satisfies"]) && !tokens.list[to].first {
                to = source.after_type(to + 1);
                continue;
            }
            if let Some((key, after)) = property(&source, to) {
                let Some(key) = key else {
                    return self.lost(&value, Unread::Written);
                };
                if value.is_on() {
                    match key.as_str() {
                        "call" => self.asked(file, after, 1, &value),
                        "bind" if tokens.is(after, "(") => {
                            to = tokens.pair(after) + 1;
                            continue;
                        }
                        "apply" => self.lost(&value, Unread::Written),
                        _ => {}
                    }
                    return;
                }
                if !value.property(&key) {
                    return;
                }
                to = after;
                continue;
            }
            let call = to + usize::from(tokens.is(to, "?."));
            let call = match tokens.is(call, "<") {
                true => source.after_angles(call).unwrap_or(call),
                false => call,
            };
            if tokens.is(call, "(") {
                if value.is_on() {
                    self.asked(file, call, 0, &value);
                }
                return;
            }
            // Written over: what it was stays with its other names.
            if tokens.is(to, "=") {
                return;
            }
            // Where it goes.
            let Some(before) = from.checked_sub(1) else {
                return;
            };
            if tokens.is(before, "(") && tokens.pair(before) == to {
                let asks = before.checked_sub(1);
                if asks.is_some_and(|at| tokens.any(at, &ASKS)) {
                    return;
                }
                if !asks.is_some_and(|at| calls(&source, at)) {
                    (from, to) = (before, to + 1);
                    continue;
                }
            }
            if tokens.is(before, "await") {
                from = before;
                continue;
            }
            // Only asked about.
            const TESTS: [&str; 7] = ["===", "!==", "==", "!=", "in", "of", "instanceof"];
            if tokens.any(before, &TESTS)
                || tokens.any(before, &["typeof", "!", "void", "delete"])
                || tokens.any(to, &TESTS)
                || tokens.any(to, &["<", ">", "&&", "?"])
            {
                return;
            }
            if tokens.any(to, &["??", "||"]) || chooses(&source, to) {
                to = source.value_end(to);
            }
            let chosen = tokens.any(before, &["??", "||", "&&", "?"]) || chooses(&source, before);
            if chosen {
                from = start_of(&source, from);
                continue;
            }
            if tokens.any(before, &["=", "??=", "||=", "&&="]) {
                return self.assigned(file, from, &value);
            }
            let inside = tokens.list[from].within;
            if inside != NONE && tokens.is(inside, "{") {
                if tokens.is(before, "...") {
                    (from, to) = (inside, tokens.pair(inside) + 1);
                    continue;
                }
                let alone = tokens.any(before, &["{", ","]) && tokens.any(to, &[",", "}"]);
                let key = if alone && to == from + 1 {
                    Some(from)
                } else {
                    tokens.is(before, ":").then(|| before - 1)
                };
                if let Some(key) = key {
                    if tokens.is(key, "]") {
                        return self.lost(&value, Unread::Written);
                    }
                    let named = tokens.text(key).unwrap_or(tokens.at(key));
                    value.path.insert(0, named.to_string());
                    (from, to) = (inside, tokens.pair(inside) + 1);
                    continue;
                }
            }
            if inside != NONE && tokens.is(inside, "(") {
                let parts = source.parts(inside);
                let index = parts.iter().position(|part| part.contains(&from));
                let called = inside > 0 && calls(&source, inside - 1);
                if let (Some(index), true) = (index, called) {
                    if parts[index] == (from..to) {
                        return self.called(file, inside, index, &value);
                    }
                    if tokens.is(before, "...") {
                        self.lost(&value, Unread::Written);
                    }
                    return;
                }
                // `(0, it)(…)`
                if parts.last() == Some(&(from..to)) && !called {
                    (from, to) = (inside, tokens.pair(inside) + 1);
                    continue;
                }
            }
            if inside != NONE && tokens.is(inside, "[") {
                if inside == 0 || !tokens.ends_value(inside - 1) {
                    self.lost(&value, Unread::Written);
                }
                return;
            }
            if tokens.any(before, &["return", "=>", "default", "yield", "throw"]) {
                self.lost(&value, Unread::Written);
            }
            return;
        }
    }

    /// `… = value`, where `value` starts at `from`.
    fn assigned(&mut self, file: usize, from: usize, value: &Value) {
        let source = self.source(file);
        let tokens = &source.tokens;
        let starts = |name: &usize| match &source.names[*name].what {
            What::Value(it) => it.start == from,
            _ => false,
        };
        let names: Vec<usize> = (0..source.names.len()).filter(starts).collect();
        for name in &names {
            self.bind(file, *name, value);
        }
        if !names.is_empty() {
            return;
        }
        let mut value = value.clone();
        let mut at = from.saturating_sub(2);
        while tokens.is_word(at) && source.is_property(at) && at > 1 {
            value.path.insert(0, tokens.at(at).to_string());
            at -= 2;
        }
        if tokens.is(at, "this") && !value.path.is_empty() {
            if let Some(class) = source.class_of(at) {
                return self.field(file, class, value);
            }
        } else if let Some(class) = source.class_of(at)
            && source.classes[class].body.start == tokens.list[at].within.wrapping_add(1)
        {
            value.path.insert(0, tokens.at(at).to_string());
            return self.field(file, class, value);
        } else if tokens.is_word(at)
            && let Some(name) = source.resolve(at)
        {
            return self.step(Step::Name(file, name, value));
        }
        self.lost(&value, Unread::Written);
    }

    /// The instances of `class` have it.
    fn field(&mut self, file: usize, class: usize, mut value: Value) {
        value.kept = true;
        if value.path.len() > INNERMOST {
            return;
        }
        let field = (file, class, value.clone());
        if self.fields.contains(&field) {
            return;
        }
        self.fields.push(field);
        self.step(Step::This(file, class, value.clone()));
        for (at, of, own, it) in self.made.clone() {
            if (of, own) == (file, class) {
                self.value(at, it, value.clone());
            }
        }
        for [one, other] in self.kin.clone() {
            for (own, other) in [(one, other), (other, one)] {
                if own == (file, class) {
                    self.field(other.0, other.1, value.clone());
                }
            }
        }
    }

    /// `class` hands it on to the one it goes on from.
    fn related(&mut self, class: (usize, usize), parent: (usize, usize)) {
        if self.kin.contains(&[class, parent]) {
            return;
        }
        self.kin.push([class, parent]);
        for (file, own, value) in self.fields.clone() {
            for (of, other) in [(class, parent), (parent, class)] {
                if (file, own) == of {
                    self.field(other.0, other.1, value.clone());
                }
            }
        }
    }

    /// `on(…)`, with its brackets at `open` and the event in the argument
    /// `skip`.
    fn asked(&mut self, file: usize, open: usize, skip: usize, value: &Value) {
        let source = self.source(file);
        let parts = match source.tokens.is(open, "(") {
            true => source.parts(open),
            false => Vec::new(),
        };
        let Some(event) = parts.get(skip) else {
            return;
        };
        match self.texts(file, event.clone(), DEEPEST) {
            Some(events) => self.events.extend(events),
            None => self.lost(value, Unread::Written),
        }
    }

    /// `value` is the argument `index` of the call whose brackets open at
    /// `open`.
    fn called(&mut self, file: usize, open: usize, index: usize, value: &Value) {
        let source = self.source(file);
        let tokens = &source.tokens;
        let mut end = open - usize::from(tokens.is(open - 1, "?."));
        if tokens.is(end - 1, ">") {
            end = (0..end)
                .rev()
                .find(|at| tokens.is(*at, "<") && source.after_angles(*at) == Some(end))
                .unwrap_or(end);
        }
        let (start, mut last, mut index) = (chain(&source, end), end - 1, index);
        let whole = |from: usize| from..tokens.pair(open) + 1;
        let made = start > 0 && tokens.is(start - 1, "new");
        let single = start == last;
        if source.is_property(last) {
            let of = tokens.at(start);
            match tokens.at(last) {
                "call" | "bind" | "apply" if index == 0 => return,
                "call" => {
                    index -= 1;
                    last = last.saturating_sub(2).max(start);
                }
                "freeze" | "create" | "assign" if of == "Object" => {
                    return self.value(file, whole(start), value.clone());
                }
                // A table that goes by it.
                "get" | "has" | "delete" | "set" if index == 0 => return,
                _ if matches!(of, "console" | "JSON") => return,
                _ => {}
            }
        } else if single && made && tokens.is(start, "Proxy") && index == 0 {
            return self.value(file, whole(start - 1), value.clone());
        } else if single && tokens.any(start, &["String", "Boolean"]) {
            return;
        }
        let things = if single && tokens.is(start, "super") {
            let class = source.class_of(start).map(|class| &source.classes[class]);
            match class.and_then(|class| class.parent.clone()) {
                Some(parent) => self.thing(file, parent, DEEPEST),
                None => vec![Thing::Unknown],
            }
        } else {
            self.thing(file, start..last + 1, DEEPEST)
        };
        if !made && !tokens.is(start, "super") {
            return self.enter(things, index, value);
        }
        for thing in things {
            let Thing::Class(of, class) = thing else {
                self.enter(vec![thing], index, value);
                continue;
            };
            if made {
                self.made.push((file, of, class, whole(start - 1)));
                for (has, own, value) in self.fields.clone() {
                    if (has, own) == (of, class) {
                        self.value(file, whole(start - 1), value);
                    }
                }
            } else if let Some(child) = source.class_of(start) {
                self.related((file, child), (of, class));
            }
            self.construct(of, class, index, value, DEEPEST);
        }
    }

    /// Into the constructor of `class`, or of the one it goes on from.
    fn construct(&mut self, file: usize, class: usize, index: usize, value: &Value, deep: usize) {
        let source = self.source(file);
        let own = &source.classes[class];
        if let Some(it) = source.member(&own.body, "constructor")
            && let Some(function) = source.function_at.get(&it.start)
        {
            // `constructor(private pi)` keeps it too.
            if let Some(param) = source.functions[*function].params.get(index) {
                const KEEPS: [&str; 5] = ["public", "private", "protected", "readonly", "override"];
                let mut at = param.start;
                while source.tokens.any(at, &KEEPS) && source.tokens.is_word(at + 1) {
                    at += 1;
                }
                if at > param.start {
                    let mut field = value.clone();
                    field.path.insert(0, source.tokens.at(at).to_string());
                    self.field(file, class, field);
                }
            }
            return self.enter(vec![Thing::Function(file, *function)], index, value);
        }
        let Some(parent) = own.parent.clone().filter(|_| deep > 0) else {
            return;
        };
        for thing in self.thing(file, parent, deep - 1) {
            match thing {
                Thing::Class(of, parent) => {
                    self.related((file, class), (of, parent));
                    self.construct(of, parent, index, value, deep - 1);
                }
                thing => self.enter(vec![thing], index, value),
            }
        }
    }

    /// `value` is given to each of `things` as its argument `index`.
    fn enter(&mut self, things: Vec<Thing>, index: usize, value: &Value) {
        if things.is_empty() {
            self.lost(value, Unread::Written);
        }
        for thing in things {
            match thing {
                Thing::Function(file, function) => {
                    let source = self.source(file);
                    let params = &source.functions[function].params;
                    let Some(param) = params.get(index).or(params.last()) else {
                        continue;
                    };
                    if source.tokens.is(param.start, "...") {
                        self.lost(value, Unread::Written);
                        continue;
                    }
                    for (name, own) in source.names.iter().enumerate() {
                        if let What::Param {
                            function: of,
                            index: at,
                        } = own.what
                            && (of, at) == (function, index)
                        {
                            self.bind(file, name, value);
                        }
                    }
                }
                Thing::Unread(why) => self.lost(value, why),
                _ => self.lost(value, Unread::Written),
            }
        }
    }

    /// What `file` gives by `name`.
    fn given(&mut self, file: usize, name: &str, deep: usize) -> Vec<Thing> {
        let Some(deep) = deep.checked_sub(1) else {
            return vec![Thing::Unknown];
        };
        let source = self.source(file);
        match source.exports.get(name) {
            Some(Export::Own(at)) => return self.thing(file, *at..*at + 1, deep),
            Some(Export::Value(it)) => return self.thing(file, it.clone(), deep),
            Some(Export::From { from, name }) => return self.brought(file, from, name, deep),
            None => {}
        }
        // `require` gives what `module.exports` is.
        if let Some(Export::Value(it)) = source.exports.get("default")
            && name != "default"
            && source.tokens.is(it.start, "{")
        {
            return self.member(vec![Thing::Object(file, it.start)], name, deep);
        }
        let all = source.all_of.iter();
        all.flat_map(|from| self.brought(file, from, name, deep))
            .collect()
    }

    /// What `file` brings as `name` from another.
    fn brought(&mut self, file: usize, from: &str, name: &str, deep: usize) -> Vec<Thing> {
        match self.reader.module(file, from) {
            Err(why) => vec![Thing::Unread(why)],
            Ok(module) if name == WHOLE => vec![Thing::Module(module)],
            Ok(module) => self.given(module, name, deep),
        }
    }

    /// What the tokens `it` may come to.
    fn thing(&mut self, file: usize, it: Range<usize>, deep: usize) -> Vec<Thing> {
        let unknown = || vec![Thing::Unknown];
        self.looks += 1;
        let Some(deep) = deep.checked_sub(1).filter(|_| self.looks < MOST_LOOKS) else {
            return unknown();
        };
        let source = self.source(file);
        let tokens = &source.tokens;
        let (mut at, end) = (it.start, it.end);
        while at + 1 < end && tokens.any(at, &["await", "async"]) {
            at += 1;
        }
        let taken = |at: usize| !tokens.is(at + 1, ".") && !tokens.is(at + 1, "?.");
        if let Some(function) = source.function_at.get(&at).filter(|_| taken(at)) {
            return vec![Thing::Function(file, *function)];
        }
        if let Some(class) = source.class_at.get(&at) {
            return vec![Thing::Class(file, *class)];
        }
        let choices = choices(&source, at..end);
        if choices.len() > 1 {
            let each = choices.into_iter();
            return each.flat_map(|it| self.thing(file, it, deep)).collect();
        }
        let Some(it) = choices.into_iter().next() else {
            return unknown();
        };
        at = it.start;
        let mut things = match tokens.at(at) {
            "new" => {
                let open = (at + 1..end).find(|at| tokens.is(*at, "("));
                let to = open.unwrap_or(end);
                let classes = self.thing(file, at + 1..to, deep);
                at = open.map_or(end, |open| tokens.pair(open) + 1);
                let made = |thing| match thing {
                    Thing::Class(file, class) => Thing::Instance(file, class),
                    _ => Thing::Unknown,
                };
                classes.into_iter().map(made).collect()
            }
            "(" => {
                let inner = at + 1..tokens.pair(at);
                at = inner.end + 1;
                self.thing(file, inner, deep)
            }
            "{" => {
                let object = Thing::Object(file, at);
                at = tokens.pair(at) + 1;
                vec![object]
            }
            "this" => {
                let class = source.class_of(at);
                at += 1;
                vec![class.map_or(Thing::Unknown, |class| Thing::Instance(file, class))]
            }
            "import" | "require" if tokens.is(at + 1, "(") => {
                let from = tokens.text(at + 2).map(str::to_string);
                at = tokens.pair(at + 1) + 1;
                match from {
                    Some(from) => self.brought(file, &from, WHOLE, deep),
                    None => unknown(),
                }
            }
            "Object" if tokens.is(at + 2, "freeze") && tokens.is(at + 3, "(") => {
                let inner = at + 4..tokens.pair(at + 3);
                at = inner.end + 1;
                self.thing(file, inner, deep)
            }
            _ if tokens.is_word(at) => {
                let name = source.resolve(at);
                at += 1;
                match name {
                    Some(name) => self.named(file, name, deep),
                    None => unknown(),
                }
            }
            _ => return unknown(),
        };
        while at < it.end {
            if tokens.is(at, "!") {
                at += 1;
            } else if tokens.any(at, &["as", "satisfies"]) {
                break;
            } else if let Some((key, after)) = property(&source, at) {
                things = match key {
                    Some(key) => self.member(things, &key, deep),
                    None => unknown(),
                };
                at = after;
            } else if tokens.is(at, "?.") || tokens.is(at, "<") {
                at = source.after_angles(at).unwrap_or(at + 1);
            } else if tokens.is(at, "(") {
                things = self.returned(things, deep);
                at = tokens.pair(at) + 1;
            } else {
                return unknown();
            }
        }
        things
    }

    /// What a name may be.
    fn named(&mut self, file: usize, name: usize, deep: usize) -> Vec<Thing> {
        let source = self.source(file);
        let own = &source.names[name];
        let mut things = match &own.what {
            What::Function(function) => vec![Thing::Function(file, *function)],
            What::Class(class) => vec![Thing::Class(file, *class)],
            What::Value(it) => self.thing(file, it.clone(), deep),
            What::Each(it) => match self.items(file, it.clone(), deep) {
                Some(items) => items
                    .into_iter()
                    .flat_map(|(file, it)| self.thing(file, it, deep))
                    .collect(),
                None => vec![Thing::Unknown],
            },
            What::Import { from, name } => self.brought(file, from, name, deep),
            What::Param { .. } | What::Other => vec![Thing::Unknown],
        };
        for key in &own.path {
            things = self.member(things, key, deep);
        }
        things
    }

    /// The property `key` of each of `things`.
    fn member(&mut self, things: Vec<Thing>, key: &str, deep: usize) -> Vec<Thing> {
        let Some(deep) = deep.checked_sub(1) else {
            return vec![Thing::Unknown];
        };
        let mut found = Vec::new();
        for thing in things {
            let (file, body, parent) = match thing {
                Thing::Module(module) => {
                    found.extend(self.given(module, key, deep));
                    continue;
                }
                Thing::Unread(_) => {
                    found.push(thing);
                    continue;
                }
                Thing::Object(file, open) => {
                    (file, open + 1..self.source(file).tokens.pair(open), None)
                }
                Thing::Instance(file, class) | Thing::Class(file, class) => {
                    let source = self.source(file);
                    let class = &source.classes[class];
                    (file, class.body.clone(), class.parent.clone())
                }
                Thing::Function(..) | Thing::Unknown => {
                    found.push(Thing::Unknown);
                    continue;
                }
            };
            let own = self.source(file).member(&body, key);
            match (own, parent) {
                (Some(it), _) => found.extend(self.thing(file, it, deep)),
                (None, Some(parent)) => {
                    let parents = self.thing(file, parent, deep);
                    found.extend(self.member(parents, key, deep));
                }
                (None, None) => found.push(Thing::Unknown),
            }
        }
        found
    }

    /// What each of `things` gives back when it is called.
    fn returned(&mut self, things: Vec<Thing>, deep: usize) -> Vec<Thing> {
        let mut found = Vec::new();
        for thing in things {
            let Thing::Function(file, function) = thing else {
                found.push(match thing {
                    Thing::Unread(_) => thing,
                    _ => Thing::Unknown,
                });
                continue;
            };
            let source = self.source(file);
            let own = &source.functions[function];
            if own.value {
                found.extend(self.thing(file, own.body.clone(), deep));
                continue;
            }
            for at in own.body.clone() {
                if !source.tokens.is(at, "return") || source.function_of(at) != Some(function) {
                    continue;
                }
                let it = at + 1..source.value_end(at + 1);
                let nothing = it.len() == 1
                    && (source
                        .tokens
                        .any(at + 1, &["undefined", "null", "true", "false"])
                        || source.tokens.list[at + 1].kind != Kind::Word);
                if !it.is_empty() && !nothing {
                    found.extend(self.thing(file, it, deep));
                }
            }
        }
        found
    }

    /// Where the value of the tokens `it` is written: a constant's, here or in
    /// another file. The same tokens when they aren't a name.
    fn written(&mut self, file: usize, it: Range<usize>, deep: usize) -> (usize, Range<usize>) {
        let source = self.source(file);
        let tokens = &source.tokens;
        let it = bare(&source, it);
        let Some(deep) = deep.checked_sub(1) else {
            return (file, it);
        };
        if it.len() != 1 || !tokens.is_word(it.start) {
            return (file, it);
        }
        let name = source.resolve(it.start).map(|name| &source.names[name]);
        match name.map(|name| (&name.what, name.path.is_empty() && !name.changes)) {
            Some((What::Value(own), true)) => self.written(file, own.clone(), deep),
            Some((What::Import { from, name }, true)) => {
                match self.passed(file, from, name, deep) {
                    Some((file, own)) => self.written(file, own, deep),
                    None => (file, it),
                }
            }
            _ => (file, it),
        }
    }

    /// Where what `file` brings as `name` is, through the files that only
    /// pass it on.
    fn passed(
        &mut self,
        file: usize,
        from: &str,
        name: &str,
        deep: usize,
    ) -> Option<(usize, Range<usize>)> {
        let deep = deep.checked_sub(1)?;
        let file = self.reader.module(file, from).ok()?;
        let source = self.source(file);
        match source.exports.get(name) {
            Some(Export::Own(at)) => Some((file, *at..*at + 1)),
            Some(Export::Value(it)) => Some((file, it.clone())),
            Some(Export::From { from, name }) => self.passed(file, from, name, deep),
            None => {
                let mut all = source.all_of.iter();
                all.find_map(|from| self.passed(file, from, name, deep))
            }
        }
    }

    /// The items of the list that the tokens `it` come to. None when it can't
    /// be told.
    fn items(
        &mut self,
        file: usize,
        it: Range<usize>,
        deep: usize,
    ) -> Option<Vec<(usize, Range<usize>)>> {
        let deep = deep.checked_sub(1)?;
        let (file, it) = self.written(file, it, deep);
        let source = self.source(file);
        let tokens = &source.tokens;
        if tokens.is(it.start, "new") && tokens.is(it.start + 1, "Set") {
            let open = (it.start..it.end).find(|at| tokens.is(*at, "("))?;
            return self.items(file, open + 1..tokens.pair(open), deep);
        }
        if !tokens.is(it.start, "[") || tokens.pair(it.start) + 1 != it.end {
            return None;
        }
        let mut items = Vec::new();
        for part in source.parts(it.start) {
            if tokens.is(part.start, "...") {
                items.extend(self.items(file, part.start + 1..part.end, deep)?);
            } else {
                items.push((file, part));
            }
        }
        Some(items)
    }

    /// The texts that the tokens `it` may be. None when it can't be told.
    fn texts(&mut self, file: usize, it: Range<usize>, deep: usize) -> Option<Vec<String>> {
        let deep = deep.checked_sub(1)?;
        let (file, it) = self.written(file, it, deep);
        let source = self.source(file);
        let tokens = &source.tokens;
        if it.is_empty() {
            return None;
        }
        let choices = choices(&source, it.clone());
        if choices.len() > 1 {
            let mut texts = Vec::new();
            for choice in choices {
                texts.extend(self.texts(file, choice, deep)?);
            }
            return Some(texts);
        }
        if it.len() == 1 {
            if let Some(text) = tokens.text(it.start) {
                return Some(vec![text.to_string()]);
            }
            let name = source.resolve(it.start).map(|name| &source.names[name])?;
            let What::Each(list) = &name.what else {
                return None;
            };
            if !name.path.is_empty() || name.changes {
                return None;
            }
            let mut texts = Vec::new();
            for (file, item) in self.items(file, list.clone(), deep)? {
                texts.extend(self.texts(file, item, deep)?);
            }
            return Some(texts);
        }
        // `EVENTS.start`
        let (key, after) = property(&source, it.end.checked_sub(2)?)?;
        if after != it.end {
            return None;
        }
        let (file, of) = self.written(file, it.start..it.end - 2, deep);
        let source = self.source(file);
        if !source.tokens.is(of.start, "{") {
            return None;
        }
        let own = source.member(&(of.start + 1..source.tokens.pair(of.start)), &key?)?;
        self.texts(file, own, deep)
    }
}

impl Value {
    fn is_on(&self) -> bool {
        self.on && self.path.is_empty()
    }

    /// Go on to its property `key`. False when that has nothing to do with
    /// Pi's object.
    fn property(&mut self, key: &str) -> bool {
        if let Some(first) = self.path.first() {
            let it = first == key;
            if it {
                self.path.remove(0);
            }
            return it;
        }
        let on = !self.on && key == "on";
        self.on |= on;
        on
    }
}

/// Whether the name at `at` is used there, and not a key, a type's or a
/// method's.
fn is_used(source: &Source, at: usize) -> bool {
    let tokens = &source.tokens;
    let key = tokens.is(at + 1, ":") && !chooses(source, at + 1);
    let maybe = tokens.is(at + 1, "?") && tokens.is(at + 2, ":");
    !source.is_property(at) && !key && !maybe && !source.function_at.contains_key(&at)
}

/// Whether the `:` at `at` is the one of a `?`.
fn chooses(source: &Source, at: usize) -> bool {
    let tokens = &source.tokens;
    if !tokens.is(at, ":") {
        return false;
    }
    let mut depth = 0;
    let mut at = at;
    while let Some(before) = at.checked_sub(1) {
        match tokens.at(before) {
            "?" if depth == 0 => return true,
            "?" => depth -= 1,
            ":" => depth += 1,
            "," | ";" | "(" | "[" | "{" | "${" => return false,
            _ => {}
        }
        at = tokens.pair(before).min(before);
    }
    false
}

/// Whether a `(` after `at` calls what ends there.
fn calls(source: &Source, at: usize) -> bool {
    source.tokens.ends_value(at) || source.tokens.any(at, &[">", "?."])
}

/// The property taken at `at`, and where that ends. Its name is None when it
/// is worked out.
fn property(source: &Source, at: usize) -> Option<(Option<String>, usize)> {
    let tokens = &source.tokens;
    let dot = tokens.any(at, &[".", "?."]);
    if dot && tokens.is_word(at + 1) {
        return Some((Some(tokens.at(at + 1).to_string()), at + 2));
    }
    let open = at + usize::from(tokens.is(at, "?."));
    if !tokens.is(open, "[") || (tokens.list[open].first && !dot) {
        return None;
    }
    let close = tokens.pair(open);
    let key = tokens.text(open + 1).filter(|_| close == open + 2);
    Some((key.map(str::to_string), close + 1))
}

/// Where the expression that goes on into `at` starts.
fn start_of(source: &Source, at: usize) -> usize {
    let tokens = &source.tokens;
    let mut at = at;
    while let Some(before) = at.checked_sub(1) {
        let opens = tokens.pair(before) > before;
        let key = tokens.is(before, ":") && !chooses(source, before);
        let ends = [",", ";", "=", "=>", "return", "default", "??=", "||="];
        let line = tokens.list[at].first && tokens.is_word(at) && tokens.ends_value(before);
        if opens || key || line || tokens.any(before, &ends) {
            break;
        }
        at = tokens.pair(before).min(before);
    }
    at
}

/// Where what is called, and ends at `end`, starts: `a.b(c).d`.
fn chain(source: &Source, end: usize) -> usize {
    let tokens = &source.tokens;
    let mut at = end;
    while let Some(before) = at.checked_sub(1) {
        if tokens.is(before, "!") {
            at = before;
            continue;
        }
        at = tokens.pair(before).min(before);
        let bracket = at != before;
        if source.is_property(at) {
            at -= 1;
        } else if !(bracket && at > 0 && tokens.ends_value(at - 1)) {
            break;
        }
    }
    at
}

/// `it` without the brackets, the types and the `Object.freeze` around it.
fn bare(source: &Source, it: Range<usize>) -> Range<usize> {
    let tokens = &source.tokens;
    let mut it = it;
    loop {
        let mut at = it.start;
        while at < it.end {
            if tokens.any(at, &["as", "satisfies"]) && at > it.start {
                it.end = at;
                break;
            }
            at = tokens.pair(at).max(at) + 1;
        }
        let whole = |open: usize| tokens.is(open, "(") && tokens.pair(open) + 1 == it.end;
        if whole(it.start) {
            it = it.start + 1..it.end - 1;
        } else if tokens.is(it.start, "Object")
            && tokens.is(it.start + 2, "freeze")
            && whole(it.start + 3)
        {
            it = it.start + 4..it.end - 1;
        } else {
            return it;
        }
    }
}

/// The values that `it` may be, for `a ?? b` and `c ? a : b`; itself when it
/// is only one.
fn choices(source: &Source, it: Range<usize>) -> Vec<Range<usize>> {
    let tokens = &source.tokens;
    let mut found = Vec::new();
    let (mut from, mut at) = (it.start, it.start);
    while at < it.end {
        if tokens.any(at, &["??", "||", "&&", "?", ":"]) {
            // What is only asked isn't one of them.
            if !tokens.any(at, &["&&", "?"]) {
                found.push(from..at);
            }
            from = at + 1;
        }
        at = tokens.pair(at).max(at) + 1;
    }
    found.push(from..it.end);
    found.retain(|it| !it.is_empty());
    found
}
