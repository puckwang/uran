# Uran System 架構

Uran System 是給 AI agent 安全執行的環境。核心是 `core/` 的 `uran`，包含主機 CLI 與 core daemon，負責管理容器、管控 Task List。周邊服務放在 `moons/`，以天王星的衛星命名。

## 全貌

```mermaid
flowchart LR
  subgraph EXT["外部"]
    ANT["api.anthropic.com"]
    GH["github.com<br/>使用者加入白名單時"]
    REG["npm／NuGet／PyPI"]
    GL["GitLab<br/>設定的 host"]
  end

  subgraph HOST["uran 主機"]
    CLI["uran CLI<br/>start／down／agent／task／network／package／secret"]
    BR["瀏覽器<br/>https://localhost:1781"]
    CORE["core daemon<br/>Task List、驗證、稽核"]
    DATA[("~/.uran<br/>設定、秘密、agent home")]
    WS[("workspace<br/>預設 ~/uran-workspace<br/>每個 agent 一個資料夾")]

    subgraph ENG["容器引擎：Podman 或 Docker"]
      subgraph ANET["agent-net：internal"]
        AG["uran-agent<br/>多個 session，各是一個 agent"]
        EG["egress<br/>Ariel<br/>白名單預設只有 api.anthropic.com、platform.claude.com"]
        PO["portia<br/>套件白名單，enforce"]
        TEL["telemetry<br/>Prospero<br/>Claude Code OTel"]
        DB[("db，選用<br/>PostgreSQL")]
        MIR["miranda<br/>MCP relay，只負責傳輸"]
      end
      subgraph ONET["oberon-net：internal，選用"]
        OB["oberon<br/>GitLab connector，持有 bot token"]
        EGO["egress-oberon<br/>Ariel<br/>白名單：GitLab host"]
      end
      TI["titania<br/>WebUI，network_mode: none"]
      AUD["audit<br/>Prospero<br/>Squid access log"]
      REP["audit-report<br/>無網路、唯讀"]
      VOL[("稽核 volume<br/>audit-egress／audit-claude／portia-audit")]
    end
  end

  CLI --> ENG
  CLI -. 啟動 .-> CORE
  AG -- "MCP over HTTP" --> MIR
  CORE -- "exec -i，stdio" --> MIR
  CORE -- "exec -i，stdio" --> OB
  BR -- "HTTPS：127.0.0.1／::1" --> CORE
  CORE -- "exec -i：轉送連線、控制通道" --> TI
  OB --> EGO
  EGO --> GL
  EGO -- "access log，TCP" --> AUD
  OB -. "clone 到 agent 資料夾" .-> WS
  AG --> EG
  AG --> PO
  AG --> DB
  AG -- OTLP --> TEL
  EG --> ANT
  EG --> GH
  PO --> REG
  EG -- "access log，TCP" --> AUD
  AUD --> VOL
  TEL --> VOL
  PO --> VOL
  VOL -. 唯讀 .-> REP
  DATA -. "home 掛載" .-> AG
  WS -. "/workspace" .-> AG
```

## 元件

| 元件 | 目錄 | 角色 | 補充 |
|---|---|---|---|
| uran CLI | [`core/`](../core) | 建置、啟動與停止整個系統 | 只在主機執行，不放進任何 image |
| core daemon | [`core/`](../core) | 管控 Task List、驗證 agent 的請求、稽核 | 以 `uran daemon` 執行，也管 auto mode 的 headless agent |
| miranda | [`moons/miranda`](../moons/miranda) | 以 MCP over HTTP 提供 Task List 給 agent | 只負責傳輸，請求轉給 core |
| titania | [`moons/titania`](../moons/titania) | 選用的 WebUI：HTTPS、登入、前端 API 與畫面 | 資料與操作都經 core，見 [web.md](web.md) |
| oberon | [`moons/oberon`](../moons/oberon) | 選用的 GitLab connector | 唯一持有 bot token 的元件 |
| agent image、compose、設定 | [`runtime/`](../runtime) | 內嵌在 binary 的部署內容 | |
| egress | [`moons/ariel`](../moons/ariel) | 網域白名單，用 Squid | |
| portia | [`moons/portia`](../moons/portia) | npm、NuGet、PyPI 套件白名單與稽核 | |
| telemetry、audit、audit-report | [`moons/prospero`](../moons/prospero) | 稽核接收、保存 90 天、報表 | |

