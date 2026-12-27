//! Which files Pi's `skills` and `extensions` settings turn on and off, and
//! the entries that turn one: Pi's `package-manager.js` (`applyPatterns`,
//! `isEnabledByOverrides`, `applyAutoloadDisabledPatterns`) and what its own
//! `pi config` writes (`config-selector.js`). `-path` and `+path` name one
//! file, `!glob` leaves out what it matches, anything else picks what it
//! matches; `-` wins over `+`, which wins over `!`.

use std::path::Path;

/// A file as the patterns see it: whole, and from the folder its settings
/// count from. Both with `/`, on every system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub base: String,
}

/// How the settings that rule a file read their list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Found in a folder Pi scans: on unless an entry turns it off.
    Found,
    /// Named by the list itself: also has to match its globs, if any.
    Listed,
    /// A package's: no list is everything, an empty one is nothing.
    Package,
    /// A project's changes over a package of the user's (`autoload: false`):
    /// says something only of what it names.
    Delta,
}

/// `path` with `/` between its parts.
pub fn posix(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

impl Target {
    pub fn new(path: &Path, base: &Path) -> Self {
        Self {
            path: posix(path),
            base: posix(base),
        }
    }

    /// The path from the base, as Pi writes it in the settings.
    pub fn relative(&self) -> String {
        let parts = |path: &str| -> Vec<String> {
            path.split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect()
        };
        let (path, base) = (parts(&self.path), parts(&self.base));
        let same = path.iter().zip(&base).take_while(|(a, b)| a == b).count();
        std::iter::repeat_n("..".to_string(), base.len() - same)
            .chain(path[same..].iter().cloned())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The file's folder, for a skill, which patterns may name instead.
    fn folder(&self) -> Option<Self> {
        let folder = self.path.strip_suffix("/SKILL.md")?;
        Some(Self {
            path: folder.to_string(),
            base: self.base.clone(),
        })
    }

    fn is(&self, pattern: &str, home: &str) -> bool {
        let pattern = pattern
            .strip_prefix("./")
            .or_else(|| pattern.strip_prefix(".\\"))
            .unwrap_or(pattern);
        let pattern = expanded(pattern, home);
        let named = |target: &Self| target.path == pattern || target.relative() == pattern;
        named(self) || self.folder().as_ref().is_some_and(named)
    }

    fn matches(&self, pattern: &str, home: &str) -> bool {
        let pattern = expanded(pattern, home);
        let matched = |target: &Self| {
            let name = target.path.rsplit('/').next().unwrap_or_default();
            glob(&pattern, &target.relative())
                || glob(&pattern, name)
                || glob(&pattern, &target.path)
        };
        matched(self) || self.folder().as_ref().is_some_and(matched)
    }

    /// Whether `entry` is a `-` or `+` that names this file.
    fn is_named_by(&self, entry: &str, home: &str) -> bool {
        entry
            .strip_prefix(['-', '+'])
            .is_some_and(|pattern| self.is(pattern, home))
    }
}

/// `pattern` with `/` and the home folder in the place of `~`.
fn expanded(pattern: &str, home: &str) -> String {
    let pattern = if cfg!(windows) {
        pattern.replace('\\', "/")
    } else {
        pattern.to_string()
    };
    match pattern.strip_prefix('~') {
        Some("") => home.to_string(),
        Some(rest) if rest.starts_with('/') => format!("{home}{rest}"),
        _ => pattern,
    }
}

/// Whether `list` leaves `target` on. None when it says nothing of it
/// ([`Rule::Delta`]).
pub fn state(rule: Rule, target: &Target, list: Option<&[String]>, home: &str) -> Option<bool> {
    let entries = list.unwrap_or_default();
    if rule == Rule::Delta {
        return entries
            .iter()
            .rev()
            .find_map(|entry| match entry.split_at_checked(1) {
                Some((sign @ ("-" | "+"), named)) => target.is(named, home).then_some(sign == "+"),
                Some(("!", pattern)) => target.matches(pattern, home).then_some(false),
                _ => target.matches(entry, home).then_some(true),
            });
    }
    if rule == Rule::Package && list.is_some_and(<[String]>::is_empty) {
        return Some(false);
    }
    let mut picks = entries.iter().filter(|entry| {
        !entry.starts_with(['-', '+', '!']) && (rule == Rule::Package || is_pattern(entry))
    });
    let signed = |sign: char| {
        entries
            .iter()
            .filter_map(move |entry| entry.strip_prefix(sign))
    };
    let picked = rule == Rule::Found || {
        let mut picks = picks.by_ref().peekable();
        picks.peek().is_none() || picks.any(|pattern| target.matches(pattern, home))
    };
    let left_out = signed('!').any(|pattern| target.matches(pattern, home));
    let named = |sign| signed(sign).any(|pattern| target.is(pattern, home));
    Some(!named('-') && (named('+') || (picked && !left_out)))
}

/// The list that leaves `target` `on` and each of `others` as it was: without
/// this file's own `-` and `+` entries when that is enough, else with one more.
/// None is no list at all.
pub fn toggled(
    rule: Rule,
    target: &Target,
    others: &[(Rule, Target)],
    list: Option<&[String]>,
    on: bool,
    home: &str,
) -> Option<Vec<String>> {
    let before: Vec<Option<bool>> = others
        .iter()
        .map(|(rule, other)| state(*rule, other, list, home))
        .collect();
    let right = |list: Option<&[String]>| {
        state(rule, target, list, home) == Some(on)
            && others
                .iter()
                .zip(&before)
                .all(|((rule, other), before)| state(*rule, other, list, home) == *before)
    };
    let rest: Vec<String> = list
        .unwrap_or_default()
        .iter()
        .filter(|entry| !target.is_named_by(entry, home))
        .cloned()
        .collect();
    if rest.is_empty() && right(None) {
        return None;
    }
    if right(Some(&rest)) {
        return Some(rest);
    }
    // Another file with the same path from its own base would follow a
    // relative entry: then this one is named whole.
    let relative = target.relative();
    let name = if others.iter().any(|(_, other)| other.is(&relative, home)) {
        &target.path
    } else {
        &relative
    };
    let with = |entry: String| {
        let mut list = rest.clone();
        list.push(entry);
        list
    };
    // Where only what is picked is on, picking this one leaves the rest off.
    if on && rule == Rule::Package {
        let picked = with(name.clone());
        if right(Some(&picked)) {
            return Some(picked);
        }
    }
    let mut next = with(format!("{}{name}", if on { '+' } else { '-' }));
    // What an entry now gone also did to others is said of each.
    for ((rule, other), before) in others.iter().zip(&before) {
        if let Some(on) = before
            && state(*rule, other, Some(&next), home) != Some(*on)
        {
            next.push(format!("{}{}", if *on { '+' } else { '-' }, other.path));
        }
    }
    Some(next)
}

/// A project's list with what it says of `target`, a file of the user's:
/// `want`, or nothing (as every other project has it). Out of a package the
/// file has to be named too, or Pi doesn't look for it there.
pub fn overridden(
    target: &Target,
    packaged: bool,
    list: Option<&[String]>,
    want: Option<bool>,
    home: &str,
) -> Option<Vec<String>> {
    let mut next: Vec<String> = list
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            !target.is_named_by(entry, home) && (packaged || expanded(entry, home) != target.path)
        })
        .cloned()
        .collect();
    if let Some(on) = want {
        let sign = if on { '+' } else { '-' };
        if packaged {
            next.push(format!("{sign}{}", target.relative()));
        } else {
            next.extend([target.path.clone(), format!("{sign}{}", target.path)]);
        }
    }
    (!next.is_empty()).then_some(next)
}

