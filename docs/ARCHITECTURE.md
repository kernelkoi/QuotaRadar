# Architecture

## Overview

QuotaRadar 是本地优先的 AI 额度监控与重置情报雷达：Tauri 2（Rust 后端）+ Vue 3 + TypeScript 前端 + SQLite 本地存储，以 Windows 托盘常驻后台调度。目标是低维护成本、真实数据优先、默认只读、不消耗模型推理额度。

## Stack

- **前端**：Vue 3 + TypeScript + Vite，单页四视图（总览 / 额度规划 / 重置情报 / 设置）另有从总览点入的额度详情子页，无路由库、无 UI 框架，图表为自绘 SVG。
- **后端**：Rust（Tauri 2）模块化单体；SQLite（rusqlite bundled，WAL 模式）存于 `%APPDATA%\dev.quotaradar.app\quotaradar.db`。
- **外部依赖**：官方 `codex app-server`（stdio JSON-RPC）、官方 `agy usage --json`、tokenusage.dev 公开 JSON API、Windows 系统通知。

## Directory Layout

```text
src/                         Vue 3 + TS 前端
  views/                     OverviewView / PoolDetailView（从总览点入的额度详情）/ PlannerView / IntelView / SettingsView
  components/                ProgressBar / LineChart / MultiLineChart（自绘 SVG）/ IntelAlert / Icon（SVG 图标）；chartMath.ts 为两个图表共用的纯计算，useChartHover.ts 共用悬停定位，chartWidth.ts 按容器宽度自适应图表 viewBox
  assets/fonts/              本地 VDSans / VDSerif 字体（OFL）
  api.ts / types.ts / format.ts / present.ts（额度池展示辅助）/ style.css
src-tauri/src/               Rust 后端
  providers/                 codex.rs（app-server）、agy.rs（官方 CLI / 手动 / 模拟）、mod.rs
  planner.rs                 纯函数规划算法 + 采样按周期分组 + 单元测试
  events.rs                  快照对比、异常分类、二次采样确认
  intelligence/              tokenusage.rs 情报适配器（按平台返回 SourceResult）
  storage.rs                 SQLite 表 kv / samples / pool_state / intel / events；quick_check 完整性检查
  scheduler.rs               后台调度循环、系统通知、启动时及每 6 小时一次的完整性检查
  engine.rs                  AppState、采集周期（含失败退避）、Dashboard / PlannerView / HistoryView 组装
  autostart.rs               开机自启（当前用户 Run 项，以设置为准）
  local_time.rs / log.rs     本地时间格式化、滚动文件日志
  commands.rs / lib.rs       Tauri 命令、托盘与窗口事件
docs/                        RESEARCH.md / ARCHITECTURE.md / screenshots / design（设计稿、字体与改造前后截图）/ brand（品牌图标源文件与旧图标）
preview/                     界面方案预览页（5 小时换算卡片、设置侧边栏折叠分组）
```

## Runtime Flow

1. `scheduler` 按设置间隔（默认 5 分钟）唤醒，经 `cycle_lock` 串行调用 `engine.run_provider_cycle_if_due / run_intel_cycle_if_due`；手动刷新与保存设置后的采集共用同一把锁（保存设置只置一个强制标记并唤醒调度器，不另起任务）。采集连续失败的平台在自动周期内按 2 / 4 / 8 倍间隔退避（上限取 30 分钟与一个采集间隔中的较大者），手动刷新不受限制。
2. `providers::collect_codex / collect_agy` 并行获取额度快照；`intelligence::tokenusage` 拉取重置情报。
3. `events::analyze_snapshot` 对比上一次快照，恢复类异常进入 pending，约 15 秒后强制二次采样确认，一致才记为事件。
4. 快照、事件、情报写入 `storage`（SQLite）；设置保存在 `kv` 表。
5. 后端发出 `qr://updated` 事件，前端重新调用 `get_dashboard / get_planner / get_intel` 拉取视图；`get_history` 只在规划图切到「近 N 天」时按需调用。
6. 窗口关闭时隐藏到托盘，后台继续调度；托盘菜单「退出 QuotaRadar」结束进程。设置里开启「开机自动启动」后，登录时由启动项带 `--autostart` 拉起，窗口保持隐藏、直接驻留托盘（`autostart.rs`：只登记当前用户的 Run 项，保存设置时先同步系统再落库，启动时只补缺失或路径失效的登记）。

主题仅支持浅色（默认）/ 深色，由右上角按钮调用 `set_theme` 命令即时生效并持久化，不触发采集；旧设置中的 `system` 在加载时迁移为 `light`。保存设置（`save_settings`）立即返回，只置一个强制标记并唤醒调度器，由调度器立即补跑一轮采集并在完成后推送更新（设置页改动即自动保存，无保存按钮；设置分组由 `App.vue` 持有并显示在侧边栏「设置」折叠块中）；主题只由 `set_theme` 修改，保存整份设置不会覆盖主题。标记已读（`mark_intel_read`）直接返回最新未读数，不再触发整份总览数据重建。

## Key Files

- `src-tauri/src/planner.rs` — 周期进度、前置/均匀曲线、计划剩余、状态判定、每日预算、消耗速度与 ETA。
- `src-tauri/src/events.rs` — 异常检测与滚动窗口容忍逻辑。
- `src-tauri/src/providers/codex.rs` — Codex App Server 协议交互与解析（`CREATE_NO_WINDOW`）。
- `src-tauri/src/providers/agy.rs` — `agy usage --json` 解析及手动/模拟数据。
- `src-tauri/src/intelligence/tokenusage.rs` — tokenusage.dev 适配与去重。
- `src/views/OverviewView.vue` — 额度卡片（剩余、理想剩余标记、状态、重置倒计时与北京时间、5 小时 ↔ 周额度换算估算）与官方重置公告提醒。
- `src/views/PoolDetailView.vue` — 额度详情页：指标、应急储备条、重置卡、完整数据来源与规划曲线入口。

## Development Commands

- **Install:** `pnpm install`
- **Build:** `pnpm build`
- **Test:** `cd src-tauri && cargo test`（后端）；`pnpm test`（前端，Node 自带测试运行器）
- **Run:** `pnpm tauri dev`
- **Release exe:** `pnpm tauri build --no-bundle`
- **Installers:** `pnpm tauri build`（生成 NSIS / MSI 到 `src-tauri/target/release/bundle/`；需先退出运行中的 `quotaradar.exe`）
- **Release:** 推送 `v*` tag 触发 `.github/workflows/release.yml` 自动构建并发布 GitHub Release；手动流程见 README「发版」
