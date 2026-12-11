//! Incremental, persisted index of usage buckets per log file. A file is re-read only from the
//! byte offset reached last time unless it shrank or was replaced.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use super::parse::{Agent, CodexLimits, LineParser, ResumeState, TokenCounts};

const INDEX_VERSION: u32 = 2;
/// Only files modified within this many days are indexed; it is also the heatmap range.
pub const WINDOW_DAYS: i64 = 91;
/// Longer lines (huge pasted content) are skipped without being buffered.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const READ_BUFFER_BYTES: usize = 256 * 1024;
const SECONDS_PER_HOUR: i64 = 3600;

type BucketKey = (i64, String, String, u8);

pub fn index_path() -> PathBuf {
    warp_core::paths::state_dir().join("ai_stats_index.json")
}

/// The two log roots: `~/.claude/projects` and `~/.codex/sessions`.
pub fn default_roots() -> Vec<(PathBuf, Agent)> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    vec![
        (home.join(".claude").join("projects"), Agent::Claude),
        (home.join(".codex").join("sessions"), Agent::Codex),
    ]
}

fn is_zero_tier(tier: &u8) -> bool {
    *tier == 0
}

/// Usage of one (hour, model, project, context tier) within a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    /// Unix hour (seconds since the epoch / 3600), so local-time bucketing happens at query time.
    #[serde(rename = "h")]
    pub hour: i64,
    #[serde(rename = "m")]
    pub model: String,
    #[serde(rename = "p")]
    pub project: String,
    /// See [`super::parse::context_tier`].
    #[serde(rename = "c", default, skip_serializing_if = "is_zero_tier")]
    pub context_tier: u8,
    #[serde(rename = "t")]
    pub tokens: TokenCounts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileIndex {
    pub agent: Agent,
    pub inode: u64,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
    /// Bytes of complete lines read so far.
    pub offset: u64,
    pub session: String,
    /// Unix seconds of the first and last usage line.
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub buckets: Vec<Bucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<CodexLimits>,
    #[serde(default)]
    pub resume: ResumeState,
}

/// Metadata of a log file found on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct FileMeta {
    pub path: PathBuf,
    pub agent: Agent,
    pub inode: u64,
    pub size: u64,
    pub mtime: i64,
}

impl FileMeta {
    pub fn key(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn is_unchanged(&self, indexed: &FileIndex) -> bool {
        indexed.inode == self.inode && indexed.size == self.size && indexed.mtime == self.mtime
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageIndex {
    version: u32,
    pub files: HashMap<String, Arc<FileIndex>>,
}

/// Files to (re)read and index entries to drop after a scan.
#[derive(Debug, Default)]
pub struct ScanPlan {
    pub work: Vec<FileMeta>,
    pub removed: Vec<String>,
}

impl UsageIndex {
    pub fn new() -> Self {
        Self {
            version: INDEX_VERSION,
            files: HashMap::new(),
        }
    }

    /// Reads the persisted index, starting over if it is missing, unreadable or from another
    /// version.
    pub fn load(path: &Path) -> Self {
        let Ok(file) = File::open(path) else {
            return Self::new();
        };
        match serde_json::from_reader::<_, Self>(BufReader::new(file)) {
            Ok(index) if index.version == INDEX_VERSION => index,
            Ok(_) => Self::new(),
            Err(err) => {
                log::warn!("Rebuilding the AI stats index: {err}");
                Self::new()
            }
        }
    }

    /// Writes the index atomically via a temporary file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        {
            let mut writer = io::BufWriter::new(File::create(&temp)?);
            serde_json::to_writer(&mut writer, self).map_err(io::Error::other)?;
            writer.flush()?;
        }
        std::fs::rename(&temp, path)
    }

    /// Compares files on disk with the index.
    pub fn plan(&self, found: Vec<FileMeta>) -> ScanPlan {
        let mut seen = std::collections::HashSet::with_capacity(found.len());
        let mut work = Vec::new();
        for meta in found {
            let key = meta.key();
            let unchanged = self
                .files
                .get(&key)
                .is_some_and(|indexed| meta.is_unchanged(indexed));
            seen.insert(key);
            if !unchanged {
                work.push(meta);
            }
        }
        let removed = self
            .files
            .keys()
            .filter(|key| !seen.contains(*key))
            .cloned()
            .collect();
        ScanPlan { work, removed }
    }

    /// The Codex limits from the newest log line that reported any.
    pub fn latest_codex_limits(&self) -> Option<&CodexLimits> {
        self.files
            .values()
            .filter_map(|file| file.limits.as_ref())
            .max_by_key(|limits| limits.observed_at)
    }
}

/// Lists `.jsonl` files under each root modified at or after `cutoff` (unix seconds).
pub fn scan_roots(roots: &[(PathBuf, Agent)], cutoff: i64) -> Vec<FileMeta> {
    let mut found = Vec::new();
    for (root, agent) in roots {
        for entry in WalkDir::new(root).follow_links(false).into_iter() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    log::debug!("Skipping unreadable log path: {err}");
                    continue;
                }
            };
            if !entry.file_type().is_file()
                || entry.path().extension().and_then(|ext| ext.to_str()) != Some("jsonl")
            {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let mtime = metadata.mtime();
            if mtime < cutoff {
                continue;
            }
            found.push(FileMeta {
                path: entry.into_path(),
                agent: *agent,
                inode: metadata.ino(),
                size: metadata.size(),
                mtime,
            });
        }
    }
    found
}

