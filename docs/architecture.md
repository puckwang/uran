# Uran System 架構

給 AI agent 安全執行的環境。核心為 `core/` 的 `uran` (主機 CLI 與 core daemon：管理容器、管控 Task List)，周邊服務 (`moons/`) 以天王星的衛星命名。

## 全貌

```mermaid
flowchart LR
  subgraph EXT["外部"]
    ANT["api.anthropic.com"]
    GH["github.com (使用者加入白名單時)"]
    REG["npm／NuGet／PyPI"]
    GL["GitLab (設定的 host)"]
  end

  subgraph HOST["uran 主機"]
    CLI["uran CLI<br/>start／down／agent／task／network／package／secret"]
    CORE["core daemon<br/>Task List (SQLite)、驗證、稽核"]
    DATA[("~/.uran<br/>設定、秘密、agent home")]
    WS[("workspace (預設 ~/uran-workspace)<br/>每個 agent 一個資料夾")]

    subgraph ENG["容器引擎 (Podman 或 Docker)"]
      subgraph ANET["agent-net (internal)"]
        AG["uran-agent<br/>多個 session (agent)"]
        EG["egress (Ariel)<br/>白名單：預設只有 api.anthropic.com、platform.claude.com"]
        PO["portia<br/>套件白名單 (enforce)"]
        TEL["telemetry (Prospero)<br/>Claude Code OTel"]
        DB[("db (選用)<br/>PostgreSQL")]
        MIR["miranda<br/>MCP relay (只負責傳輸)"]
      end
      subgraph ONET["oberon-net (internal，選用)"]
        OB["oberon<br/>GitLab connector (持有 bot token)"]
        EGO["egress-oberon (Ariel)<br/>白名單：GitLab host"]
      end
      AUD["audit (Prospero)<br/>Squid access log"]
      REP["audit-report<br/>無網路、唯讀"]
      VOL[("稽核 volume<br/>audit-egress／audit-claude／portia-audit")]
    end
  end

  CLI --> ENG
  CLI -. 啟動 .-> CORE
  AG -- "MCP (HTTP)" --> MIR
  CORE -- "exec -i (stdio)" --> MIR
  CORE -- "exec -i (stdio)" --> OB
  OB --> EGO
  EGO --> GL
  EGO -- "access log (TCP)" --> AUD
  OB -. "clone 到 agent 資料夾" .-> WS
  AG --> EG
  AG --> PO
  AG --> DB
  AG -- OTLP --> TEL
  EG --> ANT
  EG --> GH
  PO --> REG
  EG -- "access log (TCP)" --> AUD
  AUD --> VOL
  TEL --> VOL
  PO --> VOL
  VOL -. 唯讀 .-> REP
  DATA -. "home 掛載" .-> AG
  WS -. "/workspace" .-> AG
```

## 元件

| 元件 | 目錄 | 角色 |
|---|---|---|
| uran CLI | [`core/`](../core) | 建置、啟動與停止整個系統；只在主機執行，不放進任何 image |
| core daemon | [`core/`](../core) (`uran daemon`) | 管控：Task List、驗證 agent 的請求、稽核、auto mode 的 headless agent；由 `uran start` 在背景啟動 |
| miranda | [`moons/miranda`](../moons/miranda) | 傳輸：以 MCP over HTTP 提供 Task List 給 agent，轉給 core |
| oberon | [`moons/oberon`](../moons/oberon) | GitLab connector (選用)：輪詢 bot 的 To-Do 寫入 Task List、clone MR／Issue 到 agent 的資料夾、發留言；唯一持有 bot token 的元件 |
| agent image、compose、設定 | [`runtime/`](../runtime) | 內嵌在 binary，寫到 `~/.uran/build` |
| egress | [`moons/ariel`](../moons/ariel) | 網域白名單 (Squid)，access log 送稽核 |
| portia | [`moons/portia`](../moons/portia) | npm、NuGet、PyPI 套件白名單與稽核 |
| telemetry、audit、audit-report | [`moons/prospero`](../moons/prospero) | 稽核接收、保存 90 天、報表 |

