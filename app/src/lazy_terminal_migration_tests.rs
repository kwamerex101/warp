use std::fs;
use std::os::unix::net::UnixListener;

use super::*;

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn migration_plans_nothing_without_legacy_data() {
    let home = tempfile::tempdir().unwrap();

    assert_eq!(pending_copies(home.path()), vec![]);
}

#[test]
fn migration_plans_each_existing_legacy_path() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join(".warp-oss/settings.toml"), "a");
    write(
        &home
            .path()
            .join("Library/Application Support/dev.warp.WarpOss/warp.sqlite"),
        "b",
    );

    let pending = pending_copies(home.path());

    assert_eq!(
        pending,
        vec![
            PendingCopy {
                from: home.path().join(".warp-oss"),
                to: home.path().join(".lazy-terminal"),
            },
            PendingCopy {
                from: home
                    .path()
                    .join("Library/Application Support/dev.warp.WarpOss"),
                to: home
                    .path()
                    .join("Library/Application Support/dev.lazyterminal.LazyTerminal"),
            },
        ]
    );
}

#[test]
fn migration_skips_pairs_whose_new_path_exists() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join(".warp-oss/settings.toml"), "old");
    write(&home.path().join(".lazy-terminal/settings.toml"), "new");

    assert_eq!(pending_copies(home.path()), vec![]);
}

#[test]
fn migration_copies_tree_and_leaves_source_untouched() {
    let home = tempfile::tempdir().unwrap();
    let from = home.path().join(".warp-oss");
    let to = home.path().join(".lazy-terminal");
    write(&from.join("settings.toml"), "theme = 1");
    write(&from.join("skills/one/SKILL.md"), "skill");
    symlink("settings.toml", from.join("link")).unwrap();

    copy_path(&from, &to).unwrap();

    assert_eq!(
        fs::read_to_string(to.join("settings.toml")).unwrap(),
        "theme = 1"
    );
    assert_eq!(
        fs::read_to_string(to.join("skills/one/SKILL.md")).unwrap(),
        "skill"
    );
    assert_eq!(
        fs::read_link(to.join("link")).unwrap(),
        Path::new("settings.toml")
    );
    assert_eq!(
        fs::read_to_string(from.join("settings.toml")).unwrap(),
        "theme = 1"
    );
    assert!(!home.path().join(".lazy-terminal.migrating").exists());
}

#[test]
fn migration_skips_locks_and_sockets() {
    let home = tempfile::tempdir().unwrap();
    let from = home.path().join("old");
    let to = home.path().join("new");
    write(&from.join("keep.txt"), "x");
    write(&from.join("SingletonLock"), "x");
    write(&from.join("db.lock"), "x");
    write(&from.join("nested/SingletonCookie"), "x");
    let _listener = UnixListener::bind(from.join("agent.sock")).unwrap();
    let _plain_socket = UnixListener::bind(from.join("s1")).unwrap();

    copy_path(&from, &to).unwrap();

    assert!(to.join("keep.txt").exists());
    assert!(to.join("nested").is_dir());
    for skipped in [
        "SingletonLock",
        "db.lock",
        "nested/SingletonCookie",
        "agent.sock",
        "s1",
    ] {
        assert!(!to.join(skipped).exists(), "{skipped} should be skipped");
    }
}

#[test]
fn migration_copies_single_file() {
    let home = tempfile::tempdir().unwrap();
    let from = home.path().join("old.plist");
    let to = home.path().join("new.plist");
    write(&from, "plist");

    copy_path(&from, &to).unwrap();

    assert_eq!(fs::read_to_string(&to).unwrap(), "plist");
}

#[test]
fn migration_failure_leaves_no_partial_destination() {
    let home = tempfile::tempdir().unwrap();
    let to = home.path().join("new");

    assert!(copy_path(&home.path().join("missing"), &to).is_err());

    assert!(!to.exists());
    assert!(!home.path().join("new.migrating").exists());
}
