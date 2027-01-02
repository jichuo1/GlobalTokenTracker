//! History page data layer — the whole ledger folded three ways (per model,
//! per source tool, model × tool) plus the optional "smart merge" that folds
//! one model's different channel spellings into a single row.
//!
//! Everything here is a **display fold**: it never touches `usage_events`,
//! `pricing_model`, `cost_usd`, `daily_rollups` or the schema. The cube path
//! mirrors [`crate::cube::Cube::overview_parts_for`] range/filter/device/peer
//! semantics exactly, so `HistoryVm::span` is the overview's `span`; when the
//! cube declines (a range edge that is not a day boundary in its frame, or a
//! stale "today") [`Store::history_from_cube_for`] falls back to one grouped
//! SQL scan with the peers folded in at their native hour precision.
//!
//! Merge rules (validated against a real ledger: 108 raw spellings → 92 rows,
//! 11 multi-spelling rows, guardrail never triggered):
//! 1. **L1 pricing key** — spellings sharing one non-empty `pricing_model`
//!    become one row (`MergeReason::PriceKey`).
//! 2. **L2 flat spelling key** — the channel prefix is dropped and only
//!    `[a-z0-9]` kept; equal keys merge (`MergeReason::Spelling`).
//! 3. **Guardrail** — a flat bucket holding ≥2 distinct non-empty pricing keys
//!    is never merged across them: each pricing key keeps its own row, every
//!    unpriced spelling in the bucket keeps its own row, and the bucket is
//!    counted in [`MergeStats::blocked`].
//! 4. An unpriced spelling may join the *single* pricing group of its bucket.
//! 5. Row name and reason come from one shared rule ([`display_name`] /
//!    [`reason_of`]) evaluated over the **in-range** spellings: the pricing key
//!    when there is one, else the spelling with the most events in range.
//!    `MergeMap::display` / `MergeMap::reason` run the very same rule over the
//!    whole-ledger members, so the two can only differ in scope, never in rule.

use crate::cube::{Cube, civil_date, day_index, unknown_device};
use crate::store::{MODEL_EXPR, Store, Totals, scope_where, speed_exprs};
use crate::viewmodel::{Range, TrendBucket};
use anyhow::Result;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

const DAY_MS: i64 = 86_400_000;

/// Upper bound on day span for zero-filling gaps in [`HistoryRow::daily`].
/// Spans up to 10 years keep contiguous zero-filled daily buckets; beyond that
/// (e.g. a corrupted epoch-seconds-as-ms timestamp landing in 1970 or 9999)
/// `daily` keeps only active days so a single bad event can never trigger a
/// multi-million-point OOM allocation while sums and `active_days` stay exact.
pub const MAX_DENSE_DAILY_SPAN: i64 = 3_660;

/// The unpriced criterion, verbatim from `Store::unpriced_models`' `WHERE`, as
/// a per-group `SUM`. Shared by the cube scan, the identity scan and the SQL
/// fallback so the three can never drift apart.
pub(crate) const UNPRICED_SUM: &str =
    "COALESCE(SUM(CASE WHEN pricing_model IS NULL AND cost_source='unpriced' THEN 1 ELSE 0 END),0)";

/// One raw model spelling's identity, whole-ledger scope. The numbers exist for
/// stable ordering and fallback display only — never for on-screen statistics.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ModelIdentity {
    /// `MODEL_EXPR` — the same identity the model filter and the pie use.
    pub name: String,
    /// `pricing_model` (empty string normalized to `None`).
    pub pricing: Option<String>,
    pub events: u64,
    pub unpriced_events: u64,
}

/// Why a row holds more than one spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum MergeReason {
    /// One spelling — nothing was merged.
    Single,
    /// Same non-empty pricing key.
    PriceKey,
    /// Same flat spelling key (channel prefix / case / punctuation folded).
    Spelling,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct MergeStats {
    /// Raw spellings present in the scope.
    pub raw_models: usize,
    /// Merge keys those spellings fold into. Equal to the row count while
    /// merging is on; while it is off the rows stay one-per-spelling and this
    /// still reports what merging *would* produce — the stats describe the
    /// topology, not the switch, so the off-state hint can name it.
    pub groups: usize,
    /// Merge keys holding more than one spelling in scope.
    pub merged_groups: usize,
    /// Spellings merging would absorb = `raw_models - groups`.
    pub merged_variants: usize,
    /// Flat buckets the guardrail refuses to merge across.
    ///
    /// * **Buckets, not rows** — one bucket whose three spellings stay on three
    ///   rows still counts 1.
    /// * **Whole-ledger topology** — a bucket qualifies because the identity
    ///   table ([`MergeMap`]) shows ≥2 distinct non-empty pricing keys in it
    ///   *somewhere in the ledger*. The verdict is never re-derived from the
    ///   range, so a window that shows only one of the two pricing keys still
    ///   reports the bucket. [`MergeMap::stats`] counts every such bucket; a
    ///   view's `HistoryVm::merge` counts the subset of them whose spellings
    ///   are present in that view's scope.
    /// * **Counted in both states** — it describes the buckets, not the action,
    ///   so merging off reports exactly what merging on reports (and it is 0
    ///   when no identity table is available at all).
    pub blocked: usize,
}

/// L2 key: drop the channel prefix, then keep `[a-z0-9]` only (lowercased).
///
/// `/` always takes the last segment. A `:` prefix is stripped **only** when
/// the part before it carries no digit, so a `claude-fable-5.2:free` label is
/// never eaten. A key that flattens to nothing is never merged.
fn flat_key(raw: &str) -> String {
    let mut s = raw;
    if let Some((_, tail)) = s.rsplit_once('/') {
        s = tail;
    }
    if let Some((head, tail)) = s.split_once(':')
        && !head.chars().any(|c| c.is_ascii_digit())
    {
        s = tail;
    }
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The one row-naming rule, shared by [`MergeMap::display`] (whole-ledger
/// scope) and the fold's row name (in-range scope): a `P:` key shows its
/// pricing key, an `R:` key shows the raw spelling it wraps, and anything else
/// shows `busiest` — the spelling with the most events **in the scope the
/// caller measured** — or the key itself when the row holds no spelling.
///
/// The two scopes are deliberately different and must stay so: the topology is
/// built once from the identity table and ranks by whole-ledger event counts,
/// while a view's row ranks by the events actually in range. A group whose
/// in-range ranking differs from its ledger ranking therefore shows a different
/// name in the two — the row the UI renders always takes the in-range one.
fn display_name<'a>(key: &'a str, busiest: Option<&'a str>) -> &'a str {
    if let Some(p) = key.strip_prefix("P:") {
        return p;
    }
    if let Some(raw) = key.strip_prefix("R:") {
        return raw;
    }
    busiest.unwrap_or(key)
}

/// The one merge-reason rule, shared by [`MergeMap::reason`] (whole-ledger
/// members) and the fold's row reason (in-range members): a row holding fewer
/// than two spellings is [`MergeReason::Single`], a row whose every member
/// carries the same non-empty pricing key is [`MergeReason::PriceKey`], and
/// anything else is [`MergeReason::Spelling`].
fn reason_of(pricings: &[Option<&str>]) -> MergeReason {
    match pricings {
        [] | [_] => MergeReason::Single,
        [first, ..] if first.is_some() && pricings.iter().all(|p| p == first) => {
            MergeReason::PriceKey
        }
        _ => MergeReason::Spelling,
    }
}

/// Interned strings for a spelling the identity table never saw (a peer-only
/// model). `key_of`/`display` must hand out a `&str` borrowed from `&self`, so
/// these are interned once per process instead of once per call.
struct Fallback {
    key: String,
    display: String,
}

fn fallback(raw: &str) -> &'static Fallback {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static Fallback>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&f) = guard.get(raw) {
        return f;
    }
    let leaked: &'static Fallback = Box::leak(Box::new(Fallback {
        key: format!("R:{raw}"),
        display: raw.to_string(),
    }));
    guard.insert(raw.to_string(), leaked);
    leaked
}

/// One merge row: its display name, why it exists and its member spellings.
/// `display` / `reason` are the whole-ledger answers of [`display_name`] and
/// [`reason_of`], materialized once at build time.
#[derive(Debug, Clone)]
struct MergeEntry {
    display: String,
    reason: MergeReason,
    variants: Vec<String>,
}

/// The smart-merge topology of a ledger, built once from [`ModelIdentity`]
/// rows. `None` at a call site means "merge off" — one row per raw spelling.
#[derive(Debug, Clone, Default)]
pub struct MergeMap {
    /// Raw spelling → merge key.
    keys: HashMap<String, String>,
    /// Merge key → entry.
    entries: HashMap<String, MergeEntry>,
    /// Raw spelling → its L2 flat key (empty when it cannot be flattened).
    flats: HashMap<String, String>,
    /// Flat buckets the guardrail refused.
    blocked_flats: HashSet<String>,
    /// Raw spelling → its single non-empty pricing key, when unambiguous.
    pricing: HashMap<String, Option<String>>,
    stats: MergeStats,
}

impl MergeMap {
    /// Build the topology from whole-ledger identities.
    pub fn build(identities: &[ModelIdentity]) -> Self {
        #[derive(Default)]
        struct Name {
            events: u64,
            pricings: BTreeMap<String, u64>,
        }
        let mut names: BTreeMap<String, Name> = BTreeMap::new();
        for id in identities {
            let n = names.entry(id.name.clone()).or_default();
            n.events += id.events;
            if let Some(p) = id.pricing.as_deref().filter(|p| !p.is_empty()) {
                *n.pricings.entry(p.to_string()).or_default() += id.events;
            }
        }

        let mut map = Self::default();
        map.stats.raw_models = names.len();
        let mut buckets: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, info) in &names {
            let flat = flat_key(name);
            let pricing = if info.pricings.len() == 1 {
                info.pricings.keys().next().cloned()
            } else {
                // Ambiguous spelling: two pricing keys under one name. It can
                // never join a cross-pricing row, so it keeps its own.
                None
            };
            map.pricing.insert(name.clone(), pricing);
            map.flats.insert(name.clone(), flat.clone());
            if flat.is_empty() {
                // Nothing left to compare — never merged with anything.
                map.keys.insert(name.clone(), format!("R:{name}"));
                continue;
            }
            buckets.entry(flat).or_default().push(name.clone());
        }

        for (flat, members) in &buckets {
            let mut bucket_pricings: BTreeSet<&str> = BTreeSet::new();
            for m in members {
                for p in names[m].pricings.keys() {
                    bucket_pricings.insert(p.as_str());
                }
            }
            let blocked = bucket_pricings.len() >= 2;
            if blocked {
                map.blocked_flats.insert(flat.clone());
            }
            // Rule 4: an unpriced spelling joins the bucket's *single* pricing
            // group; with no pricing key at all the bucket merges on spelling.
            let single = if bucket_pricings.len() == 1 {
                bucket_pricings.iter().next().copied()
            } else {
                None
            };
            for m in members {
                let own = map.pricing.get(m).and_then(Clone::clone);
                let key = match own {
                    Some(p) => format!("P:{p}"),
                    None if blocked => format!("R:{m}"),
                    None => match single {
                        Some(p) => format!("P:{p}"),
                        None => format!("S:{flat}"),
                    },
                };
                map.keys.insert(m.clone(), key);
            }
        }

