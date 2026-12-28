use std::path::{Path, PathBuf};

use gentle_core::artifacts::{Artifact, MAX_BYTES, SCHEMA, Unsent};
use serde_json::{Value, json};

use super::{Followed, Refusal, bring_pins, follow, get, list, remove, save};
use crate::TestDir;

/// `id` of the conversation `file`, in the project `/w`.
fn artifact(file: &str, id: &str, updated: u64) -> Artifact {
    Artifact {
        schema: SCHEMA,
        id: id.into(),
        kind: "checklist".into(),
        title: format!("Title of {id}"),
        version: 1,
        spec: json!({"items": ["One"]}),
        unsent: None,
        folder: "/w".into(),
        session: Some(Path::new("/s").join(file)),
        machine: None,
        conversation: "Plan it".into(),
        created: updated,
        updated,
    }
}

fn ids(data: &Path) -> Vec<String> {
    let list = list(data, Path::new("/w"));
    list.into_iter().map(|it| it.id).collect()
}

/// Every file under `dir`.
pub(crate) fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.path() {
            path if path.is_dir() => found.extend(files(&path)),
            path => found.push(path),
        }
    }
    found.sort();
    found
}

/// The records' files: `<folder>/<name>.json`.
fn records(data: &Path) -> Vec<PathBuf> {
    let root = data.join("artifacts");
    let mut found = files(&root);
    found.retain(|path| path.parent() != Some(&root));
    found
}

#[test]
fn each_is_found_by_its_conversation_and_its_id() {
    let dir = TestDir::new();
    let data = &dir.0;
    assert_eq!(list(data, Path::new("/w")), []);
    let (a, b) = (
        artifact("a.jsonl", "plan", 10),
        artifact("b.jsonl", "plan", 30),
    );
    let mut other = artifact("c.jsonl", "plan", 20);
    other.folder = "/elsewhere".into();
    for one in [&a, &b, &other] {
        save(data, one).unwrap();
    }
    let both = [b.clone(), a.clone()];
    assert_eq!(list(data, Path::new("/w")), both, "the last updated first");
    assert_eq!(list(data, Path::new("/elsewhere")), [other]);
    assert_eq!(get(data, &a.key()), Some(a.clone()));

    // Saved again, it is the same one, from when it was first.
    let mut again = artifact("a.jsonl", "plan", 40);
    (again.version, again.title) = (2, "Another".into());
    save(data, &again).unwrap();
    again.created = 10;
    assert_eq!(list(data, Path::new("/w")), [again.clone(), b]);

    remove(data, &again.key()).unwrap();
    assert_eq!((ids(data).len(), get(data, &again.key())), (1, None));
    remove(data, &again.key()).unwrap();
}

/// A record follows its conversation, and is written only when it is there
/// and shows something else.
#[test]
fn a_record_follows_only_when_there_is_one() {
    let dir = TestDir::new();
    let data = &dir.0;
    let mut now = artifact("a.jsonl", "plan", 10);
    assert_eq!(follow(data, &now, false).unwrap(), Followed::Gone);
    assert!(records(data).is_empty(), "none is made");
    save(data, &now).unwrap();
    let was = now.clone();
    now.updated = 20;
    assert_eq!(follow(data, &now, false).unwrap(), Followed::Same);
    assert_eq!(get(data, &now.key()), Some(was));
    // The user changes something: the version is the same one.
    (now.unsent, now.conversation) = (Some(Unsent::Here), String::new());
    now.spec = json!({"items": ["One", "Mine"]});
    assert_eq!(follow(data, &now, false).unwrap(), Followed::Written);
    let kept = get(data, &now.key()).unwrap();
    assert_eq!((kept.created, kept.updated), (10, 20));
    assert_eq!((&kept.spec, kept.unsent), (&now.spec, now.unsent));
    assert_eq!(kept.conversation, "Plan it", "it has no title yet");
    // Closed by the agent, its conversation doesn't have it any more: what is
    // here stays, but for a later version.
    let mut closed = artifact("a.jsonl", "plan", 30);
    assert_eq!(follow(data, &closed, true).unwrap(), Followed::Same);
    assert_eq!(get(data, &now.key()), Some(kept));
    closed.version = 2;
    assert_eq!(follow(data, &closed, true).unwrap(), Followed::Written);
    assert_eq!(get(data, &now.key()).unwrap().unsent, None);
}

