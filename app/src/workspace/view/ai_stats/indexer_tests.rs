use std::fs::OpenOptions;

use super::*;

const CLAUDE_SESSION: &str = include_str!("testdata/claude_session.jsonl");
const CODEX_SESSION: &str = include_str!("testdata/codex_session.jsonl");

fn meta_for(path: &Path, agent: Agent) -> FileMeta {
    let metadata = std::fs::metadata(path).unwrap();
    FileMeta {
        path: path.to_path_buf(),
        agent,
        inode: metadata.ino(),
        size: metadata.size(),
        mtime: metadata.mtime(),
    }
}

fn total_tokens(file: &FileIndex) -> TokenCounts {
    let mut total = TokenCounts::default();
    for bucket in &file.buckets {
        total.add(&bucket.tokens);
    }
    total
}

fn append(path: &Path, text: &str) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

#[test]
fn indexes_a_claude_file_into_hourly_buckets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s-claude.jsonl");
    std::fs::write(&path, CLAUDE_SESSION).unwrap();

    let file = index_file(&meta_for(&path, Agent::Claude), None).unwrap();
    assert_eq!(file.session, "s-claude");
    assert_eq!(file.offset, CLAUDE_SESSION.len() as u64);
    assert_eq!(file.first_ts, Some(1_796_896_805));
    let hours: Vec<(i64, &str, &str)> = file
        .buckets
        .iter()
        .map(|bucket| (bucket.hour, bucket.model.as_str(), bucket.project.as_str()))
        .collect();
    assert_eq!(
        hours,
        [
            (499_138, "claude-opus-5-5", "/work/app"),
            (499_139, "claude-opus-5-5", "/work/app"),
            (499_139, "claude-sonnet-5-5", "/work/lib"),
        ]
    );
    assert_eq!(total_tokens(&file).output, 77);
}

#[test]
fn a_grown_file_is_read_from_the_stored_offset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s-claude.jsonl");
    let lines: Vec<&str> = CLAUDE_SESSION.lines().collect();
    std::fs::write(&path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    let first = index_file(&meta_for(&path, Agent::Claude), None).unwrap();
    assert_eq!(total_tokens(&first).output, 50);

    append(&path, &format!("{}\n", lines[2..].join("\n")));
    let resumed = index_file(&meta_for(&path, Agent::Claude), Some(&first)).unwrap();
    let full = index_file(&meta_for(&path, Agent::Claude), None).unwrap();
    assert_eq!(
        resumed.buckets, full.buckets,
        "resuming matches a full re-read"
    );
    assert_eq!(resumed.offset, full.offset);
    assert_eq!(
        total_tokens(&resumed).output,
        77,
        "the repeated response is not recounted"
    );
}

#[test]
fn an_unfinished_last_line_is_left_for_the_next_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s-codex.jsonl");
    let lines: Vec<&str> = CODEX_SESSION.lines().collect();
    let last = lines.last().unwrap();
    let (head, tail) = last.split_at(40);
    std::fs::write(
        &path,
        format!("{}\n{head}", lines[..lines.len() - 1].join("\n")),
    )
    .unwrap();

    let partial = index_file(&meta_for(&path, Agent::Codex), None).unwrap();
    assert_eq!(total_tokens(&partial).output, 100);
    assert!(partial.offset < partial.size);

    append(&path, &format!("{tail}\n"));
    let resumed = index_file(&meta_for(&path, Agent::Codex), Some(&partial)).unwrap();
    assert_eq!(total_tokens(&resumed).output, 150);
    assert_eq!(resumed.limits.as_ref().unwrap().observed_at, 1_796_893_207);
    assert_eq!(resumed.session, "s-codex");
}

#[test]
fn a_shrunk_or_replaced_file_is_read_again_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s-codex.jsonl");
    std::fs::write(&path, CODEX_SESSION).unwrap();
    let first = index_file(&meta_for(&path, Agent::Codex), None).unwrap();

    let lines: Vec<&str> = CODEX_SESSION.lines().collect();
    std::fs::write(&path, format!("{}\n", lines[..3].join("\n"))).unwrap();
    let shrunk = index_file(&meta_for(&path, Agent::Codex), Some(&first)).unwrap();
    assert_eq!(total_tokens(&shrunk).output, 100);

    // An entry for another inode at the end of the file: resuming it would read nothing.
    let mut replaced = first.clone();
    replaced.buckets.clear();
    std::fs::write(&path, CODEX_SESSION).unwrap();
    let mut meta = meta_for(&path, Agent::Codex);
    meta.inode = first.inode + 1;
    let reread = index_file(&meta, Some(&replaced)).unwrap();
    assert_eq!(total_tokens(&reread).output, 150);
}

