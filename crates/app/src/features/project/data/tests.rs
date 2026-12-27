//! Every rule over made-up homes and folders in the system's temporary
//! folder: never the person's own.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use gentle_core::backend::Backend;
use gentle_core::project_inventory::config::{Config, Piece};
use gentle_core::project_inventory::reasons::{Cause, Problem, Refusal};
use gentle_core::project_inventory::{
    Change, Context, Fixed, Inventory, Item, Kind, Origin, Part, PartKind, Scope, State, Uses,
};
use pi_rpc::Homes;
use serde_json::{Value, json};

use super::details::{self, Details, Text};
use super::place::Place;
use super::write::Draft;
use super::{Trust, listing, sessions, trusting, write};

mod hooks;

/// A home, an agent's home, a project and Gentle Shell's package.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "gs-project-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        for folder in ["home", "agent", "work/app", "gentle-pi"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let root = dunce::canonicalize(root).unwrap();
        std::fs::create_dir_all(root.join("work/app/.git")).unwrap();
        let world = Self { root };
        world.write("work/app/.git/HEAD", "ref: refs/heads/main\n");
        world.write(
            "gentle-pi/package.json",
            r#"{"name": "gentle-pi", "pi": {"skills": ["./skills"]}}"#,
        );
        world
    }

    fn path(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.root.clone(), |at, part| at.join(part))
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn json(&self, path: &str, value: Value) -> PathBuf {
        self.write(path, &format!("{value:#}\n"))
    }

    fn text(&self, path: &str) -> String {
        std::fs::read_to_string(self.path(path)).unwrap()
    }

    fn value(&self, path: &str) -> Value {
        serde_json::from_str(&self.text(path)).unwrap()
    }

    fn skill(&self, folder: &str, name: &str) -> PathBuf {
        self.write(
            &format!("{folder}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: What {name} does\n---\nDo it.\n"),
        )
    }

    fn details(&self, inventory: &Inventory, id: &str) -> Details {
        details::details(&self.place(), inventory, id)
    }

    /// Pi has a saved yes for the project.
    fn trusted(self) -> Self {
        let folder = self.path("work/app").display().to_string();
        self.json("agent/trust.json", json!({ folder: true }));
        self
    }

    fn place(&self) -> Place {
        self.place_of("work/app")
    }

    fn place_of(&self, folder: &str) -> Place {
        let homes = Homes {
            agent: self.path("agent"),
            config: self.path("config"),
        };
        Place::new(
            &self.path(folder),
            &homes,
            self.path("home"),
            Some(self.path("gentle-pi")),
            &Backend::Local,
        )
    }

    fn inventory(&self) -> Inventory {
        listing::inventory(&self.place(), &self.path("work/app"))
    }

    fn apply(&self, changes: &[(&str, bool)], scope: Scope) -> Result<(), Refusal> {
        let changes: Vec<Change> = changes
            .iter()
            .map(|(id, on)| Change {
                id: id.to_string(),
                on: *on,
            })
            .collect();
        write::apply(&self.place(), &changes, scope)
    }

    /// The conversation `name` of the project, one entry a line.
    fn session(&self, name: &str, entries: &[Value]) -> PathBuf {
        let folder = gentle_core::sessions::session_dir_name(&self.path("work/app"));
        let cwd = self.path("work/app").display().to_string();
        let mut lines = vec![json!({"type": "session", "id": name, "cwd": cwd}).to_string()];
        lines.extend(entries.iter().map(Value::to_string));
        self.write(
            &format!("agent/sessions/{folder}/{name}.jsonl"),
            &format!("{}\n", lines.join("\n")),
        )
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn of_kind(inventory: &Inventory, kind: Kind) -> Vec<&Item> {
    inventory
        .items
        .iter()
        .filter(|item| item.kind == kind)
        .collect()
}

fn named<'a>(inventory: &'a Inventory, kind: Kind, name: &str) -> &'a Item {
    of_kind(inventory, kind)
        .into_iter()
        .find(|item| item.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn part(inventory: &Inventory, kind: PartKind) -> Option<usize> {
    inventory
        .parts
        .iter()
        .find(|part| part.kind == kind)
        .map(|part| part.tokens)
}

/// Every place Pi looks in, the first of a name before the rest.
fn full_world() -> World {
    let world = World::new("full").trusted();
    world.skill("gentle-pi/skills/pr", "gentle-ai-pr");
    world.skill("work/more/listed", "listed");
    world.skill("work/app/.pi/skills/local", "local");
    world.skill("work/app/.agents/skills/both", "both");
    world.skill("agent/skills/mine", "mine");
    world.skill("home/.agents/skills/both", "both");
    world.skill("home/.agents/skills/off", "off");
    world.skill("home/.agents/skills/pr", "pr");
    world.write("home/.agents/skills/_shared/notes.md", "# Notes");
    world.write("home/.agents/skills/bad/SKILL.md", "no header");
    world.skill("agent/npm/node_modules/kit/skills/kit", "kit");
    world.skill("agent/npm/node_modules/kit/skills/unused", "unused");
    world.json(
        "agent/settings.json",
        json!({
            "packages": [{"source": "npm:kit@1", "skills": ["-skills/unused/SKILL.md"]}, "npm:gone"],
            "skills": ["-skills/off/SKILL.md"],
        }),
    );
    world.json(
        "work/app/.pi/settings.json",
        json!({"skills": ["../../more"]}),
    );
    world
}

#[test]
fn every_skill_is_listed_in_pis_order_with_where_it_comes_from() {
    let world = full_world();
    let inventory = world.inventory();
    let shadowing = world.path("work/app/.agents/skills/both/SKILL.md");
    let package = || Origin::Package("kit".into());
    let failed = State::Failed(Problem::NoDescription);
    let found: Vec<_> = of_kind(&inventory, Kind::Skill)
        .into_iter()
        .map(|item| {
            (
                item.name.as_str(),
                item.origin.clone(),
                item.state.clone(),
                item.fixed,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "gentle-ai-pr",
                Origin::GentleShell,
                State::On,
                Some(Fixed::BuiltIn)
            ),
            ("listed", Origin::Project, State::On, None),
            ("local", Origin::Project, State::On, None),
            ("both", Origin::Project, State::On, None),
            ("mine", Origin::User, State::On, None),
            ("bad", Origin::User, failed, None),
            ("both", Origin::User, State::Shadowed(shadowing), None),
            ("off", Origin::User, State::Off, None),
            ("pr", Origin::User, State::On, None),
            ("kit", package(), State::On, None),
            ("unused", package(), State::Off, None),
        ]
    );
}

#[test]
fn a_skill_says_what_it_takes_always_and_when_it_is_read() {
    let world = World::new("cost");
    let path = world.skill("home/.agents/skills/pdf", "pdf");
    let hidden = "---\nname: quiet\ndescription: d\ndisable-model-invocation: true\n---\n";
    world.write("home/.agents/skills/quiet/SKILL.md", hidden);
    let inventory = world.inventory();
    let entry = format!(
        "  <skill>\n    <name>pdf</name>\n    <description>What pdf does</description>\n    <location>{}</location>\n  </skill>",
        path.display()
    );
    let pdf = named(&inventory, Kind::Skill, "pdf");
    assert_eq!(pdf.always, (entry.chars().count() + 2) / 4);
    assert_eq!(pdf.would_take, pdf.always);
    assert_eq!(
        pdf.on_use,
        Some((std::fs::read_to_string(&path).unwrap().len() + 2) / 4)
    );
    let quiet = named(&inventory, Kind::Skill, "quiet");
    assert_eq!(
        (quiet.state.clone(), quiet.always, quiet.would_take),
        (State::On, 0, 0)
    );
    assert!(part(&inventory, PartKind::Skills).unwrap() > pdf.always);
    assert!(!inventory.measured);
}

#[test]
fn the_same_file_reached_twice_is_one_skill() {
    let world = World::new("twice");
    world.skill("home/.agents/skills/pdf", "pdf");
    let listed = world.path("home/.agents/skills").display().to_string();
    world.json("agent/settings.json", json!({"skills": [listed]}));
    assert_eq!(of_kind(&world.inventory(), Kind::Skill).len(), 1);
}

#[test]
fn files_an_ignore_file_leaves_out_are_no_skills() {
    let world = World::new("ignored");
    world.skill("home/.agents/skills/kept", "kept");
    world.skill("home/.agents/skills/old/one", "one");
    world.skill("home/.agents/skills/group/two", "two");
    world.skill("home/.agents/skills/group/three", "three");
    world.write("home/.agents/skills/.gitignore", "old/\n");
    world.write("home/.agents/skills/group/.ignore", "# not yet\n/two\n");
    let inventory = world.inventory();
    let names: Vec<_> = of_kind(&inventory, Kind::Skill)
        .into_iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(names, ["three", "kept"]);
}

#[test]
fn skills_that_look_the_same_point_at_each_other() {
    let world = full_world();
    let inventory = world.inventory();
    let id = |name: &str| Some(named(&inventory, Kind::Skill, name).id.clone());
    assert_eq!(
        named(&inventory, Kind::Skill, "pr").twin,
        id("gentle-ai-pr")
    );
    assert_eq!(
        named(&inventory, Kind::Skill, "gentle-ai-pr").twin,
        id("pr")
    );
    assert_eq!(named(&inventory, Kind::Skill, "kit").twin, None);
}

#[test]
fn an_untrusted_projects_things_are_shown_as_not_loaded() {
    let world = World::new("untrusted");
    world.skill("work/app/.pi/skills/local", "local");
    world.skill("home/.agents/skills/mine", "mine");
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"docs": {"command": "x"}}}),
    );
    world.json(
        "work/app/.pi/mcp.json",
        json!({"mcpServers": {"docs": {"enabled": false}, "own": {"command": "x"}}}),
    );
    let inventory = world.inventory();
    let state = |kind, name| {
        let item = named(&inventory, kind, name);
        (item.state.clone(), item.fixed, item.always)
    };
    assert_eq!(
        state(Kind::Skill, "local"),
        (State::Off, Some(Fixed::Untrusted), 0)
    );
    assert_eq!(state(Kind::Skill, "mine").0, State::On);
    assert_eq!(state(Kind::Mcp, "docs"), (State::On, None, 0));
    assert_eq!(
        state(Kind::Mcp, "own"),
        (State::Off, Some(Fixed::Untrusted), 0)
    );
}

