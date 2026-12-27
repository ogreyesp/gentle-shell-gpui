//! The path copied from a row, and the panel of one item: what it says, where
//! it goes at each width, and that the list stays as it was.

use gentle_core::project_inventory::config::config;
use gentle_core::project_inventory::conversation::Tool;

use super::*;

const PATH: &str = "/skills/docs/SKILL.md";

fn copied(s: &mut Screen) -> Option<String> {
    s.cx.read_from_clipboard()?.text()
}

/// Which of the panel's facts are there and what each says.
fn fact(s: &mut Screen, name: &str) -> String {
    s.says(&format!("project-fact-{name}"))
}

/// What the node of exactly `id` is called.
fn called(s: &mut Screen, id: &str) -> String {
    let nodes = s.nodes(id);
    let id = format!("Name(\"{id}\")");
    let own = nodes.iter().find(|node| node["element_id"] == id.as_str());
    let label = own.and_then(|node| node["aria"]["label"].as_str());
    label.unwrap_or_default().to_string()
}

/// Whether exactly `id` has the keyboard.
fn at(s: &mut Screen, id: &str) -> bool {
    s.focused() == format!("Name(\"{id}\")")
}

fn press(s: &mut Screen, keys: &'static str) {
    s.cx.simulate_keystrokes(keys);
    s.settle();
}

/// Press and let go of `key`, which is what clicks.
fn activate(s: &mut Screen, key: &'static str) {
    let keystroke = gpui_kit::Keystroke::parse(key).unwrap();
    s.cx.simulate_keystrokes(key);
    s.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    s.settle();
}

/// Tab until `id` has the keyboard.
fn tab_to(s: &mut Screen, id: &str) {
    for _ in 0..60 {
        if at(s, id) {
            return;
        }
        press(s, "tab");
    }
    panic!("Tab never gets to {id}");
}

#[gpui_kit::test]
fn the_path_is_copied_from_its_row_and_nothing_else_happens(cx: &mut TestAppContext) {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        inventory
            .items
            .iter_mut()
            .find(|it| it.id == "engram")
            .unwrap()
            .path = None;
    }
    let mut s = screen_with(fake, cx);
    assert_eq!(s.says("project-copy-docs"), "Copiar ruta: docs");
    s.click("project-copy-docs");
    assert_eq!(copied(&mut s).as_deref(), Some(PATH));
    let told = s.cx.update(|window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.notifications(cx).len()
    });
    assert_eq!(told, 1, "it says so");
    assert!(!s.shows("project-footer") && !s.shows("project-details"));
    assert!(!s.shows("project-copy-engram"), "it has none");
    // Off, or in a narrow pane, it is there too.
    assert!(s.shows("project-copy-zeta"));
    s.width(480.);
    assert!(s.shows("project-copy-docs"));
}

#[gpui_kit::test]
fn the_keyboard_opens_the_panel_copies_and_comes_back(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    tab_to(&mut s, "project-name-docs");
    press(&mut s, "tab");
    assert!(at(&mut s, "project-copy-docs"));
    activate(&mut s, "enter");
    assert_eq!(copied(&mut s).as_deref(), Some(PATH));
    assert!(!s.shows("project-details"));
    press(&mut s, "shift-tab");
    activate(&mut s, "space");
    assert!(s.shows("project-details"));
    assert!(at(&mut s, "project-details"));
    press(&mut s, "escape");
    assert!(!s.shows("project-details"));
    assert!(at(&mut s, "project-name-docs"));
    // The same over the list, which wasn't drawn meanwhile.
    s.width(480.);
    activate(&mut s, "enter");
    assert!(s.shows("project-details") && !s.shows("project-list"));
    press(&mut s, "escape");
    assert!(at(&mut s, "project-name-docs"));
}

