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
    /// Card page (0-based) — a page is whole rows of cards.
    pub page: usize,
    /// Row key whose spelling stack is fanned open.
    pub expanded: Option<&'a str>,
}

// ------------------------------------------------------------------ rows

/// One card, flattened out of the core view model — nothing here borrows from
/// `HistoryVm`, so a page of cards can own its own copy.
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

// ------------------------------------------------------------- card deck

/// Uniform card footprint — a fixed size is what makes the grid read as a deck
/// and lets the page turn whole rows.
const CARD_W: f64 = 216.0;
const CARD_H: f64 = 288.0;
/// Rows of cards per page. A card grid cannot virtualize in this stack (there
/// is no grid layout for `ItemsRepeater`), so paging bounds what one frame
/// rebuilds.
const CARD_ROWS: usize = 3;
/// Back cards a merged row draws behind its front card, and their step.
const DECK_LAYERS: usize = 2;
const DECK_STEP: f64 = 6.0;
/// The stacked and fanned faces cross-fade in place: both stay mounted in the
/// same fixed cell and only their opacity / scale change, so opening a deck
/// never re-lays out the grid (no position jump) and both directions animate.
const DECK_FADE_MS: u64 = 220;
/// The face that is leaving shrinks to this scale while it fades — enough to
/// read as "the stack opening", not enough to move anything.
const DECK_FACE_SCALE: f64 = 0.94;
/// Spellings the fanned face shows before it points at the detail card.
const FAN_MAX: usize = 4;
/// The deck scrolls inside this viewport, so the detail card below it stays on
/// screen no matter how many rows a page holds.
const CARD_VIEWPORT: f64 = 620.0;
/// Inner margin of every card face.
const CARD_PAD: f64 = 12.0;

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

/// Cards across at `width` DIPs of content. A merged row's cell is a card plus
/// the back-card step, so the column has to fit that — otherwise the deck's
/// right edge gets clipped by the grid.
fn card_cols(gap: f64, width: f64) -> usize {
    let cell = CARD_W + DECK_STEP * DECK_LAYERS as f64;
    fit_cols(width, cell, gap, 5)
}

/// Cards per page — whole rows, so a page never ends mid-row.
fn page_size(gap: f64, width: f64) -> usize {
    card_cols(gap, width).max(1) * CARD_ROWS
}

/// A two-column grid from two already-built views. `keyed_children` also keeps
/// the element type unambiguous — `TextBlock` converts to both `View` and
/// `Element`, so a bare `.into()` inside a children array cannot infer.
fn two_col(left: View, right: View) -> View {
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .keyed_children(keyed(vec![left, right]))
        .into()
}

/// One `label → value` line: label left, value right, both on the card margin.
fn card_line(theme: &Theme, label: String, value: String) -> View {
    let left: View = TextBlock::new()
        .text(label)
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .vertical_alignment(VerticalAlignment::Center)
        .into();
    let right: View = Border::new()
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .content(dtext(theme, value, true))
        .into();
    two_col(left, right)
}

/// Card corner: a big figure over a small caption — cost on the left, share on
/// the right, the rank and suit of a playing card.
fn card_corner(theme: &Theme, figure: String, caption: String, brush: Brush, size: f64) -> View {
    vstack(
        0.0,
        vec![
            TextBlock::new()
                .text(figure)
                .font_size(size)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(brush)
                .into(),
            TextBlock::new()
                .text(caption)
                .font_size(theme.label_size)
                .foreground(theme.subtle)
                .into(),
        ],
    )
}

/// The card face: corners, name + badges, four metric lines, share bar — every
/// block on the same inner margin.
fn card_face(theme: &Theme, r: &Row, sort: HistorySort, selected: bool, tips: bool) -> View {
    let share = r.share(sort.key);
    // Only the face that is showing answers a hover — the other one is mounted
    // but invisible and would otherwise own the tooltip.
    let name = TextBlock::new()
        .text(r.name.clone())
        .font_size(theme.body_size)
        .font_weight(FontWeight::SEMI_BOLD)
        .foreground(if selected { theme.accent } else { theme.text })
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
        badges.push(w::badge(theme, b, w::BadgeTone::Accent));
    }
    if let Some(b) = unpriced_badge(r.unpriced) {
        badges.push(w::badge(theme, b, w::BadgeTone::Warn));
    }
    if !badges.is_empty() {
        head.push(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(6.0)
                .keyed_children(keyed(badges))
                .into(),
        );
    }
    let corners: View = two_col(
        card_corner(
            theme,
            cost_text(r),
            t!("费用").to_string(),
            theme.text,
            theme.title_size,
        ),
        Border::new()
            .grid_column(1)
            .horizontal_alignment(HorizontalAlignment::Right)
            .content(card_corner(
                theme,
                format!("{}%", fmt::trim_f(share, 1)),
                t!("占比").to_string(),
                theme.accent,
                theme.h2_size,
            ))
            .into(),
    );
    // The corner already states the share; the bar only shows its shape.
    let share_bar: View = Border::new()
        .height(4.0)
        .content(ProgressBar::new().value(share).maximum(100.0).minimum(0.0))
        .into();
    vstack(
        8.0,
        vec![
            corners,
            vstack(4.0, head),
            vstack(
                4.0,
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
            share_bar,
        ],
    )
}