/// Whether an entry is a pattern, not the path of a file or folder to load.
pub fn is_pattern(entry: &str) -> bool {
    entry.starts_with(['-', '+', '!']) || entry.contains(['*', '?'])
}

/// `text` against a glob as minimatch reads it: `*` and `?` stay inside one
/// part, `**` crosses them, none of them takes a leading dot.
pub fn glob(pattern: &str, text: &str) -> bool {
    let text: Vec<&str> = text.split('/').collect();
    braces(pattern).iter().any(|pattern| {
        let pattern: Vec<&str> = pattern.split('/').collect();
        parts_match(&pattern, &text)
    })
}

/// `a{b,c}` as `ab` and `ac`.
fn braces(pattern: &str) -> Vec<String> {
    let mut depth = 0;
    let mut open = None;
    let mut cuts = Vec::new();
    for (at, c) in pattern.char_indices() {
        match c {
            '{' => {
                depth += 1;
                if depth == 1 {
                    open = Some(at);
                    cuts.clear();
                }
            }
            ',' if depth == 1 => cuts.push(at),
            '}' if depth > 0 => {
                depth -= 1;
                if let (0, Some(open), false) = (depth, open, cuts.is_empty()) {
                    let (head, tail) = (&pattern[..open], &pattern[at + 1..]);
                    let starts = std::iter::once(open).chain(cuts.iter().copied());
                    let ends = cuts.iter().copied().chain([at]);
                    return starts
                        .zip(ends)
                        .flat_map(|(from, to)| {
                            braces(&format!("{head}{}{tail}", &pattern[from + 1..to]))
                        })
                        .collect();
                }
            }
            _ => {}
        }
    }
    vec![pattern.to_string()]
}