#[test]
fn packages_extensions_and_broken_files_have_their_rows() {
    let world = full_world();
    world.write("agent/extensions/hello.ts", "");
    world.write("work/app/.pi/extensions/tool/index.ts", "");
    world.write("agent/mcp.json", "{\"mcpServers\": {\"docs\": s3cret");
    let inventory = world.inventory();
    let row = |name: &str| {
        let item = named(&inventory, Kind::Package, name);
        (
            item.origin.clone(),
            item.state.clone(),
            item.fixed,
            item.brings.skills,
        )
    };
    assert_eq!(row("kit"), (Origin::User, State::On, Some(Fixed::Kind), 2));
    assert_eq!(row("gone").1, State::Failed(Problem::NotInstalled));
    assert_eq!(
        row("hello"),
        (Origin::User, State::On, Some(Fixed::Kind), 0)
    );
    assert_eq!(
        row("tool"),
        (Origin::Project, State::On, Some(Fixed::Kind), 0)
    );
    assert_eq!(
        row("Gentle Shell"),
        (Origin::GentleShell, State::On, Some(Fixed::BuiltIn), 1)
    );
    let broken = named(&inventory, Kind::Mcp, "mcp.json");
    assert_eq!(
        broken.state,
        State::Failed(Problem::NotJson("mcp.json".into()))
    );
}

#[test]
fn instruction_files_come_as_pi_loads_them() {
    let world = World::new("instructions");
    world.write("agent/AGENTS.md", "mine");
    world.write("work/CLAUDE.md", "above");
    world.write("work/app/AGENTS.md", "eight ch");
    world.write("work/app/CLAUDE.md", "not this one");
    let inventory = world.inventory();
    let rows: Vec<_> = of_kind(&inventory, Kind::Instructions)
        .into_iter()
        .map(|item| (item.path.clone(), item.origin.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (Some(world.path("agent/AGENTS.md")), Origin::User),
            (Some(world.path("work/CLAUDE.md")), Origin::User),
            (Some(world.path("work/app/AGENTS.md")), Origin::Project),
            (None, Origin::GentleShell),
        ]
    );
    let file = named(&inventory, Kind::Instructions, "AGENTS.md");
    assert!(file.always > 2 && file.fixed == Some(Fixed::Kind));

    // A worktree inside its own repository doesn't load the main copy too.
    world.write("work/app/.worktrees/new/AGENTS.md", "copy");
    world.write(
        "work/app/.worktrees/new/.git",
        &format!(
            "gitdir: {}\n",
            world.path("work/app/.git/worktrees/new").display()
        ),
    );
    world.write("work/app/.git/worktrees/new/HEAD", "ref: refs/heads/new\n");
    world.write("work/app/.git/worktrees/new/commondir", "../..\n");
    let folder = "work/app/.worktrees/new";
    let nested = listing::inventory(&world.place_of(folder), &world.path(folder));
    let rows: Vec<_> = of_kind(&nested, Kind::Instructions)
        .into_iter()
        .filter_map(|item| item.path.clone())
        .collect();
    assert_eq!(
        rows,
        [
            world.path("agent/AGENTS.md"),
            world.path("work/CLAUDE.md"),
            world.path("work/app/.worktrees/new/AGENTS.md"),
        ]
    );
}

