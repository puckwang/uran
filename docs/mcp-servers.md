# MCP Server

讓 Agent 使用外部服務的 tool，例如 Sentry、Notion。每個 Environment 各自設定 Server，再由每個 Agent 勾選能用哪些。uran 自己的 tool 見 [mcp-tools.md](mcp-tools.md)。

只支援 HTTPS 的遠端 Server (Streamable HTTP)。不支援在容器內執行的 (stdio) 與舊的 SSE。

## 設定

1. 在 WebUI「設定 → 管理環境 → (環境) → MCP Server」按「新增 MCP Server」，填名稱與網址。
2. 需要登入時選一種：
    - **Token**：先把 token 存成這個環境的「Agent 的 Secret」，新增時選它。uran 以 `Authorization: Bearer <token>` 送出。
    - **OAuth**：新增後，在終端機執行表格中的 `uran env mcp login <環境> <名稱>`，見 [OAuth 登入](#oauth-登入)。
3. 到 Agent 頁的「Tool」勾選。預設都沒勾，下一個回合或 session 生效。

以 CLI 做同樣的事：

```
uran env secret set frontend SENTRY_TOKEN
uran env mcp add frontend sentry https://mcp.sentry.dev/mcp --secret SENTRY_TOKEN --yes
uran env mcp add frontend notion https://mcp.notion.com/mcp --yes
uran env mcp login frontend notion
uran agent web --mcp sentry,notion          # web 能用的 Server，整個取代
```

指令的規則見 [`uran env mcp`](cli/agents.md#uran-env-mcp)。

## OAuth 登入

沿用 Claude Code 內建的 `claude mcp login`，在那個 Environment 的容器內執行。

1. 執行 `uran env mcp login`，以瀏覽器開啟顯示的網址並登入。
2. 登入後瀏覽器會轉到 `http://localhost:…`。頁面打不開是正常的，把網址列的網址貼回終端機。

- **所有 Environment 共用**：登入資料與 Claude 的登入存在同一個檔案 (`~/.uran/agent/claude/.credentials.json`)，其他 Environment 的 agent 也讀得到
- 有些服務在另一個網域登入，會被 egress 擋下。登入失敗時以 `uran audit` 查看被擋的網域，加入這個 Environment 後再試
- 移除 Server 不會刪除登入資料。要完全停用，到該服務的網站撤銷

## 運作

```mermaid
flowchart LR
  subgraph C["Environment 的 agent 容器"]
    CC["Claude Code"]
  end
  M["managed-mcp.json<br/>(唯讀)"] -.-> CC
  S["Agent 的 session.json<br/>(唯讀)"] -. "沒勾選的不連線" .-> CC
  CC --> E["egress<br/>白名單"] --> R["MCP Server"]
```

- uran 把 Environment 的 Server 寫進它的 `managed-mcp.json`。檔案中只有 secret 的名稱 (`${SENTRY_TOKEN}`)，值由 Claude Code 從環境變數代入。
- 沒勾選的 Server 列在 Agent 的 `deniedMcpServers`：Claude Code 不連線，Agent 也看不到它的 tool。
- Server 的網域自動加入這個 Environment 的白名單，移除 Server 時收回。在全域白名單暫停或移除同一個網域時不受影響，uran 會提示。
- Agent 換 Environment 後，舊對話仍在原來的 Environment 執行，不能使用任何 MCP Server。以 `uran agent` 開著的終端機 session 要先結束再換，才會套用新的勾選。
- tool 的名稱為 `mcp__<Server>__<tool>`。每次呼叫依 Agent 的 permission mode 與 Tool 權限決定要不要詢問，不經過 uran 的核准。
- 新增、移除、勾選都不重建容器。

## 限制

- **勾選不是隔離**：網域對整個 Environment 開放，沒勾選的 Agent 仍能用 `curl` 連到。OAuth 的登入資料所有 Agent 都讀得到。要隔開時用不同的 Environment，並以 token 登入
- **plugin 與 repo 內的 MCP Server 不會載入**：有 `managed-mcp.json` 時，Claude Code 只載入其中的 Server。要用時依上面的步驟新增
- 換網址要先移除再新增，並重新勾選
- 進行中的 session 移除後仍留著 Server 的 tool，到結束為止；新的連線會被 egress 擋下
- 不要把 token 寫在網址中：網址存在 `settings.toml`，Agent 與稽核都看得到

風險見 [security.md](security.md#已知風險)的「外部的 MCP Server」。
