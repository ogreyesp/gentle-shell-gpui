//! What is listed, in what order and how it is written; what a narrow pane
//! keeps; reading and reading again.

use super::super::view::{Filter, STALE, is_known, rows, tokens};
use super::*;

#[test]
fn figures_are_short_and_in_the_languages_way() {
    let written = [
        (0, "0"),
        (365, "365"),
        (999, "999"),
        (1_000, "1 k"),
        (2_040, "2 k"),
        (7_300, "7,3 k"),
        (49_600, "49,6 k"),
        (999_949, "999,9 k"),
        (999_950, "1 M"),
        (1_000_000, "1 M"),
        (1_250_000, "1,2 M"),
    ];
    for (n, expected) in written {
        assert_eq!(tokens(n, ",").replace('\u{a0}', " "), expected);
    }
    assert_eq!(tokens(49_600, ".").replace('\u{a0}', " "), "49.6 k");
}

/// The tools of a server or a package, and Gentle Shell's instructions, are
/// only known from a conversation: before one, "0" would be a lie.
#[test]
fn what_nobody_measured_is_not_said_to_take_nothing() {
    let shell = Item {
        origin: Origin::GentleShell,
        ..item("shell", Kind::Instructions, 0)
    };
    for unknown in [
        &item("wiki", Kind::Mcp, 0),
        &item("engram", Kind::Package, 0),
        &shell,
    ] {
        assert!(!is_known(unknown, false), "{}", unknown.id);
        assert!(is_known(unknown, true), "{}", unknown.id);
    }
    for known in [
        item("wiki", Kind::Mcp, 40),
        item("empty", Kind::Skill, 0),
        item("AGENTS.md", Kind::Instructions, 0),
    ] {
        assert!(is_known(&known, false), "{}", known.id);
    }
}

#[test]
fn what_takes_the_most_goes_first_and_ties_go_by_name() {
    let read = inventory();
    let listed = |filter, query: &str| -> Vec<String> {
        let rows = rows(&read, &read, filter, query);
        rows.into_iter().map(|item| item.id.clone()).collect()
    };
    assert_eq!(
        listed(Filter::All, ""),
        [
            "shell",
            "confluence",
            "engram",
            "docs",
            "ai-chained",
            "chained",
            "broken",
            "covered",
            "zeta"
        ]
    );
    assert_eq!(listed(Filter::Of(Kind::Mcp), ""), ["confluence"]);
    assert_eq!(listed(Filter::Twins, ""), ["ai-chained", "chained"]);
    assert_eq!(listed(Filter::All, "  CHAIN "), ["ai-chained", "chained"]);
    assert_eq!(listed(Filter::Of(Kind::Package), "chain"), [""; 0]);
    // A switch moved leaves its row where it is.
    let off = Change {
        id: "confluence".into(),
        on: false,
    };
    let shown = changed(&read, &[off]);
    let rows = rows(&read, &shown, Filter::All, "");
    assert_eq!((rows[1].id.as_str(), rows[1].always), ("confluence", 0));
}

#[gpui_kit::test]
fn the_screen_says_what_the_project_takes_and_lists_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert_eq!(
        s.says("project-context"),
        "49,6 k tokens ocupa este proyecto en cada conversación, antes de que escribas nada"
    );
    assert_eq!(
        s.says("project-bar"),
        "Reparto del contexto: Herramientas 23,7 k, Instrucciones de Gentle Shell 19,3 k, \
         Lista de skills 5 k, AGENTS.md 1,6 k"
    );
    assert_eq!(
        s.rows(),
        [
            "shell",
            "confluence",
            "engram",
            "docs",
            "ai-chained",
            "chained",
            "broken",
            "covered",
            "zeta"
        ]
    );
    // Each state is a word, and what isn't loaded says why.
    for (row, said) in [
        (
            "project-row-confluence",
            "confluence, MCP, Conectado, Siempre 4,6 k",
        ),
        (
            "project-row-chained",
            "chained, Skill, repetida, Siempre 94",
        ),
        ("project-row-zeta", "zeta, Skill, apagada, Siempre 500"),
        (
            "project-row-broken",
            "broken, Skill, no se puede cargar, Siempre 0, \
             Su SKILL.md no tiene descripción y no se carga. Añádele una.",
        ),
        (
            "project-row-covered",
            "covered, Skill, tapada, Siempre 80, \
             Se carga otra del mismo nombre: /other/covered/SKILL.md",
        ),
    ] {
        assert_eq!(s.says(row), said);
    }
    assert!(s.shows("project-switch-docs") && !s.shows("project-switch-shell"));
    assert!(!s.shows("project-footer"), "nothing was changed");
}

