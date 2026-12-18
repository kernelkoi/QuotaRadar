# Changelog

本项目的重要变更记录在此文件中，格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)。

## [Unreleased]

### Added

- GitHub Releases 自动发布工作流（`.github/workflows/release.yml`，推送 `v*` tag 自动构建并发布 Windows NSIS / MSI 安装包）与 README 下载、发版说明。

### Changed

- 外观默认浅色，移除“跟随系统”选项；旧 `system` 设置自动迁移为 `light`。
- 总览额度池固定为 Gemini Models → Claude and GPT models，每个池内按周额度 → 5 小时额度从左到右排列。
- 全部额度池规划图改用统一圆形标记并等距抽稀，避免采样标记堆叠成杂乱箭头。

## [0.1.0] - 2026-12-17

### Added

- Codex 额度真实采集（官方 `codex app-server` 只读 `account/rateLimits/read`）。
- Antigravity 官方 CLI 采集（`agy usage --json`），支持手动输入 / 模拟数据 / 关闭并明确标记来源。
- 额度规划：前置（45/38/17%）与均匀消耗、应急储备、偏差阈值、临时加速、每日预算、消耗速度与 ETA。
- 重置情报雷达：tokenusage.dev 公开数据、可信度与原始链接、去重、未读管理、Windows 通知（首次同步不刷屏）。
- 异常检测与二次采样确认；滚动窗口位移不误报。
- 总览 / 额度规划 / 重置情报 / 设置四个页面；浅色与深色主题（右上角一键即时切换）。
- 系统托盘常驻后台调度；本地 SQLite 存储。
- 保存设置立即生效（采集转后台执行），主题切换即时持久化。
- 后端 40 项单元测试、GitHub Actions CI、Dependabot 与仓库规范文档。
- MIT License。