- oberon 輪詢 bot 的 To-Do 寫入 Task List、clone MR／Issue 到 agent 的資料夾、發留言。

| 名稱 | 由來 |
|---|---|
| Ariel | 《暴風雨》替 Prospero 傳訊的精靈，所有對外傳遞都經過它 |
| Portia | 《威尼斯商人》嚴格依字面裁決的 Portia |
| Prospero | 《暴風雨》的魔法師 |
| Miranda | 《暴風雨》Prospero 的女兒 |
| Oberon | 《仲夏夜之夢》的精靈王，與外界往來 |
| Titania | 《仲夏夜之夢》的仙后，Oberon 的王后，統管仙境的宮廷 |

## 安裝與資料

| 項目 | 設計 |
|---|---|
| 安裝 | 只有一個 binary |
| | compose、預設設定、agent Containerfile、衛星原始碼都內嵌，執行時寫到 `~/.uran/build` |
| | 安全基準以 binary 為準 |
| 衛星原始碼 | 以白名單內嵌：`Containerfile`、ignore 檔、`Cargo.*`、`src/`、`config/` |
| | titania 另有共用驗證 crate `proto/`，以及前端 `web/` 的原始碼與建置設定 |
| | 不內嵌 `node_modules`、`dist`、`target` |
| | 在本機容器內編譯，不需要從網路 clone |
| | `FROM`、`--from=` 要以 digest 鎖定 |
| 啟動 | `uran start` 建置缺少或過期的 image，並啟動所有容器 |
| | `uran agent` 會自動做同一件事 |
| | 任一步驟失敗就中止 |
| 資料目錄 | `~/.uran`，權限 0700 |
| | 設定、秘密、狀態等信任資料，與 agent 可寫的 `agent/home` 分開 |
| | 在 `agent/home` 內建目錄時，每一層都不可以是 symlink |
| | 建立後逐層確認，實際位置也要仍在 `agent/home` 內 |
| | 發現競態時拒絕，只移除這次建立、身分未變的空目錄 |
| compose | 在 `~/.uran/build` 執行，所有變數由 CLI 設定 |
| | 不讀 `.env` 或 override 檔 |
| 實例 | 一個容器引擎只服務一個資料目錄，以 `io.uran.home` 標籤辨識 |

### workspace