#[gpui_kit::test]
fn the_filters_count_and_narrow_the_list(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let counted = [
        ("project.filter.all", "Todo 9"),
        ("project.filter.skills", "Skills 6"),
        ("project.filter.mcp", "MCP 1"),
        ("project.filter.packages", "Paquetes 1"),
        ("project.filter.hooks", "Hooks 0"),
        ("project.kind.instructions", "Instrucciones 1"),
        ("project.filter.twins", "Repetidas 2"),
    ];
    for (filter, said) in counted {
        assert_eq!(s.says(filter), said);
    }
    s.click("project.filter.twins");
    assert_eq!(s.rows(), ["ai-chained", "chained"]);
    let on = |s: &mut Screen, id: &str| s.nodes(id)[0]["aria"]["toggled"].clone();
    assert_eq!(on(&mut s, "project.filter.twins"), "True");
    assert_eq!(on(&mut s, "project.filter.all"), "False");
    s.click("project.filter.all");
    assert_eq!(s.rows().len(), 9);
}

#[gpui_kit::test]
fn searching_narrows_what_the_filter_leaves(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-search");
    s.cx.simulate_input("Chain");
    assert_eq!(s.rows(), ["ai-chained", "chained"]);
    assert_eq!(s.says("project.filter.all"), "Todo 9", "counts stay");
    s.cx.simulate_input("zzz");
    assert!(s.rows().is_empty() && s.shows("project-empty"));
}

#[gpui_kit::test]
fn a_narrow_pane_keeps_the_name_always_and_the_switch(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let columns = |s: &mut Screen| {
        [
            "project-column-kind",
            "project-column-origin",
            "project-column-on-use",
            "project-column-uses",
        ]
        .map(|column| s.shows(column))
    };
    // With a change, for its footer.
    s.click("project-switch-docs");
    // At 150 % the same room is worth two thirds.
    for (size, wide, middle, narrow) in [
        (100, 1100., 700., 660.),
        (150, 1300., 1050., 1000.),
        (80, 1000., 600., 520.),
    ] {
        s.cx.update(|_, cx| crate::shared::themes::set_interface_size(size, cx));
        s.width(wide);
        assert_eq!(columns(&mut s), [true; 4], "{size} % {wide}");
        s.width(middle);
        assert_eq!(
            columns(&mut s),
            [true, false, true, true],
            "{size} % {middle}"
        );
        s.width(narrow);
        assert_eq!(columns(&mut s), [false; 4], "{size} % {narrow}");
        for width in [narrow, 380., 320.] {
            s.width(width);
            for control in [
                "project-subject",
                "project-refresh",
                "project-to-window",
                "project.filter.twins",
                "project-search",
                "project-switch-docs",
                "project-scope",
                "project-discard",
                "project-apply",
            ] {
                let at = s.cx.debug_bounds(control).expect(control);
                assert!(
                    at.left() >= px(0.) && at.right() <= px(width),
                    "{size} % {width}: {control} {at:?}"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn the_list_comes_before_its_uses(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    // 0 is "not seen".
    s.view.read_with(&s.cx, |view, _| {
        assert_eq!(view.uses_of("docs"), Some(3));
        assert_eq!(view.uses_of("chained"), Some(0));
    });
    let files = Fake::new().files();
    let view =
        s.cx.update(|_, cx| cx.new(|cx| ProjectView::with_files("/p".into(), files, cx)));
    let mut seen = Vec::new();
    loop {
        let now = view.read_with(&s.cx, |view, _| (view.listed(), view.uses_of("docs")));
        if seen.last() != Some(&now) {
            seen.push(now);
        }
        if !s.cx.executor().tick() {
            break;
        }
    }
    assert_eq!(seen, [(0, None), (9, None), (9, Some(3))]);
}

#[gpui_kit::test]
fn an_old_reading_is_read_again_when_it_shows(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let show = |s: &mut Screen, on: bool| {
        s.view
            .update(&mut s.cx, |view, cx| view.set_on_screen(on, cx));
        s.settle();
    };
    assert_eq!(s.fake.reads(), 1);
    show(&mut s, true);
    show(&mut s, false);
    show(&mut s, true);
    assert_eq!(s.fake.reads(), 1, "it was just read");
    show(&mut s, false);
    s.cx.executor().advance_clock(STALE);
    s.settle();
    assert_eq!(s.fake.reads(), 1, "nobody looks at it");
    show(&mut s, true);
    assert_eq!(s.fake.reads(), 2);
    s.click("project-refresh");
    assert_eq!(s.fake.reads(), 3);
}

#[gpui_kit::test]
fn a_folder_that_isnt_there_says_so(cx: &mut TestAppContext) {
    let fake = Fake::new();
    *fake.inventory.lock().unwrap() = None;
    let mut s = screen_with(fake, cx);
    assert!(s.shows("project-gone") && !s.shows("project-list"));
    *s.fake.inventory.lock().unwrap() = Some(inventory());
    s.click("project-refresh");
    assert!(!s.shows("project-gone") && s.shows("project-list"));
}
