//! ViewModels — plain, serializable structs the UI shells render verbatim.
//! All SQL/formatting lives here so shells stay dumb (Mac port = same VMs).

use crate::store::{AppSummary, EventRow, QuotaRow, ShareRow, Store, Totals};
use anyhow::Result;

/// Statistics window selected on the overview page. Persisted as `key` in
/// ui.json so the choice survives restarts (`Custom` bounds persist
/// separately as epoch-ms fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Today,
    #[default]
    Week,
    Month,
    All,
    /// Arbitrary `[start_ms, end_ms)` window picked on the calendar (local-day
    /// aligned) or the hour dial (local-hour aligned inside one day).
    Custom {
        start_ms: i64,
        end_ms: i64,
    },
}

impl Range {
    pub const LIST: [Range; 4] = [Self::Today, Self::Week, Self::Month, Self::All];

    /// Ordered, non-empty custom window (swaps inverted ends).
    pub fn custom(start_ms: i64, end_ms: i64) -> Self {
        let (s, e) = if start_ms <= end_ms {
            (start_ms, end_ms)
        } else {
            (end_ms, start_ms)
        };
        Self::Custom {
            start_ms: s,
            end_ms: e.max(s + 1),
        }
    }

    /// Inclusive civil-day window `[min(first,last), max(first,last)]` in the
    /// system zone — stored as `[start of first day, start of the day after the
    /// last)`, so DST-short or -long days need no 24h arithmetic.
    pub fn custom_days(first: jiff::civil::Date, last: jiff::civil::Date) -> Self {
        Self::custom_days_in(&jiff::tz::TimeZone::system(), first, last)
    }

    fn custom_days_in(
        tz: &jiff::tz::TimeZone,
        first: jiff::civil::Date,
        last: jiff::civil::Date,
    ) -> Self {
        let (a, b) = if first <= last {
            (first, last)
        } else {
            (last, first)
        };
        let end = b.tomorrow().unwrap_or(b);
        Self::custom(local_day_start_in(tz, a), local_day_start_in(tz, end))
    }

    /// Inclusive hour slots `[min(h1,h2), max(h1,h2)]` (0..=23) of civil day
    /// `day` in the system zone — `[start of the first hour, start of the hour
    /// after the last)`; hour 23 ends at the next local midnight. Wall-clock
    /// based, so a DST gap or overlap hour simply comes out shorter/longer.
    pub fn custom_hours(day: jiff::civil::Date, h1: i8, h2: i8) -> Self {
        Self::custom_hours_in(&jiff::tz::TimeZone::system(), day, h1, h2)
    }

    fn custom_hours_in(tz: &jiff::tz::TimeZone, day: jiff::civil::Date, h1: i8, h2: i8) -> Self {
        let (a, b) = (h1.min(h2).clamp(0, 23), h1.max(h2).clamp(0, 23));
        let at = |h: i8| {
            day.at(h, 0, 0, 0)
                .to_zoned_datetime(tz.clone())
                .map(|z| z.timestamp().as_millisecond())
                .unwrap_or_default()
        };
        let end = if b == 23 {
            local_day_start_in(tz, day.tomorrow().unwrap_or(day))
        } else {
            at(b + 1)
        };
        Self::custom(at(a), end)
    }

    /// Trend buckets per local hour: `Today`, or a custom window that stays
    /// inside one local day (a whole day included).
    pub fn hourly(self) -> bool {
        self.hourly_in(&jiff::tz::TimeZone::system())
    }

    fn hourly_in(self, tz: &jiff::tz::TimeZone) -> bool {
        match self {
            Self::Today => true,
            Self::Custom { start_ms, end_ms } => {
                local_date_in(tz, start_ms) == local_date_in(tz, end_ms - 1)
            }
            _ => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "今日",
            Self::Week => "近 7 天",
            Self::Month => "近 30 天",
            Self::All => "全部",
            Self::Custom { .. } => "自定义",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Week => "week",
            Self::Month => "month",
            Self::All => "all",
            Self::Custom { .. } => "custom",
        }
    }

    /// Rebuild from persisted config: `"custom"` needs its bounds.
    pub fn from_config(key: &str, start_ms: Option<i64>, end_ms: Option<i64>) -> Self {
        if key == "custom"
            && let (Some(s), Some(e)) = (start_ms, end_ms)
        {
            return Self::custom(s, e);
        }
        Self::from_key(key)
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "today" => Self::Today,
            "month" => Self::Month,
            "all" => Self::All,
            _ => Self::Week,
        }
    }

    pub fn from_label(s: &str) -> Self {
        Self::LIST
            .iter()
            .find(|r| r.label() == s)
            .copied()
            .unwrap_or_default()
    }

    /// Window start (epoch ms); `None` = unbounded ("all").
    pub fn start_ms(self) -> Option<i64> {
        match self {
            Self::Today => Some(day_start_ms(0)),
            Self::Week => Some(day_start_ms(6)),
            Self::Month => Some(day_start_ms(29)),
            Self::All => None,
            Self::Custom { start_ms, .. } => Some(start_ms),
        }
    }

    /// Window end (epoch ms, exclusive); `None` = open-ended.
    pub fn end_ms(self) -> Option<i64> {
        match self {
            Self::Custom { end_ms, .. } => Some(end_ms),
            _ => None,
        }
    }
}

/// Shells see `{key, start_ms, end_ms}` — the same shape `from_config` reads.
impl serde::Serialize for Range {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Range", 3)?;
        st.serialize_field("key", self.key())?;
        st.serialize_field("start_ms", &self.start_ms())?;
        st.serialize_field("end_ms", &self.end_ms())?;
        st.end()
    }
}

/// Custom-window introspection the calendar / hour-dial chrome renders —
/// kept here so every shell reads a window back the same way.
impl Range {
    /// Inclusive local civil days `(first, last)` a custom window covers.
    pub fn custom_day_span(self) -> Option<(jiff::civil::Date, jiff::civil::Date)> {
        self.custom_day_span_in(&jiff::tz::TimeZone::system())
    }

    fn custom_day_span_in(
        self,
        tz: &jiff::tz::TimeZone,
    ) -> Option<(jiff::civil::Date, jiff::civil::Date)> {
        match self {
            // end_ms is exclusive — the last INCLUDED day is the one before it.
            Self::Custom { start_ms, end_ms } => {
                Some((local_date_in(tz, start_ms), local_date_in(tz, end_ms - 1)))
            }
            _ => None,
        }
    }

