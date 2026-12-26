# QuotaRadar 技术调研记录

> 调研时间：2026-12-17。所有结论均来自实际访问 GitHub / 官网 / 本机实测，未验证的内容会明确标注。

## 1. 本机环境（实测）

| 项目 | 结果 |
| --- | --- |
| OS | Windows 11 Home China 10.0.26200 |
| Node / pnpm | v24.21.0 / 12.28.0 |
| Rust | rustc 1.99.1，MSVC 2022 工具链可用 |
| WebView2 Runtime | 159.0.4402.55 |
| Codex CLI | `codex-cli 0.178.0`（`codex.cmd` 在 PATH：`E:\xitonghuanjinbianliang\nodejs`），已登录 ChatGPT 账户 |
| Antigravity | `Antigravity.exe` 已安装；`agy.exe`（magpie-agy-cli）；`~/.gemini/` 存在 |
| 网络 | GitHub API、tokenusage.dev、crates.io 可达；npm 使用 registry.npmmirror.com |

## 2. 候选参考项目核实（GitHub API 实测）

| 仓库 | 存在 | Star | 语言 | 协议 | 最后推送 | 与本项目的关系 |
| --- | --- | --- | --- | --- | --- | --- |
| ItsOdeLeo/usage-planner | 是 | 39 | Rust | Apache-2.0 | 2025-12-16 | **最有价值**：其 Codex 插件通过 `codex app-server` 的 `account/rateLimits/read` 只读采集，JSON-RPC 调用序列与字段归一化思路被借鉴（用 Rust 重新实现，未复制代码） |
| pinkpixel-dev/quota | 是 | 39 | Rust | Apache-2.0 | 2025-12-16 | 调研 AGY：`quota-core/src/antigravity/local*.rs` 读取 `~/.gemini/oauth_creds.json` 或 keyring，在内存中刷新 Google token 后调用 `daily-cloudcode-pa.googleapis.com` 的 `v1internal:loadCodeAssist / fetchAvailableModels / retrieveUserQuotaSummary`。**未采用**（需读取/刷新用户 OAuth 凭证） |
| tokensleft/tokensleft | 是 | 3 | JavaScript | MIT | 2025-12-01 | 终端仪表盘。`lib/antigravity-auth.js` 通过 PowerShell 读取 go-keyring（service `gemini`，account `antigravity`）；`lib/antigravity-local.js` 只解析本地 usage 数据库（token 计数，不是剩余额度）。**未采用**凭证读取方式 |
| Danielw412/AI-usage-tracker | 是 | 2 | TypeScript | MIT | 2025-12-02 | 基于 Claude/Codex 本地会话日志的 token 用量看板，不提供剩余额度官方接口。**未采用** |
| akiiwa-games/usage-float | 是 | 2 | Python | MIT | 2025-12-11 | Windows HUD 额度监控（Codex/AGY/Grok/Claude），AGY 同样依赖本地凭证，Codex 为本地 session 解析。**未采用** |

结论：不 Fork 任何项目；只借鉴 usage-planner 的 Codex 只读调用方式。全部为宽松协议（Apache-2.0 / MIT），本项目为独立实现。

## 3. Codex 真实额度采集（已实测可用）

1. 用 `codex app-server generate-json-schema --out <dir>` 导出官方协议 Schema，确认：
   - 请求 `account/rateLimits/read`（ClientRequest.json）
   - 通知 `account/rateLimits/updated`（ServerNotification.json）
   - 请求 `account/rateLimitResetCredit/consume`（**兑换重置卡，本项目禁止调用**）
2. 启动 `codex app-server`（stdio JSON-RPC），发送：
   - `{"id":1,"method":"initialize","params":{"clientInfo":{"name":"quotaradar","title":"QuotaRadar","version":"0.1.0"},"capabilities":null}}`
   - `{"method":"initialized"}`
   - `{"id":2,"method":"account/rateLimits/read","params":{"excludeResetCreditDetails":false}}`