/// Indexes `meta`, continuing from `previous` when the file only grew.
pub fn index_file(meta: &FileMeta, previous: Option<&FileIndex>) -> io::Result<FileIndex> {
    let resumable = previous.filter(|previous| {
        previous.agent == meta.agent
            && previous.inode == meta.inode
            && meta.size >= previous.size
            && meta.size >= previous.offset
    });
    let mut file = File::open(&meta.path)?;
    let start = resumable.map_or(0, |previous| previous.offset);
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, file);

    let resume = resumable
        .map(|previous| previous.resume.clone())
        .unwrap_or_default();
    let mut parser = LineParser::new(meta.agent, &resume);
    let mut buckets: HashMap<BucketKey, TokenCounts> = resumable
        .map(|previous| {
            previous
                .buckets
                .iter()
                .map(|bucket| {
                    (
                        (
                            bucket.hour,
                            bucket.model.clone(),
                            bucket.project.clone(),
                            bucket.context_tier,
                        ),
                        bucket.tokens,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let mut first_ts = resumable.and_then(|previous| previous.first_ts);
    let mut last_ts = resumable.and_then(|previous| previous.last_ts);
    let mut limits = resumable.and_then(|previous| previous.limits.clone());

    let consumed = for_each_line(&mut reader, |line| {
        let Some(parsed) = parser.parse_line(line) else {
            return;
        };
        if let Some(usage) = parsed.usage {
            first_ts = Some(first_ts.map_or(usage.timestamp, |ts| ts.min(usage.timestamp)));
            last_ts = Some(last_ts.map_or(usage.timestamp, |ts| ts.max(usage.timestamp)));
            let hour = usage.timestamp.div_euclid(SECONDS_PER_HOUR);
            buckets
                .entry((hour, usage.model, usage.project, usage.context_tier))
                .or_default()
                .add(&usage.tokens);
        }
        if let Some(new_limits) = parsed.limits
            && limits
                .as_ref()
                .is_none_or(|current| new_limits.observed_at >= current.observed_at)
        {
            limits = Some(new_limits);
        }
    })?;

    let session = parser
        .session()
        .map(str::to_string)
        .or_else(|| resumable.map(|previous| previous.session.clone()))
        .unwrap_or_else(|| {
            meta.path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let mut buckets: Vec<Bucket> = buckets
        .into_iter()
        .map(|((hour, model, project, context_tier), tokens)| Bucket {
            hour,
            model,
            project,
            context_tier,
            tokens,
        })
        .collect();
    buckets.sort_by(|a, b| {
        (a.hour, &a.model, &a.project, a.context_tier).cmp(&(
            b.hour,
            &b.model,
            &b.project,
            b.context_tier,
        ))
    });

    Ok(FileIndex {
        agent: meta.agent,
        inode: meta.inode,
        size: meta.size,
        mtime: meta.mtime,
        offset: start + consumed,
        session,
        first_ts,
        last_ts,
        buckets,
        limits,
        resume: parser.resume_state(),
    })
}

/// Calls `on_line` for each complete line (without its newline) and returns the bytes consumed
/// by complete lines. A trailing line without a newline is left unread so a writer can finish
/// it. Lines longer than [`MAX_LINE_BYTES`] are skipped.
fn for_each_line(reader: &mut impl BufRead, mut on_line: impl FnMut(&[u8])) -> io::Result<u64> {
    let mut line = Vec::new();
    let mut consumed = 0u64;
    let mut pending = 0u64;
    let mut oversized = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(consumed);
        }
        match memchr::memchr(b'\n', buffer) {
            Some(newline) => {
                if pending == 0 {
                    on_line(&buffer[..newline]);
                } else if !oversized && line.len() + newline <= MAX_LINE_BYTES {
                    line.extend_from_slice(&buffer[..newline]);
                    on_line(&line);
                }
                consumed += pending + newline as u64 + 1;
                reader.consume(newline + 1);
                pending = 0;
                oversized = false;
                line.clear();
            }
            None => {
                let length = buffer.len();
                if !oversized && line.len() + length <= MAX_LINE_BYTES {
                    line.extend_from_slice(buffer);
                } else {
                    oversized = true;
                    line.clear();
                }
                pending += length as u64;
                reader.consume(length);
            }
        }
    }
}

#[cfg(test)]
#[path = "indexer_tests.rs"]
mod tests;
