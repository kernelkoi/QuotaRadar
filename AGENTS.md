# QuotaRadar 项目维护说明（AGENTS.md）

本文件是项目级规则，补充 `E:\code_project\codex\AGENTS.md`；冲突时以更严格者为准。

## 项目定位

QuotaRadar 是本地优先的 AI 额度管理与重置情报 Demo：Tauri 2（Rust）+ Vue 3 + TypeScript + SQLite。独立于 QuotaPilot，不共享业务代码。目标是低维护成本、真实数据优先、默认只读。

## 架构（模块化单体）

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| providers | `src-tauri/src/providers/` | 每个平台一个适配器：`codex.rs` 通过官方 `codex app-server` 只读 `account/rateLimits/read`；`agy.rs` 在 `cli` 模式下调用官方 `agy usage --json`（`CREATE_NO_WINDOW` 隐藏窗口，45 秒超时，1 MiB 输出上限，`AGY_CLI_DISABLE_AUTO_UPDATE=true`），并提供手动/模拟模式；`clash_quota.rs` 读取机场套餐快照（面板 `/api/subscribe` 优先，失败回退 Clash Verge `profiles.yaml`）。新增平台时加一个文件并在 `providers/mod.rs` 的 `collect_*` 中汇总 |
| planner | `src-tauri/src/planner.rs` | 纯函数：周期进度、前置/均匀曲线、计划剩余、状态判定、每日预算、消耗速度/ETA。修改必须同步单元测试 |
| events | `src-tauri/src/events.rs` | 历史快照对比与异常分类；恢复类异常需二次采样确认（pending 存于 kv 表） |
| intelligence | `src-tauri/src/intelligence/` | 每个数据源一个文件（`tokenusage.rs`）；按平台返回 `SourceResult`（成功带 `Vec<IntelItem>`、失败带错误信息，一个平台失败不影响其他平台），保留来源与可信度 |
| quota_history | `src-tauri/src/quota_history.rs` | 机场每日明细同步与双域名容灾：主站经本机代理 → 主站直连 → 备用站直连 → 备用站经本机代理，失败回退只读 QuotaPilot 本地库；周期元数据与错误存 `kv`；Cookie 只在内存中解密使用，仅发往两个 HTTPS 域名且禁止重定向 |
| traffic | `src-tauri/src/traffic.rs` | 本机代理流量：固定 2 秒采样，只读 mihomo external-controller；不可用时回退系统物理网卡 `GetIfTable2`（含非代理流量、无域名归属），保留失败原因 |
| storage | `src-tauri/src/storage.rs` | SQLite 表：`kv`、`samples`、`pool_state`、`intel`、`events`、`traffic_minute`、`traffic_host_hour`、`quota_daily`。库文件位于 **LocalAppData**（启动时若本地不存在则从旧 Roaming 位置迁移，`prepare_db_path`）；退出时 `wal_checkpoint(TRUNCATE)` 合并 WAL；`quick_check` 做完整性检查，仅流量表 / 其索引异常时自动重建并 `REINDEX` 自愈（`repair_traffic_tables`），其他表损坏保留提示。schema 变更要兼容旧库（`CREATE TABLE IF NOT EXISTS` + 迁移）。**不要每次启动无条件删除 `<db>-shm`**：强杀后旧进程可能仍映射着它，删了重建会让新旧映射分叉写坏索引；仅在打开失败时兜底删除重试（`remove_stale_shm`） |
| scheduler | `src-tauri/src/scheduler.rs` | 后台循环：按设置间隔采集额度/情报、pending 二次采样（15s）、新情报与异常的系统通知。启动时及之后每 6 小时做一次数据库完整性检查，未通过时写日志、界面提示并发一次通知；仅当问题出在流量表 / 其索引时才自动重建流量表并 REINDEX 自愈，其他表损坏保留错误提示用户备份。每轮调度在独立任务中执行，单轮 panic 不会让后台循环停摆。窗口隐藏到托盘后继续运行 |
| engine | `src-tauri/src/engine.rs` | `AppState`（设置、运行时状态、cycle 锁）、采集/情报周期、`Dashboard` / `PlannerView` / `HistoryView`（规划图「近 N 天」跨周期回看，采样按 `planner::group_by_cycle` 分周期）组装。采集连续失败按平台退避（2/4/8 倍间隔，上限取 30 分钟与一个采集间隔中的较大者，手动刷新不受限；网络/本机代理暂不可达这类瞬时错误前 8 次每 30 秒快速重试，调度器会按各平台 `retry_at` 提前唤醒）；保存设置后的即时采集通过 `force_*_cycle` 标记交给调度器执行，不另起任务 |
| autostart | `src-tauri/src/autostart.rs` | 开机自启：用 `auto-launch` 只登记当前用户的 `HKCU\…\Run` 项（命令为程序路径 + `--autostart`，登录启动时窗口保持隐藏、只在托盘运行）。以设置 `autostart` 为准：`save_settings` 改动时先同步系统、成功才落库；启动时 `sync` 只补缺失或路径失效的登记，不覆盖任务管理器里的禁用。非正式 identifier 的实例自启项另起名称，开发 / 验证实例不会动正式版的登记 |
| commands | `src-tauri/src/commands.rs` | 暴露给前端的 Tauri 命令（camelCase 参数由 Tauri 映射到 snake_case）。查询/落库类命令一律 `#[tauri::command(async)]` |
| log / local_time | `src-tauri/src/log.rs`、`local_time.rs` | 滚动文件日志（app_data_dir 下 `quotaradar.log`，超过 512 KB 轮转为 `.log.1`；只记运行诊断，不记凭证）；本地时间格式化（事件详情与日志共用，`time` crate 的 `local-offset`） |
| UI | `src/` | Vue 3 单页五个侧栏视图（总览/额度规划/重置情报/流量/设置）+ 额度详情页（`views/PoolDetailView.vue`，从总览卡片点入），无路由库、无 UI 框架、图表为自绘 SVG，图标统一用 `components/Icon.vue`。额度池展示辅助在 `present.ts`；机场流量的「本期 / 今日」预算与差额在 `clashBudget.ts`（纯函数：固定每日预算 `套餐总量 ÷ 周期天数`，与 AI 规划口径无关，总览 `components/ClashPoolCard.vue`、详情页、规划页共用同一份计算），图表计算（时间域、时间刻度、采样缺口、按日汇总、跨周期取值）在 `components/chartMath.ts`，机场每日用量与固定预算参考线计算在 `components/quotaDaily.ts`（依赖 `clashBudget.ts`），悬停定位在 `components/useChartHover.ts`、宽度自适应在 `components/chartWidth.ts`，图表组件（`LineChart.vue`、`MultiLineChart.vue`、`QuotaTrendChart.vue`、`QuotaDailyChart.vue`）只负责渲染；规划图的视图选择由 `PlannerView` 持有并按窗口类型记在 localStorage |

