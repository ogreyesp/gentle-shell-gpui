//! Writing the switches: only the entry of each thing, in the file that rules
//! it, and either every file or none.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gentle_core::project_inventory::json_edit::{Doc, Step};
use gentle_core::project_inventory::patterns::{self, Rule, Target};
use gentle_core::project_inventory::sources::Source;
use gentle_core::project_inventory::{Change, Scope, mcp};
use serde_json::{Value, json};

use super::listing::{self, Owner, Skill, texts};
use super::place::{Place, read};
use super::{Trust, trusting};

/// What a file held and what it will.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    pub path: PathBuf,
    /// How a person knows it.
    pub name: String,
    pub before: Option<String>,
    /// None when nothing is left of it.
    pub after: Option<String>,
}

/// A file being changed.
struct Edited {
    path: PathBuf,
    name: &'static str,
    project: bool,
    before: Option<String>,
    doc: Doc,
}

impl Edited {
    fn open(place: &Place, file: &str, project: bool) -> Result<Self, String> {
        let name = match (file, project) {
            ("mcp.json", true) => ".pi/mcp.json",
            ("mcp.json", false) => "mcp.json",
            (_, true) => ".pi/settings.json",
            (_, false) => "settings.json",
        };
        let path = place.file(file, project);
        let found =
            read(&path).map_err(|unread| format!("{} Nothing was changed.", unread.why(name)))?;
        let (before, doc) = found.map_or((None, Doc::new()), |(text, doc)| (Some(text), doc));
        Ok(Self {
            path,
            name,
            project,
            before,
            doc,
        })
    }

    /// The error of a value that isn't what Pi expects there.
    fn wrong(&self, key: &str) -> String {
        format!(
            "\"{key}\" in {} isn't what Pi expects, so it is left as it is. Nothing was changed.",
            self.name
        )
    }

    /// Refuse to put a `key` where there is something of another shape.
    fn expect(&self, key: &str, right: fn(&Value) -> bool) -> Result<(), String> {
        match self.doc.value().get(key) {
            Some(value) if !right(value) => Err(self.wrong(key)),
            _ => Ok(()),
        }
    }

    /// None when it stays as it was. A project's file with nothing left in it
    /// goes away: Pi would still ask for trust for an empty one.
    fn draft(self) -> Option<Draft> {
        let after = (!self.doc.is_empty() || (self.before.is_some() && !self.project))
            .then(|| self.doc.text().to_string());
        let unchanged = after == self.before || self.before.as_deref() == Some(self.doc.text());
        (!unchanged).then(|| Draft {
            path: self.path,
            name: self.name.into(),
            before: self.before,
            after,
        })
    }
}

struct Files<'a> {
    place: &'a Place,
    open: Vec<Edited>,
}

impl Files<'_> {
    fn file(&mut self, name: &str, project: bool) -> Result<&mut Edited, String> {
        let path = self.place.file(name, project);
        let at = match self.open.iter().position(|file| file.path == path) {
            Some(at) => at,
            None => {
                self.open.push(Edited::open(self.place, name, project)?);
                self.open.len() - 1
            }
        };
        Ok(&mut self.open[at])
    }
}

