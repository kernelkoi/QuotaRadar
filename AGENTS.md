# QuotaRadar 项目维护说明（AGENTS.md）

本文件是项目级规则，补充 `E:\code_project\codex\AGENTS.md`；冲突时以更严格者为准。

## 项目定位

QuotaRadar 是本地优先的 AI 额度管理与重置情报 Demo：Tauri 2（Rust）+ Vue 3 + TypeScript + SQLite。独立于 QuotaPilot，不共享业务代码。目标是低维护成本、真实数据优先、默认只读。

## 架构（模块化单体）

| 模块 | 位置 | 职责 |
| --- | --- | --- |
| providers | `src-tauri/src/providers/` | 每个平台一个适配器：`codex.rs` 通过官方 `codex app-server` 只读 `account/rateLimits/read`；`agy.rs` 在 `cli` 模式下调用官方 `agy usage --json`（`CREATE_NO_WINDOW` 隐藏窗口，45 秒超时，1 MiB 输出上限，`AGY_CLI_DISABLE_AUTO_UPDATE=true`），并提供手动/模拟模式。新增平台时加一个文件并在 `providers/mod.rs` 的 `collect_*` 中汇总 |
| planner | `src-tauri/src/planner.rs` | 纯函数：周期进度、前置/均匀曲线、计划剩余、状态判定、每日预算、消耗速度/ETA。修改必须同步单元测试 |
| events | `src-tauri/src/events.rs` | 历史快照对比与异常分类；恢复类异常需二次采样确认（pending 存于 kv 表） |
| intelligence | `src-tauri/src/intelligence/` | 每个数据源一个文件（`tokenusage.rs`）；返回统一的 `IntelItem`，保留来源与可信度 |
| storage | `src-tauri/src/storage.rs` | SQLite 表：`kv`、`samples`、`pool_state`、`intel`、`events`。schema 变更要兼容旧库（`CREATE TABLE IF NOT EXISTS` + 迁移） |
| scheduler | `src-tauri/src/scheduler.rs` | 后台循环：按设置间隔采集额度/情报、pending 二次采样（15s）、新情报与异常的系统通知。窗口隐藏到托盘后继续运行 |
| engine | `src-tauri/src/engine.rs` | `AppState`（设置、运行时状态、cycle 锁）、采集/情报周期、`Dashboard` 与 `PlannerView` 组装 |
| commands | `src-tauri/src/commands.rs` | 暴露给前端的 Tauri 命令（camelCase 参数由 Tauri 映射到 snake_case） |
| UI | `src/` | Vue 3 单页四视图（总览/规划/情报/设置），无路由库、无 UI 框架、图表为自绘 SVG |

数据流：`scheduler` → `engine.run_provider_cycle / run_intel_cycle` → `providers` / `intelligence` → `storage` → 发出 `qr://updated` 事件 → 前端 `get_dashboard / get_planner / get_intel` 重新拉取。

## 命令

```bash
pnpm install
pnpm tauri dev                 # 开发
pnpm tauri build               # 完整构建：exe + NSIS/MSI 安装包（先退出运行中的 quotaradar.exe）
pnpm tauri build --no-bundle   # 产物 src-tauri/target/release/quotaradar.exe
pnpm build                     # vue-tsc + vite build
cd src-tauri && cargo test     # 后端单元测试
```

## 发版

- 版本号两处同步：`package.json` 与 `src-tauri/tauri.conf.json` 的 `version`（`CHANGELOG.md` 同步整理）。
- 自动发布：推送 `v*` tag（`git tag vX.Y.Z && git push origin vX.Y.Z`）触发 `.github/workflows/release.yml`，在 `windows-latest` 用 `tauri-apps/tauri-action@v1` 构建 NSIS + MSI 并发布 GitHub Release（`contents: write` + `GITHUB_TOKEN`）；工作流不监听 `main` 提交，tag 须指向包含该工作流的提交。
- 手动兜底：`pnpm tauri build` 后在 `src-tauri/target/release/bundle/{nsis,msi}/` 取安装包，用 `gh release create vX.Y.Z ...` 上传。打包前必须退出运行中的 `quotaradar.exe`，否则覆盖 exe 时报 `拒绝访问 (os error 5)`；首次构建会下载 NSIS/WiX。
- 安装包未签名（SmartScreen 提示属预期），目前仅 Windows 版本。
- 创建 tag、推送与发布 Release 须用户明确授权（同下方提交/推送规则）。