数据流：`scheduler` → `engine.run_provider_cycle_if_due / run_intel_cycle_if_due` → `providers` / `intelligence` → `storage` → 发出 `qr://updated` 事件 → 前端 `get_dashboard / get_planner / get_intel` 重新拉取（`get_history` 只在规划图切到「近 N 天」时按需调用；额度详情页复用 `get_dashboard` 的数据，不单独请求）。调度器另有两个独立循环：每 2 秒采样本机流量；每 30 秒检查机场每日明细并按 5 分钟节流同步，成功后发出 `qr://quota-daily`。

## 命令

```bash
pnpm install
pnpm tauri dev                 # 开发
pnpm tauri build               # 完整构建：exe + NSIS/MSI 安装包（先退出运行中的 quotaradar.exe）
pnpm tauri build --no-bundle   # 产物 src-tauri/target/release/quotaradar.exe
pnpm build                     # vue-tsc + vite build
pnpm test                      # 前端单元测试（Node 自带的测试运行器）
cd src-tauri && cargo test     # 后端单元测试
```

## 发版

- 版本号三处同步：`package.json`、`src-tauri/Cargo.toml` 与 `src-tauri/tauri.conf.json` 的 `version`（`CHANGELOG.md` 同步整理）。
- 自动发布：推送 `v*` tag（`git tag vX.Y.Z && git push origin vX.Y.Z`）触发 `.github/workflows/release.yml`，在 `windows-latest` 用 `tauri-apps/tauri-action@v1` 构建 NSIS + MSI 并发布 GitHub Release（`contents: write` + `GITHUB_TOKEN`）；工作流不监听 `main` 提交，tag 须指向包含该工作流的提交。
- 手动兜底：`pnpm tauri build` 后在 `src-tauri/target/release/bundle/{nsis,msi}/` 取安装包，用 `gh release create vX.Y.Z ...` 上传。打包前必须退出运行中的 `quotaradar.exe`，否则覆盖 exe 时报 `拒绝访问 (os error 5)`；首次构建会下载 NSIS/WiX。
- 安装包未签名（SmartScreen 提示属预期），目前仅 Windows 版本。
- 创建 tag、推送与发布 Release 须用户明确授权（同下方提交/推送规则）。