| 名稱 | 由來 |
|---|---|
| Ariel | 《暴風雨》替 Prospero 傳訊的精靈：所有對外傳遞都經過它 |
| Portia | 《威尼斯商人》嚴格依字面裁決的 Portia |
| Prospero | 《暴風雨》的魔法師 |
| Miranda | 《暴風雨》Prospero 的女兒 |
| Oberon | 《仲夏夜之夢》的精靈王：與外界往來 |

## 安裝與資料

| 項目 | 設計 |
|---|---|
| 安裝 | 只有 binary；compose、預設設定、agent Containerfile、衛星原始碼內嵌，執行時寫到 `~/.uran/build` (安全基準以 binary 為準) |
| 衛星 | 原始碼以白名單內嵌 (`Containerfile`、ignore 檔、`Cargo.*`、`src/`、`config/`)，在本機容器內編譯；不需網路 clone；`FROM` 與 `--from=` 必須以 digest 鎖定 |
| 啟動 | `uran start` (或 `uran agent` 時自動) 建置缺少或過期的 image、啟動所有容器；任何步驟失敗就中止 |
| 資料目錄 | `~/.uran` (0700)：設定、秘密、狀態等信任資料與 agent 可寫的 `agent/home` 分開；在 `agent/home` 內建目錄時每一層不可是 symlink，建立後再逐層確認並確認實際位置仍在 `agent/home` 內 (競態時拒絕，只移除這次建立、身分未變的空目錄) |
| workspace | 預設 `~/uran-workspace`，可由 `uran config set workspace` 改變 (需 `--yes`；有 session 時拒絕)：絕對路徑、每一層都不是 symlink、擁有者為目前使用者、與 `~/.uran` 互不包含；不可是系統目錄、`$HOME` 本身或上層、`$HOME` 底下的隱藏目錄或 `~/Library`；上層不存在時拒絕 (只建最後一層)。設定時與每次使用前 (`uran start`、`uran agent`) 都檢查 |
| compose | 在 `~/.uran/build` 執行，所有變數由 CLI 設定；不讀 `.env` 或 override 檔 |
| Claude 設定 | managed 層 (`/etc/claude-code/`) 由 uran 決定；使用者層級 (`~/.claude/settings.json`、`CLAUDE.md`、`rules/`、`output-styles/`、`skills/`、`commands/`、`agents/`、`hooks/`) 來自 `~/.uran/claude/` (agent 與 oberon 都沒有掛載)，唯讀。`~/.claude` 本身是獨立掛載點 (來源 `~/.uran/agent/claude`，不在 agent home 裡，agent 換不掉掛載來源)：容器內不能改名或刪除，上面的唯讀掛載就搬不走。掛載點在 agent 可寫的位置，被換成 symlink 時掛載會落到別處 (例如蓋住 managed-settings)：建立容器前換回、建立後以 root 讀 mountinfo 確認每個掛載點恰好一個且讀寫方式正確，不符時移除容器 (fail closed)。修改經主機 (`uran config edit`) 或編輯容器 (`uran agent --edit-claude`：複本、預設每次改動先詢問、結束後顯示差異並經確認才套用) |
| 實例 | 一個容器引擎只服務一個資料目錄 (`io.uran.home` 標籤) |

## agent 容器