預設是 `~/uran-workspace`，修改方式與檢查時機見 [configuration.md](configuration.md#workspace)。路徑不符下表任一項就拒絕。

| 檢查 | 要求 |
|---|---|
| 路徑 | 絕對路徑，每一層都不是 symlink |
| 擁有者 | 目前使用者 |
| 與 `~/.uran` | 互不包含 |
| 禁止的位置 | 系統目錄、`$HOME` 本身或上層、`$HOME` 底下的隱藏目錄、`~/Library` |
| 上層目錄 | 要已存在，uran 只建最後一層 |

### Claude 設定

| 項目 | 設計 |
|---|---|
| 層級 | managed 層由 uran 決定，使用者層級來自 `~/.uran/claude/`，在容器內唯讀 |
| | `~/.uran/claude/` 這個目錄本身，agent 與 oberon 都沒有掛載 |
| | 各層的位置、修改方式與掛載檢查見 [configuration.md](configuration.md#claude-設定的層級) |
| `~/.claude` | 獨立掛載點，來源是 `~/.uran/agent/claude`，不在 agent home 裡 |
| | agent 換不掉來源，在容器內也不能改名或刪除，其上的唯讀掛載搬不走 |
| 掛載點被換成 symlink | 掛載點在 agent 可寫處，掛載會落到別處，例如蓋住 managed-settings |
| | 建立容器前換回，建立後驗證，不符時移除容器 |

## agent 容器

| 項目 | 設計 |
|---|---|
| 容器 | 固定一個 `uran-agent`，compose service 是 `agent`，由 `uran start` 啟動 |
| session | 每個名稱是一個 agent，工作目錄是 `/workspace/<名稱>`，見 [cli.md](cli.md#uran-agent) |
| 規則 | `runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory `/etc/claude-code/CLAUDE.md` |
| Claude Code、Playwright 版本 | 不鎖定，來源、`--rebuild` 與過舊提醒見 [cli.md](cli.md#uran-start---rebuild-與-claude-code-版本) |
| | 版本字串只接受 `latest` 或 x.y.z，整個字串都要符合 |
| 建置時的安裝腳本 | npm 套件與相依的 lifecycle script 都不在建置時以 root 執行 |
| | Claude Code 的 postinstall 改由 `runtime/agent/` 的建置腳本完成 |
| | 腳本只複製 optionalDependencies 中對應平台、版本相符、不是 symlink 的原生 binary |
| | Chromium 從 `cdn.playwright.dev` 下載，備援 `playwright.download.prss.microsoft.com`，只在建置時連線 |
| 額外 Ubuntu 套件 | `agent.apt_packages` 的套件在建置時安裝，不經 egress，與 base 的 apt-get 相同 |
| | 套件名稱不會被當成選項或 glob |
| | 清單納入 build stamp 與 compose 變數 |
| | 來源、名稱規則、重建與風險見 [configuration.md](configuration.md#agentapt_packages) |
| Claude Code 對外流量 | 使用統計、錯誤回報、自動更新預設關閉，見 [configuration.md](configuration.md#agent-容器) |
| npm 冷卻期 | 建置時只裝發佈超過 `agent.npm_min_age_days` 天的版本，見 [configuration.md](configuration.md#agent-容器) |
| | 目的是避開剛發佈、還沒被發現的惡意版本，安全修補也延後同樣天數 |
| | Portia 不做冷卻期，agent 執行期安裝的套件只受名稱白名單限制 |

### 重建

| 情況 | 沒有 session | 還有 session |
|---|---|---|
| image、內嵌設定、token、路徑、其他 compose 變數或使用者層級的 Claude 設定改變 | 重建 | 只警告 |
| 掛載配置不符 | 重建 | 拒絕開新 session |

### 套件 proxy 的 HTTPS

agent 經 `https://portia:8443` 安裝套件，因為 NuGet 要求 HTTPS。憑證由 uran 產生，不依賴主機的 openssl。

| 誰 | 拿到什麼 |
|---|---|
| uran 主機 | CA 私鑰，只在 `~/.uran/tls` |
| Portia | 自己的憑證與私鑰 |
| agent | CA 的公開憑證，在 `/etc/uran/ca` |

- CA 有名稱限制，只能簽 `portia`。
- agent 經 `SSL_CERT_DIR`、`NODE_EXTRA_CA_CERTS`、`PIP_CERT`、`UV_NATIVE_TLS` 信任這張 CA。
- 沒有 `PIP_TRUSTED_HOST` 這類不驗證憑證的例外。

## Task List

```
使用者 ─uran task add─▶ core ─▶ ~/.uran/state/tasks.db
GitLab To-Do ◀─輪詢─ oberon ─unix socket─▶ oberon control ◀─exec -i─ core daemon ─▶ 寫入 Task List
使用者 ─uran approval approve─▶ core ─▶ approvals
agent ─MCP─▶ miranda ─unix socket─▶ miranda control ◀─exec -i─ core daemon
```

| 項目 | 設計 |
|---|---|
| 資料 | `~/.uran/state/tasks.db`，SQLite 的 WAL 模式，權限 0600 |
| | 每次狀態轉換都寫入 `events` 與主機稽核 |
| 狀態 | 轉換與誰可以做見 [cli.md](cli.md#uran-task) |
| MCP | `/etc/claude-code/managed-mcp.json` 唯讀掛載，裡面只有 miranda |
| | agent 不能修改或新增 MCP server |
| | session 名稱由 `uran agent` 以 `URAN_AGENT` 帶入 `X-Uran-Agent` header |
| | tools 見 [miranda 協定](../moons/miranda/docs/protocol.md) |
| 控制通道 | core 以 `exec -i uran-miranda /miranda control` 連到容器內的 unix socket |
| | 一行一個 JSON，中斷時以 backoff 重連 |
| 驗證 | core 把 miranda 送來的每個請求都當作不可信 |
| | 檢查嚴格 schema、大小上限、agent 名稱格式 |
| | 狀態能不能轉換，由 core 在寫入資料庫時判斷 |
| GitLab tools | 只能用在自己 claim 中的 GitLab 任務 |
| | 留言、MR 描述先比對已知秘密與 key 形狀，命中就拒絕 |
| | 有設定的秘密讀不到時，留言、push、開 MR 一律拒絕 |
| | 再由 core 的 `sanitize` 模組清洗後交給 oberon |
| | 清洗 quick actions、圖片與 HTML、mention 白名單，上限 64 KB，保留 `suggestion` 區塊 |
| | 各 tool 的規則見 [cli.md](cli.md#gitlab-oberon) |
| daemon | `uran start` 在背景啟動，有自己的 process group |
| | pid 在 `state/daemon.pid`，log 在 `state/daemon.log` |
| | log 每行有 UTC 時間，輪替見 [cli.md](cli.md#uran-logs) |
| | `uran stop`、`uran down` 停止，重啟時機見 [cli.md](cli.md#gitlab-oberon) |
| | 衛星的 stderr 與錯誤訊息寫進 log 前，先清除控制字元與 bidi |
| | 回給 agent 的錯誤含資料目錄或 `$HOME` 的路徑時只回通用訊息，細節只在 log |

### 外部任務

oberon 送來 MR review、Issue 回覆時，core 再檢查一次。

| 項目 | 做法 |
|---|---|
| 範圍 | 檢查專案 id、路徑、群組 |
| 信任 | 觸發者與建立者要在這一類的[信任名單](configuration.md#gitlab-connector-oberon)，bot 帳號也依名單 |
| 標題 | 清除控制字元並截斷 |
| 重複 | 以 To-Do id 去重 |
| 建立者不受信任 | 開啟 `allow_untrusted_creators` 才處理，並標示 `untrusted` |
| `ext` | 只存數字欄位、路徑與 username |
| bot 觸發的任務鏈 | 深度記在 `tasks.chain`，超過 3 層時保留等待核准 |
| `gitlab.approval` 設為 `auto` 的關卡 | 不建立核准，直接執行並寫進 events |

### 核准

| 項目 | 設計 |
|---|---|
| 需要核准 | 改 CI 設定的 push、approve／unapprove |
| 紀錄 | `approvals` 表 |
| 綁定 | 請求內容的 hash、agent 與任務，push 綁定 commit SHA |
| 效期 | 只能用一次，24 小時過期 |
| 稽核 | 狀態轉換與使用都寫入稽核 |
| CI push 的摘要 | 上限 2000 字元，另列 commit 數 |
| | 依序列出 `ci_primary`、根 `.gitlab-ci.yml`、`.gitlab/` 底下、其他 |
| | `ci_primary` 是 CI 設定本身，見 [oberon 協定](../moons/oberon/docs/protocol.md#請求) |
| | 路徑加引號跳脫，放不下的以 `… and N more` 標示真實總數 |

### auto mode

| 項目 | 設計 |
|---|---|
| 挑選條件、執行方式、上限與結束 | 見 [cli.md](cli.md#uran-auto) |
| 挑任務 | 期間 daemon 每 10 秒挑一次 |
| agent | 與一般 session 相同，經 miranda，受同樣的驗證與核准關卡 |
| `daily_limit` | 以 core 寫的 `auto start` 事件計算 |
| 任務沒完成 | 這個名稱 claim 的任務全部標為 failed，容器內的 agent 被停止 |
| daemon 不在 | agent 仍會在容器內逾時停止 |

## GitLab connector (oberon)

這裡只列跨元件的部分。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md)。控制通道見 [oberon 協定](../moons/oberon/docs/protocol.md)。設定鍵、各值與固定通知見 [configuration.md](configuration.md#gitlab-connector-oberon)。

| 項目 | 設計 |
|---|---|
| 啟用 | 條件見設定的 `gitlab.enabled`，oberon 與 egress-oberon 屬於 compose profile `gitlab` |
| 輪詢 | oberon 輪詢 bot 的 To-Do，core 確認後才標為 done，見 [oberon 架構](../moons/oberon/docs/architecture.md#輪詢) |
| | 同一個 MR／Issue 已有進行中的任務時併入，不另開任務 |
| checkout | 寫入位置、HEAD 驗證、git 的防護見 [oberon 架構](../moons/oberon/docs/architecture.md#checkout) |
| | git 只在 oberon 私有的 tmpfs 執行 |
| | repo 的 Claude 設定依 `gitlab.repo_claude.keep` 以 sparse-checkout 排除 |
| | sparse-checkout 被關掉，或工作目錄出現被排除的設定時，既有的 repo 整個重建 |
| | 沒被關掉指 `.git/config` 的 `core.sparseCheckout` 為 true、cone 明確為 false、沒有 include 與 worktreeConfig |
| | slot 目錄以專案路徑命名，路徑不分大小寫後相同的不同專案不共用編號 |
| CONTEXT | `CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md` 的內容與信任規則見 [oberon 架構](../moons/oberon/docs/architecture.md) |
| | 系統紀錄只列類型 |
| clone | `clone {project, id?}` 把範圍內專案的預設分支交付到 slot，做法同 checkout |
| | slot 以權杖獨佔，記在 tasks.db 的 `slots`，分配與歸還見 [configuration.md](configuration.md#clone-的-slot) |
| | 不帶 `id` 時 core 建立已 claim 的 `repo` 任務，不經 queued |
| comment、review、issue_update | core 清洗後由 oberon 以 bot 身分發出 |
| | 預設發 internal note，回在觸發的 thread |
| | thread 公開而設定是 internal 時，改發新的 internal note |
| | 行內留言用 MR 的 diff refs |
| | approve 的核准綁定 MR 的 HEAD，見 [oberon 協定](../moons/oberon/docs/protocol.md) |
| push | 只能推這個任務持有權杖的 slot，推到 slot 的專案 |
| | oberon 在私有 tmpfs 以 token fetch 預設分支與既有的 bot 分支 |
| | agent 的分支怎麼讀取、檢查與 push 見 [oberon 架構](../moons/oberon/docs/architecture.md#push) |
| | 改到 CI 時核准綁定 commit，核准後只推那個 commit |
| create_mr | 規則見 [cli.md](cli.md#gitlab-oberon)，專案有 `uran-agent` label 時加上 |
| 大 MR | oberon 回報 `changes_count` 與 HEAD，core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷 |
| | `ask` 的任務狀態是 `held`，agent 看不到，也不能 claim |
| | daemon 每 30 秒處理確認結果，交 oberon 標示狀態並回覆固定通知 |
| | Task List 先更新，GitLab 的錯誤不會卡住 agent |
| | GitLab 上的通知失敗時下一輪重試，20 次後放棄並寫進 events，約 10 分鐘 |
| | 放行後任務已被 claim 時，不再送過時的 `queued` |

## 信任邊界

| 邊界 | 內側 → 外側 | 隔開的方式 |
|---|---|---|
| agent 容器 | 不可信的 agent → 主機 | internal network、cap_drop ALL、非 root |
| | | 設定唯讀掛載，建立後驗證掛載配置 |
| | | 可寫的只有 workspace、agent home 與 Claude 狀態目錄 |
| workspace | agent 的寫入 → 主機上的工具 | agent 只寫得到設定的 workspace，不碰使用者的其他專案 |
| | | 根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` 以唯讀空檔佔住 |
| | | 其中的 repo 與 `.git` 設定只在容器內操作 |
| `uran forward` | agent 的服務 → 主機瀏覽器 | 使用者主動執行才開，只綁 `127.0.0.1`，經 `exec` 轉送 |
| | | **放寬**：開啟期間頁面可繞過 egress 白名單與稽核，也可對主機其他 localhost 服務發請求，見 [cli.md](cli.md#uran-forward) |
| 資料目錄 | 設定、秘密 → agent | 秘密、設定、狀態、build 目錄不掛給 agent |
| | | 掛給 agent 的只有可寫的 `agent/` 與唯讀的 `claude/` |
| | | 編輯容器掛的是 `claude/` 的複本 |
| | | 不可與 workspace 重疊 |
| egress | agent → 網際網路 | 網域白名單，deny by default，access log 送稽核 |
| 稽核 | 稽核資料 → agent | volume 不掛給 agent，Squid log 接收端 agent 連不到 |
| miranda | agent 的 MCP 請求 → core | miranda 只做格式檢查，不持有秘密，不連外 |
| | | core 經 `exec` 連入，不經網路，再次驗證每個請求 |
| oberon | GitLab 的內容、bot token → agent、core | agent 連不到 oberon：不開 port，不接 agent-net |
| | | oberon 送來的任務 core 再驗證一次，core 沒有 token |
| | | oberon 從不在 agent 的 repo 執行 git，只以 `file://` fetch |
| | | 被攻破時可用 bot token 讀寫 GitLab、寫入 workspace |
| | | 被攻破時碰不到主機、容器引擎與其他秘密 |
| titania | 瀏覽器的請求、網頁 session → core、主機 | 沒有網路，不掛資料目錄 |
| | | 不持有秘密，只有記憶體中的密碼雜湊與 TLS 私鑰 |
| | | 連線由 core 監聽 `127.0.0.1`、`[::1]` 後經 `exec` 轉送 |
| | | 控制通道由 core 建立，core 只接受 op 白名單並再驗證每個請求，見 [web.md](web.md#權限) |
| | | 可改日常設定與寫入 Secret |
| | | `workspace`、`gitlab.url` 只能提出，要在終端機以 `uran confirm` 套用 |
| | | session cookie 會送給 localhost 的其他伺服器，單獨外洩無法使用，見 [web.md](web.md#請求檢查) |
| 核准 | agent 的高風險操作 → GitLab | 只有使用者能核准：`uran approval approve`，或登入 WebUI 後按「核准」 |
| | | agent 只能請求與查詢狀態 |
| Task List | 任務內容，可能來自他人 → agent、使用者的終端機 | agent 的 tool 說明要求把任務當作資料 |
| | | `uran task list` 輸出前清除控制字元 |
| | | agent 之間沒有隔離，名稱可偽造 |

## 網路

| network | 類型 | 成員 | 對外 |
|---|---|---|---|
| `agent-net` | internal | agent、egress、portia、telemetry、miranda、db | 無 |
| `outbound` | 一般 | egress、portia、egress-oberon | 有 |
| `audit` | internal | egress、egress-oberon、audit | 無 |
| `oberon-net` | internal | oberon、egress-oberon | 無 |
| 無 | `network_mode: none` | titania | 無 |

- db 啟用時才在 `agent-net`。
- 瀏覽器到 titania 的連線由 core 經 `exec` 轉送。

## 憑證

| 項目 | 設計 |
|---|---|
| GitHub | 預設不在 egress 白名單，啟用方式與 PAT 的範圍見 [cli.md](cli.md#uran-secret) |
| | 預設分支以 GitHub ruleset 保護 |
| `gh` CLI | 不提供，白名單不含 `api.github.com` |
| Claude | API key 或 OAuth token 進 agent 容器，同 uid 的程序都看得到 |
| GitLab | bot token `gitlab-bot-token` 只交給 oberon，由 core 在控制通道的 `init` 交付 |
| | 只在 oberon 的記憶體中，不在環境變數、檔案、image、log |
| | 連線中斷就丟棄 |
| | agent 拿不到，clone 與留言都由 oberon 代做 |
| 秘密存放 | `~/.uran/secrets`，權限 0600，只能寫入不能讀出 |

## 已知風險

v0 接受以下風險。改善項目見 [roadmap.md](roadmap.md)。

| 風險 | 說明 |
|---|---|
| 白名單網域可外洩資料 | 只能稽核，無法完全阻擋 |
| Claude 認證、GitHub token 對 agent 可見 | 可撤銷重發，以 API key hash 稽核偵測冒用 |
| agent 共用容器、workspace 與 db | 同一容器內的 agent 看得到彼此的資料夾與程序 |
| | 也改得到彼此的資料夾，各自擁有只是約定 |
| | 能在別人的資料夾寫入 `CLAUDE.md` |
| | 共用 db 時可互讀 |
| agent 身分可偽造 | `X-Uran-Agent` 沒有認證，v0 沒有 ACL |
| | agent 可在 Bash 以其他名稱呼叫 miranda，claim 或完成任務 |
| | 「只有 claim 的 agent 能完成」只防誤操作，不防惡意 agent |
| 主機端執行 | 在主機對 workspace 的 repo 執行 `git` 或 IDE，可能執行 agent 寫入的指令，見 [cli.md](cli.md#uran-agent) |
| 外部內容進入有權限的 agent | `CONTEXT.md` 只放 trusted_users 寫的文字 |
| | 但下面四種內容都可能含 prompt injection |
| | repo 的程式碼 |
| | repo 保留的 `CLAUDE.md`，`gitlab.repo_claude.keep` 預設保留，managed 規則要求只當專案慣例參考 |
| | `include_untrusted` 時的 `CONTEXT-untrusted.md` |
| | `allow_untrusted_creators` 的任務 |
| | agent 能寫 workspace、持有 GitHub token |
| | agent 能經 MCP 留言、push、開 MR，都經清洗與檢查 |
| sparse-checkout 可被 agent 關閉 | 排除設定在 agent 可寫的 `.git` |
| | managed deny 擋常見寫法，但字串比對擋不住所有寫法 |
| | 例如 config key 大小寫混寫、`git show` 重導向 |
| | 被關掉或還原的 slot 下次交付時整個重建，但在同一個任務內仍有效 |
| | repo 的 hooks 仍可能被載入 |
| | 沒有啟用 `allowManagedHooksOnly`，因為它也會停用使用者自訂的 hooks |
| bot 觸發自己 | `bot_username` 加入信任名單時，agent 的留言、MR 描述、觸發 label 會成為下一個 agent 的可信指示 |
| | 被 prompt injection 時可能沿著任務鏈傳下去 |
| | GitLab 不會為自己的動作建立 To-Do |
| | bot 帳號與使用者是同一個時，只有 label 觸發有效 |
| auto mode 無人看管 | `uran auto` 期間 agent 不經人確認就處理可信的 MR／Issue |
| | 留言、push、開 MR 依 `allow` |
| | 被 prompt injection 時沒有人即時發現 |
| | 有時間、數量與每日上限 |
| 核准關卡 | `gitlab.approval.push_ci = auto` 時，agent 改 CI 設定不經人確認就推送並觸發 CI |
| | `approve = auto` 時，bot 的 approve 直接計入合併規則 |
| | `gitlab.allow.approve` 預設關閉，開啟時每次都要使用者核准，核准後 bot 的 approve 計入合併規則 |
| push 觸發 CI | agent push 的程式會在 GitLab CI 執行 |
| | 改 CI 設定要核准，但測試或 build script 本身也會執行 |
| | 敏感的 CI 變數請設為只在受保護分支提供，bot 分支不受保護 |
| 秘密比對是輔助檢查 | 留言只比對已知秘密的原文、base64、hex 與 key 形狀 |
| | push 在每個位置比對指紋與 key 形狀 |
| | 分散到多行、其他編碼的秘密可繞過 |
| | push 只掃整段差異 |
| | 中間 commit 加入、之後刪除的秘密不在差異中，仍會隨歷史推上去 |
| | `link_repo` 核准後可推最多 5000 個 commit，影響變大 |
| 範圍以 oberon 回報的路徑為準 | core 沒有 GitLab token，群組範圍依 oberon 回報的專案路徑判斷 |
| | oberon 被攻破時可以偽造 |
| oberon 可寫 workspace | clone 到 agent 的資料夾需要寫入權 |
| | 被攻破的 oberon 可改寫任何 agent 的資料夾 |
| | oberon 逐層檢查路徑不是 symlink 後才寫入，agent 可在中間換成 symlink |
| | 最壞只會寫到 workspace 內的其他位置，agent 本來就共用 uid、互相可寫 |
| 大 MR 是成本關卡 | GitLab 還沒算出檔案數時不算大 |
| | 核准後交付的是當下的 HEAD |
| | 進行中的任務收到新的觸發時直接併入，不重新確認 |
| WebUI 被攻破 | titania 或前端被攻破時，可做所有網頁的日常操作 |
| | 包括核准、放寬白名單、放寬 GitLab 與 auto 設定 |
| | 可覆蓋 Secret，也能攔截之後在網頁輸入的 Secret |
| | 可經使用者的瀏覽器送出它讀得到的資料 |
| | 讀不到已存的秘密，也做不到 CLI 才有的操作 |
| | 其餘見[信任邊界](#信任邊界) |
| 本機 CA | 使用者信任 uran 的本機 CA |
| | CA 有名稱限制，私鑰外洩也只能簽 `localhost` |
| | titania 持有 `localhost` 葉憑證的私鑰 |
| | titania 被攻破時，本機其他程式可能拿它冒充 `https://localhost:<任意 port>` |
| 套件學習模式 | 期間 agent 可下載任何套件，Portia 端上限 24 小時，見 [cli.md](cli.md#學習模式) |
| `uran db forward` | 使用者主動執行才開，只綁 `127.0.0.1` |
| | 經 `compose exec` 接到 db 容器內的 5432，db 仍只在 agent-net |
| | 用 agent 帳號，不是 superuser，只能用 `agent_db` |
| | 資料由 agent 寫入，GUI 工具中不要執行不明的 SQL |
| 共用 kernel | 容器隔離的固有限制 |
