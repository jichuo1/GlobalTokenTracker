//! 历史页 — 逐模型 / 逐来源 / 模型×来源 的完整历史统计。
//!
//! 总览只画 TOP N 占比，小占比模型在这里一行不漏；「智能归并」把同一模型的不同
//! 渠道写法（`4.1Flash` / `4.1flash`）折成一行，每种原始写法留在详情卡的变体表
//! 里。所有颜色 / 字号 / 间距走 `Theme`；表格沿用明细页的虚拟化与列方案（窄窗丢
//! 列），但行构建器要发消息，所以这里自带一个能捕获闭包的 `ItemsRepeater` 变体
//! （`pages::virtual_rows` 的 `row` 是函数指针，捕获不了回调）。

use super::*;
use globaltokentracker_core::history::{
    HistoryBreakdown, HistoryCrossRow, HistoryMetrics, HistoryRow, HistoryVariant, HistoryVm,
    MergeReason, MergeStats,
};
use std::sync::Arc;

/// Which dimension the table lists.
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

/// Column + direction. Clicking the active column flips it; a new column
/// starts descending — except the name, which reads better A→Z.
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
    /// The sort a header click on `key` produces.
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

/// Rows the table renders before it stops — a whole dimension can fold into
/// thousands and only the top of a sorted list is ever read.
const HISTORY_ROW_CAP: usize = 500;

/// The table card scrolls inside this cap, so the detail card below it stays on
/// screen no matter how many rows matched.
const HISTORY_TABLE_MAX_HEIGHT: f64 = 440.0;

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
    /// Measured table row width in DIPs (0 = the ruler has not reported yet).
    pub width: f64,
    /// 1-DIP full-width ruler of the table card.
    pub ruler: &'a ElementRef<SwapChainPanel>,
    /// Daily-trend canvas handle of the detail card.
    pub trend: &'a w::TrendHandle,
    /// `config.trend_line` — moving-average overlay on the detail trend.
    pub trend_avg: bool,
}

// ------------------------------------------------------------------ rows

