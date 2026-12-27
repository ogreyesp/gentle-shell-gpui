//! At which moments the extensions act: in the panel of what brings them, and
//! by moments with the filter "Hooks".

use gentle_core::project_inventory::hooks::{self, Acts, Extension, Unread};

use super::super::view::{Acting, Moment, moments};
use super::*;

fn extension(name: &str, events: &[&str], unread: &[Unread]) -> Extension {
    Extension {
        name: name.into(),
        hooks: hooks::Hooks {
            events: events.iter().map(|event| event.to_string()).collect(),
            unread: unread.to_vec(),
        },
    }
}

/// Gentle Shell with three extensions, a package with one, and an extension
/// that is off.
fn acting() -> Arc<Fake> {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        let named = |id: &str, name: &str, state: State| Item {
            name: name.into(),
            fixed: Some(Fixed::Kind),
            state,
            ..item(id, Kind::Package, 0)
        };
        inventory.items.extend([
            named("gentle", "Gentle Shell", State::On),
            named("hello", "hello", State::Off),
            named("plain", "docs-kit", State::On),
        ]);
    }
    let gentle = Acts {
        loaded: vec![
            extension("tower", &["session_start", "turn_end"], &[]),
            extension("history", &["session_start", "tool_call"], &[]),
            extension("pretty", &["dream"], &[Unread::Written]),
        ],
        off: vec!["music".into()],
    };
    let engram = Acts {
        loaded: vec![extension("index", &["session_start", "input"], &[])],
        off: Vec::new(),
    };
    let hello = Acts {
        loaded: Vec::new(),
        off: vec!["hello".into()],
    };
    *fake.hooks.lock().unwrap() = [("gentle", gentle), ("engram", engram), ("hello", hello)]
        .map(|(id, acts)| (id.to_string(), acts))
        .into();
    fake
}

/// What a list of the panel or of the screen says, from top to bottom.
fn told(s: &mut Screen, id: &str) -> Vec<String> {
    let tree = s.tree();
    let nodes = &tree["nodes"];
    let mut found = Vec::new();
    let mut left = vec![tree["root"].as_str().unwrap_or_default().to_string()];
    if left[0].is_empty() {
        let keys = nodes.as_object().unwrap();
        let child = |key: &String| {
            keys.values().any(|node| {
                let children = node["children"].as_array().into_iter().flatten();
                children
                    .into_iter()
                    .any(|child| child.as_str() == Some(key))
            })
        };
        left = keys.keys().filter(|key| !child(key)).cloned().collect();
    }
    while let Some(key) = left.pop() {
        let node = &nodes[&key];
        let own = node["element_id"].as_str().unwrap_or_default();
        if own.contains(id) {
            let label = node["aria"]["label"].as_str().unwrap_or_default();
            found.push(label.to_string());
        }
        let children = node["children"].as_array().into_iter().flatten();
        let children: Vec<String> = children
            .filter_map(|child| child.as_str().map(str::to_string))
            .collect();
        left.extend(children.into_iter().rev());
    }
    found
}

fn press(s: &mut Screen, keys: &'static str) {
    s.cx.simulate_keystrokes(keys);
    s.settle();
}

const NOTE: &str = "Los momentos se leen del código, sin ejecutarlo: en algunos puede que no \
                    haga nada.";
const WRITTEN: &str = "No se sabe si actúa en más momentos: su código los pide de una forma que \
                       no se puede leer.";

#[test]
fn every_moment_of_pi_has_its_words() {
    let catalogs = [
        include_str!("../../../../../core/locales/en.json"),
        include_str!("../../../../../core/locales/es.json"),
    ];
    for catalog in catalogs {
        let texts: HashMap<String, String> = serde_json::from_str(catalog).unwrap();
        let mut said: Vec<&String> = hooks::EVENTS
            .iter()
            .map(|event| &texts[&format!("project.moment.{event}")])
            .collect();
        said.sort_unstable();
        said.dedup();
        assert_eq!(said.len(), hooks::EVENTS.len(), "each one its own");
        let moments = texts
            .keys()
            .filter(|key| key.starts_with("project.moment."));
        assert_eq!(moments.count(), hooks::EVENTS.len());
    }
}