3. 本机真实返回（2026-12-17 实测，已省略账户 ID 全值）：
   - `rateLimitsByLimitId.codex`（与 `rateLimits` 相同）：`primary { usedPercent, windowDurationMins: 300, resetsAt }`、`secondary { usedPercent, windowDurationMins: 10080, resetsAt }`、`planType: "plus"`、`credits`
   - `rateLimitResetCredits`: `availableCount: 1`，`credits[0] { id, resetType: "codexRateLimits", status: "available", grantedAt, expiresAt, title: "Full reset (Weekly + 5 hr)", description }`
   - `accountId`
4. 该调用只读、不产生推理请求、不消耗额度；一次调用约 1–2 秒。使用时存在 300 分钟短周期与 10080 分钟周周期，未假定所有账户结构相同：按 `rateLimitsByLimitId` 每个桶单独成池，窗口时长映射为 short/weekly/other。
5. 进程清理：Windows 下 `codex` 是 `.cmd` shim，用 `cmd /C codex app-server` 启动，结束后 `taskkill /PID <pid> /T /F` 结束进程树。
6. 历史额度（2026-12-19 实测，结论：**无法回填，本项目未接入**）：协议里与用量有关的还有请求 `account/usage/read`（`GetAccountTokenUsageResponse`）。本机真实返回为 `summary`（`lifetimeTokens`、`peakDailyTokens`、`currentStreakDays` 等连续使用统计）、`dailyUsageBuckets[] { startDate, tokens }`（39 个桶，2026-05-01 至 2026-12-18，只列有使用的日子、不含当天）与 `threadUsage: null`。它是**按天的 token 用量，不是额度百分比**：`RateLimitWindow` 只给 `usedPercent`，没有任何 token 与额度的换算关系，所以不能拿来画额度曲线或补历史；AGY 的 `agy usage --json` 同样只有当前值。额度百分比只能由本机持续采样积累，曲线从开始采集的那一天起才有。

## 4. Antigravity（AGY）真实额度采集（2026-12-17 更新：采用官方 CLI `agy usage --json`）

- 早期调研的开源方案（pinkpixel-dev/quota、tokensleft、akiiwa-games/usage-float、lbjlaq/Antigravity-Manager）均需读取/刷新本地 Google OAuth 凭证并调用 Cloud Code 内部接口（`loadCodeAssist`、`retrieveUserQuotaSummary`），或探测本地 language_server 端口/CSRF，超出“不提取敏感登录凭证、默认只读”的安全边界，未采用。
- 新发现：Antigravity 官方 CLI 自 v1.5.22 起提供文档化只读命令 `agy usage --json`（Google 文档：`https://antigravity.google/docs/cli/commands/usage/`），CodexBar 在 PR #5463（2026-12-12 合并）中已移除自家 OAuth 与内部接口探测，改为该命令优先。命令使用 agy 自身登录态，不发模型推理请求；返回的 `usage` 字段 token 计数为 0。
- 本机实测（`agy.exe` v1.5.32，路径 `%LOCALAPPDATA%\magpie-agy-cli\agy.exe`，不在 PATH；耗时约 6.8 秒，exit 0）：
  - 输出封装：`{ status: "SUCCESS", response: "<文本表格>", command: { name: "usage", data: { description, groups: [...] } } }`
  - `groups[]`：`name`（`Gemini Models` / `Claude and GPT models`）、`description`、`buckets[]`
  - `buckets[]`：`id`（`gemini-weekly` / `gemini-5h` / `3p-weekly` / `3p-5h`）、`name`、`window`（`weekly` / `5h`）、`remaining_fraction`（0–1）、`reset_time`（RFC3339；满额桶可能缺省）、`description`
- 本项目实现（`providers/agy.rs`）：`agy usage --json`（`CREATE_NO_WINDOW`、stdin 关闭、临时目录为工作目录、45 秒超时、1 MiB 输出上限、`AGY_CLI_DISABLE_AUTO_UPDATE=true`）；按 `id` 前缀映射为两个额度池 `agy:cli:gemini`、`agy:cli:3p`，每组含 5h 与周窗口；兼容 snake_case / camelCase 与直接 `groups` 载荷；`source="agy-cli"`、`is_real=true`。保留手动输入与模拟数据作为兜底。
- 其他备选：statusLine 本地快照（仅交互式 agy 会话更新，被动、易过期）；离线会话统计（只是历史，不是真实额度）。

