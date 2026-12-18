# Contributing to QuotaRadar

感谢愿意改进 QuotaRadar。本项目是 Windows 桌面 Demo（Tauri 2 + Rust + Vue 3 + TypeScript + SQLite），改动请保持小而聚焦。

## 环境

- Windows 11、WebView2 Runtime
- Node.js ≥ 20 + pnpm
- Rust（MSVC 工具链）
- 可选：已登录的 `codex` CLI、`agy` CLI（≥ 1.5.22），用于本地验证真实采集

## 初始化

```bash
pnpm install
```

## 检查命令

```bash
pnpm build                      # vue-tsc 类型检查 + 前端构建
cd src-tauri && cargo test      # 后端单元测试（40 项）
cd src-tauri && cargo check     # 仅编译检查
pnpm tauri build --no-bundle    # 生成 src-tauri/target/release/quotaradar.exe
```

## 提交前

- 修改规划公式（`planner.rs`）或异常判定（`events.rs`）时，同步更新对应单元测试与 README 的算法说明。
- 新增解析逻辑先用真实响应或脱敏 fixture 写测试。
- 遵守 [AGENTS.md](AGENTS.md) 中的安全红线：不读取或上传任何平台凭证，不调用写接口或发推理请求，模拟/手动数据必须明确标记。
- 不要在提交中包含密钥、本地数据库（`%APPDATA%\dev.quotaradar.app`）、截图中的个人账号信息或构建产物。
- 提交信息建议使用 Conventional Commits 风格（如 `feat:`、`fix:`、`docs:`）。

## 发版

由维护者操作，完整流程见 README 的「发版」一节：同步两处版本号与 `CHANGELOG.md` 后推送 `v*` tag，由 `.github/workflows/release.yml` 自动构建并发布 Windows 安装包到 GitHub Releases。

## Pull Requests

- 说明要解决的问题与改动范围。
- 列出实际运行过的检查命令及结果。
- 用户可见的行为变化请同步更新 README。
