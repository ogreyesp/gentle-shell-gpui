//! Moving switches: the figures follow, nothing is written until Apply, and
//! what fails keeps the changes.

use super::*;

fn off(id: &str) -> Change {
    Change {
        id: id.into(),
        on: false,
    }
}

fn is_on(s: &mut Screen, id: &str) -> bool {
    let nodes = s.nodes(id);
    let switch = nodes.iter().find(|node| node["aria"]["role"] == "Switch");
    switch.expect("a switch")["aria"]["toggled"] == "True"
}

#[gpui_kit::test]
fn a_switch_moves_the_figures_and_writes_nothing(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-confluence");
    assert!(!is_on(&mut s, "project-switch-confluence"));
    assert_eq!(
        s.says("project-footer"),
        "1 cambio · libera 4,6 k tokens en cada conversación"
    );
    assert!(s.says("project-context").starts_with("45 k tokens"));
    assert_eq!(
        s.says("project-row-confluence"),
        "confluence, MCP, apagado, Siempre 4,6 k"
    );
    s.click("project-switch-docs");
    assert_eq!(
        s.says("project-footer"),
        "2 cambios · liberan 5 k tokens en cada conversación"
    );
    // Back where it was, it is no change.
    s.click("project-switch-confluence");
    s.click("project-switch-docs");
    assert!(!s.shows("project-footer"));
    // One that was off adds.
    s.click("project-switch-zeta");
    assert_eq!(
        s.says("project-footer"),
        "1 cambio · añade 500 tokens a cada conversación"
    );
    assert!(s.fake.applied().is_empty());
    assert!(s.view.read_with(&s.cx, |view, _| view.unsaved()));
}

#[gpui_kit::test]
fn discard_forgets_the_changes(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-confluence");
    s.click("project-discard");
    assert!(!s.shows("project-footer") && is_on(&mut s, "project-switch-confluence"));
    assert!(s.says("project-context").starts_with("49,6 k tokens"));
    assert!(s.fake.applied().is_empty() && s.applied_told() == 0);
}

#[gpui_kit::test]
fn apply_writes_what_changed_and_reads_again(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-confluence");
    s.click("project-switch-docs");
    s.click("project-apply");
    let written = vec![off("confluence"), off("docs")];
    assert_eq!(s.fake.applied(), [(written, Scope::Project)]);
    assert_eq!((s.applied_told(), s.fake.reads()), (1, 2));
    assert!(!s.shows("project-footer") && !is_on(&mut s, "project-switch-docs"));
    assert!(s.says("project-context").starts_with("44,6 k tokens"));
}

#[gpui_kit::test]
fn it_can_be_saved_for_every_project(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-docs");
    let scope = s.nodes("project-scope");
    let group = scope.iter().find(|node| node["aria"]["role"] == "TabList");
    assert_eq!(group.unwrap()["aria"]["label"], "Guardar para");
    s.view.update(&mut s.cx, |view, cx| {
        view.save_for(Scope::Everywhere, cx);
    });
    s.click("project-apply");
    assert_eq!(s.fake.applied(), [(vec![off("docs")], Scope::Everywhere)]);
}

#[gpui_kit::test]
fn what_fails_is_said_and_the_changes_stay(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.fails.lock().unwrap() =
        Some(Refusal::Unwritable("settings.json".into(), Cause::Denied));
    s.click("project-switch-confluence");
    s.click("project-apply");
    assert!(s.shows("project-failed") && !is_on(&mut s, "project-switch-confluence"));
    assert_eq!(
        s.says("project-footer"),
        "No se pudo escribir settings.json: falta permiso. Tus cambios no se aplicaron: \
         revisa el archivo y vuelve a intentarlo. 1 cambio · libera 4,6 k tokens en cada conversación"
    );
    assert_eq!((s.applied_told(), s.fake.reads()), (0, 1));
    *s.fake.fails.lock().unwrap() = None;
    s.click("project-apply");
    assert_eq!((s.fake.applied().len(), s.applied_told()), (1, 1));
    assert!(!s.shows("project-failed"));
}

#[gpui_kit::test]
fn the_switches_wait_while_it_is_applied(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-docs");
    s.view.update(&mut s.cx, |view, cx| {
        view.apply(cx);
        view.switch("confluence", false, cx);
        view.discard(cx);
        view.apply(cx);
        // Closing it now would lose nothing.
        assert!(!view.unsaved());
    });
    s.settle();
    assert_eq!(s.fake.applied(), [(vec![off("docs")], Scope::Project)]);
    assert!(is_on(&mut s, "project-switch-confluence"));
}

#[gpui_kit::test]
fn a_change_made_elsewhere_isnt_pending_any_more(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-docs");
    s.click("project-switch-confluence");
    *s.fake.inventory.lock().unwrap() = Some(changed(&inventory(), &[off("docs")]));
    s.click("project-refresh");
    assert_eq!(
        s.says("project-footer"),
        "1 cambio · libera 4,6 k tokens en cada conversación"
    );
}

/// Tab goes through the controls, and Space moves a switch, whose row comes
/// in sight.
#[gpui_kit::test]
fn the_keyboard_reaches_everything(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.cx.simulate_resize(size(px(1100.), px(420.)));
    s.settle();
    let mut seen = Vec::new();
    s.view.update_in(&mut s.cx, |view, window, cx| {
        window.focus(&view.focus(), cx);
    });
    for _ in 0..40 {
        s.cx.simulate_keystrokes("tab");
        s.settle();
        let focused = s.focused();
        for id in [
            "project-subject",
            "project-refresh",
            "project-to-window",
            "project.filter.all",
            "project.filter.twins",
            "project-switch-docs",
            "project-switch-zeta",
        ] {
            if !seen.contains(&id) && focused.contains(id) {
                seen.push(id);
            }
        }
        if seen.contains(&"project-switch-zeta") {
            break;
        }
    }
    assert_eq!(seen.len(), 7, "{seen:?}");
    let switch = s.cx.debug_bounds("project-switch-zeta").unwrap();
    assert!(switch.bottom() <= px(420.), "in sight: {switch:?}");
    let space = gpui_kit::Keystroke::parse("space").unwrap();
    s.cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    s.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke: space });
    s.settle();
    assert!(is_on(&mut s, "project-switch-zeta") && s.shows("project-footer"));
}