#[test]
fn each_moment_has_what_acts_then() {
    let fake = acting();
    let inventory = fake.inventory.lock().unwrap().clone().unwrap();
    let hooks = fake.hooks.lock().unwrap();
    let all = |query: &str| -> Vec<(String, String)> {
        let found = moments(&inventory, &hooks, query, |moment| match moment {
            Moment::Event(event) if event == "input" => "Cuando escribes".into(),
            _ => String::new(),
        });
        let one = |acting: &Acting| match acting.extensions.is_empty() {
            true => acting.id.clone(),
            false => format!("{}[{}]", acting.id, acting.extensions.join(" ")),
        };
        found
            .iter()
            .map(|(moment, all)| {
                let moment = match moment {
                    Moment::Event(event) => event.clone(),
                    Moment::Unknown(why) => format!("{why:?}"),
                };
                (moment, all.iter().map(one).collect::<Vec<_>>().join(" "))
            })
            .collect()
    };
    let told = |all: &[(&str, &str)]| -> Vec<(String, String)> {
        let own = |(moment, acts): &(&str, &str)| (moment.to_string(), acts.to_string());
        all.iter().map(own).collect()
    };
    let start = ("session_start", "engram gentle[tower history]");
    let (input, call) = (("input", "engram"), ("tool_call", "gentle[history]"));
    let (end, dream) = (("turn_end", "gentle[tower]"), ("dream", "gentle[pretty]"));
    let written = ("Written", "gentle[pretty]");
    assert_eq!(all(""), told(&[start, input, call, end, dream, written]));
    // By what acts, by one of its extensions, and by the moment.
    let gentle = ("session_start", "gentle[tower history]");
    assert_eq!(all("gentle"), told(&[gentle, call, end, dream, written]));
    assert_eq!(all(" TOWER"), told(&[gentle, end]));
    assert_eq!(all("cuando"), told(&[input]));
    assert_eq!(all("session_"), told(&[start]));
    assert_eq!(all("nothing"), told(&[]));
}

#[gpui_kit::test]
fn a_panel_says_when_it_acts(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    s.click("project-name-engram");
    assert_eq!(
        told(&mut s, "project-acts-"),
        [
            "Al empezar una conversación (session_start)",
            "Cuando escribes un mensaje (input)",
        ]
    );
    assert_eq!(s.says("project-details-acts-note"), NOTE);
    assert!(!s.shows("project-details-acts-off"));
    // One with several says which.
    s.click("project-name-gentle");
    assert_eq!(
        told(&mut s, "project-acts-"),
        [
            "Al empezar una conversación (session_start): tower, history",
            "Antes de usar una herramienta (tool_call): history",
            "Al terminar cada turno (turn_end): tower",
            "dream: pretty",
            &format!("{WRITTEN}: pretty"),
        ]
    );
    assert_eq!(
        s.says("project-details-acts-off"),
        "La configuración apaga estas, así que no actúan: music"
    );
    // Off, it says so and nothing else; without extensions, nothing.
    s.click("project-name-hello");
    assert_eq!(told(&mut s, "project-acts-"), [""; 0]);
    let off = "Está apagada, así que no actúa.";
    assert_eq!(s.says("project-details-acts-off"), off);
    assert!(!s.shows("project-details-acts-note"));
    for other in [
        "project-name-plain",
        "project-name-docs",
        "project-name-shell",
    ] {
        s.click(other);
        assert!(s.shows("project-details"));
        assert!(s.nodes("project-details-acts").is_empty(), "{other}");
    }
}