/// One card: fixed footprint, click to select. A merged card's click also
/// toggles its stack open.
fn card_view(
    theme: &Theme,
    r: &Row,
    sort: HistorySort,
    selected: bool,
    sender: &LocalSender<Msg>,
    clickable: bool,
    tips: bool,
) -> View {
    let mut card = Border::new()
        .width(CARD_W)
        .height(CARD_H)
        .padding(Thickness::uniform(CARD_PAD))
        .background(theme.card_bg)
        .border_brush(if selected {
            theme.accent
        } else {
            theme.card_border
        })
        .border_thickness(if selected {
            Thickness::uniform(2.0)
        } else {
            theme.card_border_thickness()
        })
        .corner_radius(CornerRadius::uniform(theme.radius));
    if clickable {
        // A deck cell carries its own handler, so its faces stay passive —
        // two handlers on one click toggled the stack twice and closed it again.
        let deck = r.variants > 1;
        let key = r.key.clone();
        let a11y = format!(
            "{}{}",
            tf!("{} · {} 事件", r.name, fmt::tokens_exact(r.events)),
            if selected { t!("（已选中）") } else { "" }
        );
        card = card
            .automation_name(a11y)
            .on_pointer_pressed(sender.callback(move |_: PointerEventInfo| {
                if deck {
                    Msg::HistoryDeck(key.clone())
                } else if selected {
                    Msg::HistorySelect(None)
                } else {
                    Msg::HistorySelect(Some(key.clone()))
                }
            }));
    }
    // `content` returns the finished view, so it has to come last.
    card.content(card_face(theme, r, sort, selected, tips))
        .into()
}

/// A merged card drawn as a deck: the front card with back cards peeking out
/// behind it.
fn deck_view(theme: &Theme, front: View) -> View {
    let mut layers: Vec<View> = Vec::with_capacity(DECK_LAYERS + 1);
    for i in (1..=DECK_LAYERS).rev() {
        let off = DECK_STEP * i as f64;
        layers.push(
            Border::new()
                .width(CARD_W)
                .height(CARD_H)
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Top)
                .margin(Thickness::new(off, off, 0.0, 0.0))
                .background(theme.card_bg)
                .border_brush(theme.card_border)
                .border_thickness(theme.card_border_thickness())
                .corner_radius(CornerRadius::uniform(theme.radius))
                .into(),
        );
    }
    layers.push(
        Border::new()
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top)
            .content(front)
            .into(),
    );
    Grid::new().keyed_children(keyed(layers)).into()
}

/// One spelling on the fanned face: name left, events right, plus the unpriced
/// badge when that spelling never resolved to a price. One line, so four of
/// them fit a card face.
fn variant_mini(theme: &Theme, v: &HistoryVariant, tips: bool) -> View {
    // The spelling needs the width: the unpriced state rides the value as a
    // `⚠` prefix (the detail card still spells the count out).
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
        let tip = if warn {
            format!(
                "{}\n{}",
                v.name,
                tf!("未计价 {}", fmt::tokens_exact(v.unpriced_events))
            )
        } else {
            v.name.clone()
        };
        name.tooltip(tip)
    } else {
        name.into()
    };
    Border::new()
        .padding(Thickness::xy(0.0, 6.0))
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