## 5. 第三方重置情报数据源（已实测）

### tokenusage.dev（采用）

`https://tokenusage.dev/developers`（2026-12-17 访问）公开文档 + 实测结果：

| 接口 | 实测 | 说明 |
| --- | --- | --- |
| `GET https://tokenusage.dev/api/resets` | 200，JSON，23 条 | Codex 重置公告：监测 @thsottiaux 的 X 公开帖，按发布时间倒序，最多 50 条 |
| `GET https://tokenusage.dev/api/antigravity-resets` | 200，JSON，18 条 | Antigravity 重置公告：监测 @_mohansolo、@_anshulr，最多 50 条 |
| `GET https://tokenusage.dev/api/resets.atom` / `antigravity-resets.atom` | 200，Atom XML | 内容与 JSON 相同，无正文 |
| `GET https://tokenusage.dev/api/nerfwatch` | 200，JSON，48KB | 模型能力评分（与额度重置无关，未使用） |

- JSON 字段：`resetType`（`automatic` 直接重置 / `banked` 发放重置卡 / `both` / `null` 未分类）、`resets[] { postId, url, postedAt, detectedAt, resetType }`、`generatedAt`、`lastPolledAt`。
- 无鉴权、支持 GET/HEAD、`Access-Control-Allow-Origin: *`、`Cache-Control: s-maxage=15`；站点自身每 5 分钟轮询一次，因此本项目默认 5 分钟检查并允许手动刷新。
- 接口**不含帖子正文与“预计重置时间”字段**，因此情报的“事件类型”按 `resetType` 映射；不编造摘要正文，也不推断尚未发生的重置时间。
- 复用条件：展示数据需在同一界面保留 `Data: tokenusage.dev` 链接（Codex → `https://tokenusage.dev/resets`，Antigravity → `https://tokenusage.dev/antigravity-reset`）；本项目在总览、情报页与 README 中保留署名。
- 可信度定位：官方账号公告的第三方监测转述（不是官方直连，也不是社区推测）。

### 其他候选（未采用）

| 站点 | 实测 | 结论 |
| --- | --- | --- |
| https://nextreset.org/ | 200，Next.js SSR HTML（约 93KB） | 未发现公开 JSON/RSS 接口；需要 HTML 解析，脆弱，不采用 |
| https://www.whenreset.fyi/ | 200，HTML + 内嵌 JSON-LD（CollectionPage） | 无公开 API；不采用 |
| https://antigravityreset.com/ | 200，Next.js HTML | 无公开 API；不采用 |

## 6. 规划算法要点（本项目自研，见 `src-tauri/src/planner.rs`）