/// Another app, stopped halfway, holds the library: all of those that write
/// wait for it together, not one after another.
#[test]
fn who_waits_does_not_wait_again() {
    let dir = TestDir::new();
    let data = &dir.0;
    save(data, &artifact("a.jsonl", "plan", 1)).unwrap();
    let lock = std::fs::File::options()
        .write(true)
        .open(data.join("artifacts/lock"))
        .unwrap();
    lock.lock().unwrap();
    let from = std::time::Instant::now();
    for id in ["a", "b", "c", "d"] {
        save(data, &artifact("a.jsonl", id, 1)).unwrap();
    }
    let took = from.elapsed();
    assert!(took >= super::PATIENCE, "it waits: {took:?}");
    assert!(took < super::PATIENCE + super::PATIENCE / 2, "{took:?}");
    drop(lock);
    // Free again, the next one waits for as long.
    save(data, &artifact("a.jsonl", "e", 1)).unwrap();
    assert_eq!(ids(data).len(), 6);
    let busy = super::kept::hold(&super::BUSY);
    let since = busy.as_ref().and_then(|busy| busy.get(&super::root(data)));
    assert_eq!(since, None);
}

/// Whatever a conversation's file or a surface is called.
#[test]
fn no_name_leaves_the_folder() {
    let dir = TestDir::new();
    let data = dir.0.join("data");
    let names = [
        "../../../x",
        "/etc/passwd",
        "..",
        "",
        "a/b",
        "C:\\x",
        "ñ\u{0}\n",
        "CON",
        "x.json",
    ];
    for name in names {
        let mut one = artifact("a.jsonl", name, 1);
        one.session = Some(PathBuf::from("/s").join(name));
        save(&data, &one).unwrap();
        assert_eq!(get(&data, &one.key()), Some(one));
    }
    save(&data, &artifact("a.jsonl", &"x".repeat(5000), 1)).unwrap();
    let written = records(&data);
    assert_eq!(written.len(), names.len() + 1);
    let hex = |name: &str| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
    for path in &written {
        let path = path.strip_prefix(data.join("artifacts")).unwrap();
        let parts: Vec<&str> = path.iter().map(|part| part.to_str().unwrap()).collect();
        assert_eq!(parts.len(), 2, "{path:?}");
        let name = parts[1].strip_suffix(".json");
        assert!(hex(parts[0]) && name.is_some_and(hex), "{path:?}");
    }
    let beside = std::fs::read_dir(&dir.0).unwrap().count();
    assert_eq!(beside, 1, "nothing beside it");
}

/// Damaged, or from a newer app: it isn't shown, and nothing is lost of it.
#[test]
fn one_it_cannot_read_is_left_as_it_is() {
    let dir = TestDir::new();
    let one = artifact("a.jsonl", "plan", 1);
    save(&dir.0, &one).unwrap();
    let at = records(&dir.0).pop().expect("its record");
    save(&dir.0, &artifact("a.jsonl", "two", 1)).unwrap();
    let mut newer = serde_json::to_value(&one).unwrap();
    newer["schema"] = json!(SCHEMA + 1);
    for text in ["{", "", "[]", &newer.to_string()] {
        std::fs::write(&at, text).unwrap();
        assert_eq!(ids(&dir.0), ["two"], "{text}");
        assert_eq!(get(&dir.0, &one.key()), None);
        assert!(matches!(save(&dir.0, &one), Err(Refusal::Io(_))), "{text}");
        assert!(follow(&dir.0, &one, false).is_err());
        assert!(remove(&dir.0, &one.key()).is_err());
        assert_eq!(std::fs::read_to_string(&at).unwrap(), text);
    }
    // A file of somebody else's is no record.
    let text = serde_json::to_string(&one).unwrap();
    std::fs::write(at.with_file_name("notes.json"), &text).unwrap();
    std::fs::write(at.with_file_name("0123456789abcdef.json"), &text).unwrap();
    std::fs::write(dir.0.join("artifacts").join("readme.txt"), "x").unwrap();
    assert_eq!(ids(&dir.0), ["two"]);
}

