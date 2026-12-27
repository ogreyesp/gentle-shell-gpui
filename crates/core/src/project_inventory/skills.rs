//! A skill's `SKILL.md` as Pi reads it, the lines it takes in the list every
//! conversation starts with (`skills.js`, `formatSkillsForPrompt`), and the
//! skills that look like the same one.

use super::reasons::Problem;

/// What a skill says of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub description: String,
    /// An agent sees it in the list. Off with `disable-model-invocation`: only
    /// `/skill:` starts it.
    pub listed: bool,
}

/// Read `text`, the file of a skill. `declared` is a `SKILL.md`; any other
/// `.md` is one only when it has a description. `folder` names a skill that
/// doesn't. The error says why Pi leaves it out; None is no skill at all.
pub fn read(text: &str, declared: bool, folder: &str) -> Result<Option<Meta>, Problem> {
    let refused = |why: Problem| {
        if declared { Err(why) } else { Ok(None) }
    };
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let header = text
        .starts_with("---")
        .then(|| text[3..].find("\n---").and_then(|end| text.get(4..end + 3)))
        .flatten()
        .unwrap_or_default();
    let (Ok(name), Ok(description), Ok(hidden)) = (
        scalar(header, "name"),
        scalar(header, "description"),
        scalar(header, "disable-model-invocation"),
    ) else {
        return refused(Problem::BadHeader);
    };
    let description = match description {
        Some(Scalar::Text(text)) if !text.trim().is_empty() => text,
        _ => return refused(Problem::NoDescription),
    };
    Ok(Some(Meta {
        name: match name {
            Some(Scalar::Text(name)) if !name.is_empty() => name,
            _ => folder.to_string(),
        },
        description,
        listed: hidden != Some(Scalar::Other("true".into())),
    }))
}

/// What a skill's file says below its header; all of it when it has none.
pub fn body(text: &str) -> &str {
    let text = text.trim_start_matches('\u{feff}');
    let below = || {
        let rest = text.strip_prefix("---")?;
        let last = &rest[rest.find("\n---")? + 1..];
        let below = last.split_once('\n').map_or("", |(_, below)| below);
        Some(below.trim_start_matches(['\r', '\n']))
    };
    below().unwrap_or(text)
}

#[derive(Debug, PartialEq)]
enum Scalar {
    Text(String),
    /// A number, a yes or no, nothing, a list or a map, as written.
    Other(String),
}

/// The value of `key` at the first level of a YAML `header`: text in any of
/// the ways YAML writes it. The error is a header a YAML reader refuses.
fn scalar(header: &str, key: &str) -> Result<Option<Scalar>, ()> {
    let mut lines = header.lines();
    let Some(first) = lines.by_ref().find_map(|line| {
        let rest = line.strip_prefix(key)?.trim_start().strip_prefix(':')?;
        (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| rest.trim())
    }) else {
        return Ok(None);
    };
    let rest: Vec<&str> = lines
        .take_while(|line| line.trim().is_empty() || line.starts_with([' ', '\t']))
        .collect();
    let text = match first.chars().next() {
        Some(style @ ('|' | '>')) => block(style, &first[1..], &rest),
        Some(quote @ ('"' | '\'')) => {
            let whole = std::iter::once(&first[1..])
                .chain(rest.iter().copied())
                .collect::<Vec<_>>()
                .join("\n");
            quoted(&whole, quote).ok_or(())?
        }
        Some('[' | '{' | '&' | '*' | '!') => return Ok(Some(Scalar::Other(first.into()))),
        Some('%' | '@' | '`') => return Err(()),
        _ => {
            let mut lines = Vec::new();
            for line in std::iter::once(first).chain(rest.iter().copied()) {
                let line = line.trim();
                if line.starts_with('#') {
                    break;
                }
                let bare = line.split(" #").next().unwrap_or(line).trim_end();
                if bare.contains(": ") || bare.ends_with(':') {
                    return Err(());
                }
                lines.push(bare);
                if bare.len() != line.len() {
                    break;
                }
            }
            let text = folded(&lines);
            let other = matches!(
                text.as_str(),
                "" | "~"
                    | "null"
                    | "Null"
                    | "NULL"
                    | "true"
                    | "True"
                    | "TRUE"
                    | "false"
                    | "False"
                    | "FALSE"
            ) || text.parse::<f64>().is_ok_and(f64::is_finite);
            if other {
                return Ok(Some(Scalar::Other(text)));
            }
            text
        }
    };
    Ok(Some(Scalar::Text(text)))
}