/// The fanned face of a deck: the row's spellings listed inside the card
/// footprint, with the collapse button in the header. Fixed size on purpose —
/// it swaps places with the stacked face instead of growing the cell.
fn fan_view(
    theme: &Theme,
    r: &Row,
    variants: &[HistoryVariant],
    selected: bool,
    open: bool,
) -> View {
    let mut items: Vec<View> = Vec::with_capacity(FAN_MAX + 2);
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
        Border::new()
            .grid_column(1)
            .vertical_alignment(VerticalAlignment::Center)
            .automation_name(t!("收起写法堆叠"))
            .content(Button::new().content(t!("收起")))
            .into()
    } else {
        Border::new().grid_column(1).into()
    };
    items.push(two_col(
        if open {
            title.tooltip(r.name.clone())
        } else {
            View::from(title)
        },
        collapse,
    ));
    for v in variants.iter().take(FAN_MAX) {
        items.push(variant_mini(theme, v, open));
    }
    if variants.len() > FAN_MAX {
        items.push(subtle_text(
            theme,
            tf!("其余 {} 种写法见详情卡", variants.len() - FAN_MAX),
        ));
    }
    Border::new()
        .width(CARD_W)
        .height(CARD_H)
        .padding(Thickness::uniform(CARD_PAD))
        .background(theme.card_bg)
        .border_brush(if selected {
            theme.accent
        } else {
            theme.card_border
        })
        .border_thickness(if selected {
            Thickness::uniform(2.0)
        } else {
            theme.card_border_thickness()
        })
        .corner_radius(CornerRadius::uniform(theme.radius))
        .content(vstack(8.0, items))
        .into()
}

/// A merged row's cell: both faces stay mounted and cross-fade, so opening or
/// collapsing a deck animates without moving a single neighbour. The stacked
/// face sits on top — while it is invisible its pointer handler still takes the
/// click, which is exactly the toggle the container would send.
fn deck_cell(
    theme: &Theme,
    r: &Row,
    variants: &[HistoryVariant],
    sort: HistorySort,
    selected: bool,
    open: bool,
    sender: &LocalSender<Msg>,
) -> View {
    let key = r.key.clone();
    let a11y = tf!(
        "{} · {} 事件 · {} 种写法",
        r.name,
        fmt::tokens_exact(r.events),
        r.variants
    );
    // Windows' "Animation effects" off → swap without a transition.
    let animate = crate::edge_route::system_animations_enabled();
    let fade = std::time::Duration::from_millis(DECK_FADE_MS);
    let mut fan_layer = Border::new().opacity(if open { 1.0 } else { 0.0 }).scale(
        if open { 1.0 } else { DECK_FACE_SCALE },
        if open { 1.0 } else { DECK_FACE_SCALE },
    );
    let mut deck_layer = Border::new().opacity(if open { 0.0 } else { 1.0 }).scale(
        if open { DECK_FACE_SCALE } else { 1.0 },
        if open { DECK_FACE_SCALE } else { 1.0 },
    );
    if animate {
        fan_layer = fan_layer.opacity_transition(fade).scale_transition(fade);
        deck_layer = deck_layer.opacity_transition(fade).scale_transition(fade);
    }
    // The fanned face goes last so it owns the pointer while it is the visible
    // one — the hidden deck layer must not swallow its button or tooltips.
    let fan_layer: View = fan_layer
        .content(fan_view(theme, r, variants, selected, open))
        .into();
    let deck_layer: View = deck_layer
        .content(deck_view(
            theme,
            card_view(theme, r, sort, selected, sender, false, !open),
        ))
        .into();
    Border::new()
        .width(CARD_W + DECK_STEP * DECK_LAYERS as f64)
        .height(CARD_H + DECK_STEP * DECK_LAYERS as f64)
        .automation_name(a11y)
        .on_pointer_pressed(
            sender.callback(move |_: PointerEventInfo| Msg::HistoryDeck(key.clone())),
        )
        .content(Grid::new().keyed_children(keyed(vec![deck_layer, fan_layer])))
        .into()
}

/// Cards in fixed-width columns, the whole grid centred. Every cell is a deck
/// footprint so single cards and decks share one left/top edge and one gap.
fn card_grid(theme: &Theme, cards: Vec<(String, View)>, cols: usize) -> View {
    let cols = cols.max(1);
    let rows = cards.len().div_ceil(cols);
    let cell_w = CARD_W + DECK_STEP * DECK_LAYERS as f64;
    let cell_h = CARD_H + DECK_STEP * DECK_LAYERS as f64;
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
    Border::new()
        .horizontal_alignment(HorizontalAlignment::Center)
        .content(grid)
        .into()
}

