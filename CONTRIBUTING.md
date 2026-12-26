# Contributing to QuotaRadar

感谢愿意改进 QuotaRadar。本项目是 Windows 桌面应用（Tauri 2 + Rust + Vue 3 + TypeScript + SQLite），改动请保持小而聚焦，并遵守 [AGENTS.md](AGENTS.md) 中的安全红线与开发规范。

## 环境

以仓库 CI 配置（`.github/workflows/ci.yml`）与 Tauri 官方要求为准：

- Windows 11、WebView2 Runtime
- Node.js 22 + pnpm 10（CI 使用 `pnpm install --frozen-lockfile`；本地可选更新版本，但请以 CI 结果为准）
- Rust stable（MSVC 工具链）与 Windows C++ 构建工具（用于 Tauri 后端编译）
- 可选：本机已登录的官方 `codex` CLI 与 `agy` CLI（≥ 1.5.22），用于验证真实采集
- 前端测试使用 Node 自带 `node:test`，不引入测试框架

## 初始化

```bash
pnpm install
```

## 检查命令

```bash
pnpm test                       # 前端单元测试（node:test）
pnpm build                      # vue-tsc 类型检查 + vite 构建
cd src-tauri && cargo test      # 后端单元测试
cd src-tauri && cargo check     # 仅编译检查
pnpm tauri dev                  # 启动开发环境
pnpm tauri build --no-bundle    # 生成 src-tauri/target/release/quotaradar.exe
pnpm tauri build                # 完整构建 exe + NSIS / MSI 安装包（先退出运行中的 quotaradar.exe）
```

首次构建完整安装包时可能需要下载 NSIS / WiX 组件；打包前必须退出正在运行的 `quotaradar.exe`，否则覆盖 exe 会报「拒绝访问 (os error 5)」。日常开发不需要重复执行完整安装包构建。

## 提交前

- 修改规划公式（`src-tauri/src/planner.rs`）时，同步更新单元测试、[README](README.md) 的「额度规划与计算说明」与 [docs/RESEARCH.md](docs/RESEARCH.md) 第 6 节。
- 修改机场流量预算 / 差额公式（`src/clashBudget.ts`）时，同步更新 `clashBudget.test.ts`、README 的「机场流量预算」与 `docs/RESEARCH.md` 第 6 节。固定每日预算（`T / D`）、动态的「剩余时间日均可用」和随周期进度变化的本期理想是三个不同指标，不可混用；今日用量只取机场每日明细，不得用本机流量监控数据替代。
- 修改异常判定（`events.rs`）时同步更新对应测试；新增解析逻辑先用真实响应或脱敏 fixture 写测试。
- 遵守 [AGENTS.md](AGENTS.md) 的安全红线：不读取或上传任何平台登录凭证，不调用写接口或发推理请求，模拟 / 手动数据必须明确标记且不参与异常检测。
- 不要在提交中包含密钥、本地数据库（`%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db` 及同目录 `-wal` / `-shm` 文件）、日志、构建产物，或截图中的个人账号 / 订阅 / 域名信息。截图示例须来自隔离演示实例与合成数据。
- 用户可见行为变化请同步更新 README、[docs/FAQ.md](docs/FAQ.md) 或 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 中对应内容；发版相关变更同步 [CHANGELOG.md](CHANGELOG.md) 的 `Unreleased`。
- 提交信息建议使用 Conventional Commits 风格（如 `feat:`、`fix:`、`docs:`），主要描述使用中文。

## 发版

由维护者操作：

1. 同步三处版本号：`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`，并整理 `CHANGELOG.md`（将 `Unreleased` 改为对应版本与日期）。
2. 推送 `vX.Y.Z` tag 触发 `.github/workflows/release.yml`（`windows-latest` 上由 `tauri-apps/tauri-action@v1` 构建 NSIS + MSI 并发布 GitHub Release）。工作流不监听 `main` 提交，tag 须指向包含该工作流的提交。
3. 创建 tag、推送与发布 Release 须用户明确授权。安装包未签名；目前仅 Windows 版本。

## Pull Requests

- 说明要解决的问题、改动范围与影响的文档。
- 列出实际运行过的检查命令及结果；未验证项如实说明。
- 涉及界面的改动建议附截图，并确认截图不含个人敏感信息。
