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
    let address = format!("postgres://ana:{PASSWORD}@casa.example:6543/libros");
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

/// Pasted in the field of the server, as many people do: at once, and saying
/// it.
#[gpui_kit::test]
fn an_address_in_the_servers_field_is_taken_apart(cx: &mut TestAppContext) {
    for field in ["host", "name"] {
        let mut s = screen(cx);
        s.click("database-new");
        let address = format!("postgres://ana:{PASSWORD}@casa.example/libros");
        s.cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(address));
        s.click(&format!("database-field-{field}"));
        s.keys("secondary-v");
        let tree = s.tree().to_string();
        assert!(!tree.contains(PASSWORD), "its password was in sight");
        assert!(tree.contains("casa.example") && !tree.contains("://"));
        assert!(s.says("database-form-said").contains("en su campo"));
    }
}

/// Written by hand it is one only at its end: until then nothing is taken,
/// and what the other fields had and it doesn't say stays.
#[gpui_kit::test]
fn an_address_written_by_hand_loses_nothing(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    s.fill("user", "eva");
    s.fill("password", PASSWORD);
    s.fill("database", "libros");
    s.fill("host", "postgres://");
    // Left halfway, it is still there, and it is said.
    s.click("database-field-port");
    assert!(s.says("database-form-said").contains("Servidor"));
    s.write("7000");
    let tree = s.tree().to_string();
    assert!(
        tree.contains("postgres://") && tree.contains("eva"),
        "{tree}"
    );
    s.fill("host", "postgres://casa.example");
    let tree = s.tree().to_string();
    assert!(
        tree.contains("postgres://casa.example"),
        "it was taken: {tree}"
    );
    s.keys("enter");
    let tree = s.tree().to_string();
    assert!(!tree.contains("://"), "{tree}");
    assert!(s.says("database-form-said").contains("en su campo"));
    // To be looked at first.
    assert_eq!(store::connections(&s.dir.0).len(), 1);
    s.click("database-save");
    s.until("saved", |s| store::connections(&s.dir.0).len() == 2);
    let own = store::connections(&s.dir.0).pop().unwrap();
    assert_eq!((&*own.host, own.port), ("casa.example", Some(7_000)));
    assert_eq!((&*own.user, &*own.database), ("eva", "libros"));
    let kept = s.fake.keychain.lock().unwrap().get(&own.id).cloned();
    assert_eq!(kept.as_deref(), Some(PASSWORD));
}

#[gpui_kit::test]
fn a_whole_address_written_by_hand_is_taken_on_leaving_it(cx: &mut TestAppContext) {
    for field in ["host", "name", "database"] {
        let mut s = screen(cx);
        s.click("database-new");
        s.fill(
            field,
            &format!("postgres://ana:{PASSWORD}@casa.example:6543/libros"),
        );
        s.click("database-field-user");
        let tree = s.tree().to_string();
        assert!(!tree.contains(PASSWORD), "{field}: in sight");
        assert!(!tree.contains("://"), "{field}: {tree}");
        for part in ["casa.example", "6543", "ana", "libros"] {
            assert!(tree.contains(part), "{field}: {part} was lost");
        }
        s.click("database-save");
        s.until("saved", |s| store::connections(&s.dir.0).len() == 2);
        assert!(!s.files().contains(PASSWORD));
        let own = store::connections(&s.dir.0).pop().unwrap();
        assert!(!own.name.is_empty());
        assert_eq!((&*own.host, own.port), ("casa.example", Some(6_543)));
    }
}

/// Neither PostgreSQL nor MySQL would find a server called so.
#[gpui_kit::test]
fn a_port_written_with_its_server_goes_to_its_field(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    s.fill("host", "db.example.com:5433");
    s.click("database-field-user");
    let said = s.says("database-form-said");
    assert!(said.contains("5433") && said.contains("Puerto"), "{said}");
    // One that takes the place of another has to be looked at.
    s.fill("host", "[::1]:5434");
    s.keys("enter");
    let said = s.says("database-form-said");
    assert!(said.contains("5434"), "{said}: {}", s.tree());
    assert_eq!(store::connections(&s.dir.0).len(), 1);
    // The same one again is nothing new: it is saved.
    s.fill("host", "[::1]:5434");
    s.keys("enter");
    s.until("saved", |s| store::connections(&s.dir.0).len() == 2);
    let own = store::connections(&s.dir.0).pop().unwrap();
    assert_eq!((&*own.host, own.port), ("::1", Some(5_434)));
}

