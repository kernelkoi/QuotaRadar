<p align="center">
  <img src="docs/brand/icon-256.png" width="112" height="112" alt="QuotaRadar 应用图标">
</p>

<h1 align="center">QuotaRadar</h1>

<p align="center"><strong>本地优先的 AI 额度与代理流量管理工具</strong></p>

<p align="center">在一处查看 Codex、Antigravity 与机场套餐的剩余额度，规划消耗节奏，并把数据留在本机。</p>

<p align="center">
  <a href="https://github.com/kernelkoi/QuotaRadar/releases/latest"><img src="https://img.shields.io/github/v/release/kernelkoi/QuotaRadar?label=release" alt="最新 Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20x64-0078D4" alt="平台：Windows x64">
  <img src="https://img.shields.io/badge/Tauri-2-24C8DB" alt="Tauri 2">
  <img src="https://img.shields.io/badge/Vue-3-42B883" alt="Vue 3">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://github.com/kernelkoi/QuotaRadar/releases/latest">下载最新版</a> ·
  <a href="#核心功能">核心功能</a> ·
  <a href="#产品截图">产品截图</a> ·
  <a href="docs/FAQ.md">常见问题</a> ·
  <a href="CHANGELOG.md">更新日志</a>
</p>

![QuotaRadar 总览页浅色主题：Codex、Antigravity 与机场套餐额度池](docs/screenshots/overview-light.png)