pub(super) fn apply(place: &Place, changes: &[Change], scope: Scope) -> Result<(), String> {
    let trusted = trusting::trusted(place);
    let value = |name: &str, project: bool| match read(&place.file(name, project)) {
        Ok(found) => found
            .map(|(_, doc)| doc.value().clone())
            .unwrap_or_default(),
        Err(_) => Value::Null,
    };
    let settings = [value("settings.json", false), value("settings.json", true)];
    let skills = listing::all_skills(place, &settings[0], trusted.then_some(&settings[1]));
    let user_servers = value("mcp.json", false);
    let project_servers = value("mcp.json", true);
    let servers = mcp::servers(Some(&user_servers), trusted.then_some(&project_servers));

    let mut files = Files {
        place,
        open: Vec::new(),
    };
    for change in changes {
        if let Some(skill) = skills.iter().find(|skill| skill.id() == change.id) {
            switch_skill(&mut files, &skills, skill, change.on, scope)?;
            continue;
        }
        let server = servers.iter().find(|server| {
            let layer = if server.project { "project" } else { "user" };
            server.problem.is_none() && change.id == format!("mcp:{layer}:{}", server.name)
        });
        match server {
            Some(server) => switch_server(&mut files, server, change.on, scope)?,
            None => {
                return Err(
                    "Something you changed is no longer there. Nothing was changed: look at the list again."
                        .into(),
                );
            }
        }
    }
    let writes_here = files.open.iter().any(|file| file.project);
    let drafts: Vec<Draft> = files.open.into_iter().filter_map(Edited::draft).collect();
    if writes_here && !drafts.is_empty() && trusting::trust(place) != Trust::Given {
        return Err(
            "This folder isn't trusted, so its agents wouldn't read the change. Nothing was changed."
                .into(),
        );
    }
    commit(&drafts)
}

fn switch_server(
    files: &mut Files,
    server: &mcp::Server,
    on: bool,
    scope: Scope,
) -> Result<(), String> {
    // The project's own is only in the project.
    let own = server.everywhere.unwrap_or(server.on);
    if own != on && (server.project || scope == Scope::Everywhere) {
        let file = files.file("mcp.json", server.project)?;
        mcp::switch(&mut file.doc, &server.name, on);
    }
    if server.project || server.on == on {
        return Ok(());
    }
    let want = match scope {
        Scope::Project => Some((own != on).then_some(on)),
        // What this project says of it goes when it says otherwise.
        Scope::Everywhere => (server.on != own).then_some(None),
    };
    if let Some(want) = want {
        let file = files.file("mcp.json", true)?;
        file.expect("mcpServers", Value::is_object)?;
        mcp::switch_here(&mut file.doc, &server.name, want);
    }
    Ok(())
}

fn switch_skill(
    files: &mut Files,
    skills: &[Skill],
    skill: &Skill,
    on: bool,
    scope: Scope,
) -> Result<(), String> {
    if skill.owner == Owner::Shell {
        return Err(
            "The skills that come with Gentle Shell can't be turned off. Nothing was changed."
                .into(),
        );
    }
    let project = skill.owner.project();
    if project || scope == Scope::Everywhere {
        if skill.base != on {
            switch_own(files, skills, skill, on)?;
        }
        if skill.here.is_some_and(|here| here != on) {
            say_here(files, skill, None)?;
        }
        Ok(())
    } else {
        say_here(files, skill, (skill.base != on).then_some(on))
    }
}

/// Turn `skill` in the file of whoever it belongs to.
fn switch_own(files: &mut Files, skills: &[Skill], skill: &Skill, on: bool) -> Result<(), String> {
    let home = files.place.home_text();
    let project = skill.owner.project();
    let beside = |other: &&Skill| {
        other.path != skill.path
            && match (&other.owner, &skill.owner) {
                (Owner::Loose { project: a, .. }, Owner::Loose { project: b, .. }) => a == b,
                (
                    Owner::Package {
                        project: a,
                        source: s,
                        ..
                    },
                    Owner::Package {
                        project: b,
                        source: t,
                        ..
                    },
                ) => a == b && s == t,
                _ => false,
            }
    };
    let others: Vec<(Rule, Target)> = skills
        .iter()
        .filter(beside)
        .map(|other| (other.owner.rule(), other.target()))
        .collect();
    let next = |list: Option<&[String]>| {
        patterns::toggled(
            skill.owner.rule(),
            &skill.target(),
            &others,
            list,
            on,
            &home,
        )
    };
    let file = files.file("settings.json", project)?;
    let Owner::Package { source, .. } = &skill.owner else {
        file.expect("skills", Value::is_array)?;
        let list = next(texts(&file.doc.value()["skills"]).as_deref());
        file.doc.set_list(&[Step::Key("skills")], list.as_deref());
        return Ok(());
    };
    file.expect("packages", Value::is_array)?;
    let entries = file.doc.value()["packages"].as_array().cloned();
    let at = entries
        .unwrap_or_default()
        .iter()
        .position(|entry| entry.as_str().or(entry["source"].as_str()) == Some(source.as_str()));
    let at = at.ok_or_else(|| file.wrong("packages"))?;
    let list = next(texts(&file.doc.value()["packages"][at]["skills"]).as_deref());
    set_package_skills(&mut file.doc, at, source, list.as_deref());
    Ok(())
}

