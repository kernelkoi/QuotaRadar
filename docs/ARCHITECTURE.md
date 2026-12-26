# QuotaRadar 架构说明

本文档对应当前 `main` 分支源码（版本号 `0.3.0`，含尚未发布到 v0.3.0 Release 的代理流量重设计与双域名容灾）。面向希望了解内部结构、数据流、容灾顺序与计算口径的开发者。使用说明见 [README](../README.md)，数据来源实测记录见 [RESEARCH.md](RESEARCH.md)。

## 1. 总览

QuotaRadar 是模块化单体的 Tauri 2 桌面应用：

- **前端**：Vue 3 + TypeScript + Vite，无路由库、无 UI 框架；图表用 SVG 自绘，图标统一由 `src/components/Icon.vue` 提供，生产 CSP 不允许内联样式。
- **后端**：Rust（Tokio 异步运行时 + `rusqlite` 打包 SQLite + `reqwest` rustls），通过 Tauri 命令与事件同前端通信。
- **窗口**：`src-tauri/tauri.conf.json` 定义单个无边框主窗口 `main`（默认 1180×800，最小 940×640），启动时由 Rust 决定是否显示，以便 `--autostart` 登录自启时只驻留托盘。
- **只读原则**：不调用兑换、下单、写配置或模型推理接口。

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| providers | `src-tauri/src/providers/` | 每个平台一个适配器：`codex.rs` 经官方 `codex app-server` 只读 `account/rateLimits/read`；`agy.rs` 在 `cli` 模式调用 `agy usage --json`（隐藏窗口、45 秒超时、1 MiB 上限、`AGY_CLI_DISABLE_AUTO_UPDATE=true`），并提供手动 / 模拟模式；`clash_quota.rs` 读取机场套餐额度（面板优先，回退 Clash Verge `profiles.yaml`）。`mod.rs` 的 `collect_*` 汇总 |
| planner | `src-tauri/src/planner.rs` | 纯函数：周期进度、前置 / 均匀消耗曲线、计划剩余、状态判定、每日预算、消耗速度 / ETA、计划重锚 |
| events | `src-tauri/src/events.rs` | 历史快照对比与异常分类；恢复类异常需二次采样确认（pending 状态存 `kv`） |
| intelligence | `src-tauri/src/intelligence/` | 数据源适配器：`tokenusage.rs` 拉取 tokenusage.dev 公开 JSON API，返回 `SourceResult`；单平台失败不影响其他平台，保留来源与可信度 |
| quota_history | `src-tauri/src/quota_history.rs` | 机场面板每日明细同步、双域名容灾、QuotaPilot 本地回退，以及周期元数据（`kv` 中的 `quota_history_cycle` 等） |
| traffic | `src-tauri/src/traffic.rs` | 本机代理流量采集：优先只读 mihomo external-controller，按 2 秒轮询；不可用时回退系统物理网卡 `GetIfTable2` |
| storage | `src-tauri/src/storage.rs` | SQLite 存储与迁移、完整性自愈；表：`kv`、`samples`、`pool_state`、`intel`、`events`、`traffic_minute`、`traffic_host_hour`、`quota_daily` |
| scheduler | `src-tauri/src/scheduler.rs` | 后台任务：2 秒本机流量采样循环、30 秒检查一次的每日明细同步循环、额度 / 情报主循环（单轮 panic 隔离、完整性检查每 6 小时一次） |
| engine | `src-tauri/src/engine.rs` | `AppState`（设置、运行时状态、cycle 锁）；采集 / 情报周期、退避与唤醒；组装 `Dashboard` / `PlannerView` / `HistoryView` / `TrafficOverview` 等视图数据 |
| autostart | `src-tauri/src/autostart.rs` | 开机自启：只登记 / 核对当前用户 `HKCU\…\Run` 下本程序启动项；以设置 `autostart` 为准，不覆盖任务管理器禁用状态 |
| commands / lib | `src-tauri/src/commands.rs`、`lib.rs` | 暴露给前端的 Tauri 命令（查询与落库类命令为 `#[tauri::command(async)]` 或 `async fn`），在 `generate_handler!` 中注册；托盘、通知、窗口与数据库初始化入口在 `lib.rs` |
| log / local_time | `src-tauri/src/log.rs`、`local_time.rs` | 滚动诊断日志与本地时间格式化（事件详情与日志共用） |
| 前端界面 | `src/` | 六个视图：`OverviewView`、`PlannerView`、`PoolDetailView`（额度详情，从总览卡片进入）、`IntelView`、`TrafficView`、`SettingsView`；`App.vue` 负责侧边栏、标题栏、主题与事件订阅 |

