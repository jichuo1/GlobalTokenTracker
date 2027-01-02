//! 历史页 — 逐模型 / 逐来源 / 模型×来源 的完整历史统计。
//!
//! 总览只画 TOP N 占比，小占比模型在这里一张不漏；「智能归并」把同一模型的不同
//! 渠道写法（`4.1Flash` / `4.1flash`）折成一副牌堆，点击展开查看各种原始写法，
//! 选中任一卡片在下方详情卡展开完整吞吐、写法变体、构成分布与每日趋势。
//! 所有颜色 / 字号 / 间距走 `Theme`；网格与详情动画走 GPU 合成器与隐式过渡，
//! 系统关闭「动画效果」时全部自动降级为瞬切。

use super::*;
use crate::gpu_slide::LayerHost;
use globaltokentracker_core::history::{
    HistoryBreakdown, HistoryCrossRow, HistoryMetrics, HistoryRow, HistoryVariant, HistoryVm,
    MergeReason, MergeStats,
};
use globaltokentracker_core::viewmodel::TrendBucket;
use std::time::Duration;

/// Which dimension the deck lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistoryDim {
    Models,
    Apps,
    Cross,
}

impl HistoryDim {
    const ALL: [Self; 3] = [Self::Models, Self::Apps, Self::Cross];

    fn label(self) -> &'static str {
        match self {
            Self::Models => "模型",
            Self::Apps => "来源",
            Self::Cross => "模型×来源",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistorySortKey {
    Cost,
    Tokens,
    Events,
    LastUsed,
    Name,
}

/// Sort key + direction. Picking the active key flips it; a new key starts
/// descending — except the name, which reads better A→Z.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HistorySort {
    pub key: HistorySortKey,
    pub desc: bool,
}

impl Default for HistorySort {
    fn default() -> Self {
        Self {
            key: HistorySortKey::Cost,
            desc: true,
        }
    }
}

impl HistorySort {
    /// The sort a click on `key` produces.
    #[must_use]
    pub fn toggle(self, key: HistorySortKey) -> Self {
        if self.key == key {
            Self {
                key,
                desc: !self.desc,
            }
        } else {
            Self {
                key,
                desc: key != HistorySortKey::Name,
            }
        }
    }
}

pub struct HistoryArgs<'a> {
    /// A background refresh is running (loading state).
    pub scanning: bool,
    /// `config.smart_merge`
    pub smart_merge: bool,
    pub dim: HistoryDim,
    pub sort: HistorySort,
    /// Current search text — fed back into the box on every render, or the
    /// framework clears it (it records the text it last observed).
    pub query: &'a str,
    /// Selected row key; may be stale, so the page degrades to "nothing
    /// selected" when it no longer resolves.
    pub selected: Option<&'a str>,
    /// Currently hovered card key (for tactile GPU hover lift).
    pub hovered: Option<&'a str>,
    /// Measured card-deck content width in DIPs (0 = ruler not reported yet).
    pub width: f64,
    /// 1-DIP full-width ruler mounted outside any inner scroll container.
    pub ruler: &'a ElementRef<SwapChainPanel>,
    /// Daily-trend canvas handle of the detail card.
    pub trend: &'a w::TrendHandle,
    /// `config.trend_line` — moving-average overlay on the detail trend.
    pub trend_avg: bool,
    /// Card page (0-based) — a page is whole rows of cards.
    pub page: usize,
    /// Row key whose spelling stack is fanned open.
    pub expanded: Option<&'a str>,
    /// Memoized filtered & sorted cards plus selected row's trend buckets.
    pub cache: &'a HistoryCache,
    /// Persistent compositor host around the card deck for page/dim spring glides.
    pub deck_host: &'a LayerHost,
    /// Persistent compositor host around the detail card for selection reveals.
    pub detail_host: &'a LayerHost,
    /// `(generation, dir)` — `dir = +1` next page, `-1` prev page, `0` settle.
    pub deck_motion: (u64, i8),
    /// Incremented whenever the detail card switches to a different row.
    pub detail_motion: u64,
}

// ------------------------------------------------------------------ rows

/// One card, flattened out of the core view model. Precomputed lower-case name
/// and direct `vm_index` keep sorting, searching, hover and deck fan lookups
/// allocation-free during interactive frames.
#[derive(Clone, Debug)]
struct Row {
    key: String,
    name: String,
    name_lower: String,
    /// Second name line (cross rows carry the source here).
    sub: Option<String>,
    /// Every raw spelling this row folds in — searched next to `name`.
    aliases: Vec<String>,
    /// Direct index into `vm.models` / `vm.apps` / `vm.cross` (O(1) lookup).
    vm_index: usize,
    variants: usize,
    unpriced: u64,
    events: u64,
    tokens: u64,
    cost_usd: f64,
    active_days: u32,
    last_ms: Option<i64>,
    /// Share of the dimension total, 0..=100, per sortable metric.
    share_cost: f64,
    share_tokens: f64,
    share_events: f64,
}

impl Row {
    fn share(&self, key: HistorySortKey) -> f64 {
        match key {
            HistorySortKey::Tokens => self.share_tokens,
            HistorySortKey::Events => self.share_events,
            _ => self.share_cost,
        }
    }
}

/// Memoized display rows and trend buckets for the History page. Rebuilt only
/// when the snapshot, dimension, sort or query changes — pointer hovers, trend
/// scrubs, card clicks, deck toggles and page turns reuse this directly.
#[derive(Clone, Debug, Default)]
pub struct HistoryCache {
    total: usize,
    rows: Vec<Row>,
    trend_key: Option<(HistoryDim, String)>,
    trend_buckets: Vec<TrendBucket>,
}

impl HistoryCache {
    /// Rebuild filtered and sorted cards from `vm`. Invalidates cached trend
    /// buckets so [`Self::sync_trend`] refreshes them for the new snapshot.
    pub fn rebuild(&mut self, vm: &HistoryVm, dim: HistoryDim, sort: HistorySort, query: &str) {
        self.total = match dim {
            HistoryDim::Models => vm.models.len(),
            HistoryDim::Apps => vm.apps.len(),
            HistoryDim::Cross => vm.cross.len(),
        };
        let mut shown = filter_rows(rows_of(dim, vm), query);
        sort_rows(&mut shown, dim, sort);
        self.rows = shown;
        self.trend_key = None;
        self.trend_buckets.clear();
    }

    /// Re-sort existing filtered cards without re-scanning `vm` (used when only
    /// sort key/direction changes).
    pub fn resort(&mut self, dim: HistoryDim, sort: HistorySort) {
        sort_rows(&mut self.rows, dim, sort);
    }