    /// Inclusive hour slots `(first, last)` of a custom window inside one
    /// local day; a window reaching the next local midnight ends at slot 23.
    /// `None` for presets and multi-day windows (the hour dial is inert).
    pub fn hour_span(self) -> Option<(i8, i8)> {
        self.hour_span_in(&jiff::tz::TimeZone::system())
    }

    fn hour_span_in(self, tz: &jiff::tz::TimeZone) -> Option<(i8, i8)> {
        let Self::Custom { start_ms, end_ms } = self else {
            return None;
        };
        let (first, last) = self.custom_day_span_in(tz)?;
        if first != last {
            return None;
        }
        let hour = |ms: i64| {
            jiff::Timestamp::from_millisecond(ms)
                .map(|t| t.to_zoned_datetime(tz.clone()).hour())
                .unwrap_or(0)
        };
        let midnight = first
            .tomorrow()
            .map_or(i64::MAX, |d| local_day_start_in(tz, d));
        let end = if end_ms >= midnight {
            23
        } else {
            hour(end_ms - 1)
        };
        Some((hour(start_ms), end))
    }
}

/// One-tap custom windows offered next to the calendar (the presets bar
/// already covers today / 7 / 30 days / all). Weeks start on Monday, matching
/// the calendar grid on every shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickRange {
    Yesterday,
    ThisWeek,
    ThisMonth,
    LastMonth,
    Last90Days,
}

impl QuickRange {
    pub const ALL: [Self; 5] = [
        Self::Yesterday,
        Self::ThisWeek,
        Self::ThisMonth,
        Self::LastMonth,
        Self::Last90Days,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Yesterday => "yesterday",
            Self::ThisWeek => "this_week",
            Self::ThisMonth => "this_month",
            Self::LastMonth => "last_month",
            Self::Last90Days => "last_90_days",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|q| q.key() == key)
    }

    /// Inclusive civil days relative to `today`.
    pub fn days_on(self, today: jiff::civil::Date) -> (jiff::civil::Date, jiff::civil::Date) {
        let back = |n: i64| today.saturating_sub(jiff::Span::new().days(n));
        match self {
            Self::Yesterday => (back(1), back(1)),
            Self::ThisWeek => (
                back(i64::from(today.weekday().to_monday_zero_offset())),
                today,
            ),
            Self::ThisMonth => (today.first_of_month(), today),
            Self::LastMonth => {
                let last = today
                    .first_of_month()
                    .saturating_sub(jiff::Span::new().days(1));
                (last.first_of_month(), last)
            }
            Self::Last90Days => (back(89), today),
        }
    }

    /// The window for the current local day.
    pub fn range(self) -> Range {
        let (first, last) = self.days_on(jiff::ZonedDateTime::now().date());
        Range::custom_days(first, last)
    }
}

/// Local start-of-day `days_ago` days back, epoch ms (0 = today).
pub fn day_start_ms(days_ago: i64) -> i64 {
    let now = jiff::ZonedDateTime::now();
    now.start_of_day()
        .and_then(|d| d.checked_sub(jiff::SignedDuration::from_hours(days_ago * 24)))
        .map(|d| d.timestamp().as_millisecond())
        .unwrap_or_default()
}

/// Local start-of-day (epoch ms) of a civil date in the system time zone.
pub fn local_day_start(d: jiff::civil::Date) -> i64 {
    local_day_start_in(&jiff::tz::TimeZone::system(), d)
}

/// The civil date (system time zone) an epoch-ms instant falls on.
pub fn local_date(ms: i64) -> jiff::civil::Date {
    local_date_in(&jiff::tz::TimeZone::system(), ms)
}

fn local_day_start_in(tz: &jiff::tz::TimeZone, d: jiff::civil::Date) -> i64 {
    d.to_zoned_datetime(tz.clone())
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or_default()
}

fn local_date_in(tz: &jiff::tz::TimeZone, ms: i64) -> jiff::civil::Date {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(tz.clone()).date())
        .unwrap_or(jiff::civil::Date::constant(1970, 1, 1))
}

/// Local start-of-day of the epoch-ms instant (day-align a picker value).
pub fn start_of_local_day(ms: i64) -> i64 {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .and_then(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .start_of_day()
                .ok()
                .map(|d| d.timestamp().as_millisecond())
        })
        .unwrap_or(ms)
}

/// One trend bar's data: `date` is "YYYY-MM-DD" (or "HH:00" for the Today
/// range); `top` = the day's top-3 models by tokens, for the hover popup.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TrendBucket {
    pub date: String,
    pub events: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    pub top: Vec<(String, u64)>,
}

/// One day of the activity heatmap — all four metrics, so the tooltip and the
/// metric switch need no second query. `date` is "YYYY-MM-DD" (local day).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct HeatDay {
    pub date: String,
    /// Headline tokens: input + output + cache_read.
    pub tokens: u64,
    pub cost_usd: f64,
    pub events: u64,
    /// Sum of the events' `duration_ms` (NULL counts 0).
    pub duration_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OverviewVm {
    /// Always today — the tray tooltip and badges stay day-scoped regardless
    /// of the selected range.
    pub today: Totals,
    /// Aggregates for the selected `range`.
    pub span: Totals,
    pub all: Totals,
    pub range: Range,
    pub by_app: Vec<AppSummary>,
    /// Per-model totals in the same range — the pie's "按模型" dimension.
    pub by_model: Vec<ShareRow>,
    pub by_app_speed: Vec<ShareRow>,
    /// Trend buckets for the selected range: per local day, or per local hour
    /// for `Today` and single-day custom windows (`Range::hourly`). Each
    /// bucket carries its tooltip payload (top-3 models).
    pub daily: Vec<TrendBucket>,
    /// All tool names present in the ledger — the app-filter checkbox list
    /// must show tools even when the filter excludes them.
    pub apps: Vec<String>,
    /// Distinct display-model names scoped by the app filter — the model
    /// checklist. Same invariant: never hidden by the model filter itself.
    pub models: Vec<String>,
    pub quotas: Vec<QuotaRow>,
    /// Quota rows folded into one collapsible group per tool — the quota page
    /// renders these, the overview strip keeps using the flat `quotas`.
    pub quota_groups: Vec<QuotaGroupVm>,
    pub unpriced: Vec<(String, u64)>,
    /// Activity heatmap days — a fixed ~1-year window, independent of `range`
    /// but under the same tool/model filters.
    pub heat: Vec<HeatDay>,
    /// Local UTC offset "+HH:MM" for display.
    pub tz_offset: String,
    /// The device dimension: this device first, then paired LAN peers, each
    /// with its span totals for the range (under the tool/model filters,
    /// regardless of the device selection).
    pub devices: Vec<DeviceVm>,
    /// Device ids the aggregates above cover; `None` = all devices.
    pub device_filter: Option<Vec<String>>,
    /// Freshest quota per (app, account, window) across all devices — never
    /// summed; each row names the device that reported it.
    pub quotas_all_devices: Vec<crate::peer::merged::MergedQuota>,
    /// Device pairs that probably count the same usage (flagged, not deduped).
    pub device_warnings: Vec<crate::peer::merged::OverlapWarning>,
}

