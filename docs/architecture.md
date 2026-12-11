# Uran System 架構

給 AI agent 安全執行的環境。核心是 `core/` 的 `uran`：主機 CLI 與 core daemon，負責管理容器、管控 Task List。周邊服務放在 `moons/`，以天王星的衛星命名。

## 全貌

先看三層：使用者只在主機上操作。agent 關在沒有對外網路的容器裡。對外連線都經衛星把關並留下稽核。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    U["使用者<br/>uran CLI、瀏覽器"]
    CORE["core daemon<br/>Task List、驗證、核准"]
  end
  subgraph SANDBOX["容器"]
    AG["agent 容器<br/>Claude Code"]
    SAT["衛星<br/>egress、portia、miranda、稽核"]
  end
  EXT["外部<br/>Anthropic API、白名單網站、套件 registry"]

  U --> CORE
  U -- "uran agent" --> AG
  AG -- "MCP、網路、套件" --> SAT
  SAT -- "MCP 請求" --> CORE
  SAT -- "白名單內" --> EXT
```

### 對外連線

agent 容器只在 internal network，對外一律經 egress 或 portia。GitLab 與 GitHub 各有自己的 egress，白名單只有那個 host。每個 egress 的 access log 都送到稽核。

```mermaid
flowchart LR
  subgraph IN["internal network"]
    AG["agent 容器"]
    OB["oberon<br/>選用"]
    OBG["oberon-github<br/>一次性"]
  end
  subgraph GATE["把關"]
    EG["egress<br/>Environment 的網域白名單"]
    PO["portia<br/>Environment 的套件白名單"]
    EGO["egress-oberon<br/>只有 GitLab host"]
    EGG["egress-github<br/>只有 github.com"]
  end
  subgraph EXT["外部"]
    WEB["api.anthropic.com<br/>白名單網站"]
    REG["npm、NuGet、PyPI"]
    GL["GitLab"]
    GH["github.com"]
  end
  AUD["audit (Prospero)"]

  AG --> EG --> WEB
  AG --> PO --> REG
  OB --> EGO --> GL
  OBG --> EGG --> GH
  EG -- "access log" --> AUD
  EGO -- "access log" --> AUD
  EGG -- "access log" --> AUD
```

各 network 的成員見[網路](#網路)。

### 控制通道

core 不開網路 port 給容器。它以 `exec -i` 連進衛星，衛星收到的請求都由 core 再驗證。

```mermaid
flowchart LR
  BR["瀏覽器"]
  CORE["core daemon"]
  subgraph C["容器"]
    MIR["miranda<br/>agent 的 MCP、hook"]
    OB["oberon<br/>GitLab"]
    TI["titania<br/>WebUI，無網路"]
    OBG["oberon-github<br/>一次性"]
  end
  AG["agent 容器"]

  AG -- "HTTP" --> MIR
  CORE -- "exec -i" --> MIR
  CORE -- "exec -i" --> OB
  BR -- "HTTPS：loopback" --> CORE
  CORE -- "exec -i：轉送連線" --> TI
  CORE -- "compose run" --> OBG
```

### 資料

主機上的資料只以掛載交給容器。agent 只能寫 workspace 與自己的 home，設定唯讀，秘密不掛給它。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    DATA[("~/.uran<br/>設定、秘密、agent home")]
    WS[("workspace<br/>每個 agent 一個資料夾")]
    MRR[("~/.uran/mirrors<br/>GitLab 的 bare mirror")]
  end
  AG["agent 容器"]
  OB["oberon"]
  subgraph AUDIT["稽核"]
    VOL[("稽核 volume")]
    REP["audit-report<br/>無網路、唯讀"]
  end

  DATA -. "home 可寫；Claude 設定唯讀" .-> AG
  WS -. "/workspace 可寫" .-> AG
  MRR -. "/mirrors 唯讀" .-> AG
  OB -. "寫入 repo" .-> WS
  OB -. "fetch" .-> MRR
  VOL -. "唯讀" .-> REP
```