## 安全红线（不得违反）

- 不读取、不上传、不记录任何平台登录凭证 / token / keyring；不在日志或错误信息中输出凭证。
- AGY 真实采集只允许调用官方文档化命令 `agy usage --json`（只读、使用 agy 自身登录态）；不得自行读取 `~/.gemini` 凭证、刷新 OAuth token、探测 language_server 端口/CSRF 或调用 Cloud Code 内部接口。
- 不调用 `account/rateLimitResetCredit/consume` 或任何兑换、下单、写操作接口；不发模型推理请求探测额度。
- 不做第三方账号反代、不绕过官方访问限制、不启动常驻 Chromium/Playwright。
- 模拟 / 手动数据必须保留 `source`（`mock` / `manual`）与 `is_real=false`，UI 必须明确标记，不得伪装成真实数据。
- 情报不得把历史统计或社区推测描述为确定的未来重置事件；不编造 `tokenusage.dev` 未提供的字段（如预计重置时间、公告正文）。
- 展示 tokenusage.dev 数据时保留署名链接（`https://tokenusage.dev/resets`、`https://tokenusage.dev/antigravity-reset`）；默认检查间隔不低于 5 分钟。
- 采集失败时保留上一次成功快照并标记过期，不得把失败解释为额度耗尽。

## 开发规范

- 代码风格：Rust 2021 + `serde` 派生；函数保持纯逻辑可测试（参考 `planner.rs`、`events::classify`、`providers::codex::parse_rate_limits`）。
- 新增/修改解析逻辑时：先用真实响应或脱敏 fixture 写测试，再改实现。Codex 协议可用 `codex app-server generate-json-schema --out <dir>` 核对方法名与字段。
- 修改规划公式时同时更新：`planner.rs` 单元测试、`README.md` 的「规划算法」、`docs/RESEARCH.md` 第 6 节。
- 修改异常判定时同步 `events.rs` 测试（至少覆盖：正常重置、提前重置、接口抖动不误报、二次确认成功、账户切换）。
- 前端类型（`src/types.ts`）需与 Rust 序列化结构一致；字段改名时两端一起改。
- 新增 Tauri 命令需在 `lib.rs` 的 `generate_handler!` 注册；新增权限需改 `src-tauri/capabilities/default.json`。
- 不引入微服务、Docker、云依赖；前端新增依赖前先确认必要性（当前仅 vue + @tauri-apps/api + plugin-notification）。
- 不在本机自动安装全局工具、不创建远程仓库、不推送；提交/推送需用户确认。

## 验证清单（收尾前）

1. `cd src-tauri && cargo test` 全部通过。
2. `pnpm build` 通过（vue-tsc 无错误）。
3. `pnpm tauri build --no-bundle` 成功并实际启动 `quotaradar.exe` 查看界面。
4. 总览页 Codex 卡片显示「真实采集」且有真实剩余百分比 / 重置倒计时 / 重置卡。
5. 情报页能拉到 tokenusage.dev 条目，首次同步无大量未读；手动刷新后去重不重复。
6. 在设置中切换 AGY 官方 CLI / 手动 / 模拟，卡片标记随之变化（CLI 模式应出现「真实采集 · agy usage --json」与两个模型组额度池）；手动重置时间过期时显示「数据已过期」。
7. 检查 `%APPDATA%\dev.quotaradar.app\quotaradar.db` 正常写入。

## 后续维护提示

- Codex 协议升级：`account/rateLimits/read` 返回结构变化时，只需改 `providers/codex.rs` 的解析与测试。
- 新增情报源：在 `intelligence/` 新建文件并实现返回 `Vec<IntelItem>`，`uid` 需全局唯一（建议 `{source}:{platform}:{id}`），`credibility` 按官方直连/官方转述/社区反馈如实标注；注意遵守来源使用条款与频率限制。
- AGY CLI 输出结构变化时，只改 `providers/agy.rs` 的 `parse_usage_json` 与测试；真实样本字段见 `docs/RESEARCH.md` 第 4 节。
