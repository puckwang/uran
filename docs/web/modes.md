# 工作模式

每個 Agent 各自開關三種工作模式。設定在 [`agents.<名稱>.modes`](../configuration.md#agents名稱)，可在 WebUI 的 Agent 頁、設定的「工作模式」(Agent × 模式的表) 或 `uran agent <名稱> --modes` 修改。

| 模式 | 設定值 | 做什麼 | 預設 |
|---|---|---|---|
| 對話 | 不列，一律開 | 在 WebUI 與 Agent [對話](chats.md)；Thread、任務回合本身也是對話 | 開 |
| 指揮 | `coordinate` | 主對話開 [Thread](threads.md) 把工作分給自己或其他 Agent；範圍見 `coordinates`、層數見 `thread_depth`、數量與代核准的條件見 `conduct` | 關 |
| 任務佇列 | `tasks` | 從[任務佇列](../tasks.md#任務佇列)接單：被指派任務、claim 未指派的任務；有任何 Agent 開著時 oberon 才輪詢 GitLab 的 To-Do 與 label | 關 |

- 開 `coordinate`、`tasks` 屬於放寬，稽核記 `loosening`
- 沒有任何 Agent 時，uran 建立 `default` Agent (對話＋指揮自己)，見 [Agent 與 Environment](../configuration.md#agent-與-environment)

## 在哪裡看得到

| 模式 | 畫面與 tool |
|---|---|
| 對話 | 對話頁 |
| 指揮 | 主對話的 Thread 卡片與面板；MCP 的 `spawn_thread` 等指揮用 tool 只列給開了指揮的 Agent ([MCP tool](../mcp-tools.md#thread)) |
| 任務佇列 | 設定的「任務佇列」(GitLab 自動接單的設定)；指派任務、批次分派、立即開始、轉移只能選開了任務佇列的 Agent |

工作模式總覽與「有沒有 Agent 開任務佇列」由 [`GET /api/agents`](api.md#前端-api) 的 `modes` 算出。