fn tool(name: &str, chars: usize) -> Value {
    let empty = json!({"name": name, "description": ""}).to_string().len();
    json!({"name": name, "description": "x".repeat(chars - empty)})
}

fn prompt(tools: &[Value]) -> Value {
    json!({"type": "message", "id": "p", "message": {
        "role": "system", "content": "",
        "sections": {"preamble": "p".repeat(400), "skills": "s".repeat(4_000)},
        "toolsAdded": tools,
    }})
}

#[test]
fn what_is_loaded_is_measured_in_the_newest_conversation() {
    let world = full_world();
    world.write(
        "agent/npm/node_modules/kit/index.js",
        r#"const NAMES = { look: "kit_look" }; pi.registerTool({ name: NAMES.look });"#,
    );
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"my-docs": {"command": "x"}, "wiki": {"command": "x"}, "off": {"command": "x", "enabled": false}}}),
    );
    world.session("old", &[prompt(&[tool("mcp__off__find", 80)])]);
    std::fs::File::options()
        .write(true)
        .open(world.session("old", &[prompt(&[tool("mcp__off__find", 80)])]))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    world.session(
        "new",
        &[prompt(&[
            tool("read", 100),
            tool("mcp__my_docs__find", 200),
            tool("mcp__my_docs__get", 200),
            tool("kit_look", 120),
            tool("gentle_ui", 160),
        ])],
    );
    let inventory = world.inventory();
    assert!(inventory.measured);
    assert_eq!(part(&inventory, PartKind::Tools), Some(195));
    assert_eq!(part(&inventory, PartKind::GentleShell), Some(100));
    let row = |kind, name| {
        let item = named(&inventory, kind, name);
        (item.always, item.would_take, item.brings.tools)
    };
    assert_eq!(row(Kind::Mcp, "my-docs"), (100, 100, Some(2)));
    assert_eq!(row(Kind::Mcp, "wiki"), (0, 0, None));
    // What it took the last time it was on.
    assert_eq!(row(Kind::Mcp, "off"), (0, 20, Some(1)));
    assert_eq!(row(Kind::Package, "kit"), (30, 30, Some(1)));
    assert_eq!(row(Kind::Package, "Gentle Shell GPUI"), (40, 40, Some(1)));
    assert_eq!(row(Kind::Package, "Gentle Shell"), (25, 25, Some(1)));
    assert_eq!(
        named(&inventory, Kind::Instructions, "Gentle Shell").always,
        100
    );
}

#[test]
fn a_server_turned_off_since_is_no_longer_counted() {
    let world = World::new("since");
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"docs": {"command": "x", "enabled": false}}}),
    );
    world.session(
        "one",
        &[prompt(&[tool("read", 100), tool("mcp__docs__find", 200)])],
    );
    let inventory = world.inventory();
    assert_eq!(part(&inventory, PartKind::Tools), Some(25));
    let docs = named(&inventory, Kind::Mcp, "docs");
    assert_eq!((docs.always, docs.would_take), (0, 50));
}

#[test]
fn a_folder_with_no_conversation_is_estimated_from_another() {
    let world = World::new("estimate");
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"docs": {"command": "x"}}}),
    );
    let line = |value: Value| format!("{value}\n");
    world.write(
        "agent/sessions/--elsewhere--/one.jsonl",
        &(line(json!({"type": "session", "cwd": "/elsewhere"}))
            + &line(prompt(&[tool("read", 100), tool("mcp__docs__find", 200)]))),
    );
    let inventory = world.inventory();
    assert!(!inventory.measured);
    assert_eq!(part(&inventory, PartKind::GentleShell), Some(100));
    assert_eq!(part(&inventory, PartKind::Tools), Some(75));
    let docs = named(&inventory, Kind::Mcp, "docs");
    assert_eq!(
        (docs.always, docs.brings.tools),
        (0, None),
        "only what is measured here"
    );
}

#[test]
fn uses_are_counted_once_and_told_apart() {
    let world = full_world();
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"my-docs": {"command": "x"}}}),
    );
    let kit = world.path("agent/npm/node_modules/kit/skills/kit/SKILL.md");
    let call = |id: &str, at: i64, name: &str, path: &str| {
        json!({"type": "message", "id": format!("e{id}"), "message": {"role": "assistant", "timestamp": at,
            "content": [{"type": "toolCall", "id": id, "name": name, "arguments": {"path": path}}]}})
    };
    let first = [
        call("1", 10, "read", &kit.display().to_string()),
        call("2", 20, "read", "~/.agents/skills/pr/SKILL.md"),
        call("3", 30, "read", ".pi/skills/local/SKILL.md"),
        // Gentle Shell's, from the version it had then.
        call(
            "4",
            40,
            "read",
            "/old/5.3.0/node_modules/gentle-pi/skills/pr/SKILL.md",
        ),
        call("5", 50, "read", "/elsewhere/skills/kit/SKILL.md"),
        call("6", 60, "mcp__my_docs__find", ""),
        json!({"type": "message", "id": "e7", "message": {"role": "user", "timestamp": 70, "content":
            format!("<skill name=\"kit\" location=\"{}\">\nbody\n</skill>", kit.display())}}),
    ];
    world.session("one", &first);
    // A fork carries the same calls.
    world.session(
        "two",
        &[&first[..], &[call("8", 80, "mcp__my_docs__get", "")]].concat(),
    );
    let inventory = world.inventory();
    let uses = sessions::uses(&world.place(), &inventory);
    let of = |kind, name| uses.get(&named(&inventory, kind, name).id).copied();
    let seen = |times, last| {
        Some(Uses {
            times,
            last: Some(last),
        })
    };
    assert_eq!(of(Kind::Skill, "kit"), seen(2, 70));
    assert_eq!(of(Kind::Skill, "pr"), seen(1, 20));
    assert_eq!(of(Kind::Skill, "local"), seen(1, 30));
    assert_eq!(of(Kind::Skill, "gentle-ai-pr"), seen(1, 40));
    assert_eq!(of(Kind::Mcp, "my-docs"), seen(2, 80));
    assert_eq!(uses.len(), 5);
}

