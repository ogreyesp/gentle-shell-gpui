//! Every reason the data gives is said in the interface's language.

use std::collections::BTreeSet;

use gentle_core::project_inventory::reasons::{Field, ServerProblem};

use super::super::view::{problem, refusal};
use super::*;

const CAUSES: [Cause; 4] = [Cause::Denied, Cause::Full, Cause::InUse, Cause::Other];

fn problems() -> Vec<Problem> {
    let fields = [
        Field::Enabled,
        Field::Description,
        Field::Timeout,
        Field::Url,
        Field::Headers,
        Field::Args,
        Field::Env,
        Field::Cwd,
    ];
    let servers = [
        ServerProblem::OnlyChanges,
        ServerProblem::NameTaken("my-docs".into()),
        ServerProblem::ProjectAuth,
        ServerProblem::BadName,
        ServerProblem::NotObject,
        ServerProblem::Sse,
        ServerProblem::NoConnection,
    ];
    let mut all = vec![
        Problem::NotJson("mcp.json".into()),
        Problem::Unreadable("mcp.json".into(), Cause::Denied),
        Problem::NoDescription,
        Problem::BadHeader,
        Problem::NotInstalled,
    ];
    all.extend(servers.map(Problem::Server));
    all.extend(fields.map(|field| Problem::Server(ServerProblem::Field(field))));
    all
}

fn refusals() -> Vec<Refusal> {
    let file = || "settings.json".to_string();
    vec![
        Refusal::NotJson(file()),
        Refusal::Unreadable(file(), Cause::Denied),
        Refusal::Unexpected {
            file: file(),
            key: "skills",
        },
        Refusal::Unknown("trust.json".into()),
        Refusal::Gone,
        Refusal::Untrusted,
        Refusal::BuiltIn,
        Refusal::Overruled("pdf".into()),
        Refusal::OnlyTrusted(Box::new(Refusal::Changed(file()))),
        Refusal::Changed(file()),
        Refusal::Unwritable(file(), Cause::Full),
        Refusal::NotPutBack {
            file: file(),
            cause: Cause::InUse,
            left: vec!["mcp.json".into(), ".pi/mcp.json".into()],
        },
    ]
}

/// The texts of a language whose key starts with `prefix`.
fn catalog(language: &str, prefix: &str) -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/locales")
        .join(format!("{language}.json"));
    let texts: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let texts = texts.as_object().unwrap().iter();
    texts
        .filter(|(key, _)| key.starts_with(prefix))
        .map(|(_, text)| text.as_str().unwrap().to_string())
        .collect()
}

#[gpui_kit::test]
fn every_reason_has_its_text_in_both_languages(cx: &mut TestAppContext) {
    let mut said = Vec::new();
    for code in ["en", "es"] {
        cx.update(|cx| language::use_for_test(code, cx));
        let texts = cx.update(|cx| {
            let mut texts: Vec<String> = problems().iter().map(|why| problem(why, cx)).collect();
            texts.extend(refusals().iter().map(|why| refusal(why, cx)));
            let caused = CAUSES.map(|cause| problem(&Problem::Unreadable("a".into(), cause), cx));
            texts.extend(caused);
            texts
        });
        for text in &texts {
            assert!(!text.contains(['{', '}']), "{code}: {text}");
            assert!(!text.contains("project."), "{code} has no text: {text}");
        }
        let different: BTreeSet<&String> = texts.iter().collect();
        assert_eq!(different.len(), texts.len(), "{code}: one text each");
        // A reason nobody lists above, or a text of none, shows here.
        let count = |prefix| catalog(code, prefix).len();
        assert_eq!(count("project.problem."), problems().len(), "{code}");
        assert_eq!(count("project.refusal."), refusals().len(), "{code}");
        assert_eq!(count("project.cause."), CAUSES.len(), "{code}");
        said.push(texts);
    }
    for (english, spanish) in said[0].iter().zip(&said[1]) {
        assert_ne!(english, spanish);
    }
}

#[gpui_kit::test]
fn whatever_fails_is_said_in_the_footer_in_spanish(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("project-switch-docs");
    for why in refusals() {
        *s.fake.fails.lock().unwrap() = Some(why.clone());
        s.click("project-apply");
        let text = s.cx.update(|_, cx| refusal(&why, cx));
        assert_eq!(
            s.says("project-footer"),
            format!("{text} 1 cambio · libera 365 tokens en cada conversación")
        );
        let changed = "Tus cambios no se aplicaron";
        let put_back = matches!(why, Refusal::NotPutBack { .. });
        assert_ne!(text.contains(changed), put_back, "{text}");
    }
    // Said again in another language, it isn't left in the first one.
    let last = refusals().pop().unwrap();
    s.cx.update(|_, cx| language::use_for_test("en", cx));
    let english = s.cx.update(|_, cx| refusal(&last, cx));
    assert!(s.says("project-footer").starts_with(&english));
}
