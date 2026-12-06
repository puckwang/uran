# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

## [0.1.0] - 2026-12-06

### Added
- 新增 uran CLI 與沙箱執行環境：`uran start`、`down`、`agent` 一個指令啟動整個系統，agent 在 internal network、非 root、egress 白名單的容器內執行 Claude Code (PR #2)
- 新增設定類指令 `network`、`package` (含學習模式)、`secret`、`config`、`db`、`audit`、`logs`、`status`，設定一律經 CLI 修改並寫入稽核 (PR #2)
- 新增 core daemon 與 Task List，以及 agent 用的 MCP relay miranda (PR #2)
- 新增 GitLab connector oberon：MR review 與 Issue 轉為任務，代 agent clone、留言、push 與開 MR，高風險操作需 `uran approval` 核准 (PR #2)
- 新增 `uran forward`、`uran db forward`，在主機瀏覽器或資料庫工具存取 agent 的服務 (PR #2)
- 新增推送 `v*` tag 時自動發佈 macOS (Apple Silicon) binary，附 SHA-256 與 build provenance (PR #2)
- 新增 WebUI titania：本機 HTTPS 管理介面，含總覽、Agent、任務、核准、稽核與設定 (PR #3)
- 新增 Agent 的 todo、多個 MR 一起審查、Reviewed 狀態與唯讀 mirror (PR #5)
- 新增私有 npm、NuGet registry 的上游設定 `uran package upstream` (PR #5)
- 新增 WebUI 的系統頁、資源用量、學習模式、登入紀錄與全面稽核 (PR #5)
- 新增 Environment：同類任務的 Agent 共用容器、白名單與 Claude 設定 (PR #7)
- 新增以 Agent 為主體的 Auto：各自的開關、規則、並行數與執行紀錄，untrusted 任務先核准 (PR #7)
- 新增 GitLab 黑名單、`read_mr`、force push 與 `git reset --hard`、`git clean -fd` 的權限設定 (PR #7)
- 新增 WebUI 看板頁：狀態列、執行中與等待中的任務卡、最近完成，可就地核准與取消 (PR #9)
- 新增 MCP tool `request_approval`，agent 可請使用者同意或不同意 (PR #10)
- 新增 agent 的 LSP：`agent.lsp` 可開啟 TypeScript、Python、C#，WebUI 以勾選框設定
- 新增 agent 容器內的 `uran-sinks`，列出敏感呼叫與不安全設定給 review 的 agent 審查：eval、process、http client、檔案讀寫、deserialization、SQL 與 NoSQL、XSS、open redirect、XXE 與 XPath、LDAP、regex、prototype pollution、弱加密、關掉的安全檢查 (TLS、cookie、CORS、JWT 等)