#[test]
fn one_that_is_too_big_changes_nothing() {
    let dir = TestDir::new();
    let one = artifact("a.jsonl", "plan", 1);
    save(&dir.0, &one).unwrap();
    let mut big = artifact("a.jsonl", "plan", 2);
    big.spec = Value::String("x".repeat(MAX_BYTES as usize));
    match save(&dir.0, &big) {
        Err(Refusal::TooBig { size }) => assert!(size > MAX_BYTES && size < MAX_BYTES + 1000),
        other => panic!("{other:?}"),
    }
    assert_eq!(list(&dir.0, Path::new("/w")), [one]);
    assert_eq!(records(&dir.0).len(), 1, "nothing half written");
}

/// The folder is the same one through a link to it, and after it is gone.
#[cfg(unix)]
#[test]
fn a_folder_reached_another_way_is_the_same_project() {
    let dir = TestDir::new();
    let real = dunce::canonicalize(&dir.0).unwrap().join("real");
    let link = dir.0.join("link");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut one = artifact("a.jsonl", "plan", 1);
    one.folder = link.clone();
    save(&dir.0, &one).unwrap();
    let kept = list(&dir.0, &real);
    assert_eq!(kept.len(), 1);
    assert_eq!(list(&dir.0, &link), kept);
    assert_eq!(get(&dir.0, &one.key()).as_ref(), Some(&kept[0]));
    std::fs::remove_dir(&real).unwrap();
    assert_eq!(list(&dir.0, &kept[0].folder), kept);
    assert_eq!(get(&dir.0, &kept[0].key()).as_ref(), Some(&kept[0]));
}

/// Two copies of the app write at once: every record is there, and whole.
#[test]
fn two_at_once_lose_nothing() {
    let dir = TestDir::new();
    let data = &dir.0;
    let shared = artifact("a.jsonl", "shared", 1);
    save(data, &shared).unwrap();
    let of_it = &shared.key();
    std::thread::scope(|scope| {
        for copy in 0..2 {
            scope.spawn(move || {
                for n in 0..40 {
                    save(data, &artifact("a.jsonl", &format!("{copy}-{n}"), 1)).unwrap();
                    let mut one = artifact("a.jsonl", "shared", n + 2);
                    one.version = copy * 100 + n;
                    match copy {
                        0 => save(data, &one).unwrap(),
                        _ => assert_eq!(follow(data, &one, false).unwrap(), Followed::Written),
                    }
                    assert!(get(data, of_it).is_some(), "never half of it");
                }
            });
        }
    });
    let now = get(data, of_it).unwrap();
    assert_eq!((now.created, now.updated), (1, 41));
    assert_eq!(now.version % 100, 39, "the last of one or of the other");
    assert_eq!(ids(data).len(), 81);
    assert_eq!(records(data).len(), 81, "nothing half written stays");
}

