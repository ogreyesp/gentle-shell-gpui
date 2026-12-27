//! Which extensions are read for the moments they act at, and which aren't.

use std::collections::HashMap;

use gentle_core::project_inventory::hooks::{Acts, Extension, Hooks, Unread};

use super::super::hooks::{self, LARGEST};
use super::*;

const ACTS: &str = r#"export default function (pi) { pi.on("EVENT", () => {}); }"#;

impl World {
    /// An extension at `path` that acts at `event`.
    fn extension(&self, path: &str, event: &str) -> PathBuf {
        self.write(path, &ACTS.replace("EVENT", event))
    }

    /// Those of each item, by its name.
    fn hooks(&self, app: &[PathBuf]) -> HashMap<String, Acts> {
        let inventory = self.inventory();
        let mut acts = hooks::hooks(&self.place(), &inventory, app);
        let items = of_kind(&inventory, Kind::Package).into_iter();
        let named = items.filter_map(|item| Some((item.name.clone(), acts.remove(&item.id)?)));
        let named = named.collect();
        assert!(acts.is_empty(), "of no package: {acts:?}");
        named
    }
}

fn acts(loaded: &[(&str, &str)], off: &[&str]) -> Acts {
    let one = |(name, event): &(&str, &str)| Extension {
        name: name.to_string(),
        hooks: Hooks {
            events: vec![event.to_string()],
            unread: Vec::new(),
        },
    };
    Acts {
        loaded: loaded.iter().map(one).collect(),
        off: off.iter().map(|name| name.to_string()).collect(),
    }
}

#[test]
fn every_extension_pi_loads_says_when_it_acts() {
    let world = World::new("hooks").trusted();
    world.json(
        "gentle-pi/package.json",
        json!({"pi": {"extensions": ["./extensions"]}}),
    );
    world.write(
        "gentle-pi/extensions/tower.ts",
        "import { tower } from \"../lib/tower.ts\"; export default tower;",
    );
    world.write(
        "gentle-pi/lib/tower.ts",
        r#"export const tower = (api) => api.on("turn_end", () => {});"#,
    );
    world.extension("gentle-pi/extensions/history/index.ts", "input");
    world.write("gentle-pi/extensions/history/list.ts", "never()");
    // One that says nothing of its own folders, and one that isn't there.
    world.extension("agent/npm/node_modules/kit/extensions/look.ts", "input");
    world.extension("agent/npm/node_modules/kit/other.ts", "context");
    world.skill("agent/npm/node_modules/docs/skills/docs", "docs");
    world.extension("work/one.ts", "tool_call");
    world.json(
        "agent/settings.json",
        json!({"packages": ["npm:kit", "npm:docs", "npm:gone", "../work/one.ts"]}),
    );
    world.extension("agent/extensions/hello.ts", "session_start");
    world.json(
        "work/app/.pi/extensions/tool/package.json",
        json!({"pi": {"extensions": ["src/main.ts"]}}),
    );
    world.write(
        "work/app/.pi/extensions/tool/src/main.ts",
        "import run from \"../run\"; export default run;",
    );
    world.extension("work/app/.pi/extensions/tool/run.js", "agent_end");
    let app = [
        world.extension("data/extensions/gentle-ui.ts", "before_agent_start"),
        world.extension("data/extensions/gentle-skills.ts", "session_start"),
    ];
    let expected = [
        (
            "Gentle Shell",
            acts(&[("history", "input"), ("tower", "turn_end")], &[]),
        ),
        (
            "Gentle Shell GPUI",
            acts(
                &[
                    ("gentle-ui", "before_agent_start"),
                    ("gentle-skills", "session_start"),
                ],
                &[],
            ),
        ),
        ("kit", acts(&[("look", "input")], &[])),
        ("one.ts", acts(&[("one", "tool_call")], &[])),
        ("hello", acts(&[("hello", "session_start")], &[])),
        ("main", acts(&[("main", "agent_end")], &[])),
    ];
    let expected = expected.map(|(name, acts)| (name.to_string(), acts));
    assert_eq!(world.hooks(&app), HashMap::from(expected));
}