fn parts_match(pattern: &[&str], text: &[&str]) -> bool {
    match (pattern, text) {
        ([], []) => true,
        (["**", rest @ ..], _) => {
            parts_match(rest, text)
                || matches!(text, [first, after @ ..]
                    if !first.starts_with('.') && parts_match(pattern, after))
        }
        ([first, rest @ ..], [part, after @ ..]) => {
            part_matches(first, part) && parts_match(rest, after)
        }
        _ => false,
    }
}

/// One part of a path against one of a glob.
pub fn part_matches(pattern: &str, part: &str) -> bool {
    if !pattern.contains(['*', '?', '[']) {
        return pattern == part;
    }
    if part.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let mut expression = String::from("^(?s)");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => expression.push_str(".*"),
            '?' => expression.push('.'),
            '[' if chars.clone().any(|c| c == ']') => {
                expression.push('[');
                if chars.next_if(|c| matches!(c, '!' | '^')).is_some() {
                    expression.push('^');
                }
                for c in chars.by_ref().take_while(|c| *c != ']') {
                    if matches!(c, '[' | '\\' | '&' | '~' | '^') {
                        expression.push('\\');
                    }
                    expression.push(c);
                }
                expression.push(']');
            }
            c => expression.push_str(&regex::escape(&c.to_string())),
        }
    }
    expression.push('$');
    regex::Regex::new(&expression).is_ok_and(|expression| expression.is_match(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/ana";

    fn target(path: &str, base: &str) -> Target {
        Target {
            path: path.into(),
            base: base.into(),
        }
    }

    fn list(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| entry.to_string()).collect()
    }

    fn mine() -> Target {
        target("/home/ana/.agents/skills/pdf/SKILL.md", "/home/ana/.agents")
    }

    #[test]
    fn a_glob_reads_as_minimatch_does() {
        for (pattern, text, expected) in [
            ("skills/*/SKILL.md", "skills/pdf/SKILL.md", true),
            ("skills/*", "skills/pdf/SKILL.md", false),
            ("skills/**", "skills/a/b/SKILL.md", true),
            ("**/SKILL.md", "SKILL.md", true),
            ("p?f", "pdf", true),
            ("[pq]df", "qdf", true),
            ("[!p]df", "pdf", false),
            ("{pdf,docx}", "docx", true),
            ("*.md", "a+b.md", true),
            ("*", ".hidden", false),
            (
                "/home/**/SKILL.md",
                "/home/ana/.agents/skills/pdf/SKILL.md",
                false,
            ),
        ] {
            assert_eq!(glob(pattern, text), expected, "{pattern} on {text}");
        }
    }

    #[test]
    fn a_found_file_is_on_until_an_entry_turns_it_off() {
        for (entries, expected) in [
            (&[][..], true),
            (&["-skills/pdf/SKILL.md"], false),
            (&["-skills/pdf"], false),
            (&["-./skills/pdf"], false),
            (&["-/home/ana/.agents/skills/pdf/SKILL.md"], false),
            (&["-~/.agents/skills/pdf"], false),
            (&["-pdf"], true),
            (&["!pdf"], false),
            (&["!skills/p*"], false),
            (&["!pdf", "+skills/pdf"], true),
            (&["+skills/pdf", "-skills/pdf"], false),
            // A plain entry picks nothing here.
            (&["docx"], true),
        ] {
            assert_eq!(
                state(Rule::Found, &mine(), Some(&list(entries)), HOME),
                Some(expected),
                "{entries:?}"
            );
        }
        assert_eq!(state(Rule::Found, &mine(), None, HOME), Some(true));
    }

    #[test]
    fn a_listed_file_also_answers_to_the_globs_that_pick() {
        for (entries, expected) in [
            (&[][..], true),
            (&["doc*"], false),
            (&["pd*"], true),
            (&["doc*", "+skills/pdf"], true),
        ] {
            assert_eq!(
                state(Rule::Listed, &mine(), Some(&list(entries)), HOME),
                Some(expected),
                "{entries:?}"
            );
        }
    }

    #[test]
    fn a_package_list_that_is_empty_turns_everything_off() {
        let file = target("/p/skills/a/SKILL.md", "/p");
        assert_eq!(state(Rule::Package, &file, None, HOME), Some(true));
        assert_eq!(state(Rule::Package, &file, Some(&[]), HOME), Some(false));
        assert_eq!(
            state(Rule::Package, &file, Some(&list(&["skills/b"])), HOME),
            Some(false)
        );
        // A project's changes say something only of what they name.
        assert_eq!(state(Rule::Delta, &file, None, HOME), None);
        assert_eq!(
            state(Rule::Delta, &file, Some(&list(&["-skills/b"])), HOME),
            None
        );
        assert_eq!(
            state(
                Rule::Delta,
                &file,
                Some(&list(&["-skills/a/SKILL.md"])),
                HOME
            ),
            Some(false)
        );
        assert_eq!(
            state(
                Rule::Delta,
                &file,
                Some(&list(&["-skills/a/SKILL.md", "+skills/a/SKILL.md"])),
                HOME
            ),
            Some(true),
            "the last one wins"
        );
    }

    #[test]
    fn turning_a_file_off_adds_pis_entry_and_on_again_leaves_no_trace() {
        let off = toggled(Rule::Found, &mine(), &[], None, false, HOME).unwrap();
        assert_eq!(off, list(&["-skills/pdf/SKILL.md"]));
        assert_eq!(
            toggled(Rule::Found, &mine(), &[], Some(&off), true, HOME),
            None
        );

        // What others wrote stays, in its place.
        let before = list(&["~/more", "!old", "+skills/pdf"]);
        let off = toggled(Rule::Found, &mine(), &[], Some(&before), false, HOME).unwrap();
        assert_eq!(off, list(&["~/more", "!old", "-skills/pdf/SKILL.md"]));
        assert_eq!(
            toggled(Rule::Found, &mine(), &[], Some(&off), true, HOME).unwrap(),
            list(&["~/more", "!old"])
        );
    }

    #[test]
    fn a_file_left_out_by_a_glob_is_turned_on_by_name() {
        let before = list(&["!p*"]);
        assert_eq!(
            toggled(Rule::Found, &mine(), &[], Some(&before), true, HOME).unwrap(),
            list(&["!p*", "+skills/pdf/SKILL.md"])
        );
    }

    #[test]
    fn a_file_with_the_same_relative_path_elsewhere_is_named_whole() {
        let twin = target(
            "/home/ana/.gentle-shell/agent/skills/pdf/SKILL.md",
            "/home/ana/.gentle-shell/agent",
        );
        assert_eq!(
            toggled(
                Rule::Found,
                &mine(),
                &[(Rule::Found, twin)],
                None,
                false,
                HOME
            )
            .unwrap(),
            list(&["-/home/ana/.agents/skills/pdf/SKILL.md"])
        );
    }

    #[test]
    fn turning_on_one_skill_of_a_package_that_has_none_leaves_the_rest_off() {
        let a = target("/p/skills/a/SKILL.md", "/p");
        let b = [(Rule::Package, target("/p/skills/b/SKILL.md", "/p"))];
        assert_eq!(
            toggled(Rule::Package, &a, &b, Some(&[]), true, HOME).unwrap(),
            list(&["skills/a/SKILL.md"])
        );
        // The last one turned off here comes back with no list at all.
        let off = toggled(Rule::Package, &a, &b, None, false, HOME).unwrap();
        assert_eq!(off, list(&["-skills/a/SKILL.md"]));
        assert_eq!(toggled(Rule::Package, &a, &b, Some(&off), true, HOME), None);
    }

    #[test]
    fn a_project_names_the_users_file_to_turn_it_off_there() {
        let here = target("/home/ana/.agents/skills/pdf/SKILL.md", "/work/app/.pi");
        let whole = "/home/ana/.agents/skills/pdf/SKILL.md";
        let off = overridden(&here, false, None, Some(false), HOME).unwrap();
        assert_eq!(off, list(&[whole, &format!("-{whole}")]));
        assert_eq!(overridden(&here, false, Some(&off), None, HOME), None);
        // Turned the other way: one pair, never two.
        assert_eq!(
            overridden(&here, false, Some(&off), Some(true), HOME).unwrap(),
            list(&[whole, &format!("+{whole}")])
        );

        let packaged = target("/p/skills/a/SKILL.md", "/p");
        assert_eq!(
            overridden(&packaged, true, None, Some(false), HOME).unwrap(),
            list(&["-skills/a/SKILL.md"])
        );
    }

    #[test]
    fn a_path_is_told_from_a_pattern() {
        assert!(!is_pattern("~/skills"));
        for entry in ["-a", "+a", "!a", "a*", "a?"] {
            assert!(is_pattern(entry), "{entry}");
        }
    }
}
