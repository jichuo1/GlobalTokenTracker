//! Widget registry — each dashboard block is an addressable widget with an id,
//! title and icon. `UiConfig` orders/hides them; pages render them via `render`.
//! Adding a widget = one registry entry + one match arm.

use crate::gpu_slide::{MAX_SLIDE, Slide};
use crate::i18n::tr;
use crate::theme::Theme;
use crate::{Msg, Shell, t, tf};
use globaltokentracker_core::viewmodel::fmt;
use std::cell::Cell;
use std::rc::Rc;
use windows_canvas::Invalidator;
use windows_reactor::*;

/// (id, title, icon) — stable ids persisted in ui.json.
pub const OVERVIEW_WIDGETS: &[(&str, &str, Symbol)] = &[
    ("stats", "统计卡", Symbol::Calculator),
    ("trend", "近 30 天趋势", Symbol::FourBars),
    ("heat", "活跃热力图", Symbol::Calendar),
    ("share", "占比分布", Symbol::AllApps),
    ("speed", "速度统计", Symbol::Go),
    ("apps", "本周 · 按工具", Symbol::List),
    ("devices", "按设备", Symbol::Remote),
    ("quotas", "订阅配额", Symbol::Clock),
    ("unpriced", "未计价提示", Symbol::Important),
];

pub fn widget_title(id: &str) -> &'static str {
    OVERVIEW_WIDGETS
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, t, _)| tr(t))
        .unwrap_or(tr("部件"))
}

pub fn widget_icon(id: &str) -> Symbol {
    OVERVIEW_WIDGETS
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, _, s)| *s)
        .unwrap_or(Symbol::Placeholder)
}

pub fn registry_ids() -> Vec<&'static str> {
    OVERVIEW_WIDGETS.iter().map(|(id, _, _)| *id).collect()
}

// ------------------------------------------------------------------ slide

/// Wrap each top-level page block so it can be moved on its own. The wrapper
/// is always a `Grid` (rest and flight alike) so nothing remounts when a
/// flight starts or ends — canvas swapchains would flash.
///
/// The motion itself is compositor-driven (`gpu_slide`): the first
/// `MAX_SLIDE` wrappers of a page are bound to `LayerHost`s whose Visuals get
/// key-frame animations when that page enters. Layout is never touched.
pub fn slide_children(children: Vec<View>, slide: &Slide) -> Vec<View> {
    children
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let mut wrap = Grid::new();
            if i < MAX_SLIDE {
                wrap = wrap.element_ref(&slide.hosts[i].r);
            }
            wrap.keyed_children([KeyedView::new("c", v)]).into()
        })
        .collect()
}

/// Card chrome: border + background + optional accent edge. All skin values
/// come from `theme` — a skin swap restyles every card at once.
pub fn card(theme: &Theme, content: View) -> View {
    // Measure the body through a Grid so the card always fills its column: a
    // single child that reports content width (an Expander, a lone button)
    // otherwise shrank the whole card to a sliver — the quota groups rendered
    // ~240 DIP wide inside a 1030 DIP page.
    let content: View = Grid::new().children([content]).into();
    let base = theme
        .page_bg
        .unwrap_or(Brush::Theme(ThemeBrush::SolidBackground));
    let bg_base: View = Border::new()
        .background(base)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .into();
    let bg_layer: View = Border::new()
        .background(theme.card_bg)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .into();
    if theme.accent_edge {
        Grid::new()
            .children([
                bg_base,
                bg_layer,
                Border::new()
                    .border_brush(theme.card_border)
                    .border_thickness(Thickness::uniform(1.0))
                    .corner_radius(CornerRadius::uniform(theme.radius))
                    .content(
                        Grid::new()
                            .columns([GridLength::Auto, GridLength::STAR])
                            .children([
                                Border::new()
                                    .grid_column(0)
                                    .width(3.0)
                                    .background(theme.accent)
                                    .corner_radius(CornerRadius::new(
                                        (theme.radius - 1.0).max(0.0),
                                        0.0,
                                        (theme.radius - 1.0).max(0.0),
                                        0.0,
                                    ))
                                    .into(),
                                Border::new()
                                    .grid_column(1)
                                    .padding(Thickness::uniform(theme.pad))
                                    .content(content)
                                    .into(),
                            ]),
                    )
                    .into(),
            ])
            .into()
    } else {
        Grid::new()
            .children([
                bg_base,
                bg_layer,
                Border::new()
                    .border_brush(theme.card_border)
                    .border_thickness(theme.card_border_thickness())
                    .corner_radius(CornerRadius::uniform(theme.radius))
                    .padding(Thickness::uniform(theme.pad))
                    .content(content)
                    .into(),
            ])
            .into()
    }
}

