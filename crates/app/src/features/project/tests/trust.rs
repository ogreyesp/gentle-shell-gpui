//! A change for this project only needs the folder trusted: the user is
//! asked first, and nothing happens until the answer.

use super::*;

/// The changes of one switch, applied in a folder that isn't trusted.
fn asked(there: &[&str], cx: &mut TestAppContext) -> Screen {
    let fake = Fake::new();
    let there = there.iter().map(|path| path.to_string()).collect();
    *fake.trust.lock().unwrap() = Trust::Asks(there);
    let mut s = screen_with(fake, cx);
    s.click("project-switch-docs");
    s.click("project-apply");
    s
}

fn untouched(s: &Screen) -> bool {
    s.fake.applied().is_empty() && s.applied_told() == 0 && s.fake.reads() == 1
}

#[gpui_kit::test]
fn nothing_is_written_before_the_answer(cx: &mut TestAppContext) {
    let mut s = asked(&[".pi/settings.json", ".pi/extensions/lint.ts"], cx);
    assert!(s.shows("project-trust") && !s.shows("project-apply"));
    let said = s.says("project-footer");
    assert!(said.contains("Pueden ejecutar código"), "{said}");
    assert!(
        said.ends_with("Ya hay: .pi/settings.json, .pi/extensions/lint.ts"),
        "{said}"
    );
    assert!(untouched(&s) && s.fake.trusted.load(Ordering::SeqCst) == 0);
    // Its switches wait too.
    s.click("project-switch-confluence");
    s.click("project-trust-cancel");
    assert_eq!(
        s.says("project-footer"),
        "1 cambio · libera 365 tokens en cada conversación"
    );
    assert!(untouched(&s) && s.fake.trusted.load(Ordering::SeqCst) == 0);
}

#[gpui_kit::test]
fn an_empty_folder_names_nothing(cx: &mut TestAppContext) {
    let mut s = asked(&[], cx);
    assert!(s.shows("project-trust"));
    assert!(!s.says("project-footer").contains("Ya hay"));
}

#[gpui_kit::test]
fn trusting_applies_and_tells_once(cx: &mut TestAppContext) {
    let mut s = asked(&[], cx);
    s.click("project-trust-give");
    assert_eq!(s.fake.trusted.load(Ordering::SeqCst), 1);
    assert_eq!((s.fake.applied().len(), s.applied_told()), (1, 1));
    assert!(!s.shows("project-footer"));
}

#[gpui_kit::test]
fn trust_that_isnt_saved_is_said_and_applies_nothing(cx: &mut TestAppContext) {
    let mut s = asked(&[], cx);
    *s.fake.trust_fails.lock().unwrap() = Some(Refusal::NotJson("trust.json".into()));
    s.click("project-trust-give");
    assert_eq!(
        s.says("project-footer"),
        "trust.json no es un JSON válido. Tus cambios no se aplicaron: corrígelo y vuelve a intentarlo. \
         1 cambio · libera 365 tokens en cada conversación"
    );
    assert!(untouched(&s));
}

#[gpui_kit::test]
fn every_project_needs_no_trust(cx: &mut TestAppContext) {
    let fake = Fake::new();
    *fake.trust.lock().unwrap() = Trust::Asks(Vec::new());
    let mut s = screen_with(fake, cx);
    s.click("project-switch-docs");
    s.view.update(&mut s.cx, |view, cx| {
        view.save_for(Scope::Everywhere, cx);
    });
    s.click("project-apply");
    assert!(!s.shows("project-trust"));
    assert_eq!((s.fake.applied().len(), s.applied_told()), (1, 1));
}

#[gpui_kit::test]
fn a_second_press_on_apply_gives_no_trust(cx: &mut TestAppContext) {
    for width in [1400., 1100., 800., 480.] {
        for place in 0..3 {
            let fake = Fake::new();
            *fake.trust.lock().unwrap() = Trust::Asks(Vec::new());
            let mut s = screen_with(fake, cx);
            s.width(width);
            s.click("project-switch-docs");
            s.settle();
            let apply = s.cx.debug_bounds("project-apply").unwrap();
            let x = match place {
                0 => apply.left() + px(4.),
                1 => apply.center().x,
                _ => apply.right() - px(4.),
            };
            let at = gpui_kit::point(x, apply.center().y);
            for _ in 0..2 {
                s.cx.simulate_click(at, Modifiers::none());
                s.settle();
            }
            let trusted = s.fake.trusted.load(Ordering::SeqCst);
            assert_eq!(trusted, 0, "at {width} px, place {place}");
            assert!(s.fake.applied().is_empty());
        }
    }
}

#[gpui_kit::test]
fn a_write_that_fails_once_trusted_says_the_trust_stays(cx: &mut TestAppContext) {
    let mut s = asked(&[], cx);
    let why = Refusal::Unwritable(".pi/settings.json".into(), Cause::Denied);
    *s.fake.fails.lock().unwrap() = Some(why);
    s.click("project-trust-give");
    assert_eq!(
        s.says("project-footer"),
        "La carpeta ya es de confianza. No se pudo escribir .pi/settings.json: falta permiso. \
         Tus cambios no se aplicaron: revisa el archivo y vuelve a intentarlo. \
         1 cambio · libera 365 tokens en cada conversación"
    );
    // Trusted already, the next failure is only its own.
    s.click("project-apply");
    assert!(s.says("project-footer").starts_with("No se pudo escribir"));
    assert_eq!(s.fake.trusted.load(Ordering::SeqCst), 1);
}