/// One table row, flattened out of the core view model: the virtualized body
/// owns an `Arc<Vec<Row>>` and builds only what scrolled into view, so nothing
/// here borrows from `HistoryVm`.
#[derive(Clone, Debug)]
struct Row {
    key: String,
    name: String,
    /// Second name column (cross rows carry the source here).
    sub: Option<String>,
    /// Every raw spelling this row folds in — searched next to `name`.
    aliases: Vec<String>,
    variants: usize,
    unpriced: u64,
    events: u64,
    tokens: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
    unclassified: u64,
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

fn pct(v: f64, total: f64) -> f64 {
    if total > 0.0 {
        (v / total * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn row_from(r: &HistoryRow, is_app: bool) -> Row {
    let m = &r.metrics;
    let mut aliases: Vec<String> = r.variants.iter().map(|v| v.name.clone()).collect();
    if is_app {
        // The raw adapter id is searchable even though the cell shows the
        // display name.
        aliases.push(r.name.clone());
    }
    Row {
        key: r.key.clone(),
        name: if is_app {
            app_display(&r.name).to_string()
        } else {
            r.name.clone()
        },
        sub: None,
        aliases,
        variants: r.variants.len(),
        unpriced: m.unpriced_events,
        events: m.events,
        tokens: m.headline_tokens(),
        input: m.input,
        output: m.output,
        cache_read: m.cache_read,
        cache_write: m.cache_write,
        reasoning: m.reasoning,
        unclassified: m.unclassified,
        cost_usd: m.cost_usd,
        active_days: r.active_days,
        last_ms: r.last_ms,
        share_cost: 0.0,
        share_tokens: 0.0,
        share_events: 0.0,
    }
}

fn cross_key(r: &HistoryCrossRow) -> String {
    // Model key + source: one selection per (model, source) pair.
    format!("{}\u{1f}{}", r.model_key, r.app)
}

fn cross_row(r: &HistoryCrossRow) -> Row {
    let m = &r.metrics;
    Row {
        key: cross_key(r),
        name: r.model_name.clone(),
        sub: Some(app_display(&r.app).to_string()),
        aliases: vec![r.app.clone()],
        variants: 1,
        unpriced: m.unpriced_events,
        events: m.events,
        tokens: m.headline_tokens(),
        input: m.input,
        output: m.output,
        cache_read: m.cache_read,
        cache_write: m.cache_write,
        reasoning: m.reasoning,
        unclassified: m.unclassified,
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
        HistoryDim::Models => vm.models.iter().map(|r| row_from(r, false)).collect(),
        HistoryDim::Apps => vm.apps.iter().map(|r| row_from(r, true)).collect(),
        HistoryDim::Cross => vm.cross.iter().map(cross_row).collect(),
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
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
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

fn hits(r: &Row, needle: &str) -> bool {
    let hit = |s: &str| s.to_lowercase().contains(needle);
    hit(&r.name) || r.sub.as_deref().is_some_and(hit) || r.aliases.iter().any(|a| hit(a))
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

// ------------------------------------------------------------- column plan

// Logical columns of the model / source table:
// 0 name | 1 events | 2 input | 3 output | 4 cache read | 5 cache write |
// 6 reasoning | 7 unclassified | 8 cost | 9 share | 10 active days | 11 last used.
// Narrower windows shed the sparse token classes first (unclassified, then
// reasoning, then cache write), then the share bar, the day count, the cache
// reads and the timestamp — name, events, output and cost always survive.
const HISTORY_PLANS: [Plan; 7] = [
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (5, Some(84.0)),
        (6, Some(72.0)),
        (7, Some(72.0)),
        (8, Some(88.0)),
        (9, Some(96.0)),
        (10, Some(52.0)),
        (11, Some(84.0)),
    ],
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (5, Some(84.0)),
        (6, Some(72.0)),
        (8, Some(88.0)),
        (9, Some(96.0)),
        (10, Some(52.0)),
        (11, Some(84.0)),
    ],
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (5, Some(84.0)),
        (8, Some(88.0)),
        (9, Some(96.0)),
        (10, Some(52.0)),
        (11, Some(84.0)),
    ],
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (8, Some(88.0)),
        (9, Some(96.0)),
        (10, Some(52.0)),
        (11, Some(84.0)),
    ],
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (8, Some(88.0)),
        (10, Some(52.0)),
        (11, Some(84.0)),
    ],
    &[
        (0, None),
        (1, Some(68.0)),
        (2, Some(84.0)),
        (3, Some(84.0)),
        (4, Some(84.0)),
        (8, Some(88.0)),
        (11, Some(84.0)),
    ],
    &[(0, None), (1, Some(68.0)), (3, Some(84.0)), (8, Some(88.0))],
];

/// High-resolution plan (width >= ~1350 DIP): the numeric columns stop
/// crowding and the name keeps the rest.
pub const HISTORY_PLAN_WIDE: Plan = &[
    (0, None),
    (1, Some(80.0)),
    (2, Some(104.0)),
    (3, Some(104.0)),
    (4, Some(104.0)),
    (5, Some(104.0)),
    (6, Some(88.0)),
    (7, Some(88.0)),
    (8, Some(108.0)),
    (9, Some(120.0)),
    (10, Some(64.0)),
    (11, Some(104.0)),
];

// Logical columns of the cross table:
// 0 model | 1 source | 2 events | 3 tokens | 4 cost | 5 share.
const CROSS_PLANS: [Plan; 3] = [
    &[
        (0, None),
        (1, Some(140.0)),
        (2, Some(76.0)),
        (3, Some(96.0)),
        (4, Some(92.0)),
        (5, Some(96.0)),
    ],
    &[
        (0, None),
        (1, Some(120.0)),
        (2, Some(72.0)),
        (3, Some(88.0)),
        (4, Some(88.0)),
    ],
    &[
        (0, None),
        (1, Some(110.0)),
        (2, Some(68.0)),
        (4, Some(84.0)),
    ],
];

const CROSS_PLAN_WIDE: Plan = &[
    (0, None),
    (1, Some(180.0)),
    (2, Some(96.0)),
    (3, Some(120.0)),
    (4, Some(112.0)),
    (5, Some(120.0)),
];

fn table_layout(theme: &Theme, width: f64) -> (Vec<GridLength>, [Option<i32>; 12]) {
    let k = font_scale(theme);
    let plan = if width >= 1350.0 * k {
        HISTORY_PLAN_WIDE
    } else {
        pick_plan(&HISTORY_PLANS, width, k)
    };
    plan_layout(plan, k)
}

fn cross_layout(theme: &Theme, width: f64) -> (Vec<GridLength>, [Option<i32>; 6]) {
    let k = font_scale(theme);
    let plan = if width >= 1350.0 * k {
        CROSS_PLAN_WIDE
    } else {
        pick_plan(&CROSS_PLANS, width, k)
    };
    plan_layout(plan, k)
}

// ------------------------------------------------------------------ table

/// Header and every row reserve the same 2-DIP marker column, so the selected
/// row's accent edge never shifts its numbers off the header's.
fn marked(cells: View, marker: Option<Brush>) -> View {
    Grid::new()
        .columns([GridLength::Pixel(2.0), GridLength::STAR])
        .children([
            Border::new()
                .grid_column(0)
                .background(marker.unwrap_or(Brush::Solid(Color::argb(0, 0, 0, 0))))
                .into(),
            Border::new().grid_column(1).content(cells),
        ])
}

/// One sortable header cell: label + ▴/▾ on the active column, clickable and
/// named for screen readers. A plain `Border` rather than a `Button` — a
/// button's own padding would push every header off its column.
fn sort_head(
    theme: &Theme,
    label: &str,
    right: bool,
    key: Option<HistorySortKey>,
    sort: HistorySort,
    ctx: &ViewContext<Shell>,
) -> View {
    let active = key.is_some_and(|k| k == sort.key);
    let arrow = match key {
        Some(_) if active && sort.desc => " ▾",
        Some(_) if active => " ▴",
        _ => "",
    };
    // `content` consumes the builder and yields a `View`, so every property
    // (including the click handler) has to be set before it.
    let mut head = Border::new()
        // A null background never hit-tests — the label has to stay clickable.
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)));
    if let Some(k) = key {
        // Only a sortable column announces itself as one: the sparse token
        // columns are not clickable, and "sort by" would promise a click that
        // does nothing.
        head = head
            .automation_name(tf!("按{}排序", label))
            .on_pointer_pressed(ctx.callback(move |_: PointerEventInfo| Msg::HistorySort(k)));
    }
    let label_view: View = dtext(theme, format!("{label}{arrow}"), right)
        .font_size(theme.label_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(if active { theme.accent } else { theme.subtle })
        .into();
    head.content(label_view)
}

