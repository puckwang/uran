# Agent 與 Environment 的命令

`uran agent`、`uran repo`、`uran forward`、`uran env`。共通行為與命令一覽見 [CLI](README.md)。

## `uran agent`

```
uran agent                         # agent「main」，工作目錄 <workspace>/main/ (沒有 main 而有 default 時為 default)
uran agent reviewer                # 另一個 agent，工作目錄 <workspace>/reviewer/
uran agent reviewer -- -p "修 bug"  # `--` 之後的參數原樣交給 claude
uran agent --shell                 # bash (不讀 agent 可寫的 ~/.bashrc)
uran agent main --remote           # 用手機的 Claude app 開 session，見 Remote Control
```

- **名稱**：小寫英數與 `-`，英文字母開頭，最長 32 字元
    - 省略時為 `main`；沒有 `main` 而有 `default` (`uran start` 自動建立的) 時用 `default`，兩者都沒有時建立 `main`
    - 沒有設定的名稱自動建立，印出 `created agent <名稱>`
    - 預設：Default Environment
- **session**：每次在 Agent 所屬 Environment 的容器開新的 session
    - 可同時開多個
    - 容器沒在執行時先啟動，例如閒置停止
    - stdin 或 stdout 不是終端機時 (例如 `-- -p "…" > out.md`、`| jq`) 不配置 TTY：stderr 不混進輸出，換行不變