/// Lines of one text: a line break is a space, an empty line is a break.
fn folded(lines: &[&str]) -> String {
    let mut text = String::new();
    let mut breaks = 0;
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            breaks += 1;
            continue;
        }
        if !text.is_empty() {
            text.push_str(&if breaks > 0 {
                "\n".repeat(breaks)
            } else {
                " ".into()
            });
        }
        breaks = 0;
        text.push_str(line);
    }
    text
}

/// `text` up to the `quote` that closes it. None when nothing does.
fn quoted(text: &str, quote: char) -> Option<String> {
    let mut chars = text.chars().peekable();
    let mut out = String::new();
    // Line breaks inside are folded; those written as `\n` are not.
    loop {
        match chars.next()? {
            '\'' if quote == '\'' => {
                if chars.next_if_eq(&'\'').is_none() {
                    break;
                }
                out.push('\'');
            }
            '"' if quote == '"' => break,
            '\\' if quote == '"' => {
                let code = |chars: &mut std::iter::Peekable<std::str::Chars>, digits: usize| {
                    let digits: String = chars.by_ref().take(digits).collect();
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                };
                match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '_' => out.push('\u{a0}'),
                    'x' => out.push(code(&mut chars, 2)?),
                    'u' => out.push(code(&mut chars, 4)?),
                    'U' => out.push(code(&mut chars, 8)?),
                    '\n' => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                    c @ ('"' | '\\' | '/' | ' ') => out.push(c),
                    _ => return None,
                }
            }
            '\n' => {
                out.truncate(out.trim_end_matches([' ', '\t']).len());
                let mut breaks = 0;
                while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
                    breaks += usize::from(c == '\n');
                }
                out.push_str(&if breaks > 0 {
                    "\n".repeat(breaks)
                } else {
                    " ".into()
                });
            }
            c => out.push(c),
        }
    }
    let after: String = chars.take_while(|c| *c != '\n').collect();
    let after = after.trim();
    (after.is_empty() || after.starts_with('#')).then_some(out)
}