fn table_head(
    theme: &Theme,
    width: f64,
    dim: HistoryDim,
    sort: HistorySort,
    ctx: &ViewContext<Shell>,
) -> View {
    // The cross table cannot honour "最后活跃日" — show the indicator on the
    // column the rows are really sorted by.
    let shown = HistorySort {
        key: effective_key(dim, sort.key),
        desc: sort.desc,
    };
    let cells: View = if dim == HistoryDim::Cross {
        let (cols, at) = cross_layout(theme, width);
        let h = |logical: usize, label: &str, right: bool, key: Option<HistorySortKey>| {
            at[logical].map(|col| dcell(col, sort_head(theme, label, right, key, shown, ctx)))
        };
        let cells: Vec<View> = [
            h(0, t!("模型"), false, Some(HistorySortKey::Name)),
            h(1, t!("来源"), false, None),
            h(2, t!("事件"), true, Some(HistorySortKey::Events)),
            h(3, t!("token"), true, Some(HistorySortKey::Tokens)),
            h(4, t!("费用"), true, Some(HistorySortKey::Cost)),
            h(5, t!("占比"), true, None),
        ]
        .into_iter()
        .flatten()
        .collect();
        Grid::new().columns(cols).keyed_children(keyed(cells))
    } else {
        let (cols, at) = table_layout(theme, width);
        let h = |logical: usize, label: &str, right: bool, key: Option<HistorySortKey>| {
            at[logical].map(|col| dcell(col, sort_head(theme, label, right, key, shown, ctx)))
        };
        let cells: Vec<View> = [
            h(0, t!("名称"), false, Some(HistorySortKey::Name)),
            h(1, t!("事件"), true, Some(HistorySortKey::Events)),
            h(2, t!("输入"), true, None),
            h(3, t!("输出"), true, None),
            h(4, t!("缓存读"), true, None),
            h(5, t!("缓存写"), true, None),
            h(6, t!("推理"), true, None),
            h(7, t!("未分类"), true, None),
            h(8, t!("费用"), true, Some(HistorySortKey::Cost)),
            h(9, t!("占比"), true, None),
            h(10, t!("活跃天"), true, None),
            h(11, t!("最后活跃日"), true, Some(HistorySortKey::LastUsed)),
        ]
        .into_iter()
        .flatten()
        .collect();
        Grid::new().columns(cols).keyed_children(keyed(cells))
    };
    Border::new()
        .padding(Thickness::xy(10.0, 6.0))
        .border_brush(theme.divider)
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
        .content(marked(cells, None))
}