/// A name with a colon is only a name, also while it is written.
#[gpui_kit::test]
fn a_name_with_a_colon_stays(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    s.fill("host", "casa.example");
    for name in ["Compass: north", "Pass: the good one"] {
        s.fill("name", name);
        assert!(s.tree().to_string().contains(name), "{name}");
        assert!(!s.shows("database-form-said"), "{name}");
    }
    // What isn't told while it is written is told when it would be saved.
    for (field, text) in [("user", "ana/hunter2@casa"), ("name", "pw hunter2")] {
        s.fill(field, text);
        s.click("database-save");
        let said = s.says("database-form-said");
        assert!(said.contains("contraseña"), "{field}: {said}");
        assert!(!s.tree().to_string().contains("hunter2"), "{field}");
    }
    assert_eq!(store::connections(&s.dir.0).len(), 1);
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
        ("name", "mysql://", "Nombre"),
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

/// The user of a MongoDB may live in another database than the one asked: it
/// has a field of its own, and only there.
#[gpui_kit::test]
fn mongo_asks_which_database_knows_the_user(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    for (engine, shows) in [
        ("postgres", false),
        ("mysql", false),
        ("sqlite", false),
        ("mongo", true),
    ] {
        s.click(&format!("database-engine-{engine}"));
        assert_eq!(s.shows("database-field-auth"), shows, "{engine}");
    }
    let tree = s.tree().to_string();
    assert!(
        tree.contains("Base de datos de autenticación (opcional)"),
        "{tree}"
    );
    assert!(tree.contains("admin si está vacío"), "{tree}");
    s.fill("host", "casa.example");
    // Guarded as the others.
    let before = s.files();
    s.fill("auth", &format!("admin&password={PASSWORD}"));
    let said = s.says("database-form-said");
    assert!(
        said.contains("Base de datos de autenticación") && said.contains("contraseña"),
        "{said}"
    );
    assert!(!s.tree().to_string().contains(PASSWORD));
    s.fill("auth", "admin?tls=true");
    s.click("database-save");
    let said = s.says("database-form-said");
    assert!(said.contains("Base de datos de autenticación"), "{said}");
    assert_eq!(s.files(), before);
    // Kept, shown again, and what goes to the driver.
    s.fill("auth", " usuarios ");
    s.click("database-save");
    s.until("saved", |s| store::connections(&s.dir.0).len() == 2);
    let own = store::connections(&s.dir.0).pop().unwrap();
    assert_eq!((&*own.auth, &*own.database), ("usuarios", ""));
    s.click("database-list");
    s.click(&format!("database-edit-{}", own.id));
    assert!(s.tree().to_string().contains("usuarios"));
    s.click("database-try");
    s.until("tried", |s| !s.fake.connects.lock().unwrap().is_empty());
    assert_eq!(s.fake.connects.lock().unwrap()[0].0.auth, "usuarios");
    // An address that doesn't say it leaves it, and one that does puts it.
    for (address, auth) in [
        ("mongodb://eva@otra.example", "usuarios"),
        ("mongodb://eva@otra.example/?authSource=gente", "gente"),
    ] {
        let item = gpui_kit::ClipboardItem::new_string(address.into());
        s.cx.write_to_clipboard(item);
        s.click("database-paste");
        assert!(s.tree().to_string().contains(auth), "{address}");
    }
    // What another engine doesn't ask for isn't kept.
    s.click("database-engine-mysql");
    s.click("database-save");
    s.until("saved", |s| {
        store::connections(&s.dir.0)[1].engine == Some(Engine::MySql)
    });
    assert_eq!(store::connections(&s.dir.0)[1].auth, "");
}

#[gpui_kit::test]
fn a_user_mongo_doesnt_know_may_live_in_another_database(cx: &mut TestAppContext) {
    let hint = "puede estar en otra base de datos";
    let mut s = screen(cx);
    *s.fake.password.lock().unwrap() = Some(PASSWORD.into());
    s.click("database-new");
    s.fill("host", "casa.example");
    s.fill("user", "ana");
    s.fill("password", "otra");
    let tries = |s: &mut Screen| {
        s.click("database-try");
        s.until("it fails", |s| s.shows("database-problem"));
        s.says("database-problem")
    };
    let said = tries(&mut s);
    assert!(!said.contains(hint), "PostgreSQL: {said}");
    s.click("database-engine-mongo");
    let said = tries(&mut s);
    assert!(
        said.starts_with("El usuario o la contraseña no valen.") && said.contains(hint),
        "{said}"
    );
    assert!(said.contains("password authentication failed"), "{said}");
    s.fill("auth", "usuarios");
    let said = tries(&mut s);
    assert!(!said.contains(hint), "it was said which: {said}");
    // Another problem isn't of the user.
    s.fill("auth", "");
    s.keys("backspace");
    *s.fake.shut.lock().unwrap() = Some(DbProblem::Unreachable("nobody".into()));
    let said = tries(&mut s);
    assert!(!said.contains(hint), "{said}");
    // Connecting says it too.
    s.click("database-save");
    s.until("saved", |s| s.shows("database-connect"));
    s.click("database-connect");
    s.until("it fails", |s| s.shows("database-problem"));
    let said = s.says("database-problem");
    assert!(said.contains(hint), "{said}");
}

/// Whose password can't be told apart: nothing of it is taken.
#[gpui_kit::test]
fn an_ambiguous_address_is_said(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("database-new");
    let address = format!("postgres://ana:{PASSWORD}@x?y@casa.example/libros");
    s.cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(address.clone()));
    s.click("database-paste");
    assert!(s.says("database-form-said").contains("%40"));
    s.click("database-field-host");
    s.keys("secondary-v");
    let said = s.says("database-form-said");
    assert!(said.contains("%40") && said.contains("Servidor"), "{said}");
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

#[cfg(unix)]
#[gpui_kit::test]
fn queries_that_cant_be_read_nor_put_aside_are_said(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let s = screen(cx);
    let folder = s.dir.0.join("database");
    std::fs::write(folder.join("open.json"), "{").unwrap();
    let may = |mode| std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode)).unwrap();
    may(0o500);
    let mut s = s.again(cx);
    let said = s.says("database-said");
    may(0o700);
    assert!(said.contains("Siguen en open.json"), "{said}");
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

