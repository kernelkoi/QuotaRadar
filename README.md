<p align="center">
  <img src="docs/brand/icon-256.png" width="112" height="112" alt="QuotaRadar 图标" />
</p>

<h1 align="center">QuotaRadar</h1>

<p align="center">
  <strong>本地优先的 AI 额度监控与重置情报雷达</strong><br />
  轻量、只读、不消耗推理额度的 Windows 桌面工具
</p>

<p align="center">
  <img alt="Windows 11" src="https://img.shields.io/badge/Windows-11-0078D4?logo=windows11&logoColor=white" />
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white" />
  <img alt="Vue 3" src="https://img.shields.io/badge/Vue-3-42B883?logo=vue.js&logoColor=white" />
  <img alt="Rust 2021" src="https://img.shields.io/badge/Rust-2021-000000?logo=rust&logoColor=white" />
  <img alt="License MIT" src="https://img.shields.io/badge/License-MIT-D97757" />
</p>

<p align="center">
  <img src="docs/screenshots/overview-light.png" width="760" alt="QuotaRadar 总览界面" />
</p>

<!-- 品牌标识：图标主色 #D97757，内部图形 #FCFCFB -->

它回答三个问题：

1. **额度监控**：我现在还有多少 AI 额度？什么时候重置？
2. **额度规划**：按照我的消耗计划，现在应该剩多少？是偏快还是偏慢？
3. **重置情报**：官方是否可能额外重置额度？能否提前获知？

> 独立项目，不共享 QuotaPilot 的业务代码。

## 界面预览

| 总览（浅色） | 额度规划 | 设置（深色） |
| --- | --- | --- |
| ![总览](docs/screenshots/overview-light.png) | ![额度规划](docs/screenshots/planner-light.png) | ![设置](docs/screenshots/settings-dark.png) |

## 特性

- **真实额度采集**
  - **Codex**：通过官方 `codex app-server` 的只读 JSON-RPC 接口 `account/rateLimits/read` 读取短周期 / 周额度 / 重置卡。
  - **Antigravity**：调用官方文档化的 `agy usage --json`（需已登录的 agy ≥ 1.5.22），返回的 Gemini、Claude & GPT 模型组各自成为独立额度池；也支持手动输入、模拟数据或关闭，并在界面明确标记数据来源。
- **个性化额度规划**：前置消耗（前期 45% / 中期 38% / 后期 17%）与均匀消耗两种模式，支持偏差阈值、临时加速；按真实重置时间计算周期进度，非整数天分段线性插值。
- **5 小时 ↔ 周额度换算估算**（本地估算，非官方数据）：只用近 30 天本机真实采集的历史采样，推算「1 个完整 5 小时额度 ≈ X% 周额度（约 Y 个/周）」，总览 5 小时卡片与额度详情页「额度指标」展示并注明估算依据；手动输入、模拟数据不参与估算，样本不足时不显示。
- **重置情报雷达**：聚合 tokenusage.dev 公开数据，标注可信度与原始帖子链接；去重、未读管理、Windows 系统通知（首次同步不刷屏）。额度池进入新的重置周期（含 5 小时额度）时也会发系统通知。
- **情报 × 规划联动**：官方重置公告提醒；临时加速需用户手动确认；只有本地采集确认真实恢复后才更新额度周期。
- **异常检测**：识别正常重置、疑似提前重置、部分额度恢复、重置时间变化、规则变化、额度大幅回落与账户切换；恢复 / 回落类异常需约 15 秒后的二次采样确认，避免接口抖动误报。正常重置（含 5 小时额度重置）可单独开启系统通知。
- **安静克制的界面**：中文字体、暖色浅色（默认）/ 深色主题（右上角一键即时切换）、托盘常驻后台调度、可开关的开机自启（登录后静默驻留托盘）、设置改动立即生效并自动保存、设置分组收在侧边栏「设置」折叠块中、自绘 SVG 图表、无 UI 框架与路由库。

## 下载