前端公共模块：

- `clashBudget.ts`：机场流量的预算与差额纯函数，总览 `ClashPoolCard.vue`、机场详情页、规划页与 `QuotaDailyChart.vue` 共用同一份计算。
- `components/chartMath.ts`：时间域、刻度、采样缺口、按日汇总、跨周期取值；`useChartHover.ts` 负责悬停定位，`chartWidth.ts` 负责宽度自适应。
- `components/quotaDaily.ts` 与 `QuotaDailyChart.vue`：机场每日用量图表；`QuotaTrendChart.vue` / `MultiLineChart.vue` / `LineChart.vue` 负责额度曲线渲染。
- `format.ts`、`present.ts`、`types.ts`：格式化、展示辅助与前后端共享类型定义。

## 2. 系统架构图

```mermaid
flowchart TD
    subgraph UI["前端 Vue 3 + TypeScript"]
        V1["总览 / 额度详情"]
        V2["额度规划 / 历史"]
        V3["重置情报"]
        V4["流量"]
        V5["设置"]
        PURE["纯函数模块<br/>clashBudget / chartMath / quotaDaily / present"]
    end

    subgraph TAURI["Tauri 命令层"]
        CMD["commands.rs<br/>get_dashboard / get_planner / get_history / get_intel / get_traffic_overview / get_quota_daily / save_settings ..."]
        EVT["qr://updated<br/>qr://quota-daily"]
    end

    subgraph CORE["核心与调度"]
        SCHED["scheduler.rs<br/>2s 流量循环 / 30s 明细循环 / 采集主循环"]
        ENGINE["engine.rs<br/>AppState / 周期采集 / 视图组装 / 退避"]
        PLANNER["planner.rs<br/>规划与状态纯函数"]
        EVENTS["events.rs<br/>异常检测"]
    end

    subgraph COLLECT["采集与情报"]
        CODEX["providers/codex.rs"]
        AGY["providers/agy.rs"]
        CLASHQ["providers/clash_quota.rs"]
        QH["quota_history.rs<br/>每日明细 / 双域名容灾"]
        TRAFFIC["traffic.rs"]
        INTEL["intelligence/tokenusage.rs"]
    end

    DB[("SQLite<br/>kv / samples / pool_state / intel / events<br/>traffic_minute / traffic_host_hour / quota_daily")]
    LOG["滚动日志<br/>quotaradar.log"]
    EXT1["codex app-server"]
    EXT2["agy usage --json"]
    EXT3["天机云面板 / Clash Verge / QuotaPilot"]
    EXT4["mihomo / 系统网卡"]
    EXT5["tokenusage.dev"]

    UI --> CMD
    PURE --- UI
    CMD --> ENGINE
    ENGINE --> PLANNER
    ENGINE --> EVENTS
    ENGINE --> DB
    SCHED --> ENGINE
    SCHED --> TRAFFIC
    SCHED --> QH
    ENGINE --> CODEX --> EXT1
    ENGINE --> AGY --> EXT2
    ENGINE --> CLASHQ --> EXT3
    QH --> EXT3
    TRAFFIC --> EXT4
    ENGINE --> INTEL --> EXT5
    CODEX --> DB
    AGY --> DB
    CLASHQ --> DB
    QH --> DB
    TRAFFIC --> DB
    INTEL --> DB
    SCHED --> LOG
    ENGINE --> LOG
    ENGINE --> EVT --> UI
```

## 3. 采集与展示流程

```mermaid
flowchart TD
    A["启动应用"] --> B["初始化日志、数据库与迁移<br/>prepare_db_path"]
    B --> C["调度器启动三个后台循环"]
    C --> C1["流量采样循环<br/>每 2 秒（关闭时每 30 秒检查设置）"]
    C --> C2["每日明细循环<br/>每 30 秒检查；实际请求间隔 ≥ 300 秒"]
    C --> C3["采集主循环<br/>启动后立即一轮，之后按设置间隔与退避唤醒"]
    C3 --> D{"距上次检查 ≥ 6 小时?"}
    D -- 是 --> D1["quick_check 完整性检查<br/>仅流量表/索引异常时重建 + REINDEX"]
    D -- 否 --> E
    D1 --> E["run_provider_cycle_if_due"]
    E --> E1["按平台采集 Codex / AGY / 机场快照"]
    E1 --> E2["events 对比历史快照<br/>恢复类异常写 pending，15 秒后二次采样"]
    E2 --> E3["写入 samples / pool_state / events<br/>需要时发系统通知"]
    E --> F["run_intel_cycle_if_due"]
    F --> F1["tokenusage.dev 拉取并按平台去重<br/>首次同步按平台标为已读"]
    F1 --> F2["写入 intel，新条目通知"]
    E3 --> G["emit qr://updated"]
    F2 --> G
    G --> H["前端收到事件后按需拉取<br/>get_dashboard / get_planner / get_intel"]
    C1 --> T["sample_traffic<br/>写 traffic_minute / traffic_host_hour"]
    C2 --> Q["sync_quota_history_if_due<br/>写 quota_daily 与周期元数据"]
    Q --> QE["emit qr://quota-daily → 详情页重读 get_quota_daily"]
```