        let mut by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, key) in &map.keys {
            by_key.entry(key.clone()).or_default().push(name.clone());
        }
        for (key, mut members) in by_key {
            members.sort_by(|a, b| names[b].events.cmp(&names[a].events).then_with(|| a.cmp(b)));
            // Whole-ledger scope: `members` is ordered by identity-table event
            // counts, so `members[0]` is the ledger-wide busiest spelling.
            let display = display_name(&key, members.first().map(String::as_str)).to_string();
            let reason = reason_of(
                &members
                    .iter()
                    .map(|m| map.pricing.get(m).and_then(|p| p.as_deref()))
                    .collect::<Vec<_>>(),
            );
            if members.len() > 1 {
                map.stats.merged_groups += 1;
            }
            map.entries.insert(
                key,
                MergeEntry {
                    display,
                    reason,
                    variants: members,
                },
            );
        }
        map.stats.groups = map.entries.len();
        map.stats.merged_variants = map.stats.raw_models.saturating_sub(map.stats.groups);
        map.stats.blocked = map.blocked_flats.len();
        map
    }

    /// Merge key: priced → `P:<pricing>`; purely unpriced and mergeable →
    /// `S:<flat>`; a spelling absent from the identity table → `R:<raw>`.
    pub fn key_of(&self, raw: &str) -> &str {
        match self.keys.get(raw) {
            Some(k) => k.as_str(),
            None => fallback(raw).key.as_str(),
        }
    }

    /// Allocation- and leak-free variant of [`MergeMap::key_of`]: borrows known
    /// keys straight out of the map and builds an owned `R:<raw>` without
    /// touching the global fallback cache for peer-only spellings.
    pub fn key_of_cow<'a>(&'a self, raw: &str) -> Cow<'a, str> {
        match self.keys.get(raw) {
            Some(k) => Cow::Borrowed(k.as_str()),
            None => Cow::Owned(format!("R:{raw}")),
        }
    }

    /// Display name for a merge key, **whole-ledger scope**: the pricing key
    /// when the key has one, else the spelling with the most events in the
    /// identity table. Shares [`display_name`] with the fold's in-range row
    /// name; the two differ only in the scope the busiest spelling is ranked
    /// over. A key this topology never produced resolves through the same rule
    /// (`R:<raw>` → the raw spelling), interned so the borrow outlives `key`.
    pub fn display(&self, key: &str) -> &str {
        match self.entries.get(key) {
            Some(e) => e.display.as_str(),
            None => fallback(display_name(key, None)).display.as_str(),
        }
    }

    /// Why a merge key holds more than one spelling, **whole-ledger scope**.
    /// Shares [`reason_of`] with the fold's in-range row reason.
    pub fn reason(&self, key: &str) -> MergeReason {
        match self.entries.get(key) {
            Some(e) => e.reason,
            None => MergeReason::Single,
        }
    }

    /// The row's member spellings, whole-ledger scope, in a stable order
    /// (most events first, then name).
    pub fn variant_names(&self, key: &str) -> &[String] {
        match self.entries.get(key) {
            Some(e) => &e.variants,
            None => &[],
        }
    }

    /// Topology-wide counters (the identity table's scope, not a range's).
    pub fn stats(&self) -> MergeStats {
        self.stats
    }
}

/// One row's metrics. Rates keep numerator and denominator as separate sums,
/// so a row's rate is always `Σtokens / Σms` — a weighted mean, never an
/// average of per-event ratios.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct HistoryMetrics {
    pub events: u64,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub unclassified: u64,
    pub credits: f64,
    pub cost_usd: f64,
    pub active_ms: u64,
    pub speed_in: u64,
    pub speed_out: u64,
    pub speed_ms: u64,
    pub speed_est_ms: u64,
    pub prefill_in: u64,
    pub ttft_ms: u64,
    pub decode_out: u64,
    pub decode_ms: u64,
    /// Events that came from a peer device (0 for this ledger's own rows).
    pub peer_events: u64,
    /// Unpriced events in scope — the `Store::unpriced_models` criterion.
    pub unpriced_events: u64,
}

impl HistoryMetrics {
    /// `input + output + cache_read + unclassified` — the cube's headline.
    pub fn headline_tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.unclassified
    }

    /// Mean output throughput in tokens/s; `None` when nothing was timed.
    pub fn output_tps(&self) -> Option<f64> {
        (self.speed_ms > 0).then_some(self.speed_out as f64 / self.speed_ms as f64 * 1000.0)
    }

    /// Mean input throughput (call-level prompt rate) in tokens/s.
    pub fn input_tps(&self) -> Option<f64> {
        (self.speed_ms > 0).then_some(self.speed_in as f64 / self.speed_ms as f64 * 1000.0)
    }

    /// Mean total throughput — (input + output) / timed span.
    pub fn total_tps(&self) -> Option<f64> {
        (self.speed_ms > 0)
            .then_some((self.speed_in + self.speed_out) as f64 / self.speed_ms as f64 * 1000.0)
    }

    /// Prefill rate — input tokens per TTFT second.
    pub fn prefill_tps(&self) -> Option<f64> {
        (self.ttft_ms > 0).then_some(self.prefill_in as f64 / self.ttft_ms as f64 * 1000.0)
    }

    /// Generation-only rate — output tokens per (timed − TTFT) second.
    pub fn decode_tps(&self) -> Option<f64> {
        (self.decode_ms > 0).then_some(self.decode_out as f64 / self.decode_ms as f64 * 1000.0)
    }

    /// Share of the timed span that was timestamp-estimated (0.0–1.0).
    pub fn speed_est_ratio(&self) -> f64 {
        if self.speed_ms == 0 {
            0.0
        } else {
            self.speed_est_ms as f64 / self.speed_ms as f64
        }
    }
}

/// One spelling inside a merged row, with its in-range counters.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct HistoryVariant {
    pub name: String,
    pub pricing: Option<String>,
    pub events: u64,
    pub unpriced_events: u64,
}

/// The other dimension of a row: model rows break down by tool, tool rows by
/// model. Ordered by cost, descending.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct HistoryBreakdown {
    pub name: String,
    pub events: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

/// One local day of a row (day index in the cube's frame).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct HistoryPoint {
    pub day: i32,
    pub events: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryRow {
    pub key: String,
    pub name: String,
    pub reason: MergeReason,
    /// Spellings active in range; exactly one when merging is off.
    pub variants: Vec<HistoryVariant>,
    pub metrics: HistoryMetrics,
    /// Start of the row's first / last active local day, epoch ms.
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub active_days: u32,
    pub breakdown: Vec<HistoryBreakdown>,
    /// Contiguous days from `first_ms` to `last_ms`, gaps zero-filled. Only
    /// timestamped events land here, so it sums back to the row's metrics in
    /// every bounded range; an unbounded range that also holds timestamp-less
    /// events keeps those in `metrics` alone (they belong to no day).
    pub daily: Vec<HistoryPoint>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryCrossRow {
    pub model_key: String,
    pub model_name: String,
    pub app: String,
    pub metrics: HistoryMetrics,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryVm {
    pub range: Range,
    pub merge_on: bool,
    /// Must equal the same range/filter/device `OverviewVm::span`.
    pub span: Totals,
    pub models: Vec<HistoryRow>,
    pub apps: Vec<HistoryRow>,
    pub cross: Vec<HistoryCrossRow>,
    /// Range-scoped merge counters.
    pub merge: MergeStats,
    pub unpriced_events: u64,
    pub peer_events: u64,
    /// `true` = a requested device's peer groups could not be folded.
    pub local_only: bool,
    /// Days the range covers.
    pub days: u32,
}

impl HistoryVm {
    /// Re-fold everything that depends on the range / filters from the
    /// in-memory cube — no SQL. `false` when the cube cannot answer exactly;
    /// `self` is then untouched and the caller takes the SQL path.
    // The frozen UI contract fixes this parameter list.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_cube_for(
        &mut self,
        cube: &Cube,
        identities: &[ModelIdentity],
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
        merge_on: bool,
    ) -> bool {
        let map = MergeMap::build(identities);
        self.apply_cube_with_map(cube, &map, range, apps, models, devices, merge_on)
    }

    /// [`HistoryVm::apply_cube_for`] reusing a pre-built [`MergeMap`] — avoids
    /// rebuilding the whole-ledger merge topology on every range, filter or
    /// smart-merge switch on the UI thread.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_cube_with_map(
        &mut self,
        cube: &Cube,
        map: &MergeMap,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
        merge_on: bool,
    ) -> bool {
        let Some(p) = cube.history_parts_with(range, apps, models, devices, Some(map), merge_on)
        else {
            return false;
        };
        self.range = range;
        self.merge_on = merge_on;
        self.span = p.span;
        self.models = p.models;
        self.apps = p.apps;
        self.cross = p.cross;
        self.merge = p.merge;
        self.unpriced_events = p.unpriced_events;
        self.peer_events = p.peer_events;
        self.local_only = p.local_only;
        self.days = p.days;
        true
    }

    /// The selected row's daily trend, ready for the existing trend strip.
    pub fn trend_buckets(&self, row: &HistoryRow) -> Vec<TrendBucket> {
        row.daily
            .iter()
            .map(|p| TrendBucket {
                date: civil_date(i64::from(p.day)),
                events: p.events,
                tokens: p.tokens,
                cost_usd: p.cost_usd,
                top: vec![(row.name.clone(), p.tokens)],
            })
            .collect()
    }
}

/// The range/filter-dependent part of a history view.
#[derive(Debug, Clone)]
pub struct HistoryParts {
    pub span: Totals,
    pub models: Vec<HistoryRow>,
    pub apps: Vec<HistoryRow>,
    pub cross: Vec<HistoryCrossRow>,
    pub merge: MergeStats,
    pub unpriced_events: u64,
    pub peer_events: u64,
    pub days: u32,
    pub local_only: bool,
}

/// One already-scoped group in the fold's shape. The cube path maps its own
/// groups into this; the SQL fallback builds the same rows from one scan.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HistGroup {
    /// `None` = no timestamp (counted by unbounded ranges only).
    pub day: Option<i32>,
    pub app: u16,
    pub model: u16,
    /// 0 = this device.
    pub device: u16,
    pub events: u64,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub unclassified: u64,
    pub credits: f64,
    pub cost: f64,
    pub active_ms: u64,
    pub speed_in: u64,
    pub speed_out: u64,
    pub speed_ms: u64,
    pub speed_est_ms: u64,
    pub prefill_in: u64,
    pub ttft_ms: u64,
    pub decode_out: u64,
    pub decode_ms: u64,
    pub unpriced: u64,
}

/// Everything the fold needs besides the groups themselves.
pub(crate) struct FoldCfg<'a> {
    pub apps: &'a [String],
    pub models: &'a [String],
    pub merge: Option<&'a MergeMap>,
    pub apply_merge: bool,
    pub off_ms: i64,
    /// Inclusive lower / exclusive upper day bound of the range.
    pub lo: Option<i32>,
    pub hi: Option<i32>,
    pub today: i32,
    pub local_only: bool,
}

#[derive(Debug, Default)]
struct Acc {
    metrics: HistoryMetrics,
    /// day → (events, headline tokens, cost)
    days: BTreeMap<i32, (u64, u64, f64)>,
}