#[gpui_kit::test]
fn what_isnt_known_says_why(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    s.click("project-name-engram");
    for (why, said) in [
        (
            Unread::Written,
            "su código los pide de una forma que no se puede leer.",
        ),
        (
            Unread::Elsewhere,
            "eso lo deja a código que está fuera de su carpeta.",
        ),
        (Unread::Minified, "su código está compilado o minificado."),
        (
            Unread::TooLarge,
            "su código es muy grande para leerlo aquí.",
        ),
        (
            Unread::Unreadable,
            "falta uno de sus archivos o no se puede leer.",
        ),
    ] {
        let acts = Acts {
            loaded: vec![extension("index", &[], &[why])],
            off: Vec::new(),
        };
        s.fake.hooks.lock().unwrap().insert("engram".into(), acts);
        s.click("project-refresh");
        let said = format!("No se sabe si actúa en más momentos: {said}");
        assert_eq!(told(&mut s, "project-acts-"), [said]);
    }
    let nothing = Acts {
        loaded: vec![extension("index", &[], &[])],
        off: Vec::new(),
    };
    s.fake
        .hooks
        .lock()
        .unwrap()
        .insert("engram".into(), nothing);
    s.click("project-refresh");
    assert_eq!(told(&mut s, "project-acts-"), [""; 0]);
    let none = "Su código no pide actuar en ningún momento.";
    assert_eq!(s.says("project-details-acts-none"), none);
}

#[gpui_kit::test]
fn the_filter_shows_the_moments_in_their_order(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    let total = s.says("project-context");
    // What isn't known is no moment; the rest count as before.
    for (filter, said) in [
        ("project.filter.all", "Todo 12"),
        ("project.filter.skills", "Skills 6"),
        ("project.filter.mcp", "MCP 1"),
        ("project.filter.packages", "Paquetes 4"),
        ("project.filter.hooks", "Hooks 5"),
        ("project.kind.instructions", "Instrucciones 1"),
        ("project.filter.twins", "Repetidas 2"),
    ] {
        assert_eq!(s.says(filter), said);
    }
    s.click("project.filter.hooks");
    assert!(s.shows("project-moments") && !s.shows("project-list"));
    assert_eq!(
        told(&mut s, "project-moment-"),
        [
            "Al empezar una conversación (session_start)",
            "Cuando escribes un mensaje (input)",
            "Antes de usar una herramienta (tool_call)",
            "Al terminar cada turno (turn_end)",
            "dream",
            WRITTEN,
        ]
    );
    assert_eq!(
        told(&mut s, "project-row-"),
        [
            "engram",
            "Gentle Shell: tower, history",
            "engram",
            "Gentle Shell: history",
            "Gentle Shell: tower",
            "Gentle Shell: pretty",
            "Gentle Shell: pretty",
        ]
    );
    assert_eq!(s.says("project-hooks-note"), NOTE);
    assert_eq!(s.says("project-context"), total);
    s.click("project.filter.all");
    assert!(s.shows("project-list") && !s.shows("project-moments"));
    assert!(!s.shows("project-hooks-note"));
    assert_eq!(s.rows().len(), 9);
}

#[gpui_kit::test]
fn the_moments_are_searched_as_the_rest(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    s.click("project.filter.hooks");
    s.click("project-search");
    s.cx.simulate_input("herramienta");
    let moment = ["Antes de usar una herramienta (tool_call)"];
    assert_eq!(told(&mut s, "project-moment-"), moment);
    assert_eq!(s.says("project.filter.hooks"), "Hooks 5", "counts stay");
    s.cx.simulate_input("zzz");
    assert!(s.shows("project-empty") && !s.shows("project-moments"));
}

#[gpui_kit::test]
fn a_name_under_a_moment_opens_its_panel(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    s.click("project.filter.hooks");
    let named = |s: &mut Screen| s.says("Name(\"project-details\")");
    s.click("project-name-tool_call-gentle");
    assert_eq!(named(&mut s), "Gentle Shell");
    assert!(s.shows("project-moments"));
    s.click("project-name-input-engram");
    assert_eq!(named(&mut s), "engram");
    // It is one panel, whichever moment it is opened from.
    s.click("project-name-session_start-engram");
    assert!(!s.shows("project-details"));

    // With the keyboard, and back to the name it was on.
    for width in [1100., 480.] {
        s.width(width);
        let name = "Name(\"project-name-input-engram\")";
        s.click("project.filter.hooks");
        for _ in 0..60 {
            if s.focused() == name {
                break;
            }
            press(&mut s, "tab");
        }
        assert_eq!(s.focused(), name, "{width}");
        let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
        s.cx.simulate_keystrokes("enter");
        s.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
        assert!(s.shows("project-details"), "{width}");
        press(&mut s, "escape");
        assert!(!s.shows("project-details"));
        assert_eq!(s.focused(), name, "{width}");
    }
}

