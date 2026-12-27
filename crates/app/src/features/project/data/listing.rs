//! What a folder gives its agents, from the files that say so: the settings
//! and `mcp.json` of the user and the project, the folders Pi scans, the
//! packages, and what the newest conversation shows was loaded.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gentle_core::project_inventory::conversation::Prompt;
use gentle_core::project_inventory::patterns::{self, Rule, Target};
use gentle_core::project_inventory::reasons::Problem;
use gentle_core::project_inventory::sources::{self, Source};
use gentle_core::project_inventory::{
    Brings, Fixed, Inventory, Item, Kind, Origin, Part, PartKind, State, changes, mcp, skills,
    tokens,
};
use serde_json::Value;

use super::folders::{self, Style};
use super::place::{Place, read, real};
use super::{sessions, trusting};

/// The tools of the extensions this app gives every agent (`gentle-ui.ts`,
/// `gentle-browser.ts`, `gentle-screen.ts`, `gentle-canvas.ts`).
pub(super) const APP_TOOLS: [&str; 6] = [
    "gentle_ui",
    "browser",
    "screen",
    "canvas_read",
    "canvas_edit",
    "canvas_shot",
];

/// Pi's own, whoever's code names them too.
const PI_TOOLS: [&str; 10] = [
    "read",
    "bash",
    "edit",
    "write",
    "grep",
    "find",
    "ls",
    "powershell",
    "codemode",
    "tool_search",
];

/// Whose a skill is, and what its settings count from.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Owner {
    /// Gentle Shell's launcher gives it (`-e <package>`): it goes before every
    /// other and Pi asks no setting about it.
    Shell,
    /// In a folder Pi scans, or listed in the settings.
    Loose {
        project: bool,
        rule: Rule,
        base: PathBuf,
    },
    /// Of a package, by its `source` as the settings write it.
    Package {
        project: bool,
        rule: Rule,
        source: String,
        root: PathBuf,
    },
}

impl Owner {
    pub fn project(&self) -> bool {
        match self {
            Self::Shell => false,
            Self::Loose { project, .. } | Self::Package { project, .. } => *project,
        }
    }

    /// The project only says something of what may be the user's.
    fn only_says(&self) -> bool {
        matches!(
            self,
            Self::Loose {
                project: true,
                rule: Rule::Listed,
                ..
            } | Self::Package {
                rule: Rule::Delta,
                ..
            }
        )
    }

    /// Pi's order; the first of a name is the one loaded.
    fn rank(&self) -> usize {
        match self {
            Self::Shell => 0,
            Self::Loose { project, rule, .. } => {
                1 + usize::from(!project) * 2 + usize::from(*rule == Rule::Found)
            }
            Self::Package { .. } => 5,
        }
    }