    /// Keep cached daily trend buckets aligned with `(dim, selected)` — a no-op
    /// on hover/page/deck frames so scrubbing the trend chart allocates nothing.
    pub fn sync_trend(&mut self, vm: &HistoryVm, dim: HistoryDim, selected: Option<&str>) {
        let want = selected.map(|k| (dim, k.to_string()));
        if self.trend_key == want {
            return;
        }
        self.trend_key = want;
        self.trend_buckets = match (dim, selected) {
            (HistoryDim::Models, Some(key)) => vm
                .models
                .iter()
                .find(|r| r.key == key)
                .map(|r| vm.trend_buckets(r))
                .unwrap_or_default(),
            (HistoryDim::Apps, Some(key)) => vm
                .apps
                .iter()
                .find(|r| r.key == key)
                .map(|r| vm.trend_buckets(r))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
    }

    pub fn clear(&mut self) {
        self.total = 0;
        self.rows.clear();
        self.trend_key = None;
        self.trend_buckets.clear();
    }

    /// 0-based page containing `key` under `per_page` cards per page.
    pub fn page_of(&self, key: &str, per_page: usize) -> Option<usize> {
        let per = per_page.max(1);
        self.rows.iter().position(|r| r.key == key).map(|i| i / per)
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
}

fn pct(v: f64, total: f64) -> f64 {
    if total > 0.0 {
        (v / total * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn row_from(vm_index: usize, r: &HistoryRow, is_app: bool) -> Row {
    let m = &r.metrics;
    let mut aliases: Vec<String> = r.variants.iter().map(|v| v.name.clone()).collect();
    if is_app {
        // The raw adapter id is searchable even though the card shows the
        // display name.
        aliases.push(r.name.clone());
    }
    let name = if is_app {
        app_display(&r.name).to_string()
    } else {
        r.name.clone()
    };
    let name_lower = name.to_lowercase();
    Row {
        key: r.key.clone(),
        name,
        name_lower,
        sub: None,
        aliases,
        vm_index,
        variants: r.variants.len(),
        unpriced: m.unpriced_events,
        events: m.events,
        tokens: m.input + m.output + m.cache_read + m.cache_write + m.unclassified,
        cost_usd: m.cost_usd,
        active_days: r.active_days,
        last_ms: r.last_ms,
        share_cost: 0.0,
        share_tokens: 0.0,
        share_events: 0.0,
    }
}

/// A cross row matches a selection key without formatting one per row.
fn cross_matches(r: &HistoryCrossRow, key: &str) -> bool {
    match key.split_once('\u{1f}') {
        Some((model, app)) => r.model_key == model && r.app == app,
        None => false,
    }
}

fn cross_key(r: &HistoryCrossRow) -> String {
    // Model key + source: one selection per (model, source) pair.
    format!("{}\u{1f}{}", r.model_key, r.app)
}

fn cross_row(vm_index: usize, r: &HistoryCrossRow) -> Row {
    let m = &r.metrics;
    let name = r.model_name.clone();
    let name_lower = name.to_lowercase();
    Row {
        key: cross_key(r),
        name,
        name_lower,
        sub: Some(app_display(&r.app).to_string()),
        aliases: vec![r.app.clone()],
        vm_index,
        variants: 1,
        unpriced: m.unpriced_events,
        events: m.events,
        tokens: m.input + m.output + m.cache_read + m.cache_write + m.unclassified,
        cost_usd: m.cost_usd,
        active_days: 0,
        last_ms: None,
        share_cost: 0.0,
        share_tokens: 0.0,
        share_events: 0.0,
    }
}

/// Every row of the dimension, with its share of the dimension totals filled in.
fn rows_of(dim: HistoryDim, vm: &HistoryVm) -> Vec<Row> {
    let mut rows: Vec<Row> = match dim {
        HistoryDim::Models => vm
            .models
            .iter()
            .enumerate()
            .map(|(i, r)| row_from(i, r, false))
            .collect(),
        HistoryDim::Apps => vm
            .apps
            .iter()
            .enumerate()
            .map(|(i, r)| row_from(i, r, true))
            .collect(),
        HistoryDim::Cross => vm
            .cross
            .iter()
            .enumerate()
            .map(|(i, r)| cross_row(i, r))
            .collect(),
    };
    let cost: f64 = rows.iter().map(|r| r.cost_usd).sum();
    let tokens: f64 = rows.iter().map(|r| r.tokens as f64).sum();
    let events: f64 = rows.iter().map(|r| r.events as f64).sum();
    for r in &mut rows {
        r.share_cost = pct(r.cost_usd, cost);
        r.share_tokens = pct(r.tokens as f64, tokens);
        r.share_events = pct(r.events as f64, events);
    }
    rows
}

/// The cross table has no timestamps, so "最后活跃日" falls back to the default
/// ranking instead of silently alphabetizing every row.
fn effective_key(dim: HistoryDim, key: HistorySortKey) -> HistorySortKey {
    if dim == HistoryDim::Cross && key == HistorySortKey::LastUsed {
        HistorySortKey::Cost
    } else {
        key
    }
}

fn name_cmp(a: &Row, b: &Row) -> std::cmp::Ordering {
    a.name_lower
        .cmp(&b.name_lower)
        .then_with(|| a.name.cmp(&b.name))
}

/// Sort in place. Ties always read A→Z, so re-sorting never shuffles equal rows.
fn sort_rows(rows: &mut [Row], dim: HistoryDim, sort: HistorySort) {
    let key = effective_key(dim, sort.key);
    rows.sort_by(|a, b| {
        let ord = match key {
            HistorySortKey::Cost => a.cost_usd.total_cmp(&b.cost_usd),
            HistorySortKey::Tokens => a.tokens.cmp(&b.tokens),
            HistorySortKey::Events => a.events.cmp(&b.events),
            // `None` sorts below every timestamp, so descending puts the
            // unknown rows at the bottom where they belong.
            HistorySortKey::LastUsed => a.last_ms.cmp(&b.last_ms),
            HistorySortKey::Name => name_cmp(a, b),
        };
        let ord = if sort.desc { ord.reverse() } else { ord };
        ord.then_with(|| name_cmp(a, b))
    });
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn hits(r: &Row, needle: &str) -> bool {
    r.name_lower.contains(needle)
        || r.sub.as_deref().is_some_and(|s| contains_ci(s, needle))
        || r.aliases.iter().any(|a| contains_ci(a, needle))
}

/// Case-insensitive substring match over model names, source names and every
/// folded spelling. An empty query keeps everything.
fn filter_rows(rows: Vec<Row>, query: &str) -> Vec<Row> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return rows;
    }
    rows.into_iter().filter(|r| hits(r, &needle)).collect()
}

// ------------------------------------------------------------- cell text

/// Sparse token classes read as "—" instead of a column of zeros.
fn sparse(v: u64) -> String {
    if v == 0 {
        "—".into()
    } else {
        fmt::tokens_exact(v)
    }
}

fn cost_text(r: &Row) -> String {
    if r.cost_usd <= 0.0 && r.unpriced > 0 {
        // Nothing priced at all: a $0 would read as "free".
        "—".into()
    } else {
        fmt::usd(r.cost_usd)
    }
}

fn metrics_cost_text(m: &HistoryMetrics) -> String {
    if m.cost_usd <= 0.0 && m.unpriced_events > 0 {
        "—".into()
    } else {
        fmt::usd(m.cost_usd)
    }
}

fn rate_text(value: Option<f64>, estimated: bool) -> String {
    value.map_or_else(
        || "—".into(),
        |v| format!("{}{}", if estimated { "≈" } else { "" }, fmt::speed(v)),
    )
}

/// "归并 N 种写法" — only when the row really folded more than one spelling.
fn variant_badge(variants: usize) -> Option<String> {
    (variants > 1).then(|| tf!("归并 {} 种写法", variants))
}

fn unpriced_badge(n: u64) -> Option<String> {
    (n > 0).then(|| tf!("未计价 {}", fmt::tokens_exact(n)))
}

/// Why a row is one row: `Single` needs no badge.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn reason_badge(reason: &MergeReason) -> Option<&'static str> {
    match reason {
        MergeReason::Single => None,
        MergeReason::PriceKey => Some(tr("计价键一致")),
        MergeReason::Spelling => Some(tr("写法差异")),
    }
}

/// The one-line merge explanation under the control strip.
fn merge_note(m: &MergeStats, on: bool) -> String {
    if on {
        tf!(
            "已归并 {} 组 · 原始 {} → 归并 {}",
            m.merged_groups,
            m.raw_models,
            m.groups
        )
    } else if m.merged_groups > 0 {
        tf!("可归并 {} 组写法", m.merged_groups)
    } else {
        t!("没有可归并的写法").to_string()
    }
}

/// Spellings the merge had to leave apart. `blocked` counts the flat buckets
/// the guardrail refused *that this view touches* — the verdict itself comes
/// from the whole ledger's identity table, so a bucket can count here while its
/// second pricing key sits outside the current range. Only shown while merging
/// is on: with the switch off nothing is folded, so the note would describe a
/// state the table does not have.
fn blocked_note(m: &MergeStats, on: bool) -> Option<String> {
    (on && m.blocked > 0).then(|| tf!("当前范围有 {} 组写法因计价键冲突保持独立", m.blocked))
}

// ------------------------------------------------------------- card deck

/// Base playing-card footprint at default 12pt font scale. Scales smoothly with
/// `font_scale(theme)` so larger accessibility font sizes never clip.
const CARD_W: f64 = 224.0;
const CARD_H: f64 = 268.0;
/// Whole rows of cards per page. Two rows (~615 DIP total) sit cleanly in the
/// natural page scroll without needing a nested `ScrollViewer` (which trapped
/// mouse-wheel scrolling and caused scrollbar-width oscillation loops).
const CARD_ROWS: usize = 2;
/// Back cards a merged row draws behind its front card, and their step.
const DECK_LAYERS: usize = 2;
const DECK_STEP: f64 = 6.0;
/// Tactile implicit GPU transition timings (ms).
const HOVER_MS: u64 = 180;
const DECK_FRONT_MS: u64 = 200;
const DECK_FAN_MS: u64 = 250;
const DECK_BACK1_MS: u64 = 240;
const DECK_BACK2_MS: u64 = 300;
/// Scale of the receding / entering card face during deck unfurl & fold.
const DECK_FACE_SCALE: f64 = 0.95;
/// Spellings the fanned face shows before it points at the detail card.
const FAN_MAX: usize = 4;
/// Inner margin of every card face at resting 1px border (adjusted inversely
/// when border thickens on hover/select so text never shifts by a pixel).
const CARD_PAD: f64 = 12.0;

/// GPU spring timings for deck page/dim transitions and detail card reveals.
const PAGE_GLIDE_MS: u64 = 280;
const SETTLE_GLIDE_MS: u64 = 240;
const DETAIL_REVEAL_MS: u64 = 260;

impl HistorySortKey {
    const ALL: [Self; 5] = [
        Self::Cost,
        Self::Tokens,
        Self::Events,
        Self::LastUsed,
        Self::Name,
    ];

    /// SelectorBar label — the localized text is mapped back to the key.
    fn label(self) -> &'static str {
        match self {
            Self::Cost => "费用",
            Self::Tokens => "token",
            Self::Events => "事件",
            Self::LastUsed => "最后活跃日",
            Self::Name => "名称",
        }
    }
}

/// Effective card dimensions scaled gently with user font size.
fn card_dims(theme: &Theme) -> (f64, f64) {
    let k = font_scale(theme).clamp(1.0, 1.35);
    ((CARD_W * k).round(), (CARD_H * k).round())
}

/// Cards across at `width` DIPs of content (default font scale). A merged row's
/// cell is a card plus the back-card step, so the column has to fit that —
/// otherwise the deck's right edge gets clipped by the grid.
fn card_cols(gap: f64, width: f64) -> usize {
    let cell = CARD_W + DECK_STEP * DECK_LAYERS as f64;
    fit_cols(width, cell, gap, 5)
}

/// Cards across at `width` DIPs accounting for the active `Theme` font scale.
pub fn card_cols_for(theme: &Theme, gap: f64, width: f64) -> usize {
    let (cw, _) = card_dims(theme);
    let cell = cw + DECK_STEP * DECK_LAYERS as f64;
    fit_cols(width, cell, gap, 5)
}

/// Cards per page — whole rows, so a page never ends mid-row.
#[cfg_attr(not(test), allow(dead_code))]
fn page_size(gap: f64, width: f64) -> usize {
    card_cols(gap, width).max(1) * CARD_ROWS
}

/// Cards per page under the active `Theme`.
pub fn page_size_for(theme: &Theme, gap: f64, width: f64) -> usize {
    card_cols_for(theme, gap, width).max(1) * CARD_ROWS
}

/// A two-column grid with explicit column spacing so truncated text never
/// touches the right-hand value or button.
fn two_col(left: View, right: View) -> View {
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .keyed_children(keyed(vec![left, right]))
        .into()
}

/// Subtle hairline divider inside a card or detail section.
fn hairline(theme: &Theme) -> View {
    Border::new()
        .height(1.0)
        .background(theme.divider)
        .opacity(0.6)
        .into()
}

/// One `label → value` line: label left, value right, both on the card margin.
fn card_line(theme: &Theme, label: String, value: String) -> View {
    let left: View = TextBlock::new()
        .text(label)
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .vertical_alignment(VerticalAlignment::Center)
        .text_trimming(TextTrimming::CharacterEllipsis)
        .into();
    let right: View = Border::new()
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .content(dtext(theme, value, true))
        .into();
    two_col(left, right)
}

/// Card corner: a bold figure over a caption — cost on the left (left-aligned),
/// share on the right (right-aligned), both anchored at their bottom baseline.
fn card_corner(
    theme: &Theme,
    figure: String,
    caption: String,
    brush: Brush,
    size: f64,
    right: bool,
    tip: Option<String>,
) -> View {
    let align = if right {
        HorizontalAlignment::Right
    } else {
        HorizontalAlignment::Left
    };
    let fig = TextBlock::new()
        .text(figure)
        .font_size(size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(brush)
        .horizontal_alignment(align)
        .text_trimming(TextTrimming::CharacterEllipsis);
    let fig_view: View = match tip {
        Some(t) => fig.tooltip(t),
        None => fig.into(),
    };
    let cap: View = TextBlock::new()
        .text(caption)
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .horizontal_alignment(align)
        .into();
    Grid::new()
        .rows([GridLength::Auto, GridLength::Auto])
        .row_spacing(1.0)
        .vertical_alignment(VerticalAlignment::Bottom)
        .keyed_children([
            KeyedView::new("fig", cell_rc(0, 0, fig_view)),
            KeyedView::new("cap", cell_rc(0, 1, cap)),
        ])
        .into()
}

/// Composite a translucent `ColorF` over an opaque base `ColorF`.
fn blend_over(top: windows_canvas::ColorF, base: windows_canvas::ColorF) -> windows_canvas::ColorF {
    let a = top.a.clamp(0.0, 1.0);
    windows_canvas::ColorF::rgb(
        top.r * a + base.r * (1.0 - a),
        top.g * a + base.g * (1.0 - a),
        top.b * a + base.b * (1.0 - a),
    )
}

/// Opaque playing-card fill matching `theme.card_bg` composited over the page
/// surface. Because WinUI's `CardBackground` theme brush is translucent (~5%
/// alpha in dark mode), stacked deck cards painted with it let back-card edges
/// X-ray right through the front card's text. Compositing to an opaque brush
/// keeps each card solid so back cards peek cleanly only along their exposed
/// right/bottom edges.
fn opaque_card_brush(theme: &Theme, layers: u8) -> Brush {
    let mut c = theme.page_cf;
    for _ in 0..layers {
        c = blend_over(theme.card_cf, c);
    }
    Brush::Solid(Color::rgb(
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ))
}

/// Border brush, border thickness, and compensating inner padding so switching
/// between default / hovered / selected keeps inner text at the exact same pixel.
fn card_chrome(theme: &Theme, selected: bool, hovered: bool) -> (Brush, Thickness, Thickness) {
    let base_border = theme.card_border_thickness().left.max(1.0);
    let target = if selected {
        2.0
    } else if hovered {
        1.5
    } else {
        base_border
    };
    let brush = if selected {
        theme.accent
    } else if hovered {
        theme.accent_soft
    } else {
        theme.card_border
    };
    let pad = (CARD_PAD - (target - base_border)).max(8.0);
    (brush, Thickness::uniform(target), Thickness::uniform(pad))
}

/// The card face: 4-row `Grid` (`[Auto, STAR, Auto, Auto]`) so the top corners,
/// four metric lines and bottom share bar land on the exact same vertical
/// baseline across every card in a row regardless of badge count or subtitles.
fn card_face(theme: &Theme, r: &Row, sort: HistorySort, selected: bool, tips: bool) -> View {
    let share = r.share(sort.key);
    let cost_s = cost_text(r);
    let corners: View = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .keyed_children([
            KeyedView::new(
                "cost",
                Border::new()
                    .grid_column(0)
                    .vertical_alignment(VerticalAlignment::Bottom)
                    .content(card_corner(
                        theme,
                        cost_s.clone(),
                        t!("费用").to_string(),
                        theme.text,
                        theme.title_size,
                        false,
                        tips.then_some(cost_s),
                    )),
            ),
            KeyedView::new(
                "share",
                Border::new()
                    .grid_column(1)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .vertical_alignment(VerticalAlignment::Bottom)
                    .content(card_corner(
                        theme,
                        format!("{}%", fmt::trim_f(share, 1)),
                        t!("占比").to_string(),
                        theme.accent,
                        theme.h2_size,
                        true,
                        None,
                    )),
            ),
        ])
        .into();

    // Flexible identity zone: wraps long model ids up to 2 crisp lines and
    // stacks badges cleanly so neither Chinese nor English pills ever clip.
    let name = TextBlock::new()
        .text(r.name.clone())
        .font_size(theme.body_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(if selected { theme.accent } else { theme.text })
        .text_wrapping(TextWrapping::Wrap)
        .max_lines(2)
        .text_trimming(TextTrimming::CharacterEllipsis);
    let mut head: Vec<View> = vec![if tips {
        name.tooltip(r.name.clone())
    } else {
        View::from(name)
    }];
    if let Some(sub) = r.sub.as_deref() {
        let line = TextBlock::new()
            .text(sub)
            .font_size(theme.label_size)
            .foreground(theme.subtle)
            .text_trimming(TextTrimming::CharacterEllipsis);
        head.push(if tips {
            line.tooltip(sub)
        } else {
            View::from(line)
        });
    }
    let mut badges: Vec<View> = Vec::new();
    if let Some(b) = variant_badge(r.variants) {
        badges.push(
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .content(w::badge(theme, b, w::BadgeTone::Accent))
                .into(),
        );
    }
    if let Some(b) = unpriced_badge(r.unpriced) {
        badges.push(
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .content(w::badge(theme, b, w::BadgeTone::Warn))
                .into(),
        );
    }
    if !badges.is_empty() {
        head.push(vstack(4.0, badges));
    }
    let middle = vstack(4.0, head);

    let metrics = vstack(
        6.0,
        vec![
            hairline(theme),
            vstack(
                3.0,
                vec![
                    card_line(theme, t!("事件").to_string(), fmt::tokens_exact(r.events)),
                    card_line(
                        theme,
                        t!("总 token").to_string(),
                        fmt::tokens_exact(r.tokens),
                    ),
                    card_line(
                        theme,
                        t!("活跃天").to_string(),
                        if r.last_ms.is_some() {
                            r.active_days.to_string()
                        } else {
                            "—".to_string()
                        },
                    ),
                    card_line(theme, t!("最后活跃日").to_string(), fmt::day(r.last_ms)),
                ],
            ),
        ],
    );

    let share_bar: View = Border::new()
        .height(4.0)
        .content(ProgressBar::new().value(share).maximum(100.0).minimum(0.0))
        .into();

    Grid::new()
        .rows([
            GridLength::Auto,
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .row_spacing(6.0)
        .keyed_children([
            KeyedView::new("corners", cell_rc(0, 0, corners)),
            KeyedView::new("mid", cell_rc(0, 1, middle)),
            KeyedView::new("metrics", cell_rc(0, 2, metrics)),
            KeyedView::new("bar", cell_rc(0, 3, share_bar)),
        ])
        .into()
}

/// One single (non-merged) card with tactile GPU hover lift, hand cursor and
/// click-to-select toggle.
#[allow(clippy::too_many_arguments)]
fn single_card_view(
    theme: &Theme,
    r: &Row,
    sort: HistorySort,
    selected: bool,
    hovered: bool,
    animate: bool,
    sender: &LocalSender<Msg>,
) -> View {
    let (cw, ch) = card_dims(theme);
    let (brush, border_t, pad) = card_chrome(theme, selected, hovered);
    let key = r.key.clone();
    let enter_key = r.key.clone();
    let exit_key = r.key.clone();
    let a11y = format!(
        "{}{}",
        tf!("{} · {} 事件", r.name, fmt::tokens_exact(r.events)),
        if selected { t!("（已选中）") } else { "" }
    );
    let ty = if hovered {
        -4.0
    } else if selected {
        -1.5
    } else {
        0.0
    };
    let sc = if hovered { 1.014 } else { 1.0 };
    let mut card = Border::new()
        .width(cw)
        .height(ch)
        .horizontal_alignment(HorizontalAlignment::Left)
        .vertical_alignment(VerticalAlignment::Top)
        .padding(pad)
        .background(opaque_card_brush(theme, 2))
        .border_brush(brush)
        .border_thickness(border_t)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .pointer_cursor(InputSystemCursorShape::Hand)
        .translation(0.0, ty)
        .scale(sc, sc)
        .automation_name(a11y)
        .on_pointer_entered(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverEnter(enter_key.clone())),
        )
        .on_pointer_exited(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverExit(exit_key.clone())),
        )
        .on_pointer_pressed(sender.callback(move |_: PointerEventInfo| {
            if selected {
                Msg::HistorySelect(None)
            } else {
                Msg::HistorySelect(Some(key.clone()))
            }
        }));
    if animate {
        let d = Duration::from_millis(HOVER_MS);
        card = card.translation_transition(d).scale_transition(d);
    }
    card.content(card_face(theme, r, sort, selected, true))
        .into()
}

/// One spelling on the fanned face: name left, events right, plus warn tint
/// when that spelling has unpriced events. Full spelling + pricing key sit in
/// the tooltip.
fn variant_mini(theme: &Theme, v: &HistoryVariant, tips: bool) -> View {
    let warn = v.unpriced_events > 0;
    let value = format!(
        "{}{}",
        if warn { "⚠ " } else { "" },
        fmt::tokens_exact(v.events)
    );
    let name = TextBlock::new()
        .text(v.name.clone())
        .font_size(theme.body_size)
        .vertical_alignment(VerticalAlignment::Center)
        .text_trimming(TextTrimming::CharacterEllipsis);
    let left: View = if tips {
        let mut tip_lines = vec![v.name.clone()];
        if let Some(p) = v.pricing.as_deref() {
            tip_lines.push(format!("{}: {}", t!("计价键"), p));
        }
        if warn {
            tip_lines.push(tf!("未计价 {}", fmt::tokens_exact(v.unpriced_events)));
        }
        name.tooltip(tip_lines.join("\n"))
    } else {
        name.into()
    };
    Border::new()
        .padding(Thickness::xy(0.0, 5.0))
        .border_brush(theme.divider)
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
        .content(two_col(
            left,
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    TextBlock::new()
                        .text(value)
                        .font_size(theme.label_size)
                        .foreground(if warn { theme.warn } else { theme.subtle }),
                )
                .into(),
        ))
        .into()
}

/// The fanned face of a deck: structured 3-row `Grid` (`[Auto, STAR, Auto]`)
/// with a real wired "收起" button in the header and a clickable body below it
/// — zero double-toggle and zero invisible tab stops when closed.
#[allow(clippy::too_many_arguments)]
fn fan_view(
    theme: &Theme,
    r: &Row,
    variants: &[HistoryVariant],
    selected: bool,
    hovered: bool,
    open: bool,
    sender: &LocalSender<Msg>,
) -> View {
    let (cw, ch) = card_dims(theme);
    let (brush, border_t, pad) = card_chrome(theme, selected, hovered);
    let title = TextBlock::new()
        .text(r.name.clone())
        .font_size(theme.body_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(if selected { theme.accent } else { theme.text })
        .vertical_alignment(VerticalAlignment::Center)
        .text_trimming(TextTrimming::CharacterEllipsis);
    // The collapse button only exists while the face is open — an invisible
    // button would otherwise sit in the tab order and take focus.
    let collapse: View = if open {
        let key = r.key.clone();
        Border::new()
            .grid_column(1)
            .vertical_alignment(VerticalAlignment::Center)
            .content(
                Button::new()
                    .padding(Thickness::xy(10.0, 3.0))
                    .automation_name(t!("收起写法堆叠"))
                    .on_click(sender.callback(move |_| Msg::HistoryDeck(key.clone())))
                    .content(
                        TextBlock::new()
                            .text(t!("收起"))
                            .font_size(theme.label_size),
                    ),
            )
            .into()
    } else {
        Border::new().grid_column(1).into()
    };
    let title_key = r.key.clone();
    let title_cell: View = Border::new()
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .pointer_cursor(InputSystemCursorShape::Hand)
        .on_pointer_pressed(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryDeck(title_key.clone())),
        )
        .content(if open {
            title.tooltip(r.name.clone())
        } else {
            View::from(title)
        })
        .into();
    let head = two_col(title_cell, collapse);

    let list_items: Vec<View> = variants
        .iter()
        .take(FAN_MAX)
        .map(|v| variant_mini(theme, v, open))
        .collect();
    let body_key = r.key.clone();
    let body_zone: View = Border::new()
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .pointer_cursor(InputSystemCursorShape::Hand)
        .on_pointer_pressed(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryDeck(body_key.clone())),
        )
        .content(vstack(2.0, list_items))
        .into();

    let foot_text = if variants.len() > FAN_MAX {
        tf!("其余 {} 种写法见详情卡", variants.len() - FAN_MAX)
    } else {
        tf!("共 {} 种写法 · 详情见下方", variants.len())
    };
    let foot_key = r.key.clone();
    let footer: View = Border::new()
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .pointer_cursor(InputSystemCursorShape::Hand)
        .on_pointer_pressed(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryDeck(foot_key.clone())),
        )
        .content(vstack(
            6.0,
            vec![hairline(theme), subtle_text(theme, foot_text)],
        ))
        .into();

    Border::new()
        .width(cw)
        .height(ch)
        .padding(pad)
        .background(opaque_card_brush(theme, 2))
        .border_brush(brush)
        .border_thickness(border_t)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .content(
            Grid::new()
                .rows([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                .row_spacing(6.0)
                .keyed_children([
                    KeyedView::new("head", cell_rc(0, 0, head)),
                    KeyedView::new("list", cell_rc(0, 1, body_zone)),
                    KeyedView::new("foot", cell_rc(0, 2, footer)),
                ]),
        )
        .into()
}

/// A merged row's cell: 4 fixed-key compositor layers (`back-2`, `back-1`,
/// `front`, `fan`). Hover gently fans the back cards out; clicking unfurls
/// the spelling face in place with staggered back-card spread and zero layout
/// shift. `is_hit_test_visible` routes tooltips and pointer events strictly to
/// the visible face so closed decks never lose tooltips to an invisible layer.
#[allow(clippy::too_many_arguments)]
fn deck_cell(
    theme: &Theme,
    r: &Row,
    variants: &[HistoryVariant],
    sort: HistorySort,
    selected: bool,
    hovered: bool,
    open: bool,
    animate: bool,
    sender: &LocalSender<Msg>,
) -> View {
    let (cw, ch) = card_dims(theme);
    let cell_w = cw + DECK_STEP * DECK_LAYERS as f64;
    let cell_h = ch + DECK_STEP * DECK_LAYERS as f64;
    let a11y = format!(
        "{}{}",
        tf!(
            "{} · {} 事件 · {} 种写法",
            r.name,
            fmt::tokens_exact(r.events),
            r.variants
        ),
        if selected { t!("（已选中）") } else { "" }
    );

    // Back cards: passive depth layers with staggered breathing on hover and
    // soft spread-out fade when unfurled.
    let back_layer = |depth: usize, ms: u64| -> View {
        let base_off = DECK_STEP * depth as f64;
        let (tx, ty, sc, op) = if open {
            if depth == 2 {
                (10.0, 8.0, 0.92, 0.12)
            } else {
                (6.0, 5.0, 0.95, 0.28)
            }
        } else if hovered {
            if depth == 2 {
                (5.0, 3.5, 0.99, 0.56)
            } else {
                (2.5, 2.0, 0.996, 0.84)
            }
        } else if depth == 2 {
            (0.0, 0.0, 0.985, 0.42)
        } else {
            (0.0, 0.0, 0.992, 0.72)
        };
        let mut b = Border::new()
            .width(cw)
            .height(ch)
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top)
            .margin(Thickness::new(base_off, base_off, 0.0, 0.0))
            .background(opaque_card_brush(theme, if depth == 2 { 1 } else { 2 }))
            .border_brush(theme.card_border)
            .border_thickness(theme.card_border_thickness())
            .corner_radius(CornerRadius::uniform(theme.radius))
            .is_hit_test_visible(false)
            .translation(tx, ty)
            .scale(sc, sc)
            .opacity(op);
        if animate {
            let d = Duration::from_millis(ms);
            b = b
                .translation_transition(d)
                .scale_transition(d)
                .opacity_transition(d);
        }
        b.into()
    };

    // Front summary face: interactive when closed, lifts and recedes when open.
    let (front_brush, front_border, front_pad) = card_chrome(theme, selected, hovered);
    let front_ty = if open {
        -10.0
    } else if hovered {
        -4.0
    } else if selected {
        -1.5
    } else {
        0.0
    };
    let front_sc = if open {
        DECK_FACE_SCALE
    } else if hovered {
        1.014
    } else {
        1.0
    };
    let front_key = r.key.clone();
    let enter_key = r.key.clone();
    let exit_key = r.key.clone();
    let mut front_layer = Border::new()
        .width(cw)
        .height(ch)
        .padding(front_pad)
        .horizontal_alignment(HorizontalAlignment::Left)
        .vertical_alignment(VerticalAlignment::Top)
        .background(opaque_card_brush(theme, 2))
        .border_brush(front_brush)
        .border_thickness(front_border)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .pointer_cursor(InputSystemCursorShape::Hand)
        .is_hit_test_visible(!open)
        .automation_name(a11y)
        .translation(0.0, front_ty)
        .scale(front_sc, front_sc)
        .opacity(if open { 0.0 } else { 1.0 })
        .on_pointer_entered(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverEnter(enter_key.clone())),
        )
        .on_pointer_exited(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverExit(exit_key.clone())),
        )
        .on_pointer_pressed(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryDeck(front_key.clone())),
        );
    if animate {
        let d = Duration::from_millis(DECK_FRONT_MS);
        front_layer = front_layer
            .translation_transition(d)
            .scale_transition(d)
            .opacity_transition(d);
    }
    let front_view: View = front_layer
        .content(card_face(theme, r, sort, selected, !open))
        .into();

    // Fanned variants face: rises cleanly into place when open.
    let fan_ty = if open {
        if hovered { -1.5 } else { 0.0 }
    } else {
        10.0
    };
    let fan_sc = if open { 1.0 } else { DECK_FACE_SCALE };
    let fan_enter = r.key.clone();
    let fan_exit = r.key.clone();
    let mut fan_layer = Border::new()
        .horizontal_alignment(HorizontalAlignment::Left)
        .vertical_alignment(VerticalAlignment::Top)
        .is_hit_test_visible(open)
        .translation(0.0, fan_ty)
        .scale(fan_sc, fan_sc)
        .opacity(if open { 1.0 } else { 0.0 })
        .on_pointer_entered(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverEnter(fan_enter.clone())),
        )
        .on_pointer_exited(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryHoverExit(fan_exit.clone())),
        );
    if animate {
        let d = Duration::from_millis(DECK_FAN_MS);
        fan_layer = fan_layer
            .translation_transition(d)
            .scale_transition(d)
            .opacity_transition(d);
    }
    let fan_view: View = fan_layer
        .content(fan_view(
            theme, r, variants, selected, hovered, open, sender,
        ))
        .into();

    Border::new()
        .width(cell_w)
        .height(cell_h)
        .content(Grid::new().keyed_children([
            KeyedView::new("back-2", back_layer(2, DECK_BACK2_MS)),
            KeyedView::new("back-1", back_layer(1, DECK_BACK1_MS)),
            KeyedView::new("front", front_view),
            KeyedView::new("fan", fan_view),
        ]))
        .into()
}