| 項目 | 設計 |
|---|---|
| 容器 | 固定一個 `uran-agent` (compose service `agent`)，由 `uran start` 啟動 |
| session | `uran agent <名稱>` 以 `exec` 開 claude；每個名稱是一個 agent，工作目錄 `/workspace/<名稱>` |
| 規則 | `runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory (`/etc/claude-code/CLAUDE.md`)；managed-settings 唯讀 |
| 重建 | image、內嵌設定、token、路徑、其他 compose 變數或使用者層級的 Claude 設定改變時重建；掛載配置不符時也重建。仍有 session 時只警告 (掛載配置不符時拒絕開新 session) |
| Claude Code、Playwright 版本 | 不鎖定 (`latest`，建置時經 npm registry 安裝；Chromium 隨 Playwright，避免舊版瀏覽器的已知漏洞)；版本字串在建置時檢查 (只接受 `latest` 或 x.y.z，`check-versions.sh` 比對整個字串)，實際版本寫入 image 供追溯。`uran start --rebuild` 不用快取重建 agent image；image 過舊時提醒。rtk 與 base image 仍固定 |
| 建置時的安裝腳本 | `npm install --ignore-scripts`：任何 npm 套件 (含相依) 的 lifecycle script 都不在建置時以 root 執行；Claude Code 的 postinstall 改由 `install-claude-native.sh` 完成 (只把 optionalDependencies 中對應平台、版本相符、非 symlink 的原生 binary 複製到定位)。Chromium 由 `playwright install` 從 `cdn.playwright.dev` (備援 `playwright.download.prss.microsoft.com`) 下載，只在建置時連線 |
| 額外 Ubuntu 套件 | `agent.apt_packages` 在建置時從 Ubuntu 官方套件庫安裝 (建置不經 egress，與 base 的 apt-get 相同；來源與簽章驗證不變)。名稱由 CLI 與 `check-apt-packages.sh` 各檢查一次 (整個字串比對，不接受選項、版本、架構、shell 字元)，以 `apt-get install --` 傳入、關閉 glob。加入套件需 `--yes`：postinst 在建置時以 root 執行，信任 Ubuntu 套件庫；之後的網路工具檢查仍適用。清單是 image 的輸入 (build stamp、compose 變數)，改變時重建 |
| Claude Code 對外流量 | 使用統計、錯誤回報、自動更新預設關閉；`agent.telemetry` (需 `--yes`) 只開啟使用統計 (feature gate 依賴它)，由 `uran agent` 啟動 session 時移除 `DISABLE_TELEMETRY`；egress 白名單不變 |
| 套件 proxy 的 HTTPS | agent 經 `https://portia:8443` 安裝套件 (NuGet 要求 HTTPS)。憑證由 uran 以 `rcgen` (純 Rust，不依賴主機的 openssl) 產生：CA 有名稱限制 (只能簽 `portia`)，CA 私鑰只在 `~/.uran/tls`；Portia 只拿到自己的憑證與私鑰，agent 只拿到 CA 的公開憑證 (`/etc/uran/ca`，經 `SSL_CERT_DIR`、`NODE_EXTRA_CA_CERTS`、`PIP_CERT`、`UV_NATIVE_TLS` 信任)；沒有 `PIP_TRUSTED_HOST` 等不驗證憑證的例外 |
| npm 冷卻期 | agent image 的 Claude Code、Playwright (含 npm 相依，Chromium 隨 Playwright) 只裝發佈超過 `agent.npm_min_age_days` 天 (預設 3) 的版本 (`npm install --before`)，避開剛發佈、尚未被發現的惡意版本；代價是安全修補延後同樣天數。縮短需 `--yes`。Portia 不做冷卻期 (agent 執行期安裝的套件只受名稱白名單限制) |
| 隔離 | 所有 agent 在同一個容器，看得到彼此的資料夾 (之後以 ACL 與獨立容器強化，見 [roadmap.md](roadmap.md)) |

## Task List

```
uran task add (使用者) ──▶ core (~/.uran/state/tasks.db)
GitLab To-Do ◀─輪詢─ oberon ─(unix socket)─▶ oberon control ◀─exec -i─ core daemon (寫入 Task List)
uran approval approve (使用者) ──▶ core (approvals)
agent ─MCP─▶ miranda ─(unix socket)─▶ miranda control ◀─exec -i─ core daemon
```