/// Name cell: star column so a long model name ellipsizes instead of pushing
/// the badges off the row. The ellipsis costs the full name, so one tooltip
/// carries it back (the row itself carries none — tooltips never nest).
fn name_cell(theme: &Theme, r: &Row, selected: bool) -> View {
    let name: View = TextBlock::new()
        .text(r.name.clone())
        .font_size(theme.body_size)
        .font_weight(if selected {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        })
        .foreground(if selected { theme.accent } else { theme.text })
        .text_trimming(TextTrimming::CharacterEllipsis)
        .vertical_alignment(VerticalAlignment::Center)
        .tooltip(r.name.clone());
    let mut cells: Vec<View> = vec![cell(0, name)];
    if let Some(b) = variant_badge(r.variants) {
        cells.push(cell(1, w::badge(theme, b, w::BadgeTone::Accent)));
    }
    if let Some(b) = unpriced_badge(r.unpriced) {
        cells.push(cell(2, w::badge(theme, b, w::BadgeTone::Warn)));
    }
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
        .column_spacing(6.0)
        .keyed_children(keyed(cells))
}

fn share_text(theme: &Theme, share: f64) -> View {
    dtext(theme, format!("{}%", fmt::trim_f(share, 1)), true)
        .foreground(theme.subtle)
        .into()
}

fn share_cell(theme: &Theme, share: f64) -> View {
    Grid::new()
        .columns([
            GridLength::STAR,
            GridLength::Pixel(50.0 * font_scale(theme)),
        ])
        .column_spacing(6.0)
        .children([
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(ProgressBar::new().value(share).maximum(100.0).minimum(0.0)),
            Border::new()
                .grid_column(1)
                .content(share_text(theme, share)),
        ])
}

#[allow(clippy::too_many_arguments)]
fn row_view(
    theme: &Theme,
    r: &Row,
    zebra: bool,
    width: f64,
    dim: HistoryDim,
    sort: HistorySort,
    selected: bool,
    sender: &LocalSender<Msg>,
) -> View {
    let share = r.share(effective_key(dim, sort.key));
    let cells: View = if dim == HistoryDim::Cross {
        let (cols, at) = cross_layout(theme, width);
        let put = |logical: usize, v: View| at[logical].map(|col| dcell(col, v));
        let cells: Vec<View> = [
            put(0, name_cell(theme, r, selected)),
            put(
                1,
                dtext(theme, r.sub.clone().unwrap_or_default(), false)
                    .tooltip(r.sub.clone().unwrap_or_default()),
            ),
            put(2, dtext(theme, fmt::tokens_exact(r.events), true).into()),
            put(3, dtext(theme, fmt::tokens_exact(r.tokens), true).into()),
            put(4, dtext(theme, cost_text(r), true).into()),
            put(5, share_cell(theme, share)),
        ]
        .into_iter()
        .flatten()
        .collect();
        Grid::new().columns(cols).keyed_children(keyed(cells))
    } else {
        let (cols, at) = table_layout(theme, width);
        let put = |logical: usize, v: View| at[logical].map(|col| dcell(col, v));
        let cells: Vec<View> = [
            put(0, name_cell(theme, r, selected)),
            put(1, dtext(theme, fmt::tokens_exact(r.events), true).into()),
            put(2, dtext(theme, fmt::tokens_exact(r.input), true).into()),
            put(3, dtext(theme, fmt::tokens_exact(r.output), true).into()),
            put(
                4,
                dtext(theme, sparse(r.cache_read), true)
                    .foreground(theme.subtle)
                    .into(),
            ),
            put(
                5,
                dtext(theme, sparse(r.cache_write), true)
                    .foreground(theme.subtle)
                    .into(),
            ),
            put(
                6,
                dtext(theme, sparse(r.reasoning), true)
                    .foreground(theme.subtle)
                    .into(),
            ),
            put(
                7,
                dtext(theme, sparse(r.unclassified), true)
                    .foreground(theme.subtle)
                    .into(),
            ),
            put(8, dtext(theme, cost_text(r), true).into()),
            put(9, share_cell(theme, share)),
            put(10, dtext(theme, r.active_days.to_string(), true).into()),
            put(11, dtext(theme, fmt::day(r.last_ms), true).into()),
        ]
        .into_iter()
        .flatten()
        .collect();
        Grid::new().columns(cols).keyed_children(keyed(cells))
    };
    let mut row = Border::new().padding(Thickness::xy(10.0, 5.0));
    if theme.line_separators {
        row = row
            .border_brush(theme.divider)
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0));
    }
    // A null background never hit-tests: even rows need an explicit
    // transparent brush or the whole row stops being clickable.
    row = row.background(Brush::Solid(if zebra {
        // ~4% gray reads on both light and dark Fluent surfaces.
        Color::argb(10, 128, 128, 128)
    } else {
        Color::argb(0, 0, 0, 0)
    }));
    // Second click on the selected row folds the detail card away.
    let next = if selected { None } else { Some(r.key.clone()) };
    let a11y = tf!("{} · {} 事件", r.name, fmt::tokens_exact(r.events));
    row = row.automation_name(a11y).on_pointer_pressed(
        sender.callback(move |_: PointerEventInfo| Msg::HistorySelect(next.clone())),
    );
    marked(row.content(cells), selected.then_some(theme.accent))
}

