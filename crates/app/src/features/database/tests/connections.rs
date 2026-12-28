//! The connections: their list, the form of each engine, and the password,
//! which nobody sees.

use super::super::view::problem_said;
use super::*;

#[gpui_kit::test]
fn nothing_connects_until_it_is_asked_for(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.wait(5_000);
    assert!(s.fake.connects.lock().unwrap().is_empty());
    assert_eq!(
        s.says("database-connection-c-1"),
        "Tienda, PostgreSQL, tienda en db.empresa.example, sin conectar"
    );
    s.click("database-connect-c-1");
    s.until("its tables", |s| s.shows("database-row-0"));
    assert_eq!(s.fake.connects.lock().unwrap().len(), 1);
    assert_eq!(s.says("database-about"), "Tienda, PostgreSQL 17.2");
    // The list says it too.
    s.click("database-list");
    assert!(s.says("database-connection-c-1").ends_with(", conectada"));
    s.click("database-connection-c-1");
    s.click("database-disconnect");
    s.until("left", |s| s.fake.is_open() == 0);
    assert!(s.shows("database-connect"));
}

#[gpui_kit::test]
fn that_it_only_reads_is_always_in_sight(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert!(s.shows("database-readonly"));
    s.click("database-new");
    assert!(s.shows("database-readonly"));
    s.click("database-form-cancel");
    s.click("database-connect-c-1");
    s.until("its tables", |s| s.shows("database-row-0"));
    for width in [1300., 320.] {
        s.width(width);
        assert!(s.shows("database-readonly"), "{width}");
    }
    assert!(!s.shows("database-could-write"));
    // It doesn't promise what a view of the database's own can break.
    let texts = s.cx.update(|_, cx| {
        ["database.readonly.why", "database.could_write"].map(|key| language::text(cx, key))
    });
    for text in texts {
        assert!(text.contains("vista o una función"), "{text}");
        assert!(text.contains("un usuario que solo pueda leer"), "{text}");
    }
}

#[gpui_kit::test]
fn a_user_that_could_write_is_advised(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.fake.catalog.lock().unwrap().could_write = true;
    s.click("database-connect-c-1");
    s.until("the advice", |s| s.shows("database-could-write"));
    assert!(s.says("database-could-write").contains("solo lee"));
    s.click("database-could-write-ok");
    assert!(!s.shows("database-could-write"));
}