#[derive(Debug, Default)]
struct ModelAcc {
    acc: Acc,
    /// raw spelling index → (events, unpriced events)
    variants: BTreeMap<u16, (u64, u64)>,
    /// app index → (events, headline tokens, cost)
    by_app: BTreeMap<u16, (u64, u64, f64)>,
}

#[derive(Debug, Default)]
struct AppAcc {
    acc: Acc,
    /// merge key index → (events, headline tokens, cost)
    by_key: BTreeMap<usize, (u64, u64, f64)>,
}

struct RowDraft {
    key: String,
    name: String,
    reason: MergeReason,
    variants: Vec<HistoryVariant>,
    metrics: HistoryMetrics,
    days: BTreeMap<i32, (u64, u64, f64)>,
    breakdown: Vec<HistoryBreakdown>,
}

fn cost_desc(a: f64, b: f64) -> std::cmp::Ordering {
    b.total_cmp(&a)
}

fn add_metrics(m: &mut HistoryMetrics, g: &HistGroup) {
    m.events += g.events;
    m.input += g.input;
    m.output += g.output;
    m.reasoning += g.reasoning;
    m.cache_read += g.cache_read;
    m.cache_write += g.cache_write;
    m.unclassified += g.unclassified;
    m.credits += g.credits;
    m.cost_usd += g.cost;
    m.active_ms += g.active_ms;
    m.speed_in += g.speed_in;
    m.speed_out += g.speed_out;
    m.speed_ms += g.speed_ms;
    m.speed_est_ms += g.speed_est_ms;
    m.prefill_in += g.prefill_in;
    m.ttft_ms += g.ttft_ms;
    m.decode_out += g.decode_out;
    m.decode_ms += g.decode_ms;
    m.unpriced_events += g.unpriced;
    if g.device != 0 {
        m.peer_events += g.events;
    }
}

fn bump(map: &mut BTreeMap<u16, (u64, u64, f64)>, key: u16, events: u64, tokens: u64, cost: f64) {
    let e = map.entry(key).or_default();
    e.0 += events;
    e.1 += tokens;
    e.2 += cost;
}

fn bump_key(
    map: &mut BTreeMap<usize, (u64, u64, f64)>,
    key: usize,
    events: u64,
    tokens: u64,
    cost: f64,
) {
    let e = map.entry(key).or_default();
    e.0 += events;
    e.1 += tokens;
    e.2 += cost;
}

fn bump_day(
    map: &mut BTreeMap<i32, (u64, u64, f64)>,
    day: i32,
    events: u64,
    tokens: u64,
    cost: f64,
) {
    let e = map.entry(day).or_default();
    e.0 += events;
    e.1 += tokens;
    e.2 += cost;
}

fn intern_key(
    raw: &str,
    cfg: &FoldCfg<'_>,
    keys: &mut Vec<String>,
    index: &mut HashMap<String, usize>,
) -> usize {
    let k: Cow<'_, str> = match (cfg.merge, cfg.apply_merge) {
        (Some(m), true) => m.key_of_cow(raw),
        _ => Cow::Owned(format!("R:{raw}")),
    };
    if let Some(&i) = index.get(k.as_ref()) {
        return i;
    }
    let owned = k.into_owned();
    let i = keys.len();
    keys.push(owned.clone());
    index.insert(owned, i);
    i
}