| 項目 | 設計 |
|---|---|
| 資料 | `~/.uran/state/tasks.db` (SQLite、WAL、0600)；每次狀態轉換寫入 `events` 與主機稽核 |
| 狀態 | `queued` → `claimed` (agent) → `done`／`failed` (同一個 agent)；`queued`、`claimed` → `cancelled` (使用者)；以單一 `UPDATE … WHERE` 轉換，同時 claim 只有一個成功 |
| MCP tools | `list_tasks`、`claim_task`、`complete_task`；GitLab：`checkout`、`fetch_discussion`、`clone`、`release_clone`、`comment`、`review`、`issue_update`、`push`、`create_mr`、`approval_status` (協定見 [moons/miranda/docs/protocol.md](../moons/miranda/docs/protocol.md)) |
| 外部任務 | oberon 送來的 MR review、Issue 回覆：core 再檢查一次範圍 (專案 id、路徑、群組)、觸發者與建立者是否在這一類的信任名單 (`gitlab.<mr\|issue>.trusted_users`，沒設定時為 `trusted_users`；bot 帳號本身也依名單)、清除控制字元並截斷標題、以 To-Do id 去重；建立者不受信任 (需 `allow_untrusted_creators`) 時標示 `untrusted`；`ext` 只存數字欄位、路徑與 username。bot 觸發的任務記錄鏈的深度 (`tasks.chain`)，超過 3 層保留等待核准。`gitlab.approval` 設為 `auto` 的關卡 (改 CI 的 push、approve) 不建立核准，直接執行並寫進 events |
| GitLab tools | 只能用在自己 claim 中的 GitLab 任務；留言、MR 描述先比對已知秘密與 key 形狀 (命中即拒絕；有設定的秘密讀不到時，留言、push、開 MR 一律拒絕)，再以 `core/src/sanitize.rs` 清洗 (quick actions、圖片與 HTML、mention 白名單、64 KB，保留 `suggestion` 區塊) 後交給 oberon；`push` 的分支必須是 `branch_prefix`；`create_mr` 只能用這個任務 push 過的分支 |
| 核准 | `approvals` 表：改 CI 設定的 push、approve／unapprove 需要使用者 `uran approval approve`；核准綁定請求內容的 hash (push 綁定 commit SHA)、agent 與任務，只能用一次，24 小時過期；狀態轉換與使用都寫入稽核；CI push 的摘要 (2000 字元) 依序列出 CI 設定本身 (oberon 回報的 `ci_primary`：根設定、自訂設定檔、`local:` 引用) 與根 `.gitlab-ci.yml`、`.gitlab/` 底下、其他，每個路徑加引號跳脫，放不下的以 `… and N more` 標示真實總數，並列 commit 數 |
| MCP 設定 | `/etc/claude-code/managed-mcp.json` 唯讀掛載：只有 miranda，agent 不能修改或新增 MCP server；session 名稱由 `uran agent` 以 `URAN_AGENT` 帶入 `X-Uran-Agent` header |
| 控制通道 | core 以 `exec -i uran-miranda /miranda control` 連到 miranda 容器內的 unix socket，一行一個 JSON；中斷時以 backoff 重連 |
| 驗證 | core 把 miranda 送來的每個請求都當作不可信：嚴格 schema、大小上限、agent 名稱格式檢查；狀態轉換由 SQL 條件把關 |
| agent 身分 | 只是標示：`X-Uran-Agent` 沒有認證 (v0 沒有 ACL)，agent 可在 Bash 以其他名稱呼叫 miranda；「只有 claim 的 agent 能完成」防誤操作，不防惡意 agent |
| auto mode | `uran auto start --yes` 期間 (`state/auto.toml`，主機可寫)，daemon 每 10 秒挑 queued、未保留、可信的 GitLab MR／Issue 任務，以 `auto-<n>` 的名義 claim 並在 agent 容器內執行 `timeout <task_minutes> claude -p` (提示只含任務 id 與類型，不含外部文字)；之後與一般 session 相同 (經 miranda、同樣的驗證與核准關卡)。同時 `max_agents`、每個任務 `task_minutes`、24 小時 `daily_limit` (core 寫的 `auto start` 事件)；agent 沒有完成就結束、逾時、`uran auto stop`、daemon 重啟時，這個名稱 claim 的任務全部標為 failed，容器內的 agent 以 `pkill` 停止 (daemon 不在時由容器內的 `timeout` 保證停止)。`auto-` 的名稱保留給 auto mode |
| daemon | `uran start` 在背景啟動 (自己的 process group，pid 在 `state/daemon.pid`，log 在 `state/daemon.log`，`uran logs daemon` 檢視，超過 10 MB 輪替為 `daemon.log.1`)；`uran stop`、`uran down` 停止，`uran start`、`uran agent` 在 GitLab 設定或秘密改變時重啟；log 每行有 UTC 時間；miranda 與 oberon 兩條通道各自一個 thread 與 SQLite 連線；寫進 log 的衛星 stderr 與錯誤訊息先清除控制字元與 bidi；回給 agent 的錯誤含主機路徑 (資料目錄、`$HOME`) 時只回通用訊息，細節只在 log |

## GitLab connector (oberon)

