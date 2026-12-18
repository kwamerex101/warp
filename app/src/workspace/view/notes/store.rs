//! Reads and writes the scratchpad file.

use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tempfile::NamedTempFile;

/// Identifies one version of the file on disk, so a panel can tell whether it changed since it
/// last loaded or saved it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStamp {
    Missing,
    Present { modified: SystemTime, len: u64 },
}

#[derive(Debug)]
pub struct NotesFile {
    pub text: String,
    pub stamp: FileStamp,
}

#[derive(Clone, Debug)]
pub struct NotesStore {
    path: PathBuf,
}

impl NotesStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// `~/.lazyterminal/notes/scratchpad.md`, or `None` if there is no home directory.
    pub fn default_path() -> Option<PathBuf> {
        dirs::home_dir().map(|home| {
            home.join(".lazyterminal")
                .join("notes")
                .join("scratchpad.md")
        })
    }

    pub fn stamp(&self) -> io::Result<FileStamp> {
        match fs::metadata(&self.path) {
            Ok(metadata) => Ok(FileStamp::Present {
                modified: metadata.modified()?,
                len: metadata.len(),
            }),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(FileStamp::Missing),
            Err(err) => Err(err),
        }
    }

    /// Reads the file. A missing file reads as empty. The stamp is taken before the read, so a
    /// write that lands in between shows up as a change on the next check.
    pub fn load(&self) -> io::Result<NotesFile> {
        let stamp = self.stamp()?;
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err),
        };
        Ok(NotesFile { text, stamp })
    }

    /// Reads the file unless it still matches `known`.
    pub fn load_if_changed(&self, known: Option<&FileStamp>) -> io::Result<Option<NotesFile>> {
        if known == Some(&self.stamp()?) {
            return Ok(None);
        }
        self.load().map(Some)
    }

    /// Replaces the file with `text`, creating its directory if needed. The text goes to a
    /// temporary sibling first, so a crash never leaves a half-written note. Returns the stamp of
    /// the saved file.
    pub fn save(&self, text: &str) -> io::Result<FileStamp> {
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path).map_err(|err| err.error)?;
        self.stamp()
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