fn variant_list(
    variants: &BTreeMap<u16, (u64, u64)>,
    models: &[String],
    merge: Option<&MergeMap>,
) -> Vec<HistoryVariant> {
    let mut out: Vec<HistoryVariant> = variants
        .iter()
        .map(|(&mi, &(events, unpriced))| {
            let name = models[usize::from(mi)].clone();
            let pricing = match merge {
                Some(m) => m.pricing.get(&name).cloned().flatten(),
                None => None,
            };
            HistoryVariant {
                name,
                pricing,
                events,
                unpriced_events: unpriced,
            }
        })
        .collect();
    out.sort_by(|a, b| b.events.cmp(&a.events).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The row's display name — what the UI renders. [`display_name`] over the
/// **in-range** variant list, which `variant_list` already ordered busiest
/// first: a priced merge key shows its pricing key, anything else shows the
/// spelling with the most events *in range*. (`MergeMap::display` runs the same
/// rule over the whole ledger — see [`display_name`].) With merging off every
/// key is `R:<raw>`, so the row shows its single spelling.
fn row_name(key: &str, variants: &[HistoryVariant]) -> String {
    display_name(key, variants.first().map(|v| v.name.as_str())).to_string()
}

/// The row's merge reason — what the UI badges. [`reason_of`] over the
/// **in-range** variant list, so a row is `PriceKey` only when every spelling
/// actually present in range carries the same pricing key.
fn row_reason(variants: &[HistoryVariant]) -> MergeReason {
    reason_of(
        &variants
            .iter()
            .map(|v| v.pricing.as_deref())
            .collect::<Vec<_>>(),
    )
}

fn breakdowns(map: &BTreeMap<u16, (u64, u64, f64)>, names: &[String]) -> Vec<HistoryBreakdown> {
    let mut out: Vec<HistoryBreakdown> = map
        .iter()
        .map(|(&i, &(events, tokens, cost))| HistoryBreakdown {
            name: names[usize::from(i)].clone(),
            events,
            tokens,
            cost_usd: cost,
        })
        .collect();
    out.sort_by(|a, b| cost_desc(a.cost_usd, b.cost_usd).then_with(|| a.name.cmp(&b.name)));
    out
}

fn breakdowns_by_key(
    map: &BTreeMap<usize, (u64, u64, f64)>,
    keys: &[String],
    names: &[String],
) -> Vec<HistoryBreakdown> {
    let mut out: Vec<HistoryBreakdown> = map
        .iter()
        .map(|(&i, &(events, tokens, cost))| HistoryBreakdown {
            name: names
                .get(i)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| keys[i].clone()),
            events,
            tokens,
            cost_usd: cost,
        })
        .collect();
    out.sort_by(|a, b| cost_desc(a.cost_usd, b.cost_usd).then_with(|| a.name.cmp(&b.name)));
    out
}

fn day_start(day: i32, off_ms: i64) -> i64 {
    i64::from(day) * DAY_MS - off_ms
}

fn finish(draft: RowDraft, off_ms: i64) -> HistoryRow {
    let RowDraft {
        key,
        name,
        reason,
        variants,
        metrics,
        days,
        breakdown,
    } = draft;
    let first = days.keys().next().copied();
    let last = days.keys().next_back().copied();
    let active_days = days.values().filter(|&&(e, _, _)| e > 0).count() as u32;
    let daily: Vec<HistoryPoint> = match (first, last) {
        (Some(a), Some(b)) if i64::from(b) - i64::from(a) <= MAX_DENSE_DAILY_SPAN => {
            let mut out = Vec::with_capacity((i64::from(b) - i64::from(a) + 1) as usize);
            for d in a..=b {
                let (events, tokens, cost) = days.get(&d).copied().unwrap_or((0, 0, 0.0));
                out.push(HistoryPoint {
                    day: d,
                    events,
                    tokens,
                    cost_usd: cost,
                });
            }
            out
        }
        (Some(_), Some(_)) => days
            .into_iter()
            .map(|(day, (events, tokens, cost_usd))| HistoryPoint {
                day,
                events,
                tokens,
                cost_usd,
            })
            .collect(),
        _ => Vec::new(),
    };
    HistoryRow {
        key,
        name,
        reason,
        variants,
        metrics,
        first_ms: first.map(|d| day_start(d, off_ms)),
        last_ms: last.map(|d| day_start(d, off_ms)),
        active_days,
        breakdown,
        daily,
    }
}

/// Fold already-scoped groups into the three history dimensions.
pub(crate) fn fold_history(
    groups: impl Iterator<Item = HistGroup>,
    cfg: &FoldCfg<'_>,
) -> HistoryParts {
    let mut span = Totals::default();
    let mut unpriced_events = 0u64;
    let mut peer_events = 0u64;
    let mut earliest: Option<i32> = None;
    let mut keys: Vec<String> = Vec::with_capacity(cfg.models.len().min(256));
    let mut key_index: HashMap<String, usize> = HashMap::with_capacity(cfg.models.len().min(256));
    let mut key_of_model: Vec<Option<usize>> = vec![None; cfg.models.len()];
    // Dense index-addressed accumulators avoid O(log N) tree traversal per group.
    let mut models: Vec<ModelAcc> = Vec::with_capacity(cfg.models.len().min(256));
    let mut apps: Vec<Option<AppAcc>> = (0..cfg.apps.len()).map(|_| None).collect();
    let mut cross: HashMap<(usize, u16), HistoryMetrics> = HashMap::new();

    for g in groups {
        let mi = usize::from(g.model);
        let key_ix = match key_of_model[mi] {
            Some(i) => i,
            None => {
                let i = intern_key(&cfg.models[mi], cfg, &mut keys, &mut key_index);
                if i == models.len() {
                    models.push(ModelAcc::default());
                }
                key_of_model[mi] = Some(i);
                i
            }
        };
        let headline = g.input + g.output + g.cache_read + g.unclassified;
        if g.device != 0 {
            peer_events += g.events;
        }
        unpriced_events += g.unpriced;
        span.events += g.events;
        span.input_tokens += g.input;
        span.output_tokens += g.output;
        span.reasoning_tokens += g.reasoning;
        span.cache_read_tokens += g.cache_read;
        span.cache_write_tokens += g.cache_write;
        span.unclassified_tokens += g.unclassified;
        span.credits += g.credits;
        span.cost_usd += g.cost;
        span.active_ms += g.active_ms;
        if let Some(d) = g.day {
            earliest = Some(earliest.map_or(d, |e| e.min(d)));
        }

        let m = &mut models[key_ix];
        add_metrics(&mut m.acc.metrics, &g);
        let v = m.variants.entry(g.model).or_default();
        v.0 += g.events;
        v.1 += g.unpriced;
        bump(&mut m.by_app, g.app, g.events, headline, g.cost);
        if let Some(d) = g.day {
            bump_day(&mut m.acc.days, d, g.events, headline, g.cost);
        }

        let a = apps[usize::from(g.app)].get_or_insert_with(AppAcc::default);
        add_metrics(&mut a.acc.metrics, &g);
        bump_key(&mut a.by_key, key_ix, g.events, headline, g.cost);
        if let Some(d) = g.day {
            bump_day(&mut a.acc.days, d, g.events, headline, g.cost);
        }

        add_metrics(cross.entry((key_ix, g.app)).or_default(), &g);
    }

    let mut model_rows: Vec<HistoryRow> = Vec::with_capacity(models.len());
    let mut name_of_key: Vec<String> = vec![String::new(); keys.len()];
    let mut raw_models = 0usize;
    let mut blocked_flats: HashSet<&str> = HashSet::new();
    // Spellings per merge key over this view, counted whether or not the switch
    // folds them: with merging off the rows stay one-per-spelling, but the
    // "N groups can be merged" hint still has to describe what merging would do.
    let mut key_spellings: HashMap<Cow<'_, str>, usize> = HashMap::with_capacity(models.len());
    for (ki, acc) in models.into_iter().enumerate() {
        let key = keys[ki].clone();
        let variants = variant_list(&acc.variants, cfg.models, cfg.merge);
        raw_models += variants.len();
        if let Some(m) = cfg.merge {
            for v in &variants {
                if let Some(f) = m.flats.get(&v.name)
                    && m.blocked_flats.contains(f.as_str())
                {
                    blocked_flats.insert(f.as_str());
                }
                *key_spellings.entry(m.key_of_cow(&v.name)).or_insert(0) += 1;
            }
        }
        let name = row_name(&key, &variants);
        let reason = row_reason(&variants);
        let breakdown = breakdowns(&acc.by_app, cfg.apps);
        name_of_key[ki].clone_from(&name);
        model_rows.push(finish(
            RowDraft {
                key,
                name,
                reason,
                variants,
                metrics: acc.acc.metrics,
                days: acc.acc.days,
                breakdown,
            },
            cfg.off_ms,
        ));
    }
    model_rows.sort_by(|a, b| {
        cost_desc(a.metrics.cost_usd, b.metrics.cost_usd).then_with(|| a.name.cmp(&b.name))
    });

    let mut app_rows: Vec<HistoryRow> = Vec::with_capacity(apps.len());
    for (ai, slot) in apps.into_iter().enumerate() {
        let Some(acc) = slot else {
            continue;
        };
        let app_name = cfg.apps[ai].clone();
        let variant = HistoryVariant {
            name: app_name.clone(),
            pricing: None,
            events: acc.acc.metrics.events,
            unpriced_events: acc.acc.metrics.unpriced_events,
        };
        let breakdown = breakdowns_by_key(&acc.by_key, &keys, &name_of_key);
        app_rows.push(finish(
            RowDraft {
                key: format!("A:{app_name}"),
                name: app_name,
                reason: MergeReason::Single,
                variants: vec![variant],
                metrics: acc.acc.metrics,
                days: acc.acc.days,
                breakdown,
            },
            cfg.off_ms,
        ));
    }
    app_rows.sort_by(|a, b| {
        cost_desc(a.metrics.cost_usd, b.metrics.cost_usd).then_with(|| a.name.cmp(&b.name))
    });

    let mut cross_rows: Vec<HistoryCrossRow> = cross
        .into_iter()
        .map(|((ki, ai), metrics)| HistoryCrossRow {
            model_key: keys[ki].clone(),
            model_name: name_of_key.get(ki).cloned().unwrap_or_default(),
            app: cfg.apps[usize::from(ai)].clone(),
            metrics,
        })
        .collect();
    cross_rows.sort_by(|a, b| {
        cost_desc(a.metrics.cost_usd, b.metrics.cost_usd)
            .then_with(|| a.model_name.cmp(&b.model_name))
            .then_with(|| a.app.cmp(&b.app))
    });

    // The stats describe the topology, not the switch: with merging on they
    // equal the row counts, with it off they still say what merging would fold.
    let (groups, merged_groups) = if cfg.merge.is_some() {
        (
            key_spellings.len(),
            key_spellings.values().filter(|&&n| n > 1).count(),
        )
    } else {
        (raw_models, 0)
    };
    let days = match (cfg.lo, cfg.hi) {
        (Some(lo), Some(hi)) => (i64::from(hi) - i64::from(lo)).max(0),
        (Some(lo), None) => (i64::from(cfg.today) + 1 - i64::from(lo)).max(0),
        (None, Some(hi)) => match earliest {
            Some(e) => (i64::from(hi) - i64::from(e)).max(0),
            None => 0,
        },
        (None, None) => match earliest {
            Some(e) => (i64::from(cfg.today) + 1 - i64::from(e)).max(0),
            None => 0,
        },
    };
    HistoryParts {
        span,
        models: model_rows,
        apps: app_rows,
        cross: cross_rows,
        merge: MergeStats {
            raw_models,
            groups,
            merged_groups,
            merged_variants: raw_models.saturating_sub(groups),
            blocked: blocked_flats.len(),
        },
        unpriced_events,
        peer_events,
        days: days.min(i64::from(u32::MAX)) as u32,
        local_only: cfg.local_only,
    }
}

fn intern(table: &mut Vec<String>, index: &mut HashMap<String, u16>, name: &str) -> u16 {
    if let Some(&i) = index.get(name) {
        return i;
    }
    let Ok(i) = u16::try_from(table.len()) else {
        return u16::MAX;
    };
    table.push(name.to_string());
    index.insert(name.to_string(), i);
    i
}

impl Store {
    /// The history page's view: cube first, one grouped SQL scan when the cube
    /// declines (peers folded in at their native hour precision, so
    /// `local_only` only flips when a requested device is unknown to the cube).
    // The frozen UI contract fixes this parameter list.
    #[allow(clippy::too_many_arguments)]
    pub fn history_from_cube_for(
        &self,
        cube: &Cube,
        identities: &[ModelIdentity],
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
        merge_on: bool,
    ) -> Result<HistoryVm> {
        let map = MergeMap::build(identities);
        self.history_from_cube_with_map(cube, &map, range, apps, models, devices, merge_on)
    }

    /// [`Store::history_from_cube_for`] reusing a pre-built [`MergeMap`].
    #[allow(clippy::too_many_arguments)]
    pub fn history_from_cube_with_map(
        &self,
        cube: &Cube,
        map: &MergeMap,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
        merge_on: bool,
    ) -> Result<HistoryVm> {
        crate::fx::apply(self);
        let parts = match cube.history_parts_with(range, apps, models, devices, Some(map), merge_on)
        {
            Some(p) => p,
            None => {
                self.history_sql_parts(cube, range, apps, models, devices, Some(map), merge_on)?
            }
        };
        Ok(HistoryVm {
            range,
            merge_on,
            span: parts.span,
            models: parts.models,
            apps: parts.apps,
            cross: parts.cross,
            merge: parts.merge,
            unpriced_events: parts.unpriced_events,
            peer_events: parts.peer_events,
            local_only: parts.local_only,
            days: parts.days,
        })
    }

    /// The SQL fallback: this device's groups in one scan over `[start, end)`,
    /// then the peers' hour-level groups re-bucketed into the same day frame.
    ///
    /// The frame is the **current** system offset, never the cube's: the cube
    /// only declines when its own frame can no longer answer (a range edge that
    /// is not a day boundary in it, or a stale "today" after a DST shift /
    /// timezone change), so `scope_where`'s `range.start_ms()` — which is
    /// always computed in the current frame — would otherwise disagree with the
    /// day buckets and drop after-midnight events of `Range::Today` into
    /// yesterday. Peers are re-bucketed with the very same `off_ms`.
    #[allow(clippy::too_many_arguments)]
    fn history_sql_parts(
        &self,
        cube: &Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
        merge: Option<&MergeMap>,
        apply_merge: bool,
    ) -> Result<HistoryParts> {
        let off_ms = crate::cube::current_offset_ms();
        let include_local = devices.is_none_or(|d| d.iter().any(|x| x == cube.local_device()));
        let mut app_table: Vec<String> = Vec::new();
        let mut model_table: Vec<String> = Vec::new();
        let mut app_index: HashMap<String, u16> = HashMap::new();
        let mut model_index: HashMap<String, u16> = HashMap::new();
        let mut groups: Vec<HistGroup> = Vec::new();

        if include_local {
            let (w, p) = scope_where(range.start_ms(), range.end_ms(), apps, models);
            let speed = speed_exprs();
            // Floor division matches Rust `div_euclid` for negative timestamps.
            let day_expr = format!(
                "CASE WHEN ts_start IS NULL THEN NULL \
                 WHEN ts_start + {off_ms} >= 0 THEN (ts_start + {off_ms}) / {DAY_MS} \
                 ELSE ((ts_start + {off_ms}) - ({DAY_MS} - 1)) / {DAY_MS} END"
            );
            let mut st = self.conn().prepare(&format!(
                "SELECT {day_expr} AS d, app, {MODEL_EXPR} AS m, COUNT(*),
                        COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0),
                        COALESCE(SUM(reasoning_tokens),0), COALESCE(SUM(cache_read_tokens),0),
                        COALESCE(SUM(cache_write_5m_tokens+cache_write_1h_tokens),0),
                        COALESCE(SUM(credits),0), COALESCE(SUM(cost_usd),0), COALESCE(SUM(active_ms),0),
                        COALESCE(SUM(unclassified_tokens),0), {speed}, {UNPRICED_SUM}
                 FROM usage_events {w} GROUP BY d, app, m"
            ))?;
            let rows = st.query_map(rusqlite::params_from_iter(p.iter()), |r| {
                let n = |i: usize| -> rusqlite::Result<u64> {
                    Ok(u64::try_from(r.get::<_, i64>(i)?).unwrap_or(0))
                };
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    [
                        n(3)?,
                        n(4)?,
                        n(5)?,
                        n(6)?,
                        n(7)?,
                        n(8)?,
                        n(11)?,
                        n(12)?,
                        n(13)?,
                        n(14)?,
                        n(15)?,
                        n(16)?,
                        n(17)?,
                        n(18)?,
                        n(19)?,
                        n(20)?,
                        n(21)?,
                    ],
                    r.get::<_, f64>(9)?,
                    r.get::<_, f64>(10)?,
                ))
            })?;

            for row in rows {
                let (day, app, model, c, credits, cost) = row?;
                groups.push(HistGroup {
                    day: day.map(|d| d as i32),
                    app: intern(&mut app_table, &mut app_index, &app),
                    model: intern(&mut model_table, &mut model_index, &model),
                    device: 0,
                    events: c[0],
                    input: c[1],
                    output: c[2],
                    reasoning: c[3],
                    cache_read: c[4],
                    cache_write: c[5],
                    unclassified: c[7],
                    credits,
                    cost,
                    active_ms: c[6],
                    speed_in: c[8],
                    speed_out: c[9],
                    speed_ms: c[10],
                    speed_est_ms: c[11],
                    prefill_in: c[12],
                    ttft_ms: c[13],
                    decode_out: c[14],
                    decode_ms: c[15],
                    unpriced: c[16],
                });
            }
        }
        for mut g in cube.peer_history_groups(range, apps, models, devices, off_ms) {
            let app = cube.app_table()[usize::from(g.app)].clone();
            let model = cube.model_table()[usize::from(g.model)].clone();
            g.app = intern(&mut app_table, &mut app_index, &app);
            g.model = intern(&mut model_table, &mut model_index, &model);
            groups.push(g);
        }

        let lo = range.start_ms().map(|ms| day_index(off_ms, ms));
        let hi = range
            .end_ms()
            .map(|ms| day_index(off_ms, ms.saturating_sub(1)) + 1);
        let cfg = FoldCfg {
            apps: &app_table,
            models: &model_table,
            merge,
            apply_merge,
            off_ms,
            lo,
            hi,
            today: day_index(off_ms, crate::store::now_ms()),
            local_only: unknown_device(cube.device_ids(), devices),
        };
        Ok(fold_history(groups.into_iter(), &cfg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CostSource, Provenance, UsageEvent};
    use crate::viewmodel::day_start_ms;

    #[allow(clippy::too_many_arguments)]
    fn put(
        s: &Store,
        n: u64,
        app: &str,
        model: &str,
        pricing: Option<&str>,
        days_ago: i64,
        out: u64,
        cost: f64,
    ) {
        let e = UsageEvent {
            dedup_key: format!("h{n}"),
            app: app.into(),
            model: Some(model.into()),
            pricing_model: pricing.map(str::to_string),
            ts_start: Some(day_start_ms(days_ago) + 3_600_000),
            input_tokens: 100,
            output_tokens: out,
            cache_read_tokens: out / 2,
            cost_usd: Some(cost),
            cost_source: Some(if pricing.is_some() {
                CostSource::Computed
            } else {
                CostSource::Unpriced
            }),
            provenance: Provenance::LocalJsonl,
            active_ms: Some(out as i64),
            duration_ms: Some(out as i64 * 11),
            ..Default::default()
        };
        s.upsert_event(&e).unwrap();
    }

    /// [`put`] at an explicit instant — the timezone-frame fixtures need an
    /// event at a chosen epoch ms rather than "1h after some local midnight".
    #[allow(clippy::too_many_arguments)]
    fn put_at(
        s: &Store,
        n: u64,
        app: &str,
        model: &str,
        pricing: Option<&str>,
        ts: i64,
        out: u64,
        cost: f64,
    ) {
        let e = UsageEvent {
            dedup_key: format!("h{n}"),
            app: app.into(),
            model: Some(model.into()),
            pricing_model: pricing.map(str::to_string),
            ts_start: Some(ts),
            input_tokens: 100,
            output_tokens: out,
            cache_read_tokens: out / 2,
            cost_usd: Some(cost),
            cost_source: Some(if pricing.is_some() {
                CostSource::Computed
            } else {
                CostSource::Unpriced
            }),
            provenance: Provenance::LocalJsonl,
            active_ms: Some(out as i64),
            duration_ms: Some(out as i64 * 11),
            ..Default::default()
        };
        s.upsert_event(&e).unwrap();
    }

    /// A synthetic stand-in for the real ledger's spelling zoo: every pair the
    /// merge rules must fold, every pair they must keep apart, and one bucket
    /// whose two pricing keys trip the guardrail.
    fn merge_ledger() -> Store {
        let s = Store::open_memory().unwrap();
        let mut n = 0u64;
        let mut add = |app: &str, model: &str, pricing: Option<&str>, days_ago: i64, out: u64| {
            n += 1;
            let cost = if pricing.is_some() {
                out as f64 * 0.01
            } else {
                0.0
            };
            put(&s, n, app, model, pricing, days_ago, out, cost);
        };
        // --- must merge -----------------------------------------------------
        add("claude", "glm-5.3", Some("glm-5.3"), 0, 30);
        add("codex", "GLM-5.3", Some("glm-5.3"), 1, 20);
        add("cursor", "custom-local:glm-5.3", None, 2, 10);
        add("claude", "GLM-5.3-Flash", None, 0, 40);
        add("codex", "glm-5.3-flash", None, 1, 30);
        add("cursor", "zai-org/GLM-5.3-Flash", None, 2, 20);
        add("claude", "qwen3.8-max", None, 3, 25);
        add("codex", "Qwen3.8-Max", None, 4, 15);
        add(
            "claude",
            "deepseek-v4.1-flash",
            Some("deepseek-v4.1-flash"),
            0,
            50,
        );
        add("codex", "deepseek-v41-flash", None, 1, 12);
        add(
            "cursor",
            "deepseek-ai/DeepSeek-V4.1-Flash",
            Some("deepseek-v4.1-flash"),
            2,
            8,
        );
        add("claude", "moonshotai/Kimi-K3.1-Pro", None, 3, 33);
        add("codex", "kimi-k3.1-pro", None, 4, 22);
        add("claude", "deepseek-v4-pro", Some("deepseek-v4-pro"), 5, 60);
        add(
            "codex",
            "deepseek-v4-pro-202606",
            Some("deepseek-v4-pro"),
            6,
            45,
        );
        add("claude", "claude-opus-5-5", Some("claude-opus-5-5"), 0, 70);
        add(
            "codex",
            "claude-opus-5-5-high",
            Some("claude-opus-5-5"),
            1,
            55,
        );
        add(
            "cursor",
            "claude-opus-5-5-medium",
            Some("claude-opus-5-5"),
            2,
            35,
        );
        add("claude", "swe-2-medium", Some("gemini-4-argon"), 3, 44);
        add("codex", "gemini-4-argon", Some("gemini-4-argon"), 4, 26);
        // --- must NOT merge -------------------------------------------------
        add("claude", "claude-opus-5", None, 5, 31);
        add("codex", "deepseek-v4-flash", None, 6, 32);
        add("claude", "longcat-2.5", None, 7, 33);
        add("codex", "longcat-2.5-preview-free", None, 8, 34);
        add("claude", "muse-spark-1.2-contributor", None, 9, 35);
        add("codex", "muse-spark-1.2-free", None, 0, 36);
        add("claude", "kimi-k3-1", None, 1, 37);
        add("codex", "claude-fable-5.2", None, 2, 38);
        add("cursor", "claude-fable-5.2:free", None, 3, 39);
        add("claude", "gpt-5", None, 4, 41);
        add("codex", "gpt-5-mini", None, 5, 42);
        add("claude", "gemini-3.1-pro", None, 6, 43);
        add("codex", "gemini-3.1-pro-preview", None, 7, 44);
        add("claude", "mmodel", None, 8, 45);
        add("codex", "mmodel_latest", None, 9, 46);
        add("claude", "swe-2-max", Some("swe-2-max"), 0, 47);
        add(
            "codex",
            "swe-2-max-lightning",
            Some("swe-2-max-lightning"),
            1,
            48,
        );
        // --- guardrail: one flat bucket, two pricing keys --------------------
        add("claude", "guard-rail-x", Some("guard-p1"), 2, 49);
        add("codex", "GUARD-RAIL-X", Some("guard-p2"), 3, 51);
        add("cursor", "Guard-Rail-X", None, 4, 52);
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn add_peer(
        store: &Store,
        id: &str,
        hour: i64,
        app: &str,
        model: &str,
        events: i64,
        tokens: i64,
        cost: f64,
    ) {
        store
            .conn()
            .execute(
                "INSERT OR REPLACE INTO peers(device_id,name,fingerprint,last_address,paired_at,enabled)
                 VALUES (?1,'Peer',?2,'127.0.0.1',0,1)",
                rusqlite::params![id, format!("fp-{id}")],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT OR REPLACE INTO peer_groups(device_id,utc_hour,app,model,events,input_tokens,
                    output_tokens,reasoning_tokens,cache_read_tokens,cache_write_tokens,
                    unclassified_tokens,credits,cost_usd,active_ms,duration_ms,speed_in,speed_out,
                    speed_ms,speed_est_ms,prefill_in,ttft_ms,decode_out,decode_ms)
                 VALUES (?1,?2,?3,?4,?5,?6,0,0,0,0,0,0,?7,0,0,0,0,0,0,0,0,0,0)",
                rusqlite::params![id, hour, app, model, events, tokens, cost],
            )
            .unwrap();
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
    }

    fn assert_totals(a: &Totals, b: &Totals, what: &str) {
        assert_eq!(a.events, b.events, "{what} events");
        assert_eq!(a.input_tokens, b.input_tokens, "{what} input");
        assert_eq!(a.output_tokens, b.output_tokens, "{what} output");
        assert_eq!(a.reasoning_tokens, b.reasoning_tokens, "{what} reasoning");
        assert_eq!(
            a.cache_read_tokens, b.cache_read_tokens,
            "{what} cache_read"
        );
        assert_eq!(
            a.cache_write_tokens, b.cache_write_tokens,
            "{what} cache_write"
        );
        assert_eq!(
            a.unclassified_tokens, b.unclassified_tokens,
            "{what} unclassified"
        );
        assert_eq!(a.active_ms, b.active_ms, "{what} active_ms");
        assert!(close(a.credits, b.credits), "{what} credits");
        assert!(close(a.cost_usd, b.cost_usd), "{what} cost");
    }

    fn sum_rows(rows: &[HistoryRow]) -> Totals {
        let mut t = Totals::default();
        for r in rows {
            let m = &r.metrics;
            t.events += m.events;
            t.input_tokens += m.input;
            t.output_tokens += m.output;
            t.reasoning_tokens += m.reasoning;
            t.cache_read_tokens += m.cache_read;
            t.cache_write_tokens += m.cache_write;
            t.unclassified_tokens += m.unclassified;
            t.credits += m.credits;
            t.cost_usd += m.cost_usd;
            t.active_ms += m.active_ms;
        }
        t
    }

    fn sum_cross(rows: &[HistoryCrossRow]) -> Totals {
        let mut t = Totals::default();
        for r in rows {
            let m = &r.metrics;
            t.events += m.events;
            t.input_tokens += m.input;
            t.output_tokens += m.output;
            t.reasoning_tokens += m.reasoning;
            t.cache_read_tokens += m.cache_read;
            t.cache_write_tokens += m.cache_write;
            t.unclassified_tokens += m.unclassified;
            t.credits += m.credits;
            t.cost_usd += m.cost_usd;
            t.active_ms += m.active_ms;
        }
        t
    }

    fn row_of<'a>(vm: &'a HistoryVm, name: &str) -> &'a HistoryRow {
        vm.models
            .iter()
            .find(|r| r.variants.iter().any(|v| v.name == name))
            .unwrap_or_else(|| panic!("no row holds {name}"))
    }

    fn vm_for(store: &Store, range: Range, merge_on: bool) -> HistoryVm {
        let cube = Cube::build(store).unwrap();
        let ids = store.model_identities().unwrap();
        store
            .history_from_cube_for(&cube, &ids, range, None, None, None, merge_on)
            .unwrap()
    }

    /// Every real-ledger pair that must fold, and every pair that must not.
    fn merge_map_folds_and_separates_the_real_spellings() {
        let store = merge_ledger();
        let map = MergeMap::build(&store.model_identities().unwrap());
        let same = [
            ("glm-5.3", "GLM-5.3"),
            ("glm-5.3", "custom-local:glm-5.3"),
            ("GLM-5.3-Flash", "glm-5.3-flash"),
            ("GLM-5.3-Flash", "zai-org/GLM-5.3-Flash"),
            ("qwen3.8-max", "Qwen3.8-Max"),
            ("deepseek-v4.1-flash", "deepseek-v41-flash"),
            ("deepseek-v4.1-flash", "deepseek-ai/DeepSeek-V4.1-Flash"),
            ("moonshotai/Kimi-K3.1-Pro", "kimi-k3.1-pro"),
            ("deepseek-v4-pro", "deepseek-v4-pro-202606"),
            ("claude-opus-5-5", "claude-opus-5-5-high"),
            ("claude-opus-5-5", "claude-opus-5-5-medium"),
            ("swe-2-medium", "gemini-4-argon"),
        ];
        for (a, b) in same {
            assert_eq!(map.key_of(a), map.key_of(b), "{a} must fold into {b}");
        }
        let apart = [
            ("claude-opus-5", "claude-opus-5-5"),
            ("deepseek-v4-flash", "deepseek-v4.1-flash"),
            ("deepseek-v4-flash", "deepseek-v4-pro"),
            ("deepseek-v4.1-flash", "deepseek-v4-pro"),
            ("longcat-2.5", "longcat-2.5-preview-free"),
            ("muse-spark-1.2-contributor", "muse-spark-1.2-free"),
            ("kimi-k3-1", "kimi-k3.1-pro"),
            ("claude-fable-5.2", "claude-fable-5.2:free"),
            ("gpt-5", "gpt-5-mini"),
            ("gemini-3.1-pro", "gemini-3.1-pro-preview"),
            ("mmodel", "mmodel_latest"),
            ("swe-2-max", "swe-2-max-lightning"),
        ];
        for (a, b) in apart {
            assert_ne!(map.key_of(a), map.key_of(b), "{a} must not fold into {b}");
        }
        // reasons: pricing-key groups vs spelling groups
        assert_eq!(
            map.reason(map.key_of("deepseek-v4-pro")),
            MergeReason::PriceKey
        );
        assert_eq!(
            map.reason(map.key_of("claude-opus-5-5")),
            MergeReason::PriceKey
        );
        assert_eq!(
            map.reason(map.key_of("GLM-5.3-Flash")),
            MergeReason::Spelling
        );
        assert_eq!(map.reason(map.key_of("glm-5.3")), MergeReason::Spelling);
        assert_eq!(map.reason(map.key_of("gpt-5")), MergeReason::Single);
        // display: pricing key first, else the busiest spelling
        assert_eq!(map.display(map.key_of("swe-2-medium")), "gemini-4-argon");
        assert_eq!(map.display(map.key_of("glm-5.3")), "glm-5.3");
        assert_eq!(map.display(map.key_of("GLM-5.3-Flash")), "GLM-5.3-Flash");
        // whole-ledger variant list
        let key = map.key_of("glm-5.3");
        assert_eq!(map.variant_names(key).len(), 3);
        // topology counters
        let st = map.stats();
        assert_eq!(st.raw_models, 40);
        assert_eq!(st.groups, st.raw_models - st.merged_variants);
        assert_eq!(st.merged_variants, st.raw_models - st.groups);
        assert_eq!(st.blocked, 1, "the guard-rail bucket must be refused");
        // unknown spelling → R: fallback, never a panic
        assert_eq!(map.key_of("peer-only-model"), "R:peer-only-model");
        assert_eq!(map.display("R:peer-only-model"), "peer-only-model");
        assert_eq!(map.reason("R:peer-only-model"), MergeReason::Single);
        assert_eq!(map.variant_names("R:peer-only-model"), &[] as &[String]);
    }

    /// Two spellings that flatten to nothing, and one name carrying two
    /// pricing keys, must both refuse to merge.
    fn degenerate_spellings_never_merge() {
        let id = |name: &str, pricing: Option<&str>| ModelIdentity {
            name: name.to_string(),
            pricing: pricing.map(str::to_string),
            events: 1,
            unpriced_events: u64::from(pricing.is_none()),
        };
        let flat_empty = MergeMap::build(&[id("???", None), id("!!!", None)]);
        assert_ne!(flat_empty.key_of("???"), flat_empty.key_of("!!!"));
        assert_eq!(flat_empty.stats().raw_models, 2);
        assert_eq!(flat_empty.stats().groups, 2);

        let ambiguous = MergeMap::build(&[
            id("amb", Some("p1")),
            id("amb", Some("p2")),
            id("AMB", Some("p1")),
        ]);
        assert_eq!(
            ambiguous.key_of("amb"),
            "R:amb",
            "never across pricing keys"
        );
        assert_eq!(ambiguous.key_of("AMB"), "P:p1");
        assert_eq!(ambiguous.stats().blocked, 1);
        assert_eq!(ambiguous.stats().groups, 2);
    }

    /// The cross-thread contract: every history type is `Send` + `Sync`.
    fn history_types_cross_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<ModelIdentity>();
        send_sync::<MergeMap>();
        send_sync::<MergeStats>();
        send_sync::<HistoryMetrics>();
        send_sync::<HistoryRow>();
        send_sync::<HistoryCrossRow>();
        send_sync::<HistoryVm>();
    }

    /// Guardrail: two distinct non-empty pricing keys never share a row.
    fn no_row_mixes_two_pricing_keys() {
        let store = merge_ledger();
        let map = MergeMap::build(&store.model_identities().unwrap());
        assert!(map.stats().blocked >= 1);
        let vm = vm_for(&store, Range::All, true);
        assert!(vm.merge.blocked >= 1, "range counters keep the refusal");
        for row in &vm.models {
            let mut seen: BTreeSet<&str> = BTreeSet::new();
            for v in &row.variants {
                if let Some(p) = v.pricing.as_deref().filter(|p| !p.is_empty()) {
                    seen.insert(p);
                }
            }
            assert!(seen.len() <= 1, "row {} mixes pricing keys", row.key);
        }
        // the blocked bucket's three spellings stay on three rows
        assert_ne!(
            row_of(&vm, "guard-rail-x").key,
            row_of(&vm, "GUARD-RAIL-X").key
        );
        assert_ne!(
            row_of(&vm, "guard-rail-x").key,
            row_of(&vm, "Guard-Rail-X").key
        );
        assert_ne!(
            row_of(&vm, "GUARD-RAIL-X").key,
            row_of(&vm, "Guard-Rail-X").key
        );
    }

    /// Invariant 1: Σ model rows == span == the overview's span.
    fn history_rows_sum_to_the_overview_span() {
        let store = merge_ledger();
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        for range in [Range::Today, Range::Week, Range::Month, Range::All] {
            for merge_on in [false, true] {
                let vm = store
                    .history_from_cube_for(&cube, &ids, range, None, None, None, merge_on)
                    .unwrap();
                let ov = store
                    .overview_from_cube_for(&cube, range, None, None, None)
                    .unwrap();
                assert_totals(&vm.span, &ov.span, &format!("span {range:?}"));
                assert_totals(
                    &sum_rows(&vm.models),
                    &vm.span,
                    &format!("models {range:?} merge={merge_on}"),
                );
                assert_totals(
                    &sum_rows(&vm.apps),
                    &vm.span,
                    &format!("apps {range:?} merge={merge_on}"),
                );
                assert_totals(
                    &sum_cross(&vm.cross),
                    &vm.span,
                    &format!("cross {range:?} merge={merge_on}"),
                );
            }
        }
        // filters scope the history exactly like the overview
        let apps = vec!["claude".to_string()];
        let models = vec!["glm-5.3".to_string(), "gpt-5".to_string()];
        let vm = store
            .history_from_cube_for(
                &cube,
                &ids,
                Range::All,
                Some(&apps),
                Some(&models),
                None,
                true,
            )
            .unwrap();
        let ov = store
            .overview_from_cube_for(&cube, Range::All, Some(&apps), Some(&models), None)
            .unwrap();
        assert_totals(&vm.span, &ov.span, "filtered span");
        assert_totals(&sum_rows(&vm.models), &vm.span, "filtered models");
    }

    /// Invariant 2: merge on/off agree on span, rows and variant bookkeeping.
    fn merge_on_and_off_agree_on_span_and_variants() {
        let store = merge_ledger();
        let off = vm_for(&store, Range::All, false);
        let on = vm_for(&store, Range::All, true);
        assert_totals(&on.span, &off.span, "span merge on/off");
        assert_eq!(off.models.len(), off.merge.raw_models);
        assert!(off.models.iter().all(|r| r.variants.len() == 1));
        assert_eq!(on.models.len(), on.merge.groups);
        assert_eq!(
            on.merge.merged_variants,
            on.merge.raw_models - on.merge.groups
        );
        assert!(on.merge.merged_groups > 0);
        assert_eq!(
            on.merge.blocked, off.merge.blocked,
            "the guardrail describes the buckets, not the switch"
        );
        // The stats describe the topology, not the switch: the off-state
        // "N groups can be merged" hint has to read the same numbers, or the
        // default view would claim there is nothing to merge.
        assert_eq!(
            off.merge, on.merge,
            "merge stats must not depend on the switch"
        );
        assert!(
            off.merge.merged_groups > 0,
            "the off-state hint must still see the mergeable groups"
        );

        let mut off_names: BTreeSet<String> = BTreeSet::new();
        for r in &off.models {
            assert!(
                off_names.insert(r.name.clone()),
                "duplicate off row {}",
                r.name
            );
        }
        let mut on_names: BTreeSet<String> = BTreeSet::new();
        for r in &on.models {
            let events: u64 = r.variants.iter().map(|v| v.events).sum();
            assert_eq!(events, r.metrics.events, "variant events {} ", r.key);
            for v in &r.variants {
                assert!(
                    on_names.insert(v.name.clone()),
                    "variant {} in two rows",
                    v.name
                );
            }
        }
        assert_eq!(
            on_names, off_names,
            "merge must not invent or drop spellings"
        );
    }

    /// Invariant 4: contiguous daily points that sum back to the row.
    fn daily_points_are_contiguous_and_sum_to_the_row() {
        let store = merge_ledger();
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        for range in [Range::Week, Range::Month, Range::All] {
            let vm = store
                .history_from_cube_for(&cube, &ids, range, None, None, None, true)
                .unwrap();
            for row in &vm.models {
                assert!(!row.daily.is_empty(), "row {} has dated events", row.key);
                let (first, last) = (row.first_ms.unwrap(), row.last_ms.unwrap());
                assert!(first <= last, "row {} first/last", row.key);
                assert_eq!(row.daily.len() as i64, (last - first) / DAY_MS + 1);
                for pair in row.daily.windows(2) {
                    assert_eq!(pair[1].day, pair[0].day + 1, "gap in {}", row.key);
                }
                let events: u64 = row.daily.iter().map(|p| p.events).sum();
                let tokens: u64 = row.daily.iter().map(|p| p.tokens).sum();
                let cost: f64 = row.daily.iter().map(|p| p.cost_usd).sum();
                assert_eq!(events, row.metrics.events, "daily events {}", row.key);
                assert_eq!(tokens, row.metrics.headline_tokens(), "daily tokens");
                assert!(close(cost, row.metrics.cost_usd), "daily cost {}", row.key);
                assert_eq!(
                    row.active_days,
                    row.daily.iter().filter(|p| p.events > 0).count() as u32
                );
            }
        }
    }

    /// Invariant 5: empty ledger, empty window, all-unpriced ledger and a
    /// peer-only spelling all answer without panicking.
    fn empty_unpriced_and_unknown_ledgers_answer() {
        // empty ledger
        let empty = Store::open_memory().unwrap();
        let vm = vm_for(&empty, Range::All, true);
        assert!(vm.models.is_empty() && vm.apps.is_empty() && vm.cross.is_empty());
        assert_eq!(vm.span.events, 0);
        assert_eq!(vm.days, 0);

        // empty window inside a populated ledger
        let store = merge_ledger();
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        let window = Range::custom(day_start_ms(40), day_start_ms(41));
        let mut vm = store
            .history_from_cube_for(&cube, &ids, Range::All, None, None, None, true)
            .unwrap();
        assert!(vm.apply_cube_for(&cube, &ids, window, None, None, None, true));
        assert!(vm.models.is_empty());
        assert_eq!(vm.span.events, 0);
        assert_eq!(vm.days, 1);

        // all unpriced: the badge count matches Store::unpriced_models
        let unpriced = Store::open_memory().unwrap();
        put(&unpriced, 1, "claude", "mystery-a", None, 0, 10, 0.0);
        put(&unpriced, 2, "codex", "MYSTERY-A", None, 1, 20, 0.0);
        let vm = vm_for(&unpriced, Range::All, true);
        assert_eq!(vm.unpriced_events, 2);
        assert_eq!(vm.span.cost_usd, 0.0);
        let badge: u64 = unpriced
            .unpriced_models()
            .unwrap()
            .iter()
            .map(|(_, n)| n)
            .sum();
        assert_eq!(vm.unpriced_events, badge);
        assert_eq!(vm.models.len(), 1, "case-only spellings still merge");
        assert_eq!(vm.models[0].metrics.unpriced_events, 2);

        // a peer-only spelling the identity table never saw
        let peer_store = merge_ledger();
        let hour = crate::store::now_ms() / 3_600_000;
        add_peer(
            &peer_store,
            "peer-1",
            hour,
            "claude",
            "peer-only-model",
            3,
            400,
            1.25,
        );
        let cube = Cube::build(&peer_store).unwrap();
        let ids = peer_store.model_identities().unwrap();
        let vm = peer_store
            .history_from_cube_for(&cube, &ids, Range::All, None, None, None, true)
            .unwrap();
        let row = row_of(&vm, "peer-only-model");
        assert_eq!(row.key, "R:peer-only-model");
        assert_eq!(row.reason, MergeReason::Single);
        assert_eq!(row.metrics.peer_events, 3);
        assert!(!vm.local_only);
    }

    /// Invariant 6: a device filter really scopes the peers.
    fn device_filter_scopes_peer_events() {
        let store = merge_ledger();
        let hour = crate::store::now_ms() / 3_600_000;
        add_peer(&store, "peer-1", hour, "claude", "glm-5.3", 4, 500, 2.5);
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        let local = vec![cube.local_device().to_string()];
        let only_local = store
            .history_from_cube_for(&cube, &ids, Range::All, None, None, Some(&local), true)
            .unwrap();
        assert_eq!(only_local.peer_events, 0);
        assert!(only_local.models.iter().all(|r| r.metrics.peer_events == 0));
        assert!(!only_local.local_only);

        let all = store
            .history_from_cube_for(&cube, &ids, Range::All, None, None, None, true)
            .unwrap();
        assert_eq!(all.peer_events, 4);
        let ov = store
            .overview_from_cube_for(&cube, Range::All, None, None, None)
            .unwrap();
        assert_totals(&all.span, &ov.span, "peer span");
        assert_totals(&sum_rows(&all.models), &all.span, "peer models");

        // a device the cube has never seen is honest about not folding it
        let ghost = vec!["ghost-device".to_string()];
        let vm = store
            .history_from_cube_for(&cube, &ids, Range::All, None, None, Some(&ghost), true)
            .unwrap();
        assert!(vm.local_only);
    }

    /// The cube declines a sub-day window; the SQL fallback then has to agree
    /// with the overview's own fallback.
    fn sql_fallback_matches_the_overview_fallback() {
        let store = merge_ledger();
        let hour = crate::store::now_ms() / 3_600_000;
        add_peer(&store, "peer-1", hour, "claude", "glm-5.3", 4, 500, 2.5);
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        let window = Range::custom(day_start_ms(2) + 3_600_000, day_start_ms(0) + 7_200_000);
        assert!(
            cube.history_parts_for(window, None, None, None, None)
                .is_none(),
            "a sub-day edge must decline"
        );
        for merge_on in [false, true] {
            let vm = store
                .history_from_cube_for(&cube, &ids, window, None, None, None, merge_on)
                .unwrap();
            let ov = store
                .overview_from_cube_for(&cube, window, None, None, None)
                .unwrap();
            assert_totals(&vm.span, &ov.span, "fallback span");
            assert_totals(&sum_rows(&vm.models), &vm.span, "fallback models");
            assert_totals(&sum_rows(&vm.apps), &vm.span, "fallback apps");
            assert!(!vm.local_only);
            assert_eq!(vm.range, window);
            assert_eq!(vm.merge_on, merge_on);
        }
    }

    /// Rates keep numerator and denominator apart; the trend feed matches.
    fn rates_and_trend_buckets_follow_the_row() {
        let store = merge_ledger();
        let vm = vm_for(&store, Range::All, true);
        let row = &vm.models[0];
        let m = &row.metrics;
        assert_eq!(
            m.headline_tokens(),
            m.input + m.output + m.cache_read + m.unclassified
        );
        assert!(m.output_tps().unwrap() > 0.0);
        assert!(m.input_tps().unwrap() > 0.0);
        assert!(m.total_tps().unwrap() > 0.0);
        assert_eq!(m.speed_est_ratio(), 0.0);
        assert!(m.prefill_tps().is_none(), "no ttft in the fixture");
        assert!(m.decode_tps().is_none());
        let empty = HistoryMetrics::default();
        assert!(empty.output_tps().is_none());
        assert_eq!(empty.speed_est_ratio(), 0.0);

        let buckets = vm.trend_buckets(row);
        assert_eq!(buckets.len(), row.daily.len());
        assert_eq!(buckets[0].date, civil_date(i64::from(row.daily[0].day)));
        assert_eq!(buckets[0].tokens, row.daily[0].tokens);
        assert_eq!(
            buckets[0].top,
            vec![(row.name.clone(), row.daily[0].tokens)]
        );
        // breakdown is ordered by cost, descending
        for pair in row.breakdown.windows(2) {
            assert!(pair[0].cost_usd >= pair[1].cost_usd);
        }
    }

    /// The identity scan is whole-ledger and matches the unpriced badge.
    fn identities_cover_the_whole_ledger() {
        let store = merge_ledger();
        let ids = store.model_identities().unwrap();
        let events: u64 = ids.iter().map(|i| i.events).sum();
        assert_eq!(events, store.event_count(None, None).unwrap());
        let unpriced: u64 = ids.iter().map(|i| i.unpriced_events).sum();
        let badge: u64 = store
            .unpriced_models()
            .unwrap()
            .iter()
            .map(|(_, n)| n)
            .sum();
        assert_eq!(unpriced, badge);
        assert!(ids.iter().all(|i| !i.name.is_empty()));
    }

    /// What the UI actually renders — the row, not the topology — must follow
    /// the one shared rule: a priced group shows its pricing key, a purely
    /// unpriced group shows the spelling with the most events *in range*, and
    /// the reason follows the in-range members.
    fn row_level_names_and_reasons_follow_the_shared_rule() {
        let store = merge_ledger();
        let vm = vm_for(&store, Range::All, true);
        // priced group → the pricing key, never a member spelling
        let swe = row_of(&vm, "swe-2-medium");
        assert_eq!(
            swe.name, "gemini-4-argon",
            "priced row shows the pricing key"
        );
        assert_eq!(swe.reason, MergeReason::PriceKey);
        let opus = row_of(&vm, "claude-opus-5-5");
        assert_eq!(opus.name, "claude-opus-5-5");
        assert_eq!(opus.reason, MergeReason::PriceKey);
        // priced key with one unpriced member → still the pricing key, but the
        // reason is Spelling (not every member carries that pricing key)
        let glm = row_of(&vm, "glm-5.3");
        assert_eq!(glm.name, "glm-5.3");
        assert_eq!(glm.reason, MergeReason::Spelling);
        // purely unpriced group → the busiest spelling in range
        let flash = row_of(&vm, "GLM-5.3-Flash");
        assert_eq!(flash.name, "GLM-5.3-Flash");
        assert_eq!(flash.reason, MergeReason::Spelling);
        // one spelling → Single
        let gpt = row_of(&vm, "gpt-5");
        assert_eq!(gpt.name, "gpt-5");
        assert_eq!(gpt.reason, MergeReason::Single);
        // the guardrail's unpriced spelling keeps its own Single row
        let guard = row_of(&vm, "Guard-Rail-X");
        assert_eq!(guard.name, "Guard-Rail-X");
        assert_eq!(guard.reason, MergeReason::Single);
        // merge off → one row per spelling, always Single, named after itself
        let off = vm_for(&store, Range::All, false);
        for row in &off.models {
            assert_eq!(row.variants.len(), 1, "off row {}", row.key);
            assert_eq!(row.name, row.variants[0].name, "off row {}", row.key);
            assert_eq!(row.reason, MergeReason::Single, "off row {}", row.key);
        }
    }

    /// The two scopes are deliberately different, and this pins which is which:
    /// the topology names the ledger-wide busiest spelling, a row names the
    /// busiest spelling *in range*.
    fn in_range_and_whole_ledger_names_differ_by_design() {
        let store = Store::open_memory().unwrap();
        // `alpha-one`: 3 events five days ago + 1 today → ledger-wide busiest.
        for n in 1..=3 {
            put(&store, n, "claude", "alpha-one", None, 5, 10, 0.0);
        }
        put(&store, 4, "claude", "alpha-one", None, 0, 10, 0.0);
        // `ALPHA-ONE`: 2 events today → busiest in range.
        put(&store, 5, "codex", "ALPHA-ONE", None, 0, 20, 0.0);
        put(&store, 6, "codex", "ALPHA-ONE", None, 0, 20, 0.0);

        let map = MergeMap::build(&store.model_identities().unwrap());
        let key = map.key_of("alpha-one");
        assert_eq!(key, map.key_of("ALPHA-ONE"), "case-only spellings merge");
        assert_eq!(map.reason(key), MergeReason::Spelling);
        assert_eq!(
            map.display(key),
            "alpha-one",
            "the topology ranks over the whole ledger"
        );

        let today = vm_for(&store, Range::Today, true);
        let row = row_of(&today, "alpha-one");
        assert_eq!(row.variants.len(), 2);
        assert_eq!(row.metrics.events, 3);
        assert_eq!(row.reason, MergeReason::Spelling);
        assert_eq!(
            row.name, "ALPHA-ONE",
            "the row the UI renders ranks over the range"
        );

        let all = vm_for(&store, Range::All, true);
        assert_eq!(
            row_of(&all, "alpha-one").name,
            "alpha-one",
            "over the whole ledger the two scopes agree"
        );
    }

    /// `blocked` counts flat buckets (never rows) on the whole-ledger topology,
    /// and is reported whether or not merging is on.
    fn blocked_counts_buckets_on_the_whole_ledger_topology() {
        let store = merge_ledger();
        let map = MergeMap::build(&store.model_identities().unwrap());
        assert_eq!(map.stats().blocked, 1, "one bucket in the whole ledger");
        let on = vm_for(&store, Range::All, true);
        let off = vm_for(&store, Range::All, false);
        let guard_rows = on
            .models
            .iter()
            .filter(|r| {
                r.variants
                    .iter()
                    .any(|v| v.name.eq_ignore_ascii_case("guard-rail-x"))
            })
            .count();
        assert_eq!(guard_rows, 3, "the bucket still yields three rows");
        assert_eq!(on.merge.blocked, 1, "buckets, not rows");
        assert_eq!(off.merge.blocked, 1, "counted with merging off too");
        assert_eq!(on.merge.blocked, map.stats().blocked);

        // The verdict is whole-ledger: a window showing only ONE of the bucket's
        // two pricing keys still reports the bucket — it is never re-derived
        // from the range.
        let one_key = vm_for(
            &store,
            Range::custom(day_start_ms(2), day_start_ms(1)),
            true,
        );
        assert_eq!(row_of(&one_key, "guard-rail-x").variants.len(), 1);
        assert!(
            !one_key.models.iter().any(|r| r
                .variants
                .iter()
                .any(|v| v.pricing.as_deref() == Some("guard-p2"))),
            "the window must show a single pricing key"
        );
        assert_eq!(one_key.merge.blocked, 1, "never re-derived from the range");
        // …and a scope that touches no spelling of the bucket reports none.
        let none = vm_for(&store, Range::Today, true);
        assert_eq!(none.merge.blocked, 0, "only buckets the scope touches");
    }

    /// A cube whose frame no longer matches the system offset (a DST shift or a
    /// timezone change) declines, and the SQL fallback then has to answer in the
    /// **current** frame: today's after-midnight events — and the peers' first
    /// hour — must not fall into yesterday's bucket.
    fn sql_fallback_answers_in_the_current_frame() {
        const HOUR_MS: i64 = 3_600_000;
        let off = crate::cube::current_offset_ms();
        let start = day_start_ms(0);
        if (start + off).rem_euclid(DAY_MS) != 0 {
            // Today's local midnight is not a whole day in the current frame (a
            // DST transition inside today) — the fixture would prove nothing.
            return;
        }
        let store = Store::open_memory().unwrap();
        // One minute after the current local midnight: today's first event.
        put_at(
            &store,
            1,
            "claude",
            "glm-5.3",
            Some("glm-5.3"),
            start + 60_000,
            10,
            0.1,
        );
        // The peer UTC hour opening inside that first local hour.
        let hour = (start + HOUR_MS - 1).div_euclid(HOUR_MS);
        add_peer(&store, "peer-1", hour, "codex", "glm-5.3", 2, 200, 0.5);

        let cube = Cube::build_with_offset(&store, off - HOUR_MS).unwrap();
        assert_ne!(
            cube.offset_ms(),
            off,
            "the fixture must be in a stale frame"
        );
        let ids = store.model_identities().unwrap();
        assert!(
            cube.history_parts_for(Range::Today, None, None, None, None)
                .is_none(),
            "a stale cube frame must decline"
        );

        let vm = store
            .history_from_cube_for(&cube, &ids, Range::Today, None, None, None, true)
            .unwrap();
        let today = day_index(off, start);
        assert_eq!(vm.span.events, 3, "1 local + 2 peer events");
        assert_eq!(vm.peer_events, 2, "the peer hour is in scope");
        assert!(!vm.local_only);
        assert_eq!(vm.days, 1, "today is one day, never two");
        for row in vm.models.iter().chain(vm.apps.iter()) {
            assert_eq!(row.first_ms, Some(start), "row {} leaked a day", row.key);
            assert_eq!(row.last_ms, Some(start), "row {} leaked a day", row.key);
            assert_eq!(row.daily.len(), 1, "row {} spans a day", row.key);
            assert!(
                row.daily.iter().all(|p| p.day == today),
                "row {} has a foreign day",
                row.key
            );
        }
    }

    #[test]
    fn merge_topology_folds_and_separates_real_spellings() {
        merge_map_folds_and_separates_the_real_spellings();
        degenerate_spellings_never_merge();
        no_row_mixes_two_pricing_keys();
        history_types_cross_threads();
    }

    #[test]
    fn history_span_matches_overview_and_merge_toggle() {
        history_rows_sum_to_the_overview_span();
        merge_on_and_off_agree_on_span_and_variants();
    }

    #[test]
    fn history_daily_points_and_edge_cases() {
        daily_points_are_contiguous_and_sum_to_the_row();
        empty_unpriced_and_unknown_ledgers_answer();
        device_filter_scopes_peer_events();
    }

    #[test]
    fn history_fallback_rates_and_identities() {
        sql_fallback_matches_the_overview_fallback();
        rates_and_trend_buckets_follow_the_row();
        identities_cover_the_whole_ledger();
    }

    #[test]
    fn history_row_names_reasons_and_blocked_scope() {
        row_level_names_and_reasons_follow_the_shared_rule();
        in_range_and_whole_ledger_names_differ_by_design();
        blocked_counts_buckets_on_the_whole_ledger_topology();
    }

    fn prebuilt_merge_map_and_cow_match_rebuild() {
        let store = merge_ledger();
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        let map = MergeMap::build(&ids);
        // Known spelling borrows straight from the map; unknown builds owned R: without leaking.
        assert!(matches!(
            map.key_of_cow("glm-5.3"),
            Cow::Borrowed("P:glm-5.3")
        ));
        assert!(matches!(
            map.key_of_cow("peer-only-model-xyz"),
            Cow::Owned(ref s) if s == "R:peer-only-model-xyz"
        ));
        for merge_on in [false, true] {
            let mut via_ids = store
                .history_from_cube_for(&cube, &ids, Range::All, None, None, None, merge_on)
                .unwrap();
            let mut via_map = store
                .history_from_cube_with_map(&cube, &map, Range::All, None, None, None, merge_on)
                .unwrap();
            assert_totals(&via_ids.span, &via_map.span, "with_map span");
            assert_eq!(via_ids.merge, via_map.merge);
            assert_eq!(via_ids.models.len(), via_map.models.len());
            assert_eq!(via_ids.apps.len(), via_map.apps.len());
            assert_eq!(via_ids.cross.len(), via_map.cross.len());
            // Re-fold in place with cached map.
            assert!(via_ids.apply_cube_for(&cube, &ids, Range::Week, None, None, None, !merge_on));
            assert!(via_map.apply_cube_with_map(
                &cube,
                &map,
                Range::Week,
                None,
                None,
                None,
                !merge_on
            ));
            assert_totals(&via_ids.span, &via_map.span, "apply_cube_with_map");
            assert_eq!(via_ids.merge, via_map.merge);
            assert_eq!(via_ids.models.len(), via_map.models.len());
        }
    }

    fn identities_cover_days_detects_new_spellings_and_pricings() {
        let store = Store::open_memory().unwrap();
        let off = crate::cube::current_offset_ms();
        let today_ms = day_start_ms(0);
        let today_day = i64::from(day_index(off, today_ms));
        let yday_day = today_day - 1;
        put(&store, 1, "claude", "glm-5.3", Some("glm-5.3"), 0, 100, 0.5);
        put(&store, 2, "codex", "draft-x", None, 1, 50, 0.0);

        let ids = store.model_identities().unwrap();
        let empty = BTreeSet::new();
        assert!(store.identities_cover_days(&ids, &empty, off).unwrap());

        let dirty = BTreeSet::from([today_day, yday_day]);
        assert!(
            store.identities_cover_days(&ids, &dirty, off).unwrap(),
            "known (name, pricing) pairs must be covered"
        );

        // Same model + same pricing added on today → still covered!
        put(&store, 3, "claude", "glm-5.3", Some("glm-5.3"), 0, 200, 1.0);
        assert!(store.identities_cover_days(&ids, &dirty, off).unwrap());

        // New spelling on today → NOT covered.
        put(&store, 4, "codex", "GLM-5.3", Some("glm-5.3"), 0, 10, 0.1);
        assert!(!store.identities_cover_days(&ids, &dirty, off).unwrap());

        // Refresh identities → covered again.
        let ids2 = store.model_identities().unwrap();
        assert!(store.identities_cover_days(&ids2, &dirty, off).unwrap());

        // Previously unpriced spelling gains a pricing key on yesterday → NOT covered.
        put(
            &store,
            5,
            "codex",
            "draft-x",
            Some("draft-x-v1"),
            1,
            20,
            0.2,
        );
        assert!(!store.identities_cover_days(&ids2, &dirty, off).unwrap());
    }

    fn extreme_timestamp_span_does_not_oom_and_preserves_sums() {
        let store = Store::open_memory().unwrap();
        // One corrupted epoch-seconds-as-ms event (lands in Jan 1970) + one today (>20,000 days apart).
        put_at(
            &store,
            1,
            "claude",
            "corrupt-span",
            Some("corrupt-span"),
            1_735_000_000, // 1970-01-21
            100,
            1.25,
        );
        put_at(
            &store,
            2,
            "claude",
            "corrupt-span",
            Some("corrupt-span"),
            day_start_ms(0) + 3_600_000,
            200,
            2.75,
        );
        let vm = vm_for(&store, Range::All, true);
        let row = row_of(&vm, "corrupt-span");
        assert_eq!(row.active_days, 2);
        assert_eq!(
            row.daily.len(),
            2,
            "span exceeds MAX_DENSE_DAILY_SPAN so daily stays sparse instead of allocating >20k zeros"
        );
        assert_eq!(
            row.daily.iter().map(|p| p.tokens).sum::<u64>(),
            row.metrics.headline_tokens()
        );
        assert!(close(
            row.daily.iter().map(|p| p.cost_usd).sum::<f64>(),
            row.metrics.cost_usd
        ));
    }

    fn nan_cost_and_peer_only_sql_fallback_stay_stable() {
        // NaN cost inside fold_history must never panic sorting.
        let cfg = FoldCfg {
            apps: &["claude".to_string()],
            models: &["a".to_string(), "b".to_string()],
            merge: None,
            apply_merge: false,
            off_ms: 0,
            lo: None,
            hi: None,
            today: 20_000,
            local_only: false,
        };
        let mk = |model: u16, cost: f64| HistGroup {
            day: Some(20_000),
            app: 0,
            model,
            device: 0,
            events: 1,
            input: 10,
            output: 10,
            reasoning: 0,
            cache_read: 0,
            cache_write: 0,
            unclassified: 0,
            credits: 0.0,
            cost,
            active_ms: 0,
            speed_in: 0,
            speed_out: 0,
            speed_ms: 0,
            speed_est_ms: 0,
            prefill_in: 0,
            ttft_ms: 0,
            decode_out: 0,
            decode_ms: 0,
            unpriced: 0,
        };
        let parts = fold_history([mk(0, f64::NAN), mk(1, 2.0)].into_iter(), &cfg);
        assert_eq!(parts.models.len(), 2);

        // Peer-only device filter in SQL fallback skips local SQL and still folds peer hours.
        const HOUR_MS: i64 = 3_600_000;
        let store = Store::open_memory().unwrap();
        let start = day_start_ms(0);
        put_at(
            &store,
            1,
            "claude",
            "local-m",
            Some("local-m"),
            start + 1_800_000,
            10,
            0.2,
        );
        let hour = (start + HOUR_MS).div_euclid(HOUR_MS);
        add_peer(
            &store,
            "peer-only-dev",
            hour,
            "codex",
            "peer-m",
            4,
            400,
            1.5,
        );
        let cube = Cube::build(&store).unwrap();
        let ids = store.model_identities().unwrap();
        // Sub-day custom window forces SQL fallback.
        let sub_day = Range::custom(start + 1_000, start + 3 * HOUR_MS);
        let devs = vec!["peer-only-dev".to_string()];
        let vm = store
            .history_from_cube_for(&cube, &ids, sub_day, None, None, Some(&devs), true)
            .unwrap();
        assert_eq!(vm.span.events, 4);
        assert_eq!(vm.peer_events, 4);
        assert_eq!(vm.models.len(), 1);
        assert_eq!(vm.models[0].name, "peer-m");
    }

    #[test]
    fn history_sql_fallback_answers_in_the_current_frame() {
        sql_fallback_answers_in_the_current_frame();
    }

    #[test]
    fn history_cached_map_incremental_identities_and_hardening() {
        prebuilt_merge_map_and_cow_match_rebuild();
        identities_cover_days_detects_new_spellings_and_pricings();
        extreme_timestamp_span_does_not_oom_and_preserves_sums();
        nan_cost_and_peer_only_sql_fallback_stay_stable();
    }
}