/// Icon + title + hairline rule — the line is the visual divider the design
/// asks for; it stretches to fill remaining width.
pub fn section_header(theme: &Theme, icon: Symbol, title: &str) -> View {
    // The rule takes whatever the icon + title leave (a fixed-width rule ran
    // past narrow cards and stopped short in wide ones).
    Grid::new()
        .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
        .column_spacing(8.0)
        .children([
            Border::new()
                .grid_column(0)
                .vertical_alignment(VerticalAlignment::Center)
                .content(SymbolIcon::new().symbol(icon))
                .into(),
            Border::new()
                .grid_column(1)
                .content(
                    TextBlock::new()
                        .text(title)
                        .font_size(theme.h2_size)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into(),
            Border::new()
                .grid_column(2)
                .height(1.0)
                .background(theme.divider)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        ])
        .into()
}

/// A titled group: its header and cards in one block, the header 8 DIP above
/// its first card. Pushed as separate top-level blocks the header floated
/// halfway between two sections (the page gap sat above and below it), so
/// "which card does this title belong to" was a guess on Settings and Devices.
pub fn section(theme: &Theme, icon: Symbol, title: &str, cards: Vec<View>) -> View {
    section_with(theme, icon, title, Vec::new(), cards)
}

/// A [`section`] whose header row ends with its own controls (Devices' find
/// button), so the action stays glued to the title instead of becoming a
/// separate block the page gap pushes away.
pub fn section_with(
    theme: &Theme,
    icon: Symbol,
    title: &str,
    actions: Vec<View>,
    cards: Vec<View>,
) -> View {
    let head = if actions.is_empty() {
        section_header(theme, icon, title)
    } else {
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(12.0)
            .children([
                Border::new()
                    .grid_column(0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(section_header(theme, icon, title))
                    .into(),
                Border::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(8.0)
                            .keyed_children(crate::pages::keyed(actions)),
                    )
                    .into(),
            ])
            .into()
    };
    let mut children: Vec<View> = vec![head];
    children.extend(cards);
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(8.0)
        .keyed_children(crate::pages::keyed(children))
        .into()
}

/// Shared chrome for the in-page floating panels (filter pickers on the data
/// pages; the scheduling menus are native MenuFlyouts). Placement stays with the caller —
/// this owns everything that must look identical: an opaque page base under the
/// translucent card tint (page content must not bleed through the panel), one
/// border weight, one radius, one padding, and a title row whose close action is
/// pinned right. A short fade covers removal, since window positioning is
/// layout-owned and cannot animate on entry.
pub fn overlay_panel(theme: &Theme, title: &str, close: View, body: View) -> View {
    let base = theme
        .page_bg
        .unwrap_or(Brush::Theme(ThemeBrush::SolidBackground));
    let base_layer: View = Border::new()
        .background(base)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .into();
    let tint: View = Border::new()
        .background(theme.card_bg)
        .corner_radius(CornerRadius::uniform(theme.radius))
        .into();
    let frame: View = Border::new()
        .border_brush(theme.card_border)
        .border_thickness(Thickness::uniform(1.0))
        .corner_radius(CornerRadius::uniform(theme.radius))
        .padding(Thickness::uniform(theme.pad))
        .content(
            StackPanel::new().spacing(10.0).children((
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .column_spacing(12.0)
                    .children((
                        TextBlock::new()
                            .text(title)
                            .font_size(theme.h2_size + 2.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .text_wrapping(TextWrapping::Wrap)
                            .vertical_alignment(VerticalAlignment::Center),
                        Border::new()
                            .grid_column(1)
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(close),
                    )),
                body,
            )),
        )
        .into();
    Grid::new().children([base_layer, tint, frame]).into()
}

/// Centered "nothing here" placeholder. `loading` already centers its ring and
/// caption, so an empty list used to read as a stray text line floating at the
/// top-left of the page while every other state was centered.
pub fn empty_state(theme: &Theme, text: &str) -> View {
    // Every call site sits inside a card, which already pads 16 — the old
    // 24 on top of that made an empty list read as a 40 DIP hole.
    Border::new()
        .padding(Thickness::xy(0.0, 8.0))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(8.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .children((
                    SymbolIcon::new().symbol(Symbol::List),
                    TextBlock::new()
                        .text(tr(text))
                        .font_size(theme.body_size)
                        .foreground(theme.subtle)
                        .text_wrapping(TextWrapping::Wrap)
                        .horizontal_alignment(HorizontalAlignment::Center),
                )),
        )
        .into()
}

/// Emphasis tones — used sparingly: only state signals earn color.
#[derive(Clone, Copy)]
pub enum BadgeTone {
    Accent,
    Warn,
    Danger,
    Muted,
}

/// Outline-style pill: 1px tone border, tinted text, transparent fill.
/// Compact and readable in both light/dark skins.
pub fn badge(theme: &Theme, text: String, tone: BadgeTone) -> View {
    let brush = match tone {
        BadgeTone::Accent => theme.accent,
        BadgeTone::Warn => theme.warn,
        BadgeTone::Danger => theme.danger,
        BadgeTone::Muted => theme.subtle,
    };
    Border::new()
        .corner_radius(CornerRadius::uniform(10.0))
        .border_brush(brush)
        .border_thickness(Thickness::uniform(1.0))
        .padding(Thickness::xy(7.0, 1.0))
        // Never stretches: inside a horizontal StackPanel or a Grid cell the
        // default Stretch pulled the pill to the full row height, which turned
        // the capsule into a tall rounded box next to 20 DIP text.
        .vertical_alignment(VerticalAlignment::Center)
        .content(
            TextBlock::new()
                .text(text)
                .font_size(theme.label_size)
                .foreground(brush),
        )
        .into()
}

/// A single stat tile: icon + label + big number + sub-line.
/// `emph` paints the value in accent and `tag` pins a pill next to the label —
/// reserve both for the metric that carries the page (today's estimated cost).
pub fn stat_card(
    theme: &Theme,
    icon: Symbol,
    label: &str,
    value: String,
    sub: String,
    emph: bool,
    tag: Option<(&str, BadgeTone)>,
) -> View {
    let mut label_children: Vec<View> = vec![
        SymbolIcon::new().symbol(icon).into(),
        TextBlock::new()
            .text(label)
            .font_size(theme.label_size)
            .foreground(theme.subtle)
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    ];
    if let Some((t, tone)) = tag {
        label_children.push(badge(theme, t.to_string(), tone));
    }
    // Follows the title tier (26 at the default 12pt body) so the numbers keep
    // their weight against the label when 界面字号 changes.
    let mut value_tb = TextBlock::new()
        .text(value)
        .font_size(theme.title_size + 4.0)
        .font_weight(FontWeight::SEMI_BOLD);
    if emph {
        value_tb = value_tb.foreground(theme.accent);
    }
    card(
        theme,
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(4.0)
            .children((
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(6.0)
                    .keyed_children(crate::pages::keyed(label_children)),
                value_tb,
                TextBlock::new()
                    .text(sub)
                    .font_size(theme.label_size)
                    .foreground(theme.accent_soft),
            ))
            .into(),
    )
}

/// Shared trend-hover state: pointer callbacks write `hover` via a Msg round
/// trip; the D2D draw closure reads it every invalidated frame. `width`/`count`
/// are written by the draw pass so hover math uses the real surface size.
/// `tip` is the delayed-tooltip index — armed by `TrendTip` after the pointer
/// has dwelled on one bar (~450ms), cleared on move/leave.
#[derive(Default)]
pub struct TrendShared {
    pub hover: Cell<Option<usize>>,
    pub tip: Cell<Option<usize>>,
    /// Bar the dwell timer is armed for — moving bars rearms it.
    pub pending: Cell<Option<usize>>,
    pub width: Cell<f32>,
    pub count: Cell<usize>,
}

/// Owned by `Shell`; cloned handles flow into the widget each render.
#[derive(Clone)]
pub struct TrendHandle {
    pub shared: Rc<TrendShared>,
    pub inv: Invalidator,
}

impl Default for TrendHandle {
    fn default() -> Self {
        Self {
            shared: Rc::new(TrendShared::default()),
            inv: Invalidator::new(),
        }
    }
}

/// Per-donut hover state — pointer callbacks write it via a Msg round trip,
/// the draw pass reads it every invalidated frame.
#[derive(Default)]
pub struct DonutShared {
    pub hover: Cell<Option<usize>>,
}

/// Owned by `Shell`; one per share-grid column, cloned into each render.
#[derive(Clone)]
pub struct DonutHandle {
    pub shared: Rc<DonutShared>,
    pub inv: Invalidator,
}

impl Default for DonutHandle {
    fn default() -> Self {
        Self {
            shared: Rc::new(DonutShared::default()),
            inv: Invalidator::new(),
        }
    }
}

/// Virtual animation and interaction state for the 24-hour clock dial selector.
#[derive(Default)]
pub struct ClockDialShared {
    pub hover_hour: Cell<Option<i8>>,
    /// Current interpolated hour angles for the start and end hands (0.0..24.0).
    pub cur_start_hour: Cell<f32>,
    pub cur_end_hour: Cell<f32>,
    pub target_start_hour: Cell<f32>,
    pub target_end_hour: Cell<f32>,
    pub anim_from_start: Cell<f32>,
    pub anim_from_end: Cell<f32>,
    pub anim_start_time: Cell<Option<std::time::Instant>>,
    pub animating: Cell<bool>,
    pub initialized: Cell<bool>,
    pub virtual_anchor: Cell<Option<i8>>,
}

/// Owned by `Shell`; cloned handle flows into the custom-range clock dial each render.
#[derive(Clone)]
pub struct ClockDialHandle {
    pub shared: Rc<ClockDialShared>,
    pub inv: Invalidator,
}

impl Default for ClockDialHandle {
    fn default() -> Self {
        Self {
            shared: Rc::new(ClockDialShared::default()),
            inv: Invalidator::new(),
        }
    }
}

impl ClockDialHandle {
    /// Synchronize state from external model (e.g. range / anchor change).
    pub fn sync(&self, span: Option<(i8, i8)>, anchor: Option<i8>) {
        let (s, e) = match span {
            Some((a, b)) => (a as f32, b as f32),
            None => (0.0, 0.0),
        };
        if !self.shared.initialized.get() {
            self.shared.cur_start_hour.set(s);
            self.shared.cur_end_hour.set(e);
            self.shared.target_start_hour.set(s);
            self.shared.target_end_hour.set(e);
            self.shared.virtual_anchor.set(anchor);
            self.shared.initialized.set(true);
            return;
        }
        let cur_s_tgt = self.shared.target_start_hour.get();
        let cur_e_tgt = self.shared.target_end_hour.get();
        let cur_anc = self.shared.virtual_anchor.get();
        if (cur_s_tgt - s).abs() > 0.05 || (cur_e_tgt - e).abs() > 0.05 || cur_anc != anchor {
            self.shared.virtual_anchor.set(anchor);
            self.shared
                .anim_from_start
                .set(self.shared.cur_start_hour.get());
            self.shared
                .anim_from_end
                .set(self.shared.cur_end_hour.get());
            self.shared.target_start_hour.set(s);
            self.shared.target_end_hour.set(e);
            self.shared
                .anim_start_time
                .set(Some(std::time::Instant::now()));
            self.shared.animating.set(true);
            self.inv.invalidate();
        }
    }

    /// User clicked an hour: update virtual state immediately and kick off rotation animation.
    pub fn pick_optimistic(&self, h: i8, live_until: i8) {
        if h > live_until {
            return;
        }
        let now = std::time::Instant::now();
        match self.shared.virtual_anchor.get() {
            None => {
                // First click: anchor at h!
                self.shared.virtual_anchor.set(Some(h));
                self.shared
                    .anim_from_start
                    .set(self.shared.cur_start_hour.get());
                self.shared
                    .anim_from_end
                    .set(self.shared.cur_end_hour.get());
                self.shared.target_start_hour.set(h as f32);
                self.shared.target_end_hour.set(h as f32);
                self.shared.anim_start_time.set(Some(now));
                self.shared.animating.set(true);
                self.inv.invalidate();
            }
            Some(first) => {
                // Second click: span resolved!
                self.shared.virtual_anchor.set(None);
                let (start, end) = (first.min(h), first.max(h));
                self.shared
                    .anim_from_start
                    .set(self.shared.cur_start_hour.get());
                self.shared
                    .anim_from_end
                    .set(self.shared.cur_end_hour.get());
                self.shared.target_start_hour.set(start as f32);
                self.shared.target_end_hour.set(end as f32);
                self.shared.anim_start_time.set(Some(now));
                self.shared.animating.set(true);
                self.inv.invalidate();
            }
        }
    }

    /// Reset to full day.
    pub fn reset_full_day(&self) {
        self.shared.virtual_anchor.set(None);
        self.shared
            .anim_from_start
            .set(self.shared.cur_start_hour.get());
        self.shared
            .anim_from_end
            .set(self.shared.cur_end_hour.get());
        self.shared.target_start_hour.set(0.0);
        self.shared.target_end_hour.set(23.0);
        self.shared
            .anim_start_time
            .set(Some(std::time::Instant::now()));
        self.shared.animating.set(true);
        self.inv.invalidate();
    }
}

/// Canvas height for the trend chart: adapts to width tiers so wide/high-resolution
/// windows don't collapse into an overly flat, thin strip.
pub fn trend_height(cols: usize) -> f64 {
    if cols >= 6 {
        220.0
    } else if cols >= 5 {
        190.0
    } else {
        160.0
    }
}

/// 30-day token trend — Direct2D demand canvas: rounded bars (today at full
/// alpha, history softened), faint mid gridline + hairline baseline, sparse
/// date ticks and a max label drawn by DirectWrite — `theme.font_family` is
/// honored here (the one place family config takes effect on 0.100.0).
/// Pointer hover lifts the bar to full alpha and prints its date·tokens;
/// dwelling ~450ms opens a tooltip card with events/cost/top-3 models.
///
/// `defer`: not this chart's turn to mount yet — see `defer_slot`.
pub fn trend_strip(
    theme: &Theme,
    daily: &[globaltokentracker_core::viewmodel::TrendBucket],
    trend: &TrendHandle,
    avg: bool,
    defer: bool,
    cols: usize,
    ctx: &mut ViewContext<Shell>,
) -> View {
    // The average is taken over everything received, before the last-60
    // truncation, so the first drawn points carry their true history.
    let avg_all = if avg {
        crate::trend::moving_average(daily)
    } else {
        Vec::new()
    };
    let hourly = crate::trend::is_hourly(daily);
    let avg_line: Vec<f64> = avg_all.iter().rev().take(60).rev().copied().collect();
    let days: Vec<globaltokentracker_core::viewmodel::TrendBucket> =
        daily.iter().rev().take(60).rev().cloned().collect();
    let accent = theme.accent_cf;
    let subtle = theme.subtle_cf;
    let divider = theme.divider_cf;
    let card_bg = theme.card_cf;
    let family = theme.font_family.clone();
    let label_pt = theme.label_size as f32;
    // Orange (palette slot 1) contrasts with the accent bars on both themes;
    // if the user picked an orange-ish accent, fall back to the green slot.
    let avg_color = {
        let (r, g, b) = SLICE_PALETTE[1];
        let c = windows_canvas::ColorF::from_rgb8(r, g, b);
        let d = (c.r - accent.r).abs() + (c.g - accent.g).abs() + (c.b - accent.b).abs();
        if d < 0.45 {
            let (r, g, b) = SLICE_PALETTE[0];
            windows_canvas::ColorF::from_rgb8(r, g, b)
        } else {
            c
        }
    };
    let shared = trend.shared.clone();
    Border::new()
        .height(trend_height(cols))
        // Null Background = XAML skips hit-testing entirely; Transparent keeps
        // the canvas invisible yet receives PointerMoved/Exited.
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .on_pointer_moved(ctx.callback(|e: PointerEventInfo| Msg::TrendHover(e.x)))
        .on_pointer_exited(ctx.callback(|_| Msg::TrendLeave))
        .content(defer_slot(
            defer,
            crate::gpu_device::shared_canvas(&trend.inv, move |ctx| {
                use windows_canvas::{ColorF, Rect, Vector2};
                use windows_text::{TextAlignment, TextFormat};
                // Clear before the early return — an empty `days` must still wipe
                // the previous frame, otherwise stale bars linger after filters.
                // Painted with the card fill: swapchain transparency blends onto
                // the page below, not the card, so TRANSPARENT showed as a dark box.
                ctx.clear(card_bg);
                let (w, h) = (ctx.width, ctx.height);
                if w < 16.0 || h < 24.0 || days.is_empty() {
                    return Ok(());
                }

                let tf = TextFormat::new(&family, label_pt);
                let tf_r = tf.clone().with_alignment(TextAlignment::Trailing);
                let ink = ctx.create_solid_brush(subtle)?;
                let line = ctx.create_solid_brush(divider)?;

                // Layout: top label strip, plot area, bottom ticks. The strips
                // are 18 / 16px at the default 11pt label and grow with the
                // font — fixed heights clipped the date ticks at larger sizes.
                let top = (label_pt * 1.65).max(18.0).ceil();
                let strip = (label_pt * 1.5).max(16.0).ceil();
                let bottom = h - strip;
                let plot_h = (bottom - top).max(1.0);
                let bar_max = days.iter().map(|d| d.tokens).max().unwrap_or(1).max(1) as f32;
                // The average cannot exceed the bars' max, but keep scaling robust.
                let max = avg_line.iter().fold(bar_max, |m, v| m.max(*v as f32));

                // Max label (top-left) + faint mid gridline.
                let max_text = fmt::tokens_exact(max as u64);
                ctx.draw_text(&max_text, &tf, &Rect::new(0.0, 0.0, 160.0, top), &ink);
                let mid_y = (top + plot_h * 0.5).floor() + 0.5;
                let base_y = bottom.floor() + 0.5;
                ctx.draw_line(Vector2::new(0.0, mid_y), Vector2::new(w, mid_y), &line, 1.0);
                ctx.draw_line(
                    Vector2::new(0.0, base_y),
                    Vector2::new(w, base_y),
                    &line,
                    1.0,
                );

                let n = days.len() as f32;
                let slot = w / n;
                // In wide / high-resolution displays or with few buckets (e.g. hourly or 7-day),
                // let bars stretch wider so they don't look like thin toothpicks on a wide card.
                let max_bar = if w >= 2000.0 {
                    44.0
                } else if w >= 1400.0 {
                    32.0
                } else {
                    20.0
                };
                let bar_w = (slot * 0.58).clamp(3.0, max_bar);
                let corner = (bar_w * 0.12).clamp(2.0, 4.0);
                let last = days.len() - 1;
                let hover = shared.hover.get().filter(|&i| i <= last);
                // GTT_TIPTEST=<idx> forces the tooltip in test builds — injected
                // pointer input never reaches WinUI3's content island, so this is
                // the screenshot-verifiable path for the popup itself.
                let tip = shared
                    .tip
                    .get()
                    .or_else(|| {
                        std::env::var("GTT_TIPTEST")
                            .ok()
                            .and_then(|v| v.parse::<usize>().ok())
                    })
                    .filter(|&i| i <= last);
                shared.width.set(w);
                shared.count.set(days.len());
                for (i, d) in days.iter().enumerate() {
                    let bh = ((d.tokens as f32) / max * plot_h).max(if d.tokens > 0 {
                        3.0
                    } else {
                        1.5
                    });
                    let x = (slot * i as f32 + (slot - bar_w) * 0.5).round();
                    let y_top = (bottom - bh).round();
                    let y_bot = bottom.round();
                    let lit = i == last || hover == Some(i);
                    let brush = ctx.create_solid_brush(ColorF::new(
                        accent.r,
                        accent.g,
                        accent.b,
                        accent.a * if lit { 1.0 } else { 0.45 },
                    ))?;
                    let bar = windows_canvas::RoundedRect::new(
                        Rect::new(x, y_top, x + bar_w, y_bot),
                        corner,
                        corner,
                    );
                    ctx.fill_rounded_rect(&bar, &brush);
                    if hover == Some(i) {
                        let hover_inset = windows_canvas::RoundedRect::new(
                            Rect::new(x + 0.5, y_top + 0.5, x + bar_w - 0.5, y_bot - 0.5),
                            (corner - 0.5).max(1.0),
                            (corner - 0.5).max(1.0),
                        );
                        ctx.draw_rounded_rect(&hover_inset, &ink, 1.0);
                        // Hover detail top-right: "MM-DD · 1,234 tok".
                        ctx.draw_text(
                            &tf!(
                                "{} · {} tok",
                                d.date.get(5..10).unwrap_or(&d.date),
                                fmt::tokens_exact(d.tokens)
                            ),
                            &tf_r,
                            &Rect::new(w - 220.0, 0.0, w, top),
                            &ink,
                        );
                    }
                }

                // Moving-average overlay: same scale as the bars, through bar centres.
                if avg_line.len() == days.len() {
                    let pt = |i: usize| {
                        Vector2::new(
                            slot * i as f32 + slot * 0.5,
                            bottom - (avg_line[i] as f32 / max * plot_h),
                        )
                    };
                    let brush = ctx.create_solid_brush(avg_color)?;
                    if days.len() > 1 {
                        let mut path =
                            windows_canvas::PathBuilder::new(ctx.device())?.begin_hollow(pt(0));
                        for i in 1..days.len() {
                            path = path.line_to(pt(i));
                        }
                        let path = path.end_open().build()?;
                        let style = ctx.device().create_stroke_style(
                            &windows_canvas::StrokeStyleBuilder::new()
                                .start_cap(windows_canvas::CapStyle::Round)
                                .end_cap(windows_canvas::CapStyle::Round)
                                .line_join(windows_canvas::LineJoin::Round),
                        )?;
                        let stroke_w = if w >= 1400.0 { 2.5 } else { 2.0 };
                        ctx.draw_path_styled(&path, &brush, stroke_w, &style);
                    }
                    if days.len() <= 31 {
                        let pt_r = if w >= 1400.0 { 3.5 } else { 3.0 };
                        for i in 0..days.len() {
                            ctx.fill_ellipse(
                                &windows_canvas::Ellipse::new(pt(i), pt_r, pt_r),
                                &brush,
                            );
                        }
                    }
                    // Legend after the max label — measure the real inked
                    // bounds (left + width) instead of estimating per-glyph.
                    let max_metrics =
                        windows_text::TextLayout::new(&max_text, &tf, 160.0, top).metrics();
                    let max_end = max_metrics.left + max_metrics.width;
                    let legend_label = t!("移动平均");
                    let legend_w = windows_text::TextLayout::new(legend_label, &tf, 200.0, top)
                        .metrics()
                        .width
                        + 20.0;
                    let lx = (max_end + 16.0)
                        .min((w - 220.0 - legend_w).max(max_end + 4.0))
                        .round();
                    let ly = (top * 0.5).round();
                    ctx.draw_line(
                        Vector2::new(lx, ly),
                        Vector2::new(lx + 14.0, ly),
                        &brush,
                        2.0,
                    );
                    ctx.draw_text(
                        legend_label,
                        &tf,
                        &Rect::new(lx + 20.0, 0.0, lx + 20.0 + legend_w, top),
                        &ink,
                    );
                }

                // Delayed tooltip card — drawn last so it floats above the plot.
                if let Some(i) = tip {
                    let d = &days[i];
                    let day_label = if d.date.len() > 10 {
                        d.date.clone()
                    } else {
                        d.date.get(5..10).unwrap_or(&d.date).to_string()
                    };
                    let mut lines: Vec<String> = vec![
                        tf!(
                            "{} tok · {}",
                            fmt::tokens_exact(d.tokens),
                            fmt::usd(d.cost_usd)
                        ),
                        tf!("{} 事件", fmt::tokens_exact(d.events)),
                    ];
                    if let Some(a) = avg_line.get(i) {
                        lines.push(if hourly {
                            tf!("7 小时移动平均 {} tok", fmt::tokens_exact(*a as u64))
                        } else {
                            tf!("7 日移动平均 {} tok", fmt::tokens_exact(*a as u64))
                        });
                    }
                    for (m, t) in &d.top {
                        lines.push(format!(
                            "{}  {}",
                            if m.chars().count() > 20 {
                                tf!("{}…", m.chars().take(19).collect::<String>())
                            } else {
                                m.clone()
                            },
                            fmt::tokens_exact(*t)
                        ));
                    }
                    let line_h = label_pt + 4.0;
                    let pw = 216.0f32;
                    let ph = 26.0 + lines.len() as f32 * line_h + 10.0;
                    let px = (slot * i as f32 + slot * 0.5 - pw * 0.5)
                        .clamp(4.0, (w - pw - 4.0).max(4.0))
                        .round();
                    let py = (top + 2.0).round();
                    let panel = windows_canvas::RoundedRect::new(
                        Rect::new(px, py, px + pw, py + ph),
                        7.0,
                        7.0,
                    );
                    let frame_panel = windows_canvas::RoundedRect::new(
                        Rect::new(px + 0.5, py + 0.5, px + pw - 0.5, py + ph - 0.5),
                        6.5,
                        6.5,
                    );
                    // Near-opaque dark card (Fluent tooltip idiom; reads on both themes).
                    let bg = ctx.create_solid_brush(ColorF::from_rgba8(28, 28, 30, 242))?;
                    let frame = ctx.create_solid_brush(ColorF::from_rgba8(128, 128, 128, 48))?;
                    let head = ctx.create_solid_brush(accent)?;
                    let body = ctx.create_solid_brush(ColorF::from_rgba8(235, 235, 235, 255))?;
                    ctx.fill_rounded_rect(&panel, &bg);
                    ctx.draw_rounded_rect(&frame_panel, &frame, 1.0);
                    ctx.draw_text(
                        &day_label,
                        &tf,
                        &Rect::new(px + 10.0, py + 7.0, px + pw - 10.0, py + 7.0 + line_h),
                        &head,
                    );
                    for (li, l) in lines.iter().enumerate() {
                        let y = py + 7.0 + (li + 1) as f32 * line_h;
                        ctx.draw_text(
                            l,
                            &tf,
                            &Rect::new(px + 10.0, y, px + pw - 10.0, y + line_h),
                            &body,
                        );
                    }
                }

                // Sparse date ticks: first / last day (MM-DD tail of ISO date).
                let tick = |d: &str| d.get(5..10).unwrap_or(d).to_string();
                ctx.draw_text(
                    &tick(&days[0].date),
                    &tf,
                    &Rect::new(0.0, bottom + 2.0, 80.0, h),
                    &ink,
                );
                ctx.draw_text(
                    &tick(&days[last].date),
                    &tf_r,
                    &Rect::new(w - 80.0, bottom + 2.0, w, h),
                    &ink,
                );
                Ok(())
            }),
        ))
        .into()
}

/// Where the heatmap grid sits inside its canvas — written by the draw pass,
/// read by pointer handlers so hit-testing uses the real (measured) layout.
#[derive(Clone, Copy, Default)]
pub struct HeatGeom {
    pub x0: f32,
    pub y0: f32,
    pub pitch: f32,
    pub cols: usize,
    pub count: usize,
}

/// Heatmap hover state — same round trip as `TrendShared`: `hover` is the day
/// index under the pointer, `tip` the dwell-armed tooltip index.
#[derive(Default)]
pub struct HeatShared {
    pub hover: Cell<Option<usize>>,
    pub tip: Cell<Option<usize>>,
    pub pending: Cell<Option<usize>>,
    pub geom: Cell<HeatGeom>,
}

impl HeatShared {
    /// Day index (`col * 7 + row`, Monday-first) under canvas point `(x, y)`.
    pub fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        let g = self.geom.get();
        if g.pitch <= 0.0 || x < g.x0 || y < g.y0 {
            return None;
        }
        let (col, row) = (
            ((x - g.x0) / g.pitch) as usize,
            ((y - g.y0) / g.pitch) as usize,
        );
        let idx = col * 7 + row;
        (col < g.cols && row < 7 && idx < g.count).then_some(idx)
    }
}

#[derive(Clone)]
pub struct HeatHandle {
    pub shared: Rc<HeatShared>,
    pub inv: Invalidator,
}

impl Default for HeatHandle {
    fn default() -> Self {
        Self {
            shared: Rc::new(HeatShared::default()),
            inv: Invalidator::new(),
        }
    }
}

const HEAT_CELL_MIN: f32 = 6.0;
const HEAT_GAP: f32 = 3.0;

/// Strips above/below the grid, scaled with the label font like the trend's.
fn heat_strips(label_pt: f32) -> (f32, f32) {
    let top = (label_pt * 1.65).max(18.0).ceil();
    let bottom = (label_pt * 1.6).max(18.0).ceil() + 6.0;
    (top, bottom)
}

pub fn heat_cell_max(cols: usize) -> f32 {
    if cols >= 6 {
        19.0
    } else if cols >= 5 {
        16.5
    } else {
        14.0
    }
}

/// Canvas height for the nominal cell size; adapts to width tiers so wide/high-resolution
/// windows get comfortably sized cells instead of tiny squares lost in wide cards.
pub fn heat_height(label_pt: f64, cols: usize) -> f64 {
    let (top, bottom) = heat_strips(label_pt as f32);
    let cell_max = heat_cell_max(cols);
    let gap = if cols >= 6 { 3.5 } else { HEAT_GAP };
    f64::from(top + bottom + 7.0 * (cell_max + gap)) + 4.0
}

/// GitHub-style activity heatmap: 7 rows (Mon–Sun) × one column per week, one
/// Direct2D canvas. Cell colour = theme tone by quartile level of `metric`
/// over the window's non-zero days; hover outlines a cell and dwelling opens a
/// tooltip with all four metrics. `defer`: see `defer_slot`.
pub fn heatmap(
    theme: &Theme,
    days: &[globaltokentracker_core::viewmodel::HeatDay],
    metric: crate::heat::HeatMetric,
    handle: &HeatHandle,
    defer: bool,
    cols_tier: usize,
    ctx: &mut ViewContext<Shell>,
) -> View {
    let days: Vec<globaltokentracker_core::viewmodel::HeatDay> = days.to_vec();
    let accent = theme.accent_cf;
    let subtle = theme.subtle_cf;
    let colors = theme.heat_cf;
    let card_bg = theme.card_cf;
    let family = theme.font_family.clone();
    let label_pt = theme.label_size as f32;
    let shared = handle.shared.clone();
    Border::new()
        .height(heat_height(theme.label_size, cols_tier))
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .on_pointer_moved(ctx.callback(|e: PointerEventInfo| Msg::HeatHover(e.x, e.y)))
        .on_pointer_exited(ctx.callback(|_| Msg::HeatLeave))
        .content(defer_slot(
            defer,
            crate::gpu_device::shared_canvas(&handle.inv, move |ctx| {
                use crate::heat;
                use windows_canvas::{ColorF, Rect, RoundedRect};
                use windows_text::{TextAlignment, TextFormat};
                ctx.clear(card_bg);
                let (w, h) = (ctx.width, ctx.height);
                if w < 80.0 || h < 40.0 || days.is_empty() {
                    return Ok(());
                }
                let tf = TextFormat::new(&family, label_pt);
                let tf_r = tf.clone().with_alignment(TextAlignment::Trailing);
                let ink = ctx.create_solid_brush(subtle)?;
                let level_brush = |lv: u8| ctx.create_solid_brush(colors[usize::from(lv)]);

                let cols = days.len().div_ceil(7);
                let (top, bottom) = heat_strips(label_pt);
                let label_w = (label_pt * 2.8).ceil();
                let cell_max = heat_cell_max(cols_tier);
                let gap = if cols_tier >= 6 { 3.5 } else { HEAT_GAP };
                let cell = ((w - label_w) / cols as f32 - gap).clamp(HEAT_CELL_MIN, cell_max);
                let pitch = cell + gap;
                let grid_h = 7.0 * pitch - gap;
                let y_off = ((h - (top + grid_h + bottom)) * 0.5).max(0.0);
                let (x0, y0) = (label_w, y_off + top);
                shared.geom.set(HeatGeom {
                    x0,
                    y0,
                    pitch,
                    cols,
                    count: days.len(),
                });

                let t = heat::thresholds(days.iter().map(|d| metric.value(d)));
                let hover = shared.hover.get().filter(|&i| i < days.len());
                // GTT_HEATTEST=<idx> forces the tooltip (see GTT_TIPTEST).
                let tip = shared
                    .tip
                    .get()
                    .or_else(|| {
                        std::env::var("GTT_HEATTEST")
                            .ok()
                            .and_then(|v| v.parse::<usize>().ok())
                    })
                    .filter(|&i| i < days.len());

                // Month labels over the first column of each month.
                for (c, m) in heat::month_marks(&days) {
                    let x = x0 + c as f32 * pitch;
                    ctx.draw_text(
                        &heat::month_label(m),
                        &tf,
                        &Rect::new(x, y_off, x + 48.0, y_off + top),
                        &ink,
                    );
                }
                // Mon / Wed / Fri.
                for (row, name) in [(0usize, tr("一")), (2, tr("三")), (4, tr("五"))] {
                    let y = y0 + row as f32 * pitch;
                    ctx.draw_text(
                        name,
                        &tf,
                        &Rect::new(0.0, y - 2.0, label_w - 4.0, y + pitch),
                        &ink,
                    );
                }

                for (i, d) in days.iter().enumerate() {
                    let (c, r) = (i / 7, i % 7);
                    let x = (x0 + c as f32 * pitch).round();
                    let y = (y0 + r as f32 * pitch).round();
                    let cell_sz = cell.round();
                    let corner = if cols_tier >= 6 {
                        3.5
                    } else if cols_tier >= 5 {
                        3.0
                    } else {
                        2.5
                    };
                    let lv = heat::level(metric.value(d), &t);
                    let brush = level_brush(lv)?;
                    let rr =
                        RoundedRect::new(Rect::new(x, y, x + cell_sz, y + cell_sz), corner, corner);
                    ctx.fill_rounded_rect(&rr, &brush);
                    if hover == Some(i) {
                        let hover_rr = RoundedRect::new(
                            Rect::new(x + 0.5, y + 0.5, x + cell_sz - 0.5, y + cell_sz - 0.5),
                            (corner - 0.5).max(1.0),
                            (corner - 0.5).max(1.0),
                        );
                        ctx.draw_rounded_rect(&hover_rr, &ink, 1.0);
                    }
                }

                // Bottom row: summary (left), legend (right).
                let by = y0 + grid_h + 8.0;
                let s = heat::summarize(&days, metric);
                let legend_cell = cell.min(12.0);
                let word_w = |s: &str| {
                    s.chars()
                        .map(|c| {
                            if c.is_ascii() {
                                label_pt * 0.6
                            } else {
                                label_pt
                            }
                        })
                        .sum::<f32>()
                };
                let (less, more) = (tr("少"), tr("多"));
                let swatches = 5.0 * (legend_cell + 2.0);
                let legend_w = word_w(less) + swatches + word_w(more) + 12.0;
                let grid_right = x0 + cols as f32 * pitch;
                let lx_edge = grid_right - legend_w;
                let mut lx = if lx_edge > x0 + 200.0 && w > grid_right + 60.0 {
                    lx_edge
                } else {
                    w - legend_w
                };
                ctx.draw_text(
                    &tf!(
                        "近一年 {} 天活跃 · 最长连续 {} 天 · 合计 {}",
                        s.active_days,
                        s.longest_streak,
                        heat::fmt_total(metric, s.total)
                    ),
                    &tf,
                    &Rect::new(x0, by, (lx - 8.0).max(x0 + 40.0), by + bottom),
                    &ink,
                );
                ctx.draw_text(
                    less,
                    &tf,
                    &Rect::new(lx, by, lx + word_w(less) + 4.0, by + bottom),
                    &ink,
                );
                lx = (lx + word_w(less) + 6.0).round();
                for lv in 0..5u8 {
                    let brush = level_brush(lv)?;
                    let l_cell = legend_cell.round();
                    let rr = RoundedRect::new(
                        Rect::new(
                            lx,
                            (by + 1.0).round(),
                            lx + l_cell,
                            (by + 1.0).round() + l_cell,
                        ),
                        2.0,
                        2.0,
                    );
                    ctx.fill_rounded_rect(&rr, &brush);
                    lx += l_cell + 2.0;
                }
                ctx.draw_text(more, &tf, &Rect::new(lx + 4.0, by, w, by + bottom), &ink);

                // Delayed tooltip card, drawn last.
                if let Some(i) = tip {
                    let d = &days[i];
                    let lines = [
                        tf!("{} tok", fmt::tokens_exact(d.tokens)),
                        fmt::usd(d.cost_usd),
                        tf!("{} 次调用", fmt::tokens_exact(d.events)),
                        tf!("时长 {}", heat::fmt_span(d.duration_ms)),
                    ];
                    let line_h = label_pt + 4.0;
                    let (pw, ph) = (176.0f32, 26.0 + lines.len() as f32 * line_h + 10.0);
                    let (cx, cy) = (
                        x0 + (i / 7) as f32 * pitch + cell * 0.5,
                        y0 + (i % 7) as f32 * pitch,
                    );
                    let px = (cx - pw * 0.5).clamp(4.0, (w - pw - 4.0).max(4.0)).round();
                    let below = (cy + pitch + 4.0).round();
                    let py = if below + ph <= h {
                        below
                    } else {
                        (cy - ph - 4.0).max(2.0).round()
                    };
                    let panel = RoundedRect::new(Rect::new(px, py, px + pw, py + ph), 7.0, 7.0);
                    let frame_panel = RoundedRect::new(
                        Rect::new(px + 0.5, py + 0.5, px + pw - 0.5, py + ph - 0.5),
                        6.5,
                        6.5,
                    );
                    let bg = ctx.create_solid_brush(ColorF::from_rgba8(28, 28, 30, 242))?;
                    let frame = ctx.create_solid_brush(ColorF::from_rgba8(128, 128, 128, 48))?;
                    let head = ctx.create_solid_brush(accent)?;
                    let body = ctx.create_solid_brush(ColorF::from_rgba8(235, 235, 235, 255))?;
                    ctx.fill_rounded_rect(&panel, &bg);
                    ctx.draw_rounded_rect(&frame_panel, &frame, 1.0);
                    ctx.draw_text(
                        &d.date,
                        &tf,
                        &Rect::new(px + 10.0, py + 7.0, px + pw - 10.0, py + 7.0 + line_h),
                        &head,
                    );
                    for (li, l) in lines.iter().enumerate() {
                        let y = py + 7.0 + (li + 1) as f32 * line_h;
                        ctx.draw_text(
                            l,
                            &tf_r,
                            &Rect::new(px + 10.0, y, px + pw - 10.0, y + line_h),
                            &body,
                        );
                    }
                }
                Ok(())
            }),
        ))
        .into()
}

/// Canvas slot content. Every `canvas_invalidated` builds its *own* GPU device
/// (D3D11 + D2D) on its first layout — ~15ms each on the UI thread, and the
/// library offers no shared-device variant for demand canvases. Overview has
/// five, so mounting them mid-slide was the ~85ms freeze on every flight
/// to/from it. While `defer` (slide in flight, or later in the post-settle
/// stagger) the slot holds an empty placeholder inside the same sized Border;
/// a later frame swaps the real canvas in. Building the canvas `View` itself
/// is cheap — the device only appears once it is mounted.
fn defer_slot(defer: bool, canvas: View) -> View {
    if defer { Border::new().into() } else { canvas }
}

/// Fixed palette for pie slices 1.. (slice 0 always uses the live accent so
/// the dominant share reads in the brand color). Hues chosen to stay legible
/// on both light and dark skins; the gray tail usually lands on 其他.
pub const SLICE_PALETTE: [(u8, u8, u8); 7] = [
    (0x10, 0xa8, 0x74),
    (0xe8, 0x85, 0x3d),
    (0x8b, 0x6f, 0xd8),
    (0xd8, 0x4d, 0x5b),
    (0x5b, 0xb8, 0xd8),
    (0xd8, 0xb8, 0x4d),
    (0x9e, 0x9e, 0x9e),
];

/// XAML-side swatch for legend rows — same index rule as the D2D slice fill.
pub fn slice_brush(theme: &Theme, i: usize) -> Brush {
    if i == 0 {
        return theme.accent;
    }
    let (r, g, b) = SLICE_PALETTE[(i - 1) % SLICE_PALETTE.len()];
    Brush::Solid(Color::rgb(r, g, b))
}

/// Donut canvas — annular sectors approximated by polygon paths (~3° steps;
/// a real arc primitive isn't exposed on 0.100). The ring parks in the left
/// h×h square of a wider box so the hover bubble has room beside it;
/// `slices` arrive pre-folded (top-N + 其他); `center` is the label in the hole.
/// Each donut gets its own Invalidator — sharing one across canvases draws
/// only the first (demand canvases attach once per render anyway).
/// Everything a share-donut needs beyond `theme`/`ctx` — bundles the cell
/// data with its hover wiring so `donut`/`donut_cell` stay under the arg cap.
pub struct DonutSpec<'a> {
    /// Pre-folded slices (top-N + 其他), already zero-filtered.
    pub slices: &'a [(String, f64)],
    /// Label inside the hole (usually the formatted total).
    pub center: String,
    /// Raw-value formatter for legend + hover detail tails.
    pub fmt_v: fn(f64) -> String,
    /// Column index — the Msg key matching `Shell.donuts[key]`.
    pub key: u8,
    /// Hover state + repaint handle owned by `Shell`.
    pub handle: &'a DonutHandle,
    /// Not this donut's turn to mount yet — placeholder (see `defer_slot`).
    pub defer: bool,
    /// High-resolution / wide column: lay out donut and legend side-by-side
    /// instead of stacked, and relax label character truncation.
    pub wide: bool,
}

