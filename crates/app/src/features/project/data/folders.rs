//! The files Pi finds in its folders, as its `package-manager.js` and
//! `resource-loader.js` look for them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gentle_core::project_inventory::patterns::{self, Rule, Target};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::Value;

/// A link that leads back up would never end.
const DEEPEST: usize = 16;
const IGNORE_FILES: [&str; 3] = [".gitignore", ".ignore", ".fdignore"];

/// Which lone `.md` files of a skills folder may be skills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    /// Pi's folders and packages: those directly in it.
    Pi,
    /// `.agents/skills`: those in the folders inside.
    Agents,
}

/// What the ignore files met so far leave out.
struct Ignored {
    root: PathBuf,
    lines: Vec<String>,
    rules: Gitignore,
}

impl Ignored {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            lines: Vec::new(),
            rules: Gitignore::empty(),
        }
    }

    /// Add the rules `folder` keeps, which count from it.
    fn read(&mut self, folder: &Path) {
        let inside = patterns::posix(folder.strip_prefix(&self.root).unwrap_or(Path::new("")));
        let known = self.lines.len();
        for name in IGNORE_FILES {
            let text = std::fs::read_to_string(folder.join(name)).unwrap_or_default();
            for line in text.lines() {
                if line.trim().is_empty() || line.trim().starts_with('#') {
                    continue;
                }
                let (not, line) = match line.strip_prefix('!') {
                    Some(line) => ("!", line),
                    None => ("", line.strip_prefix("\\!").unwrap_or(line)),
                };
                let line = line.strip_prefix('/').unwrap_or(line);
                self.lines.push(if inside.is_empty() {
                    format!("{not}{line}")
                } else {
                    format!("{not}{inside}/{line}")
                });
            }
        }
        if self.lines.len() > known {
            let mut builder = GitignoreBuilder::new(&self.root);
            for line in &self.lines {
                // A line that isn't a pattern leaves nothing out.
                let _ = builder.add_line(None, line);
            }
            self.rules = builder.build().unwrap_or_else(|_| Gitignore::empty());
        }
    }

    fn leaves_out(&self, path: &Path, folder: bool) -> bool {
        self.rules.matched(path, folder).is_ignore()
    }
}

/// What a folder holds, by name, links followed; hidden things and
/// `node_modules` apart.
fn entries(folder: &Path) -> Vec<(PathBuf, bool)> {
    let mut found: Vec<(PathBuf, bool)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            !name.to_string_lossy().starts_with('.') && name != "node_modules"
        })
        .filter_map(|entry| {
            let kind = std::fs::metadata(entry.path()).ok()?;
            (kind.is_dir() || kind.is_file()).then(|| (entry.path(), kind.is_dir()))
        })
        .collect();
    found.sort();
    found
}

/// The files that may be skills under `folder`: a `SKILL.md` is one and
/// nothing is looked for below it.
pub(super) fn skills(folder: &Path, style: Style) -> Vec<PathBuf> {
    let mut found = Vec::new();
    collect(folder, style, 0, &mut Ignored::new(folder), &mut found);
    found
}

fn collect(
    folder: &Path,
    style: Style,
    depth: usize,
    ignored: &mut Ignored,
    found: &mut Vec<PathBuf>,
) {
    ignored.read(folder);
    let declared = folder.join("SKILL.md");
    if declared.is_file() && !ignored.leaves_out(&declared, false) {
        found.push(declared);
        return;
    }
    for (path, is_folder) in entries(folder) {
        if ignored.leaves_out(&path, is_folder) {
            continue;
        }
        if is_folder {
            if depth < DEEPEST {
                collect(&path, style, depth + 1, ignored, found);
            }
        } else if path.extension().is_some_and(|kind| kind == "md")
            && (style == Style::Pi) == (depth == 0)
        {
            found.push(path);
        }
    }
}

/// The skills of the files and folders a list names.
pub(super) fn listed_skills(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .flat_map(|path| {
            if path.is_file() {
                vec![path.clone()]
            } else {
                skills(path, Style::Pi)
            }
        })
        .collect()
}

/// The `.agents/skills` of `folder` and of those above it, up to its
/// repository; the person's own apart.
pub(super) fn agents_folders(folder: &Path, home: &Path) -> Vec<PathBuf> {
    let own = home.join(".agents").join("skills");
    let repository = folder
        .ancestors()
        .find(|folder| folder.join(".git").exists());
    folder
        .ancestors()
        .take_while(|at| repository.is_none_or(|repository| at.starts_with(repository)))
        .map(|folder| folder.join(".agents").join("skills"))
        .filter(|skills| *skills != own)
        .collect()
}