/// Every name and every line inside, narrow and wide, also with the panel.
#[gpui_kit::test]
fn the_moments_fit_at_every_width_and_size(cx: &mut TestAppContext) {
    let fake = acting();
    let names: Vec<String> = (0..30).map(|at| format!("gentle-extension-{at}")).collect();
    let many = names.iter();
    let many = many.map(|name| {
        extension(
            name,
            &["session_start", "a_very_long_name_of_an_event"],
            &[],
        )
    });
    let acts = Acts {
        loaded: many.collect(),
        off: Vec::new(),
    };
    fake.hooks.lock().unwrap().insert("gentle".into(), acts);
    let mut s = screen_with(fake, cx);
    s.click("project.filter.hooks");
    for size in [80, 100, 150] {
        s.cx.update(|_, cx| crate::shared::themes::set_interface_size(size, cx));
        for width in [1400., 1100., 800., 480.] {
            s.width(width);
            let at = format!("{size} % {width}");
            let inside = |s: &mut Screen, id: &'static str| {
                let bounds =
                    s.cx.debug_bounds(id)
                        .unwrap_or_else(|| panic!("{at}: {id}"));
                let fits = bounds.left() >= px(0.) && bounds.right() <= px(width);
                assert!(fits, "{at}: {id} {bounds:?}");
                bounds
            };
            let list = inside(&mut s, "project-moments");
            for id in [
                "project.filter.hooks",
                "project-search",
                "project-moment-session_start",
                "project-moment-a_very_long_name_of_an_event",
                "project-row-session_start-gentle",
                "project-name-session_start-gentle",
                "project-name-input-engram",
                "project-hooks-note",
            ] {
                let bounds = inside(&mut s, id);
                assert!(
                    id.contains("filter") || bounds.right() <= list.right(),
                    "{at}: {id}"
                );
            }
            // What is under a moment pushes the next one down.
            let row = inside(&mut s, "project-row-session_start-gentle");
            let next = inside(&mut s, "project-moment-input");
            assert!(row.bottom() <= next.top(), "{at}: {row:?} {next:?}");
            // Its thirty names go on in more lines, none cut.
            let lines = row.size.height / px(18. * size as f32 / 100.);
            assert!(lines > 3_900. * size as f32 / 100. / width, "{at}: {row:?}");

            s.click("project-name-session_start-gentle");
            let panel = inside(&mut s, "project-details");
            let note = inside(&mut s, "project-details-acts-note");
            assert!(
                note.left() >= panel.left() && note.right() <= panel.right(),
                "{at}"
            );
            if let Some(list) = s.cx.debug_bounds("project-moments") {
                assert!(list.right() <= panel.left(), "{at}: {list:?} {panel:?}");
            }
            press(&mut s, "escape");
        }
    }
}

/// The list doesn't wait for them, and they don't wait for the uses.
#[gpui_kit::test]
fn the_moments_come_after_the_list(cx: &mut TestAppContext) {
    let mut s = screen_with(acting(), cx);
    let files = acting().files();
    let view =
        s.cx.update(|_, cx| cx.new(|cx| ProjectView::with_files("/p".into(), files, cx)));
    let mut seen = Vec::new();
    loop {
        let now = view.read_with(&s.cx, |view, _| {
            let uses = view.uses_of("docs").is_some();
            (view.listed(), view.known_moments(), uses)
        });
        if seen.last() != Some(&now) {
            seen.push(now);
        }
        if !s.cx.executor().tick() {
            break;
        }
    }
    let expected = [
        (0, None, false),
        (12, None, false),
        (12, Some(5), false),
        (12, Some(5), true),
    ];
    assert_eq!(seen, expected);
}
