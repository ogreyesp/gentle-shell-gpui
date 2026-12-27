//! What the saved conversations of a folder show: the prompt their agents had
//! and what was used in them. A session file can take 50 MB: each is streamed
//! once and what was found kept while its date and size are the same.

use std::collections::{HashMap, HashSet};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gentle_core::project_inventory::conversation::{Prompt, Scan, Told, Tool, Used, parts_of};
use gentle_core::project_inventory::{Context, Inventory, Kind, Origin, Uses, mcp, sources};
use pi_rpc::file_cache::{FileCache, Stamp};

use super::place::{Place, read, real};

static SCANS: FileCache<Arc<Scan>> = FileCache::new(4_096);

fn scan(path: &Path) -> Option<Arc<Scan>> {
    let stamp = Stamp::of(path)?;
    if let Some(known) = SCANS.get(path, stamp) {
        return Some(known);
    }
    let mut reader = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(path).ok()?);
    let mut scan = Scan::default();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).ok()? > 0 {
        scan.line(&line);
        line.clear();
    }
    let scan = Arc::new(scan);
    SCANS.insert(path, stamp, scan.clone());
    Some(scan)
}

/// The folder a session file's first line names.
fn cwd(path: &Path) -> Option<PathBuf> {
    let mut line = Vec::new();
    std::io::BufReader::new(std::fs::File::open(path).ok()?)
        .read_until(b'\n', &mut line)
        .ok()?;
    let mut scan = Scan::default();
    scan.line(&line);
    Some(PathBuf::from(scan.cwd))
}

