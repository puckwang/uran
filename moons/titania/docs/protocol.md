# 協定

## 前端 API 的回應

請求的路徑、參數與必帶的 header 見 [docs/web.md](../../../docs/web.md#前端-api)；這裡是回應的 JSON 結構 (與 `web/src/api` 一致)。view 的欄位見 `proto` 的 `wire` 模組。

| 請求 | 成功 (200) |
|---|---|
| `POST /api/login` `{user, password}` | `{csrf}` + `Set-Cookie` |
| `GET /api/session` | `{user}` |
| `POST /api/logout` | `{}` + `Clear-Site-Data` + 清除 cookie (`Max-Age=0`) |
| `GET /api/overview` | `{status: StatusView, approvals: ApprovalView[] (待核准), agents: AgentView[], events: AuditEntry[] (今天的主機稽核前 10 筆)}`；寫入後清除快取 |
| `GET /api/agents` | `AgentView[]` |
| `GET /api/tasks?status=open\|all` | `TaskView[]` |
| `POST /api/tasks` `{title, body}` | `{id}` |
| `GET /api/approvals?status=pending\|all` | `ApprovalView[]` |
| `GET /api/audit?source=&days=&q=&page=&size=` | `{entries: AuditEntry[] (最多 size 筆), total}` |
| `GET /api/settings/network`、`/packages`、`/secrets` | `NetworkEntry[]`、`PackageEntry[]`、`SecretView[]` |
| `GET /api/settings/config` | `{entries: [{key, value, writable, pending}]}`：`value` 為 boolean、number、string、string[] 或 `null` (未設定)；`writable` 為 false 時唯讀；`pending` 為有未過期、未作廢的提案 |
| `POST /api/settings/config` `{changes: [{key, value}]}` | `{saved, proposed}` (直接寫入與存成提案的鍵數)；`value: null` 恢復預設 |
| `POST /api/settings/config/cancel` `{key}` | `{}` |
| `POST /api/settings/secrets` `{name, value}` | `{}` (不回傳值) |
| `GET /api/settings/version` | `{uran, claude_code, playwright, chromium, agent_image_built_ms, agent_image_stale_days}`：取不到的為 `null`；`agent_image_stale_days` 只在超過 `agent.image_max_age_days` 時有值 |
| 其他 POST (取消、核准、拒絕、白名單的加入與移除、CSP 報告) | `{}` (core 的結果不轉送) |

沒有參數的 POST 送 `{}` (空 body 也接受)。

| 錯誤 | body |
|---|---|
| 4xx、5xx | `{error, field?}`；`field` 為不合格的欄位 (`user`、`password`、`title`、`body`、`domain`、`name`、`ecosystem`、`status`、`source`、`days`、`q`、`page`、`size`、`query`、`changes`、`key`、`value`)；結構不符 (未知欄位、重複的 key、型別) 時沒有 `field` |
| core 拒絕 | 409；`error` 為 core 的訊息 (最多 300 字元，控制、bidi、零寬字元換成 `�`，換行換成空白) |
| core 回覆結構不符 | 502 |
| 登入退避中 | 429 + `Retry-After` (秒) |

## 控制通道

訊息的方向、格式與每行上限見 [docs/web.md](../../../docs/web.md#控制通道-core--titania)；訊息型別在 `proto` 的 `wire` 模組。titania 端的細節：

| 項目 | 內容 |
|---|---|
| init | `{"init":{"user","password_hash","cert_pem","key_pem","port"}}` |
| init 不合格 | 不是 argon2id 的 PHC 字串、憑證或私鑰不能用、port < 1024：關閉連線，不更新設定 |
| 回覆不合格 | `ok` 與 `result` / `error` 不一致、未知欄位、超過上限或非 UTF-8：中斷通道 (fail closed) |
| 未知 `id` 的回覆 | 忽略 (例如逾時後才到) |
| 結果解析 | 以 proto 的 view 嚴格解析；不符時該請求回 502 |
| `csp.report` 的 actor | init 的帳號 (報告由瀏覽器送出，沒有 session) |