说明：

- 采集连续失败时按平台退避：首次失败后按 2 / 4 / 8 倍间隔顺延，上限取 30 分钟与一个采集间隔中的较大者；网络 / 本机代理暂不可达等瞬时错误前 8 次每 30 秒快速重试。手动刷新与保存设置触发的采集不受限制。
- 前端不直接访问外部服务；`get_history` 仅在规划图切到「近 N 天」时按需调用，额度详情页复用 `get_dashboard` 数据。
- 窗口隐藏到托盘后后台循环继续运行；关闭窗口不结束进程，需从托盘菜单退出。

## 4. 机场面板双域名容灾与本地回退

实现位于 `src-tauri/src/quota_history.rs`（每日明细同步）与 `src-tauri/src/providers/clash_quota.rs`（套餐快照）。

```mermaid
flowchart TD
    A["需要机场套餐快照或每日明细"] --> B{"能否在本机 QuotaPilot 配置中<br/>读取并解密 credentials.dpapi?"}
    B -- "否 / 解密失败 / 不是天机云面板" --> L["本地回退"]
    B -- 是 --> C["仅在内存中取 tj_auth Cookie"]
    C --> D["1. 主站 panel.tianjiyun.org 经本机代理<br/>（QUOTAPILOT_PANEL_PROXY，默认 127.0.0.1:7897）"]
    D -- 失败 --> E["2. 主站 panel.tianjiyun.org 直连"]
    E -- 失败 --> F["3. 备用站 cn-panel.tianjiyun.org 直连"]
    F -- 失败 --> G["4. 备用站 cn-panel.tianjiyun.org 经本机代理"]
    G -- 失败 --> L
    D -- 成功 --> H["GET /api/subscribe；每日明细另 GET /api/traffic"]
    E -- 成功 --> H
    F -- 成功 --> H
    G -- 成功 --> H
    H --> I["解析并写入：<br/>快照 source = 面板来源；<br/>每日明细按北京时间归集到 quota_daily"]
    L --> J{"回退的数据类型"}
    J -- 套餐快照 --> K["只读 Clash Verge profiles.yaml<br/>当前订阅 extra：upload / download / total / expire"]
    J -- 每日明细 --> M["只读 QuotaPilot 本地 SQLite<br/>daily_traffic + plan_cycles（is_active=1）"]
    K -- 成功 --> K2["使用 Clash 订阅快照（来源标记为订阅套餐）<br/>仅记日志警告"]
    M -- 成功 --> M2["写入 QuotaPilot 每日明细<br/>保留错误提示与日志"]
    K -- 失败 --> O["保留库中上次数据<br/>写 quota_fetch_error，不把失败显示为 0"]
    M -- 失败 --> O
```

关键约束：

