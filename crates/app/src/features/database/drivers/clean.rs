//! The words of an error before anybody sees them: without the password, nor
//! what an address carries of one.

use super::Secret;
use std::fmt;

/// Longer than this isn't read by anybody.
const LONGEST: usize = 2000;
const HIDDEN: &str = "•••";

/// Knows what mustn't be said.
#[derive(Clone, Default)]
pub(super) struct Cleaner(Vec<zeroize::Zeroizing<String>>);

impl Cleaner {
    pub(super) fn new(secret: Option<&Secret>) -> Self {
        let Some(secret) = secret
            .map(Secret::reveal)
            .filter(|secret| !secret.is_empty())
        else {
            return Self::default();
        };
        // As it is, and as an address, a text or a program writes it.
        let mut ways = vec![
            secret.to_string(),
            percent(secret, false),
            percent(secret, true),
            secret.replace('\'', "''"),
            secret.replace('\\', "\\\\").replace('"', "\\\""),
        ];
        // The longest first: one may hold another.
        ways.sort_by_key(|way| std::cmp::Reverse(way.len()));
        ways.dedup();
        Self(ways.into_iter().map(Into::into).collect())
    }

    pub(super) fn text(&self, said: impl fmt::Display) -> String {
        let mut said = said.to_string();
        for way in &self.0 {
            said = hide(&said, way);
        }
        said = addresses(&said);
        if let Some((cut, _)) = said.char_indices().nth(LONGEST) {
            said.truncate(cut);
            said.push('…');
        }
        said
    }
}

/// As an address writes it: every byte that isn't a letter or a number.
fn percent(text: &str, small: bool) -> String {
    text.bytes()
        .map(|byte| match byte {
            byte if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) => {
                char::from(byte).to_string()
            }
            byte if small => format!("%{byte:02x}"),
            byte => format!("%{byte:02X}"),
        })
        .collect()
}

/// A short one only where it is a word by itself: hiding each `a` of a text
/// would say that the password is `a`.
fn hide(said: &str, secret: &str) -> String {
    if secret.chars().count() >= 4 {
        return said.replace(secret, HIDDEN);
    }
    let edge = |other: Option<char>| other.is_none_or(|other| !other.is_alphanumeric());
    let mut out = String::new();
    let mut rest = said;
    let mut before = None;
    while let Some(at) = rest.find(secret) {
        let (left, right) = (&rest[..at], &rest[at + secret.len()..]);
        out.push_str(left);
        let alone = edge(left.chars().next_back().or(before)) && edge(right.chars().next());
        out.push_str(if alone { HIDDEN } else { secret });
        before = secret.chars().next_back();
        rest = right;
    }
    out.push_str(rest);
    out
}

/// What is between the `:` and the `@` of any address.
fn addresses(said: &str) -> String {
    let mut out = String::new();
    let mut rest = said;
    while let Some(at) = rest.find("://") {
        let from = at + 3;
        let end = rest[from..]
            .find(|other: char| {
                other.is_whitespace() || matches!(other, '"' | '\'' | '`' | '<' | '>')
            })
            .map_or(rest.len(), |end| from + end);
        out.push_str(&rest[..from]);
        let address = &rest[from..end];
        match address.rfind('@') {
            Some(enters) => {
                let user = address[..enters].split(':').next().unwrap_or_default();
                out.push_str(user);
                if user.len() < enters {
                    out.push(':');
                    out.push_str(HIDDEN);
                }
                out.push_str(&address[enters..]);
            }
            None => out.push_str(address),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_hidden_however_it_is_written() {
        let clean = Cleaner::new(Some(&Secret::new("p@ss'w/rd\\")));
        for said in [
            "wrong: p@ss'w/rd\\!",
            "wrong: p%40ss%27w%2Frd%5C",
            "wrong: p%40ss%27w%2frd%5c",
            "wrong: 'p@ss''w/rd\\'",
            "wrong: \"p@ss'w/rd\\\\\"",
        ] {
            let shown = clean.text(said);
            assert!(shown.contains(HIDDEN), "{shown}");
            assert!(!shown.contains("ss'") && !shown.contains("rd"), "{shown}");
        }
    }

    #[test]
    fn a_short_one_does_not_say_itself() {
        let clean = Cleaner::new(Some(&Secret::new("a")));
        assert_eq!(clean.text("a table, bad 'a'"), "••• table, bad '•••'");
        assert_eq!(clean.text("banana"), "banana");
        assert_eq!(Cleaner::new(Some(&Secret::new(""))).text("abc"), "abc");
    }

    #[test]
    fn the_password_of_any_address_goes() {
        let clean = Cleaner::default();
        assert_eq!(
            clean.text("at postgres://ana:x@y@host:5/db and http://a.b/c"),
            "at postgres://ana:•••@host:5/db and http://a.b/c"
        );
        assert_eq!(clean.text("mongodb://ana@h"), "mongodb://ana@h");
        assert!(clean.text("ñ".repeat(5000)).chars().count() <= LONGEST + 1);
    }
}