/// The session files in `folders`, the newest first.
fn newest_first(folders: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut files: Vec<_> = folders
        .into_iter()
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "jsonl"))
        .filter_map(|path| {
            let meta = std::fs::metadata(&path)
                .ok()
                .filter(|meta| meta.is_file())?;
            Some((meta.modified().ok(), path))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().map(|(_, path)| path).collect()
}

/// Where the user's settings keep every conversation together.
fn together(place: &Place) -> Option<PathBuf> {
    let (_, settings) = read(&place.file("settings.json", false)).ok()??;
    let folder = settings.value()["sessionDir"].as_str()?.trim();
    (!folder.is_empty()).then(|| sources::resolve(folder, &place.folder, &place.home))
}

/// The conversations of the folder, the newest first.
fn files(place: &Place) -> Vec<PathBuf> {
    if let Some(folder) = together(place) {
        let mine = |path: &PathBuf| {
            cwd(path).is_some_and(|cwd| place.cwds.iter().any(|spelled| spelled.holds(&cwd)))
        };
        return newest_first([folder]).into_iter().filter(mine).collect();
    }
    let names: HashSet<String> = place
        .cwds
        .iter()
        .flat_map(|spelled| spelled.dir_names())
        .collect();
    newest_first(
        names
            .iter()
            .map(|name| place.agent.join("sessions").join(name)),
    )
}

/// How many conversations elsewhere are tried for an estimate.
const ELSEWHERE: usize = 3;

/// The prompt of the newest conversation that has one, and whether it is this
/// folder's: Gentle Shell gives much the same everywhere, so another's is the
/// best estimate while this one has none.
pub(super) fn prompt(place: &Place) -> (Option<Prompt>, bool) {
    let of = |path: PathBuf| scan(&path)?.prompt.clone();
    if let Some(prompt) = files(place).into_iter().find_map(of) {
        return (Some(prompt), true);
    }
    let all = together(place).map_or_else(
        || {
            std::fs::read_dir(place.agent.join("sessions"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect()
        },
        |folder| vec![folder],
    );
    let elsewhere = newest_first(all).into_iter().take(ELSEWHERE).find_map(of);
    (elsewhere, false)
}

/// What the newest conversation of the folder whose prompt `has` it told its
/// agent.
fn told(place: &Place, has: impl Fn(&Prompt) -> bool) -> Option<Told> {
    let path = files(place).into_iter().find(|path| {
        let scan = scan(path);
        scan.is_some_and(|scan| scan.prompt.as_ref().is_some_and(&has))
    })?;
    let mut told = Told::default();
    let mut reader = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(path).ok()?);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).ok()? > 0 {
        told.line(&line);
        line.clear();
    }
    Some(told)
}

/// The text Gentle Shell gave the agent of the folder's newest conversation
/// that has it, as Markdown.
pub(super) fn instructions(place: &Place) -> Option<String> {
    told(place, |_| true)?.markdown()
}

/// The tools whose name starts with `prefix`, named without it, as the last
/// conversation of the folder that had any was told of them.
pub(super) fn tools(place: &Place, prefix: &str) -> Option<Vec<Tool>> {
    let has = |prompt: &Prompt| prompt.share(|name| name.starts_with(prefix)).0 > 0;
    let tools = told(place, has)?.tools.into_iter().filter_map(|tool| {
        Some(Tool {
            name: tool.name.strip_prefix(prefix)?.to_string(),
            description: tool.description,
        })
    });
    Some(tools.collect())
}

/// The tools `mine` picks in the last conversation of the folder that had any:
/// how many and what they took.
pub(super) fn last_share(place: &Place, mine: impl Fn(&str) -> bool) -> (usize, usize) {
    files(place)
        .iter()
        .filter_map(|path| scan(path))
        .filter_map(|scan| Some(scan.prompt.as_ref()?.share(&mine)))
        .find(|(count, _)| *count > 0)
        .unwrap_or_default()
}

/// The end of a skill's path inside Gentle Shell's package, the same from one
/// version to the next.
fn in_shell(path: &Path) -> Option<String> {
    let path = path.to_string_lossy().replace('\\', "/");
    let (_, inside) = path.rsplit_once("/gentle-pi/skills/")?;
    Some(inside.to_string())
}

pub(super) fn uses(place: &Place, inventory: &Inventory) -> HashMap<String, Uses> {
    let mut by_path: HashMap<PathBuf, &str> = HashMap::new();
    let mut by_name: HashMap<&str, &str> = HashMap::new();
    let mut of_shell: HashMap<String, &str> = HashMap::new();
    let mut servers: Vec<(String, &str)> = Vec::new();
    for item in &inventory.items {
        match (item.kind, &item.path) {
            (Kind::Skill, Some(path)) => {
                by_path.insert(real(path), &item.id);
                by_path.insert(path.clone(), &item.id);
                by_name.entry(&item.name).or_insert(&item.id);
                if item.origin == Origin::GentleShell
                    && let Some(inside) = in_shell(path)
                {
                    of_shell.insert(inside, &item.id);
                }
            }
            (Kind::Mcp, _) => servers.push((mcp::tool_prefix(&item.name), &item.id)),
            _ => {}
        }
    }
    let skill = |path: &str, cwd: &str| {
        let path = sources::resolve(path, Path::new(cwd), &place.home);
        by_path
            .get(&path)
            .or_else(|| by_path.get(&real(&path)))
            .copied()
            .or_else(|| of_shell.get(&in_shell(&path)?).copied())
    };
    let mut uses: HashMap<String, Uses> = HashMap::new();
    let mut counted = HashSet::new();
    for scan in files(place).iter().filter_map(|path| scan(path)) {
        for seen in &scan.seen {
            let id = match &seen.what {
                Used::Read(path) => skill(path, &scan.cwd),
                Used::Started { name, path } => {
                    skill(path, &scan.cwd).or_else(|| by_name.get(name.as_str()).copied())
                }
                Used::Tool(tool) => servers
                    .iter()
                    .filter(|(prefix, _)| tool.starts_with(prefix.as_str()))
                    .max_by_key(|(prefix, _)| prefix.len())
                    .map(|(_, id)| *id),
            };
            let Some(id) = id else {
                continue;
            };
            // A fork repeats the calls of the conversation it came from.
            if !seen.id.is_empty() && !counted.insert((id, seen.id.clone())) {
                continue;
            }
            let uses = uses.entry(id.to_string()).or_default();
            uses.times += 1;
            uses.last = uses.last.max(seen.at);
        }
    }
    uses
}

pub(super) fn context(session: &Path, used: usize, window: usize) -> Option<Context> {
    Some(Context {
        used,
        window,
        parts: parts_of(scan(session)?.prompt.as_ref()?, used),
    })
}