- **顺序**：主站经本机代理 → 主站直连 → 备用站直连 → 备用站经本机代理（`PRIMARY` / `BACKUP` 常量与 `routes()` 固定此顺序）。直连超时 6 秒，经代理超时 15 秒；单次响应上限 4 MiB；`redirect(Policy::none())` 禁止跟随重定向；直连客户端显式 `no_proxy`。
- **凭证范围**：Cookie 只从 QuotaPilot `credentials.dpapi` 在内存中只读解密得到，仅随请求发送到 `https://panel.tianjiyun.org` 与 `https://cn-panel.tianjiyun.org`；不写日志、不入库、不回传前端、不出现在错误信息中。
- **套餐快照**：优先使用面板 `/api/subscribe` 返回的 `planId / planName / totalBytes / usedBytes / upload / download / nextResetAt / expiredAt`；面板不可用时 `clash_quota.rs` 回退读取 Clash Verge `profiles.yaml` 当前订阅的 `extra`（`upload + download` 为已用，`total` 为总量，`expire` 为到期时间），UI 标记为订阅快照来源。
- **每日明细**：面板成功时写 `quota_daily`（`source = "panel"`）并更新周期元数据；面板失败时回退读取 QuotaPilot 本地数据库的 `daily_traffic`（按 `stat_date` 汇总上传 + 下载）与活动 `plan_cycles`（`source = "quotapilot"`），同时保留错误提示与日志；全部失败则保留上次数据。
- **周期边界**：结束时间优先取 `nextResetAt`，缺失时回退 `expiredAt`；开始时间优先按 QuotaPilot 的活动周期计算，否则取每日明细最早日期。日期统一按北京时间（UTC+8）处理。
- **频率**：面板同步实际请求间隔不少于 300 秒（`FETCH_MIN_INTERVAL_SECS`），后台每 30 秒检查一次；`sync_quota_history_if_due` 带锁防重入。额度快照与每日明细各自独立回退，一个失败不影响另一个已缓存数据的展示。
- **缺失值语义**：后端 `today_used` 按北京时间当日查询 `quota_daily`，没有当日记录时返回 `None`；前端再用 `today_used_date` 丢弃跨零点后仍属于昨天的缓存（`staleDate`），界面显示「暂无今日明细」；缺失日期在图表上保留断点，不补零。

## 5. 计算口径

### 5.1 AI 额度规划（`planner.rs`）

- **周期进度** `progress = (now − cycle_start) / (cycle_end − cycle_start)`，按实际重置时间计算。
- **理想已用比例** `used_fraction(cfg, progress)`：
  - `uniform`：直接返回 `progress`。
  - `front_loaded`（默认）：前期（默认 2 天，45%）、中期（默认 3 天，38%）、后期（默认 2 天，17%）；各阶段内按权重模板 `TEMPLATE_EARLY = [25, 20]`、`TEMPLATE_MIDDLE = [15, 13, 10]`、`TEMPLATE_LATE = [9, 8]` 做分段线性累计，再按阶段占比映射到周期总进度。
- **计划剩余**：`100% × (1 − 理想已用比例)`；启用临时加速时对理想剩余比例做幂次压缩。提前重置、部分恢复、重置时间变化、额度规则变化或额度大幅回落经二次采样确认后触发**计划重锚**，以确认时的剩余额度为新基线，用同一形状函数重算计划剩余；普通消耗只累计偏差。
- **状态判定**：实际剩余与计划剩余之差超过 `deviation_threshold_percent`（默认 5 个百分点）判定偏离；结合周期进度与趋势给出符合计划 / 消耗偏慢 / 消耗过快等状态。周期进度低于 `MIN_PROJECTION_PROGRESS = 0.10` 时不做平均速度外推。
- **重置卡临期规划**：当自动读取的重置卡过期时间早于当前窗口重置时间时，可在额度详情页手动「按卡到期规划」；只重算计划截止时间，不兑换卡，卡失效后自动恢复普通计划。
- **5 小时 / 周额度换算估算**：只用真实采集且两个窗口都未重置区间的近 30 天样本，按累计已用百分比增量推算；要求累计 5 小时增量 ≥ 20pp、周增量 ≥ 2pp；手动 / 模拟数据不参与。

### 5.2 机场流量预算（`src/clashBudget.ts`）

机场额度与 AI 额度业务语义不同，独立建模，不套用 AI 规划口径：

```text
D = (cycle_end − cycle_start) / 86400
本期理想已用 = totalBytes × 周期进度
本期差额     = 本期理想已用 − 本期实际已用

今日理想预算 = totalBytes ÷ D                 // 同一周期内全天固定
今日差额     = 今日理想预算 − 今日实际已用

剩余时间日均可用 = 套餐真实剩余 ÷ 剩余天数     // 动态参考值，不是今日预算
套餐真实剩余     = max(0, totalBytes − usedBytes)
```