/// Width of the donut canvas. The stacked legend under it is at least this
/// wide, so its value column ends on the canvas's right border.
const DONUT_W: f64 = 200.0;

fn donut(theme: &Theme, spec: DonutSpec<'_>, ctx: &mut ViewContext<Shell>) -> View {
    let DonutSpec {
        slices,
        center,
        fmt_v,
        key,
        handle,
        defer,
        wide: _,
    } = spec;
    let slices: Vec<(String, f64)> = slices.to_vec();
    let total: f64 = slices.iter().map(|s| s.1).sum();
    let accent = theme.accent_cf;
    let subtle = theme.subtle_cf;
    // SwapChain pixels composite straight onto the window surface — a
    // TRANSPARENT clear shows the page, not the card beneath. Painting the
    // card's own fill is what makes the canvas indistinguishable from it.
    let card_bg = theme.card_cf;
    let family = theme.font_family.clone();
    let body_pt = theme.body_size as f32;
    let label_pt = theme.label_size as f32;
    let shared = handle.shared.clone();
    // Angular hit-test mirrors the draw geometry — the element is fixed-size
    // so pointer-local coords map straight onto the drawn ring.
    let hit_vals: Vec<f64> = slices.iter().map(|s| s.1).collect();
    // GTT_DONUTTEST=<col>,<idx> forces a hover in test builds — injected
    // pointer input never reaches WinUI3's content island (same workaround
    // as the trend tooltip's GTT_TIPTEST).
    let hover_test: Option<(u8, usize)> = std::env::var("GTT_DONUTTEST").ok().and_then(|v| {
        let (c, i) = v.split_once(',')?;
        Some((c.trim().parse().ok()?, i.trim().parse().ok()?))
    });
    Border::new()
        // Wider than the ring: the band right of it hosts the hover bubble.
        .width(DONUT_W)
        .height(132.0)
        // Left edge aligns with the legend rows below — centering floated
        // the ring right of the text column.
        .horizontal_alignment(HorizontalAlignment::Left)
        // Transparent (not null) Background keeps the canvas hit-testable.
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .on_pointer_moved(ctx.callback(move |e: PointerEventInfo| {
            Msg::DonutHover(key, donut_hit(e.x, e.y, 200.0, 132.0, &hit_vals))
        }))
        .on_pointer_exited(ctx.callback(move |_| Msg::DonutHover(key, None)))
        .content(defer_slot(
            defer,
            crate::gpu_device::shared_canvas(&handle.inv, move |ctx| {
                use windows_canvas::{ColorF, PathBuilder, Rect, Vector2};
                use windows_text::{FontWeight, ParagraphAlignment, TextAlignment, TextFormat};
                ctx.clear(card_bg);
                let (w, h) = (ctx.width, ctx.height);
                if w < 40.0 || total <= 0.0 {
                    return Ok(());
                }
                // Ring parks inside the left h×h square — `donut_geom` is the
                // single source the pointer hit-test mirrors.
                let (cx, cy, r_out, r_in) = donut_geom(w as f64, h as f64);
                let (cx, cy, r_out, r_in) = (cx as f32, cy as f32, r_out as f32, r_in as f32);
                let hovered = hover_test
                    .filter(|(c, _)| *c == key)
                    .map(|(_, i)| i)
                    .or_else(|| shared.hover.get())
                    .filter(|&i| i < slices.len());
                let gap = if slices.len() > 1 { 0.016f32 } else { 0.0 };
                let mut a = -std::f32::consts::FRAC_PI_2;
                let mut hover_am = None;
                for (i, (_, v)) in slices.iter().enumerate() {
                    let span = (*v / total).max(0.0) as f32 * std::f32::consts::TAU;
                    if hovered == Some(i) {
                        hover_am = Some(a + span * 0.5);
                    }
                    let a1 = a + span;
                    let (a0, a1c) = (a + gap, (a1 - gap).max(a + gap));
                    if a1c > a0 {
                        // Hovered slice pops +2.5px; siblings dim when a hover
                        // is active so the focus reads instantly.
                        let lit = hovered == Some(i);
                        let ro = if lit { r_out + 2.5 } else { r_out };
                        let n =
                            (((a1c - a0) / (std::f32::consts::TAU / 240.0)).ceil() as usize).max(2);
                        let mut pts = Vec::with_capacity(2 * (n + 1));
                        for k in 0..=n {
                            let t = a0 + (a1c - a0) * k as f32 / n as f32;
                            pts.push(Vector2::new(cx + ro * t.cos(), cy + ro * t.sin()));
                        }
                        for k in (0..=n).rev() {
                            let t = a0 + (a1c - a0) * k as f32 / n as f32;
                            pts.push(Vector2::new(cx + r_in * t.cos(), cy + r_in * t.sin()));
                        }
                        let path = PathBuilder::new(ctx.device())?.polygon(pts)?;
                        let mut color = if i == 0 {
                            accent
                        } else {
                            let (r, g, b) = SLICE_PALETTE[(i - 1) % SLICE_PALETTE.len()];
                            ColorF::from_rgb8(r, g, b)
                        };
                        if hovered.is_some() && !lit {
                            color.a *= 0.32;
                        }
                        ctx.fill_path(&path, &ctx.create_solid_brush(color)?);
                    }
                    a = a1;
                }
                let ink = ctx.create_solid_brush(subtle)?;
                // Center always shows the total — hover detail lives in the
                // bubble, which has room the hole never did.
                let tf = TextFormat::new(&family, body_pt)
                    .with_weight(FontWeight::BOLD)
                    .with_alignment(TextAlignment::Center)
                    .with_paragraph_alignment(ParagraphAlignment::Center);
                ctx.draw_text(
                    &center,
                    &tf,
                    &Rect::new(cx - r_in + 2.0, cy - r_in, cx + r_in - 2.0, cy + r_in),
                    &ink,
                );
                // Hover bubble anchored on the ring's outer edge at the slice
                // mid-angle, clamped inside the canvas — same Fluent dark
                // card idiom as the trend tooltip.
                if let Some(i) = hovered {
                    let (name, v) = &slices[i];
                    let am = hover_am.unwrap_or(-std::f32::consts::FRAC_PI_2);
                    let ar = r_out + 16.0;
                    let (bx, by) = (cx + ar * am.cos(), cy + ar * am.sin());
                    let (pw, ph) = (150.0f32, 58.0f32);
                    let px = (bx - pw * 0.5).clamp(4.0, (w - pw - 4.0).max(4.0)).round();
                    let py = (by - ph * 0.5).clamp(4.0, (h - ph - 4.0).max(4.0)).round();
                    let panel = windows_canvas::RoundedRect::new(
                        Rect::new(px, py, px + pw, py + ph),
                        7.0,
                        7.0,
                    );
                    let frame_panel = windows_canvas::RoundedRect::new(
                        Rect::new(px + 0.5, py + 0.5, px + pw - 0.5, py + ph - 0.5),
                        6.5,
                        6.5,
                    );
                    let bg = ctx.create_solid_brush(ColorF::from_rgba8(28, 28, 30, 242))?;
                    let frame = ctx.create_solid_brush(ColorF::from_rgba8(128, 128, 128, 48))?;
                    ctx.fill_rounded_rect(&panel, &bg);
                    ctx.draw_rounded_rect(&frame_panel, &frame, 1.0);
                    let short: String = if name.chars().count() > 18 {
                        crate::tf!("{}…", name.chars().take(17).collect::<String>())
                    } else {
                        name.clone()
                    };
                    let detail = format!("{:.1}% · {}", v / total * 100.0, fmt_v(*v));
                    let rank = crate::tf!("第 {} / {} 项", i + 1, slices.len());
                    let tf_name =
                        TextFormat::new(&family, label_pt + 1.0).with_weight(FontWeight::BOLD);
                    let tf_val = TextFormat::new(&family, label_pt);
                    let name_ink = ctx.create_solid_brush(accent)?;
                    let body_ink =
                        ctx.create_solid_brush(ColorF::from_rgba8(235, 235, 235, 255))?;
                    let lh = label_pt + 4.0;
                    ctx.draw_text(
                        &short,
                        &tf_name,
                        &Rect::new(px + 10.0, py + 6.0, px + pw - 10.0, py + 6.0 + lh),
                        &name_ink,
                    );
                    ctx.draw_text(
                        &detail,
                        &tf_val,
                        &Rect::new(
                            px + 10.0,
                            py + 6.0 + lh,
                            px + pw - 10.0,
                            py + 6.0 + lh * 2.0,
                        ),
                        &body_ink,
                    );
                    ctx.draw_text(
                        &rank,
                        &tf_val,
                        &Rect::new(
                            px + 10.0,
                            py + 6.0 + lh * 2.0,
                            px + pw - 10.0,
                            py + 6.0 + lh * 3.0,
                        ),
                        &ink,
                    );
                }
                Ok(())
            }),
        ))
        .into()
}

