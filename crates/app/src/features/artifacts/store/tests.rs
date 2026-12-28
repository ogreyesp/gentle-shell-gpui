use std::path::{Path, PathBuf};

use gentle_core::artifacts::{Artifact, Key, MAX_BYTES, SCHEMA};
use serde_json::{Value, json};

use super::{Refusal, bring_pins, get, list, record_name, remove, save};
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
        edits: None,
        folder: "/w".into(),
        session: Some(Path::new("/s").join(file)),
        machine: None,
        conversation: "Plan it".into(),
        created: updated,
        updated,
    }
}

fn keep_edits(data: &Path, which: &Key, edits: Option<Value>) -> std::io::Result<()> {
    super::keep_edits(data, &record_name(&which.file, &which.id), edits)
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

#[test]
fn the_users_edits_stay_until_they_are_taken_out() {
    let dir = TestDir::new();
    let one = artifact("a.jsonl", "plan", 10);
    let some = || Some(json!({"a": 1}));
    assert!(keep_edits(&dir.0, &one.key(), some()).is_err());
    assert!(records(&dir.0).is_empty(), "none is made for them");
    save(&dir.0, &one).unwrap();
    keep_edits(&dir.0, &one.key(), some()).unwrap();
    // The agent goes on.
    save(&dir.0, &artifact("a.jsonl", "plan", 20)).unwrap();
    let now = || get(&dir.0, &one.key()).unwrap();
    assert_eq!((now().edits, now().updated), (some(), 20));
    keep_edits(&dir.0, &one.key(), None).unwrap();
    assert_eq!((now().edits, now().updated), (None, 20));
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
        assert!(keep_edits(&dir.0, &one.key(), None).is_err());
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

/// The user's changes hold the whole of it twice: they are never what makes
/// a record too big, nor what keeps it from following the agent.
#[test]
fn the_users_edits_always_fit() {
    let dir = TestDir::new();
    let mut one = artifact("a.jsonl", "plan", 1);
    one.spec = Value::String("x".repeat(MAX_BYTES as usize / 2));
    save(&dir.0, &one).unwrap();
    let edits = Some(json!({"base": one.spec, "working": one.spec, "from": one.spec}));
    keep_edits(&dir.0, &one.key(), edits.clone()).unwrap();
    save(&dir.0, &one).unwrap();
    assert_eq!(get(&dir.0, &one.key()).unwrap().edits, edits);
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

/// Two copies of the app write at once: every record is there, and the edits
/// one keeps aren't lost to the version the other writes.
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
                    if copy == 0 {
                        save(data, &artifact("a.jsonl", "shared", n + 2)).unwrap();
                    } else {
                        keep_edits(data, of_it, Some(json!(n))).unwrap();
                    }
                    assert!(get(data, of_it).is_some(), "never half of it");
                }
            });
        }
    });
    let now = get(data, of_it).unwrap();
    assert_eq!((now.created, now.updated), (1, 41));
    assert_eq!(now.edits, Some(json!(39)));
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
    let mut one = artifact("a.jsonl", "plan", 10);
    one.edits = Some(json!({"base": 1}));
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
    assert_eq!((kept[0].created, &kept[0].edits), (10, &one.edits));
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

/// A move that was cut short leaves a copy in the old folder: what is crossed
/// out of one doesn't come back from the other.
#[test]
fn what_is_crossed_out_does_not_come_back_from_a_copy() {
    let dir = TestDir::new();
    let data = &dir.0;
    let mut one = artifact("a.jsonl", "plan", 10);
    one.edits = Some(json!({"base": 1}));
    save(data, &one).unwrap();
    let path = records(data).pop().unwrap();
    for copy in ["0000000000000000", "ffffffffffffffff"] {
        let old = data.join("artifacts").join(copy);
        std::fs::create_dir(&old).unwrap();
        std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
    }
    keep_edits(data, &one.key(), None).unwrap();
    assert_eq!(records(data).len(), 1);
    one.edits = None;
    save(data, &one).unwrap();
    assert_eq!(get(data, &one.key()).unwrap().edits, None);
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