/// Cards in fixed-width columns, the whole grid centred. Every cell is a deck
/// footprint so single cards and decks share one left/top edge and one gap.
fn card_grid(theme: &Theme, cards: Vec<(String, View)>, cols: usize) -> View {
    let cols = cols.max(1);
    let rows = cards.len().div_ceil(cols);
    let (cw, ch) = card_dims(theme);
    let cell_w = cw + DECK_STEP * DECK_LAYERS as f64;
    let cell_h = ch + DECK_STEP * DECK_LAYERS as f64;
    let grid = Grid::new()
        .columns(vec![GridLength::Pixel(cell_w); cols])
        .rows(vec![GridLength::Auto; rows])
        .column_spacing(theme.gap)
        .row_spacing(theme.gap)
        .keyed_children(cards.into_iter().enumerate().map(|(i, (key, v))| {
            KeyedView::new(
                key,
                cell_rc(
                    (i % cols) as i32,
                    (i / cols) as i32,
                    Border::new()
                        .width(cell_w)
                        .height(cell_h)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .vertical_alignment(VerticalAlignment::Top)
                        .content(v)
                        .into(),
                ),
            )
        }));
    // Small top/side pad gives lifted hover cards room so they never kiss the
    // outer card border.
    Border::new()
        .padding(Thickness::new(4.0, 6.0, 4.0, 2.0))
        .horizontal_alignment(HorizontalAlignment::Center)
        .content(grid)
        .into()
}

