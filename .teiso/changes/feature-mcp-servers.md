# feature/mcp-servers

## 已確定的決定

- 第一版只接 HTTPS 的遠端 Server，stdio 留到之後。
- 登入支援 token 與 OAuth。OAuth 沿用 Claude Code 內建的登入，貼回 `localhost` 的網址。
- OAuth 的登入資料由所有 Environment 共用，登入與新增的畫面要寫明；之後再依 Environment 分開。
- Environment 定義 Server，Agent 勾選；勾選後依現有的權限模式詢問，不經 uran 的核准。

## 實作規格

- 每個 Environment 一份 `managed-mcp.json`，取代原本共用的；內容原地改寫，容器不重建。
- 沒勾選的以 `session.json` 的 `deniedMcpServers` 擋下，只列 Agent 所在 Environment 的。Agent 換 Environment 後，舊對話仍在原本的執行，改用另一個檔 (`session-moved*.json`)，擋下全部的 Server。
- 加入 Server 時，先重寫已產生的 session 設定再寫 `managed-mcp.json`，執行中與正在啟動的 session 也擋得住。Claude Code 2.1.358 的 `--settings` 不接受 `allowedMcpServers` (實測)，所以只能列出不允許的。
- Server 的主機在計算白名單時加入，不寫進 `domains`，移除 Server 就收回。
- 網址只收已是正規形式的，uran 判斷的主機必須與 Claude Code 連線的相同；`$` 會展開成環境變數，也拒絕。

## 自行決定的細項

- token 只以 `Authorization: Bearer` 送出，不能自訂 header。
- 同名的不能覆寫：換網址等於換一個 Server，要重新勾選。
- Agent 換 Environment 時清掉勾選：同名的可能是另一個 Server。
- `workspace`、`computer-use`、`ide` 等 Claude Code 保留或內建的名稱不收。
- 移除 secret 時，有 Server 用它登入就拒絕，以免送出空的 token。
- 加入 plugin 時提示裡面的 MCP server 不會載入。Claude Code 2.1.358 實測：有 `managed-mcp.json` 時只載入其中的 Server。
