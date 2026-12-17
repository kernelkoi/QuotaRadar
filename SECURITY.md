# Security Policy

## Reporting a Vulnerability

Please do not open a public issue for security vulnerabilities.

- Prefer GitHub private vulnerability reporting if it is enabled for this repository.
- Otherwise, contact the maintainers through a private channel listed in the repository profile.
- Include a minimal reproduction and affected versions. Do not include live secrets or personal data.

## Supported Versions

当前为 Demo 阶段，仅维护 `main` 分支上的最新版本（0.1.x）。

## Secret Handling

- Keep real credentials in local environment variables or a secret manager.
- Commit only placeholder values such as those in `.env.example`.
- If a secret was exposed, revoke or rotate it first; removing it from Git history alone is not enough.