| 項目 | 設計 |
|---|---|
| 啟用 | `gitlab.enabled = true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon (compose profile `gitlab`) |
| token | core 在控制通道的 `init` 交付；只在 oberon 的記憶體中 (不在環境變數、檔案、image、log)；連線中斷即丟棄 |
| 網路 | oberon 只在 `oberon-net` (internal)；對外只經 egress-oberon，白名單只有 `gitlab.url` 的 host；不開 port、不接 agent-net |
| 輪詢 | bot 的 To-Do (`gitlab.poll_interval`，至少 60 秒)；MR：被指定為 reviewer、被 @；Issue：被指派、被 @；專案在範圍內 (`gitlab.projects`、`groups`：id、路徑或群組)、該類型開啟 (`gitlab.allow.review_mr`、`process_issue`)、觸發者在 `trusted_users` 且是 Developer 以上、建立者在 `trusted_users` (或 `allow_untrusted_creators`)、晚於第一次啟用的時間；另有觸發 label (觸發者為加上 label 的人，條件相同)。core 確認後才把 To-Do 標為 done，並回覆狀態 (`agent::*` label) 與固定通知。同一個 MR／Issue 已有進行中的任務時併入，不另開任務 |
| checkout | `CONTEXT.md` 寫到 `<workspace>/<agent>/gitlab/<group>/<project>/<mr\|issue>-<iid>/`；MR 另把 repo 交付到任務的 slot (`.../<project>/<n>/repo`)：git 只在 oberon 私有的 tmpfs 執行 (不讀 git 設定、不執行 hook 與 filter、只允許 https、不跟隨 redirect、repo 內的 symlink 以一般檔案 checkout；認證只在 git 的環境變數；HEAD 必須等於 GitLab 回報的 SHA)。repo 的 Claude 設定依 `gitlab.repo_claude.keep` 以 sparse-checkout 排除 (預設排除 `.claude/`、`.mcp.json`)；slot 沒有 repo 時完整複製 (路徑每一層不可是 symlink)，已有時只寫 `update.bundle` 與排除清單，agent 自己 fetch；既有的 repo 被關掉 sparse-checkout (`.git/config` 解析：`core.sparseCheckout` 為 true、cone 明確為 false、沒有 include 與 worktreeConfig) 或工作目錄出現排除的 Claude 設定時，整個重建。slot 目錄以專案路徑命名，同一路徑 (不分大小寫) 的不同專案不共用編號 |
| clone | `clone {project, id?}`：範圍內專案的預設分支交付到 slot (處理同 checkout，oberon 與 core 各檢查一次範圍)。slot 以權杖獨佔 (tasks.db 的 `slots`)：同一個任務沿用、閒置的重用、使用中的開新的，任務結束或 `release_clone` 時歸還。不帶 `id` 時 core 建立已 claim 的 `repo` 任務 (不經 queued) |
| CONTEXT | `CONTEXT.md` 只放標題與描述 (建立者受信任、且系統紀錄中沒有其他人改過時)、trusted_users @bot 的留言 (標示觸發的那則)、diff stat；commit message 一律不可信 (作者與 email 可偽造)；系統紀錄只列類型。`fetch_discussion` 把 trusted_users 沒 @bot 的留言寫入 `DISCUSSION.md` (背景)，`include_untrusted` 時另把其他人寫的內容寫入 `CONTEXT-untrusted.md`，逐則標示；都以隨機標記包住 GitLab 使用者寫的內容 |
| comment、review、issue_update | core 清洗後由 oberon 以 bot 身分發出，預設 internal note (`gitlab.comment_visibility`)；預設回在觸發的 thread (thread 是公開的而設定為 internal 時改發新的 internal note)；行內留言用 MR 的 diff refs；approve 的核准綁定 core 以 `mr_head` 取得的 HEAD，oberon 送出前確認 MR 仍是同一個 commit；label 必須已存在。每項能力受 `gitlab.allow.*` 控制，core 與 oberon 各拒絕一次 |
| push | 只能推這個任務持有權杖的 slot，推到 slot 的專案。oberon 在私有 tmpfs 建新 repo，以 token fetch 預設分支 (與既有的 bot 分支)，再以 `file://` 從 agent 的 repo fetch 分支 (只在對方執行 `git-upload-pack`，不跑 hook，我們的 `-c` 設定蓋過對方 repo；alternates、`commondir`、gitfile、symlink 一律拒絕)；檢查分支 (前綴、非預設、非受保護、既有 MR 必須是 bot 建立的)、fast-forward、最多 50 個 commit 與 50 MB、diff hunk 內新增的行沒有秘密 (core 只交指紋：原文、hex、base64 的長度、rolling hash 與 sha256；每個位置比對，不切 token) 或 key 形狀、是否改到 CI 設定 (含專案自訂的設定檔；根設定有 `include` 時任何 YAML 都算)；fetch 後再檢查一次 agent 的 repo；最後以 token push (不帶 `+`)；改到 CI 時核准綁定 commit，核准後只推那個 commit |
| create_mr | 從 bot 分支到目標分支 (預設為預設分支)，開在 push 的專案；專案有 `uran-agent` label 時加上；描述經 core 清洗並註明由 agent 產生，Issue 任務另加 `Related to <專案>#<iid>` |
| 大 MR | oberon 回報 `changes_count` 與 HEAD，core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷：`skip` 不建任務；`ask` 建立 `held` 的任務 (agent 看不到、不能 claim) 並以 `uran approval` 請求確認 (綁定 commit；新的 commit 重新確認)；daemon 每 30 秒處理確認結果並交 oberon 標示狀態與回覆固定通知 (`core/src/notices.rs`，只含數字)。Task List 先更新 (GitLab 的錯誤不會卡住 agent)；GitLab 上的通知失敗時下一輪重試，20 次 (約 10 分鐘) 後放棄並寫進 events；放行後已被 claim 的不再送過時的 `queued` |

