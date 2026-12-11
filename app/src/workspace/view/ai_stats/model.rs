//! App-wide AI stats state shared by every window's panel. It indexes logs in background batches
//! and polls for new lines only while at least one panel is visible.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use blocking::unblock;
use chrono::Local;
use instant::Instant;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::{Entity, EntityId, ModelContext, SingletonEntity};

use super::aggregate::{self, Range, Stats};
use super::indexer::{self, FileIndex, FileMeta, UsageIndex, WINDOW_DAYS};
use super::limits::{self, ClaudeLimits};
use super::pricing::{self, PriceList, PriceTable};

const POLL_INTERVAL: Duration = Duration::from_secs(30);
const BATCH_MAX_FILES: usize = 64;
/// Bytes still to read in one batch, so progress updates arrive at a steady pace.
const BATCH_MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexPhase {
    Idle,
    Scanning,
    Indexing { done: usize, total: usize },
    Ready,
}

pub enum AiStatsModelEvent {
    Changed,
}

/// What a background scan found.
struct ScanResult {
    loaded_index: Option<UsageIndex>,
    prices: PriceTable,
    claude_limits: Option<ClaudeLimits>,
    found: Vec<FileMeta>,
}

pub struct AiStatsModel {
    index: Arc<UsageIndex>,
    index_loaded: bool,
    prices: Arc<PriceTable>,
    claude_limits: Option<ClaudeLimits>,
    stats: Option<Arc<Stats>>,
    range: Range,
    phase: IndexPhase,
    visible_panels: HashSet<EntityId>,
    pending: VecDeque<FileMeta>,
    skipped_files: HashSet<String>,
    batch_total: usize,
    batch_done: usize,
    index_changed: bool,
    pass_running: bool,
    last_updated: Option<Instant>,
    stats_in_flight: bool,
    stats_stale: bool,
    poll_task: Option<SpawnedFutureHandle>,
}

impl Entity for AiStatsModel {
    type Event = AiStatsModelEvent;
}

impl SingletonEntity for AiStatsModel {}

impl AiStatsModel {
    pub fn new(_ctx: &mut ModelContext<Self>) -> Self {
        Self {
            index: Arc::new(UsageIndex::new()),
            index_loaded: false,
            prices: Arc::new(PriceTable::default()),
            claude_limits: None,
            stats: None,
            range: Range::default(),
            phase: IndexPhase::Idle,
            visible_panels: HashSet::new(),
            pending: VecDeque::new(),
            skipped_files: HashSet::new(),
            batch_total: 0,
            batch_done: 0,
            index_changed: false,
            pass_running: false,
            last_updated: None,
            stats_in_flight: false,
            stats_stale: false,
            poll_task: None,
        }
    }

    pub fn stats(&self) -> Option<&Arc<Stats>> {
        self.stats.as_ref()
    }

    pub fn range(&self) -> Range {
        self.range
    }

    pub fn phase(&self) -> IndexPhase {
        self.phase
    }

    pub fn claude_limits(&self) -> Option<&ClaudeLimits> {
        self.claude_limits.as_ref()
    }

    pub fn skipped_files(&self) -> usize {
        self.skipped_files.len()
    }

    pub fn last_updated(&self) -> Option<Instant> {
        self.last_updated
    }

    /// Registers or unregisters a visible panel. Polling runs while any panel is visible; an
    /// indexing pass that already started finishes either way so its work is kept.
    pub fn set_panel_visible(
        &mut self,
        view_id: EntityId,
        is_visible: bool,
        ctx: &mut ModelContext<Self>,
    ) {
        let was_visible = !self.visible_panels.is_empty();
        if is_visible {
            self.visible_panels.insert(view_id);
        } else {
            self.visible_panels.remove(&view_id);
        }
        match (was_visible, self.visible_panels.is_empty()) {
            (false, false) => self.start_pass(ctx),
            (true, true) => {
                if let Some(task) = self.poll_task.take() {
                    task.abort();
                }
            }
            (true, false) | (false, true) => {}
        }
    }

    pub fn set_range(&mut self, range: Range, ctx: &mut ModelContext<Self>) {
        if self.range == range {
            return;
        }
        self.range = range;
        ctx.emit(AiStatsModelEvent::Changed);
        self.recompute_stats(ctx);
    }

    pub fn refresh(&mut self, ctx: &mut ModelContext<Self>) {
        self.start_pass(ctx);
    }

    fn start_pass(&mut self, ctx: &mut ModelContext<Self>) {
        if self.pass_running {
            return;
        }
        if let Some(task) = self.poll_task.take() {
            task.abort();
        }
        self.pass_running = true;
        if self.stats.is_none() {
            self.phase = IndexPhase::Scanning;
        }
        ctx.emit(AiStatsModelEvent::Changed);

        let needs_index = !self.index_loaded;
        ctx.spawn(unblock(move || scan(needs_index)), |me, result, ctx| {
            me.on_scanned(result, ctx)
        });
    }

    fn on_scanned(&mut self, result: ScanResult, ctx: &mut ModelContext<Self>) {
        if let Some(loaded) = result.loaded_index {
            self.index = Arc::new(loaded);
            self.index_loaded = true;
        }
        self.prices = Arc::new(result.prices);
        self.claude_limits = result.claude_limits;

        let plan = self.index.plan(result.found);
        if !plan.removed.is_empty() {
            let index = Arc::make_mut(&mut self.index);
            for key in &plan.removed {
                index.files.remove(key);
            }
            self.index_changed = true;
        }
        self.skipped_files
            .retain(|key| plan.work.iter().any(|meta| &meta.key() == key));
        self.batch_total = plan.work.len();
        self.batch_done = 0;
        self.pending = plan.work.into();
        if self.stats.is_none() || self.batch_total > 0 {
            self.phase = IndexPhase::Indexing {
                done: 0,
                total: self.batch_total,
            };
        }
        self.recompute_stats(ctx);
        self.index_next_batch(ctx);
    }