/// Symmetric page controls under the deck: prev/next stay mounted in fixed
/// slots (disabled at boundaries) so rapid clicks never shift the button away
/// from the pointer.
fn pager(
    theme: &Theme,
    page: usize,
    pages: usize,
    total: usize,
    ctx: &mut ViewContext<Shell>,
) -> View {
    if pages <= 1 {
        return TextBlock::new()
            .text(tf!("共 {} 张", total))
            .font_size(theme.label_size)
            .foreground(theme.subtle)
            .horizontal_alignment(HorizontalAlignment::Center)
            .into();
    }
    let mut nav: Vec<View> = Vec::with_capacity(5);
    if pages > 3 {
        nav.push(
            Button::new()
                .is_enabled(page > 0)
                .automation_name(t!("首页"))
                .on_click(ctx.callback(|_| Msg::HistoryPage(0)))
                .content("«")
                .into(),
        );
    }
    nav.push(
        Button::new()
            .is_enabled(page > 0)
            .on_click(ctx.callback(move |_| Msg::HistoryPage(page.saturating_sub(1))))
            .content(t!("← 上一页"))
            .into(),
    );
    nav.push(
        Border::new()
            .min_width(148.0)
            .vertical_alignment(VerticalAlignment::Center)
            .content(
                TextBlock::new()
                    .text(tf!("第 {} / {} 页 · 共 {} 张", page + 1, pages, total))
                    .font_size(theme.body_size)
                    .foreground(theme.subtle)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .into(),
    );
    nav.push(
        Button::new()
            .is_enabled(page + 1 < pages)
            .on_click(ctx.callback(move |_| Msg::HistoryPage(page + 1)))
            .content(t!("下一页 →"))
            .into(),
    );
    if pages > 3 {
        let last = pages - 1;
        nav.push(
            Button::new()
                .is_enabled(page < last)
                .automation_name(t!("末页"))
                .on_click(ctx.callback(move |_| Msg::HistoryPage(last)))
                .content("»")
                .into(),
        );
    }
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .horizontal_alignment(HorizontalAlignment::Center)
        .keyed_children(keyed(nav))
        .into()
}

/// 1-DIP full-width ruler overlaid at the top of the deck card (zero vertical
/// gap, zero hit-testing, outside any inner ScrollViewer).
fn history_ruler(ctx: &mut ViewContext<Shell>, ruler: &ElementRef<SwapChainPanel>) -> View {
    let on_width = ctx.callback(|w: f64| Msg::SetHistoryWidth(w));
    ctx.use_effect("history-ruler", (), {
        let ruler = ruler.clone();
        move || {
            let last = std::cell::Cell::new(0.0f64);
            let obs = ruler.observe_surface(move |event| {
                if let SwapChainPanelEvent::Metrics { width, .. } = event {
                    let w = width.floor();
                    if w > 0.0 && w != last.get() {
                        last.set(w);
                        on_width.call(w);
                    }
                }
            });
            Some(Box::new(move || drop(obs)))
        }
    });
    SwapChainPanel::new()
        .element_ref(ruler)
        .height(1.0)
        .vertical_alignment(VerticalAlignment::Top)
        .is_hit_test_visible(false)
        .into()
}

// ----------------------------------------------------------------- detail

/// Faint tinted sub-surface that groups related metrics inside the detail card
/// consistently in both light and dark themes.
fn sub_surface(theme: &Theme, content: View) -> View {
    Border::new()
        .padding(Thickness::xy(12.0, 10.0))
        .background(Brush::Solid(Color::argb(12, 128, 128, 128)))
        .border_brush(theme.divider)
        .border_thickness(Thickness::uniform(1.0))
        .corner_radius(CornerRadius::uniform((theme.radius - 2.0).max(4.0)))
        .content(content)
        .into()
}

fn stat_cell(theme: &Theme, label: &str, value: String, muted: bool) -> View {
    vstack(
        3.0,
        vec![
            TextBlock::new()
                .text(tr(label))
                .foreground(theme.subtle)
                .font_size(theme.label_size)
                .into(),
            TextBlock::new()
                .text(value)
                .foreground(if muted { theme.subtle } else { theme.text })
                .font_size(theme.body_size)
                .font_weight(FontWeight::SEMI_BOLD)
                .into(),
        ],
    )
}

fn metric_cell(theme: &Theme, label: &str, value: Option<f64>, estimated: bool) -> View {
    stat_cell(theme, label, rate_text(value, estimated), value.is_none())
}

/// Even `Grid` without `reflow_grid`'s 4-column cap, so 5 throughput rates or
/// 6 token classes can sit on one clean balanced horizontal row.
fn metric_grid(theme: &Theme, items: Vec<View>, cols: usize) -> View {
    let cols = cols.clamp(1, items.len().max(1));
    let rows = items.len().div_ceil(cols);
    Grid::new()
        .columns(vec![GridLength::STAR; cols])
        .rows(vec![GridLength::Auto; rows])
        .column_spacing(theme.gap)
        .row_spacing(theme.gap)
        .keyed_children(items.into_iter().enumerate().map(|(i, v)| {
            KeyedView::new(i as u64, cell_rc((i % cols) as i32, (i / cols) as i32, v))
        }))
        .into()
}

/// Six token-class cells in a single unified visual style matching `rates_block`:
/// 6×1 on wide screens, 3×2 on medium, 2×3 on narrow.
fn token_classes_block(theme: &Theme, m: &HistoryMetrics, width: f64) -> View {
    let cols = if width > 0.0 && width < 520.0 {
        2
    } else if width > 0.0 && width < 820.0 {
        3
    } else {
        6
    };
    let items: Vec<View> = [
        ("输入", m.input),
        ("输出", m.output),
        ("缓存读", m.cache_read),
        ("缓存写", m.cache_write),
        ("推理", m.reasoning),
        ("未分类", m.unclassified),
    ]
    .into_iter()
    .map(|(label, v)| stat_cell(theme, label, sparse(v), v == 0))
    .collect();
    sub_surface(theme, metric_grid(theme, items, cols))
}

/// Five throughput metrics — fits on a single balanced 5-column row at standard
/// window widths instead of stranding "解码" as a 4+1 orphan.
fn rates_block(theme: &Theme, m: &HistoryMetrics, width: f64) -> View {
    let est = m.speed_est_ms > 0;
    let rates: Vec<(&str, Option<f64>, bool)> = vec![
        ("输出", m.output_tps(), est),
        ("输入", m.input_tps(), est),
        ("总吞吐", m.total_tps(), est),
        ("预填", m.prefill_tps(), false),
        ("解码", m.decode_tps(), est),
    ];
    let rate_cols = fit_cols(width, 136.0, 12.0, 5);
    sub_surface(
        theme,
        metric_grid(
            theme,
            rates
                .into_iter()
                .map(|(label, v, e)| metric_cell(theme, label, v, e))
                .collect(),
            rate_cols,
        ),
    )
}

fn head_text(theme: &Theme, label: &str, right: bool) -> View {
    dtext(theme, label.to_string(), right)
        .font_size(theme.label_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(theme.subtle)
        .into()
}

/// Every raw spelling the row folds in: name | events | unpriced | pricing key.
fn variants_table(theme: &Theme, variants: &[HistoryVariant], width: f64) -> View {
    let k = font_scale(theme);
    let narrow = width > 0.0 && width < 620.0;
    let cols = if narrow {
        vec![
            GridLength::STAR,
            GridLength::Pixel(74.0 * k),
            GridLength::Pixel(74.0 * k),
            GridLength::Pixel(112.0 * k),
        ]
    } else {
        vec![
            GridLength::STAR,
            GridLength::Pixel(92.0 * k),
            GridLength::Pixel(92.0 * k),
            GridLength::Pixel(180.0 * k),
        ]
    };
    let head = Grid::new()
        .columns(cols.clone())
        .column_spacing(14.0)
        .keyed_children(keyed(vec![
            cell(0, head_text(theme, t!("写法"), false)),
            cell(1, head_text(theme, t!("事件"), true)),
            cell(2, head_text(theme, t!("未计价"), true)),
            cell(3, head_text(theme, t!("计价键"), false)),
        ]));
    let mut rows: Vec<View> = vec![
        Border::new()
            .padding(Thickness::xy(10.0, 6.0))
            .border_brush(theme.divider)
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
            .content(head)
            .into(),
    ];
    for (i, v) in variants.iter().enumerate() {
        let unpriced: View = if v.unpriced_events > 0 {
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Right)
                .vertical_alignment(VerticalAlignment::Center)
                .content(w::badge(
                    theme,
                    fmt::tokens_exact(v.unpriced_events),
                    w::BadgeTone::Warn,
                ))
                .into()
        } else {
            dtext(theme, "—".into(), true)
                .foreground(theme.subtle)
                .into()
        };
        let pricing_text = v.pricing.clone().unwrap_or_else(|| "—".into());
        let pricing_cell: View = if v.pricing.is_some() {
            dtext(theme, pricing_text.clone(), false)
                .foreground(theme.subtle)
                .tooltip(pricing_text)
        } else {
            dtext(theme, pricing_text, false)
                .foreground(theme.subtle)
                .into()
        };
        let cells: Vec<View> = vec![
            cell(
                0,
                dtext(theme, v.name.clone(), false).tooltip(v.name.clone()),
            ),
            cell(1, dtext(theme, fmt::tokens_exact(v.events), true).into()),
            cell(2, unpriced),
            cell(3, pricing_cell),
        ];
        let mut row = Border::new().padding(Thickness::xy(10.0, 6.0));
        if theme.line_separators {
            row = row
                .border_brush(theme.divider)
                .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0));
        }
        if i % 2 == 1 {
            row = row.background(Brush::Solid(Color::argb(10, 128, 128, 128)));
        }
        rows.push(
            row.content(
                Grid::new()
                    .columns(cols.clone())
                    .column_spacing(14.0)
                    .keyed_children(keyed(cells)),
            )
            .into(),
        );
    }
    vstack(0.0, rows)
}

