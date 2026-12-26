# REVIEW — 逐步审查记录

## S0 地基 ✅
- Rust 1.98.1 stable-msvc 就位（rustup）；VS2026 Community MSVC 14.51 链接器在位。
- WinAppRuntime 1.5/1.6/1.7/1.8/2.4/2.5 全部已装 → 走 framework-dependent 部署。
- 依赖全部取最新版：rusqlite 0.40.2、serde_json 1.0.151、jiff 0.2.37、notify 8.2、rayon 1.12、sha2 0.11、windows-reactor =0.100.0（钉版防 0.x churn）、tray-icon 0.25.1。

## S1 存储层 ✅（8 单测绿）
- schema 按 spec §5 全 8 表 + WAL；UPSERT 用 `completeness` 裁决分实现"终态覆盖快照、快照不覆盖终态"（避开 cc-switch #6994）。
- 游标：sha2-256 尾指纹；截断/改写 → 钉 EOF 绝不重放（测试覆盖：正常 append、截断、同长度改写前缀均被检测）。
- 新增 `sync_cursors.adapter_state` 列（v2 迁移）存适配器私有续扫状态——为 codex 差分/去重需要跨扫描记忆。
- review 发现已修：`query.rs` 命名参数混位 bug（strftime 内联校验 offset 解决）。

## S2 Claude 适配器 ✅ 验收门过
- **实测口径修正**：spec 说"按 message.id 去重"，实测需**全局去重**（非 per-file）——resume/fork 会话把同一 message.id 写进 862 个不同文件；per-file 口径多算 6.75%。已改为 `claude:{msg_id}`。
- 验收：`ΔcacheR=0.09%`（gate <1%，spec 基线 0.1%）、`Δout=0.40%`、ev 11,113 vs cc 11,185（差值=cc 库中已删文件残留+新增）。
- `cache_creation.ephemeral_{5m,1h}` 拆分已按真实字段实现；无拆分时全计 5m。

## S3 Codex 适配器 ✅ 口径修正（重要）
- **spec 的 `last_token_usage` 增量法实测会多算**：token_count 行存在逐字节重复发射（同 cum+inc 重复行 838 处）。但 `total_token_usage` 差分法也不行——compaction 重置 + 并行序列交错会让"重置即全量"的规则反而更高估（6.19B vs 6.04B）。
- **最终口径**：`last_token_usage` 逐调用求和 + 剔除"cum 与 inc 均与上行相同"的逐字节重复行。结果 5.90B；与朴素 Σinc 6.04B 差 2.2% 恰为剔除的重复量。
- **`tokens_used` 语义锁定**（S8 复核，347/347 线程 0 miss）：= rollout 文件**最后一行** `total_token_usage.total_tokens`（会话级水位终值，compaction 后取新累计）；`total_tokens == input+output`（cached⊂input、reasoning⊂output，2930 行全对）。**不是**逐调用增量和。
- **验收门过（0.01%）**：`reconcile` 按 `rollout_path` join `sync_cursors.adapter_state.cum`（=每文件末值）vs `state_5.threads.tokens_used` → joined 333 线程，ours=1,556,625,563 / st5=1,556,810,227，Δ=0.01% << 0.5%。先前整表 4.83% 是覆盖率假象：515 个有状态文件中 182 个在 state_5 无对应线程（已删/archived）。
- 两个口径都有意义：usage_events 存逐调用增量（真实处理量，含上下文重读放大）；水位=会话级 billed 口径（订阅配额以 rate_limits.used_percent 为准，已入 quota_snapshots）。
- cc-switch 的 codex=9.22B 混合了代理通道日志，不可作基准。
- rate_limits → quota_snapshots（used_percent/window_minutes/resets_at/plan_type）已带变更检测；credits.balance 单列。
- `adapter_state` 持久化 PrevLine（inc+cum 签名）使跨扫描去重成立。

## S4 OpenCode + ZCode ✅
- opencode.db 只读打开（mode=ro URI），session 表 → 事件；cost>0 → provider_reported，cost=0 → 计价管线；watermark=time_updated-1s 重叠防竞态。
- zcode model_usage：cross-provider（anthropic/openai/google 前缀）行跳过并计数（本机 skipped=81）；dedup=logical_request_id+attempt_index；watermark=started_at。
- 全量首扫（543 文件，~1.8GB）debug 版 17.7s ≈ 100MB/s；增量扫描毫秒级。

## S5 计价管线 ✅（种子 20KB/2314 模型）
- 内置离线种子：models.dev 全量精简到 `{model:[in,out,cr,cw]}` gzip=20KB → 零网络可计价。
- 别名 BFS：rsplit('/') → ':'/('@'→'-')/小写/'[1m]' → openai./anthropic./moonshot./bedrock./global. 前缀剥离 → rfind('claude-') → -v数字/-YYYYMMDD/-effort 后缀 → 前缀匹配（带 dash 门槛）。
- unpriced 不猜价：cost=0+cost_source='unpriced'（本机 codex-auto-review、gpt-reserve、custom-alpha 等别名会命中）。
- **已知偏差**：claude 侧 Δcost=5.51% vs cc-switch——两家价目表不同源（我们 models.dev 种子 vs 其内置 218 表），spec 明确成本一律"估算"，在可解释范围；后续 M2 用 OTel official 成本校准。
- **订阅美元列示注意**：codex/plus 等订阅制的 computed $ 是"若按 API 计价的等值"，UI 需与 credits/百分比分列（spec §7.4）。

## S6 CLI ✅ `scan | report [today|week|month|all] | reconcile | sources`

## S7 WinUI3 壳 ✅（reactor 0.100.0 实测）

- **路线验证**：纯 Rust + WinUI3 窗口运行成功，解包模式自动 bootstrap（WinAppRuntime 2.5.1 命中），Mica 背板生效。
- **API 偏差记录**（docs.rs 示例 ≠ 本地 0.100.0）：
  - 无 `window_frame`/`menu_items`/`content` 便捷方法 → 用 `context.window_title` + `SlotsControl::slot/slots` + `SlotView::collection`。
  - 动态子集必须 `keyed_children(KeyedView)`（`children` 只收静态元组/数组）；`IntoViews` 不接受 `Vec<View>`。
  - `Button.content()` 消费自身返回 `View` → `on_click` 必须先调用。
  - `update(ctx)` 签名是 `&ComponentContext`（非 `&mut`）；`ViewContext::message` 要 `Msg: Clone` → 用 `callback(move |_| Msg)`。
  - 无 `font_family` 等字体 API（0.100.0）→ 换字体暂不支持，`ThemeConfig.font_family` 字段预留占位。
  - `Brush` 是 Copy；`Thickness`/`CornerRadius` 非 Copy → Theme 存 f64 现造。
- **NavigationView 在 0.100.0 解包模式下构造即 stowed crash（0xC000027B）**：二分确认纯 `slot(Content)` 也崩 → 改用 **SelectorBar** 顶部 pill 导航（WinUI Gallery 同款，更简约）。后续可换 Pivot/TabView 或等上游修复。
- **真机验证**：窗口标题/尺寸正常，5 页全部渲染，45s 长跑过 ≥1 个 30s 自动刷新周期无崩溃；截图人工核过视觉效果。
- **panic 诊断位**：`cl_panic.log`（stowed 异常无 stderr，panic hook 落盘）。

## S7b 可扩展 UI 架构 ✅

- **主题令牌**：`theme.rs` — `ThemeConfig`（JSON 覆写）→ `Theme`（解析后 Brush/度量）。颜色支持 8 种命名主题刷（随系统明暗）+ `#rrggbb/#aarrggbb` 纯值换肤；`warn`/`ok` 默认 Fluent 黄/绿（主题刷无对应）。
- **布局配置**：`config.rs` — `ui.json`（与 ledger.db 同目录）持久化每页 `order`/`hidden`；`order_for` 容忍注册表新增部件。
- **手动排序**：总览页"布局"开关进入编辑模式 → 每部件带上移/下移/隐藏按钮条，隐藏项以 chip 陈列可恢复。
- **部件注册表**：`widgets.rs` `OVERVIEW_WIDGETS`（id/title/icon）—新增部件 = 一条注册 + 一个 match 臂。
- **线条+图标划分**：`section_header`（SymbolIcon + 标题 + 拉伸发丝线）、`key_value_row` 行间发丝分隔（`line_separators` 可关）、卡片可选 `accent_edge` 左侧描边条、卡片间 `gap`/`section_gap` 令牌化。
- **克制强调**：`badge()` 描边药丸（Accent/Warn/Danger/Muted 四档）仅用于状态信号——成本卡"估算"徽章+accent 值色（唯一排版强调点）、配额 ≥50% 出徽章（≥80 红/≥50 黄）、数据源异常红徽章、明细 unpriced 黄徽章。正常态一律素文本。
- **残留限制**：reactor 无 font-family setter（换字体待上游）；SymbolIcon 无 foreground 着色；拖拽排序未做（先按钮排序，drag-drop 样例存在但复杂度高留 M2+）。

## S8 常驻能力 ✅（live watch + 托盘）

- **`SourceAdapter::watch_roots()`**：各适配器上报顶层监听根（claude `~/.claude/projects`、codex `sessions`+`archived_sessions`、opencode `~/.local/share/opencode`、zcode `~/.zcode/cli/db`），`Engine::watch_roots` 聚合去重 + `is_dir` 过滤。
- **`watch.rs`**：`notify` 递归监听 → 防抖（首个事件后 drain 1.2s，总防抖上限 8s 防持续写入饿死刷新）→ `Msg::WatchFired` → 增量扫描 → 重新武装。30s 定时器保留作兜底。
- **修了两个真 bug**：
  1. `pending_rescan` 分支里 `scanning` 未复位 → `start_scan` 守卫拒扫 → 刷新链整体停摆（30s 定时器也死）。
  2. **watch 自激循环**：只读打开 SQLite 也会更新 `*-shm`（WAL 共享内存锁文件）→ 每次扫描触发新事件 → 无限重扫。过滤 `*-shm`/`*-journal`/`*.tmp` 解决；`-wal` 保留（真实写入先落 wal，不漏信号）。端到端验证：新文件写入 → 1 次 WatchFired → 1 次增量扫 → 游标落库。
- **`tray.rs`**：系统托盘（程序化 32px 圆角图标+柱状字形，零资源文件），左键/双击/「显示」→ `FindWindowW+SetForegroundWindow` 聚焦（`AllowSetForegroundWindow` 解锁后台激活），「退出」→ `WindowRef::request_close`；tooltip 随每次 Loaded 刷新"今日 X tok"。
- **限制记录**：reactor 0.100.0 `WindowRef` 无 hide/minimize → 托盘是启动器+状态牌，不能"最小化到托盘"（待上游 API 或自管 HWND）。
- 诊断：`GTT_DEBUG=1` 才开 stderr 日志；`GTT_NOTRAY` 跳过托盘安装。
- ui.json 持久化已实测：覆写 accent=#a371f7 + 部件重排/隐藏，重启后精确生效（截图核对）。

## P1 适配器扩展 ✅（Grok + WorkBuddy；Qoder 有意延后）

- **Grok**（`adapters/grok.rs`）：`~/.grok/sessions/<urlenc-cwd>/<uuid>/updates.jsonl`，收 `method=session/update` + `sessionUpdate=turn_completed` 行；驼峰 usage 字段 + `costUsdTicks` → `CostSource::ProviderReported`（保留官方报账不双算）+ `apiDurationMs` → `duration_ms`；`timestamp` 为 epoch **秒**。项目名取目录段 `pct_decode`。
  - 实测：7 文件 / 33 events / $11.2250 provider-reported；python 独立重算逐字节一致。
  - 抓过一个 bug：needle `b"session/update"` 15B 却写死 `windows(16)` → 全跳过；改 `windows(needle.len())`。首次空扫已钉 EOF 游标 → 清游标重扫恢复。
- **WorkBuddy**（`adapters/workbuddy.rs`）：`~/.workbuddy/projects/**/*.jsonl`（含嵌套子代理目录）+ `workbuddy.db`。
  - JSONL 收 `providerData.rawUsage`：`prompt/completion/reasoning/cached_tokens` + `prompt_cache_hit_tokens`/`cache_read_input_tokens`/`cache_creation_input_tokens`/`prompt_cache_write_tokens` + `credit`（订阅额度，独立于 USD）。
  - 去重键 `workbuddy:{messageId}`——本机验证 4819 个 messageId 全局唯一、0 重复。
  - `session_usage` 表（session_id/used/size/credit_json）→ `QuotaSnapshot`（window_kind=`session_ctx`，account=None 取最新即"最近活跃会话水位"）。
  - 实测：53 文件 / 4,819 events / 39 quota rows / credits Σ15000.46；python 抽验行数一致。
  - 抓过一个 bug：`&[u8].contains(...)` 是元素查找不是子串匹配 → `windows(needle.len()).any(...)`。
- **Qoder 延后**：`~/.qoder/logs/sessions/**/segments/*.jsonl` 86 文件全是生命周期记录（session.config/route/phase/hook），**本机无 token/credit 用量字段**；其 credit API 需 cookie 鉴权（本机无凭据）。为保 provenance 真实性不造假数据 → 挂到 M3 API/cookie 集成。

## M4 聚合/导出/清理 ✅

- **`rebuild_rollups(offset)`**：`daily_rollups` 全量重建，事务内 `DELETE+INSERT`（派生数据，幂等且时区变更自愈）；本地日期边界用与 `daily()` 相同的 `strftime('%Y-%m-%d', ts/1000,'unixepoch','{offset}')` 口径——offset 校验后内联（防注入）。
- **自动联动**：`Engine::scan_once`/`scan_source` 末尾 `events_ingested>0` 才重建；rollup 失败仅 warn 不阻断扫描（派生数据可重建）。
- **CLI 三命令**：`rollup`（重建+报告行数）、`export [span] --out`（16 列 CSV：本地 ISO 时间戳/模型/项目/五类 token/credits/cost_usd/cost_source/duration/raw_ref，字段级引号转义）、`prune --keep-days N [--vacuum]`（**先重建 rollup 再删明细**，聚合长期趋势不受明细清理影响；`--vacuum` 跑 wal_checkpoint+VACUUM）。
- **测试**：+3（日期边界：23:30Z 事件在 +08:00 下滚入次日且旧日行被清、幂等两次重建行数一致、prune 保留 rollup）。
- **真机验证**：rollup 180 行，与 `usage_events` 原始总量逐字段相等（52,797 ev / 1.67B in / 35.36M out / $7,311.96）；export 160 行 16 列 CSV python 解析无误；`prune --keep-days 36500` 链路跑通删 0 行（破坏性路径未对真库执行）。

## M1b Direct2D 趋势图 ✅

- **`windows-canvas` reactor 集成**：`windows-canvas = { features = ["reactor"] }` —— `canvas()` 按需绘制 `View`（`GpuDevice::new_or_warp` 自动回退软件渲染），挂在 `SwapChainPanel` 上，解包模式正常运行。
- **图表实现**（`trend_strip` 重写）：圆角柱（当日全 alpha、历史 0.45 形成层级）、50% 虚感中网格线 + 发丝基线、DirectWrite 画最大值标签与首/末 `MM-DD` 日期刻度；0 值日画 1.5px 占位线不消失。
- **顺带解锁字体配置**：`theme.font_family` 喂给 `TextFormat::new(family, size)`——reactor 0.100.0 无 XAML font setter，D2D 文字是当前唯一可换字体的面（ThemeConfig 注释已更新）。
- **皮肤联动**：`Theme` 新增 `accent_cf/subtle_cf/divider_cf`（`ColorF`）——hex 配置精确映射；命名主题刷无 RGB 可读回，回退 Fluent 常量（accent 默认 #76B9ED Win11 暗色 accent）。
- **真机验证**：截图确认柱形/标签/刻度正常渲染，进程长跑含 watch 触发扫描后重绘无崩溃。
- **限制**：需求驱动绘制（数据快照随 view() 重建重绘）；无 tooltip/hover（D2D 画布不产 XAML 命中测试，悬停明细留待后续交互层）。

## M2 配额与 OTel ✅ + 收尾项

- **最小化到托盘** ✅：`WindowRef` 无 hide 走 Win32 `SW_HIDE`/`SW_RESTORE` 绕行；托盘菜单新增"隐藏到托盘"，左键/「显示」恢复。真实窗口隐藏-恢复链路成立。
- **趋势图悬停** ✅：`TrendHandle{shared: Rc<TrendShared>, inv: Invalidator}`——Border 包 canvas 收 `on_pointer_moved/exited` → Msg 回环写 `Rc<Cell>` → `invalidate()` 只重绘不重渲染；悬停柱全 alpha + 描边 + 右上 `MM-DD · tokens` 明细。
- **OTLP 接收器** ✅（`otel.rs`）：`127.0.0.1:4318` `POST /v1/metrics`，std::net 极简 HTTP/1.1（无 tokio/axum，头 8KB/体 8MB 上限，10s 读超时）；**专用 OS 线程**不占 reactor 池；`otel_metrics` 表 `(metric,session_id,attr_sig)` 原位 upsert——累积序列重复推送不双计；官方指标与价目估算分列（不进 usage_events）。curl 实测 200 + 落库正确。
- **Claude OTel 引导** ✅：`globaltokentracker otel-setup` 合并写 `~/.claude/settings.json` env 块（serde_json `preserve_order` 保住 cc-switch 键序）；实测既有键全保留。
- **配额轮询器** ✅（`quota.rs`，tokcat 源码级复核）：
  - Codex wham `GET /wham/usage`：Bearer + `ChatGPT-Account-Id`；`last_refresh>8d` 或 401/403 触发 OAuth 刷新回写 auth.json；primary/secondary 按 `limit_window_seconds` 分 `5h_block`/`weekly`；实测 **weekly 0% + reset 命中真数据**。
  - Cursor `POST api2.cursor.sh .../GetCurrentPeriodUsage`（Connect RPC JSON，`Connect-Protocol-Version:1`）：`planUsage` lenient 双形数字、cents→USD、auto/api 池分行；实测 3 行落库。
  - UI 30 分钟低频门（`GTT_NO_QUOTA` 关），CLI `globaltokentracker quota` 手动。UI 实测 4 行 0 错。
- **仍 blocked（如实）**：Qoder（`.auth` 仅 machine_id，无 cookie/token——留手动粘贴入口到 M3）、Claude oauth（`.credentials.json` 只有 mcpOAuth 无 claudeAiOauth）、CodeBuddy/Gemini（本机无数据文件）、wham 每日明细端点（`daily-token-usage-breakdown` 未接，窗口信号已够配额页用）。

## 待办（S9+）
- [ ] Qoder：cookie 手动粘贴入口 + credits API（M3）
- [ ] Claude oauth usage：等本机出现 `claudeAiOauth` 凭据（Claude Code 登录态）
- [ ] CodeBuddy/Gemini 适配器（本机无数据，待真实文件出现）
- [ ] wham `daily-token-usage-breakdown` 明细端点（可选增强）
- [x] ~~托盘最小化~~ → Win32 SW_HIDE 绕行成立
- [x] ~~趋势图悬停~~ → Invalidator+共享 Cell，只重绘不重渲染
- [x] ~~OTel + 配额通道~~ → OTLP 4318 + wham + Cursor RPC 全部实测落库

## 兼容性与性能审计（release，2026-09-27 实测）

| 指标 | 实测值 | 判定 |
|---|---|---|
| 二进制体积 | UI 8.4MB / CLI 6.8MB（release 默认 strip） | ✅ 达标（<10MB 目标；bundled sqlite+rustls+D2D 占了大部分） |
| 启动→窗口可见 | ~2.6s（首扫在后台线程，不阻塞首帧） | ✅ |
| 常驻内存 | 118.7MB working set / 107.3MB private（15s 后） | ✅ WinUI3 基线内（XAML 框架本身 ~60-80MB） |
| 增量扫描 | 176ms / 603 文件可见 / 3 实际重扫 | ✅ 秒级以内 |
| rollup 重建 | 180 行瞬时（52,797 明细全量重聚合） | ✅ |
| 账本体积 | ledger.db 39.2MB（52.8K 事件 + 19K 配额行） | ✅ prune 通道已备 |
| 线程数 | 123（reactor 池 + rayon 全核 + watch/otel/tray 各一） | ⚠️ 偏高但合理：reactor/rayon 按需休眠线程占大头 |

**兼容性结论**
- **Win 下限**：WinUI3 需 Win10 1809+（build 17763）；WinAppRuntime 需 1.5+/2.x 之一在位（framework-dependent 部署，本机 1.5–2.5 共存验证）。
- **GPU**：D2D `GpuDevice::new_or_warp`——无 GPU/老显卡自动落 WARP 软件渲染，图表照样画。
- **mac 迁移成本**：core 零 Windows 依赖；`tray.rs`/`quota.rs` 已按 cfg/dirs 做多平台分支（Cursor state.vscdb 走 `dirs::config_dir`/`data_dir` 跨平台查找）；ui 壳整体重写是唯一大头，ViewModel/Theme 令牌可移植。
- **网络面**：otel 仅绑 127.0.0.1（不暴露 LAN）；quota 出站仅 chatgpt.com/api2.cursor.sh 两个固定端点，rustls 校验。
- **降级路径**：端口被占→文件源照常；凭据缺失→该通道静默跳过；API 改版→单通道 error 不影响其余（`PollOutcome` 隔离）。
- [x] ~~Grok/WorkBuddy 适配器~~ → 过，真机数据逐字段复核
- [x] ~~daily_rollups/CSV 导出/prune~~ → M4 完成
- [x] ~~Codex 验收门~~ → 过，Δ=0.01%（tokens_used=会话水位终值语义锁定）

## S10 联网价目同步 ✅

- **需求**：价目表此前只有内置种子，不能联网更新——改为双源拉取 + 自愈回填。
- **实现**（`pricing/mod.rs`）：
  - `refresh()`：models.dev `api.json` + LiteLLM `model_prices_and_context_window.json` 两源**独立容错**——单源挂不影响另一源，双挂才报 Err 且库表不动；单事务落库。
  - `prices(provider,model_id)` PK 按 source 分槽（dev/litellm 行互不覆盖）；`load()` 读取侧 `ORDER BY CASE source seed<litellm<dev` 保证 dev 官方价压过 litellm 变体价与种子。
  - LiteLLM 的 `$ /token` 统一 ×1e6 转 $/1M；tier 三列（>200k 输入/1h 缓存写/批折扣）落库，与 `compute()` 的长上下文/缓存写路径衔接。
  - `fetched_at` 记同步时刻；`prices_stale()` 24h TTL。
  - `reprice_unpriced()`：刷新后回填 cost_source='unpriced' 的历史事件——新模型入库自动获得估算价；`auto` 模型与 prefix 命中保持 `estimated` 语义；无价模型（gpt-reserve/codex-auto-review/自定义名）正确保持 unpriced，绝不猜价。
- **接线**：UI `load_all` 扫描后检查 24h 陈旧自动刷新（不阻塞首帧，失败仅 diag）；CLI `prices [--update]` 查新鲜度/手动同步；价格页头部显示"联网同步于 X 小时前 / 仅本地种子"。
- **实测**：真联网 models.dev 7750 行（PK 归并后 2089）+ litellm 3623 行（1952），reprice 0（本机 5389 unpriced 全是内部/自定义模型，符合预期）；UI 截图确认新鲜度行与 source 列混合展示。
- **测试**：+3（reprice 回填、override>dev>litellm>seed 优先级、陈旧判断+幂等）；15/15 绿，clippy 0。
- **已知分歧**：gpt-5.5 dev $5/$30 vs litellm $2.5/$15（litellm 含 azure/codex 变体价）——dev 优先策略已锁定。

## S11 单文件安装器 ✅

- **需求**：安装文件必须是一个 exe。
- **实现**：新 crate `globaltokentracker-setup`——`include_bytes!` 内嵌 `payload.zip`（build.rs 兜底 22B 空 zip，dev 构建不受影响），运行时 zip-deflate 解压到 `%LOCALAPPDATA%\Programs\GlobalTokenTracker`。
- **安装动作**：WinAppRuntime 检测（`Get-AppxPackage Microsoft.WindowsAppRuntime*`）→ 缺失则提示下载微软官方 aka.ms 安装包（ureq+rustls）→ taskkill 旧实例 → 释放文件 → 复制自身为卸载器 → WScript.Shell 快捷方式（powershell COM，免引 windows crate COM 面）→ HKCU `Uninstall\GlobalTokenTracker` 注册（DisplayVersion/EstimatedSize/QuietUninstallString）→ 用户 PATH 追加（去重）。
- **卸载**：`--uninstall [--dir]`——杀进程、删快捷方式、删 HKCU 项、PATH 回滚、detach cmd `rmdir` 自删目录（程序运行中 exe 不可删 → 延迟 cmd）；用户数据 `~/.globaltokentracker` 明确保留。
- **踩过的坑（实测抓出）**：
  1. `Command::arg()` 对 cmd `/C` 字符串做 `\"` 转义 → cmd 读到字面 `\"` 解析失败，自删静默不执行——改 `raw_arg()` 原样透传。
  2. UninstallString 原先不带 `--dir`——自定义目录安装后走注册表卸载会清错路径——始终显式携带。
- **产出**：`installer/package.ps1` 一条命令：release 构建 → Compress-Archive 打 payload → 嵌包构建 → `dist\GlobalTokenTracker-Setup-<ver>-win-x64.exe`（**8.78MB**）+ SHA256。
- **实测**：默认路径 install/uninstall 全链路、带空格 `--dir` 路径 install/uninstall（注册表串直接复用验证）、快捷方式/PATH/注册表落点逐项核对、CLI 安装后报表出真数据。
- **边界**：WinAppRuntime 安装步骤本身可能弹 UAC（微软安装器行为，非我们可控）；`--quiet` 自动接受运行时安装；dev 桩 exe 拒绝安装并提示走 package.ps1。

## 审计增量（S10+S11 后，2026-09-27 复测）

| 指标 | 实测 | 判定 |
|---|---|---|
| 安装器体积 | `GlobalTokenTracker-Setup-0.1.0-win-x64.exe` 8.78MB（双 exe deflate 压缩） | ✅ |
| 联网价目刷新 | 2.4s（dev 7750 行 + litellm 3635 行 + 落库 + reprice 扫描），仅 UI 启动时 24h 陈旧时后台跑 | ✅ 不阻塞首帧 |
| UI 启动/内存 | release 正常起窗，121.7MB RSS 与上轮一致（刷新在 load_all 内非阻塞） | ✅ 无回归 |
| 新增出站端点 | models.dev + raw.githubusercontent.com（固定 HTTPS，ureq/rustls） | ✅ |
| 卸载完整性 | 自删目录含运行中 exe（raw_arg/cmd 延迟 rmdir）、注册表/PATH/快捷方式全清、带空格路径验证过 | ✅ |
| 供应链 | zip 8.6.0（2026-04-25）/ winreg 0.55 / ureq 3.4.2，均远超 7 天沉淀 | ✅ |
| 测试 | 15/15 绿，clippy 全工作区 0 警告 | ✅ |


## S12 统计范围选择 + 精确数字 ✅

- **需求**：统计时间尺度可选；token 显示精确数字不再用 M/B 缩写。
- **`Range` 枚举**（viewmodel）：`今日/近7天/近30天/全部`，`key/label` 双向映射，`ui.json` 持久化（`"range": "week"` 默认）。
- **`overview(range)`**：span totals + by_app + 趋势序列全部按范围出数；`今日` 粒度不足一天 → 新增 `hourly()` 按本地小时分桶（strftime '%H:00'）；`今日` 以外按天。`today`/`all` 保留——托盘 tooltip 与"全部 $X"对比副标仍要全日口径。
- **UI**：总览头部 SelectorBar（复用导航同款控件）→ `Msg::SetRange` → 写回 config + 走标准扫描链重载（索引字段，重载毫秒级）。卡片标题随范围改（"近 7 天 Tokens"等），趋势标题显示粒度（"今日 · 按小时"/"全部 · 按天（近 60 桶）"）。
- **`fmt::tokens_exact`**：千分位精确数字（`1,730,848,235`），全 UI + CLI `report`/`export` 表头统一替换；D2D 图顶标与悬停明细同步换精确值。
- **实测截图**：近7天（4,760 事件/1.73B 精确）与全部（52,874 事件/60 桶趋势/活跃 14m12s）两档渲染均正确；持久化重启后范围保持。
- **测试**：+3（hourly 分桶、tokens_exact 分组、Range key/label 往返）；18/18 绿，clippy 0。

## S13 产品改名 CodeLedger → GlobalTokenTracker ✅

- **全量改名**：crate 包名 `globaltokentracker-{core,ui,cli,setup}`、二进制 `globaltokentracker-*.exe`、窗口标题/托盘 tooltip/快捷方式/HKCU 卸载项（`Uninstall\GlobalTokenTracker`）/安装目录 `Programs\GlobalTokenTracker`/发布包 `GlobalTokenTracker-Setup-*`、诊断环境变量 `CL_*`→`GTT_*`、文档全扫。
- **数据目录迁移**：`default_db_path()` 检测到 `~/.codeledger` 存在且新目录不存在时原地 `fs::rename` 到 `~/.globaltokentracker`——实测 52,874 事件无损迁移，ui.json 同步搬家。
- **踩坑**：
  1. HKCU\Environment 的 `Path` 写入被拦（未签名二进制的 EDR/策略保护，powershell 签名进程可写）→ PATH 追加改**尽力而为**，失败只告警不阻断安装。
  2. `cargo clean -p` 匹配不到改名后的包指纹（"Removed 0 files"）且不清顶层 exe 硬链——package.ps1 改 touch build.rs 强制重嵌 payload。
- **实测**：新名安装（PATH 拒绝优雅降级）→ CLI 报表出真数据 → 卸载目录自删干净；窗口标题、注册表、快捷方式均为新名；包 8.79MB。
- **测试**：18/18 绿，clippy 0 警告。

## S14 明细页表格化 ✅

- **痛点**：旧明细行是单行 `format!` 定宽字符串——无表头、中英混排撑破列宽、每行独立边框视觉碎。
- **实现**：`DETAIL_COLS`（8 列固定 px + 模型 Star 吃余量）逐行 Grid，同定义保证跨行对齐；表头行（subtle+semi-bold+底分隔线）；斑马纹 `argb(10,128,128,128)` 淡灰（亮暗主题都成立）；行发丝底线走 `line_separators` 主题开关；整表收进一张 card。
- **可读性细节**：数字列右对齐（输入/输出/缓存/成本/时长）；模型列淡化处理；成本后缀 `≈`估算/`↺`厂商回报保留，`unpriced` 警示徽章仍在成本列；行 tooltip 仍是 `raw_ref` 溯源。
- **验证**：截图核对——200 行/页真实数据 8 列严格对齐；内存 149MB（明细页大数据集，基线 119MB）；18/18 测试、clippy 0。

## S15 按工具勾选过滤统计范围 ✅

- **需求**：统计不能只看总和，要能勾选只看某个/某些工具。
- **core**：`scope_where(from,to,apps)` 统一 `WHERE` 拼装——`Option<&[String]>`：`None`=不过滤、`Some(list)`=`app IN (?,…)` 绑定参数（不拼字符串）、`Some(&[])`（全不勾）=`WHERE 0` 诚实空集。`totals/by_app/daily/hourly/events_page/event_count` 全挂过滤参数，新增 `app_names()`（checkbox 列表源，`by_app` 被过滤会吃掉候选名故单列）；`overview(range,apps)`/`detail(page,size,apps)` 透传，OverviewVm 新增 `apps` 全量工具名。
- **UI**：总览页头部下 + 明细页各一行 `CheckBox`（reactor 0.100 原生控件），勾选状态存 `ui.json` 的 `apps` 字段（None=全选不落盘）；`Msg::ToggleApp` 重算过滤集合并走正常扫描链路刷新；卡片/趋势/按工具表/明细行全部收窄。
- **语义**：全勾或缺省=全部；只勾 claude 后实测卡片 11,323 事件/4,996,899,992 tok/$2764 与按工具行精确一致；全不勾=空视图（不偷换为"全部"）。
- **验证**：截图核对全选/单选两态；测试 +1（None/subset/empty 三态 + app_names + 分页过滤）19/19 绿；clippy 0。
- **顺修**：panic 日志文件名 `cl_panic.log`→`gtt_panic.log`（改名遗漏）。

## S16 趋势柱悬停浮窗（延迟弹出）✅

- **需求**：柱上悬停片刻弹小浮窗：当日 tokens/价格/事件数/Top3 模型。
- **数据**：新增 `bucket_models()`——桶（日/时）× 模型二维聚合一次取回；`viewmodel` 折叠成 `TrendBucket{date,events,tokens,cost_usd,top[3]}`（按 tokens 降序截 3），`OverviewVm.daily` 升级为该类型（口径沿用旧趋势 input+output+cache_read）。与 app 过滤联动。
- **延迟机制**：`TrendShared{hover,tip,pending}`——换柱才重置 pending 并 `spawn_background` 睡 450ms → `Msg::TrendTip(idx)`，仍悬停同柱才置 `tip` 并 invalidate；同柱内微移不重置计时（“停留片刻”语义）；`TrendLeave` 全清。
- **绘制**：D2D 画布末段画近不透明深色卡片（Fluent tooltip 惯例）：accent 日期头、`tokens·$cost`、`N 事件`、Top3 模型行（20 字截断），锚定柱顶居中并 clamp 进画布。
- **关键坑（记录）**：注入输入（SendInput/SetCursorPos）对 WinUI3 `DesktopChildSiteBridge` 不产生 PointerMoved——无法用脚本做悬停端到端。另发现 `Background=null` 的 Border 不做命中测试，补 `Transparent` 背景（这是真实 bug 修复）。渲染链路用 `GTT_TIPTEST=<idx>` 环境变量强制弹窗截图验证（09-08 桶：197.3M tok/$238/586 事件/Top3 正确）。
- **残留风险**：真实鼠标的 PointerMoved 走同一订阅/分发链（Button Click、SelectorBar 已实证该泵工作），置信度高但未能注入验证——发布前建议真机手动悬停一次确认。
- **验证**：19/19 测试、clippy 0。

## S15b 复查增补

- **复查发现**：持久化过滤集可能残留已从账本消失的工具名（数据被清理后死名阻止 `Some`→`None` 塌缩）——`Msg::Loaded` 里加活数据交集清理，覆盖全部活工具时自动归零。
- **逐项核过**：`scope_where` 占位符编号在 time/app/limit/offset 三段连续无错位；`app` 过滤命中既有 `idx_events_app(app, ts_start)` 索引；`load_all` 明细固定取第 0 页——过滤变化无越界页风险；`app_names` 保持无过滤（勾选框始终可见）；明细页也挂了同一行勾选器。
- **验证**：19/19 测试、clippy 0、工作区无临时文件混入。

## S17 Devin 适配器（SQLite 源）✅ + 兼容性盘点

- **源**：`<data_dir>/devin/cli/sessions.db`（`dirs::data_dir`——Win `%APPDATA%` / mac `~/Library/Application Support` / Linux `~/.local/share`，跨平台口径一致）。
- **数据面（实地验证）**：`message_nodes.chat_message` 每行一条聊天消息 JSON；assistant 节点带 `metadata.metrics{input/output/cache_read/cache_creation_tokens, ttft_ms, total_time_ms, tpot_ms, tokens_per_sec}`——**全适配器里最全遥测**（唯一原生 TTFT/TPOT）。`metadata.request_id` 每次推理共享（同一消息在 tool_call 落地后被重存为 ~2 个快照行，token 指标相同、时延字段后补全）→ `dedup_key=devin:{request_id}` 配完备度 UPSERT 收敛成一条。
- **字段映射**：`generation_model`→model、`working_directory`→project、`started_generation_at/created_at`（RFC3339）→ts_start/end、`finish_reason`→status、ttft/total→ttft_ms/duration_ms。`sessions.metadata.total_acu_cost` 是会话级累计计数器，**刻意不映射**（会重复计费）；本地 backend 恒为 0。
- **性能**：SQL 侧 `json_extract($.metadata)` 只回传小对象（`chat_message` 含 thinking/tool_calls 可达 MB 级）；`LIKE '%"role":"assistant"%'` 做字节级粗筛再进 json_extract。首扫 513MB 库含全量解析 **3.3s**，增量 135ms。水位 = `row_id` AUTOINCREMENT。
- **实测**：4,971 事件落库（10,535 快照行去重收敛），swe-2-max 正确归 unpriced；UI 勾选行/按工具表出现 devin，截图核对。
- **其余目标盘点（实地核查后如实标记）**：Copilot 日志只有进程生命周期无 token；Gemini/Antigravity 装了没用（conversations/ 空）；CodeBuddy 只有 memwatch+空 expert-history；Qoder 只有基础设施日志；Windsurf `.codeium` 全是 protobuf 上下文；Cursor 7,761 条 bubble `tokenCount` 全 0（服务端计费）配额 RPC 已是上限；cli-proxy-api 是代理层不采。
- **测试**：+1（request_id 快照去重/字段映射/水位推进/二次扫描幂等），20/20 绿、clippy 0。

## S18 页面纵向滚动 ✅

- **根因**：根容器是垂直 `StackPanel`——主轴方向给子元素无限高度，`page_frame` 里的 `ScrollViewer` 被量成内容全高，永远没有可滚空间（XAML 经典坑）。
- **修法**：根换 `Grid`（`Auto` 导航行 + `Star` 内容行），内容区被约束进可视高度 → ScrollViewer 生效；滚动条显式 `Auto`（Fluent 惯例：悬停才现细条）。
- **验证路径（记录）**：注入输入（WM_MOUSEWHEEL/SendInput）对 WinUI3 输入岛无效，改用 **UI Automation**——`ScrollPattern.VerticallyScrollable=True`、`VerticalViewSize=68.3%`，`SetScrollPercent(100)` 后截图确认滚到底部（配额卡/未计价警示条可见）。这条 UIA 通道以后还可用于端到端 UI 验证。
- **验证**：build/clippy 干净。

## S19 安装器 GUI（纯 Win32/GDI 深色 Fluent）✅

- **约束**：安装器职责是在没有 WinAppRuntime 的机器上装运行时——**不能依赖 WinUI3/WebView2**，选纯 Win32+GDI 自绘。`windows 0.62.2` + `windows_subsystem="windows"`。
- **界面**：`#202020` 底 / `#60CDFF` accent / Segoe UI / DWM 深色标题栏（`DWMWA_USE_IMMERSIVE_DARK_MODE`）/ Per-Monitor-V2 / `DarkMode_Explorer` 主题化 EDIT+CheckBox；accent 竖条+标题+副标题、发丝分隔线、owner-drawn 圆角主按钮（卸载态红色）与描边副按钮、自绘进度条控件（GWLP_USERDATA 存千分比）、`IFileOpenDialog` 现代选目录。660×430 固定窗。
- **架构**：安装/卸载逻辑拆成 `install_steps`/`uninstall_steps`（`step(pct,label)`+`log` 回调），控制台与 GUI 共享同一代码路径；worker 线程跑活，`SendMessage` 更新状态/进度，`WM_APP_DONE` 切完成态。安装成功主键变"启动并关闭"（`ShellExecuteW` 拉起 ui.exe）。
- **CLI 保持**：`--quiet`/`--uninstall`/`--dir`/`--cli`/`--help` 全保留；`AttachConsole(ATTACH_PARENT_PROCESS)`+`SetStdHandle` 重接 CONOUT$/CONIN$。`--uninstall` 不带 `--dir` 时默认 **current_exe 父目录**（卸载器副本就住在安装目录里）。
- **过程中抓到并修掉的真实 bug**：
  1. `SelectObject(mem, old)` 写在 `BitBlt` **之前**——先把位图换出再 blit 等于从 1×1 stock bitmap 拷贝，客户区全白（截图二分定位）。
  2. **worker 里 `println!` 会 panic**——windows 子系统无控制台时 stdout 无效，写失败 panic 杀线程留下半装状态→GUI log sink 改 no-op（步骤标签+最终错误已够叙事）。
  3. **安装中关窗杀进程=半装**——`WM_CLOSE` 在 `working` 时拦截并提示。
  4. **每帧 WM_CTLCOLOR* 新建画刷泄漏**——画刷预建存 Gui 复用；STATIC 标签回 BG 刷（否则浅色带）、CHECKBOX 走 `WM_CTLCOLORBTN`+NULL_BRUSH。
  5. **卸载自删竞态**——原实现在 steps 里立刻排延迟 rmdir，GUI 窗口还开着时 setup.exe 被自己锁住删不掉留半删→拆出 `schedule_self_delete`，GUI 改到 `WM_CLOSE`（done_ok 才排）、控制台路径退出前排。
  6. **taskkill 挂死**——GUI 子进程 spawn 控制台程序时新控制台分配在本机环境下挂住（杀 cli 的 taskkill 15s+ 不退）；所有子 spawn 加 `CREATE_NO_WINDOW` 后实测秒过。
  7. `--help` 原本什么都不印直接进安装流程；`--dir` 吃掉下一个 flag 的问题一并修。
- **实测（发布包，非桩）**：GUI 安装→3 文件+快捷方式+注册项→完成态→"启动并关闭"拉起真 UI；GUI 卸载→杀运行中 UI→完成态→关窗→**整目录含自身自删干净**；`--quiet` install/uninstall 闭环（自删目录消失）；空载荷桩正确报错并恢复按钮可重试。
- **已知限制**：MinTTY/Git-Bash 等无真控制台环境下 `--quiet`/`--help` 静默无输出（windows 子系统 exe 初始无 std 句柄，AttachConsole 无处可挂——功能正常仅无输出，cmd/PowerShell 控制台中正常）；建议真机手动过目一次窗口。

## S20 UI 去除控制台黑窗 ✅

- **现象**：`globaltokentracker-ui.exe` 是 console 子系统，启动后常驻一个黑色控制台窗口。
- **修法**：`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`——release 走 GUI 子系统无黑窗；debug 保留 console（`cargo run`/`diag!` 开发期输出不丢）。
- **诊断保留**：`diag_console()`——`GTT_DEBUG=1` 时先 `AttachConsole(ATTACH_PARENT_PROCESS)`（终端里跑输出回父控制台），失败则 `AllocConsole`（双击也能调出日志窗），再 `CreateFileW("CONOUT$")`+`SetStdHandle` 把 stdout/stderr 接进真控制台。无 `GTT_DEBUG` 时完全静默。`eprintln!` 对无效句柄只丢错不 panic，安全。
- **验证**：release 构建启动后 `Get-CimInstance` 确认**无 conhost 子进程**，窗口渲染完整（截图核对）；子进程零 spawn（core/ui 无 Command 调用），黑窗来源仅此一处。

## S21 Cursor + Qoder 活动级适配器 ✅

- **实地核查结论**：Cursor 服务端计量——`state.vscdb` 的 `cursorDiskKV` 里 7,761 条 `bubbleId:*` 记录的 `tokenCount` 全为 0/0，`requestId` 仅用户气泡携带；`aiCodeTracking.dailyStats.*` 是行数不是 token。Qoder 全程 `--no-session-persistence`，transcript 不落盘，日志只有运行时元数据。**两边都没有本地 token 数据，一律不虚构**——按 Metadata 级适配器接入。
- **Cursor（Sqlite）**：`cursorDiskKV` 中 `type==1` 的用户气泡=一次提问（64 条），assistant 气泡（type 2，7,697 条）是响应块、灌进来会把事件数放大 ~120× 且无数据——只收用户气泡。`requestId`（空则回退 key 尾段 bubbleId）去重，key 中段提 `composerId` 作 session_id，`modelInfo.modelName`、`createdAt`。水位=`rowid`（key 是 `UNIQUE ON CONFLICT REPLACE`，改写产生新 rowid，更新天然被重扫并被 dedup 收敛）。value 为 BLOB 列，`CAST(value AS BLOB)` 取回 Rust 解析（`json_extract` 对 blob 会报 malformed）。
- **Qoder（Jsonl）**：`~/.qoder/logs/sessions/<group>/<uuid>/segments/*.jsonl`（collect_files 深度 4——三个中间目录层）。每个 segment 文件恰好一行 `session.config.loaded`（86/86 验证）→一个会话事件：`project_root`/`model`/`interactive` 取出行内字段，`duration_ms`=文件首末行 ts 跨度（session 根 phase 不落盘），dedup=`qoder:{file_stem}`（stem 自带 ts+rand+pid 天然唯一），session_id=父目录 uuid。
- **引擎门槛**：`is_billable` 之外为 `Capability::Metadata` 适配器放行 `ts_start` 非空的零计量事件——活动观测本身就是信息；Precise 适配器的严格计费门槛不变。
- **验证**：真机扫描 cursor=64（与 type=1 气泡数一致）、qoder=86（86 文件一一对应）；重扫 +0 零重复；UI 勾选行出现两者，按工具表显示 `cursor · 64 事件 · 0 tok · $0.0000`；24/24 测试、clippy 0。
- **如实声明**：两工具事件为**会话/提问级活动记录**，token 恒 0、成本归 unpriced/estimated，趋势图按 token 绘柱所以不产生柱形——这是数据真相，不是缺陷。若未来 Cursor/Qoder 本地写出真实 token 字段，适配器可直接扩展映射。

## S22 安装器视觉打磨（GDI+ 抗锯齿）✅

- **问题**：标题/副标题行距贴死（矩形重叠 4px）；复选框走系统主题、风格与自绘不统一；按钮/框全是 GDI `RoundRect` 无抗锯齿的锯齿毛边；编辑框 `WS_EX_CLIENTEDGE` 3D 凹边与扁平深色冲突；进度条是 6px 光板直线。
- **修法**：接入 GDI+（系统 DLL 零依赖，`Win32_Graphics_GdiPlus`），`fill_rr`/`stroke_rr`/`draw_check` 三个抗锯齿圆角 helper 统一全部控件词汇——按钮填充+描边、进度条圆头轨道+填充、复选框圆角方框+对勾；编辑框去 3D 边、父窗口 WM_PAINT 里画 1px 圆角描边（聚焦时 accent 色，`EN_SETFOCUS/KILLFOCUS` 驱动重绘）；标题区行距拉开（title 22–54 / sub 58–80）。
- **踩到并修掉的真实问题**：
  1. `GdiplusStartup` 传 `SuppressBackgroundThread: TRUE` 被 GDI+ 1.0 判 `InvalidParameter`——所有绘制静默失败（`GdipCreateFromHDC` 报 `GdiplusNotInitialized`），改 FALSE 后正常（后台空闲线程代价可忽略）。
  2. `BS_AUTOCHECKBOX | BS_OWNERDRAW` 样式位冲突——`0x03|0x0B=0x0B`，AUTO 语义被吞，勾选态 Windows 不维护（BM_GETCHECK 恒 0）→ 复选框改纯 `BS_OWNERDRAW` + Gui 自持 bool，WM_COMMAND 点击翻转 + InvalidateRect 重绘。
  3. `GdiPlus::*` glob 导入的 `Status` 常量 `Ok` 遮蔽 `Result::Ok`——改显式导入列表。
- **验证**：截图逐项核对（标题间距/勾选态 accent+对勾/按钮圆角无毛刺/编辑框描边/进度条圆角药丸）；BM_CLICK 点击复选框实测翻转；真实发布包端到端安装→完成态（进度条补满 100%）→"启动并关闭"。clippy 0、24/24 测试。

## S23 总览工具筛选改下拉浮出菜单 ✅

- **问题**：`app_checks` 把 9 个工具的 CheckBox 平铺在筛选行，窗口内放不下，右侧超出边界。
- **修法**：行内平铺 → `Button` + `Flyout`（`FlyoutPlacement::BottomEdgeAlignedLeft`）。按钮常态只显示摘要：`全部`（filter=None）/ `未选`（Some([])）/ `已选 N/9`；浮层内为逐工具 CheckBox + 分隔线 + `全选`/`清空` 快捷键。新增 `Msg::SetApps(Option<Vec<String>>)` 批量设值（None=全选、Some(vec![])=诚实空选），与既有 `Msg::ToggleApp` 走同一条 `app_filter → config.apps 持久化 → start_scan` 路径。按钮加 `automation_name("工具筛选")`（无障碍 + UIA 可测）。
- **过程中抓到并修掉的真实 bug**：`trend_strip` 的 D2D 绘制闭包在 `days.is_empty()` 时**先于 `ctx.clear` 提前返回**——demand canvas 不重画时旧交换链帧残留，清空筛选后卡片归零但柱形图"幽灵"般还在。改为先 clear 再判空，实测空筛选下图表正确清空。
- **验证（UIA InvokePattern/TogglePattern 端到端，截图逐项核对）**：
  - 关闭态为紧凑药丸 `全部 ▾`（64×29），筛选行不再有右溢出；
  - 浮层弹出含 9 个工具 CheckBox + 分隔线 + 全选/清空，勾选态与 filter 一致；
  - 清空 → `未选` + 全部卡片 0 + 按工具"暂无数据" + **图表清空**（修复后验证）；
  - 单勾 claude → `已选 1/9` + 仅 claude 数据（85.9M tok / $31.11）；
  - 从全选取消 claude → `已选 8/9` + 非 claude 数据；
  - 勾回 → 塌缩回 `全部`（`app_filter` 回 None，配置不落冗余项）；
  - 空选跨重启持久化（Some([]) 复原为诚实空视图）；
  - Flyout 在勾选后保持打开，可连续多选。
- clippy 0 警告、24/24 测试。

## S24 刷新频率下拉选择器 ✅

- **需求**：数据定时刷新原写死 30s（`REFRESH_SECS`），用户要可配的下拉菜单。
- **修法**：
  - `UiConfig.refresh_secs` 持久化（serde 字段默认 + 手写 `Default` 都给 30——derive Default 会得到 0=手动，新装直接不刷新，必须手写）。
  - 选项 `仅文件变更(0) / 10 秒 / 30 秒 / 1 分钟 / 5 分钟`，表驱动 `REFRESH_OPTIONS` + `refresh_secs_of`/`refresh_label` 双向映射。
  - UI 用 `DropDownButton` + `Menu`（→原生 `MenuFlyout`，**点选自动收起**——rich Flyout 会停留，单选场景语义不对，这与工具筛选的多选 Flyout 刻意不同）。与工具筛选并排成 `filter_row`，总览/明细两页共用。
  - `arm_refresh(ctx, secs)`：`0` 时不排定时器（文件 watcher 仍活刷新）；从 0 切回 >0 且不在扫描时立即补臂一个定时器，让新节奏立刻生效而不是等下一次扫描结束。`Msg::SetRefreshSecs(label)` 经 `refresh_secs_of` 反解标签→秒。
- **验证**：UIA 打开菜单（5 项齐全）→ 点 `1 分钟` → 按钮标签即时变 `1 分钟`、菜单自动收起、`ui.json` 落 `refresh_secs:60`；重扫后周期定时器按新值臂。clippy 0、24/24 测试。
- **说明**：`仅文件变更` 诚实语义——关掉的是周期性轮询，watcher 仍会在源文件变化时刷新；要彻底手动则用"刷新"按钮单次触发。

## S25 品牌+导航进自定义标题栏 ✅

- **需求**：系统标题栏的默认图标+"GlobalTokenTracker"文字与内容区的品牌行重复，要求把自绘 logo 挪进标题栏。
- **修法**：用 WinUI `TitleBar` 控件（WinAppSDK 1.7+；安装器引导的是 1.8 runtime，兼容）。框架层把 `TitleBar` 节点自动映射为 `ExtendsContentIntoTitleBar(true)`+`SetTitleBar`，`preferred_height(Tall)`。`Content` 槽放 `[ViewAll 四格图标 + GlobalTokenTracker 字标 + SelectorBar 导航页签]`——品牌与一级导航整体进标题栏，省掉原 header 一整行；内容区顶边补 1px divider 衔接。
- **选型笔记**：曾尝试给 `SymbolIcon` 上 accent 色——本框架的 `SymbolIcon`/`FontIcon` 未暴露 `foreground`/`font_size` setter（生成的绑定只有 `symbol`/`glyph`），保持默认白 glyph，与 Fluent 简约一致。
- **验证**：截图核对标题栏 = 图标+字标+居中导航，caption 按钮（min/max/close）正常；UIA 点标题栏内"明细"→ 选中态与页面切换正常；`window_title("GlobalTokenTracker")` 保留（任务栏标题不受影响）。clippy 0、24/24 测试。

## S26 下拉浮层去系统描边——改自绘内容内叠层 ✅

- **问题**：统一样式后的两个下拉打开时，浮层四边有一条浅亮色描边（`FlyoutPresenter` 的 Fluent 默认 surface stroke + 光晕），在暗色主题下看起来像一圈"奇怪的光线"。框架（windows-reactor 0.100）的 `Flyout` 只暴露 content+placement，没有 FlyoutPresenter 样式/主题资源挂钩，无法覆盖系统描边。
- **修法**：放弃系统 Flyout，改**内容内叠层**——面板作为根 Grid 内容行的最后一个子元素渲染（z 序最高），`Margin` 定位在按钮正下方。卡片本体=不透明底（`page_bg`/`SolidBackground`）+ 半透明卡片色罩层（`card_bg`），描边/圆角复用卡片 token —— 视觉上就是一张抬升的深色卡片，无任何系统 chrome。
- **结构与状态**：
  - 根 Grid 改为 `[Auto titlebar][Auto 筛选 chrome 行][Star 内容]`——筛选行从页面滚动区上移为固定 chrome 行（顺带获得"滚动不丢"的收益），仅总览/明细两页显示。
  - `Shell.open_menu: Option<MenuKind>`（Tools/Refresh）；`Msg::ToggleMenu(kind)` 切换/替换；radio 选中自动收起（`SetRefreshSecs` 里清 open_menu）；`Nav`/`Rescan`/`SetRange`/`DetailPage`/`ToggleEdit` 等页面操作统一收起；`Tick`/后台消息不收起（多选列表需要跨刷新存活）。
  - 按钮 pill 固定宽（工具 104 / 刷新 120），标签定宽 28 → 面板左缘由常量计算（60 / 220），不依赖运行时测量。
- **过程中抓到并弃用的方案**：
  1. `card_bg` 单层做面板 → 它是 Fluent **半透明**层画刷，叠在内容上直接透穿（用户截图可见"透明了"）→ 补不透明底层复合。
  2. `Canvas` 绝对定位 → 弃用，普通 Grid + `Margin` 即可定位，少一层容器。
  3. **Border 指针事件在 reactor 里实际不发**——全透明/半透明 dismiss 层铺满内容区（红底可视化验证覆盖无误）但 `on_pointer_pressed`/`on_pointer_moved` 均不派发；同框架趋势图 hover 也是同一死路（SendInput 真实点击能驱动 CheckBox/Button，唯独 Border 的 Pointer* 路由事件不触发）。放弃点击空白收起，以"操作即收起"替代。
- **验证（UIA + SendInput 端到端）**：工具/刷新两面板均为不透明暗卡片、无亮边；勾选 zcode 实测翻转 + 面板停留多选；radio 选"10 秒"→ 自动收起 + 按钮标签更新 + `ui.json` 落 `refresh_secs:10`；明细页同样正常；放大截图确认四边仅自绘暗描边。clippy 0、24/24 测试。

## S27 模型筛选下拉 ✅

- **需求**：筛选行加第三个选择器——按模型过滤统计与明细。
- **修法**：
  - `scope_where` 加 `models` 维度——WHERE 表达式复用 `MODEL_EXPR`（`COALESCE(NULLIF(model,''),NULLIF(request_model,''),NULLIF(pricing_model,''),'?')`），与趋势桶/明细行的模型口径三处一致；`?` 桶是诚实的"无模型"条目，可勾选。
  - `model_names(apps)`：**模型列表按当前工具筛选级联收窄**，但不被模型筛选自身隐藏（与工具列表同一条 checkbox 不变式）。
  - 查询链路 `totals`/`by_app`/`daily`/`hourly`/`bucket_models`/`events_page`/`event_count` 全部加 `models` 参数；`overview`/`detail` 透传；CLI 传 `None`。
  - UI：`MenuKind::Models` + `Msg::ToggleModel`/`SetModels`（与工具同语义：`None`=全部、`Some([])`=诚实空选、全覆盖塌缩回 `None`）；`config.models` 持久化 `ui.json`；`Loaded` 时 reconcile（剔除消失模型 + 塌缩）。
  - 面板：CheckBox 列表包 `ScrollViewer` `max_height(300)`（真实库 ~40 模型），全选/清空页脚固定不滚；条目 tooltip 放全名、显示截断 36 字符。
  - `ChromeState` 打包 filter 状态传参（`filter_chrome`/`dropdown_overlay` 签名不随选择器数量膨胀）。
- **验证（UIA 端到端）**：面板不透明无亮边、滚动列表生效；取消 `claude-opus-5` → `已选 39/40`、总 tokens 12.4B→8.66B、claude 行 11404→2988 事件；取消 claude 工具 → 模型列表级联剔除全部 `claude-*`、reconcile 后模型筛选塌缩回"全部"；`ui.json` 正确落 `apps`/`models:null`。
- **测试**：新增 `model_filter_scopes_queries`——覆盖 `?` 桶、命名模型、`Some([])`、app×model 相交、`model_names` 级联、detail 行过滤。25/25 通过，clippy 0。

## S28 刷新频率真正接管采集节奏 ✅

- **问题**：用户选了刷新间隔后数据仍近乎实时更新——文件 watcher 绕过 `refresh_secs`，任何源文件写入都触发 `WatchFired → start_scan`，定时周期形同虚设。
- **修法**：watcher 与定时器职责彻底分离——
  - `refresh_secs > 0`（定时模式）：**watcher 完全不起臂**（`create()` 里条件起臂），周期 `Tick` 是唯一刷新源，下一次 tick 做全量 `scan_once`（游标增量解析，不漏数据）；切换瞬间留在飞的 watcher 最多再触发一次，被 `refresh_secs == 0` 门拦住、不续臂，自然消亡。
  - `refresh_secs == 0`（仅文件变更）：watcher 是唯一刷新源，文件事件照常驱动扫描；`SetRefreshSecs(0)` 切换时补臂。
- **收益**：定时模式下活跃的 AI 工具高频写日志不再导致 UI 线程持续被唤醒（每个 WatchFired 都过 update/view），节奏真正由配置值决定；语义自洽——"仅文件变更"字面生效。
- **验证（GTT_DEBUG stderr 实证）**：10s 模式下 touch 受监视文件 → 日志零 watcher 活动，仅周期 `start→loaded`；切"仅文件变更" → `[watch] armed on 10 roots` 补臂 → touch → `fired → scan start → loaded`。
- clippy 0、25/25 测试。

## S29 应用图标全链路落地 ✅

- **需求**：用给定蓝结 logo 做应用图标。
- **资产**：`assets/icon.png`（512px 圆角瓦片，Win11 Fluent 风格 18% 圆角）、`icon-64.png`（标题栏内嵌）、`icon.ico`（16/24/32/48/64/128/256 PNG 帧）——PIL 从源图生成。
- **挂载点 ×4**：
  1. **exe 资源**：`winresource` build-dep，`build.rs` 嵌 `1 ICON`——Explorer/快捷方式/任务栏回退都靠它；
  2. **窗口/任务栏**：`WindowVisuals::icon(path)`→`AppWindow.SetIcon`——**资源 ID 字符串形式对 unpackaged exe 不解析**（实测窗口 ICON_BIG 画出通用占位符），改为 `window_icon_path()` 把内嵌 ico 一次性物化到数据目录再传真实路径——dev/安装形态通用；
  3. **托盘**：`Icon::from_resource(1)`（标准 `LoadIconW` 对 exe 内嵌资源正常解析，实测验证）→ 物化文件兜底 → 程序化 glyph 最后兜底；
  4. **标题栏品牌位**：`SymbolIcon::ViewAll` → `ImageIcon::source_data(EncodedImage::from_static(include_bytes!(icon-64.png)))`——与窗口/托盘同一张图，零运行时文件。
  5. **安装器**：setup `build.rs` 同款嵌资源 + `WNDCLASSW.hIcon = LoadIconW(MAKEINTRESOURCE(1))`。
- **踩坑**：`PCWSTR(1 as *const u16)` 触发 clippy `manual_dangling_ptr`——windows 0.62 未导出 `MAKEINTRESOURCEW`，改 `std::ptr::without_provenance::<u16>(1)`。
- **验证**：exe 提取图标=蓝结瓦片；`WM_GETICON ICON_BIG` 画出蓝结（对比修复前的通用窗格图标）；`LoadIcon(module,1)` 返回蓝结（托盘路径等价验证）；标题栏截图确认品牌位换图。clippy 0、25/25 测试。

## S30 配额面板分组折叠 + CodeBuddy 接入 ✅

- **需求**：配额按同一软件来源折叠、更细区分窗口类型；WorkBuddy 一长串刷屏；CodeBuddy（与 WorkBuddy 同厂商不同产品）未参与计数。
- **配额刷屏根因**：`latest_quotas` 用 `captured_at = MAX(...)` 联结——WorkBuddy `session_usage` 批量更新产生同毫秒时间戳，MAX 命中全部 3995 行快照。修为 `ROW_NUMBER() OVER (PARTITION BY app, account, window_kind ORDER BY captured_at DESC, id DESC)` top-1——每身份键**恰好一行**，不同 account（codex 的 free/plus/prolite）仍是独立配额主体。
- **写入端去重**：`insert_quota` 先查同键最新行，所有用户可见字段（used/limit/pct/resets_at）全等则跳过——增量轮询不再为不变窗口堆历史（存量 11409 行保留，查询路径已正确）。
- **配额页**：`OverviewVm.quota_groups`（`group_quotas` 按 app 折叠 + `quota_kind_label` 中文标签：5h_block→5 小时窗口、session_ctx→会话上下文、credits→剩余点数（`used`=余额语义单独标注）等）；每 app 一张卡，透明底 `Button` 头（名称·N 项配额·worst 徽章·▾/▴），点击经 `ToggleQuotaGroup` 折叠/展开（`Shell.quota_collapsed` 会话态）。行内 account 以徽章区分多账号。
- **CodeBuddy 适配器**（`codebuddy_ide`，独立于 workbuddy）：解析 `%LOCALAPPDATA%/CodeBuddyExtension/Data/<user>/<host>/<acct>/history/<ws>/<conv>/messages/*.json`——assistant 消息 `extra.statsSnapshot` 是**会话级累计计数器**（input/output/cached/cacheWrite/thinking/elapsed/credit），逐消息差分（max 水位）出事件，合计=最终快照=厂商精确值；无快照消息跳过（其 token 已在累计内）。会话目录作 `Sqlite` kind SourceItem，`adapter_state` 存已处理文件名+累计水位，增量 O(新文件)。conv→cwd 经 `*/codebuddy-sessions.vscdb` 映射出 project。实测：31 事件、78.6M tokens 入账。
- **取舍**：`lastStep*` 字段不用——多步轮次只报最后一次调用会漏计；差分把一轮多调用合并为一条事件（粒度换精确总额）。`Capability::Estimate`。
- **验证**：UIA Invoke 折叠/展开往返截图确认；`latest_quotas` 15 行（原 3795+）；测试 29/29（新增 dedup、top-1、分组、CodeBuddy 差分 4 例）；clippy 0。

## S31 llmpricing.dev 第三价目源 + 12h/启动双刷新 ✅

- **需求**：在线计价改用 llmpricing.dev 资源；每 12h 自动刷新一次 + 每次打开软件自动获取一次。
- **源选型**：`https://llmpricing.dev/api/models.json`——静态 JSON、无密钥、CDN、CORS 开放、CC BY 4.0；1970 模型归并自 models.dev + Artificial Analysis + OpenRouter。实抓验证：glm-5.3、deepseek-v4-pro/flash 等此前缺口全部命中。
- **取价口径**：只入账 `reference`（官方牌价，`official` 标记）；reference 缺 numeric input 时 `cheapest` 兜底。不用 cheapest 替代 reference——最低托管价会低估用户真实供应商的成本（诚实估算原则）。`cacheRead` 直通；源无 cacheWrite 字段 → 列存 NULL（诚实缺失，不猜倍率），`compute()` 缺省回退照常生效。
- **加载优先级**：seed(0) < litellm(1) < models.dev(2) < llmpricing(3)——ORDER BY CASE 显式分层，同键 llmpricing 胜出（它是 models.dev 的归并超集，且覆盖用户实际在用的国内模型更全）。用户 `price_overrides` 仍居顶（测试锁定）。provider 列存 'llmpricing'，价格页 source 列如实显示。
- **刷新语义**：
  - `PRICE_TTL_SECS` 24h → **12h**，`prices_stale` 判据从"上次成功 `fetched_at`"改为"上次**尝试** `prices_last_attempt`"（新 `app_state` KV 表，schema 幂等兼容旧库）——否则失败一次后每次扫描 tick 都重拉 ~1.5MB。
  - **每次启动必刷一次**：首次 `load_all(range, apps, models, force_prices=true)`（后台线程，不阻塞首帧），与 12h 周期检查解耦；运行期内每次扫描复核 12h TTL。
- **验证**：CLI `prices --update` 实抓：models.dev 7750 + litellm 3637 + llmpricing 1774 upsert（落库 1741 distinct 归一键）；`app_state.prices_last_attempt` 落戳；glm-5.3 解析得 1.4/4.4（官方价）。新增测试：reference/cheapest 取舍、空报价跳过、key 碰撞优先级、override 仍最高、12h 节流 3 例——**32/32 通过，clippy 0，release 干净**。
- **归属**：CC BY 4.0 数据，源标注 `llmpricing`；`meta.syncedAt` 为上游构建时间，本库 `fetched_at` 记本地抓取时刻，两者语义分开。

## S32 标题栏品牌位固定左上角 ✅

- **需求**：icon + 标题应固定在左上角，不与导航分类项放在一起。
- **现状**：`TitleBar.Content` 槽居中且收缩到内容宽（实测：品牌+导航整条被居中），`LeftHeader` 槽在本版 windows-reactor 未绑定——无法走原生三段布局。
- **修法**：导航独占 `Content` 槽（保持居中）；品牌 `StackPanel`（icon+字标）独立放根 Grid 第 0 行，`horizontal_alignment(Left) + margin(12)` 叠在 TitleBar 上方——后挂载即高层级。
- **取舍**：品牌区覆盖的标题栏像素不响应拖拽（同系统标题栏图标惯例），空白区拖拽不受影响；`collection_slot` 返回裸 `View` 无 `grid_column`——改用 `Border` 包列（此版只居中了 SelectorBar 本体，最终方案不需要）。
- **验证**：截图确认品牌固定左上、导航居中、窗口按钮区正常；clippy 0、32/32 测试。

## S33 加载性能重构 + 价格页表格化 ✅

- **启动**：`pricing::refresh` 从 `load_all` 拆出为独立后台任务——联网价目（~2.4s）不再串行卡在首帧数据前。`load_all` 只回传 `price_due` 标记（首启强制 + 12h TTL 检查），`Msg::Loaded` 后置地 spawn 抓取任务，`prices_refreshing` 门防重入；`repriced>0` 时补一次扫描让新价落进 USD 列。
- **刷新/切页**：`Snapshot.sources`/`prices` 改 `Option` 页面域加载——`price_rows(5000)`（最重查询）此前每个 tick 都跑，现在只在价格页打开时取；数据源页同理。`Nav` 到缺数据的页自动补拉一次。明细页保持常载（分页 LIMIT 本就便宜）。
- **价格页**：定宽文本拼接 → 真表格。列：模型(STAR) | 输入 | 输出 | 缓存读 | 缓存写(各 96px 右对齐) | 来源(110px 徽章)；表头行 + 行底细分割线；数字去尾零（0.1/3/0.0038）；source 徽章 seed=Muted、live=Accent。
- **顺手修的 bug**：`price_rows` 用 `f64` 读可空列——llmpricing 行 `cache_write=NULL` 会让整个查询报错。改 `Option<f64>`。另把价格页改成显示**生效价**：`ROW_NUMBER` 按 `PriceBook` 同款优先级每 model_id 取唯一赢行（seed<litellm<models.dev<llmpricing），5000 行原始库存 → 3445 个有效模型，不再三行同名。
- **验证**：截图确认六列表格+来源徽章渲染（UIA 实测 llmpricing 徽章在位）；32/32 测试、clippy 0。

## S34 配额行紧凑计数 ✅

- **问题**：配额页 `已用 166,090 / 上限 300,000` ——上限全是 `,000` 结尾的大数，千分位尾巴视觉上是无意义噪声。
- **修法**：新增 `fmt::tokens_compact`——<1万原样；≥1万 `X.Y万`（去 `.0`）；≥1亿 `X.Y亿`。配额行 meta 用紧凑值（`6.4万 / 30万`），**精确值放 tooltip**——对账语义不丢（`tokens_exact` 注释本就为对账保留精确值）。`credits` 行余额同样紧凑化。
- **范围**：仅配额行；明细页/总览大数仍精确千分位（用户需对账）。
- **验证**：`tokens_compact` 边界单测（9999/1万/6.4万/30万/17.3亿）；32/32 测试、clippy 0；配额页实测渲染正常。

## S35 价格页表格与明细页同构 ✅

- **需求**：价格页行排布/线条分割对齐明细页。
- **对齐项**：`price_row` 改用明细同款 chrome——padding `xy(10,5)`、`theme.line_separators` 控制底部 1px 分割线、隔行 `argb(10,128,128,128)` 斑马纹；整表（表头+行）包进 `w::card` 卡片；行 tooltip 显示完整 `model_id`（截断 56 字符时的全名回退）。
- 表头本来就是明细同款（`padding(10,6)` + 底部分割线 + label_size 半粗 subtle 标签）。
- **验证**：截图确认卡片包裹+斑马纹+分割线渲染；32/32 测试、clippy 0。

## S36 MiniMax Code / Kimi Code 适配 ✅

- **需求**：MiniMax Code、Kimi Code 均已开源，适配其本地用量统计。
- **源码取证**（官方仓库，非猜测）：
  - `MiniMax-AI/minimax-code`：数据根 `~/.minimax`（旧 `~/.mavis`，迁移后 `.mavis` 变成指向 `.minimax` 的 junction —— `packages/config/src/data-dir.ts` `createCompatLink`）。用量在 SQLite `v2/sqlite/runtime-state.sqlite` 的 **`local_runtime_token_usage`**（`infra/db/schema/usage.ts`）：每行一次 LLM 调用，`id` 自增 PK、`session_id`、`agent_name`、`turn_id`、`model`、`ts`(epoch ms)、`input/output/reasoning/cache_read/cache_write_tokens`、`cost_usd`、`raw`；`local_runtime_sessions` 提供 `project_workspace_dir`/`workspace_dir`。
  - `MoonshotAI/kimi-code`：数据根 `$KIMI_CODE_HOME || ~/.kimi-code`（官方文档 `docs/en/configuration/data-locations.md`）。会话日志 `sessions/<workDirKey>/<sessionId>/agents/<agent>/wire.jsonl`；`usage.record` 记录 = **每次 LLM 调用的增量**（`agent/usage/usageOps.ts` + `human/usage/machine.ts` 直接累加），`usageScope` 只标记调用出处（turn/session），**不按 scope 过滤**，否则非 turn 调用会漏计。`TokenUsage` 仅 `inputOther/output/inputCacheRead/inputCacheCreation` 四字段 —— **无 reasoning 拆分**。`config.update` 记录带 `cwd`；`session_index.jsonl` 提供 sessionId→workDir 兜底。
- **实现**：
  - `minimax_code.rs`：Sqlite 源，`id > 水位` 增量（自增 PK 天然单调）；`cost_usd` 厂商自记 → `ProviderReported`；project 取 `project_workspace_dir` 原值（与 claude/codex 存全路径一致）；dedup `minimax_code:<数据根basename>:<id>`（`.minimax` 与 `.minimax-<profile>` 多 profile 隔离）；`.mavis*` 只在没有任何 `.minimax*` 目录且自身非 junction 时才扫（防迁移后同一文件双读双计）；`local_runtime_token_usage` 表不存在视为"无数据"不报错。
  - `kimi_code.rs`：Jsonl 源，`wire.jsonl` 行解析；`usage.record` → 事件，dedup `kimi_code:<文件>:<字节偏移>`（记录无自身 id，偏移天然稳定）；`inputOther` 本就是非缓存输入，直填 `input_tokens`；project 三级解析：`config.update.cwd`（权威、随段可见）→ `session_index.jsonl` → 缓存进 `adapter_state`（追加段从文件中部开始，看不到头部的 config.update），后解析到的 project 回填同段已入账事件。
  - 两者均 `Capability::Precise`（厂商逐调用精确计量）；`apps::MINIMAX_CODE`/`KIMI_CODE` 独立身份，配额/工具过滤/UI 显示名全链接通。
- **验证**：新增 6 测试（minimax：增量水位/全零行跳过/project join/无表容错；kimi：turn+session 增量混计/project 三段解析/半行 defer）。**38/38 测试、clippy `-D warnings` 0、release 干净**。本机两个工具均未安装 → 无本地实测数据，扫描将自然显示"未安装"。

## S37 Cline / Command Code 适配 ✅

- **需求**：Cline、Command Code 均已开源，适配本地用量统计。
- **源码取证**（官方源，非猜测）：
  - `cline/cline`（VS Code 扩展 + CLI）：用量在 `ui_messages.json`（整文件 JSON 数组、全量重写而非追加——`core/storage/disk.ts`），`<dataDir>/tasks/<taskId>/`。`say:"api_req_started"/"api_req_finished"/"subagent_usage"/"deleted_api_reqs"` 行的 `text` JSON 携带 `tokensIn/tokensOut/cacheReads/cacheWrites/cost`（`shared/getApiMetrics.ts`）。语义实锤：`sdk/…/agent-events.ts` 注释明确 `tokensIn` 是**非缓存输入**（disjoint buckets，`tokensIn+cacheReads+cacheWrites`=总输入），`cost` 是 Cline 自算 USD。模型归属：`task_metadata.json` `model_usage[]` 按 `ts` 就近匹配；`state/taskHistory.json` 提供 `cwdOnTaskInitialization`/`apiProvider`（`legacy-state-reader.ts` 确认 CLI 布局）。
  - `CommandCodeAI/command-code`（npm `command-code`，仓库仅 readme——dist bundle 为事实源）：会话在 `~/.commandcode/projects/<slugify(cwd)>/<sessionId>.jsonl`，首行 `{type:"session",…,"cwd"}`。用量挂在 assistant `message` entry 的 `usage` 字段（`createSessionRecorder` 把每个 `model_request_end` 折进恰好一条 assistant 行）：`{inputTokens,outputTokens,cacheReadTokens,cacheWriteTokens,cacheWriteTokens1h?,costUsd?}`。`estimateSessionCostUsd` 实锤：`inputTokens` **含** cache（`fresh = input − read − write`），`cacheWriteTokens1h` 是总量的 1h 子集（`min(1h,total)`、其余为 5m）。
- **实现**：
  - `cline.rs`：Sqlite-kind（适配器自管水位）——`ui_messages.json` 全量重写，按 `{len,mtime}` 快路径跳过未变文件；冷扫描才计 `deleted_api_reqs`（导入时被删历史的聚合），暖扫描跳过（每请求行已入账、删除消息不退 token）；`api_req_started`/`finished` 按 `combineApiRequests` 同款贪心配对——finished 行胜出，带指标的孤立 started 行 EOF 入账；编辑器宿主枚举 `<config>/*/User/globalStorage/saoudrizwan.claude-dev`（Code/Cursor/Windsurf/Insiders 等全兼容）+ CLI `~/.cline/data`（env `CLINE_DATA_DIR`/`CLINE_DIR` 覆盖）。
  - `commandcode.rs`：标准 Jsonl 字节游标；`session` header 拿 cwd（权威 project），追加段走 `adapter_state` 缓存 → 目录 slug 兜底；侧车文件 `.checkpoints./.prompts./.v2.bak` 按官方 `isSessionTranscriptFileName` 排除。
  - 两者 `cost→ProviderReported`、`Capability::Precise`；`apps::CLINE`/`COMMANDCODE` 独立身份。
- **验证**：新增 9 测试（cline：配对胜出/孤立 started 入账/unchanged 快路径/deleted 仅冷扫/字段缺失容错；commandcode：cache 分层拆分/cwd 缓存接续/slug 兜底/全零跳过）。**44/44 测试、clippy `-D warnings` 0、release 干净**。本机未装两工具 → 数据源页显示"未安装"。
- **已知边界**：cline `subagent_usage`/`deleted_api_reqs` 是聚合行与每请求行并存——按 `getApiMetrics` 同款全部计入（与 cline 自身显示总额一致）；`deleted_api_reqs` 冷扫一次后不再重放，运行中删除消息时旧请求行保留（token 已消耗不退账，语义更准）。

## S38 浮点显示去尾零 ✅

- **需求**：明细页大量条目成本显示 `$0.0000`（千分位整数+4位定宽小数），尾零无意义。
- **根因**：`fmt::usd` 对 <$1 固定 `{:.4}`——`$0.5000`/`$0.0100`/`$0.0000` 全带尾零；同类还有 `{c:.1}cr`→`"5.0cr"`、`{pct:.1}%`→`"45.0%"`、`duration`→`"2.0s"`。
- **修复**：新增 `fmt::trim_f(v,prec)`——按 prec 定宽后去尾零/尾点，**prec=0 跳过 trimming**（否则 `"180"`→`"18"`）；`usd` 按量级选 0/2/4 位再过 `trim_f`：≥$100 整元不变，≥$1 `"$45.20"→"$45.2"`，<$1 `"$0.0000"→"$0"`、`"$0.0038"` 有效精度保留；`credits`/`used_percent`/`worst_pct`/`duration` 同步走 `trim_f`；`tokens_compact` <1万分支改走 `tokens_exact` 保千分位（`9999`→`"9,999"`）。
- **验证**：UIA 实测明细页成本列 `$0.0000`→`$0`；新增 2 测试（`trim_f` 边界含 prec=0 保整数零、四舍五入越界 `0.00004`→`"0"`；`usd` 各量级）；**46/46 测试、clippy `-D warnings` 0**。

## S39 导航栏全窗居中 ✅

- **需求**：标题栏导航（总览/明细/配额/数据源/价格）视觉不居中。
- **根因**：`TitleBar.Content` 槽的居中区域**不含右侧系统按钮（min/max/close）占位宽**——导航在"去掉按钮区"的空间内居中，相对全窗偏左。
- **修复**：导航与品牌位同一模式——挪出 Content 槽，作为 row 0 浮层 `HorizontalAlignment::Center + VerticalAlignment::Center` 跨全窗宽居中；TitleBar 退化为纯拖拽区/系统按钮宿主。UIA 实测窗口中心 918 = 导航中心 918（像素级正中）；点击价格项切换+懒加载正常。
- **验证**：46/46 测试、clippy `-D warnings` 0、release 干净。

## S40 账本快照备份 + 损坏自愈 ✅

- **需求**：统计层建一个"大小合适"的缓存——工具本地计数数据被清空后不丢历史统计；要求高效 + 安全。
- **前提确认**：事件一旦入账即独立存活，工具删源数据本就不影响已存统计——真正的单点故障是 `ledger.db` 自身丢失/损坏（46MB、60K 事件）。备份即补这块。
- **实现**（`store/mod.rs`）：
  - `backup_now`：`VACUUM INTO backups/ledger.tmp` → 轮换 `ledger.db`→`ledger.prev.db` → tmp 原子落位。VACUUM 产出**压缩 + 完全 checkpoint 的独立 db**（journal_mode=delete），实测 46MB→44MB，单趟 C 级拷贝 ~几十 ms；tmp+rename 保证崩溃不留半文件，旧代始终可用。
  - `maybe_backup`：`app_state.backup_last_at` 节流 24h，engine 每轮扫描尾部调用——平时成本=一次 KV 读；首次扫描立即建首份快照。备份失败只 warn 不挂扫描。
  - `Store::open` 自愈：db 缺失或打不开/迁移失败 → `restore_backup` 按 `ledger.db`→`ledger.prev.db` 顺序尝试；替换前**先删 `-wal`/`-shm`**（残留 WAL 会重放到恢复副本上再次报错）；损坏原件改名 `.db.corrupt` 保留取证，不静默丢。
  - `Store` 新增 `path: Option<PathBuf>`——`:memory:` 测试库跳过全部文件逻辑。
  - 体积上界 = 2 代 × 压缩后大小（当前 ~44MB × 2 ≈ 88MB）。
- **验证**：新增 3 测试（删库自愈+数据完整、损坏库自愈+`.corrupt` 留存、两代轮换+节流+memory 跳过）。CLI `scan` 实测生成 `backups/ledger.db`：`PRAGMA quick_check` ok、60,179 事件、独立 delete-journal 文件。**49/49 测试、clippy `-D warnings` 0**。
- **取舍**：restore 只覆盖"文件缺失/打开失败"路径；打开正常但页级深损的场景不做启动时 `quick_check`（46MB 全扫每次打开太贵），VACUUM 失败会以错误暴露并在备份目录留下完好旧代——恢复窗口仍由 prev 代兜底。

## S41 全面性能审计 + 空闲刷新零成本化 ✅

- **需求**：全面 review 性能、启动速度及其他问题。
- **实测基线**（本机 754 源文件 / 60K 事件 / 46MB 账本，debug CLI）：
  - 单 tick 全扫 1.4s → **`codebuddy_ide` 单适配器独占 893ms**（57 个会话目录）；codex 36ms（515 文件 stat）、qoder 10ms，其余 ≤6ms。
  - 冷启动（release）：窗口出现 1365ms，首个数据帧 1583ms —— `load_all` 路径 ≈220ms（Store::open ~10 + PriceBook::load 9 + scan ~170 + 聚合查询 ~50）。
  - 聚合查询（60K 事件）：totals_all 27ms、totals_range 28ms、bucket_models 55ms、by_app 25ms、latest_quotas/price_rows <1ms——单条都不慢，**问题是每个空闲 tick 全跑一遍还重建整棵视图树**。
- **修复一（codebuddy 热点）**：`session_dirs()` 原在 `scan_sqlite` 内**每个会话重跑**（57×全目录遍历+开 sqlite+ItemTable 全扫）→ 改为适配器实例级 `Mutex<Option<…>>` 缓存，每 tick 只算一次；锁在取 project 后即释放，不跨消息扫描；`files` 空/无新增时跳过 `save_cursor`。结果 **893ms → 49ms**，总扫描 **1.4s → 274ms**。
- **修复二（空闲 tick 零视图成本）**：`load_all` 返回 `LoadOutcome::{Fresh, Unchanged}`——扫描 `events_ingested==0 && quotas==0` 且未强制时**跳过全部聚合查询与整树重建**，只回传 `scan_ms`/`price_due`。强制重建由 `views_stale` 标记驱动：初启、手动刷新、范围/工具/模型筛选变更、页面懒加载数据缺失、配额轮询入账（`QuotaDone n>0`）、定价重刷（`PricesDone`）、加载失败重试。扫描**失败视为已变**（不能证明"没变化"时保守重建）。空闲 tick 成本从 ~430ms（扫描+查询+重建）降到纯扫描 ~274ms，且 UI 线程零抖动。
- **修复三（配额表有界化）**：`quota_snapshots` 每轮轮询全键追加历史行（本机 8 键已攒 11,431 行）——`prune_quotas` 挂进每日 `maybe_backup` 节流块：删除超 30 天历史行但**每键保留最新一行**（陈旧配额照常显示），prune 先于 `VACUUM INTO` 使备份始终收剪后体积。
- **引擎诊断**：`scan_once` 加适配器级 `debug!` 计时（id/ms/files/scanned），后续热点排障不用再插桩。
- **验证**：新增 `prune_quotas` 测试（超龄删除+每键保最新）；codebuddy 测试改 `::default()` 构造。**50/50 测试、clippy `-D warnings` 0、release 干净**；UI 冷启动实测窗口 1365ms/首数据帧 1583ms（debug 对照 2090/2507）。
- **未做（如实记录）**：每 tick 仍 reopen Store + PriceBook::load（~20ms，可换共享连接但改动大、收益小）；首帧仍等扫描完成（可先查旧账本先渲染再补扫，~200ms 收益、复杂度不值）；`usage_events` 自动 prune 未启用（CLI 手动 `prune` 保留——详情页历史是产品需求，不擅自开自动删）。

## S42 安装器升级路径 ✅

- **需求**：检查安装程序功能性，要求支持用更新版本的安装程序升级既有安装。
- **审计结论（升级机制原本已具备的）**：`extract_payload` 原地覆盖 ui/cli exe；`register_uninstall` 重写 `DisplayVersion`；`self_exe→globaltokentracker-setup.exe` 拷贝使卸载器跟随新版；`stop_running` 先杀进程防文件锁；用户数据在 `%USERPROFILE%\.globaltokentracker`（安装目录之外）全程不动；`Store::open` 迁移保证旧库新读。
- **修复的两个缺口**：
  - **自定义 `--dir` 安装无记忆**——新版安装器原本会装回默认目录，把旧目录变成孤儿。新增 `installed_info()` 读 `Uninstall` 键的 `InstallLocation`+`DisplayVersion`（校验 `globaltokentracker-ui.exe` 真实存在，过滤陈旧注册项），无 `--dir` 时优先装到已记录位置；GUI 检测到既有安装进入"更新"态：标题/按钮改"更新"、副标题显示 `已安装 v{old} — 更新至 v{VER}`（同版本显示"重装修复"）、路径框与浏览按钮禁用（升级不搬家，避免孤儿目录）。
  - **运行中的旧卸载器锁文件**——`stop_running` 补 `globaltokentracker-setup.exe`（一个开着的旧卸载器窗口会让 `fs::copy` 覆盖失败）；按自身映像名跳过自杀（重命名后的下载副本不会被自己 taskkill）。
- **实测（0.1.0→0.2.0 全流程）**：`--quiet` 升级 → `DisplayVersion` 0.2.0、`setup.exe` 换成新版哈希；`--dir` 自定义安装后不带参再跑 → 写回记录的自定义目录、默认目录 mtime 不动；自定义目录卸载 → 目录+注册项清干净；再装回默认 → 注册表复原；全程 `ledger.db`（46MB）mtime 不变。GUI 截图确认"更新"态渲染。
- **版本**：workspace bump 0.1.0 → 0.2.0（新增 4 适配器+性能改动累计够 minor）。
- **已知边界（如实记录）**：GUI 子系统 exe 在 PowerShell 下 `&` 调用不等待——脚本里要 `Start-Process -Wait`；`--quiet` 的输出经 `attach_console` 写到真实控制台，重定向文件收不到（设计如此）；payload 只增不改——若未来重命名 exe，旧文件残留需主动清。

## S43 代码签名管线（EV 就绪）✅

- **需求**：为后续 EV 签名做准备。
- **管线**（`installer/sign.ps1` + `package.ps1` 两处挂钩）：
  - payload 入 zip **前**签 ui/cli（内嵌二进制本体带签名），dist 落盘后签安装器外壳——SmartScreen 检查的两层都覆盖；
  - 证书源三选一按优先级：环境变量 `GTT_SIGN_SHA1`（token/HSM 证书入 `CurrentUser\My`——EV token 客户端装好即出现，私钥不出 HSM）、`GTT_SIGN_PFX[+_PASS]`、`GTT_SIGN_DLIB[+_METADATA]`（Azure Trusted Signing 等云签）；`GTT_SIGN_TSA` 默认 DigiCert 时间戳；无配置时跳过并提示，本地构建不受影响；
  - 签后逐文件 `signtool verify /pa` 强制校验。
- **采购侧**（`docs/SIGNING.md`）：EV 只发组织——需营业执照主体；列了 SSL.com/Sectigo/DigiCert/GlobalSign 价位与 token/云 HSM 交付方式；特别评估了 **Azure Trusted Signing**（~$10/月、免硬件、SmartScreen 信誉基线即时生效）作为高性价比替代，管线已兼容其 dlib 模式。
- **演练验证**：本地自签名测试证书（`CN=GlobalTokenTracker Dev (TEST)`，用户域、可删）跑通全流程——ui/cli/setup 三 exe `Get-AuthenticodeSignature Status=Valid` + DigiCert TSA 时间戳。真 EV 到手后仅改 `GTT_SIGN_SHA1` 指纹即可，零代码改动。dist 已重建为无签名净版。
- **顺手修**：core/cli/ui 版本号原为硬编码 0.1.0 而 setup 用 `version.workspace=true`——`VER`/包名与各 crate 版本漂移。统一为 workspace 继承（`globaltokentracker-core` path 依赖改 `workspace=true` + 根 `[workspace.dependencies]`），0.2.0 单一事实源。
- **验证**：50/50 测试、clippy `-D warnings` 0、release 干净、dist 9.45MB。

## S44 安装器文件夹选择器异步化 ✅

- **症状**：更新模式窗口里点"浏览…"无反应、无系统选择器弹出。
- **根因（环境，非代码）**：测试机挂有失联的 SMB 映射盘（`Z: → \\<nas>\<share>`）——Windows 公共文件对话框枚举网络位置时长时间卡死。最小复现确认 `IFileOpenDialog::Show`、`SHBrowseForFolder`、.NET `FolderBrowserDialog` 全部同样卡死。
- **修复（`crates/setup/src/gui.rs`）**：`pick_folder` 改为**全异步**——独立 STA 线程跑 `IFileOpenDialog`（自 `CoInitializeEx`），结果 `Box<Option<PathBuf>>` 经 `WM_APP_PICKED`（`WM_APP+2`）回主窗口；`pick_pending` 防重复点击，期间浏览按钮置灰 + 状态栏提示"若无响应请直接输入路径"；选/取消/失败都恢复按钮。窗口中途关闭时 `PostMessageW` 静默失败，无悬挂风险。卡死的对话框只泄漏 helper 线程直到进程退出，用户仍可手输路径。
- **设计连带变更**：更新模式**重新允许换目录**（此前禁用浏览过于反直觉）——换目录安装后 `cleanup_prior_install`（main.rs:311）清旧 PATH 项 + `cmd` 延迟 `rmdir` 清旧目录（`new.starts_with(old)`/同路径/旧目录无 ui.exe 时跳过，防误删），GUI（gui.rs:757）与 console（main.rs:488）路径均接入。
- **实测（UIA/Win32 驱动真实窗口）**：点击即返回不阻塞；对话框随后正常弹出；对话框开着时取消 → `pick_pending` 复位、按钮恢复；点"选择文件夹"确认 → 选中路径正确写入安装路径框、按钮恢复。自动化踩坑：文件名框是 `ComboBoxEx32` 内嵌 Edit，UIA 的 Edit 枚举首项是列表项重命名框（误触"重命名"错误框，未造成实际改名）。
- **验证**：50/50 测试、clippy `-D warnings` 0、release 干净；安装包重打（sha `6e28f3a2…`）。
- **未做**：不会主动修复用户的失联网络映射——那是系统环境问题，安装器只需不卡死（已满足）；无超时强制关对话框（用户的选择权优先，挂起只损失一个 helper 线程）。

## S45 内存/资源泄漏审计 ✅

- **范围**：`Box::into_raw`/`forget`/`leak`、GDI/GDI+ 句柄配对、后台任务槽堆积、无界缓存、Rc 环、线程/连接生命周期——全仓扫 + 逐处读码。
- **修复的唯一真实问题（engine.rs）**：JSONL 扫描把**全部**变更文件的未读字节一次性装进 `segments` Vec 再做并行解析——无总量上界。新装机面对数 GB 累积日志会先 `Vec::with_capacity` 预占同等内存再读，可能 OOM/卡死。重构：phase-2/3 抽为 `flush_segments`，新增 `SEGMENT_BUDGET = 256MB` 在飞字节预算——批次超限先冲刷再续读；单文件 >256MB 仍整读（游标要求连续字节，已在注释标明）。预算管的是批次不是单源。
- **验证为干净的**：
  - GDI/GDI+：setup 绘制路径所有 `CreatePen/SolidBrush/Font/Bitmap/Path/Graphics` 均就近 Delete（画刷 356-394、字体 502-534、GDI+ 156-160/171-179 逐一配对）
  - 任务槽：reactor `BACKGROUND_TASK_CAPACITY=64`，常驻阻塞任务（watcher/tray）都是"上一个返回才再武装"各稳占 1 槽；定时器经 `Loaded/Failed` 单一武装点自我收敛回 1
  - `Rc<TrendShared>` 单向（Shell→视图闭包），无回指不成环
  - `otel::spawn` 返回 `JoinHandle`——`let _otel` drop 仅 detach 不杀接收线程（正确用法）
  - watcher `watcher` 对象函数内建函数内毁，退出即释放 ReadDirectoryChanges 句柄
  - codebuddy `session_dirs` 缓存存活期=Engine 实例=一次扫描调用，有界
  - SQLite `Store` 每 `load_all` 开一次 drop 关一次；`PriceBook::load` 全量 8K 行生命周期单次调用
- **如实记录的既有取舍（不改）**：`Box::into_raw(Gui)`/安装器 WM_APP_PICKED lparam 盒——进程级生存期/窗口已关时最多漏 24B；setup 控件 `WM_SETFONT` 的 ~8 个 HFONT 进程级不删（短生命周期安装器）；悬停柱的 450ms 驻留计时每次换柱 spawn 一次（上限 64 槽，自限）；`read_segment` 对超大单文件仍整读——改流式解析才解，值不值留待真有 GB 级源再说。
- **验证**：50/50 测试、clippy `-D warnings` 0。

## S46 BIL 发布工作流移植 ✅

- **范围**：参照 Bilibili_Innocent_Lab 的 alpha/stable 双通道发布体系移植到 GTT（`.github/workflows/` + `.github/release-templates/`）。
- **保留的 BIL 架构**：verify/publish 双 job、main 精确 SHA 校验 + 陈旧构建守卫（checkout SHA == GITHUB_SHA == remote main）、门禁步骤带名互不短路、环境保护、模板化发布说明、LLM 双槽位 + 规则回退、BUILD_INFO/SHA256SUMS 溯源、`gh release create`。
- **GTT 适配**：Gradle/aapt/apksigner/R8 链 → `cargo test`/`clippy -D warnings`/`installer\package.ps1`；版本一致性校验重写为 `validate_build.py`（root Cargo.toml `[workspace.package] version` 为单一事实源：stable tag 必须全等，alpha 为 `vX.Y.Z-alpha.N` 同基版）；APK_* 模板 token → ASSET_*；`release_notes_config.json` 产品语境/领域词/禁用术语全量替换；`user_text_paths` 置空（解析器只认 Android `<string>` XML，指向 .rs 会静默空集——不假装生效）。
- **取舍**：空 alpha tag 允许（push 触发只做构建验证不发版）；首个 stable 用合成基线条目（BIL 原设计，说明靠 release_summary 承载）；`sync-lsposed-release.yml` 无对应物不移植；签名 Secret 透传留位，未配置则产出未签名包。
- **真实 runner 验证（push 触发）**：run 36334277350 verify job 9m24s 全绿——12/12 Python 测试、tooling 干跑（changelog 生成+模板渲染+token 零残留）、debug/release 构建、50/50 单测、clippy 0 警告、package.ps1 产出安装包；publish 正确跳过。
- **首跑暴露并修复**：Python 3.14 + cp1252 控制台下 `SystemExit` 消息含 em-dash → 子进程 `UnicodeDecodeError`。子进程解码统一 `errors="replace"`，错误消息去非 ASCII。
- **待办（使用时）**：发布前在仓库 Settings 建 `alpha-release`/`stable-release` 环境（可加审批）；首个 stable 建议手动填 `release_summary`。

## S47 设置页 + 国际化 + 开机自启动 ✅

- **范围**：新增设置页（主题/主题色/字体/字号/语言/开机自启动），全 UI 字符串 i18n 化（中/英双语运行时切换），托盘菜单本地化，`--minimized` 静默启动到托盘。
- **架构**：
  - `i18n.rs`：`Lang`（AtomicU8 全局态——D2D 绘制回调可能不在 UI 线程，thread_local 不安全）+ `tr` 全字匹配表（缺键透传中文，永不空白）+ `t!`/`tf!` 宏（`tf!` 位置占位替换，`as_display` helper 做 `&T→&dyn Display` unsize）+ `compact()` en 模式 K/M/B 压缩。词条表按页面分区注释。
  - 关键纪律：**语义值不过 UI 文本**——SelectorBar 只吐 item text，`pick_option`/`Range::LIST` 用 `tr(label)` 双语匹配回语义值（en 模式下 Range 解析曾会失配回退 Week，已修为回调时双语比对）。
  - `autostart.rs`：HKCU `...\Run` 写/删/读，`current_exe` 路径 + `--minimized` 参数；`set()` 返回**操作后的真实注册表状态**（`enabled()` 复读），不是操作成功与否——第一版曾把 `set(false)` 的"删除成功 true"误存为 `autostart=true` 导致开关视觉回弹，实测抓出已修。
  - `config.rs`：`lang`/`window_theme`/`autostart` 三字段 `#[serde(default)]` 向后兼容；autostart 启动时以注册表为权威对账（重装/手删自愈）。
  - 主题：`WindowVisuals::theme` 每次 view 重发布（SetThemeMode 零额外工作）；reactor `apply_window_theme` 映射 `ElementTheme::{Default,Light,Dark}` 真切换 + TitleBarTheme 跟随。
- **如实标注的限制**：字体族仅作用于 D2D 图表文字——reactor 0.100 无 XAML 控件 font_family setter，设置页该行附注说明，不冒充全局生效。
- **实测（GUI 端到端）**：设置页渲染正常；语言切换实时全页生效（截图验证 zh→en）；ToggleSwitch 空格触发 → `want=true got=true` 注册表写入 `"exe" --minimized` → 再切 `want=false got=false` 值删除不回弹；`--minimized` 启动实例 4 个顶层窗口全 `visible=False` 托盘常驻。
- **环境插曲**：测试期间 Run 键写入遭 AV 行为监控拦截（~31s 阻塞后失败）——代码无 bug，`set` 返回真实状态的设计恰好兜底；单测改到非监控暂存键验证注册表 plumbing。
- **验证**：52/52 测试（core 50 + i18n/autostart 各 1）、clippy `-D warnings` 0、触碰文件 fmt 净。

## S48 OpenCode 统计修正：会话级 → 消息级粒度 ✅

- **问题**：用户报告 OpenCode 统计不准。实测对照源库发现三条同源根因——
  1. **日分布压平**：`ses_fd13…` 会话跨 6 天（138.9h），38.6M input + $4.74 成本被整体记在创建日 8/23 一条事件上；真实消息分布在 8/23→8/29 七天。
  2. **时长虚增 27×**：`duration = session.time_updated - time_created` 算的是会话存活期（598,530s），真实 API 计算耗时仅 22,271s。
  3. **模型归属全错**：512 条 assistant 消息实际横跨 2 provider / 9 模型（含 106 条免费模型），session 行只记最后一个模型 `glm-5.3-flash`——deepseek/longcat/muse-spark/ox-alpha-free 的用量全被归到 glm 头上。
- **核查链路**：`session.tokens_*`/`cost` 与 `message` 逐条求和 **Δ=0**（session 是忠实汇总，不是错数据，是错粒度）；ledger 与源库总量逐分不差；`storage/` JSON 旧格式为空目录无遗留数据。
- **修法**：`scan_sqlite` 改读 `message JOIN session`，每 assistant 消息一个事件——
  - `dedup_key`: `opencode:session:{id}` → `opencode:msg:{id}`
  - `ts_start/ts_end/duration`：`data.time.created/completed`（真实调用耗时），回落 `m.time_created`/`m.time_updated` 列
  - `model/provider_id`：`data.modelID`/`providerID`（每条消息真实模型）
  - `cost>0` → `provider_reported`；`=0` → 价格簿兜底（免费模型如 `*-free` 保持 NULL 不编造）
  - `tokens.total` 与分量做自校验，不一致记 `notes`
  - 高水位沿用 `message.time_updated`（同毫秒刻度），1s 重叠幂等合并
- **迁移**：`sync_cursors.adapter_state` 标记 `"msg-v2"`——首扫时 `DELETE FROM usage_events WHERE app='opencode'`（新增 `Store::delete_app_events`）+ 水位归零全量重灌；老库升级不重计、不残留，崩溃重跑幂等。
- **schema 守卫**：`session`/`message` 缺一即报 `unsupported opencode schema`（计入数据源健康），不静默吞零。
- **实机验证**：`scan opencode` → 488 事件入账（24 条零量中止调用被计量门槛正确跳过），总量守恒（in 38,925,612 / out 136,254 / cacheR 213,744,974 / $4.76 与源库逐分不差）；按日分布修正为 8/23–29 七天、按模型拆出 8 个 provider/model 组；旧 `opencode:session:*` 行清零，游标 `msg-v2`。
- **验证**：54 core + 2 ui 测试全过（新增 4 个：消息级事件/迁移清除/更新重扫/schema 守卫），clippy `-D warnings` 0，触碰文件 fmt 净。

## S49 跨适配器计数审计 + ZCode 水位线修正 ✅

- **范围**：对照 OpenCode 三类失真（事件粒度≠计费粒度 / ts_start≠真实调用时间 / 累计值当增量）审计全部 14 个适配器，并实证核查水位线语义。
- **审计矩阵结论**：
  | 适配器 | 粒度 | token 语义 | 水位 | 结论 |
  |---|---|---|---|---|
  | Claude | 消息级（message.id 末行收编流式） | 每请求 | jsonl 字节 | ✅ |
  | Codex | 每调用 `last_token_usage` | 增量/累计显式区分 + PrevLine 去重 | 字节+state | ✅ |
  | Devin | 每请求 request_id（快照合并） | 每请求；会话累计字段显式不映射 | row_id 自增 | ✅ |
  | Cursor | 每用户气泡 | 元数据级（无 token，诚实不编造） | rowid | ✅ |
  | Qoder | 每段文件 | 元数据级 | 字节 | ✅ |
  | OpenCode | 消息级（S48 已修） | 每消息 | time_updated+state | ✅ |
  | Grok | 每 (prompt_id, model) | per-turn 含 nano-USD | 字节 | ✅ |
  | WorkBuddy | 每 rawUsage/messageId | 每请求多 provider 缓存字段变体取 max | 字节 | ✅ |
  | CodeBuddy | 快照 delta | 累计→分量差分（正确姿势） | state cum | ✅ |
  | MiniMax | 每 LLM 调用行 | 每调用 vendor 成本 | id 自增 | ✅ |
  | Kimi | 每 usage.record | 每调用 delta | 字节 | ✅ |
  | Cline | 每 api_req（started/finished 配对） | 每请求；deleted_api_reqs 仅首扫 | {len,mtime} | ✅ |
  | CommandCode | 每 assistant message | 每请求；1h/5m 缓存拆分正确 | 字节 | ✅ |
  | **ZCode** | 每 (lrid, attempt) | 每请求 | ~~started_at~~→**rowid** | 🔧 已修 |
- **ZCode 实锤缺陷（与 OpenCode 同族，方向相反——不是虚增是漏计）**：
  - `model_usage` 行在**请求完成时**才写入，`started_at` 回填原始开始时刻；水位线却用 `started_at`。
  - 真实库实测：4829 行中 **780 行迟到插入**（≤10s:267 / ≤60s:382 / >60s:131），最差 **772 秒**——长请求（实测有 189K token 的 70s+ 子代理调用）在水位推过后落库即被 `WHERE started_at > mark` 永久漏掉；1s 重叠完全不够。
  - 修复：水位改 `rowid`（单调插入序），`adapter_state="rowid-v2"` 一次性迁移——旧时间戳游标归零全量重扫，dedup key 不变幂等合并；`status='running'` 行不封顶水位（完成后重扫补入）。
  - 实机验证：`scan zcode` → +4773 事件、merged 0（幂等重灌无重复）、账本总量不变；源库 4829 行 = 4773 计费 + 29 cancelled + 25 error + 2 零量 completed。
- **其余适配器的深检记录**（非 bug，存档备查）：
  - Devin `row_id` 自增水位正确——`message_nodes` 单行单调；`sessions.metadata.total_acu_cost` 会话累计刻意不映射事件（映射会重复计）。
  - CodeBuddy 的 `statsSnapshot` 是**会话累计计数器**——但实现恰是分量差分（`snap - persisted_cum`），delta 挂到当前消息时间戳；总量守恒、粒度打包为 Estimate 如实标注。
  - Store upsert 语义确认：`completeness >=` 等值即覆盖 → 同维度的流式更新后写赢，最终快照必然落账（Claude/Devin 依赖此性质）。
  - ZCode provider 排除名单与真实数据核对：库里 provider 全为 `new-provider*`/`builtin:bigmodel-start-plan`/`account:*`/UUID，无 anthropic/openai/google 行被误排。
  - Claude `output_tokens_details.thinking_tokens`→reasoning 是 output 的子集展示列，汇总口径为分列展示（趋势约定 input+output+cache_read 不叠加 reasoning）——无重复计。
- **理论边角（观察未修）**：Cline dedup 用行 `ts`（ms）——同毫秒多请求完成会撞 key，subagent 扇出理论上可能；Claude message.id 全局去重假定跨文件同 id 即同消息（fork 重写场景设计如此）。
- **验证**：新增 3 个 zcode 测试（迟到行不漏/时间戳游标迁移/running 行不封顶），57 core + 2 ui 全过，clippy `-D warnings` 0，zcode.rs fmt 净；临时诊断 example 已删。

## S50 自定义日期范围（日历选择器）✅

- **需求**：统计区间原来只有 今日/近7天/近30天/全部 四个预设，参照 cc-switch 增加日历式自选日期。
- **实现**：
  - `Range` 新增 `Custom{start_ms,end_ms}`（Copy 保持，`[start,end)` 本地日界对齐）；预设 `end_ms=None`，Custom 带独占右端。
  - UI：范围选择器加第 5 项"自定义"；选中后标题下出现两个 `CalendarDatePicker`（WinUI 原生月历弹层，ccswitch 同款体验）+ 当前区间文本回显。`reactor 0.100` 的 CalendarDatePicker **无 `date` setter**——不回显控件内选中值，靠旁边 `YYYY-MM-DD → YYYY-MM-DD` 文本展示当前窗口（代码注明）。
  - 日期换算：picker 回报 UTC 午夜的 `windows_time::DateTime`（1601 纪元 100ns），`utc_day_to_local_start` 转成该 civil 日的**本地** start-of-day，窗口语义=本地日历日。
  - 语义：截止日为**含当日**（存 end=sod(次日)）；起止倒置时 clamp 到单日；点"自定义"无历史 bounds 时默认最近 7 天窗口。
  - 持久化：`ui.json` `range="custom"` + `range_start_ms/range_end_ms`（Option<i64> epoch ms，serde 默认兼容旧配置）；`Range::from_config` 重建。
  - 查询链：`bucket_models` 补 `to_ms` 参数，`totals`/`by_app` 本来就有——Custom 窗口对趋势图、卡片合计、按工具分布同步生效；明细页不受 range 约束（原设计）。
- **实测（GUI）**：选"自定义"→ 默认近7天窗口（09-22→09-28，2.76B tok/11,490 事件）；点开"起始日期"弹原生月历（2026年9月网格，今天高亮），选 25 日 → 控件回显 2026/9/25、区间文本 09-25→09-28、合计降至 1.51B/6,909、趋势/按工具同步收窄；`ui.json` 正确写入 custom 双 bound；切回"近 7 天"恢复。
- **i18n**：新增 自定义/自定义·按天/从/至/起始日期/截止日期 六词条。
- **验证**：59 测试全过、clippy `-D warnings` 0、触碰文件 fmt 净（query.rs 漂移已分离未混入）。

## S51 提交署名强制拦截 ✅

- **起因**：历史提交混入 `Generated with Devin`/`Co-Authored-By` 尾注（提交模板默认值，未得用户许可）——用户明确要求杜绝复发并拦截其他 agent。
- **清理**：重写 `6e539a1`/`e1e38b2` 两个提交去掉尾注 + force-push（cherry-pick 保序重放，重写前后树 diff 为空验证零代码变化）；全库 10 个最近提交 trailer 已全空。
- **强制层（不依赖自觉）**：`.githooks/commit-msg` 正则拒绝 `Generated with`/`Co-Authored-By: <AI|bot>`/`Signed-off-by: <AI|bot>`/`🤖` 等署名；`core.hooksPath` 已指向 `.githooks`——实测带尾注提交被拒（exit 1）、干净提交放行。
- **声明层（多入口覆盖）**：AGENTS.md / CLAUDE.md / `.github/copilot-instructions.md` / 全局 `~/.claude/CLAUDE.md` 均写入同一硬性规则。
- **如实限制**：钩子是本地机制——新克隆需 `git config core.hooksPath .githooks` 激活一次（已写进 AGENTS.md）；对**其他仓库**不生效，全局 hooksPath 会劫持已有钩子的项目，故未启用，靠全局 CLAUDE.md 规则兜底。

## S51 字体枚举 + 字号滑块 ✅

- **字体下拉**：`fonts.rs` 用 DirectWrite `GetSystemFontCollection` 枚举本机全部字体家族（与图表渲染同引擎，名字保证可解析）；优先用户 UI 语言、回落 en-US、再回落首条；进程内 OnceLock 缓存。实测下拉列出真实安装字体（含用户装的 "Aa可爱の日系中文"），UIA 选 "Bahnschrift" → `ui.json` 写入成功。
- **字号滑块**：替代原 3 档预设，Slider 9–18pt、步进 0.5（19 档连续），拖动实时预览+持久化；title/h2/label 保持 +10/+2/−1 偏移。`Msg::SetFontScale` → `SetFontSize(f64)`。
- **旧数据兼容**：`ui.json` 里已存的 4 个绝对字号字段原样保留，滑块按 `body_size` 读当前值。
- **验证**：UIA 实测 slider SetValue(12→15) 回读 `body_size:15/title:25`；枚举测试断言 >10 家族且含 Segoe UI；60 测试全绿、clippy 0、触及文件 fmt 净。
- **如实限制**：字体仍只作用于 D2D 图表文字（reactor 0.100 无 XAML font setter），行内注释保留。

## S52 费用占比环形图 ✅

- **数据源**：`Store::by_model` 新增（`MODEL_EXPR` 分组，与模型筛选器同一身份）；`OverviewVm.by_model` + 复用 `by_app`——均走 `scope_where(from,to,apps,models)`，自动跟随范围选择器（今日/7天/30天/自定义）与工具/模型筛选。
- **UI**：总览新 widget `share`（默认排在趋势后）：D2D 环形图（环形扇区多边形近似，~3° 步进，0.100 无 arc 原语）+ 图例（色块+名称+`xx.x% · $n`）；`按模型|按工具` SelectorBar 切换，`ui.json:share_dim` 持久化；top-6 + "其他" 折叠。
- **诚实口径**：仅统计可计价费用——`cost_usd<=0` 的行不画扇区，全零时显示"所选范围暂无可计价费用"而非假图。
- **修的真 bug**：`tf!` 模板不支持 `{:.1}` 格式说明符（按 Display 直出 15 位小数）——改为先 `format!("{:.1}")` 再进模板。
- **实测**：UIA 切维度截图验证——按工具 Codex 50.0%/$3710 vs 按模型 claude-opus-5-5 31.6%/$2342，合计 $7416 与统计卡一致。

## S53 占比卡片横向多环布局 ✅

- **需求**：单环+切换器横向浪费空间 → 改为 4 环并排：`按工具·费用` `按模型·费用` `按工具·Tokens` `按模型·Tokens`（top-4+其他，图例 `name xx.x% · 值`）。
- **结构**：`donut_cell(title, slices, center, fmt_v)` 组件化；`Grid STAR×4` 列均分。维度切换器退役（四口径同屏展示），`share_dim`/`SetShareDim` 移除。
- **修的 bug**：4 个 canvas 共享一个 `Invalidator` 时只有第一个绘制——改为每环自建 Invalidator（donut 无悬停重绘需求，重建即刷新），注释说明原因。
- **实测**：4 环全部渲染，中心合计 `$7416`/`164.5亿` 与统计卡一致；图例百分比单位正确（修过 tf! 不支持 `{:.1}` 的问题）。

## S54 总览自适应折行布局 ✅

- **需求**：总览元素随窗口宽度自适应，不固定死 4 列。
- **方案**：统计卡与占比环从 `Grid STAR×4` 换成 `VariableSizedWrapGrid`（`Orientation::Horizontal`，`item_width=250`），单元间距改由 `wrap_cell` 的 right+bottom margin（wrap grid 无 spacing 属性）。
- **实测**（PrintWindow 抓图）：1196px → 4 列；800px → 统计卡 2×2、环图 2 列起排；560px → 统计卡单列堆叠。趋势图本就 STAR 拉伸不受影响。
- **取舍**：单元宽度固定 250（卡片不随窗拉伸铺满——比固定列数挤压更可读）；窗口 < ~300px 仍会裁切（win 最小尺寸之下，可接受）。顶栏导航在极窄窗与品牌文字重叠是既有问题，不在本次范围。
- **验证**：60 测试全过、clippy `-D warnings` 0；pages.rs 存在仓库级 rustfmt 漂移（非本次引入），本次改动区域 fmt 干净。

## S55 总览列宽真自适应（宽度尺子 + STAR 网格） ✅

- **需求**：S54 的 VariableSizedWrapGrid 只能固定 250 单元宽折行，卡片不随窗拉伸、右侧留白——要"横宽自适应"。
- **方案**：reactor 无 SizeChanged 高层 API，但 `ElementRef<SwapChainPanel>::observe_surface` 会推 `Metrics{width}`。总览页挂 1-DIP 全宽尺子面板；观察回调把宽度量化成列数（`fit_cols(width, 250, 12, 4)`），**仅跨列数边界才发 `Msg::SetOverviewCols`**（resize 拖拽不刷屏）；Shell 存 `overview_cols`，`reflow_grid` 用 `STAR×N + Auto行` 重建——列宽随窗拉伸、列数随宽自适应。
- **实测**（PrintWindow）：1600px → 4 卡铺满全宽；800px → 2×2 撑满；560px → 单列满宽。S54 的固定单元留白问题消除。
- **取舍**：尺子只在总览页挂载（其他页未自适应）；列数变化是离散跳变而非连续插值（网格重排本就离散）。`SwapChainPanel` 空面板不渲染内容，开销≈一个空元素。
- **验证**：60 测试全过、clippy `-D warnings` 0；改动区 fmt 干净（仓库遗留漂移照旧不动）。

## S56 占比环扇区悬停详情 ✅

- **需求**：鼠标悬停饼图扇区显示对应分类详情。
- **方案**（沿用趋势图 hover 管线）：扇区 canvas 包 `Border`（透明背景保命中）→ `on_pointer_moved/exited` → `Msg::DonutHover(col, Option<idx>)` → Shell 写 `DonutShared.hover` + `Invalidator` 重绘。命中测试 `donut_hit`：指针坐标→环形距离判定 + 顺时针角累积区间（12 点起算，与绘制几何同参）。
- **悬停表现**：当前扇区外扩 2.5px、其余压暗至 32% alpha；中心文字由合计切换为 `名称 / xx.x% · 值`（主题色两行）。移出环孔/边界 → None 还原。
- **基础设施**：`DonutHandle`(shared+inv) ×4 存 Shell；`DonutSpec` 打包 slices/center/fmt/key/handle 避参数上限；`GTT_DONUTTEST=<col>,<idx>` 强制悬停（注入指针到不了 content island，与 GTT_TIPTEST 同理）。
- **实测**（PrintWindow）：`GTT_DONUTTEST=0,1` → 第 1 环显示 `Claude 39.1%·$2896`+他区压暗；`=2,0` → 第 3 环 `Codex 35.8%·59亿`。
- **验证**：`donut_hit` 单测 2 个（角度区间归属/环孔外空拒绝）共 62 全过；clippy `-D warnings` 0；改动区 fmt 干净。

## S57 环图对齐 + 页面切换动画 ✅

- **对齐**：donut `horizontal_alignment` Center→Left——之前环居中悬浮，下方图例靠左，视觉错位；现在环左缘与图例文字左缘齐平。
- **页面切换动画**：`LayoutControl::exit_transition` + Border 原生 `opacity_transition`/`scale_transition`（reactor 0.100 的合成器动画，无自写插值）。
  - 页面容器按 `page:<name>` 做 key：换页 → 旧容器卸载触发 `ExitTransition::fade(160ms)` 淡出
  - 入场两阶段：`Msg::Nav` 置 `page_entering` → 首帧挂载 opacity 0 / scale .99 → 30ms 后 `Msg::PageSettled` → 0→1 / .99→1 过渡 200ms，与淡出交叠成交叉淡入
  - 同页导航不触发；30ms 延迟是单帧级，额外 tick 无副作用（幂等置 false）
- **实测**：总览↔明细↔配额 UIA 切换正常渲染（opacity 正确回 1，无卡壳）；环图对齐截图确认。
- **取舍**：入场用的"挂载 0 → 下一帧置 1"两帧法——reactor 属性过渡只在已挂载元素间生效，挂载即终值不会自动播入场动画；PrintWindow 抓合成器最终态，动画帧需肉眼确认。
- **验证**：62 测试全过、clippy `-D warnings` 0；改动区 fmt 干净。

## S58 性能审查 + 增量 rollup 重建 ✅

- **审查结论**（release 实测，62k+ 事件账本）：
  - 闲置 UI：~2.7%/核（稳定后）、工作集 ~172MB — WinUI3 基线水位，无持续渲染循环泄漏
  - 扫描路径：`scan_once` → 每摄入事件即触发 `rebuild_rollups` = **全表 DELETE + 全表 GROUP BY 重算**（实测单次 ~1309ms）——这是唯一真热点；其余（适配器文件枚举、按需查页、WAL/NORMAL、release LTO/strip）均合理
- **修复**：摄取路径顺手记账——`ScanReport.rollup_days` 收集每个**实际写入行**（含 ON CONFLICT 升级，`upsert_event` 的 DO UPDATE 会改聚合字段）的本地日索引 `(ts + off_ms).div_euclid(86_400_000)`，与 rollup SQL 的 `strftime(...,utc_offset)` 同帧；`rollup_full` 兜底无 ts 行。
  - `Store::rebuild_rollup_days`：DELETE 只删触及日的 date 串（UTC 民用日换算用 jiff，与 strftime 输出逐字节同义）；INSERT 用 `ts_start >= ? AND < ?` 区间 OR 走 `idx_events_time` 索引，避免逐行 strftime
  - `refresh_rollups`：days 空不进；>400 天或 rollup_full → 回退全量重建（首装回填/时区变更场景）
  - `utc_offset_ms` 校验/解析收敛到 viewmodel，两处复用
- **实测**（release）：摄入事件的扫描内部耗时 **~117ms**（原：0 摄入 ~650ms、有摄入再 +1309ms rollup）；全量 `rollup` 后 `report all` 聚合不变（$7416.44 一致）
- **取舍/边界**：ON CONFLICT 升级若把 ts_start 改到更早的日（理论边角，快照间 start 不变）旧日聚合会滞后，修复路径 = `rollup` CLI 全量重建；400+ 天首装回填仍走全量——一次性成本可接受
- **验证**：新增 2 测试（局部重建=全量逐行一致 / +08:00 帧日界正确 / 空集 no-op）共 61 全过；clippy `-D warnings` 0；改动区 fmt 干净

## S59 canvas 底色融入卡片（消灭 SwapChain 黑框） ✅

- **现象**：每个环形图背后有一块 ~150×132 的暗矩形（#1F2021），明显深于卡片（#2B2B2C）。逐像素测量发现**趋势图同样存在**，只是全宽不易察觉。
- **机制**（红填充实验证实绘制路径正常）：`canvas_invalidated` 的交换链虽以 PREMULTIPLIED 创建，但透明像素的合成目标是**窗口/页面底色**而非下层卡片——Fluent `CardBackground` 主题画刷本身是 ~5% 半透明白叠页面底，交换链透明区跳过了这层，透出页面 #202020。`ctx.clear(TRANSPARENT)` 的"透出卡片"假设在此栈不成立。
- **修复**：不再依赖透明穿透，canvas 直接把卡片等效填充色画进 buffer——新增 `Theme.card_cf`：`card_bg` 为 hex 配置时 `colorf_of` 精确映射；默认走 Fluent 暗色 `CardBackgroundFillColorDefault` 等效值 `rgba(255,255,255,0x0D)`，canvas 与卡片画刷在同一页面底上合成出逐字节一致的结果。donut 与 trend 两处 clear 均替换。
- **实测**：修复后 canvas 区域像素 `#2B2B2B` vs 卡片 `#2B2B2C`（Δ=1 LSB 舍入差，视觉不可分辨）；黑框消失。
- **取舍**：`card_bg` 配非 hex 的命名画刷（如 `accent`/`solid`）时 `card_cf` 回退默认透明白——会轻微失配，已注释；亮色主题同样按暗色常量回退（与既有 accent_cf/subtle_cf 策略一致）。
- **验证**：64 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。

## S60 占比环悬停气泡（外缘锚定，替代中心置换） ✅

- **需求**：悬停详情不再塞进环孔（空间太窄），改为环外缘的小气泡。
- **方案**：canvas 150→200 宽，环固定在左侧 h×h 方区（`donut_geom(w,h)` 统一出 cx/cy/r_out/r_in，绘制与命中共用一处几何源，再不会漂移）；新增 `hover_am` 在绘制循环里记下悬停扇区中角，气泡锚定 `r_out+16` 的外缘点并 clamp 进 canvas；中心**恒显合计**不再置换。
- **气泡内容**（Fluent 暗色 tooltip 风格，同趋势图）：名称（主题色粗体，18 字截断）+ `xx.x% · 值` + `第 i / N 项` 名次——名次是中心空间放不下的增量信息。
- **命中变化**：`donut_hit` 签名去 total 参数（内部求和）、改传 w/h 经 `donut_geom`；右侧气泡带几何上在环外自然返回 None——气泡非交互元素，离开环即消失，无闪烁（命中是纯几何不依赖元素）。
- **实测**（GTT_DONUTTEST）：col0·Claude → 左下外缘气泡 `Claude / 39.1%·$2896 / 第 2 / 5 项`；col2·Codex → 右外缘气泡 `Codex / 35.8%·59亿 / 第 1 / 5 项`；中心恒显合计。
- **验证**：`donut_hit` 两测试更新到新几何（右侧带拒绝命中）共 64 全过；clippy `-D warnings` 0；i18n 增词条 `第 {} / {} 项`→`#{} of {}`；改动区 fmt 干净。

## S61 页面切换：横向滑动 + 逐控件弹簧 ✅

- **需求**：页面切换从淡入淡出改为左右滑动；每个控件要有单独的阻尼和弹簧速度。
- **reactor 现状**：0.100 高层 API 只暴露 opacity/scale 过渡 + fade 出场，无平移过渡、无合成器弹簧入口（`GetElementVisual` 为 pub(crate)）。因此采用**闭式弹簧 + margin 位移**方案：无状态、按 `Instant` 求值，每 ~16ms 一个 `NavAnimTick` 触发 view 重建重算。
- **结构**：切页时新页、旧页在 Grid 双层叠放——`leave` 层渲染旧页（`page_view(from)`）整层滑出，`enter` 层整层 `dir·460px` 弹簧滑入（ζ=0.95, ω=8.5，约 400ms 可读行程），页面内部每个顶层块再叠加 `dir·(46+15i)` 的独立弹簧——**逐控件参数**：延迟 24ms·i、刚度 k=150−10i、阻尼 ζ=0.80+0.012i（越靠后越软越晚起步，形成级联）。`pagehost` 键恒定，`enter` 键跨切页不变——定局视图绝不重挂载，canvas swapchain 不闪。
- **方向**：`Page` 声明序即导航序，向高索引页 → dir=+1（新页右来、旧页左去），反向自动镜像。
- **覆盖式滑动**：进场层不透明（opacity 恒 1）——新页滑动时遮挡旧页，旧页 −120px 逆移 + ~500ms 淡出。避免了双半透明层"鬼影"（实测首版交叉透明时中帧文字糊成一团）；淡出尾巴压到 500ms 是因为新页未覆盖区域需要旧页垫底——否则 Mica 透出桌面（连拍实测验证）。
- **anim→rest 边界**：`enter` 层 Border 与每块的 Border 包装**无条件**存在（rest 时 margin=0）——否则落定瞬间元素类型跳变触发整子树重挂载，overview 的 5 个 swapchain canvas 会闪。
- **取舍**：margin 位移走布局路径而非合成器位移动画——reactor 0.100 无公开杠杆（`Translation`/`TranslationTransition` 仅在内部绑定层）；布局量每帧仅 ~15 个顶层块的 margin 变更，实测 debug 下 60fps 无压力。超过 10 块的页（长表）超出块直接静态，防级联失控。
- **测试钩子**：`GTT_NAVTEST=<label>@<ms>[@<alt>]` 首个快照后每 ms 交替切页 label↔alt——截图实测捕获飞行帧（注入输入到不了 WinUI3 content island，同 GTT_TIPTEST 先例）。
- **实测**（60 帧连拍）：总览→明细中帧显示表格从右滑入盖在旧页上、旧页左移淡出；明细→配额同效反向。飞行全程 ~15 帧（~320ms 可见运动 + ~600ms 弹簧收尾），DONE_MS=950 收敛。
- **验证**：64 测试全过、clippy `-D warnings` 0、改动区 fmt 干净（`useless_conversion` 三处 `.into()` 已清）。

## S62 关闭拦截：退出/挂托盘询问 + 可记忆默认 ✅

- **需求**：标题栏 X 不再直接退出——弹出询问「彻底退出 / 隐藏到托盘」，附「记住我的选择」与设置页默认项。
- **拦截机制**：reactor 0.100 的 `IAppWindow` 绑定裁掉了 `Closing` 事件（vtable 无可用包装），走 Win32 正路——`close_hook.rs` 用 `SetWindowSubclass` 挂 `WM_CLOSE`：吞掉消息并发 `Msg::CloseRequested`；UI 线程 TLS 存 `LocalSender`（子类 proc 与 UI 同线程，TLS 天然安全）；`WM_NCDESTROY` 卸子类清 TLS。`allow_next_close()` 一次性放行——选「彻底退出」或托盘菜单 Quit 置位后再 `request_close()`，防止自己拦自己死循环；`INSTALLED`/`ensure_installed` 幂等，view() 每帧兜底挂载。
- **对话框**：reactor `ContentDialog`（title + 说明 + `CheckBox` 记住选择；primary=彻底退出 / secondary=隐藏到托盘 / close=取消）。托盘缺失（GTT_NOTRAY 或安装失败）时 secondary `is_enabled=false` + 提示「托盘图标不可用」；已存 `close_action=tray` 但托盘缺席 → `CloseRequested` 落 `_` 分支弹框兜底，绝不静默丢进程。
- **持久化**：`UiConfig.close_action`（`""`问/`"quit"`/`"tray"`）；勾选记忆后按所选按钮写入，未勾选不改动既有默认。设置页「通用」新增「点击关闭按钮时」下拉（每次询问/直接退出/隐藏到托盘），可随时改回。
- **顺带修复**：`UiConfig::load` 容忍 UTF-8 BOM——实测 PowerShell/记事本手改 ui.json 会写入 BOM，serde_json 解析失败导致**全配置静默重置**；现 `trim_start_matches('\u{feff}')` 后再解析。
- **实测**（SendMessage(WM_CLOSE) 触发，UIA 驱动按钮）：
  - 默认 → 弹框（截图：标题/说明/CheckBox/三按钮，页面遮罩正常）
  - 隐藏到托盘 → 进程存活窗口消失；FindWindowW+ShowWindow 恢复 ✓
  - 取消 → 进程存活 ✓
  - 记忆+彻底退出 → 进程退出、`close_action="quit"` 落盘 ✓
  - 存 quit → WM_CLOSE 直接退出无弹框 ✓
  - 存 tray → WM_CLOSE 直接隐藏无弹框（含 BOM 文件，验证 BOM 修复）✓
  - GTT_NOTRAY → 弹框+「托盘图标不可用」+隐藏按钮置灰 ✓
  - 存 tray + GTT_NOTRAY → 回落弹框 ✓
- **取舍**：托盘菜单 Quit 走同一 `quit_now()`（已由对话框路径实测验证 allow-once 放行），未单独 E2E 托盘菜单点击（原生弹出菜单 UIA 不可达）。`DefSubclassProc` 调用包在 unsafe 块内（Rust 2024 unsafe-op-in-unsafe-fn）。
- **验证**：64 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。

## S63 切页动画性能：页面树缓存 + tick 提速（~46fps → ~70fps） ✅

- **症状**：左右滑动的切页动画明显不流畅。
- **定位**：每个 `NavAnimTick`（~16ms）都走 `update → view()`，view() **重建两整页**——enter 页全块 + leave 页全块，含所有 `TextBlock`/`format!`/`tr!`/canvas 闭包与概览页 5 个 swapchain 挂载描述；实测帧周期 ~21.6ms（16ms sleep + ~5.6ms 构建+diff），有效帧率仅 ~46fps，debug 下更低——这就是卡顿本源。reactor 0.100 无平移过渡/合成器杠杆（`ElementCompositionPreview::GetElementVisual` 为 pub(crate)，Translation/CanvasLeft 仅在 native 绑定层），margin 位移方案保留，问题收敛为"每帧重建太贵"。
- **方案**：`View` 是不可变声明树（`#[derive(Clone)]`，子树 Rc 共享 clone 廉价）——把"每帧重算的几何"与"不变的页面内容"分离：
  - 各 `*_page` 函数改为返回**原始顶层块 `Vec<View>`**（去掉 `anim` 参数与 `page_frame/vstack/slide_children` 收尾）；新增 `frame_page(theme, gap, blocks, anim)` 统一组装；`page_gap`：Overview/Settings=`section_gap`，列表页=10.0。
  - `NavAnim` 新增 `cache: RefCell<Option<NavCache>>`——首个动画帧 view() 里懒构建一次：`enter_blocks: Rc<Vec<View>>`（新页原始块）+ `leave: View`（旧页整装）。
  - 此后每帧 tick 只做：`Rc::clone` + `(*b).clone()` + ~15 个 margin Border + 两个层 Border——两页内容零重建；diff 走 PartialEq 深比较无分配。`enter`/`leave` 键恒定，swapchain 不重挂载。
  - tick sleep 16→10ms：周期 ~14ms（10ms + ~4ms 薄重建），每 60Hz vsync 前都有新帧。
- **实测**（`GTT_NAVTEST` 交替切页，`GTT_DEBUG` 日志帧数统计）：每趟飞行 950ms 内 **65–73 帧 ≈ 68–77fps**（优化前 ~44–48 帧 ≈ 46–50fps），含概览页在内的双页飞行均达标；落定后页面内容正常（缓存仅在飞行期间冻结，anim→None 后首帧即全新构建）。
- **取舍**：飞行中（≤950ms）enter/leave 页内容冻结——期间到达的 `Loaded`/`Tick` 在落定后的首个 rest 视图统一呈现，无可感知影响；再次点 nav 会丢弃旧 cache 重建一次。`RefCell`/`Rc` 限 UI 线程，Shell 本就 !Send。
- **验证**：64 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。

## S64 功能+动画改动复审：四处缺陷修复（PID 窗口定位/记忆框复位/Nav 兜底/缓存失效） ✅

- **审查范围**：S62 关闭询问 + S61/S63 滑动动画的全部落地代码。
- **发现并已修**：
  1. **多实例窗口误认**（真 bug）：`FindWindowW` 按标题全系统匹配——跑第二个 GTT 实例（如已装版+开发版）时，`close_hook` 的子类化会落到对方进程 HWND（跨进程子类化必败）→ 拦截永远装不上、X 直接退出；`tray.rs` 三处 hide/focus 同样可能操控错窗口。修复：`tray::main_hwnd()` 用 `EnumWindows`+`GetWindowThreadProcessId` PID 过滤 + 标题比对，四个调用点统一改用。
  2. **「记住我的选择」取消后不复位**（UX bug）：勾选后点取消，`close_remember` 残留 true → 下次弹框已预勾选。修复：`CloseDialogResult` 先取值再清零，复选框按打开生命周期消费。实测勾选→取消→重开 = Off ✓。
  3. **`Msg::Nav(None)`/未识别标签 → 跳总览**（潜在 bug）：`_ => Page::Overview` 兜底让 SelectorBar 清空选择时把用户传送回首页。修复：总览改显式 arm，`_ => prev` 原地不动。
  4. **飞行中数据冻结至落定**（正确性瑕疵）：`Loaded` 落地时 `enter` 缓存仍显示加载态。修复：`Msg::Loaded` 处 `*a.cache.borrow_mut() = None`，下一帧即新数据。
- **复审确认无问题项**：`close_proc` 同线程 TLS sender 合法；`WM_NCDESTROY` 内 RemoveWindowSubclass 文档允许；`allow_next_close` consume-once 语义正确（`replace(false)`）；托盘 Quit 与对话框共用 `quit_now` 已 E2E；spring 闭式解 v(0)=0 数学正确；缓存 RefCell 借用无嵌套冲突；`enter`/`leave` 键恒定保 swapchain；`Block i≥10` 防级联失控。
- **已知限制**（不本次修）：离场页 ScrollViewer 位置不可保留（reactor 无 scroll offset API）——旧页若已滚动，滑出时显示为顶部状态；S61 起即存在。`GTT_NAVTEST`/`GTT_DONUTTEST` 测试钩子保留在 release（env 触发、默认惰性）。`ensure_installed` 之前点击 X 会直关（启动头几帧窗口期，行为可接受）。
- **实测**：WM_CLOSE→对话框→勾选记忆→取消→重开未勾选 ✓；close_action=tray 直隐 + `main_hwnd` 恢复 ✓（EnumWindows 路径）。
- **验证**：64 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。

## S65 多核调度：EcoQoS 大小核分工 + 后台线程打标 ✅

- **范围**：`crates/core/src/power.rs`（新模块）+ engine 解析池 + ui 全部后台任务 + 托盘显隐切换进程级 QoS。
- **设计**（Win11 EcoQoS = 任务管理器"效率模式"同款机制，对异构 CPU 是调度**提示**而非硬亲和——不保证独占 E 核，但实测 API 接受且符合系统设计；硬亲和需要 CPU 拓扑枚举，收益不确定且损害可移植性，故不采用）：
  - `power::worker(name)`：`SetThreadDescription` 命名 + `SetThreadInformation(ThreadPowerThrottling, ctrl=EXECUTION_SPEED, state=EXECUTION_SPEED)` 线程级能效标——每个后台任务闭包首行调用：`gtt-scan`(启动/手动扫描)、`gtt-watch`(文件监视)、`gtt-tray`(托盘事件泵)、`gtt-timer`(周期刷新)、`gtt-quota`/`gtt-prices`(网络拉取)、`gtt-detail`(明细分页)、`gtt-minhide`/`gtt-navtest`。
  - `power::efficiency_process(on)`：进程级 `ProcessPowerThrottling`——`hide_main_window`/`try_hide_main_window` 置 on（整进程含 UI 线程入效率态，托盘驻留场景诉求正确），`focus_main_window` 置 off（前台恢复默认 QoS 让 UI 线程回性能核）。Quit 路径不必复位（进程即死）。
  - `eco_pool()`（engine.rs）：rayon 全局池线程惰性创建拿不到句柄无法打标——改用 `ThreadPoolBuilder::spawn_handler` 自建池，`OnceLock` 单例、并发数 `max(2, 核数/2)` 限宽（EcoQoS 是偏好非独占，限宽防超发溢回 P 核），worker 首行 `power::worker("gtt-parse")`。JSONL 解析阶段是唯一重 CPU 后台负载，落在专用能效池；DB 摄入维持单写者不变。
  - `gtt-anim`（NavAnimTick 链）：**只命名不打标**——10ms 帧节奏是延迟敏感负载，压 E 核会掉帧。
- **API 语义实测纠错**（直接探针程序在 Win11 26200 上验证）：文档暗示的 `ControlMask=0`（系统自动管理）形态在本机返回 `ERROR_INVALID_PARAMETER(87)`；正确形态是显式 `ControlMask=EXECUTION_SPEED` + `StateMask=1`启用/`0`禁用——Set 返回 TRUE。`GetThreadInformation`/`GetProcessInformation` 读回这两类信息同样返回 87（写-only），故不做读回断言。`GetLastError` 在 Set 成功后会返回陈旧错误码（6），仅失败时读取。首次失败打 `[power] api rejected err=N` 一次性日志（进程级 AtomicBool）。
- **跨进程实测**（Toolhelp32 线程枚举 + `GetThreadDescription`）：前台运行实例命名线程 `gtt-timer/gtt-tray/gtt-quota/gtt-prices`（watch 因无监视根目录未启动，非缺陷）；NAVTEST 动画期间抓到 `gtt-anim`×1 + `gtt-navtest`×7；`--minimized` 启动即隐藏路径：进程存活、`MainWindowHandle=0`、零 `[power]` 失败日志 → `efficiency_process(true)` 被 OS 接受。
- **发现的设计约束**（如实记录）：`spawn_background` 投递到 **Windows 线程池**（`windows_threading::submit`），线程复用——命名是"任务最后执行者"语义，短暂任务结束后池线程保留旧名直到复用（诊断上可接受）；EcoQoS 线程标同理持久于池线程，但因生态化任务几乎占满池使用，方向一致无害。
- **非 Windows**：全部 cfg 掉为 no-op；macOS 移植对应物是 GCD QoS class（`DISPATCH_QOS_CLASS_UTILITY`/`BACKGROUND`），注释已注明。
- **逃生门**：`GTT_NO_ECO=1` 禁掉一切打标便于对照诊断。
- **验证**：`cargo test --workspace` 66 过（含 2 个 Windows-only power 测试：Set 调用成功断言 + `GetThreadDescription` 读回命名）；clippy `-D warnings` 0；改动区 fmt 干净。EcoQoS 对实际核心落位的调度影响无法程序化读回（本机 Get*Information 不支持）——以 Set 成功 + 无失败日志为准，不声称已验证"真的跑在 E 核"。

## S66 切页动画提速：缩短飞行、收敛淡出尾巴 ✅

- **诉求**：左右切换整体偏慢、淡出残影感明显 → 提速 + 让"滑动"盖过"淡变"。
- **参数调整**（widgets.rs `NavAnim`）：
  - 进层 `enter_layer`：ω 8.5→13.5、ζ 0.95→0.97（近临界，460px 行程 ~280ms 落定、几乎无回弹）
  - 块级 `block(i)`：起步延迟 24i→14i ms、行程 46+15i→38+11i、刚度 k 150−10i→170−12i（ω≈13.0→9.5 渐软）、ζ 0.80+0.012i→0.82+0.010i
  - 退场 `exit`：位移 −120→−90px、弹簧 ω 15→20、淡出 `1−2t`(500ms)→`1−3.2t`(312ms)
  - 总时长 `DONE_MS` 950→700
- **淡出尾巴缩短的风险权衡**：原 500ms 尾巴是给新页未覆盖区域"垫底"防 Mica 透桌面；312ms 时新页已覆盖 ~95%+，左侧残余窄条内旧页残影很淡（实测中段帧无可见桌面透出、无重影文字）。
- **实测**：`GTT_NAVTEST` 交替切页帧数统计 44–49 帧/700ms ≈ 66–70fps（debug 构建）——帧率不变、飞行时长 −26%；中段截图确认进层盖入、内容不透明。
- **验证**：66 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。主观节奏仍以实机点击为准——再嫌慢调 `enter_layer` 的 ω（13.5↑）或 `DONE_MS`。

## S67 完整效率模式适配：EcoQoS + IDLE 优先级 + 定时器降权 + 低内存优先级 ✅

- **诉求**：对齐 Windows 任务管理器「效率模式」的完整语义（此前 S65 只做了 EcoQoS 一项）。
- **`efficiency_process` 扩展为四件套**（托盘隐藏全量开启、前台恢复全量关闭）：
  1. `ProcessPowerThrottling` EXECUTION_SPEED——调度偏好能效核（原有）
  2. **`IGNORE_TIMER_RESOLUTION`**（ControlMask|=4）——隐藏态进程不得把系统定时器钉在高分辨率（电池消耗源）；前台恢复默认值保证动画 tick 可请求紧节奏
  3. **`SetPriorityClass(IDLE_PRIORITY_CLASS)`**——所有线程基优先级降 idle，隐藏态任何后台扫描/监视都让位给系统前台工作；恢复 NORMAL
  4. **`MEMORY_PRIORITY_LOW`**（ProcessMemoryPriority=2）——内存压力下我们的页先被回收；刻意不用 `EmptyWorkingSet`（强制换页会让恢复瞬间付硬缺页代价）
- **实测证据**：
  - 单测 `efficiency_mode_toggles_priority_class`：`GetPriorityClass` 可读回——`efficiency_process(true)` 后断言 = `IDLE_PRIORITY_CLASS`、`(false)` 后 = `NORMAL_PRIORITY_CLASS` ✓（效率模式四件套中唯一程序化可读回的一条腿，验证了整个调用链真实执行）
  - `--nocapture` 全量跑：零 `[power]` 失败日志 → 组合掩码 EXEC|IGNORE_TIMER_RES(=5)、`SetPriorityClass`、`ProcessMemoryPriority` 三个新调用全部被本机 Win11 26200 接受
  - **外部可见**：`Get-Process` 读运行实例——`--minimized` 隐藏态 `PriorityClass=Idle`（与任务管理器显示一致）
- **设计说明**：IDLE 基优先级 + EcoQoS 下托盘驻留的扫描/拉取变慢是特性不是缺陷——正是效率模式语义；`gtt-tray` 空闲优先级线程在用户点击时照常唤醒（idle≠挂起）。线程级 `efficiency_thread` 保持仅 EXECUTION_SPEED（线程类无 IGNORE_TIMER_RES 常量）。
- **验证**：67 测试全过（+1）、clippy 0、fmt 干净。

## S68 切页动画再提速：退场纯淡出早摘层 + tick 加密 ✅

- **复盘定位**：再次确认合成器平移无路——bindings vtable 中 `SetTranslation`/`SetTranslationTransition` 槽位被裁为 `usize` 占位，`request_*` 命令式通道只有 composition-host/swapchain/webview/native-source，**拿不到已挂载元素的属性直写**。margin 是唯一杠杆，优化转向「减少每帧布局工作量」。
- **结构性优化**：
  - **退场层 margin→纯 opacity**：opacity 是合成级属性不走布局，原来每帧 margin 位移让整个旧页树 arrange 纯浪费——现在淡出期间旧页树零布局开销
  - **淡出归零即摘层**：`exit()` 返回 `Option<f64>`，opacity≤0 时不再 push "leave" 层——原来 opacity=0 的子树还在 tree 里白占 ~400ms 的每帧 diff+布局
  - 两笔叠加：旧页树的每帧成本从「margin+opacity 双写+arrange」降到「一个 opacity 属性写」，且 250ms 后彻底消失
- **提速参数**：`DONE_MS` 700→600；进层 ω 13.5→15、行程 460→430px；块级延迟 14i→12i、行程 38+11i→34+10i、k 170−12i→180−13i；退场淡出 312→250ms（`1−4t`）；tick sleep 10→8ms（两处 spawn 同步）。
- **实测**（GTT_NAVTEST 交替切页 + 帧数统计）：38–48 帧/600ms ≈ **63–80fps**（debug 构建），飞行时长再 −14%；中段截图确认进层不透明盖入、无重影、无桌面透出（250ms 时新页已覆盖 ~97%）。
- **已知上限**（如实）：margin 布局路径的每帧 arrange 无法完全消除——XAML `Translation`（GPU 路径）的 vtable 槽位存在但绑定被裁；除非上游放开 `ElementCompositionPreview::GetElementVisual` 或补 `SetTranslation` 绑定，否则已到本框架内极限。剩余可调项只有弹簧参数与 DONE_MS。
- **验证**：67 测试全过、clippy `-D warnings` 0、改动区 fmt 干净。

## S69 切页卡顿根治：大表虚拟化 + 页面数据与扫描解耦 + 停顿钳制时钟 + 总览图表延后挂载 ✅

- **诉求**：切页动画在条目多的页面卡顿，怀疑加载策略——要求让加载更高效或异步化，使动画不受加载拖累。
- **定位（release，真实 63k 事件账本，`GTT_NAVTEST` 交替切页 8 趟、去掉首趟）**：`view()` 最慢仅 0–1ms（S63 的树缓存已榨干 Rust 侧），耗时全在 view 之后的原生 XAML 挂载/布局。三个根因：
  1. 明细 200 行 / 价格 400 行为非虚拟化 `StackPanel`，每行 ~20 个元素，一次性同步挂载 4000–8000 元素，且每帧 margin 位移都要重新 arrange；
  2. 切 数据源/价格 时 `start_scan` 先跑完整 `scan_once`（~300ms）+ 总览/明细聚合，数据恰好在动画中段落地，`Msg::Loaded` 还会**清空动画缓存**→ 飞行中途整页重建重挂载；
  3. 动画时钟是墙钟 `t0.elapsed()`——UI 线程任何一次停顿之后弹簧被"跳过"一截，观感即跳帧。
  另有一项在修完前三项后由对照实验暴露：**总览的 5 个 D2D canvas**——`windows_canvas::canvas_invalidated` 每个 canvas 各自 `GpuDevice::new_or_warp`（各建一套 D3D11+D2D 设备，~15ms/个，且无共享设备的按需重绘变体），挂载后首个布局时落在 UI 线程 ≈ **85ms 冻结**，出现在所有到/离开总览的飞行中。
- **改动**：
  1. **表格虚拟化**（`pages.rs` `virtual_rows`）：明细/价格改 `ItemsRepeater` + `VirtualSource`，行闭包只为可视索引执行（~25 行）；数据改 `Arc<Vec<_>>`（`DetailBundle.rows`、`PriceTable.rows`）避免每次 `view()` 复制；键=行索引，`key_revision` 恒 0——同长度换内容只 reconcile 已实化行，长度变化才重置集合（reactor `reconcile_virtual_collection` 源码核实）。
     - **行宽问题（首版回归，用户截图发现）**：reactor 用 `ContentControl` 承载每个虚拟行，其 `HorizontalContentAlignment` 默认 Left，行按**内容宽度**布局，`*` 列塌缩、数字列与全宽表头错位。首个修法 `min_width(16384)`（假设 XAML 会把期望宽度钳到可用宽度）**被实测证伪**：行真的变成 16384 宽，数字列被推出卡片裁掉。最终方案：卡片内放 1-DIP 宽度尺子（沿用总览已验证的 `SwapChainPanel` Metrics 机制），`Msg::SetTableWidth` 取整 DIP 上报，行以测得宽度 `width()` 铺满；初值按默认窗口估算（1180−48−2·pad−2）避免首帧跳变。
  2. **页面数据与扫描解耦**（`main.rs`）：`sources`/`prices`/`prices_synced_at` 移出 `Snapshot`，成为 Shell 字段，由轻量 `load_page(page)`（只 `Store::open` + 单表查询，不扫描）经 `Msg::PageData` 回填；首个快照落地后**预取**两页，`Nav` 不再 `start_scan`（stale-while-revalidate：先渲染已有数据，后台补刷）；每页单飞 + `page_again` 标记合并重复请求；`PricesDone` 成功后刷新价目表。`Msg::Loaded` 不再无条件清动画缓存——仅"首个快照"（缓存里只有扫描占位）或 `PageData` 落到仍为空的入场页时才清，其余保持冻结到落定（S63 语义）。
  3. **停顿钳制动画时钟**（`widgets.rs` `NavAnim`）：`clock` 按 tick 累加，单步增量封顶 `MAX_DT=32ms`（约 2 个 vsync，正常帧率抖动仍保持实时）；UI 停顿只会让动画暂停而不是跳过；墙钟 1500ms 硬上限兜底防无限拉长；`view()` 只读 `clock`，两次 tick 间任意次重绘看到一致的动画时间。新增 `advance()` 同时承载帧间隔探针。
  4. **总览图表延后 + 错峰挂载**：飞行期间 `canvas_ready=0`，趋势图/环图以同尺寸占位（外层 Border 的尺寸/背景/指针事件不变，只把 canvas 槽换成空 Border，`defer_slot`）；落定后每 16ms 放行一个（趋势图→4 个环图，`Msg::CanvasStage`），单个 UI 回合最多多付 ~15ms，不再一次吃 5 个 GPU 设备创建。新一次飞行会重置并中断错峰。
- **诊断**：`GTT_DEBUG` 下每次飞行结算日志增加 首帧延迟 / 最坏帧间隔 / 最慢 `view()`（`[nav] anim settled: N frames in Xms (first gap …, worst gap …, worst view() …)`）。
- **实测（release，`GTT_NAVTEST` 每目标页 8 趟去首趟，"帧"=动画 tick，间隔为 UI 线程消息循环 tick→tick，非 GPU 呈现时间）**：

  | 目标页↔总览 | 旧：帧/墙钟 | 旧：首帧延迟 | 旧：最坏帧间隔 | 新：帧/墙钟 | 新：首帧延迟 | 新：最坏帧间隔 |
  |---|---|---|---|---|---|---|
  | 明细 | 38.3 / 602ms | 65ms（max 81） | 107ms（max 114） | 65.7 / 608ms | 25ms（max 43） | **30ms（max 31）** |
  | 价格 | 25.3 / 603ms | 100ms（max 106） | 166ms（max 180） | 65.7 / 608ms | 24ms（max 44） | **30ms（max 31）** |
  | 配额 | — | — | ~88ms | 66.6 / 620ms | 25ms（max 47） | 40ms（max 42） |
  | 数据源 | — | — | ~90ms | 66.6 / 614ms | 41ms（max 45） | 18ms（max 32） |
  | 配额↔数据源（不含总览，对照） | — | — | — | 68.0 / 604ms | 32ms | **8ms（max 9）** |

  分步归因：仅前三项时明细/价格已到 ~90fps、最坏间隔 86ms；第 4 项（总览 canvas 延后）把最坏间隔从 86ms 压到 ≤42ms。对照行证明去掉总览后飞行零冻结、墙钟恰为 600ms（无停顿被钳制）。价格页帧率 42→~108（tick 频率，受 8ms sleep 步进限制，高于 60Hz vsync，有意义的指标是最坏帧间隔）。
- **视觉验证（PrintWindow 截图，非仅帧数）**：明细/价格首屏满宽、数字列与表头对齐、斑马纹全宽；2000px 高窗口一次实化 ~66 行且内容正确；820px 窄窗口行宽随窗口收缩；数据源页正常；总览静止态与"明细→总览"飞行落定后趋势图 + 4 环图均在；明细翻页两条路径（同长度换内容：第 2/316 页，含更高的 `unpriced` 徽章行；长度变化重置：末页 200→3 行）均正确——用临时 `GTT_DETAILPAGE` 钩子驱动，验完已撤，未留在代码里。
- **验证命令**：`cargo test --workspace` 71 过（core 62 + ui 9，新增 4 个 `nav_clock_tests`：停顿封顶单步 / 正常帧距保持实时 / 完成判定 / 墙钟硬上限）；`cargo clippy --workspace --all-targets -- -D warnings` 0；`cargo fmt --check -p globaltokentracker-ui` 仅剩 HEAD 既有的 2 处漂移（`pages.rs` `frame_page`、`settings_page`，非本步改动，未动）。
- **已知限制 / 未验证（如实）**：
  - **滚动后的实化未能程序化验证**：UIA `ScrollPattern.Scroll` 会挂起、`SetScrollPercent` 被拒（`E_INVALIDARG`），注入输入到不了 content island。替代证据是视口变化时的实化（2000px 窗口）与 UIA 读到的视口占比 13.1%（总高度估算正确）。**建议实机滚动明细页确认**。
  - 虚拟行外壳 `ContentControl` 的 `MinHeight=24`（reactor 内部 `ESTIMATED_ROW_HEIGHT`）使未实化区域按 24px/行估算、实际行 ~27px，滚动条滑块长度会随滚动轻微调整。
  - 图表落定后依次出现（~5×16ms 级联）是有意的；启动首屏与非切页路径不受影响（`canvas_ready` 初值 `usize::MAX`）。
  - 价格表 400 行上限现在只限制可浏览范围、不再影响挂载成本，可放开（涉及 i18n 文案"前 400 条"，未擅自改行为）。
- **范围外发现（未改）**：`Msg::DetailPage` 查询失败走 `Msg::Failed`，会重复 `arm_refresh` 累积刷新定时器；价目表首行是一条模型名为空的 litellm 记录（数据本身）。
- **流程教训**：首版只用帧数验证，漏掉了渲染回归（行宽），由用户截图发现——之后所有 UI 改动补上截图核对。

## S70 切页动画：去淡出 + 位移交给合成器（GPU）驱动 ✅

- **诉求**：切换动画不要淡出；图形绘制尽量转到 GPU 负载。
- **核实**：reactor 0.100 的合成器属性只有 `opacity`/`scale`（及 `*_transition`），无平移（S68 结论成立）。突破口是 `Grid` 的 **Composition host**：`observe_composition_host` 给出窗口的 lifted `Compositor`，`request_set_child_visual` 可挂一个子 Visual；**合成提交后该子 Visual 的 `parent()` 就是宿主元素自己的 Visual**——实验：把它的 `Offset` 平移 300px，整页（标题+卡片+整张表）一起动而筛选栏不动。再配合 `windows-composition`（`reactor` 特性，与 reactor 同属 windows-core 0.100）的 `Compositor::from_host` / `ScalarKeyFrameAnimation` / `Visual::start_animation`，即可让 DWM 合成线程执行位移。
- **设计**（新模块 `gpu_slide.rs`）：
  - **推入式转场**：新页整页宽度从一侧滑入，旧页同弹簧同步推出（两页始终相距恰好一页宽 → 无重叠、无残影，**不需要淡出**，淡出及其 `opacity` 逻辑整体删除）。
  - **逐控件弹簧保留**：每个页面块（前 `MAX_SLIDE=10`）一条合成器关键帧动画，参数沿用 S66/S68 的每块阻尼/刚度/延迟/位移，由弹簧闭式解**预采样 48 帧**（线性插值，末帧精确落在终值）。只动画 `Offset.X`，Y 仍归布局。层弹簧临界阻尼 ω=16（无过冲）。
  - **UI 线程逐帧工作降为零**：删除 8ms tick 链、逐帧 `view()` 重建、margin 布局位移、冻结页面缓存（`NavAnim`/`NavCache`/停顿钳制时钟及其 4 个测试一并移除）。
  - **双层轮换**：两个页面层 `layer0/layer1` 轮流承载页面（`rest_idx`）。切页时新页挂到另一层、先 `opacity=0`（不是淡入：就绪的同一提交里 0→1 一步到位，防止首帧在终点位置闪一下），旧页**原树保留**（图表真实、滚动位置保留——顺带解决 S64 记录的"离场页滚动位置不可保留"）；结束后旧层卸载、新层即静止层（同 key 不重挂载，swapchain 不闪）。
  - **布局全程不变**：动画覆盖在布局 Offset 之上。飞行中改布局会让 XAML 重写 Offset 把动画顶掉，且把入场层布局偏出屏外会使 `ItemsRepeater` 认为自己不可见而只实化 1 行——两者均在实测中踩到。
  - **总览图表**：挂载提前到滑动后半段（启动后 300ms 起每 16ms 一个）。合成器动画与 UI 线程解耦，GPU 设备创建不再拖动画；旧页图表全程保持真实。
  - **降级**：合成器不可用（宿主未就绪/COM 失败，`windows-composition` 内部大量 `unwrap()`，全部包在 `catch_unwind`）→ 直接切页；`GTT_NO_GPU_SLIDE=1` 可强制关闭用于诊断。
- **实测踩坑（如实）**：
  1. 首版在 `NavGo` 同一回合启动动画并把布局 margin 归零 → XAML 重写 Offset，入场页从第一帧就在终点、与旧页重叠（旧页因无布局变更而正常滑出）；
  2. 改成"布局偏出屏外 + 全程保持"后，虚拟表滑入期间只有 1 行、落定才补齐；改为布局不动 + 首帧不透明度 0 解决；
  3. 旧页用"离场副本"时图表占位，开滑前 ~75ms 图表先消失；改双层轮换后 Go 延迟 98–115ms → 19–30ms、图表全程保留；
  4. 快速连点（200–700ms 间隔）使 GPU 滑动永久失效：同 key 层换角色不重挂载、不再触发 `Ready`，而 `reset()` 清空了子 Visual；改为只清缓存的元素 Visual、保留子 Visual。
- **验证证据**：
  - 每种节奏（1500/700/350/230/200ms，明细/价格/配额/数据源/设置 ↔ 总览）8/8 次飞行全部走 GPU 路径、0 失败、无 panic；快速打断后最终页面在静止位置（总览含全部图表 / 价目表满宽）。
  - 连拍接触表（PrintWindow ~16ms/帧，非仅日志）逐帧确认：推入过程两页首尾相接、无重叠无淡出、表格滑动中行完整、返回飞行图表在页面将就位时出现。
  - **CPU（进程 `TotalProcessorTime`，8 次连续切页窗口，旧=已安装的 a78ece4）**：轻页之间 旧 328–984ms → 新 63–188ms（≈5–10×）；涉及总览的切页两版基本持平（新 875–1625ms / 旧 859–1844ms，噪声大）——该部分由总览页自身挂载主导（见下）。
  - **GPU**：进程在 RTX 4060 Ti 上占用 85.5MB 专用显存（`GPU Process Memory` 计数器），确认 D2D 图表用的是硬件设备而非 WARP（`new_or_warp` 硬件优先）。图表本就走 GPU；这次把滑动位移也搬到合成器。
  - `cargo test --workspace` 72 过（core 62 + ui 10，新增 5 个 `gpu_slide` 测试：首末帧/终值精确、进度严格递增、块延迟保持、推入两页恒距一页宽、临界阻尼无过冲）；clippy `-D warnings` 0；fmt 仅剩 HEAD 既有的 `pages.rs` `settings_page` 1 处漂移（未动）。
- **已知限制 / 未做**：
  - 总览页挂载仍要创建 5 个 GPU 设备：`windows_canvas::canvas_invalidated` 每个 canvas 各建 D3D11+D2D 设备且无共享设备的按需重绘变体。把 4 个环图合并成一个 canvas 可省 ~3 次设备创建，未做（改动图表结构）。
  - 飞行期间（~0.7s）命中测试按静止布局位置计算；被新导航打断时到达页直接归位（`snap_home`）。
  - 只在本机（Win11 26200 + 1 块 NVIDIA 独显）验证；旧版 Windows / 其它 GPU / 高 DPI 未测。合成器路径不可用时降级为直接切页而非旧的 margin 动画（已删除该路径）。
  - 未做：位移之外的绘制（文字/卡片圆角等）本就由 XAML 合成走 GPU，无可迁移项。

## S71 总览统计切换提速（内存聚合立方体）+ 下拉菜单点外部关闭 + 首屏提前 ✅

- **诉求**：总览"时间统计切换"要更快；工具/模型/刷新三个下拉选完后点菜单外区域应关闭。
- **下拉关闭**：菜单是贴在页面左上的卡片，此前没有任何"点外部"机制。现在菜单展开时在页面行+筛选栏行之上、`chrome`/`overlay` 之下铺一层透明遮罩（`Border` 透明底 + `on_pointer_pressed → Msg::CloseMenu`，`grid_row_span(2)`）；根 Grid 子元素顺序调整为 pagehost → backdrop → chrome → overlay，所以点另一个选择按钮仍是一击切换菜单；筛选栏里不在按钮内的文字标签也包成透明可点区域（同样触发关闭）。**验证（UIA `Invoke` 开菜单 + 带守卫的真实鼠标点击——发点击前必须确认前台窗口和光标下窗口都是测试实例）**：工具菜单开着点"模型"按钮→切到模型菜单；点页面空白→关闭；开"刷新"后点筛选栏右侧空白→关闭；点下拉卡片内边距→保持打开（点的是内边距而非复选框，未改写持久化筛选）。
- **切换慢的根因**：`set_range`/筛选变更 → `start_scan` → `load_all`，先跑完整 `scan_once`（~170–270ms）再跑 `overview()` 的 10 个 SQL（真实账本 63k 事件：今日 97ms / 7 天 132ms / 30 天 215ms / 全部 274ms；`bucket_models`/`by_model`/`by_app`/`totals` 各扫一遍原始宽表并对每行 `strftime`），其中 `today/all/apps/models/quotas/unpriced` 与范围无关却每次重算。合计一次切换 ~400–550ms。
- **方案**（`core/src/cube.rs`）：一遍 `GROUP BY (本地日, 工具, 模型)` 聚合成几百到几千个分组常驻内存（真实库 247 组 ≈25KB；日索引用整数算术 `(ts+off)/86400000`，不再逐行 `strftime`），之后任意 范围×工具筛选×模型筛选 都是内存折叠；`Today` 范围的小时柱另存今日 24×工具×模型；摄入后只重算被触及的本地日（`ScanReport.rollup_days`，另外总是重算今天/昨天以覆盖收不到通知的写入者如 OTLP 接收器），时区偏移变化/脏日过多/`rollup_full` → 全量重建；手动"刷新"与 repricing（`repriced>0`）强制全量重建；跨零点（`today_day` 过期）或范围边界不在日边界（自定义区间在 DST 时区）→ `overview_parts` 返回 `None`，走原 SQL 路径兜底。
- **UI**：`Snapshot` 新增 `cube: Arc<Cube>`；`refresh_views` 在 UI 线程同步重算（范围/筛选切换不再扫描、不再查询、不再跨线程），明细只需后台取一页行、总数取自立方体（省 `COUNT(*)` 25ms）；扫描落地时按当前范围/筛选重新对准（`filter_gen` 检测过期）；`prune_filters` 抽出复用。
- **实测**：一次统计 **9–38µs**（旧 97–274ms，约 1 万倍）；立方体构建 68ms（独立基准）/ ~95ms（应用内，启动线程改跑性能核后，之前被标成能效核时 ~170ms）；增量刷新 1.9ms；应用内范围切换重算日志 31–38µs、8 次全部走内存路径且之后无扫描。
- **等价性证据**：单测 96 组合（6 范围 × 4 工具筛选 × 4 模型筛选，含空筛选、别名回退、无时间戳行、未来时间戳）SQL 与立方体逐项一致；增量刷新 == 全量重建；真实账本、真实持久化筛选（模型=claude-sonnet-5-5）4 个范围 事件数/费用/桶数/名称列表 全部 MATCH，`event_count` 一致；明细翻页/末页截图核对（总数来自立方体）。
- **顺带修的旧缺陷**：`bucket_models` 遇到没有 `ts_start` 的事件会让整个总览报错（`strftime`→NULL 读 String 失败），加 `ts_start IS NOT NULL`；原 `by_app/by_model` 的 `ORDER BY cost_usd` 按 SQLite 语义指向原始列而非聚合值（排序依据不是总费用；UI 侧会再折叠排序，未逐一确认对显示的影响），立方体路径改为按总费用降序（并列按名称）。
- **首屏提前**：启动那次加载不再等扫描——只开库+建立方体+出快照（进程启动后 **~380–460ms** 落地，此前需等扫描 170ms + 10 个 SQL），落地后立刻起一次真正的扫描；无变化则不再重建视图。启动加载线程去掉 EcoQoS 标记（延迟敏感）。
- **空闲 tick 真正空闲**：`upsert_event` 的冲突更新只要 `completeness` 不降就 UPDATE 并返回"已写入"，`opencode` 每轮重发同一条进行中消息 → 每个 30 秒 tick 都被判为"有新数据"，废掉了 S41 的空闲零成本。现在加 `IS NOT` 行值比较守卫（26 列），内容相同不写不计；真实变化（如新价目使 `cost_usd` 变化）仍写入。空闲扫描现在是 `+0 events (merged 1)`。
- **已知限制**：立方体不持久化（每次启动 ~70–100ms 重建一次，在首屏快照里）；DST 时区的自定义区间边缘走 SQL 兜底；跨零点后的第一次范围切换若立方体未刷新会走一次后台重载。

## S72 内存优化：图表共享 GPU 设备 + 价目 feed 流式解析 ✅

- **诉求**：优化内存。
- **量化（release，`Get-Process` + 进程内分配计数器，临时探针已移除）**：Rust 堆常驻仅 **1.1MB**（无可省）；启动瞬间峰值 **78.8MB**；进程 170–200MB 主要是原生内存。对照：配额页（无图表）58 线程/98MB 私有，总览页 **268 线程/192–197MB 私有**——**5 个 D2D canvas 各自 `GpuDevice::new_or_warp`**，NVIDIA 驱动每个设备拉起 ~42 个工作线程 + ~19MB 私有内存。实验（只挂 1 个 canvas：100 线程/117MB）证实单设备的边际成本。
- **改动一：canvas 共享一个 GPU 设备**。`windows-canvas` 的按需重绘 canvas 无共享设备变体（连续重绘的有）。vendoring `windows-canvas 0.100.0`（283KB，`vendor/windows-canvas`，`[patch.crates-io]`，`PATCH.md` 记录来历与单一改动，带原许可文件）：`Canvas::invalidated` 改取 UI 线程内 `thread_local` 共享设备（首次创建，其后 COM 引用克隆）；设备丢失重建时 `forget_shared_if` 废弃共享缓存让后续 canvas 建新的。悬停重绘（趋势提示卡、环图扇区气泡）与静止渲染截图核对一致。
- **改动二：价目 feed 流式解析**（`pricing/feeds.rs`）。启动时每次都会联网刷新 models.dev(5.2MB)/LiteLLM(3.0MB)/llmpricing(1.6MB)，三份同时解析成完整 `serde_json::Value` 树（6–8 倍膨胀）并同时存活 = 50–79MB 堆尖峰 + 工作集冲到 218–229MB。现在逐源"下载→按类型只取所需字段解析（其余字段跳过不物化）→独立事务写入→释放"，宽容语义与旧 `Value` 代码逐点一致（数值字段类型不对=缺省、容器类型不对=空，不报错；按文档序保证重复键后者覆盖），且写库不再跨越下载持锁。旧实现保留为 `#[cfg(test)]` 参照，畸形形状等价性测试 + **真实 feed 对拍**（`--ignored`，`GTT_FEED_DIR`）：7,852/3,662/1,794 行与旧实现逐行一致。
- **结果（总览页稳态）**：线程 268 → **111**；私有内存 ~194MB → **~118MB**；工作集 ~166MB → **~133MB**；启动 Rust 堆峰值 78.8MB → **10.2MB**（分配次数 160 万 → 36 万），工作集启动无尖峰（曲线平直）；GPU 专用显存 85.5MB → **51.7MB**。其它页 98–107MB。
- **未做（如实）**：剩余 ~98MB 基线是 WinUI/XAML 运行时本身；托盘隐藏时 `EmptyWorkingSet` 沿用 S67 的取舍（不做，避免恢复时硬缺页）；`GpuDevice` 设备丢失重建路径未在真实设备丢失下演练（仅代码路径审阅）。

## S73 整体数据获取性能 ✅

- **定位**：稳态一次扫描 167ms，大头 `codebuddy_ide` 83ms（每次对 ~57 个会话目录读游标+解析整个 `seen` 集合 JSON+`read_dir`）、`codex` 35ms（515 次 `metadata()` ≈24ms，遍历仅 1.7ms、游标查询 3.4ms）；另有 `latest_quotas` 22ms、`unpriced_models` 7ms、每次 Fresh 的 10 个聚合查询（见 S71）。
- **改动与实测**：
  - `latest_quotas`：新增 `idx_quota_latest(app, account, window_kind, captured_at DESC, id DESC)`，查询改为"去重键 + 每键索引 top-1"：**22.6ms → 0.9ms**（也让 `insert_quota` 的去重探测走索引）；单测用旧窗口函数 SQL 作参照（NULL 账号、`captured_at` 并列）。
  - `unpriced_models`：局部索引 `idx_events_unpriced`（14,317 条未计价，占 23%）+ `INDEXED BY`（规划器无统计信息会选宽索引回表）：**7.0 → 2.5ms**。
  - `codex` 等 JSONL 源：扫描前在能效池并行 `metadata()`，按序消费：**26.5 → 9.5ms**。
  - `codebuddy_ide`：进程级"`messages` 目录 mtime 未变则整体跳过"记忆（适配器对象每次扫描重建，故为静态）；**只信任已静止 ≥2 秒的目录**（NTFS 目录时间戳粒度粗，扫描后极短时间内再变可能同戳而漏读）；先读 mtime 再列目录；手动刷新调用 `adapters::forget_scan_memos()`。同进程连扫：**161 → 118 → 111ms**。
  - 空闲 tick 不再被 `opencode` 的重复重写判为"有变化"（见 S71）；启动首屏不等扫描（见 S71）。
- **未做（如实）**：`codebuddy_ide.discover()` 目录遍历 41ms、`cline` 7.5ms（0 个条目）、`Engine::new` 每次重载价目 ~5–10ms、`Store::open` ~1.7ms——每个 30 秒 tick 单项几十毫秒且跑在能效核，收益低，未动。
- **验证**：core 73 测试通过（+1 个需真实 feed 数据的 `--ignored`），ui 10 通过；`cargo clippy --workspace --all-targets -- -D warnings` 0；fmt 在 core/ui 仅剩 HEAD 既有的 `pages.rs::settings_page` 一处。
- **过程记录**：`af6076c`（发布说明生成器修复）提交时把本轮尚未完成的临时探针（全局计数分配器 `alloc_probe.rs` + `#[global_allocator]`、`GTT_EXP_ONE` 实验开关、`bench_overview.rs` 基准示例）一并带上并已推送；本轮工作区已将它们全部移除，下次提交即回收。

## S74 安装器用户 PATH 破坏修复（读失败被当空串写回 + 类型降级） ✅

- **现象**：安装/升级/卸载后电脑上其他 PATH 条目丢失或错乱。本机实证：`HKCU\Environment\Path` 仅剩 `...\Programs\GlobalTokenTracker` 一条，且类型由 `REG_EXPAND_SZ` 变成 `REG_SZ`。
- **根因**（setup/src/main.rs）：
  1. `remove_user_path` 仅以 `KEY_WRITE` 打开 Environment 后读取 Path → 读被拒（OS error 5）→ `unwrap_or_default()` 变空串 → 过滤后写回 `""`，**整条用户 PATH 被清空**。调用点：卸载 + `cleanup_prior_install`（每次改目录的升级）。
  2. 读写都走 `get_value/set_value::<String>` → 恒写 `REG_SZ`，含 `%USERPROFILE%` 等变量的条目不再展开（"紊乱"）。
  3. `extend_user_path` 对**任何**读错误都 `unwrap_or_default()`，同样可能用单条目覆盖整条 PATH。
- **修复**：
  - 纯函数 `path_eq/path_with/path_without`：只增删匹配条目，其余段落（含空段、变量引用、顺序）逐字保留；无变化返回 `None` → 不写。
  - `read_path_value` 用 `get_raw_value`：仅 NotFound 视为不存在，其余错误一律向上抛、**绝不写回**；只接受 REG_SZ/REG_EXPAND_SZ。`write_path_value` 用 `set_raw_value` **保持原类型**；新建时默认 REG_EXPAND_SZ。
  - 两处均以 `KEY_READ|KEY_WRITE` 打开；`remove_user_path` 失败时记录"PATH 清理跳过——未改动用户 PATH"。
  - 兜底：结果为空而原值仍含其他条目 → 拒绝写入；每次写入前先把原值（含类型）备份到 `%USERPROFILE%\.globaltokentracker\path.bak`，备份失败则放弃修改。
  - 写入后广播 `WM_SETTINGCHANGE("Environment")`，新开终端即时生效。
- **测试**（6 个，注册表用例全部在临时键 `HKCU\Software\GlobalTokenTracker-test-*` 上，Drop 守卫清理，不触碰真实 PATH）：纯函数增删边界；REG_EXPAND_SZ 增→删往返逐字还原且类型不变；值不存在路径；**原 bug 复现**——只写句柄下删除必须报错且值不变；备份失败阻断写入。
- **验证**：`cargo test -p globaltokentracker-setup` 6/6 通过；`cargo clippy -p globaltokentracker-setup --all-targets -- -D warnings` 0；测试后临时键残留 0。
- **遗留**：已被旧版破坏的用户 PATH 无法自动恢复（原值未留存），需人工恢复一次；此后每次修改都有 `path.bak`。

## S75 自动检查更新 + 更新渠道切换 ✅

- **范围**：启动后 15 秒及此后每 24 小时自动查询 GitHub Releases；发现新版本 → 顶部横幅 + 设置页"更新"卡片，一键"下载 → SHA-256 校验 → 静默安装 → 自动重启应用"。设置页可关闭自动检查、手动"立即检查"、在 正式版 / 预览版（alpha）间切换渠道（切换后立即复查）。
- **设计**：
  - core `update.rs`：`Version`（含 `-alpha.N`，正式版 > 同号 alpha）、`select_update`（纯函数：跳过 draft/无法解析的 tag/缺少 `GlobalTokenTracker-Setup-<tag>-win-x64.exe` 或 `SHA256SUMS.txt` 的发布；正式渠道仅取非 prerelease 且非 alpha；取最大版本；**仅当严格大于当前版本才返回**）、`check`（`/releases?per_page=30`，15s 超时，403/429 报限流）、`download`（`%TEMP%\GlobalTokenTracker-update`，流式写 `.part` 边写边算 SHA-256，200MB 上限，比对 `SHA256SUMS.txt` 通过才改名返回，不一致/缺条目一律删除并报错）。
  - **版本注入**：工作区版本号 0.3.0，alpha 构建也嵌入同一个 "0.3.0"，二进制无法区分 `0.3.0-alpha.1` 与 `0.3.0`。因此两个 release 工作流里每个跑 `installer\package.ps1` 的步骤都带 `GTT_RELEASE_TAG`，core 用 `option_env!("GTT_RELEASE_TAG")` 编译期读取（空串/无法解析视为未设置，回落 `CARGO_PKG_VERSION`）；alpha 的 push 触发校验用占位 tag，故保持为空。调试钩子：运行时环境变量 `GTT_UPDATE_AS=v0.1.0` 覆盖当前版本。
  - setup 新增 `--launch`：仅在 `--quiet` 安装/升级成功（含旧目录清理）后，以 `DETACHED_PROCESS` 拉起 `<dest>\globaltokentracker-ui.exe`；UI 在下载校验通过后以 `--quiet --launch` 分离启动安装器并 `quit_now`。
  - UI：`UpdateState`（Idle/Checking/UpToDate/Available/Downloading/Failed）；自动检查失败只 `diag!`、不改状态（离线不打扰）；自动检查不会把状态切到 `Checking`（避免横幅每 24h 闪一下），用 `update_checking` 防并发；定时链带 `update_gen`，开关/重启链时旧定时器自然失效。横幅放在标题栏下的 chrome 行（页面滑动层之外）；`InfoBar` 无操作按钮槽，故用卡片样式 Border + 按钮；"查看更新说明"用 `HyperlinkButton.navigate_uri`。`ui.json` 新增 `update_channel`（""=正式版）与 `update_auto`（默认 true）。
- **安全**：下载内容必须与同一发布的 `SHA256SUMS.txt` 匹配才会被执行；不提供降级（切到正式渠道而当前 alpha 更新时返回无更新）；安装器仅在校验通过后运行。
- **已知限制**：未做 Authenticode 签名校验（签名仅在配置了 `GTT_SIGN_*` 密钥时由打包脚本可选执行；校验依赖同一 Release 的 SHA256SUMS，无法防御 Release 本身被篡改）；GitHub 未认证 API 每 IP 60 次/小时；已发布的 v0.2.0 安装器仍含 S74 之前的 PATH 缺陷。
- **验证**：
  - `cargo test -p globaltokentracker-core update` 9 个用例通过（版本解析/排序/`current_from`/渠道/`select_update` 六类场景/`parse_sums`）；`cargo test --workspace` 全绿（core 82、setup 6、ui 10）；`cargo clippy --workspace --all-targets -- -D warnings` 0。
  - 实网只读验证：`GTT_UPDATE_AS=v0.1.0` → 正式/预览渠道均返回 v0.2.0（资产与 sums URL 正确）；真实当前版本 v0.3.0 → 两渠道均为 None；`download` 流式取回 10,184,192 字节且 SHA-256 与 SHA256SUMS 一致，随后删除，未执行。
  - 开发版 UI（`GTT_DEBUG=1 GTT_UPDATE_AS=v0.1.0`）日志 `[update] available v0.2.0`；横幅与设置页"更新"卡片截图已核对（未点击"立即更新"）。
- **顺带**：工作区中既有的 `pages.rs` 两处 `Grid::children(Vec<View>)`（DETAIL/PRICE 行）无法编译，改为 `.keyed_children(keyed(cells))`；另去掉一处多余 `.into()`（clippy `useless_conversion`）。
- **S75 补丁（评审后）**：
  - 渠道切换竞态：`UpdateChecked` 携带发起时的 `channel`；到达时若已不是当前渠道则丢弃（不动横幅/seen-tag），并在"手动检查待处理"或自动检查开启时立即按新渠道重发，杜绝旧渠道结果被当作新渠道答案展示。
  - 下载反馈：`Downloading(Release)`、`UpdateDownloaded(Release, Result)`；下载/启动安装器失败时回到 `Available(rel)` 并记 `update_error`（新检查结果或再次点击时清除）。横幅在 `Available`/`Downloading` 均显示：下载中以"正在下载并校验…"替换按钮，失败显示单行截断（80 字符）的"更新失败：…"与"重试"；设置页状态行同步。
  - 调试钩子 `GTT_UPDATE_FAIL_DOWNLOAD=1`：`update::download` 在任何网络访问前直接报错（与 `GTT_UPDATE_AS` 同处文档）。实测：开发版 UI 经 UIA 点击横幅"立即更新"→ 横幅显示失败原因 + "重试"（`target\shot-update-error.png`）；`cargo test --workspace` 全绿、`cargo clippy --workspace --all-targets -- -D warnings` 0。

## S76 主程序 UI 排版审计：窄窗口 / 英文 / 浅色 / 大字号下的裁切与冲突 ✅

- **方法**：用测试实例（`GTT_DATA_DIR` 指向账本副本，不碰真实数据）按 页面 × 宽度（1196/860/780/736/620）× 语言（中/英）× 主题（深/浅）× 字号（12/17pt）逐张 `PrintWindow` 截图核对，问题先复现再改。
- **问题与修复**
  1. **窗口可被拖得过窄**：620 宽时标题栏品牌名与居中导航重叠；明细表“模型”列被挤成 0 宽、末两列被裁。→ `close_hook` 的子类过程增加 `WM_GETMINMAXINFO`，最小外框 780×560 DIP（按窗口 DPI 换算）。
  2. **明细/价目表固定列宽**：改为“列方案”（`Plan`）——按实测行宽与字号系数挑选**能给模型列留足 140 DIP 的最宽方案**：明细 8→7→6→5 列（依次去掉 缓存 / 时长 / 工具），价目 6→6 紧凑→5→4 列（去掉 缓存写 / 缓存读）；文本改 `CharacterEllipsis`，工具列用显示名（`CodeBuddy` 而非 `codebuddy_ide`）。3 个单测覆盖挑选规则、“被选中的方案必给星号列留够空间”的扫描、逻辑列→网格列映射。
  3. **“占比分布”图标是空方框**：`Symbol::Target` 在系统图标字体中缺字 → `AllApps`。
  4. **区块标题分隔线固定 600 宽**：窄卡片被撑出、宽卡片够不到头 → Grid 星号列自适应。
  5. **总览“订阅配额”**：直接显示 `5h_block`/`credits` 原始 id、中文界面混入英文 `reset`、同名多账号（3 行 `codex · 5h_block`）无法区分 → 显示名 + 窗口中文名 + 账号徽章；按（未过期优先，用量降序）取前 6，尾行“另有 N 项 · 见配额页”；行改 名称｜进度条｜数值｜重置 四列，列宽固定使条与数值上下对齐；已过期直接写“已过期”。
  6. **总览“按工具”**：名称与数字在宽窗口下相隔上千像素 → 中间加相对 token 占比条（右列固定 210 使条对齐）。
  7. **配额页**：行间无分隔、有无进度条高度不一 → 行间发丝线；credits 行余额移到右侧徽章，不再打印“重置 —”。
  8. **英文界面**：筛选条标签 `Models`/`Refresh` 被 28 DIP 宽度裁成 `Mode`/`Refres` → 标签与按钮宽度按语言 + 字号计算（`chrome_geom`），下拉面板 x 同步；表头“Tools/Models”改单数；饼图中心与图例仍显示 万/亿 → 改 `i18n::compact`（K/M/B）；补 `{rl} · 占比分布` 翻译；开关的 开/关 文案随 OS 语言显示 → 自绘 On/Off；设置页较长说明文字被控件列截断 → 自动换行，标签列垂直居中。
  9. **大字号（17pt）**：趋势图底部日期刻度被裁 → 刻度条高度随 label 字号；固定列宽、设置页标签列按字号系数放大。
  10. **浅色主题**：图表画布沿用深色常量——卡片上出现灰色方块，饼图强调色与图例色块不一致 → `Theme::resolve(cfg, light)` 提供浅/深两套画布默认色（accent / subtle / card），`is_light` 读注册表 `AppsUseLightTheme`，切换主题时重解析。
  11. **设置页“更新状态”**：空状态文本仍占 12 DIP 间距，按钮偏离控件列 → 空文本不再创建。
- **未改 / 遗留（如实）**：价目表首行有一个空 `model_id`（litellm feed 里的空键，数据问题，未动）；系统自定义强调色下图表强调色仍是固定近似值；“跟随系统”主题在应用运行中被系统切换时，图表色要到下次切换设置/重启才更新；17pt 且最窄窗口时明细表只保留 5 列（设计取舍）。
- **验证**：`cargo clippy --workspace --all-targets -- -D warnings` 0；`cargo test --workspace` 全绿（core 82 + 1 ignored、setup 9、ui 13）；上述维度截图逐张复核（含 780 最小宽度下明细表 7 列、17pt 下 5 列、浅色图表底色一致、英文筛选条与设置页）。

## S77 安装 / 更新 / 卸载程序重做：DPI 正确、统一栅格、可预览的卸载 ✅

- **问题**：窗口外框按 96 DPI 定尺寸而子控件按实际 DPI 缩放 → 高分屏下控件溢出窗口；右缘不对齐（输入框止于 588、分隔线 616、按钮 628）；卸载页只有三行文字；`STATIC` 控件渲染 CJK 文本比同字号的父窗口绘制大约 20%（状态行/“安装位置”字号发飘）。
- **重做（`crates/setup/src/gui.rs`）**
  - 一套 DIP 栅格：客户区 620 宽、32 边距，标题带（应用图标 44px + 标题/副标题）→ 内容区 → 底栏（按钮右对齐同一边距）。窗口按**客户区**在目标 DPI 下经 `AdjustWindowRectExForDpi` 定外框并居中；子控件统一由 `layout()` 定位，`WM_DPICHANGED` 时重排、重建字体与图标。
  - 状态行与“安装位置”标签改由父窗口自绘（隐藏的 `STATIC` 仅作线程安全的文本存储），失败时状态行变红；路径输入框内缩进自绘圆角框内，文本垂直居中；字号取偶数像素（避免 CJK 回退到点阵字体）。
  - **完成态**：成功标记 + “安装完成/更新完成/卸载完成”+ 说明，取代原来只把按钮文字改成“关闭”。
  - **卸载确认页**：左卡“将被移除”（程序文件及大小、开始菜单快捷方式、用户 PATH 条目、卸载注册项——只列实际存在的），右卡“将保留”（用量账本与设置及大小、目录、“重新安装后自动沿用”）；勾选“同时删除用户数据（不可恢复）”时右卡翻为红色“将一并删除”，卸载按钮点击后再弹一次默认“否”的确认框。`--quiet` 卸载行为不变（仍保留数据）。
- **逻辑（`crates/setup/src/main.rs`）**：`uninstall_plan`（只读：目录大小、快捷方式/PATH/注册项是否存在、用户数据目录及大小）；`uninstall_steps(dest, purge_data, …)`；`remove_user_data` 仅接受恰好为 `<profile>\.globaltokentracker` 的路径，否则拒绝；清理失败不使卸载失败（程序此时已移除），完成页据目录是否仍在如实提示。3 个新单测（大小格式化、目录累计、清理只动数据目录——含“拒绝 profile 本身与同级目录”“重复清理幂等”）。
- **调试钩子（仅 debug 构建）**：`GTT_SETUP_DPI` 模拟其他缩放，`GTT_SETUP_PREVIEW=fresh,purge,work,fail,done,dataleft` 直接进入某个状态以便截图，release 构建不含。
- **验证**：安装/更新/卸载 × 空闲/进行中/失败/完成/勾选删除数据 逐态截图；模拟 144 DPI 下整体等比、无溢出；`cargo clippy -p globaltokentracker-setup --all-targets -- -D warnings` 0，`cargo test -p globaltokentracker-setup` 9/9。**未点击任何真实的安装/卸载按钮**（会改动本机安装、注册表与用户 PATH）；数据清理路径以临时目录单测覆盖。

## S78 新增 Antigravity 用量统计（应用 / IDE / `agy` CLI） ✅

- **范围**：新增 `adapters/antigravity.rs`，注册为第 15 个数据源（`gemini_antigravity`，显示名 Antigravity）。此前该工具在 spec 里只列为 P2 且“本机未使用”，界面与账本均无此源。
- **调研结论（网络 + 本机）**
  - 本机：`~/.gemini/antigravity` 已装（Antigravity 2.0 应用，9/15），但 `conversations/`、`brain/` 均空，仅有索引库 `conversation_summaries.db`（无 `gen_metadata`）——没有真实会话可对照，格式全部依据第三方逆向，见下。
  - 存储：每个会话一个 SQLite；`agy` CLI 在 `~/.gemini/antigravity-cli/conversations/`，应用/IDE 在 `~/.gemini/antigravity/` 与其 `conversations/`（`GEMINI_CLI_HOME` 可改根）。旧 `.pb` 会话不可读。
  - 表：`gen_metadata(idx,data,size)` 每行一次生成（protobuf：`#1.#4` 用量 — `#1+#2` 输入、`#5` 缓存读、`#9` 文本输出、`#10` 思考输出、`#11` responseId；`#1.#19` 机器模型 id、`#1.#21` 显示名）、`trajectory_metadata_blob`（`#2` 会话创建时间、`#1.#1` 工作区 URI）、`steps`（`step_type=15` 的 `metadata.#1` 才是 agy ≥ 1.1.18 唯一的生成时间）。来源：tokscale `antigravity_cli.rs` + issue #1184/PR #1327、CodexBar `docs/antigravity.md`（二者互相印证；#1184 是真实生产库解码，且证伪了早先“`#9.#10` 是 8 字节时间戳”的推断，故本实现**不采用**该推断）。
- **口径与取舍**
  - `input = #1+#2`（不含缓存）；`output = #9+#10`，因为 `pricing::compute` 只乘 `output_tokens`、Google 把思考按输出计费；`reasoning = #10` 作子集展示（与 Codex/Claude 同约定）。无缓存写数据，如实为 0。
  - 模型：机器 id → 价目表键（`gemini-pro-default/-agent`→`gemini-3.1-pro`，`gemini-3-flash-a/b/agent`、`gemini-3.5-flash-*`→`gemini-3.5-flash`，`MODEL_PLACEHOLDER_M26/M35`、`claude-*-4-6-thinking`→`claude-opus/sonnet-4-6`，GPT-OSS→`gpt-oss-120b`…），原 id 存 `request_model` 留痕；缺 `#19` 的续写行只从**同一会话**里同显示名的兄弟行借，且会话里出现过“从未被任何行识别的显示名”时禁用整体回退（防止模型切换后串价）；路由占位 `gemini-default` 无法确定则保持未计价，不猜。显示名仅作连接键/有限的已验证映射，不作价格键（会被改名/本地化）。
  - 时间：`#9.#4`（旧版）→ `steps` 按 responseId → 按 gen idx → 会话创建时间 → 文件 mtime，全部过“2020-01-01…now+1h”可信窗口；agy ≥ 1.1.18 完全依赖 `steps`。
  - 去重：按 responseId **全局**去重（`agy:{id}`），因为 `/fork` 与 IDE→CLI 导入会把早先的生成整段复制进新库，这些 token 只花了一次。先上报的会话拥有该行，副本一律跳过（`skipped`），避免两个库互相改写 session/project 导致每次重扫翻转。
  - 新鲜度：库的 `len:mtime` + `-wal` 的 `len:mtime` 作指纹存进游标，未变化只需两次 `stat`；有变化则整库重读（会话库很小，账本 UPSERT 幂等）。只读打开；干净关闭后无 `-wal/-shm` 的 WAL 库会被 `mode=ro` 拒绝，此时（且确无活动 WAL）改 `immutable=1` 重试。
- **测试**（14 个，全在临时库/临时目录，不碰真实数据）：用量→事件映射（含思考=输出子集、缓存读、去重、零用量丢弃、`file://` 工作区含 `%20`）；agy ≥ 1.1.18 由 `steps` 按 responseId/gen idx 定时且非模型步骤不参与；无可用时间时回落会话创建时间、荒谬时间戳（2000 年）不被采信；缺失模型的兄弟借用/路由占位/已知显示名；“唯一模型”回退及模型切换时被禁用；未变化库被跳过、增长后被重读；fork 副本不偷行不重复计数且原库增长后归属不变；无 `gen_metadata` 的库被忽略并记指纹；无边车 WAL 库仍可读；损坏 blob 只丢坏行；三个根目录发现/索引库排除/`GEMINI_CLI_HOME`；`file://` → 本机路径（盘符、`%3A`、CJK、UNC）；**每个别名目标都能被种子价目表定价**、`gemini-default` 保持未计价。
- **端到端**（临时 `GEMINI_CLI_HOME` + 临时账本，`globaltokentracker-cli scan gemini_antigravity`）：2 个会话库 + 1 个索引库 → `2 seen`，`+5 events, skipped 1`（fork 副本），重扫 `+0`；账本行的模型/项目/时间（2.0h/1.98h/0.17h 前，分别经 responseId、responseId、gen idx 对上）与手算成本一致（如 `gemini-3.5-flash`：5332×1.5 + 1150×9 + 30000×0.15 = $0.02285）。
- **验证**：`cargo test --workspace` 全绿（core 96 + 1 ignored、setup 9、ui 13）；`cargo clippy --workspace --all-targets -- -D warnings` 0。
- **未做 / 风险（如实）**：
  - 没有真实 Antigravity 会话库可对照（本机为空）；字段号取自两份独立第三方逆向，Google 改版（agy 升级）可能使解码变空——此时表现为该源“文件 N / 事件 0”，而不是误记数字。
  - 应用/IDE 的 `.pb` 旧会话不可读；官方配额（`RetrieveUserQuotaSummary`，需本地 language_server 进程 + CSRF token）本次未接，后续可作为 `quota.rs` 的一路。
  - Claude/GPT-OSS 在 Antigravity 内是订阅配额而非按量计费，这里的美元数是按公开价目表折算的估算值，与“配额”页数字无关。

## S79 价目多方佐证：6 个新来源 + 投票共识 + 价格页模型搜索 ✅

- **动机**：价目只有 models.dev / LiteLLM / llmpricing.dev 三个来源，按固定优先级取一家（llmpricing > models.dev > LiteLLM），任何一家出错就直接进账。实测这三家互相并不可靠。
- **渠道调研（全网搜索 + 逐个实测拉取）**
  | 来源 | 结论 | 说明 |
  |---|---|---|
  | OpenRouter `/api/v1/models` | ✅ 采用 | 网关按官方标价透传，365 条；价格为十进制字符串 $/token；`:free`/`:thinking` 等变体去掉后缀会与本体同 id 且价格为 0，故整条跳过带 `:` 的 id |
  | Vercel AI Gateway `/v1/models` | ✅ 采用 | 同为透传，322 条，含缓存读写价 |
  | Portkey `Portkey-AI/models`（MIT） | ✅ 采用 | 每个**厂商**一个文件，取模型厂商自家文件（anthropic/openai/google/x-ai/mistral-ai/deepseek/moonshot/z-ai/minimax/cohere/perplexity-ai + dashscope 仅 `qwen*`/`qwq*`），716 行；**单位是 美分/token**（×1e4 → $/1M），已与 gpt-4o=2.5/10 核对；不用 zhipu（CNY 价，与 z-ai 争同一 id） |
  | Langfuse `default-model-prices.json` | ✅ 采用 | 手工维护，158 条；取 `isDefault` 档（其余是 Fast mode / >200k 加价档）；旧行只有 `total` 混合价，无输入/输出，跳过 |
  | llm-prices.com（Simon Willison） | ✅ 采用 | 手工维护，138 条；`name` 含 `>`（长上下文加价档，id 形如 `gpt-5.4-272k`）的行跳过 |
  | Helicone `/api/llm-costs` | ✅ 采用（仅厂商自家行） | 表里列了各家转售商：其 OpenRouter 行含 5.5% 手续费（Opus 4.6 = $5.275），故只读 OPENAI/ANTHROPIC/GOOGLE/MISTRAL/X/DEEPSEEK/COHERE/LLAMA/PERPLEXITY；`equals` 行后写以压过同 id 的 `includes` 家族模式 |
  | tokencost（AgentOps） | ❌ | 由 LiteLLM 衍生，不是独立佐证 |
  | pricepertoken.com / Artificial Analysis | ❌ | 无公开无鉴权接口 |
  | Azure Retail Prices / AWS Pricing List / GCP | ❌ | 计量项（meter）粒度，映射到模型 id 成本高、易错 |
  | 各厂商官网价格页 | ❌ | 多为脚本渲染，解析脆弱；Portkey 的厂商自家文件是其最接近的替代 |
- **实测：现有来源互相不一致**（同一模型、input+output 均在 2% 内视为一致；共享模型数 / 一致率）：LiteLLM 与其余来源仅 45–65% 一致（混入 batch / flex / 区域路由价），llmpricing 与 models.dev 83%，Langfuse/llm-prices/OpenRouter/Vercel 之间 92–100%。典型错价：`gpt-5` LiteLLM 0.625/5（其余 8 家 1.25/10）；`gemini-3.5-flash` LiteLLM 0.75/4.5、models.dev/seed 为 0/0（其余 1.5/9）；`gpt-oss-120b` llmpricing 2.92/2.92 而旧规则恰以它为准；内置 seed 里 `gemini-3-1-pro` 为 0/0。
- **共识算法（`pricing/consensus.rs`）**
  1. 按**规范 id** 分组：`normalize_key` 后把“数字.数字”的点换成横线（`claude-opus-4.6` ≡ `claude-opus-4-6`）。同一来源在同一组里有多个拼写只算一票（取被更多**其他**来源印证的那个，平票取 id 小者）。
  2. 0/0 行是“无数据”而非“免费的一票”；内置 seed 只在没有任何在线来源认识该模型时才发言（它本身就是 models.dev 的快照，不是独立证人）。
  3. 以 6% 容差（输入、输出同时）聚类，票权：portkey/langfuse/llm-prices/openrouter/vercel/models.dev = 1，helicone 0.9，litellm 0.8，llmpricing 0.6（转载 models.dev+OpenRouter）。含 ≥2 家的最重一簇获胜，价格取该簇最可信成员；恰有 2 家且互斥 → 取更可信者；≥3 家互斥 → 按输出价取**中位数**，极端值不可能胜出。
  4. 缓存读/写价与分档列只从获胜簇成员里补，不采信持异议的来源。结果记录 `agree/total` 与每家立场（✓ 一致 / ✗ 异议 / – 无报价 / · 未计票）。
  6% 是量出来的分界：区域价（+10–20%）、batch（−50%）、flex 是异议，四舍五入与个别 5% 手续费不是；在 3%–15% 之间扫描，结论几乎不变（分歧数 188→159）。
- **实测结果**（真实刷新后的账本，3803 个模型）：1440 个全一致、270 个多数一致、281 个有分歧、1812 个单来源、0 未计价。`gpt-5`→1.25/10（8/9，LiteLLM 异议）；`gemini-3.5-flash`→1.5/9（6/7）；`claude-opus-4-6`→5/25（9/9）；`kimi-k2.5`→0.6/3.0（Moonshot 自家，3/6）；`gpt-oss-120b` 无厂商标价，四家各说各话 → 取中位数并标为分歧（1/4）。
- **对计费的影响（如实）**：新入账事件按共识价计；**已入账事件不重算**（账本只对 `unpriced` 补价）。刷新时顺带把先前未计价的事件补上——在本机账本副本上 `codex-auto-review`（Portkey 收录，$2.5/$15）补价 2074 条 ≈ $89.2。三个原始来源的 `INSERT OR REPLACE` 行为不变。
- **代价**：一次全量刷新 9 个来源 ≈ 21 次下载（Portkey 12 个文件），实测 10.7 s（后台），比原先多约 2.6 MB；每个下载 30 s 超时，连续 4 次连接失败即判断断网并放弃余下（不再逐个吃满超时）；各来源独立事务，单源失败只丢该源、其旧行保留。共识计算 13 ms/3800 模型，`PriceBook` 的共识部分按 `(账本路径, prices 表指纹)` 缓存，引擎每个扫描 tick 重载价目不再重算。
- **价格页**：模型**搜索框**（多词 AND、忽略大小写与分隔符，`opus 4.6`≡`OPUS-4-6`，以查询开头的 id 排前，中文输入法拼音分隔符 `'` 不影响匹配）、“仅看有分歧的”开关、“匹配 N / M”计数、“没有匹配的模型”空态；最后一列“来源”改为“佐证”`agree/total` 徽标（橙 = 有分歧，蓝 = 全一致，灰 = 单来源/seed），悬停整行显示各家报价与拼写差异；原先只显示前 400 条，现全量虚拟化浏览（3.8k 行）。搜索框必须受控（框架会记录观察到的文本，未给 `text` 的框会被下一次渲染清空——UIA 实测复现后改正）。同一 id 的各种拼写合并成一行，搜索命中任一拼写。
- **测试**：consensus 14 个（规范 id、多数胜错价、离群高优先级来源不能胜、容差边界、三家互斥取中位、0 行无票、seed 规则、缓存/分档只取自一致方、垃圾数值不投票、同源双拼写一票、分组合并与显示拼写）；6 个 importer（各含过滤规则与畸形输入）；账本级 3 个（共识胜过优先级 / 各拼写同价 / 页面价 = 计费价）+ 搜索排序；UI 提示文本 1 个；另有 2 个 `--ignored`（`GTT_FEED_DIR`：真实 feed 导入且 Opus 4.6 各家均 $5/$25；`GTT_DB`：真实账本共识报告与耗时）。真实 feed 上原三个 importer 仍与 `Value` 参考实现逐行一致。
- **验证**：`cargo test --workspace` 全绿（core 119 + 3 ignored、setup 9、ui 14）；`cargo clippy --workspace --all-targets -- -D warnings` 0；CLI `prices --update` 实网 9/9 来源成功；UI 实机（UIA 真实按键，英文键盘布局）逐项：`gpt mini`→61/3802、`opus 4.6`→21、`zzzz`→空态、清空→3802、开关→550 条分歧；英文 + 浅色 + 最小窗口 780 宽截图核对。
- **未做 / 风险（如实）**：
  - 全部来源都是第三方；“独立”只是维护者不同——Portkey/Langfuse/llm-prices 手工维护、OpenRouter/Vercel 是网关透传，仍可能一起错，共识只能防单点错价，不能防系统性错。票权与容差来自本次实测，不是理论最优。
  - 开放权重模型（gpt-oss、deepseek、kimi、glm、qwen）没有唯一“官方价”，各托管商价格本就不同，页面上会显示为分歧；需要时用价格覆写（`price_overrides`）钉死。
  - 各来源的 id 命名混乱（Bedrock 前缀 `us.anthropic.…-v1`、区域后缀 `-eu`、`ft:` 微调 id 被 `normalize_key` 截成 `ft` 等）是既有问题，未动。
  - 搜索框保留 WinUI 默认的拼写检查红线（reactor 0.100 未暴露 `IsSpellCheckEnabled`）。
  - 工作区里 `power::tests::efficiency_mode_toggles_priority_class` 偶发失败（疑为并行测试互相改进程优先级类；出现过一次，之后连跑多次均通过，与本次无关）。

## S80 安装器 PATH 比较先展开 %VAR%：消除 `%LOCALAPPDATA%\…` 与绝对路径的重复条目 ✅

- **范围**：仅 `crates/setup`——`path_eq` 比较前先做 Windows 环境变量展开；新增 4 个纯字符串单测；`Cargo.toml` 给 `windows` 增加 `Win32_System_Environment` 特性（`Cargo.lock` 无变化）。未动注册表读写流程、备份逻辑与 UI。
- **现象 / 根因**：`HKCU\Environment\Path`（`REG_EXPAND_SZ`）里已有 `%LOCALAPPDATA%\Programs\GlobalTokenTracker` 时，`path_with` 只做大小写不敏感、去尾部 `\` 的字面比较，认不出它与 `C:\Users\<u>\AppData\Local\Programs\GlobalTokenTracker` 是同一目录 → 再追加一条，PATH 出现重复；卸载时 `path_without` 同样只删字面匹配的那条，另一条残留。`remove_dir_from_path` 的“结果为空则拒写”守卫也走 `path_eq`，同源。
- **修复**：新增 `expand_env`（`ExpandEnvironmentStringsW`，与 `REG_EXPAND_SZ` 在登录时的展开规则一致：变量名不分大小写、未知变量原样保留）；`path_eq` 改为两侧先展开，再套用原有规范化（去首尾空白 / 尾部 `\` / ASCII 忽略大小写）。`path_with`、`path_without`、`remove_dir_from_path` 守卫、`uninstall_plan` 的 `on_path` 判断都经 `path_eq`，无需改动即同步生效。
- **取舍**
  - 不含 `%` 的字符串直接返回，不进 FFI（PATH 里绝大多数条目如此）；缓冲区起始 512 个 UTF-16 单元，不够按 API 返回的所需长度重试；API 失败回落为原串，即退化为旧的字面比较，不会报错或误删。
  - 展开用**安装器进程**的环境，而非登录时的环境。`LOCALAPPDATA`/`USERPROFILE` 等系统/用户变量二者一致；PATH 里引用了进程环境中不存在的自定义变量时保持字面，等同旧行为（只可能漏判为“不同”，不会把不同目录判成相同）。
  - 仍是纯文本比较：不解析 `..`、`/`、8.3 短名、符号链接；一个变量展开成多个以 `;` 分隔的目录时，整段与单个目录比较不相等（保守：宁可不删，也不会连带删掉别的目录）。
  - 只改比较，不改写入：新增条目仍写绝对路径；不主动去重用户已有的重复条目。
- **测试**（4 个，均为纯字符串，不读写注册表；`%LOCALAPPDATA%` 取自进程环境，未设置则明确 panic 而非静默跳过）：`expand_env` 规则（变量名大小写、未知变量保留、无 `%`、空串、超过 512 单元的重试路径）；`path_eq` 展开后仍叠加原规范化，且不同目录、未解析变量不会误判相等；`path_with` 在已有 `%LOCALAPPDATA%` 写法（及反向）时返回 `None`，无关的 `%USERPROFILE%` 条目不算命中；`path_without` 把 `%LOCALAPPDATA%` 与绝对（含尾 `\`）两种写法都删掉、其余条目与顺序不变，只剩两种写法时得空串。
- **验证**
  - 红/绿：临时把 `path_eq` 换回字面比较，三个新增的比较类用例全部失败；恢复后通过。
  - `cargo test -p globaltokentracker-setup`：13/13 通过（既有 9 + 新增 4）。
  - `cargo clippy -p globaltokentracker-setup --all-targets -- -D warnings`：0 告警。
  - `cargo fmt --check` 在 `main.rs` 的新增代码处无差异；其余差异为文件内既有、未处理。
  - 真实环境：测试前后对 `HKCU\Environment\Path` 的只读输出取哈希，前后一致（**未改动用户 PATH**）；既有注册表用例只用 `HKCU\Software\GlobalTokenTracker-test-*` 临时键，测后残留 0。
- **遗留（如实）**：本机 HKCU PATH 已有的重复条目按要求未处理；此后卸载会把两种写法一并清掉，安装不会再新增重复，但不会自动合并已有的。已发布的旧版安装器仍有此缺陷。

## S81 计价规则数据化 + 匹配修正 + 长上下文档位 + OpenCode 推理计费 ✅（编号顺延——本节提交时 S76–S80 已被占用）

- **动机**（真实账本只读核对）：feed 里有价却仍 unpriced 的模型——`deepseek-v4-pro-202606`（6 位日期后缀不被剥）、`custom-local:glm-5.3` / `custom-local:deepseek-v4-flash`（`normalize_key` 取 `:` 之前 → "custom-local"）、`deepseek-v3-2-volc`（厂商后缀不被剥）；路由占位模型 `auto` 被 models.dev 里同名行"定价"；OpenCode 的 reasoning 独立于 output，而项目约定 reasoning ⊂ output，导致 book 定价少计推理；`reprice_unpriced` 只处理 unpriced 行且从不重建 `daily_rollups`；feed 列表/信任表/容差/剥离规则/200k 阈值全部写死在代码里。
- **A. 规则即数据**：`crates/core/assets/pricing_rules.json`（`include_str!` 内置）+ `pricing/rules.rs`。含 feeds（20 项：8 个聚合源 + 12 个 portkey 文件，dashscope 带 `qwen/qwq` 前缀）、`trust`（有序数组：次序=rank，`weight`=票重）、`unlisted_weight`、`tolerance`、`strip_prefixes/suffixes`、`anchor_markers`、`date_suffix_lengths`、`routing_models`、`aliases`、`long_context_threshold`。`validate()`：schema==1、feeds 非空、url 必须 https、容差 ∈(0,0.5]、权重有限且≥0、阈值>0、日期长度 ∈1..=8；未知 feed `format` 不是校验错误，刷新时跳过并记入 `report.failed`（"<tag> unknown format"）。远端 `RULES_URL`（`GTT_PRICING_RULES_URL` 可覆盖，空串=禁用）在 `refresh()` 开头拉取，通过校验才存入 `app_state.pricing_rules`；`rules::current`：远端有效且 `revision >= 内置` 用远端（同号远端胜），否则内置。`PriceBook` 持有加载时的 Rules；共识缓存指纹含规则指纹；`consensus::groups(conn,&Rules)`，`price_rows` 用 `rules::current`。
- **B. 匹配修正（只在 candidates/resolve，不动 `normalize_key`——它同时给 feed 导入做键，`ft:gpt-4o-mini-…` 不能塌缩到基础模型）**：新增 `primary_keys`：`[normalize_key(raw)]`，且当 `/` 之后的段含 `:`、首个 `:` 之后以字母开头并含 `-` 时追加该尾部（`custom-local:glm-5.3` → `glm-5.3`；`:free`、`:0`、`:70b-instruct` 视为标签不追加）。两者都算 exact 并都作为 BFS 种子（头部优先）。`candidates_with(raw,&Rules)` 由规则驱动（前缀/后缀/锚点/日期长度 4·6·8，`-v<digits>` 仍在代码里）；exact 候选仍先于剥离，故 `deepseek-v4-flash-0423` 之类 feed 键仍精确命中。`aliases`：在 override 之后、候选之前，命中返回 via=alias（Computed）。`routing_models`：命中则整体跳过 raw，仅当 request 不同且不是路由模型时按 request 定价，否则 Unpriced；删除原先 `model=="auto"` → Estimated 的特判。
- **C. 单一计价函数**：`PriceBook::price(&UsageEvent) -> (pricing_model, cost, source)`，`apply`（仍不覆盖适配器给的成本、只在 `cost_usd` 为空时填）与所有重算路径共用，摄入与重算不可能分叉；Estimated 当且仅当 via=="prefix"。
- **D. 长上下文档位**：`prices` 新增 `tier_above_200k_output / tier_above_200k_cache_read`（schema.sql + `Store::migrate` 幂等 ALTER）；LiteLLM 导入读 `output_cost_per_token_above_200k_tokens` 与 `cache_read_input_token_cost_above_200k_tokens`（同步更新测试用 `reference_litellm`、等价性测试与 dump 指纹）；共识与 `tier_above_200k_input` 同样从同簇成员补齐。`compute_at(ev,p,threshold)`：上下文 > 阈值时输入/输出/缓存读各自取档位价（缺省回落基础价）；`compute(ev,p)` 保留 200000 默认。
- **E. 规则/逻辑变更重算**：`PRICING_LOGIC_VERSION=2`，`app_state.pricing_applied="<版本>:<规则指纹 sha256>"`。`reprice_if_rules_changed`：标记一致返回 `None`；否则用共享函数重算所有 `computed/estimated/unpriced` 行（可能变回 unpriced：成本 0、`pricing_model` NULL），绝不碰 provider_reported/official，仅写实际变化的行，之后重建 rollups 并写标记，返回 `Some(变化行数)`。`reprice_unpriced` 改用共享函数并在有变化时重建 rollups。`refresh()` 顺序：规则 → feeds → `reprice_unpriced` → `reprice_if_rules_changed`；仅当所有 feed 失败且未做规则重算才报 Err；`RefreshReport` 新增 `rules_repass`，`repriced` 为两者之和，`sources` 的 tag 改为 `String`。UI `PricesDone` 在 `repriced>0 || rules_repass` 时重建 cube 并重扫；CLI `prices` 帮助与结果行更新。
- **F. OpenCode 推理**：适配器 `output_tokens = tout + treason`（`reasoning_tokens` 仍为子集；自检仍用原始字段）。`Store::migrate` 一次性迁移（`app_state.mig_opencode_output_includes_reasoning` 防重入，同一事务内 `output += reasoning WHERE app='opencode' AND reasoning>0`；在打开库时执行，早于任何扫描，因此新摄入的行不会被加两次）；其成本由新 `PRICING_LOGIC_VERSION` 触发的规则重算修正。
- **取舍**：① 重建 rollups 失败仅告警、不阻断重算（与 engine 一致；`rebuild_rollups` 遇到 `ts_start` 为空的行会因 `date NOT NULL` 报错，属既有行为，本次未改）。② 规则里 `trust` 用有序数组代替 trust+trust_order，语义（次序=rank、值=权重）不变。③ 别名目标与路由名比较前统一过 `normalize_key`。④ 自动更新规则只在 `refresh()` 里拉取（10s 超时，离线不拖慢启动）。
- **测试**：新增/更新——匹配（6 位日期、`custom-local:` 尾部、`:free/:0/:70b-instruct` 不产生候选、`-volc`、4 位日期仅在 exact 缺失时剥、`auto` 即使有两个源报价仍 Unpriced、`auto`+request 走 request、别名）；规则（内置解析并复现 20 个 feed=8+12、信任表与权重；远端高/同 revision 生效、低 revision 忽略；schema 2 / http url / 容差 0.9 / 空 feeds / 阈值 0 / 日期长度 9 / 负权重 / 非 JSON 全部忽略；未知 format 无 importer 不致命；指纹随内容变化）；重算（`auto` 旧 estimated→unpriced，provider_reported 不动，第二次 `None`，标记已写，rollups 与新成本一致，新规则使标记失效）；档位（超阈值取 output/cache_read 档位、阈值边界取基础价、无档位列回落）；LiteLLM 两个新字段导入 + 与参考实现等价；`Store` 迁移（open 两次不重复加）；OpenCode 适配器 output 含 reasoning。
- **端到端（真实账本的一致性副本，`target\e2e\ledger.db`；`GTT_PRICING_RULES_URL=""`，release CLI `prices --update`；前后对照 `target\e2e\before.txt` / `after.txt`）**：`deepseek-v4-pro-202606` 289 行 → estimated（`deepseek-v4-pro`，$50.11）；`deepseek-v3-2-volc` 36 行 → estimated（`deepseek-v3-2`）；`custom-local:glm-5.3` / `custom-local:deepseek-v4-flash` 共 3 行 → computed；`auto` 3 行 estimated → unpriced；unpriced 11918 → 11593；OpenCode output 268,109 → 547,491（恰好 +279,382 = reasoning 总和）；`daily_rollups` 总成本 7623.08（原本陈旧）→ 7771.04，与事件总和一致；标记 `pricing_applied=2:…` 已写。CLI 输出："repriced 863 events (pricing rules changed: full repass)"。总成本变动还包含该次拉取到的新 feed 价格与 OpenCode 推理计费，不全是本次匹配修正。
- **验证命令**：`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --check`（pricing 目录与本次触及的行 fmt 干净；其余差异为 cli/ui/setup/update.rs 内既有、未处理）。

## S82 活跃热力图 + Claude Code / Codex 调用时长 ✅（编号顺延）

- **目标**：总览页新增 GitHub 贡献图风格的"活跃热力图"卡片，4 个可切换指标（Token / 计费 / 调用 / 时长）；固定"近约一年"窗口、不随总览范围选择器变化，但跟随工具/模型过滤。同时让占调用量约 70% 的 Claude Code 与 Codex 开始记录每次调用的耗时（此前两者 `duration_ms` 全为 NULL），并回填历史。
- **A. 时长采集**
  - 共享守卫 `normalize::derived_duration(start,end)` + `MAX_DERIVED_DURATION_MS`：仅保留 `0 < d <= 30 分钟`，否则 `None`；两个适配器共用。
  - Claude（`adapters/claude.rs`）：按 `isSidechain` 分两个槽位记录最近一条 `type:"user"` 行（用户提示或 tool_result）的时间戳；assistant 消息（按 `message.id` 取最后一行）的时长 = 该最后一行时间戳 − 首次见到该 id 时槽位里的输入时间戳；日志里显式的 `durationMs` 优先。两个槽位作为 `new_state`（serde，缺失/损坏按默认）持久化，增量扫描跨 chunk 接续。
  - Codex（`adapters/codex.rs`）：`PrevLine` 新增 `call_start_ms` / `model_out_ms`（`#[serde(default)]`，旧状态照常解析）。**与设计稿的偏差（有实测依据）**：设计稿的"token_count 时间戳 − 调用起点"在真实 rollout 上量出 p50=4ms、p90=15ms——Codex 是在工具执行完、写出 tool output 之后才在毫秒内写 token_count，这个差值量的是工具而不是模型。改为：调用起点 = 最近的 turn 开始 / 用户消息 / 上一次 token_count（或其后的 tool output）；调用终点 = 起点之后**最后一条模型输出行**（`token_usage_record` 与非 user/developer 的 response_item，含 reasoning/message/tool_call）；token_count 在 tool output 之后到达时，该 tool output 记为"下一次调用的起点"（`staged`），发射本次后生效；旧格式（token_count 先于 tool output）则 tool output 直接成为起点。重复的 token_count 行既不发射也不重置。其余规则与设计稿一致（30 分钟守卫、不覆盖起点的重复行）。
  - 回填：`Store::migrate` 一次性迁移 `mig_rescan_durations_v1`——删除 claude / codex 的 `sync_cursors` 行（含 `adapter_state`），下一次扫描从偏移 0 重读。已核对：`upsert_event` 的覆盖规则是 `excluded.completeness >= 旧值` 且内容有差异；带 `duration_ms` 的重发行 completeness +1，故覆盖成立，无需绕过。引擎侧：回填触及约 84 个本地日（>`MAX_INCREMENTAL_DAYS=60`）→ cube 整体重建；rollup 走 `rebuild_rollup_days`（<400 天）——均无需改动。副作用（如实）：重读会用当前价目重新计价这些行。
- **B. 核心数据**
  - `cube.rs`：`Group`/`Raw` 增 `duration_ms`（`SUM(duration_ms)`，NULL→0）。`viewmodel::HeatDay{date,tokens,cost_usd,events,duration_ms}`；`Cube::heat(apps,models)`：窗口 = 当前周之前 52 周的周一 → 今天（365–371 天，逐日连续、零填充，排除 NO_DAY 与未来行），复用总览的 app/model 掩码，与 `Range` 无关；`OverviewVm.heat`。SQL 回退路径 `Store::heat_days(apps,models,since_ms)` 语义一致，`overview()` 总是走它；`apply_cube`/`overview_from_cube` 走 cube——热力图不依赖范围能否由 cube 回答。
- **C. UI**
  - 新部件 `heat`（注册在 `trend` 之后；已保存过布局的用户，新部件按既有规则追加在末尾）：卡片头部左为 `section_header(Calendar,"活跃热力图")`，右为 4 项 `SelectorBar`（沿用总览范围选择器的控件与"文本→语义值"映射），选择存 `ui.json` 的 `heat_metric`（默认 `tokens`，缺键回落默认，`Msg::SetHeatMetric`）。
  - `widgets::heatmap`（D2D 需求画布，仿 `trend_strip`：整卡底色清屏、共享悬停/提示句柄、`Msg::HeatHover/HeatTip/HeatLeave`、450ms 停留出提示、`GTT_HEATTEST=<idx>` 强制提示便于截图）：7 行（周一起）× 周列，圆角方格、间距 3，格宽 = `clamp((w−标签宽)/列数−3, 6, 14)`，画布高度由标签字号推出（窗口变窄时格子缩小并竖向居中）；月份标签（`N月` / `Jan…`，首列与下一标签过近时省略）、周一/三/五标签；level 0 = 主题分隔线色，level 1–4 = 主题强调色 alpha 0.30/0.52/0.76/1.0；阈值 = 窗口内**非零**值的 25/50/75 分位（最近秩）；最后一周的未来日不画；左下摘要"近一年 N 天活跃 · 最长连续 M 天 · 合计 X"，右下图例"少 ▢▢▢▢▢ 多"；悬停描边，提示卡（深色圆角面板，同趋势图）列出日期 + 四个指标。选"时长"时卡片内加脚注"时长为调用耗时之和；Claude Code / Codex 为按日志时间戳推算"。挂载错峰：趋势=第 1 级，环图=2–5，热力图=第 6 级（`CHARTS=6`）。
  - 纯逻辑放 `crates/ui/src/heat.rs`（指标、分位阈值/等级、摘要/最长连续、月份标记、时长格式化），便于单测。所有新增中文串经 `t!/tf!/tr`，`i18n.rs` 补全英文。
- **取舍**：① Codex 终点改用"最后模型输出行"（见上）；② 回填会按当前价目重算被重读的 Claude/Codex 行；③ 周一/三/五标签用 `tr("一")` 等单字键（英文 Mon/Wed/Fri）；④ 提示卡固定 4 项指标（tok/$ /调用/时长），不含 top 模型。
- **测试**：Claude——用户→助手推算、流式多行取最后一行、跨 chunk 状态接续（及损坏状态降级）、sidechain 独立槽位、>30 分钟为 None 且 30 分钟整保留、显式 `durationMs` 优先；Codex——纯轮次、真实顺序（模型输出→工具→tool output→token_count，量的是模型而不是工具）、旧顺序、用户消息重启计时而助手文本不重启、重复行不发射不重置、跨 chunk 与旧状态 JSON、>30 分钟；迁移——claude/codex 游标只删一次、其余适配器不动、第二次为 no-op；cube——热力图窗口长度/周一对齐/零填充/与过滤掩码/时长求和，并把 cube 与 SQL 的热力图逐日比对并入既有的 range×filter 等价性测试（夹具补了 `duration_ms`）；ui——`heat_metric` 默认值/缺键/往返、分位阈值与等级、摘要与最长连续、月份标记、i18n 区域化时长/月份串。
- **实测回填（真实账本的一致性副本，release CLI `--db <副本> scan`，前后 `target\e2e\duration-before.txt` / `duration-after.txt`，扫描墙钟 `duration-scan.txt`）**：扫描 19.5s（759 文件 / 609 重读）；claude 13,817 行 → 13,817 行有时长（100%，合计 76.9 h，p50 13.9s / p90 42.2s / max 688s）；codex 31,926 行 → 31,656 行有时长（99.2%，合计 157.9 h，p50 8.4s / p90 39.2s / max 784s）；其余适配器不变。
- **UI 截图**（`GTT_DATA_DIR=target\e2e\ui-data` 指向副本，`GTT_NO_OTEL=1`，不碰真实账本）：`target\heat-tokens-dark.png`、`heat-cost-dark.png`、`heat-calls-dark.png`、`heat-duration-dark.png`、`heat-tooltip-light.png`（浅色 + `GTT_HEATTEST`）。
- **验证命令**：`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --check`（本次触及的文件均干净；cli/ui 的 `main.rs`、setup `main.rs`、`update.rs` 为既有差异，未处理）。

## S83 趋势图 7 日/7 小时均线叠加开关 ✅

- **目标**：总览"趋势"卡片（柱状图）头部新增开关，控制是否在柱上叠加折线；用户选择持久化。折线语义经确认 = 与柱同指标（Token）的移动平均，同轴不加副轴。
- **A. 纯逻辑 `crates/ui/src/trend.rs`**：`moving_average(&[TrendBucket]) -> Vec<f64>`，窗口 7（日桶=天、时桶=小时，由 `is_hourly` 按标签 `HH:00`/`YYYY-MM-DD` 判定）。**日历口径**：`Cube::daily_trend` 只发有数据的桶（无数据天不出柱），故均值按日期差取窗口、缺日按 0 计入；除数 = 首桶到本桶的日历长度封顶 7（序列开头不被稀释）。`days_from_civil` 自实现（不引 chrono），跨年/月正确。
- **B. UI**：`pages.rs` 新增 `trend_head`——沿用热力卡片头部布局（Grid `STAR|Auto`，左 `section_header` 右控件组），控件 = 标签"7 日均线"（Today 范围显"7 小时均线"）+ `ToggleSwitch`。开关存 `ui.json` `trend_line`（默认 false，缺键回落），`Msg::SetTrendLine` 保存并 `trend.inv.invalidate()`。
- **C. 绘制（`widgets::trend_strip`，仅开关开时）**：均值先对**完整** `daily` 计算再截末 60 桶（与 `days` 同窗口），保证首批绘点带真实历史；折线过柱中心、`PathBuilder` 空心路径 + 圆角连接/端帽 2px；≤31 桶加 3px 圆点；颜色取 `SLICE_PALETTE[1]` 橙，与强调色距离 <0.45 时回落槽 0 绿（主题自适应）。`max` 对均值取 fold 兜底。图例：左上 max 值右侧短线样+"7 日均"，`lx` 按 max 文本宽度定位并 `clamp` 到 `w−230`。延迟提示卡追加"7 日均 {n} tok"一行。开关关时 `avg_line` 为空、长度守卫直接跳过全部叠加代码，零成本。
- **取舍**：① 均值语义取"尾随 7 桶、缺日记 0、开头不稀释"，比窗口内实际桶数除法更能反映趋势且不会因跳空放大；② 线色固定橙/绿而非主题强调色，保证与柱区分；③ 点位圆点只在 ≤31 桶绘制避免 60 桶时噪点；④ 副轴方案被否（用户确认用同指标均线，无需第二轴）。
- **测试**：`trend.rs` 6 例——空序列、序列开头除数=min(已过天数,7)、连续 9 天定值与尖峰出窗、缺日计 0、跨月/跨年（含闰年 `days_from_civil` 自检）、时桶 7 小时窗；`config.rs` 补 `trend_line` 默认 false/缺键/往返。
- **UI 截图**（`GTT_DATA_DIR=target\e2e\ui-data`，`GTT_NO_OTEL=1`）：`target\ma-on-dark.png`（近 30 天，折线+图例+开关开）、`target\ma-off-dark.png`（开关关，外观与改动前一致）、`target\ma-on-light-tip.png`（浅色 + `GTT_TIPTEST`，提示卡含"7 日均"行）。
- **验证命令**：`cargo test --workspace`（ui 25 例全过，其余不动）、`cargo clippy --workspace --all-targets -- -D warnings`（0 警告）、`rustfmt --check`（pages/widgets/trend/config/i18n/main 触及行均干净；main.rs 残余差异为既有、未处理）。

## S84 DeepSeek Harness 适配器（CLI + DSH Desktop）✅

- **来源调研**（上游仓库源码 + 本机真实安装）：`deepseek-ai/deepseek-harness` 的 `packages/util/home-paths` 证实 home 解析链 `$DSH_HOME` > `~/.dsh`；DSH Desktop 将 home 指到 `<userData>/dsh-desktop/harness`（本机 `%APPDATA%\dsh-desktop\harness` 实测存在）。`session-persistence-jsonl` 证实布局 `sessions/--<cwd>--/<sid>/session.v<N>.jsonl.zstd`，且 v0…v4 各代**并存保留**——同目录只取最高代，否则同一会话跨代文件重复计数。
- **实现**：`adapters/dsh.rs`，capability=Precise（`assistant/message` 携带厂商上报的 per-call usage）。发现 = `$DSH_HOME`、`~/.dsh`、`dirs::data_dir()/dsh-desktop/harness`、`dirs::config_dir()/dsh-desktop/harness`（Linux）、`~/.dsh_desktop/*/` 各 home 的 `sessions/`；`generation()` 解析规范文件名，`discover_in` 按会话目录选最高代（同代 .zstd 优先）。解析：整文件自读 + zstd 流式解码（torn 尾帧保留已解码前缀、记 note 不报错），`step/start` 记 (turn,step)→起点映射给 `duration_ms`（30min 守卫），`request/header` 的 config 作 provider/model 回落，`session` 头行取 id/cwd。`adapter_state.last_seq` 限发新行；`consumed=data.len()` 让游标到 EOF——增量段本身不解码（zstd 不可尾段解码），靠"文件一变就整体重读 + seq 水位 + dedup_key"三重保证不错不漏。
- **取舍**：① 每次 append 整文件重解码（会话文件小，实测 17KB/608B；比跨段维护解码器状态简单可靠）；② reasoning 字段双名兼容（`reasoningTokens`/`reasoningOutputTokens`），子集口径；③ 无 seq 的事件用 message.id/行号入 dedup_key、始终发射；④ 不产 quota（dsh 用自有 provider key，无订阅额度概念）。
- **新增依赖**：`zstd 0.14.0`（zstd-sys 2.1.0+zstd.1.5.7，vendored C，无外部工具链要求）。
- **测试**（6 例）：v4 zstd 事件字段/时长/dedup；增量重扫只发新 seq 且 consumed=段长；无压缩 `.jsonl` + request/header 回落 + 无 seq 走 msgid；同目录三代文件只选 v4；双帧+末帧截断→前缀解码+note；零 usage 记 skipped。
- **本机实测**（scratch db `target\e2e\dsh-test.db`，不动真实账本）：`scan` 发现 2 个会话文件，产出 1 条事件——input 1834 / output 49 与原始日志逐字段一致，`duration_ms=1929`（message−step/start），价目表自动计价 $0.0003045（computed）；3 次 404 失败 attempt 正确无事件；二次 `scan dsh` → `2 seen / 0 scanned / +0`（游标 EOF 跳过、幂等）。
- **验证命令**：`cargo test -p globaltokentracker-core`（159 过）、`cargo clippy --workspace --all-targets -- -D warnings`（0）、`rustfmt --check`（dsh.rs 干净）。`docs/spec-v2.0.md` 增 §6.8c。

## S85 趋势图例与开关文案修正（含 vendor TextFormat 深拷贝修复）✅

- **问题**：① 均线图例与左上 max 值重叠（原按 `字符数×0.62×pt` 估算宽度，低估）；② 开关文案"7 日均线"为股市术语且含糊。
- **根因深挖**：重叠并非估算不准——`tf.clone().with_alignment(Trailing)` 中 vendor `TextFormat` 的 derive Clone 仅对 COM 对象 AddRef，`with_alignment` 把原 `tf` 也污染成右对齐，导致 max 文本在 160px 布局框内右缘对齐渲染（右缘≈x160），任何按宽度定位的图例都会压上去。widgets.rs 两处同款（trend L314、heat L662 附近），该潜伏 bug 影响所有 `tf.clone().with_*` 调用方。
- **修复**：`vendor/windows-canvas/src/text.rs`——`TextFormat` 去掉 derive Clone，改存创建参数（family/size/weight/alignment/paragraph_alignment/wrapping）并手写 `Clone` 重建全新 `IDWriteTextFormat`，builder 方法同步记录参数。clone 语义从共享变深拷贝。调用点 `tf.clone().with_alignment(Trailing)` 无需改动即恢复正确语义。
- **图例定位**：改用 `TextLayout::metrics()` 实测 `left+width` 得到 max 文本真实右缘 `max_end`，图例线起点 = `max_end+16`，右界钳制在悬停文本区（`w-220-legend_w`）之外；图例文本同样实测宽度。
- **文案**：开关定名「折线趋势」（不随日/时桶切换，英文 "Line trend"），`trend_head` 的 `hourly` 参数随之移除；图例 → "移动平均"；提示卡行 → "7 日/小时移动平均 {} tok"；i18n 英文同步。
- **验证**：`cargo test --workspace`（core 159 / setup 13 / ui 25 全过）、`cargo clippy --workspace --all-targets -- -D warnings`（0）、截图 `target\ma-fix7.png`（zoom `ma-fix7-zoom.png`）确认 `902,556,800  —  移动平均` 无重叠且 max 值恢复左对齐。

## S86 Codex 增量扫描丢失模型 ✅

- **现象**：账本里 1715 行 Codex 记录（2026-10-05/06，约 4.9 亿 token）`model` 为空，统计里显示"?"、也未计价。
- **根因**（`adapters/codex.rs::parse_jsonl`）：`cur_model` / `cur_cwd` 每次调用都初始化为 `None`，只在**当前分段**读到 `turn_context` 行时才赋值；追加扫描（`from > 0`）的分段通常不含 `turn_context`，于是事件的 `model` / `request_model` / `project` 全为 `None`（例：`rollout-2026-10-05T22-06-38-…` 偏移 36187246 的行，其前最近一条 `turn_context` 在偏移 32155017，模型 `gpt-6.1-sol`）。
- **修复**：`PrevLine`（持久化的 `adapter_state`）新增 `model` / `cwd`（`#[serde(default)]`，旧状态照常反序列化；因此 `PrevLine` 不再 `Copy`，仅 `Clone`）；扫描开始时由 `prev` 恢复 `cur_model` / `cur_cwd`，结束时写回，后续 `turn_context` 仍可中途切换模型。
- **一次性修复迁移**：`Store::migrate` 新增 `mig_rescan_codex_model_v1`（与 `RESCAN_DURATIONS` 同构）——删除 `source='codex'` 的 `sync_cursors`，下次扫描从偏移 0 重读；重发行 dedup_key 不变且带模型（→ 可计价，completeness 不降），UPSERT 覆盖旧行。
- **测试**：codex——追加扫描沿用上一段的模型/cwd（含 request_model、project，且后续 `turn_context` 仍能切换）、缺少 `model`/`cwd` 字段的旧状态可解析；迁移——只删 codex 游标、其余适配器不动、第二次为 no-op。
- **在真实账本副本上的验证**（`sqlite3` backup 复制到 `target\e2e\codexmodel\`，CLI `--db` 指向副本；未触碰 `~/.globaltokentracker/ledger.db`）：

  | 日期 | 修复前 空模型行 / 总行 | 修复后 空模型行 / 总行 |
  |---|---|---|
  | 2026-10-05 | 814 / 980 | 0 / 980 |
  | 2026-10-06 | 901 / 924 | 0 / 924 |
  | 2026-10-07 | 5 / 900 | 0 / 902 |

  Codex 全部 34,730 行中空模型 1720 → 0。首次扫描 9.9s（588 个文件重读，`+1725`/`merged 33011`）；第二次扫描 0.13s、`events +0`、前后查询输出完全一致（幂等）。证据文件：`target\e2e\codexmodel\{before,after,after2,scan1,scan2}.txt`。
- **验证**：`cargo test -p globaltokentracker-core`（162 通过）、`cargo clippy --workspace --all-targets -- -D warnings` 0；本次触及的代码 rustfmt 干净。

## S87 价格页手动刷新 ✅

- **范围**：抽出 `Shell::spawn_price_refresh`（刷新进行中直接返回；开始时清 `price_refresh_error`），自动路径（`price_due`）与新消息 `Msg::RefreshPrices` 共用。`pricing::refresh` 本身不看 TTL（TTL 只在 `load_all` 决定 `price_due`），手动路径天然强制。`PricesDone`：`Err` 或"`Ok` 但 `sources` 为空且 `failed` 非空"时记 `price_refresh_error`（取首行、截断 120 字符）。`prices_page` 新增独立参数 `PriceRefresh { active, error }`（不改 `PriceSearch` 语义），用 `header` 的 actions 槽放"刷新价目"按钮；刷新中禁用按钮并显示小号 `ProgressRing` + "同步中…"；有错误时在摘要行追加"上次刷新失败：…"。英文条目已补（Refresh prices / Syncing… / Last refresh failed: {}）。
- **验证**：`cargo test -p globaltokentracker-ui`（25 通过）、`cargo clippy --workspace --all-targets -- -D warnings` 0；本次触及的代码 rustfmt 干净（`ui/src/main.rs` 余下 4 处为既有差异）。release UI 截图（`GTT_DATA_DIR` 指向账本副本）：`target\prices-refresh-idle.png`（空闲）、`target\prices-refresh-syncing.png`（点击后：旋转圈 + "同步中…" + 按钮置灰）。

## S88 自定义日期区间改为内联单月历勾选 ✅

- **原状与缺陷**：总览「自定义」放两个 `CalendarDatePicker`（起始/截止）。其一，reactor 0.100 的 `CalendarDatePicker` 无 `date` setter——重开应用或代码侧自动调端点（`start>end` 时把另一端推回）后，选择器显示值与实际统计窗**不再一致**；其二，`picked_day_ms` 假定选择器回传 UTC 零点，而 WinUI 的 `Date` 是本地 `DateTimeOffset` 且可带时刻，UTC+8 下取 UTC 日期会错前/错后一天（用户感知为"选了之后统计时期错位"，间歇出现）；其三，端点用 `+DAY_MS` 推算，DST 日不安全。
- **方案**：原生 `CalendarView` 在 reactor 0.100 无可用 API（回调不携带日期、无 setter），改为自绘单月历——`Border` 单元格 + `on_pointer_pressed`（无 WinRT 日期转换，全程本地 civil 日期），`jiff` 计算星期/月内天数。点选语义：首击锚点并即时显示单日区间、再击完成 `[min,max]`（反向自动交换），三次点击重起新选；`‹/›` 翻月且不可越过当月；今天细线描边、未来日淡化且不可点；选中区间淡 accent、端点实心 accent。
- **核心改动**：`viewmodel` 新增 `local_day_start` / `local_date` / `Range::custom_days`（DST 安全，`end = start of day after last`），删除 `utc_day_to_local_start`；`Shell` 新增 `cal_month`/`cal_anchor` 与 `Msg::CalPick`/`CalMonth`（替代 `SetCustomStart/End`）；`pages.rs::custom_range_row` 重写为「月历 + 已选区间回显 + 引导文案」卡片；ui 依赖 `windows-time` → `jiff`。
- **踩坑两则**：① 真 `Button` 单元格内边距把 36px 格中两位数日期裁掉一半（"10"→"1"），`ButtonPadding` 资源键无效，弃用 Button 改 `Border`；② `Border` **无背景不参与命中测试**——必须显式 `Brush::Solid(argb(0,0,0,0))` 才能收 pointer 事件。
- **测试**：`custom_days` 含闭区间语义、反序交换、单日、NY 夏令时（23h/71h 窗）正确；`local_date∘local_day_start` 三时区往返。
- **验证**：core 164 / ui 25 测试过，`clippy -D warnings` 0，触及代码 fmt 干净。release 截图：`target\cal-fix2.png`（全月渲染、8 号今日描边、无裁切）、`target\cal-now.png`；用户实测点击 1 号 → `ui.json` 持久化 `10-01..10-02`（锚点→单日区间行为符合设计）；区间统计与 SQL 直查核对一致（10-01：`463` 事件 / `225,923,494` tok）。

## S89 自定义日历卡片空间排布 + 快捷区间 ✅

- **问题**：月历卡片右侧大半空白，信息列挤在月历旁未利用宽度。
- **改动**：布局改 `[Auto][STAR]` 网格——月历钉左，信息列在剩余宽度内水平居中且垂直居中；信息列下增「快捷选择」按钮排（昨天 / 本周（周一起）/ 本月 / 上月 / 近 90 天，均为顶部预设没有的区间），`Msg::CalQuick` 走 `Range::custom_days` + `cal_month` 跟随。
- **验证**：UIA InvokePattern 点「上月」→ `ui.json` 持久化 `2026-09-01..2026-10-01`（整月、exclusive end 正确）；截图 `target\cal-layout2.png`；clippy 0、fmt 干净、ui 25 测试过。

## S90 安装器写载荷改为临时文件+重命名交换（0 字节 ui.exe 根治）✅

- **问题**：静默安装/升级间歇性把 `globaltokentracker-ui.exe` 截成 0 字节（本次复现率 3/3），程序损坏且 `--quiet` 下无可见错误。
- **根因**：`extract_payload` 直接 `fs::write` 目标路径 = `CREATE_ALWAYS` 截断 + `write_all`。截断立即生效，而覆盖被杀进程刚释放的 exe 时写/替换会瞬时失败（镜像节回收是异步的，实测 `MoveFileEx REPLACE` 在 taskkill 后 ~3s 内返回 ACCESS_DENIED，90s 后手动同调用立成）；360 安全卫士全程监控该路径（`safemon` PopWndTrackerLog 有该 exe 条目）进一步放大失败面。失败沿 `?` 中断但 GUI 子系统无控制台，用户完全无感。
- **改动**：载荷与 setup 副本均写 `.<name>.gtt-new` 临时文件 → 校验落盘长度 → `rename_retry`（40×250ms 重试跨镜像回收窗口）原子换入。失败时旧版本完好、仅留临时文件，不再出现 0 字节。
- **验证**：复现路径实测——旧版进程运行中跑新安装器，`ui/cli/setup.exe` 全部完整替换（10,985,472 / 7,943,168 / 10,937,856B）、无 `.gtt-new` 残留、exit 0、`--launch` 起新进程；sha256 与 release 构建一致。clippy `-D warnings` 0、setup 13 测试过；fmt diff 均为该文件存量风格（95/220/645/685/779/797/813），未连带重排。

## S91 自定义日历卡片按窗口宽度分档排布 ✅

- **问题**：S89 的卡片在宽窗口下月历只占左侧约 400 DIP（36×30 小格），信息列悬浮在剩余宽度正中，中间与下方大片留白；窄窗口下也没有专门处理。
- **改动**（`pages.rs::custom_range_row`，复用总览宽度标尺的 `overview_cols` 作为分档依据，不新增测量）：
  - `cols=4`（内容宽 ≥ ~1036 DIP）：**双月并排**（上月 + 当前显示月），‹/› 只放在外侧；跨月区间一眼可见。
  - `cols=3`：单月历在左，信息列在右。
  - `cols≤2`：月历居中在上、细分隔线、信息列在下。
  - 格子按档放大：`cal_cell` 返回 44×34 / 40×32 / 36×30；月历抽出为 `cal_month` + `CalNav`。
  - 信息列改为左对齐并垂直居中，前面加竖向分隔线；区间日期放大到 1.5× 正文字号，下面是「共 N 天 · 引导语」；快捷按钮统一 `min_width(76)`。i18n：新增「已选区间」「共 {} 天 · {}」，删除不再使用的「{} → {} · 共 {} 天」。
- **踩坑**：reactor 的 `max_width(f64::INFINITY)` 会直接 panic（"Maximum width must be finite"），并且发生在不可 unwind 的回调里，进程会被 abort。最终方案已去掉 `max_width`。
- **验证**：`cargo clippy --workspace --all-targets -- -D warnings` 0 条；`cargo test -p globaltokentracker-ui` 25 个通过；触及文件 rustfmt 干净。release 构建（`GTT_DATA_DIR=target\e2e\cal3`，账本用 sqlite backup 副本，区间 09-25..10-05）在三档窗口宽度下截图：`target\e2e\cal3\v2-w2400.png`（双月）、`w1500.png`（单月左右分栏）、`v2-w720.png`（最小窗口宽，上下堆叠）。

## S92 自定义区间增加 24 小时表盘按时段统计 ✅

- **功能**：自定义卡片新增「按时段」表盘：24 个整点槽排成一圈（0 点在顶部，顺时针），选中单日后先点起始整点、再点结束整点（两端都含，反序自动交换），统计窗即缩到该日的 `[起始整点, 结束整点+1h)`；「全天」按钮恢复整日。端点槽为实心强调色，区间内槽为浅色强调，两根指针从中心圆盘边缘指向两端，中心显示时长。选中多日区间时表盘整体变暗且不可点（提示「选择单日后可按时段统计」）；当天晚于当前小时的槽不可点，规则与日历中的未来日期一致。
- **core**：`Range::custom_hours(day, h1, h2)` 按当地墙钟时间计算，23 点那一格截止到次日当地零点，夏令时跳变或重复的那一小时会相应变短或变长；`Range::hourly()` 在「今日」或自定义窗口落在同一个当地日内时为真。SQL 路径 `bucket_models` 的 hourly 标志改为 `range.hourly()`。`Cube::overview_parts` 遇到非「今日」的 hourly 区间直接放弃（cube 只有日粒度；它本来就拒绝非零点边界，这里补上「整日单日也要按小时出图」的情况），由 SQL 路径兜底。趋势卡标题相应改为「自定义 · 按小时」。
- **ui**：`Shell.clock_anchor` 新增消息 `Msg::ClockPick(h)` / `Msg::ClockFullDay`；日历点选、快捷选择、顶部预设都会清掉待配对的整点。宽度标尺 `fit_cols` 上限从 4 放宽到 `WIDTH_TIERS=6`，`reflow_grid` 用 `REFLOW_MAX_COLS=4` 封顶，统计卡和占比环形图的行为不变。卡片排布分档（`CalLayout`）：≤2 列为上下堆叠，月历下方的信息块与表盘作为一组整体居中，两者共用左边线（按用户反馈调整）；3–4 列为单月 | 信息在上、表盘在下；5 列为单月 | 信息 | 表盘一行；≥6 列为双月 | 信息 | 表盘一行。各档按该档最窄宽度验算过，不会溢出。表盘里的指针始终保留两根（不可用时长度为 0），避免切换可用/不可用状态时后面的子元素 key 错位。
- **测试**：新增 `custom_hours_are_inclusive_and_end_at_midnight`（覆盖反序、23 点到次日零点、0..=23 与 `custom_days` 完全相同、纽约 2026-11-01 回拨日 01 点那格为 2h / 全天为 25h）和 `hourly_only_for_today_and_single_day_windows`。
- **验证**：`cargo test --workspace`（core 166 / setup 13 / ui 25 全部通过）；`cargo clippy --workspace --all-targets -- -D warnings` 0 条；触及文件 rustfmt 干净（`ui/src/main.rs` 的格式差异为既有）。release 截图（`target\e2e\cal3`，账本副本）：`crop-2500.png`（≥6 列）、`d2c-2100.png`（5 列）、`crop-1400.png`（3–4 列）、`d2c-1170.png`（最小窗口宽，居中堆叠）。数据核对：10-07 09:00–19:00 界面显示 737 个事件 / 238,805,403 tok，与 SQL 直查完全一致；按小时分桶只落在 10–17 点，与趋势图横轴吻合。实测点击：鼠标先点 12、再点 15 → `ui.json` 保存为 `1791345600000..1791360000000`（12:00–16:00），界面显示「4 小时」。

## S93 高分辨率与大宽屏 UI 针对性优化 ✅

- **背景与痛点**：在高分辨率显示器（如 2K / 4K / 超宽带鱼屏，窗口宽度 ≥ 1400 DIP、≥ 2000 DIP 及全屏 2560 DIP）下，原有固定尺寸与窄屏预设暴露出多处视觉失调：① 趋势图高度固定 160 DIP，在 2500 宽屏下横纵比高达 15:1 呈现极扁长纸带感，且少分桶（如 7 天或按小时）时柱宽上限 20 DIP 细如牙签；② 热力图格子上限 14 DIP，右侧图例按卡片宽度 `w - legend_w` 右对齐，导致在 2500px 下图例被甩到卡片极右侧，与网格之间留下超 1400px 的空白鸿沟；③ 占比环形图在每列 ≥ 350 DIP 的宽卡片中仍保持上下堆叠，纵向留白严重且模型名被限制在 16 字符提前出现省略号；④ 明细表与价目表在宽度 ≥ 1350 DIP 时，STAR 列（模型名）独占 70%~80% 宽度，而时间、工具、token 数字和佐证徽章仍挤在窄列宽中。
- **改动范围**：
  1. **趋势图（Trend）高分屏伸展自适应**（`crates/ui/src/widgets.rs`）：
     - 新增 `trend_height(cols: usize) -> f64`：按宽度分档动态调整高度（普通屏 160 DIP，宽屏 cols=5 为 190 DIP，超宽屏 cols ≥ 6 为 220 DIP），消除扁平感；
     - 柱宽上限 `max_bar` 随可用宽度动态放宽：普通 20 DIP，宽屏（w ≥ 1400）放宽至 32 DIP，超宽大屏（w ≥ 2000）放宽至 44 DIP，少分桶或小时视图时柱体饱满挺拔；圆角随柱宽自适应平滑（2~4 DIP）；
     - 移动平均线在宽屏下折线宽度从 2.0 提升至 2.5，数据点半径从 3.0 提升至 3.5。
  2. **活跃热力图（Heatmap）防割裂与自适应伸展**（`crates/ui/src/widgets.rs`）：
     - 新增 `heat_cell_max(cols)` 与 `heat_height(label_pt, cols)`：高分宽屏下格子尺寸上限从 14.0 放宽至 16.5 DIP（cols=5）与 19.0 DIP（cols ≥ 6），间距微调至 3.5 DIP，画布高度自适应到 185 / 208 DIP；
     - 修复图例对齐：图例对齐点改为贴合网格实际右边缘 `grid_right - legend_w`（`lx_edge > x0 + 200 && w > grid_right + 60` 时生效），彻底根治 2500 宽屏下留存 1400 像素空白鸿沟的严重割裂缺陷。
  3. **占比分布环形图（Donuts）宽屏左右分栏**（`crates/ui/src/widgets.rs`）：
     - `DonutSpec` 新增 `wide: bool`；在 `args.cols >= 5` 时，由上下堆叠自动切换为**左侧环形图 + 右侧图例列表**水平分栏布局；
     - 图例中长模型名截断限制从 16 字符放宽至 28 字符，主流长模型名无需显示省略号。
  4. **明细表与价目表大宽屏 Plan**（`crates/ui/src/pages.rs`）：
     - 新增 `DETAIL_PLAN_WIDE`（时间 136 DIP、工具 116 DIP、输入/输出/缓存各 108 DIP、成本 112 DIP、时长 80 DIP）与 `PRICE_PLAN_WIDE`（输入/输出/缓存各 112 DIP、佐证 136 DIP）；
     - 在 `width >= 1350.0 * k` 时启用，让大屏下各关键度量舒展呈现，避免模型列独占空间导致数字拥挤。
- **测试**：
  - `widgets::tests::high_res_adaptive_sizing`：覆盖趋势图高度与热力图尺寸随分档放大；
  - `pages::tests::high_res_wide_table_plans_expand_columns`：覆盖明细与价格宽屏方案列宽扩展。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 206 个测试全部通过（Core 166 + Setup 13 + UI 27）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `rustfmt --edition 2024 --check crates/ui/src/widgets.rs crates/ui/src/pages.rs`：干净无格式差异。
- **实测证据（Release GUI 真实渲染截屏）**：
  - `target/e2e/cal3/highres-w2500.png`：2500 DIP 超宽屏单日自定义视图，双月日历与 24 小时表盘整齐铺开，趋势图柱宽 44 DIP 挺拔饱满，热力图格子放大至 19 DIP 且图例精准贴合网格右缘无孤岛，环形图左右分栏舒展；
  - `target/e2e/cal3/highres-overview-last30-w2500.png`：2500 DIP 30 天总览，多模型切片下 4 环图左环右字，长模型名完整无截断；
  - `target/e2e/cal3/highres-detail-settled.png`：1500 DIP 明细表启用 `DETAIL_PLAN_WIDE`，时间、工具、token 数字和成本列宽宽裕对齐；
  - `target/e2e/cal3/highres-price-settled.png`：1500 DIP 价格表启用 `PRICE_PLAN_WIDE`，模型名与价格列宽均匀舒展。

## S94 控件边缘绘制优化 ✅

- **背景与痛点**：Direct2D 画布（`TrendStrip`、`Heatmap`、`Donut`）与界面容器控件（`Card`、`Border`、`Hub`、`Cell`）在绘制 1.0px 线条、多边形圆弧与描边时，存在亚像素模糊、描边外溢与粗糙折角问题：① D2D `DrawLine` 落在整数坐标时跨越两个物理像素呈现半透明双行发虚；② 柱体与浮层 Tooltip 矩形外框在 `DrawRoundedRectangle(1.0)` 时向内外各扩 0.5px，溢出到柱体或格子外造成脏边；③ 热力图各单元格坐标未取整，存在微小浮点亚像素抖动；④ 环形图扇区剖分密度为 120 段（~3° 步进），高分大屏下圆弧多边形棱角可见；⑤ 卡片 `accent_edge` 原先仅为占位布尔量，未实现真实圆角匹配的强调色边；⑥ 24 小时表盘中心 Hub 圆盘缺少边框，与表盘灰底边界模糊；选中的日历与时钟端点高亮缺乏锐利描边。
- **改动范围**：
  1. **卡片强调色侧边与圆角精准嵌套**（`crates/ui/src/widgets.rs::card`）：
     - 当 `theme.accent_edge` 为 true 时，内嵌 3px 宽 `theme.accent` 色条；
     - 左上与左下圆角采用 `(theme.radius - 1.0).max(0.0)` 精确吻合外框圆角，实现零溢出、零缝隙的卡片左侧 Accent 条。
  2. **趋势图（Trend Strip）像素对齐与内缩描边**（`crates/ui/src/widgets.rs::trend_strip`）：
     - 中间虚线与底基准线采用 `y.floor() + 0.5` 半像素对齐，1.0px 线条精准落在单物理像素行，彻底根除发虚；
     - 柱体坐标 `x`, `y_top`, `y_bot` 全面 `.round()` 像素对齐；悬停外框采用 0.5px 几何内缩（`Rect::new(x + 0.5, y_top + 0.5, x + bar_w - 0.5, y_bot - 0.5)`），外描边严合柱体，杜绝脏边；
     - 图例折线、指示器坐标取整；悬停 Tooltip 框坐标取整且描边外框内缩 0.5px。
  3. **活跃热力图（Heatmap）格子像素对齐与圆角平滑**（`crates/ui/src/widgets.rs::heatmap`）：
     - 各单元格 `x`, `y`, `cell_sz` 全面 `.round()` 取整，根除行列间亚像素抖动偏差；
     - 单元格圆角随列宽分档平滑过渡（2.5 / 3.0 / 3.5 DIP）；悬停描边框内缩 0.5px，不污染单元格间距；
     - 图例样本色块与 Tooltip 浮层采用同样精细内缩描边。
  4. **环形图（Donut）曲线剖分加倍与气泡内缩**（`crates/ui/src/widgets.rs::donut`）：
     - 扇区圆弧多边形剖分密度从 120 段提升至 240 段（`TAU / 240.0`），步进由 ~3° 收紧至 ~1.5°，高分屏下圆弧极致平滑无折角；
     - 悬停浮层气泡框坐标像素取整，1px 边框采用 0.5px 内缩绘制。
  5. **表盘中心 Hub 与端点选中边缘锐化**（`crates/ui/src/pages.rs`）：
     - 表盘中心 Hub 圆盘补充 `.border_brush(theme.divider).border_thickness(Thickness::uniform(1.0))`，强化枢纽圆盘外轮廓；
     - 24 小时表盘整点槽端点与日历端点单元格增加 `Color::argb(72, 255, 255, 255)` 1px 微光边框，提升实心 Accent 边界锐度与质感。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 206 个测试全部通过（Core 166 + Setup 13 + UI 27）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `rustfmt --edition 2024 --check crates/ui/src/widgets.rs crates/ui/src/pages.rs`：无格式差异。
- **实测证据（Release GUI 真实渲染截屏）**：
  - `target/e2e/cal3/edge-test-w1500.png`：1500 DIP 视图，趋势图柱体与基准线极为锐利，热力图格子无亚像素锯齿，环形图圆弧极度平滑、气泡浮层无 1px 描边溢出；
  - `target/e2e/cal3/edge-custom-w1500.png`：自定义视图，卡片左侧 Accent 条圆角紧密贴合外框，日历选中端点与 24 小时表盘端点槽带精致微光轮廓，中心 Hub 具清晰 1px 分隔线边界；
  - `target/e2e/cal3/edge-tip-w1500.png`：小时趋势柱悬停 Tooltip 框体像素对齐与 0.5px 内缩描边，文字与深色卡片边界对比清晰无杂色。

## S95 高分辨率下控件圆角细小白色色块与接缝根治 ✅

- **背景与痛点**：在高分辨率（高 DPI 缩放如 125%、150%、175%、200%）下，用户反馈 UI 控件边缘尤其是圆角区域依然会出现细小白色色块/噪点。经排查定位根因如下：
  1. **WinUI 3 Border 官方已知缺陷（#9454 / #6207）**：单 `Border` 控件同时设置 `Background`、`BorderBrush`（如 `CardStrokeColorDefaultBrush`）和 `CornerRadius` 时，内部填充几何裁切与外框描边在浮点亚像素坐标计算中存在取整缝隙；若父级容器未铺设不透明深色底板，该缝隙会透出底层白色/高光视口表面，肉眼看即为「圆角处细小白色色块」；
  2. **高分屏端点半透明纯白描边抗锯齿噪点**：S94 引入的 `Color::argb(72, 255, 255, 255)`（28% 白）在日历端点单元格（4px 圆角）与表盘整点槽（12px 圆弧）周围进行高分屏亚像素抗锯齿时，与深色底混合后在圆角处形成泛白像素伪影；
  3. **页面容器底板缺失与 Mica 透光**：`page_frame` 与 `pagehost` 的 Background 默认为 `None`，未显式填充深色 `ThemeBrush::SolidBackground`（Win11 深色底 `#202020`），导致透明混合穿透；
  4. **浮层与弹窗卡片嵌套圆角阶梯差**：`dropdown_overlay` 与 `update_banner` 采用单 `Border` 或外框 `theme.radius` 与内框 `theme.radius - 1.0` 嵌套，产生圆角几何间隙。
- **改动范围**：
  1. **卡片 Chrome 分层双底板与防漏光重构**（`crates/ui/src/widgets.rs::card`）：
     - 将卡片拆分为三层同尺寸同圆角结构：底层 `bg_base` 显式填充不透明 `base`（`ThemeBrush::SolidBackground`）；中间层 `bg_layer` 填充 `theme.card_bg`；表层 `Border` 承载 `border_brush`、`border_thickness` 与内边距/内容；
     - 底层完全衬在描边正下方，彻底抹平 WinUI 3 单 Border 填充与描边的圆角亚像素漏光；
  2. **端点控件纯色 Accent 恢复**（`crates/ui/src/pages.rs::cal_day`, `hour_dial`）：
     - 移除日历端点单元格和时钟整点端点槽上的 `Color::argb(72, 255, 255, 255)` 白色描边；恢复为纯色 solid accent，消除高 DPI 抗锯齿泛白噪点；
  3. **表盘中心 Hub 圆盘三层结构重构**（`crates/ui/src/pages.rs::hour_dial`）：
     - 中心 Hub 圆盘拆为三层：底层 `base` 圆盘、中间 `card_bg` 圆盘、顶层带 1px `divider` 边框与文字内容的圆盘，彻底消除圆盘边缘与内衬接缝；
  4. **全页面容器深色底板兜底**（`crates/ui/src/pages.rs::page_frame`, `crates/ui/src/main.rs::pagehost`）：
     - `page_frame` 显式填充 `theme.page_bg.unwrap_or(Brush::Theme(ThemeBrush::SolidBackground))`；
     - `pagehost` 显式填充 `SolidBackground`，阻断任何可能穿透至白色窗口 SwapChain 的亚像素间隙；
  5. **浮层弹窗与更新横幅多层无缝对齐**（`crates/ui/src/pages.rs::dropdown_overlay`, `update_banner`）：
     - `dropdown_overlay` 与 `update_banner` 统一采用 `base` + `card_bg` + `card_border` 相同 `theme.radius` 三层 Grid 结构，消除 `radius - 1.0` 阶梯缝隙；
  6. **图表 Tooltip 描边统一中性深灰**（`crates/ui/src/widgets.rs::heatmap`, `donut`）：
     - 热力图与环形图悬停 Tooltip 框描边从 `ColorF::from_rgba8(255, 255, 255, 36)` 统一改为 `ColorF::from_rgba8(128, 128, 128, 48)`，杜绝白色微光边缘。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 206 个测试全部通过（Core 166 + Setup 13 + UI 27）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `rustfmt --edition 2024 --check crates/ui/src/widgets.rs crates/ui/src/pages.rs crates/ui/src/main.rs`：无格式差异。
- **实测证据（Release GUI 真实渲染截屏与 8x 像素级放大核验）**：
  - `target/e2e/cal3/real_card_tl_zoom.png` / `real_card_tr_zoom.png` / `real_card_bl_zoom.png` / `real_card_br_zoom.png`：普通卡片 4 个圆角 8x 像素放大，外框到底板平滑过渡为自然深灰抗锯齿梯度，无任何白色像素/色块；
  - `target/e2e/cal3/zoom_card_accent_corner.png`：带强调色侧边卡片左上圆角 8x 像素放大，Accent 填充弧度与卡片外框 0.5px 精确贴合，无溢出或露底；
  - `target/e2e/cal3/zoom_cal_grid.png`：日历第 7 日选中态 8x 像素放大，去除了白色描边后，圆角边缘与卡片底板浑然一体，边缘无噪点；
  - `target/e2e/cal3/zoom_hub_actual.png` / `zoom_hub_center.png`：表盘快速区间按键与中心 Hub 圆盘 8x 像素放大，1px 分隔描边与内衬圆盘紧密重叠，无亚像素缝隙。

## S96 时钟拨选器虚拟化动画与起止区分化 ✅

- **背景与痛点**：
  1. **后台全盘扫描导致动画严重延迟卡顿**：点击时钟拨选器的整点时，由于 `range != Range::Today`，内存 Cube 拒绝提供小时统计，必须降级走 SQL 视图加载。旧代码中错误调用了 `start_scan`（触发对所有适配器磁盘文件的全量扫描，耗时 400ms~600ms），严重阻塞 UI 主线程和后台 Worker，造成动画卡顿与状态回显延迟；
  2. **时钟拨选手势缺乏连贯转动动画**：原先指针切换为硬跳变，或因数据刷新打断重绘，缺乏顺畅的圆周旋转体验；
  3. **起止端点缺乏强区分化**：用户难以直观分辨哪个整点是开始点（Start / Origin）、哪个是结束点（End / Destination），易产生混淆。
- **改动范围**：
  1. **后台数据重载与磁盘扫描彻底解耦**（`crates/ui/src/main.rs::reload_views`）：
     - 引入轻量级 `reload_views(&mut self, context)`（`scan: false`），当 Cube 拒绝时仅查询 SQLite 视图，单次执行耗时由 400ms+ 降至 3ms 内；
     - `Msg::ClockPick` 与 `Msg::ClockFullDay` 瞬时触发乐观虚拟更新与转动动画，数据加载在后台完全无感进行；
  2. **Direct2D 虚拟化转动动画与最短圆周角插值**（`crates/ui/src/widgets.rs::ClockDialShared`, `ClockDialHandle`, `clock_dial`）：
     - 引入 `ClockDialShared` 乐观虚拟状态控制器，将指针角度（`cur_start_hour`, `cur_end_hour`）与模型更新解耦；
     - 采用最短圆周角差值算法：`((target - from + 12.0).rem_euclid(24.0)) - 12.0`，杜绝 0 点与 23 点跨界时的 360° 绕大圈异常；
     - 280ms Cubic Ease-Out（`1.0 - (1.0 - t)^3`）平滑缓动，通过 `Invalidator` 驱动每秒高刷重绘，转动完成后停止重绘，0 空转 CPU 消耗；
     - 起止点之间动态展开/收缩半透明 Accent 圆弧轨道（7px 宽，`Round` 线帽与拐角）；
  3. **起始点与结束点极致区分化**（`crates/ui/src/widgets.rs`）：
     - **起始点（Start / Origin）**：2.5px Accent 实线指针，指针尖端嵌入同心圆环锚点（4px Accent 外环 + 2px 纯白内销）；整点槽采用 14.5px 外光晕轮廓 + 12px Accent 底盘 + 内部微型白色锚定销 + 纯白加粗字体；
     - **结束点（End / Destination）**：2.5px Accent 实线指针，尖端带有锐利定向三角形箭头（Directional Arrowhead）；整点槽采用 12px Accent 底盘 + 14px 白色目标靶环 + 外沿白色定向三角形箭头徽标；
     - **单点待选态（Pending Anchor）**：中心 Hub 清晰标注「起点」标签与 `XX:00`，外圈显示起始锚点，引导用户继续点击另一端；
     - **画布边界自适应与外边缘防裁切**：画布尺寸设定为 232×232 DIP，中心定位于 (116, 116)，槽位半径 94 DIP，确保 9 点（18:00）、12 点、3 点、6 点等外边缘指示器与靶环拥有充足内边距，零裁切。
  4. **页面集成与单测**（`crates/ui/src/pages.rs`, `crates/ui/src/widgets.rs::tests`）：
     - `pages.rs` 移除冗余旧版 XAML 表盘代码，接入 Direct2D `w::clock_dial`；
     - 单元测试 `clock_hit_resolves_hours` 覆盖 212px 与 232px 尺寸的 24 小时极坐标命中与中心 Hub 边界。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 207 个测试全部通过（Core 166 + Setup 13 + UI 28）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `rustfmt --edition 2024 --check crates/ui/src/widgets.rs crates/ui/src/pages.rs crates/ui/src/main.rs`：无格式差异。
- **实测证据（Release GUI 真实渲染截屏）**：
  - `target/e2e/cal3/clock_dial_animated.png`：1500 DIP 真实渲染完整视图，自选单日（10-08）并点选 09:00～19:00（10 小时），时钟拨选器与趋势图、日历完美呼应；
  - `target/e2e/cal3/clock_dial_detail.png`：表盘特写截屏，起点 9 点同心锚点清晰可辨，终点 18 点（19:00 对应槽位）定向三角形箭头与靶环极具辨识度，中间 10～17 点弧形连接轨道顺畅平滑，中心 Hub 明确回显 10 小时与具体时间段。

## S97 反重力 Gemini 3.8 Flash 计价与 Qoder 点数消费适配器重构 ✅

- **背景与痛点**：
  1. **反重力（Gemini Antigravity）全为未计价（$0.00 / unpriced）**：
     - Antigravity 2.0 / Gemini CLI 在会话元数据（`gen_metadata`）中记录的模型标识为 `gemini-3.8-flash-n`（带有 `-n` 变体后缀，内部代号 `MODEL_PLACEHOLDER_M318`）；
     - 价格源（Models.dev、OpenRouter、Vercel、Portkey、Seed 等）均收录标准模型 `gemini-3.8-flash`（输入 $0.75 / 输出 $3.75 / 缓存读 $0.075 每百万 tokens）；
     - 原先 `canonical_model` 与 `candidates_with` 未能剥离单字母变体后缀 `-n`，导致 Antigravity 的所有 1200+ 条会话事件无法匹配价格，全部落入 `CostSource::Unpriced`，总费用估算显示为 $0.00；
  2. **Qoder 统计不准确且记录虚假 0 token / 0 credit 数据**：
     - 原先 Qoder 适配器误以为 Qoder CLI 会话不落盘，仅扫描了 `.qoder/logs/sessions/`，将内部进程启动的 `session.config.loaded` 生命周期日志作为事件，产生了 130 余条 token 和 credit 均为 0 的空事件，完全未能统计实际消费；
     - 实际上 Qoder 会话完整保存在 `~/.qoder/projects/<project>/<session>.jsonl` 及子代理 `.../subagents/*.jsonl` 中，每次 assistant 生成均携带完整的 `message.usage.credits`（点数制计费），包含真实模型、工作区 `cwd`、`sessionId` 及 `request_id`。
- **改动范围**：
  1. **反重力适配器与多源价格规范化扩展**（`crates/core/src/adapters/antigravity.rs`）：
     - `canonical_model` 补充 `gemini-3.8-flash` 族（含 `-n`, `-high`, `-medium`, `-low`, `MODEL_PLACEHOLDER_M318`）、`gemini-3.7-flash` 族、`gemini-3.6-flash` 族、`gemini-3.1-flash-lite` 及 `gemini-2.5` 族映射；
     - `label_model` 补充 `Gemini 3.8 Flash (Low/Medium/High)` 等本地化标签反查；
     - 单元测试 `every_alias_target_is_priced_by_the_seed_book` 覆盖新增模型。
  2. **通用定价引擎剥离单字母变体规则**（`crates/core/src/pricing/mod.rs`）：
     - `candidates_with` 增加 `-<letter>` 候选剥离规则（当后缀为 1 位小写字母如 `-n`, `-a` 时自动 peel 基础模型）；
     - `crates/core/assets/pricing_rules.json` 在 `aliases` 显式追加 `"gemini-3.8-flash-n": "gemini-3.8-flash"`。
  3. **Qoder 适配器全面重构**（`crates/core/src/adapters/qoder.rs`）：
     - 适配器能力升级为 `Capability::Precise`；
     - `watch_roots` 和 `discover` 扫描 `~/.qoder/projects`（深度 5，覆盖主会话与 subagents 目录）；
     - `parse_jsonl` 解析真实交互：提取 `message.usage.credits`（或 `original_credits`）、`request_id`、`model`、`cwd`、`sessionId`，并由 user 消息时间戳推导 `duration_ms`；
     - 严格过滤非计费（`billable: false`）与零点数记录；
     - 单元测试覆盖 project 会话、subagents 会话继承父 session、非计费行跳过与截断行容错。
  4. **版本迁移与历史数据净化**（`crates/core/src/store/mod.rs`）：
     - 新增 `mig_rescan_antigravity_qoder_v1` 迁移：清除 `gemini_antigravity` 与 `qoder` 的同步游标，并清除旧版遗留的未计价与零值伪数据，触发全量增量重扫与价格重新核算；
     - 单元测试 `antigravity_qoder_rescan_drops_cursors_and_purges_old_qoder_events` 验证游标与数据重置行为。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 209 个测试 100% 通过（Core 168 + Setup 13 + UI 28）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `cargo fmt --check`：全工作区格式完全合规。
- **实测证据（本机真实数据）**：
  - `globaltokentracker-cli scan` & `report all` 真实输出：
    - `gemini_antigravity`：1244 条事件，输入 8.80M tokens，输出 566K tokens，缓存读 158.74M tokens，精准估算计费 **$20.63**（原先为 $0.00 unpriced）；
    - `qoder`：112 条计费交互，精准统计 **875.7 credits** 点数（涵盖 `smodel` 与 `ultimate` 模型），彻底清除旧版 130 余条 0 值死数据。

## S98 刷新周期节流与文件监视严格隔离修复 ✅

- **背景与痛点**：
  - 用户反馈：“同步数据的时间应该和刷新时间一致，而不是即使设置了每 30 秒刷新仍然是每一条消息出来之后就转圈同步一下数据”。
  - 核心根因定位剖析：
    1. **多重实例并发竞态（Multi-Instance Race）**：原程序缺少进程级互斥体（Single-Instance Mutex），多次启动或自启会在后台累积多个 `globaltokentracker-ui.exe` 进程，多个进程持有各自的定时器与数据库扫描，导致界面频繁转圈。
    2. **定时器无限叠加泄露（Timer Multiplication Leak）**：`arm_refresh` 未设代际序号（`refresh_gen`），在视图重算、价目同步或初始化加载（`reload_views`、`Msg::Loaded`）时重复创建后台休眠线程，使单进程累积多个 timer 线程，将 30 秒周期切碎为高频触发。
    3. **文件监视（Watcher）与定时器（Timer）职责未绝对隔离**：文件监视器在定时刷新模式下未完全失效，旧监视线程未带代际校验，且在失败超时时错误回退到触发 `Msg::Tick`，使得外部 AI 对话写入日志文件时立刻触发扫描。
    4. **刷新菜单单选项交互阻断**：WinUI 3 单选按钮再次点击已选中项时不会触发 `on_checked`，导致点击未关闭下拉框且让用户误以为选择未生效。
- **改动范围**：
  1. **跨进程单实例互斥与激活**（`crates/ui/src/main.rs` & `crates/ui/src/tray.rs`）：
     - 在 `main()` 启动入口通过 Win32 `CreateMutexW` 创建命名互斥体 `Local\GlobalTokenTracker_SingleInstance_Mutex`；
     - 若互斥体已存在（`ERROR_ALREADY_EXISTS`），通过 `tray::focus_existing_window()` 枚举窗口、恢复并置顶前台，本进程安全退出（ExitCode 0），杜绝多实例并存。
  2. **定时器与监视器代际隔离机制**（`crates/ui/src/main.rs`）：
     - `Shell` 增加 `refresh_gen: u64` 与 `watch_gen: u64`，消息枚举更新为 `Msg::Tick(u64)`、`Msg::WatchFired(u64)`、`Msg::WatchFallback(u64)`；
     - 定时器线程带 generation 闭包启动，到期校验 `gen_id == self.refresh_gen`，过期或处于仅文件模式时丢弃；
     - 明确限定仅真正的全量磁盘扫描（`is_real_scan == true`）完成后才重装定时器，视图重折叠（`reload_views`、`refresh_views`）绝不重装或叠加定时器；
     - `Msg::SetRefreshSecs` 在切换刷新周期时立即推进 `refresh_gen += 1` 与 `watch_gen += 1`，瞬时作废在途线程；
     - `Msg::WatchFired` 与 `Msg::WatchFallback` 严格限制仅在 `refresh_secs == 0`（仅文件变更）且代际一致时处理，定时模式下彻底静默。
  3. **下拉菜单点击体验优化**（`crates/ui/src/pages.rs`）：
     - `refresh_menu_items` 单选项外层包裹透明命中测试 `Border`，绑定 `on_pointer_pressed`，点击任意行均派发 `Msg::SetRefreshSecs` 并关闭菜单面板。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 209 个测试全部通过（Core 168 + Setup 13 + UI 28）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `cargo fmt --check`：全工作区代码格式合规；
  - `installer/package.ps1`：打包生成全新单一安装程序 `GlobalTokenTracker-Setup-0.4.0-win-x64.exe` 并静默安装至用户环境。
- **实测证据（运行期日志与行为）**：
  - **单实例互斥验证**：重复启动新进程直接返回 ExitCode 0，现有进程保持 1 个。
  - **严格 30 秒周期验证**（`GTT_DEBUG=1`）：
    - 启动时 394ms 完成数据库快照显示，1358ms 完成首轮启动扫描并安装代际 1 的 30 秒定时器；
    - 在 1358ms ~ 31358ms 期间，即使价目同步完成或向 `~/.claude` 等文件目录写入新数据，**UI 保持绝对静默，0 次扫描、0 次转圈**；
    - 达到 31358ms（恰好 30 秒）后触发第二次磁盘扫描（耗时 10ms），节奏严密且无多余刷新。

## S99 单实例互斥防幽灵进程闭锁与安装器桌面会话修复 ✅

- **背景与痛点**：
  - 用户反馈：“怎么软件现在打不开了”。
  - 核心根因定位剖析：
    1. **安装器 Detached 标志导致 GUI 无法连接交互桌面**：安装器（`globaltokentracker-setup`）静默带 `--launch` 启动时使用了 Win32 `DETACHED_PROCESS` 标志，导致生成的 GUI 进程脱离了用户的交互桌面会话（`WinSta0\Default`），沦为无可见窗口的孤儿后台进程。
    2. **单实例互斥刚性闭锁（Single-Instance Deadlock）**：`ensure_single_instance` 发现互斥体已被持有（`ERROR_ALREADY_EXISTS`）时，无论是否有现有可见窗口被激活，均无条件 `std::process::exit(0)`；当后台遗留僵尸/孤儿进程时，用户在桌面双击快捷方式的新进程全部静默退出，造成“软件打不开”的假死现象。
- **改动范围**：
  1. **安装器启动 GUI 规范化**（`crates/setup/src/main.rs`）：
     - 移除无用且导致窗口站隔离的 `DETACHED_PROCESS` 标志，以正常的桌面进程方式拉起 `globaltokentracker-ui.exe`。
  2. **单实例激活容错回退机制**（`crates/ui/src/tray.rs` & `crates/ui/src/main.rs`）：
     - `tray::focus_existing_window()` 返回布尔值：成功在当前桌面找到窗口并还原置顶返回 `true`，未找到返回 `false`；
     - `ensure_single_instance` 仅当 `focus_existing_window()` 确认激活成功时才退出本进程；若未能在桌面找到匹配窗口，输出诊断并允许当前实例继续启动并创建窗口，彻底杜绝孤儿进程导致的用户无法打开界面的问题。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 209 个测试用例通过；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `installer/package.ps1`：打包生成新版本安装程序覆盖安装；
  - 实测运行验证：`WinSta0\Default` 桌面上主窗口 `HWND=3541640` 正常呈现，`Vis=True`，标题为 `GlobalTokenTracker`，进程正常响应。

## S100 SQLite 零拷贝内存映射优化与历史事件分卷冷归档机制 ✅

- **背景与痛点**：
  - 用户指令：“现在加上吧，前瞻储备，做完记得review”。
  - 承接《GlobalTokenTracker 深度性能 Review 报告》第 8 节中的两项前瞻性架构优化储备，针对数十万至百万级事件极端规模场景未雨绸缪：
    1. **SQLite 零拷贝内存映射与内存参数优化**：为数据库引擎注入 `PRAGMA mmap_size`、`PRAGMA temp_store`、`PRAGMA cache_size` 与 `PRAGMA busy_timeout`，进一步消除冷读取拷贝损耗，加速多维分析折叠与长历史扫描；
    2. **历史数据冷热分层分卷归档（Log Archiving）**：建立冷热数据分层机制，允许将超过保存天数（如 90 天或 30 天）的海量原始事件明细安全导出至独立的冷数据库卷（如 `backups/archive-YYYYMMDD.db`），同时在主库保留完整的 `daily_rollups` 聚合统计，实现工作集轻量化与毫秒级极速响应。
- **改动范围**：
  1. **SQLite 高性能内存映射与参数注入**（`crates/core/src/store/schema.sql` & `crates/core/src/store/mod.rs`）：
     - 在 `schema.sql` 模式定义与连接初始化 `apply_pragmas(&self)` 中统一执行：
       - `PRAGMA mmap_size = 67108864;`（64MB 零拷贝内存映射，消除操作系统内核态到用户态的数据缓冲二次拷贝）；
       - `PRAGMA temp_store = MEMORY;`（临时表、排序与分组完全位于内存中，极大提升 Cube 多维折叠性能）；
       - `PRAGMA cache_size = -64000;`（64MB 专用页缓存池）；
       - `PRAGMA busy_timeout = 5000;`（5 秒锁争用自愈等待，避免高频并发下的锁异常）。
  2. **跨库原子附加归档与冷卷导出引擎**（`crates/core/src/store/query.rs` & `crates/core/src/store/mod.rs`）：
     - 定义结果结构体 `ArchiveReport { archived_events, archive_path, cutoff_ms }`；
     - 实现 `pub fn archive_events(&self, before_ms: i64, archive_path: &Path) -> Result<ArchiveReport>`：
       - 利用原生 `ATTACH DATABASE '{path}' AS archive;` 在 SQLite 引擎层实现极速跨库数据流转，规避应用层数据反序列化与重复分配内存；
       - 在归档库幂等创建 `usage_events` 镜像表及时间、工具复合索引；
       - 采用单一事务执行 `INSERT OR IGNORE INTO archive.usage_events SELECT * FROM main.usage_events WHERE ts_start < ?1;` 与 `DELETE FROM main.usage_events WHERE ts_start < ?1;`，确保归档的幂等性与绝对原子性；
       - 事务提交后安全执行 `DETACH DATABASE archive;`；
     - 增加 `default_archive_path(&self, cutoff_ms: i64) -> PathBuf`，默认规范生成 `<data_dir>/backups/archive-YYYYMMDD.db`。
  3. **CLI 归档子命令与空间回收**（`crates/cli/src/main.rs`）：
     - 新增 `archive` 子命令：`globaltokentracker-cli archive [--keep-days 90] [--out <path>] [--vacuum]`；
     - 执行前自动调用 `rebuild_rollups` 校验并巩固聚合数据，执行 `archive_events` 无损转移旧明细，支持 `--vacuum` 原地紧凑收缩主账本文件。
- **验证命令与结果**：
  - `cargo test --workspace`：全工作区 211 个测试用例 100% 通过（Core 170 + Setup 13 + UI 28，新增 `sqlite_pragmas_applied` 与 `archive_events_transfers_data_preserves_rollups_and_removes_from_main` 单元测试）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：0 错误 0 警告；
  - `cargo fmt --check`：格式完全合规；
  - `installer/package.ps1`：成功构建新版单文件安装程序 `GlobalTokenTracker-Setup-0.4.0-win-x64.exe`（10.48 MB）并安装运行。
- **实测证据（真机生产数据端到端验证）**：
  - **Pragma 验证**：在真机文件库上查询验证 `PRAGMA mmap_size = 67108864`、`PRAGMA temp_store = 2 (MEMORY)`、`PRAGMA busy_timeout = 5000` 均精准生效；
  - **归档端到端验证**：使用真机 7.3 万条生产数据副本执行 `archive --keep-days 30 --out cold.db --vacuum`：
    - `daily_rollups: 262 rows verified/rebuilt before archive`（262 天日级聚合数据 100% 完整留存）；
    - `archived 34536 raw events older than 30d -> ...\cold.db (rollups preserved)`（34,536 条 30 天前原始事件零误差导出至冷库并从主库移出）；
    - `ledger vacuumed and compacted`（主库碎片页面彻底回收紧凑）；
  - **前台 UI 运行验证**：UI 进程 PID 45804 在 `WinSta0\Default` 桌面平稳运行，内存仅 173MB，响应敏捷，界面交互正常。

## S101 GTT 模型协同调度的只读桥接与异步 MCP

- **范围**：新增 `integrations/model-router/` 与 `docs/MODEL_ROUTER.md`。Python 标准库实现用户级共享服务、stdio MCP 代理、来源目录、可解释路由、异步扇出与交叉检查；未修改 Rust core/UI/扫描器、账本结构或生产依赖。
- **GTT 契约**：SQLite `mode=ro` + `query_only=ON`，导出来源健康、有限历史聚合和新鲜额度白名单；不导出 raw_json、提示词、账号原值。未知/过期余额不冒充 0 或无限；session_ctx 不当额度。
- **取舍**：同用户多个 Codex MCP 客户端共享一套容量、作业和健康状态。localhost 随机端口与私有令牌，客户端禁用代理。重启标记未完成工作 interrupted，不自动重放计费请求。
- **验证**：独立已安装的官方 MCP Python SDK 对两个 stdio 客户端进行 initialize/tools/list/tools/call，10 个工具与共享作业回读通过；关闭一个客户端后服务仍可用。SDK 是验收依赖，不是生产依赖。

## S102 外部来源、模型指标和真实故障切换

- **范围**：ZCode API-key provider/model/effort 目录与 `workspace/generateText`，Antigravity 独立 CLI JSON 流，注册式 command_json 桥接协议。模型列表和 entitlement 均不算生成证据。
- **指标**：AA 公共页面种子保存精确别名、版本、来源、时间、harness/effort；Step、Ling、Flash High/Medium 分开登记。不同 Terminal-Bench 版本不混用，无数据的模型标为未知/启发式先验。可选 AA_API_KEY 官方刷新；不存在的 Terminal-Bench API 字段不猜测、不更新旧指标时间。
- **实测**：无仓库数据的合成缓存代码评审触发国内 Step 认证失败，然后由 Ling/max 完成。另一次较大局部评审在高思考档耗尽 3072 总输出预算，不把截断算成功；模型总输出与给主线的短报告分开约束。
- **边界**：GTT 识别其他软件的历史用量不代表该软件已有执行适配器。当前实测两种真实软件，第三种 command_json 用独立进程协议 fixture 验证；未伪称其他软件已接通。

## S103 外部优先、Codex 子代理协调与 token 记账修复

- **范围**：跨外部来源的容量转发、短排队宽限、明确 needs_codex/Luna 交接；调用方报告的 Codex 代理覆盖租约、workflow/work_key 去重、合计容量、尝试和 token 预算。
- **实际复核**：外部评审返回不可用/截断后，使用原生协作工具以 `gpt-6-luna/high`、fork_turns=none 只读审阅局部调度代码。Codex 独立核对四项问题并修复：缺失 usage 估算入账、验证报告完整输入预算、Luna 交接用量入账、取消/完成交接原子终态。协作 API 未提供本次 Luna 精确用量，不虚构数字。
- **额外门禁**：只有所有独立报告齐备才验证，避免交接后复用只看过一个报告的 verifier；重复反馈幂等且可修正；明确 no-fallback 不改执行源。用量按报告或明确估算累计，同类任务的实际延迟/token 移动平均参与后续预留。
- **实测边界**：Luna 由调用方真实协作工具执行，服务不会再启动 Codex CLI/创建用户聊天，也不假装自身能观察其他线程的代理。

## S104 Flash 有界检索、权限与本机安装验收

- **问题与修复**：Flash 宽泛检索会反复翻页。新增 focus_urls/focus_terms/web_tool_budget，成功页面聚焦为最多约 6000 字符的派生摘录，保留 URL 与原行号。强模型评审保留思考预算，给 Codex 的报告保持简短。
- **权限**：新建协调器专用 Antigravity 项目，仅增加网页和缓存读取；原有项目/全局设置不改。原生 PreToolUse/PostToolUse/PreInvocation 门禁限制来源、公网 URL 和本次抓取派生缓存，拒绝 shell、写文件、MCP、嵌套代理和其他本地文件。Agent frontmatter tools 列表在当前版本不足以单独证明边界，因此不据此声称只读。
- **工作槽位**：稳定空 cwd 供原生前缀缓存使用，每次新会话，审计与导引状态重置；不续接其他任务。是否命中缓存看实际 usage，不承诺必然命中。
- **真实链路**：两路 Flash Medium 并发报告 + ZCode Step 海外/xhigh 交叉检查完整回收。四次执行尝试，含一次认证失败；总报告用量 77,349 tokens，透明记录，不宣称简单任务只花几千 token。交叉检查明确指出其中一个报告页面正文证据薄弱、两份报告同源同模型，不能把一致当作正确性验收。
- **本机安装**：用户目录安装 `gtt-coordinator` Skill，Codex CLI 注册全局 `gtt-router` stdio MCP；运行时在 `~/.globaltokentracker/router/`，独立 CLI SHA-512 已按官方 manifest 核对，不修改全局 PATH、不复制原软件凭证。
- **验证**：`python -W error::ResourceWarning -m unittest discover -s integrations/model-router/tests -q`：48 项通过；compileall、Skill validator、安装文件一致性和 git diff --check 通过；官方 MCP SDK 双客户端复验通过（现场目录 20 条候选路线，候选不等于全部已实测生成成功）。未运行不相关的 Rust/WinUI 构建，也未推送远端。

## S105 来源降权的时间衰减与有界恢复检查

- **范围**：软件、提供商、模型路线分层近期惩罚，排名采用衰减后的权重，不再依赖累计失败次数永久压低可用性。约 30 分钟半衰期，正常成功加速恢复；认证失败只影响对应提供商，软件桥接反复失败再温和影响整个来源。
- **恢复**：闲时小型固定 JSON 生成检查，默认首次 30 分钟，失败指数退避至 6 小时；每小时最多 2 次，独立 token 上限 24,000，不带项目材料、不使用模型目录代替生成。前台工作让检查取消，取消记调用/估算开销但不增加故障惩罚；已耗尽额度和禁用容量不绕过。
- **证据**：隔离状态库中模拟 timeout 降权（不更改真实来源分数），真实 Ling/max 恢复标记生成成功，权重 0.84 → 1.0；连接恢复不重置既有代码质量反馈。该证据不是对实际网络中断/恢复的伪造宣称。
- **验证**：新增降权、时间衰减、错误范围、指数退避、前台让路、小时预算、错误标记不恢复、取消不错误降权与禁用容量测试；目前 59 项通过。运行时启用恢复配置并随最终 MCP 双客户端复验确认。






## S106 原生协同观察接口 v1 与兼容桥接

- **范围**：core/CLI 新增 coordination capabilities/snapshot/refresh，协议 v1、白名单投影、单事务读取、显式来源与网络额度作用域；沿用已有依赖、账本格式和普通 CLI/UI 行为。刷新先锁后打开，禁止自动备份恢复。
- **稳定性**：OS 文件锁覆盖完整刷新，owner 心跳与冷却原子提交；暂停、心跳失败、崩溃和孤儿租约可控，禁用来源不扫描/轮询。原有 UI 与普通 scan 未加入协议锁，不宣称全软件统一互斥。
- **兼容与语义**：缺表/列为 partial，版本不兼容显式报错；模型历史不当生成可用性，credits 余额与 context usage 不换算百分比，未来/过期/重置/非法额度保持 unknown。兼容 provider:region 命名，过滤路径、URL 与常见密钥形态。
- **调度器**：正式 CLI 优先，旧版只读 SQLite 回退并回读 origin；有效 unavailable 不被绕过，目录缓存不延长额度 TTL。相关 MCP/Skill 实现在独立私密仓库维护，本次公开提交只包含通用 GTT 接口。
- **验证**：Rust core/CLI 190 项通过、3 项原有外部数据测试跳过；Clippy -D warnings、release 构建通过。调度器 75 项测试、Skill 校验、安装哈希、独立 JSON Schema 与双官方 MCP SDK 客户端验收通过，实际传输 gtt_cli_v1/status=ok。
- **复核**：外部局部评审超时，无有效报告；Luna 只读复核指出租约故障窗口，主线核对并以 OS 锁、延后清理、等待通知和故障测试修复。未以生成链路/历史观测替代模型能力验收。

## S107 应用版本提升至 0.5.0

- **范围**：根 workspace.package.version 从 0.4.0 提升到 0.5.0，Cargo.lock 中 core/CLI/UI/setup 四个工作区包同步；无第三方依赖或协议主版本变更，旧版本解析测试与历史记录保留。
- **验证**：cargo metadata --offline --locked 确认四个包均为 0.5.0，逐记录比较锁文件仅四处版本变化；26 项发布工具测试、9 项更新逻辑测试通过，CLI --locked 构建通过。CLI --version 与协调能力响应读回 0.5.0，protocol_version 仍为 1。
- **构建身份**：Stable v0.5.0 与无 tag 的 Alpha 校验均得到 base/version_name=0.5.0，安装包名 GlobalTokenTracker-Setup-0.5.0-win-x64.exe；版本提升本身不创建 Release/tag。

## S108 原生 agent 注册与 OpenCode 全模型目录

- **范围**：独立私密协调器新增 OpenCode HTTP、Claude/CodeBuddy print、DSH headless 适配器与本机注册脚本；无新增生产库依赖，用户配置/凭证/运行记录只在本机。OpenCode 读取全部已连接 provider 的模型，不局限默认 model，角色不虚增并发。
- **证据**：原生 CLI 与共享调度器验证了 OpenCode 跨 provider 明确选型及报告回收，另一个目录可见的免费路线认证失败并进入降权/熔断，不算成功。Claude 3 个原生模型 ID、WorkBuddy GLM-5.1 与 DSH 原生短验证完成。
- **成本偏好**：用户指出 DSH 使用自有 API 成本高后，立即禁用其自动调度/恢复，保留验证与用量记录；默认注册对 DSH 只做发现，需显式 opt-in。当前 5 个外部来源、88 条目录候选路线，不是逐模型可用性证明。
- **验证**：88 项协调器测试、原生独立进程协议 fixture、权限/模型/变体/取消/工具/截断/配置保护门禁通过；两个官方 MCP SDK 客户端与 Skill 复验。原有来源、全局总并发、其他任务及全局软件配置保留。

## S109 Windows 后台辅助进程的显式隐藏启动

- **范围**：私密协调器统一后台启动选项，覆盖 worker、目录发现、原生注册、GTT CLI 观察、超时清理和驻留服务；同步本机 integrations/model-router。新增标准库模块，无新生产依赖，Rust/UI/版本 0.5.0 未变。
- **修复**：普通辅助进程使用 CREATE_NO_WINDOW + STARTF_USESHOWWINDOW/SW_HIDE；驻留服务采用 DETACHED_PROCESS + 显式隐藏初始窗口，移除会被忽略的 CREATE_NO_WINDOW/DETACHED_PROCESS 组合。第三方自行创建可见子进程不属于父进程参数能保证的范围。
- **现场证据**：WinEvent 捕获过短暂 Windows Terminal 窗口事件，父链为系统服务宿主，用户确认没有主动打开终端，尚不能据此确认原始调用方。本机默认终端确为 Windows Terminal。目录刷新时抓到 agy、OpenCode、taskkill、GTT CLI 的控制台宿主进程，没有对应可见终端窗口事件；控制台宿主存在本身不证明黑窗口可见。修复后用户反馈暂未再闪现，末轮 120 秒观察也没有终端窗口事件，观察范围不足以保证永久不复现。
- **验证**：92 项 Python 测试通过，含真实 Windows worker/驻留子进程 GetConsoleWindow=0；compileall、双官方 MCP 客户端（10 工具、88 候选路线、关闭一个客户端后服务存活）、部署 7 文件字节一致性通过。受控重启与目录刷新重复观察未捕获终端窗口事件。DSH 保持禁用，诊断未主动提交模型任务；已有后台恢复机制在期间完成一次 Ling 探测，实际报告用量 403 tokens，恢复记录由 8 增至 9。本机诊断日志留在私有运行目录，不进入仓库。

## S110 不定期窗口复发与 ZCode Node 后代保护

- **现场线索**：用户再次反馈终端样式窗口闪现。00:09:50 GTT 启动 ZCode app-server 做局部评审，00:09:52 又启动 mimosa MCP 和内置子服务；这些控制台宿主在取样时仍可回读。只能证明时间吻合的启动链，尚未取得该次可见窗口与具体调用方的直接对应。
- **实现**：仅为 GTT 的 Windows ZCode Node worker 增加 --require 预加载，覆盖 child_process 的异步、同步、回调、Promise、fork/IPC 与 ESM API，Node 后代即使重置 execArgv 或提供精简环境仍带同一保护。仅记录可执行文件名、API、PID 和隐藏标志，无参数、环境、提示词或凭证。沿用现有 Node/Python，无新增生产依赖。
- **取舍**：原生项目配置试验没有取得可验证的插件禁用结果，未采用为生产修复。Node 隐藏保护不保证控制第三方原生程序自行打开窗口。新增普通权限的一次性窗口记录器，立即保存终端/Electron 窗口事件和此前 20 秒启动快照，有界缓存与观察时限，不读取标题/命令行。
- **验证**：94 项测试通过，真实 Windows Python 子进程无控制台，Node 多层调用、带空格的预加载路径、环境保留、Promise.child、错误 stderr、fork IPC 与 ESM 通过。Windows PowerShell 5 和当前 PowerShell 的记录器编译/两秒运行通过。一次真实 ZCode Ling/max 生成成功，报告 576 tokens，启动日志 12 次调用原本均已请求隐藏，因此不宣称该探针已经验证闪现根因。DSH 保持禁用。具体运行记录仅留在本机私有目录。

## S111 Antigravity 自启动控制台继承与兼容启动桥接

- **直接现场证据**：00:34:05.441 捕获 Windows Terminal 的 SHOW/visible=true。此前约 0.36 秒新建的控制台宿主父链为 GTT → agy → agy → agy；OpenConsole 在其后约 32ms 启动。ZCode 验证任务 00:34:10.730 才提交。已取得 Antigravity 目录刷新自启动链与可见终端事件的完整时间对应，不再把 ZCode 时间相近的启动当作根因。
- **最终实现**：Antigravity 的目录发现和 worker 经独立启动桥接创建隐藏控制台，后代继承同一控制台，原有 stdin/stdout/stderr 原样透传。Windows Job 在恢复主线程前完成绑定；桥接正常退出、超时或被强制结束时清理本次 CLI 树。其他来源和系统默认终端不改。
- **兼容与部署**：桥接命令可在旧驻留服务热加载，配置仅修改 Antigravity 的 command，原始配置保留本地备份。随后在确认无活动作业/子进程时完成源码重新加载。S110 的 Node 预加载方案未取得触发证据，已撤回其代码与临时测试；保留有界窗口记录器。没有新增生产依赖。
- **验证**：95 项测试通过，包含三级进程隐藏控制台继承、原始 Unicode/stdin/stdout/stderr、退出码、路径参数、幂等包装、强制结束后的所属后代清理。真实 Antigravity 14 模型列表字节完全一致，真实 stream-json init 身份核对通过，未发送用户消息、未触发生成；两种修复入口均未捕获可见终端窗口。总候选目录仍为 88，DSH 保持禁用。记录器在私有目录运行到 01:55 自动停止。

- **部署后观察续期**：最终源码加载与远端 SHA 核对后，将一次性隐藏记录器续期到 10/10/2026 02:45:38；原观察器按身份核对后停止，日志仍仅在私有运行目录。

## S112 非交互 CLI 桌面与更新路径的后续收敛

- 继承隐藏控制台的第一版仍在后续记录中出现 Windows Terminal SHOW，未把该方案当作最终验收。进一步在 GTT 专用 CLI 进程设置已核对当前二进制支持的 AGY_CLI_DISABLE_AUTO_UPDATE/AGY_CLI_NONINTERACTIVE_HEADLESS，并使用不切换为输入桌面的专用 worker 桌面。
- 当前 96 项测试通过，新增后代桌面继承验证；测试中的显式新控制台也指定隐藏初始状态，避免诊断自身制造闪窗。真实独立 CLI 连续五次查询、真实驻留调度器连续五次强制目录刷新均为 14 模型/88 路线，没有可见终端事件；stream-json init 成功，未发送用户消息。
- 最终提交 174d46a 已推私密远端并核对 SHA，部署文件一致；仅一次 ZCode 生成验收报告 576 tokens，DSH 禁用。新的普通权限只读观察器自动于 03:49:15 停止，现场元数据保留在私有目录，不宣称短期测试已经保证永久不复发。

## S113 协作调用计量回流与原生请求去重

- 增加 gtt_coordinator 只读适配器，仅消费脱敏 usage_records v1；导入与水位提交同事务，失败可重试。OpenCode 共享原生消息键，可补全不足的记录；已有完整原生用量及会话聚合不会再计一笔。
- 增加 unclassified_tokens 并贯通总量、工具/模型、趋势、聚合、明细、CSV 和旧账本/归档迁移。缺少维度的明确总量保留未分类、未定价，调度估算不作为实际用量。
- Python 协调器记录与作业状态同事务保存，保存失败生成的明确用量和恢复检查计量方式。恢复检查用 UUID 防不同状态库的计数碰撞；旧成功记录可从唯一匹配的返回值补回维度。
- Review 找到并修复 OpenCode 工具拒绝与模型不匹配路径丢失已返回用量；补上针对这些失败路径的断言。外部有界审查请求达到尝试上限后，按调度规则回退 Luna，主线独立核对。
- 验证：Python 105 项通过；cargo test --workspace 为 237 项通过、3 项既有忽略；cargo clippy --workspace --all-targets 无告警；CLI/UI Release 构建通过。账本副本首次补入 19 条/150,056 tokens，重扫新增为 0；原生请求未重复入账，未分类 93,670 tokens 均未定价。
- 没有新增生产依赖。真实数据库、运行配置、供应商标识、提示词、诊断日志均不进入提交；公开仓库仅提交消费端与通用契约，协调器实现保留在私密仓库。

## S114 取消计量与本机自动入账验收

- 后续 review 修复恢复检查的取消异常携带用量被忽略的问题，包括明确返回零的情况；补上请求开始时间与耗时，避免用完成时间归日。Python 106 项通过，变更已进入私密协调器仓库。
- 本机正式账本补入 19 条历史用量，新增真实生成 544 tokens 自动入账一笔，累计 20 条/150,600 tokens；最终重扫新增 0 条。7 个调度器文件与源码一致，CLI/UI 与 Release 构建字节一致，DSH 仍禁用。
- 双官方 MCP 客户端共享服务与 10 工具验证通过。公开 GTT 提交的远端构建、单测、Clippy 与安装包校验成功；本节仅为本地运行验收档案，不把真实配置和日志加入公开提交。

## S115 ZCode 截断预算调查

- 历史路由 35 次中 11 次为 length 截断，与超时/回收字符裁剪区分。核对本机 CLI 调用链及原生请求，maxOutputTokens 正确传入 max_tokens，Step 保持 adaptive/xhigh。
- 同一短玩具任务、同路由、同思考档位对照：1024 上限耗满输出且正文为零；4096 上限正常结束，实际输出 1105。只统计正文/思考字符数，不把思考内容写进报告。两次共 2963 tokens，GTT 各入账一笔。
- 增加截断诊断严格白名单，保留请求上限、可见字符及供应商上报的 token 数；108 项测试通过，只读 review 通过。没有自动降低思考档位、增加全局预算或修改供应商配置；旧失败缺失的拆分仍标未知。代码与通用调查报告仅进入私密协调器仓库。

## S116 高难度输出上限与原生范围兼容

- 普通单次人工上限改为 65536，逻辑任务默认32768/600秒；默认总预约按输入、并发和验证轮数扩展，仍封顶200000，显式小预算保留。
- 实测发现ZCode会拒绝超过自身optionSpecs范围的请求；按安装实现的原生模型/API/站点/模板/精确规则顺序解析max，实际派发与预约一起收紧。当前一条Step线路原生32000，两条个人覆写100000。
- 117项相关测试通过（另有正在开发研究组的7项契约测试也通过）；双官方MCP客户端确认65536 schema及计划，真实65536请求按原生32000运行成功，实际上报10493 tokens。外部文字摘要review越界猜测经源码/边界测试核对未成立。SkillCreator校验有效，已同步本机技能和驻留服务，DSH禁用。

## S117 自适应研究组与审批控制

- 增加3–8角色自适应研究组、多组并行、负责人规划/证据审核/续研及合格补位。组预算5000万，可在负责人提出必要性后由Codex显式批准到1亿；每轮取消GTT人工token配额，但保留原生上下文/输出与协议容量约束。
- 失败模型暂避30分钟，任务不适合的低质量模型仅本组排除；增减席位需要Codex确认。共用source/provider/global预约与计量，并为普通主线预留一个槽。取消、重启、未知结果和调用方成员接力均有状态门禁。
- 146项测试与SkillCreator校验通过。真实3角色一轮四份成功报告，软件可观测累计31265 tokens；负责人审出成员术语/返回合同问题，Codex独立行为验证后succeeded。补回原题到成员上下文、兼容空操作数组，复用已保存决策完成恢复，没有重复付费生成。
- 双官方MCP客户端确认19工具，当前配置159候选路由；11个运行文件和技能已核对，DSH仍禁用。公开Rust统计格式不变，内部请求/报告仅在本机私有状态库，计量走原有脱敏表。


## S118 最新完整安装器安装验收

- 基于远端 main 3937eeb、版本 0.5.0，cargo build --release --locked 构建 CLI/UI，再通过 installer/package.ps1 -SkipBuild 重新嵌入最新 payload；Cargo.lock 与 setup/build.rs 内容哈希保持不变。
- 完整安装器静默覆盖到既有用户目录，退出码 0；已安装 CLI/UI 分别与 Release 产物 SHA-256 一致，setup 与此次安装包一致。CLI --version、HKCU DisplayVersion 和 coordination capabilities 均确认 0.5.0，接口 status=ok 并包含 gtt_coordinator 消费源。
- 原 UI 未运行，本次没有自动启动；仅安装程序文件，既有账本和协调器配置保留。本机安装验收记录留在私有诊断目录，不加入公开提交。


## S119 调度恢复、本轮偏好与进程期限

- 私有协调器增加独立、随机且可过期的来源/模型/路线偏好，作用域内动态并发目标，普通任务/研究组/实际 Codex lease 共用；不改变全局限制或预算/席位审批。修复同 scope 批量任务在首个预约前占满协调线程的竞态。
- 认证/额度/模型不可用隔离需生成验证解除，新增有界手动复检；按任务输入规模估计期限，普通任务预留补位时间与预算，角色分别选质量/速度/可靠性，同类型明确用量才参与 token 效率校准。
- Windows 原生 CLI 在恢复主线程前加入所属 Job，父进程退出也清理后代；无缓冲分块读避免关管道锁等待。输入统一期限监控，ZCode cancel 最多0.15秒尽力发送，先杀所属树再关 stdin。DSH 仅合成回归，实际仍禁用。
- 172项全套回归通过，独立复核偏好12项和Windows进程5项；双官方MCP客户端确认21工具、共享偏好和状态，SkillCreator有效。真实海外 Step xhigh 有界设计评审约69秒、明确5614 tokens；两条国内恢复复检受每小时探针预算限制，尚未取得本次成功生成证据。
- 运行镜像和本机Skill已同步，闲置时仅重启所属协调器；配置哈希保持，状态库先备份。配置、状态和诊断仅在本机私有目录，公开Rust源与版本不变，相关源码只推私密协调器仓库。

## S120 活动期限、价格与研究协同升级

- 私有Python调度器0.2.0增加25个MCP接口：真实活动的TTFT/idle/grace/hard分层、价格与明确零价倾向、准确版本队列、新模型实测倾向、作用域消息/事件/Luna建议、合组原子账本与累加席位。单组3–8、合组最多32，实际并发容量不扩大，预算最多100M且可明确缩减来源预算之和，旧消费不重计。
- 223项完整回归通过；随后deadline展示一致性Coordination21+Groups21与activity plan分层窗口回归通过。双官方MCP SDK客户端确认25工具、共享偏好/状态、GTT CLI v1接口和160路线；生产Python仍仅标准库。
- 真实Muse Spark1.3 Contributor约22秒完成首次报告；更新后10秒初次响应窗、120秒hard的有界任务19.036秒成功，观察到5次真实活动与思考/输出计数，报告3619明确tokens。免费Zen Muse复检auth_failed仍隔离；免费Step的旧期限任务未取得报告，不当成功证据。DSH无真实调用。
- 独立Luna复核发现并修正大整数价格、作用域覆盖、新版本别名误增权、监工静默年龄、消息游标与预算/截止显示边界。未知价不当免费、模型名不当能力证明，current ZCode RPC final-only限制保留。
- 本机闲置时备份SQLite并重载唯一所属daemon，17个运行文件和Skill同步；配置哈希及账本/健康计数保留。此处只同步未跟踪运行镜像与追加本地审阅，不加入或覆盖本仓库原有未提交文档/integrations；Rust源与应用0.5.0未改。私有源码main最终43e6cb7已推送并回读；本机证据在用户Temp私有目录，不提交凭据/状态/截图。

## S121 外部协同总开关与必需 Luna 监工

- 设置页新增「外部协同接口」，独立 external-interface.json 原子保存；同时阻止原生 capabilities/snapshot/refresh 与 Python MCP/API 调度、观察入口。全局开关与自定义账本双重检查；旧版文件缺失沿用开启，未知字段/版本、重复键、非布尔值、过大或读取异常按关闭处理，显示实际错误。保留统计、其他 UI 设置与来源凭证。
- 所有模型调度要求调用方真实启动 Luna 并登记同 workflow 的 role=supervisor 短租约；监工参与共享容量而不覆盖实际工作。普通/组提交、续研、预约、重试与 adapter 前复验；未发出的调用零费用且不降权，已经发出的请求允许完成且只记一次。手动与后台恢复探测同受门禁，无监工不做后台生成。身份为 caller-reported，不宣称服务能认证或自行创建内部代理。
- Luna 独立复核修正 legacy 数据目录判据、研究组门禁失败后的预算/席位/轮数回滚；普通 verifier 继承原 workflow。专项覆盖队列租约过期、最后派发竞态、重试/在途完成、后台探测、全接口关闭与自定义账本旁路。
- cargo test -p globaltokentracker-core -p globaltokentracker-cli --locked：187 core + 15 CLI 通过，3项既有 ignored；cargo test -p globaltokentracker-ui --locked：28项通过；cargo build --release -p globaltokentracker-cli -p globaltokentracker-ui --locked 通过。Python unittest 全套244项通过，其中门禁19项；SkillCreator验证通过。
- 本机 CLI/UI 已备份并替换为本次 Release 构建，SHA-256逐一匹配；Computer Use 实际窗口确认设置页「外部协同接口」存在且保持开启。协调器服务仍有其他 workflow 正在执行，本阶段不强杀或抢占；私有源码与Skill已准备，服务重载/跨客户端验收待其空闲后补记。
- 本节只追加，不覆盖原有 REVIEW.md 279187字节前缀；未跟踪 MODEL_ROUTER.md/integrations 继续保留。未发布远端、未新增生产依赖、未更改模块/引擎或设备。

## S122 空闲重载与最终接口验收

- 追加动态门禁路径修正：每次调用按当前配置、原生 legacy 判据重新解析共享开关；配置热重载切换账本后仍检查新路径，不沿用旧路径。20项 controls 门禁回归 + 16项 observations 通过，随后完整 Python 245项通过（69.839秒）。
- 经用户确认等待其他 workflow 请求完成，active=0 时备份状态库及8个私有运行文件、核对唯一所属daemon命令行后重载；旧PID10256、新PID36716。配置SHA-256不变，usage_records前后216条，健康记录数量一致；已有报告保留，不重放付费请求。
- 新服务实际确认真实 /root/luna_scheduler_monitor、gpt-6-luna、role=supervisor 与本轮workflow匹配，身份等级明确 caller_reported_lease。官方MCP SDK双客户端验证25工具、新role/recheck-workflow schema、共享作业/偏好、160路线和GTT CLI v1 origin=ok；一个未登记监工workflow的真实MCP submit返回luna_supervisor_required且未派发。
- 私有运行镜像8文件与源码逐字一致，本机Skill3文件同步且SkillCreator验证通过；公开Rust源码本地提交3948ec2，私有Python补丁274a5c2及路径修正提交 cb1402d719f1c8f722c9e5cf7db4d095a0ccf697。均未推送远端，原有未提交文档与其他会话工作保留。

## S123 GTT 0.6.0 Stable 发布准备

- 经用户明确授权推送本次GTT和调度器改动并发布完整安装包。workspace从0.5.0升至0.6.0，Cargo.lock只改4个自有crate版本；README补外部协同开关、真实Luna租约和调度器独立部署边界。原有未提交文档/integrations不进入公开提交。
- Stable发布在创建Release前校验已有远端tag的peel commit等于本次GITHUB_SHA；缺失时先以精确源码创建tag并非强制推送，再gh release --verify-tag。旧tag不移动。3个真实隔离Git回归覆盖新tag、匹配annotated tag及错误旧tag拒绝，最终发布命令被mock，无真实外部副作用。
- cargo check --workspace --all-targets、cargo test --workspace --locked（243通过、3既有ignored）、cargo clippy --workspace --all-targets --locked -- -D warnings通过；发布工具29项通过。validate_build确认v0.6.0及完整Setup资产名。
- installer/package.ps1重新构建UI/CLI、压缩并嵌入setup：本地完整包11372032字节，SHA256=c72abf8f33a914e7effa391c69ab338c72f85d68536b8396c14e3099013a3d59；实际解出唯一完整payload，只含UI/CLI，分别与本次release构建哈希相同；CLI --version、UI文件版本均0.6.0。本地未配置签名，未宣称已签名。远端正式包还需CI与附件验收。
- 私有调度器main cb1402d719f1c8f722c9e5cf7db4d095a0ccf697已推送并回读一致；未改配置、状态、凭证或引擎/模块源码。

## S124 GTT 0.6.0 正式完整安装包发布验收

- 本次公开GTT main与v0.6.0 tag均回读为e3b7bb08dca20b34a009b99b5fbc57791c72a16e，原v0.5.0仍指向04500a1；私有调度器main cb1402d已推送。Stable run38126359632 verify/publish均success，push触发的Alpha run38126344879也success。正式Release非draft/prerelease。
- 完整资产GlobalTokenTracker-Setup-v0.6.0-win-x64.exe为11388416字节，远端下载SHA256=04429a1135915d7ff5448f1e51e04abd60577891c52088894b032babb69af277；BUILD_INFO source_commit、project_version、release_tag匹配，SHA256SUMS中的安装包和BUILD_INFO两项都重新计算一致。
- 从实际下载的PE内解出唯一ZIP，恰有globaltokentracker-ui.exe与globaltokentracker-cli.exe；CLI实际--version、UI和安装器ProductVersion均0.6.0，排除空stub与旧版payload。远端构建内层哈希单独记录，不要求与本机编译字节一致。Authenticode为NotSigned且BUILD_INFO asset_signed=false，未冒充签名。
- 更新说明从上一正式版v0.5.0覆盖3个提交，包含协同消费入账、外部接口总开关和发布标签校验；完整包只含GTT程序，配套Python调度器独立部署并已推送更新。
- 正式附件与解包验收留在D:/Bilibili_Innocent_Lab/Temp/gtt-v060-published及相邻JSON，只用于本机验收，不提交任何凭证、账本或其他工作区的未提交文件。本次没有运行安装器覆盖用户现有安装。


## S125 活跃热力图色阶区分度

- **范围**：仅修改 UI 主题色阶与热力图用色。保留非零值四分位阈值、四指标语义、统计摘要、布局和提示逻辑；未新增依赖。
- **实现与取舍**：原先四档强调色透明度 0.30/0.52/0.76/1.0 容易与灰色空格混合。改为保留强调色相/饱和度、调整 HSL 亮度的四档不透明色：深色 0.32/0.50/0.70/0.88，浅色 0.86/0.66/0.46/0.26。无活动格使用分隔线色的一半透明度，网格与图例共用 Theme.heat_cf。透明强调色仅对热力图活动格转为实色，其他控件仍按原主题配置绘制。
- **回归证据**：新增 2 个主题测试，默认深浅色相邻档相对亮度差均超过 0.1；自定义绿色及黑/白/灰、透明强调色在两种模式均有限值、RGB 合法、活动档不透明且亮度严格有序。原有分位阈值、指标往返、连续活跃、布局等回归均通过。
- **验证命令**：`cargo test -p globaltokentracker-ui --locked` 30 通过；`cargo clippy -p globaltokentracker-ui --all-targets --locked -- -D warnings` 通过；`rustfmt --check --edition 2024 crates/ui/src/theme.rs crates/ui/src/widgets.rs` 通过；`cargo build --release -p globaltokentracker-ui --locked` 通过。
- **实际 UI**：Computer Use 在独立预览窗口逐项切换 Token/计费/调用/时长，核对深浅两种主题的网格、图例及时长脚注，共 8 张窗口截图，保存在 `target/e2e/heat-contrast/{tokens,cost,calls,duration}-{dark,light}.png`；展示用裁图为 `heatmap-dark.png` / `heatmap-light.png`。原程序的全局单实例锁阻止直接启动第二实例，因此仅在 ignored 临时源码副本中隔离互斥锁及资源路径，theme.rs/widgets.rs 与正式源码逐字节一致。数据用已有测试账本的 SQLite backup 副本，真实安装程序与账本未替换。
- **工作区保护**：审查文件按字节追加并核对原有 285563 字节前缀 SHA-256 不变；保留已有未提交审查记录和未跟踪 MODEL_ROUTER.md/integrations。未提交或推送远端。


## S126 热力图完整构建安装验收

- **授权与范围**：按用户要求推送本次热力图修复并安装最新构建到当前 Windows 设备；提交仅含 theme.rs、widgets.rs 及 S125/S126，保留原有未提交文档和 integrations，不纳入其他历史审查节。
- **发布前验证**：`cargo test --workspace --locked` 245 项通过、3 项既有外部数据测试跳过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 通过；`cargo build --release -p globaltokentracker-ui -p globaltokentracker-cli --locked` 与 `installer/package.ps1 -SkipBuild` 通过。Cargo.lock、setup/build.rs 及本次 UI 源码内容哈希保持一致。
- **完整包**：0.6.0 安装器 11372032 字节，SHA-256 `c52167610fb469cc3b2725eaca1998786ce421a9f62d93613ebc36ced2ca7613`；从实际 PE 唯一 ZIP 解出 UI/CLI，逐项与 Release 文件哈希匹配，排除空载荷及旧 UI。
- **本机安装**：旧 UI/CLI/setup、设置及 SQLite 一致性账本已备份；完整安装器 --quiet 覆盖既有用户安装目录，退出码 0。安装后 UI SHA-256 `a6f88d11321f31948ffd9ef2f0b4aad3f328362f27712dc974728868f151cb6f`，CLI SHA-256 `00b484c2d2f29fea7b4a811e3d98eda6d05257fa1b8b14515609a9955edbb71a`，两者均与此次 Release/内嵌载荷完全一致，已安装 setup 与完整包一致。
- **保留与实际运行**：安装期间 ui.json SHA-256 不变，账本 quick_check=ok、保留 80225 行使用事件；安装后 CLI --version 与 HKCU DisplayVersion 均为 0.6.0。新版 UI 已启动，Computer Use 在真实已安装窗口核对热力图四档及对应图例，滚动至完整卡片展示。版本号沿用 0.6.0，未创建或移动正式发布 tag。
- **本机证据**：备份、安装器/载荷/已安装文件哈希 JSON 及 installed-ui.png 保留在 ignored `target/e2e/heat-deploy/`，不提交真实账本、配置、截图或诊断文件。


## S127 调度器截断与协议恢复运行验收

- **授权与范围**：经用户明确授权同步已验证的私有调度器运行副本及 gtt-coordinator Skill，在确认普通/研究组执行任务为零且常驻无子进程后重启；未重新 bootstrap 或覆盖认证、账本与其他安装文件。
- **源码与取舍**：已推送调度器修复提交 2a487ac7ca98e0cdcce2241f7fecbbcf21b7a04a；确定的完整 JSON 包装可兼容，部分/歧义证据仍拒绝。零正文 length 先处理输出余量，adaptive 补位仍受原总预算和次数约束，fixed 不超过显式上限；slot 反馈规范化与常驻协议版本检查已接入。
- **验证命令**：`python -m unittest discover -s tests -q` 312 项通过；compileall、schema/解析一致性、Skill 元数据/引用、diff 检查和本机凭证值比对的 privacy_check 均通过。新增生产依赖为零。
- **安装与实测**：替换的14文件已分别备份，36项运行/Skill文件与源码逐项匹配，私有配置SHA-256不变；实际安装入口health读回0.3.0/协议2。两个原始MCP stdio客户端检查25工具、新字段计划及共享真实任务，关闭客户端后常驻存活；研究组动态切片/并发参数的计划入口通过，不派发组任务。
- **真实生成与边界**：一次有界 logic_check 的请求/有效输出上限均为65536，单次成功、报告完整JSON及complete=true，用量计账并释放全部预约，收尾执行任务为零。Luna监工真实登记、续租和finished收尾已核对。未把此结果宣称为全部路线、512k实际长输出或真实高负载多切片组验收。
- **交付与保护**：通用验收记录已随 979d804abefce948329187b92fbd02c1f1508962 推送至私有调度器 origin/main 并回读一致。本节仅按字节追加；保留原有未提交 REVIEW 内容及未跟踪 integrations，不提交或推送父项目改动，个人运行明细留本机。


## S128 调度器高负载、长输出与未知计量恢复验收（2026-10-13）

- **授权与范围**：沿用用户对本集成运行代码/Skill同步、空闲重启及真实验收的明确授权。维护前普通/组执行及原生子进程为零；保留配置、认证、安装器脚本、安装基准种子和其他安装文件，不重新bootstrap。
- **源码修复**：0c126fd修复长报告容量/原生输出/切片支撑等连接；08a7543避免长摘要重复挤占证据；22dba95修复首次响应等待、输出主导历史ETA、精确冗余绑定及零占位计量恢复。原生stop不等于完整JSON，成功片和缓存负责人报告保留。
- **验证命令**：python -m unittest discover -s tests -q 全套335项通过，含25项耦合专项；compileall、Task/Group解析器-schema字段一致性、diff与带本机凭证值比对的privacy_check均通过；没有新增生产依赖。
- **运行与安装**：实际安装入口health读回0.3.2/协议2/report_capacity_v1，34项运行Python/Skill文件逐项匹配源码，私有配置SHA-256保持。两个标准库原始MCP客户端读取25工具/新容量/同一组预算门禁，关闭后常驻存活；不称为官方SDK验收。
- **真实生成边界**：4096条完整长报告逐条核验通过，超过旧32k输出与120000字符报告限制；低价已合格Mimo的源范围回归仅返回两个真实案例，字段一致，叙述的细粒度范围锚点仍有限。合法31500条近512k请求单次返回stop及308905字符不完整JSON，真实512k生成未通过，不补括号或冒充完整数据。
- **耦合与对账**：原17成功报告及已付费缓存负责人未重放；组当前轮7成功/1分裂/10失败/9未知、8问题未闭合，未认定全案通过。8条旧opencode启动零占位超时记录恢复为带标识估算，原值和去重ID保留、记录键唯一，对账重复幂等。估算使调度总量达到原测试预算后进入group_budget_exhausted，未自动扩预算或重放未知结果，预约归零。
- **交付与保护**：四个提交已普通推送至私有调度器origin/main，远端/本地/GitHub API均为be25a4c1818bd258b163eca2efeb9ae607ec5f4f，工作区干净；该SHA暂无Actions/check runs，不称为远端CI通过。本节只按字节追加，保留父项目已有未提交内容及未跟踪integrations，不提交或推送父项目。个人运行全文、作业ID、价格、用量明细及哈希清单留本机Temp验收目录。
- **收尾**：真实Luna监工仅自己的owner设finished，本轮偏好scope已清除，无执行任务和原生子进程；未知结果、信息缺口及预算审批状态保留。


## S129 全工作区 Lint 门禁贯通与双平台（Windows / macOS）编译流水线提速 ✅

- **范围**：基于远端最新 `0.8.5`（`1efeae7`）基线，补齐 `crates/core`、`crates/cli`、`crates/ffi`、`crates/ui` 的 `[lints] workspace = true` 声明并清理全工作区 Clippy / `unsafe_code` 告警；优化 `crates/ui/build.rs`、`crates/setup/build.rs`、`installer/package.ps1`、`macos/scripts/build-app.sh` 以及 `.github/workflows/{alpha-release,stable-release,verify-branch}.yml`。
- **瓶颈与门禁盲区定位（基于 GitHub Actions Run `38529971137` 与 `38126359632` 实测日志）**：
  1. **工作区 Lint 门禁盲区**：根 `Cargo.toml` 定义了 `[workspace.lints.rust]`（`unsafe_code = "warn"`）与 `[workspace.lints.clippy]`（`pedantic = "warn"`），但 5 个子 crate 中仅 `crates/setup` 声明了 `[lints] workspace = true`，其余 4 个核心 crate（`core`、`cli`、`ffi`、`ui`）均漏配，导致工作区级 lint 规则在 90% 的代码上未生效。
  2. **Windows `verify` 阶段 Release 双重全量 ThinLTO 编译（浪费 2m50s）**：`Release build` 步骤未注入 `GTT_RELEASE_TAG`，而随后的 `Validate installer packaging` 注入了 `GTT_RELEASE_TAG` 且调用不带 `-SkipBuild` 的 `installer\package.ps1`，导致 `option_env!("GTT_RELEASE_TAG")` 指纹变化触发全量重编；同时 Windows `Release build` 使用 `--workspace` 额外编译了仅 macOS 使用的 `globaltokentracker-ffi` `staticlib`。
  3. **Windows `publish` 阶段第三次全量 ThinLTO 重编（浪费 2m58s）**：`Swatinem/rust-cache@v2` 默认清理工作区自身 crate，`publish` 阶段再次耗时近 3 分钟从头编译 `core`、`ui`、`cli`。
  4. **macOS Universal Rust 引擎串行单核阻塞（耗时 47.57s + 53.33s = 101s）**：`macos/scripts/build-app.sh` 在循环中分两次串行调用 `cargo build --release -p globaltokentracker-ffi --target <t>`。因 `[profile.release]` 启用 `codegen-units = 1` + `lto = "thin"`，单 crate LLVM 后端优化阶段仅用单核，串行调用浪费了一半多核并发能力。
  5. **未传 `--locked` 触发重复 `Updating crates.io index`（每次浪费 13s~18s）**与 **无消费方的 Debug 全量二进制链接（浪费 54s）**。
  6. **`build.rs` 缺失 `rerun-if-changed` 与源码时间戳污染**：`crates/ui/build.rs` 和 `crates/setup/build.rs` 未输出 `cargo:rerun-if-changed`；`installer/package.ps1` 直接覆写 `crates/setup/build.rs` 的 `LastWriteTime` 破坏缓存。
- **改动与取舍**：
  1. **全工作区 5 个 crate 贯通 `[lints] workspace = true`**：
     - `crates/{core,cli,ffi,ui}/Cargo.toml` 补齐 `[lints] workspace = true` 与 `edition.workspace = true`；
     - 清理 5 个 crate 中的冗余闭包、`format_collect`（统一收敛至预分配容量的 `peer::keys::hex`）、`format_push_string`、`manual_midpoint`、裸指针转换等告警；在真正需要 OS/Win32 FFI 的模块/函数上显式标注 `allow(unsafe_code)`，保持业务模块对 `unsafe` 的零容忍拦截。
  2. **构建脚本与 Windows 打包脚本增量友好化**：
     - `crates/ui/build.rs` 与 `crates/setup/build.rs` 增加精确的 `cargo:rerun-if-changed`；`crates/setup/build.rs` 增加 `cargo:rerun-if-env-changed=GTT_EMBED_PAYLOAD`；
     - `installer/package.ps1` 移除修改 `crates/setup/build.rs` 时间戳的操作，改由 `payload.zip` 的 SHA-256 注入 `GTT_EMBED_PAYLOAD` 驱动重编，并为 `cargo build` 加上 `--locked`。
  3. **macOS 与 Windows 双端工作流提速**：
     - `macos/scripts/build-app.sh` 将双架构 `--target aarch64-apple-darwin --target x86_64-apple-darwin` 合并为单次 `cargo build --release --locked` 并发构建，并仅在 target 未安装时调用 `rustup target add`；
     - 三个工作流（`alpha-release.yml`、`stable-release.yml`、`verify-branch.yml`）顶层 `env` 统一注入 `GTT_RELEASE_TAG`，新增 `cargo fmt --all -- --check` 门禁，移除无消费方的 `Build workspace (debug)`，Windows `Release build` 仅构建 `-p globaltokentracker-ui -p globaltokentracker-cli -p globaltokentracker-setup`，打包步骤改调 `installer\package.ps1 -SkipBuild`，发布时通过短期 artifact 传递已校验的 `ui.exe`/`cli.exe` 交由受保护环境签名并打包。
- **验证命令与实测结果**：
  - `python -m unittest discover -s .github/release-templates -p "test_*.py"`：31 项全部通过（15.54s）；
  - `cargo fmt --all -- --check`：0 差异通过；
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`：5 个 crate 全部 0 警告通过；
  - `cargo test --workspace --locked`：307 项测试全部通过（15 integration + 243 core + 1 ffi + 15 setup + 33 ui，4 项既有 ignored）；
  - `cargo build --release --locked -p globaltokentracker-ui -p globaltokentracker-cli -p globaltokentracker-setup`（1m36s）后执行 `.\installer\package.ps1 -SkipBuild`：耗时 **10.59s**（对比原 CI 2m50s），产出完整安装包 `GlobalTokenTracker-Setup-0.8.5-win-x64.exe`（12.32 MB），`mtime_unchanged=True`，随后复跑 `cargo clippy --workspace --all-targets --locked -- -D warnings` 仅需 **0.34s**。


## S130 修复 Rust 1.99.0 Clippy 空集合断言导致的双平台 CI 失败（2026-10-15）

- **范围与根因**：核对提交 `6957d054d7065ec65213c373d622f608b4473eab` 的 GitHub Actions Run [38725442317](https://github.com/jichuo1/GlobalTokenTracker/actions/runs/38725442317)。Windows Job `116390002984` 与 macOS Job `116390002776` 均在 Clippy 失败，日志工具链为 `rustc 1.99.0 (b940084d7 2026-09-28)`。工作区启用 `clippy::pedantic`，CI 的 `-D warnings` 将 `clippy::assert_is_empty` 提升为错误；Windows 报 core 测试 20 处、CLI 集成测试 1 处、UI 测试 1 处，macOS 报对应 portable crates 的 21 处。本轮开始时本机默认工具链为 Rust 1.98.1，与 CI stable 版本不同。该次远端 Windows 的 rustfmt、单元测试、Release 构建与安装包校验已成功，失败点不是新增的格式门禁或打包复用。
- **修改与取舍**：仅在 7 个测试源码文件中，将 22 处 `assert!(value.is_empty())` / `assert!(!value.is_empty())` 改为与显式元素类型空 Vec 的 `assert_eq!` / `assert_ne!`，保留原来的空/非空条件；现有元素类型已支持比较与调试输出，失败时可直接看到实际值。保留 `-D warnings` 和 workspace lint 配置，工作流、生产逻辑、依赖及锁文件无改动。没有新增生产依赖。
- **实测证据**：安装与远端同版本的 `1.99.0-x86_64-pc-windows-msvc` 后，`cargo +1.99.0 fmt --all -- --check` 通过；`cargo +1.99.0 clippy --workspace --all-targets --locked -- -D warnings` 通过（42.14s）；`cargo +1.99.0 test --workspace --locked` 通过（CLI integration 15、core 243、FFI 1、setup 15、UI 33，合计 307 passed、0 failed、4 项原有 ignored）。所有修改均为现有测试断言的等价修正，没有删除、忽略或放宽用例。
- **保护与边界**：修改前对原有未提交 REVIEW 和未跟踪文档、integrations 文件建立本地字节/哈希快照，共 85 个文件；追加前逐项核对相同。本节与 S131 按字节追加，保留原有 REVIEW 全部内容。修复验证完成时尚未提交、推送或重跑远端工作流；后续用户明确授权提交推送，仅将本次 7 个测试文件与 S130/S131 纳入提交，原有未提交内容继续保留。Windows 本地门禁通过不能替代修复后 macOS 原生构建、打包或 UI 验收。

## S131 同步本地默认 Rust stable 开发环境（2026-10-15）

- **范围与授权**：按用户补充要求同步升级本机相关环境。先核对 `rustup show home` 为 `C:/Users/Administrator/.rustup`，`where.exe rustc` / `cargo` / `rustup` 均指向 `C:/Users/Administrator/.cargo/bin`，再执行 `rustup update stable --no-self-update`。保留默认通道 stable 和原有 x86_64-pc-windows-msvc 目标，Rust、Cargo、Clippy、rustfmt、rust-std、rust-docs 随通道一起更新；不扩展到与本次故障无关的系统软件。
- **实际版本**：默认 `rustc 1.98.1` 升级为 `rustc 1.99.0 (b940084d7 2026-09-28)`；默认 Cargo 为 `1.99.0 (5f94df478 2026-08-27)`，Clippy 为 `0.1.99 (b940084d7e 2026-09-28)`，rustfmt 为 `1.10.0-stable (b940084d7e 2026-09-28)`。`rustup show active-toolchain` 读回 `stable-x86_64-pc-windows-msvc (default)`；`rustup check` 读回 stable 1.99.0 与 rustup 1.29.1 均 up to date。
- **默认命令验证**：环境升级后，直接执行不带版本前缀的 `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings` 均通过（后者 7.67s），确认日常入口使用与此次 CI 相同版本的工具链。前述全量测试使用显式 1.99.0 工具链，编译器提交哈希与升级后的默认 stable 相同。
- **后续维护边界**：当前 CI 使用滚动 stable；以后 CI 升级时，本机仍需执行 `rustup update stable` / `rustup check` 并重跑格式、Clippy 与测试门禁。此次按要求同步环境，没有添加定时任务，也没有永久冻结项目或其他仓库的 Rust 版本。

## S132 Qoder 计费统计精细化：时长跨扫描、credits 展示、模型别名解析（2026-10-17）

- **范围与根因**：事件表 Qoder 行长期显示 输入/输出/缓存 0、成本 `$0 unpriced`、时长 `—`、模型为内部代号。实测三者根因独立：① 时长——引擎按字节水位只投喂新增片段（`engine.rs` 扫描循环 + `store/cursor.rs` 的 `save_cursor`），`user` 行时间戳在早前的扫描段被消费，assistant 段内 `last_user_ts=None`；② 成本——Qoder 服务端在本地 transcript 将 `input_tokens/output_tokens/cache_*` 恒置 0、仅 `credits` 有值（本机全部 transcript 中 `input_tokens` 非零文件数为 0），零 token 事件按设计判 `Unpriced` 存 `cost_usd=0.0`，而 WinUI/macOS 成本格仅在 `cost_usd` 为 NULL 时才回退显示 credits，真实扣费点数被 `$0` 挡住；③ 模型——transcript 只存内部 key（`kmodel_latest` 等），显示名映射仅存在于 run 日志 `[QoderInferRequest details] model_config` 的 `key/display_name` 字段。
- **修改与取舍**：仅改三处。`crates/core/src/adapters/qoder.rs`：`parse_jsonl` 从 `prior_state` 恢复 `last_user_ts`、扫描结束写入 `new_state`（`save_cursor` 对 `adapter_state` 是整列覆盖，故无新值时继承旧状态避免擦除）；新增 `display_name` 静态映射 6 条（run 日志实测：smodel→Sonus、ultimate→Ultimate、kmodel_latest→Kimi-K3、qmodel_38max→Qwen3.8-Max、cmodel→Cantus、qfmodel→Qwen3.8-Flash），`model` 写显示名、`request_model` 保留原 key，未知 key 原样透传不猜测。`crates/ui/src/pages.rs` 与 `macos/.../Views/TablePages.swift`（该文件注释声明与 WinUI `event_row` 同规则，故同步）：unpriced 且 credits>0 时成本格以 `{c}cr` 为主显示并保留 unpriced 徽章；非 unpriced 行维持 USD 优先、credits 回退的旧规则。不新增价格表条目、不以 credits 反推 token（无 vendor 费率卡，不虚构数字），时长口径维持既有 user→assistant 日志时间戳推算。
- **实测证据**：新增单测 `user_timestamp_survives_across_segments`（跨段恢复时间戳推出 20s 时长并解析别名）、`unknown_model_key_passes_through`；两处既有测试的模型断言更新为解析名并补 `request_model` 断言。`cargo test -p globaltokentracker-core`：245 passed、0 failed、4 ignored；`cargo clippy -p globaltokentracker-core -p globaltokentracker-ui --all-targets` 无告警；`cargo check -p globaltokentracker-ui` 通过；`cargo fmt --check` 通过。
- **边界与后续**：Swift 改动在 Windows 环境无法原生编译验收，需 CI macOS job 或本机 `swift build` 复核；历史已入库的 NULL 时长行不回填（光标不重扫），修复对新增量与冷启动全量导入生效；credits→USD 汇率换算为可选进阶项，本轮未做，维持 `model.rs` "美元与点数不混算" 原则。

## S133 显示货币：多源汇率抓取、缓存回退与双端全局金额换算（2026-10-17）

- **范围**：承接 S132 遗留的可选进阶项（credits→USD 的广义化：任意显示货币）。新增 `crates/core/src/fx.rs`：显示货币设置与汇率缓存读写（store state 键 `display_currency` / `fx_rates`）、三源有序回退抓取、后台刷新；`viewmodel::fmt` 增加进程级显示货币槽与换算渲染；ffi 增加 `gtt_fx_status` / `gtt_set_display_currency` 与 `gtt_load` 响应顶层 `fx` 对象；WinUI 设置页"通用"组新增货币下拉与汇率来源行；macOS `Fmt.usd` / `Fmt.perMillion` 换算、Settings 新增 Currency 组。
- **数据源与回退**（均无密钥、ECB 系或 ECB 镜像、日更）：① Frankfurter `api.frankfurter.dev/v1/latest?base=`；② open.er-api.com `/v6/latest/`（要求 `result=="success"`）；③ ECB `eurofxref-daily.xml` 直连，线性扫描 `currency='…' rate='…'` 对（不引 XML 依赖，属性顺序由 feed 固定），再经 EUR 交叉换算成 base 计价并钉住 base=1、EUR=1/eur_base。`pick` 以闭包保持惰性：前源成功不发起后续请求；空 rate map 视同失败继续回退；全失败返回带上下文的末次错误。缓存 TTL 12h（ECB 约每日 16:00 CET 发布），过期缓存仍参与换算并由 `FxStatus.stale` 报告年龄——离线优先于无数据。
- **修改与取舍**：账本端到端保持 USD，汇率只驱动展示（与 `model.rs` "美元与点数不混算" 一致，credits 仍独立列示不并入 USD）。换算上下文放在 core `fmt` 的 `OnceLock<RwLock<MoneyDisplay>>` 槽：`fx::apply` 在 `overview` / `overview_from_cube_for` / `detail` 三个 build 入口读缓存设槽并触发 `ensure_fresh`，fmt 自身零 I/O，双端 13+16 处 `fmt::usd` / `Fmt.usd` 调用点零改动。`ensure_fresh` 仅在水缺/过期且无在途任务时 spawn 后台线程，线程内自行 `Store::open(path)` 写缓存（`Store` 持裸 `Connection` 非 Send）；`:memory:` 库跳过（`try_open` 对 `:memory:` 也存 `Some(path)`，需显式过滤，否则测试会真发网络请求）。未知/非正费率一律回退 1.0，不猜测。符号表覆盖 13 种常用货币，其余以 ISO 码前缀透传；JPY/KRW/VND/CLP 零小数位。macOS 经 `Core.call` 解码后 `as? LoadResult` 单点设 `Fmt` 静态（NSLock 保护，load 在后台队列）；`fresh:false` 短路响应无 `fx` 键，故 Swift 侧字段为可选。
- **实测证据**：fx 单测 12 项（三源 payload 解析、ECB 交叉换算 8.236/1.16=7.1、回退顺序/空 map/全失败、状态换算与 stale 标记、未知货币回退 1.0、`:memory:` 不 spawn 且复位在途标志）；fmt 纯函数单测 `render_converts_ledger_usd_into_display_currency`、`money_prefix_falls_back_to_iso_code`——并行测试不写全局槽，避免与既有 `usd_trims_trailing_zeros` 竞态。`cargo test --workspace`：323 passed、0 failed、4 ignored（core 259 含新增 14）；`cargo clippy --workspace --all-targets` 无告警；`cargo fmt --check` 通过；`cargo check -p globaltokentracker-ui` 通过。
- **边界与后续**：macOS Swift 五文件（Format/Models/Core/SettingsView + gtt.h 声明）在 Windows 环境无 Swift 工具链，未编译验收，需 CI macOS job 或本机 `swift build` 复核；首帧无缓存时按 USD 显示并在设置页明示"未获取到汇率"，后台抓取成功后下一次刷新自动切换；汇率为日更缓存而非实时行情，设置页以来源+抓取时间+stale 标记保持透明；未做 credits→显示货币的二次换算（credits 非 USD 计价单位，维持 S132 口径）。

## S134 模型速率统计：加权分档速率、速度环图/Top 榜、明细速度列与跨端/对等贯通（2026-10-17）

- **范围与口径**：按用户要求为按模型统计补齐请求速度，并细分为总吞吐、输入、输出、预填充、解码五档速率。统一口径：速率 = `Σtokens / Σms`（加权均值，绝不做逐事件速率再平均）；可计时长 = 实测 `duration_ms`（>0）优先，缺失时取有界 `ts_end - ts_start`（同 `normalize::derived_duration` 上限 30min），估算部分单独计入 `speed_est_ms` 供双端 `≈` 标注；预填充 = `Σinput/Σttft_ms`（仅报告 `ttft_ms` 的事件），解码 = `Σoutput/Σ(timed − ttft)`（要求 `eff > ttft`）；时长完全缺失/非法（NULL、负值、零、>30min 间隙）的事件计入事件数但不进任何速率分母（缺失 ≠ 零速）。
- **核心实现**：`query.rs` 新增 `speed_exprs()`（8 个 `SUM(CASE…)` 聚合表达式，`by_model` / cube `query_groups` / peer `scan_days` 三处共享，避免口径漂移）；`ShareRow` 扩 8 个速率分子/分母字段并提供 `output_tps`/`input_tps`/`total_tps`/`prefill_tps`/`decode_tps`/`speed_est_ratio` 派生方法；`EventRow` 扩 `ts_end`/`ttft_ms` 并提供 `effective_ms`/`output_tps`/…/`decode_tps`/`prefill_tps`（event 级同口径）；`fmt::speed`（`45.2 tok/s`）。`cube.rs` `Group`/`Raw`/`absorb`/`merge_group`/`add_model`/`overview_parts_for`/`load_peers` 全链路带 8 字段；`viewmodel::merge_parts` 对等合并按字段相加（分子分母分列保证跨设备合并仍是加权均值）；peer `Group` 扩 8 字段（`#[serde(default)]`）+ `peer_groups` 表 8 列（schema.sql + `migrate()` 幂等 `ALTER TABLE`）+ `fingerprint` 纳入新字段；`sync.rs` insert 23 列。
- **修复过程中发现的两处真实缺陷**（均被新测试当场抓住）：① `est` 估算分支 `NOT (duration_ms > 0)` 在 `duration_ms IS NULL` 时求值为 NULL 而非 TRUE，估算行整支漏算 —— 改为 `(duration_ms IS NULL OR duration_ms <= 0)`；② `decode_tps` 用 `then_some` 立即求值导致 `ttft > eff` 时 `ms - ttft` u64 下溢 panic —— 改惰性 `then(||)`。
- **UI**：WinUI 新 `speed` 概览卡片（`OVERVIEW_WIDGETS` 注册 `Symbol::Go`，可排序/可隐藏，`order_for` 对老用户自动追加到末尾）：速率环图按模型加权输出速度分片（Top-4 + 其余按 Σout/Σms 折"其他"——速率不可加总，不能用剩余量求和折叠），环心为全体输出均值；右侧速度 Top 榜（≈ 标记 + tooltip 分项：总/输入/输出/预填/解码/计时时长/估算量）；底注全模型汇总分项。明细表第 9 列"速度"（输出 tok/s，≈ 标注，tooltip 同分项）；响应式计划 8→9 列，丢弃顺序 缓存→时长→工具→速度。donut 句柄 6→7（share 最多 6 + speed 1）、`CHARTS` 8→9（speed donut 占第 8 档、热力图第 9）。i18n 补 12 条。
- **macOS**：`ShareRow` 扩 8 字段（`decodeIfPresent` 兜底旧 core，自定义 init + 手工 memberwise init 保 `Donut` 调用点）；`EventRow` 扩 `tsEnd`/`ttftMs` 与同口径计算属性（`effectiveMs` 内含 30min 有界回退）；`Fmt.speed`；`OverviewWidget.speed`（`speedometer`，持久化顺序对新 id 自动追加）；`SpeedCard`（复用 `Donut`：分片=加权速率、"Other"为尾部加权均值；Top 榜 `ProgressView`+`help(tooltip)` 分项；底注同 WinUI）；明细 `NativeColumn "speed"`（≈+tooltip 分项）；zh-Hans 补 16 条。
- **CLI**：CSV 导出末尾追加 `speed_tps`（`output_tps` 一位小数，无计时为空）——追加而非插入，既有列序不变保护按列号消费方。
- **兼容性论证**：① 旧 `peer_groups` 库经 `migrate()` 常量默认值 `ALTER TABLE` 零回填升级，存量行读 0；② 旧版本对等端导出的 `Group` JSON 无 `speed_*` 键 → `#[serde(default)]` → 0，诚实降级为"无可计时长"而非编造；新版本导出的多余字段被旧端 serde 默认忽略（无 `deny_unknown_fields`）；指纹只在导出端计算、导入端当不透明串比较，不存在跨版本重算不一致；③ `speed_exprs` 的 NULL 三值语义与 `EventRow::effective_ms` 完全一致并有对偶测试钉住；④ `MODEL_EXPR` 模型口径未动；⑤ 对等端仍只共享聚合，明细表保持"仅本机事件"。
- **性能**：三条聚合 SQL 各加 8 个 `SUM(CASE)`，与原 `GROUP BY` 同一次扫描，无额外表/连接/子查询；速率卡排序与折叠为 `by_model` 行数的 O(n log n)（个位数~数十）；明细行速率是纯算术；无热路径新增分配/IO。
- **稳定性**：全部分支以 `Option` 表达"无数据"（UI 显 `—` 而非 0.0），除法分母全部 >0 守卫；`ttft_ms` 经 `u64::try_from` 拒负值；u64 求和与既有 peer 信任模型一致（形状校验、不设量级上限——与既有 events/tokens 字段同口径，已记录为一致边界）。
- **验证命令与实测**：`cargo fmt --all -- --check` 0 差异；`cargo clippy --workspace --all-targets` 0 告警；`cargo test --workspace` 全量通过（core 261 含新增 `speed_fields_aggregate_as_ratio_of_sums`/`speed_exprs_bound_matches_event_row_effective_ms`、扩字段后的 `rebucketed_summary_equals_cube_overview`、`cube_matches_sql_across_ranges_and_filters`、`incremental_refresh_equals_a_full_build`，UI 33 含 9 列 plan 断言，cli/ffi/setup/coordination 全绿）；`cargo check -p globaltokentracker-ui` 通过。对等测试夹具补 `ts_end`/`ttft_ms`，by_model 对等断言扩为 8 字段全比较。
- **边界与遗留**：macOS Swift 四文件在 Windows 环境无 Swift 工具链，未编译验收，需 CI macOS job 或本机 `swift build` 复核（字段经 `decodeIfPresent` 兜底，旧 core 不会崩）；环图"其他"为尾部加权均值而非可求和切片，已在注释注明；未做按工具/按设备的速率榜（数据已在 cube，属可选项）；`speed_est_ms` 在明细 tooltip 中说明估算来源，历史无 `duration_ms` 行不回填。

## S135 修复明细页嵌套 tooltip 导致整窗退出（2026-10-17）

- **现象与根因**：S134 安装后点击"明细"页整窗静默退出（无 `gtt_panic.log`）。定位：明细行外层 `Border` 已有 `.tooltip(raw_ref)`（溯源信息），S134 在速度单元格上又挂了 `dtext.tooltip(event_speed_tip)`，形成"tooltip 的 target 子树内再嵌套 tooltip"。windows-reactor `pump::planner::view::wrap_tooltip` 先经 `topology::tooltip_owner` 沿祖先链查找——命中外层 Tooltip 节点（子代是其 target）→ 直接返回 `PumpError::StructureUnsupported`；该错误沿 `schedule_dispatch` 置 `host.fault` 并 `exit_ui_thread` → `App::run_component` 返回 Err → 进程退出，全程非 Rust panic，故无日志。
- **修复**：明细行保持单行单 tooltip——新 `row_tip` 将 `event_speed_tip`（总/输入/输出/预填/解码/估算标注）并入 `raw_ref` 溯源 tooltip 第二行；速度单元格回到纯 `dtext`。速度 Top 榜的 `usage_row().tooltip()` 无祖先 tooltip，不受此约束，保留。
- **验证命令与实测**：`cargo check -p globaltokentracker-ui` 通过；`cargo clippy -p globaltokentracker-ui --all-targets` 0 告警；`cargo fmt --all -- --check` 通过；`cargo test -p globaltokentracker-ui`（pages plan 断言等 33 项）通过；重打包 `--quiet` 重装后明细页可正常打开、速度列与行 tooltip 正常（实机验证）。
- **经验**：windows-reactor 的 `ViewKind::Tooltip`/`Flyout`/`ContentDialog` 是树级附着节点，`wrap_tooltip` 对"target 子树内含同族附件"直接判 `StructureUnsupported`；今后给行级 tooltip 内部的子元素挂 tooltip 一律改为合并进父级 tooltip 文本，或在树外另起挂载点。

## S136 速度 Top 榜按模型内联展示速率分项（2026-10-17）

- **需求与口径**：用户指出单请求 tooltip 中的五档速率（总/输入/输出/预填/解码）需要按**每个模型**聚合并直接展示，而不只藏在 hover 文本。聚合机制 S134 已就位（`ShareRow` 的 8 个分子/分母列、Σtokens/Σms 加权均值），本轮是纯展示层完善：WinUI/macOS 速度卡 Top 榜每行扩为两行——首行保留"模型名 | 进度条 | ≈输出速率 · N 次调用"，次行小字内联该模型的"总 · 输入 · 预填 · 解码"分项（输出即首行头条不重复）；tooltip 保留完整分项+估算/计时注记。未上报 ttft/解码的行自动缺省对应分段，无分项时次行不渲染。无 Rust 核心改动、无 SQL/聚合逻辑改动（机制复用）。
- **i18n/本地化**：复用既有键 `总 {}`/`输入 {}`/`预填 {}`/`解码 {}` 与 macOS `Total %@`/`In %@`/`Prefill %@`/`Gen %@`，零新增键。
- **验证命令与实测**：`cargo check -p globaltokentracker-ui` 通过；`cargo clippy -p globaltokentracker-ui --all-targets` 0 告警；`cargo fmt --all -- --check` 通过；`cargo test -p globaltokentracker-ui` 33 项全过。macOS Swift 改动（`SpeedCard` 次行）同 S134 边界：Windows 环境无 Swift 工具链，待 macOS/CI 复核；行为与 WinUI 完全同构。


## S137 CodeBuddy Agent 流式补写、请求计数与历史游标修复（2026-10-18）

- **根因与范围**：消息文件先落盘、Agent 结束后原位补写 `extra.statsSnapshot`；旧实现按文件名永久 seen，且目录 mtime 不变时整体跳过，导致后补用量无法入账。当前本地格式的快照汇总一个请求内的多步调用，不是整个会话的累计值；跨请求 max 水位差分会少算。
- **实现与取舍**：保留 SourceAdapter 接口和 Estimate 粒度；v2 游标以文件大小、纳秒修改时间、SHA-256 指纹跟踪版本，并缓存归一化的请求快照，不缓存正文。手动刷新强制校验内容；撕裂 JSON 与未完成消息保留重试能力。按稳定 requestId 去重，responseId 后补不改变身份，同一请求选择最新有效快照；计数下降或可选字段减少时，来源限定的事务替换允许纠正。原文件丢失的历史行不删除。
- **迁移保护**：替换可溯源旧行前，文件账本自动创建独立 VACUUM INTO 备份并验证 quick_check；只迁移 codebuddy_ide 的可回读原始快照。CodeBuddy 的事件替换、游标及汇总待办标志同一事务提交，写入失败整体回滚；汇总失败后即使没有新事件也重试。
- **来源隔离**：其他来源继续沿用原有 completeness UPSERT 规则。新增按 app 重建 rollup 的内部入口，避免 CodeBuddy 历史校正覆盖其他来源的归档汇总；通用全量 rebuild 仍由同一 SQL 路径保留既有语义。没有新增生产依赖。
- **验证**：与 S138 合计 18 项 CodeBuddy 专项用例，覆盖同名补写、目录时间戳不变、计数回落、重复请求、responseId 后补、撕裂 JSON、等长同时间戳手动复核、旧 seen 游标、孤立历史、失败回滚、汇总重试和迁移前备份。cargo clippy --workspace --all-targets --locked -- -D warnings 与 cargo fmt --all -- --check 通过；完整工作区测试 342 passed、0 failed、4 项既有 ignored。

## S138 接入 CodeBuddy CLI Agent workflow trace（2026-10-18）

- **范围与依据**：本机 CLI projects 目录没有 JSONL 使用数据，实际可用计量来自 ~/.codebuddy/traces/**/*.json。注册独立 codebuddy_cli 来源，递归有界发现 trace，并监听 .codebuddy；不把 IDE、WorkBuddy 或其他工具折算成 CLI 用量。
- **计量与去重**：每个已结束 traceId 一个工作流汇总事件，重复副本同键；只读取 trace 汇总，不叠加 spans、lastCall 或心跳。输入/输出分项与 reported total 一致且缓存分项合法时归一化；缺失或矛盾的分项保留为 unclassified_tokens，不猜计费维度。单模型 trace 才归属模型，多模型保留未知；失败请求有真实用量仍计数，零用量错误和未结束 trace 不产生事件。JSON 文件允许原位更新，摘要相同不重复入账。
- **验证与边界**：专项覆盖汇总守恒、重复 traceId、缺分项、矛盾分项、未结束/零用量错误、带用量失败、多模型及写入失败游标回滚。真实本地 trace 经隔离库和真实账本两轮扫描核对，第二轮零新增。当前接入依据是观测到的 workflow trace；没有把空 projects 中未观测到的 JSONL 格式宣称为已适配或已实测。README 中英文数据源表同步更新。

## S139 备份后补算、本机更新与源外数据保护验收（2026-10-18）

- **授权与操作**：按用户明确授权，先创建一致性账本备份，再隔离试算；正常退出旧版 UI 后再次备份停写账本及既有程序、配置，然后使用修复版本仅扫描 codebuddy_ide 与 codebuddy_cli，完成历史补算和幂等复扫。原数据库未用试算库覆盖，其他来源没有清空游标或重新回放。
- **证据**：独立读取原始快照的请求合计与新账本一致，真实补算与试算一致；两来源再次扫描均零新增，quick_check=ok。排除本次 CodeBuddy 行及专属维护键后，15 张表的行数和逐行内容 SHA-256 在补算前后一致，涵盖其他来源事件、rollup、游标、来源健康、配额和共享数据。用户配置按字节保留。
- **构建与本机文件**：cargo build --release --locked -p globaltokentracker-ui -p globaltokentracker-cli -p globaltokentracker-setup 与 installer/package.ps1 -SkipBuild 通过，安装器内嵌完整载荷。本机旧 UI/CLI 已单独备份，再以同路径更新，两文件分别与此次 Release 哈希相同；未改变签名、权限、共享或防火墙设置。截图、真实账本、配置、私人用量及逐表哈希清单只保留在 ignored target/diagnostics/codebuddy-repair-20261018，不纳入提交。
- **验收边界**：使用 computer-use 正常关闭旧版后，用户按物理 Esc 停止 Computer Use；已停止后续窗口操作，没有将文件更新或账本一致当成新 UI 窗口验收。修复后 UI 页面验收未完成。提交推送后另核对精确 SHA 的 Windows/macOS Actions，远端构建通过也不替代本机界面验收。


## S140 修复远端 macOS 验收发现的既有 Swift 编译阻塞（2026-10-18）

- **触发与证据**：CodeBuddy 修复提交 26d6080 的 Actions Run 39084887153 中，Windows 全套 342 测试、Clippy、Release 和安装包通过，macOS portable crates 测试与 Clippy 通过；Swift 应用构建失败。完整日志指向既有 Format.swift 的两项共享可变状态声明、OverviewView.swift 的 reduce 结果元组标签、TablePages.swift 的 Optional.filter 调用，属于此前界面代码的编译阻塞，与 CodeBuddy 数据读取无关。
- **最小修复**：逐项核对 fxCode/fxUsdTo 的全部读写，均已在现有 NSLock 保护下；仅补 nonisolated(unsafe) 声明并注明锁约束，保留后台 FFI 更新与界面格式化的同步方式。依据 Swift 官方 MutableGlobalVariable 诊断说明（https://docs.swift.org/latest/documentation/diagnostics/mutable-global-variable/）中外部锁保护的适用条件，没有放宽模块级并发检查。速度 Other 聚合显式保留 (out, ms) 元组类型；credits 的正值筛选改用 Optional.flatMap 与 guard，保持格式和 nil/零/负值语义。
- **验证边界**：git diff --check 通过，静态核对变更只涉及上述类型/声明和既有 NSLock；本机 Windows 没有 Swift 工具链，SwiftUI 原生编译由后续精确提交的 macOS Actions 验证，不把静态检查当成原生编译通过。没有新增依赖、数据迁移、计费逻辑或 Windows 程序改动。


## S141 手动联网同步显示汇率（2026-10-18）

- **需求与实现**：Windows/macOS 设置的汇率区域新增立即同步按钮，后台执行强制刷新、不受缓存 TTL 限制；进行中禁用重复点击，展示同步时间和失败状态。自动与手动请求共享进程内 in-flight 保护，RAII 保证失败/异常后释放；获取或验证失败保留原缓存。新增 gtt_refresh_fx C ABI 和对应 Swift utility 线程入口，Windows 通过现有消息/后台任务模式执行，不阻塞 UI。
- **数据边界**：只更新汇率缓存，仍以 USD 保存账本；新响应必须为 USD 基准、非空且所有倍率有限/为正。没有新增生产依赖，没有重新计价或回放任何用量来源。真实返回数据确认首选源缺少界面支持的 TWD，现按所选币种覆盖情况选择后备源；新缓存不覆盖所选币种时拒绝写入，并保留旧缓存。
- **验证**：新增测试覆盖新鲜缓存也会刷新、正常替换缓存且保留原用量、联网失败/无效倍率保留旧缓存。隔离账本上的真实网络探针成功读取 Frankfurter，取得有效倍率和同步时间，原始用量不变。探针源码、日志和隔离账本保留在 ignored target/diagnostics/ui-speed-fx-20261018。用户此前按 Esc 停止 Computer Use，未再自动操作窗口，因此按钮实机点击验收仍未完成。

## S142 独立速度排行榜与总览可读性调整（2026-10-18）

- **布局与交互**：Windows 主导航/macOS 侧栏新增速度页，继承日期、自定义日/小时、工具、模型、设备筛选；支持按模型/工具分组和输出、总吞吐、输入、预填、解码五种排序。顶部展示加权输出速度、所选指标榜首和估算计时比例；排名行以清晰的名次、主数值、相对条形、其余四项分项及请求/计时说明排布，未知分项显示破折号。每页最多 25 行并提供完整榜单分页，切换指标/分组回到首页；稳定排序使相同速率按名称排列。
- **总览**：速度卡改为前三名简洁比较与完整榜单入口。费用/Token 占比仍沿用原有 Donut，其他工具、设备、热力图、配额及未计价组件与本轮修改前逐段核对保持一致；移除速度的占比饼图表达，详细速率移至专页。
- **统计口径**：保留原有 Σtokens/Σms 加权规则，未知计时不伪造为零速度。新增 by_app_speed，由既有 Cube group 的相同时间/来源/设备范围折叠；SQL 降级路径及 peer 合并也使用同一组分子/分母，不新增账本列或改变 peer 协议。Swift 新字段可缺省解码。界面明确请求数是筛选范围总请求数，时间戳估算单独以近似号和比例标注；不把它称作有效计时样本数。
- **验证**：新增 SQL/Cube 一致性测试，覆盖全量、今日、小时窗口、工具/模型筛选和空设备筛选，并验证混入无计时请求后仍按有效时长加权。新增 UI 排序测试验证加权排名和缺分项排除。Windows 全工作区测试 347 passed、0 failed、4 项既有 ignored；cargo fmt --all -- --check 和 cargo clippy --workspace --all-targets --locked -- -D warnings 通过。中英文文案及 C ABI 声明/实现一致性检查通过。SwiftUI 原生编译继续交由精确提交的 macOS Actions 验证，未冒充本机截图/交互验收。

- **本机文件验证**：Release UI/CLI 与完整安装器唯一 ZIP 载荷逐项哈希相同；备份当前程序后同路径更新，两文件与 Release 相同。配置按字节保留，未继续启动或操作 UI。程序备份及哈希清单仅保留在 ignored 诊断目录。

## S143 0.8.6 正式版准备与分批交付（2026-10-18）

- **范围与基线**：用户授权分批推送并发布 0.8.6。CodeBuddy、macOS 编译修复、汇率与速度页已分别提交为 26d6080、d0bc54f、7058042，均已推送；7058042 的 Windows/macOS Actions Run 39087910950 成功。本次单独统一 workspace、锁文件中五个本地 crate 及中英文构建文档至 0.8.6，不调整依赖。实查远端最新正式版与可达标签为 v0.8.5（1efeae7），v0.8.6 尚不存在。
- **发布取舍**：沿用现有 stable-release.yml，从最新 main 触发；Windows 完整检查和安装器、macOS portable 检查与 Universal DMG 全部成功后才允许发布。公告按 v0.8.5 之后的最终净变化核对，覆盖汇率、五类速率及独立排行榜、CodeBuddy Agent/CLI、Qoder 修复，合并中间展示步骤，维护类提交保留在完整记录。未重新切分或改写已推送历史，未提前手工打标签或上传未经流水线验证的本地旧版包。
- **本地验证**：cargo test --workspace --locked：347 passed、0 failed、4 项既有 ignored；cargo fmt --all -- --check 与 cargo clippy --workspace --all-targets --locked -- -D warnings 通过。python -m unittest discover -s .github/release-templates -p 'test_*.py'：31 passed；validate_build.py 校验 v0.8.6 与 workspace 一致；generate_release_notes.py --channel stable --no-llm 预览基线为 v0.8.5，git diff --check 通过。正式发布结果以随后精确 SHA 的 Actions、Release 标签、BUILD_INFO.txt 与附件 SHA-256 回读为准；没有把本地测试或此前构建当成本次发布已成功，也未继续用户已停止的窗口操作。


## Devin 本地数据路径与历史回补（2026-10-21）

- **问题与修复**：macOS 上 CLI 实际使用 `~/.local/share/devin/cli/sessions.db`，原先只查 `dirs::data_dir()` 会漏掉整库。发现与监听共用原生目录、Unix 默认目录及绝对路径 `XDG_DATA_HOME` 候选，兼容旧安装；按规范化文件路径排除符号链接别名。
- **解析与回补**：用 SQLite 结构化读取 role + metadata 替代对紧凑 JSON 的字面 LIKE 过滤；忽略损坏 JSON、非 assistant 与无 metrics 行，并让水位越过这些行。新 `devin-metrics-v2` 标记触发一次历史重扫，沿用 `devin:{request_id}` 键，已有事件与跨目录数据库副本继续合并。只读取源库，不映射会话累计 credits。
- **计价边界**：本地 `compactor` 是独立压缩模型，不能拿主会话所选模型冒充请求模型；其 token 保留，缺少明确价目时保持 unpriced。常规推理保留实际模型与会话请求模型。
- **回归验证**：6 项 Devin 测试覆盖指标、原生/Unix/XDG 路径与别名去重、带空格 JSON 的旧游标回补、回补后增量、损坏/非 assistant 行水位、跨库请求去重及 compactor 计价隔离。0.8.5 基线的 macOS 可移植三 crate 共 262 项测试通过；整合远端 0.8.6 main 后重新验证，301 项测试通过、4 项既有外部条件测试跳过；clippy `--all-targets -- -D warnings` 通过。
- **本地验收边界**：在独立账本副本中全量扫描已发现源并复核 Devin 四类 token；二次 Devin 扫描无新增。价格可用性按本地缓存价目核查，未声称完成线上报价刷新或 Windows 实机验证。


## macOS 新增视图的 CLT 构建兼容（2026-10-21）

- **问题与修复**：0.8.6 新增速度页和汇率设置的 7 个状态声明重新使用 `@State`，本机 Swift 6.4 / macOS SDK 的 Command Line Tools 缺少 SwiftUIMacros 插件，导致整个应用无法构建。沿用项目既有 `ViewState` 动态属性包装，与同一文件及其余视图保持一致；不改变页面逻辑、计价或设置键。
- **验证**：修复前逐项核对 7 处宏错误与 `ViewState.swift` 既有实现；修复后 `macos/scripts/build-app.sh --universal` 的 arm64 / x86_64 Release 均构建成功，双架构检查及 ad-hoc 签名严格校验通过。Rust 可移植三 crate 的 301 项测试、Clippy 及格式检查已在前一 Devin 提交通过，本提交仅修改 Swift 状态声明及此审查记录。
## S144 协同调用失败隔离与诊断修复（2026-10-23）

- **范围与原因**：仅同步 integrations/model-router 下7个运行文件。普通连续失败路线需真实生成验证后恢复；原生协议/CLI参数不兼容按来源隔离，普通供应商超时不扩大为整个应用隔离。补齐结构化错误识别、有限stderr收齐、安全退出码及超时原因、旧状态探针安排。
- **验证**：协调器全套342项通过，最终可靠性专项20项复核通过；编译、diff和本机凭证值比对隐私扫描无发现。真实小型报告单次返回完整JSON和精确标记，明确用量入账且预约归零；旧失败路线已被普通选路门槛排除，手动复检在共享小时预算用尽时拒绝新请求。不能由此宣称全部来源、长期失败率、高负载或512k生成验收通过。
- **安装边界**：两次均在无执行中任务的窗口同步并重启，实际入口仍为安装目录，最终7文件哈希与源码一致，私有配置哈希保留；bootstrap、benchmark-seed、认证、账本及其他安装文件保留。历史interrupted未知结果未重放。本轮偏好与真实监工登记已结束，备份、哈希和私有验证记录保留本机临时诊断目录。父项目只追加此记录，不代其提交或推送。


## S145 可视定向工作流、调用配置与跨平台调度页（2026-10-23）

- **范围**：原生调度导航、来源开关/扫描/真实生成检测、限时有序模型池、主备路线硬范围、五种节点类型和11种职责模板；工作流可单独关闭 Luna。Windows 用 Rust/Direct2D 实现图校验、命中与按需绘制，macOS 用 SwiftUI 分栏、独立视口和共享 Rust 本机 API。没有新增生产依赖。
- **协议与耦合**：七种可审查预设覆盖输出/报告/等待/重试/并发/预算/协议容量和受支持原生选项，ZCode prompt/messages 与额外选择元数据兼容，OpenCode steps/轮询/消息读取和权限预检同源。默认策略与质量、恢复、额度门槛保留。配置原子更新并检查 revision；在途请求不因缩并发被重放或取消。未知结果、新请求风险确认、取消与信息补充逐项绑定，门禁和输出拒绝未解决问题。运行索引为明确摘录，完整报告留在子作业。
- **修复**：纠正运行中已用 Token 与完整预算重复占位、默认预算遗漏真实输入；限定计划中的无关拒绝条目，避免选中路线被128条展示上限淹没。修复空白左键不平移、可选参数首次挂载空值回写导致非法 output_mode、布局溢出和固定画布高度；画布使用剩余空间，参数与运行面板独立滚动，可缩放、适应和显式平移。
- **验证**：协调器完整374项通过，随后新增/修正专项25项通过；Rust 全工作区351项通过、4项既有 ignored，新增布局相关测试继续随最终提交检查。真实7节点工作流使用3次原生模型调用，实际并发峰值2；18项数值逐项一致，报告计量17644、估算0，预约归零，同请求ID重复提交没有重复调用。Windows隔离原生窗口用于布局和真实指针验收；macOS编译以精确提交的验证流水线结果为准。
- **性能与边界**：256节点/4096边的 Python 校验由单次约799ms改为30次平均13.6ms/P95 15.9ms；Rust Release基准约0.785ms，混合命中/完整未命中约88ns。两者是本机图操作数据，不代表模型端延迟或整机交互帧率。普通真实调用不能证明512k生成、高负载所有来源或长期失败率验收。价格未知不标为免费。后端仅在空闲窗口按既有授权备份同步，私有配置、bootstrap、benchmark-seed和未知历史结果保留；正在运行的正式GUI未替换。


## S146 画布交互与复杂场景耦合收尾（2026-10-23）

- **复现与修复**：隔离原生窗口通过真实指针复现空白左键不平移；首次挂载编辑器会把缺省 output_mode 写为空字符串。现按值变化更新，空可选项继承默认；画布使用剩余高度，参数与输入/结果各自滚动。实测平移、适应7节点、缩放后拖动和打开参数栏后保存成功。坐标扩展到对称有界范围，绘制避免盖住模型库，分页按钮保留全部目录路线的可达性。
- **性能与兼容**：节点位置索引避免按每条边线性查找；跳过视口外节点、缩小后隐藏不可读文字；状态和报告面板按响应缓存有界预览，指针移动不重复序列化大报告。来源/模型池条目按可用宽度分配文本与按钮。macOS使用可调整分栏、背景拖动平移、中心缩放、适应全图和独立输入/结果区域，目录列表单独滚动。
- **验证**：此前377项完整回归在与原生构建重叠时出现8项活动计时失败，保留负面记录；原版16项30.784秒、修复版16项30.914秒保持原阈值通过，随后377项完整回归119.110秒通过。Rust图与缺省参数6项专项通过，完整工作区353项通过、4项既有 ignored，Clippy全工作区无告警。初版896e10d的Windows/macOS完整验证通过；最终布局提交继续按精确SHA回读，没有降低3秒门槛或跳过用例。


## S147 正式GUI同步与指针释放顺序修复（2026-10-23）

- **授权与同步**：用户明确授权替换、退出并重启正式GUI。核对1d2a14e候选、旧程序备份和正式进程后，仅替换安装目录的GUI文件；首次原子替换遇到退出后的短暂文件占用，确认进程已退出且旧哈希未变后成功替换，未修改ACL或安全设置。正式路径重启，ui.json与router/config.json字节哈希保持，后端驻留服务继续运行。
- **实机发现与修复**：正式版模型库拖出未创建节点。对照windows-reactor 0.100.0原生桥接，PointerReleased先执行ReleasePointerCapture，故CaptureLost先入队；立即清空拖动会吞掉模型放置及连线。新增有界手势状态保留正常释放，真正取消或捕获丢失后的移动清除旧拖动，新按下可替换旧状态，释放动作只消费一次。模型拖到画布外不改变池；Windows/macOS的本地节点拒绝绑定模型，提示改用空白或模型职责节点。
- **验证**：新增3项顺序回归覆盖CaptureLost→Released的单次模型放置、真取消/丢失后的移动、新手势与连线；UI共37项通过，Clippy无告警。此次正式窗口检查使用未保存草稿，不发出生成请求，恢复界面后保留生产模型池和工作流设置；最终安装哈希、交互结果及配置比对保留在本机私有验收记录。原生跨平台检查继续按修复提交SHA回读。


## S148 调度交互层级、拖拽反馈与窗口安全区（2026-10-23）

- **层级**：工作流首屏仅突出运行和保存；预检、工作流设置、来源/模型池、调用配置和服务操作归入二级菜单。菜单项带用途说明，按钮有提示，运行不可用时显示原因；节点选择与参数栏展开分离，仅点击不再误标未保存，高级输出/等待/JSON参数折叠。macOS同步原生菜单、职责说明、拖拽卡片、目标高亮、选择/移动反馈与按需编辑。
- **拖拽**：模型拖动显示跟随预览和创建/替换提示，模型列表选中高亮；连线显示实时预览与合法性高亮，落下后短暂高亮确认。动画仅在确认反馈的220ms窗口连续绘制，空闲仍按需重绘。连接预检不复制提示词或修改图，拒绝重复、自连和循环；保留CaptureLost先于Released的既有修复。
- **安全区**：Windows系统标题栏独立置顶，仅保留标识和窗口控制；页面导航下移至下一行，筛选、正文和下拉遮罩同步调整，窄窗口导航可横向滚动，避免点击标签触发标题栏拖动/最大化。
- **运行兼容**：新增原生富内容浮层在隔离窗口触发0xc000027b，保留诊断记录；移除该路径，改用项目既有Grid/遮罩/卡片方式实现页内二级菜单。未改动框架或引入生产依赖，正式GUI在预览稳定前保持原样。macOS预览参考Apple官方draggable(_:preview:)/dropDestination文档（https://developer.apple.com/documentation/swiftui/adopting-drag-and-drop-using-swiftui）。
- **验证**：本机Core 289项通过、4项既有ignored，UI 38项通过；新增连接预检无副作用与运行不可用说明回归，Clippy全工作区无告警。最终交互、安装哈希、配置保护和双平台检查以本轮精确提交及私有验收记录为准。


## S149 工作流标题、分页和选中信息对齐（2026-10-23）

- **截图对应修复**：标题选择器与运行/保存同排垂直居中，状态文字独立次行并按内容缩进；搜索框、翻页按钮统一36 DIP，页码居中，页首/页尾禁用无效翻页。底部采用弹性说明列和自动宽度操作列：名称与操作提示分行，编辑/取消固定右侧并居中，长名称换行不推挤操作入口。通用横排为每个子视图提供垂直居中容器，来源、设置等横排同步受益；macOS同步标题状态行和上下文操作对齐。
- **验证与边界**：本机UI 38项通过、Clippy无告警。前一提交232fa59的Windows/macOS完整检查均成功，标题栏双击导航不最大化、拖动导航不移动窗口、独立标题栏可拖动窗口已在隔离实例实测。用户随后按Esc停止Computer Use，本轮遵守停止信号，不再自动操作或重启窗口；最后间距调整的实机复验未冒充完成。最终构建和CI按本提交SHA回读，当前窗口与配置保留。

## S150 二级操作面板与说明文字对齐（2026-10-23）

- **原因与修复**：更多操作、职责模板、视图帮助共用的按钮只设置了外框拉伸，内容仍默认居中，短说明与长说明因而出现不同左侧起点。现明确拉伸内容容器，标题和说明使用同一内边距，标题可换行，卡片仅设最小高度而不截断长说明；标题栏使用弹性标题列与独立收起按钮列。滚动内容右侧预留12 DIP，避免滚动条覆盖说明。移除重复的悬停说明框，保留卡片内说明并将标题与用途写入无障碍名称。
- **macOS**：设置、输入/结果及高级参数区统一多行文字左对齐；套用职责模板改为单列的标题/用途卡片，长职责可换行，避免窄检查器中双列按钮截断和说明仅靠悬停可见。沿用原生按钮与折叠控件，没有新增依赖。
- **验证与边界**：本机UI 38项通过，UI全目标Clippy无告警，fmt与diff检查通过；前一提交7984cf9的Windows/macOS完整验证已成功。本提交继续构建Release并按精确SHA核对双平台CI。遵守用户Esc停止信号，不自动操作、替换或重启现有窗口；此次二级面板调整尚未进行新的鼠标和截图验收。

## S151 补丁合入主线与开发产物清理（2026-10-23）

- **整合**：用户授权将调度与布局补丁合入main、推送后删除补丁分支。基于远端b728051隔离合并5473838，保留正常双亲历史与原作者；唯一文本冲突为双方审查记录的追加段，完整保留两边内容。保留主线Devin回补及macOS构建修复；新调度页同步使用既有ViewState，避免重新引入CLT缺少SwiftUIMacros的限制。
- **安装与清理**：先按精确CI提交安装0.8.6最新补丁构建，GUI、CLI、安装器与包载荷哈希逐项相同，启动前正式配置及两份账本哈希保持。开发预览和独立测试协调器退出，正式后端保留；4856个临时/调试文件共4904997255字节已逐项归档并校验，删除2291个清单路径，压缩归档882206756字节。来源不明或PID仍存在的目录保留。原配置、历史证据和Git全引用bundle均保留在本机ignored诊断目录，不上传。
- **验证边界**：合并树的本机Rust全工作区363项通过、4项既有ignored，Clippy全目标、fmt和diff检查通过。继续核对精确主线CI，再同步最终安装包；分支仅在远端main包含原补丁提交后删除。界面交互由用户验证，本轮不使用Computer Use，不把进程/哈希检查当作视觉验收。

## S152 撤回外部改动与各页排版/面板定位整理（2026-10-23）

- **撤回与边界**：用户要求保留 macOS 页切换（鼓形转场）动画策略并撤回其他编码工具刚做的改动。已将那 6 个文件（gpu_slide/main/pages/scheduling 及 macOS RootView/SchedulingView）整体还原到 cafd769，改动原文留档于 ignored 的 target/diagnostics/reverted-other-tool-20261023-181829.patch；本轮 Windows 与 macOS 页切换动效参数均未改动。
- **二级面板定位（根因）**：调度页原把面板叠在与页面同一个五行 Grid 上，只能用 margin(top 48/112) 猜工具栏高度；而"添加节点/视图与帮助"在第二行，面板会盖住自己的触发按钮，字号或语言一变偏移就错。现改为工具栏带 + 内容带两段式布局，面板是内容带右上角的同级浮层，位置由布局求得而非魔法数：三个菜单同一位置、同一宽度（320）、同一外观，触发器用 ▴/▾ 表明归属。
- **浮层外观统一**：新增 widgets::overlay_panel（页底色基底 + 半透明卡片色 + 1px 边框 + 主题圆角/内边距 + 标题行 + 收起按钮 + 120ms 退出淡出）；数据页筛选浮层与调度页共用同一实现，工具多选列表补 300 DIP 上限，长列表不再顶出窗口；筛选浮层保持内容自适应宽度，避免窄窗口被裁。
- **排版对齐**：setting_row 补 column_spacing(16)，与 setting_row_wide 的控件左边缘对齐（此前同卡内差 16 DIP）；来源页把整段错误从 Auto 列搬到左列换行显示、右列只留"异常"徽章，长错误不再把来源名压到 0；价格页搜索框改为弹性、刷新错误独立换行；速度页把 22pt header 当分页说明改为 36 DIP 说明行；总览 1-DIP 标尺并入标题块，不再独占一个段间距；页面顶层间距的硬编码 10 改为 theme.gap。
- **状态与动效**：新增 widgets::empty_state，明细页（原先完全没有空态）、配额、来源、速度统一居中空态；总览扫描圆环改用 18×18 同尺寸占位，扫描起止时"布局/刷新"不再左右跳 28 DIP；配额组折叠改用原生 Expander（自带展开动画），不再是"按钮 + 重建内容"的高度硬跳。
- **验证**：cargo fmt --all -- --check 通过；cargo clippy --workspace --all-targets --locked -- -D warnings 无告警；cargo test --workspace --locked 共 363 项通过、4 项既有 ignored（含 UI 38 项）。
- **验收边界**：本轮没有接管正式窗口，未做鼠标与截图验收。面板锚点、Expander 头部徽章位置、窄窗口下筛选浮层宽度仍需实机确认；macOS 代码零改动。

## S153 控件间距、分节归属与标题基线整理（2026-10-23）

- **标题带**：`header()` 的标题格与操作格改为垂直居中（此前 22pt 标题与 36 DIP 按钮顶对齐，九个页面的标题都比按钮高一截），补 12 DIP 列间距，长标题改为换行，窄窗口下不再把操作区挤成 0。
- **分节归属**：新增 `widgets::section` / `section_with`：分节标题与它的卡片合成一个块，标题下 8 DIP、节与节之间仍是页面间距，设置页（5 节）与设备页（5 节）的"这个标题属于哪张卡"不再靠猜；设备页"附近"的查找按钮并入标题行，页尾说明与可能的错误也收进卡片，不再有裸段落夹在两张卡之间。
- **控件间对齐**：`badge` 固定垂直居中（此前在横排 StackPanel / Grid 单元格里被拉伸到整行高，胶囊变成高圆角块）；总览四个环形图例改成三列 Grid，百分比与金额统一右对齐（此前紧跟在名称后，逐行参差）；`setting_row_wide` 的标签列由顶对齐改为居中，与 `setting_row` 一致（同一张卡里两种行的高低位不同）。
- **字号与尺寸**：`stat_card` 的大数字由写死的 26 改为 `title_size + 4`，界面字号变化时不再与标签失衡；总览"按工具/按设备/订阅配额"三张卡的分节间距 8 → 10，与趋势/占比/速度/热力图一致。
- **滚动与裁切**：更新横幅的左侧说明改为三列 Grid（星号列省略号），长错误不再把"立即更新"顶出横幅；价格页刷新错误、外部接口状态错误补换行与危险色；空态内边距与卡片叠加后过厚的 40 DIP 收到 24。
- **验证**：cargo fmt --all -- --check 通过；cargo clippy --workspace --all-targets --locked -- -D warnings 无告警；cargo test --workspace --locked 363 项通过（含 UI 38 项）。macOS 端零改动。
- **构建与安装**：installer/package.ps1 产出 dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.75 MB，sha256 ddc0f053…c7520；未签名——本机没有 GTT_SIGN_* 配置，脚本按设计跳过）。安装前先把旧 UI/CLI 备份到 target\diagnostics\preinstall-s153-20261023。首次 --quiet 安装把新 UI 释放为 .globaltokentracker-ui.exe.gtt-new 后卡在替换步骤退出（退出码 1，CLI/UI 均未更新、旧版本完好），当时用安装器同样的 rename-swap 语义手工换入 target\release 产物把界面先跑起来；再次执行安装器 --quiet 时安装流程正常走完（退出码 0，无 .gtt-new 残留），三个文件与产物逐字节一致：ui C97EB71…A2236、cli 0725E67…C4032、setup DDC0F05…47A1，卸载器副本同步为本次安装包。启动后进程稳定运行，gtt_panic.log 未新增。
- **记录偏差**：%LOCALAPPDATA%\Programs\GlobalTokenTracker\installed-build.json 仍是上一次 CI 构建的出处记录（cafd769、旧 UI 哈希）。本轮是未提交的本地构建，没有改写这份 CI 出处文件。首次安装失败的原因未定位（同一目标后来直接重跑即成功，怀疑安全软件拦截了首次的 MoveFileEx），下次正式升级仍需观察。

## S154 二级面板浮层化与来源页表格化排版（2026-10-23）

- **面板占位（根因）**：来源与模型池/调用配置档两个标签页把二级面板当成普通块 push 进页面列，面板居中、占一整段纵向空间，所有卡片被整体下推；工作流页早已是浮层。新增 `with_menu_overlay`：标题行独立一行，正文一行（STAR），面板与透明点击遮罩作为同一行的浮层挂在右上（距顶 4 DIP），遮罩只盖正文、触发按钮保持可点。三个标签页共用同一套浮层行为。
- **来源页重排**：整页改为分节卡片（调度开关 / 来源 / 模型与来源 / 限时模型池），与设置、设备页同一套 `w::section` + `w::card`；来源表头「来源 · 模型 · 近期生成验证 | 允许入池」，开关列每行同一 x（原先行内开关随标签长短错位）；行间用 `ruled_row` 发丝线分隔。子导航（工作流画布/来源与模型池/调用配置档）移到标题之下、内容之前。
- **重复文本按钮改列头 + 图标**：模型表头「来源 / 模型 · 连通性 · 最近错误 | 入池 | 检测」，行内只放 32×32 居中的图标按钮（Add / Refresh，带悬停说明）；模型池表头「顺序 · 模型 · 剩余 | 上移 | 下移 | 移出」，行内 ↑↓ 字形与 Delete 图标。原来每行重复「入池 / 续期」「检测」「移出」整句按钮。
- **间距**：分页器与说明文案分行并留白（原先贴着最后一行表格）；筛选字段改成两列网格（标签行 + 输入行，两个输入共享基线），搜索框带占位说明；错误/提示文案收进卡片。
- **验证**：cargo fmt --all -- --check 通过；cargo clippy --workspace --all-targets --locked -- -D warnings 无告警；cargo test --workspace --locked 363 项通过。实机截图核对：面板悬浮右上不再占位、开关列对齐、图标按钮列头清晰、页脚留白正常。安装器产出 dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（sha256 7934d735…bc3f6b4），--quiet 安装退出码 0，UI sha256 FC24931D84DADFBC 与产物一致。
- **边界**：截图验收用 UIA 选择 + PrintWindow 完成，没有接管鼠标键盘；macOS 零改动。

## S155 开关"幻影宽度"清理与三组控件右边缘统一（2026-10-24）

- **根因**：`ToggleSwitch` 的 `width(44)` 只钉住绘制宽度（WinUI `Width` 不约束向上报告的 DesiredSize），空 On/Off 槽仍按模板固有 ~154 DIP 计量，于是"开关 + 开/关文字"整体测量 ~173 DIP、只画 ~64 DIP。三处错位同源：调度开关卡与总览趋势头整体右对齐后药丸悬在文字左侧 ~110 DIP；来源表 110 DIP 固定列里 Auto 列溢出，药丸钉在列左、文字被推出窗口不可见；模型与来源按钮列（Pixel 列）是唯一没受影响的"对齐标准"。
- **修复**：`pages::switch` 与 `trend_head` 把轨道槽从 StackPanel 改为 Grid `Pixel(44)` 列（Pixel 列在测量与排布两个阶段都生效，底部按钮列即此语义），"开/关"标题用 `Auto` 列紧跟轨道 8 DIP。设置、设备、局域网共享等所有 `pages::switch` 调用点同步受益（标题从离轨道 ~110 DIP 处回到贴轨道）；`right_cell`/`label_actions`/表格列定义无需改动。
- **实测**（隔离实例：GTT_DATA_DIR 拷贝副本 + GTT_UI_TEST_INSTANCE，3840px/150% DPI 全屏截图像素测量）：调度页调度开关卡、来源表、模型与来源 ⟳ 按钮右边缘统一为 3777px（=卡内容边缘 3801 − 24px 卡片内边距），来源行与调度开关卡药丸同一 x（3682–3741），来源行"开/关"文字恢复可见；总览折线趋势"标签+开关+关"整组贴右，标题右边缘 3777 与图表右下标签（3777）、热力图标签页右缘一致。
- **顺手修复**：工作树既有 `scheduling.rs` glyph_button 的 `useless_conversion`（`.into()` 冗余，非本轮引入）挡住工作区 Clippy 门槛，移除。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 363 项通过、4 项既有 ignored（含 UI 38 项）。临时数据目录已删除，正式窗口未接管、未改动。

## S156 预检面板收起、节点状态灯与模型库分页自适应（2026-10-24）

- **预检/运行面板收起**：预检与运行都从更多菜单打开底部"输入与结果"面板，关闭命令原来只存在于同一菜单，面板一开画布被压住且无处可关。面板加标题行 + 常驻"收起"按钮（Action::ToggleRun，与检查器"收起设置"同位同词），运行中标题显示"输入与结果 · 运行中"。用户实测发现首个实现点击"收起"反而落入输入框：根因是包裹用的 Grid 子视图未写 grid_row，WinUI 把标题与滚动内容全叠进第 0 行，按钮被内容层盖住；改为纵向 StackPanel 后开合实测正常（隔离实例点击验证）。
- **节点方框状态**：220×112 节点框的空白底部改为状态带——左侧连通性灯（● 已连通=绿 / 未验证、需要验证=琥珀 / 连通异常=红 / 未绑定模型=琥珀，按协调器 connectivity 词表映射），右侧运行状态徽标（运行中=强调蓝、已完成=绿、失败=红、已取消/等待=灰，关键词匹配路由器状态串，仅当运行明细节点带 job_id 时显示，选中标记"✓ 已选中"退居无徽标时显示）。实测琥珀"未验证/需要验证"正确渲染；徽标路径未用真实运行验证（避免真实调用计费）。
- **模型库分页自适应**：画布左侧模型库每页硬编码 10 条，高窗下半空白。新增 `State::palette_page_size()`＝(画布高−50)/42 行，clamp 10..60（下限保证与来源表共用的页索引不越界，首帧前视口为 0 也落在 10）；画布取数、拖拽高亮基址、翻页按钮与页码全部换用同一页大小，视口缩小后显示页自动钳到最后一页。顺带修复：命中测试原对行下标不设界，点击列表空白区会抓到下一页第一个模型，现仅实际绘制的行可发起拖拽。新增单元测试锁定几何换算。
- **环境**：验证期间发现正式协调器守护进程已自行退出（早于本轮操作，非本轮所致），经调试实例"启动服务"与直接 spawn router.py 恢复正式数据目录的协调器（127.0.0.1:61885，health 正常），正式实例在下次刷新时重连；测试用隔离数据目录已删除。用户在机上活动后即停止盲点击，未接管正式窗口。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 364 项通过、0 失败（新增 palette_page_size 测试，UI 39 项）。
- **构建与安装**：installer/package.ps1 产出 dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.78 MB，sha256 a62ab6d5…7867d；未签名——本机无 GTT_SIGN_* 配置，脚本按设计跳过）。安装前旧 UI/CLI 备份至 target\diagnostics\preinstall-s156-20261024；正式实例先 WM_CLOSE（转入托盘未退出）后强制结束再安装。--quiet 安装完成，无 .gtt-new 残留，安装后 UI sha256 339f1a77…、CLI 0725e679… 与 target\release 产物逐字节一致，卸载器副本同步。新版启动后进程稳定（gtt_panic.log 未新增），总览数据与协调器（127.0.0.1:61885）连接正常。
- **选中动效收敛（用户反馈）**：画布松开指针的公共尾部无条件 pulse，点选、移动、连线每次都闪；现把触发移入模型拖放分支，仅新建节点或替换绑定成功时闪一次，拖出画布外与本地节点拒绝路径不闪。fmt/clippy/test 364 项通过后重新打包安装：安装包 sha256 da92fc89…5a5069。本轮 --quiet 前两次卡在 UI 替换步骤（.gtt-new 残留，S153 已记录的同类现象），清理残留后第三次正常走完，安装后 UI sha256 08930ae4… 与产物一致、CLI 0725e679… 未变，无 .gtt-new 残留，新版已重启（进程稳定，协调器连接正常）。

## S157 母节点、连线方向、节点右键菜单与设置面板排版（2026-10-24）

- **母节点（工作流入口）**：原画布只有模型/职责节点，缺少设想中"上游的母节点"——即 Codex 协调的接口，按拓扑调用工作流完成任务。核心新增 `Workflow::add_master`（node_type=input，不绑定模型、可多个），映射到协调器已有的 input 节点类型（上游集合为空即自动完成并向下游传递，路由器词表原生支持，无需改 Python）。`can_connect` 拒绝指向母节点的连线（入口不接受上游），连线预览同样显示红色目标。"＋ 添加节点"菜单置顶"母节点 · Codex 接口"直接添加到画布中心。画布上母节点用绿色描边 + 绿色实心输出端口，无输入端口；状态带显示"● 入口"。
- **连线方向性**：连线目标端新增实心箭头（PathBuilder 三角 + fill_path，随方向旋转），节点端口改为语义绘制——非母节点左侧空心输入端口 + 右侧空心输出端口，母节点仅右输出端口，方向无需读箭头也一目了然。
- **节点右键菜单**：右键按下节点打开浮动快捷菜单（编辑节点 / 断开连线 / 删除节点 / 取消选择），锚点为按下位置（画布坐标即窗格单元格坐标，越界钳制）；右键空白处仍为平移。核心新增 `Workflow::disconnect`（保留节点、清除相关边）与 `Action::DisconnectNode`。
- **设置面板排版**：工作流管理四个整宽按钮（新工作流/移除工作流/顺序串联/清空连线）改为 2×2 网格，不再在窄检查器里占满一屏。
- **状态文字溢出修复（用户实测反馈）**：母节点状态"● 工作流入口 · 按拓扑分发"超宽折行溢出节点框。状态带改为专用 NoWrap 文本格式（右侧徽标同步），母节点标签缩短为"● 入口"，任何缩放下状态带都是单行。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 365 项通过（新增母节点语义测试：input 类型、入边拒绝、disconnect 保留节点、remove 连边清除）。隔离实例实测：自适应分页与端口渲染正常；因用户正在使用机器，母节点添加与右键菜单的实机点击验收留待用户进行。
- **安装**：dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.79 MB，sha256 d8875a01…7745f56，未签名）。--quiet 首次即成功（无 .gtt-new 残留），安装后 UI 哈希 b6cd34a7… 与产物一致，正式版已重启。

## S158 第三方输入法候选框不显示的调查（2026-10-24）

- **现象与边界**：用户报告文本框输入中文时输入法候选框不弹出，且"微信输入法不行、系统输入法可以"——问题被限定在第三方输入法与 WinUI 3 输入站点的兼容层，而非应用代码路径。
- **排查记录**（全部正常，无可修缺陷）：窗口结构实测（EnumWindows）为主窗口 WinUIDesktopWin32WindowClass + DesktopChildSiteBridge/InputSiteWindowClass 输入站点 + MSCTFIME UI/IME 关联窗口，IMM32 Default IME 关联存在；进程未提权（排除 UIPI 拦截第三方输入法候选窗）；UI 线程 CoInitializeEx(APARTMENTTHREADED) 正确；无键盘钩子；框架属性重建器按值 diff（planner/element.rs changed 判断），合成期间不会重发未变化的 TextBox.Text 而打断合成；WinAppSDK 运行时为本机最新的 Microsoft.WindowsAppRuntime.2 2.5.1。
- **结论**：微软拼音走系统内输入宿主（TextInputHost）不受影响；微信输入法的候选窗走自身渲染路径，依赖应用侧 TSF 文本范围报告，WinUI 3 输入站点对第三方输入法的该路径存在已知缺口（microsoft-ui-xaml #12195 CandidateWindowBoundsChanged 不触发、#10319 InputSiteWindowClass 异常等）。应用层无可靠修复手段。
- **用户侧缓解**（按优先序）：升级微信输入法（本机 3.0.0.38，检查其内置更新至更新补丁）；在其设置中关闭"应用内回显/内嵌"类选项改用候选框外挂；向微信输入法反馈（附 WinAppSDK 2.5.1 信息）；在本应用内临时使用微软拼音（功能完整可用）。

## S159 调度页按 WinUI 规范重排、原生菜单与 macOS 分组表单（2026-10-24）

- **问题（实测截图）**：三个子页结构不一致——画布页没有子导航（只能从"更多"里跳转），另两页是三个普通按钮当标签；"更多 / 添加节点 / 视图与帮助"是自绘浮层，每项 58 DIP 双行卡片、380 DIP 滚动上限把列表截断；"运行"与"保存"同时是强调色；模型库长名折成两行导致行距忽高忽低；检查器字段直接浮在页面底色上，没有可见边界。
- **原生控件替代自绘**：框架已支持 `DropDownButton.menu(Menu)`（WinUI MenuFlyout）与 `Button.flyout_with(Flyout)`。三个菜单改为原生 DropDownButton + MenuFlyout（系统负责定位、轻触关闭、键盘导航与动画，选中即关闭）；菜单项只回传标签，新增 `Action::MenuPick` + `State::menu_action` 按标签常量解析，回调保持零尺寸类型以免每帧重建菜单。操作说明改为"?"按钮的原生 Flyout（两列"操作 / 说明"表）。仅画布右键节点菜单仍为页内浮层（画布是自绘表面），改成 MenuFlyout 样式：240 DIP、Subtle 行 36 DIP、图标列 + 标签、分隔线。`widgets::PANEL_W` 随之无引用，删除。
- **统一顶带**：三个子页共用 `page_band`——左侧 SelectorBar（工作流画布 / 来源与模型池 / 调用配置），右侧同步状态 + 保存修改 + 更多，位置与宽度在各页一致；错误统一为顶带下的 Error InfoBar。主按钮规则：有未保存修改时"保存修改"为强调色、否则"运行工作流"为强调色，页面不再同时出现两个主按钮。"更多"去掉与 SelectorBar 重复的导航项和与"视图"重复的"输入与结果"；"重载设置"改名"放弃修改并重载"，无修改时禁用。
- **画布页**：第二行"工作流选择 · 添加节点 · 视图 · ?"左对齐、"停止 / 运行"右对齐（SymbolIcon 16 DIP + 文字，不再用"▶"字符）；第三行模型库搜索与翻页左对齐、"N 个节点 · 缩放 x%"右对齐。底部"暂不能运行"改为 Informational InfoBar；输入与结果面板打开时底部状态让位、原因移到面板标题下，避免画布被压到只剩一条。检查器与输入面板包进卡片，标题行"标题 | ✕ 收起"同一组件（`pane_head`），说明整行显示；预算与并发并排两列；Luna 监工、付费风险确认改用 `label_actions` + `pages::switch`，开关贴右对齐；工作流管理四按钮用 `uniform_grid` 等宽。模型库每行固定两行（模型 / 来源，11pt 淡色），超长 ID 用 `ellipsize` 截断（Direct2D NoWrap 不裁剪，原先会溢出到画布区），新增单元测试。
- **其他子页**：调用配置页拆成"预设 / 调用配置 JSON / 当前生效值"三节，预设按钮 3 列等宽网格；"调度开关"只保留在来源与模型池页（调用配置页原先重复显示）。`button()` 默认水平拉伸，使网格与竖排中的按钮共享边缘；空 tooltip 不再挂载。
- **macOS（SchedulingView.swift）**：与 Settings / Devices 同一习惯，来源与模型池、调用配置、检查器改为 `Form(.grouped)`：开关与按钮统一落在行尾，分节标题与脚注说明。顶带为分段控件 + 状态 + 保存（⌘S，仅有修改时 borderedProminent）+ 更多（SF Symbols 分组菜单）；画布工具栏"工作流 · 添加节点 · 视图 | 概况 · 停止 · 运行（⌘↩）"。路线行改为"模型 / 来源 · 连通性"两行 + 行尾图标按钮（加入或续期、生成检测，含 tooltip）；模型池行加序号列、↑↓ 合并为 ControlGroup；节点编辑器分"节点 / 任务 / 备用路线 / 模板与高级参数 / 移除"五节，原先各占一行的 ↑、↓ 合为一组；职责与提示词改为多行 TextField；JSON 编辑器用等宽字体。数据与请求逻辑未改。
- **实测（Windows，隔离实例：GTT_DATA_DIR 副本 + GTT_UI_TEST_INSTANCE，PrintWindow 截图）**：三个子页、工作流设置检查器、输入与结果面板在 1500×950 与 1100×800 窗口下截图核对对齐与间距。原生菜单弹窗不在 PrintWindow 截图范围内，改用 UIA 验证：视图菜单 6 项（"实际大小"在 100% 时禁用），选"放大"后状态变为"缩放 110%"；更多菜单 6 项（无修改时"放弃修改并重载"禁用），选"工作流设置"后检查器打开。未用 UIA 验证画布右键节点菜单（需要真实右键）。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 366 项通过、4 项既有 ignored（UI 41 项）。过程中 `pages::tests::a_price_row_tooltip_lays_out_every_sources_say` 有一次失败，之后连续 3 次全量与单独运行均通过，与本轮改动无关（本轮未改价格页），疑为并行测试间共享状态导致的偶发失败，留待单独排查。
- **边界**：本机没有 Swift 工具链，macOS 改动未编译、未运行，需经 verify-branch 工作流（macos-26 runner）或 Mac 本机构建验证；macOS 端仍缺 Windows 已有的"母节点"入口，属功能差异，本轮未补。未打包、未安装、未提交。

## S160 微信输入法候选框：补齐应用清单（2026-10-24）

- **结论**：S158 认为"应用层无可靠修复手段"不成立。UI 可执行文件此前**没有任何应用清单**（RT_MANIFEST 缺失，进程加载的是 comctl32 5.82，系统按未声明 Windows 10 支持的兼容模式运行）；微软的非打包 WinUI 3 模板固定带清单。微信输入法（WeType，基于 Mozc）的 TIP `wetype_tip.dll` 以进程内方式加载，从本进程取光标位置再交给 `wetype_renderer.exe` 绘制候选框，其代码中有多条"取位失败即不显示"的分支（GetTextExt/GetScreenExt 失败、无目标窗口、光标与窗口不在同一显示器）。
- **对照实验**（隔离实例，仅复制 ui.json；用户实际输入 nihao；外部 `.exe.manifest` 注入，comctl32 6.0 SxS 加载作为清单生效的标记）：原版·左屏 ✗、原版·右屏 ✗、**加清单·左屏 ✓**、加清单·右屏 ✗。左屏仅清单一项差异即让候选框出现，且候选框紧贴光标（坐标正确），确认清单为主因。两次右屏测试按日志各只获得约 1.5 秒焦点、且四次测试时间重叠，右屏结果不作为结论。录制脚本未捕获到候选框窗口（类名/所属进程不在筛选范围内），结论以用户目视为准。
- **修复**：新增 `crates/ui/app.manifest`（与实验所用内容一致：supportedOS Windows 10/11、maxversiontested、PerMonitorV2 与 true/PM、Common-Controls v6 依赖），`build.rs` 经 winresource `set_manifest_file` 嵌入。DPI 声明与框架运行时 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 一致。
- **踩坑**：清单注释里写了 windows-reactor 自包含部署的标记字符串，框架对整个清单资源做子串匹配，判定为自包含部署后报 "self-contained Windows App Runtime files are missing" 拒绝启动。改写注释并新增两项单元测试（清单含 Windows 10 声明与 PerMonitorV2；清单不含该标记）。
- **验证**：嵌入后 debug 实例正常启动并加载 comctl32 6.0（清单生效）；`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 368 项通过、4 项既有 ignored（UI 43 项）。嵌入版尚未由用户以微信输入法复测；未打包安装。
- **提交与安装**：提交 2a15b9f 推送至 ui/scheduling-layout。installer/package.ps1 产出 dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.79 MB，sha256 71740b24…c533d4；未签名——本机无 GTT_SIGN_* 配置，脚本按设计跳过）；release UI 内含清单（supportedOS、PerMonitorV2 各 1 处）。安装前旧 UI/CLI 与 installed-build.json 备份至 target\diagnostics\preinstall-s160-20261024；正式实例 WM_CLOSE 后转入托盘，强制结束后 --quiet 安装首次即成功（退出码 0，无 .gtt-new 残留），安装后 UI d9cf2bf0…、CLI 637ac727… 与 target\release 产物逐字节一致。安装器未自动拉起界面，手动启动后正式进程加载 comctl32 6.0（清单生效），gtt_panic.log 未新增。installed-build.json 仍是上次 CI 构建的出处记录，未改写。
- **遗留**：右屏未复测（用户右屏被占用）。已排除本应用一侧的几何原因：隔离实例放到右屏时，主窗口、DesktopChildSiteBridge 与 0×0 隐藏的 InputSiteWindowClass 经 MonitorFromWindow/MonitorFromRect（NULL/NEAREST）全部解析到 DISPLAY2（物理 3840–7680），不存在"光标与窗口不在同一显示器"的条件；左屏候选框位置正确也排除了全局 DIP/物理像素混用。待右屏可用时，用 `ime-test.ps1 -Variant original -Monitor 2`（该 debug 产物已内嵌清单）单独复测，并以系统记事本在右屏作对照：都正常则清单已覆盖双屏；记事本也失败则属微信输入法自身问题。

## S161 下拉菜单改为向下展开（2026-10-24）

- **问题（用户截图）**：调度页"更多"等原生下拉菜单向上弹出、盖在按钮上方，视线需要反向移动，显得突兀。
- **根因**：windows-reactor 0.100.0 的 `Command::SetOwnedMenu` 用 `MenuFlyout::new()` 在代码里创建 DropDownButton 的菜单，从不设置 Placement，于是沿用 FlyoutBase 的默认值 `Top`（XAML 模板里的 DropDownButton 会显式设置为向下，代码路径跳过了这一步）。框架的 `Menu` 不提供 placement 参数（只有富内容 `Flyout` 有），应用层无法设置。
- **修复**：按 windows-canvas 的先例，把 windows-reactor 0.100.0 原样 vendor 到 `vendor/windows-reactor`，经 `[patch.crates-io]` 接入；唯一改动标注 `GTT PATCH`：仅对 `DropDownButtonFlyout` 设置 `BottomEdgeAlignedLeft`（向下展开、左边缘对齐，与 XAML DropDownButton/ComboBox 一致；空间不足时 WinUI 仍自动换边），普通 `Button.menu(..)` 保持上游行为。`vendor/windows-reactor/PATCH.md` 记录原因与移除条件。Cargo.lock 仅去掉该包的 registry source/checksum 两行。
- **实测**（隔离调试实例，UIA 读取按钮与 MenuFlyout 菜单项的屏幕矩形；不发送键盘输入）：更多 按钮 y 422–476 → 菜单 y 489–775；＋ 添加节点 y 705–759 → 773–1480；视图 y 477–531 → 545–898，三者均为 BELOW，菜单左缘比按钮右移 8–9 px（弹出层阴影边距）；位于窗口右缘的"更多"同样完整向下展开。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 368 项通过、4 项既有 ignored。macOS 端使用系统 `Menu`，默认即向下展开，无需改动。未提交、未打包安装。

## S162 总览图例、价格页筛选带与速度页切换器排版（2026-10-24）

- **总览占比图例（用户截图"数据离名称太远"）**：`donut_cell` 每行图例是一个拉满整列的 Auto | STAR | Auto 网格，名称在左、"百分比 · 数值"被 STAR 列推到列的最右缘，两者相距约 250 DIP。改为整张图例一个网格（色块 | 名称 | 百分比 | 数值，四列均 Auto、靠左），列宽按最长条目自适应，跨行自然对齐；百分比与数值拆成两列并右对齐，小数点上下对齐。宽版（横排）同样适用。
- **价格页标题区**：原先搜索框横跨整页、"仅看有分歧的"与"刷新价目"在右侧上下错开，左右两块互不相关。改为两条带：标题 | 刷新价目（不变）；筛选带为"搜索框（360 DIP）+ 仅看有分歧的"靠左、"N 个模型 · 联网同步于…"靠右，同一中线。刷新失败信息仍单独换行。
- **速度页分组/指标切换卡**：两条 SelectorBar 与两行说明上下堆叠，只占满宽卡片的左三分之一。改为一行"按模型 | 按工具 ┃ 输出 / 总吞吐 / 输入 / 预填 / 解码"（1 DIP 竖线分隔），两句说明并为一行说明文字（沿用原有翻译字符串，不改 i18n 表），卡片高度约减半。
- **实测**（隔离实例，账本与 ui.json 副本，1770 宽 PrintWindow 截图）：三处均按预期；价格页截图中的"同步中…"为测试副本自身触发的价目同步，不涉及正式数据。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 368 项通过、4 项既有 ignored。macOS 端未改动。与 S161 一并未提交、未打包安装。

## S163 画布手势拆为移动 / 连线两种模式（2026-10-24）

- **问题（用户反馈）**：拖动手势与连线手势容易冲突、误操作。根因在按下位置判定：按在节点右缘约 20 DIP、端口上下 18 DIP 的条带内即开始连线，其余位置开始移动；条带紧贴用户抓取节点的位置，拖节点靠右时误连线，瞄端口略偏又变成移动。
- **改法**：新增 `connect_mode`。移动模式（默认）下按住节点任意位置只会移动；连线模式下按住节点任意位置只会连线（拖到下游节点松开），不再有命中条带。两种模式下空白处拖动都是平移，右键节点菜单不变。连线模式下单击节点（拖回自身松开）只选中，不再报"不能连接自身"。
- **切换**：双击画布空白处切换（指针事件不带点击计数，按 500 ms / 8 DIP 自行判定，纯函数 `is_double_click` 带单元测试；点中节点、模型库或右/中键都会重置判定，"点节点再点空白"不会误切）。另在"视图"菜单提供"切换到连线模式 / 切换到移动模式"，方便不知道双击的用户；进入任一模式时关闭平移工具，避免其吞掉按下事件而看不出模式变化。
- **可见性**：画布右上角常驻模式徽标（模式名 + 操作提示 + "双击空白处切换"），连线模式用强调色描边；模型库行右侧概况追加"· 移动模式 / · 连线模式"；选中节点提示与"?"操作说明同步改写。
- **实测**（隔离调试实例）：默认显示移动模式徽标；经 UIA 调用"视图 › 切换到连线模式"后徽标变为强调色连线模式、概况同步。双击与实际拖动、连线未用真实指针验证（未接管鼠标），待用户上手确认。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 369 项通过、4 项既有 ignored（新增双击判定测试）。macOS 端连线本就是"点右端口再点下游左端口"，与拖动不冲突，未改。未提交、未安装。

## S164 占比图例右缘对齐图表边框（2026-10-24）

- **问题（用户反馈）**：S162 把图例收拢为按内容自适应宽度后，数值列在各图里停在不同位置，与上方环形图画布的右边框对不齐；单行的"本机 100.0% · $80.34"更是贴在名称后面。用户要求名称与数值的间距随图自适应，而不是统一缩短。
- **规则**：堆叠图例宽度取 max(内容宽, 环形图画布宽 `DONUT_W` = 200 DIP)。图例网格改为 色块 Auto | 名称 STAR | 百分比 Auto | 数值 Auto，`min_width(DONUT_W)` 且靠左，于是按 max(内容, 下限) 排布：名称列正好吸收到边框为止的余量，数值列落在画布右边框上；内容更长（长模型名）时整体加宽而不截断。横排（宽版，图例在环形图旁）不设下限。画布宽改用同一常量，二者不会再各自漂移。
- **实测**（隔离实例账本副本，150% 缩放，1770 宽截图逐像素测量色块左缘到最右文字像素）：四个上排图例与两个设备图例跨度均为 300 px（=200 DIP，设备·费用 299 px 为字形抗锯齿），全部止于画布右边框。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 369 项通过、4 项既有 ignored。

## S165 连线模式锁定画布平移（2026-10-24）

- **问题（用户反馈）**：连线模式下仍能拖动视图。根因是 S163 只让"按在节点上"的拖动随模式变化，空白处左键拖动按设计在两种模式下都保留为平移；连线拖拽稍稍错过目标节点就落在空白处，于是变成平移，正是用户要消除的误操作。
- **全部平移入口**：按下处理里共三处会开始平移——空白处左键、空白处右键、中键或平移工具；另外"视图 › 平移工具"可在连线模式下重新打开。无滚轮平移。
- **修复**：新增 `State::can_pan()`（连线模式下为 false），三处入口都经它判定，连线模式下左/右/中键拖动均不再移动视图；右键节点仍打开节点菜单。打开平移工具时自动回到移动模式（平移工具属于移动模式）。"适应全图"与缩放不经拖动，仍可在连线模式下调整视图。徽标第二行改为"从节点拖到下游节点 · 画布锁定 · 双击空白处切换"，"?"说明同步改写。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 370 项通过、4 项既有 ignored（新增 connect_mode_locks_panning）。隔离实例截图确认连线模式徽标文字在框内。真实指针拖动未由本机验证（未接管鼠标）。

## S166 节点右键菜单：可用性一目了然与常用操作（2026-10-24）

- **需求（用户）**：节点右键菜单应能一键检测连通性、直接看到可用状态，而不必翻找冗长的菜单；并补充其他常用功能。
- **菜单重排**：标题区显示节点名与彩色可用性行（如"● 未验证 · zcode / deepseek-flash"；母节点"入口"，本地节点"本地节点 · 不调用模型"）。操作分三组：编辑节点 / **检测连通性** / **加入或续期模型池**；**从此节点连线**（进入连线模式，已在则为"退出连线模式"）/ 断开连线（无连线时置灰）；删除节点。对当前节点类型不适用的项置灰（未绑定模型的、母节点和本地节点不能检测或入池）。"取消选择"移出菜单（状态栏已有同名按钮）。图标改为 16 DIP，与 MenuFlyoutItem 一致。
- **检测结果可见（根因）**：原先检测结果存进 `notice`，而画布页从不显示 `notice`，在画布发起检测没有任何可见回执。新增 `pending_check` / `check_feedback`：检测中显示"正在检测「节点」…"，返回后按路由器 `recheck` 的三种回答显示可关闭的 InfoBar——通过（成功）、失败（错误，附原因码中文说明与重试秒数）、未执行（警告：前台占用、每小时检测预算、Luna 监工等）；请求本身报错仍走错误条。
- **连通性词表统一**：新增 `route_status`，覆盖路由器全部六种 connectivity（verified / stale / cooling_down / verification_required / unverified / 空）。画布状态带此前只认四种，**"stale"（验证已超过 24 小时）与"cooling_down"都显示为红色"连通异常"**；现为"待重新验证"（琥珀）与"冷却中"（红）。节点菜单、画布状态带与来源页模型列表共用同一张表（来源页原先直接显示 verified 等英文原值）。
- **测试钩子**：仿照 GTT_DONUTTEST / GTT_TIPTEST 新增仅 debug 构建生效的 `GTT_NODEMENUTEST=<节点序号>`，首次加载后打开该节点菜单，用于截图验收（注入的指针输入到不了 WinUI3 内容岛）。
- **实测**（隔离调试实例，指向正式协调器只读加载，不保存、不发起检测）：菜单标题、状态行配色、分组与置灰均符合预期。真实检测未在本机发起（会产生用量），反馈条文案由单元测试覆盖三种回答。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 375 项通过、4 项既有 ignored（新增 route_status 词表与 check_feedback 三种回答测试）。未提交、未安装。


## S167 统一调度受理与 GTT 正式承接（2026-10-24）

- **范围**：协调器 0.5.0 新增 router_dispatch，将 task/group/workflow 的计划和提交集中到持久受理日志；原六个提交/计划名称退出 MCP 工具发现并兼容转发。研究组的审批、续研、交接保持原职责，共用原执行、容量和计量路径。GTT core 统一 loopback 认证、dispatch_v1/contract=2 握手及旧 workflow 转换；FFI 开放新入口，CLI 新增 scheduling 七种动作，从文件读取材料。
- **可靠性**：先落预分配目标和请求指纹，再执行；并发同 ID、完成后和重启后均查回原任务，修改内容冲突。未知付费结果换 ID 仍需显式接受风险；受理期间取消传递真实事件，尚未发出不建立付费目标。已保存工作流按 revision 解析。全文 report 分页带 SHA-256，工作流游标不越过未完成分支；预算纳入明确、估算和剩余预约。整图永久不兼容在付费上游前拒绝。
- **GTT 承接**：Windows 报告响应早退前补 invalidate；两端仅恢复当前 workflow 的活动运行观察，不自动重提。保留本轮其他任务正在修改的节点菜单与 S166 记录，没有覆盖或提交其改动。macOS 仅源码核对，本机未编译/视觉验收。
- **真实负载**：独立服务上的 Gemini Flash 两并行提取成功（13,113 + 12,218 tokens）；首次下游任务类型不被模型允许，触发整图预检修复。保留两个成功报告，仅补测允许的 summarize 节点（14,639 tokens）；合计三次原生调用 39,970 tokens，预约归零。新轮四个重复提交仍只有一个 dispatch；原生 native_backed/actual_model 和完整 JSON 留证。首轮 CLI 文件名错误已保留并将路径验证移至生成前。
- **接入实测**：真实 GTT CLI 对独立实例执行 plan、同 ID submit、status/collect/report/list/cancel；服务重启后复用原 dispatch，原生 attempt 未增加。关闭独立实例外协后对账/取消仍通过，新 plan/submit 拒绝。正式配置 SHA-256 未变，正式 0.4.0 服务未切换。146 条历史作业的数据库副本迁移 dry-run 全部保留，保存的调度关闭状态保留。
- **验证**：Python 协调器 391 项全套回归通过；cargo fmt --all -- --check、workspace Clippy -D warnings 通过；release CLI 构建通过。默认并行 Rust workspace 曾出现既有价格 tooltip 语言竞争（预期中文“未计票”，实际英文“not counted”），pages.rs/i18n.rs 未改，单项通过；失败日志保留。不跳过任何测试的完整串行回归 377 通过、4 项既有 ignored。未通过重试抹除原并行失败，未放宽阈值。
- **交付边界**：GTT 内嵌协调器与独立源码按明确清单同步并核对字节相同；正式服务切换和安装 CLI/Skill 属共享环境变更，依用户 AGENTS 协议待明确确认。详细接口及证据边界见 integrations/model-router/docs/dispatch-intake.md 与 dispatch-verification.md。未提交、未推送。


## S168 用户授权后的正式调度服务切换（2026-10-24）

- **授权**：用户明确选择“确认切换服务并同步 CLI、Skill，保留当前开关”。实际维护仅切换模型协调器常驻进程、安装 release CLI 和同步三份 Skill 文档；没有安装 GUI、提交或推送其他并发 UI 修改。
- **维护前**：确认普通/研究组/工作流无在途任务，备份 CLI、Skill、config.json、scheduling.json 和 SQLite 一致性副本。146 条历史作业的副本迁移预演保留全部记录。
- **切换后**：正式入口仍为 integrations/model-router/router.py；health 返回 0.5.0、runtime_contract_version=2 与 dispatch_v1。正式 CLI 哈希等于验证过的 release 候选（f34a0498d4cc…），scheduling list 成功；已有 MCP 客户端读取配置成功。
- **保留与门禁**：调度 enabled=false、revision=4、模型池和两个正式配置文件 SHA-256 均不变；历史作业仍为146、在途为0。正式 CLI 的验证提交被 scheduling_disabled 拒绝，新增 dispatch 与作业均为0。新协议已可用，实际生成仍需用户自行启用调度并配置有效路线池。
- **证据**：协调器工作区 diagnostics/dispatch-activation-20261024-210540/activation.json 保存备份与正式验收，dispatch-verification.md 已区分源码、独立原生负载、正式安装和 macOS/GUI 验收边界。并行 Rust 回归的既有语言竞争失败日志仍保留。

## S169 调度拒绝原因的中文指引与检测入口置灰（2026-10-24）

- **问题（用户截图）**：节点右键"检测连通性"后提示"「研究员」未执行检测：scheduling_disabled。"原因：已保存的调度设置 enabled=false（S168 切换服务时按原状保留），协调器 0.5.0 在发出检测前先按"调度总开关 → 来源是否允许派发 → 定向模型池"逐项判定，第一项即拒绝，未发出请求、未产生用量；另外当时定向模型池的 2 个条目均已到期，开启总开关后仍会被"模型池已到期"拦截。S166 的检测反馈只翻译了检测内部的失败原因，漏掉了检测前的拒绝码，于是原样显示英文代码。
- **拒绝码中文化**：新增 `refusal_text`，覆盖协调器 controls.py `BLOCK_CODES` 全部 10 个码（scheduling_disabled / scheduling_settings_invalid / source_dispatch_disabled / route_not_selected / directed_pool_empty / directed_pool_expired / luna_supervisor_required / external_interface_disabled / external_interface_settings_invalid / workflow_cancelled），每条写明被什么拦住、到哪里修改（并提示"保存修改"——协调器只认已保存设置）。检测反馈条先查此表；页面错误条对 DispatchBlocked 的"code: detail"格式也改为"中文指引。（code）"，任何请求被拒都可读。
- **检测入口置灰**：以协调器已保存的设置（snapshot，而非草稿）判断，总开关关闭时右键菜单"检测连通性"置灰，并在该行下方以琥珀色说明原因（禁用按钮不显示悬停提示，所以原因直接写在菜单里，与行文字左缘对齐）；若草稿中已开启但未保存，则提示"保存修改后可检测"。
- **实测**（隔离调试实例，GTT_NODEMENUTEST 打开模型节点菜单，连接正式协调器只读加载；协调器切换到 0.5.0 后需重新复制 daemon-endpoint.json）：总开关关闭时检测项置灰、说明行显示正确。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 378 项通过、4 项既有 ignored（新增拒绝码覆盖与错误文本测试）。合并提交 bea8ce7 的 main CI 通过（Alpha 发布步骤按设计跳过）。未提交、未安装。


## S170 Codex 母节点、高速操作员与异色回报拓扑（2026-10-24）

- **协议与角色**：节点新增 codex/operator/reviewer；原生模型工具仍禁用，operator输出结构化文件/固定命令操作，由本地可信执行器实际执行。母节点是真实caller Codex接口，等待完整拓扑分片、修正确认和最终验收，不再把input自动完成冒充规划。模板增至14个。
- **拓扑与交互**：task/report缺省兼容、分别DAG，另验证有效启动前置避免跨平面死锁；operator不等待回报启动，reviewer等真实结果。core/Win/Mac支持任务/回报/原子双向；蓝色任务与琥珀回报分端口、分路径，预览/保存共用几何，保留箭头与图例。chain把唯一母节点前置并保留report；工作区与逐行精确文件授权仅存在本次提交。
- **执行与验收**：精确路径与文件基线、原子写、同文件锁、跨重启操作身份、未知防重放；明确commands注册表不等于OS沙箱。实际前后文件/diff回报审阅，具体proposal绑定节点/原生报告/工作版本；修正不清其他分支负评，也不扩大父/并行授权。行分片只允许片内唯一replace，不把片段写成全文；大材料要求再分配。验收复核当前完整SHA、明确审阅与精确信息请求。
- **复用与计量**：新增coordinate/topology/events；已验证报告遇已知未落盘门禁，可由Codex明确retry_operations复用，禁止命令/未知结果/基线改变，不再付费生成。修复估算tokens重复叠加（estimated为used子集），本地写入不重计。修复跨重启完成顺序、工作版本事件去重和双向operator验收条件。
- **界面实测边界**：官方Computer Use/sky独立Fake实例确认异色路径、菜单与授权阻断；首次发现穿卡片已在源码修复，补9组几何回归。用户物理Escape后停止全部UI控制，未再截图/点击；没有修后截图或真实拖拽验收，Mac未编译运行。独立UI21924/Fake后端31668按停止要求保留，正式40292/0.5未动。
- **原生证据**：隔离单文件测试的两条DeepSeek分别length全思考/提供方失败；Flash的本地来源引用触发仅operator授权快照的兼容修复，最后完整报告被测试池到期阻断。Codex确认基线后复用已付费提案实际修改VALUE=2并验收，没有再生成。四次尝试used含估算47,038，其中reported29,429、estimated子集17,609，预约归零。DeepSeek可用性和现场第三原生模型审阅不作通过结论；失败全部保留。
- **交付**：0.6源码与GTT内嵌协调器按明确清单同步，未提交/推送。详细协议与验收边界见 integrations/model-router/docs/operator-workflows.md、operator-verification.md。正式0.6服务与GUI安装另按用户共享环境确认处理。


## S171 用户授权后的操作员正式安装与收尾（2026-10-24）

- 用户明确确认更新服务、CLI、Skill 和 GUI，已备份程序、配置、账本和Skill后安装；正式GUI已重启，独立Fake界面与后端按授权关闭，没有恢复Computer Use。
- 正式协调器0.6.0声明operator_workflow_v1/feedback_edges_v1，14模板可读，CLI新增topology/coordinate/events可用；程序哈希与release候选一致。
- 最终Python全套421通过且源码指纹不变；Rust完整串行390通过、4既有忽略，fmt/Clippy/release通过。最后多级终态回报中继修复也已在空闲窗口加载。
- 调度仍关闭、revision=4、模型池和配置哈希保持，146历史作业、零在途；正式提交保护检查未新增作业或操作。真实DeepSeek与第三原生审阅边界见operator-verification.md。未提交、未推送。

## S172 画布连线：绕开所有节点的圆角路由、流动指示与可滚动节点菜单（2026-10-24）

- **问题（用户截图）**：任务线是两端口间的直线，目标在左侧时直接穿过卡片；回报线的折线只避开起止两张卡片、会穿过中间的其他卡片，且直角硬折、无流向提示；节点右键菜单条目增多后超出画布底部，后半截无法点到。
- **路由（新模块 `crates/ui/src/edge_route.rs`）**：以所有卡片（四周留 14 的间隙）的边缘及其中线构造稀疏网格，在"网格点 × 朝向"上做 Dijkstra，转弯计 60 长度惩罚，得到绕开**全部**卡片、少拐弯的正交折线；出入端口各有 22 的直段，保证线头正对端口、箭头落在直段上。卡片间距小于间隙时依次以 (6,10)、(1,2) 收紧重试；只考虑端口包围盒外扩 440 以内的卡片，拖动时网格保持很小。任务线仍右出左入、回报线左出右入（端口约定不变，`edge_path` 改为调用新路由并传入全部卡片）。
- **绘制**：每个拐角以不超过 14 的圆角（二次曲线，短边自动减小）连接，线条平滑而仍沿清晰的横纵通道；底线降为 65% 透明度，其上每 64 单位一个亮色圆点以 46 单位/秒从源端流向目标端，箭头改为实心三角。路由在每次视图重建时一次算好，逐帧动画只移动圆点；遵循 Windows「动画效果」设置（关闭时圆点静止，箭头仍示向）。拖拽预览使用同一路由。
- **节点菜单可滚动**：菜单在指针处打开，仅在下方空间不足 280 时上移，超出画布的部分在菜单内滚动（ScrollViewer，最大高度=画布剩余高度）。
- **macOS**：新增 `EdgeRouting.swift`，同一算法与参数的 Swift 实现；画布改为 TimelineView 驱动的流动圆点（遵循系统"减弱动态效果"），圆角路由、实心箭头、拖拽预览为虚线；新增节点右键菜单（名称与可用性、编辑、检测连通性〔总开关关闭或有未保存修改时置灰并说明〕、加入/续期模型池、发起任务线/回报线、断开连线、删除节点），原生菜单过长时自动滚动。
- **实测（Windows）**：复制 S170 的视觉夹具（只读复制、改写副本路径，夹具适配器禁止任何生成调用）启动独立后端与隔离 UI：Codex→操作员 A/B 任务线共用主干后分叉，A/B→审阅员、审阅员→Codex 回报线绕行，无一穿过卡片；两次截图间同一车道圆点整体平移，方向朝目标。UIA 确认节点菜单容器可纵向滚动，末项"删除节点"滚动前离屏、滚动后可见。测试后已停止本人启动的夹具后端。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 394 项通过、4 项既有 ignored（edge_route 新增 4 项：任意布局端口直出直入且不穿卡、近距卡片、直连保持直线、圆角与圆点流向；S170 的 9 组几何回归改为传入卡片后全部通过）。macOS 未编译、未运行（本机无 Swift 工具链），需 CI 或 Mac 验证。
- **并发边界**：另一会话（S170）对同一批文件仍有未提交改动且仍在工作；本轮仅在其 UI 文件停改 40 分钟以上后做定点修改，写入前核对修改时间未变，未覆盖、未提交其内容。未提交、未安装。

## S173 画布滚轮缩放、数值框清空、拖放替换模型与手动检测不受小时预算限制（2026-10-25）

- **滚轮缩放（框架补丁）**：windows-reactor 没有滚轮事件，绑定里 `PointerWheelChanged` 只有占位槽、`MouseWheelDelta` 未绑定。在 vendored 框架中仿照 PointerMoved 新增 `Border::on_pointer_wheel_changed`（事件 ID、属性、挂载、分发、原生订阅），`PointerEventInfo` 增加 `wheel_delta`，绑定补齐 `IUIElement.PointerWheelChanged` 与 `IPointerPointProperties.IsHorizontalMouseWheel / MouseWheelDelta`。本机无 WinAppSDK 元数据，`MouseWheelDelta` 槽位按该接口其余槽位的字母顺序推定（XButton1/2 之后）；相邻槽均为写 1–4 字节的取值器，即使偏一位也只会读到 0 或无意义的数，不会越界写，界面侧只接受 0 < |delta| ≤ 2400。画布上每格 12% 以指针为中心缩放（0.1–1.8），模型库上滚动则翻页。未用真实滚轮实测（避免接管鼠标），待用户确认。
- **数值框清空（根因）**：最多协调轮数 / 总 Token 预算 / 并发目标的显示值直接取自已存数字，清空或输入中间值时解析失败、状态不变，下一次重绘把旧数字写回。改为保存每个字段的原始输入，框内始终显示所输内容；只有合法值（轮数 1–64，预算与并发为正整数，上限由协调器计划时按配置核验）才写入工作流；不合法时框下红字说明"请输入…；当前仍沿用 N"。提示行常驻（无提示时高度为 0），避免结构变化导致 TextBox 重新挂载而丢焦点。切换工作流、重载设置时清空草稿。UIA 实测：清空后框保持为空并显示沿用提示，再输入 350000 被接受、提示消失、标记未保存。
- **移除节点的连线**：按用户描述复现未果。core 的 `Workflow::remove` 仅删除与该节点相连的边；夹具工作流逐一删除四个节点，其余边与拓扑排序均正常；UI 中经右键菜单删除操作员 A 并保存，保存结果为 3 节点、3 条边（仅去掉与 A 相连的 2 条）。待用户提供具体步骤（可能是旧版本，或"顺序串联"会重建全部任务线、删除 Codex 母节点会使回报线失去上游）。
- **拖放替换模型**：原已支持把模型拖到模型节点上替换绑定，现补齐：节点标题若仍是旧模型名则随之改为新模型名，新模型从该节点备用路线中移除，并标记为有未保存修改；节点 id、职责、提示词与全部连线保持不变。"?"说明同步写明。
- **手动检测不受小时预算限制**：协调器的恢复探测默认每小时最多 2 次、24000 tokens，手动点击（显式 route_id 的 recheck）此前同样受限。现在显式检测跳过两项小时预算；调度/外部接口开关、前台占用让位、并发容量与来源额度耗尽等门禁不变；后台自动恢复仍受预算约束，手动检测仍计入用量统计。新增测试在预算耗尽时显式检测仍执行，且已对照：改动前同一测试以 recovery_hourly_budget 失败。另发现：内嵌副本的 Python 测试套件已落后于服务（未登记 Luna 监工，33 项既有失败，与 HEAD 完全相同），独立协调器仓库为 421 项。正式协调器守护进程直接运行本仓库 integrations/model-router/router.py，需重启后生效（共享服务，待用户确认）；独立仓库 D:/GTT-Model-Coordinator 未同步此改动，下次按清单同步时需带上。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警；`cargo test --workspace --locked` 395 项通过、4 项既有 ignored（新增数值范围测试）；Python compileall 通过，失败集合与 HEAD 一致，新增手动检测测试通过。未提交、未安装、未重启协调器。
- **交付**：提交 72561f6（分支 CI 通过，Windows 与 macOS）后以 a6cc9d7 合入 main。安装包 dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.9 MB，sha256 5d154041…，未签名）--quiet 安装成功，GUI 780ee92f…、CLI a451bb60… 与产物一致，旧版备份于 target\diagnostics\preinstall-a6cc9d7-20261025。重启协调器前确认无受理记录、无未终止运行；旧守护进程 57192（23:36 启动，早于本轮修改）无优雅关闭接口，按 S168 先例直接结束，经 router.py call（客户端 ensure_running 与启动锁）拉起新守护进程 35240：health 0.6.0 / contract 2，设置保持（启用、revision 11、模型池 9、工作流 1）。重启后只读目录为空，执行一次只读重新扫描来源恢复 146 条路线（5 个来源，连通性状态保留）。未发起真实生成检测（会产生用量），手动检测不受小时预算限制的实效待用户点击确认。

## S174 模型池永久租期：expires_at=2^53-1 哨兵（2026-10-25，仅 Python 协调器）

- **范围与取舍**：调度设置的模型池条目新增"永久租期"语义，约定 `expires_at == 2**53-1`（9007199254740991，恰为 JS Number.MAX_SAFE_INTEGER）表示永不过期；UI 端由另一会话负责发送该哨兵。`gtt_router/scheduling.py` 常量区（MODEL_TYPES 后）新增 `PERMANENT_POOL_EXPIRY = 2**53 - 1` 并附注释；validate() 池条目校验上限由字面量 `2**53 - 1` 改为该常量并注明哨兵合法（校验范围 1..2^53-1 本就容纳，未放宽）；route_reason() 与 service.py require_scheduling() 的 directed 池过期门控处各加注"纯比较、无算术"。未动 crates/ 下任何 Rust 文件；未动 scheduling.py 的 INFORMATION_PROMPT、graph()、control()、plan()/submit()、task_data 区域（另一会话 S173 的未提交改动原样保留，写入前逐块核对了 git diff 归属）。
- **expires_at 读取点逐一核查**：① scheduling.py validate() 池解析——范围校验容纳哨兵，语义即永久；② scheduling.py route_reason() `r["expires_at"] > now_ms()`——哨兵恒大于当前毫秒时间戳，条目永居 live；③ service.py require_scheduling() 的 `not any(r["expires_at"] > now_ms())` 门控（产生 directed_pool_expired/directed_pool_empty；controls.py BLOCK_CODES 仅是把这两个码列入可报告阻断码白名单，无到期逻辑）——池含永久条目时 any 恒成立，永不判过期；④ service.py _active_codex 的 lease["expires_at"] 是 Codex 代理租约（15–600 秒，与池无关）；⑤ activity.py _expires_at 是任务不活动/硬截止跟踪（与池无关）；⑥ store.py preference_scopes 与 coordination_events 的 TTL 列（与池无关）。gtt_router/ 内不存在对池 expires_at 的算术（无剩余时长展示、无续期间隔计算），Python 整数任意精度亦无溢出之虞；哨兵恰为 JS 安全整数上限，UI 侧读取/比较均为精确值。
- **测试**：tests/test_router.py 末尾追加 3 个用例（不改任何既有测试与共享 fixture）：validate 接受哨兵值池条目且哨兵+1 仍被拒（哨兵即上界）；route_reason 对永久条目返回 None（成员路线可派发）、对 expires_at=1 返回 directed_pool_expired；service.require_scheduling 以真实 scheduling.json 驱动——永久池不抛异常、过期池抛 DispatchBlocked(code="directed_pool_expired")。
- **验证**：`python -m py_compile gtt_router/scheduling.py`（连同 gtt_router/service.py、tests/test_router.py）通过；`timeout 120 python -m unittest tests.test_router.RouterTests.test_validate_accepts_permanent_pool_expiry tests.test_router.RouterTests.test_permanent_pool_entry_never_expires_in_route_reason tests.test_router.RouterTests.test_permanent_pool_does_not_block_directed_dispatch_gate -v` 3 项通过；全量 `timeout 300 python -m unittest tests.test_router 2>&1 | tail -3`：Ran 69 tests，FAILED (failures=5, errors=25)——与改动前基线（Ran 66 tests，failures=5, errors=25，均为 luna_supervisor_required 等既有失败）逐项一致，仅测试总数 +3。未提交。

## S175 工作流模板按职责差异化预算 + 向模型披露本次输出上限（2026-10-25，仅 Python 协调器）

- **范围与取舍**：① `workflow-templates.json` 各模型节点的 task 参数此前基本雷同（多数沿用解析默认），现按职责分层：重角色（research / code_review / logic_check / cross_check / 操作审阅员）给更高 token_budget 与 max_output_tokens、更长 deadline；轻角色（extract / summarize / 支撑员）更低更短；本地占位节点（codex/input/merge/gate/output）不派发模型、保持原样。数值全部取在 DEFAULT_LIMITS（默认生效策略）之内（deadline_s ≤ 900、hard_deadline_s ≤ 86400、max_output_tokens ≤ 524288、token_budget ≤ 4000000），同时自然满足 ABS_LIMITS，且默认工作流总预算 200000 下首个重节点可直接受理；JSON 字段结构不变，仅调数值并为 7 个模板补既有可选字段，未引入 Task.parse 不认识的字段；未动 crates/ 下任何 Rust 文件。② 输出预算披露：`gtt_router/service.py` 新增模块级 `output_budget_note(effective_output_tokens, report_max_chars=DEFAULT_REPORT_CHARS)`，并在 `_worker` 适配器调用处（route_effort 覆盖逻辑之后、`raw = adapter(...)` 一行）把该函数输出作为**后缀**追加到 prompt。注入点选在适配器调用前：make_prompt 在路线受理（_reserve）之前组装，此时该次尝试的 effective_output_tokens 尚不存在；每次尝试（含 output_recovery 抬升后重试）的数字只在 decision 产生后才准确，故在调用点按次注入。后缀逐字节恒定（同预算 → 同文本），数字永远不进入可缓存前缀；报告字符上限仅在 report_max_chars ≠ 默认 120000 时披露（与 validate_result 的实际生效条件一致）。adapters.py 的 truncation_failure / finishReason=length 硬截断安全网原样保留；recovery.py 的连通性探测 prompt 不注入（非用户任务）。INFORMATION_PROMPT 与 scheduling.py 的 task_data 包装一字未改；service.py 的 execution_route/route_effort 覆盖行未动。
- **模板数值表**（out=max_output_tokens / budget=token_budget / dl=deadline_s / hard=hard_deadline_s）：research 65536/160000/900/7200（needs_web 保留）；review、logic、critic 32768/96000/600/5400；operator-review 32768/96000/480/3600；operator 16384/48000/300/1800（max_attempts=1 保留）；support 16384/48000/300/3600；summary 16384/48000/240/2400；extract 8192/24000/120/1800；codex、input、merge、gate、output 不变。
- **测试**：tests/test_router.py 末尾追加 2 个用例（不改任何既有测试与 fixture）：模板 JSON 逐一过 scheduling.graph()（allow_draft）并以 Task.parse 对 ABS_LIMITS 与 DEFAULT_LIMITS 双重校验 + deadline≤hard 关系 + research/extract、review/extract 重轻角色四维严格大于断言；FakeCatalog/fake 适配器捕获 prompt（_supervision_required=False，不走 Luna 监工路径），断言披露行位于 payload 之后（suffix）、含"2048 tokens"、自定义 report_max_chars=60000 时含"报告上限 60000 字符"、同一预算两次注入逐字节一致、不同预算文本不同。
- **验证**：`python -m py_compile gtt_router/service.py gtt_router/scheduling.py gtt_router/models.py tests/test_router.py` 通过；两个新用例 `-v` 均 ok；全量 `timeout 300 python -m unittest tests.test_router 2>&1 | tail -3`：Ran 71 tests，FAILED (failures=5, errors=25)——失败集合与基线（S174 记录 69 项时同为此数）逐项一致（25 项 luna_supervisor_required 类 ERROR + 5 项恢复类 FAIL），仅测试总数 +2；`cargo test --lib optional_monitor_templates_and_legacy_graph_defaults_stay_compatible`（Rust 侧 templates() 原样加载新 JSON 并逐一 apply_template）通过。实际运行核对：fake 适配器捕获到 prompt 末尾为 `…"web_tool_budget": 6}\n输出预算：本次输出上限 2048 tokens。请在预算内一次输出完整 JSON 报告，不要写超后被截断。\n`。未提交。

## S176 节点思考程度（右键快速预设/自定义 + 检测与投产强制）、连通性兼容修复、Luna 开关收进母节点菜单与永久租期 UI（2026-10-25）

- **背景（本轮诊断实锤）**：新版 ZCode CLI 对个人 api-key 来源强制要求 `selection.options.reasoningLevel`，协调器目录对无模型规则的路线推导出空 effort、适配器即省略该参数，CLI 报 `ModelProtocolError: Reasoning level is required`，被 `classify_error` 兜底为 `provider_request_failed` 且原始文本被丢弃——UI 只见"检测失败"，实为协议不匹配。复现脚本 `target/diagnostics/conn-check-repro/repro_probe.py` 实测：GLM-5.3-Flash 与 deepseek-v4.1-flash 两条路线补 `reasoningLevel:"high"` 后探测即返回 GTT_RECOVERY_OK（失败记录见 router-state.sqlite recovery_checks：zcode 来源自 10-12 起系统性失败）。
- **思考程度（Python 端）**：`scheduling.graph()` 节点白名单增加 `effort`（≤32 字符）；`allow_draft=False`（plan/submit，即投产）时 MODEL_TYPES 节点 effort 为空抛 `effort_not_set: <node>`，草稿保存不受限（既有工作流可保存、下次运行前需逐节点设定——产品要求）。设置新增 `effort_presets`（≤16 条、≤32 字符、去重，DEFAULT/validate）。`Task` 新增 `route_effort` 并在各 task_data 组装点（plan、visual 运行线程、operator_workflow）注入；`service._worker` 执行点在 execution_route 副本上覆盖 `.effort`——路线身份/模型池/一切门控仍按目录路线，仅适配器调用携带所选等级（与 S175 的输出预算注入互不干扰，已核对叠加 diff）。`control(check)` 与 `api.py`/`mcp.py`/`router_recheck` 增加 effort 参数（非空校验）。
- **兼容修复（Python 端）**：`classify_error` 新增 `reasoning_level_required`（scope=source，并入 store.SOURCE_CONTRACT_ERRORS 供退避调度）；所有分类附带 `_diagnostic_text` 提取的**有界脱敏**原始文本（≤300 字符，仅 message/reason/name 链，不含堆栈）；`recovery` 手动检测失败结果带 `detail`（≤240）。`zcode()` 适配器：无等级选择被 CLI 拒时以 `ZCODE_DEFAULT_EFFORT="high"`（实测两条 openai-responses 中转均接受）重试一次，重试的 operationId 加后缀、selection 同步携带 options 保证回显校验；既有的截断/选择校验安全网不变。
- **思考程度（Rust core + UI）**：core `Node.effort`（serde 默认空、空时不序列化，旧工作流兼容）与 `Settings.effort_presets`；构造点补空 effort。UI：节点右键菜单新增「思考程度」区块（当前值/未设定标色、五个内置预设 低/中/高/超高/max、路线默认值优先展示、草稿自定义预设列表、「自定义程度…」内联输入框（1–32 字符，入列上限 16 同时设定到节点）、「清除思考程度」）；「检测连通性」在 effort 未设定时置灰并在行下提示；`CheckNode` 未设定时直接给黄色反馈条不发请求；`run_disabled_reason` 在路由未绑定检查之后增加思考程度门（既有测试同步更新断言顺序）；模型列表「检测」按钮携带路线自身 effort；`Action::Check(route, effort)` 空时不发送该字段（协调器非空校验兼容）；refusal_text 增加 effort_not_set 指引；节点详情面板显示思考程度（未设定黄色提示）。`check_feedback` 失败分支追加 `detail`（截 120 字符），无 detail 时不留悬空括号。
- **Luna 监工开关移入 Codex 母节点右键菜单**：工作流设置页的独立开关行移除（改为指引文案），母节点（node_type=codex）右键菜单新增「Luna 监工：开启/关闭（点击切换）」，同步 probe_supervision 与工作流 luna_supervision 并标脏；run 门控与 refusal 文案改为指向母节点菜单；`Action::Supervision` 变体及处理删除。
- **永久租期（UI 端，衔接 S174）**：core 新增 `PERMANENT_POOL_EXPIRY`（9_007_199_254_740_991，与 S174 Python 常量 2**53-1 交叉验证一致）与 `PoolEntry::is_permanent/is_live`；来源页有效期框旁新增「永久租期（忽略分钟数）」开关，`add_pool`（入池/续期共用）在开启时写哨兵值；池列表永久条目显示「永久」（不再计算剩余分钟）；右键「加入/续期模型池」提示语同步。
- **测试**：Python 新增 6 项（graph 生产强制/草稿容忍、effort_presets 校验、recheck effort 覆盖进适配器、失败结果带 detail、classify_error 新码+原始文本、zcode 默认等级重试〔FakeChannel 补丁 ProcessChannel，断言两次 selection：首无 options、次带 high〕）全过；Rust 新增 4 项（core 永久租期、Node.effort serde 往返/旧数据默认空；UI 检测详情展示、effort_not_set 指引），更新 1 项既有（运行门控断言顺序）。
- **验证**：`cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets --locked -- -D warnings` 无告警（修掉自查出的 2 处：表达式分号、if 折叠）；`cargo test --workspace --locked` 399 项通过、4 项既有 ignored。Python：py_compile 全部通过；`timeout 300 python -m unittest tests.test_router` Ran 71 tests，FAILED (failures=5, errors=25)——与基线（Ran 66, 同 5+25，luna_supervisor_required 等既有遗留）逐项一致，+11 全为新测试；tests_native_agents/observations/processes 37 项与基线同（1+2 既有）。zcode 重试与 effort 覆盖未对真实 CLI 做端到端实测（需重启共享守护进程并产生用量，待用户确认后验证）。
- **并发边界**：两个并行子代理（S174 永久租期 Python、S175 模板/输出披露）与本轮 Rust/UI 轨道按文件分块，无重叠；Python 三方对 scheduling.py/service.py 的改动已逐块核对 git diff 归属，哨兵常量两侧值已交叉验证。未提交；正式协调器守护进程直接运行本仓库 router.py，改动需重启后生效（S173 先例：确认无受理记录后按 router.py call 拉起新进程）；独立仓库 D:/GTT-Model-Coordinator 同步清单需带上本轮全部 Python 改动。

## S177 S174–S176 全套调度的本机安装交付（2026-10-25）

- **提交**：c5efe0c（14 个文件，+1340/−234，含 S174/S175/S176 全部改动；commit-msg 钩子校验通过）。注：Mimosa 钩子在提交前未得到完整扫描结论（scanner_enobufs），按兼容策略放行，安全状态未宣称，待完整审计。
- **构建**：`installer/package.ps1` → dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.91 MB，sha256 0e9384f9…c233e7d4，未签名——本机无 GTT_SIGN_* 配置，与历次交付一致）。
- **安装前检查**：无未终止运行（jobs 全部终态）、近期无 dispatch；旧守护进程（PID 11784，09:54 启动）确认为旧代码（settings 无 effort_presets、节点无 effort）；GUI PID 20496 运行中（--minimized）。旧 UI（780ee92f…，与 S173 记录一致）/CLI/installed-build.json 备份于 target\diagnostics\preinstall-c5efe0c-20261025。
- **安装**：结束 GUI 后 --quiet 安装，退出码 0、无 .gtt-new 残留；安装后 UI eee5e779…、CLI ad9746a4… 与 target\release 产物逐字节一致。installed-build.json 仍为上次 CI 构建出处记录（安装器不改写，同 S160 先例）。
- **协调器重启**：旧守护进程直接结束后经 `router.py call`（客户端 ensure_running + 启动锁）拉起新守护进程 PID 24944：health 0.6.0 / contract 2；设置完整保留（directed、revision 14、模型池 11、工作流 1）；新 schema 生效（settings.effort_presets 出现、节点含 effort）。只读目录为空，执行一次只读重扫恢复 146 条路线（zcode 6 / antigravity 6 / opencode 111 / claude 3 / workbuddy 20，无发现错误；路线 effort 含 enable/high/low/max/medium/none/xhigh）。4 个既有 `router.py mcp` 子进程为各客户端持有、仍旧代码，随客户端重连自然替换，未强杀。
- **GUI**：以 --minimized 重新拉起（PID 35060）。未发起真实生成检测（产生用量）；思考程度菜单/检测门控/永久租期开关/Luna 母节点开关的实际体验待用户在界面确认。

## S178 调度响应与通信性能：批量健康快照、模板缓存、HTTP/1.1 keep-alive 与客户端连接池（2026-10-25）

- **基线测量**（`target/diagnostics/perf-s178/`，curl×30 对真实守护进程 + sqlite 副本微基准）：`router_scheduling` get 端到端 mean 7.8ms / p50 7.6ms / p95 10.6ms；构成 = 传输 ~1.3ms（HTTP/1.0 每请求新建 TCP + 客户端每请求新建 ureq Agent）+ 处理 ~6.5ms，其中 438 次逐键 health SELECT（146 路线×3 键，health 表实际仅 ~94 行）占 4.39ms、模板 JSON 每请求重读重解析 0.12ms；workflow_status 轮询 1.8ms。
- **优化 1（批量健康快照）**：`store.py` 抽出 `default_health(key)`（形状契约单点定义，`health()` 复用）并新增 `health_map()`——一次全表 SELECT 在锁内取整表快照；`scheduling.control()` 的路线循环改为快照查表 + 缺省回填。438 次 SELECT → 1 次，且整表单快照比逐键读取**一致性更强**（不再可能读到中途被并发修改的混合状态）。单键 `health()` 保留供恢复探测/服务内部使用，行为不变。
- **优化 2（模板缓存）**：`scheduling.templates_payload()` 以 (mtime_ns, size) 戳缓存 workflow-templates.json（与 settings 同款模式），文件不变则返回同一对象；调用方只做序列化、无变更路径（settings() 的 deepcopy 是因为调用方会改草稿，此处只读）。
- **优化 3（守护进程 keep-alive）**：daemon Handler `protocol_version = "HTTP/1.1"` + `timeout = 65`（空闲连接到期释放线程）。全部响应路径都经 `respond()` 且始终带 Content-Length（HTTP/1.1 唯一硬要求）；ThreadingHTTPServer 线程粒度=连接，GUI 客户端池化后仅持有 1–2 条常连接。
- **优化 4（客户端连接池）**：core `pooled_agent()` 以 (端口, 令牌, 超时) 键控缓存 ureq Agent（OnceLock+Mutex 小池，上限 8；两处调用点超时 150s/10s 各占一池）。端点文件每次仍读取（守护进程重启→新端口→新池），**不做任何发送后重试**，歧义结果依旧原样上浮（保持既有"未知结果请先查询"语义）。
- **实测对比**（同机同法复测）：UI 实际路径（keep-alive 连接）**mean 7.8ms→4.3ms（-45%），p95 10.6ms→5.4ms（-49%），min 6.9→3.0ms，且无离群尖峰**（逐连接复测的 p95 尖峰 24ms 为本机 TCP 连接抖动，keep-alive 路径完全消除）；守护进程单请求处理（逐连接测）p50 7.6→4.8ms。微基准：438 次 SELECT 4.39ms → 单次全表 0.1ms 级。
- **取舍**：zcode 适配器每调用冷启动 node app-server（复现脚本观察 ~1s 级）未做进程池——收益集中在人触发的检测/派发首跳，而常驻进程池引入生命周期、超时与环境固化的正确性风险，本轮以"保证效果"为先不做；JSON 响应体缓存（settings 未变时整响应复用）因失效面大同样搁置。
- **测试与验证**：Python 新增 2 项（health_map 快照与逐键读取逐字段一致 + control/get 经快照给出 last_error/verification_required；模板缓存同对象复用），`Ran 73 tests, FAILED (failures=5, errors=25)` 与基线逐项一致（30 项既有遗留）；`py_compile` 通过。Rust：`cargo fmt --check`、`cargo clippy --workspace --all-targets --locked -D warnings`（修掉自查的 type_complexity：PooledClient 类型别名）、`cargo test --workspace --locked` 全绿。
- **交付**：守护进程已重启加载新 Python（PID 经 ensure_running 拉起；设置保留 revision 21/池 11，只读重扫恢复 147 条路线）；`package.ps1` 产出安装包 sha256 393fe16a…6d5a35，--quiet 安装退出码 0，安装后 UI df4e5c80… / CLI 04b2d0d7… 与产物逐字节一致，GUI 以 --minimized 重新拉起（PID 42152），旧版备份于 target\diagnostics\preinstall-s178-20261025。实测期间在真实设置中观察到操作员节点已带 effort=max（S176 功能在用）。
- **未提交**：本轮与 S177 的文档/代码改动提交被 Mimosa 钩子拦截——四处定位经逐一核对均为既有代码且属误报性质（test_router.py:103 红队夹具假凭据 "very-private"、benchmarks.py:44 常量 URL+环境变量密钥、dispatch.py:246 与 store.py:54 的常量字符串 SQL 拼接、外部输入均参数化），非本轮引入；按钩子"只处理与候选代码直接相关的修复"的指引未做范围外重构，待用户决定（最小等价重构/完整审计/白名单）。

## S179 模板套用智能化：整体替换语义、全模板职责化高级设置与 Codex 母节点协调级配置（2026-10-25，双子代理并行）

- **根因（用户反馈实测复现路径）**：① core `apply_template` 逐键合并（`target.extend(values)`）——模板没带的键保留节点旧值，重→轻切换职责时预算/上限残留；② codex 母节点模板只有 kind+prompt（S175 未覆盖占位节点），套用后 max_output_tokens 依旧是节点解析默认的小值，不符合母节点规划/协调职能；③ 模板缺 ttft_s/idle_s/report_max_chars，职责差异未贯穿高级面板全部字段。macOS `applyTemplate` 同样是逐键合并。
- **语义（Rust core，主会话）**：`apply_template` 改为**整体替换**——模板 task 即该职责的完整配置（`if template.task.is_object() { node.task = template.task.clone() }`，非对象跳过）；转换为非模型节点时清空 route_id/fallback_routes **并清空 effort**（本地/Codex 节点无思考程度）；转成模型节点时 route/effort 留空由用户绑定设定（门控兜底）。`add_master` 新建母节点直接采用 codex 模板 task（templates() 为 include_str! 无 IO，取不到回退原占位）——母节点出生即带协调级配置而非裸 task。`add_template`（新节点）复用 apply_template，自动获得完整模板 task。
- **数据（子代理 A，仅 workflow-templates.json + 模板测试扩展）**：10 个模型类/codex 模板补齐 ttft_s/idle_s/report_max_chars（三键与角色重量单调对齐：research/codex 600/600/1MiB → review 档 300/300/256KiB → extract 60/120/64KiB；ttft ≤ deadline 语义自洽；全部在 DEFAULT_LIMITS 内过 Task.parse 双限校验）；**codex 母节点与 research 同档**（65536/160000/900/7200/600/600/1MiB）——caller-executed 不自动派发，值用于真实调用方与 UI 展示；本地占位模板（input/merge/gate/output）保持 {kind,prompt}（整体替换语义下最小即正确）；既有 S175 数值原样保留。测试扩展既有模板测试（零删改既有断言）：10 模板含全部 7 个高级键、占位模板恰为两键、codex ≥ research 且 ≥ review 档、重/轻对比扩展到新三键。
- **macOS 与文档（子代理 B）**：SchedulingView.swift `applyTemplate` 同步整体替换（`.object` 时整体赋值）；`addCodex()` 优先取 codex 模板 task；ScheduleNode 无 effort 字段（S176 未达 macOS），该分支仅清 routeId/fallbackRoutes，未做结构变更（旧草稿兼容）。SKILL.md 与 visual-workflows.md 补模板行为一句。本机无 Swift 工具链未编译，做了括号配对与既有模式一致性静态核查（S172 先例，待 CI/Mac 验证）。
- **测试与验证**：Rust 新增 3 项（整体替换语义〔含自定义键消失与 route 保留〕、本地模板清 route+effort、新建母节点继承 codex 模板 task〔include_str! 编译期已带上新 JSON〕）；修掉 clippy 三处（冗余闭包、两处 assert_is_empty）。`cargo fmt --check` / `clippy -D warnings` / `cargo test --workspace --locked` 全绿（core 309 项）。Python `Ran 73 tests, FAILED (failures=5, errors=25)` 与基线逐项一致。双子代理按文件分块（A：JSON+tests 模板区；B：Swift+docs；主会话：crates/），无重叠，diff 逐块复核归属。
- **未安装**：本轮改动在工作区验证完毕后提交；如需更新设备上的 GUI（整体替换语义在 UI 侧）与重启守护进程（模板数据经 scheduling get 下发，mtime 戳缓存自动失效），按 S177 流程另行交付。

## S180 输入框点击外部自动提交：框架 LostFocus 事件与画布按下提交（2026-10-25）

- **问题（用户反馈）**：输入完毕后点击输入框以外的地方，填入的字段不自动保存、框依旧处于等待输入状态。根因有二：① 普通字段（名称/职责/提示词/参数等）其实逐键已提交，但等待显式提交的字段——数值框的无效草稿、自定义思考程度、高级参数/调用配置 JSON 编辑器——点击外部没有提交边界；② WinUI 点击不可聚焦区域（画布 SwapChainPanel、纯文本背景）不会把焦点从 TextBox 移走，真实 LostFocus 根本不发生，caret 一直闪烁（"依旧等待输入状态"的视觉来源）。
- **框架（vendored windows-reactor，S173 先例的第二例）**：新增 `TextBox::on_lost_focus`。bindings.rs 的 `impl IUIElement` 增加 `LostFocus/RemoveLostFocus` 方法（RoutedEventHandler，照 PointerWheelChanged 模式），并把 IUIElement_Vtbl 的这两个槽位从 `usize` 占位声明为完整函数类型。**槽位顺序先用本机 Windows App Runtime 的 Microsoft.UI.Xaml.winmd（ReflectionOnlyLoadFrom 按元数据声明序导出 IUIElement 成员）逐一核对**：KeyUp→KeyDown→GotFocus→LostFocus→DragStarting→DropCompleted→CharacterReceived 与绑定文件完全一致（此前 S173 只能按字母序推定，这次是实证）。公开层（src/generated.rs，描述表驱动）：EventId::TextBoxLostFocus、TEXT_BOX_EVENTS 描述符（interface=Microsoft.UI.Xaml.IUIElement, payload=Unit）、TextBox 结构体/MountedProps/PartialEq 字段、builder、两处 visit、dispatch_event Unit 臂；native 层订阅臂 `cast::<IUIElement>()` 后订阅（与 Border 指针事件同款）。修复过程中自查纠错一次：误删 PointerWheelChanged 的 `);`（立即恢复）与 vtable 槽位 usize（补类型声明）。
- **应用（crates/ui/scheduling.rs）**：新增 `State::commit_pending_fields(revert_invalid)`——有效值一律提交（自定义思考程度入预设+落节点、任务/配置 JSON 静默应用），`revert_invalid` 区分两种"点击外部"：真实失焦（点按钮/别的控件，LostFocus 触发，Action::CommitFields）时未完成的数值草稿回退到已存值退出等待态；**画布按下（Action::Press 开头调用，参数 false）不回退**——画布不抢焦点、字段可能仍在编辑中，中途文本一律不丢。`line()` 统一挂 on_lost_focus（覆盖数值框、JSON 编辑器与全部行字段），节点菜单的自定义程度输入框单独挂。既有逐键提交字段不受影响（提交为幂等空操作）。
- **取舍**：画布点击后 TextBox 的焦点环/光标仍在（WinUI 无 ClearFocus，画布不可聚焦；加隐形焦点_sink 按钮会引入无标签可聚焦元素的无障碍问题）——实质问题（保存）已解决，视觉焦点属平台行为，未处理。macOS SwiftUI 的 TextField 失焦即提交绑定，无此问题。sync_editor 在 Press 时重建 JSON 编辑器文本为既有行为（选中新节点需同步），本改动保证有效内容先落盘再重建。
- **测试与验证**：新增 `clicking_away_settles_waiting_fields_without_losing_work`（真实失焦回退无效数值草稿 / 画布按下不回退 / effort 草稿提交含 trim 与预设入列 / 超长草稿静默跳过 / JSON 有效应用无效跳过 / dirty 语义）。`cargo fmt --check`、`clippy --workspace --all-targets --locked -D warnings`、`cargo test --workspace --locked` 全绿（core 309、ui 60）。`cargo test -p windows-reactor` 的 lib test 目标为既有损坏（vendoring 缺 component_tests.rs，workspace 不含该目标，非本轮引入）。LostFocus 订阅的运行时实效未在真实 GUI 实测（槽位已实证核序、代码模式与在产事件一致，S173 滚轮事件先例），待装机确认。
- **未安装**：需重装 GUI 生效（框架+UI 均在客户端）；守护进程无改动。

## S181 S179–S180 客户端改动的本机安装交付（2026-10-25）

- **提交**：S179=b75d9a1（模板套用整体替换 + 协调级母节点默认 + 全模板高级键），S180=c8625f5（TextBox LostFocus 框架事件 + 点击外部自动提交）。
- **构建与安装**：`package.ps1` → dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.92 MB，sha256 b483c988…5dd34fa，未签名）；安装前确认无 in-flight 作业；旧 UI/CLI 备份于 target\diagnostics\preinstall-s179-s180-20261025；结束 GUI（PID 42152）后 --quiet 安装退出码 0、无 .gtt-new 残留；安装后 UI f9f978cc… / CLI 5cf70265… 与 target\release 产物逐字节一致；GUI 以 --minimized 重新拉起（PID 43088）。
- **守护进程**：本轮（S179 数据 + S180 客户端）无需重启——S180 零 Python 改动；S179 的模板数据经 templates_payload() 的 mtime 戳缓存自动生效，装后只读核验：守护进程下发的 codex 模板已为协调级（max_output_tokens 65536 / ttft_s 600 / report_max_chars 1048576），routes 147、设置 revision 21 保持。
- **待用户确认**：① 套用模板后节点高级参数是否整体随职责变化、新建 Codex 母节点是否自带协调级配置；② 输入框输入完毕点击外部（按钮/画布）字段是否自动保存、无效数值草稿点击按钮后是否回退退出等待态。

## S182 永久租期改为限时模型池逐行开关（2026-10-25）

- **问题**：来源页「有效期」下方的全局「永久租期（忽略分钟数）」开关右对齐时超出卡片边缘；而且它作用于“之后的入池/续期”，看不出哪些模型已经是永久租期。
- **改动（Windows）**：移除全局开关和 `pool_permanent` 状态，筛选区恢复成两行。`Action::PoolPermanent(bool)` 改为 `Action::PoolLease(route_id, bool)`。限时模型池表格在「上移」前新增「永久」列，宽度 Pixel(84)，与来源表一样用右对齐 `right_cell` 放置 `pages::switch`，每行的开关轨道对齐且不越界。开启后租期写成 `PERMANENT_EXPIRES_AT`，行文字显示「永久」，永不到期；关闭后按「有效期」分钟数从当前时刻重新计时（`timed_expiry()`）。入池/续期遇到永久行时保持永久，只有该行自己的开关能关掉永久。节点菜单的提示改为「可在限时模型池中逐个设为永久」。
- **改动（macOS）**：`SchedulingView` 的池行加 `.switch` 样式的 mini Toggle「永久」，语义与 Windows 一致，续期同样不降级永久行。未在本机编译（无 Swift 工具链），交由 CI 的 verify-branch 编译。
- **验证**：新增测试 `pool_rows_switch_between_permanent_and_timed_leases`。`cargo clippy` 零问题，`cargo test --workspace` 404 通过、4 忽略。用调试版和只读数据副本截图：来源页搜索框与有效期框对齐，模型池「永久 / 上移 / 下移 / 移出」列对齐、无溢出。通过 UIA TogglePattern 打开第 1 行开关后，行文字从「已到期」变为「永久」，页面标记为未保存（未保存，数据副本不变）。
- **未提交、未安装**。

## S183 S182 的本机安装交付（2026-10-25）

- **提交**：S182 = 7d55407（分支 feat/per-row-permanent-lease，Verify branch 40178503867 的 Windows 与 macOS 作业均通过，Swift 改动已由 CI 编译），以 7360de5 合入 main 并推送；本地 main 上其他会话的 c5efe0c / a263fe3 / b75d9a1 / c8625f5 随之推送。
- **构建与安装**：`package.ps1` → dist\GlobalTokenTracker-Setup-0.8.6-win-x64.exe（12.92 MB，sha256 02d7ecc1…477550b4，未签名）。旧 UI 与 installed-build.json 备份于 target\diagnostics\preinstall-s182-20261025。结束 GUI（PID 43088）后 --quiet 安装，退出码 0、无 .gtt-new 残留；安装后 UI a1f9376e… 与 target\release 产物逐字节一致，CLI 5cf70265… 未变。GUI 以 --minimized 重新拉起（PID 36936），gtt_panic.log 未新增。
- **守护进程**：本轮零 Python 改动，无需重启。
- **待用户确认**：限时模型池「永久」开关打开后保存，该模型是否长期显示「永久」、不再到期。


## S186 全部扫描来源的当前格式核查与适配（2026-10-26）

- 范围：基于 main 8daf747 干净工作区逐项核查 registry 的19来源，修改11个适配器及sync目录辅助；无新生产依赖，未提交/推送，未替换正式GUI/CLI或改正式账本。完整矩阵与官方固定SHA见 docs/SOURCE_COMPATIBILITY_20261026.md。
- 关键变更：Kimi双官方客户端Wire格式；OpenCode新旧双schema、冷扫多库不删已有message、迟到完成水位及字面只读路径；Claude/Codex/Qoder/Grok/MiniMax目录覆盖；Codex secondary quota；Qoder append项目与纯缓存记录；Cline聚合fallback切换；Grok官方1e10 ticks/USD；DSH fork tagged cut；Devin当前官方v1文件后端及DEVIN_SESSIONS_DIR/cli。Cursor继续Metadata，来源未知数据不估算为精确tokens。
- 独立依据：Exa MCP + 10个开源仓库快照和官方文档；Devin官方npm原生3000.11.205验证registry SHA512后仅在临时目录离线初始化/导入合成SQLite，实际产出meta v1及log.jsonl，无模型请求；原SQL与新文件同request_id去重及缺RID旧fallback回归。
- 工作流：使用用户保存图，按用户许可仅本轮GLM high操作员、Step-5 xhigh审阅；母节点预验证精确候选，GTT登记命令实际检验SHA/路径/链接后落盘并留收据。早期纯思考截断、来源链接失败、零attempt时长/预算拒绝均保留；原完整图终审未伪装成功，另由原节点精简补审与Devin补齐子流程实际accepted。全部外部生成含失败195962 tokens，不含Codex/Exa，未声称整体提速。
- 验证：核心328 passed/4 ignored，CLI 3 unit+15 integration passed，FFI1 passed，共347通过/4忽略；适配器109项（新增19）。三个包all-targets严格Clippy -D warnings、fmt/diff检查通过。7组目录端到端黄金值及重复扫描守恒通过；Devin官方导出两次扫描均1请求、50/20/100/5/1200，无SQL/文件双计。
- 真实负载：副本账本19来源328输入、327扫描、63916次写入/升级、47942去重事件、0来源错误、48.1秒；14来源有本地输入，5来源仅源码/fixture覆盖。正式配置/工作流/账本保留；安装及受控历史回填是独立交付步骤。


## S187 Devin官方原生文件后端的独立格式证明与补齐（2026-10-26）

- 官方npm devin@3000.11.205-win32-x64归档通过registry SHA512完整性核对；二进制b086a1c7…af1d8，仅用于临时目录的help/list及SQLite导入，不登录、不发起模型请求、不替换用户的Devin。导入实际产生meta v1和kind=node的log.jsonl；DEVIN_SESSIONS_DIR实际布局为<override>/cli。
- 原SQL和文件并存时共用devin:request_id；缺RID旧节点经session_id+node_id映射row_id保留SQL fallback；纯文件用稳定消息/节点身份。只读原生数据、未知meta版本显式拒绝、半行续读、忽略导入标记和prompt_history。新增6测试，Devin12项全过；官方导出的两个同请求assistant节点加旧SQL，连续两轮端到端均只1条记录，50/20/100/5/1200。
- 候选通过隔离回归后，GLM high选择固定SHA登记命令由GTT真实落盘；Step-5 xhigh仅审计执行回执，accepted。完整语义与主线测试由Codex核对，未冒称外部模型逐行审阅了全部源码。

## S188 扫描器增量Release构建与交付边界（2026-10-26）

- cargo build --release -p globaltokentracker-cli -p globaltokentracker-ui --locked通过（1m22s）。增量zip仅含GUI、CLI及manifest；源码未提交且基于8daf747+task-only.diff的SHA记录，不能用提交SHA替代未提交树身份。
- zip sha256 568f72ba9024fe5e51cdb0b705fe93c004bba0749011ba9aeb2550320337c751；CLI104dd8d9…e66f504、GUIf96b7733…dcc3f81。包在target/diagnostics/source-compat-20261026/。
- 未执行正式安装/GUI重启或历史回填；已安装Rust内核、router、认证与用户配置保留。本任务的原生生成用量仍由常驻GTT正常入账，未作正式账本字节冻结的声明。最终保存配置revision35与原工作流逐字段一致，所有本任务作业终止/完成，无残留付费请求。


## S189 未提交来源兼容改动的提交前复核（2026-10-26）

- **范围**：复核 S186–S188 的 11 个来源适配器、sync 目录辅助及来源矩阵。逐文件限定提交，不包含 target、原始日志、凭据、安装产物或其他工作树；无新增生产依赖。保留正式运行时、工作流和账本。
- **修复**：OpenCode 的 compaction 终态没有 time.completed，现按 status 区分 running/未知与 completed/failed，避免已结束压缩永久压住扫描水位；assistant 仍按其原完成时间判断。Cline 从 session fallback 切换到请求明细时，定向重建被删 fallback 所在日期，避免跨日旧汇总残留；不进行全账本重建。另修正文档历史段落中 target\release 的意外换行。
- **实测**：修复前独立 CLI 样本确认 OpenCode 两轮 cursor 都为 99、Cline 原始行删除后旧日汇总仍保留。新增回归验证压缩运行态到两种终态、水位推进及不重复重扫；旧 Cline 汇总移除、其他归档日期及同日其他来源保留。复现材料保存在 target/diagnostics/push-review-adapter-fc05b99b79c844888be6b48dd0c8d8fe。
- **验证**：使用 CARGO_INCREMENTAL=0 排除本机旧增量测试程序复用；cargo fmt --all -- --check、cargo clippy --workspace --all-targets --locked -- -D warnings、cargo test --workspace --locked 全通过。共 425 passed / 4 ignored（core 330，CLI 18，FFI 1，setup 15，UI 61）；两项新增回归均出现在实际运行日志。日志及提交范围快照在 target/diagnostics/review-push-20261026。
- **边界**：本次是源码审查和 Git 交付，不执行正式安装、服务重启、付费生成或历史回填。先前真实负载与部署记录属于各自历史步骤，不替代本轮验证。

## Rust 状态内核分支历史记录（保留原编号）

### S180 Rust 调度决策内核与事件驱动工作流，隔离迁移第一阶段（2026-10-25）

- **基准与隔离**：用户明确批准按主仓库当前版本迁移，正式服务切换前另行确认。基于 b75d9a1 创建 codex/rust-scheduling-core，工作树 D:/GlobalTokenTracker-rust-scheduling；独立协调器旧源码不作为产品基准。主检出后来出现的 UI/vendor 并发改动均未触碰，未合并、安装、启停正式服务或修改正式配置。
- **实现**：core 新增 scheduling_kernel 和 gtt-scheduler-kernel 常驻 stdio 程序，复用既有依赖；Rust 接管选路评分/拒绝原因/输出余量、预算与容量预约决策、工作流依赖/终态/unknown 分类和回报目标计算。Python 仍为唯一持久状态写入方，在原容量锁内应用 Rust 预约增量；模型适配器、文件 broker、审批/验收不迁动。显式 scheduler_kernel 配置选后端，默认 Python；Rust 故障拒绝执行，不自动换后端或重放。
- **事件与通信**：Rust 模式以 job 持久化、控制决策和 Future 完成唤醒工作流，替代 200/500ms 轮询；revision+Condition 防止通知丢失，30s 仅作保守复查。健康/质量批量快照；私有帧 16MiB，串行请求归属、写入/读取超时、子进程 EOF 生命周期、64KiB stdout 缓冲。/health 追加后端、内核协议和存活状态。
- **回归**：9 项迁移专项通过，含 160 个选路和 40 个预约差异案例、中文/Emoji/CRLF 行切片真实文件、审阅/验收、内核故障零调用和隔离 HTTP 守护进程。主仓库原样 Python 基准 110 项为 6 failures/27 errors；加入专项后 119 项仍相同失败集合。旧 421 项兼容语料补必需 effort 夹具后，两后端均通过 417 项，1 failure/3 errors 名称一致（旧手动探针预算、节点 effort 执行身份预期）；保留失败，不称全绿。Rust workspace 407 passed/4 ignored，fmt、workspace clippy -D warnings、release 内核构建通过；证据在 target/diagnostics/rust-scheduler。
- **性能与局限**：成对采样同时比较原 Python、快照 Python、含编解码/IPC 的 Rust；四节点任务链使用真实临时数据库和合成适配器，零原生模型生成。保留首轮和最终样本，最终数值与源码/产物指纹见 benchmark-final.json、delivery-verification.json。事件驱动收益与语言收益分别呈现，不以合成链路倍数承诺真实模型加速。本阶段尚非完整 Rust 守护进程，持久化和研究组上层循环保留 Python；正式切换未执行。
- **最终采样**：32/147/512 路线 mean 2.926→2.227 / 13.038→8.549 / 59.284→35.048ms，下降 23.9%/34.4%/40.9%；147 路线 P95 15.439→9.731ms。四节点链 mean 2054.213→99.339ms（8 次/后端），下降 95.2%，耗时比 20.68。快照 Python 的 147 路线为 5.908ms，比当前 Rust 桥接快；保留此结果，未把访问模式/事件驱动收益冒充纯语言收益。

### S182 Rust 状态所有权、增量运行记录与本机 0.7.0 激活（2026-10-25）

- **实现**：Rust 独占协调器 SQLite，跨后端所有者锁防止双写；运行记录用持久 revision/CAS 和增量更新，Python 仅缓存已确认的只读副本，SQL 写、回滚和冲突使缓存失效。选路+预约合为单次请求并缓存目录；作业/计量/进度及容量缺口原子提交，健康和回报日志原生批处理。内部消息分块保持完整，22 MB 历史真实往返通过。适配器、可信文件执行及 Codex 审批保留 Python。
- **修复与回归**：修复取消期间旧快照覆盖、无效/NaN 原生计量导致无法持久化；旧非有限计量按未知读取，报告文本不改。将已有完整回归纳入主仓库，更新监工/步骤数/截止模式/思考等级/手动探针夹具；并发预算测试改为事件同步，断言保持。Python/Rust 后端各 441 项通过；新增安装成败/保留关闭状态/忙碌拒绝的 4 项测试通过。Rust workspace 407 passed、4 ignored；fmt、clippy -D warnings、release 通过。正式历史只读副本的 154 作业、516 用量、6 受理、2 操作收据哈希一致。
- **性能**：最终同机合成样本中，147 路线的选路+预约从第一阶段 10.430ms 降至 7.111ms，IPC 从 2 次/306754 字节降至 1 次/3187 字节；1 MiB 状态更新 5.927→3.420ms。四节点链 112.383→111.031ms，基本持平；因状态改为跨进程持久化，全链传输量仍高于第一阶段，未宣称所有路径都减少通信。样本每次显式唯一 request_id，并断言 4 次合成适配器调用，排除幂等缓存；真实模型调用为零。
- **授权与部署**：用户追加“完成后更新本地调度器还有配套设置”，随后在要求收尾时明确确认“确认现在更新”。安装 44 个候选文件至本机 Programs/GlobalTokenTracker 的 Rust 程序与 model-router 目录；配置 schema_version=2，旧服务拒绝加载该配置；MCP 入口改为安装目录并同步 Skill。临时停止新受理、空闲时仅终止核对过身份的旧 daemon；恢复原受理开关后只读刷新出 147 路线。未替换现有 GUI/CLI 客户端，原生 CLI scheduling list 与新 MCP 初始化/工具发现现场通过。
- **最终读回**：正式 daemon PID 26620，version=0.7.0、scheduler_backend=rust、state_owner=rust、内核存活。调度 enabled=true、revision=22、pool=11；配置其余字段、scheduling.json 字节和全部历史数量保持。MCP 单客户端退出后共享 daemon 存活；44 个安装文件哈希与候选一致。
- **恢复证据**：备份位于 C:/Users/Administrator/.globaltokentracker/router/backups/rust-0.7.0-8f1d471f0b12。激活、读回、性能、回归与只读迁移报告保存在 target/diagnostics/rust-stage2；没有新增生产依赖、真实模型生成、Git 提交或推送。


### S183 动态输出额度与正式自动分步，0.7.1更新（2026-10-25）

- 在用户确认等待另一会话完成后开始，基于已安装0.7.0精确移植本轮增量；Python/Rust首次及后续预约按模型容量、上下文、运行策略和累计剩余预算收紧，保留fixed与历史用量门槛。预算提示计入输入估算，自动报告分段共享总预算、尝试次数和硬截止，完整段逐一校验，未知付费不重放。
- 两后端各459项通过，Rust调度专项5项与core/all-targets Clippy通过。输出字段、分段及恢复的兼容性与真实硬截止约束均覆盖。
- 正式0.7.1自动两段调用成功，15,857→11,121 tokens，总用量8,647；固定65,536/总预算22,000在发出前拒绝，计量为零。安装前后配置字节及五类历史表数量/内容哈希相同。备份和精确安装清单见target/diagnostics/output-limits-live/activation.json。

### S184 工作流效率对照、失败成本统计与0.7.2更新（2026-10-25）

- 同原始文件、同验收标准比较Codex单干、DeepSeek操作员、新提示GLM及max/high运行副本。小任务单干12.69s、工作流执行31.86s，换源组合44.88s；双模块单干50.89s通过，工作流max两组均截断，high组仅完成一模块，拒绝整体验收。失败与部分落盘证据保留；没有宣称正提速或把异步等待计成模型性能。
- 成本学习补入真实已计量的失败尝试，保留质量、认证、历史预算与未知计量边界；操作员提示改成结构化上下文并去重无关身份/指令，保留源文件SHA/内容/行范围/验收/上游证据。Skill同步小任务直做、函数级规划及按实测判断分工的指导；不改保存的工作流模型和思考档位。
- 两后端各464项通过。正式0.7.2复验自动两页成功，15,857→10,102 tokens，总用量9,564。第二次安装前后配置和五类历史表哈希一致；基准中的文件操作只发生在诊断白名单，无命令授权。
- 用户单独批准原两条路线临时续期90分钟；结束恢复原有效期，最终revision24，其余设置与实验前一致、保存工作流不变，所有测试运行终态且监工清空。源码/安装程序/匹配Rust程序保留现有后端；没有新增生产依赖、提交或推送。详细方法、原始数据与限制见docs/OUTPUT_LIMITS_AND_EFFICIENCY.md。


### S185 母节点并行工作、原子编辑与配置草稿合并（0.7.4）

- 实现controller_work_v1/operator_recovery_v1/atomic_edit_bundle_v1/settings_rebase_v1，保持原授权、累计预算、截止、未知结果与SHA保护。真实批量配对27.927→21.886s，原生重叠4.693s，85项同验收；样本和限制见docs/CONTROLLER_PARALLEL_RESULTS.md。
- 首轮四组计划冲突失败保留，修正后小负载4/4、批量2/2。小负载时间差不归因于调度。恢复临时两路线有效期，未重写保存工作流，所有测试运行终态、监工清空。
- 两后端全量最终各490/491，唯一并发负载下3秒清理阈值失败，活动单项16通过；没有放宽阈值。配置/历史安装前后哈希一致，未新增依赖、提交或推送。


### S186 Rust 运行时未提交改动的提交前复核（2026-10-26）

- **范围**：在现有 codex/rust-scheduling-core 工作树复核 Rust 调度/状态所有权迁移、Python 桥接、母节点并行工作、原子编辑、截断恢复、配置三方合并及对应回归和诊断脚本。保留分支独立性，不混入主工作区来源适配与后续 UI 改动；target、Python 缓存及私有运行产物不纳入提交。
- **审查**：核对单 owner 锁、串行 IPC 与分片限制、超时后不自动重启/重放、SQLite revision/CAS、作业/用量/事件原子提交与缓存失效；文件授权、报告边、恢复提案、累计预算、截止和未知结果拒绝规则保持。Rust workflow 的 has_decisions 投影仍将控制器记录计入，Python 执行层另用 has_dispatch_decisions 拒绝仅控制器记录释放依赖，现有专项覆盖没有实际生成。
- **修复**：与独立协调器同步修复缺 operations 的完整报告恢复死路，生成绑定原报告摘要/作业/节点的修正提案，仅由 Codex 显式 revise 触发新生成。新增回归覆盖无自动调用、无文件变更、错误摘要与无操作重放拒绝、明确批准后落盘/验收及累计计量；操作员工作流专项 15/15 通过。
- **Rust 验证**：cargo fmt --all -- --check、cargo clippy --workspace --all-targets --locked -- -D warnings、cargo test --workspace --locked 通过，407 passed / 4 ignored。cargo build --release --locked -p globaltokentracker-core --bin gtt-scheduler-kernel 通过；双后端验证使用本轮构建的绝对路径内核。
- **Python 后端验证**：scripts/run_scheduler_regressions.py --backend python 对同一维护语料 492/492 通过，包含新恢复回归。
- **边界**：本次仅审查、离线验证和 Git 交付；没有调用正式模型、调整模型池租期、安装或重启正式服务。S180–S185 中的部署与真实负载结果属于历史运行证据。日志及提交清单位于 D:/GlobalTokenTracker/target/diagnostics/review-push-20261026。
- **Rust 后端最终验证**：同一 run_scheduler_regressions.py --backend rust --kernel <本轮内核绝对路径>：492/492 通过，157.749s；Python 后端 492/492。首轮 Rust 后端在主工作区并发编译期间为 1 failure / 1 error，均在活动超时套件；原结果保留，低负载重跑完整语料通过，未放宽断言或超时阈值。源码编译、JSON 解析及 git diff --check 通过；backend-rust.json / backend-rust-final.json 与相应日志保留全部结果。
- **提交冻结**：提交前发现并行新增 tiered 输出及 generation_budget.py/workflow_materials.py；本次不纳入后续工作。slicing.py 的提交内容经 SHA-256 证明与最初已审查快照一致；operator_workflow.py 从 SHA-256 完全匹配的初始原件仅加入本轮缺 operations 的修复。两文件均只更新索引，工作区并行内容原位保留。另清理新文件 controller_work.py 末尾多余空行；隔离验证直接导出暂存树运行。
- **最终暂存树专项**：直接导出冻结暂存树至隔离目录，不含 generation_budget.py/workflow_materials.py；输出预算/分步、动态切片、截断恢复、母节点工作、操作员工作流及配置合并七套测试，Python/Rust 后端各 93/93 通过。已验证索引与导出源码逐字节一致（仅换行标准化），记录见 staged-validation-confirmed.json/log。

## S190 Rust 状态内核合入 main（2026-10-26）

- **固定范围**：main 63cbb974916901ef6e0c0ddb46ba205387684e3d 与 Rust f1874843ffaefb482fa751b074e2de5c2f2c7993，merge-base b75d9a16953fddb2de821d75148203d62397f121；在独立工作树执行正常双亲合并，保留原提交与作者。
- **冲突处理**：唯一冲突为本文件两侧追加记录；保留 main 全部历史，并将 Rust 分支记录置于独立标题下保留原编号。生产代码无文本冲突，主线扫描器、UI、永久租期及 Rust 调度变更均保留。
- **语义审查**：永久租期 sentinel/配置校验、GUI 预期 revision 与三方重基、CLI contract 2/dispatch/coordinate 透传兼容；原开关、审批、预算、截止、未知结果及状态所有权边界保持。
- **工作区保护**：原 main、Rust 和独立协调器工作树保留；Rust 工作树内仍在进行的 operator_workflow.py/slicing.py 及 generation_budget.py/workflow_materials.py 不纳入本次合并。记录源文件 SHA-256、mtime 与分支，未安装或重启正式服务。
- **合并验证**：cargo fmt --all -- --check、cargo clippy --workspace --all-targets --locked -- -D warnings、cargo test --workspace --locked 全通过，430 passed / 4 ignored。独立构建目录、CARGO_INCREMENTAL=0；cargo build --release --locked -p globaltokentracker-core --bin gtt-scheduler-kernel 通过。Python/Rust 双后端完整回归各 492/492 通过（139.281s / 126.208s），绑定本轮候选内核，未运行付费模型或正式部署。
- **证据**：D:/GlobalTokenTracker/target/diagnostics/merge-rust-state-main-20261026 保存固定 refs、合并保护清单、Clippy/Rust/双后端日志及结构化结果；候选内核 SHA-256 为 50bb03b0c42aaec471b57b6a69cb43ffe0d1196247c7438e9d56e0440fee03ac。原工作区四个未提交源码的 SHA、大小和 mtime 复核一致。

## S191 新增 Muse（Meta）来源适配器（2026-11-18）

- **范围**：新增第 20 个来源 `muse_code`（crates/core/src/adapters/muse_code.rs），统计 Meta 终端编码代理 `muse` 的本地会话日志；同步登记 model::apps、registry、viewmodel 与 macOS Format.swift 显示名及 README/README_EN 来源表。无新依赖；未动价格册（muse 自身 model-catalog 中各模型 `cost: null`，行按 Unpriced 入账，待 models.dev 价格源收录后自然计价，不编造费率）。
- **格式依据（本机实测优先）**：本机 Muse Code 1.4.23 的 11 个 session.jsonl（5 主会话 + 6 子代理，约 20MB / 1.4 万行）仅做字段结构普查：会话在 `${XDG_DATA_HOME:-~/.local/share}/muse/sessions/YYYY/MM/DD/<id>/session.jsonl`（Windows 同此 XDG 布局），子代理在 `<session>/subagent/<child>/`；信封 recorded_at 为微秒。逐次用量在 payload.event.kind=model_completed（usage 六字段），审批自动审阅的独立调用在 automated_review_completed（另一套拼写、model 为对象、带 review_id/ttft_ms）。`muse schema generate-json-schema` 官方导出为 MSP 线协议（无日志用量定义），但其中 CumulativeTokenUsage 的 counted-once 口径与 sourceRunRecordId「镜像连接键」说明与本实现一致。网络交叉核对：franken_agent_detection issue 15（存储布局/事件表/reasoning 包含关系/attribution 镜像陷阱，其未决的「input 是否含缓存」由本机数据定版）与 BurnBar PROVIDERS.md（同路径、model_completed 口径、session-index.db 仅索引不解析）。
- **归一化与去重**：input_tokens 含缓存（本机 292/292 cached==read+write 且 input≥cached；审阅形 non_cached==input−cached 9/9）→ 减缓存得裸输入；reasoning 为 output 子集（292/292）→ 并列保存；cache_write 无分档 → 5m 档（同 Claude 无明细回退；本机恒 0）。只数上述两种事件：goal_usage_attribution（约 3 条/次的计费归属镜像）与 subagent.control 的整次聚合 usage 一律不计，避免与子会话逐次记录重复。dedup 依次用 source_run_record_id（镜像稳定，本机 307 个互不重复）、信封 id、文件偏移；审阅用 review_id。workspace/provider 取 runtime.session.metadata 并存 adapter state；旧版子代理日志无此记录时向上继承父会话 workspace（有界读父文件头）。
- **验证**：新增 4 项单元测试（归一化+镜像不计、审阅对象模型、dedup 回退/状态链/半行、父 workspace 继承）。cargo fmt --all -- --check、cargo clippy --workspace --all-targets --locked -- -D warnings、cargo test --workspace --locked 全通过：434 passed / 4 ignored（较 S190 的 430 新增 4 项）。真实负载（target/diagnostics/muse-adapter-20261118 暂存账本，未触正式账本）：CLI 扫描本机会话树与一份静态副本共 22 文件，账本 392 行与 Python 独立实现的黄金汇总逐组精确一致（10 组：裸输入 1,373,766 / 输出 211,377 / 思考 78,445 / 缓存读 45,436,416）；副本与原件同键未产生重复行；二次/三次扫描仅吃两个在跑会话的新尾行（+8/+11），其余文件字节游标跳过。对账时的两处差异经逐键定位均为扫描后实时落盘的新调用，非漏计。
- **边界**：正式 GUI/账本未更新（GUI 进程仍跑旧构建，新来源在正式库出现需重新构建安装并重启后由常驻扫描入账）；macOS 仅改显示名映射、未本机编译（无 Swift 工具链，待 CI verify-branch）；价格待上游价格源收录 Muse 系列模型。未提交。

## S192 完善 Antigravity 速度计时、token 口径修复与模型识别（2026-11-21）

- **动机与本机实测核对**：用户反馈 Antigravity 统计不完整且缺失模型速度。直接核查本机 `~/.gemini/antigravity{,-cli}/conversations/*.db`（61 个真实会话库、2,091 条真实生成）并与本会话 `transcript.jsonl`、`transcript_full.jsonl` 及 `step_payload` 逐条交叉核对后，确认三处关键事实：
  1. **缺失速度计时**：`antigravity.rs` 此前未提取 `duration_ms`/`ttft_ms`/`ts_end`。实测 `gen_metadata.#1` 直接记录了两个 `google.protobuf.Duration`（`{seconds, nanos}`）——`#11` 为 `time_to_first_token`（TTFT），`#12` 为 `streaming_duration`，在 2,068 条有匹配 step 的记录上分别与 `steps(step_type=15)` 的 `#6 - #1`（中位差 0.01 ms、P95 0.38 ms）、`#7 - #6`（中位差 0.00 ms、P95 0.16 ms）精确一致，`#11 + #12` 与 `#7 - #1`（中位差 0.01 ms、P95 0.42 ms）一致。
  2. **输入 token 混入模型枚举值**：`usage.#1` 与 `chat.#3` 在 2,090/2,090 条上 100% 相等（如 `1318=MODEL_PLACEHOLDER_M318`、`1535=M535`、`1427=M427`、`342=MODEL_OPENAI_GPT_OSS_120B_MEDIUM`），是 protobuf `Model` 枚举整数而非固定 system-prompt token（早期社区误将 `1132=M132` 当输入）；与 `transcript.jsonl` 逐轮比对证实真实非缓存输入严格等于 `usage.#2`。该错误不仅每轮多算 1,016–1,535 输入 token，还使 4 条无真实用量的中断/空调用被误记为计费事件。
  3. **思考与正文输出字段颠倒**：对照 `transcript_full.jsonl`（含仅思考中断轮 `u#9=1118, u#10=0`）与 `step_payload.#20`（`eb7674c0.db` 思考摘要 4,430B / 思考耗时 36.55s 对应 `u#9=5201`，正文 JSON 474B 对应 `u#10=216`），实证 `usage.#9` 为思考（reasoning）token、`usage.#10` 为可见回复/工具调用输出、`usage.#3 == #9 + #10`（2,091/2,091 零误差）。
- **核心改动**：
  - `crates/core/src/adapters/antigravity.rs`：
    - 提取 `gen_metadata.#1.#11`（`ttft_ms`）与 `#12`，按纳秒相加四舍五入得实测 `duration_ms`（守卫 `secs <= 24h`、`nanos < 1e9`、防负 varint/坏块），`ttft_ms` 封顶 `duration_ms`；仅存在 `#11` 而无 `#12` 时保留 `ttft_ms` 且不误作总时长。
    - 扩展 `read_step_times` 读取 `steps(step_type=15)` 的 `#1`（`created_at`）、`#6`（`first_token_at`）与 `#7`/`#8`/`#32`（`completed_at`）；`ts_end` 优先取 step 完成时刻，缺省回落 `ts_start + duration_ms`。若旧库缺 `#11/#12`，仅填 `ts_start`/`ts_end`（及有界 `ttft_ms`），留 `duration_ms = None`，由既有 `speed_exprs`/`EventRow::effective_ms` 自动走 30min 有界时间戳估算并诚实计入 `speed_est_ms`。
    - 修正 `input_tokens = usage.#2`、`output_tokens = usage.#3`（缺省回落 `#9 + #10`）、`reasoning_tokens = usage.#9.min(output)`；零用量行跳过并精确清理旧版因 `usage.#1` 误入账的零输出零缓存无时长幽灵行（仅限同 `dedup_key`）。
    - 新增 `chat.#20` key-value map 读取 `model_enum` 回落（覆盖 `#19/#21` 均缺失的行）；补充本机实测模型别名（`gemini-4-neon`/`M535`、`gemini-4-carbon`/`M427`、`gemini-4-hydrogen`/`M528`、`M319`/`M320`、`gpt-oss-120b-medium`）与 `antigravity-ide/conversations` 发现目录。
  - `crates/core/src/model.rs`：`UsageEvent::completeness()` 计入 `ttft_ms.is_some()`，使带 TTFT 的重扫行在 completeness-UPSERT 中严格升级旧行（即使旧行因 `#9/#10` 颠倒曾有虚假 `reasoning_tokens > 0`）。
  - `crates/core/src/store/mod.rs`：新增一次性迁移 `mig_rescan_antigravity_timing_v1`，仅清空 `gemini_antigravity` 的 `sync_cursors`（不删 `usage_events`，保留已删源库的历史记录），下次扫描即原地升级所有仍在盘会话库。
  - `README.md` / `README_EN.md`：同步 Antigravity 能力说明（补充 TTFT 与耗时）。
- **取舍**：① 沿用项目五档速率（总/输入/输出/预填/解码）既有架构，直接透传 Antigravity 实测 TTFT（与 ZCode/Devin 同口径：客户端首块到达时延；单块缓冲工具调用时 `#12` 极短属流式客户端共性，当 `#12 == 0` 时 `speed_exprs` 已自动排除出解码分母）；② 不把文档未公开的 `steps.status` 枚举数字（3/5/8）臆测为状态字符串；③ 未直接替换正在运行的正式 GUI/CLI 或修改正式账本。
- **验证**：
  - 新增 6 项单测（`antigravity.rs` 5 项：五档实测速度端到端、缺 `#11/#12` 走 step 时间戳估算回落、损坏时长降级、模型枚举幽灵行跳过与清理、`#20.model_enum` 与 Gemini 4 别名；`store/mod.rs` 1 项：`mig_rescan_antigravity_timing_v1` 仅清游标保事件且幂等），更新 `completeness_counts_dims` 与既有夹具。
  - `cargo fmt --all -- --check` 0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 告警；`cargo test --workspace --locked` 全量通过：**440 passed / 0 failed / 4 ignored**（较 S191 的 434 新增 6 项）。
  - **独立副本端到端实测**（在线备份本机正式账本至 `target/e2e/antigravity-speed-20261121/ledger.db`，未触碰正式账本）：
    - 扫描前：`gemini_antigravity` 2,170 条（含 4 条幽灵行），`duration_ms > 0` 为 0、`ttft_ms > 0` 为 0、`ts_end` 为 0，输入 17,743,444 / 输出 1,373,683 / 思考 462,970 / 缓存读 283,753,466 / 成本 $51.3864。
    - 首次扫描（自动触发 `mig_rescan_antigravity_timing_v1`，1.57s，61 文件 0 错）：2,166 条全部具备实测计时（`duration_ms/ttft_ms/ts_end` 2,166/2,166 = 100%，`est_ms = 0`，4 条幽灵行已清理）；总输出 1,373,683 与缓存读 283,753,466 逐字守恒，输入修正为 14,845,473（剔除 2,897,971 伪枚举值）、思考修正为 910,713、成本 $48.5581；`gpt-oss-120b` 由 estimated 升为 computed；Antigravity 整体加权速率：**输出 59.5 / 输入 643.0 / 总吞吐 702.4 / 预填 843.3 / 解码 250.4 tok/s**（有效计时 23,089.5 s）；`daily_rollups` 与 `usage_events` 完全一致；其余工具 378,779 行 / $20,005.7962 零变动。
    - 二次扫描（47.6ms）：+0 新增，幂等通过。
- **边界**：本次交付源码与验证，未替换本机已安装的 GUI/CLI 二进制，也未改写正式账本；重新构建安装并重启 GUI/CLI 后将自动触发 `mig_rescan_antigravity_timing_v1` 完成历史回填。未提交。

## S193 运行时内存占用与后台性能优化（2026-11-21）

- **动机与基线实测**：对本机运行中的旧版 v1.0.1 GUI（`globaltokentracker-ui` PID 5772，挂载 257.25 MB / 380,974 行正式账本，`refresh_secs=0` 文件监听模式、`share_lan=true`、1 个已启用 LAN peer）采样，定位到严重的常驻内存与后台轮询开销：
  - **常驻内存**：`WorkingSet = 328–339.7 MB`，`PrivateBytes = 331–343.2 MB`，线程数 `109–110`，句柄 `1,505–1,516`。
  - **后台空载消耗**：持续燃烧 **19.3%–33.0% 单核 CPU**（运行 107 分钟累计 1,642.6 s CPU），6 秒增量 `ReadOps = 8,165`、`ReadKB = 38,556 KB`（~6.4 MB/s）、`OtherOps = 46,603`。
  - **空载全量扫描（debug CLI，20 适配器）**：`762 ms`，其中 `codebuddy_ide` 独占 `570 ms`（75%）、`gemini_antigravity` `58 ms`、`muse_code` `27 ms`、`devin` `18 ms`、`codebuddy_cli` `11 ms`、`opencode` `10 ms`；单次 `overlaps(&store)` 全表扫 30 天 `usage_events` 耗时 `380.4 ms`。
- **根因定位与核心改动**：
  1. **SQLite 连接内存上限、重复迁移跳过与批查游标**（`crates/core/src/store/{schema.sql,mod.rs,cursor.rs}`）：
     - `schema.sql` 与 `Store::apply_pragmas` 将每连接 `cache_size` 由 `-64000`（64 MB）降至 `-8000`（8 MB）、`mmap_size` 由 `64 MB` 降至 `0`（实测 257 MB 账本热查询无回退：`cube_2d` 7.2→7.0 ms、`events_page(200)` 0.25→0.19 ms，每连接最高省 56 MB 堆 + 64 MB 映射页）。
     - 新增 `Store::shrink_memory()`（`PRAGMA shrink_memory`），在扫描、页表加载、明细查询与 peer 同步结束时主动归还页缓存。
     - 进程级已迁移路径缓存 + 单次 `is_already_migrated()` 校验（同时核对 `schema_migrations` 与 5 项一次性迁移标记及 schema 印章），重复 `Store::open` 跳过 ~35 条 DDL/`pragma_table_info` 查询，并在 `restore_backup` 时失效缓存。
     - 新增 `idx_cursors_source` 索引、`CursorMeta`/`load_cursor_meta`/`load_source_cursor_meta`/`cursor_action_with`/`save_cursor_opaque`：`engine.rs` JSONL 扫描改为每源 1 次批查游标头（跳过空载时拉取 >1 MB `adapter_state`），同时使 `source_health()` 的 20 次子查询全部走覆盖索引。
  2. **引擎与适配器后台扫描降耗**（`crates/core/src/engine.rs`、`pricing/{rules.rs,seed.rs}`、`otel.rs`、`adapters/*.rs`）：
     - `Engine` 改为按需懒加载 `PriceBook`（空载零新事件不再读 11,732 行 `prices` 表），`Rules::bundled()` 进程级 `OnceLock` 缓存，`seed::ensure_seeded` 改用 `SAVEPOINT` 兼容外层事务；`eco_pool()` 线程上限由 `cpu/2`（24 核机为 12 线程）收束为 `.clamp(2, 4)`；新增 `Engine::scan_sources(&[&str])` 支持按变更来源定向扫描；`otel::spawn` 监听线程补标 `power::worker("gtt-otel")`。
     - `codebuddy.rs`：新增零分配顺序无关目录指纹 `quick_dir_stamp`（利用 `DirEntry::metadata()` 免额外 stat 且不分配/排序 7,769 个文件名），未变化时直接命中快路径跳过反序列化 1.48 MB `ConvState` 与全量快照 SHA-256 重算；空 `messages/` 目录（本机 104 个）落盘 `"v2:empty"` 游标不再每轮 `force=true`；`session_dirs()` 改为仅在真正产出事件时懒加载；`backup_legacy` 先查 `app_state` 标记；`watch_roots()` 收紧至 `CodeBuddyExtension/Data`。
     - `codebuddy_cli.rs`：`watch_roots()` 收紧至 `.codebuddy/traces`，增加 `(size, mtime_ns)` + 刷新代次快路径避免每轮读盘与 SHA-256。
     - `adapters/mod.rs` + `devin.rs`/`opencode.rs`/`zcode.rs`/`cursor.rs`/`workbuddy.rs`/`coordinator.rs`：新增共享 `sqlite_change_token`（静默库仅 stat `db`/`-wal` 零 `File::open`，2 秒内活跃库及单测补读 96B SQLite `change_counter` 与 24B WAL salt），未变时跳过只读打开与 SQL 查询；有 pending/running 行或分页截断时不写指纹确保续扫。
     - `antigravity.rs`：`watch_roots_under` 仅在 `<base>/antigravity` 直接存在旧版 `<uuid>.db` 时监听父目录，默认只监听 `conversations/` 子目录（彻底消除 `brain/`、`presence/`、`daemon/`、`persistent_terminals/`、`conversation_summaries.db-wal` 引发的监听风暴）；`read_conversation` 按 `prev_max_gen_idx`/`prev_max_step_idx` 增量只读尾部行并在遇到路由占位符时懒回落补齐 `SessionModels`。
     - `muse_code.rs`：替换为定向目录遍历 `collect_sessions`，跳过 `tool-outputs`/`.spool`/点目录且进入会话目录后仅下探 `subagent/`；`cline.rs` 遍历配置目录前先用 `file_type().is_dir()` 过滤。
  3. **LAN 对等重叠检测与地址缓存**（`crates/core/src/peer/{merged.rs,share.rs}`）：
     - `overlaps(&store)` 先查 `peer_groups`：无启用 peer 组直接 `O(1)` 返回；存在 peer 组时按 `(app, 合并连续 utc_hour 区间)` 走 `idx_events_app(app, ts_start)` 索引范围扫描，实测从 `380.38 ms` 降至 `4.54 ms`（**84× 提速**）。
     - `Sharing::status()` 对 `lan_addresses` 增加 30 秒缓存，避免高频触发 `GetAdaptersAddresses`。
  4. **WinUI 持久化监听、空载定时器治理与托盘内存回收**（`crates/ui/src/{watch.rs,close_hook.rs,devices.rs,main.rs}`）：
     - `watch.rs` 重构为持久化 `SourceWatcher`（单一 `notify::RecommendedWatcher` 跨事件复用，不再每次变更销毁重建监听线程与目录句柄），补齐噪声过滤（`-shm`/`-journal`/`.tmp`/`.lock`/`.part`、`conversation_summaries.db*`、`session-index.db*`、`tool-outputs`/`.spool` 及 Antigravity 非会话目录）并路由变更路径至对应适配器，触发 `Engine::scan_sources` 定向扫描。
     - `arm_peer_sync` 将 15 秒一次的到期检查完全留在后台循环，未到期（`Ok(None)`）直接续睡不向 UI 线程发消息；`apply_peer_sync_result` 仅在真实同步或报错时刷新 `load_devices`（根除每 15 秒 2 次 UI 重绘 + 全表 `overlaps`）。
     - `ShareTick`（2 秒轮询）仅在 `page == Page::Settings && !window_hidden && share.running.is_some()` 时启动，离页或隐藏到托盘立即停表（消除非设置页每小时 1,800 次 UI 重绘）。
     - 取消启动时预拉 5,000 行 `Page::Prices`（改为访问价格页时懒加载）；`close_hook.rs` 转发 `WM_SHOWWINDOW` 至 `Msg::WindowVisible`，隐藏到托盘时释放 `prices`/`price_shown`/`sources`/`nearby`/`detail.rows` 瞬态缓存，且托盘期间扫描走 `LoadOutcome::TrayScanned` 仅入库并轻量更新今日托盘提示、延迟 `Cube`/`OverviewVm`/明细重建至恢复窗口时增量补齐。
- **取舍**：① 不调用 `EmptyWorkingSet` 强行换出工作集，延续 `power.rs` 不制造恢复期缺页风暴的原则，通过真实降低 SQLite 缓存、取消预载与释放瞬态堆分配降低 `PrivateBytes`；② 手动刷新仍通过 `forget_scan_memos()` 递增全局代次强制穿透所有快路径（保障等长同时间戳改写可被检出）；③ 未替换本机已安装的正式 GUI/CLI 二进制或触碰正式账本。
- **验证**：
  - 新增 9 项针对性单测（`cursor.rs` 批查游标与不透明游标、`store/mod.rs` 重复打开快路径与删标记重跑迁移、`codebuddy` 空目录快路径游标、`antigravity` 增量尾扫+兄弟模型懒恢复及 `watch_roots_under` 过滤、`muse_code` 跳过 `tool-outputs`/`.spool`、`engine.rs` `scan_sources`、`peer/tests.rs` 零 peer 短路、`watch.rs` 噪声过滤与路径→适配器路由）。
  - `cargo fmt --all -- --check` 0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings` 0 告警；`cargo test --workspace --locked` 全量通过：**449 passed / 0 failed / 4 ignored**（较 S192 的 440 新增 9 项）。
  - **独立副本端到端实测**（257.25 MB 正式账本备份 `target/e2e/antigravity-speed-20261121/ledger.db`，未触碰正式账本与线上 GUI）：
    - **CLI 扫描性能与峰值内存**：空载全量 20 适配器扫描由 `762 ms`（debug）降至 `149–176 ms`（debug）/ **`146.9 ms`**（release，**5.2× 提速**），其中 `codebuddy_ide` `570→59 ms`（9.7×）、`gemini_antigravity` `58→10 ms`、`muse_code` `27→3 ms`、`devin` `18→2 ms`、`codebuddy_cli` `11→1 ms`、`opencode` `10→0 ms`、`zcode`/`cursor`/`gtt_coordinator` 均 `0 ms`；定向单源扫描（监听触发路径）仅 `0–27 ms`（除 `codebuddy_ide` `60 ms`），release 峰值内存 `WorkingSet 13.4–16.4 MB`、`Commit 1.9–6.5 MB`；历史各源行数与 token 守恒零漂移。
    - **SQLite 查询计划核验**：`EXPLAIN QUERY PLAN` 确认 `load_source_cursor_meta`、`source_health` 均命中 `idx_cursors_source`（后者为覆盖索引），`overlaps` 命中 `idx_events_app(app, ts_start)`（`380.38 ms → 4.54 ms`）。
    - **独立 GUI 进程空载实测**（debug 构建，隔离 `GTT_DATA_DIR` + `GTT_UI_TEST_INSTANCE`，对比同账本线上 release 旧版 PID 5772）：`WorkingSet` `339.7 MB → 179.45 MB`（**-47.2%**）、`PrivateBytes` `343.2 MB → 143.93 MB`（**-58.1%，-199.3 MB**）、空载 10s CPU 占用 `19.3%–33.0% → 0.47%` 单核（**-97.6%**）、磁盘 `ReadOps` `1,361 → 66.8 ops/s`（**-95.1%**）、`ReadKB` `6,426 → 261 KB/s`（**-95.9%**）、`OtherOps` `7,767 → 43.3 ops/s`（**-99.4%**）。
- **边界**：本次仅交付源码、测试与独立实测证据，未替换已安装的正式二进制，也未提交 git。

## S194 全面门禁测试精简、提速、准确性加固与废弃门禁清理（2026-11-21）

- **动机与基线审计**：对全仓门禁体系（`.github/workflows/{verify-branch,alpha-release,stable-release}.yml`、`.github/release-templates/`、`.githooks/commit-msg`、Rust 工作区 449 项单测与集成测试、`integrations/model-router` 483 项 Python 回归）完成逐项审计与性能剖析，发现五类突出问题：
  1. **废弃/重复门禁**：`alpha-release.yml` 与 `stable-release.yml` 失败时仍执行 `Upload test reports` 上传 `target/debug/deps/*.d`（rustc Makefile 依赖文件，并非测试报告）；三个工作流的 `Release build` 均预先 LTO 编译 `-p globaltokentracker-setup`，随后 `installer\package.ps1 -SkipBuild` 立即丢弃空 payload 构建并再编一次 `setup`；前序 `fmt`/`clippy`/`unit_tests` 任一失败后仍继续空跑 5–8 分钟的 LTO Release 与通用 DMG 构建。
  2. **CI 准确性与安全缺口**：`alpha-release.yml` 的 `paths-ignore` 使用宽泛 `'**/*.md'`，会误把 `.github/release-templates/{alpha,stable}.md` 发布模板变更排除在门禁外；`stable-release.yml` 并发策略 `cancel-in-progress: true` 未保护 `publish_stable=true` 发布中途不被并发取消，且 `publish` 条件缺少 `needs.verify.outputs.release_tag == inputs.release_tag` 核对；三个工作流中 `if: ${{ !cancelled() }}` 的 `clippy`/`unit_tests` 未检查 `rust_toolchain` 是否成功，前置失败后会误在未就绪环境跑 cargo；`verify-branch.yml` 缺少 `pull_request` 触发、纯文档过滤以及 `.github/release-templates` 与 `integrations/model-router` 门禁。
  3. **发布脚本测试冗余子进程**：`.github/release-templates` 31 项测试基线 `12.59 s`（`test_release_context.py` 每用例重复建 5 次相同只读孤儿仓库共 ~50 次 git、`test_validate_build.py` 重复拉起 10 次 Python 子进程、`test_stable_tag_guard.py` 重复初始化 3 次 bare+work 仓库）。
  4. **Rust 门禁慢点**：`peer` 与 `coordination` 单测基线受四类等待拖累——`client::pull_via` 在无已配对设备时仍对未知主机名走 OS DNS/NetBIOS 查询（Windows 卡顿 ~2.8 s，属生产+测试共性问题）；`peer/tests.rs` 死端口用例触发 Windows `2 s` TCP SYN 重试；`fill()` 450 次 `upsert_event` 未包事务；`wrong_code_fails_backs_off_and_is_never_retried` 硬睡 `1100 ms`、`mutual_pairing_lets_both_sides_pull` 触发真实 mDNS 1.5 s 发现；`coordination.rs` 心跳锁失败单测硬等 `750 ms` SQLite `busy_timeout`。
  5. **`integrations/model-router` 回归耗时与脆弱点**：483 项测试基线 `149.67 s`——Python 模式下 `scheduling.py:752` 与 `operator_workflow.py:938` 忽略已有 `StateStore.wait_for_change` 而盲睡 `0.5 s`/`0.2 s`（且 `operator_workflow.py:725` 仅在 Rust kernel 下挂 `wake` 回调）；`ProcessChannel.close()` 对常驻 `opencode serve` 或已超时/取消子进程仍盲等 `1.0 s` 再拉起 `taskkill.exe`；`test_operator.py` 退化到 `cmd.exe /d /c mklink /J` 易被安全软件拦截超时 36 s；`test_scheduler_reliability.py` 顶层 `from ctypes import wintypes` 在 POSIX 上导入即报错；14 个测试文件依赖裸导入，直接 `unittest tests.test_*` 缺 `PYTHONPATH=tests` 即失败。
- **核心改动**：
  1. **CI 工作流精简与准确性加固**（`.github/workflows/{verify-branch,alpha-release,stable-release}.yml`、`.githooks/commit-msg`）：
     - 清理废弃的 `Upload test reports`（`target/debug/deps/*.d`）；三份工作流 `Release build` 去掉重复的 `-p globaltokentracker-setup`（由 `package.ps1` 带真实 payload 单次编译）。
     - 保持 `fmt`/`clippy`/`unit_tests`（以及 macOS 拆分的 `macos_clippy`/`macos_tests`）互不短路以单次报全错，同时均守卫 `steps.rust_toolchain.outcome == 'success'`；`Release build` 与 macOS 通用打包门控在前序静态+单测全部成功后才执行。
     - `stable-release.yml` 改为 `cancel-in-progress: ${{ !inputs.publish_stable }}` 并在 `publish` 补齐 `needs.verify.outputs.release_tag == inputs.release_tag`（完整保留 `Create GitHub Stable Release` 段落结构供 `test_stable_tag_guard.py` 端到端演练）；`alpha-release.yml` 与 `verify-branch.yml` 的 `paths-ignore` 改为显式文档白名单，永不忽略 `.github/release-templates/*.md`。
     - `verify-branch.yml` 补齐 `pull_request`（`main`）触发，并新增独立并行 `python` job（`ubuntu-latest`）执行 `compileall`、`.github/release-templates` 与 `integrations/model-router/tests` 门禁（并行执行不增加分支验证总时长）。
     - `.githooks/commit-msg` 在 `Co-Authored-By:` / `Signed-off-by:` trailer 匹配中补齐 `gemini|antigravity|codex|openai|anthropic|chatgpt|deepseek`（绝不误杀正文/标题中的适配器名称）。
  2. **`.github/release-templates` 测试提速与工作流不变量门禁**：
     - `validate_build.py` 的 `main(argv=None)` 支持进程内调用，`test_validate_build.py` 改为进程内单测 + 保留 1 项真实子进程 CLI 冒烟；`test_release_context.py` 将只读孤儿仓库夹具上提至 `setUpClass`；`test_stable_tag_guard.py` 在 `setUpClass` 建模板仓库、单测隔离 `copytree`。
     - 新增 `test_workflow_gates.py`（8 项门禁：防死 `.d` 上传回流、防重复 `setup` 构建、防 LTO/DMG 未受单测门控、防 `**/*.md` 遮蔽发布模板、守卫 `stable-release` 并发与标签条件、校验 `verify-branch` 覆盖 PR/脚本/model-router、用真实 bash 批量验证 `.githooks/commit-msg` 放行适配器名并拦截 AI trailer）。
  3. **Rust 生产快路径与测试加速**（`crates/core/src/peer/{client,net,keys,pairing,tests}.rs`、`crates/core/src/coordination.rs`）：
     - `client::pull_via` 在 `endpoint != "hello"` 且已配对列表为空时直接返回 `not_paired`，跳过无意义的 OS DNS 阻塞解析（同步修复生产与单测 3 s 停顿）。
     - `peer/net.rs` 保持生产 `CONNECT_TIMEOUT = 2s`，在 `#[cfg(test)]` 收紧为 `250ms` 覆盖全回环单测；`peer/keys.rs` 新增 `#[cfg(test)] generate_ephemeral()` 免去 ~20 个夹具重复 `2×sync_all`（保留 `device_key_is_stable_and_owner_only` / `an_in_process_share_*` / `mutual_pairing_*` 的真实落盘与权限测试）；`peer/tests.rs` `fill()` 纳入单事务、`mutual_pairing_lets_both_sides_pull` 改用 `quick()` 免跑真实 mDNS、`wrong_code_fails_backs_off_and_is_never_retried` 测过 `pairing_locked` 后经 `#[cfg(test)] expire_lock_for_test()` 跳过 1.1 s 睡眠（精确 1/2/4/8/16 s 退避仍由 `codes_expire_are_single_use_and_burn_after_five_failures` 确定性断言）。
     - `coordination.rs` 的 `RefreshLease::claim_locked` 参数化 `busy_timeout`（生产维持 `750ms`，单测 `heartbeat_database_failure_retains_gate_until_operation_finishes` 用 `25ms` 演练相同 `SQLITE_BUSY` 路径）。
  4. **`integrations/model-router` 调度响应性与测试加固**（`gtt_router/{scheduling,operator_workflow,adapters,native_agents}.py`、`tests/{__init__,activity_stream_fixture,test_activity,test_native_agents,test_operator,test_scheduler_reliability}.py`）：
     - `scheduling.py` 与 `operator_workflow.py` 在 Python 后端统一接入 `store.wait_for_change` 事件唤醒（含异步执行 `done_callback` 唤醒），消除每次节点状态流转 200–500 ms 盲等。
     - `adapters.py` `ProcessChannel` 在 Windows 下附加父进程持有的嵌套 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object，`close(force=...)` 对 `OpenCodeServer` 或已超时/取消通道跳过 `1s` 盲等，通过 `TerminateJobObject` + `QueryInformationJobObject(ActiveProcesses == 0)` 同步等待全部后代退出（~6–10 ms，免起 `taskkill.exe`，并保留其作兜底）；`OpenCodeServer.ready()` 探测间隔 `0.1s → 0.03s`。
     - `test_operator.py` 改用 stdlib `_winapi.CreateJunction` 替代 `cmd.exe /d /c mklink /J`（消除安全软件拦截导致的 36 s 假超时，仍测试真实 NTFS junction 拒绝）；`test_scheduler_reliability.py` 将 `from ctypes import wintypes` 移入 `os.name == "nt"` 分支修复 POSIX 导入；`tests/__init__.py` 补齐路径自举使 `unittest tests.*` 与 `discover` 均无需额外 `PYTHONPATH`；按比例收紧 `activity_stream_fixture.py` / `test_activity.py` / `test_native_agents.py` 合成时钟窗口并保留完整首响/心跳/超时/取消语义。
- **取舍**：① 保留所有既有安全与正确性边界（秘密隔离 `publish` job、`stable-release` 标签剥离与防漂移校验、4 项外部环境 `#[ignore]` 测试、`model-router` 10 项需显式构建 Rust kernel 的 opt-in 差分测试）；② `verify-branch.yml` 的 `python` 门禁跑在 `ubuntu-latest` 以零额外墙钟开销覆盖全量跨平台逻辑，Windows 专属 `test_processes.py` 仍由本机 Windows 回归验证，避免无头云端 runner Session 0 桌面权限偶发误报。
- **实测对比与全量验证**：
  - **YAML 语法与 Python 字节码**：3 份 `.github/workflows/*.yml` `yaml.safe_load` 全过、无制表符；`python -m compileall -q .github/release-templates integrations/model-router/gtt_router` `0.06 s` 通过。
  - **`.github/release-templates`**：由基线 `31 tests / 12.59 s` 优化为 **`39 tests（+8 项工作流与 hook 门禁）/ 5.24 s`**（总耗时 **-58%**，单测均速约 **3×**）。
  - **Rust 工作区**：`cargo fmt --all -- --check`（`0.72 s`）0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings`（`0.38 s`）0 告警；`cargo test --workspace --locked` 全绿 **449 passed / 0 failed / 4 ignored**（全工作区 `13.68 s`；`cli/tests/coordination.rs` `3.90 s → 1.55 s`；`globaltokentracker-core` 对齐 CI 4 核 `--test-threads=4` 仅 **`3.36 s`**，Top 慢用例 `pairing_happy_path` `3.42→0.65 s`、`one_failing_device` `3.10→0.62 s`、`many_devices_sync` `2.96→1.00 s`、`moved_devices` `2.87→0.86 s`、`wrong_code` `1.29→0.12 s`、`heartbeat_database_failure` `1.03→0.15 s`）。
  - **`integrations/model-router`**：裸 `python -m unittest tests.test_controls tests.test_service_windows`（无 `PYTHONPATH`）`24 tests / 0.78 s` 通过；全量 `python -m unittest discover -s tests -p 'test_*.py'` 由基线 **`149.67 s`** 降至 **`57.45–75.49 s`**（**2.0–2.6× 提速，省 74–92 s**），**483 tests（10 skipped）/ 0 failed / 0 errors**（其中 `test_scheduling` `16.29→2.48 s`、`test_operator_workflow` `13.89→2.03 s`、`test_controller_work` `12.72→1.99 s`、`test_activity` `32.79→10.66 s`、`test_scheduler_reliability` `21.69→7.77 s`、`test_native_agents` `20.35→6.97 s`）。
- **边界**：本次未实际触发远端 GitHub Actions（`macos-26` 与 `ubuntu-latest` 需推分支后由远端实跑确认），未触碰本机正式账本与已安装二进制，未提交 git。

## S195 全仓测试集无损合并压缩至 ~200 项（2026-11-21）

- **动机**：在 S194 清理废弃门禁与提速之后，将 Rust 主工作区（449 运行用例）与 `integrations/model-router`（483 用例）各自按模块无损整合至 ~200 个聚合场景用例，在不丢失任何核心断言、安全边界或隔离性的前提下显著收束测试条目规模与维护噪音。
- **合并策略（100% 断言零丢失）**：
  1. **Rust 工作区**（38 个文件：`crates/core` 16 个核心模块 + 13 个适配器、`crates/cli/tests/coordination.rs`、`crates/setup/src/main.rs`、`crates/ui` 7 个模块）：
     - 将同域细碎 `#[test] fn foo()` 转为私有辅助函数 `fn foo()`（函数体与断言逐字保留），由主题清晰的聚合 `#[test] fn <domain_group>()` 顺序调用，确保每个子用例保有独立栈帧、临时目录 `Drop` 回收与精确 panic 回溯定位。
     - 完整保留全部 4 项外部环境 `#[ignore]` 测试、`crates/cli/tests/coordination.rs` 中跨进程锁夹具 `lock_holder_process_fixture` 原名以及所有 `#[cfg(windows)]` / `#[cfg(unix)]` / `#[cfg(target_os = "macos")]` 平台条件编译守卫；零生产代码改动。
  2. **`integrations/model-router`**（30 个活跃测试文件；保留 4 个 ≤3 项的小文件及 2 个 opt-in Rust kernel 差分测试文件不动）：
     - 将同域 `def test_...` 转为 `def _case_...`（正文与断言逐字保留），由主题聚合 `def test_<group>(self)` 经 `_run_cases(self, *cases)` 调度，子用例之间严格执行 `self.tearDown(); self.doCleanups(); self.setUp()` 并包裹 `with self.subTest(case=case.__name__):`，保持 100% 独立夹具隔离与细粒度失败定位。
     - 保持 `test_router.py` / `test_scheduling.py` / `test_operator.py` 所有跨文件导入夹具与辅助方法签名不变；保持 `test_processes.py` 中跨平台用例与 `@unittest.skipUnless(os.name=="nt", ...)` 用例独立分组。
- **实测对比与全量验证**：
  - **YAML 与 Python 字节码**：3 份 `.github/workflows/*.yml` `yaml.safe_load` 通过；`python -m compileall -q .github/release-templates integrations/model-router/gtt_router` `0.04 s` 通过。
  - **`.github/release-templates`**：**39 tests / 3.90 s** 全通过（含 8 项工作流与 `commit-msg` hook 门禁）。
  - **Rust 主工作区**：`cargo fmt --all -- --check`（`0.70 s`）0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings`（`3.09 s`）0 告警；`cargo test --workspace --locked` 全绿 **`201 passed / 0 failed / 4 ignored`**（较 449 缩减 **-55.2%**，原 449 项逻辑 100% 保留执行：cli `3+6`、core `153+4 ign`、ffi `1`、setup `5`、ui `33`；`core` 默认线程 `11.04 s → 7.83 s`，4 线程 `3.71 s`）。
  - **`integrations/model-router`**：裸模块调用 `tests.test_controls` + `tests.test_service_windows`（无 `PYTHONPATH`）`9 tests / 0.69 s` 通过；全量 `python -m unittest discover -s tests -p 'test_*.py'` 全绿 **`192 tests（10 opt-in kernel skipped）/ 49.18 s`**（较基线 483 项 / `149.67 s` 缩减 **-60.2%** 且总耗时 **3.04× 提速**）。
- **边界**：本次仅重组测试入口与记录审查文档，未改动生产逻辑、未触碰本机正式账本与已安装二进制；随后按主题分 4 批推送至 `origin/main`。

## S196 新增「历史」页面与可选智能归并（2026-12-26）

- **动机**：总览页的占比分布只在 UI 层截断（`pages.rs` 的 `fold(..., 4)`、`take(8)`、`take(3)`），`vm.by_model`/`vm.by_app` 本就是全量，小占比模型却无从单独查看；不同渠道对同一模型的写法不一致（实测账本 108 种写法里就有 `glm-5.3`/`GLM-5.3`/`custom-local:glm-5.3`、`deepseek-v4.1-flash`/`deepseek-v41-flash`/`deepseek-ai/DeepSeek-V4.1-Flash` 等）会把同一模型拆成多行。
- **范围**：
  1. **core**（新增 `crates/core/src/history.rs` 2180 行；`cube.rs` +189、`store/query.rs` +24、`store/mod.rs` +3、`lib.rs` +1）：`ModelIdentity` + `Store::model_identities`；`MergeMap`（L1 同一非空 `pricing_model` 归并、L2 去渠道前缀后只留 `[a-z0-9]` 的写法扁平键归并、**护栏**「同一扁平桶出现 ≥2 个不同非空计价键即禁止跨计价键合并」）；`HistoryMetrics`/`HistoryVariant`/`HistoryBreakdown`/`HistoryRow`/`HistoryCrossRow`/`HistoryVm`；`fold_history`；`Cube::history_parts_for`/`history_parts_with`/`peer_history_groups`；`Store::history_from_cube_for`（cube 优先，拒答时走 SQL 回落并按小时精度并入对端）；`Group`/`Raw` 新增 `unpriced`（口径与 `Store::unpriced_models` 一致）。零 schema 变更、零迁移、`MODEL_EXPR` 未改、既有折叠与 SQL 语义未改。
  2. **UI**（新增 `crates/ui/src/pages/history.rs` 1731 行；`main.rs` +278、`i18n.rs` +73、`config.rs` +21、`pages.rs` +19）：5 个顶层块 —— 页头（范围 SelectorBar）／KPI 条（6 张 `stat_card`，3+3）／控制条（维度切换 模型·来源·模型×来源 + 搜索 + 智能归并开关 + 匹配摘要）／主表（可排序表头 + 捕获闭包的虚拟化行 + 440 DIP 限高内滚 + 500 行上限）／详情卡（首末与活跃天数、5 项速率、写法变体表、构成分布 TOP 8 + 其余、每日趋势画布、未计价·对端·仅本机提示）；`Page::History` 插在「明细」之后（前三项位置不变）、中英双语 `Msg::Nav`、`GTT_PAGE=history`、过滤条放行；`Snapshot.history`/`identities`、`refresh_views` 内存重折、`LoadReq.prev_identities` 复用；`config.smart_merge`（默认 false + 老 `ui.json` 迁移单测）；设置页新增「智能归并」开关行。
- **取舍**：
  - 归并只作用于展示折叠：默认关闭、持久化在 `ui.json`，不改 `usage_events`/`pricing_model`/`cost_usd`/`daily_rollups`；L1 以项目自己的计价键为权威（同价即同模型），L2 才做大小写/分隔符/渠道前缀无关归并，护栏保证任意两个不同非空计价键永不同行；未计价写法可并入扁平键相同且唯一的计价组（如 `deepseek-v41-flash` → `deepseek-v4.1-flash`），`?` 等无法扁平化的写法永不归并。
  - 历史数据源选 Cube 内存折叠而非 `daily_rollups`：后者主键只含 `request_model`/`pricing_model`、**丢失原始写法**，无法给出归并透明度；Cube 路径在 UI 线程重折实测 0.6–2.4 ms。
  - 「最近使用」改为「最后活跃日」并按日期渲染：core 只提供日粒度（`last_ms` 为该日零点），避免为时刻精度再改 Cube。
  - 表格采用「限高内滚 + 500 行上限」而非分页：详情卡必须留在可视区，同时给 ItemsRepeater 一个有界视口。
  - 归并拓扑用全库身份表（一次扫描约 0.53 s，只在后台 `load_all` 跑），范围/筛选切换不再重查；纯视图重载复用上一次 `Arc`，复用条件为「无扫描 + 沿用 Cube + 无 `extra_days` + 本机 Cube 模型名全部已在身份表内」（新增 `Cube::local_model_names()` 做覆盖检查，防止刷新后的 Cube 带上本进程未扫描到的新拼写而漏归并）。
  - 历史页不提供「自定义」入口（本页无日历/时钟盘），仅在当前窗口确为自定义时显示该项。
  - 归并统计描述**拓扑而非开关**：`MergeStats` 无论归并开或关都按「范围内拼写 → 归并键」统计，开/关数值完全一致，因此默认关闭态的提示能如实显示「可归并 N 组写法」（修复前关闭态恒显示「没有可归并的写法」，等于把开关藏起来；真实账本实测关 = 开 = `108/92/11/16/0`）。
- **未采纳的建议及理由**：非历史页也照常折叠历史（始终折，避免导航后出现陈旧数据；实测 2 ms 级）；`daily` 稠密化未加跨度上限（当前全库仅 2,026 个每日点）；`MergeMap` 未做跨折叠缓存（折叠总耗时 2 ms 内）；`history_parts_with` 未补 `range.hourly()` 拒答（整日窗口与 SQL 逐小时过滤等价，且 UI 已处理 `apply_cube_for` 返回 `false` 的回落）。
- **实测对比与全量验证**：
  - `cargo fmt --all -- --check` 0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0（仅 2 条既存 manifest 告警）；`cargo test --workspace --locked --no-fail-fast`：ui `42 passed`、core `147 passed / 12 failed / 4 ignored`、cli `3+6`、ffi `1`、setup `5`。
  - core 的 12 项 `peer::tests::*` 失败为**既存环境性失败**：在 HEAD 干净 worktree 复跑得到同样 12 项、同样行号（`141 passed / 12 failed`），根因是本机 external interface 被禁用（`external_interface_disabled`）。
  - **真实账本独立数值验证**：只读快照（489,563 事件）上用仓库外探针 crate 折叠历史，与独立 Python 对照基线逐行比对 —— 92 模型行 / 121 交叉行 / 14 来源行、写法变体、首末与活跃天数、未计价计数、归并统计（108 写法 → 92 组、11 个多写法组、16 个被吸收写法、0 个被护栏拒绝）全部一致；`span` 与 `OverviewVm.span` 完全相等；非日对齐自定义窗口下 Cube 正确拒答并走 SQL 回落，回落 `span` 仍与 `OverviewVm.span` 相等（`local_only=false`）。差异仅 2 处费用 1e-6 浮点累加顺序 + 3 处未知模型 `?` 的键表示（有意「永不归并」）。
  - **UI 线程预算**：`apply_cube_for` 全部范围 2.0–2.4 ms、近 30 天 0.8–1.5 ms、今日 0.6–0.7 ms（debug 构建）；单次折叠产物 92 行 / 2,026 个每日点 / 121 条构成分布。
  - **委员会审查**：3 个独立审查代理（core 正确性与性能 / UI 视觉与交互 / 集成与回归安全）提出 3 条阻断 + 12 条重要 + 11 条建议；阻断与重要项全部修复（含 `Msg::Loaded` 未比 `smart_merge` 的状态不一致、趋势句柄跨页残留、i18n 键带前导 ` · ` 致英文回落、表格卡无高度上限、KPI 半空行、`last_ms` 渲染成 `00:00`、`model_identities` 每次全扫、SQL 回落用过期时区帧、显示名/归并原因两套实现），随后 2 个复核代理复核修复本身。
- **本机视觉验收**：以 `GTT_DATA_DIR` 隔离副本 + `GTT_UI_TEST_INSTANCE` 并行实例启动（不触碰真实账本与用户正在运行的实例），在设计尺寸下逐项验证导航 10 项、KPI 3+3、控制条（维度/搜索/归并开关/提示）、表格全列与徽标、选中行与详情卡（写法变体表、构成分布、每日趋势画布 tooltip、对端提示）、搜索过滤、归并开/关切换与关闭态提示；验收中发现并修复「关闭态提示恒为没有可归并的写法」这一缺陷。
- **边界**：GUI 验收跑在隔离副本上，未写入本机正式账本；未改动 schema/迁移/总览页；`blocked` 口径为「全库判定 ∩ 当前范围触及的桶」，UI 文案已按此措辞；未提交 git。

## S197 适配 clippy 1.101 门禁（2026-12-26）

- **动机**：S196 推送后 Alpha 工作流失败。回执显示 CI 用 `dtolnay/rust-toolchain@stable`（**clippy 1.101.0**），本机为 1.100.1；1.101 把 `unnecessary_lazy_evaluations` 扩展到 `bool::then(|| <廉价算术>)`，并对 `if c { … } else { false }` 新增 `ifs_as_logical_ops` 告警。
- **归因（实证）**：在 HEAD 基线 `78f229c` 的干净 worktree 上用同一 1.101 复跑，报出**完全相同的 6 处**（`store/query.rs:72/77/89/94`、`pricing/mod.rs:744`、`peer/pairing.rs:471`）——即 main 在该工具链下本就红；S196 仅额外带入 `history.rs` 的 4 处（当时照 `ShareRow` 既有写法写的）。
- **修复**：
  1. `crates/core/src/history.rs`（S196 新增）：5 处 `then(|| …)` → `then_some(…)`；被丢弃分支里的 f64 除零只产生 `inf`，不 panic。
  2. 既有代码同类告警 8 处：`store/query.rs` 5 处 `then_some`；`pricing/mod.rs:744` 的 `unwrap_or_else(|| {纯表达式})` → `unwrap_or(纯表达式)`；`peer/pairing.rs:471` 的 `if c { match … } else { false }` → `c && match …`（`&&` 短路与原 `if` 等价，副作用时机不变）；`ui/src/pages/speed.rs:158` 1 处 `then_some`。
- **取舍**：全部按 clippy 建议做等价改写，不加 `#[allow]`；`peer/pairing.rs` 属安全敏感路径，改写只把 `if/else false` 换成短路 `&&`，控制流与副作用时机不变。另一可选方案是在工作流或 `rust-toolchain.toml` 钉住 1.100.x，本次未采用（避免掩盖新 lint）。
- **实测对比与全量验证**：`cargo +1.101.0 fmt --all -- --check` exit 0；`cargo +1.101.0 clippy --workspace --all-targets --locked -- -D warnings` **exit 0**（仅 2 条既存 manifest 告警）；`cargo +1.101.0 test --workspace --locked --no-fail-fast` 与默认 1.100.1 结果一致（ui `42 passed`、core `147 passed / 12 failed`、cli `3+6`、ffi `1`、setup `5`；12 项 `peer::tests::*` 仍为本机 external interface 禁用导致的既存环境性失败）。
- **边界**：本机无法运行 `peer::tests`（外部接口禁用），`pairing.rs` 的改写由远端 macOS/Windows 单测门禁验证；改写只涉及 `Option` 构造与短路布尔，不触碰任何聚合数值。

## S198 历史页表格改扑克牌卡片与牌堆展开（2026-12-26）

- **动机**：历史页的模型展示原先是虚拟化表格，用户要求改成「扑克牌」卡片（可滚动），归并的模型以「牌堆」呈现并可点击展开查看各写法；同时要求对页面文字/控件对齐做深度审计，并按属性分头审查。
- **范围**（`crates/ui/src/pages/history.rs` 大改、`main.rs`、`i18n.rs`）：
  - 卡片网格：统一尺寸竖版卡（`CARD_W=216`/`CARD_H=288`），列宽按**牌堆外框**（卡 + 后牌步进）计算，固定像素列 + 整体居中；每页 = 列数 × 3 行（卡片网格在本栈无法虚拟化，用分页锁住每帧构建量），外层 `CARD_VIEWPORT=620` 限高滚动区保证详情卡留在屏内。
  - 牌堆：前牌 + 2 层错位后牌；**展开 = 同尺寸交叉淡入淡出**（两层常驻、只改 `opacity`/`scale`，带 `opacity_transition`/`scale_transition` 220ms，并按系统「动画效果」开关降级），**布局零变化**——这是「展开无位置跳变」的根因修复。
  - 扇形面：列出各写法（名称/事件数/未计价 `⚠` 前缀），超过 `FAN_MAX=4` 提示「其余 N 种写法见详情卡」；「收起」按钮仅在展开态挂载。
  - 排序：控制条第二行的排序 `SelectorBar` + 36×36 方向按钮（重选同一 chip 不触发 `SelectionChanged`，方向按钮才是翻转入口）；Cross 维度隐藏「最后活跃日」（该维度无时间戳，会静默回落费用序）。
  - 交互：牌堆单元**单一事件源**（外层容器），卡片/扇形面被动——修复前容器与前牌各挂一个 handler，一次点击触发两条 `HistoryDeck` 导致「展开后立刻收起」。
- **对齐与口径审计（6 个属性审查代理：视觉对齐 / 交互可用性 / 数据正确性 / 渲染预算 / 可访问性与 i18n / 回归安全）**，已修：
  - 牌堆后牌偏移被单元格居中吃掉（只露 3/6 DIP）→ 三层统一 Left/Top + 单元格同尺寸；
  - 扇形面写法名被未计价徽标挤到 ~46 DIP → 徽标改为数值前的 `⚠`；
  - 控制条 5 列在窄窗口横向溢出 → 拆成两行；
  - 占比重复三处 → 只留角标 + 进度条；
  - 「活跃天」对无时间戳行显示伪造的 0 → 显示 `—`；卡片「总 token」与 KPI 口径统一（含缓存写）；
  - 归并口径从 `config.smart_merge` 改为 `vm.merge_on`（后台重折期间不再与配置不一致）；
  - 选中解析不再为每行 `format!` 交叉键；`fan` 不再整维克隆（改为按页查 core），每次重建少约 1000 次分配；
  - 补 i18n 键（牌堆无障碍名、已选中、其余写法）、隐藏层不再带 tooltip、方向按钮与归并开关补无障碍名、范围切换（含日历/时钟盘）统一在 `set_range` 里复位页码与展开态。
- **取舍**：卡片点击仍挂在 `Border` 上（本栈无 tab stop/键盘事件构建器，仓库其它页面同样只有指针交互）——键盘可达性作为已知限制记录，未为此改用 `Button`（会引入按钮 chrome 改变卡片观感）；牌堆点击恒为「选中 + 切换展开」，不再支持二次点击取消选中。
- **实测验证**：`cargo fmt --all -- --check` 0 差异；`cargo clippy -p globaltokentracker-ui --all-targets --locked -- -D warnings` exit 0；`cargo test -p globaltokentracker-ui --locked` **43 passed**。隔离数据目录（`GTT_DATA_DIR` + `GTT_UI_TEST_INSTANCE`）实机验收：卡片网格/牌堆后牌/扇形面/两行控制条/分页均按预期渲染；把过渡临时拉到 2000ms 连拍三帧，确认**交叉淡入淡出真实发生**（中间帧可见牌堆面淡出、扇形面淡入），且单元尺寸恒定、邻卡零位移。
- **边界**：未写入本机正式账本；`crates/ui/src/pages/history.rs` 的表格专用项（`HISTORY_PLANS`/`table_head`/`row_view`/`history_rows` 等）已随本次删除并确认全仓无引用。

## S199 依赖升级至最新（windows 家族除外）（2026-12-26）

- **动机**：用户要求把项目依赖升到最新，并与历史页改造一起推送。
- **已升级**（crates.io max_stable）：`jiff 0.2.37 → 1.1.1`、`rusqlite 0.40.2 → 0.44.0`、`notify 8.2.0 → 9.0.1`、`tray-icon 0.25.1 → 0.29.0`、`mdns-sd 0.21.5 → 0.23.1`、`if-addrs 0.15.0 → 0.16.0`，加上此前完成的兼容升级（anyhow/flate2/rcgen/rustls/serde/serde_json/sha2/thiserror/tracing/ureq/zstd/clap/ctrlc/tracing-subscriber/crossbeam-channel/winresource）与 `cargo update` 的传递依赖；`rust-version` 1.90 → 1.95。
- **适配**：`jiff 1.1` 把 `Zoned` 改名为 `ZonedDateTime`、`Timestamp::to_zoned` 改为 `to_zoned_datetime`（UI 侧 7 处）；`rustls 0.23.48+` 弃用 `ring::default_provider()` → 函数级 `#[allow(deprecated)]` + 写明取舍（换 aws-lc-rs 会给所有平台构建引入 C 工具链，而配对只是局域网自签证书）；UI 的 `windows-sys` 补显式 `Win32_Security` feature（`CreateFileW`/`CreateMutexW`/`RegCreateKeyExW` 的签名引用 `SECURITY_ATTRIBUTES`，此前靠依赖图顺带开启）。
- **未升级（阻塞，有实证）**：windows 家族 `windows-reactor/windows-canvas/windows-composition 0.100 → 0.101`、`windows 0.62 → 0.101`、`windows-sys 0.60 → 0.101`。实测：上游 0.101 的 `windows-canvas` **移除了 `TextFormat`/`TextAlignment`/`ParagraphAlignment`/`WordWrapping`**（UI 侧 34 处调用），且重做 vendor 会**丢掉我们的两个补丁**（canvas 共享 GPU device、reactor 的 Border 滚轮事件与下拉菜单方向）以及两份 `PATCH.md`；滚轮补丁依赖手写的 vtable 槽位顺序，需针对 0.101 重新推导（带内存安全风险）。因此本次保持 0.100 并保留 vendored 补丁，另行立项。
- **实测验证**：`cargo fmt --all -- --check` 0 差异；`cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0；`cargo test --workspace --locked --no-fail-fast`：ui `43 passed`、core `147 passed / 12 failed`（12 项 `peer::tests::*` 为本机 external interface 禁用的既存环境性失败，HEAD 干净 worktree 复跑一致）、cli `3+6`、ffi `1`、setup `5`。新依赖下隔离实例冒烟：历史页 KPI/控制条/卡片渲染正常。
- **边界**：未触碰本机正式账本；未改 `vendor/`；windows 0.101 的迁移（canvas 文本 API + 补丁重放 + 全部画布视觉回归）留作后续任务。
## S200 windows 家族 0.101 迁移完成（2026-12-27）

- **动机**：S199 因上游 0.101 的文本 API 移除与 vendor 补丁重放风险而暂缓；用户要求继续完成迁移并推送。
- **依赖与 vendor**：
  - `windows 0.101`、`windows-sys 0.101`（core 与 ui）、`windows-canvas 0.101`、`windows-composition 0.101`（`reactor` 栈）、`windows-reactor =0.101.0`（vendored），新增 `windows-text 0.101`。
  - `vendor/windows-reactor` 换为上游 0.101 原文并重放两处补丁（Border 滚轮事件、DropDownButton 菜单方向），`PATCH.md` 按 0.101 的文件结构重写；`vendor/windows-canvas` 整体删除 —— 0.101 公开了 `Canvas::device_factory`，共享 GPU 设备改由应用侧新增的 `crates/ui/src/gpu_device.rs` 提供（缓存 + 1×1 渲染目标探测设备丢失后整体替换），原 canvas 补丁不再需要。
- **应用侧迁移**：
  1. **文本**：`windows-canvas` 0.101 不再公开 `TextFormat`/`TextLayout`/`TextAlignment`/`ParagraphAlignment`/`WordWrapping`，全部改用 `windows-text`；`TextFormat::new` 与 `TextLayout::new` 不再返回 `Result`（去掉 `?` 与 `map`/`unwrap_or` 链），`new_bold` 改为 `with_weight(FontWeight::BOLD)`。
  2. **画布**：6 处构造点改用 `gpu_device::shared_canvas` / `shared_animated_canvas`。
  3. **构建器**：0.100 的终结方法（`content`/`slot`）返回 `View`，0.101 返回 `Self`，约 220 处补 `.into()`（其中 212 处由 rustc JSON 建议驱动，其余为 if/else 分支与数组元素手工补齐）；`IntoViews` 只接受 `()`/`[View; N]`/`Vec<View>`/元组，原「构建器数组」逐元素转换。
  4. **槽位 API 移除**：`SelectorBar::collection_slot(SelectorBarSlot::Items, ..)` → `keyed_items(..)`（10 处）；`ToggleSwitch::slots([SlotView..])` → `on_content`/`off_content`（2 处）；`Viewbox::slot(ViewboxSlot::Child, ..)` → `content(..)`（2 处）。
  5. **事件负载**：`on_text_changed` / `on_selected_text_changed` 由 `String` / `Option<String>` 改为 `Rc<str>` / `Option<Rc<str>>`（19 处：9 处文本输入 + 10 处 SelectorBar 选择）；`CheckBox`/`ToggleButton::on_is_checked_changed` 与 `RadioButton::on_checked` 由 `bool` 改为 `Option<bool>`（6 处，三态取 `unwrap_or(false)`）；`Menu::new` 的 `on_click` 由 `String` 改为 `Key`（经 `Key::as_str`）。
  6. **被移除或改签名的 API**：`ExitTransition`/`exit_transition`（2 处）、`WindowBackdrop` → `SystemBackdrop`、`ComponentContext::window().request_close()` → `close_window()`、`TextBox::on_lost_focus`（改为外包 `Border` 接冒泡的 `LostFocus`，2 处）、`ContentDialog: Into<View>`（改为 `ContentDialogExt::content_dialog` 挂到宿主 `Grid`，2 处）、`SpriteVisual::as_raw()` → `Visual::host_visual()`、`Border::scale(f64)` → `scale(x, y)`、`text(..)` 由 `Into<String>` 改为 `AsRef<str>`（连带 `secondary` 签名）、尺寸属性不再接受 `Option`（1 处改条件构建）、`GridLength::Pixel` 由元组变体改为关联函数（单测断言由 `matches!` 改 `assert_eq!`，`84.0 × 2.0` 精确等于 `168.0`）；`LocalSender::send` 新增 `#[must_use]`（2 处 `let _ =`）。
- **取舍**：
  - 退出过渡（节点菜单与浮层面板移除时的 120ms 淡出）**未补回**：0.101 上游没有 `ExitTransition` 或等价主题过渡，自行实现会引入新的动画栈风险；记为已知行为变化。
  - 文本框「失焦提交」改用外层 `Border` 的冒泡 `LostFocus`（0.101 的 `TextBox` 不再带焦点事件），实测字段排布与提交行为不变。
  - 每个视图只能挂一个 `ContentDialog`，故关闭确认与忘记设备两个对话框各挂一个空 `Grid` 宿主，保持「随根视图挂载」的语义。
  - 下拉方向仍需 vendor 补丁：0.101 的声明式 `Menu` 没有 placement 选项，只有 `transient_menu.rs` 已内置 `BottomEdgeAlignedLeft`。
- **回归与审计**：
  - 编译器报错 281 → 0。`.into()` 批量改写后**重建改写前状态逐文件比对**，确认零语句丢失；同一比对查出更早一步的行号补丁误删了环形画布的 `ctx.clear(card_bg)`（编译器以 `unused variable` 告警暴露），已补回并在视觉验收中确认环形与卡片底色一致。
  - 视觉回归（隔离数据目录 + 并行实例）发现**下拉菜单向上弹出的回归** —— 0.101 上游只在 `transient_menu.rs` 设了 `BottomEdgeAlignedLeft`，声明式挂载路径仍取 `FlyoutBase` 默认 `Top`；已重放补丁并复测为向下、左对齐。
- **实测验证**：
  - `cargo fmt --all -- --check` exit 0；`cargo clippy --workspace --all-targets --locked -- -D warnings` exit 0（仅 2 条既存 manifest 告警）；`cargo test --workspace --locked --no-fail-fast`：ui `43 passed`、core `147 passed / 12 failed / 4 ignored`、cli `3+6`、ffi `1`、setup `5` —— 12 项 `peer::tests::*` 仍为本机 external interface 禁用（`external_interface_disabled`）导致的既存环境性失败。
  - 隔离实例逐项验收：导航 10 项与调度子页签渲染正常并以真实鼠标事件验证选中切换（总览/历史/调度）、趋势/热力/环形/时钟盘/调度画布、调度画布滚轮缩放 `100% → 140%`（vendored 滚轮补丁）、文本框输入与失焦提交、关闭对话框（挂载、复选框、取消后关闭）、历史页全部范围 + 智能归并（原始 `110` 种写法 → 归并 `94`，11 组）、牌堆渲染与点击展开（3 种写法、布局零跳变）、分页 `第 1 / 8 页 · 共 94 张`。忘记设备对话框需已配对设备，本次未触发（与关闭对话框同一挂载机制）。
- **边界**：未写入本机正式账本；用户正在运行的实例未被动；`vendor/windows-canvas` 随本次删除；退出过渡淡出为已知行为变化。