#[test]
fn a_conversations_context_is_its_prompt_and_what_is_left() {
    let world = World::new("context");
    let session = world.session("one", &[prompt(&[tool("read", 100)])]);
    let part = |kind, tokens| Part { kind, tokens };
    assert_eq!(
        sessions::context(&session, 5_000, 200_000),
        Some(Context {
            used: 5_000,
            window: 200_000,
            parts: vec![
                part(PartKind::Tools, 25),
                part(PartKind::GentleShell, 100),
                part(PartKind::Skills, 1_000),
                part(PartKind::Conversation, 3_875),
            ],
        })
    );
    let empty = world.session("two", &[]);
    assert_eq!(sessions::context(&empty, 5_000, 200_000), None);
    assert_eq!(sessions::context(&world.path("none.jsonl"), 1, 2), None);
}

const USER_SETTINGS: &str = "{\n\t\"theme\": \"d\\u00eda\",\n\t\"packages\": [\n\t\t\"npm:kit@1\",\n\t\t\"npm:other\"\n\t],\n\t\"mine\": { \"b\": 1.0, \"a\": [1,2] }\n}\n";

/// Turn `name` off and on again: what the files hold meanwhile, and that they
/// end as they began.
fn there_and_back(world: &World, kind: Kind, name: &str, scope: Scope, check: impl Fn(&World)) {
    let files = [
        "agent/settings.json",
        "agent/mcp.json",
        "work/app/.pi/settings.json",
        "work/app/.pi/mcp.json",
    ];
    let texts = || files.map(|file| std::fs::read_to_string(world.path(file)).ok());
    let before = texts();
    let item = named(&world.inventory(), kind, name).clone();
    assert_eq!(item.state, State::On, "{name}");
    world.apply(&[(&item.id, false)], scope).unwrap();
    assert_eq!(
        named(&world.inventory(), kind, name).state,
        State::Off,
        "{name}"
    );
    check(world);
    world.apply(&[(&item.id, true)], scope).unwrap();
    assert_eq!(
        named(&world.inventory(), kind, name).state,
        State::On,
        "{name}"
    );
    assert_eq!(texts(), before, "{name}");
}

fn switched() -> World {
    let world = World::new("switched").trusted();
    world.skill("home/.agents/skills/mine", "mine");
    world.skill("agent/npm/node_modules/kit/skills/kit", "kit");
    world.skill("agent/npm/node_modules/kit/skills/other", "other");
    world.write("agent/settings.json", USER_SETTINGS);
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"docs": {"command": "x", "env": {"K": "s3cret"}}}}),
    );
    world
}

#[test]
fn a_skill_is_turned_off_and_on_for_every_project() {
    let world = switched();
    there_and_back(&world, Kind::Skill, "mine", Scope::Everywhere, |world| {
        assert_eq!(
            world.text("agent/settings.json"),
            USER_SETTINGS.replace(
                "[1,2] }\n",
                "[1,2] },\n\t\"skills\": [\n\t\t\"-skills/mine/SKILL.md\"\n\t]\n"
            )
        );
    });
    there_and_back(&world, Kind::Skill, "kit", Scope::Everywhere, |world| {
        assert_eq!(
            world.value("agent/settings.json")["packages"],
            json!([{"source": "npm:kit@1", "skills": ["-skills/kit/SKILL.md"]}, "npm:other"])
        );
        assert_eq!(
            named(&world.inventory(), Kind::Skill, "other").state,
            State::On
        );
    });
}

#[test]
fn a_skill_is_turned_off_and_on_only_here() {
    let world = switched();
    let path = world
        .path("home/.agents/skills/mine/SKILL.md")
        .display()
        .to_string();
    there_and_back(&world, Kind::Skill, "mine", Scope::Project, |world| {
        assert_eq!(world.text("agent/settings.json"), USER_SETTINGS);
        let entry = gentle_core::project_inventory::patterns::posix(Path::new(&path));
        assert_eq!(
            world.value("work/app/.pi/settings.json"),
            json!({"skills": [entry, format!("-{entry}")]})
        );
        let mine = named(&world.inventory(), Kind::Skill, "mine").clone();
        assert_eq!(mine.origin, Origin::User, "still the user's");
    });
    there_and_back(&world, Kind::Skill, "kit", Scope::Project, |world| {
        assert_eq!(
            world.value("work/app/.pi/settings.json"),
            json!({"packages": [
                {"source": "npm:kit@1", "autoload": false, "skills": ["-skills/kit/SKILL.md"]}
            ]})
        );
        let inventory = world.inventory();
        assert_eq!(named(&inventory, Kind::Skill, "other").state, State::On);
        assert_eq!(named(&inventory, Kind::Package, "kit").origin, Origin::User);
    });
}

#[test]
fn a_projects_own_skill_changes_in_the_project() {
    let world = switched();
    world.skill("work/app/.agents/skills/ours", "ours");
    for scope in [Scope::Project, Scope::Everywhere] {
        there_and_back(&world, Kind::Skill, "ours", scope, |world| {
            assert_eq!(
                world.value("work/app/.pi/settings.json"),
                json!({"skills": ["-skills/ours/SKILL.md"]})
            );
        });
    }
}

#[test]
fn a_server_is_turned_off_and_on_without_copying_what_it_holds() {
    let world = switched();
    there_and_back(&world, Kind::Mcp, "docs", Scope::Everywhere, |world| {
        assert_eq!(
            world.value("agent/mcp.json")["mcpServers"]["docs"],
            json!({"command": "x", "env": {"K": "s3cret"}, "enabled": false})
        );
    });
    there_and_back(&world, Kind::Mcp, "docs", Scope::Project, |world| {
        assert_eq!(
            world.value("work/app/.pi/mcp.json"),
            json!({"mcpServers": {"docs": {"enabled": false}}})
        );
    });
}