/// Rows a breakdown lists before the tail folds into one aggregate row — a
/// source dimension can carry every model it ever ran, hundreds of rows.
const BREAKDOWN_ROWS: usize = 8;

/// Composition of a row: a model breaks down by source, a source by model.
/// Ranked by cost; past `BREAKDOWN_ROWS` the rest is summed into one row.
fn breakdown_list(theme: &Theme, items: &[HistoryBreakdown], by_app: bool, width: f64) -> View {
    let mut ranked: Vec<&HistoryBreakdown> = items.iter().collect();
    ranked.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });
    let total: f64 = ranked.iter().map(|b| b.tokens as f64).sum();
    let name_w = if width > 0.0 && width < 680.0 {
        170.0
    } else {
        240.0
    };
    let (head, tail) = ranked.split_at(ranked.len().min(BREAKDOWN_ROWS));
    let mut rows: Vec<View> = head
        .iter()
        .map(|b| {
            let name = if by_app {
                app_display(&b.name).to_string()
            } else {
                b.name.clone()
            };
            bar_row(
                theme,
                TextBlock::new()
                    .text(name.clone())
                    .font_size(theme.body_size)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .vertical_alignment(VerticalAlignment::Center)
                    .tooltip(name),
                name_w,
                Some(pct(b.tokens as f64, total)),
                vec![
                    (120.0, side_text(theme, fmt::tokens_exact(b.tokens))),
                    (96.0, side_text(theme, fmt::usd(b.cost_usd))),
                ],
            )
        })
        .collect();
    if !tail.is_empty() {
        let (events, tokens, cost) = tail.iter().fold((0u64, 0u64, 0.0f64), |acc, b| {
            (acc.0 + b.events, acc.1 + b.tokens, acc.2 + b.cost_usd)
        });
        let rest_label = tf!(
            "其余 {} 项 · {} 事件",
            tail.len(),
            fmt::tokens_exact(events)
        );
        rows.push(bar_row(
            theme,
            TextBlock::new()
                .text(rest_label.clone())
                .font_size(theme.body_size)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(rest_label),
            name_w,
            Some(pct(tokens as f64, total)),
            vec![
                (120.0, side_text(theme, fmt::tokens_exact(tokens))),
                (96.0, side_text(theme, fmt::usd(cost))),
            ],
        ));
    }
    vstack(0.0, rows)
}

/// Detail card title row: `Grid([STAR, Auto])` so long names ellipsis cleanly
/// without ever pushing badges past the right border.
fn detail_title_row(theme: &Theme, title_text: String, badges: Vec<View>) -> View {
    let title: View = TextBlock::new()
        .text(title_text.clone())
        .font_size(theme.h2_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .text_trimming(TextTrimming::CharacterEllipsis)
        .vertical_alignment(VerticalAlignment::Center)
        .tooltip(title_text);
    if badges.is_empty() {
        return title;
    }
    let badge_strip: View = Border::new()
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(6.0)
                .keyed_children(keyed(badges)),
        )
        .into();
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(10.0)
        .keyed_children([
            KeyedView::new("title", cell(0, title)),
            KeyedView::new("badges", badge_strip),
        ])
        .into()
}