#[test]
fn plan_skips_unchanged_files_and_drops_missing_ones() {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("kept.jsonl");
    let grown = dir.path().join("grown.jsonl");
    std::fs::write(&kept, CODEX_SESSION).unwrap();
    std::fs::write(&grown, CODEX_SESSION).unwrap();

    let mut index = UsageIndex::new();
    for path in [&kept, &grown] {
        let meta = meta_for(path, Agent::Codex);
        index
            .files
            .insert(meta.key(), Arc::new(index_file(&meta, None).unwrap()));
    }
    index.files.insert(
        "/gone.jsonl".to_string(),
        index.files.values().next().unwrap().clone(),
    );
    append(&grown, "\n");

    let plan = index.plan(vec![
        meta_for(&kept, Agent::Codex),
        meta_for(&grown, Agent::Codex),
    ]);
    let work: Vec<&Path> = plan.work.iter().map(|meta| meta.path.as_path()).collect();
    assert_eq!(work, [grown.as_path()]);
    assert_eq!(plan.removed, ["/gone.jsonl"]);
}

#[test]
fn scan_finds_recent_jsonl_files_only() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("project").join("session").join("subagents");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("agent.jsonl"), CLAUDE_SESSION).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "not a log").unwrap();

    let roots = vec![(dir.path().to_path_buf(), Agent::Claude)];
    let found = scan_roots(&roots, 0);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].agent, Agent::Claude);
    assert!(scan_roots(&roots, i64::MAX).is_empty());
}

#[test]
fn the_index_round_trips_through_disk() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("s-codex.jsonl");
    std::fs::write(&log, CODEX_SESSION).unwrap();
    let meta = meta_for(&log, Agent::Codex);
    let mut index = UsageIndex::new();
    index
        .files
        .insert(meta.key(), Arc::new(index_file(&meta, None).unwrap()));

    let saved = dir.path().join("state").join("ai_stats_index.json");
    index.save(&saved).unwrap();
    let loaded = UsageIndex::load(&saved);
    assert_eq!(loaded.files, index.files);
    assert_eq!(
        loaded
            .latest_codex_limits()
            .map(|limits| limits.observed_at),
        Some(1_796_893_207)
    );

    std::fs::write(&saved, "{\"version\":0,\"files\":{}}").unwrap();
    assert!(UsageIndex::load(&saved).files.is_empty());
    assert!(
        UsageIndex::load(&dir.path().join("missing.json"))
            .files
            .is_empty()
    );
}

/// Prints totals for the real logs on this machine. Run with
/// `cargo test -p warp --release --lib --features local_only_no_account -- ai_stats::indexer::tests::real_logs_sanity --ignored --nocapture`.
#[test]
#[ignore]
fn real_logs_sanity() {
    use super::super::aggregate::{Range, compute};
    use super::super::pricing::{PriceList, PriceTable, VORSSAINT_PRICES_PATH, read_price_file};

    let started = instant::Instant::now();
    let cutoff = chrono::Local::now().timestamp() - WINDOW_DAYS * 24 * 3600;
    let found = scan_roots(&default_roots(), cutoff);
    let scanned = started.elapsed();
    let bytes: u64 = found.iter().map(|meta| meta.size).sum();
    let mut index = UsageIndex::new();
    let mut skipped = 0;
    for meta in &found {
        match index_file(meta, None) {
            Ok(file) => {
                index.files.insert(meta.key(), Arc::new(file));
            }
            Err(_) => skipped += 1,
        }
    }
    let indexed = started.elapsed();
    let prices = PriceTable::new(
        Some(PriceList::defaults()),
        read_price_file(Path::new(VORSSAINT_PRICES_PATH)),
    );
    println!(
        "{} files ({:.2} GB), {skipped} skipped; scan {scanned:?}, index {indexed:?}",
        found.len(),
        bytes as f64 / 1e9
    );
    for range in [Range::Today, Range::Week] {
        let stats = compute(&index, &prices, &chrono::Local::now(), range);
        println!(
            "{}: ${:.2} (Claude ${:.2}, Codex ${:.2}), {} tokens, {:.0}% cache, unpriced {:?}",
            range.label(),
            stats.total_cost(),
            stats.cost.claude,
            stats.cost.codex,
            stats.tokens.total(),
            stats.cache_share() * 100.,
            stats.unpriced_models
        );
        for model in &stats.models {
            println!(
                "  {:<24} {:?} {} tokens",
                model.label, model.cost, model.tokens
            );
        }
    }
    let path = std::env::temp_dir().join("ai_stats_index_sanity.json");
    let save_started = instant::Instant::now();
    index.save(&path).unwrap();
    let saved_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let load_started = instant::Instant::now();
    let reloaded = UsageIndex::load(&path);
    println!(
        "index file {:.1} MB, save {:?}, load {:?}, {} files",
        saved_size as f64 / 1e6,
        load_started - save_started,
        load_started.elapsed(),
        reloaded.files.len()
    );
    let _ = std::fs::remove_file(path);
}