- 周期进度 `progress = (now - (resets_at - window_minutes*60)) / (window_minutes*60)`，完全基于接口返回的真实重置时间，不使用星期或自然日。
- 前置消耗曲线：前/中/后三期各有天数与占比；默认前期 2 天 45%（日内 25/20）、中期 3 天 38%（15/13/10）、后期 2 天 17%（9/8），即 7 天权重 25/20/15/13/10/9/8。阶段内按模板权重做分段线性插值；修改天数时把模板重采样到该天数并保持占比。
- 计划剩余 = 原始理想剩余比例 × 100%；启用临时加速时对原始理想剩余比例做 `powf(1.5)` 幂次压缩（`raw_remaining.powf(1.5)`）。默认预警阈值 ±5pp。
- 外部额度突变（提前重置 / 部分恢复 / 重置时间变化 / 额度规则变化 / 大幅回落）确认后，以确认时刻的剩余额度为新基线重锚：`plan = 锚点剩余 × 形状(锚点后进度)`，截止为当前重置时间；普通消耗不重锚。
- 重置卡临期规划：若可用卡最早过期时间早于当前窗口重置时间，用户可在详情页手动将计划截止提前到卡过期时间；只重算计划，不兑换卡，卡失效后恢复普通截止。
- 临时加速在确认正常 / 提前重置后自动关闭，避免布尔开关跨周期生效。
- 状态：偏差 > 阈值 → 消耗偏慢；偏差 < −阈值 → 消耗偏快；其中若实际剩余已耗尽，或（周期进度 ≥ 10% 时）按周期平均速度外推到重置时会耗尽 → 消耗过快。进度不足 10% 时不做外推（`projected_reset_remaining` 记为 100），避免周期刚开始时误判。
- 今日建议可用 = plan(now) − plan(当日结束)，按周期内第 N 天计算，通常约为当天权重 × 100%。
- 消耗速度/预计耗尽：只取当前窗口内（`captured_at >= resets_at - window_minutes*60 - 120s`）的采样，对最近 6 小时（不足则 24 小时）至少 2 点、跨度 ≥1 小时的采样做最小二乘斜率，外推耗尽时间；不足 1 小时不估算。手动输入数据不写入历史采样，避免伪造速度曲线。同一斜率外推“预计重置时剩余 = 当前剩余 − 斜率 × 距重置小时数”，为 0 则标记重置前会耗尽（前端「预计重置时还剩」直接使用该值，不再自行重复计算）。
- 异常检测（`events.rs`）：对比前后采样，识别正常重置、疑似提前重置、部分额度恢复（≥5pp）、重置时间变化、额度规则变化（窗口时长变化）、额度大幅回落（短时间内下降 ≥20pp）、账户切换。恢复类与回落类异常先挂起，15 秒后强制二次采样，一致才记为事件，避免接口抖动误报。

- **代理流量预算（机场套餐，2026-12-26 定稿，见 `src/clashBudget.ts`）**：不沿用上面的 AI 规划曲线。周期 `S → E` 取机场面板 `nextResetAt` 与周期起点（QuotaPilot `plan_cycles.started_at`，或每日明细记录的周期起始日期；结束日期对不上的旧周期不沿用），`D = (E − S) / 86400`，支持 28–31 天及任意实际时长，不写死自然月。本期理想已用 `T × 周期进度`，本期差额 `= 理想已用 − 实际已用`；今日理想预算固定为 `T / D`（不随当日时间、剩余天数或历史消费变化），今日差额 `= 预算 − 今日已用`。两组差额独立、不可相加。今日用量来自机场每日明细（北京时间自然日，`quota_daily`），没有当天记录按缺失处理而不是 0；后端随 dashboard 下发数据所属日期（`today_used_date`），跨零点后前端丢弃仍属于昨天的缓存。预算余额超过真实剩余时提示「套餐仅剩 X」，耗尽时优先提示「套餐流量已用尽」；差额不截断。动态的「剩余时间日均可用 = 真实剩余 ÷ 剩余天数」只在详情页与规划页单独命名展示，距重置不足一天时不折算。

## 7. 已知限制

- Antigravity 真实采集依赖本机已登录的 agy CLI（≥ 1.5.22）；满额窗口可能没有重置时间。
- 情报源只提供公告记录（X 帖子链接 + 分类），无公告正文/生效时间，“是否覆盖当前账户”必须用户点开原帖确认。
- 预计耗尽依赖至少 1 小时历史采样；刚启动时为空。
- 额度百分比没有历史接口（见第 3 节第 6 条）：规划图的曲线只覆盖本机采集过的时段，程序未运行、电脑睡眠期间无法回填，图上标为「未采集」；完整的一个周期要等采集满一个周期之后才有。
- 判读 `resets_at` 变更时假设同一窗口在正常重置后重置时间向后推进；如果官方改规则，会记为“重置时间变化/额度规则变化”。
- 在 Windows 未打包安装（直接运行 exe）时，系统通知依赖 WebView2/WinRT toast 支持情况，若系统未注册 AUMID 可能不出现在操作中心（应用内未读角标与告警不受影响）。