#[gpui_kit::test]
fn a_name_opens_what_is_known_of_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-name-docs");
    assert_eq!(called(&mut s, "project-details"), "docs");
    for (name, said) in [
        ("kind", "Tipo: Skill"),
        ("origin", "De dónde viene: Tuya"),
        ("state", "Estado: encendida"),
        ("always", "Siempre: 365 tokens"),
        ("on-use", "Al usarla: +310 tokens"),
        ("uses", "Usos: 3"),
        ("path", "Ruta: /skills/docs/SKILL.md"),
    ] {
        assert_eq!(fact(&mut s, name), said);
    }
    assert!(s.shows("project-details-text"));
    assert!(!s.shows("project-details-elsewhere"));
    assert!(!s.shows("project-footer"), "no switch moved");
    s.click("project-details-copy");
    assert_eq!(copied(&mut s).as_deref(), Some(PATH));
    s.click("project-details-open");
    let asked = s.asked.lock().unwrap().clone();
    assert_eq!(asked, [ProjectEvent::Open(PATH.into())]);
    // Another name shows that one instead; the same one closes it.
    s.click("project-name-confluence");
    assert_eq!(called(&mut s, "project-details"), "confluence");
    s.click("project-name-confluence");
    assert!(!s.shows("project-details"));
}

/// The panel follows the switch: off, it says what it would take.
#[gpui_kit::test]
fn a_skill_off_says_so_and_who_may_still_list_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-name-docs");
    s.click("project-switch-docs");
    assert_eq!(fact(&mut s, "state"), "Estado: apagada");
    assert_eq!(
        fact(&mut s, "always"),
        "Siempre: 0 tokens (365 si se enciende)"
    );
    assert_eq!(
        s.says("project-details-elsewhere"),
        "Las sesiones que abras fuera de esta app, en una terminal, todavía pueden listarla."
    );
    s.click("project-switch-docs");
    assert!(!s.shows("project-details-elsewhere"));
    // Why it isn't loaded, or can't be turned off.
    s.click("project-name-covered");
    assert_eq!(
        fact(&mut s, "state"),
        "Estado: tapada. Se carga otra del mismo nombre: /other/covered/SKILL.md"
    );
    s.click("project-name-engram");
    assert_eq!(
        fact(&mut s, "state"),
        "Estado: Encendido. Todavía no se puede apagar desde aquí"
    );
    assert!(!s.shows("project-details-elsewhere"));
}

fn server(entry: serde_json::Value, tools: Option<Vec<Tool>>) -> Arc<Fake> {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        let server = inventory.items.iter_mut().find(|it| it.id == "confluence");
        server.unwrap().path = Some("/h/mcp.json".into());
    }
    let details = Details {
        file: true,
        config: config(&entry),
        tools,
        ..Default::default()
    };
    let known = &fake.details;
    known.lock().unwrap().insert("confluence".into(), details);
    fake
}

/// What a key may be is said to be hidden, and is nowhere.
#[gpui_kit::test]
fn a_server_shows_its_configuration_without_its_keys(cx: &mut TestAppContext) {
    let entry = serde_json::json!({
        "command": "uvx", "env": {"API_KEY": "s3cret"},
        "args": ["mcp-atlassian", "--url", "https://acme.example.net", "--user", "s3cret",
            "--token", "s3cret", "--read-only"],
    });
    let tool = |name: &str, does: &str| Tool {
        name: name.into(),
        description: does.into(),
    };
    let tools = vec![tool("search", "Finds pages"), tool("get", "Gets one page")];
    let mut s = screen_with(server(entry, Some(tools)), cx);
    s.click("project-name-confluence");
    assert_eq!(fact(&mut s, "state"), "Estado: Conectado");
    assert_eq!(fact(&mut s, "path"), "Ruta: /h/mcp.json");
    for (name, said) in [
        ("program", "Programa: uvx"),
        (
            "arguments",
            "Argumentos: mcp-atlassian, --url https://acme.example.net, --user oculto, \
             --token oculto, --read-only",
        ),
        ("variables", "Variables: API_KEY oculto"),
    ] {
        assert_eq!(fact(&mut s, name), said);
    }
    assert_eq!(
        s.says("project-details-hidden"),
        "Lo que puede ser una clave o un usuario no se muestra. \
         Para verlo o cambiarlo, abre el archivo."
    );
    let tree = s.tree().to_string();
    assert!(!tree.contains("s3cret"));
    s.click("project-details-copy");
    assert_eq!(copied(&mut s).as_deref(), Some("/h/mcp.json"));
    assert!(s.shows("project-details-open") && !s.shows("project-details-text"));

    // Its tools, narrowed by their name or by what they do.
    let listed = |s: &mut Screen| {
        let nodes = s.nodes("project-tool-");
        let mut names: Vec<String> = nodes
            .iter()
            .filter_map(|node| node["aria"]["label"].as_str().map(str::to_string))
            .collect();
        names.sort();
        names
    };
    assert_eq!(s.says("project-details-tools"), "Herramientas (2)");
    assert_eq!(
        listed(&mut s),
        ["get: Gets one page", "search: Finds pages"]
    );
    s.click("project-details-search");
    s.cx.simulate_input("FINDS");
    assert_eq!(listed(&mut s), ["search: Finds pages"]);
    s.cx.simulate_input("zz");
    assert_eq!(listed(&mut s), [""; 0]);
    assert_eq!(
        s.says("project-tools-none"),
        "Ninguna herramienta dice «FINDSzz»."
    );
    assert_eq!(s.rows().len(), 9, "the list's own search is another one");
}