    fn index_next_batch(&mut self, ctx: &mut ModelContext<Self>) {
        let mut batch = Vec::new();
        let mut bytes = 0;
        while let Some(meta) = self.pending.front() {
            let previous = self.index.files.get(&meta.key()).cloned();
            let to_read = meta
                .size
                .saturating_sub(previous.as_ref().map_or(0, |p| p.offset));
            if !batch.is_empty()
                && (batch.len() >= BATCH_MAX_FILES || bytes + to_read > BATCH_MAX_BYTES)
            {
                break;
            }
            bytes += to_read;
            let Some(meta) = self.pending.pop_front() else {
                break;
            };
            batch.push((meta, previous));
        }
        if batch.is_empty() {
            self.finish_pass(ctx);
            return;
        }
        ctx.spawn(unblock(move || index_batch(batch)), |me, results, ctx| {
            me.on_batch_indexed(results, ctx)
        });
    }

    fn on_batch_indexed(
        &mut self,
        results: Vec<(String, Result<FileIndex, String>)>,
        ctx: &mut ModelContext<Self>,
    ) {
        self.batch_done += results.len();
        let index = Arc::make_mut(&mut self.index);
        for (key, result) in results {
            match result {
                Ok(file) => {
                    self.skipped_files.remove(&key);
                    index.files.insert(key, Arc::new(file));
                    self.index_changed = true;
                }
                Err(err) => {
                    log::warn!("Skipping AI log {key}: {err}");
                    self.skipped_files.insert(key);
                }
            }
        }
        if let IndexPhase::Indexing { .. } = self.phase {
            self.phase = IndexPhase::Indexing {
                done: self.batch_done,
                total: self.batch_total,
            };
        }
        ctx.emit(AiStatsModelEvent::Changed);
        self.recompute_stats(ctx);
        self.index_next_batch(ctx);
    }

    fn finish_pass(&mut self, ctx: &mut ModelContext<Self>) {
        self.pass_running = false;
        self.phase = IndexPhase::Ready;
        self.last_updated = Some(Instant::now());
        if std::mem::take(&mut self.index_changed) {
            let index = self.index.clone();
            ctx.spawn(
                unblock(move || index.save(&indexer::index_path())),
                |_, result, _| {
                    if let Err(err) = result {
                        log::warn!("Failed to save the AI stats index: {err}");
                    }
                },
            );
        }
        self.recompute_stats(ctx);
        ctx.emit(AiStatsModelEvent::Changed);
        if !self.visible_panels.is_empty() {
            self.poll_task = Some(ctx.spawn(Timer::after(POLL_INTERVAL), |me, _, ctx| {
                me.poll_task = None;
                if !me.visible_panels.is_empty() {
                    me.start_pass(ctx);
                }
            }));
        }
    }

    /// Aggregates in the background. Requests made while one is running coalesce into a single
    /// follow-up run.
    fn recompute_stats(&mut self, ctx: &mut ModelContext<Self>) {
        if self.stats_in_flight {
            self.stats_stale = true;
            return;
        }
        self.stats_in_flight = true;
        self.stats_stale = false;
        let index = self.index.clone();
        let prices = self.prices.clone();
        let range = self.range;
        ctx.spawn(
            unblock(move || aggregate::compute(&index, &prices, &Local::now(), range)),
            |me, stats, ctx| {
                me.stats_in_flight = false;
                if stats.range == me.range {
                    me.stats = Some(Arc::new(stats));
                    ctx.emit(AiStatsModelEvent::Changed);
                }
                if me.stats_stale || me.stats.as_ref().is_none_or(|s| s.range != me.range) {
                    me.recompute_stats(ctx);
                }
            },
        );
    }
}

fn scan(needs_index: bool) -> ScanResult {
    let loaded_index = needs_index.then(|| UsageIndex::load(&indexer::index_path()));
    let cutoff = Local::now().timestamp() - WINDOW_DAYS * 24 * 3600;
    ScanResult {
        loaded_index,
        prices: load_prices(),
        claude_limits: limits::claude_config_path()
            .and_then(|path| limits::read_claude_limits(&path)),
        found: indexer::scan_roots(&indexer::default_roots(), cutoff),
    }
}

/// Reads the user's price file, creating it with defaults on first run, plus the Vorssaint
/// fallback if that app is installed.
fn load_prices() -> PriceTable {
    let user = pricing::user_prices_path().and_then(|path| {
        if !path.exists() {
            write_default_prices(&path);
        }
        pricing::read_price_file(&path)
    });
    let fallback = pricing::read_price_file(std::path::Path::new(pricing::VORSSAINT_PRICES_PATH));
    PriceTable::new(user, fallback)
}

fn write_default_prices(path: &std::path::Path) {
    let updated = Local::now().format("%Y-%m-%d").to_string();
    let json = PriceList::defaults().to_file_json(&updated);
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, json));
    if let Err(err) = result {
        log::warn!("Failed to create {}: {err}", path.display());
    }
}

fn index_batch(
    batch: Vec<(FileMeta, Option<Arc<FileIndex>>)>,
) -> Vec<(String, Result<FileIndex, String>)> {
    batch
        .into_iter()
        .map(|(meta, previous)| {
            let result =
                indexer::index_file(&meta, previous.as_deref()).map_err(|err| err.to_string());
            (meta.key(), result)
        })
        .collect()
}