## 安全红线（不得违反）

- 不读取、不上传、不记录任何平台登录凭证 / token / keyring；不在日志或错误信息中输出凭证。
  唯一例外（2026-12-20 用户明确授权，2026-12-21 扩展至机场额度快照）：机场套餐额度快照与每日明细直连面板时，可在内存中只读解密 QuotaPilot 的 `credentials.dpapi` 取得 `tj_auth` Cookie 用于请求 `panel.tianjiyun.org`（主站，2026-12-26 授权）与 `cn-panel.tianjiyun.org`（备用，均仅限 HTTPS，禁止跟随重定向） 的只读接口；凭据不得写日志、入库、回显或传给前端，失败时额度快照回退读 Clash Verge `profiles.yaml`、每日明细回退只读 QuotaPilot 本地数据库。
- AGY 真实采集只允许调用官方文档化命令 `agy usage --json`（只读、使用 agy 自身登录态）；不得自行读取 `~/.gemini` 凭证、刷新 OAuth token、探测 language_server 端口/CSRF 或调用 Cloud Code 内部接口。
- 不调用 `account/rateLimitResetCredit/consume` 或任何兑换、下单、写操作接口；不发模型推理请求探测额度。
- 不做第三方账号反代、不绕过官方访问限制、不启动常驻 Chromium/Playwright。
- 模拟 / 手动数据必须保留 `source`（`mock` / `manual`）与 `is_real=false`，UI 必须明确标记，不得伪装成真实数据。
- 情报不得把历史统计或社区推测描述为确定的未来重置事件；不编造 `tokenusage.dev` 未提供的字段（如预计重置时间、公告正文）。
- 展示 tokenusage.dev 数据时保留署名链接（`https://tokenusage.dev/resets`、`https://tokenusage.dev/antigravity-reset`）；默认检查间隔不低于 5 分钟。
- 采集失败时保留上一次成功快照并标记过期，不得把失败解释为额度耗尽。
- 额度百分比没有历史接口：曲线只能来自本机采样，不得用 token 用量等别的指标换算或补造历史额度；没有采样的时段在图上如实标为「未采集」。
- 开机自启只登记 / 删除当前用户 Run 项下本程序自己的那一条，不读写其他启动项或系统设置；主窗口在配置里默认不可见、启动时再显示，是为了让登录自启能静默驻留托盘，改动启动流程时别把这个行为弄丢。

## 开发规范

- 代码风格：Rust 2021 + `serde` 派生；函数保持纯逻辑可测试（参考 `planner.rs`、`events::classify`、`providers::codex::parse_rate_limits`）。
- 新增/修改解析逻辑时：先用真实响应或脱敏 fixture 写测试，再改实现。Codex 协议可用 `codex app-server generate-json-schema --out <dir>` 核对方法名与字段。
- 修改规划公式时同时更新：`planner.rs` 单元测试、`README.md` 的「额度规划与计算说明」、`docs/RESEARCH.md` 第 6 节。
- 修改机场流量预算 / 差额公式时同时更新：`clashBudget.test.ts`、`README.md` 的「机场流量预算」、`docs/RESEARCH.md` 第 6 节。固定每日预算（`T / D`）、动态的「剩余时间日均可用」（剩余 ÷ 剩余天数）和按周期进度实时变化的本期理想是三个不同的指标，名称与计算不得混用；该口径只用于机场额度池，不套到 Codex / AGY。今日用量只取机场每日明细（机场计费口径），不得用本机代理流量监控的数据替代。
- 修改异常判定时同步 `events.rs` 测试（至少覆盖：正常重置、提前重置、接口抖动不误报、二次确认成功、账户切换）。
- 前端类型（`src/types.ts`）需与 Rust 序列化结构一致；字段改名时两端一起改。
- 新增 Tauri 命令需在 `lib.rs` 的 `generate_handler!` 注册；新增权限需改 `src-tauri/capabilities/default.json`。查询/落库类命令必须声明为 `#[tauri::command(async)]` 或 `async fn`：同步命令在主线程内联执行，SQLite 操作会阻塞窗口消息循环。
- 设置相关结构体（`Settings` / `PlanConfig` / `AgyManual` 等）使用结构体级 `#[serde(default)]`，新增字段时保持这一点，否则旧库设置会整份解析失败并被回退为默认值。
- 生产 CSP 不允许内联样式：模板里不要写静态 `style="…"`，改用 class；展示逻辑优先抽成纯函数（`format.ts` / `present.ts` / `chartMath.ts`），用 `pnpm test` 覆盖。
- 图表的时间域、刻度、采样缺口、按日汇总、跨周期取值等计算放在 `components/chartMath.ts`，机场每日用量与固定预算参考线计算放在 `components/quotaDaily.ts`；`LineChart.vue`、`MultiLineChart.vue`、`QuotaTrendChart.vue`、`QuotaDailyChart.vue` 只做渲染，不要各写一份。涉及本地时间的测试（自然日刻度、按日汇总）用 `new Date(年, 月, 日, …)` 构造时间戳，不要写死 UTC 时间戳：CI 跑在 UTC 环境里。
- 设置里的开机自启开关只在 Rust 侧生效（`save_settings` → `autostart::apply`），没有也不需要前端权限；验证它时用非正式 identifier 的实例，自启项名称按 identifier 区分，不会碰正式版的登记。
- 被 `*.test.ts` 加载的纯模块，彼此之间的相对导入要带 `.ts` 扩展名（如 `import { fmtDuration } from './format.ts'`）：Node 直接执行时不解析省略扩展名的路径。
- 不引入微服务、Docker、云依赖；前端新增依赖前先确认必要性（当前仅 vue + @tauri-apps/api；测试用 Node 自带的 node:test，不引入测试框架）。
- 不在本机自动安装全局工具、不创建远程仓库、不推送；提交/推送需用户确认。