## 信任邊界

| 邊界 | 內側 | 外側 | 隔開的方式 |
|---|---|---|---|
| agent 容器 | 不可信的 agent | 主機 | internal network、cap_drop ALL、非 root、唯讀設定掛載 (建立後驗證掛載配置)；可寫的只有 workspace、agent home 與 Claude 狀態目錄 |
| workspace | agent 的寫入 | 主機上的工具 | 只有設定的 workspace (預設 `~/uran-workspace`)，不碰使用者的其他專案；根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` 以唯讀空檔佔住；其中的 repo (含 `.git` 設定) 只在容器內操作 |
| `uran forward` | agent 的服務 | 主機瀏覽器 | 使用者主動執行才開、只綁 `127.0.0.1`、經 `exec` 轉送 (容器不發佈 port、agent-net 仍是 internal)。**放寬**：頁面由 agent 控制、在主機瀏覽器執行，開啟期間可經瀏覽器繞過 egress 白名單與稽核 (送出或帶入資料)，也可對主機上其他 localhost 服務發請求 |
| 資料目錄 | 設定、秘密 | agent | 秘密、設定、狀態、build 目錄不掛給 agent；掛給 agent 的只有 `agent/` (可寫) 與 `claude/` (唯讀；編輯容器掛它的複本)；不可與 workspace 重疊 |
| egress | agent | 網際網路 | 網域白名單 (deny by default)，access log 送稽核 |
| 稽核 | 稽核資料 | agent | volume 不掛給 agent；Squid log 接收端 agent 連不到 |
| miranda | agent 的 MCP 請求 | core | miranda 只做格式檢查，不持有秘密、不連外；core 經 `exec` 連入 (不經網路)，再次驗證每個請求 |
| oberon | GitLab 的內容、bot token | agent、core | agent 連不到 oberon；oberon 送來的任務在 core 再驗證一次 (core 沒有 token，專案路徑以 oberon 回報的為準)；oberon 從不在 agent 的 repo 執行 git (只以 `file://` fetch)；oberon 被攻破時可用 bot token 讀寫 GitLab、寫入 workspace，但碰不到主機、容器引擎與其他秘密 |
| 核准 | agent 的高風險操作 | GitLab | 只有使用者能在主機執行 `uran approval approve`；agent 只能請求與查詢狀態 |
| Task List | 任務內容 (可能來自他人) | agent、使用者的終端機 | agent 的 tool 說明要求把任務當作資料；`uran task list` 輸出前清除控制字元；agent 之間沒有隔離 (名稱可偽造) |

## 網路