/// A package's `package.json`.
pub(super) fn manifest(root: &Path) -> Value {
    std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

fn texts(list: &Value) -> Option<Vec<String>> {
    list.as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_string))
        .collect()
}

/// The skills a package brings, before the person's own choice. `filtered` is
/// an entry of the settings that chooses.
pub(super) fn package_skills(root: &Path, filtered: bool) -> Vec<PathBuf> {
    package_files(root, "skills", filtered, listed_skills)
}

/// The same with its extensions, each by the file Pi starts it from.
pub(super) fn package_extensions(root: &Path, filtered: bool) -> Vec<PathBuf> {
    if root.is_file() {
        return vec![root.to_path_buf()];
    }
    let found = package_files(root, "extensions", filtered, |paths| {
        paths.iter().flat_map(|path| extensions(path)).collect()
    });
    // One that says and keeps nothing as packages do is an extension itself.
    let kinds = ["extensions", "skills", "prompts", "themes"];
    let pi = &manifest(root)["pi"];
    let plain = kinds
        .iter()
        .all(|kind| pi[*kind].is_null() && !root.join(kind).exists());
    match plain {
        true => extension_entries(root).unwrap_or_default(),
        false => found,
    }
}

/// What a package brings of a `kind`, found with `files`.
fn package_files(
    root: &Path,
    kind: &str,
    filtered: bool,
    files: impl Fn(&[PathBuf]) -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    let manifest = &manifest(root)["pi"];
    let declared = texts(&manifest[kind]);
    let says_something = ["extensions", "skills", "prompts", "themes"]
        .iter()
        .any(|key| texts(&manifest[*key]).is_some());
    let entries = match declared {
        Some(entries) if !(entries.is_empty() && filtered) => entries,
        None if says_something && !filtered => return Vec::new(),
        _ => return files(&[root.join(kind)]),
    };
    let (signed, plain): (Vec<String>, Vec<String>) = entries
        .into_iter()
        .partition(|entry| entry.starts_with(['-', '+', '!']));
    let paths: Vec<PathBuf> = plain
        .iter()
        .flat_map(|entry| expanded(entry, root))
        .collect();
    files(&paths)
        .into_iter()
        .filter(|path| {
            let target = Target::new(path, root);
            patterns::state(Rule::Listed, &target, Some(&signed), "") == Some(true)
        })
        .collect()
}

/// The paths an entry of a package names; one with a glob, those it finds.
fn expanded(entry: &str, root: &Path) -> Vec<PathBuf> {
    let entry = entry.strip_prefix("./").unwrap_or(entry);
    if !entry.contains(['*', '?']) {
        return vec![root.join(entry)];
    }
    entry
        .split('/')
        .fold(vec![root.to_path_buf()], |found, part| {
            found
                .into_iter()
                .flat_map(|at| match part {
                    "**" => below(&at, 0),
                    part if part.contains(['*', '?', '[']) => entries(&at)
                        .into_iter()
                        .map(|(path, _)| path)
                        .filter(|path| {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            patterns::part_matches(part, &name)
                        })
                        .collect(),
                    part => Some(at.join(part))
                        .filter(|path| path.exists())
                        .into_iter()
                        .collect(),
                })
                .collect()
        })
}

fn below(folder: &Path, depth: usize) -> Vec<PathBuf> {
    let inner = entries(folder)
        .into_iter()
        .filter(|(_, is_folder)| *is_folder && depth < DEEPEST)
        .flat_map(|(path, _)| below(&path, depth + 1));
    std::iter::once(folder.to_path_buf()).chain(inner).collect()
}