/// Give the package at `at` this choice of skills: with none, and nothing else
/// said of it, its entry is only its name.
fn set_package_skills(doc: &mut Doc, at: usize, source: &str, list: Option<&[String]>) {
    let entry = [Step::Key("packages"), Step::At(at)];
    let skills = [entry[0], entry[1], Step::Key("skills")];
    if doc.value()["packages"][at].is_string() {
        if let Some(list) = list {
            doc.set(&entry, &json!({"source": source, "skills": list}));
        }
        return;
    }
    doc.set_list(&skills, list);
    if doc.value()["packages"][at]
        .as_object()
        .is_some_and(|entry| entry.len() == 1)
    {
        doc.set(&entry, &json!(source));
    }
}

/// Have the project say `want` of a skill of the user's, or nothing.
fn say_here(files: &mut Files, skill: &Skill, want: Option<bool>) -> Result<(), String> {
    let place = files.place;
    let home = place.home_text();
    let file = files.file("settings.json", true)?;
    let Owner::Package { source, root, .. } = &skill.owner else {
        file.expect("skills", Value::is_array)?;
        let target = Target::new(&skill.path, &place.dot_pi());
        let list = texts(&file.doc.value()["skills"]);
        let list = patterns::overridden(&target, false, list.as_deref(), want, &home);
        file.doc.set_list(&[Step::Key("skills")], list.as_deref());
        return Ok(());
    };
    file.expect("packages", Value::is_array)?;
    let identity = Source::parse(source).identity(&place.agent, &place.home);
    let entries = file.doc.value()["packages"].as_array().cloned();
    let at = entries.iter().flatten().position(|entry| {
        entry
            .as_str()
            .or(entry["source"].as_str())
            .is_some_and(|source| {
                Source::parse(source).identity(&place.dot_pi(), &place.home) == identity
            })
    });
    let target = Target::new(&skill.path, root);
    let packages = Step::Key("packages");
    let Some(at) = at else {
        let Some(list) = patterns::overridden(&target, true, None, want, &home) else {
            return Ok(());
        };
        // A folder's path counts from the file that names it.
        let source = match Source::parse(source) {
            Source::Local(_) => Target::new(root, &place.dot_pi()).relative(),
            _ => source.clone(),
        };
        if entries.is_none() {
            file.doc.set(&[packages], &json!([]));
        }
        let next = Step::At(entries.map_or(0, |entries| entries.len()));
        file.doc.set(
            &[packages, next],
            &json!({"source": source, "autoload": false, "skills": list}),
        );
        return Ok(());
    };
    let list = texts(&file.doc.value()["packages"][at]["skills"]);
    let list = patterns::overridden(&target, true, list.as_deref(), want, &home);
    let entry = [packages, Step::At(at)];
    file.doc
        .set_list(&[entry[0], entry[1], Step::Key("skills")], list.as_deref());
    let says_nothing = file.doc.value()["packages"][at]
        .as_object()
        .is_some_and(|entry| entry.keys().all(|key| key == "source" || key == "autoload"));
    if says_nothing {
        file.doc.remove(&entry);
        if file.doc.value()["packages"]
            .as_array()
            .is_some_and(Vec::is_empty)
        {
            file.doc.remove(&[packages]);
        }
    }
    Ok(())
}

