# Architecture

## Overview

QuotaRadar 是本地优先的 AI 额度监控与重置情报雷达：Tauri 2（Rust 后端）+ Vue 3 + TypeScript 前端 + SQLite 本地存储，以 Windows 托盘常驻后台调度。目标是低维护成本、真实数据优先、默认只读、不消耗模型推理额度。

## Stack

- **前端**：Vue 3 + TypeScript + Vite，单页四视图（总览 / 额度规划 / 重置情报 / 设置），无路由库、无 UI 框架，图表为自绘 SVG。
- **后端**：Rust（Tauri 2）模块化单体；SQLite（rusqlite bundled，WAL 模式）存于 `%APPDATA%\dev.quotaradar.app\quotaradar.db`。
- **外部依赖**：官方 `codex app-server`（stdio JSON-RPC）、官方 `agy usage --json`、tokenusage.dev 公开 JSON API、Windows 系统通知。

## Directory Layout

```text
src/                         Vue 3 + TS 前端
  views/                     OverviewView / PlannerView / IntelView / SettingsView
  components/                ProgressBar / LineChart（自绘 SVG）
  api.ts / types.ts / format.ts / style.css
src-tauri/src/               Rust 后端
  providers/                 codex.rs（app-server）、agy.rs（官方 CLI / 手动 / 模拟）、mod.rs
  planner.rs                 纯函数规划算法 + 单元测试
  events.rs                  快照对比、异常分类、二次采样确认
  intelligence/              tokenusage.rs 情报适配器
  storage.rs                 SQLite 表 kv / samples / pool_state / intel / events
  scheduler.rs               后台调度循环、系统通知
  engine.rs                  AppState、采集周期、Dashboard / PlannerView 组装
  commands.rs / lib.rs       Tauri 命令、托盘与窗口事件
docs/                        RESEARCH.md / ARCHITECTURE.md / screenshots
```

## Runtime Flow

1. `scheduler` 按设置间隔（默认 5 分钟）唤醒，经 `cycle_lock` 串行调用 `engine.run_provider_cycle / run_intel_cycle`；手动刷新与保存设置后的采集共用同一把锁。
2. `providers::collect_codex / collect_agy` 并行获取额度快照；`intelligence::tokenusage` 拉取重置情报。
3. `events::analyze_snapshot` 对比上一次快照，恢复类异常进入 pending，约 15 秒后强制二次采样确认，一致才记为事件。
4. 快照、事件、情报写入 `storage`（SQLite）；设置保存在 `kv` 表。
5. 后端发出 `qr://updated` 事件，前端重新调用 `get_dashboard / get_planner / get_intel` 拉取视图。
6. 窗口关闭时隐藏到托盘，后台继续调度；托盘菜单「退出 QuotaRadar」结束进程。

主题仅支持浅色（默认）/ 深色，由右上角按钮调用 `set_theme` 命令即时生效并持久化，不触发采集；旧设置中的 `system` 在加载时迁移为 `light`。保存设置（`save_settings`）立即返回，额度采集在后台执行完成后推送更新。

## Key Files

- `src-tauri/src/planner.rs` — 周期进度、前置/均匀曲线、计划剩余、状态判定、每日预算、消耗速度与 ETA。
- `src-tauri/src/events.rs` — 异常检测与滚动窗口容忍逻辑。
- `src-tauri/src/providers/codex.rs` — Codex App Server 协议交互与解析（`CREATE_NO_WINDOW`）。
- `src-tauri/src/providers/agy.rs` — `agy usage --json` 解析及手动/模拟数据。
- `src-tauri/src/intelligence/tokenusage.rs` — tokenusage.dev 适配与去重。
- `src/views/OverviewView.vue` — 额度卡片、状态、近期速度外推与重置卡展示。

## Development Commands

- **Install:** `pnpm install`
- **Build:** `pnpm build`
- **Test:** `cd src-tauri && cargo test`
- **Run:** `pnpm tauri dev`
- **Release exe:** `pnpm tauri build --no-bundle`
- **Installers:** `pnpm tauri build`（生成 NSIS / MSI 到 `src-tauri/target/release/bundle/`；需先退出运行中的 `quotaradar.exe`）
- **Release:** 推送 `v*` tag 触发 `.github/workflows/release.yml` 自动构建并发布 GitHub Release；手动流程见 README「发版」
