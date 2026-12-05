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
| `GET /api/system` | `SystemView`：`{containers: ContainerStat[], cpus, mem_total, swap_total, swap_used}`；`ContainerStat` 為 `{name, state, cpu_x10, mem_used, mem_limit, swap_used, swap_total, net_rx, net_tx, pids, ports}` (`cpu_x10` 為 CPU% × 10；取不到的為 `null`) |
| `GET /api/agents/usage` | `{agents: [{name, cpu_x10, mem, background, procs: [{pid, command, cpu_x10, mem, seconds}]}]}` |
| `GET /api/agents/todos` | `{todos: [{agent, todo_id, text, status, task_id, updated}], handovers: [{handover_id, task_id, from, to, reason, created}]}`：`status` 只有 `open`、`doing` (其他值 502)；`task_id` 沒有連到任務時為 `null`；交接為 `to` 請求接手 `from` claim 中的任務 |
| `GET /api/tasks/{id}/events` | `{events: [{ts, actor, event}] (舊到新), url}`：`url` 只在 `gitlab.url` 之下時有值 |
| `GET /api/auto` | `{active, until_ms, started_24h, daily_limit, max_agents, task_minutes, duration_minutes, ready, runs: [{agent, task_id, remaining_s}]}` |
| `GET /api/audit/summary?days=` | `{tool_calls, tool_failures, rejected_tools, egress, egress_blocked, package_requests, package_denied, unparsed, missing}` |
| `GET /api/audit/records?…` | `{entries: [{ts, agent, name, group, detail, outcome}], total}` (見下表) |
| `GET /api/audit/host?…` | 同 `GET /api/audit` |
| `GET /api/pending` | `[{kind, count}]`：`image_stale` (天數)、`network_disallowed`、`migration`、`secret_missing`、`proposals`、`learn_review` |
| `GET /api/logs?service=&lines=` | `{lines: string[]}` (舊到新) |
| `GET /api/learn` | `{state, started_ms, until_ms}`：`state` 為 `off`、`active`、`review` |
| `GET /api/learn/review` | `PackageEntry[]` |
| `POST /api/auto/start`、`/api/learn/start` `{minutes}`；`POST /api/learn/apply` `{packages: [{ecosystem, name}]}` | `{}` |
| `GET /api/sessions` | `[{current, created_ms, last_ms}]` (新登入的在前；不含 id 與 token) |
| `POST /api/sessions/revoke-others` | `{revoked}` |
| 其他 POST (取消、核准、拒絕、白名單的加入與移除、auto 與學習模式的停止、CSP 報告) | `{}` (core 的結果不轉送) |

`audit.records` 的欄位：

| kind | agent | name | group | detail | outcome |
|---|---|---|---|---|---|
| `tools` | agent | tool | — | 參數摘要 | `ok`、`failed`、空白 |
| `rejected` | agent | tool | — | 參數摘要 | 拒絕的來源 |
| `hosts` | 來源 IP | host[:port] | method | bytes | `allowed`、`blocked` |
| `packages` | — | 套件 | 生態系 | `<kind> <版本>` | `allow`、`deny:<原因>` |

沒有參數的 POST 送 `{}` (空 body 也接受)。

| 錯誤 | body |
|---|---|
| 4xx、5xx | `{error, field?}`；`field` 為不合格的欄位 (`user`、`password`、`title`、`body`、`domain`、`name`、`ecosystem`、`status`、`source`、`days`、`q`、`page`、`size`、`query`、`changes`、`key`、`value`、`kind`、`agent`、`category`、`origin`、`event`、`service`、`lines`、`minutes`、`packages`)；結構不符 (未知欄位、重複的 key、型別) 時沒有 `field` |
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
| WebUI 事件 | `session.login` (登入成功後)、`session.logout` (`{reason, count}`；`reason`：`user`、`idle`、`expired`、`others`、`evicted`、`replaced`)、`web.view` (`{path, query}`：路徑與正規化的參數，最多 512 bytes)、`web.suppressed` (`{logins, logouts, views}`：沒送到的數量，各 0 到 1,000,000、至少一項大於 0)；不等回覆，core 斷線時操作照常 |
| 等待時間 | 寫入類，以及 `audit.summary`、`audit.records`、`learn.review` (啟動報表容器或重建 Portia) 為 90 秒，其他 15 秒 |