/// A session file in which the agent showed `surfaces`.
pub(crate) fn conversation(path: &Path, cwd: &str, surfaces: &[Value]) {
    let mut lines = vec![
        json!({"type": "session", "version": 3, "id": "s", "cwd": cwd,
        "timestamp": "2026-01-01T00:00:00.000Z"}),
    ];
    let mut messages = vec![json!({"role": "user", "content": "plan it"})];
    for (ix, details) in surfaces.iter().enumerate() {
        let id = format!("t{ix}");
        let args = json!({"action": "show", "id": details["id"], "kind": details["kind"]});
        messages.push(
            json!({"role": "assistant", "stopReason": "toolUse", "content": [
            {"type": "toolCall", "id": id, "name": gentle_core::genui::TOOL, "arguments": args}]}),
        );
        messages.push(
            json!({"role": "toolResult", "toolCallId": id, "isError": false,
            "content": [{"type": "text", "text": "ok"}], "details": details}),
        );
    }
    for (ix, message) in messages.into_iter().enumerate() {
        let parent = ix.checked_sub(1).map(|ix| ix.to_string());
        lines.push(
            json!({"type": "message", "id": ix.to_string(), "parentId": parent, "message": message}),
        );
    }
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, text).unwrap();
}

pub(crate) fn checklist(id: &str, version: u64) -> Value {
    json!({"id": id, "version": version, "kind": "checklist", "title": format!("The {id}"),
        "spec": {"items": [format!("Step {version}")]}})
}

/// What was pinned before there was a library goes in once, as its
/// conversation has it now: taken out later, it doesn't come back.
#[test]
fn the_pins_there_were_go_in_once() {
    let dir = TestDir::new();
    let (a, deleted) = (dir.0.join("a.jsonl"), dir.0.join("deleted.jsonl"));
    let closed = json!({"id": "old", "version": 4, "kind": "checklist", "closed": true});
    let shown = [
        checklist("plan", 1),
        checklist("old", 3),
        checklist("mine", 1),
        checklist("plan", 2),
        closed,
    ];
    conversation(&a, "/w", &shown);
    let pins = json!({"sessions": {
        a.to_str().unwrap(): ["plan", "app:todo-board", "gone", "old"],
        deleted.to_str().unwrap(): ["plan"],
        "/unseen/by/this/computer/b.jsonl": ["plan"],
    }});
    std::fs::write(dir.0.join("genui-pins.json"), pins.to_string()).unwrap();
    assert_eq!(bring_pins(&dir.0), 2);
    let mut kept = list(&dir.0, Path::new("/w"));
    kept.sort_by(|a, b| a.id.cmp(&b.id));
    let what: Vec<_> = kept.iter().map(|it| (it.id.as_str(), it.version)).collect();
    assert_eq!(what, [("old", 3), ("plan", 2)], "the last one it showed");
    let plan = &kept[1];
    assert_eq!(
        (plan.title.as_str(), plan.kind.as_str()),
        ("The plan", "checklist")
    );
    assert_eq!(plan.spec, json!({"items": ["Step 2"]}));
    assert_eq!(plan.session.as_ref(), Some(&a));
    assert_eq!(plan.conversation, "plan it");

    for one in &kept {
        remove(&dir.0, &one.key()).unwrap();
    }
    assert_eq!((bring_pins(&dir.0), ids(&dir.0).len()), (0, 0), "only once");
}

/// They go in with the changes that weren't sent and their conversation keeps,
/// done over what the agent showed since.
#[test]
fn the_pins_there_were_go_in_with_their_changes() {
    let dir = TestDir::new();
    let a = dir.0.join("a.jsonl");
    let list = |version: u64, items: Value| {
        json!({"id": "plan", "version": version, "kind": "checklist", "title": "Plan",
            "spec": {"items": items}})
    };
    let first = json!([{"id": "one", "label": "One"}]);
    let more = json!([{"id": "one", "label": "One"}, {"id": "two", "label": "Two"}]);
    conversation(&a, "/w", &[list(1, first.clone()), list(2, more)]);
    let pins = json!({"sessions": {a.to_str().unwrap(): ["plan"]}});
    std::fs::write(dir.0.join("genui-pins.json"), pins.to_string()).unwrap();
    let entry = json!({"kind": "checklist", "version": 1, "base": {"items": first},
        "working": {"items": [{"id": "one", "label": "Mine"}]}});
    let edits = json!({"sessions": {a.to_str().unwrap(): {"plan": entry}}});
    std::fs::write(dir.0.join("genui-edits.json"), edits.to_string()).unwrap();
    assert_eq!(bring_pins(&dir.0), 1);
    let kept = super::list(&dir.0, Path::new("/w")).remove(0);
    let labels: Vec<_> = [0, 1]
        .map(|at| kept.spec["items"][at]["label"].clone())
        .into();
    assert_eq!((kept.version, kept.unsent), (2, Some(Unsent::Here)));
    assert_eq!(labels, ["Mine", "Two"]);
}

