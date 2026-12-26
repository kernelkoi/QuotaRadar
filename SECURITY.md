# Security Policy

## Reporting a Vulnerability

Please do not open a public issue for security vulnerabilities.

- Prefer GitHub private vulnerability reporting if it is enabled for this repository.
- Otherwise, contact the maintainers through a private channel listed in the repository profile.
- Include a minimal reproduction and the affected version or commit. Do not include live secrets, cookies, tokens or personal data in reports, logs or screenshots.

## Supported Versions

当前为本地优先的桌面 Demo 阶段，仅维护 `main` 分支上的最新代码与最新 GitHub Release（当前为 `0.3.0`；`main` 上可能包含尚未发布的修复）。旧版本不再单独维护。

## Secret and Data Handling

- 本项目没有后端服务，不需要也不应在本地保存任何平台密码、API Key 或令牌。真实额度采集只通过本机已登录的官方 `codex` / `agy` CLI 的只读接口完成。
- 机场面板 Cookie 是唯一例外：当本机存在 QuotaPilot 的 `credentials.dpapi` 且应用拉取机场额度时（后台定时同步仅在开启机场额度时运行；手动点击界面「立即刷新」时也会按 5 分钟节流尝试同步每日明细），在内存中只读解密取得 `tj_auth` Cookie，仅随只读 HTTPS 请求发送至 `panel.tianjiyun.org` 与 `cn-panel.tianjiyun.org`，禁止跟随重定向；Cookie 不写日志、不入库、不回传前端。不要通过 Issue、日志或截图暴露任何 Cookie、订阅地址或密钥。
- 本地数据位于 `%LOCALAPPDATA%\dev.quotaradar.app\quotaradar.db`（日志位于 `%APPDATA%\dev.quotaradar.app\quotaradar.log`），包含额度历史、流量域名统计与设置，**不要提交到 Git 或上传到公开渠道**。仓库 `.gitignore` 已忽略数据库、日志与 `.env*` 文件；本项目没有 `.env.example`，也不需要创建 `.env`。
- 若凭证意外泄露，请先在对应服务商处吊销或轮换；仅从 Git 历史中删除并不足以消除风险。
- 提交截图或日志前请脱敏：检查用户名、邮箱、订阅地址、Cookie、Token、本机绝对路径、真实访问域名、IP 与通知内容。`quotaradar.log` 只记录运行诊断，不记录凭证，但仍请在分享前自行检查。