## 验证清单（收尾前）

1. `cd src-tauri && cargo test` 全部通过。
2. `pnpm test` 与 `pnpm build` 通过（vue-tsc 无错误）。
3. `pnpm tauri build --no-bundle` 成功并实际启动 `quotaradar.exe` 查看界面。
4. 总览页 Codex 卡片显示真实剩余百分比、消耗状态与重置倒计时（含重置的北京时间）；点入额度详情页可见「真实采集」来源标签、完整数据来源与重置卡。
5. 情报页能拉到 tokenusage.dev 条目，首次同步无大量未读；手动刷新后去重不重复。
6. 在设置中切换 AGY 官方 CLI / 手动 / 模拟，总览卡片来源标签随之变化（CLI 模式应出现「真实采集」与两个模型组额度池，详情页「数据来源」显示「真实采集 · agy usage --json」）；手动重置时间过期时显示「手动数据已过期」。
7. 检查 `%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db` 正常写入，`%APPDATA%\dev.quotaradar.app\quotaradar.log` 已生成。
8. 规划图：周额度默认「全周期」，x 轴按自然日标注；切「近 N 天」能跨周期显示并在重置处有竖线；程序未运行的时段标「未采集」，两端剩余相同的空档是实线平线、不同的是虚线；历史记录表按天汇总。5 小时额度仍默认「最近」、列出最近采样。
9. 设置里打开「开机自动启动」并保存：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下出现本程序的启动项；关闭后该项消失。带 `--autostart` 启动时不弹出窗口、托盘图标在；正常启动时窗口照常显示。
10. 机场套餐卡片：总览为「本期流量 / 今日流量」双栏，两栏各有理想值与各自独立的差额；今日理想预算 = 套餐总量 ÷ 周期天数，同一周期内全天固定；今日超预算时进度条封顶但比例照实显示（如 123%）；没有今日明细时显示「暂无今日明细」而不是 0；预算无法计算时理想值记为「—」、差额标签说明原因，不在同一行重复「暂无法计算」；套餐耗尽时红色优先提示「套餐流量已用尽」。详情页的套餐概况 / 本期 / 今日三节与每日图表的固定预算参考线口径一致。

## 后续维护提示

- Codex 协议升级：`account/rateLimits/read` 返回结构变化时，只需改 `providers/codex.rs` 的解析与测试。
- 新增情报源：在 `intelligence/` 新建文件，按平台返回 `SourceResult`（成功带 `Vec<IntelItem>`、失败带错误信息，一个平台失败不影响其他平台），`uid` 需全局唯一（建议 `{source}:{platform}:{id}`），`credibility` 按官方直连/官方转述/社区反馈如实标注；注意遵守来源使用条款与频率限制。首次同步状态按平台记录在 kv 的 `intel_first_sync_done:{platform}`。
- AGY CLI 输出结构变化时，只改 `providers/agy.rs` 的 `parse_usage_json` 与测试；真实样本字段见 `docs/RESEARCH.md` 第 4 节。