/// `hidden_by_filter`: the selected row still resolves, but the current page
/// or search filter hides it from the deck, so the card says so.
#[allow(clippy::too_many_arguments)]
fn detail_card(
    theme: &Theme,
    vm: &HistoryVm,
    row: &HistoryRow,
    is_app: bool,
    args: &HistoryArgs,
    cols: usize,
    hidden_by_filter: bool,
    ctx: &mut ViewContext<Shell>,
) -> View {
    let m: &HistoryMetrics = &row.metrics;
    let title_text = if is_app {
        app_display(&row.name).to_string()
    } else {
        row.name.clone()
    };
    let mut badges: Vec<View> = Vec::new();
    if let Some(b) = reason_badge(&row.reason) {
        badges.push(w::badge(theme, b.to_string(), w::BadgeTone::Accent));
    }
    if let Some(b) = variant_badge(row.variants.len()) {
        badges.push(w::badge(theme, b, w::BadgeTone::Muted));
    }
    let span_line = if row.first_ms.is_some() {
        tf!(
            "首次 {} · 最后活跃日 {} · 活跃 {} 天",
            fmt::day(row.first_ms),
            fmt::day(row.last_ms),
            row.active_days
        )
    } else {
        t!("无时间戳记录").to_string()
    };
    let mut body: Vec<View> = vec![
        detail_title_row(theme, title_text, badges),
        subtle_text(theme, span_line),
        token_classes_block(theme, m, args.width),
    ];
    if hidden_by_filter {
        body.push(subtle_text(theme, t!("选中行不在当前页").to_string()));
    }
    body.push(rates_block(theme, m, args.width));
    // Source (App) rows don't have model spelling variants or pricing keys.
    if !is_app {
        body.push(w::section_header(theme, Symbol::Bullets, t!("写法变体")));
        body.push(variants_table(theme, &row.variants, args.width));
    }
    if !row.breakdown.is_empty() {
        body.push(w::section_header(
            theme,
            Symbol::AllApps,
            if is_app {
                t!("按模型")
            } else {
                t!("按来源")
            },
        ));
        body.push(breakdown_list(theme, &row.breakdown, !is_app, args.width));
    }
    let buckets = &args.cache.trend_buckets;
    if !buckets.is_empty() {
        body.push(w::section_header(theme, Symbol::FourBars, t!("每日趋势")));
        body.push(w::trend_strip(
            theme,
            buckets,
            args.trend,
            args.trend_avg,
            false,
            cols,
            ctx,
        ));
    }
    if m.unpriced_events > 0 {
        body.push(warn_text(
            theme,
            tf!(
                "⚠ {} 条事件缺少可用价格，费用不含它们",
                fmt::tokens_exact(m.unpriced_events)
            ),
        ));
    }
    // Per-row peer event count — never falsely blame a local-only row with the
    // view-wide `vm.peer_events`.
    if m.peer_events > 0 {
        body.push(subtle_text(
            theme,
            tf!("含对端设备 {} 条", fmt::tokens_exact(m.peer_events)),
        ));
    }
    if vm.local_only {
        body.push(subtle_text(theme, t!("仅本机数据").to_string()));
    }
    w::card(theme, vstack(theme.gap, body))
}

/// Real detail card for a `模型×来源` cross card: full 6 token classes, 5 speed
/// rates, cost/unpriced/peer indicators, and direct jump buttons into either
/// single-dimension detail view.
fn cross_detail_card(
    theme: &Theme,
    vm: &HistoryVm,
    row: &HistoryCrossRow,
    args: &HistoryArgs,
    hidden_by_filter: bool,
    ctx: &mut ViewContext<Shell>,
) -> View {
    let m = &row.metrics;
    let source_label = app_display(&row.app).to_string();
    let badges = vec![w::badge(theme, source_label.clone(), w::BadgeTone::Accent)];
    let summary_line = tf!(
        "估算费用 {} · {} 事件 · 活跃 {}",
        metrics_cost_text(m),
        fmt::tokens_exact(m.events),
        fmt::duration(Some(m.active_ms as i64))
    );
    let model_key = row.model_key.clone();
    let app_key = format!("A:{}", row.app);
    let actions: View = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children([
            KeyedView::new(
                "jump-model",
                Button::new()
                    .on_click(ctx.callback(move |_| Msg::HistoryJumpTo {
                        dim: HistoryDim::Models,
                        key: model_key.clone(),
                    }))
                    .content(t!("查看模型详情")),
            ),
            KeyedView::new(
                "jump-app",
                Button::new()
                    .on_click(ctx.callback(move |_| Msg::HistoryJumpTo {
                        dim: HistoryDim::Apps,
                        key: app_key.clone(),
                    }))
                    .content(t!("查看来源详情")),
            ),
        ])
        .into();

    let mut body: Vec<View> = vec![
        detail_title_row(theme, row.model_name.clone(), badges),
        subtle_text(theme, summary_line),
        token_classes_block(theme, m, args.width),
    ];
    if hidden_by_filter {
        body.push(subtle_text(theme, t!("选中行不在当前页").to_string()));
    }
    body.push(rates_block(theme, m, args.width));
    body.push(actions);
    if m.unpriced_events > 0 {
        body.push(warn_text(
            theme,
            tf!(
                "⚠ {} 条事件缺少可用价格，费用不含它们",
                fmt::tokens_exact(m.unpriced_events)
            ),
        ));
    }
    if m.peer_events > 0 {
        body.push(subtle_text(
            theme,
            tf!("含对端设备 {} 条", fmt::tokens_exact(m.peer_events)),
        ));
    }
    if vm.local_only {
        body.push(subtle_text(theme, t!("仅本机数据").to_string()));
    }
    w::card(theme, vstack(theme.gap, body))
}

// ------------------------------------------------------------------ page