/// One whose record can't be read doesn't keep the rest from going in, nor
/// from being done: what is taken out later doesn't come back at each start.
#[test]
fn a_broken_record_among_the_pins_is_passed_over() {
    let dir = TestDir::new();
    let a = dir.0.join("a.jsonl");
    let ids = ["plan", "map", "two", "last"];
    conversation(&a, "/w", &ids.map(|id| checklist(id, 1)));
    save(&dir.0, &artifact("a.jsonl", "plan", 1)).unwrap();
    let broken = records(&dir.0).pop().expect("its record");
    std::fs::write(&broken, "{").unwrap();
    let pins = json!({"sessions": {a.to_str().unwrap(): ids}});
    std::fs::write(dir.0.join("genui-pins.json"), pins.to_string()).unwrap();
    assert_eq!(bring_pins(&dir.0), 3);
    for one in list(&dir.0, Path::new("/w")) {
        remove(&dir.0, &one.key()).unwrap();
    }
    for _ in 0..3 {
        assert_eq!((bring_pins(&dir.0), records(&dir.0).len()), (0, 1));
    }
    assert_eq!(std::fs::read_to_string(&broken).unwrap(), "{");
}

/// One that can't be written now waits for its conversation.
#[cfg(unix)]
#[test]
fn a_pin_that_cannot_be_written_waits() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TestDir::new();
    let a = dir.0.join("a.jsonl");
    conversation(&a, "/w", &[checklist("plan", 1)]);
    let mut other = artifact("b.jsonl", "plan", 1);
    save(&dir.0, &other).unwrap();
    other.id = "x".into();
    let shelf = records(&dir.0).pop().unwrap();
    let shelf = shelf.parent().unwrap();
    let allow =
        |mode| std::fs::set_permissions(shelf, std::fs::Permissions::from_mode(mode)).unwrap();
    let pins = json!({"sessions": {a.to_str().unwrap(): ["plan"]}});
    std::fs::write(dir.0.join("genui-pins.json"), pins.to_string()).unwrap();
    allow(0o500);
    let writable = save(&dir.0, &other).is_ok();
    assert_eq!(bring_pins(&dir.0), usize::from(writable));
    allow(0o700);
    if !writable {
        assert_eq!(super::pins::waiting(&dir.0, "a.jsonl"), ["plan"]);
        assert_eq!(bring_pins(&dir.0), 0, "done");
    }
}

/// The conversation goes on in another folder: its record goes along, with
/// what it had, and is one all the time.
#[test]
fn it_goes_to_the_folder_it_is_saved_in() {
    let dir = TestDir::new();
    let data = &dir.0;
    let one = artifact("a.jsonl", "plan", 10);
    save(data, &one).unwrap();
    let there = |folder: &str| list(data, Path::new(folder));
    let mut other = artifact("a.jsonl", "plan", 20);
    other.folder = "/elsewhere".into();
    save(data, &other).unwrap();
    let kept = there("/elsewhere");
    assert_eq!(
        (there("/w").len(), kept.len(), records(data).len()),
        (0, 1, 1)
    );
    assert_eq!(kept[0].created, 10);
    // Known by its old folder too: a pane open since before.
    assert_eq!(get(data, &one.key()).as_ref(), Some(&kept[0]));
    // Halfway there was a copy in each: the last one is it.
    let old = data.join("artifacts/0123456789abcdef");
    std::fs::create_dir(&old).unwrap();
    let path = records(data).pop().unwrap();
    std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
    other.updated = 30;
    save(data, &other).unwrap();
    assert_eq!(
        (records(data).len(), there("/elsewhere")[0].updated),
        (1, 30)
    );
    remove(data, &one.key()).unwrap();
    assert_eq!(records(data).len(), 0);
}

