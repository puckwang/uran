# Security Policy

English | [台灣中文](#安全政策)

## Reporting a vulnerability

Report privately through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Do not open a public issue.

Please include:

- `uran --version`, the macOS version, and the Podman or Docker version
- Steps to reproduce
- What the issue lets an agent or attacker do

## Scope

| In scope | Out of scope |
|---|---|
| Crossing a trust boundary in [docs/security.md](docs/security.md#信任邊界), for example escaping the agent container, bypassing the egress or package allowlist, reading secrets the agent should not get, bypassing an approval gate, or changing the managed settings or the audit log | Risks already listed under [known risks](docs/security.md#已知風險), unless the issue goes beyond the limits described there |

---

# 安全政策

## 回報漏洞

請經 GitHub 私下回報：在 repo 的 **Security** 分頁選 **Report a vulnerability**。不要開公開的 Issue。

請附上：

- `uran --version`、macOS 版本、Podman 或 Docker 的版本
- 重現步驟
- 這個問題讓 agent 或攻擊者能做到什麼

## 範圍

| 範圍內 | 範圍外 |
|---|---|
| 越過 [docs/security.md](docs/security.md#信任邊界) 的信任邊界，例如逃出 agent 容器、繞過 egress 或套件白名單、讀到不該給 agent 的秘密、繞過核准關卡、改動 managed 設定或稽核紀錄 | [已知風險](docs/security.md#已知風險)已列出的項目，除非問題超出其中寫明的限制 |