/// Ring geometry inside the `w×h` canvas — the ring occupies the left
/// h×h square so the right band is free for the hover bubble. Shared by the
/// draw pass and the pointer hit-test so they can never disagree.
fn donut_geom(w: f64, h: f64) -> (f64, f64, f64, f64) {
    let side = w.min(h);
    let cx = side * 0.5;
    let cy = h * 0.5;
    let r_out = (side * 0.5 - 4.0).max(1.0);
    let r_in = r_out * 0.62;
    (cx, cy, r_out, r_in)
}

/// Ring hit-test: pointer-local (x,y) in the `w×h` donut box — outside the
/// ring or in the hole → `None`; inside a slice's angular span → its index.
/// Zero angle is 12 o'clock going clockwise, matching the draw pass.
fn donut_hit(x: f64, y: f64, w: f64, h: f64, vals: &[f64]) -> Option<usize> {
    let (cx, cy, r_out, r_in) = donut_geom(w, h);
    let (dx, dy) = (x - cx, y - cy);
    let dist = (dx * dx + dy * dy).sqrt();
    let total: f64 = vals.iter().sum();
    if dist < r_in || dist > r_out || total <= 0.0 {
        return None;
    }
    let a = (dy.atan2(dx) + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::TAU);
    let mut acc = 0.0;
    for (i, v) in vals.iter().enumerate() {
        acc += (v / total).max(0.0) * std::f64::consts::TAU;
        if a < acc {
            return Some(i);
        }
    }
    // Float tail: the last sliver owns the rounding remainder.
    vals.len()
        .checked_sub(1)
        .filter(|_| a < std::f64::consts::TAU)
}