/// Write every draft or none: each file is read again first, and what was
/// written goes back when a later one can't be.
pub(super) fn commit(drafts: &[Draft]) -> Result<(), String> {
    let mut made = Vec::new();
    let result = write_all(drafts, &mut made);
    // A folder goes when nothing is left in it: the ones this made, if it
    // failed, and a `.pi` whose last file went away.
    let emptied = drafts
        .iter()
        .filter(|draft| draft.after.is_none())
        .filter_map(|draft| draft.path.parent())
        .filter(|folder| folder.file_name().is_some_and(|name| name == ".pi"))
        .map(Path::to_path_buf);
    let folders: Vec<PathBuf> = if result.is_err() {
        made.into_iter().rev().collect()
    } else {
        emptied.collect()
    };
    for folder in folders {
        // Refused while it holds anything.
        let _ = std::fs::remove_dir(folder);
    }
    result
}

fn write_all(drafts: &[Draft], made: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut locks = Vec::new();
    for draft in drafts {
        make_folder(&draft.path, made).map_err(|error| failed(draft, &error))?;
        if ["settings.json", "trust.json"].contains(&draft.name.trim_start_matches(".pi/")) {
            locks.push(Lock::take(&draft.path).map_err(|error| failed(draft, &error))?);
        }
    }
    for draft in drafts {
        if text_of(&draft.path).map_err(|error| failed(draft, &error))? != draft.before {
            return Err(format!(
                "{} changed while you were choosing. Nothing was changed: look at the list again.",
                draft.name
            ));
        }
    }
    for (at, draft) in drafts.iter().enumerate() {
        let Err(error) = put(&draft.path, draft.after.as_deref()) else {
            continue;
        };
        let left: Vec<&str> = drafts[..at]
            .iter()
            .filter(|draft| put(&draft.path, draft.before.as_deref()).is_err())
            .map(|draft| draft.name.as_str())
            .collect();
        return Err(if left.is_empty() {
            failed(draft, &error)
        } else {
            format!(
                "{} couldn't be written ({}), and neither could {} be put back as it was.",
                draft.name,
                error.kind(),
                left.join(", ")
            )
        });
    }
    Ok(())
}

fn failed(draft: &Draft, error: &io::Error) -> String {
    format!(
        "{} couldn't be written ({}). Nothing was changed.",
        draft.name,
        error.kind()
    )
}

fn text_of(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The folder of `path`, noting the ones that weren't there.
fn make_folder(path: &Path, made: &mut Vec<PathBuf>) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let missing: Vec<PathBuf> = folder
        .ancestors()
        .take_while(|folder| !folder.exists())
        .map(Path::to_path_buf)
        .collect();
    std::fs::create_dir_all(folder)?;
    made.extend(missing.into_iter().rev());
    Ok(())
}

/// Make `path` hold `text`, or take it away: through a temporary file beside
/// it, with the permissions and the link it had.
fn put(path: &Path, text: Option<&str>) -> io::Result<()> {
    let linked = path.is_symlink();
    let target = if linked {
        dunce::canonicalize(path)?
    } else {
        path.to_path_buf()
    };
    let Some(text) = text else {
        return std::fs::remove_file(path);
    };
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temp = target.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // These files hold keys.
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The lock Pi takes on the files it writes (`proper-lockfile`: a folder
/// beside the file, given up for dead after ten seconds).
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> io::Result<Self> {
        const TRIES: usize = 10;
        const DEAD: Duration = Duration::from_secs(10);
        let mut name = path.as_os_str().to_os_string();
        name.push(".lock");
        let lock = PathBuf::from(name);
        for attempt in 1.. {
            match std::fs::create_dir(&lock) {
                Ok(()) => return Ok(Self(lock)),
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                Err(error) => {
                    let dead = std::fs::metadata(&lock)
                        .and_then(|meta| meta.modified())
                        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > DEAD));
                    if dead {
                        let _ = std::fs::remove_dir(&lock);
                    } else if attempt < TRIES {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if attempt >= TRIES {
                        return Err(io::Error::new(io::ErrorKind::ResourceBusy, error));
                    }
                }
            }
        }
        unreachable!("the loop only ends by returning")
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}