/// One device in the device dimension.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeviceVm {
    pub device_id: String,
    pub name: String,
    /// This device ("this Mac/PC").
    pub local: bool,
    /// Included by the current device filter.
    pub selected: bool,
    pub enabled: bool,
    pub last_seen_at: Option<i64>,
    pub last_pull_at: Option<i64>,
    pub last_error_code: Option<String>,
    /// Span totals for the selected range.
    pub span: Totals,
}

/// One collapsible section on the quota page: every window belonging to a
/// single tool, newest-most-relevant first.
#[derive(Debug, Clone, serde::Serialize)]
pub struct QuotaGroupVm {
    pub app: String,
    /// UI-facing tool name (`workbuddy` → `WorkBuddy`).
    pub display: String,
    /// Highest used_percent in the group — the header badge.
    pub worst_pct: Option<f64>,
    pub rows: Vec<QuotaRow>,
}

/// Human-readable label for a `window_kind` raw id (spec §6.9 windows).
pub fn quota_kind_label(kind: &str) -> &str {
    match kind {
        "5h_block" => "5 小时窗口",
        "weekly" => "每周限额",
        "monthly" => "每月限额",
        "credits" => "剩余点数",
        "billing_period" => "计费周期",
        "auto_pool" => "Auto 用量池",
        "api_pool" => "API 用量池",
        "session_ctx" => "会话上下文",
        other => other,
    }
}

/// App-id → display name for quota group headers (adapter registry names are
/// not reachable from the view model; keep the two in sync).
pub fn app_display(app: &str) -> &str {
    match app {
        "claude" => "Claude",
        "codex" => "Codex",
        "cursor" => "Cursor",
        "workbuddy" => "WorkBuddy",
        "codebuddy_ide" => "CodeBuddy",
        "codebuddy_cli" => "CodeBuddy CLI",
        "qoder" => "Qoder",
        "opencode" => "OpenCode",
        "zcode" => "ZCode",
        "grok" => "Grok",
        "devin" => "Devin",
        "minimax_code" => "MiniMax Code",
        "kimi_code" => "Kimi Code",
        "cline" => "Cline",
        "commandcode" => "Command Code",
        "gemini_antigravity" => "Antigravity",
        "dsh" => "DeepSeek Harness",
        "freebuff" => "Freebuff",
        "muse_code" => "Muse",
        other => other,
    }
}