/// A move that was cut short leaves a copy in the old folder: following goes
/// on in one, and the others go.
#[test]
fn what_a_copy_has_does_not_come_back() {
    let dir = TestDir::new();
    let data = &dir.0;
    let mut one = artifact("a.jsonl", "plan", 10);
    one.unsent = Some(Unsent::Here);
    save(data, &one).unwrap();
    let path = records(data).pop().unwrap();
    for copy in ["0000000000000000", "ffffffffffffffff"] {
        let old = data.join("artifacts").join(copy);
        std::fs::create_dir(&old).unwrap();
        std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
    }
    one.unsent = None;
    assert_eq!(follow(data, &one, false).unwrap(), Followed::Written);
    assert_eq!(records(data).len(), 1);
    assert_eq!(get(data, &one.key()), Some(one));
}

/// One saved meanwhile isn't written over, and a list that can't be read now
/// is read the next time.
#[test]
fn the_pins_there_were_write_over_nothing() {
    let dir = TestDir::new();
    let a = dir.0.join("a.jsonl");
    conversation(&a, "/w", &[checklist("plan", 1), checklist("map", 1)]);
    let mut newer = artifact("a.jsonl", "plan", 9);
    newer.version = 7;
    save(&dir.0, &newer).unwrap();
    let pins = dir.0.join("genui-pins.json");
    std::fs::create_dir(&pins).unwrap();
    assert_eq!(bring_pins(&dir.0), 0);
    std::fs::remove_dir(&pins).unwrap();
    let kept = json!({"sessions": {a.to_str().unwrap(): ["plan", "map"]}});
    std::fs::write(&pins, kept.to_string()).unwrap();
    assert_eq!(bring_pins(&dir.0), 1);
    assert_eq!(get(&dir.0, &newer.key()), Some(newer));
    assert_eq!(ids(&dir.0).len(), 2);
}

/// A file from before the pins that were seen were noted: those there are
/// were, since nobody can tell them from those taken out; the next aren't.
#[test]
fn an_older_note_of_the_pins_brings_none_back() {
    let dir = TestDir::new();
    let data = &dir.0;
    std::fs::create_dir(data.join("artifacts")).unwrap();
    let note = data.join("artifacts/pins.json");
    std::fs::write(
        &note,
        r#"{"schema": 1, "waiting": {"far.jsonl": ["plan"]}}"#,
    )
    .unwrap();
    let pinned = |ids: &[&str]| {
        let pins = json!({"sessions": {"/s/a.jsonl": ids, "/far/far.jsonl": ["plan"]}});
        std::fs::write(data.join("genui-pins.json"), pins.to_string()).unwrap();
    };
    let new = |file: &str| super::pins::unseen(data, file);
    pinned(&["plan"]);
    assert!(new("a.jsonl").is_empty(), "not until it is noted");
    assert_eq!(bring_pins(data), 0);
    pinned(&["plan", "map", "app:todo"]);
    assert_eq!(bring_pins(data), 0, "only once");
    assert_eq!(new("a.jsonl"), ["map"]);
    assert_eq!(super::pins::waiting(data, "far.jsonl"), ["plan"]);
    // Kept and taken out: not any more, until it is pinned anew.
    let map = artifact("a.jsonl", "map", 1);
    save(data, &map).unwrap();
    remove(data, &map.key()).unwrap();
    assert!(new("a.jsonl").is_empty());
}