    pub fn rule(&self) -> Rule {
        match self {
            Self::Shell => Rule::Package,
            Self::Loose { rule, .. } | Self::Package { rule, .. } => *rule,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Skill {
    pub path: PathBuf,
    pub owner: Owner,
    /// How the file of its owner leaves it.
    pub base: bool,
    /// What this project says of one of the user's.
    pub here: Option<bool>,
}

impl Skill {
    pub fn id(&self) -> String {
        format!("skill:{}", self.path.display())
    }

    pub fn on(&self) -> bool {
        self.here.unwrap_or(self.base)
    }

    pub fn target(&self) -> Target {
        let base = match &self.owner {
            Owner::Shell => Path::new(""),
            Owner::Loose { base, .. } => base,
            Owner::Package { root, .. } => root,
        };
        Target::new(&self.path, base)
    }
}

/// The settings of the user or the project, as far as they can be read.
pub(super) struct Layer {
    pub value: Value,
    problem: Option<Problem>,
}

fn layer(path: &Path, name: &str) -> Layer {
    match read(path) {
        Ok(found) => Layer {
            value: found
                .map(|(_, doc)| doc.value().clone())
                .unwrap_or_default(),
            problem: None,
        },
        Err(unread) => Layer {
            value: Value::Null,
            problem: Some(unread.problem(name)),
        },
    }
}

/// The texts of a list of the settings. None when it isn't there.
pub(super) fn texts(list: &Value) -> Option<Vec<String>> {
    Some(
        list.as_array()?
            .iter()
            .filter_map(|entry| entry.as_str().map(str::to_string))
            .collect(),
    )
}

/// The skill paths a file lists, also in the form older versions wrote.
fn listed(settings: &Value) -> Vec<String> {
    let skills = &settings["skills"];
    texts(skills)
        .or_else(|| texts(&skills["customDirectories"]))
        .unwrap_or_default()
}

struct Package {
    source: String,
    kind: Source,
    project: bool,
    root: PathBuf,
    entry: Value,
}

impl Package {
    fn is_change(&self) -> bool {
        self.entry["autoload"] == Value::Bool(false)
    }
}

/// The packages both files name, the project's first; one the project names
/// too is the project's, unless it only changes the user's.
fn packages(place: &Place, user: &Value, project: Option<&Value>) -> Vec<Package> {
    let mut found: Vec<Package> = Vec::new();
    let mut identities: HashMap<String, usize> = HashMap::new();
    for (is_project, settings) in [(true, project), (false, Some(user))] {
        let entries = settings.and_then(|settings| settings["packages"].as_array());
        for entry in entries.into_iter().flatten() {
            let Some(source) = entry.as_str().or(entry["source"].as_str()) else {
                continue;
            };
            let kind = Source::parse(source);
            let base = place.base(is_project);
            let package = Package {
                source: source.to_string(),
                project: is_project,
                root: kind.folder(&base, &place.home),
                entry: entry.clone(),
                kind,
            };
            let identity = package.kind.identity(&base, &place.home);
            match identities.get(&identity) {
                Some(at) if is_project => found[*at] = package,
                Some(at) if found[*at].project && found[*at].is_change() => found.push(package),
                Some(_) => {}
                None => {
                    identities.insert(identity, found.len());
                    found.push(package);
                }
            }
        }
    }
    // A project's changes are over the user's copy.
    for at in 0..found.len() {
        if !(found[at].project && found[at].is_change()) {
            continue;
        }
        let identity = |package: &Package| {
            package
                .kind
                .identity(&place.base(package.project), &place.home)
        };
        let own = identity(&found[at]);
        let root = found
            .iter()
            .find(|package| !package.project && identity(package) == own)
            .map(|package| package.root.clone());
        if let Some(root) = root {
            found[at].root = root;
        }
    }
    found
}

/// Gentle Shell's own package, unless the settings already load it: then it
/// is one more package.
fn shell_package(place: &Place, user: &Value) -> Option<PathBuf> {
    let shell = place.shell.clone()?;
    let loaded = packages(place, user, None).iter().any(|package| {
        package.kind == Source::Npm("gentle-pi".into())
            || (matches!(package.kind, Source::Local(_)) && real(&package.root) == real(&shell))
    });
    (!loaded).then_some(shell)
}

/// The skills Pi finds with these settings, in its order.
fn found_skills(place: &Place, user: &Value, project: Option<&Value>) -> Vec<Skill> {
    let home = place.home_text();
    let mut found: Vec<Skill> = Vec::new();
    let mut paths = HashSet::new();
    let mut add = |path: PathBuf, owner: Owner, base: bool| {
        if paths.insert(path.clone()) {
            found.push(Skill {
                path,
                owner,
                base,
                here: None,
            });
        }
    };
    if let Some(shell) = shell_package(place, user) {
        for path in folders::package_skills(&shell, false) {
            add(path, Owner::Shell, true);
        }
    }
    for package in packages(place, user, project) {
        let list = texts(&package.entry["skills"]);
        let rule = if package.is_change() {
            Rule::Delta
        } else {
            Rule::Package
        };
        for path in folders::package_skills(&package.root, package.entry.is_object()) {
            let target = Target::new(&path, &package.root);
            if let Some(on) = patterns::state(rule, &target, list.as_deref(), &home) {
                let owner = Owner::Package {
                    project: package.project,
                    rule,
                    source: package.source.clone(),
                    root: package.root.clone(),
                };
                add(path, owner, on);
            }
        }
    }
    let empty = Value::Null;
    let layers = [(true, project.unwrap_or(&empty)), (false, user)];
    let mut loose =
        |files: Vec<PathBuf>, project: bool, rule: Rule, base: &Path, list: &[String]| {
            for path in files {
                let target = Target::new(&path, base);
                let on = patterns::state(rule, &target, Some(list), &home) == Some(true);
                let owner = Owner::Loose {
                    project,
                    rule,
                    base: base.to_path_buf(),
                };
                add(path, owner, on);
            }
        };
    for (is_project, settings) in layers {
        let (list, base) = (listed(settings), place.base(is_project));
        let named: Vec<PathBuf> = list
            .iter()
            .filter(|entry| !patterns::is_pattern(entry))
            .map(|entry| sources::resolve(entry, &base, &place.home))
            .collect();
        let files = folders::listed_skills(&named);
        loose(files, is_project, Rule::Listed, &base, &list);
    }
    let agents = |skills: &Path| skills.parent().unwrap_or(skills).to_path_buf();
    if project.is_some() {
        let list = listed(layers[0].1);
        let base = place.dot_pi();
        let files = folders::skills(&base.join("skills"), Style::Pi);
        loose(files, true, Rule::Found, &base, &list);
        for skills in folders::agents_folders(&place.folder, &place.home) {
            let files = folders::skills(&skills, Style::Agents);
            loose(files, true, Rule::Found, &agents(&skills), &list);
        }
    }
    let list = listed(user);
    let files = folders::skills(&place.agent.join("skills"), Style::Pi);
    loose(files, false, Rule::Found, &place.agent, &list);
    let own = place.home.join(".agents").join("skills");
    let files = folders::skills(&own, Style::Agents);
    loose(files, false, Rule::Found, &agents(&own), &list);

    found.sort_by_key(|skill| skill.owner.rank());
    // One file reached through a link is the same skill.
    let mut seen = HashSet::new();
    found.retain(|skill| seen.insert(real(&skill.path)));
    found
}

/// The skills of a folder: where the project only says something of one of
/// the user's, it is still the user's.
pub(super) fn all_skills(place: &Place, user: &Value, project: Option<&Value>) -> Vec<Skill> {
    let mut skills = found_skills(place, user, project);
    if project.is_some() && skills.iter().any(|skill| skill.owner.only_says()) {
        let users: HashMap<PathBuf, Skill> = found_skills(place, user, None)
            .into_iter()
            .map(|skill| (real(&skill.path), skill))
            .collect();
        for skill in skills.iter_mut().filter(|skill| skill.owner.only_says()) {
            if let Some(own) = users.get(&real(&skill.path)) {
                skill.here = Some(skill.base);
                skill.base = own.base;
                skill.owner = own.owner.clone();
                skill.path = own.path.clone();
            }
        }
    }
    skills
}

pub(super) fn inventory(place: &Place, folder: &Path) -> Inventory {
    let trusted = trusting::trusted(place);
    let user = layer(&place.file("settings.json", false), "settings.json");
    let project = if trusted {
        layer(&place.file("settings.json", true), ".pi/settings.json")
    } else {
        // Pi doesn't read them; what the folder keeps is shown as not loaded.
        Layer {
            value: Value::Null,
            problem: None,
        }
    };
    let (prompt, measured) = sessions::prompt(place);
    let mut taken: HashSet<String> = HashSet::new();

    let skills = skill_items(
        &all_skills(place, &user.value, Some(&project.value)),
        trusted,
    );
    let servers = server_items(place, trusted, prompt.as_ref().filter(|_| measured));
    let mut parts = Vec::new();
    if let Some(prompt) = &prompt {
        let off: Vec<String> = servers
            .iter()
            .filter(|item| item.state == State::Off)
            .map(|item| mcp::tool_prefix(&item.name))
            .collect();
        let gone = |name: &str| off.iter().any(|prefix| name.starts_with(prefix));
        parts.push(Part {
            kind: PartKind::Tools,
            tokens: prompt.share(|name| !gone(name)).1,
        });
        parts.extend(
            prompt
                .parts()
                .into_iter()
                .filter(|part| part.kind == PartKind::GentleShell),
        );
    }
    let list = skills::list(&skills.1);
    let (instructions, instructions_text) = instruction_items(place, &parts);
    for (kind, chars) in [
        (PartKind::Skills, list.chars().count()),
        (PartKind::Instructions, instructions_text),
    ] {
        if chars > 0 {
            parts.push(Part {
                kind,
                tokens: tokens(chars),
            });
        }
    }

    let mut items = skills.0;
    items.extend(servers);
    let measured_prompt = prompt.as_ref().filter(|_| measured);
    items.extend(package_items(
        place,
        &user.value,
        &project.value,
        measured_prompt,
        &mut taken,
    ));
    items.extend(extension_items(place, &user.value, &project.value, trusted));
    let shell_skills = items
        .iter()
        .filter(|item| item.kind == Kind::Skill && item.origin == Origin::GentleShell)
        .count();
    let share = |mine: &dyn Fn(&str) -> bool| {
        measured_prompt.map_or((0, 0), |prompt| prompt.share(|name| mine(name)))
    };
    let app = |name: &str| APP_TOOLS.contains(&name);
    items.push(built_in(
        "Gentle Shell GPUI",
        Origin::App,
        None,
        share(&app),
        0,
    ));
    let rest = |name: &str| !app(name) && !name.starts_with("mcp__") && !taken.contains(name);
    items.push(built_in(
        "Gentle Shell",
        Origin::GentleShell,
        place.shell.clone(),
        share(&rest),
        shell_skills,
    ));
    items.extend(instructions);
    for (problem, name) in [
        (user.problem, "settings.json"),
        (project.problem, ".pi/settings.json"),
    ] {
        items.extend(problem.map(|why| unread(Kind::Package, name, why)));
    }
    Inventory {
        folder: folder.to_path_buf(),
        items,
        parts,
        measured,
    }
}

fn item(kind: Kind, id: String, name: &str, origin: Origin, state: State) -> Item {
    Item {
        id,
        kind,
        name: name.to_string(),
        origin,
        path: None,
        settings: None,
        always: 0,
        would_take: 0,
        on_use: None,
        twin: None,
        state,
        fixed: None,
        brings: Brings::default(),
    }
}

/// The row of a file that can't be read.
fn unread(kind: Kind, name: &str, why: Problem) -> Item {
    let origin = if name.starts_with(".pi") {
        Origin::Project
    } else {
        Origin::User
    };
    Item {
        fixed: Some(Fixed::Kind),
        ..item(
            kind,
            format!("file:{name}"),
            name,
            origin,
            State::Failed(why),
        )
    }
}

/// Gentle Shell or this app, with its tools (how many and what they take).
fn built_in(
    name: &str,
    origin: Origin,
    path: Option<PathBuf>,
    tools: (usize, usize),
    skills: usize,
) -> Item {
    Item {
        path,
        always: tools.1,
        would_take: tools.1,
        fixed: Some(Fixed::BuiltIn),
        brings: Brings {
            tools: (tools.0 > 0).then_some(tools.0),
            skills,
        },
        ..item(
            Kind::Package,
            format!("builtin:{name}"),
            name,
            origin,
            State::On,
        )
    }
}

fn origin(project: bool) -> Origin {
    if project {
        Origin::Project
    } else {
        Origin::User
    }
}

/// A row each, and the lines of the ones loaded.
fn skill_items(found: &[Skill], trusted: bool) -> (Vec<Item>, Vec<String>) {
    let mut items = Vec::new();
    let mut entries: HashMap<String, String> = HashMap::new();
    for skill in found {
        let declared = skill
            .path
            .file_name()
            .is_some_and(|name| name == "SKILL.md");
        let folder = skill
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy();
        let read = std::fs::read(&skill.path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|error| {
                let file = skill.path.file_name().unwrap_or_default().to_string_lossy();
                Problem::Unreadable(file.into_owned(), error.kind().into())
            })
            .and_then(|text| Ok((skills::read(&text, declared, &folder)?, text)));
        let owner = match &skill.owner {
            Owner::Shell => Origin::GentleShell,
            Owner::Loose { project, .. } => origin(*project),
            Owner::Package { source, .. } => Origin::Package(Source::parse(source).name()),
        };
        let untrusted = !trusted && skill.owner.project();
        let on = skill.on() && !untrusted;
        let mut item = item(
            Kind::Skill,
            skill.id(),
            &folder,
            owner,
            if on { State::On } else { State::Off },
        );
        item.path = Some(skill.path.clone());
        item.fixed = match skill.owner {
            Owner::Shell => Some(Fixed::BuiltIn),
            _ if untrusted => Some(Fixed::Untrusted),
            _ => None,
        };
        match read {
            // A document beside the skills.
            Ok((None, _)) => continue,
            Ok((Some(meta), text)) => {
                item.name = meta.name;
                item.on_use = Some(tokens(text.chars().count()));
                if meta.listed {
                    let location = skill.path.to_string_lossy();
                    let entry = skills::entry(&item.name, &meta.description, &location);
                    item.would_take = tokens(entry.chars().count());
                    entries.insert(item.id.clone(), entry);
                }
            }
            Err(why) if on => item.state = State::Failed(why),
            Err(_) => {}
        }
        items.push(item);
    }
    changes::resolve(&mut items);
    let names: Vec<(&str, bool)> = items
        .iter()
        .map(|item| (item.name.as_str(), item.state == State::On))
        .collect();
    let twins: Vec<Option<String>> = skills::twins(&names)
        .into_iter()
        .map(|twin| twin.map(|at| items[at].id.clone()))
        .collect();
    for (item, twin) in items.iter_mut().zip(twins) {
        item.twin = twin;
    }
    let loaded = items
        .iter()
        .filter(|item| item.state == State::On)
        .filter_map(|item| entries.remove(&item.id))
        .collect();
    (items, loaded)
}

fn server_items(place: &Place, trusted: bool, prompt: Option<&Prompt>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut files = [Value::Null, Value::Null];
    for (project, name) in [(false, "mcp.json"), (true, ".pi/mcp.json")] {
        let Layer { value, problem } = layer(&place.file("mcp.json", project), name);
        items.extend(
            problem
                .filter(|_| trusted || !project)
                .map(|why| unread(Kind::Mcp, name, why)),
        );
        files[usize::from(project)] = value;
    }
    let [user, project] = &files;
    let mut servers = mcp::servers(Some(user), trusted.then_some(project));
    if !trusted {
        let own = mcp::servers(None, Some(project));
        servers.extend(own.into_iter().filter(|server| server.problem.is_none()));
    }
    for server in servers {
        let untrusted = !trusted && server.project;
        let on = server.on && !untrusted;
        let prefix = mcp::tool_prefix(&server.name);
        let mine = |name: &str| name.starts_with(&prefix);
        let mut tools = prompt.map_or((0, 0), |prompt| prompt.share(mine));
        if !on && tools.0 == 0 && server.problem.is_none() {
            // What it took the last time it was on here.
            tools = sessions::last_share(place, mine);
        }
        let id = super::write::server_id(&server);
        items.push(Item {
            path: Some(place.file("mcp.json", server.project)),
            always: if on { tools.1 } else { 0 },
            would_take: tools.1,
            brings: Brings {
                tools: (tools.0 > 0).then_some(tools.0),
                skills: 0,
            },
            fixed: untrusted.then_some(Fixed::Untrusted),
            ..item(
                Kind::Mcp,
                id,
                &server.name,
                origin(server.project),
                match server.problem {
                    Some(why) => State::Failed(Problem::Server(why)),
                    None if on => State::On,
                    None => State::Off,
                },
            )
        });
    }
    items
}

/// A row for each package. The tools of theirs that the prompt has are added
/// to `taken`.
fn package_items(
    place: &Place,
    user: &Value,
    project: &Value,
    prompt: Option<&Prompt>,
    taken: &mut HashSet<String>,
) -> Vec<Item> {
    let mut items = Vec::new();
    for package in packages(place, user, Some(project)) {
        if package.project && package.is_change() {
            continue;
        }
        let name = package.kind.name();
        let state = if package.root.exists() {
            State::On
        } else {
            State::Failed(Problem::NotInstalled)
        };
        let free: Vec<&str> = prompt
            .map(|prompt| prompt.tools.iter().map(|(name, _)| name.as_str()))
            .into_iter()
            .flatten()
            .filter(|name| {
                !PI_TOOLS.contains(name)
                    && !APP_TOOLS.contains(name)
                    && !name.starts_with("mcp__")
                    && !taken.contains(*name)
            })
            .collect();
        let mine: Vec<String> = if name.contains("engram") {
            free.iter()
                .filter(|name| name.starts_with("mem_"))
                .map(|name| name.to_string())
                .collect()
        } else {
            folders::registered_tools(&package.root, &free)
        };
        let tools = prompt.map_or((0, 0), |prompt| {
            prompt.share(|name| mine.iter().any(|mine| mine == name))
        });
        taken.extend(mine);
        // Kept inside Gentle Shell's own package, it came with it. Of the rest
        // only the file that names them is known, not who wrote it there.
        let shells = place
            .shell
            .as_ref()
            .is_some_and(|shell| real(&package.root).starts_with(shell));
        items.push(Item {
            path: Some(package.root.clone()),
            settings: Some(place.file("settings.json", package.project)),
            always: tools.1,
            would_take: tools.1,
            fixed: Some(Fixed::Kind),
            brings: Brings {
                tools: (tools.0 > 0).then_some(tools.0),
                skills: folders::package_skills(&package.root, package.entry.is_object()).len(),
            },
            ..item(
                Kind::Package,
                format!(
                    "package:{}",
                    package
                        .kind
                        .identity(&place.base(package.project), &place.home)
                ),
                &name,
                if shells {
                    Origin::GentleShell
                } else {
                    origin(package.project)
                },
                state,
            )
        });
    }
    items
}

/// The extensions that come in no package: listed in the settings, or in a
/// folder Pi scans.
fn extension_items(place: &Place, user: &Value, project: &Value, trusted: bool) -> Vec<Item> {
    let home = place.home_text();
    let mut items: Vec<Item> = Vec::new();
    for (is_project, settings) in [(true, project), (false, user)] {
        let base = place.base(is_project);
        let list = texts(&settings["extensions"]).unwrap_or_default();
        let named = list
            .iter()
            .filter(|entry| !patterns::is_pattern(entry) && !entry.starts_with("builtin:"))
            .flat_map(|entry| folders::extensions(&sources::resolve(entry, &base, &place.home)))
            .map(|path| (Rule::Listed, path));
        let scanned = folders::extensions(&base.join("extensions"))
            .into_iter()
            .map(|path| (Rule::Found, path));
        for (rule, path) in named.chain(scanned) {
            let id = format!("extension:{}", path.display());
            if items.iter().any(|item| item.id == id) {
                continue;
            }
            let name = folders::extension_name(&path);
            let untrusted = is_project && !trusted;
            let target = Target::new(&path, &base);
            let on = !untrusted && patterns::state(rule, &target, Some(&list), &home) == Some(true);
            items.push(Item {
                path: Some(path),
                settings: (rule == Rule::Listed).then(|| place.file("settings.json", is_project)),
                fixed: Some(if untrusted {
                    Fixed::Untrusted
                } else {
                    Fixed::Kind
                }),
                ..item(
                    Kind::Package,
                    id,
                    &name,
                    origin(is_project),
                    if on { State::On } else { State::Off },
                )
            });
        }
    }
    items
}

/// The instruction files in Pi's order and Gentle Shell's own as one, with the
/// characters the files take together.
fn instruction_items(place: &Place, parts: &[Part]) -> (Vec<Item>, usize) {
    let repository = place
        .folder
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(&place.folder);
    let mut texts = Vec::new();
    let mut items: Vec<Item> = folders::instructions(&place.folder, &place.agent)
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let read = std::fs::read(&path);
            let mut item = item(
                Kind::Instructions,
                format!("instructions:{}", path.display()),
                &name,
                origin(path.starts_with(repository)),
                match &read {
                    Ok(_) => State::On,
                    Err(error) => {
                        State::Failed(Problem::Unreadable(name.to_string(), error.kind().into()))
                    }
                },
            );
            if let Ok(bytes) = read {
                let content = String::from_utf8_lossy(&bytes);
                let text = format!(
                    "<project_instructions path=\"{}\">\n{}\n</project_instructions>",
                    path.display(),
                    content.trim_start_matches('\u{feff}')
                );
                item.always = tokens(text.chars().count());
                item.would_take = item.always;
                texts.push(text);
            }
            item.fixed = Some(Fixed::Kind);
            item.path = Some(path);
            item
        })
        .collect();
    let takes = parts
        .iter()
        .find(|part| part.kind == PartKind::GentleShell)
        .map_or(0, |part| part.tokens);
    let assets = place.shell.as_ref().map(|shell| shell.join("assets"));
    items.push(Item {
        path: assets.filter(|assets| assets.is_dir()),
        always: takes,
        would_take: takes,
        fixed: Some(Fixed::BuiltIn),
        ..item(
            Kind::Instructions,
            "instructions:gentle-shell".into(),
            "Gentle Shell",
            Origin::GentleShell,
            State::On,
        )
    });
    let whole = if texts.is_empty() {
        0
    } else {
        format!(
            "<project_context>\nProject-specific instructions and guidelines:\n\n{}\n</project_context>",
            texts.join("\n\n")
        )
        .chars()
        .count()
    };
    (items, whole)
}