/// It isn't that the password is wrong: nobody read it.
#[gpui_kit::test]
fn a_keychain_that_says_no_is_said(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.no_keychain.lock().unwrap() = true;
    *s.fake.password.lock().unwrap() = Some(PASSWORD.into());
    let is_said = |s: &mut Screen| {
        let said = s.says("database-problem");
        assert!(
            said.contains("llavero") && said.contains("no secret service"),
            "{said}"
        );
    };
    s.click("database-edit-c-1");
    s.click("database-try");
    s.until("why", |s| s.shows("database-problem"));
    is_said(&mut s);
    s.click("database-form-cancel");
    s.click("database-connect-c-1");
    s.until("it asks", |s| s.shows("database-field-ask"));
    is_said(&mut s);
    // Nor is it wrong when there is none.
    *s.fake.no_keychain.lock().unwrap() = false;
    s.click("database-connect");
    s.until("there is none", |s| {
        s.shows("database-problem") && s.says("database-problem").starts_with("No hay ninguna")
    });
    assert!(s.shows("database-field-ask"));
    // One that was read and isn't good is still that.
    *s.fake.no_keychain.lock().unwrap() = false;
    s.fill("ask", "otra");
    s.keys("enter");
    s.until("it isn't good", |s| {
        s.says("database-problem")
            .starts_with("El usuario o la contraseña")
    });
    // A server that wants none opens all the same.
    *s.fake.no_keychain.lock().unwrap() = true;
    *s.fake.password.lock().unwrap() = None;
    s.click("database-connect");
    s.until("its tables", |s| s.shows("database-row-0"));
}

/// He goes away from the form while the system asks him about the keychain,
/// and then says yes.
#[gpui_kit::test]
fn a_form_cancelled_while_the_keychain_asks_leaves_nothing(cx: &mut TestAppContext) {
    for known in [false, true] {
        let mut s = screen(cx);
        match known {
            true => s.click("database-edit-c-1"),
            false => s.click("database-new"),
        }
        s.fill("name", "Otra");
        s.fill("host", "casa.example");
        s.fill("password", PASSWORD);
        let cancel = s.at("database-form-cancel").center();
        let mut own = s.cx.clone();
        MEANWHILE.set(Some(Box::new(move || {
            own.simulate_event(gpui_kit::MouseDownEvent {
                position: cancel,
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            });
            own.simulate_event(gpui_kit::MouseUpEvent {
                position: cancel,
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            });
        })));
        s.click("database-save");
        s.wait(100);
        assert!(!s.shows("database-save"), "{known}: it was cancelled");
        assert!(s.shows("database-connection-c-1"));
        assert_eq!(store::connections(&s.dir.0), [saved()], "{known}");
        let kept = s.fake.keychain.lock().unwrap().clone();
        assert!(kept.is_empty(), "{known}: a password of nothing");
        assert!(!s.tree().to_string().contains("Otra"));
    }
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
        DbProblem::Console(own()),
        DbProblem::Json {
            so: own(),
            at: None,
        },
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