/// Most pressing first: windows still running before expired ones, then by
/// used percent (unknown last). Stable, so ties keep the store's app/window
/// order. (The overview quota strip's ordering, shared by every shell.)
pub fn rank_quotas(rows: &[QuotaRow], now_ms: i64) -> Vec<QuotaRow> {
    let live = |q: &QuotaRow| q.resets_at.is_none_or(|t| t >= now_ms);
    let mut ranked = rows.to_vec();
    ranked.sort_by(|a, b| {
        live(b).cmp(&live(a)).then_with(|| {
            b.used_percent
                .partial_cmp(&a.used_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    ranked
}

/// Fold flat `latest_quotas` rows into per-app groups, ordered by app name.
pub fn group_quotas(rows: Vec<QuotaRow>) -> Vec<QuotaGroupVm> {
    let mut map: std::collections::BTreeMap<String, Vec<QuotaRow>> =
        std::collections::BTreeMap::new();
    for r in rows {
        map.entry(r.app.clone()).or_default().push(r);
    }
    map.into_iter()
        .map(|(app, rows)| QuotaGroupVm {
            display: app_display(&app).to_string(),
            worst_pct: rows.iter().filter_map(|r| r.used_percent).reduce(f64::max),
            app,
            rows,
        })
        .collect()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DetailVm {
    pub rows: Vec<EventRow>,
    pub total_events: u64,
    /// Event rows are always this device's — peers share aggregates only.
    pub device_id: String,
    pub device_name: String,
}

pub fn local_utc_offset() -> String {
    let secs = jiff::ZonedDateTime::now().offset().seconds();
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

/// `"+08:00"`/`"-05:30"` → signed milliseconds. `None` on malformed input —
/// callers format `local_utc_offset()` output or validate before use.
pub fn utc_offset_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 6
        || !matches!(b[0], b'+' | b'-')
        || b[3] != b':'
        || ![1, 2, 4, 5].iter().all(|&i| b[i].is_ascii_digit())
    {
        return None;
    }
    let ms = (s[1..3].parse::<i64>().ok()? * 60 + s[4..6].parse::<i64>().ok()?) * 60_000;
    Some(if b[0] == b'-' { -ms } else { ms })
}

impl OverviewVm {
    /// Recompute everything that depends on the range / tool / model filters
    /// from the in-memory cube — microseconds, no SQL. The range-independent
    /// extras (quotas, unpriced list, tz) stay as they are. `false` when the
    /// cube cannot answer exactly (see `Cube::overview_parts`); `self` is then
    /// untouched and the caller takes the SQL path.
    pub fn apply_cube(
        &mut self,
        cube: &crate::cube::Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
    ) -> bool {
        self.apply_cube_for(cube, range, apps, models, None)
    }

    /// [`OverviewVm::apply_cube`] under a device filter: also re-folds each
    /// device's span totals and selection (names and sync status stay as the
    /// last full load set them).
    pub fn apply_cube_for(
        &mut self,
        cube: &crate::cube::Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
    ) -> bool {
        let Some(p) = cube.overview_parts_for(range, apps, models, devices) else {
            return false;
        };
        let Some(spans) = cube.device_totals(range, apps, models) else {
            return false;
        };
        for d in &mut self.devices {
            d.span = spans
                .iter()
                .find(|t| t.device_id == d.device_id)
                .map(|t| t.span.clone())
                .unwrap_or_default();
            d.selected = devices.is_none_or(|f| f.contains(&d.device_id));
        }
        self.device_filter = devices.map(<[String]>::to_vec);
        self.range = range;
        self.today = p.today;
        self.span = p.span;
        self.all = p.all;
        self.by_app = p.by_app;
        self.by_model = p.by_model;
        self.daily = p.daily;
        self.apps = p.apps;
        self.models = p.models;
        self.heat = cube.heat_for(apps, models, devices);
        true
    }
}

impl Store {
    /// `overview`, but the aggregates come from `cube`; only the cheap
    /// range-independent extras are queried. Falls back to the SQL path when
    /// the cube declines. All devices.
    pub fn overview_from_cube(
        &self,
        cube: &crate::cube::Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
    ) -> Result<OverviewVm> {
        self.overview_from_cube_for(cube, range, apps, models, None)
    }

    /// [`Store::overview_from_cube`] under a device filter (`None` = all
    /// devices). When the cube declines (sub-day edges, hourly custom
    /// windows, stale "today") this device comes from the SQL path and the
    /// peers from [`crate::cube::Cube::peer_fold`] at hour precision.
    pub fn overview_from_cube_for(
        &self,
        cube: &crate::cube::Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
    ) -> Result<OverviewVm> {
        crate::fx::apply(self);
        let mut vm = if let Some(p) = cube.overview_parts_for(range, apps, models, devices) {
            let quotas = self.latest_quotas()?;
            OverviewVm {
                today: p.today,
                span: p.span,
                all: p.all,
                range,
                by_app: p.by_app,
                by_model: p.by_model,
                by_app_speed: p.by_app_speed,
                daily: p.daily,
                apps: p.apps,
                models: p.models,
                quota_groups: group_quotas(quotas.clone()),
                quotas,
                unpriced: self.unpriced_models()?,
                heat: cube.heat_for(apps, models, devices),
                tz_offset: local_utc_offset(),
                devices: Vec::new(),
                device_filter: None,
                quotas_all_devices: Vec::new(),
                device_warnings: Vec::new(),
            }
        } else {
            let local = cube.local_device().to_string();
            let include_local = devices.is_none_or(|d| d.contains(&local));
            let none: &[String] = &[];
            let mut vm =
                self.overview(range, if include_local { apps } else { Some(none) }, models)?;
            let peers = cube.peer_fold(range, apps, models, devices);
            merge_parts(&mut vm, peers);
            vm.apps = cube.app_names();
            vm.models = cube.model_names(apps);
            vm.heat = cube.heat_for(apps, models, devices);
            vm
        };
        vm.device_filter = devices.map(<[String]>::to_vec);
        vm.devices = self.device_vms(cube, range, apps, models, devices)?;
        vm.quotas_all_devices = crate::peer::merged::merged_quotas(self)?;
        vm.device_warnings = crate::peer::merged::overlaps(self)?;
        Ok(vm)
    }

    /// The device dimension with per-device span totals for `range`.
    fn device_vms(
        &self,
        cube: &crate::cube::Cube,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
        devices: Option<&[String]>,
    ) -> Result<Vec<DeviceVm>> {
        let (local_id, local_name) = crate::peer::local_device(self)?;
        let peers = crate::peer::devices::list(self)?;
        let spans: Vec<(String, Totals)> = match cube.device_totals(range, apps, models) {
            Some(t) => t.into_iter().map(|d| (d.device_id, d.span)).collect(),
            None => {
                let mut v = vec![(
                    local_id.clone(),
                    self.totals(range.start_ms(), range.end_ms(), apps, models)?,
                )];
                for id in cube.device_ids().iter().skip(1) {
                    let only = [id.clone()];
                    v.push((
                        id.clone(),
                        cube.peer_fold(range, apps, models, Some(&only)).span,
                    ));
                }
                v
            }
        };
        let span_of = |id: &str| {
            spans
                .iter()
                .find(|(d, _)| d == id)
                .map(|(_, t)| t.clone())
                .unwrap_or_default()
        };
        let selected = |id: &str| devices.is_none_or(|d| d.iter().any(|x| x == id));
        let mut out = vec![DeviceVm {
            span: span_of(&local_id),
            selected: selected(&local_id),
            device_id: local_id,
            name: local_name,
            local: true,
            enabled: true,
            last_seen_at: None,
            last_pull_at: None,
            last_error_code: None,
        }];
        for p in peers {
            out.push(DeviceVm {
                span: span_of(&p.device_id),
                selected: selected(&p.device_id),
                device_id: p.device_id,
                name: p.name,
                local: false,
                enabled: p.enabled,
                last_seen_at: p.last_seen_at,
                last_pull_at: p.last_pull_at,
                last_error_code: p.last_error_code,
            });
        }
        Ok(out)
    }

    pub fn overview(
        &self,
        range: Range,
        apps: Option<&[String]>,
        models: Option<&[String]>,
    ) -> Result<OverviewVm> {
        crate::fx::apply(self);
        let t0 = day_start_ms(0);
        let start = range.start_ms();
        let end = range.end_ms();
        let tz = local_utc_offset();
        let since = crate::cube::heat_since_ms();
        // Per-bucket × model rows fold into trend buckets carrying the
        // tooltip payload (events + top-3 models by tokens).
        let mut buckets: std::collections::BTreeMap<String, TrendBucket> =
            std::collections::BTreeMap::new();
        for r in self.bucket_models(start, end, range.hourly(), &tz, apps, models)? {
            let key = r.bucket.clone();
            let b = buckets.entry(key.clone()).or_insert_with(|| TrendBucket {
                date: key,
                events: 0,
                tokens: 0,
                cost_usd: 0.0,
                top: Vec::new(),
            });
            b.events += r.events;
            b.tokens += r.tokens;
            b.cost_usd += r.cost_usd;
            b.top.push((r.model, r.tokens));
        }
        let daily: Vec<TrendBucket> = buckets
            .into_values()
            .map(|mut b| {
                b.top.sort_by_key(|m| std::cmp::Reverse(m.1));
                b.top.truncate(3);
                b
            })
            .collect();
        let span = self.totals(start, end, apps, models)?;
        let quotas = self.latest_quotas()?;
        Ok(OverviewVm {
            today: self.totals(Some(t0), None, apps, models)?,
            span,
            all: self.totals(None, None, apps, models)?,
            range,
            by_app: self.by_app(start, end, apps, models)?,
            by_model: self.by_model(start, end, apps, models)?,
            by_app_speed: self.speed_by_app(start, end, apps, models)?,
            daily,
            apps: self.app_names()?,
            models: self.model_names(apps)?,
            quota_groups: group_quotas(quotas.clone()),
            quotas,
            unpriced: self.unpriced_models()?,
            heat: self.heat_days(apps, models, since)?,
            tz_offset: tz,
            devices: Vec::new(),
            device_filter: None,
            quotas_all_devices: Vec::new(),
            device_warnings: Vec::new(),
        })
    }

    pub fn detail(
        &self,
        page: i64,
        page_size: i64,
        apps: Option<&[String]>,
        models: Option<&[String]>,
    ) -> Result<DetailVm> {
        crate::fx::apply(self);
        let (device_id, device_name) = crate::peer::local_device(self)?;
        Ok(DetailVm {
            rows: self.events_page(page_size, page * page_size, apps, models)?,
            total_events: self.event_count(apps, models)?,
            device_id,
            device_name,
        })
    }
}

fn add_totals(t: &mut Totals, o: &Totals) {
    t.events += o.events;
    t.input_tokens += o.input_tokens;
    t.output_tokens += o.output_tokens;
    t.reasoning_tokens += o.reasoning_tokens;
    t.cache_read_tokens += o.cache_read_tokens;
    t.cache_write_tokens += o.cache_write_tokens;
    t.unclassified_tokens += o.unclassified_tokens;
    t.credits += o.credits;
    t.cost_usd += o.cost_usd;
    t.active_ms += o.active_ms;
}

fn cost_desc(a: f64, b: f64) -> std::cmp::Ordering {
    b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal)
}

/// Add peers' parts onto a (local) overview: totals sum, per-app and
/// per-model rows merge by name, trend buckets merge by key. A merged
/// bucket's top-3 is drawn from the local top-3 plus the peers' models.
fn merge_parts(vm: &mut OverviewVm, p: crate::cube::OverviewParts) {
    add_totals(&mut vm.today, &p.today);
    add_totals(&mut vm.span, &p.span);
    add_totals(&mut vm.all, &p.all);
    for a in p.by_app {
        match vm.by_app.iter_mut().find(|x| x.app == a.app) {
            Some(x) => {
                x.events += a.events;
                x.input_tokens += a.input_tokens;
                x.output_tokens += a.output_tokens;
                x.reasoning_tokens += a.reasoning_tokens;
                x.cache_read_tokens += a.cache_read_tokens;
                x.cache_write_tokens += a.cache_write_tokens;
                x.unclassified_tokens += a.unclassified_tokens;
                x.credits += a.credits;
                x.cost_usd += a.cost_usd;
            }
            None => vm.by_app.push(a),
        }
    }
    vm.by_app
        .sort_by(|a, b| cost_desc(a.cost_usd, b.cost_usd).then_with(|| a.app.cmp(&b.app)));
    for (rows, incoming) in [
        (&mut vm.by_model, p.by_model),
        (&mut vm.by_app_speed, p.by_app_speed),
    ] {
        for m in incoming {
            match rows.iter_mut().find(|x| x.name == m.name) {
                Some(x) => {
                    x.events += m.events;
                    x.tokens += m.tokens;
                    x.cost_usd += m.cost_usd;
                    x.speed_in += m.speed_in;
                    x.speed_out += m.speed_out;
                    x.speed_ms += m.speed_ms;
                    x.speed_est_ms += m.speed_est_ms;
                    x.prefill_in += m.prefill_in;
                    x.ttft_ms += m.ttft_ms;
                    x.decode_out += m.decode_out;
                    x.decode_ms += m.decode_ms;
                }
                None => rows.push(m),
            }
        }
        rows.sort_by(|a, b| cost_desc(a.cost_usd, b.cost_usd).then_with(|| a.name.cmp(&b.name)));
    }
    for b in p.daily {
        match vm.daily.iter_mut().find(|x| x.date == b.date) {
            Some(x) => {
                x.events += b.events;
                x.tokens += b.tokens;
                x.cost_usd += b.cost_usd;
                for (name, t) in b.top {
                    match x.top.iter_mut().find(|m| m.0 == name) {
                        Some(m) => m.1 += t,
                        None => x.top.push((name, t)),
                    }
                }
                x.top
                    .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                x.top.truncate(3);
            }
            None => vm.daily.push(b),
        }
    }
    vm.daily.sort_by(|a, b| a.date.cmp(&b.date));
}

/// Human formatting helpers shared by CLI and UI.
pub mod fmt {
    /// Exact token count with thousands separators — never abbreviated,
    /// users reconcile these numbers against vendor dashboards.
    pub fn tokens_exact(n: u64) -> String {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, c) in s.bytes().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(char::from(c));
        }
        out
    }

    /// Float with `prec` decimals then strip insignificant zeros/dot:
    /// trim_f(0.5,4)="0.5", trim_f(45.20,2)="45.2", trim_f(0.0,4)="0".
    /// prec=0 skips trimming so "180" never degrades to "18".
    pub fn trim_f(v: f64, prec: usize) -> String {
        let s = format!("{v:.prec$}");
        if !s.contains('.') {
            return s;
        }
        let t = s.trim_end_matches('0').trim_end_matches('.');
        if t.is_empty() { "0".into() } else { t.into() }
    }

    /// Process-wide display currency for money figures. The ledger stays
    /// USD end to end; the viewmodel build refreshes this slot from the
    /// store's cached rate (`fx::apply`) so formatting itself never does I/O.
    static DISPLAY: std::sync::OnceLock<std::sync::RwLock<MoneyDisplay>> =
        std::sync::OnceLock::new();

    #[derive(Clone, Debug, PartialEq)]
    pub struct MoneyDisplay {
        pub code: String,
        pub usd_to: f64,
    }

    fn display_slot() -> &'static std::sync::RwLock<MoneyDisplay> {
        DISPLAY.get_or_init(|| {
            std::sync::RwLock::new(MoneyDisplay {
                code: "USD".into(),
                usd_to: 1.0,
            })
        })
    }

    pub fn set_display(code: &str, usd_to: f64) {
        let mut d = display_slot()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        d.code = code.to_string();
        d.usd_to = if usd_to.is_finite() && usd_to > 0.0 {
            usd_to
        } else {
            1.0
        };
    }

    pub fn display() -> MoneyDisplay {
        display_slot()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Ledger USD rendered in the configured display currency.
    pub fn usd(v: f64) -> String {
        render(v, &display())
    }

    pub(crate) fn render(v: f64, d: &MoneyDisplay) -> String {
        if d.code == "USD" || d.usd_to == 1.0 {
            return money(v, "USD");
        }
        money(v * d.usd_to, &d.code)
    }

    fn money(v: f64, code: &str) -> String {
        let zero_dec = matches!(code, "JPY" | "KRW" | "VND" | "CLP");
        let prec = if zero_dec || v >= 100.0 {
            0
        } else if v >= 1.0 {
            2
        } else {
            4
        };
        format!("{}{}", prefix(code), trim_f(v, prec))
    }

    pub(crate) fn prefix(code: &str) -> String {
        match code {
            "USD" => "$",
            "CNY" | "JPY" => "¥",
            "EUR" => "€",
            "GBP" => "£",
            "KRW" => "₩",
            "HKD" => "HK$",
            "TWD" => "NT$",
            "CAD" => "CA$",
            "AUD" => "A$",
            "SGD" => "S$",
            "INR" => "₹",
            "RUB" => "₽",
            "CHF" => "CHF ",
            other => return format!("{other} "),
        }
        .to_string()
    }

    /// Compact count for scan-first reading — 万/亿 at >=10_000 with one
    /// trimmed decimal (64,425→"6.4万", 300,000→"30万"). Used where the
    /// number is ambient context (quota rows); exact counts stay in the
    /// tooltip for reconciliation against vendor dashboards.
    pub fn tokens_compact(n: u64) -> String {
        let trim = |v: f64| {
            let s = format!("{v:.1}");
            s.trim_end_matches(".0").to_string()
        };
        if n >= 100_000_000 {
            format!("{}亿", trim(n as f64 / 1e8))
        } else if n >= 10_000 {
            format!("{}万", trim(n as f64 / 1e4))
        } else {
            tokens_exact(n)
        }
    }

    pub fn tokens_total(t: &crate::store::Totals) -> u64 {
        t.input_tokens
            + t.output_tokens
            + t.cache_read_tokens
            + t.cache_write_tokens
            + t.unclassified_tokens
    }

    /// epoch ms → "MM-DD HH:MM" local.
    pub fn ts_short(ms: Option<i64>) -> String {
        let Some(ms) = ms else { return "—".into() };
        let Ok(t) = jiff::Timestamp::from_millisecond(ms) else {
            return "—".into();
        };
        t.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%m-%d %H:%M")
            .to_string()
    }

    /// epoch ms → "YYYY-MM-DD" local (custom-range bounds display).
    pub fn day(ms: Option<i64>) -> String {
        let Some(ms) = ms else { return "—".into() };
        let Ok(t) = jiff::Timestamp::from_millisecond(ms) else {
            return "—".into();
        };
        t.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d")
            .to_string()
    }

    /// epoch ms → "YYYY-MM-DD HH:MM:SS" local.
    pub fn ts_long(ms: Option<i64>) -> String {
        let Some(ms) = ms else { return "—".into() };
        let Ok(t) = jiff::Timestamp::from_millisecond(ms) else {
            return "—".into();
        };
        t.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string()
    }

    /// epoch ms → human "3h12m" countdown, "过期" when the instant has passed.
    pub fn until(ms: Option<i64>) -> String {
        let Some(ms) = ms else { return "—".into() };
        let diff = ms - crate::store::now_ms();
        if diff < 0 {
            return "已过期".into();
        }
        let m = diff / 60_000;
        if m >= 1440 {
            format!("{}d{}h", m / 1440, (m % 1440) / 60)
        } else if m >= 60 {
            format!("{}h{}m", m / 60, m % 60)
        } else {
            format!("{m}m")
        }
    }

    pub fn duration(ms: Option<i64>) -> String {
        let Some(ms) = ms else { return "—".into() };
        if ms >= 60_000 {
            format!("{}m{}s", ms / 60_000, (ms % 60_000) / 1000)
        } else if ms >= 1000 {
            format!("{}s", trim_f(ms as f64 / 1000.0, 1))
        } else {
            format!("{ms}ms")
        }
    }

    /// Throughput in tokens/s — "45.2 tok/s". One decimal keeps 0.4 and
    /// 4,000 distinguishable without growing the column.
    pub fn speed(tps: f64) -> String {
        format!("{} tok/s", trim_f(tps, 1))
    }
}

#[cfg(test)]
mod tests {
    use super::fmt;
    use super::*;
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    fn custom_spans_read_back_days_and_hours() {
        let utc = TimeZone::UTC;
        let d = date(2026, 10, 12);
        let r = Range::custom_days_in(&utc, date(2026, 10, 3), date(2026, 10, 9));
        assert_eq!(
            r.custom_day_span_in(&utc),
            Some((date(2026, 10, 3), date(2026, 10, 9)))
        );
        assert_eq!(
            r.hour_span_in(&utc),
            None,
            "multi-day windows have no hour span"
        );

        let r = Range::custom_hours_in(&utc, d, 18, 9);
        assert_eq!(r.custom_day_span_in(&utc), Some((d, d)));
        assert_eq!(r.hour_span_in(&utc), Some((9, 18)));
        assert_eq!(
            Range::custom_days_in(&utc, d, d).hour_span_in(&utc),
            Some((0, 23))
        );
        assert_eq!(
            Range::custom_hours_in(&utc, d, 23, 23).hour_span_in(&utc),
            Some((23, 23))
        );
        assert_eq!(Range::Week.custom_day_span_in(&utc), None);
        assert_eq!(Range::Today.hour_span_in(&utc), None);

        // DST fall-back day in New York: the 25-hour day still reads 0..=23.
        let ny = TimeZone::get("America/New_York").unwrap();
        let fall = date(2026, 11, 1);
        assert_eq!(
            Range::custom_days_in(&ny, fall, fall).hour_span_in(&ny),
            Some((0, 23))
        );
        assert_eq!(
            Range::custom_hours_in(&ny, fall, 1, 3).hour_span_in(&ny),
            Some((1, 3))
        );
    }

    fn quotas_rank_live_first_then_by_percent() {
        let q = |app: &str, pct: Option<f64>, reset: Option<i64>| QuotaRow {
            app: app.into(),
            account: None,
            captured_at: 0,
            window_kind: "weekly".into(),
            used: None,
            limit_value: None,
            used_percent: pct,
            resets_at: reset,
        };
        let rows = [
            q("expired-high", Some(99.0), Some(50)),
            q("live-low", Some(10.0), Some(200)),
            q("live-unknown", None, None),
            q("live-high", Some(80.0), None),
        ];
        let order: Vec<String> = rank_quotas(&rows, 100).into_iter().map(|r| r.app).collect();
        assert_eq!(
            order,
            ["live-high", "live-low", "live-unknown", "expired-high"]
        );
    }

    fn quick_ranges_are_monday_first_and_inclusive() {
        let thu = date(2026, 10, 15);
        let days = |q: QuickRange| q.days_on(thu);
        assert_eq!(
            days(QuickRange::Yesterday),
            (date(2026, 10, 14), date(2026, 10, 14))
        );
        assert_eq!(days(QuickRange::ThisWeek), (date(2026, 10, 12), thu));
        assert_eq!(days(QuickRange::ThisMonth), (date(2026, 10, 1), thu));
        assert_eq!(
            days(QuickRange::LastMonth),
            (date(2026, 9, 1), date(2026, 9, 30))
        );
        assert_eq!(days(QuickRange::Last90Days), (date(2026, 7, 18), thu));
        // Monday itself starts the week; January's "last month" crosses the year.
        let mon = date(2026, 10, 12);
        assert_eq!(QuickRange::ThisWeek.days_on(mon), (mon, mon));
        assert_eq!(
            QuickRange::LastMonth.days_on(date(2026, 1, 10)),
            (date(2025, 12, 1), date(2025, 12, 31))
        );
        for q in QuickRange::ALL {
            assert_eq!(QuickRange::from_key(q.key()), Some(q));
        }
        assert_eq!(QuickRange::from_key("nope"), None);
    }

    fn custom_days_are_inclusive_ordered_and_dst_safe() {
        let utc = TimeZone::UTC;
        let Range::Custom { start_ms, end_ms } =
            Range::custom_days_in(&utc, date(2026, 10, 1), date(2026, 10, 5))
        else {
            panic!("custom")
        };
        assert_eq!(end_ms - start_ms, 5 * 86_400_000);
        assert_eq!(local_date_in(&utc, start_ms), date(2026, 10, 1));
        assert_eq!(local_date_in(&utc, end_ms - 1), date(2026, 10, 5));
        assert_eq!(
            Range::custom_days_in(&utc, date(2026, 10, 5), date(2026, 10, 1)),
            Range::custom_days_in(&utc, date(2026, 10, 1), date(2026, 10, 5)),
        );
        let one = Range::custom_days_in(&utc, date(2026, 10, 3), date(2026, 10, 3));
        assert_eq!(one.end_ms().unwrap() - one.start_ms().unwrap(), 86_400_000);
        // US spring-forward: 2026-03-08 has 23 hours.
        let ny = TimeZone::get("America/New_York").unwrap();
        let r = Range::custom_days_in(&ny, date(2026, 3, 8), date(2026, 3, 8));
        assert_eq!(r.end_ms().unwrap() - r.start_ms().unwrap(), 23 * 3_600_000);
        let r = Range::custom_days_in(&ny, date(2026, 3, 7), date(2026, 3, 9));
        assert_eq!(
            r.end_ms().unwrap() - r.start_ms().unwrap(),
            (24 + 23 + 24) * 3_600_000
        );
        assert_eq!(local_date_in(&ny, r.end_ms().unwrap()), date(2026, 3, 10));
    }

    fn custom_hours_are_inclusive_and_end_at_midnight() {
        let utc = TimeZone::UTC;
        let d = date(2026, 10, 7);
        let day0 = local_day_start_in(&utc, d);
        let r = Range::custom_hours_in(&utc, d, 18, 9);
        assert_eq!(r, Range::custom_hours_in(&utc, d, 9, 18));
        assert_eq!(r.start_ms(), Some(day0 + 9 * 3_600_000));
        assert_eq!(r.end_ms(), Some(day0 + 19 * 3_600_000));
        assert!(r.hourly_in(&utc));
        // Last slot runs to the next local midnight; 0..=23 is the whole day.
        let full = Range::custom_hours_in(&utc, d, 0, 23);
        assert_eq!(full, Range::custom_days_in(&utc, d, d));
        assert!(full.hourly_in(&utc));
        let one = Range::custom_hours_in(&utc, d, 5, 5);
        assert_eq!(one.end_ms().unwrap() - one.start_ms().unwrap(), 3_600_000);
        // US fall-back: 2026-11-01 01:00 happens twice → the 1..=1 slot is 2h.
        let ny = TimeZone::get("America/New_York").unwrap();
        let r = Range::custom_hours_in(&ny, date(2026, 11, 1), 1, 1);
        assert_eq!(r.end_ms().unwrap() - r.start_ms().unwrap(), 2 * 3_600_000);
        let r = Range::custom_hours_in(&ny, date(2026, 11, 1), 0, 23);
        assert_eq!(r.end_ms().unwrap() - r.start_ms().unwrap(), 25 * 3_600_000);
        assert!(r.hourly_in(&ny));
    }

    fn hourly_only_for_today_and_single_day_windows() {
        let utc = TimeZone::UTC;
        assert!(Range::Today.hourly_in(&utc));
        assert!(!Range::Week.hourly_in(&utc));
        assert!(!Range::All.hourly_in(&utc));
        let two = Range::custom_days_in(&utc, date(2026, 10, 6), date(2026, 10, 7));
        assert!(!two.hourly_in(&utc));
    }

    fn local_date_round_trips_through_day_start() {
        for name in ["UTC", "America/New_York", "Asia/Shanghai"] {
            let tz = TimeZone::get(name).unwrap();
            for d in [
                date(2026, 1, 1),
                date(2026, 3, 8),
                date(2026, 11, 1),
                date(2026, 12, 31),
            ] {
                assert_eq!(local_date_in(&tz, local_day_start_in(&tz, d)), d);
            }
        }
    }

    fn tokens_exact_groups() {
        assert_eq!(fmt::tokens_exact(0), "0");
        assert_eq!(fmt::tokens_exact(999), "999");
        assert_eq!(fmt::tokens_exact(1_000), "1,000");
        assert_eq!(fmt::tokens_exact(1_730_848_235), "1,730,848,235");
        assert_eq!(fmt::tokens_exact(13_101_054_884), "13,101,054,884");
        assert_eq!(fmt::tokens_compact(9_999), "9,999");
        assert_eq!(fmt::tokens_compact(10_000), "1万");
        assert_eq!(fmt::tokens_compact(64_425), "6.4万");
        assert_eq!(fmt::tokens_compact(300_000), "30万");
        assert_eq!(fmt::tokens_compact(1_730_848_235), "17.3亿");
    }

    fn trim_f_strips_insignificant_zeros() {
        assert_eq!(fmt::trim_f(0.5, 4), "0.5");
        assert_eq!(fmt::trim_f(0.0038, 4), "0.0038");
        assert_eq!(fmt::trim_f(0.0, 4), "0");
        assert_eq!(fmt::trim_f(45.20, 2), "45.2");
        assert_eq!(fmt::trim_f(45.25, 2), "45.25");
        assert_eq!(fmt::trim_f(180.0, 0), "180"); // prec=0 must not eat integer zeros
        assert_eq!(fmt::trim_f(100.0, 1), "100");
        assert_eq!(fmt::trim_f(2.0, 1), "2");
        assert_eq!(fmt::trim_f(0.00004, 4), "0"); // below precision → clean zero
    }

    fn usd_trims_trailing_zeros() {
        assert_eq!(fmt::usd(0.0), "$0");
        assert_eq!(fmt::usd(0.5), "$0.5");
        assert_eq!(fmt::usd(0.01), "$0.01");
        assert_eq!(fmt::usd(0.0038), "$0.0038");
        assert_eq!(fmt::usd(45.2), "$45.2");
        assert_eq!(fmt::usd(45.25), "$45.25");
        assert_eq!(fmt::usd(180.0), "$180");
    }

    // `render` is pure (the global display slot is never written in tests —
    // parallel tests read it via `usd`), so conversion gets exercised here.
    fn render_converts_ledger_usd_into_display_currency() {
        let cny = fmt::MoneyDisplay {
            code: "CNY".into(),
            usd_to: 7.1,
        };
        assert_eq!(fmt::render(10.0, &cny), "¥71");
        assert_eq!(fmt::render(0.5, &cny), "¥3.55");
        assert_eq!(fmt::render(0.0, &cny), "¥0");
        let jpy = fmt::MoneyDisplay {
            code: "JPY".into(),
            usd_to: 155.0,
        };
        assert_eq!(fmt::render(1.0, &jpy), "¥155"); // zero-decimal currency
        let identity = fmt::MoneyDisplay {
            code: "CNY".into(),
            usd_to: 1.0,
        };
        assert_eq!(fmt::render(45.2, &identity), "$45.2"); // unknown rate → ledger USD
    }

    fn money_prefix_falls_back_to_iso_code() {
        assert_eq!(fmt::prefix("HKD"), "HK$");
        assert_eq!(fmt::prefix("BRL"), "BRL ");
    }

    fn quota_groups_fold_per_app() {
        use crate::store::QuotaRow;
        let row = |app: &str, kind: &str, pct: Option<f64>| QuotaRow {
            app: app.into(),
            account: None,
            captured_at: 0,
            window_kind: kind.into(),
            used: None,
            limit_value: None,
            used_percent: pct,
            resets_at: None,
        };
        let groups = super::group_quotas(vec![
            row("workbuddy", "session_ctx", Some(21.5)),
            row("codex", "weekly", Some(3.0)),
            row("codex", "5h_block", Some(81.0)),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].app, "codex");
        assert_eq!(groups[0].rows.len(), 2);
        assert_eq!(groups[0].worst_pct, Some(81.0));
        assert_eq!(groups[0].display, "Codex");
        assert_eq!(groups[1].app, "workbuddy");
        assert_eq!(super::quota_kind_label("session_ctx"), "会话上下文");
        assert_eq!(super::quota_kind_label("brand_new_kind"), "brand_new_kind");
    }

    fn range_roundtrip() {
        for r in super::Range::LIST {
            assert_eq!(super::Range::from_key(r.key()), r);
            assert_eq!(super::Range::from_label(r.label()), r);
        }
    }

    #[test]
    fn custom_day_and_hour_spans_with_dst() {
        custom_spans_read_back_days_and_hours();
        custom_days_are_inclusive_ordered_and_dst_safe();
        custom_hours_are_inclusive_and_end_at_midnight();
    }

    #[test]
    fn quick_ranges_and_range_roundtrips() {
        quick_ranges_are_monday_first_and_inclusive();
        range_roundtrip();
    }

    #[test]
    fn hourly_detection_and_local_date_roundtrip() {
        hourly_only_for_today_and_single_day_windows();
        local_date_round_trips_through_day_start();
    }

    #[test]
    fn token_and_float_formatting() {
        tokens_exact_groups();
        trim_f_strips_insignificant_zeros();
    }

    #[test]
    fn money_formatting_and_currency_render() {
        usd_trims_trailing_zeros();
        render_converts_ledger_usd_into_display_currency();
        money_prefix_falls_back_to_iso_code();
    }

    #[test]
    fn quota_ranking_and_grouping() {
        quotas_rank_live_first_then_by_percent();
        quota_groups_fold_per_app();
    }
}