#[gpui_kit::test]
fn a_server_by_its_address_with_no_tools_known_says_so(cx: &mut TestAppContext) {
    let entry = serde_json::json!({"url": "https://ana:s3cret@example.com/s3cret"});
    let mut s = screen_with(server(entry, None), cx);
    s.click("project-name-confluence");
    assert_eq!(fact(&mut s, "address"), "Dirección: https://example.com");
    assert_eq!(fact(&mut s, "headers"), "Cabeceras: Ninguna");
    assert_eq!(
        s.says("project-tools-none"),
        "Todavía no se sabe cuáles tiene: ninguna conversación guardada de este proyecto las tuvo."
    );
    assert!(!s.shows("project-details-search"));
}

#[gpui_kit::test]
fn a_skill_says_when_it_is_used(cx: &mut TestAppContext) {
    let fake = Fake::new();
    if let Some(docs) = fake.details.lock().unwrap().get_mut("docs") {
        docs.description = Some("Writes them".into());
    }
    let mut s = screen_with(fake, cx);
    s.click("project-name-docs");
    assert_eq!(
        s.says("project-details-when"),
        "Cuándo la usa el agente: Writes them"
    );
    assert!(s.shows("project-details-text"));
}

/// The same switch as its row: one change waits, from either.
#[gpui_kit::test]
fn the_panels_switch_is_the_rows(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-name-docs");
    let on = |s: &mut Screen| {
        ["project-switch-docs", "project-details-switch"].map(|id| {
            let nodes = s.nodes(id);
            let switch = nodes.iter().find(|node| node["aria"]["role"] == "Switch");
            switch.expect(id)["aria"]["toggled"] == "True"
        })
    };
    assert_eq!(on(&mut s), [true, true]);
    s.click("project-details-switch");
    assert_eq!(on(&mut s), [false, false]);
    assert_eq!(
        s.says("project-footer"),
        "1 cambio · libera 365 tokens en cada conversación"
    );
    s.click("project-switch-docs");
    assert_eq!(on(&mut s), [true, true]);
    assert!(!s.shows("project-footer") && s.shows("project-details"));
    // Over the list too, and "fixed" where its row says so.
    s.width(480.);
    s.click("project-details-switch");
    assert!(s.shows("project-footer"));
    s.width(1100.);
    s.click("project-name-engram");
    assert!(!s.shows("project-details-switch") && s.shows("project-details-fixed"));
}

#[gpui_kit::test]
fn a_package_says_its_version_and_what_it_brings(cx: &mut TestAppContext) {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        let engram = inventory.items.iter_mut().find(|it| it.id == "engram");
        let engram = engram.unwrap();
        engram.settings = Some("/h/settings.json".into());
        engram.brings.tools = Some(12);
    }
    let details = Details {
        version: Some("1.2.3".into()),
        skills: vec!["one".into(), "two".into()],
        extensions: vec!["look".into()],
        ..Default::default()
    };
    fake.details
        .lock()
        .unwrap()
        .insert("engram".into(), details);
    let mut s = screen_with(fake, cx);
    s.click("project-name-engram");
    for (name, said) in [
        (
            "origin",
            "De dónde viene: Instalado en Gentle Shell. Está en la lista de /h/settings.json",
        ),
        ("version", "Versión: 1.2.3"),
        ("tools", "Herramientas: 12"),
        ("skills", "Skills: one, two"),
        ("extensions", "Extensiones: look"),
    ] {
        assert_eq!(fact(&mut s, name), said);
    }
    assert!(!s.shows("project-details-open"), "a folder");
}