#[test]
fn what_is_off_everywhere_is_turned_on_only_here() {
    let world = switched();
    let inventory = world.inventory();
    let ids = ["mine", "kit"].map(|name| named(&inventory, Kind::Skill, name).id.clone());
    let server = named(&inventory, Kind::Mcp, "docs").id.clone();
    let all = |on| {
        [
            (ids[0].as_str(), on),
            (ids[1].as_str(), on),
            (server.as_str(), on),
        ]
    };
    world.apply(&all(false), Scope::Everywhere).unwrap();
    let user = (
        world.text("agent/settings.json"),
        world.text("agent/mcp.json"),
    );
    world.apply(&all(true), Scope::Project).unwrap();
    let states = |world: &World| {
        let inventory = world.inventory();
        [
            (Kind::Skill, "mine"),
            (Kind::Skill, "kit"),
            (Kind::Mcp, "docs"),
        ]
        .map(|(kind, name)| named(&inventory, kind, name).state.clone())
    };
    assert_eq!(states(&world), [State::On, State::On, State::On]);
    assert_eq!(
        (
            world.text("agent/settings.json"),
            world.text("agent/mcp.json")
        ),
        user
    );
    // Off for every project is off here too: what this one said goes.
    world.apply(&all(false), Scope::Everywhere).unwrap();
    assert_eq!(states(&world), [State::Off, State::Off, State::Off]);
    assert!(!world.path("work/app/.pi").exists());
}

#[test]
fn what_cant_be_changed_says_so_and_writes_nothing() {
    let world = switched();
    world.skill("gentle-pi/skills/pr", "gentle-ai-pr");
    let inventory = world.inventory();
    let fixed = named(&inventory, Kind::Skill, "gentle-ai-pr").id.clone();
    let mine = named(&inventory, Kind::Skill, "mine").id.clone();
    assert_eq!(
        world.apply(&[(&mine, false), (&fixed, false)], Scope::Everywhere),
        Err(Refusal::BuiltIn)
    );
    assert_eq!(
        world.apply(&[(&mine, false), ("skill:/gone", false)], Scope::Everywhere),
        Err(Refusal::Gone)
    );
    assert_eq!(world.text("agent/settings.json"), USER_SETTINGS);

    let broken = "{\"skills\": [\"s3cret\"";
    world.write("agent/settings.json", broken);
    assert_eq!(
        world.apply(&[(&mine, false)], Scope::Everywhere),
        Err(Refusal::NotJson("settings.json".into()))
    );
    assert_eq!(world.text("agent/settings.json"), broken);

    let strange = r#"{"skills": "all"}"#;
    world.write("agent/settings.json", strange);
    assert_eq!(
        world.apply(&[(&mine, false)], Scope::Everywhere),
        Err(Refusal::Unexpected {
            file: "settings.json".into(),
            key: "skills"
        })
    );
    assert_eq!(world.text("agent/settings.json"), strange);
}

#[test]
fn a_folder_that_isnt_trusted_is_not_written() {
    let world = World::new("asks");
    world.skill("home/.agents/skills/mine", "mine");
    let mine = named(&world.inventory(), Kind::Skill, "mine").id.clone();
    assert_eq!(
        world.apply(&[(&mine, false)], Scope::Project),
        Err(Refusal::Untrusted)
    );
    assert!(!world.path("work/app/.pi").exists());
    trusting::give(&world.place()).unwrap();
    world.apply(&[(&mine, false)], Scope::Project).unwrap();
    assert_eq!(
        named(&world.inventory(), Kind::Skill, "mine").state,
        State::Off
    );
}

#[test]
fn a_file_changed_meanwhile_is_not_written_over() {
    let world = World::new("meanwhile");
    let (first, second) = (
        world.write("a.json", "{}"),
        world.write("b.json", "{\"new\": 1}"),
    );
    let draft = |path: &Path, before: &str| Draft {
        path: path.to_path_buf(),
        name: "b.json".into(),
        before: Some(before.into()),
        after: Some("{\"x\": 1}".into()),
    };
    assert_eq!(
        write::commit(&[draft(&first, "{}"), draft(&second, "{}")]),
        Err(Refusal::Changed("b.json".into()))
    );
    assert_eq!(world.text("a.json"), "{}");
    assert_eq!(world.text("b.json"), "{\"new\": 1}");
}

#[cfg(unix)]
#[test]
fn when_a_file_cant_be_written_the_ones_before_go_back() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = World::new("back");
    let (first, second) = (
        world.write("a.json", "{}"),
        world.write("shut/b.json", "{}"),
    );
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(&world.path("shut"), 0o555);
    let draft = |path: &Path, before: Option<&str>| Draft {
        path: path.to_path_buf(),
        name: "a file".into(),
        before: before.map(str::to_string),
        after: Some("{\"x\": 1}".into()),
    };
    let created = world.path("new/c.json");
    let result = write::commit(&[
        draft(&first, Some("{}")),
        draft(&created, None),
        draft(&second, Some("{}")),
    ]);
    mode(&world.path("shut"), 0o755);
    assert_eq!(
        result,
        Err(Refusal::Unwritable("a file".into(), Cause::Denied))
    );
    assert_eq!(world.text("a.json"), "{}");
    assert!(!world.path("new").exists());
    assert_eq!(world.text("shut/b.json"), "{}");
}