- **差额语义**：`预算差额` 统一为「理想 − 实际」。正数为低于理想（本期为累计冗余，今日为还可用预算余额），负数为超出理想（超支）；绝对值小于 `NEAR_ZERO_BYTES = 0.5 MiB` 视为持平。本期差额与今日差额口径不同，**不能相加**。
- **三个指标必须区分**：本期理想已用随周期进度实时变化；今日理想预算是固定值 `总量 ÷ 周期天数`；剩余时间日均可用随真实剩余与剩余天数动态变化。距重置不足 1 天或已耗尽时不对剩余时间日均可用做折算，避免给出超过实际剩余的数字。
- **时间与缺失数据**：今日按北京时间（UTC+8，纯算术 `BEIJING_OFFSET = 8 * 3600`）自然日统计；周期未知、已结束或不足一天时今日理想预算为空。数据过期（采集失败后保留的快照）时，周期进度以采集时刻而非当前时刻计算，并标明 `staleData`。没有当天明细时 `usedBytes = null`，界面不显示为 0；套餐真实剩余为 0 时优先提示「套餐流量已用尽」。
- **一处计算多处复用**：总览 `ClashPoolCard.vue`、额度详情 / 机场详情、规划页摘要与 `QuotaDailyChart.vue` 均调用 `clashBudget.ts`，测试见 `src/clashBudget.test.ts`。

完整数值示例与用户向说明见 [README · 机场流量预算](../README.md#机场流量预算)。

## 6. 存储与数据路径

| 内容 | 路径 / 表 | 说明 |
| --- | --- | --- |
| SQLite 数据库 | `%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db` | 启动时若本地不存在则从旧 Roaming 位置迁移（`storage::prepare_db_path`）；迁移复制主库与 `-wal`，不复制 `-shm` |
| 诊断日志 | `%APPDATA%\dev.quotaradar.app\quotaradar.log` | 超过 512 KB 轮转为 `.log.1`；只记运行诊断，不记凭证 |
| 设置与周期元数据 | `kv` 表 | JSON 设置、`quota_history_cycle`、`quota_fetch_at`、`quota_fetch_error`、`intel_first_sync_done:{platform}`、异常 pending 等 |
| 额度采样与状态 | `samples`、`pool_state`、`events` | 规划曲线、历史记录、异常与重置事件 |
| 情报 | `intel` | tokenusage.dev 条目及未读状态 |
| 本机流量 | `traffic_minute`、`traffic_host_hour` | 近 24 小时分钟柱状图、今日 / 近 7 天域名排行；按保留天数自动清理 |
| 机场每日明细 | `quota_daily` | 按北京时间日期归集的上传 / 下载、来源（`panel` / `quotapilot`）与采集时间 |

存储可靠性：

- 退出时执行 `wal_checkpoint(TRUNCATE)` 合并 WAL；启用 `synchronous=NORMAL` 与 `busy_timeout`。
- `quick_check` 完整性检查在启动时及之后每 6 小时执行一次；仅当问题出在流量表或其索引时自动重建流量表并 `REINDEX`，其他表损坏保留错误提示用户备份。
- 打开失败时兜底删除残留 `-shm` 并重试（`remove_stale_shm`）；**不要每次启动无条件删除 `-shm`**，否则强杀后仍映射该文件的旧进程可能写坏索引。
- schema 变更使用 `CREATE TABLE IF NOT EXISTS` 与迁移兼容旧库；`Settings` / `PlanConfig` 等结构体级 `#[serde(default)]` 保证旧库设置缺字段时不会整份回退默认值。
- 备份前请完全退出程序，再复制数据库文件及同目录的 `-wal` / `-shm`；详见 [FAQ](FAQ.md#数据保存在哪里如何备份)。

## 7. 前端与界面约定

- 无路由库：`App.vue` 维护当前视图状态；侧边栏底部显示采集状态，标题栏提供主题切换与立即刷新。
- 设置改动即时生效（350ms 防抖后保存，离开页面时立即写入），后端负责数值规范化与开机自启登记；主题只由右上角按钮修改。
- 生产 CSP：`default-src 'self'; connect-src 'self' ipc: http://ipc.localhost; img-src 'self' data:; style-src 'self'; script-src 'self'`，模板中不写静态 `style` 内联样式。
- 图表计算集中在 `chartMath.ts` / `quotaDaily.ts`，组件只负责渲染；涉及本地时间的测试用 `new Date(年, 月, 日, …)` 构造时间戳，避免依赖 CI 的 UTC 环境。
- 纯模块测试由 Node 直接加载，相对导入需带 `.ts` 扩展名。

## 8. 文档与规则入口

- 安全红线、开发规范与验收清单：[AGENTS.md](../AGENTS.md)
- 贡献与本地环境：[CONTRIBUTING.md](../CONTRIBUTING.md)
- 数据来源实测：[docs/RESEARCH.md](RESEARCH.md)
- 常见问题：[docs/FAQ.md](FAQ.md)
- 更新日志：[CHANGELOG.md](../CHANGELOG.md)