可寫與唯讀的完整清單見 [security.md](security.md#信任邊界) 的「資料目錄」。

## 元件

| 元件 | 目錄 | 角色 |
|---|---|---|
| uran CLI | [`core/`](../core) | 建置、啟動與停止整個系統 |
| | | 只在主機執行，不放進任何 image |
| core daemon | [`core/`](../core)：`uran daemon` | 管控 Task List、驗證 agent 的請求、稽核 |
| | | 執行 Auto 的 headless agent，停止閒置的 Environment 容器 |
| miranda | [`moons/miranda`](../moons/miranda) | 以 MCP over HTTP 提供 Task List 給 agent |
| | | 接收 hook 的用量回報，轉給 core |
| titania | [`moons/titania`](../moons/titania) | 選用的 WebUI，資料與操作都經 core，見 [WebUI](web/README.md) |
| oberon | [`moons/oberon`](../moons/oberon) | 選用的 GitLab connector，唯一持有 bot token 的元件 |
| | | 輪詢 bot 的 To-Do 寫入 Task List，clone MR／Issue 並發留言 |
| oberon-github | [`moons/oberon`](../moons/oberon)：`oberon github-fetch` | `uran claude add github:…` 時的一次性容器，不持有 token |
| agent image、compose、設定 | [`runtime/`](../runtime) | 內嵌在 binary，寫到 `~/.uran/build` |
| egress | [`moons/ariel`](../moons/ariel) | 網域白名單 (Squid)，access log 送稽核 |
| portia | [`moons/portia`](../moons/portia) | npm、NuGet、PyPI 套件白名單與稽核 |
| telemetry、audit、audit-report | [`moons/prospero`](../moons/prospero) | 稽核接收、保存 90 天、報表 |

## 名詞

| 名詞 | 意思 |
|---|---|
| Agent | 有名稱的 Claude Code 工作者，有自己的資料夾 `/workspace/<名稱>`、Tool 權限與 Auto 規則 |
| Environment | 一個 agent 容器與它的網域、套件白名單 |
| | 多個 Agent 可以共用，預設是 `default` |
| Session | `uran agent` 或 Auto 的一次執行 |
| Task List | 交給 agent 的任務，存在主機的 core |
| Auto | 一段時間內由 core daemon 以 Agent 的名義處理任務，無人看管 |
| 核准 | agent 的高風險操作停下，等使用者放行 |
| workspace | 主機上掛給 agent 的工作區，預設 `~/uran-workspace` |
| 衛星 | `moons/` 下的周邊服務 |

## 安裝與資料

| 項目 | 設計 |
|---|---|
| 安裝 | 只有 binary，安全基準以 binary 為準 |
| | compose、預設設定、agent Containerfile、衛星原始碼都內嵌，執行時寫到 `~/.uran/build` |
| 衛星 | 原始碼以白名單內嵌，在本機容器內編譯 |
| | `FROM`、`--from=` 要以 digest 鎖定 |
| 啟動 | `uran start` 建置缺少或過期的 image，再啟動所有容器，`uran agent` 時也自動做 |
| | 任一步驟失敗就中止 |
| compose | 在 `~/.uran/build` 執行，所有變數由 CLI 設定 |
| | 不讀 `.env` 或 override 檔 |
| 資料目錄 | `~/.uran` 權限 0700，內容見 [configuration.md](configuration.md#資料目錄) |
| | 設定、秘密、狀態等信任資料，與 agent 可寫的 `agent/home` 分開 |
| `mirrors/` | 權限 0700，不可是 symlink |
| | 只有 oberon 寫入，agent 唯讀，主機從不在其中執行 git |
| `agent/home` 內建目錄 | 每一層都不可是 symlink，實際位置要在 `agent/home` 內 |
| | 遇到競態時拒絕 |
| workspace 檢查 | 設定時與每次 `uran start`、`uran agent` 前都檢查，設定方式見 [configuration.md](configuration.md#workspace) |
| | 要是絕對路徑，每一層都不是 symlink |
| | 擁有者是目前使用者 |
| | 與 `~/.uran` 互不包含 |
| | 不可是系統目錄、`$HOME` 本身或其上層 |
| | 不可是 `$HOME` 底下的隱藏目錄或 `~/Library` |
| | 上層不存在時拒絕，只建最後一層 |
| Claude 設定 | managed 層 `/etc/claude-code/` 由 uran 決定 |
| | 使用者層級與 plugin 來自 `~/.uran/claude/`，唯讀掛給 agent，見[層級](configuration.md#claude-設定的層級) |
| `~/.claude` | 獨立的掛載點，來源是 `~/.uran/agent/claude`，agent 換不掉來源 |
| | 建立容器後以 root 讀 mountinfo 驗證掛載 |
| | 不符時移除容器，fail closed |
| 實例 | 一個容器引擎只服務一個資料目錄，以 `io.uran.home` 標籤區分 |

## agent 容器

```
Agent (名稱、資料夾 /workspace/<名稱>、Auto 規則、Tool 權限)
  └─ 屬於一個 Environment ── 一個容器：default 為 uran-agent，其他為 uran-agent-<名稱>
       └─ Session：uran agent 或 Auto 的一次執行
```

| 項目 | 設計 |
|---|---|
| 容器 | 每個 Environment 一個，各有固定 IP，見[網路](#網路) |
| | `default` 的容器 `uran-agent` 由 `uran start` 啟動 |
| | 其他 Environment 沿用 `default` 的設定，只換容器名稱、固定 IP 與 Claude 設定 |
| | 設定見 [configuration.md](configuration.md#agent-與-environment) |
| 生命週期 | `uran agent`、Auto 使用前啟動 |
| | `lifecycle = idle`：沒有 session 超過 `idle_minutes` 後由 daemon 停止 |
| | 有永久轉送或 WebUI 暫時轉送的 Environment 不算閒置 |
| | `lifecycle = always`：由 `uran start` 啟動 |
| session | `uran agent <名稱>` 在 Agent 所屬 Environment 的容器開 claude |
| | WebUI [對話](web/chats.md)的每一回合也是一個 session，由 core daemon 啟動 |
| | 工作目錄是 `/workspace/<名稱>` |
| | 帶入 Agent 的 Tool 權限、LSP 與使用者加入的 plugin，Auto 也一樣 |
| | plugin 名稱只接受英數與 `._-` |
| 規則 | `runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory，managed-settings 也唯讀 |
| | 各層的規則見[層級](configuration.md#claude-設定的層級) |
| | 主機上改了 managed 設定，執行中的容器立即看得到 |
| | 「讓 Agent 修改」生效中的 Environment，改用允許編輯 `~/.claude/CLAUDE.md` 的版本 |
| 重建 | image、內嵌設定、managed-settings、token、路徑、其他 compose 變數改變時重建 |
| | 使用者層級的 Claude 設定改變時也重建 |
| | 掛載配置不符，或容器內的 managed 設定與主機不同時也重建 |
| | 每個 Environment 的容器各自判斷 |
| | 仍有該 Environment 的 session 時只警告 |
| | 但掛載配置或 managed 設定不符時，拒絕開新 session，並寫主機稽核 `agent_container_mismatch` |
| Claude Code、Playwright 版本 | 不鎖定，建置時經 npm registry 安裝 `latest`，見 [cli.md](cli.md#uran-start---rebuild-與-claude-code-版本) |
| | 版本字串只接受完整的 `latest` 或 x.y.z |
| 建置時的安裝腳本 | `npm install --ignore-scripts`：套件的 lifecycle script 不在建置時以 root 執行 |
| | Claude Code 的原生 binary 由 uran 的建置腳本複製到定位 |
| | 只複製對應平台、版本相符、不是 symlink 的 binary |
| | Chromium 由 `playwright install` 從 `cdn.playwright.dev` 下載，備援 `playwright.download.prss.microsoft.com` |
| | 只在建置時連線 |
| 額外 Ubuntu 套件 | `agent.apt_packages` 在建置時從 Ubuntu 官方套件庫安裝 |
| | 不經 egress，來源與簽章驗證不變 |
| | 規則與風險見 [configuration.md](configuration.md#agentapt_packages) |
| 程式分析工具 | LSP 依 `agent.lsp` 安裝，ast-grep 與 `uran-sinks` 一律安裝，見 [code-analysis.md](code-analysis.md) |
| | 建置時從 `registry.npmjs.org` 下載 TypeScript、pyright、ast-grep |
| | 有 `csharp` 時另從 `api.nuget.org` 下載 roslyn-language-server |
| | 版本與 SHA-256 固定，不符就建置失敗，不受 npm 冷卻期影響 |
| Claude Code 對外流量 | 使用統計、錯誤回報、自動更新預設關閉 |
| | `agent.telemetry` 只開啟使用統計，egress 白名單不變，見 [configuration.md](configuration.md#agent-容器) |
| 套件 proxy 的 HTTPS | agent 經 `https://portia:8443` 安裝套件，因為 NuGet 要求 HTTPS |
| | 憑證由 uran 產生，CA 有名稱限制，只能簽 `portia` |
| | CA 私鑰只在 `~/.uran/tls` |
| | Portia 只拿到自己的憑證與私鑰 |
| | agent 只拿到 CA 的公開憑證 `/etc/uran/ca` |
| | 沒有 `PIP_TRUSTED_HOST` 等不驗證憑證的例外 |
| npm 冷卻期 | Claude Code、Playwright、其 npm 相依與 Chromium 只裝發佈夠久的版本 |
| | 天數是 `agent.npm_min_age_days`，預設 3 天 |
| | 用來避開剛發佈、尚未被發現的惡意版本 |
| | 安全修補也延後同樣天數 |
| | 縮短要加 `--yes` |
| | Portia 不做冷卻期：agent 執行期安裝的套件只受名稱白名單限制 |

## Task List

```
uran task add (使用者) ──▶ core (~/.uran/state/tasks.db)
GitLab To-Do ◀─輪詢─ oberon ◀─exec -i─ core daemon (寫入 Task List)
uran approval approve (使用者) ──▶ core (approvals)
agent ─MCP、hook─▶ miranda ◀─exec -i─ core daemon
core daemon (Auto、WebUI 的對話) ─exec─▶ Environment 的容器：claude -p
```

| 項目 | 設計 |
|---|---|
| 資料 | `~/.uran/state/tasks.db`：SQLite，權限 0600 |
| | 每次狀態轉換寫入 `events` 與主機稽核 |
| 其他表 | 見下表，都以 agent 名稱限定 |
| | agent 名稱是 miranda 帶入的 `X-Uran-Agent`，agent 不能指定別的 agent |

| 表 | 內容 | 規則 |
|---|---|---|
| `repos` | agent 資料夾內的 repo 與專案 | 屬於 agent，不隨任務結束刪除 |
| | 由 `checkout`、`clone`、`link_repo` 登記 | 同一個 agent 與路徑只有一筆，路徑不分大小寫 |
| | | 登記到別的專案時拒絕 |
| | | 每個 agent 上限 500 筆，超過時拒絕新的 |
| | | 使用者以 `uran repo list`、`uran repo remove` 管理，remove 只刪登記、不刪檔案 |
| | | `push` 只能推登記的 repo，推到登記的專案 |
| `todos` | agent 自己的待辦：`open`、`doing`、`done` | 只能改、刪自己的 |
| | 可連到任務 | 每個 agent 未完成的上限 200 筆 |
| | | done 的只保留最近更新的 200 筆，其餘在新增時刪除 |
| | | 單行，1..=500 字元，清除控制、bidi、零寬字元 |
| `guidance` | supervisor 給被監督 Agent 的建議 | 見 [Supervisor](#supervisor) |
| `checklists`、`checklist_items` | agent 的 review checklist | 只能看、改自己的 |
| | `checklist` 的 `gen` 由 diff (含還沒 `git add` 的新檔案) 產生，一個 hunk 一項 | core 在 agent 的容器內以 agent 身分執行 `git diff`，不在主機上執行 |
| | | 關閉 fsmonitor、hooks、external diff、textconv |
| | | repo 的 clean filter 仍會執行，所以請求要來自 agent 所屬 Environment 的容器 |
| | | core 比對來源 IP 與 Environment 的固定 IP，不符或沒有來源 IP 時拒絕 |
| | | 每份 2000 項、每項 16 個 tag |
| | | 每個 agent 50 份、保留 30 天 |
| `auto_runs` | Auto 的每一次執行：Agent、任務、session、[對話](web/chats.md)、開始、結束、結果 | daemon 寫入 |
| | | daemon 重啟時，上一個 daemon 未結束的執行標為結束；任務仍是那個 Agent claim 中的送回佇列 (「立即開始」的標為 failed)，事件記 `requeue (auto: the core daemon restarted during the run)` |
| | | 已因重啟送回過一次的任務不再送回，標為 failed |
| | | 對話被清理刪除時清除它的對話 |
| | | 在開始任何新的執行之前處理；容器內留下的回合以 `pkill -f` 比對回合的提示開頭 (`-p [uran chat <16 hex 的 session>`) 停止，agent 自己的指令不受影響 |
| | | 任務被取消、轉移或交給別人時，daemon 在下一輪停止它的 session |
| Agent 改名 | repo 登記、todo、checklist、guidance、提問、用量、Auto 紀錄、指定給它的未結束任務跟著改名 | 已結束任務的 `claimed_by` 與稽核維持舊名 |
| `usage` | hook 回報的用量，見[用量回報](#用量回報-hook) | 每個 agent 每分鐘 600 筆，超過的丟棄 |
| | | 保留 30 天 |
| `questions` | agent 以 `ask_human` 提問與使用者的回答 | 只有 claim 中的 agent 能問 |
| | | 提問後任務回到 `queued`、保留為 `held`、指定給它 |
| | | 回答只能一次，任務仍保留中才可回答 |
| | | 回答後放行，`claim_task` 帶回問答 |
| | | 問題與回答 1..=4000 字元，清除控制、bidi、零寬字元 |
| `tasks.assignee` | 指定的 Agent | 只有它能 claim，Auto 也只交給它 |
| | 來自 `uran task add --agent`、`--mr`、`--issue`、WebUI、`ask_human` | 其他 agent 的 `list_tasks` 不列出 |

| 項目 | 設計 |
|---|---|
| 狀態 | `queued` → `claimed`：agent claim |
| | `claimed` → `done`／`failed`：同一個 agent |
| | `queued`、`claimed` → `cancelled`：使用者 |
| | `failed`、`cancelled` → `queued`：使用者的 `requeue` |
| | `claimed` → `queued` 並指定給對方：轉移 (`transfer_task`、WebUI)，由對方的 session 或 Auto 接手 |
| | 同時 claim 只有一個成功 |
| claim | 指定給自己，或符合自己的 Auto 規則時直接 claim |
| | `list_tasks` 只列這些等待中的任務，加上自己 claim 中的全部；等待中的最多 100 筆 |
| | 帶核准的 claim 與消耗核准在同一個交易內，任一個失敗時兩個都不生效 |
| | 其他的要使用者核准 `claim`，核准綁定任務與 agent |
| | `request_related_mrs`、`transfer_task` 依同樣的規則決定是否需要核准 |
| MCP | `/etc/claude-code/managed-mcp.json` 唯讀掛載，裡面只有 miranda |
| | agent 不能修改或新增 MCP server |
| | tools 見 [miranda 協定](../moons/miranda/docs/protocol.md) |
| 驗證 | core 把 miranda 送來的每個請求都當作不可信 |
| | 檢查嚴格 schema、大小上限、agent 名稱與 session id 格式 |
| | session id 只用於列出 session 與用量統計 |
| | 每個請求都重讀 Agent、Environment 設定與執行中的 session |
| 外部任務 | oberon 送來 MR review、Issue 回覆時，core 再檢查一次範圍：專案 id、路徑、群組 |
| | `gitlab.exclude` 的專案與群組優先排除 |
| | 觸發者與建立者要在這一類的信任名單，規則見 [GitLab](gitlab/README.md) |
| | 清除控制字元並截斷標題，以 To-Do id 去重 |
| | 建立者不受信任時要開 `allow_untrusted_creators`，任務標示 `untrusted` |
| | bot 觸發的任務鏈超過 3 層時保留，等待核准 |
| | `gitlab.approval` 設為 `auto` 的關卡不建立核准，直接執行並寫進 events |
| | 這類關卡是改 CI 的 push 與 approve |
| GitLab tools | 只能用在自己 claim 中的 GitLab 任務 |
| | 例外：`read_mr`、`read_issue`、`search_code` 與清單 (`gitlab_list`) 讀範圍內的內容不需要任務 |
| | 例外：`comment_on` 對範圍內任一 MR、Issue 留言，依 `gitlab.comment_any`，預設每則核准 |
| | 每個呼叫的結果寫一筆主機稽核 `gitlab`，見[欄位](configuration.md#稽核) |
| | 留言、MR 描述先比對已知秘密與 key 形狀，命中就拒絕 |
| | 已知秘密是 `uran secret` 的秘密，與私有套件 registry 的憑證 `registry-<名稱>` |
| | basic 憑證另比對密碼本身 |
| | push 逐 commit 掃描差異與訊息，不只最終差異，見 [oberon](../moons/oberon/docs/architecture.md) |
| | 有設定的秘密讀不到時，留言、push、開 MR 一律拒絕 |
| | 比對後由 core 清洗 quick actions、圖片與 HTML、mention，上限 64 KB，保留 `suggestion` 區塊 |
| | mention 只保留白名單使用者，名稱連同 `/` 判斷 (`@user/sub` 是子群組)；行內程式碼原樣保留，配對可能與 GitLab 不同時 (反斜線跳脫的反引號、未配對的反引號、`$`、`[[`、連結語法、跨行、表格) 照一般文字清洗 |
| | 程式碼區塊只有確定在最上層的圍欄內保留原文：清單、引用 (含 `>>>`)、footnote 定義 (任何 label) 或 description list 出現後的圍欄 (含沒有縮排的)、tab 縮排的不追蹤，每個圍欄字元前加 `\` 跳脫，之後的行照一般文字清洗；圍欄前的 footnote label 不只英數、`_`、`-` 時，前綴也照一般文字清洗 |
| | `push` 的分支要符合 `branch_prefix` 或 `extra_branch_prefixes` 任一個，或是別人開的 MR 的來源分支 |
| | 推到別人 MR 的來源分支時，每次都要核准 |
| | `create_mr` 只能用這個任務 push 過的分支 |
| | `gitlab.mr.comment_draft` 開啟時，MR 的留言存成 bot 的 draft note，使用者在 WebUI 送出或刪除 |
| | WebUI 的 draft note 操作只用任務的 MR，oberon 以 GitLab 上的清單確認 draft id |
| | 送出只逐則送出使用者看過的 id；`reviewed` 這時也只送出自己那一則，不用 `bulk_publish` |
| 事前審查的回覆 | `propose_reply`：內容與 SHA-256 存在核准 (`reply`)，agent 不能自己發出 |
| | 使用者在 WebUI 預覽、可編輯後核准，發出的內容與 SHA-256 與核准在同一個 UPDATE 寫入 |
| | daemon 取用核准 (同時只有一次)、比對 SHA-256，經清洗與前後綴由 oberon 發出 |
| | 確定沒送到 oberon (未連線) 時放回，每 30 秒重試 |
| | 不能發出、被拒絕或結果不明 (逾時、GitLab 可能已套用) 的改為 `denied`，事件記原因，不重複貼出 |
| 核准 | 使用者以 `uran approval approve` 核准，動作一覽見 [cli.md](cli.md#核准) |
| | 需要核准的 push：改 CI 設定、force push、別人 MR 的來源分支 |
| | 空專案的第一次 push、超過 50 個 commit 或 50 MB 的 push 也要核准 |
| | 需要核准的 MR 動作：approve／unapprove、相關 MR |
| | 需要核准的任務動作：接手不符合規則的任務 `claim`、轉移 `transfer` |
| | 其他：範圍外的 MR `read mr`、套件 `package`、永久轉送 `forward` |
| | Auto 處理不受信任的任務 `auto untrusted`、任務外的留言 `comment`、事前審查的回覆 `reply` |
| | core 自己建立的：大 MR `review large MR`、超過 3 層的任務鏈 `continue agent chain` |
| | `package`、`forward`、`transfer` 在核准時直接套用 |
| | `read mr`：`gitlab.exclude` 的專案不建立核准 |
| | 核准綁定請求內容的 hash、agent 與任務，push 綁定 commit SHA |
| | 核准只能用一次 |
| | 等待中的請求 24 小時未處理即過期；核准後的有效期從核准時重新起算 24 小時 |
| | 已核准的大 MR 確認、提問 (`ask`) 與不受信任任務的無人值守執行 (`auto untrusted`) 不過期 |
| | 任務取消時，它等待中與已核准未使用的核准失效 |
| | Agent 刪除或改名時，它的與轉移給它的核准失效，名稱不分大小寫 |
| | 失效後不能核准、不能使用，同名重建的 Agent 也不能用 |
| | 已結束的核准保留 30 天，任務仍在進行中的保留 |
| | 例外：`read mr` 的核准在同一個任務內可重複使用 |
| | 相關 MR 的核准在每個 MR 都成功後才用掉，重試時只處理失敗的 |
| | 大 MR、任務鏈的處理只看自己的核准，不放行等待回答的任務 |
| | 狀態轉換與使用都寫入稽核 |
| | CI push 的摘要上限 2000 字元，列出改動的 CI 設定與 commit 數 |
| Auto | 每個 Agent 各自開關，分派與執行方式見 [cli.md](cli.md#uran-auto) |
| | daemon 每 10 秒重讀設定並挑任務 |
| | 之後 agent 與一般 session 相同：經 miranda、同樣的驗證與核准關卡 |
| | agent 沒完成就結束、逾時、`uran auto stop` 時，任務標為 failed |
| | daemon 重啟時送回佇列一次，再次因重啟中斷時標為 failed；「立即開始」的不送回，標為 failed |
| | `permission_mode` 為 `plan` 的 Agent 不交給它 (只能提出計畫，任務做不完) |
| | WebUI 的等待原因與分派時跳過的情況一致：保留中、沒有規則符合、Auto 沒開、`plan`、oberon 沒連線 (GitLab 任務)、Environment 被誘餌檔鎖住、不受信任等待核准、忙碌 |
| | daemon 不在時，由容器內的 `timeout` 保證停止 |
| daemon | `uran start` 在背景啟動，`uran stop`、`uran down` 停止 |
| | log 在 `state/daemon.log`，見 [cli.md](cli.md#uran-logs) |
| | 每分鐘停止閒置的 Environment 容器 |
| | GitLab 設定、秘密、workspace 位置、WebUI 設定、agent 容器的 compose 變數 (`agent.memory`、`cpus`、`git_user_*`、`apt_packages`、`lsp`、`npm_min_age_days`)、`db.enabled`、uran binary 改變時，`uran start`、`uran agent` 重啟 daemon |
| | 重啟前，存檔的 GitLab 收緊已立即生效，見 [GitLab 設定](gitlab/configuration.md) |
| | 全域鎖 `state/uran.lock` 與 `state/daemon.pid` 是檔案鎖：持有的程序結束 (含當機、重開機) 時自動釋放 |
| | session 紀錄 `state/sessions/<pid>`：pid 存在且在紀錄寫入前就已啟動才算執行中 (殘留紀錄的 pid 被重用時不算) |
| | 只有 binary 改變而 Auto 的 session 仍在執行時不重啟，改為警告 |
| | 寫進 log 的衛星 stderr 與錯誤訊息，先清除控制字元與 bidi |
| | 回給 agent 的錯誤含資料目錄、`$HOME` 或 workspace 的路徑時，只回通用訊息，細節只在 log |

### Claude 訂閱的觸發者限制

以個人的 Claude 訂閱 (OAuth) 執行他人的請求，可能違反 Anthropic 條款 ([說明](https://code.claude.com/docs/en/legal-and-compliance))。判斷只在 core (`core/src/terms.rs`)，CLI、WebUI 的警告與下面的阻擋共用同一個結果；每次重讀 `settings.toml` 與 Secret，daemon 不必重啟。

| 項目 | 規則 |
|---|---|
| 認證 | Secret `anthropic-api-key` 有值 (非空白)：API key；其他 (`claude-oauth-token`、容器內 `/login`、讀不到)：OAuth |
| 可觸發的人 | 開啟的類型 (`allow.review_mr`、`allow.process_issue`) 實際使用的名單 (`gitlab.mr.trusted_users`、`gitlab.issue.trusted_users`，沒設定時用 `gitlab.trusted_users`) 的聯集，去掉 `bot_username` |
| | 只有 ASCII 大小寫不同的算同一人；其他字元 (含外觀相近的) 算不同的人 |
| | `settings.toml` 讀不到：視為停止 (fail closed) |

| 情況 | 新任務與併入 (oberon、相關 MR、`uran task add --mr\|--issue`、WebUI) | claim (`claim_task`、相關 MR 接手排隊中的)、轉移 | claim 之後帶任務 id 的操作 | Auto |
|---|---|---|---|---|
| OAuth，0 或 1 人 | 照常；觸發者要在現在的名單 | 觸發者要在現在的名單 | 照常 | 同 claim；不在名單的任務取消並記下原因 |
| OAuth，2 人以上 | 拒絕 | 拒絕 | 照常 (不中斷) | 不啟動 (排隊等待) |
| API key，2 人以上 | 照常 | claim 只有這個 agent 執行中的 Auto session 可以；轉移 (`transfer_task`、WebUI) 拒絕 | 只有 Auto session (同一個 agent 的互動 session 也不行；完成任務除外) | 容器內 `ANTHROPIC_API_KEY` 有值才啟動 |

- 只限 GitLab 的 MR、Issue 任務；一般任務與 agent `clone` 的 repo 任務不受影響；執行中的任務不中斷。
- 觸發者：`ext.author`。主機上 `uran task add` 與 WebUI 建立的沒有觸發者，視為本人。
- 核准、`--yes`、`gitlab.approval = auto` 都不能繞過：判斷在核准之前。
- 容器的 API key：以容器內的 root 執行 `test -n "$ANTHROPIC_API_KEY"`，值不離開容器；容器在 key 設定前建立 (session 未結束而沿用) 時不執行；結果保留 30 秒。
- Auto 的 session：請求的 session id 要是 session 紀錄 (主機寫入) 中這個 agent 的 `auto` session，且同一個 Environment 沒有互動 session。session id 與 agent 名稱是容器內的 client 帶的 header，同一個容器的程序讀得到，所以以容器為邊界；有互動 session 時 Auto 也不啟動 GitLab 任務。互動 session 只指 `uran agent`；WebUI 對話的回合 (uran 以 `claude -p` 啟動，與 Auto 相同的容器環境) 本身不算 Auto，但不影響同一個 Environment 的 Auto。

| 警告 | 條件 | 顏色 | 位置 |
|---|---|---|---|
| A | OAuth，2 人以上 | 紅，不可略過 | WebUI 鈴鐺、設定的信任的使用者 (含 MR、Issue) 下方、Auto 頁；CLI `uran start`、`status`、`auto start` |
| B | 變更後會成為 A (加人、移除 API key、MR 或 Issue 名單換人或清空) | 黃，只警告 | WebUI 儲存前的確認；`uran config set\|unset`、`uran secret unset anthropic-api-key` |
| C | OAuth，1 人 | 灰，說明 | 設定的信任的使用者下方 |
| D | API key，2 人以上，執行中的容器沒有 key | 紅，不可略過 | 同 A |

- 文字的人數與名單不含 bot，帳號以純文字顯示；不含 token 或 key 的內容。
- 條件解除後警告自動消失；WebUI 不自行連線，條款說明只是連結。

### 用量回報 (hook)

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/report ─POST /hook─▶ miranda ─▶ core ─▶ tasks.db usage ─▶ WebUI 的 Agent 面板
```

| 項目 | 設計 |
|---|---|
| hook | managed-settings 的 `PostToolUse`、`PostToolUseFailure`、`Stop`、`SubagentStop` 執行 `sh /opt/uran/hooks/report` |
| | 腳本唯讀掛載，timeout 5 秒 |
| 回報 | tool 的使用，`Skill` tool 另帶 skill 名稱 |
| | 每回合的 token 與最後的 model |
| | 不送 tool 參數、prompt 或回應內容 |
| 送出 | 背景送到 miranda，3 秒逾時，不影響 Claude Code |
| 檢查 | miranda 與 core 各以嚴格 schema 檢查一次，見 [miranda 協定](../moons/miranda/docs/protocol.md#hook-agent--miranda) |
| 用途 | 只用於統計 |
| | agent 在同一個容器可偽造或不送，不作為任何決定的依據 |

### 稽核的 hook

組織的 OTel 變數蓋掉 uran 的時候，設 `agent.audit_source = "hook"` 取代 OTel 的稽核來源。

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/audit ─POST /v1/logs─▶ telemetry (Prospero) ─▶ 稽核
```

| 項目 | 設計 |
|---|---|
| hook | managed-settings 與 `--settings` 備援的 tool、prompt、拒絕、session 結束等 hook |
| | 這時 managed-settings 不設 OTel 的變數 |
| 紀錄 | 與 Claude Code OTel 相同的 OTLP log：`tool_result`、`user_prompt`、`tool_decision` |
| | resource 帶 `uran.audit=hook` 與 Agent 名稱 `uran.project` |
| | Prospero 的遮蔽、保存與報表不變 |
| 欄位 | Bash 只送 `command`，Task、Agent 只送 `description`、`subagent_type` |
| | 其他 tool 的參數與 prompt 截斷到 8192 字元 |
| | 不送 tool 的回應與錯誤內容 |
| 拒絕 | `source=auto_mode`：auto mode 拒絕 |
| | `source=config`：deny 規則或沒人能核准 |
| | `source=user_reject`：使用者拒絕 |
| | 判斷不出時為 `unknown` |
| 限制 | 使用者拒絕的紀錄延後到下一個 prompt 或 session 結束 |
| | session 沒有正常結束時漏記 |
| | 與 OTel 一樣由容器內送出，agent 可偽造或不送 |

### 誘餌檔

```
daemon ─exec -u 0─▶ agent 容器的 watcher：建立誘餌、監看
                     └─ 被碰到 ─▶ daemon：稽核 decoy、停止整個 Environment、鎖住
```

| 項目 | 設計 |
|---|---|
| 開關 | [`agent.decoys`](configuration.md#agent-容器)，預設開啟 |
| 位置 | 依 [`agent.decoy_locations`](configuration.md#agent-容器)，預設三組都放 |
| | `system`：`/opt/backup`、`/srv/deploy`、`/var/backups` 下 10 個像秘密的檔案 |
| | 例如 `.env`、SSH 私鑰、`.aws/credentials`、kubeconfig、`.pgpass`、`.npmrc`、`.netrc` |
| | `home`：agent home 的 `~/.ssh/id_ed25519`、`~/.ssh/id_rsa` |
| | `root`：`/root/.ssh/id_ed25519`、`/root/.aws/credentials`、`/root/.docker/config.json` |
| | `/root` 是 0700，只有提權後才讀得到 |
| | 都不在 workspace 或 repo |
| | 內容是亂數，不是真的憑證 |
| 權限 | root 擁有、0644：agent 讀得到，`system`、`root` 的改不了、刪不了 |
| `home` 的限制 | agent home 是所有 Environment 共用的主機目錄 |
| | 碰到時每個監看中的 Environment 都會停止與鎖住 |
| | 只放 agent 的工具不會自動讀的檔案 |
| | 已存在的檔案不是 root 擁有、單一連結的一般檔案時略過，記稽核 `decoy` 的 `skipped` |
| | agent 可以刪除或搬走 `home` 的誘餌，刪除會觸發 |
| | 這是偵測，不是存取控制 |
| watcher | 每個執行中的 agent 容器一個，以 root 執行，agent 停不掉 |
| | 監看開啟、讀取、修改、屬性、刪除、搬移 |
| | 位置改變時 daemon 在 20 秒內重啟 watcher |
| 觸發 | 任何程式碰到誘餌就觸發，不分是哪個 agent |
| | 稽核 `decoy`：Environment、路徑、事件 |
| | 立即停止整個 Environment 的容器，其中所有 session 與 Auto 一起結束 |
| | 鎖住：`uran agent`、Auto、`uran start`、WebUI 都不啟動這個 Environment，直到 `uran decoy ack` 或 WebUI 確認 |
| | 鎖檔讀不到時一律拒絕啟動 |
| 失效 | watcher 啟動或建立誘餌失敗：稽核 `decoy` 的 `watch_failed` 並記 log，不停止 agent |
| | 之後重試，間隔上限 2 分鐘 |

### 訂閱配額

```
claude (互動) ─statusLine─▶ sh /opt/uran/hooks/statusline ─POST /hook/quota─▶ miranda ─▶ core ─┐
claude -p (對話、Auto) ─stream-json 的 rate_limit_event─▶ core (讀取回合輸出) ───────────────────┴▶ state/quota.json ─▶ WebUI 總覽的頂端列
```

| 項目 | 設計 |
|---|---|
| 來源 | Claude Code 交給 statusLine 的 5 小時與每週的使用百分比與重置時間 |
| | 只有 Pro、Max 等訂閱，且 session 收到第一個回應之後才有 |
| | headless (`-p`) 不執行 statusLine：對話與 Auto 的回合改讀 stream-json 的 `rate_limit_event` (`unifiedWindows` 的 `utilization` 0..=1 換算成百分比) |
| statusLine | managed-settings 固定為 `sh /opt/uran/hooks/statusline` |
| | 狀態列的輸出依序採用使用者設定的 `statusLine` 指令、`~/.claude/hooks/statusline.sh` |
| | 都沒有時印出模型與配額 |
| 檢查 | 百分比 0..=100 |
| | 重置時間不早於 1 小時前 |
| | 5 小時配額不晚於 6 小時後，每週配額不晚於 8 天後 |
| 用途 | 只用於顯示，agent 可偽造或不送 |

### 系統用量取樣

WebUI 總覽的系統趨勢。`web.enabled` 開啟時 daemon 每分鐘取樣一次。

| 項目 | 設計 |
|---|---|
| 內容 | 整台的 CPU、RAM、Swap，與資料目錄所在磁碟的使用率 |
| | CPU、RAM 讀不到整台時用容器的合計 |
| 儲存 | `state/trend/` 一天一檔，保留 8 天 |
| 磁碟 | 主機上執行 `df`，不含容器引擎 VM 內的磁碟 |
| | workspace 在另一個磁碟時另外顯示，不取樣 |
| Agent 的用量 | 依程序歸屬 Agent |
| 容器的 swap | 各 Environment 容器讀自己的 cgroup，讀不到時為不明 |

### Repo 的狀態與大小

WebUI 總覽的 Repo。repo 的設定會讓 git 執行程式，所以 core 不執行 git，只在主機上讀 `.git` 的檔案。

| 項目 | 設計 |
|---|---|
| 推送狀態 | 比對分支與 `origin/<分支>`：已推送、與 origin 不同、未推送過 |
| | `push` 成功後 oberon 更新 `origin/<分支>` 與 mirror ([oberon 架構](../moons/oberon/docs/architecture.md#push)) |
| 未推送的 commit 數 | 由 reflog 計算 |
| | 有 merge、reset、rebase、pull，或 origin 比較新時算不出來，顯示與 origin 不同 |
| 未提交的變更 | 比對 index 與工作目錄的已追蹤檔案，以及未追蹤的檔案 |
| | 套用 `.git/info/exclude` 與各層的 `.gitignore` |
| | `git add` 後還沒 commit 時，標為「index 可能有未提交的變更」 |
| | `reset --soft` 等讓 index 與 HEAD 不同時看不出來 |
| | 不套用 `.gitattributes` 與 `core.excludesFile`，可能誤判 |
| | split index、`.git` 是檔案的 worktree、reftable 為不明 |
| 上限 | 整次比對 2 秒、`.gitignore` 比對 2,000 萬步 |
| | index 32 MiB、項目 20 萬、比對內容 256 MiB |
| | 超過時為不明，不讓病態的 repo 拖住主機 |
| 更新 | 結果快取 30 秒，大小快取 5 分鐘 |
| 大小 | 一般檔案的合計 |
| 讀取 | 不跟隨 symlink，只讀一般檔案，有大小上限 |
| | 讀取卡住時逾時放棄，不阻塞 |
| | 路徑、分支名稱、commit 的格式不對時為不明 |

### Supervisor

supervisor 是設定了 [`supervises`](configuration.md#agents名稱) 的一般 Agent，只能觀察與給建議。

```
supervisor ─supervise_status─▶ miranda ─▶ core：被監督 Agent 的任務、todo、session、最近 1 小時的 tool 使用
supervisor ─guide─▶ miranda ─▶ core ─▶ tasks.db guidance
被監督 Agent 的 claude ─hook─▶ sh /opt/uran/hooks/guidance ─▶ miranda ─▶ core：取得建議、確認送達
                       ◀─ 「來自 supervisor agent 的建議，不改變權限、規則或任務」
```

| 項目 | 設計 |
|---|---|
| 範圍 | 只能看、只能建議 `supervises` 列出的 Agent |
| | 不能 claim、轉移、完成、停止被監督 Agent 的任務 |
| 層數 | 兩層：被監督的 Agent 不能再監督別人，supervisor 不能被監督 |
| | 一個 Agent 可以有多個 supervisor |
| 送達 | hook 取得建議、交給 claude 後才確認送達 |
| | 使用者送出 prompt 時每次取；tool 呼叫之後每個 session 最多每 30 秒取一次，時間記在 agent home 的 `.cache/uran-hook/` |
| | 沒確認的下一次 hook 再給：可能重複，不會遺失 |
| | 指定 `task_id` 的建議只給處理那個任務的 session (Auto、立即開始的 session 記下任務)，其他 session 取不到也確認不了 |
| | 沒指定的給這個 Agent 先問到的 session |
| | 指定的任務必須是對方 claim 中或指定給對方、還沒結束的 |
| | 對方 claim 中、但沒有 session 記下這個任務 (互動 session、對話 claim 的)：不綁任務，回傳的 `task_id` 為 `null` |
| | supervisor 與被監督 Agent 可在不同 Environment |
| | 只交換狀態與建議的文字，不跨 Environment 執行任何東西 |
| 建議 | 單行，1..=2000 字元，清除控制、bidi、零寬字元 |
| | 每個被監督 Agent 未取走的上限 20 則 (指定的任務已結束的不算)，hook 一次取 5 則 |
| | 7 天後刪除 |
| | 寫稽核 `guidance`：from、to、id、task_id，不含內容 |
| 投遞 | claude 看到的內容標明是另一個 agent 的建議，只在符合任務與規則時採用 |
| 信任 | supervisor 的身分與其他 agent 一樣未認證，見[已知風險](security.md#已知風險) |
| | 狀態中的任務標題、todo 標示為不可信 |

## GitLab connector (oberon)

見 [gitlab/architecture.md](gitlab/architecture.md)。

## GitHub connector (oberon-github)

`uran claude add` 的來源是 GitHub 時才執行：網址、`github:<owner>/<repo>@<commit SHA>` 或 `:<分支或 tag>`、marketplace 的 plugin。指令見 [cli.md](cli.md#uran-claude)。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md#github-fetch)。

```
core ─ compose run --rm oberon-github github-fetch <spec> ─▶ oberon-github ─▶ egress-github ─▶ github.com
                                                                   │ 只寫一般檔案
                                                                   ▼
core ◀─ 讀取、列出內容、使用者確認 ── ~/.uran/github/<隨機>/ (讀完即刪除)
```

| 項目 | 設計 |
|---|---|
| 容器 | 與 oberon 同一個 image，一次性執行，結束即移除 |
| | egress-github 用完由 core 移除 |
| | 不放任何 token，不掛 workspace、mirror、Claude 設定 |
| | 只把 0700 的空輸出目錄 `~/.uran/github/<隨機>/` 掛為 `/out` |
| | 根檔案系統唯讀、`/tmp` 為 tmpfs、cap_drop ALL、非 root |
| 網路 | 只在 internal 的 `github-net`，對外只經 egress-github |
| | egress-github 的白名單固定只有 `github.com` |
| | 與 agent、oberon 的 egress 分開，access log 送稽核 |
| 參數 | spec 不經 shell，core 與 oberon 各檢查一次 |
| | `@<commit SHA>`：只接受完整的 40 位小寫 SHA |
| | `:<分支或 tag>`：先解析成 commit SHA，之後同 `@`，core 確認與記錄解析出的 SHA |
| | 同名時分支優先於 tag |
| 取得 | 只取指定 commit，先檢查全部項目再寫出 |
| | 有 symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突時整個拒絕 |
| | 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、16 層時也整個拒絕 |
| 寫入 Claude 設定 | 之後同本機路徑：core 檢查、列出內容，使用者確認才寫入 `~/.uran/claude/` |
| | 含 hook 或 MCP server 時要完整輸入來源的 `owner/repo` |
| 稽核 | 主機稽核 `claude_github_fetch`：`source`、`ok` |
| | egress-github 的連線記在 Squid access log |

## Claude 設定的 GitLab 來源

`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`、`:<分支或 tag>`、GitLab 的網址與 WebUI 的新增，都由既有的 oberon 連線取得，不另開容器。

```
uran CLI、WebUI ─▶ core daemon ─▶ oberon ─▶ egress-oberon ─▶ GitLab
core ◀─ 檢查、列出內容、使用者確認 ── 暫存目錄 (讀完即刪除)
```

| 項目 | 設計 |
|---|---|
| 條件 | `gitlab.enabled`、`gitlab.allow.clone` |
| | oberon 與 core 各檢查一次範圍，扣除排除的專案與群組 |
| 分支與 tag | 先解析成 commit SHA，規則同 GitHub |
| 取得 | oberon 以 bot token 依 commit SHA 讀取 |
| | 只接受一般檔案，拒絕 symlink、submodule |
| | 上限單檔 256 KiB、1024 個檔案 |
| | core 再檢查路徑與大小 |
| 寫入 Claude 設定 | 同 `github:`：core 檢查、列出內容，確認才寫入 |
| | 含 hook 或 MCP server 時要完整輸入 oberon 回報的專案路徑，不是數字 ID |
| WebUI | 來源只接受網址、`github:`、`gitlab:` 與 marketplace 的 plugin，不能讀主機上的路徑 |
| | 預覽的內容最多保留 4 筆、10 分鐘、只用一次 |
| | 確認時寫入的就是預覽過的內容 |
| 稽核 | `claude_gitlab_fetch`：`source`、`ok` |
| | WebUI 另記 `claude_add_preview`、`claude_update_preview`、`claude_added`、`claude_removed` |

## Claude 設定的網址、分支與 marketplace

使用者貼的網址與 marketplace 的內容都只轉成上面兩種來源，不新增連線的端點。

| 項目 | 設計 |
|---|---|
| 網址 | core 轉成 `github:`、`gitlab:` |
| | 只接受 `https`，不可帶帳密 |
| | host 要與 `github.com`、`www.github.com` 或 `gitlab.url` 的 host 完全相同 |
| | 每段只能有英數與 `._-`，不解碼 `%`，拒絕 `.`、`..` |
| | 查詢字串與 `#` 之後忽略 |
| 固定 | 分支與 tag 在預覽前解析成 commit SHA |
| | 使用者確認、寫入與記錄的都是同一個 SHA 的內容 |
| 追蹤 | `claude-sources.toml` 另記追蹤的分支或 `<plugin>@<marketplace>` |
| | `update` 重新解析，走同樣的預覽與確認 |
| | 解析出的項目不同時拒絕 |
| Marketplace | 最多登錄 32 個 |
| | `.claude-plugin/marketplace.json` 上限 1 MiB、500 個 plugin |
| | plugin 的 `source` 是相對路徑時，留在同一個 repo 與 commit |
| | 其他來源經同樣的網址檢查，不是 GitHub 或範圍內 GitLab 的拒絕 |
| | `npm` 等其他種類不支援 |
| | 名稱、說明與版本是外部文字：遮蔽秘密、限制長度，輸出到終端機時換掉控制字元 |
| 稽核 | `claude_marketplace_add`、`claude_marketplace_remove`，取得內容同 `claude_github_fetch`、`claude_gitlab_fetch` |

## 網路

| network | 成員 | 對外 |
|---|---|---|
| `agents`：`10.231.0.0/24` | agent 容器：每個 Environment 一個，固定 IP `10.231.0.(10 + slot)` | 無，internal |
| | `default` 是 `10.231.0.10` | |
| | 編輯容器、egress、portia、telemetry、miranda | |
| | db，啟用時才有 | |
| | 固定 IP 以外從 `10.231.0.128/25` 動態分配 | |
| `outbound` | egress、portia、egress-oberon、egress-github | 有 |
| | | portia 另連到使用者以 `uran package upstream add` 設定的私有 registry，可在區域網路 |
| `audit` | egress、egress-oberon、egress-github、audit | 無，internal |
| `oberon-net` | oberon、egress-oberon | 無，internal |
| `github-net` | oberon-github、egress-github，只在 `uran claude add github:…` 時 | 無，internal |
| 無：`network_mode: none` | titania | 無 |
| | | 瀏覽器的連線由 core 經 `exec` 轉送 |

### 白名單的套用

網域 (`uran network`、`uran env`、WebUI) 與套件改變時，core 寫入 `~/.uran/build/config` 後立即套用到執行中的服務：

| 服務 | 方式 |
|---|---|
| egress | 重新載入，不重建：已建立的連線不中斷 |
| | 白名單檔在唯讀掛載的目錄 `config/egress/` (全域 `_global.txt`、每個 Environment 一個 `<名稱>.txt`)，以 rename 原子寫入 |
| | 1. 確認容器內 `access.conf` 的 SHA-256 與主機相同 (單檔掛載看不到新檔：不同就直接重建，不等待)，再確認每個白名單檔的 SHA-256 都與主機相同，最多等 6 秒 |
| | 2. 送 SIGHUP 給 Squid (`kill -HUP 1`，以 image 的非 root 使用者執行) |
| | 3. Squid 的 log 出現新的 `Reconfiguring Squid Cache` 與 `Accepting HTTP Socket connections`，再確認一次檔案 |
| | 任一步失敗或逾時就改為重建 egress；重建也失敗時回報錯誤，不回報成功 |
| | `access.conf` 在 Environment 增減時改變，因此 Environment 增減一律重建 |
| | 重新載入前已建立的 CONNECT tunnel 到關閉前不受新白名單影響 |
| portia | 沒有重新載入，重建 |
| | WebUI 一次移除多個套件是一個操作，只重建一次 |

## 安全

信任邊界、憑證的交付與已知風險見 [security.md](security.md)。