#[cfg(unix)]
#[test]
fn a_file_keeps_its_permissions_and_its_link() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = switched();
    let kept = world.write("dotfiles/settings.json", USER_SETTINGS);
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o640)).unwrap();
    let linked = world.path("agent/settings.json");
    std::fs::remove_file(&linked).unwrap();
    std::os::unix::fs::symlink(&kept, &linked).unwrap();
    let mine = named(&world.inventory(), Kind::Skill, "mine").id.clone();
    world.apply(&[(&mine, false)], Scope::Everywhere).unwrap();
    assert!(linked.is_symlink());
    assert!(
        world
            .text("dotfiles/settings.json")
            .contains("-skills/mine/SKILL.md")
    );
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    let left: Vec<_> = std::fs::read_dir(world.path("dotfiles"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(left.len(), 1, "no temporary file is left");
}

#[test]
fn trust_is_what_pi_will_decide_once_something_is_written() {
    let world = World::new("trust");
    let trust = || trusting::trust(&world.place());
    let asks =
        |resources: &[&str]| Trust::Asks(resources.iter().map(|name| name.to_string()).collect());
    assert_eq!(trust(), asks(&[]));
    world.write("work/app/.pi/skills/a/SKILL.md", "");
    world.write("work/app/.agents/skills/a/SKILL.md", "");
    world.write("work/app/.pi/notes.md", "");
    let above = world.write("work/.agents/skills/a/SKILL.md", "");
    // The person's own aren't the folder's.
    world.write("home/.agents/skills/a/SKILL.md", "");
    let above = above
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .display()
        .to_string();
    let there = [".pi/skills", ".agents/skills", above.as_str()];
    assert_eq!(trust(), asks(&there));

    world.json(
        "agent/settings.json",
        json!({"defaultProjectTrust": "always"}),
    );
    assert_eq!(trust(), Trust::Given);
    let folder = world.path("work/app").display().to_string();
    let parent = world.path("work").display().to_string();
    // A saved no counts before what is usual, and asks again.
    world.json(
        "agent/trust.json",
        json!({folder.clone(): false, parent.clone(): true}),
    );
    assert_eq!(trust(), asks(&there));
    world.json("agent/trust.json", json!({ parent: true }));
    assert_eq!(trust(), Trust::Given);
    // A project can't trust itself.
    world.json("agent/trust.json", json!({}));
    world.json("agent/settings.json", json!({}));
    world.json(
        "work/app/.pi/settings.json",
        json!({"defaultProjectTrust": "always"}),
    );
    assert!(matches!(trust(), Trust::Asks(_)));
}

#[test]
fn trust_is_saved_as_pi_saves_it() {
    let world = World::new("give");
    let folder = world.path("work/app").display().to_string();
    trusting::give(&world.place()).unwrap();
    assert_eq!(
        world.value("agent/trust.json"),
        json!({folder.clone(): true})
    );
    assert_eq!(trusting::trust(&world.place()), Trust::Given);

    world.json(
        "agent/trust.json",
        json!({"/another": false, folder.clone(): false}),
    );
    trusting::give(&world.place()).unwrap();
    assert_eq!(
        world.value("agent/trust.json"),
        json!({"/another": false, folder: true})
    );

    world.write("agent/trust.json", "{ nothing");
    assert_eq!(
        trusting::give(&world.place()),
        Err(Refusal::NotJson("trust.json".into()))
    );
    assert_eq!(world.text("agent/trust.json"), "{ nothing");

    let strange = r#"{"/another": "yes"}"#;
    world.write("agent/trust.json", strange);
    assert_eq!(
        trusting::give(&world.place()),
        Err(Refusal::Unknown("trust.json".into()))
    );
    assert_eq!(world.text("agent/trust.json"), strange);
}

#[test]
fn a_file_pi_is_writing_is_waited_for_and_then_refused() {
    let world = switched();
    std::fs::create_dir(world.path("agent/settings.json.lock")).unwrap();
    let mine = named(&world.inventory(), Kind::Skill, "mine").id.clone();
    assert_eq!(
        world.apply(&[(&mine, false)], Scope::Everywhere),
        Err(Refusal::Unwritable("settings.json".into(), Cause::InUse))
    );
    assert_eq!(world.text("agent/settings.json"), USER_SETTINGS);
    std::fs::remove_dir(world.path("agent/settings.json.lock")).unwrap();
    world.apply(&[(&mine, false)], Scope::Everywhere).unwrap();
    assert!(!world.path("agent/settings.json.lock").exists());
}

#[cfg(unix)]
#[test]
fn gentle_shells_skills_are_named_by_their_real_path() {
    let world = World::new("linked");
    let path = world.skill("store/gentle-pi/skills/pr", "pr");
    world.write(
        "store/gentle-pi/package.json",
        r#"{"pi": {"skills": ["./skills"]}}"#,
    );
    std::fs::remove_dir_all(world.path("gentle-pi")).unwrap();
    std::os::unix::fs::symlink(world.path("store/gentle-pi"), world.path("gentle-pi")).unwrap();
    // As its launcher, which Node starts by its real path, gives them to Pi.
    assert_eq!(
        named(&world.inventory(), Kind::Skill, "pr").path,
        Some(path)
    );
}

#[test]
fn what_already_is_as_asked_is_not_written() {
    let world = switched();
    let text = r#"{"mcpServers": {"docs": {"command": "x", "enabled": true}}}"#;
    world.write("agent/mcp.json", text);
    let inventory = world.inventory();
    let docs = named(&inventory, Kind::Mcp, "docs").id.clone();
    let mine = named(&inventory, Kind::Skill, "mine").id.clone();
    for scope in [Scope::Everywhere, Scope::Project] {
        world.apply(&[(&docs, true), (&mine, true)], scope).unwrap();
        assert_eq!(world.text("agent/mcp.json"), text);
        assert_eq!(world.text("agent/settings.json"), USER_SETTINGS);
        assert!(!world.path("work/app/.pi").exists());
    }
}

#[test]
fn the_apps_tools_are_the_ones_its_extensions_register() {
    let features = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/features");
    let name = regex::Regex::new(r#"registerTool[^\n]*\n\s*name: (?:"([a-z_]+)"|TOOL)"#).unwrap();
    let constant = regex::Regex::new(r#"const TOOL = "([a-z_]+)""#).unwrap();
    let mut registered: Vec<String> = [
        "genui/gentle-ui.ts",
        "browser/gentle-browser.ts",
        "screen/gentle-screen.ts",
        "canvas/gentle-canvas.ts",
    ]
    .iter()
    .flat_map(|file| {
        let text = std::fs::read_to_string(features.join(file)).unwrap();
        let found: Vec<String> = name
            .captures_iter(&text)
            .map(|found| match found.get(1) {
                Some(name) => name.as_str().to_string(),
                None => constant.captures(&text).unwrap()[1].to_string(),
            })
            .collect();
        assert!(!found.is_empty(), "{file}");
        found
    })
    .collect();
    registered.sort();
    let mut known = listing::APP_TOOLS.to_vec();
    known.sort();
    assert_eq!(known, registered);
}

#[test]
fn a_server_changed_for_every_project_is_so_here_too() {
    for (user, here) in [(false, false), (true, true)] {
        let world = World::new("server-here").trusted();
        let entry = json!({"mcpServers": {"docs": {"command": "x", "enabled": user}}});
        world.json("agent/mcp.json", entry);
        let entry = json!({"mcpServers": {"docs": {"enabled": here}}});
        world.json("work/app/.pi/mcp.json", entry);
        let docs = named(&world.inventory(), Kind::Mcp, "docs").id.clone();
        world.apply(&[(&docs, !user)], Scope::Everywhere).unwrap();
        let state = named(&world.inventory(), Kind::Mcp, "docs").state.clone();
        assert_eq!(state, if user { State::Off } else { State::On });
        assert!(!world.path("work/app/.pi").exists(), "{here}");
    }
}

/// However a project's file was written by hand, what is asked of a skill is
/// how it ends.
#[test]
fn a_skill_ends_as_asked_whatever_the_project_said_of_it() {
    let named_whole = "HOME/.agents/skills/mine/SKILL.md";
    let folder = "HOME/.agents/skills/mine";
    let relative = "../../../home/.agents/skills/mine";
    let all = "HOME/.agents/skills";
    let off = |path: &str| format!("-{path}");
    let hands: Vec<Vec<String>> = vec![
        vec![folder.into(), off(folder)],
        vec![relative.into(), off(relative)],
        vec![named_whole.into(), off(relative)],
        vec![all.into(), "!mine".into()],
        vec![all.into(), "!**/mine".into(), off(named_whole)],
        vec!["~/.agents/skills".into(), "!mine".into()],
        vec![folder.into()],
        vec![relative.into(), format!("+{relative}")],
    ];
    for list in hands {
        for everywhere in [true, false] {
            for scope in [Scope::Everywhere, Scope::Project] {
                let world = switched();
                let home = world.path("home").display().to_string();
                let list: Vec<String> = list
                    .iter()
                    .map(|entry| entry.replace("HOME", &home).replace('\\', "/"))
                    .collect();
                if !everywhere {
                    world.json(
                        "agent/settings.json",
                        json!({"skills": ["-skills/mine/SKILL.md"]}),
                    );
                }
                world.json("work/app/.pi/settings.json", json!({"skills": list}));
                let what = format!("{list:?}, everywhere {everywhere}, for {scope:?}");
                let mine = named(&world.inventory(), Kind::Skill, "mine").clone();
                let on = mine.state == State::Off;
                for on in [on, !on] {
                    world.apply(&[(&mine.id, on)], scope).expect(&what);
                    let now = named(&world.inventory(), Kind::Skill, "mine").state.clone();
                    assert_eq!(now, if on { State::On } else { State::Off }, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_packages_skill_ends_as_asked_over_a_hand_written_pattern() {
    for scope in [Scope::Everywhere, Scope::Project] {
        let world = switched();
        world.json(
            "work/app/.pi/settings.json",
            json!({"packages": [{"source": "npm:kit", "autoload": false, "skills": ["!skills/k*"]}]}),
        );
        let kit = named(&world.inventory(), Kind::Skill, "kit").clone();
        assert_eq!(kit.state, State::Off);
        world.apply(&[(&kit.id, true)], scope).unwrap();
        assert_eq!(
            named(&world.inventory(), Kind::Skill, "kit").state,
            State::On
        );
    }
}

/// The last net: what would not end as asked is refused before writing.
#[test]
fn a_change_that_would_not_take_is_refused() {
    let skill = |on| write::Asked {
        id: "skill:/a".into(),
        name: "a".into(),
        on,
    };
    let states = |on| [("skill:/a".to_string(), on)].into_iter().collect();
    assert_eq!(write::settled(&[skill(true)], &states(true)), Ok(()));
    assert_eq!(
        write::settled(&[skill(true)], &states(false)),
        Err(Refusal::Overruled("a".into()))
    );
    // One no list finds any more is off.
    let none = std::collections::HashMap::new();
    assert_eq!(write::settled(&[skill(false)], &none), Ok(()));
    assert!(write::settled(&[skill(true)], &none).is_err());
}

#[test]
fn our_own_leftovers_go_and_nobody_elses() {
    let world = switched();
    let old = |path: &str| {
        let path = world.write(path, "s3cret");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
            .unwrap();
        path
    };
    let gone = [
        old("agent/.mcp.json.4242-0.tmp"),
        old("agent/.settings.json.7-13.tmp"),
        old("work/app/.pi/.mcp.json.4242-1.tmp"),
    ];
    let stays = [
        old("agent/.auth.json.4242-0.tmp"),
        old("agent/.mcp.json.4242-0.tmp.bak"),
        old("agent/.mcp.json.mine.tmp"),
        old("agent/mcp.json.4242-0.tmp"),
        // One being written now, by another window of the app.
        world.write("agent/.mcp.json.4243-0.tmp", "now"),
    ];
    let mine = named(&world.inventory(), Kind::Skill, "mine").id.clone();
    world.apply(&[(&mine, false)], Scope::Everywhere).unwrap();
    for path in gone {
        assert!(!path.exists(), "{}", path.display());
    }
    for path in stays {
        assert!(path.exists(), "{}", path.display());
    }
}

#[test]
fn a_read_only_file_is_not_replaced() {
    let world = switched();
    let path = world.path("agent/settings.json");
    let locked = |on: bool| {
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(on);
        std::fs::set_permissions(&path, permissions).unwrap();
    };
    locked(true);
    let inventory = world.inventory();
    let mine = named(&inventory, Kind::Skill, "mine").id.clone();
    let docs = named(&inventory, Kind::Mcp, "docs").id.clone();
    let servers = world.text("agent/mcp.json");
    let result = world.apply(&[(&docs, false), (&mine, false)], Scope::Everywhere);
    locked(false);
    assert_eq!(
        result,
        Err(Refusal::Unwritable("settings.json".into(), Cause::Denied))
    );
    assert_eq!(world.text("agent/settings.json"), USER_SETTINGS);
    assert_eq!(world.text("agent/mcp.json"), servers);
}

#[test]
fn a_package_says_which_settings_name_it() {
    let world = full_world();
    world.write("agent/extensions/hello.ts", "");
    let listed = world.write("work/listed.ts", "");
    world.write("gentle-pi/more/package.json", "{}");
    let own = world.path("gentle-pi/more").display().to_string();
    let mut settings = world.value("agent/settings.json");
    settings["packages"]
        .as_array_mut()
        .unwrap()
        .push(json!(own));
    settings["extensions"] = json!([listed.display().to_string()]);
    world.json("agent/settings.json", settings);
    world.json(
        "work/app/.pi/settings.json",
        json!({"packages": ["npm:ours"]}),
    );
    let inventory = world.inventory();
    let users = Some(world.path("agent/settings.json"));
    let projects = Some(world.path("work/app/.pi/settings.json"));
    for (name, origin, settings) in [
        ("kit", Origin::User, users.clone()),
        ("ours", Origin::Project, projects),
        ("listed", Origin::User, users.clone()),
        // Nobody wrote it down: it is in a folder Pi scans.
        ("hello", Origin::User, None),
        // Kept inside Gentle Shell's own package: it came with it.
        ("more", Origin::GentleShell, users),
        ("Gentle Shell", Origin::GentleShell, None),
        ("Gentle Shell GPUI", Origin::App, None),
    ] {
        let item = named(&inventory, Kind::Package, name);
        assert_eq!(
            (&item.origin, &item.settings),
            (&origin, &settings),
            "{name}"
        );
    }
}

#[test]
fn gentle_shells_instructions_say_where_they_come_from_and_what_was_told() {
    let world = World::new("told");
    world.write("gentle-pi/assets/orchestrator.md", "# Orchestrator");
    let id = "instructions:gentle-shell";
    let inventory = world.inventory();
    let item = inventory.items.iter().find(|item| item.id == id).unwrap();
    assert_eq!(item.path, Some(world.path("gentle-pi/assets")));
    assert_eq!(world.details(&inventory, id).text, Text::NotSeen);
    let line = |value: Value| format!("{value}\n");
    world.write(
        "agent/sessions/--elsewhere--/one.jsonl",
        &(line(json!({"type": "session", "cwd": "/elsewhere"})) + &line(prompt(&[]))),
    );
    // Another project's isn't what this one got.
    assert_eq!(world.details(&inventory, id).text, Text::NotSeen);
    world.session("mine", &[prompt(&[])]);
    let told = world.details(&inventory, id);
    assert_eq!(told.text, Text::Is("p".repeat(400)));
    assert!(!told.file, "a folder isn't opened as a file");
}

#[test]
fn the_panel_of_a_skill_has_its_file() {
    let world = World::new("file");
    let path = world.skill("home/.agents/skills/pdf", "pdf");
    let inventory = world.inventory();
    let id = named(&inventory, Kind::Skill, "pdf").id.clone();
    let details = world.details(&inventory, &id);
    // What is above goes on its own.
    assert_eq!(details.description.as_deref(), Some("What pdf does"));
    assert_eq!(
        (details.text, details.file),
        (Text::Is("Do it.\n".into()), true)
    );

    let big = details::LARGEST + 1;
    world.write(
        "home/.agents/skills/pdf/SKILL.md",
        &"a".repeat(big as usize),
    );
    let details = world.details(&inventory, &id);
    assert_eq!((details.text, details.file), (Text::TooBig(big), true));

    std::fs::remove_file(&path).unwrap();
    let details = world.details(&inventory, &id);
    assert_eq!((details.text, details.file), (Text::Missing, false));
    std::fs::create_dir(&path).unwrap();
    let details = world.details(&inventory, &id);
    assert_eq!((details.text, details.file), (Text::Missing, false));
    assert_eq!(world.details(&inventory, "gone"), Details::default());
}

/// Its file holds a user and keys, in its arguments too: none gets here.
#[test]
fn the_panel_of_a_server_holds_nothing_that_may_be_a_key() {
    let world = World::new("server").trusted();
    let entry = |command: &str| {
        json!({"command": command, "env": {"K": "s3cret"}, "args": [
            "mcp-docs", "--user", "s3cret@example.com", "--token", "s3cret", "--key=s3cret"]})
    };
    world.json(
        "agent/mcp.json",
        json!({"mcpServers": {"docs": entry("uvx"), "web": {
            "url": "https://ana:s3cret@example.com/s3cret", "headers": {"Auth": "s3cret"}}}}),
    );
    world.json(
        "work/app/.pi/mcp.json",
        json!({"mcpServers": {"own": entry("npx")}}),
    );
    let described = |name: &str, does: &str| json!({"name": name, "description": does});
    world.session(
        "one",
        &[prompt(&[
            described("read", "Reads"),
            described("mcp__docs__find", "Finds pages"),
            described("mcp__docs__get", "Gets one"),
        ])],
    );
    let inventory = world.inventory();
    let of = |name: &str| {
        let id = &named(&inventory, Kind::Mcp, name).id;
        world.details(&inventory, id)
    };
    let docs = of("docs");
    let tools = docs.tools.clone().expect("its tools");
    let tools: Vec<_> = tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.description.as_str()))
        .collect();
    assert_eq!(tools, [("find", "Finds pages"), ("get", "Gets one")]);
    assert_eq!((docs.text.clone(), docs.file), (Text::None, true));
    let program = |details: &Details| match &details.config {
        Some(Config::Program {
            command: Piece::Shown(command),
            arguments,
            ..
        }) => (command.clone(), arguments.len()),
        other => panic!("{other:?}"),
    };
    assert_eq!(program(&docs), ("uvx".into(), 4));
    // The project's, from its own file; nobody saw its tools.
    let own = of("own");
    assert_eq!(
        (program(&own), own.tools.clone()),
        (("npx".into(), 4), None)
    );
    let web = of("web");
    assert!(matches!(web.config, Some(Config::Address { .. })));
    let all = format!("{docs:?}{own:?}{web:?}{inventory:?}");
    assert!(all.contains("--token") && !all.contains("s3cret"), "{all}");
    // A file broken since says nothing.
    world.write("agent/mcp.json", "{\"mcpServers\": s3cret");
    assert_eq!(of("docs").config, None);
}

#[test]
fn the_panel_of_a_package_has_its_version_and_what_it_brings() {
    let world = full_world();
    let kit = "agent/npm/node_modules/kit";
    world.json(
        &format!("{kit}/package.json"),
        json!({"name": "kit", "version": "1.2.3",
            "pi": {"skills": ["./skills"], "extensions": ["./extensions", "./main/index.js"]}}),
    );
    world.write(&format!("{kit}/extensions/look.ts"), "");
    world.write(&format!("{kit}/main/index.js"), "");
    let inventory = world.inventory();
    let of = |name: &str| {
        let item = named(&inventory, Kind::Package, name);
        world.details(&inventory, &item.id)
    };
    assert_eq!(
        of("kit"),
        Details {
            version: Some("1.2.3".into()),
            skills: vec!["kit".into(), "unused".into()],
            extensions: vec!["look".into(), "main".into()],
            ..Default::default()
        }
    );
    assert_eq!(of("gone"), Details::default());
    let app = of("Gentle Shell GPUI");
    assert_eq!(app.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(of("Gentle Shell").skills, ["gentle-ai-pr"]);
}