#[gpui_kit::test]
fn each_engine_asks_for_what_it_needs(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    let server = ["host", "port", "user", "password", "database"];
    for engine in ["postgres", "mysql", "mongo"] {
        s.click(&format!("database-engine-{engine}"));
        for field in server {
            assert!(
                s.shows(&format!("database-field-{field}")),
                "{engine} {field}"
            );
        }
        assert!(s.shows("database-tls-verify"));
        assert!(!s.shows("database-file"));
    }
    s.click("database-engine-sqlite");
    assert!(s.shows("database-field-database") && s.shows("database-file"));
    for field in ["host", "port", "user", "password"] {
        assert!(!s.shows(&format!("database-field-{field}")), "{field}");
    }
    assert!(!s.shows("database-tls-verify"));
    // Without what it needs it says so, and saves nothing.
    s.click("database-save");
    assert_eq!(
        s.says("database-form-said"),
        "Falta el archivo de la base de datos."
    );
    s.fill("database", "/tmp/tienda.db");
    s.click("database-save");
    s.until("saved", |s| {
        !s.shows("database-save") && store::connections(&s.dir.0).len() == 2
    });
    let all = store::connections(&s.dir.0);
    assert_eq!(all[1].engine, Some(Engine::Sqlite));
    assert_eq!(
        (all[1].database.as_str(), all[1].name.as_str()),
        ("/tmp/tienda.db", "tienda.db")
    );
    // It is there to connect, and nothing did.
    assert!(s.shows("database-connect"));
    assert!(s.fake.connects.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn a_port_that_is_none_is_said(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    s.fill("host", "localhost");
    s.fill("port", "99999");
    s.click("database-save");
    assert_eq!(
        s.says("database-form-said"),
        "El puerto es un número del 1 al 65535."
    );
    assert_eq!(store::connections(&s.dir.0).len(), 1);
}

#[gpui_kit::test]
fn a_pasted_address_fills_the_form(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    let paste = |s: &mut Screen, text: &str| {
        let item = gpui_kit::ClipboardItem::new_string(text.to_string());
        s.cx.write_to_clipboard(item);
        s.click("database-paste");
    };
    paste(&mut s, "hola");
    assert_eq!(
        s.says("database-form-said"),
        "En el portapapeles no hay una dirección como postgres://usuario@servidor/base."
    );
    let address = format!("postgres://ana:{PASSWORD}@casa.example/libros");
    paste(&mut s, &address);
    s.click("database-save");
    s.until("saved", |s| store::connections(&s.dir.0).len() == 2);
    let own = store::connections(&s.dir.0).pop().unwrap();
    assert_eq!(
        (own.host.as_str(), own.port, own.user.as_str()),
        ("casa.example", Some(6_543), "ana")
    );
    assert_eq!(own.database, "libros");
    s.until("its password is in the keychain", |s| {
        s.fake.keychain.lock().unwrap().get(&own.id) == Some(&PASSWORD.to_string())
    });
}

/// Pasted in the field of the server, as many people do.
#[gpui_kit::test]
fn an_address_in_the_servers_field_is_taken_apart(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    let address = format!("postgres://ana:{PASSWORD}@casa.example/libros");
    s.fill("host", &address);
    let tree = s.tree().to_string();
    assert!(!tree.contains(PASSWORD), "its password was in sight");
    assert!(tree.contains("casa.example"));
}

/// A password where it isn't its place is taken from sight at once, is said,
/// and gets to no file.
#[gpui_kit::test]
fn a_password_in_any_field_is_said_and_never_saved(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    s.fill("host", "casa.example");
    let before = s.files();
    let names = [
        ("name", "Nombre"),
        ("host", "Servidor"),
        ("user", "Usuario"),
        ("database", "Base de datos"),
        ("authority", "Archivo de la autoridad (opcional)"),
    ];
    for text in [
        format!("host=db.example user=ana password={PASSWORD}"),
        format!("ana:{PASSWORD}@casa.example/libros"),
    ] {
        for (field, name) in names {
            s.fill(field, &text);
            let said = s.says("database-form-said");
            assert!(
                said.contains(name) && said.contains("contraseña"),
                "{field}: {said}"
            );
            let tree = s.tree().to_string();
            assert!(!tree.contains(PASSWORD), "in sight in {field}");
        }
    }
    // Told by what else it may be: it stays to be put right.
    for (field, text, name) in [
        ("user", "ana:secreta", "Usuario"),
        ("host", "casa example", "Servidor"),
        ("database", "libros?sslmode=require", "Base de datos"),
        ("name", "mysql://casa/libros", "Nombre"),
    ] {
        s.fill("host", "casa.example");
        s.fill(field, text);
        for button in ["database-save", "database-try"] {
            s.click(button);
            let said = s.says("database-form-said");
            assert!(said.contains(name), "{field}, {button}: {said}");
        }
        s.fill(field, "libros");
    }
    s.wait(1_000);
    assert_eq!(s.files(), before);
    assert_eq!(store::connections(&s.dir.0).len(), 1);
    assert!(s.fake.connects.lock().unwrap().is_empty());
}

/// Whose password can't be told apart: nothing of it is taken.
#[gpui_kit::test]
fn an_ambiguous_address_is_said(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    let address = format!("postgres://ana:{PASSWORD}?x@casa.example/libros");
    s.cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(address.clone()));
    s.click("database-paste");
    assert!(s.says("database-form-said").contains("%40"));
    s.fill("host", &address);
    assert!(s.says("database-form-said").contains("%40"));
    assert!(!s.tree().to_string().contains(PASSWORD));
}

/// What a newer version left, or somebody broke, isn't taken for nothing.
#[gpui_kit::test]
fn connections_that_cant_be_read_are_said(cx: &mut TestAppContext) {
    let s = screen(cx);
    let file = s.dir.0.join("database/connections.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let newer = text.replacen('[', r#"[{"id": "x", "engine": "oracle"},"#, 1);
    std::fs::write(&file, newer).unwrap();
    let mut s = s.again(cx);
    assert!(s.shows("database-connection-c-1"));
    let said = s.says("database-said");
    assert!(
        said.contains("1 conexión") && said.contains("más nueva"),
        "{said}"
    );
    std::fs::write(&file, "{").unwrap();
    std::fs::write(s.dir.0.join("database/open.json"), b"\xff").unwrap();
    let mut s = s.again(cx);
    let said = s.says("database-said");
    assert!(
        said.contains("connections.json") && said.contains("open.json"),
        "{said}"
    );
}

#[gpui_kit::test]
fn trying_it_says_how_it_went_without_saving(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.password.lock().unwrap() = Some(PASSWORD.into());
    s.click("database-new");
    s.fill("host", "localhost");
    s.fill("user", "ana");
    s.fill("password", "otra");
    s.click("database-try");
    s.until("it fails", |s| s.shows("database-problem"));
    let said = s.says("database-problem");
    assert!(
        said.starts_with("El usuario o la contraseña no valen."),
        "{said}"
    );
    assert!(
        said.contains("password authentication failed"),
        "the server's own words: {said}"
    );
    s.fill("password", PASSWORD);
    s.click("database-try");
    s.until("it works", |s| {
        s.says("database-form-said") == "Funciona: se ha podido entrar."
    });
    s.until("and it was left", |s| s.fake.is_open() == 0);
    assert_eq!(store::connections(&s.dir.0).len(), 1, "nothing was saved");
    assert!(s.fake.keychain.lock().unwrap().is_empty());
}

/// The password goes to the keychain, and nowhere else: not in what is
/// drawn, heard, kept or told.
#[gpui_kit::test]
fn nobody_sees_the_password(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.password.lock().unwrap() = Some(PASSWORD.into());
    let look = |s: &mut Screen, when: &str| {
        let tree = s.tree().to_string();
        assert!(!tree.contains(PASSWORD), "heard, {when}");
        assert!(!s.files().contains(PASSWORD), "in a file, {when}");
        let told = format!("{:?}", s.heard());
        assert!(!told.contains(PASSWORD), "told, {when}");
    };
    s.click("database-edit-c-1");
    s.fill("password", PASSWORD);
    look(&mut s, "written");
    s.click("database-save");
    s.until("kept", |s| s.fake.keychain.lock().unwrap().len() == 1);
    look(&mut s, "saved");
    s.click("database-connect");
    s.until("its tables", |s| s.shows("database-row-0"));
    let with = s.fake.connects.lock().unwrap()[0].1.clone();
    assert_eq!(with.as_deref(), Some(PASSWORD));
    look(&mut s, "connected");
    s.new_query("SELECT 1");
    s.click("database-run");
    s.until("its rows", |s| s.cells().len() == 3);
    look(&mut s, "with rows");
    // Edited again, its field is empty and says that there is one.
    s.click("database-list");
    s.click("database-edit-c-1");
    look(&mut s, "edited");
    let tree = s.tree().to_string();
    assert!(tree.contains("Guardada en el llavero"), "{tree}");
    // Saved without touching it, it stays.
    s.click("database-save");
    s.until("saved", |s| !s.shows("database-save"));
    assert_eq!(s.fake.keychain.lock().unwrap()["c-1"], PASSWORD);
    let name = format!("{:?}", s.fake.connects.lock().unwrap()[0].0);
    assert!(!name.contains(PASSWORD));
}

#[gpui_kit::test]
fn without_a_keychain_it_asks_each_time(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.no_keychain.lock().unwrap() = true;
    *s.fake.password.lock().unwrap() = Some(PASSWORD.into());
    for _ in 0..2 {
        if s.shows("database-connect-c-1") {
            s.click("database-connect-c-1");
        } else {
            s.click("database-connect");
        }
        s.until("it asks", |s| s.shows("database-field-ask"));
        s.fill("ask", PASSWORD);
        assert!(!s.tree().to_string().contains(PASSWORD));
        s.keys("enter");
        s.until("its tables", |s| s.shows("database-disconnect"));
        assert!(!s.files().contains(PASSWORD));
        s.click("database-disconnect");
    }
    // Saving one there says it, and keeps the rest.
    s.click("database-list");
    s.click("database-edit-c-1");
    s.fill("password", PASSWORD);
    s.fill("name", "Otra");
    s.click("database-save");
    s.until("saved", |s| {
        store::connections(&s.dir.0)[0].name == "Otra" && s.shows("database-said")
    });
    assert!(s.says("database-said").contains("llavero"));
    assert!(!s.files().contains(PASSWORD));
}

#[gpui_kit::test]
fn taking_one_away_asks_first(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let mut all = s.fake.keychain.lock().unwrap();
    all.insert("c-1".into(), PASSWORD.into());
    drop(all);
    s.click("database-remove-c-1");
    s.click("database-remove-no");
    assert_eq!(store::connections(&s.dir.0).len(), 1);
    s.click("database-remove-c-1");
    s.click("database-remove-yes");
    s.until("gone", |s| {
        store::connections(&s.dir.0).is_empty() && s.fake.keychain.lock().unwrap().is_empty()
    });
    assert!(!s.shows("database-connection-c-1"));
    assert!(s.shows("database-empty"));
}

#[gpui_kit::test]
fn each_problem_has_words_of_its_own_and_the_servers_below(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let own = || "the server's own".to_string();
    let problems = [
        DbProblem::Unreachable(own()),
        DbProblem::Refused(own()),
        DbProblem::Tls(own()),
        DbProblem::NotReading(own()),
        DbProblem::Query {
            said: own(),
            at: None,
        },
        DbProblem::Lost(own()),
        DbProblem::NoSecret(own()),
        DbProblem::Other(own()),
    ];
    let mut words = HashSet::new();
    s.cx.update(|_, cx| {
        for problem in &problems {
            let (said, below) = problem_said(problem, cx);
            assert_eq!(below, Some(own()), "{problem:?}");
            assert!(!said.contains(&own()) && said.ends_with('.'), "{said}");
            assert!(words.insert(said), "{problem:?} says the same as another");
        }
        let (said, below) = problem_said(&DbProblem::Cancelled, cx);
        assert!(words.insert(said) && below.is_none());
    });
    // One that can't be reached says so where it was asked for.
    *s.fake.shut.lock().unwrap() = Some(problems[0].clone());
    s.click("database-connect-c-1");
    s.until("it says why", |s| s.shows("database-problem"));
    let said = s.says("database-problem");
    assert!(said.starts_with("Nadie contesta ahí."), "{said}");
    assert!(said.ends_with(&own()), "{said}");
    assert!(s.shows("database-connect"), "and it can be asked again");
}