/// Who put a package there is said only as far as it is known.
#[gpui_kit::test]
fn a_package_is_never_said_to_be_yours(cx: &mut TestAppContext) {
    let package = |id: &str, origin| Item {
        origin,
        ..item(id, Kind::Package, 1)
    };
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        inventory.items = vec![
            package("installed", Origin::User),
            package("shells", Origin::GentleShell),
            package("app", Origin::App),
            package("projects", Origin::Project),
        ];
    }
    let mut s = screen_with(fake, cx);
    for (name, said) in [
        ("project-name-installed", "Instalado en Gentle Shell"),
        ("project-name-shells", "Gentle Shell"),
        ("project-name-app", "Esta app"),
        ("project-name-projects", "Del proyecto"),
    ] {
        s.click(name);
        assert_eq!(fact(&mut s, "origin"), format!("De dónde viene: {said}"));
    }
}

#[gpui_kit::test]
fn gentle_shells_instructions_say_how_they_are_made(cx: &mut TestAppContext) {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        let shell = inventory.items.iter_mut().find(|it| it.id == "shell");
        shell.unwrap().path = Some("/v/gentle-pi/assets".into());
    }
    let details = Details {
        text: Text::Is("# Told".into()),
        ..Default::default()
    };
    fake.details.lock().unwrap().insert("shell".into(), details);
    let mut s = screen_with(fake, cx);
    let how = "Gentle Shell las arma al iniciar, con varias piezas de esta carpeta: \
               /v/gentle-pi/assets";
    s.click("project-name-shell");
    assert_eq!(
        called(&mut s, "project-details"),
        "Instrucciones de Gentle Shell"
    );
    assert_eq!(s.says("project-details-made"), how);
    assert_eq!(
        s.says("project-details-title"),
        "Lo que recibió la última conversación guardada de este proyecto"
    );
    assert!(s.shows("project-details-text") && s.shows("project-details-copy"));
    let missing = Details {
        text: Text::NotSeen,
        ..Default::default()
    };
    s.fake
        .details
        .lock()
        .unwrap()
        .insert("shell".into(), missing);
    s.click("project-refresh");
    assert!(!s.shows("project-details-text"));
    assert_eq!(
        s.says("project-details-none"),
        "Ninguna conversación guardada de este proyecto las tiene todavía."
    );
}

#[gpui_kit::test]
fn a_file_that_cant_be_shown_says_why(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    for (text, said) in [
        (Text::Missing, "El archivo no está: se movió o se borró."),
        (
            Text::TooBig(3 * 1024 * 1024),
            "El archivo es muy grande para verlo aquí (3.0 MB). Ábrelo para leerlo.",
        ),
        (
            Text::Unreadable(Cause::Denied),
            "No se pudo leer el archivo: falta permiso.",
        ),
    ] {
        let details = Details {
            text,
            ..Default::default()
        };
        s.fake
            .details
            .lock()
            .unwrap()
            .insert("docs".into(), details);
        s.click("project-name-docs");
        assert_eq!(s.says("project-details-none"), said);
        assert!(!s.shows("project-details-text"));
        s.click("project-details-close");
    }
}

/// Beside the list where both fit, else over it with a way back; every
/// control inside at each width and size.
#[gpui_kit::test]
fn the_panel_goes_beside_the_list_or_over_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-name-docs");
    for (size, width, beside) in [
        (100, 1400., true),
        (100, 1100., true),
        (100, 900., true),
        (100, 860., false),
        (100, 800., false),
        (100, 480., false),
        (80, 1400., true),
        (80, 1100., true),
        (80, 800., true),
        (80, 480., false),
        (150, 1400., true),
        (150, 1100., false),
        (150, 800., false),
        (150, 480., false),
    ] {
        s.cx.update(|_, cx| crate::shared::themes::set_interface_size(size, cx));
        s.width(width);
        let at = format!("{size} % {width}");
        assert_eq!(s.shows("project-list"), beside, "{at}");
        assert_eq!(s.shows("project-details-back"), !beside, "{at}");
        let panel = s.cx.debug_bounds("project-details").expect("the panel");
        if beside {
            let list = s.cx.debug_bounds("project-list").unwrap();
            assert!(list.right() <= panel.left(), "{at}: {list:?} {panel:?}");
            let switch = s.cx.debug_bounds("project-switch-docs").unwrap();
            assert!(switch.right() <= panel.left(), "{at}");
        }
        for control in [
            "project-details",
            "project-details-close",
            "project-details-switch",
            "project-details-copy",
            "project-details-open",
            "project-details-text",
            "project-to-window",
        ] {
            let bounds = s.cx.debug_bounds(control).expect(control);
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{at}: {control} {bounds:?}"
            );
        }
        let header = s.cx.debug_bounds("project-header").unwrap();
        assert!(
            panel.top() >= header.bottom() && panel.bottom() <= px(900.),
            "{at}"
        );
    }
    s.click("project-details-back");
    assert!(s.shows("project-list") && !s.shows("project-details"));
}

