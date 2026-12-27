//! How it lays itself out by the width it gets, and its texts.

use super::*;

#[gpui::test]
fn every_action_is_there_at_every_width_and_size(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.only(&[0]);
    s.click("table-head-2");
    s.click("table-number-0");
    for percent in [80, 100, 150] {
        s.zoom(percent);
        for width in [1400., 1100., 800., 520., 320.] {
            // At 150 % the smallest pane is 480.
            if percent == 150 && width == 320. {
                continue;
            }
            s.width(width);
            for control in [
                "table-search",
                "table-export",
                "table-as-text",
                "table-to-window",
                "table-columns",
                "table-panel-toggle",
                "table-chip-3",
                "table-unchip-3",
                "table-unchip-order",
                "table-copy",
                "table-ask",
                "table-unselect",
            ] {
                let at = s.at(control);
                assert!(
                    at.left() >= px(0.) && at.right() <= px(width) && at.bottom() <= px(800.),
                    "{control} at {width} and {percent} %: {at:?}"
                );
            }
            // And there is a table to look at.
            assert!(s.shows("table-cell-0-0"), "{width} {percent} %");
            let grid = s.at("table-grid").size.height;
            assert!(grid > px(200.), "{width} {percent} %: {grid}");
        }
    }
}

#[gpui::test]
fn the_panel_is_beside_the_grid_or_over_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-panel-toggle");
    for (percent, width, beside) in [
        (100, 1400., true),
        (100, 800., true),
        (100, 520., false),
        (150, 1100., true),
        (150, 800., false),
        (80, 800., true),
    ] {
        s.zoom(percent);
        s.width(width);
        let (panel, grid) = (s.at("table-panel"), s.at("table-grid"));
        let apart = panel.left() >= grid.right();
        assert_eq!(apart, beside, "{width} at {percent} %");
        assert!(panel.right() <= px(width) && panel.left() >= px(40.));
        if !beside {
            assert_eq!(grid.size.width.round(), px(width), "all the width");
        }
    }
    s.zoom(100);
    s.width(520.);
    s.keys("escape");
    assert!(!s.shows("table-panel"), "over the grid Escape closes it");
}

#[gpui::test]
fn the_secondary_actions_give_way_first(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.width(1400.);
    let wide = s.at("table-to-window").size.width;
    let text = s.at("table-as-text").size.width;
    s.width(1000.);
    assert_eq!(s.at("table-to-window").size.width, wide);
    assert!(s.at("table-as-text").size.width < text / 2., "the first");
    s.width(800.);
    assert!(s.at("table-to-window").size.width < wide / 2., "its icon");
    assert_eq!(s.says("table-to-window"), "Abrir en una ventana");
    // Narrow, the search has a line of its own.
    s.width(520.);
    assert!(s.at("table-search").top() > s.at("table-about").center().y);
}

#[gpui::test]
fn it_speaks_the_language_of_the_app(cx: &mut TestAppContext) {
    let mut s = read(Fake::huge(), cx);
    s.cx.update(|_, cx| language::use_for_test("en", cx));
    s.settle();
    assert_eq!(s.says("table-count"), "1,000,000 rows, no filters");
    s.width(1400.);
    assert!(s.says("table-about").ends_with("4 columns, 214.0 MB"));
    // The file's cells don't change.
    assert_eq!(s.says("table-cell-0-2"), "65,16");
}

/// An icon outside the app's sets compiles and draws an empty button.
#[test]
fn its_icons_are_in_the_app() {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;
    for icon in [
        IconName::ArrowDown,
        IconName::ArrowUp,
        IconName::ChartColumn,
        IconName::Check,
        IconName::ChevronDown,
        IconName::CircleAlert,
        IconName::Columns2,
        IconName::Copy,
        IconName::Download,
        IconName::Eye,
        IconName::EyeOff,
        IconName::FileText,
        IconName::Funnel,
        IconName::MessageSquare,
        IconName::PictureInPicture2,
        IconName::Pin,
        IconName::PinOff,
        IconName::Search,
        IconName::Table,
        IconName::X,
    ] {
        let path = icon.path();
        let there = crate::shared::assets::AppAssets.load(&path).unwrap();
        assert!(there.is_some(), "{path}");
    }
}

/// Its texts are asked for by functions of its own, which the check of the
/// catalogs doesn't follow.
#[test]
fn every_text_it_asks_for_is_written_and_every_one_written_is_asked_for() {
    let sources = [
        include_str!("../snapshots.rs"),
        include_str!("../view.rs"),
        include_str!("../view/ask.rs"),
        include_str!("../view/grid.rs"),
        include_str!("../view/menu.rs"),
        include_str!("../view/notes.rs"),
        include_str!("../view/panel.rs"),
        include_str!("../view/render.rs"),
        include_str!("../../../../../core/src/table_ask.rs"),
    ];
    let key = regex::Regex::new(r#""(tables\.[a-z0-9_.]+)""#).unwrap();
    let asked: std::collections::BTreeSet<&str> = sources
        .iter()
        .flat_map(|source| key.captures_iter(source))
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    let english = include_str!("../../../../../core/locales/en.json");
    let written = regex::Regex::new(r#"(?m)^  "(tables\.[a-z0-9_.]+)":"#).unwrap();
    let written: std::collections::BTreeSet<&str> = written
        .captures_iter(english)
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    assert_eq!(asked.difference(&written).collect::<Vec<_>>(), [&""; 0]);
    assert_eq!(written.difference(&asked).collect::<Vec<_>>(), [&""; 0]);
}