pub fn history_page(
    snap: Option<&Snapshot>,
    theme: &Theme,
    ctx: &mut ViewContext<Shell>,
    args: &HistoryArgs,
) -> Vec<View> {
    let Some(s) = snap else {
        return vec![loading(theme, args.scanning)];
    };
    let vm = &s.history;
    let cols = fit_cols(args.width, REFLOW_MIN_CELL, 12.0, WIDTH_TIERS);
    let animate = crate::edge_route::system_animations_enabled();

    // Attach persistent GPU compositor hosts for deck and detail animations.
    args.deck_host.attach(ctx, "history-deck-host");
    args.detail_host.attach(ctx, "history-detail-host");
    ctx.use_effect("history-deck-anim", args.deck_motion, {
        let host = args.deck_host.clone();
        let (gen_id, dir) = args.deck_motion;
        move || {
            if gen_id > 0 {
                if dir != 0 {
                    host.animate_enter(
                        f64::from(dir) * 42.0,
                        0.0,
                        0.28,
                        Duration::from_millis(PAGE_GLIDE_MS),
                        0.92,
                        16.5,
                    );
                } else {
                    host.animate_enter(
                        0.0,
                        14.0,
                        0.36,
                        Duration::from_millis(SETTLE_GLIDE_MS),
                        0.95,
                        18.0,
                    );
                }
            }
            None
        }
    });
    ctx.use_effect("history-detail-anim", args.detail_motion, {
        let host = args.detail_host.clone();
        let gen_id = args.detail_motion;
        move || {
            if gen_id > 0 {
                host.animate_enter(
                    0.0,
                    14.0,
                    0.30,
                    Duration::from_millis(DETAIL_REVEAL_MS),
                    0.94,
                    17.5,
                );
            }
            None
        }
    });

    // ---- header: same range selector the overview / speed pages carry.
    let is_custom = matches!(vm.range, Range::Custom { .. });
    let cur_range = vm.range;
    let range_items: Vec<KeyedView> = Range::LIST
        .iter()
        .map(|r| {
            KeyedView::new(
                r.label(),
                SelectorBarItem::new()
                    .text(tr(r.label()))
                    .is_selected(vm.range == *r),
            )
        })
        .chain(is_custom.then(|| {
            KeyedView::new(
                "custom",
                SelectorBarItem::new().text(t!("自定义")).is_selected(true),
            )
        }))
        .collect();
    let range = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<Rc<str>>| {
            let v = v.map(|v| v.to_string()).unwrap_or_default();
            if v == tr("自定义") {
                return Msg::SetRange(cur_range);
            }
            Msg::SetRange(
                Range::LIST
                    .iter()
                    .find(|r| tr(r.label()) == v)
                    .copied()
                    .unwrap_or_default(),
            )
        }))
        .keyed_items(range_items);
    let mut blocks: Vec<View> = vec![header(
        theme,
        t!("历史"),
        vec![
            range.into(),
            if args.scanning {
                ProgressRing::new()
                    .is_indeterminate(true)
                    .is_active(true)
                    .width(18.0)
                    .height(18.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into()
            } else {
                // Same footprint as the ring, so the selector never slides.
                Border::new().width(18.0).height(18.0).into()
            },
        ],
    )];

    // ---- KPI strip (3 + 3).
    let span = &vm.span;
    let merge = &vm.merge;
    let unpriced_tag =
        (vm.unpriced_events > 0).then(|| tf!("未计价 {}", fmt::tokens_exact(vm.unpriced_events)));
    let kpis: Vec<View> = vec![
        w::stat_card(
            theme,
            Symbol::CalendarWeek,
            t!("事件数"),
            fmt::tokens_exact(span.events),
            tf!("活跃 {}", fmt::duration(Some(span.active_ms as i64))),
            false,
            None,
        ),
        w::stat_card(
            theme,
            Symbol::Calculator,
            t!("总 token"),
            fmt::tokens_exact(fmt::tokens_total(span)),
            tf!(
                "输入 {} · 输出 {}",
                fmt::tokens_exact(span.input_tokens),
                fmt::tokens_exact(span.output_tokens)
            ),
            false,
            None,
        ),
        w::stat_card(
            theme,
            Symbol::Tag,
            t!("估算费用"),
            fmt::usd(span.cost_usd),
            if vm.unpriced_events > 0 {
                tf!("{} 条未计价", fmt::tokens_exact(vm.unpriced_events))
            } else {
                t!("全部已计价").to_string()
            },
            true,
            Some((t!("估算"), w::BadgeTone::Accent)),
        ),
        w::stat_card(
            theme,
            Symbol::Library,
            t!("模型数"),
            if vm.merge_on {
                fmt::tokens_exact(merge.groups as u64)
            } else {
                fmt::tokens_exact(merge.raw_models as u64)
            },
            if vm.merge_on {
                tf!("原始 {} 种写法", merge.raw_models)
            } else {
                t!("原始写法，未归并").to_string()
            },
            false,
            None,
        ),
        w::stat_card(
            theme,
            Symbol::AllApps,
            t!("来源数"),
            fmt::tokens_exact(vm.apps.len() as u64),
            tf!("{} 组模型×来源", vm.cross.len()),
            false,
            None,
        ),
        w::stat_card(
            theme,
            Symbol::Important,
            t!("未计价事件"),
            fmt::tokens_exact(vm.unpriced_events),
            if vm.unpriced_events > 0 {
                t!("缺少可用价格").to_string()
            } else {
                t!("全部已计价").to_string()
            },
            false,
            unpriced_tag.as_deref().map(|txt| (txt, w::BadgeTone::Warn)),
        ),
    ];
    blocks.push(reflow_grid(theme, kpis, cols.min(3)));

    // ---- memoized rows, pagination and selection resolution.
    let total = args.cache.total();
    let shown = &args.cache.rows;
    let matched = shown.len();
    let card_col_count = card_cols_for(theme, theme.gap, args.width);
    let per_page = card_col_count.max(1) * CARD_ROWS;
    let pages = matched.div_ceil(per_page).max(1);
    let page = args.page.min(pages - 1);
    let start = page * per_page;
    let end = (start + per_page).min(matched);

    // The selection resolves against the whole dimension, not the filtered
    // list: a keystroke that hides the row must not throw the detail card away.
    let selected = args
        .selected
        .filter(|key| match args.dim {
            HistoryDim::Models => vm.models.iter().any(|r| r.key == *key),
            HistoryDim::Apps => vm.apps.iter().any(|r| r.key == *key),
            HistoryDim::Cross => vm.cross.iter().any(|r| cross_matches(r, key)),
        })
        .map(str::to_string);
    let selected_hidden = selected
        .as_deref()
        .is_some_and(|key| !shown[start..end].iter().any(|r| r.key == key));

    // ---- control strip: balanced two-row toolbar + clean status line.
    let current_dim = args.dim;
    let dims = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<Rc<str>>| {
            Msg::HistoryDim(
                HistoryDim::ALL
                    .into_iter()
                    .find(|d| Some(tr(d.label())) == v.as_deref())
                    .unwrap_or(current_dim),
            )
        }))
        .keyed_items(
            HistoryDim::ALL
                .into_iter()
                .map(|d| {
                    KeyedView::new(
                        d.label(),
                        SelectorBarItem::new()
                            .text(tr(d.label()))
                            .is_selected(d == args.dim),
                    )
                })
                .collect::<Vec<_>>(),
        );
    let search_box: View = TextBox::new()
        .text(args.query)
        .placeholder_text(t!("搜索模型或来源名"))
        .on_text_changed(ctx.callback(|v: Rc<str>| Msg::HistoryQuery(v.to_string())))
        .into();
    let search: View = if args.query.is_empty() {
        search_box
    } else {
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(6.0)
            .keyed_children([
                KeyedView::new("input", cell(0, search_box)),
                KeyedView::new(
                    "clear",
                    Border::new()
                        .grid_column(1)
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(
                            Button::new()
                                .min_width(32.0)
                                .min_height(32.0)
                                .automation_name(t!("清空搜索"))
                                .on_click(ctx.callback(|_| Msg::HistoryQuery(String::new())))
                                .content(SymbolIcon::new().symbol(Symbol::Cancel)),
                        ),
                ),
            ])
            .into()
    };
    let merge_group: View = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children([
            TextBlock::new()
                .text(t!("智能归并"))
                .font_size(theme.body_size)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(t!(
                    "把同一模型的不同渠道写法归并成一张卡，例如 4.1Flash 与 4.1flash。"
                )),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .automation_name(t!("智能归并"))
                .content(switch(
                    theme,
                    args.smart_merge,
                    ctx.callback(Msg::SetSmartMerge),
                ))
                .into(),
        ])
        .into();
    let sort_items: Vec<KeyedView> = HistorySortKey::ALL
        .iter()
        .filter(|k| !(args.dim == HistoryDim::Cross && **k == HistorySortKey::LastUsed))
        .map(|k| {
            KeyedView::new(
                k.label(),
                SelectorBarItem::new()
                    .text(tr(k.label()))
                    .is_selected(effective_key(args.dim, args.sort.key) == *k),
            )
        })
        .collect();
    let cur_key = effective_key(args.dim, args.sort.key);
    let sort_bar: View = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<Rc<str>>| {
            let v = v.map(|v| v.to_string()).unwrap_or_default();
            let key = HistorySortKey::ALL
                .into_iter()
                .find(|k| tr(k.label()) == v)
                .unwrap_or(cur_key);
            Msg::HistorySort(key)
        }))
        .keyed_items(sort_items)
        .into();
    let sort_tip = if args.sort.desc {
        t!("当前降序，点击改为升序").to_string()
    } else {
        t!("当前升序，点击改为降序").to_string()
    };
    let sort_group: View = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .vertical_alignment(VerticalAlignment::Center)
        .children([
            TextBlock::new()
                .text(t!("排序"))
                .font_size(theme.label_size)
                .foreground(theme.subtle)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(sort_bar)
                .into(),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    Button::new()
                        .min_width(34.0)
                        .min_height(32.0)
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center)
                        .automation_name(sort_tip.clone())
                        .on_click(ctx.callback(move |_| Msg::HistorySort(cur_key)))
                        .content(
                            TextBlock::new()
                                .text(if args.sort.desc { "▾" } else { "▴" })
                                .font_size(theme.body_size),
                        )
                        .tooltip(sort_tip),
                )
                .into(),
        ])
        .into();
    let summary: View = TextBlock::new()
        .text(tf!("匹配 {} / {}", matched, total))
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .horizontal_alignment(HorizontalAlignment::Right)
        .vertical_alignment(VerticalAlignment::Center)
        .into();

    let narrow_ctrl = args.width > 0.0 && args.width < 740.0;
    let row1: View = if narrow_ctrl {
        vstack(
            8.0,
            vec![
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .column_spacing(12.0)
                    .children([
                        Border::new()
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(dims)
                            .into(),
                        Border::new()
                            .grid_column(1)
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(merge_group)
                            .into(),
                    ])
                    .into(),
                search,
            ],
        )
    } else {
        Grid::new()
            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children([
                Border::new()
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(dims)
                    .into(),
                Border::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(search)
                    .into(),
                Border::new()
                    .grid_column(2)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(merge_group)
                    .into(),
            ])
            .into()
    };
    let row2: View = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children([
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(sort_group)
                .into(),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(summary)
                .into(),
        ])
        .into();

    let mut status_lines: Vec<View> = vec![
        hairline(theme),
        Grid::new()
            .columns([GridLength::Auto, GridLength::STAR])
            .column_spacing(12.0)
            .children([
                Border::new()
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(subtle_text(theme, merge_note(merge, vm.merge_on)))
                    .into(),
                Border::new()
                    .grid_column(1)
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(
                        TextBlock::new()
                            .text(t!(
                                "把同一模型的不同渠道写法归并成一张卡，例如 4.1Flash 与 4.1flash。"
                            ))
                            .font_size(theme.label_size)
                            .foreground(theme.subtle)
                            .text_trimming(TextTrimming::CharacterEllipsis)
                            .tooltip(t!(
                                "把同一模型的不同渠道写法归并成一张卡，例如 4.1Flash 与 4.1flash。"
                            )),
                    )
                    .into(),
            ])
            .into(),
    ];
    if let Some(blocked) = blocked_note(merge, vm.merge_on) {
        status_lines.push(warn_text(theme, blocked));
    }
    blocks.push(w::card(
        theme,
        vstack(8.0, [row1, row2].into_iter().chain(status_lines).collect()),
    ));

    // ---- card deck: zero-height overlaid ruler + GPU-spring wrapped grid + symmetric pager.
    let ruler = history_ruler(ctx, args.ruler);
    let sender = ctx.sender();
    let deck_inner: View = if shown.is_empty() {
        w::empty_state(
            theme,
            if total == 0 {
                "这段时间没有事件"
            } else {
                "没有匹配的卡片"
            },
        )
    } else {
        let cards: Vec<(String, View)> = shown[start..end]
            .iter()
            .map(|r| {
                let selected_row = selected.as_deref() == Some(r.key.as_str());
                let hovered_row = args.hovered == Some(r.key.as_str());
                let view = if r.variants > 1 {
                    let variants: &[HistoryVariant] = match args.dim {
                        HistoryDim::Models => vm
                            .models
                            .get(r.vm_index)
                            .filter(|m| m.key == r.key)
                            .map_or(&[], |m| m.variants.as_slice()),
                        HistoryDim::Apps => vm
                            .apps
                            .get(r.vm_index)
                            .filter(|a| a.key == r.key)
                            .map_or(&[], |a| a.variants.as_slice()),
                        HistoryDim::Cross => &[],
                    };
                    deck_cell(
                        theme,
                        r,
                        variants,
                        args.sort,
                        selected_row,
                        hovered_row,
                        args.expanded == Some(r.key.as_str()),
                        animate,
                        &sender,
                    )
                } else {
                    single_card_view(
                        theme,
                        r,
                        args.sort,
                        selected_row,
                        hovered_row,
                        animate,
                        &sender,
                    )
                };
                (r.key.clone(), view)
            })
            .collect();
        card_grid(theme, cards, card_col_count)
    };
    // Dedicated 1-child Border keeps the LayerHost Grid's XAML rest offset at
    // (0, 0) so both Offset.X and Offset.Y spring animations land seamlessly.
    let animated_deck: View = Border::new()
        .content(
            Grid::new()
                .element_ref(&args.deck_host.r)
                .keyed_children([KeyedView::new("deck-content", deck_inner)]),
        )
        .into();
    let deck_body: View = if shown.is_empty() {
        Grid::new()
            .keyed_children([
                KeyedView::new("ruler", ruler),
                KeyedView::new("deck", animated_deck),
            ])
            .into()
    } else {
        Grid::new()
            .keyed_children([
                KeyedView::new("ruler", ruler),
                KeyedView::new(
                    "deck",
                    vstack(
                        12.0,
                        vec![animated_deck, pager(theme, page, pages, matched, ctx)],
                    ),
                ),
            ])
            .into()
    };
    blocks.push(w::card(theme, deck_body));

    // ---- detail card (persistent compositor host wrapper so first click also animates).
    let detail_inner: View = match args.dim {
        HistoryDim::Models => match selected
            .as_deref()
            .and_then(|key| vm.models.iter().find(|r| r.key == key))
        {
            Some(row) => detail_card(theme, vm, row, false, args, cols, selected_hidden, ctx),
            None => w::card(
                theme,
                subtle_text(
                    theme,
                    t!("点选一张卡查看写法变体、构成分布与每日趋势").to_string(),
                ),
            ),
        },
        HistoryDim::Apps => match selected
            .as_deref()
            .and_then(|key| vm.apps.iter().find(|r| r.key == key))
        {
            Some(row) => detail_card(theme, vm, row, true, args, cols, selected_hidden, ctx),
            None => w::card(
                theme,
                subtle_text(
                    theme,
                    t!("点选一张卡查看写法变体、构成分布与每日趋势").to_string(),
                ),
            ),
        },
        HistoryDim::Cross => match selected
            .as_deref()
            .and_then(|key| vm.cross.iter().find(|r| cross_matches(r, key)))
        {
            Some(row) => cross_detail_card(theme, vm, row, args, selected_hidden, ctx),
            None => w::card(
                theme,
                subtle_text(
                    theme,
                    t!("点选一张卡查看写法变体、构成分布与每日趋势").to_string(),
                ),
            ),
        },
    };
    let animated_detail: View = Border::new()
        .content(
            Grid::new()
                .element_ref(&args.detail_host.r)
                .keyed_children([KeyedView::new("detail-content", detail_inner)]),
        )
        .into();
    blocks.push(animated_detail);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, events: u64, tokens: u64, cost: f64, last: Option<i64>) -> Row {
        Row {
            key: name.to_string(),
            name: name.to_string(),
            name_lower: name.to_lowercase(),
            sub: None,
            aliases: Vec::new(),
            vm_index: 0,
            variants: 1,
            unpriced: 0,
            events,
            tokens,
            cost_usd: cost,
            active_days: 1,
            last_ms: last,
            share_cost: 0.0,
            share_tokens: 0.0,
            share_events: 0.0,
        }
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.name.clone()).collect()
    }

    fn sorted(mut rows: Vec<Row>, dim: HistoryDim, sort: HistorySort) -> Vec<Row> {
        sort_rows(&mut rows, dim, sort);
        rows
    }

    #[test]
    fn sorting_honours_every_key_in_both_directions() {
        let rows = vec![
            row("beta", 10, 300, 2.0, Some(200)),
            row("Alpha", 30, 100, 9.0, None),
            row("gamma", 20, 200, 5.0, Some(100)),
        ];
        let by = |key: HistorySortKey, desc: bool| {
            names(&sorted(
                rows.clone(),
                HistoryDim::Models,
                HistorySort { key, desc },
            ))
        };
        assert_eq!(by(HistorySortKey::Cost, true), ["Alpha", "gamma", "beta"]);
        assert_eq!(by(HistorySortKey::Cost, false), ["beta", "gamma", "Alpha"]);
        assert_eq!(by(HistorySortKey::Tokens, true), ["beta", "gamma", "Alpha"]);
        assert_eq!(by(HistorySortKey::Events, true), ["Alpha", "gamma", "beta"]);
        // Descending puts the unknown timestamp last; ascending first.
        assert_eq!(
            by(HistorySortKey::LastUsed, true),
            ["beta", "gamma", "Alpha"]
        );
        assert_eq!(
            by(HistorySortKey::LastUsed, false),
            ["Alpha", "gamma", "beta"]
        );
        // Names compare case-insensitively, so "Alpha" leads either way.
        assert_eq!(by(HistorySortKey::Name, false), ["Alpha", "beta", "gamma"]);
        assert_eq!(by(HistorySortKey::Name, true), ["gamma", "beta", "Alpha"]);
    }

    #[test]
    fn equal_values_fall_back_to_the_name() {
        let rows = vec![
            row("zeta", 5, 5, 1.0, Some(1)),
            row("alpha", 5, 5, 1.0, Some(1)),
            row("mid", 5, 5, 1.0, Some(1)),
        ];
        let sorted = sorted(
            rows,
            HistoryDim::Models,
            HistorySort {
                key: HistorySortKey::Cost,
                desc: true,
            },
        );
        assert_eq!(names(&sorted), ["alpha", "mid", "zeta"]);
    }

    #[test]
    fn cross_rows_cannot_sort_by_last_used() {
        assert_eq!(
            effective_key(HistoryDim::Cross, HistorySortKey::LastUsed),
            HistorySortKey::Cost
        );
        assert_eq!(
            effective_key(HistoryDim::Models, HistorySortKey::LastUsed),
            HistorySortKey::LastUsed
        );
    }

    #[test]
    fn search_is_case_insensitive_over_models_sources_and_spellings() {
        let mut merged = row("GPT-4.1 Flash", 4, 4, 1.0, Some(1));
        merged.aliases = vec!["4.1flash".into(), "4.1Flash".into()];
        let mut cross = row("claude-opus", 2, 2, 1.0, Some(1));
        cross.sub = Some("Claude".into());
        let rows = vec![merged, cross, row("gemini-pro", 1, 1, 1.0, Some(1))];

        let keep = |q: &str| names(&filter_rows(rows.clone(), q));
        // Model name, either case.
        assert_eq!(keep("GPT"), ["GPT-4.1 Flash"]);
        assert_eq!(keep("gpt"), ["GPT-4.1 Flash"]);
        // A folded spelling finds the merged row.
        assert_eq!(keep("4.1FLASH"), ["GPT-4.1 Flash"]);
        // Source name on a cross row.
        assert_eq!(keep("claude"), ["claude-opus"]);
        // Whitespace-only is not a filter at all.
        assert_eq!(keep("   ").len(), 3);
        assert!(filter_rows(rows, "nothing-here").is_empty());
    }

    #[test]
    fn badges_and_labels_read_the_merge_state() {
        assert_eq!(variant_badge(1), None);
        assert!(variant_badge(3).is_some_and(|b| b.contains('3')));
        assert_eq!(unpriced_badge(0), None);
        assert!(unpriced_badge(12).is_some_and(|b| b.contains("12")));
        assert_eq!(reason_badge(&MergeReason::Single), None);
        assert!(reason_badge(&MergeReason::PriceKey).is_some());
        assert_ne!(
            reason_badge(&MergeReason::PriceKey),
            reason_badge(&MergeReason::Spelling)
        );
        // Sparse classes and an all-unpriced row show "—" rather than a $0.
        assert_eq!(sparse(0), "—");
        assert_eq!(sparse(1234), "1,234");
        let mut unpriced = row("x", 1, 1, 0.0, None);
        unpriced.unpriced = 3;
        assert_eq!(cost_text(&unpriced), "—");
        assert_eq!(rate_text(None, true), "—");
        assert_eq!(rate_text(Some(12.34), true), "≈12.3 tok/s");
    }

    #[test]
    fn merge_note_reports_both_states_and_blocked_groups() {
        let stats = MergeStats {
            raw_models: 9,
            groups: 6,
            merged_groups: 3,
            merged_variants: 4,
            blocked: 1,
        };
        let off = merge_note(&stats, false);
        let on = merge_note(&stats, true);
        assert_ne!(off, on);
        assert!(off.contains('3'), "{off}");
        assert!(
            on.contains('3') && on.contains('9') && on.contains('6'),
            "{on}"
        );
        assert_eq!(blocked_note(&stats, false), None);
        let blocked = blocked_note(&stats, true).expect("blocked clause");
        assert!(blocked.contains('1'), "{blocked}");
        let clean = MergeStats {
            raw_models: 2,
            groups: 2,
            merged_groups: 0,
            merged_variants: 0,
            blocked: 0,
        };
        assert_eq!(blocked_note(&clean, true), None);
        assert!(
            !merge_note(&clean, false).contains(|c: char| c.is_ascii_digit()),
            "{}",
            merge_note(&clean, false)
        );
    }

    #[test]
    fn sort_defaults_to_cost_descending_and_toggles() {
        let d = HistorySort::default();
        assert_eq!(d.key, HistorySortKey::Cost);
        assert!(d.desc);
        assert!(!d.toggle(HistorySortKey::Cost).desc);
        assert!(d.toggle(HistorySortKey::Tokens).desc);
        let by_name = d.toggle(HistorySortKey::Name);
        assert_eq!(by_name.key, HistorySortKey::Name);
        assert!(!by_name.desc);
        assert!(by_name.toggle(HistorySortKey::Name).desc);
    }

    #[test]
    fn cards_page_in_whole_rows_and_decks_stack() {
        let gap = 12.0;
        assert_eq!(card_cols(gap, 0.0), 5);
        assert_eq!(card_cols(gap, 1130.0), 4);
        assert_eq!(card_cols(gap, 900.0), 3);
        assert_eq!(card_cols(gap, 200.0), 1);
        for w in [0.0, 700.0, 1130.0, 1500.0] {
            let per = page_size(gap, w);
            assert_eq!(per % card_cols(gap, w).max(1), 0);
            assert_eq!(per / card_cols(gap, w).max(1), CARD_ROWS);
        }
    }

    #[test]
    fn sort_keys_round_trip_through_their_labels() {
        let mut labels: Vec<&str> = HistorySortKey::ALL.iter().map(|k| k.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), HistorySortKey::ALL.len());
        for k in HistorySortKey::ALL {
            assert_eq!(
                HistorySortKey::ALL
                    .into_iter()
                    .find(|x| x.label() == k.label()),
                Some(k)
            );
        }
    }

    #[test]
    fn cache_rebuilds_resorts_and_locates_pages() {
        let mut cache = HistoryCache {
            total: 5,
            rows: vec![
                row("a", 10, 100, 5.0, Some(10)),
                row("b", 20, 200, 4.0, Some(20)),
                row("c", 30, 300, 3.0, Some(30)),
                row("d", 40, 400, 2.0, Some(40)),
                row("e", 50, 500, 1.0, Some(50)),
            ],
            trend_key: None,
            trend_buckets: Vec::new(),
        };
        assert_eq!(cache.page_of("a", 2), Some(0));
        assert_eq!(cache.page_of("c", 2), Some(1));
        assert_eq!(cache.page_of("e", 2), Some(2));
        assert_eq!(cache.page_of("missing", 2), None);
        cache.resort(
            HistoryDim::Models,
            HistorySort {
                key: HistorySortKey::Events,
                desc: true,
            },
        );
        assert_eq!(names(&cache.rows), ["e", "d", "c", "b", "a"]);
        assert_eq!(cache.page_of("e", 2), Some(0));
    }

    #[test]
    fn card_chrome_keeps_border_plus_padding_constant() {
        let theme = Theme::resolve(&crate::theme::ThemeConfig::default(), false);
        let (_, b_rest, p_rest) = card_chrome(&theme, false, false);
        let (_, b_hov, p_hov) = card_chrome(&theme, false, true);
        let (_, b_sel, p_sel) = card_chrome(&theme, true, false);
        let total = |b: Thickness, p: Thickness| (b.left + p.left).round();
        assert_eq!(total(b_rest, p_rest), total(b_hov, p_hov));
        assert_eq!(total(b_rest, p_rest), total(b_sel, p_sel));
    }

    #[test]
    fn card_dims_scale_smoothly_with_font_size() {
        let base = Theme::resolve(&crate::theme::ThemeConfig::default(), false);
        let big_cfg = crate::theme::ThemeConfig {
            body_size: Some(15.0),
            ..Default::default()
        };
        let big = Theme::resolve(&big_cfg, false);
        let (bw, bh) = card_dims(&base);
        let (lw, lh) = card_dims(&big);
        assert_eq!((bw, bh), (CARD_W, CARD_H));
        assert!(lw > bw && lh > bh);
        assert!(card_cols_for(&big, 12.0, 1130.0) <= card_cols_for(&base, 12.0, 1130.0));

        // Opaque card fills must stay fully opaque (alpha 255) in both light and dark modes
        // so stacked back cards never bleed through front/fanned faces.
        for light in [false, true] {
            let t = Theme::resolve(&crate::theme::ThemeConfig::default(), light);
            assert!(matches!(
                opaque_card_brush(&t, 2),
                Brush::Solid(c) if c.a == 255
            ));
        }
    }
}