/// One share column: title + donut + compact legend (`■ name … 42.0% · $x`).
/// `spec` bundles slices/hole label/formatter/hover wiring.
/// Zero-total data renders an honest empty note.
pub fn donut_cell(
    theme: &Theme,
    title: String,
    spec: DonutSpec<'_>,
    ctx: &mut ViewContext<Shell>,
) -> View {
    let DonutSpec {
        slices,
        center,
        fmt_v,
        key,
        handle,
        defer,
        wide,
    } = spec;
    let total: f64 = slices.iter().map(|s| s.1).sum();
    let body: View = if total <= 0.0 {
        TextBlock::new()
            .text(t!("暂无数据"))
            .font_size(theme.label_size)
            .foreground(theme.subtle)
            .height(132.0)
            .into()
    } else {
        let name_limit = if wide { 28 } else { 16 };
        // One grid for the whole legend (columns align across rows; percent
        // and value right-aligned, so decimals line up). Its width follows
        // the chart, not the cell: at least the donut canvas, so the value
        // column ends on the canvas's right border and the name-to-value gap
        // is whatever that leaves — stretched across the cell it was ~250 DIP,
        // packed to the content it stopped short of the border by a
        // different amount on every chart. Longer content widens it instead
        // of clipping.
        let mut cells: Vec<View> = Vec::with_capacity(slices.len() * 4);
        for (i, (name, v)) in slices.iter().enumerate() {
            let row = i as i32;
            let name_short: String = if name.chars().count() > name_limit {
                crate::tf!("{}…", name.chars().take(name_limit - 1).collect::<String>())
            } else {
                name.clone()
            };
            let cell = |col: i32, align: HorizontalAlignment, v: View| -> View {
                Border::new()
                    .grid_column(col)
                    .grid_row(row)
                    .horizontal_alignment(align)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(v)
                    .into()
            };
            cells.push(cell(
                0,
                HorizontalAlignment::Left,
                Border::new()
                    .width(9.0)
                    .height(9.0)
                    .corner_radius(CornerRadius::uniform(2.0))
                    .background(slice_brush(theme, i))
                    .into(),
            ));
            cells.push(cell(
                1,
                HorizontalAlignment::Left,
                TextBlock::new()
                    .text(name_short)
                    .font_size(theme.label_size)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .into(),
            ));
            cells.push(cell(
                2,
                HorizontalAlignment::Right,
                TextBlock::new()
                    .text(format!("{:.1}%", v / total * 100.0))
                    .font_size(theme.label_size)
                    .foreground(theme.subtle)
                    .into(),
            ));
            cells.push(cell(
                3,
                HorizontalAlignment::Right,
                TextBlock::new()
                    .text(fmt_v(*v))
                    .font_size(theme.label_size)
                    .foreground(theme.subtle)
                    .into(),
            ));
        }
        let donut_view = donut(
            theme,
            DonutSpec {
                slices,
                center,
                fmt_v,
                key,
                handle,
                defer,
                wide,
            },
            ctx,
        );
        let legend_view = Grid::new()
            .columns([
                GridLength::Auto,
                GridLength::STAR,
                GridLength::Auto,
                GridLength::Auto,
            ])
            // Left-aligned, so the grid is arranged at max(content, min):
            // the star name column absorbs exactly the slack up to the border.
            // Beside the ring (wide) there is no border to meet.
            .min_width(if wide { 0.0 } else { DONUT_W })
            .rows((0..slices.len()).map(|_| GridLength::Auto))
            .column_spacing(8.0)
            .row_spacing(3.0)
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Center)
            .keyed_children(crate::pages::keyed(cells));
        if wide {
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(12.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children([donut_view, legend_view.into()])
                .into()
        } else {
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(6.0)
                .children([donut_view, legend_view.into()])
                .into()
        }
    };
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(8.0)
        .children((
            TextBlock::new()
                .text(title)
                .font_size(theme.label_size)
                .foreground(theme.subtle),
            body,
        ))
        .into()
}