/// Page controls under the deck: previous / next plus the position line.
fn pager(
    theme: &Theme,
    page: usize,
    pages: usize,
    total: usize,
    ctx: &mut ViewContext<Shell>,
) -> View {
    let mut nav: Vec<View> = Vec::new();
    if page > 0 {
        nav.push(
            Button::new()
                .on_click(ctx.callback(move |_| Msg::HistoryPage(page - 1)))
                .content(t!("← 上一页"))
                .into(),
        );
    }
    nav.push(
        TextBlock::new()
            .text(tf!("第 {} / {} 页 · 共 {} 张", page + 1, pages, total))
            .font_size(theme.body_size)
            .foreground(theme.subtle)
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    );
    if page + 1 < pages {
        nav.push(
            Button::new()
                .on_click(ctx.callback(move |_| Msg::HistoryPage(page + 1)))
                .content(t!("下一页 →"))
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
                        on_width.call(w);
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
            .content(head)
            .into(),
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
                .into()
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
            .keyed_children(keyed(title))
            .into(),
        subtle_text(
            theme,
            tf!(
                "首次 {} · 最后活跃日 {} · 活跃 {} 天",
                fmt::day(row.first_ms),
                fmt::day(row.last_ms),
                row.active_days
            ),
        ),
        // The card face carries the headline figures; the six token classes
        // live here, where there is room for them.
        Grid::new()
            .columns([GridLength::STAR, GridLength::STAR])
            .rows([GridLength::Auto; 3])
            .column_spacing(16.0)
            .row_spacing(4.0)
            .keyed_children(
                [
                    ("输入", m.input),
                    ("输出", m.output),
                    ("缓存读", m.cache_read),
                    ("缓存写", m.cache_write),
                    ("推理", m.reasoning),
                    ("未分类", m.unclassified),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (label, v))| {
                    KeyedView::new(
                        i as u64,
                        cell_rc(
                            (i % 2) as i32,
                            (i / 2) as i32,
                            card_line(theme, tr(label).to_string(), sparse(v)),
                        ),
                    )
                }),
            )
            .into(),
    ];
    if hidden_by_filter {
        body.push(subtle_text(theme, t!("选中行不在当前页").to_string()));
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
    // A card grid cannot virtualize here, so the page turns whole rows of cards
    // instead of rendering a whole dimension at once.
    let per_page = page_size(theme.gap, args.width);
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
    // … but the card then has to admit the row is nowhere on screen.
    let selected_hidden = selected
        .as_deref()
        .is_some_and(|key| !shown[start..end].iter().any(|r| r.key == key));

    let current_dim = args.dim;
    let dims = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<Rc<str>>| {
            // An unknown / cleared label keeps the current dimension rather
            // than teleporting the user somewhere else.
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
    let search: View = TextBox::new()
        .text(args.query)
        .placeholder_text(t!("搜索模型或来源名"))
        .on_text_changed(ctx.callback(|v: Rc<str>| Msg::HistoryQuery(v.to_string())))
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
        // Cross rows carry no timestamps, so "最后活跃日" would silently sort
        // by cost — better to not offer it there at all.
        .filter(|k| !(args.dim == HistoryDim::Cross && **k == HistorySortKey::LastUsed))
        .map(|k| {
            KeyedView::new(
                k.label(),
                SelectorBarItem::new()
                    .text(tr(k.label()))
                    .is_selected(args.sort.key == *k),
            )
        })
        .collect();
    let cur_key = args.sort.key;
    let sort_bar: View = SelectorBar::new()
        .on_selected_text_changed(ctx.callback(move |v: Option<Rc<str>>| {
            // An unknown / cleared label keeps the current key.
            let v = v.map(|v| v.to_string()).unwrap_or_default();
            let key = HistorySortKey::ALL
                .into_iter()
                .find(|k| tr(k.label()) == v)
                .unwrap_or(cur_key);
            Msg::HistorySort(key)
        }))
        .keyed_items(sort_items)
        .into();
    // Re-picking the current chip does not fire SelectionChanged, so the
    // direction button is the flip affordance — hence its size and name.
    let sort_group: View = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children([
            sort_bar,
            Button::new()
                .min_width(36.0)
                .min_height(36.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .automation_name(if args.sort.desc {
                    t!("当前降序，点击改为升序").to_string()
                } else {
                    t!("当前升序，点击改为降序").to_string()
                })
                .on_click(ctx.callback(move |_| Msg::HistorySort(cur_key)))
                .content(
                    TextBlock::new()
                        .text(if args.sort.desc { "▾" } else { "▴" })
                        .font_size(theme.body_size),
                )
                .into(),
        ])
        .into();
    let summary: View = TextBlock::new()
        .text(tf!("匹配 {} / {}", matched, total))
        .font_size(theme.label_size)
        .foreground(theme.subtle)
        .text_wrapping(TextWrapping::Wrap)
        .horizontal_alignment(HorizontalAlignment::Right)
        .vertical_alignment(VerticalAlignment::Center)
        .into();
    // Two rows: the sort group used to sit in the first one and pushed the
    // merge switch and the match summary out of a narrow window.
    let controls: View = vstack(
        8.0,
        vec![
            Grid::new()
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
                    Border::new()
                        .grid_column(3)
                        .vertical_alignment(VerticalAlignment::Center)
                        .content(summary)
                        .into(),
                ])
                .into(),
            sort_group,
        ],
    );
    let mut notes: Vec<View> = vec![
        subtle_text(theme, merge_note(merge, vm.merge_on)),
        subtle_text(
            theme,
            t!("把同一模型的不同渠道写法归并成一张卡，例如 4.1Flash 与 4.1flash。").to_string(),
        ),
    ];
    if let Some(blocked) = blocked_note(merge, vm.merge_on) {
        // A state signal, so it earns the warn tone instead of the grey note.
        notes.insert(1, warn_text(theme, blocked));
    }
    blocks.push(w::card(
        theme,
        vstack(8.0, [controls].into_iter().chain(notes).collect()),
    ));

    // ---- card deck: ruler + whole rows of cards + the pager.
    let ruler = history_ruler(ctx, args.ruler);
    let sender = ctx.sender();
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
                        "没有匹配的卡片"
                    },
                ),
            ],
        )
    } else {
        let cards: Vec<(String, View)> = shown[start..end]
            .iter()
            .map(|r| {
                let selected_row = selected.as_deref() == Some(r.key.as_str());
                let view = if r.variants > 1 {
                    // Only the page's rows resolve their spellings — cloning
                    // them for the whole dimension cost ~1000 allocations per
                    // rebuild.
                    let variants: &[HistoryVariant] = match args.dim {
                        HistoryDim::Models => vm
                            .models
                            .iter()
                            .find(|m| m.key == r.key)
                            .map_or(&[], |m| m.variants.as_slice()),
                        HistoryDim::Apps => vm
                            .apps
                            .iter()
                            .find(|a| a.key == r.key)
                            .map_or(&[], |a| a.variants.as_slice()),
                        HistoryDim::Cross => &[],
                    };
                    deck_cell(
                        theme,
                        r,
                        variants,
                        args.sort,
                        selected_row,
                        args.expanded == Some(r.key.as_str()),
                        &sender,
                    )
                } else {
                    card_view(theme, r, args.sort, selected_row, &sender, true, true)
                };
                (r.key.clone(), view)
            })
            .collect();
        vstack(
            12.0,
            vec![
                // The deck scrolls inside a viewport so the detail card stays
                // reachable instead of landing ~900 DIP below the fold.
                ScrollViewer::new()
                    .max_height(CARD_VIEWPORT)
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                    .content(vstack(
                        12.0,
                        vec![
                            ruler,
                            card_grid(theme, cards, card_cols(theme.gap, args.width)),
                        ],
                    ))
                    .into(),
                pager(theme, page, pages, matched, ctx),
            ],
        )
    };
    blocks.push(w::card(theme, body));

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
                t!("点选一张卡查看写法变体、构成分布与每日趋势").to_string(),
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
    fn cards_page_in_whole_rows_and_decks_stack() {
        let gap = 12.0;
        // A column has to fit a deck cell (card + back-card step), not just the
        // card, or the deck's right edge gets clipped. Not measured yet → the
        // widest grid; narrower windows shed columns.
        assert_eq!(card_cols(gap, 0.0), 5);
        assert_eq!(card_cols(gap, 1130.0), 4);
        assert_eq!(card_cols(gap, 900.0), 3);
        assert_eq!(card_cols(gap, 200.0), 1);
        // A page is always whole rows, so it never ends mid-row.
        for w in [0.0, 700.0, 1130.0, 1500.0] {
            let per = page_size(gap, w);
            assert_eq!(per % card_cols(gap, w).max(1), 0);
            assert_eq!(per / card_cols(gap, w).max(1), CARD_ROWS);
        }
    }

    #[test]
    fn sort_keys_round_trip_through_their_labels() {
        // The SelectorBar maps the localized label back to the key, so the
        // labels have to be unique and reversible.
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
}