#[gpui_kit::test]
fn the_list_stays_as_it_was_behind_the_panel(cx: &mut TestAppContext) {
    let fake = Fake::new();
    if let Some(inventory) = fake.inventory.lock().unwrap().as_mut() {
        let more = (0..60).map(|at| item(&format!("more-{at}"), Kind::Skill, 1));
        inventory.items.extend(more);
    }
    let mut s = screen_with(fake, cx);
    for width in [1400., 480.] {
        s.width(width);
        s.click("project.filter.skills");
        s.click("project-switch-docs");
        let scroll = s.view.read_with(&s.cx, |view, _| view.list_scroll());
        scroll.set_offset(gpui_kit::point(px(0.), px(-120.)));
        s.settle();
        let row =
            s.cx.debug_bounds("project-row-chained")
                .map(|row| row.top());
        s.view.update_in(&mut s.cx, |view, window, cx| {
            view.open_details("chained", window, cx)
        });
        assert!(s.shows("project-details") && s.shows("project-footer"));
        press(&mut s, "escape");
        assert!(!s.shows("project-details"));
        assert_eq!(scroll.offset().y, px(-120.), "{width}");
        let after =
            s.cx.debug_bounds("project-row-chained")
                .map(|row| row.top());
        assert_eq!(after, row, "{width}");
        assert!(s.shows("project-footer") && !s.shows("project-row-confluence"));
        s.click("project-discard");
    }
}

/// Read again with the panel open: what it shows follows, and it goes with
/// what it was about.
#[gpui_kit::test]
fn the_panel_follows_what_is_read_again(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-name-docs");
    let text = |s: &mut Screen| {
        s.settle();
        s.view.read_with(&s.cx, |view, _| view.details_text())
    };
    assert_eq!(text(&mut s).as_deref(), Some(SKILL));
    let changed = document("# Other");
    s.fake
        .details
        .lock()
        .unwrap()
        .insert("docs".into(), changed);
    s.click("project-refresh");
    assert_eq!(text(&mut s).as_deref(), Some("# Other"));
    if let Some(inventory) = s.fake.inventory.lock().unwrap().as_mut() {
        inventory.items.retain(|item| item.id != "docs");
    }
    s.click("project-refresh");
    assert!(!s.shows("project-details") && s.shows("project-list"));
}

#[gpui_kit::test]
fn what_the_context_says_stays_in_its_card(cx: &mut TestAppContext) {
    let mut s = screen_with(Fake::new(), cx);
    for width in [1400., 1027., 880., 480.] {
        s.width(width);
        s.click("project-name-docs");
        let card = s.cx.debug_bounds("project-context");
        let said = s.cx.debug_bounds("project-context-said");
        // Over the list the panel leaves nothing of it.
        if let (Some(card), Some(said)) = (card, said) {
            assert!(said.right() <= card.right(), "{width}: {said:?} {card:?}");
        }
        press(&mut s, "escape");
        let card = s.cx.debug_bounds("project-context").unwrap();
        let said = s.cx.debug_bounds("project-context-said").expect("said");
        assert!(said.right() <= card.right(), "{width}: {said:?} {card:?}");
    }
}

#[test]
fn a_long_path_is_cut_in_the_middle() {
    let brief = |path: &str| crate::features::project::view::brief(std::path::Path::new(path));
    assert_eq!(brief("/v/gentle-pi/assets"), "/v/gentle-pi/assets");
    let long = format!("/v/one/{}/gentle-pi/assets", "x".repeat(80));
    assert_eq!(brief(&long), "/v/one/\u{2026}/gentle-pi/assets");
}