/// Any row content with the list chrome every stacked list shares: 3 DIPs of
/// padding and a hairline underneath when the theme enables separators.
pub fn ruled_row(theme: &Theme, content: impl Into<View>) -> View {
    let divider: View = if theme.line_separators {
        Border::new().height(1.0).background(theme.divider).into()
    } else {
        Border::new().height(0.0).into()
    };
    Border::new()
        .padding(Thickness::xy(0.0, 3.0))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(0.0)
                .children((content.into(), divider)),
        )
        .into()
}

/// Resolves a pointer coordinate within a `size×size` clock face to an hour slot (0..=23).
pub fn clock_hit(x: f64, y: f64, size: f64) -> Option<i8> {
    let c = size / 2.0;
    let dx = x - c;
    let dy = y - c;
    let r = (dx * dx + dy * dy).sqrt();
    if r >= 40.0 && r <= (size / 2.0) {
        let a = (dy.atan2(dx) + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::TAU);
        let h = ((a / std::f64::consts::TAU * 24.0).round() as i8).rem_euclid(24);
        Some(h)
    } else {
        None
    }
}

/// 24-hour clock face selector: Direct2D animated demand canvas with continuous
/// pointer rotation, differentiated start/end indicators, smooth connecting sweep
/// arc, and optimistic virtualized state decoupled from heavy disk scans.
pub fn clock_dial(
    theme: &Theme,
    dial: &ClockDialHandle,
    span: Option<(i8, i8)>,
    anchor: Option<i8>,
    live_until: i8,
    ctx: &mut ViewContext<Shell>,
) -> View {
    dial.sync(span, anchor);

    let card_bg = theme.card_cf;
    let subtle = theme.subtle_cf;
    let divider = theme.divider_cf;
    let text_color = windows_canvas::ColorF::from_rgba8(235, 235, 235, 255);
    let accent = theme.accent_cf;
    let family = theme.font_family.clone();
    let label_pt = (theme.label_size * 0.92).max(9.5) as f32;
    let body_pt = theme.body_size as f32;
    let small_pt = (theme.label_size * 0.82).max(8.5) as f32;

    let shared = dial.shared.clone();
    let inv = dial.inv.clone();

    let dial_sz = 232.0f64;
    let c = (dial_sz * 0.5) as f32;

    Border::new()
        .width(dial_sz)
        .height(dial_sz)
        .background(Brush::Solid(Color::argb(0, 0, 0, 0)))
        .on_pointer_moved(ctx.callback({
            let dial = dial.clone();
            move |e: PointerEventInfo| {
                let h = clock_hit(e.x, e.y, dial_sz);
                if dial.shared.hover_hour.get() != h {
                    dial.shared.hover_hour.set(h);
                    dial.inv.invalidate();
                }
                Msg::Noop
            }
        }))
        .on_pointer_exited(ctx.callback({
            let dial = dial.clone();
            move |_| {
                if dial.shared.hover_hour.get().is_some() {
                    dial.shared.hover_hour.set(None);
                    dial.inv.invalidate();
                }
                Msg::Noop
            }
        }))
        .on_pointer_pressed(ctx.callback({
            let dial = dial.clone();
            move |e: PointerEventInfo| {
                let (dx, dy) = (e.x - dial_sz * 0.5, e.y - dial_sz * 0.5);
                let r = (dx * dx + dy * dy).sqrt();
                if r <= 32.0 {
                    dial.reset_full_day();
                    Msg::ClockFullDay
                } else if let Some(h) = clock_hit(e.x, e.y, dial_sz) {
                    if h <= live_until {
                        dial.pick_optimistic(h, live_until);
                        Msg::ClockPick(h)
                    } else {
                        Msg::Noop
                    }
                } else {
                    Msg::Noop
                }
            }
        }))
        .content(crate::gpu_device::shared_canvas(&dial.inv, move |ctx| {
            use windows_canvas::{
                CapStyle, ColorF, Ellipse, LineJoin, PathBuilder, Rect, StrokeStyleBuilder, Vector2,
            };
            use windows_text::{FontWeight, ParagraphAlignment, TextAlignment, TextFormat};
            ctx.clear(card_bg);

            // 1. Interpolation step for continuous, decoupled rotation animation
            let now = std::time::Instant::now();
            if shared.animating.get()
                && let Some(t0) = shared.anim_start_time.get()
            {
                let elapsed = now.duration_since(t0).as_secs_f32();
                let duration = 0.28; // 280ms smooth sweep
                if elapsed < duration {
                    let t = elapsed / duration;
                    let ease = 1.0 - (1.0 - t).powi(3);

                    let s0 = shared.anim_from_start.get();
                    let s_tgt = shared.target_start_hour.get();
                    let s_diff = ((s_tgt - s0 + 12.0).rem_euclid(24.0)) - 12.0;
                    shared
                        .cur_start_hour
                        .set((s0 + s_diff * ease).rem_euclid(24.0));

                    let e0 = shared.anim_from_end.get();
                    let e_tgt = shared.target_end_hour.get();
                    let e_diff = ((e_tgt - e0 + 12.0).rem_euclid(24.0)) - 12.0;
                    shared
                        .cur_end_hour
                        .set((e0 + e_diff * ease).rem_euclid(24.0));

                    inv.invalidate();
                } else {
                    shared
                        .cur_start_hour
                        .set(shared.target_start_hour.get().rem_euclid(24.0));
                    shared
                        .cur_end_hour
                        .set(shared.target_end_hour.get().rem_euclid(24.0));
                    shared.animating.set(false);
                }
            }

            let s_hr = shared.cur_start_hour.get();
            let e_hr = shared.cur_end_hour.get();
            let theta_s = (s_hr / 24.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let theta_e = (e_hr / 24.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;

            let subtle_brush = ctx.create_solid_brush(subtle)?;
            let divider_brush = ctx.create_solid_brush(divider)?;
            let text_brush = ctx.create_solid_brush(text_color)?;
            let accent_brush = ctx.create_solid_brush(accent)?;
            let white_brush = ctx.create_solid_brush(ColorF::from_rgb8(255, 255, 255))?;
            let dial_bg_brush =
                ctx.create_solid_brush(ColorF::new(subtle.r, subtle.g, subtle.b, 0.06))?;
            let track_ring_brush =
                ctx.create_solid_brush(ColorF::new(divider.r, divider.g, divider.b, 0.35))?;
            let in_span_brush =
                ctx.create_solid_brush(ColorF::new(accent.r, accent.g, accent.b, 0.28))?;
            let hover_brush =
                ctx.create_solid_brush(ColorF::new(accent.r, accent.g, accent.b, 0.18))?;
            let start_halo_brush =
                ctx.create_solid_brush(ColorF::new(accent.r, accent.g, accent.b, 0.65))?;
            let arc_brush =
                ctx.create_solid_brush(ColorF::new(accent.r, accent.g, accent.b, 0.35))?;

            // 2. Base dial plate & faint track
            ctx.fill_ellipse(&Ellipse::circle(Vector2::new(c, c), 105.0), &dial_bg_brush);
            ctx.draw_ellipse(
                &Ellipse::circle(Vector2::new(c, c), 105.0),
                &divider_brush,
                1.0,
            );
            ctx.draw_ellipse(
                &Ellipse::circle(Vector2::new(c, c), 92.0),
                &track_ring_brush,
                1.0,
            );

            // 3. Connecting Sweep Arc between Start Hand and End Hand
            if span.is_some() {
                let arc_span = (theta_e - theta_s).rem_euclid(std::f32::consts::TAU);
                if arc_span > 0.03 {
                    let n =
                        ((arc_span / (std::f32::consts::TAU / 96.0)).ceil() as usize).clamp(4, 96);
                    let mut pts = Vec::with_capacity(n + 1);
                    for k in 0..=n {
                        let a = theta_s + arc_span * (k as f32) / (n as f32);
                        pts.push(Vector2::new(c + 92.0 * a.cos(), c + 92.0 * a.sin()));
                    }
                    let mut path_fig = PathBuilder::new(ctx.device())?.begin_hollow(pts[0]);
                    for pt in &pts[1..] {
                        path_fig = path_fig.line_to(*pt);
                    }
                    let path = path_fig.end_open().build()?;
                    let arc_style = ctx.device().create_stroke_style(
                        &StrokeStyleBuilder::new()
                            .start_cap(CapStyle::Round)
                            .end_cap(CapStyle::Round)
                            .line_join(LineJoin::Round),
                    )?;
                    ctx.draw_path_styled(&path, &arc_brush, 7.0, &arc_style);
                }
            }

            // 4. 24 Hour Slots
            let s_target = (shared.target_start_hour.get().round() as i8).rem_euclid(24);
            let e_target = (shared.target_end_hour.get().round() as i8).rem_euclid(24);
            let is_single = s_target == e_target;
            let hover_h = shared.hover_hour.get();

            let tf_slot = TextFormat::new(&family, label_pt)
                .with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(ParagraphAlignment::Center);
            let tf_slot_bold = TextFormat::new(&family, label_pt)
                .with_weight(FontWeight::BOLD)
                .with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(ParagraphAlignment::Center);

            for h in 0..24i8 {
                let a_h = (h as f32 / 24.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let hx = c + 92.0 * a_h.cos();
                let hy = c + 92.0 * a_h.sin();
                let slot_pos = Vector2::new(hx, hy);
                let live = span.is_some() && h <= live_until;
                let is_start = span.is_some() && h == s_target;
                let is_end = span.is_some() && h == e_target;
                let is_inside = span.is_some()
                    && !is_single
                    && if s_target <= e_target {
                        h > s_target && h < e_target
                    } else {
                        h > s_target || h < e_target
                    };
                let is_hover = hover_h == Some(h);

                if is_start && is_end {
                    ctx.fill_ellipse(&Ellipse::circle(slot_pos, 12.0), &accent_brush);
                    ctx.draw_ellipse(&Ellipse::circle(slot_pos, 14.5), &start_halo_brush, 1.5);
                } else if is_start {
                    // Differentiated Start Point: Concentric Double Ring + Inner Anchor Pin
                    ctx.draw_ellipse(&Ellipse::circle(slot_pos, 14.5), &start_halo_brush, 1.5);
                    ctx.fill_ellipse(&Ellipse::circle(slot_pos, 12.0), &accent_brush);
                    let pin_pos = Vector2::new(hx - 5.5 * a_h.cos(), hy - 5.5 * a_h.sin());
                    ctx.fill_ellipse(&Ellipse::circle(pin_pos, 2.0), &white_brush);
                } else if is_end {
                    // Differentiated End Point: Target Bracket Ring + Directional Arrowhead
                    ctx.fill_ellipse(&Ellipse::circle(slot_pos, 12.0), &accent_brush);
                    ctx.draw_ellipse(&Ellipse::circle(slot_pos, 14.0), &white_brush, 1.5);
                    let arrow_pts = [
                        Vector2::new(hx + 15.5 * a_h.cos(), hy + 15.5 * a_h.sin()),
                        Vector2::new(
                            hx + 12.0 * a_h.cos() - 3.5 * a_h.sin(),
                            hy + 12.0 * a_h.sin() + 3.5 * a_h.cos(),
                        ),
                        Vector2::new(
                            hx + 12.0 * a_h.cos() + 3.5 * a_h.sin(),
                            hy + 12.0 * a_h.sin() - 3.5 * a_h.cos(),
                        ),
                    ];
                    if let Ok(arrow_path) = PathBuilder::new(ctx.device())?.polygon(arrow_pts) {
                        ctx.fill_path(&arrow_path, &white_brush);
                    }
                } else if is_inside {
                    ctx.fill_ellipse(&Ellipse::circle(slot_pos, 11.0), &in_span_brush);
                } else if is_hover && live {
                    ctx.fill_ellipse(&Ellipse::circle(slot_pos, 12.0), &hover_brush);
                }

                let (num_brush, num_tf) = if is_start || is_end {
                    (&white_brush, &tf_slot_bold)
                } else if is_inside {
                    (&text_brush, &tf_slot_bold)
                } else if is_hover && live {
                    (&accent_brush, &tf_slot_bold)
                } else if live {
                    (&subtle_brush, &tf_slot)
                } else {
                    (&track_ring_brush, &tf_slot)
                };

                let text_rect = Rect::new(hx - 12.0, hy - 12.0, hx + 12.0, hy + 12.0);
                ctx.draw_text(&h.to_string(), num_tf, &text_rect, num_brush);
            }

            // 5. Rotating Hands
            if span.is_some() {
                let style_hand = ctx.device().create_stroke_style(
                    &StrokeStyleBuilder::new()
                        .start_cap(CapStyle::Round)
                        .end_cap(CapStyle::Round)
                        .line_join(LineJoin::Round),
                )?;

                // Start Hand (concentric circular origin anchor)
                let p_start_tail = Vector2::new(c + 32.0 * theta_s.cos(), c + 32.0 * theta_s.sin());
                let p_start_head = Vector2::new(c + 78.0 * theta_s.cos(), c + 78.0 * theta_s.sin());
                let mut fig_start = PathBuilder::new(ctx.device())?.begin_hollow(p_start_tail);
                fig_start = fig_start.line_to(p_start_head);
                let path_start = fig_start.end_open().build()?;
                ctx.draw_path_styled(&path_start, &accent_brush, 2.5, &style_hand);

                ctx.fill_ellipse(&Ellipse::circle(p_start_head, 4.0), &accent_brush);
                ctx.fill_ellipse(&Ellipse::circle(p_start_head, 2.0), &white_brush);

                // End Hand (directional arrowhead pointer)
                let p_end_tail = Vector2::new(c + 32.0 * theta_e.cos(), c + 32.0 * theta_e.sin());
                let p_end_head = Vector2::new(c + 76.0 * theta_e.cos(), c + 76.0 * theta_e.sin());
                let mut fig_end = PathBuilder::new(ctx.device())?.begin_hollow(p_end_tail);
                fig_end = fig_end.line_to(p_end_head);
                let path_end = fig_end.end_open().build()?;
                ctx.draw_path_styled(&path_end, &accent_brush, 2.5, &style_hand);

                let arrow_pts = [
                    Vector2::new(c + 80.0 * theta_e.cos(), c + 80.0 * theta_e.sin()),
                    Vector2::new(
                        c + 72.0 * theta_e.cos() - 4.5 * theta_e.sin(),
                        c + 72.0 * theta_e.sin() + 4.5 * theta_e.cos(),
                    ),
                    Vector2::new(
                        c + 72.0 * theta_e.cos() + 4.5 * theta_e.sin(),
                        c + 72.0 * theta_e.sin() - 4.5 * theta_e.cos(),
                    ),
                ];
                if let Ok(arrow_path) = PathBuilder::new(ctx.device())?.polygon(arrow_pts) {
                    ctx.fill_path(&arrow_path, &accent_brush);
                }
            }

            // 6. Center Hub
            ctx.fill_ellipse(
                &Ellipse::circle(Vector2::new(c, c), 32.0),
                &ctx.create_solid_brush(card_bg)?,
            );
            ctx.draw_ellipse(
                &Ellipse::circle(Vector2::new(c, c), 32.0),
                &divider_brush,
                1.0,
            );

            let tf_hub_title = TextFormat::new(&family, body_pt)
                .with_weight(FontWeight::BOLD)
                .with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(ParagraphAlignment::Center);
            let tf_hub_sub = TextFormat::new(&family, small_pt)
                .with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(ParagraphAlignment::Center);

            match (span, shared.virtual_anchor.get()) {
                (Some(_), Some(anc)) => {
                    let rect_sub = Rect::new(c - 30.0, c - 15.0, c + 30.0, c);
                    let rect_main = Rect::new(c - 30.0, c - 2.0, c + 30.0, c + 16.0);
                    ctx.draw_text(tr("起点"), &tf_hub_sub, &rect_sub, &accent_brush);
                    ctx.draw_text(
                        &format!("{anc:02}:00"),
                        &tf_hub_title,
                        &rect_main,
                        &text_brush,
                    );
                }
                (Some((0, 23)), None) => {
                    let rect = Rect::new(c - 30.0, c - 16.0, c + 30.0, c + 16.0);
                    ctx.draw_text(tr("全天"), &tf_hub_title, &rect, &text_brush);
                }
                (Some((a, b)), None) => {
                    if a == b {
                        let rect_sub = Rect::new(c - 30.0, c - 15.0, c + 30.0, c);
                        let rect_main = Rect::new(c - 30.0, c - 2.0, c + 30.0, c + 16.0);
                        ctx.draw_text(&format!("{a:02}:00"), &tf_hub_title, &rect_sub, &text_brush);
                        ctx.draw_text(tr("1 小时"), &tf_hub_sub, &rect_main, &subtle_brush);
                    } else {
                        let rect_top = Rect::new(c - 30.0, c - 15.0, c + 30.0, c);
                        let rect_bot = Rect::new(c - 30.0, c - 2.0, c + 30.0, c + 16.0);
                        let hours = b - a + 1;
                        ctx.draw_text(
                            &tf!("{} 小时", hours),
                            &tf_hub_title,
                            &rect_top,
                            &text_brush,
                        );
                        ctx.draw_text(
                            &format!("{a:02}:00–{:02}:00", b + 1),
                            &tf_hub_sub,
                            &rect_bot,
                            &subtle_brush,
                        );
                    }
                }
                _ => {
                    let rect = Rect::new(c - 30.0, c - 16.0, c + 30.0, c + 16.0);
                    ctx.draw_text("—", &tf_hub_title, &rect, &subtle_brush);
                }
            }

            Ok(())
        }))
        .into()
}

#[cfg(test)]
mod tests {
    use super::donut_hit;

    // 200×132 donut box → ring parks in the left 132×132 square:
    // r_out=62, r_in≈38.4, center (66,66); x>132 is bubble territory.
    fn hit_resolves_ring_to_slice_index() {
        let vals = [50.0, 30.0, 20.0];
        // Right of center: slice 0 owns the first 50% of the circle.
        assert_eq!(donut_hit(120.0, 66.0, 200.0, 132.0, &vals), Some(0));
        // Just clockwise of 12 o'clock → slice 0; just counterclockwise →
        // last slice owns the rounding tail.
        assert_eq!(donut_hit(67.0, 8.0, 200.0, 132.0, &vals), Some(0));
        assert_eq!(donut_hit(65.0, 8.0, 200.0, 132.0, &vals), Some(2));
        // Bottom-left: slice 0 ended at 6 o'clock → slice 1.
        assert_eq!(donut_hit(30.0, 110.0, 200.0, 132.0, &vals), Some(1));
    }

    fn hit_rejects_hole_outside_and_empty() {
        let vals = [50.0, 50.0];
        assert_eq!(donut_hit(66.0, 66.0, 200.0, 132.0, &vals), None); // hole
        assert_eq!(donut_hit(190.0, 66.0, 200.0, 132.0, &vals), None); // right band
        assert_eq!(donut_hit(5.0, 5.0, 200.0, 132.0, &vals), None); // outside
        assert_eq!(donut_hit(120.0, 66.0, 200.0, 132.0, &[0.0, 0.0]), None); // no data
    }

    #[test]
    fn high_res_adaptive_sizing() {
        assert_eq!(super::trend_height(4), 160.0);
        assert_eq!(super::trend_height(5), 190.0);
        assert_eq!(super::trend_height(6), 220.0);

        assert_eq!(super::heat_cell_max(4), 14.0);
        assert_eq!(super::heat_cell_max(5), 16.5);
        assert_eq!(super::heat_cell_max(6), 19.0);

        assert!(super::heat_height(11.0, 6) > super::heat_height(11.0, 4));
    }

    fn clock_hit_resolves_hours() {
        use super::clock_hit;
        assert_eq!(clock_hit(106.0, 14.0, 212.0), Some(0)); // 12 o'clock top
        assert_eq!(clock_hit(198.0, 106.0, 212.0), Some(6)); // 3 o'clock right
        assert_eq!(clock_hit(106.0, 198.0, 212.0), Some(12)); // 6 o'clock bottom
        assert_eq!(clock_hit(14.0, 106.0, 212.0), Some(18)); // 9 o'clock left
        assert_eq!(clock_hit(106.0, 106.0, 212.0), None); // center hub
        assert_eq!(clock_hit(2.0, 2.0, 212.0), None); // outside

        // 232px dial (center 116, slot radius 92..94)
        assert_eq!(clock_hit(116.0, 24.0, 232.0), Some(0));
        assert_eq!(clock_hit(208.0, 116.0, 232.0), Some(6));
        assert_eq!(clock_hit(116.0, 208.0, 232.0), Some(12));
        assert_eq!(clock_hit(24.0, 116.0, 232.0), Some(18));
        assert_eq!(clock_hit(116.0, 116.0, 232.0), None);
    }

    #[test]
    fn donut_and_clock_hit_testing() {
        hit_resolves_ring_to_slice_index();
        hit_rejects_hole_outside_and_empty();
        clock_hit_resolves_hours();
    }
}