> [!IMPORTANT]
> 本 README 与截图对应当前 `main` 分支（版本号仍为 `0.3.0`）。截至编写时最新公开 Release 为 [v0.3.0](https://github.com/kernelkoi/QuotaRadar/releases/tag/v0.3.0)（2026-12-22）。`main` 上尚未发布的改动包括：代理流量「本期 / 今日」双栏卡片与固定每日预算、每日流量图表、双域名容灾及稳定性修复。安装 v0.3.0 不会看到这些新界面；它们将在后续版本发布，详见 [CHANGELOG](CHANGELOG.md) 的 `Unreleased`。

## 项目介绍

QuotaRadar 是一个 Windows 桌面应用（Tauri 2 + Rust + Vue 3 + SQLite），面向同时使用 Codex、Antigravity 和机场订阅的用户，把分散各处的额度信息汇总到一块面板上：

- **看清现在**：各额度池的剩余百分比、重置时间与倒计时、当前消耗状态。
- **规划未来**：根据周期进度计算理想消耗曲线，对照实际剩余判断消耗偏快还是偏慢。
- **控制流量**：对照机场套餐总量和每日预算，区分「本期累计超支」与「今天是否超标」。
- **及时提醒**：本地异常检测、额度重置通知，以及来自 tokenusage.dev 的重置公告情报。

它**不需要注册账号，也不上传数据**；不需要输入任何平台密码或 API Key。读取方式默认只读，不兑换重置卡、不修改 Clash 配置、不代发模型请求。详细边界见 [数据安全与隐私](#数据安全与隐私)。

## 产品截图

截图由当前 `main` 源码在隔离的演示实例中运行生成，界面使用**合成示例数据**（演示用的本地 CLI 输出、模拟机场套餐与公共开发域名流量）；情报页为公开的 tokenusage.dev 条目。图中的「真实采集」标签表示该示例数据走的是真实采集通道，不代表任何真实账户、订阅或流量记录。数据目录、正式配置和系统设置均未改动。

| AI 额度规划 | 额度详情 |
| --- | --- |
| ![额度规划页：实际剩余与计划剩余曲线、各额度池摘要](docs/screenshots/planner-light.png) | ![Codex 额度详情页：指标、重置卡与数据来源](docs/screenshots/quota-detail.png) |
| **机场套餐详情与每日流量** | **本机流量监控** |
| ![机场套餐详情页：套餐概况、本期与今日消费分析、每日用量图表](docs/screenshots/proxy-detail.png) | ![流量页：今日与近 7 天域名排行、近 24 小时趋势](docs/screenshots/traffic.png) |
| **机场流量额度卡片（本期 / 今日）** | **重置情报** |
| ![机场流量额度卡片：本期流量与今日流量双栏、理想值与差额](docs/screenshots/proxy-quota.png) | ![重置情报页：tokenusage.dev 公告时间线、来源与可信度说明](docs/screenshots/intelligence.png) |
| **深色主题总览** | **深色主题设置** |
| ![总览页深色主题](docs/screenshots/overview-dark.png) | ![设置页深色主题：数据采集分组](docs/screenshots/settings-dark.png) |

其他截图：[规划页深色](docs/screenshots/planner-dark.png) · [设置页浅色](docs/screenshots/settings-light.png)。

## 核心功能

### AI 额度管理

- **Codex**：调用官方 `codex app-server` 的只读接口 `account/rateLimits/read`，读取 5 小时额度、周额度、已用 / 剩余百分比、重置时间与重置卡信息；支持在额度详情页手动选择「按卡到期规划」（仅重算计划，不兑换卡）。
- **Antigravity（AGY）**：在 `cli` 模式下调用官方 `agy usage --json`，自动把返回的每个模型组（如 Gemini Models、Claude and GPT models）作为独立额度池，各自展示 5 小时与周额度；也可切换为手动输入、模拟数据或关闭。手动与模拟数据始终带有来源标签，不会伪装成真实采集。
- **总览与详情**：展示剩余百分比、消耗状态、重置倒计时与重置的北京时间；点入额度详情页可看实际 / 计划剩余、消耗速度、偏差、重置卡、完整数据来源与 5 小时 / 周额度换算估算（本地估算，仅在样本足够时给出）。

### 额度规划

- **周期进度与理想曲线**：按实际重置时间对应的周期进度计算理想消耗比例。默认「前置」策略为前期 45% / 中期 38% / 后期 17% 的权重模板，也可切换为「均匀」消耗。
- **偏差与状态**：对比实际剩余与计划剩余，判定符合计划、消耗偏慢或消耗过快；支持提前重置、部分恢复、重置时间变化等场景下的计划重锚。
- **每日预算、速度与预测**：给出建议可用额度、近期消耗速度、预计重置时剩余 / 耗尽时间，以及短窗口与本窗口的每日预算参考。
- **历史与跨周期**：长窗口规划图默认显示全周期，也可切换「近 N 天」跨周期回看；重置位置有标记，应用未运行或采集失败的空档如实标注「未采集」。历史记录中长窗口按自然日汇总，5 小时窗口列出最近采样。
- **事件与异常**：本地采样发现重置、提前重置、额度大幅回落等异常时会经二次采样确认，再更新计划并通知。

### 代理流量（机场套餐额度）

- **本期与今日双栏卡片**：总览中的机场额度卡片分别显示「本期流量」与「今日流量」，各有独立的理想值与差额。本期展示套餐总量、实际已用、理想已用、累计冗余或超支、真实剩余、下次重置时间；今日展示今日实际已用、固定每日预算、预算余额或超支。
- **每日用量图表**：机场详情页按北京时间自然日展示每日用量与累计曲线，并带固定每日预算参考线；缺失日期显示为断点，不补零。
- **双域名容灾**：套餐快照与每日明细按「主站经本机代理 → 主站直连 → 备用站直连 → 备用站经本机代理」的顺序获取，全部失败时回退本地数据（详见 [数据来源与容灾](docs/ARCHITECTURE.md#4-机场面板双域名容灾与本地回退)）。
- **本地回退**：套餐快照可回退读取 Clash Verge 的 `profiles.yaml` 当前订阅；每日明细可回退读取 QuotaPilot 本地数据库。面板与本地明细都不可用时保留上次快照并如实提示错误，不把失败解释为「今日已用 0」。
- **口径说明**：机场流量计算只适用于机场额度池，不套用到 Codex / AGY；今日用量只取机场每日明细，不用本机流量监控代替。

### 本机流量监控

- 只读本机 Clash Verge（mihomo）的 external-controller 接口，每 2 秒采样一次，展示实时上传 / 下载速率、今日与近 7 天总量、域名流量排行和近 24 小时每分钟趋势。
- 支持按域名统计上传与下载，并明确显示已归属域名的比例；短连接可能无法归属。
- Clash 接口不可用时回退读取系统物理网卡累计收发字节，并保留失败原因；此时数据包含非代理流量，也没有域名归属。
- 本页是**本机代理核心视角的流量统计**，与本机机场套餐计费流量是两套数据，不可混用。

### 重置情报与通知

- 从 [tokenusage.dev](https://tokenusage.dev/resets) 的公开 JSON API 获取 Codex 与 Antigravity 的官方重置公告转述；界面保留来源署名、原始公告链接、发布时间、发现时间与可信度标签。
- 支持按平台筛选、仅看未读、标记已读；首次同步按平台记录，不把大量历史公告标为未读或刷屏通知。
- 异常检测与通知：新重置情报、本地额度异常与额度重置可分别开关系统通知；通知内容不包含任何凭证。

### 桌面体验

- 系统托盘常驻、后台定时采集；关闭窗口后继续在托盘运行。
- 开机自动启动（可选）：登录 Windows 后在后台启动并驻留托盘，只登记当前用户的启动项，不碰其他启动项。
- 设置改动立即生效并自动保存；支持浅色 / 深色主题；可调额度与情报采集间隔、流量历史保留天数（默认 30 天）。
- 启动时与之后每 6 小时执行数据库完整性检查，异常时记录日志并提示。

## 支持的数据来源

| 功能 | 数据来源 | 读取方式 | 失败 / 缺省处理 |
| --- | --- | --- | --- |
| Codex 额度 | 本机已登录的官方 `codex` CLI | 启动 `codex app-server`，只读调用 `account/rateLimits/read` | 保留上次成功快照并标记过期；不读取凭证文件 |
| Antigravity 额度 | 本机已登录的官方 `agy` CLI（≥ 1.5.22） | 调用 `agy usage --json`（隐藏窗口、45 秒超时） | 可切换手动输入 / 模拟数据 / 关闭，来源标签随模式变化 |
| 机场套餐与每日明细 | 天机云机场面板（主站 / 备用站），或 Clash Verge / QuotaPilot 本地数据 | 面板只读接口；无面板权限时读 `profiles.yaml` / 本地数据库 | 保留上次快照并提示；没有今日明细时显示「暂无今日明细」而非 0 |
| 本机流量 | Clash Verge（mihomo）external-controller；或系统物理网卡 | 本机回环接口只读查询；网卡统计用 `GetIfTable2` | 回退网卡时界面标明来源并提示含非代理流量 |
| 重置情报 | `tokenusage.dev` 公开 JSON API | 无需鉴权，按间隔轮询（默认不低于 5 分钟） | 单个平台失败不影响其他平台，保留上次结果与错误说明 |

> 机场每日明细与双域名容灾当前适配天机云面板：面板凭据来自本机 QuotaPilot 的 `credentials.dpapi`，仅在内存中只读解密取得 `tj_auth` Cookie，不写日志、不入库、不回传前端；仅向 `panel.tianjiyun.org` 与 `cn-panel.tianjiyun.org` 发送，仅限 HTTPS，禁止跟随重定向。未安装 QuotaPilot 或使用其他机场时，可回退读取 Clash Verge 的订阅快照（可能没有每日明细）。配额与限制请以服务商条款为准。

## 下载与安装

最新公开版本下载地址：[github.com/kernelkoi/QuotaRadar/releases/latest](https://github.com/kernelkoi/QuotaRadar/releases/latest)。

当前最新 Release 为 **v0.3.0**，提供 Windows x64 安装包：

- **NSIS**：`QuotaRadar_*_x64-setup.exe`
- **MSI**：`QuotaRadar_*_x64_en-US.msi`

安装说明：

1. 目前仅提供 Windows 版本，在 Windows 11 上开发与验证；其他 Windows 版本未经验证。
2. 需要 Microsoft Edge WebView2 Runtime（Windows 11 通常已自带；若缺失请按系统提示或从微软官网安装）。
3. 安装包**未做代码签名**，首次运行可能出现 SmartScreen 提示，属预期行为；确认来源后可选择「更多信息 → 仍要运行」。
4. 安装后直接运行即可，无需注册 QuotaRadar 账号，也不需要输入任何平台密码或 API Key。
5. 真实 Codex / AGY 采集依赖本机已安装并登录的对应 CLI；没有 CLI 时 AGY 可先用手动输入或模拟数据体验规划流程。

> [!NOTE]
> v0.3.0 已包含 AI 额度采集与规划、重置情报、本机流量监控，以及机场额度的基础展示。本 README 中描述的「本期 / 今日双栏卡片、固定每日预算、每日流量图表、双域名容灾」来自 `main` 分支，尚未随 v0.3.0 发布；如需体验可以从源码构建，或等待下一版本 Release。

## 快速开始

1. **启动应用**：首次打开进入总览页；底部状态栏显示采集状态。关闭窗口后程序驻留系统托盘，右键托盘图标可显示主窗口或完全退出。
2. **看 AI 额度**：总览页展示 Codex 与 Antigravity 额度池；点击某个窗口卡片进入额度详情页。若 Codex / AGY 尚未配置，卡片会如实显示失败原因。
3. **配置 AGY 模式**：进入「设置 → 数据采集 → Antigravity (AGY) 数据来源」，选择官方 CLI（推荐）、手动输入、模拟数据或关闭。
4. **配置机场与流量（可选）**：安装并配置好 Clash Verge / mihomo 后，应用会自动读取本机流量；机场额度可读取 Clash Verge 订阅配置，若本机已有 QuotaPilot 配置，还能读取面板每日明细（当前适配天机云面板）。
5. **打开开机启动（可选）**：在「设置 → 数据采集 → 开机自动启动」打开；之后登录 Windows 会静默启动并驻留托盘。
6. **查看更新**：在总览或规划页查看当前周期进度与预计重置；重置情报页可筛选未读情报与来源说明。

更多使用问题见 [docs/FAQ.md](docs/FAQ.md)。

## 额度规划与计算说明

### AI 额度规划

- **周期进度** = 已过时间 ÷ 当前重置周期时长（按实际重置时间计算，不按自然日切分）。
- **理想消耗**：默认前置策略分前期 / 中期 / 后期，权重模板为 `[25, 20]`、`[15, 13, 10]`、`[9, 8]`，对应 45% / 38% / 17%；阶段内做分段线性累计。均匀策略直接按周期进度线性消耗。
- **计划剩余** = 100% − 理想已用比例；提前重置、部分恢复、重置时间变化或额度大幅回落经二次采样确认后，以确认时的剩余额度为新基线重算计划（重锚）。
- **偏差** = 实际剩余 − 计划剩余；超过阈值时判定为消耗过快或偏慢，并给出建议与预测。周期刚开始（进度低于 10%）时不做平均速度外推，避免误判。
- **预算与速度**：每日预算与预计耗尽 / 重置时剩余为规划参考；短窗口与手动 / 模拟数据的可用指标以界面实际标注为准。

### 机场流量预算

以下计算只用于机场额度池，与 AI 额度规划相互独立：

```text
周期天数 D = (周期结束时间 − 周期开始时间) / 86400

本期理想已用 = 套餐总量 × 当前周期进度
本期差额     = 本期理想已用 − 本期实际已用

今日理想预算 = 套餐总量 ÷ 周期天数 D        （同一周期内全天固定）
今日差额     = 今日理想预算 − 今日实际已用
剩余时间日均可用 = 套餐真实剩余 ÷ 剩余天数  （随时间与用量变化的动态参考值）
```

- **差额符号**：以「理想 − 实际」计算，正数表示低于理想（本期为冗余，今日为仍可用预算余额），负数表示超出理想（超支），差值在 0.5 MiB 以内视为持平。
- **数值示例**：套餐总量 200 GiB、周期 30 天，当前周期进度 50%，则本期理想已用 `200 × 50% = 100 GiB`。若实际已用 112 GiB，本期差额 `100 − 112 = −12 GiB`，即累计超支 12 GiB；若实际已用 95 GiB，差额 `+5 GiB`，即累计冗余 5 GiB。今日理想预算 `200 ÷ 30 ≈ 6.67 GiB`；若今日已用 4.20 GiB，今日差额 `+2.47 GiB`（今日预算还可覆盖约 2.47 GiB）；若今日已用 8.00 GiB，差额 `−1.33 GiB`（今日超支 1.33 GiB）。
- **三个指标不可混用**：本期理想已用随周期进度实时变化；今日理想预算固定为 `总量 ÷ 周期天数`；剩余时间日均可用是 `真实剩余 ÷ 剩余天数` 的动态值（距重置不足 1 天时不折算，以实际剩余为准）。
- **两种差额不可相加**：本期差额比较的是累计已用与线性理想，今日差额比较的是单日已用与固定预算，业务口径不同，不能相加。
- **今日按北京时间（UTC+8）自然日**统计，不受系统时区影响；没有当日真实明细时显示「暂无今日明细」，不显示为 0。
- **真实剩余以套餐实际值为准**：今日预算只是规划参考，套餐真实剩余可能低于预算余额；「套餐流量已用尽」以真实剩余为 0 判定并优先提示。
- **流量周期与订阅到期时间可能不同**：重置时间优先取面板返回的 `nextResetAt`，缺失时回退 `expiredAt`；没有周期起点时无法计算本期理想与今日预算，界面会说明原因而不是编造数值。

详细架构、容灾顺序与实现位置见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)，算法研究记录见 [docs/RESEARCH.md](docs/RESEARCH.md)。

## 数据安全与隐私

- **本地优先**：额度设置、历史采样、每日流量明细、情报与事件保存在本机 SQLite 数据库：
  - 数据库：`%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db`（首次启动会从旧版 `%APPDATA%` 位置迁移）
  - 诊断日志：`%APPDATA%\dev.quotaradar.app\quotaradar.log`（超过 512 KB 轮转为 `.log.1`，不记录凭证）
- **不读取的凭证**：QuotaRadar 不读取或记录 Codex / Antigravity 的登录凭证、keyring，不调用兑换、下单、写操作接口，也不发模型推理请求探测额度；唯一的机场面板 Cookie 例外仅用于只读请求上述两个 HTTPS 主机，且只存在于内存。
- **本机流量**：只读 mihomo 接口与网卡计数，不修改 Clash 配置；控制器密钥只用于本机请求，不落库、不打印。
- **模拟 / 手动数据**：始终带 `mock` / `manual` 来源与「非真实采集」标识，界面明确区分。
- **情报来源**：不把历史统计或社区推测写成确定的未来重置事件，不编造 tokenusage.dev 未提供的字段；发现失败时保留上次快照并标记过期。
- **备份与清理**：如需重装或备份，请先**完全退出** QuotaRadar，再复制上述 `.db` 文件及其同目录的 `-wal` / `-shm` 文件；不要只删数据库或日志中的一个文件。详细建议见 [docs/FAQ.md](docs/FAQ.md#数据保存在哪里如何备份)。

## 常见问题

- **为什么总览没有机场额度？** 未检测到 Clash Verge 订阅或 QuotaPilot 面板数据时会不显示或提示失败；本机流量监控与机场套餐额度是两套独立数据。
- **为什么今日流量显示「暂无今日明细」而不是 0？** 没有拿到当天的真实面板明细时，0 会被误读为「今天没花钱」；应用选择如实提示未知。
- **安装包提示 SmartScreen？** 安装包尚未签名，属预期；请确认从本仓库 Release 下载。
- **如何彻底退出？** 关闭窗口只会隐藏到托盘，请右键托盘图标选择退出，才能结束后台采集。
- **能读取我的账号密码吗？** 不能，也不需要。采集只使用本机官方 CLI 的已登录会话；机场面板例外见上文说明。

更多问题（WebView2、数据库备份、模拟数据、日志、开机自启等）见 [docs/FAQ.md](docs/FAQ.md)。

## 技术架构

模块化单体的 Tauri 2 桌面应用：前端 Vue 3 + TypeScript（无路由库、无 UI 框架、SVG 自绘图表），后端 Rust（Tokio 调度 + rusqlite/SQLite）；额度与情报由后台调度循环采集入库，另有独立的 2 秒本机流量采样与每日明细同步循环；前端通过 Tauri 命令与 `qr://updated` / `qr://quota-daily` 事件按需刷新视图。

| 层 | 主要模块 |
| --- | --- |
| 采集 | `providers/`（Codex、AGY、机场额度）、`intelligence/tokenusage.rs`、`traffic.rs`、`quota_history.rs` |
| 核心逻辑 | `planner.rs`（额度规划）、`events.rs`（异常与重置判定）、`engine.rs`（周期与视图组装）、`clashBudget.ts`（机场预算纯函数） |
| 调度与存储 | `scheduler.rs`、`storage.rs`（SQLite：`samples`、`pool_state`、`intel`、`events`、`traffic_minute`、`traffic_host_hour`、`quota_daily` 等）、`autostart.rs` |
| 接口与界面 | `commands.rs`（Tauri 命令）、`src/views/`（总览 / 规划 / 额度详情 / 重置情报 / 流量 / 设置）、`src/components/`（图表与卡片） |

系统架构图、采集数据流、双域名容灾流程与算法细节见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 本地开发

环境以仓库 CI 配置为准：Windows 11、Node.js 22、pnpm 10、Rust stable（MSVC 工具链）、WebView2 Runtime，以及 Windows C++ 构建工具。可选已登录的 `codex` / `agy` CLI（agy ≥ 1.5.22）用于本地验证真实采集；仓库不引入测试框架，前端测试使用 Node 自带 `node:test`。

```bash
pnpm install                    # 安装依赖
pnpm tauri dev                  # 启动开发环境
pnpm test                       # 前端单元测试（node:test）
pnpm build                      # vue-tsc 类型检查 + vite 构建
cd src-tauri && cargo test      # 后端单元测试
pnpm tauri build --no-bundle    # 生成 src-tauri/target/release/quotaradar.exe
pnpm tauri build                # 完整构建 exe + NSIS/MSI 安装包（先退出运行中的 quotaradar.exe）
```

发版由维护者操作：同步 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 三处版本号与 `CHANGELOG.md`，推送 `v*` tag 触发 `.github/workflows/release.yml`，在 `windows-latest` 自动构建并发布 NSIS + MSI。贡献流程与规范见 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [AGENTS.md](AGENTS.md)。

## 文档导航

| 文档 | 内容 |
| --- | --- |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | 架构图、采集与展示流程、双域名容灾与本地回退、算法与存储细节 |
| [docs/RESEARCH.md](docs/RESEARCH.md) | Codex / AGY 协议实测记录、tokenusage.dev 数据格式、机场预算口径研究 |
| [docs/FAQ.md](docs/FAQ.md) | 安装、使用、隐私、数据路径与常见故障 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 开发环境、检查命令、提交与 PR 要求 |
| [SECURITY.md](SECURITY.md) | 漏洞报告渠道与安全说明 |
| [CHANGELOG.md](CHANGELOG.md) | 版本更新日志（含未发布改动） |
| [AGENTS.md](AGENTS.md) | 项目维护与安全红线（面向维护者 / AI 协作） |
| [LICENSE](LICENSE) | MIT 许可证 |

## 致谢与数据来源

- 重置情报来自 [tokenusage.dev](https://tokenusage.dev/resets)（Antigravity 另见 [antigravity-reset](https://tokenusage.dev/antigravity-reset)）；QuotaRadar 仅展示其公开条目并保留署名与原文链接，不对其准确性作担保。
- 机场套餐额度与每日明细来自服务商面板只读接口；无面板数据时回退 Clash Verge 配置与 QuotaPilot 本地库，QuotaRadar 与 QuotaPilot 独立。
- 感谢 [Tauri](https://tauri.app/)、[Vue](https://vuejs.org/)、[Rust](https://www.rust-lang.org/) 与捆绑字体 VDSans / VDSerif（OFL，许可见 `src/assets/fonts/OFL.txt`）。

## 许可证

本项目采用 [MIT License](LICENSE)。QuotaRadar 是第三方本地工具，与 OpenAI、Anthropic、Google 及各机场服务商无隶属关系；使用第三方服务时请遵守其服务条款。