#[test]
fn an_extension_the_settings_leave_out_isnt_read() {
    let world = World::new("hooks-off").trusted();
    for name in ["one", "two", "three"] {
        world.extension(
            &format!("agent/npm/node_modules/kit/extensions/{name}.ts"),
            "input",
        );
        world.extension(
            &format!("agent/npm/node_modules/none/extensions/{name}.ts"),
            "input",
        );
    }
    world.extension("agent/extensions/off.ts", "input");
    let entry = json!({"source": "npm:kit", "extensions": ["!**/three.ts"]});
    world.json(
        "agent/settings.json",
        json!({
            "packages": [entry, {"source": "npm:none", "extensions": []}],
            "extensions": ["-extensions/off.ts"],
        }),
    );
    let found = world.hooks(&[]);
    // By name, as they are found.
    let kit = acts(&[("one", "input"), ("two", "input")], &["three"]);
    assert_eq!(found["kit"], kit);
    assert_eq!(found["none"], acts(&[], &["one", "three", "two"]));
    assert_eq!(found["off"], acts(&[], &["off"]));

    // The project has the last word on one of the user's.
    let entry = json!({"source": "npm:kit", "autoload": false,
        "extensions": ["+extensions/three.ts", "-extensions/one.ts"]});
    world.json("work/app/.pi/settings.json", json!({"packages": [entry]}));
    let kit = acts(&[("three", "input"), ("two", "input")], &["one"]);
    assert_eq!(world.hooks(&[])["kit"], kit);
}

#[test]
fn what_an_untrusted_project_keeps_isnt_read() {
    let world = World::new("hooks-untrusted");
    world.extension("work/app/.pi/extensions/tool.ts", "input");
    assert_eq!(world.hooks(&[])["tool"], acts(&[], &["tool"]));
}

#[test]
fn a_file_that_cant_be_read_says_why() {
    let world = World::new("hooks-unread");
    let padding = " ".repeat(LARGEST as usize);
    world.write("agent/extensions/big.ts", &format!("{ACTS}{padding}"));
    std::fs::write(world.path("agent/extensions/other.ts"), [0xff, 0xfe, 0x00]).unwrap();
    let found = world.hooks(&[]);
    let why = |name: &str| found[name].loaded[0].hooks.clone();
    for (name, unread) in [("big", Unread::TooLarge), ("other", Unread::Unreadable)] {
        let unread = vec![unread];
        let expected = Hooks {
            events: Vec::new(),
            unread,
        };
        assert_eq!(why(name), expected, "{name}");
    }
}

/// A link inside the folder that leads out of it isn't followed.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_folder_isnt_followed() {
    let world = World::new("hooks-link");
    world.write(
        "agent/npm/node_modules/kit/extensions/kit.ts",
        "import { run } from \"../lib/run.ts\"; export default (pi) => run(pi);",
    );
    let outside = world.write(
        "home/run.ts",
        r#"export const run = (pi) => pi.on("input", f);"#,
    );
    std::fs::create_dir_all(world.path("agent/npm/node_modules/kit/lib")).unwrap();
    std::os::unix::fs::symlink(
        &outside,
        world.path("agent/npm/node_modules/kit/lib/run.ts"),
    )
    .unwrap();
    world.json("agent/settings.json", json!({"packages": ["npm:kit"]}));
    let hooks = &world.hooks(&[])["kit"].loaded[0].hooks;
    assert_eq!(
        (&hooks.events, &hooks.unread),
        (&vec![], &vec![Unread::Elsewhere])
    );
}

/// The app's own say what their code does, and all of it.
#[test]
fn the_apps_own_extensions_are_read_whole() {
    let read = |text: &str| gentle_core::project_inventory::hooks::hooks(text);
    for (text, events) in [
        (
            include_str!("../../../genui/gentle-ui.ts"),
            vec!["session_start", "before_agent_start", "session_tree"],
        ),
        (
            include_str!("../../../canvas/gentle-canvas.ts"),
            vec!["before_agent_start"],
        ),
        (
            include_str!("../../skills_off/gentle-skills.ts"),
            vec!["session_start", "before_agent_start", "context_with_system"],
        ),
        (include_str!("../../../browser/gentle-browser.ts"), vec![]),
        (include_str!("../../../screen/gentle-screen.ts"), vec![]),
    ] {
        let expected = Hooks {
            events: events.into_iter().map(Into::into).collect(),
            unread: Vec::new(),
        };
        assert_eq!(read(text), expected);
    }
}