/// Virtualized table body. Same shape as `pages::virtual_rows` — index keys, an
/// explicit row width so the star column does not collapse — but the item
/// closure captures the selection / sort / sender it needs to build a row.
fn history_rows(
    theme: &Theme,
    rows: Arc<Vec<Row>>,
    width: f64,
    dim: HistoryDim,
    sort: HistorySort,
    selected: Option<String>,
    sender: LocalSender<Msg>,
) -> View {
    let theme = theme.clone();
    ItemsRepeater::new()
        .virtual_source(VirtualSource::new(
            0,
            rows.len(),
            |i| i as u64,
            move |i| {
                let r = &rows[i];
                let body = row_view(
                    &theme,
                    r,
                    i % 2 == 1,
                    width,
                    dim,
                    sort,
                    selected.as_deref() == Some(r.key.as_str()),
                    &sender,
                );
                if width > 0.0 {
                    Border::new().width(width).content(body)
                } else {
                    body
                }
            },
        ))
        .into()
}

/// 1-DIP full-width ruler inside the table card: its surface metrics report the
/// exact width a row must span (`Msg::SetHistoryWidth`, whole DIPs only, so a
/// resize drag rebuilds only the realized rows).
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
                        let _ = on_width.call(w);
                    }
                }
            });
            Some(Box::new(move || drop(obs)))
        }
    });
    SwapChainPanel::new().element_ref(ruler).height(1.0).into()
}

// ----------------------------------------------------------------- detail

fn metric_cell(theme: &Theme, label: &str, value: Option<f64>, estimated: bool) -> View {
    vstack(
        4.0,
        vec![
            TextBlock::new()
                .text(tr(label))
                .foreground(theme.subtle)
                .font_size(theme.label_size)
                .into(),
            TextBlock::new()
                .text(rate_text(value, estimated))
                .foreground(theme.text)
                .font_size(theme.body_size)
                .font_weight(FontWeight::SEMI_BOLD)
                .into(),
        ],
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
fn variants_table(theme: &Theme, variants: &[HistoryVariant]) -> View {
    let k = font_scale(theme);
    let cols = vec![
        GridLength::STAR,
        GridLength::Pixel(88.0 * k),
        GridLength::Pixel(88.0 * k),
        GridLength::Pixel(160.0 * k),
    ];
    let head = Grid::new().columns(cols.clone()).keyed_children(keyed(vec![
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
            .content(head),
    ];
    for (i, v) in variants.iter().enumerate() {
        let unpriced: View = if v.unpriced_events > 0 {
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Right)
                .content(w::badge(
                    theme,
                    fmt::tokens_exact(v.unpriced_events),
                    w::BadgeTone::Warn,
                ))
        } else {
            dtext(theme, "—".into(), true)
                .foreground(theme.subtle)
                .into()
        };
        let cells: Vec<View> = vec![
            cell(0, dtext(theme, v.name.clone(), false).into()),
            cell(1, dtext(theme, fmt::tokens_exact(v.events), true).into()),
            cell(2, unpriced),
            cell(
                3,
                dtext(
                    theme,
                    v.pricing.clone().unwrap_or_else(|| "—".into()),
                    false,
                )
                .foreground(theme.subtle)
                .into(),
            ),
        ];
        let mut row = Border::new().padding(Thickness::xy(10.0, 5.0));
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
                    .keyed_children(keyed(cells)),
            ),
        );
    }
    vstack(0.0, rows)
}

/// Rows a breakdown lists before the tail folds into one aggregate row — a
/// source dimension can carry every model it ever ran, hundreds of rows.
const BREAKDOWN_ROWS: usize = 8;

/// Composition of a row: a model breaks down by source, a source by model.
/// Ranked by cost; past `BREAKDOWN_ROWS` the rest is summed into one row so the
/// card stays a fixed height no matter how wide the dimension is.
fn breakdown_list(theme: &Theme, items: &[HistoryBreakdown], by_app: bool) -> View {
    let mut ranked: Vec<&HistoryBreakdown> = items.iter().collect();
    ranked.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });
    // The bar is a share of the whole list, so the total spans the tail too.
    let total: f64 = ranked.iter().map(|b| b.tokens as f64).sum();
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
                    .text(name)
                    .font_size(theme.body_size)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
                260.0,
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
        rows.push(bar_row(
            theme,
            TextBlock::new()
                .text(tf!(
                    "其余 {} 项 · {} 事件",
                    tail.len(),
                    fmt::tokens_exact(events)
                ))
                .font_size(theme.body_size)
                .text_trimming(TextTrimming::CharacterEllipsis)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            260.0,
            Some(pct(tokens as f64, total)),
            vec![
                (120.0, side_text(theme, fmt::tokens_exact(tokens))),
                (96.0, side_text(theme, fmt::usd(cost))),
            ],
        ));
    }
    vstack(0.0, rows)
}

