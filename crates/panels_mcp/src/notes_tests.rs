use std::fs;

use super::*;

fn store_in(dir: &tempfile::TempDir) -> NotesStore {
    NotesStore::new(dir.path().join("scratchpad.md"))
}

#[test]
fn missing_file_loads_as_empty() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = store_in(&dir).load().unwrap();
    assert_eq!(loaded.text, "");
    assert_eq!(loaded.stamp, FileStamp::Missing);
}

#[test]
fn save_then_load_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let text = "# Todo\n\n- caf\u{e9} \u{1f980}\n- \u{65e5}\u{672c}\u{8a9e}\n";
    let saved = store.save(text).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.text, text);
    assert_eq!(loaded.stamp, saved);
}

#[test]
fn save_creates_missing_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let store = NotesStore::new(dir.path().join("a").join("b").join("scratchpad.md"));
    store.save("hello").unwrap();
    assert_eq!(store.load().unwrap().text, "hello");
}

#[test]
fn save_replaces_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store.save("a much longer first version").unwrap();
    store.save("short").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("scratchpad.md")).unwrap(),
        "short"
    );
}

#[test]
fn save_leaves_no_temporary_file_behind() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store.save("one").unwrap();
    store.save("two").unwrap();
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("scratchpad.md")]);
}

#[test]
fn save_failure_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "a file, not a directory").unwrap();
    let store = NotesStore::new(blocker.join("scratchpad.md"));
    assert!(store.save("text").is_err());
}

#[test]
fn load_if_changed_skips_an_unchanged_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let stamp = store.save("first").unwrap();
    assert!(store.load_if_changed(Some(&stamp)).unwrap().is_none());

    fs::write(dir.path().join("scratchpad.md"), "edited elsewhere, longer").unwrap();
    let reloaded = store.load_if_changed(Some(&stamp)).unwrap().unwrap();
    assert_eq!(reloaded.text, "edited elsewhere, longer");
}

#[test]
fn load_if_changed_loads_when_nothing_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let loaded = store.load_if_changed(None).unwrap().unwrap();
    assert_eq!(loaded.text, "");
    assert!(
        store
            .load_if_changed(Some(&loaded.stamp))
            .unwrap()
            .is_none()
    );
}

#[test]
fn append_separates_entries_with_newlines() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store.append("first").unwrap();
    assert_eq!(store.load().unwrap().text, "first\n");

    store.save("no newline").unwrap();
    store.append("second\n").unwrap();
    assert_eq!(store.load().unwrap().text, "no newline\nsecond\n");

    let stamp = store.append("third").unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.text, "no newline\nsecond\nthird\n");
    assert_eq!(loaded.stamp, stamp);
}

#[test]
fn replace_once_replaces_a_unique_match() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store.save("one two three").unwrap();
    store.replace_once("two ", "").unwrap();
    assert_eq!(store.load().unwrap().text, "one three");
}

#[test]
fn replace_once_refuses_empty_missing_and_repeated_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store.save("a b a").unwrap();
    assert!(matches!(
        store.replace_once("", "x"),
        Err(ReplaceError::Empty)
    ));
    assert!(matches!(
        store.replace_once("z", "x"),
        Err(ReplaceError::NotFound)
    ));
    assert!(matches!(
        store.replace_once("a", "x"),
        Err(ReplaceError::Ambiguous(2))
    ));
    assert_eq!(store.load().unwrap().text, "a b a");
}
