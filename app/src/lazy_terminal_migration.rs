//! One-time copy of per-user data from the pre-rename "WarpOss" locations to the Lazy Terminal
//! ones on macOS. The old directories are never modified or deleted.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, symlink};
use std::path::{Path, PathBuf};

use warp_core::channel::{Channel, ChannelState};
use warp_core::paths::LAZY_TERMINAL_CONFIG_DIR;

const LEGACY_CONFIG_DIR: &str = ".warp-oss";
const LEGACY_APP_SUPPORT_DIR: &str = "Library/Application Support/dev.warp.WarpOss";
const LEGACY_PREFERENCES_PLIST: &str = "Library/Preferences/dev.warp.WarpOss.plist";
const APP_SUPPORT_DIR: &str = "Library/Application Support/dev.lazyterminal.LazyTerminal";
const PREFERENCES_PLIST: &str = "Library/Preferences/dev.lazyterminal.LazyTerminal.plist";

/// A single legacy path whose contents should be copied to a new path.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PendingCopy {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Copies legacy WarpOss data into the Lazy Terminal locations when they do not exist yet.
pub(crate) fn migrate_legacy_data_if_needed() {
    if ChannelState::channel() != Channel::Oss {
        return;
    }
    let Some(home) = dirs::home_dir() else {
        return;
    };
    for pending in pending_copies(&home) {
        match copy_path(&pending.from, &pending.to) {
            Ok(()) => log::info!(
                "Migrated {} to {}",
                pending.from.display(),
                pending.to.display()
            ),
            Err(err) => log::warn!(
                "Failed to migrate {} to {}: {err}",
                pending.from.display(),
                pending.to.display()
            ),
        }
    }
}

/// Returns the copies still needed under `home`: the legacy path exists and the new one does not.
pub(crate) fn pending_copies(home: &Path) -> Vec<PendingCopy> {
    [
        (LEGACY_CONFIG_DIR, LAZY_TERMINAL_CONFIG_DIR),
        (LEGACY_APP_SUPPORT_DIR, APP_SUPPORT_DIR),
        (LEGACY_PREFERENCES_PLIST, PREFERENCES_PLIST),
    ]
    .into_iter()
    .map(|(from, to)| PendingCopy {
        from: home.join(from),
        to: home.join(to),
    })
    .filter(|pending| {
        pending.from.symlink_metadata().is_ok() && pending.to.symlink_metadata().is_err()
    })
    .collect()
}

/// Whether an entry holds process-local state that must not be carried over.
fn is_skipped(name: &OsStr, file_type: &fs::FileType) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("Singleton")
        || name.ends_with(".lock")
        || name.ends_with(".sock")
        || file_type.is_socket()
}

/// Copies `from` to `to` through a sibling staging path, so a failed copy never leaves a partial
/// `to` behind that would stop a later launch from retrying.
fn copy_path(from: &Path, to: &Path) -> io::Result<()> {
    let mut staging_name = to.as_os_str().to_owned();
    staging_name.push(".migrating");
    let staging = PathBuf::from(staging_name);
    if staging.symlink_metadata().is_ok() {
        remove_path(&staging)?;
    }

    let result = if from.is_dir() {
        copy_dir_recursive(from, &staging)
    } else {
        fs::copy(from, &staging).map(|_| ())
    }
    .and_then(|()| fs::rename(&staging, to));

    if result.is_err() {
        let _ = remove_path(&staging);
    }
    result
}

fn remove_path(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn copy_dir_recursive(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if is_skipped(&entry.file_name(), &file_type) {
            continue;
        }
        let target = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_symlink() {
            symlink(fs::read_link(entry.path())?, &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    fs::set_permissions(to, fs::metadata(from)?.permissions())
}

#[cfg(test)]
#[path = "lazy_terminal_migration_tests.rs"]
mod tests;