/// A `|` (as written) or `>` (folded) text; `head` is what follows the sign.
fn block(style: char, head: &str, lines: &[&str]) -> String {
    let indent = lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .map_or(0, |line| line.len() - line.trim_start().len());
    let lines: Vec<&str> = lines
        .iter()
        .map(|line| line.get(indent..).unwrap_or(""))
        .collect();
    let last = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(0, |last| last + 1);
    let mut text = String::new();
    let mut breaks = 0;
    let mut kept = true;
    for line in &lines[..last] {
        if line.is_empty() {
            breaks += 1;
            continue;
        }
        // A line further in keeps its breaks, also in a folded text.
        let keeps = style == '|' || line.starts_with([' ', '\t']);
        if text.is_empty() {
            text.push_str(&"\n".repeat(breaks));
        } else if keeps || kept {
            text.push_str(&"\n".repeat(breaks + 1));
        } else if breaks > 0 {
            text.push_str(&"\n".repeat(breaks));
        } else {
            text.push(' ');
        }
        text.push_str(line);
        breaks = 0;
        kept = keeps;
    }
    match head.split(" #").next().unwrap_or(head) {
        head if head.contains('-') => {}
        head if head.contains('+') => text.push_str(&"\n".repeat(lines.len() - last + 1)),
        _ if !text.is_empty() => text.push('\n'),
        _ => {}
    }
    text
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The lines of one skill in the list.
pub fn entry(name: &str, description: &str, location: &str) -> String {
    format!(
        "  <skill>\n    <name>{}</name>\n    <description>{}</description>\n    <location>{}</location>\n  </skill>",
        escaped(name),
        escaped(description),
        escaped(location)
    )
}

/// The whole list, with the words Pi puts around it; empty without skills.
pub fn list(entries: &[String]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    format!(
        "<skills>\nThe following skills provide specialized instructions for specific tasks.\nUse the read tool to load a skill's file when the task matches its description.\nResolve relative paths against the skill's directory (parent of SKILL.md). Use absolute paths in tool calls.\n\n<available_skills>\n{}\n</available_skills>\n</skills>",
        entries.join("\n")
    )
}

/// For each name, another that looks like the same skill: equal once a
/// `gentle-ai-` in front is left out. One that is `loaded` is preferred.
pub fn twins(skills: &[(&str, bool)]) -> Vec<Option<usize>> {
    let bare = |name: &str| name.strip_prefix("gentle-ai-").unwrap_or(name).to_string();
    let names: Vec<String> = skills.iter().map(|(name, _)| bare(name)).collect();
    (0..skills.len())
        .map(|at| {
            let same =
                || (0..skills.len()).filter(|other| *other != at && names[*other] == names[at]);
            same()
                .find(|other| skills[*other].1)
                .or_else(|| same().next())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn description(front: &str) -> Option<String> {
        read(&format!("---\nname: a\n{front}\n---\nbody"), true, "x")
            .unwrap()
            .map(|meta| meta.description)
    }

    #[test]
    fn a_description_is_read_however_it_is_written() {
        for (front, expected) in [
            ("description: Reads PDFs, fast # now", "Reads PDFs, fast"),
            (
                "description: \"Say \\\"hi\\\": \\u00e9\\n\"",
                "Say \"hi\": é\n",
            ),
            ("description: 'It''s mine: yes'", "It's mine: yes"),
            ("description: one\n  two\n\n  three", "one two\nthree"),
            (
                "description: |\n  one\n    two\n  three",
                "one\n  two\nthree\n",
            ),
            ("description: >-\n  one\n  two\n\n  three", "one two\nthree"),
            ("description: \"one\n  two\"\nlicense: MIT", "one two"),
            (
                "metadata:\n  description: no\ndescription: yes, this",
                "yes, this",
            ),
        ] {
            assert_eq!(description(front).as_deref(), Some(expected), "{front}");
        }
    }

    #[test]
    fn a_skill_with_no_name_takes_its_folders() {
        let meta = read("---\ndescription: d\n---\n", true, "pdf")
            .unwrap()
            .unwrap();
        assert_eq!((meta.name.as_str(), meta.listed), ("pdf", true));
        let hidden =
            "---\r\nname: n\r\ndescription: d\r\ndisable-model-invocation: true\r\n---\r\n";
        let meta = read(hidden, true, "pdf").unwrap().unwrap();
        assert_eq!((meta.name.as_str(), meta.listed), ("n", false));
    }

    #[test]
    fn a_skill_pi_leaves_out_says_why() {
        for (text, why) in [
            ("no front matter", Problem::NoDescription),
            ("---\nname: a\n---\n", Problem::NoDescription),
            (
                "---\nname: a\ndescription: ''\n---\n",
                Problem::NoDescription,
            ),
            (
                "---\nname: a\ndescription: use it when: asked\n---\n",
                Problem::BadHeader,
            ),
        ] {
            assert_eq!(read(text, true, "x"), Err(why), "{text}");
            // A lone `.md` with no description is a document, not a skill.
            assert_eq!(read(text, false, "x"), Ok(None), "{text}");
        }
    }

    #[test]
    fn a_skills_body_is_what_is_below_its_header() {
        for (text, expected) in [
            (
                "---\nname: a\n---\n# A\n\n---\nmore\n",
                "# A\n\n---\nmore\n",
            ),
            ("\u{feff}---\r\nname: a\r\n---\r\n\r\nB", "B"),
            ("---\nname: a\n---\n- one\n", "- one\n"),
            ("---\nname: a\n---", ""),
            ("# No header\n", "# No header\n"),
            ("---\nnever closed", "---\nnever closed"),
        ] {
            assert_eq!(body(text), expected, "{text}");
        }
    }

    #[test]
    fn the_list_is_the_text_pi_writes() {
        let one = entry("a&b", "Say \"hi\" <now>", "/s/it's/SKILL.md");
        assert_eq!(
            one,
            "  <skill>\n    <name>a&amp;b</name>\n    <description>Say &quot;hi&quot; &lt;now&gt;</description>\n    <location>/s/it&apos;s/SKILL.md</location>\n  </skill>"
        );
        assert_eq!(
            list(&[one.clone(), one.clone()]),
            format!(
                "<skills>\nThe following skills provide specialized instructions for specific tasks.\nUse the read tool to load a skill's file when the task matches its description.\nResolve relative paths against the skill's directory (parent of SKILL.md). Use absolute paths in tool calls.\n\n<available_skills>\n{one}\n{one}\n</available_skills>\n</skills>"
            )
        );
        assert_eq!(list(&[]), "");
    }

    #[test]
    fn skills_with_the_same_name_but_for_the_prefix_are_twins() {
        assert_eq!(
            twins(&[
                ("gentle-ai-pr", true),
                ("pr", true),
                ("pdf", true),
                ("creator", false),
                ("creator", true),
                ("gentle-ai-creator", false),
                ("gentle-ai", true),
            ]),
            [Some(1), Some(0), None, Some(4), Some(3), Some(4), None]
        );
    }
}
