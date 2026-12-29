# 手機遙控台

在手機的 Claude app 指揮 uran 的所有 Agent：看狀態、送訊息、回答與核准，加入的[主機](hosts.md)也可以。電腦不對外開 port。

範例：在手機說「叫 `dev` 把匯出改成分批」，遙控台把這句話原樣送進 `dev` 的主對話。`dev` 做完或要你決定時，遙控台告訴你。

預設關閉。

## 開始使用

需要 claude.ai 的訂閱帳號，API key 不能用。

```sh
uran config set console.enabled true --yes
uran console setup
```

`uran console setup` 做兩件事：

1. 登入 claude.ai：開啟它印出的網址，把代碼貼回來。這個登入只給遙控台用，和 Agent 的分開。
2. 啟用 Remote Control：對它的問題回答 `y`，看到網址後按 Ctrl-C，之後由 core daemon 一直開著。

約一分鐘內，手機 Claude app 的「Code」會出現 `uran`。沒有出現時執行 `uran console status` 看原因。

## 能做什麼

| 你說 | 遙控台做的事 |
|---|---|
| 「現在怎麼樣？」 | 列出每台主機的 Agent、對話與等你的事 |
| 「叫 dev ……」 | 送到你和 `dev` 最近的對話，任務與排程開的不算；沒有時開新對話。執行中的對話會先排隊 |
| 「dev 說了什麼？」 | 讀那段對話最近的訊息與計畫 |
| 「停下來」 | 停止那段對話的回合 |
| 「有什麼要我決定的？」 | 列出核准、權限詢問與提問 |
| 「核准第一個」 | 手機先顯示完整內容，你按下允許才執行 |

- **不能做**：改設定、Secret、白名單、主機，看或改檔案。這些在 WebUI 或終端機做
- 遙控台自己沒有 Bash、檔案與網頁的 tool，只能用上面這些
- 開啟時 Mac 不會閒置休眠；闔上筆電仍會休眠，手機就連不上
- 最多同時 4 段手機對話

## 核准

手機的確認畫面顯示的是遙控台的 Claude 填的內容，所以 core 逐字比對：和原本的請求差一個字就拒絕，不會執行。

以下不能在手機核准，但都可以拒絕：

- `console.approve` 沒有列出的種類。預設不含 push、改 label、放寬套件白名單、改 Claude 設定
- 超過 6000 字、被截短或含看不見的字元，手機上看不完整的
- 開 PR 到公開的 repo
- 其他主機的 push、開 PR 與以 bot 回覆：這台沒有足夠的資料判斷

改可以核准的種類：「設定 → 一般 → 手機遙控台」，或以空白分隔全部列出：

```sh
uran config set console.approve "ask bash edit mcp" --yes
```

## 通知

遙控台在背景等新的事，有核准、提問，或你從手機指揮的對話做完時，它會說明並發手機通知。

- 每段手機對話各自等，開始新的對話後才會等
- 是否通知由 Claude 執行，不保證每次都送達；重要的事仍以 WebUI 的[待辦](web/inbox.md)為準

## 運作

```mermaid
flowchart LR
  P["手機的 Claude app"] <--> A["Anthropic"]
  subgraph M["你的電腦"]
    subgraph C["console 容器"]
      R["claude remote-control"] <--> B["MCP bridge"]
    end
    E["egress-console<br/>只到 Claude"]
    D["core daemon"]
    W["其他主機的 uran"]
  end
  R -- "只往外連" --> E --> A
  D -- "exec -i" --> B
  D <-- "SSH" --> W
```

- core 以 `exec -i` 連進容器，和 Agent 用的 miranda 分開。Agent 連不到這個容器，不能冒用
- 每個操作走 WebUI 的同一套驗證、遮蔽與限流，稽核記 `via: console`
- 登入狀態與手機對話的紀錄在 `~/.uran/console/`，不備份
- `uran start` 重啟 core daemon 時會中斷幾秒，之後自動恢復。中斷時正在送的訊息，遙控台會先查有沒有送到再告訴你
- 設定不跟著其他主機：只要在一台開啟

## 關閉與登出

```sh
uran config set console.enabled false
uran console logout
```

- 關閉後幾秒內移除容器
- `logout` 刪除這台的登入與紀錄。手機上的對話存在 Anthropic，要到 claude.ai 刪除；手機遺失時，也在 claude.ai 登出所有裝置

風險見[安全](security.md#已知風險)。