| network | 成員 | 對外 |
|---|---|---|
| `agent-net` | agent、egress、portia、telemetry、miranda、db (啟用時) | 無 (internal) |
| `outbound` | egress、portia、egress-oberon | 有 |
| `audit` | egress、egress-oberon、audit | 無 (internal) |
| `oberon-net` | oberon、egress-oberon | 無 (internal) |

## 憑證

| 項目 | 設計 |
|---|---|
| GitHub | 預設不在 egress 白名單；需要時由使用者 `uran network allow github.com` 並 `uran secret set github`。一把 fine-grained PAT，只提供給 `https://github.com`；預設分支以 GitHub ruleset 保護 |
| `gh` CLI | 不提供；白名單不含 `api.github.com` |
| Claude | API key 或 OAuth token 進 agent 容器 (同 uid 可見) |
| GitLab | bot token (`gitlab-bot-token`) 只交給 oberon；agent 拿不到 (clone 與留言都由 oberon 代為執行) |
| 秘密存放 | `~/.uran/secrets` (0600)，只能寫入不能讀出 |

## 已知風險

| 風險 | 說明 |
|---|---|
| 白名單網域可外洩資料 | 只能稽核，無法完全阻擋 |
| Claude 認證、GitHub token 對 agent 可見 | 可撤銷重發；以 API key hash 稽核偵測冒用 |
| agent 共用容器與 workspace | agent 之間看得到、改得到彼此的資料夾 (各自擁有只是約定) |
| agent 身分可偽造 | `X-Uran-Agent` 沒有認證 (v0 沒有 ACL)：agent 可用其他名稱 claim 或完成任務 |
| 主機端執行 | agent 可改 workspace 內的 `.git/config`、hooks、`Makefile`、scripts；在主機對其中的 repo 執行 `git` 或 IDE 就可能執行 agent 寫入的指令，只在容器內操作 |
| 外部內容進入有權限的 agent | `CONTEXT.md` 只放 trusted_users 寫的文字，但 repo 的程式碼與保留的 `CLAUDE.md` (`gitlab.repo_claude.keep`，預設保留；managed 規則要求只當專案慣例參考)、`CONTEXT-untrusted.md` (`include_untrusted` 時)、`allow_untrusted_creators` 的任務都可能含 prompt injection；agent 能寫 workspace、持有 GitHub token、能經 MCP 留言、push、開 MR (都經清洗與檢查)。sparse-checkout 的排除可由 agent 自己關閉；managed deny 擋常見寫法，但字串比對擋不住所有繞路寫法 |
| push 觸發 CI | agent push 的程式會在 GitLab CI 執行：改 CI 設定需要核准，但測試或 build script 本身也會執行；敏感的 CI 變數請設為只在受保護分支提供 (bot 分支不受保護) |
| bot 的 approve | `gitlab.allow.approve` 開啟時，核准後 bot 的 approve 計入合併規則；預設關閉，每次都要使用者核准 |
| 範圍以 oberon 回報的路徑為準 | core 沒有 GitLab token，群組範圍依 oberon 回報的專案路徑判斷；oberon 被攻破時可以偽造 |
| push 的秘密比對 | 每個位置比對指紋與 key 形狀；分散到多行、其他編碼的秘密可繞過 (輔助檢查) |
| oberon 可寫 workspace | 為了 clone 到 agent 的資料夾；路徑檢查與 symlink 檢查之間有競態 (agent 同時修改) 時，最壞只會寫到 workspace 內的其他位置 |
| 留言的秘密比對 | 只比對已知秘密的原文、base64、hex 與 key 形狀，可被其他編碼繞過 (輔助檢查) |
| 套件學習模式 | 期間 (最長 60 分鐘，Portia 端上限 24 小時) agent 可下載任何套件；到期由 Portia 自行恢復阻擋，結束後確認才加入白名單 |
| 共用 kernel | 容器隔離的固有限制 |
| 共用 db | agent 之間可互讀 |
| `uran db forward` | 使用者主動執行才開、只綁 `127.0.0.1`，經 `compose exec` 接到 db 容器內的 5432 (db 仍只在 internal 的 agent-net)；用 agent 帳號 (非 superuser，只能用 `agent_db`)；資料由 agent 寫入，GUI 工具中不要執行不明的 SQL |