/// The extensions of a folder Pi scans, or of a path a list names: the ones
/// its `package.json` declares, its `index`, or each file and folder in it.
pub(super) fn extensions(folder: &Path) -> Vec<PathBuf> {
    if folder.is_file() {
        return vec![folder.to_path_buf()];
    }
    if let Some(entries) = extension_entries(folder) {
        return entries;
    }
    let mut ignored = Ignored::new(folder);
    ignored.read(folder);
    entries(folder)
        .into_iter()
        .filter(|(path, is_folder)| !ignored.leaves_out(path, *is_folder))
        .flat_map(|(path, is_folder)| {
            if is_folder {
                extension_entries(&path).unwrap_or_default()
            } else if path
                .extension()
                .is_some_and(|kind| kind == "ts" || kind == "js")
            {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// The name a person knows an extension by: its file's, or its folder's.
pub(super) fn extension_name(path: &Path) -> String {
    let stem = |path: &Path| {
        let stem = path.file_stem().unwrap_or_default();
        stem.to_string_lossy().into_owned()
    };
    match stem(path) {
        name if name == "index" => path.parent().map(stem).unwrap_or(name),
        name => name,
    }
}

fn extension_entries(folder: &Path) -> Option<Vec<PathBuf>> {
    let declared: Vec<PathBuf> = texts(&manifest(folder)["pi"]["extensions"])
        .unwrap_or_default()
        .iter()
        .map(|entry| folder.join(entry.strip_prefix("./").unwrap_or(entry)))
        .filter(|path| path.exists())
        .collect();
    if !declared.is_empty() {
        return Some(declared);
    }
    ["index.ts", "index.js"]
        .iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file())
        .map(|path| vec![path])
}

/// The largest file of a package looked into for the tools it registers.
const LARGEST_SOURCE: u64 = 4 * 1024 * 1024;

/// Which of `tools` a package registers: those its code names in quotes, when
/// it registers any. Pi doesn't keep who brought each tool.
pub(super) fn registered_tools(root: &Path, tools: &[&str]) -> Vec<String> {
    if tools.is_empty() {
        return Vec::new();
    }
    let mut sources = Vec::new();
    code(root, 0, &mut sources);
    let names: Vec<String> = tools.iter().map(|tool| regex::escape(tool)).collect();
    // In one pass: a bundled package is over a megabyte.
    let Ok(told) = regex::Regex::new(&format!("registerTool|[\"'`](?:{})[\"'`]", names.join("|")))
    else {
        return Vec::new();
    };
    let mut registers = false;
    let mut named: BTreeSet<String> = BTreeSet::new();
    for path in sources {
        if !std::fs::metadata(&path).is_ok_and(|file| file.len() <= LARGEST_SOURCE) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        for found in told.find_iter(&text) {
            match found.as_str() {
                "registerTool" => registers = true,
                name => {
                    named.insert(name[1..name.len() - 1].to_string());
                }
            }
        }
    }
    if registers {
        named.into_iter().collect()
    } else {
        Vec::new()
    }
}

fn code(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    for (path, is_folder) in entries(folder) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if is_folder {
            if depth < DEEPEST && !matches!(name.as_ref(), "test" | "tests" | "docs") {
                code(&path, depth + 1, found);
            }
        } else if [".ts", ".js", ".mjs"]
            .iter()
            .any(|kind| name.ends_with(kind))
            && !name.ends_with(".d.ts")
        {
            found.push(path);
        }
    }
}

/// Pi's names for an instruction file, the first there is of each folder.
const INSTRUCTIONS: [&str; 5] = [
    "AGENTS.override.md",
    "AGENTS.md",
    "AGENTS.MD",
    "CLAUDE.md",
    "CLAUDE.MD",
];

fn instruction_file(folder: &Path) -> Option<PathBuf> {
    INSTRUCTIONS
        .iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file())
}

/// The instruction files Pi loads for `folder`, in its order: the person's,
/// then from the top folder down. A worktree inside its own repository
/// doesn't load the main copy of its file too.
pub(super) fn instructions(folder: &Path, agent: &Path) -> Vec<PathBuf> {
    let main_copy = main_copy(folder);
    let mut found: Vec<PathBuf> = instruction_file(agent).into_iter().collect();
    let mut above: Vec<PathBuf> = folder
        .ancestors()
        .filter_map(instruction_file)
        .filter(|path| main_copy.as_ref() != Some(path))
        .collect();
    above.reverse();
    found.extend(above);
    let mut seen = Vec::new();
    found.retain(|path| {
        let real = super::place::real(path);
        let new = !seen.contains(&real);
        seen.push(real);
        new
    });
    found
}

fn main_copy(folder: &Path) -> Option<PathBuf> {
    let worktree = folder
        .ancestors()
        .find(|folder| folder.join(".git").exists())?;
    let link = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let own = worktree.join(link.trim().strip_prefix("gitdir: ")?);
    let common = std::fs::read_to_string(own.join("commondir")).ok()?;
    let common = dunce::canonicalize(own.join(common.trim())).ok()?;
    let main = common.parent()?;
    let nested = worktree != main && worktree.starts_with(main);
    let checked_out = dunce::canonicalize(main.join(".git")).ok()? == common;
    let name = instruction_file(worktree)?.file_name()?.to_os_string();
    (nested && checked_out).then(|| main.join(name))
}