在 [Releases](https://github.com/kernelkoi/QuotaRadar/releases) 下载最新的 Windows 安装包（`QuotaRadar_*_x64-setup.exe` 或 `.msi`）。安装包未做代码签名，首次运行若出现 SmartScreen 提示，请选择「更多信息 → 仍要运行」。真实采集需本机已安装并登录 `codex` / `agy` CLI；Antigravity 也可在设置中改用手动输入或模拟数据（Codex 仅支持真实采集，可在设置中单独关闭）。

## 快速开始

环境要求：Windows 11、Node.js ≥ 22 + pnpm、Rust（MSVC 工具链）、WebView2 Runtime、已登录的 Codex CLI（`codex` 在 PATH 中）。

```bash
# 开发模式（热更新）
pnpm install
pnpm tauri dev

# 生产构建（不打安装包）
pnpm tauri build --no-bundle
# 产物：src-tauri\target\release\quotaradar.exe

# 等价的 package.json 快捷脚本
pnpm app:dev                   # 同 pnpm tauri dev
pnpm app:build                 # 同 pnpm tauri build --no-bundle
```

运行测试：

```bash
cd src-tauri
cargo test          # 后端单元测试（规划算法、异常检测、解析器、存储）
cd ..
pnpm test           # 前端单元测试（Node 自带测试运行器，覆盖格式化、额度池展示辅助与图表计算）
pnpm build          # vue-tsc 类型检查 + 前端构建
```

本地数据位置：`%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db`（SQLite，WAL 模式）。`%APPDATA%\dev.quotaradar.app\quotaradar.log` 是运行诊断日志（数据库错误、采集失败原因；超过 512 KB 轮转为 `.log.1`，不含任何凭证）。删除这两个目录即可重置全部本地数据。

应用启动时及之后每 6 小时做一次数据库完整性检查；未通过时界面顶部会提示、日志里有问题详情，并按通知开关发送一次系统通知。

## 发版

1. 同步修改版本号：`package.json`、`src-tauri/Cargo.toml` 与 `src-tauri/tauri.conf.json` 的 `version` 保持一致（如 `0.2.0`），并把 `CHANGELOG.md` 的 `[Unreleased]` 整理为新版本条目。
2. 提交并推送 `main`。
3. 打 tag 并推送：

   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```

4. `.github/workflows/release.yml` 收到 `v*` tag 推送后，会在 `windows-latest` 上自动执行 `pnpm tauri build`，生成 NSIS（`QuotaRadar_*_x64-setup.exe`）与 MSI（`QuotaRadar_*_x64_en-US.msi`）安装包并直接发布为 GitHub Release。工作流只监听 tag 推送，不监听 `main` 提交；tag 必须指向包含工作流的提交。

手动发版兜底（本地已登录 `gh`）：

```bash
pnpm tauri build    # 生成 src-tauri/target/release/bundle/{nsis,msi}/
gh release create v0.2.0 --title "QuotaRadar v0.2.0" --notes "更新说明" \
  src-tauri/target/release/bundle/nsis/*.exe \
  src-tauri/target/release/bundle/msi/*.msi
```

注意事项：打包前先退出正在运行的 `quotaradar.exe`，否则无法覆盖可执行文件（`failed to remove file ... 拒绝访问 (os error 5)`）；首次构建会下载 NSIS / WiX 打包工具。安装包未做代码签名，Windows 首次运行会出现 SmartScreen 提示（「更多信息 → 仍要运行」），目前仅提供 Windows 版本。

## 功能与数据真实性

| 功能 | 状态 | 数据来源 | UI 标记 |
| --- | --- | --- | --- |
| Codex 额度监控（短周期 + 周额度 + 重置卡） | **真实采集** | 官方 `codex app-server` 只读 JSON-RPC `account/rateLimits/read` | 绿色「真实采集」 |
| Antigravity 额度监控 | **真实采集**（官方 CLI）/ 手动输入 / 模拟数据 | 官方 `agy usage --json`（只读，使用 agy 自身登录态，需 agy ≥ 1.5.22）；或用户手动填写 / 显式启用模拟 | 绿色「真实采集」/ 蓝色「手动输入」/ 黄色「模拟数据」 |
| 重置情报雷达 | **真实采集** | tokenusage.dev 公开 JSON API（`/api/resets`、`/api/antigravity-resets`） | 标明来源、可信度与原始帖子链接 |
| 个性化额度规划 | 本地计算 | 上述额度 + 用户策略 | — |
| 异常恢复检测 | 本地计算 | 历史额度快照对比 + 二次采样确认 | 记录在「历史重置记录」 |

安全边界：

- Codex 采集只读、不发送推理请求、不消耗额度、不读取凭证文件、不兑换重置卡。
- Antigravity 官方 CLI 采集只调用已登录 agy 的只读 `usage --json`（不读取/刷新凭证、不调内部接口、不发推理请求、不消耗额度），自动定位 PATH 中的 `agy` 或 `%LOCALAPPDATA%\magpie-agy-cli\agy.exe`（可用 `ANTIGRAVITY_CLI_PATH` 指定）。
- 手动输入只用于计算，不会伪装成真实采集；重置时间已过会标记「数据已过期」。
- 采集失败时保留上一次成功的数据并标记过期，不会把失败当成额度耗尽。

## 页面

- **总览**：额度池按 Antigravity · Gemini Models → Antigravity · Claude and GPT models 的顺序展示；每个池内按周额度 → 5 小时额度从左到右排列。每个额度窗口显示实际剩余百分比、额度条（实际剩余填充 + 理想剩余「理想 X%」标记）、消耗速度状态与偏差（消耗偏慢 / 符合计划 / 消耗偏快 / 消耗过快）、重置倒计时与重置的北京时间；5 小时窗口卡片右侧显示与周额度的换算估算（仅真实采集且样本足够时，悬停可看采样依据与周期波动）；机场套餐额度池采用「本期流量 / 今日流量」双栏（见「规划算法 · 代理流量预算」）：左栏为本期已用、理想已用（按周期进度）与累计差额（「可多用」/「已超用」）、真实剩余与距重置；右栏为今日已用、固定每日理想预算与今日差额（「还可用」/「已超用」），超过预算时进度条封顶但比例照实显示（如 123%），悬停可看计算口径；两组差额相互独立、不可相加；池上方显示官方重置公告提醒（最新情报）。点击额度卡片进入额度详情页。
- **额度详情**（从总览卡片点入）：实际剩余 / 计划剩余，消耗速度状态与偏差、今日剩余建议可用（短窗口为本窗口剩余建议可用）、预计重置时剩余、预计耗尽时间（至少 1 小时历史后）、近期消耗速度、5 小时 ↔ 周额度换算估算（额度指标）、当前策略（含临时加速状态与重锚说明）、距重置与当前周期、重置卡（展示到期时间，可手动启用按卡到期规划；不自动兑换）、完整数据来源（采集方式、账户、数据状态、最近成功采集），并可跳转到该窗口的规划曲线。机场套餐的详情页改为「套餐概况 / 本期消费分析 / 今日消费分析」三节（与总览同一份预算计算），每日图表在累计曲线下方增加单日用量柱与固定预算参考线（超出预算的日期用警告色，没有明细的日期不补零）。
- **额度规划**：实际剩余曲线 vs 计划剩余曲线（自绘 SVG；单池图带计划 ± 偏差阈值走廊带，「最近」视图 Y 轴随数据自适应），三种时间范围按窗口类型记住（长窗口默认「全周期」）：
  - **最近**：只画有数据的时段；**全周期**：以整个周期为坐标轴，数据从左往右逐步填满；**近 N 天**：跨周期回看，重置处有竖线标记（按需从本地库加载）。
  - 时间轴落在整点 / 本地 0 点上，跨多天按自然日标注日期与星期。
  - 没有采样的时段（程序未运行、采集失败）标为「未采集」：缺口两端剩余相同时连成平线（周期内剩余只降不升，这样画是准确的），不同则用虚线连接，悬停时注明数值是按两端插值的。
  - 其余：当前时间标记、前中后期策略、每日预算表、按自然日汇总的历史表（短窗口仍列最近采样）、重置 / 异常事件；全部额度池对比图使用统一圆形标记并抽稀显示，避免标记堆叠。鼠标悬停在图上会显示该时刻的实际剩余 / 计划剩余 / 偏差 / 周期进度。
- **重置情报**：按平台 / 未读筛选；按日期分组的时间线（官方公告经第三方监测转述）；原始公告跳转；标记已读；本机识别的历史重置记录。
- **设置**（改动立即生效并自动保存）：分组收在侧边栏「设置」折叠块下（数据采集 / 额度策略 / 通知），点击「设置」展开或收起，选中分组即切换，正文不再有第二列导航。数据采集：Codex 采集开关与间隔、开机自动启动（登录后在后台启动并驻留托盘，只登记当前用户的启动项）、AGY 数据来源（官方 CLI / 手动 / 模拟 / 关闭）、tokenusage.dev 情报源与检查间隔；额度策略：各额度池消耗模式、偏差阈值、临时加速；通知：系统通知总开关、新重置情报提醒、额度重置时提醒（5 小时 / 周期额度，本机采样确认进入新重置周期时通知）、异常提醒（二次采样确认后）。主题由右上角按钮即时切换。采集连续失败时会自动退避重试（2 / 4 / 8 倍间隔，上限取 30 分钟与一个采集间隔中的较大者），这里会显示下次自动重试时间；立即刷新不受退避限制。

## 规划算法

每个平台、每个额度池、每个窗口独立计算，均基于接口返回的真实重置时间：

- 周期进度 `p = (now − (resetsAt − windowMinutes×60)) / (windowMinutes×60)`。
- 默认前置消耗策略（7 天）：前期 2 天 45%（第 1–2 天权重 25/20）、中期 3 天 38%（15/13/10）、后期 2 天 17%（9/8）。阶段内分段线性插值，非整数天同样适用；自定义阶段天数时按模板重采样并保持占比。
- 支持「均匀消耗」模式、偏差预警阈值（默认 ±5pp）、临时加速消耗（仅用户手动启用）。临时加速在确认真实重置或提前重置后自动关闭，不会继续加速新周期。
- **计划剩余 = 原始理想剩余比例 × 100%**；启用临时加速时，原始理想剩余比例先做 `raw_remaining.powf(1.5)` 幂次压缩。
- 外部额度突变（提前重置、部分恢复、重置时间变化、额度规则变化、额度大幅回落）会以确认时的剩余额度为新基线、以当前重置时间为截止重算计划；普通消耗不重锚，只累计偏差。重锚后的今日预算与每日预算从锚点当天重新切分。
- 重置卡临期：可用卡过期时间早于本窗口重置时间时，可在额度详情页手动启用「按卡到期规划」，以卡过期时间为计划截止重算（只重算计划，不兑换卡）；卡被兑换、替换或过期后自动恢复普通计划。
- 状态判定：偏差 `实际剩余 − 计划剩余` 超过 +阈值 → 消耗偏慢；低于 −阈值 → 消耗偏快；若同时实际剩余已耗尽，或（周期进度 ≥ 10% 时）按周期平均速度外推到重置会耗尽 → 消耗过快。进度不足 10% 时不做外推，避免周期刚开始就误判。
- 今日建议可用 = `plan(now) − plan(当日结束)`（按周期内第 N 天）。
- 近期消耗速度与预计重置时剩余：只取当前窗口内的采样（按重置时间与窗口时长过滤，含 120 秒时钟容差），对最近 6 小时（不足则 24 小时）至少 2 点、跨度 ≥1 小时的采样做最小二乘斜率；预计重置时剩余 = 当前剩余 − 斜率 × 距重置小时数（下限 0），为 0 即标记“重置前会耗尽”。手动输入数据只保留最新快照，不写入历史采样。

### 代理流量预算（机场套餐）

代理流量是「本期累计 + 今日用量」两个维度，与 AI 额度的周 / 5 小时窗口语义不同，计算在前端 `src/clashBudget.ts`（纯函数，Node 单测覆盖），只用于机场额度池，不套用到 Codex / AGY。设套餐总量 `T`、周期起止 `S`、`E`（秒级时间戳，来自机场面板下次重置时间；周期起点取 QuotaPilot 当前周期或每日明细记录的周期起始日期，二者对不上时视为周期未知）、周期天数 `D = (E − S) / 86400`、实际累计已用 `U`、今日已用 `A`：

- **本期理想已用** `I_cycle = T × clamp((now − S) / (E − S), 0, 1)`（线性均匀消耗，按实际周期进度实时变化），**本期差额** `B_cycle = I_cycle − U`：正数「可多用」，负数「已超用」，|差| < 0.5 MiB「与理想持平」。额度快照过期时按采集时刻计算进度，保证理想与实际是同一时刻的对比。
- **今日理想预算（固定每日预算）** `I_today = T / D`：同一周期内只要套餐总量与周期时长不变就保持固定，凌晨与深夜、用多用少都一样；**不**使用「剩余 ÷ 剩余天数」「每日预算 × 当日时间进度」或任何随历史消费浮动的公式。**今日差额** `B_today = I_today − A`：正数「还可用」，负数「已超用」。周期不足一天或周期未知时不计算每日预算。
- 两组差额相互独立（本期冗余 / 今日超用等四种组合都可能出现），不能相加；本期差额按截至当前时间的进度比较，今日差额按完整自然日的固定预算比较。
- 今日用量按**北京时间自然日**统计，来自机场每日明细（机场计费口径，不是本机代理流量监控）；每日 00:00 重新计数，这只是统计口径，机场不会因此发放新流量。没有今天的明细时显示「暂无今日明细」而不是 0；跨零点后前端按后端下发的数据所属日期丢弃仍属于昨天的缓存数据。
- 预算只是规划参考：套餐真实剩余以 `max(0, T − U)` 为准。预算余额超过真实剩余时提示「套餐仅剩 X」，套餐耗尽时优先显示「套餐流量已用尽」、预算余额降为参考值；差额本身不截断。
- **剩余时间日均可用** = 真实剩余 ÷ 剩余天数，是随时间与用量变化的动态参考值，只在详情页与规划页单独命名展示；距重置不足一天时不再折算，直接看实际剩余。
- 降级：周期起点 / 时长缺失时仍展示套餐总量、真实已用、真实剩余与距重置，不假设 30 天；总览卡片上理想值记为「—」、差额标签说明「缺少周期起点，暂无法计算差额」，详情页显示「暂无法计算」；到达重置时间后停止沿用旧周期预算，等待新周期数据。

## 异常检测

对比同一池/窗口的前后采样，识别：正常重置、疑似提前重置、部分额度恢复（≥5pp）、重置时间变化、额度规则变化（窗口时长变化）、额度大幅回落（短时间下降 ≥20pp）、账户切换。恢复 / 回落类异常（提前重置 / 部分恢复 / 重置时间变化 / 额度回落）先进入待确认，约 15 秒后强制二次采样，一致才记为事件；不一致视为接口抖动丢弃。Codex 5 小时窗口的 `resetsAt` 会随读取时间自然顺延，若位移与经过时间一致（容差 120 秒）则视为滚动窗口正常现象，不记为重置时间变化。

## 情报源与署名

- Codex 公告：`https://tokenusage.dev/api/resets`；Antigravity 公告：`https://tokenusage.dev/api/antigravity-resets`。
- 数据由 tokenusage.dev 监测官方账号公开帖记录，属于**官方公告的第三方监测转述**；接口不含公告正文与预计重置时间。
- 复用条件：界面与文档保留署名链接，见「重置情报」页的「数据署名」卡片。
- 默认每 5 分钟检查一次（数据源自身每 5 分钟轮询，`s-maxage=15`），支持手动刷新。首次同步的历史消息全部标记已读且不通知；之后只有新消息才触发 Windows 系统通知。去重基于 `tokenusage:{platform}:{postId}`。

## 技术栈与架构

- **前端**：Vue 3 + TypeScript + Vite，单页四视图（总览 / 额度规划 / 重置情报 / 设置）+ 额度详情子页，无路由库、无 UI 框架，图表为自绘 SVG。
- **后端**：Rust（Tauri 2）模块化单体；SQLite（rusqlite bundled）存 `kv`、`samples`、`pool_state`、`intel`、`events`；系统托盘常驻。
- **数据流**：`scheduler` → `engine.run_provider_cycle_if_due / run_intel_cycle_if_due` → `providers` / `intelligence` → `storage` → 发出 `qr://updated` 事件 → 前端重新拉取视图。保存设置后由调度器立即补跑一轮。

```
QuotaRadar/
├─ src/                         Vue 3 + TS 前端
│  ├─ views/                    Overview / PoolDetail（从总览点入）/ Planner / Intel / Settings
│  ├─ components/               ProgressBar / LineChart / MultiLineChart（自绘 SVG）/ IntelAlert / Icon（SVG 图标）
│  │  ├─ chartMath.ts           两个图表共用的纯计算（时间域、Y 轴、时间刻度、采样缺口、按日汇总、跨周期取值、悬停取值与提示框定位）+ 单测
│  │  ├─ useChartHover.ts       两个图表共用的悬停定位
│  │  ├─ chartWidth.ts          图表宽度自适应（按容器实际宽度设置 viewBox）
│  │  └─ QuotaDailyChart.vue    机场套餐每日用量（对比固定预算）与累计用量图
│  ├─ assets/fonts/             本地 VDSans / VDSerif 字体（OFL）
│  └─ api.ts / types.ts / format.ts / present.ts（额度池展示辅助）/ clashBudget.ts（机场流量预算与差额）/ style.css
├─ src-tauri/                   Rust 后端（Tauri 2）
│  └─ src/
│     ├─ providers/             codex.rs（app-server）、agy.rs（官方 CLI / 手动 / 模拟）
│     ├─ planner.rs             规划算法 + 单元测试
│     ├─ events.rs              异常检测 + 二次采样确认
│     ├─ intelligence/          tokenusage.rs 适配器
│     ├─ storage.rs             SQLite
│     ├─ scheduler.rs           后台调度 + 通知
│     ├─ engine.rs              状态、采集周期（含失败退避）、视图组装（含「近 N 天」跨周期历史）
│     ├─ autostart.rs           开机自启（当前用户 Run 项，以设置为准）
│     ├─ local_time.rs          本地时间格式化（事件详情 / 日志）
│     ├─ log.rs                 滚动文件日志
│     └─ commands.rs / lib.rs   Tauri 命令、托盘、窗口事件
├─ docs/RESEARCH.md             技术调研与实测记录
├─ docs/ARCHITECTURE.md         架构与运行流程说明
├─ docs/design/                 设计稿、字体与改造前后截图
├─ docs/brand/                  品牌图标源文件与旧图标
├─ docs/screenshots/            README 截图
└─ preview/                     界面方案预览页（5 小时换算卡片、设置侧边栏分组）
```

## 已知限制

- AGY 真实采集依赖本机已登录的 agy CLI（≥ 1.5.22）；满额窗口可能不提供重置时间，此时该窗口不计算计划偏差。
- 系统通知在未安装的绿色 exe 下可能受 Windows AUMID 限制，应用内未读角标与告警始终可用。
- 预计耗尽时间在历史跨度不足 1 小时时显示「历史数据不足」。
- 只保留最近 60 天采样与最近一年的重置 / 异常事件；`nerfwatch` 等其他公开接口未接入。
- 窗口关闭后隐藏到托盘继续后台调度；从托盘菜单「退出 QuotaRadar」才会真正结束进程。
- 额度只在程序运行时采集：官方接口不提供历史额度，程序未运行、电脑睡眠期间的用量无法回填，规划图把这些时段标为「未采集」。需要完整曲线时请保持后台运行（可在设置中开启开机自启）。
- 本项目为 Demo，只提供 Windows 安装包（NSIS / MSI），不含自动更新、MCP Server、云同步。
- 资源占用实测（Windows 11，空闲）：Rust 主进程约 30 MB；连同 WebView2 子进程合计工作集约 490–540 MB，私有内存约 250 MB。WebView2 是主要占用来源。

## 技术调研

见 [`docs/RESEARCH.md`](docs/RESEARCH.md)：参考项目核实、Codex App Server 协议实测、AGY 采集方案对比、情报数据源实测记录。

## 许可

本项目基于 [MIT License](LICENSE) 开源。