/// `hidden_by_filter`: the selected row still resolves, but the search box
/// hides it from the table, so the card has to say which row it belongs to.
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
    let mut title: Vec<View> = vec![
        // The ellipsis eats the long tail of a model id, so the tooltip hands
        // the whole name back (one layer — the card carries no tooltip of its
        // own).
        TextBlock::new()
            .text(title_text.clone())
            .font_size(theme.h2_size)
            .font_weight(FontWeight::SEMI_BOLD)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .vertical_alignment(VerticalAlignment::Center)
            .tooltip(title_text),
    ];
    if let Some(b) = reason_badge(&row.reason) {
        title.push(w::badge(theme, b.to_string(), w::BadgeTone::Accent));
    }
    if let Some(b) = variant_badge(row.variants.len()) {
        title.push(w::badge(theme, b, w::BadgeTone::Muted));
    }
    let mut body: Vec<View> = vec![
        StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .keyed_children(keyed(title)),
        subtle_text(
            theme,
            tf!(
                "首次 {} · 最后活跃日 {} · 活跃 {} 天",
                fmt::day(row.first_ms),
                fmt::day(row.last_ms),
                row.active_days
            ),
        ),
    ];
    if hidden_by_filter {
        body.push(subtle_text(
            theme,
            t!("选中行不在当前显示范围内").to_string(),
        ));
    }
    // ≈ marks timestamp-derived timing; prefill comes from reported TTFT, so
    // it is never estimated.
    let est = m.speed_est_ms > 0;
    let rates: Vec<(&str, Option<f64>, bool)> = vec![
        ("输出", m.output_tps(), est),
        ("输入", m.input_tps(), est),
        ("总吞吐", m.total_tps(), est),
        ("预填", m.prefill_tps(), false),
        ("解码", m.decode_tps(), est),
    ];
    body.push(reflow_grid(
        theme,
        rates
            .into_iter()
            .map(|(label, v, e)| metric_cell(theme, label, v, e))
            .collect(),
        cols,
    ));
    body.push(w::section_header(theme, Symbol::Bullets, t!("写法变体")));
    body.push(variants_table(theme, &row.variants));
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
        body.push(breakdown_list(theme, &row.breakdown, !is_app));
    }
    let buckets = vm.trend_buckets(row);
    if !buckets.is_empty() {
        body.push(w::section_header(theme, Symbol::FourBars, t!("每日趋势")));
        body.push(w::trend_strip(
            theme,
            &buckets,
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
    if vm.peer_events > 0 {
        body.push(subtle_text(
            theme,
            tf!("含对端设备 {} 条", fmt::tokens_exact(vm.peer_events)),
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

    // ---- header: the same range selector the overview / speed pages carry.
    // 「自定义」 is only offered where the calendar / hour dial can edit it —
    // this page renders neither, so the item appears just to show that the
    // current window *is* a custom one; picking it again stays put.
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
        .on_selected_text_changed(ctx.callback(move |v: Option<String>| {
            let v = v.unwrap_or_default();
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
        .collection_slot(SelectorBarSlot::Items, range_items);
    let mut blocks: Vec<View> = vec![header(
        theme,
        t!("历史"),
        vec![
            range,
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

    // ---- KPI strip.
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
            if args.smart_merge {
                fmt::tokens_exact(merge.groups as u64)
            } else {
                fmt::tokens_exact(merge.raw_models as u64)
            },
            if args.smart_merge {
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
    // Six cards in a 4-column reflow leave two holes in the second row at the
    // default window width; 3+3 fills both rows (same as the Speed page).
    blocks.push(reflow_grid(theme, kpis, cols.min(3)));

    // ---- control strip: dimension, search, merge switch, match summary.
    let total = match args.dim {
        HistoryDim::Models => vm.models.len(),
        HistoryDim::Apps => vm.apps.len(),
        HistoryDim::Cross => vm.cross.len(),
    };
    let mut shown = filter_rows(rows_of(args.dim, vm), args.query);
    sort_rows(&mut shown, args.dim, args.sort);
    let matched = shown.len();
    // A whole dimension can fold into thousands of rows; only the top of a
    // sorted list is ever read, so the table stops rendering past the cap.
    let truncated = shown.len() > HISTORY_ROW_CAP;
    if truncated {
        shown.truncate(HISTORY_ROW_CAP);
    }
    // The selection resolves against the whole dimension, not the filtered
    // list: a keystroke that hides the row must not throw the detail card away.
    let selected = args
        .selected
        .filter(|key| match args.dim {
            HistoryDim::Models => vm.models.iter().any(|r| r.key == *key),
            HistoryDim::Apps => vm.apps.iter().any(|r| r.key == *key),
            HistoryDim::Cross => vm.cross.iter().any(|r| cross_key(r) == *key),
        })
        .map(str::to_string);
    // … but the card then has to admit the row is nowhere on screen.
    let selected_hidden = selected
        .as_deref()
        .is_some_and(|key| !shown.iter().any(|r| r.key == key));

    let current_dim = args.dim;
    let dims = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<String>| {
            // An unknown / cleared label keeps the current dimension rather
            // than teleporting the user somewhere else.
            Msg::HistoryDim(
                HistoryDim::ALL
                    .into_iter()
                    .find(|d| Some(tr(d.label())) == v.as_deref())
                    .unwrap_or(current_dim),
            )
        }))
        .collection_slot(
            SelectorBarSlot::Items,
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
    let search: View = TextBox::new()
        .text(args.query.to_string())
        .placeholder_text(t!("搜索模型或来源名"))
        .on_text_changed(ctx.callback(Msg::HistoryQuery))
        .into();
    let merge_group: View = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children([
            TextBlock::new()
                .text(t!("智能归并"))
                .font_size(theme.body_size)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            switch(theme, args.smart_merge, ctx.callback(Msg::SetSmartMerge)),
        ]);
    let summary: View = TextBlock::new()
        .text(tf!("匹配 {} / {}", matched, total))
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .text_wrapping(TextWrapping::Wrap)
        .horizontal_alignment(HorizontalAlignment::Right)
        .vertical_alignment(VerticalAlignment::Center)
        .into();
    let controls: View = Grid::new()
        .columns([
            GridLength::Auto,
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .column_spacing(16.0)
        .children([
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(dims),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(search),
            Border::new()
                .grid_column(2)
                .vertical_alignment(VerticalAlignment::Center)
                .content(merge_group),
            Border::new()
                .grid_column(3)
                .vertical_alignment(VerticalAlignment::Center)
                .content(summary),
        ]);
    let mut notes: Vec<View> = vec![
        subtle_text(theme, merge_note(merge, args.smart_merge)),
        subtle_text(
            theme,
            t!("把同一模型的不同渠道写法归并成一行，例如 4.1Flash 与 4.1flash。").to_string(),
        ),
    ];
    if let Some(blocked) = blocked_note(merge, args.smart_merge) {
        // A state signal, so it earns the warn tone instead of the grey note.
        notes.insert(1, warn_text(theme, blocked));
    }
    blocks.push(w::card(
        theme,
        vstack(8.0, [controls].into_iter().chain(notes).collect()),
    ));

    // ---- table card: ruler + sortable header + virtualized rows.
    let ruler = history_ruler(ctx, args.ruler);
    let body: View = if shown.is_empty() {
        vstack(
            0.0,
            vec![
                ruler,
                w::empty_state(
                    theme,
                    if total == 0 {
                        "这段时间没有事件"
                    } else {
                        "没有匹配的行"
                    },
                ),
            ],
        )
    } else {
        let head = table_head(theme, args.width, args.dim, args.sort, ctx);
        let list = history_rows(
            theme,
            Arc::new(shown),
            args.width,
            args.dim,
            args.sort,
            selected.clone(),
            ctx.sender(),
        );
        let mut body: Vec<View> = vec![ruler, head];
        if truncated {
            body.push(subtle_text(
                theme,
                tf!("仅显示前 {} 行，请用搜索缩小范围", HISTORY_ROW_CAP),
            ));
        }
        body.push(list);
        vstack(0.0, body)
    };
    // The page frame scrolls without a height bound, so an uncapped table would
    // grow to a thousand DIP and push the detail card off screen. Ruler, header
    // and rows all ride the inner scroller: the 1-DIP ruler then measures the
    // real content width (the scrollbar does not squeeze it) and the header
    // keeps lining up with the explicitly sized rows.
    blocks.push(w::card(
        theme,
        ScrollViewer::new()
            .max_height(HISTORY_TABLE_MAX_HEIGHT)
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .content(body),
    ));

    // ---- detail card (or the one-line hint that points at the table).
    let picked = selected.as_deref().and_then(|key| match args.dim {
        HistoryDim::Models => vm.models.iter().find(|r| r.key == key).map(|r| (r, false)),
        HistoryDim::Apps => vm.apps.iter().find(|r| r.key == key).map(|r| (r, true)),
        HistoryDim::Cross => None,
    });
    match picked {
        Some((row, is_app)) => {
            blocks.push(detail_card(
                theme,
                vm,
                row,
                is_app,
                args,
                cols,
                selected_hidden,
                ctx,
            ));
        }
        None if args.dim == HistoryDim::Cross && selected.is_some() => {
            // A cross row has no single-dimension detail to expand.
            blocks.push(w::card(
                theme,
                subtle_text(
                    theme,
                    t!("模型×来源 没有可展开的详情；切到「模型」或「来源」查看写法与趋势。")
                        .to_string(),
                ),
            ));
        }
        None => blocks.push(w::card(
            theme,
            subtle_text(
                theme,
                t!("点选一行查看写法变体、构成分布与每日趋势").to_string(),
            ),
        )),
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, events: u64, tokens: u64, cost: f64, last: Option<i64>) -> Row {
        Row {
            key: name.to_string(),
            name: name.to_string(),
            sub: None,
            aliases: Vec::new(),
            variants: 1,
            unpriced: 0,
            events,
            tokens,
            input: tokens,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
            unclassified: 0,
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
        // The badge strings go through `t!`/`tf!`, so assert on structure
        // rather than wording — the render locale is a process-wide atomic
        // that the i18n test flips while this one runs.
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
        // Wording is localized, so assert on the figures the note must carry.
        let off = merge_note(&stats, false);
        let on = merge_note(&stats, true);
        assert_ne!(off, on);
        assert!(off.contains('3'), "{off}");
        assert!(
            on.contains('3') && on.contains('9') && on.contains('6'),
            "{on}"
        );
        // The blocked clause is its own line, and only while merging is on.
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
        // Nothing to merge and nothing blocked → no figures at all.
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
        // Same column → flip; a new column starts descending…
        assert!(!d.toggle(HistorySortKey::Cost).desc);
        assert!(d.toggle(HistorySortKey::Tokens).desc);
        // … except the name, which reads A→Z first.
        let by_name = d.toggle(HistorySortKey::Name);
        assert_eq!(by_name.key, HistorySortKey::Name);
        assert!(!by_name.desc);
        assert!(by_name.toggle(HistorySortKey::Name).desc);
    }

    #[test]
    fn the_table_sheds_columns_as_the_row_narrows() {
        let kept = |plan: Plan| plan.iter().map(|(l, _)| *l).collect::<Vec<_>>();
        // Not measured yet → the widest plan (the ruler arrives a frame later).
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 0.0, 1.0)).len(), 12);
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 1100.0, 1.0)).len(), 12);
        // Unclassified, then reasoning, then cache write…
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 1000.0, 1.0)).len(), 11);
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 900.0, 1.0)).len(), 10);
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 820.0, 1.0)).len(), 9);
        // … then the share bar, the day count, the cache reads, the timestamp.
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 740.0, 1.0)).len(), 8);
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 660.0, 1.0)).len(), 7);
        // Nothing fits → the narrowest plan, never an empty layout.
        assert_eq!(kept(pick_plan(&HISTORY_PLANS, 200.0, 1.0)), [0, 1, 3, 8]);
        // A larger body font makes the fixed columns wider, so the same width
        // drops more of them.
        assert!(
            kept(pick_plan(&HISTORY_PLANS, 1100.0, 17.0 / 12.0)).len()
                < kept(pick_plan(&HISTORY_PLANS, 1100.0, 1.0)).len()
        );
        // The cross table keeps model + source in every plan.
        for w in [0.0, 400.0, 700.0, 1500.0] {
            let plan = pick_plan(&CROSS_PLANS, w, 1.0);
            assert!(plan.iter().any(|(l, _)| *l == 0));
            assert!(plan.iter().any(|(l, _)| *l == 1));
        }
    }
}