- **Tool 權限**：claude 一律帶 Agent 的 [Tool 權限](../claude-settings.md)與[已加入的 plugin](claude.md#uran-claude)
    - `--shell` 不帶
- **workspace**：掛在 `/workspace`，見[檢查規則](../architecture.md#安裝與資料)
    - agent 的資料夾被換成 symlink 時拒絕
- **home**：`~/.uran/agent/home`，所有 session 共用
- **對外流量**：關閉自動更新、使用統計、錯誤回報
    - 可用 Remote Control：session 內的 `/remote-control`，或 [`--remote`](#remote-control)

網路見 [architecture.md](../architecture.md#網路)，容器重建條件見 [architecture.md](../architecture.md#agent-容器)。撤銷 token 時要同時在 GitHub 或 Anthropic Console 端撤銷。

**主機端風險**：workspace 內的 repo 由 agent 寫入，含 `.git/config` 與 hooks。在主機上的下列操作都可能執行 agent 寫入的指令，見[已知風險](../security.md#已知風險)：

- 執行 `git`。連 `git status`、`git diff` 也會執行 `core.fsmonitor`、`core.pager`、hooks。
- 用 IDE 開啟。
- 執行 `Makefile`、scripts。

要在 `uran agent --shell` 內檢查，或 push 到 GitHub 後在別處 review。

### Remote Control

用手機的 Claude app 或 [claude.ai/code](https://claude.ai/code) 對 Agent 開 session、送訊息、回答 Tool 權限的詢問。

```
uran agent main                    # 第一次：在裡面以 claude.ai 帳號 /login，再離開
uran agent main --remote           # 啟動 server；第一次要回答信任資料夾與啟用 Remote Control
uran agent main --remote -- --capacity 8 --permission-mode plan
```

啟動後在 Claude app 的 Code 分頁選這台裝置。程式在前景執行，按 Ctrl+C 停止；關掉終端機時，daemon 在 10 秒左右停止它 (daemon 沒有執行時，下次 `uran start` 才停止)。`uran-bg` 的背景程式留著；更新 uran 後還沒重建的容器除外。4 小時內再執行一次會接回原本的 session。

| 情況 | 結果 |
|---|---|
| Tool 權限 | 與 `uran agent` 相同；`-- --settings` 拒絕 |
| 執行期間 Agent 的 Tool 權限改變 | server 沿用啟動時的設定；改變後又開過這個 Agent 的其他 session 時，不再開新的遠端 session。要重新執行 |
| 登入 | 只用容器內 `/login` 的 claude.ai 帳號，不用 `anthropic-api-key`、`claude-oauth-token` |
| 同時的 session | 預設 4 個，共用 Agent 的資料夾；以 `-- --capacity <N>` 修改 |
| 沒有終端機 | 拒絕 |
| 更新 uran 後 daemon 仍是舊版 (還有回合在執行) | 拒絕，等回合結束再執行 |
| GitLab 任務 | `anthropic-api-key` 已設定且 2 人以上可觸發時拒絕，見[觸發者限制](../tasks.md#claude-訂閱的觸發者限制) |
| 回合中斷 (斷線、[誘餌檔](../tasks.md#誘餌檔)停止容器) | 啟動時要求 Claude Code 接回後不自動重跑，並保留被中斷的 tool 呼叫；要繼續就再送一句 |
| Mac 睡眠、斷網約 10 分鐘 | server 結束，要重新執行 |

- **做不到**：遠端 session 不在 WebUI 的對話中，`usage_report` 要指定 session 才有診斷，不能指揮 [Thread](../web/threads.md)；uran 的核准要在 WebUI 或 `uran approval` 決定
- **資料**：對話與 tool 結果存在 Anthropic 的伺服器，見[已知風險](../security.md#已知風險)
- **帳號**：只限帳號擁有者本人，不要共用 Claude 帳號；Team 與 Enterprise 要由 Owner 開啟 Remote Control
- **版本**：Claude Code 要 2.1.321 以上，較舊時以 `uran start --rebuild` 更新
- **容器**：執行期間容器不因閒置停止，`uran stop`、`uran down` 拒絕，與其他 session 相同

#### 在 WebUI 開啟

Agent 頁上方或「模式」的「遠端控制」打開後，由 core daemon 執行 server，不必留著終端機。設定、Tool 權限與帳號的規則同 `--remote`，參數固定為預設 (4 個 session)。

第一次要在終端機完成兩件事，畫面會顯示要執行的指令：

1. `uran agent main`，輸入 `/login` 登入 claude.ai。
2. `uran agent main --remote`，回答信任資料夾與啟用 Remote Control 的問題後按 Ctrl+C。

| 情況 | 結果 |
|---|---|
| 還沒登入或還沒確認 | 每分鐘再試一次 |
| 斷網、Mac 睡眠、server 結束 | 10 秒後再試，間隔加倍到 5 分鐘，一直試到連上或關閉 |
| Agent 的設定、Tool 權限、Agent 的 Secret 或可用的 MCP Server 改變 | 遠端的對話安靜 60 秒後 (最多等 10 分鐘) 重新啟動 server，之後的對話用新的設定 |
| 關閉 | 約 5 秒內停止，進行中的遠端回合中斷 |
| core daemon 重啟 | server 重新啟動，進行中的遠端回合中斷，再送一句就接著做 |
| 開著時執行 `uran agent main --remote` | 拒絕；先在終端機開著的，等它結束後由 daemon 接手 |
| `uran stop`、重建容器、自動重啟 | 最近 10 分鐘有遠端的對話時同其他 session (拒絕或等待)；閒置的 server 不擋，之後自動重新啟動 |
| 改名、刪除 Agent | 先關閉遠端控制 |

- 開著時容器不因閒置停止，Mac 不閒置休眠 ([工作中不休眠](../configuration.md#工作中不休眠)可關閉)
- [`agent.remote_control`](../configuration.md#agent) 是所有 Agent 的總開關，預設關閉：關閉時 `--remote` 也拒絕
- 「最近的對話」只列這次 daemon 啟動後的遠端對話，標題是第一則訊息，點了看[內容](../web/chats.md#遠端控制的對話)
- core daemon 要執行中 (`uran start`)

### 改名

```
uran agent reviewer --rename review    # 只有閒置時
```

- **條件**：新名稱符合名稱規則、與舊名不同、沒有被其他 Agent 使用
    - 沒有 session、沒有 claim 中的任務、沒有待核准，否則拒絕
- **搬移**：`<workspace>/<舊名>/`，含 CLAUDE.md、repo
    - Tool 權限 `~/.uran/agents/<舊名>/`
    - 來源是 symlink、目的地已存在時拒絕
    - 檔案[放在虛擬機](#檔案放在哪裡)時拒絕，要先搬回
    - 任一步失敗時還原
- **跟著改**：`[agents.<名稱>]`
    - 登記的 repo
    - 指定給它的 `queued`、`claimed` 任務
- **維持舊名**：已結束的任務、任務回合紀錄、用量
    - 核准、稽核、Claude 的對話紀錄 `--resume`
- **稽核**：`settings_changed`：`key: agents`、`op: rename`

WebUI 的 Agent 頁「改名」相同。

### 檔案放在哪裡

```
uran agent dev --files vm     # 搬進虛擬機
uran agent dev --files mac    # 搬回 workspace
```

macOS 上，[放在虛擬機](../architecture.md#檔案放在虛擬機)的檔案讀寫較快。指令會先說明並詢問，再立即搬移並重新啟動 uran；`--yes` 不詢問，沒有終端機時一定要加。

- 要先結束所有 session
- 沒搬成時維持原來的位置，設定也改回來
- 搬進去後，原來的資料夾留在 `<workspace>/.moved/`，確認沒問題再自己刪除
- 已刪除的 Agent 也能用 `--files mac` 搬回留下的檔案
- 不能和其他設定的選項一起用

WebUI 的 Agent 頁「基本資料 → 檔案放在」只存設定，下次重新啟動 uran 時搬移。

## `uran repo`

```
uran repo list                                   # 所有 agent 登記的 repo；--agent main 只看一個
uran repo remove main gitlab/g/p/-/mr-3/repo     # 刪除登記 (也接受 /workspace/main/… 的寫法)
```

- **登記**：`checkout`、`clone`、`link_repo` 成功後登記給 agent
    - 路徑不分大小寫
    - push 只能推登記的 repo
- **上限**：每個 agent 500 筆
    - 超過時新的 `checkout`、`clone`、`link_repo` 拒絕，錯誤訊息提示 `uran repo remove`
    - 已登記的路徑照常使用
- `remove`：只刪登記，不刪 workspace 的檔案
    - 之後這個路徑不能 push，直到再次 `checkout`、`clone` 或 `link_repo`
    - 寫入稽核 `repo`
- **輸出**：agent 給的路徑把控制字元、bidi、換行換成 `?`

## `uran forward`

```sh
uran forward 3000          # http://127.0.0.1:3000 → 容器內的 3000
uran forward 5173 8080     # http://127.0.0.1:8080 → 容器內的 5173
uran forward 5173 --env frontend   # Environment frontend 的容器
uran forward 5173 --https app      # https://app.localhost:1782 → 容器內的 5173
```

- **運作方式**：在主機監聽 `127.0.0.1`，接到 Environment (`--env`，預設 `default`) 容器內的 `127.0.0.1:<port>`，連不上時改連 `[::1]:<port>` (只聽 IPv6 loopback 的 dev server)
    - 容器要在執行；轉送期間不因閒置停止
    - 容器內沒有程式 listen 這個 port 時印出一次提示
    - 容器網路不變：agents 仍是 internal、不發佈 port
- **主機 port**：預設同容器 port
    - 1024 以上
- **開關**：只在使用者於主機執行時轉送，Ctrl-C 關閉
    - agent 無法自己開啟
- **開啟方式**：用印出的 `http://127.0.0.1:<port>`；`localhost` 與 `[::1]` 也可以 (`web.hostname` 是 `localhost` 時，`localhost` 不行)，其他名稱 (例如 `tenant.localhost`) 回 403
    - 這樣頁面收不到 WebUI 的 session cookie，其他網站也不能以 DNS rebinding 連進來
    - dev server 要用名稱區分時，用 `--https <名稱>`
    - 資料庫等不是 HTTP 的連線不受影響
    - WebUI 的轉送與其他主機的轉送相同
- **上限**：同時 64 個連線
- **`--https <名稱>`**：以 `https://<名稱>.localhost:<web.dev_port>` 開啟，用於 secure cookie、OAuth callback，或多個服務都用同一個 port
    - 經 core daemon 與 [umbriel](../architecture.md#https-轉送)，要先 `uran start`
    - 第一次使用與 uran 更新後要建置 umbriel，約 1 到數分鐘；期間其他要啟動服務或改設定的指令要等
    - 瀏覽器要信任本機 CA：`uran web trust` 印出指令，信任過 WebUI 的不用再做
    - 名稱規則見 [`forwards`](../configuration.md#environments名稱)；已被使用時拒絕，並指出是哪個 Environment 的 port
    - 不可同時指定主機 port；WebSocket (HMR) 可用
    - dev server 看到的 Host 是 `<名稱>.localhost:<web.dev_port>`，會檢查 Host 的工具要設定允許

**轉送期間 egress 白名單與稽核對這個頁面無效**。頁面在主機瀏覽器執行 agent 寫的 JavaScript，可：

- 把 workspace 的內容送到任何網站。
- 從任何網站下載資料送回容器，繞過 Portia。
- 對主機上其他 localhost 服務發請求。

獨立的瀏覽器 profile 或無痕視窗擋不住。只在信任當下工作時使用，只開預期的頁面，用完馬上 Ctrl-C。

## 任務回合

core 不自動開始任務：GitLab 的觸發與 `uran task add` 只建立任務。任務由你在 WebUI 的任務面板「開始」，或在對話中請 Agent 接手 (`list_tasks`、`claim_task`)。

```
uran logs tasks -f        # 每次任務回合的開始與結束；輸出用 uran chat show <id>
```

- **開始**：WebUI 任務面板的「開始」，以指定的 Agent (未指定時選一個) 在它的 Environment 的容器內以新的 session 執行 `claude -p`
    - 帶 Agent 的 Tool 權限與 [`permission_mode`](../configuration.md#agents名稱)；`ask` 規則在 WebUI 詢問你，10 分鐘沒回答視為拒絕；不受信任的任務一律拒絕
    - 提示只含任務 id 與類型，不含 GitLab 上的文字
    - `untrusted` 的 MR、Issue 開始前要你在 WebUI 確認
    - 時間上限為 `web.chat_minutes`
    - 每次執行留下紀錄 (`uran logs tasks`、WebUI 稽核的「任務執行」)
- **結束**：agent 沒有 `complete_task` 就結束時，任務標為 failed，GitLab 任務標 `agent::needs-human`
    - 逾時、停止、daemon 重啟中斷都算，不自動重跑
    - 任務被取消、轉移、交給別人或重新開始時，10 秒內停止
- **核准**：照常等你核准，agent 最多等 10 分鐘；還沒決定時回合結束，之後你決定了自動接續 (見[對話](../web/chats.md#回合))
- **條款風險**：[Claude 訂閱的觸發者限制](../tasks.md#claude-訂閱的觸發者限制)：OAuth 多人時不開始 GitLab 任務；API key 多人時容器要有 key
    - `uran start`、`uran status` 在停止處理 GitLab 任務時 (警告 A、D) 印到 stderr
    - `uran status` 另印 `claude auth: subscription (oauth)|api key (<n> can trigger GitLab tasks)`

## `uran env`

```
uran env add frontend                                  # 新的 Environment (網域與套件繼承全域)
uran env set frontend domains_mode append
uran env set frontend domains "registry.example.com" --yes
uran env set frontend npm "react,vite" --yes
uran env set frontend lifecycle always
uran env set frontend forwards 5173 --yes             # 永久轉送到主機的 127.0.0.1:5173
uran env set frontend forwards "3000 app=5173" --yes  # 5173 改以 https://app.localhost:1782 開啟
uran env assign web frontend --yes                     # Agent web 移到 frontend (下一個 session 生效)
uran env components frontend add node@26 rust@1.100 --yes   # 環境元件
uran env list
uran env rename frontend web-ui                       # 改名 (容器沒在執行時)
uran env secret set frontend SENTRY_TOKEN --about "查 Sentry 的錯誤，唯讀"
uran env mcp add frontend sentry https://mcp.sentry.dev/mcp --secret SENTRY_TOKEN --yes
uran env remove frontend
```

- `list`：每個 Environment：網域與套件的模式與實際數量、`package_requests`、生命週期、所屬的 Agent
- `add <名稱>`：名稱規則同 Agent
    - `default` 保留
    - 名稱留有之前的誘餌鎖時拒絕，先 `uran decoy ack <名稱>`
    - `edit` 不可用
    - 建立空的 `~/.uran/environments/<名稱>/CLAUDE.md`
    - 容器在第一次使用時建立
- `set <名稱> <欄位> <值> [--yes]`：實際的網域或套件變多、或多了轉送的 port 時要 `--yes`，稽核記 `loosening`
- `assign <agent> <Environment> [--yes]`：改 Agent 的 `environment`，下一個 session 生效
    - 沒有設定的 Agent 以預設值加入
    - 新的 Environment 的網域、套件或 SSH 目的地比原本的多，或有 [secret](#uran-env-secret) 時為放寬，要 `--yes`，稽核記 `loosening`
    - Agent 可用的 [MCP Server](#uran-env-mcp) 清空：同名的可能是另一個
- `remove <名稱>`：`default` 不能刪除
    - 還有 Agent 屬於它、或有執行中的 session 時拒絕
    - 被誘餌鎖住時拒絕，先確認稽核並 `uran decoy ack <名稱>`
    - 正在「讓 Agent 修改」或有未檢視的修改時拒絕
    - 有待核准的套件、元件或轉送請求時拒絕
    - 移除它的容器，確認不了容器是否存在時拒絕
    - 刪除 `~/.uran/environments/<名稱>/` 與它的 secret，之後同名的 Environment 不繼承
    - 暫時轉送：WebUI 刪除時立即停止，CLI 刪除時由 daemon 在 30 秒內停止
- `rename <名稱> <新名稱>`：`default` 不能改名，新名稱規則同 `add`
    - 容器在執行或有 session 時拒絕：`lifecycle = always` 的不會閒置停止，先 `uran stop` 或改成 `idle`
    - 被誘餌鎖住、或新名稱留有之前的誘餌鎖時拒絕，先 `uran decoy ack`
    - 正在「讓 Agent 修改」或有未檢視的修改時拒絕
    - 有待核准的套件、元件或轉送請求時拒絕
    - 確認不了容器狀態時拒絕
    - 容器下次使用時重建，`/tmp` 與背景程序不保留
    - 搬移 `~/.uran/environments/<名稱>/`
    - 使用它的 Agent、永久轉送、secret、MCP Server、[對話](../web/chats.md)跟著改
    - 暫時轉送：CLI 改名時停止，WebUI 改名時跟著改
    - 稽核 `environments` `rename`
- `claude <名稱> show`：各層 CLAUDE.md、settings.json 的[位置](../claude-settings.md)與「讓 Agent 修改」的階段
- `claude <名稱> edit [--minutes N] --yes`：[讓 Agent 修改](../claude-settings.md#讓-agent-修改-environment-的-claude-設定) Environment 的 Claude 設定 N 分鐘
    - N 為 1..=480，預設 30
    - 等這個 Environment 沒有 session 才生效
- `claude <名稱> stop`：結束
    - 還沒生效的直接取消
    - 生效中的等沒有 session 才收回
- `claude <名稱> review [--apply [--yes]|--discard]`：顯示 Agent 修改後的 Environment 層、與現況的差異、有風險的變更與無法套用的變更
    - Environment 層會清除控制字元
    - `--apply` 寫回正本、`--discard` 捨棄
    - 有風險的變更 (`hooks`、`permissions`、`env` 等，判定同 [`--edit-claude`](../claude-settings.md#uran-agent---edit-claude)) 要加 `--yes` 才套用；稽核 `review_apply` 的 `risky` 記下有哪些
- `components <名稱> list [--check]`：[環境元件](../architecture.md#環境元件)：完整版本、digest、安裝時間；`--check` 另查有沒有更新
- `components <名稱> add <種類>@<版本>… [--first] [--crates-io] [--allow-recent] --yes`：安裝並加入；要先 `uran start`
    - 種類為 `node`、`python`、`rust`、`dotnet`、`playwright`
    - `--first`：排到最前面，成為同種的預設版本
    - `--crates-io`：有 Rust 時一併開放 `index.crates.io`、`static.crates.io`
    - `--allow-recent`：放行建立未滿 3 天的官方 image
    - 任一個失敗時設定不變
- `components <名稱> remove <種類>@<版本>…`：移除；檔案在沒有 session 與程式使用時清除
- `components <名稱> update [--allow-recent] --yes`：換成官方 image 目前的 digest，其他 Environment 相同的版本一起更新
- **套用**：寫入主機稽核 `settings_changed`
    - `set` 印出何時生效：永久轉送在 30 秒內、`lifecycle` 與 `idle_minutes` 在 1 分鐘內由 core daemon 套用，daemon 沒在執行時為 `uran start` 之後
    - `lifecycle` 改為 `always` 只是不再閒置停止：已停止的容器由 `uran start` 或下一個 session 啟動
    - 立即套用到執行中的 egress (重新載入) 與 portia (重建)，見 [architecture.md](../architecture.md#白名單的套用)

`set` 的欄位：

| 欄位 | 值 |
|---|---|
| `domains_mode`、`packages_mode` | `inherit`、`append`、`ignore` |
| `domains`、`npm`、`nuget`、`pypi` | 以空白或 `,` 分隔，整個取代 |
| `package_requests` | `approve`、`deny` |
| `lifecycle` | `idle`、`always` |
| `idle_minutes` | 5..=1440 |
| `forwards` | 永久轉送的 port，或 `<HTTPS 名稱>=<port>`，以空白或 `,` 分隔，整個取代 |

欄位與 egress、portia 的對應見 [configuration.md](../configuration.md#environments名稱)。

### `uran env secret`

以環境變數給 Agent 的 secret，例如 Sentry 的 token。每個 Environment 各自設定，下一個 session 或回合生效，不重啟。

```
uran env secret set frontend SENTRY_TOKEN --about "查 Sentry 的錯誤，唯讀"   # 提示輸入值，或由 stdin
uran env secret list frontend
uran env secret pause frontend SENTRY_TOKEN     # 暫停：值留著，但不給 Agent
uran env secret resume frontend SENTRY_TOKEN
uran env secret unset frontend SENTRY_TOKEN
```

- `set`：新增 (稽核記 `loosening`) 或換值；省略 `--about` 時說明不變
    - 名稱：大寫英文字母開頭，只能用 `A-Z`、`0-9`、`_`，最多 64 個字元
    - 不收系統、uran、Claude Code、語言的 runtime 或容器引擎使用的名稱，例如 `PATH`、`HTTPS_PROXY`、`LD_*`、`DOCKER_*`、`ANTHROPIC_*`、`NODE_*`、`GIT_*`、`DATABASE_URL`
    - 也不收含 `GITHUB_TOKEN`、`NUGET_` 等字的名稱：權限規則會擋下用到它們的指令
    - 值：一行，8 到 4095 個可見的 ASCII 字元，不含空白。更短的無法遮蔽，所以不收
    - 說明最多 200 個字元，Agent 以 `uran_info` 看得到
    - 每個 Environment 最多 32 個
    - 名稱或值看起來是 GitLab、GitHub 的 token 時警告：Agent 可以不經 uran 的核准直接呼叫 API
- `list`：名稱、說明，與值是否讀得到 (`set`、`unreadable`)；不顯示值
- `pause`、`resume`：暫停、恢復，一次可以給多個，有一個不行就都不改。`list` 標 `(paused)`
    - 下一個 session 或回合生效；已啟動的程式仍保有值，要完全停用就到發行的網站撤銷
    - 暫停中仍遮蔽這個值，也仍比對 push 與留言，見[秘密的比對](../security.md#秘密的比對)
    - MCP Server 用它登入時不能暫停；暫停中的也不能給新的 MCP Server 用
    - 暫停中的值讀不到時不影響回合
    - `resume` 的稽核記 `loosening`
- `unset`：移除；[MCP Server](#uran-env-mcp) 用它登入時拒絕，先移除那個 Server；已啟動的程式仍保有值，要完全停用就到發行的網站撤銷
- 值讀不到時，這個 Environment 的 session 與回合不會開始，錯誤指出是哪一個
- **Agent 讀得到值**，處理不受信任的 MR、Issue 時也一樣。uran 會換掉 tool 結果中的值並掃描 push 與留言，但擋不住刻意外流，見[已知風險](../security.md#已知風險)
- 稽核 `settings_changed` 記名稱，不記值

### `uran env secret-file`

整份檔案給 Agent 的程式讀，例如 `.env`、憑證、私鑰。Agent 在唯讀的 `/secrets/<檔名>` 讀，立即生效，不重啟。

```
$ uran env secret-file set frontend app.env ~/work/api/.env --about "後端的設定，放在 api/.env"
masked: DB_PASSWORD, API_TOKEN
not masked: NODE_ENV, DB_HOST
saved; agents in frontend can read /secrets/app.env now

$ uran env secret-file set frontend app.env --mask DB_HOST   # 只改遮蔽的選擇
$ uran env secret-file list frontend
$ uran env secret-file pause frontend app.env   # 暫停：內容留著，但 /secrets 裡沒有
$ uran env secret-file resume frontend app.env
$ uran env secret-file unset frontend app.env
```

- `set`：複製來源檔。新增與只改說明、遮蔽時，稽核記 `loosening`；省略 `--about` 時說明不變
    - 檔名：英數字開頭，只能用英數字、`.`、`_`、`-`，最多 64 個字元，不分大小寫不可重複。`.env` 請改用 `app.env` 這類名稱
    - 每個檔案最大 64 KiB，每個 Environment 最多 16 個
    - 說明最多 200 個字元，Agent 以 `uran_info` 看得到
    - `--mask`、`--plain`：把那個 key 的值改成遮蔽、不遮蔽，可重複。預設遮蔽哪些見[秘密的比對](../security.md#秘密的比對)
    - 一般的值不要遮蔽：遮蔽 `production` 後，其他地方的同一個字也會換掉，含有它的 push 也會擋下
    - SSH 私鑰會提醒改用 [`uran ssh`](ssh.md)；GitLab、GitHub 的 token 會警告，同 `uran env secret`
- `list`：檔名、大小與說明；不顯示內容
- `pause`、`resume`：暫停、恢復，一次可以給多個，有一個不行就都不改。`list` 標 `(paused)`
    - 立即生效，執行中的 session 也一樣；已讀過的程式仍保有內容，要完全停用就到發行的網站撤銷
    - 暫停中仍遮蔽它的值，也仍比對 push 與留言，見[秘密的比對](../security.md#秘密的比對)
    - `resume` 的稽核記 `loosening`
- `unset`：移除；已讀過的程式仍保有內容，要完全停用就到發行的網站撤銷
- 程式只讀固定路徑 (例如 repo 裡的 `.env`) 時，由 Agent 放一個指向 `/secrets/<檔名>` 的連結，不進 commit
- 檔案讀不到時，這個 Environment 的 session 與回合不會開始，錯誤指出是哪一個
- **Agent 讀得到整份內容**，處理不受信任的 MR、Issue 時也一樣。擋不住的情況見[已知風險](../security.md#已知風險)
- 稽核 `settings_changed` 記檔名與大小，不記內容

### `uran env mcp`

Agent 可以接的 MCP Server，每個 Environment 各自設定。用途、登入與限制見 [mcp-servers.md](../mcp-servers.md)。

```
uran env mcp add frontend sentry https://mcp.sentry.dev/mcp --secret SENTRY_TOKEN --yes
uran env mcp login frontend notion                    # OAuth 登入，要終端機
uran env mcp list frontend
uran env mcp remove frontend sentry
```

- `add`：新增並開放網址的主機，要 `--yes`，稽核記 `loosening`
    - 名稱：規則同 Agent，不可為 `uran`、`workspace`、`computer-use`、`ide`，不以 `uran-`、`claude-` 開頭
    - 網址：`https://`，主機為公開的網域，不可為 IP 位址或內網名稱，可以帶 port
    - `--secret`：以 `Authorization: Bearer` 送出的[給 agent 的 secret](#uran-env-secret)，要先存在
    - 已有同名的時拒絕：換網址要先移除
    - 每個 Environment 最多 16 個
    - 新增後沒有 Agent 能用，以 `uran agent <名稱> --mcp <Server,…>` 或 WebUI 勾選
- `login`：在這個 Environment 的容器內執行 Claude Code 的 OAuth 登入，登入資料由所有 Environment 共用
    - Environment 沒有 Agent、或 Server 以 secret 登入時拒絕
- `list`：名稱、網址、登入方式、可用的 Agent
- `remove`：移除、收回網域，並取消所有 Agent 的勾選；進行中的 session 到結束前仍有它的 tool
