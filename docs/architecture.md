# Uran System 架構

給 AI agent 安全執行的環境。核心是 `core/` 的 `uran`：主機 CLI 與 core daemon，負責管理容器、管控 Task List。周邊服務放在 `moons/`，以天王星的衛星命名。

## 全貌

```mermaid
flowchart LR
  subgraph EXT["外部"]
    ANT["api.anthropic.com"]
    GH["github.com<br/>使用者加入白名單時、uran claude add github:"]
    REG["npm／NuGet／PyPI"]
    GL["GitLab<br/>設定的 host"]
  end

  subgraph HOST["uran 主機"]
    CLI["uran CLI<br/>start／down／agent／task／auto／env／network／package／secret"]
    BR["瀏覽器<br/>https://&lt;web.hostname&gt;:1781<br/>預設 uran.localhost"]
    CORE["core daemon<br/>Task List、SQLite、驗證、稽核"]
    DATA[("~/.uran<br/>設定、秘密、agent home、Agent 的 Tool 權限、Environment 的 CLAUDE.md")]
    WS[("workspace<br/>預設 ~/uran-workspace<br/>每個 agent 一個資料夾")]
    MRR[("~/.uran/mirrors<br/>GitLab 專案的 bare mirror")]

    subgraph ENG["容器引擎：Podman 或 Docker"]
      subgraph ANET["agents：internal、10.231.0.0/24"]
        AG["uran-agent：default、.10<br/>uran-agent-&lt;Environment&gt;：.10+slot<br/>每個 Environment 一個容器，多個 session"]
        EG["egress (Ariel)<br/>依來源 IP 套用 Environment 的網域白名單"]
        PO["portia<br/>依來源 IP 套用 Environment 的套件白名單：enforce"]
        TEL["telemetry (Prospero)<br/>Claude Code OTel"]
        DB[("db：選用<br/>PostgreSQL")]
        MIR["miranda<br/>MCP relay，只負責傳輸"]
      end
      subgraph ONET["oberon-net：internal、選用"]
        OB["oberon<br/>GitLab connector<br/>持有 bot token"]
        EGO["egress-oberon (Ariel)<br/>白名單：GitLab host"]
      end
      subgraph GNET["github-net：internal、一次性"]
        OBG["oberon-github<br/>同 oberon 的 image，無 token"]
        EGG["egress-github (Ariel)<br/>白名單：github.com"]
      end
      TI["titania<br/>WebUI<br/>network_mode: none"]
      AUD["audit (Prospero)<br/>Squid access log"]
      REP["audit-report<br/>無網路、唯讀"]
      VOL[("稽核 volume<br/>audit-egress／audit-claude／portia-audit")]
    end
  end

  CLI --> ENG
  CLI -. 啟動 .-> CORE
  AG -- "MCP、hook：HTTP" --> MIR
  CORE -- "exec -i：stdio" --> MIR
  CORE -- "exec -i：stdio" --> OB
  BR -- "HTTPS：127.0.0.1／::1" --> CORE
  CORE -- "exec -i：轉送連線、控制通道" --> TI
  OB --> EGO
  EGO --> GL
  EGO -- "access log：TCP" --> AUD
  OB -. "CONTEXT.md、repo 到 agent 資料夾" .-> WS
  OB -. "fetch，可寫" .-> MRR
  CORE -- "compose run --rm" --> OBG
  OBG --> EGG
  EGG --> GH
  EGG -- "access log：TCP" --> AUD
  OBG -. "~/.uran/github/&lt;隨機&gt;" .-> DATA
  MRR -. "/mirrors，唯讀" .-> AG
  AG --> EG
  AG --> PO
  AG --> DB
  AG -- OTLP --> TEL
  EG --> ANT
  EG --> GH
  PO --> REG
  EG -- "access log：TCP" --> AUD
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
| uran CLI | [`core/`](../core) | 建置、啟動與停止整個系統 |
| | | 只在主機執行，不放進任何 image |
| core daemon | [`core/`](../core)：`uran daemon` | 管控 Task List、驗證 agent 的請求、稽核 |
| | | 執行 Auto 的 headless agent，停止閒置的 Environment 容器 |
| miranda | [`moons/miranda`](../moons/miranda) | 傳輸：以 MCP over HTTP 提供 Task List 給 agent |
| | | 接收 hook 的用量回報，轉給 core |
| titania | [`moons/titania`](../moons/titania) | 選用的 WebUI：HTTPS、登入、前端 API 與畫面 |
| | | 資料與操作都經 core，見 [web.md](web.md) |
| oberon | [`moons/oberon`](../moons/oberon) | 選用的 GitLab connector，唯一持有 bot token 的元件 |
| | | 輪詢 bot 的 To-Do，寫入 Task List |
| | | clone MR／Issue 到 agent 的資料夾，並發留言 |
| oberon-github | [`moons/oberon`](../moons/oberon)：`oberon github-fetch` | `uran claude add github:…` 時的一次性容器：依 commit SHA 取得 `github.com` 公開 repo 的子目錄，不持有 token，見 [GitHub connector](#github-connector-oberon-github) |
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
| Titania | 《仲夏夜之夢》的仙后，Oberon 的王后：統管仙境的宮廷 |

## 安裝與資料

| 項目 | 設計 |
|---|---|
| 安裝 | 只有 binary |
| | compose、預設設定、agent Containerfile、衛星原始碼都內嵌，執行時寫到 `~/.uran/build` |
| | 安全基準以 binary 為準 |
| 衛星 | 原始碼以白名單內嵌：`Containerfile`、ignore 檔、`Cargo.*`、`src/`、`config/` |
| | titania 另內嵌共用驗證 crate `proto/`，與前端 `web/` 的原始碼和建置設定 |
| | 排除 `node_modules`、`dist`、`target` |
| | 在本機容器內編譯，不需網路 clone |
| | `FROM`、`--from=` 要以 digest 鎖定 |
| 啟動 | `uran start` 建置缺少或過期的 image，再啟動所有容器；`uran agent` 時也自動做 |
| | 任一步驟失敗就中止 |
| 資料目錄 | `~/.uran` 權限 0700 |
| | 設定、秘密、狀態等信任資料，與 agent 可寫的 `agent/home` 分開 |
| `mirrors/` | 權限 0700，不可是 symlink；`uran start`、`uran agent` 時建立並檢查 |
| | 只有 oberon 寫入，agent 唯讀 |
| | 主機從不在其中執行 git |
| `agent/home` 內建目錄 | 每一層都不可是 symlink |
| | 建立後逐層確認，且實際位置仍在 `agent/home` 內 |
| | 遇到競態時拒絕，只移除這次建立、身分未變的空目錄 |
| workspace | 預設 `~/uran-workspace` |
| | 用 `uran config set workspace` 改，要加 `--yes`；有 session 時拒絕 |
| workspace 檢查 | 設定時與每次 `uran start`、`uran agent` 前都檢查 |
| | 要是絕對路徑，每一層都不是 symlink |
| | 擁有者是目前使用者 |
| | 與 `~/.uran` 互不包含 |
| | 不可是系統目錄、`$HOME` 本身或其上層 |
| | 不可是 `$HOME` 底下的隱藏目錄或 `~/Library` |
| | 上層不存在時拒絕，只建最後一層 |
| compose | 在 `~/.uran/build` 執行，所有變數由 CLI 設定 |
| | 不讀 `.env` 或 override 檔 |
| Claude 設定 | managed 層 `/etc/claude-code/` 由 uran 決定 |
| | 使用者層級來自 `~/.uran/claude/`，唯讀掛給 agent，oberon、oberon-github 沒有掛載 |
| | plugin 在 `~/.uran/claude/plugins/`，唯讀掛在 `/etc/uran/plugins`，claude 以 `--plugin-dir` 載入 |
| | 層級、修改方式與掛載檢查見 [configuration.md](configuration.md#claude-設定的層級) |
| `~/.claude` | 獨立的掛載點，來源是 `~/.uran/agent/claude`，不在 agent home 裡 |
| | agent 換不掉來源，在容器內也不能改名或刪除。其上的唯讀掛載搬不走 |
| | 掛載點在 agent 可寫處：被換成 symlink 時，掛載會落到別處，例如蓋住 managed-settings |
| | 建立容器前換回，建立後以 root 讀 mountinfo 驗證 |
| | 不符時移除容器，fail closed |
| 實例 | 一個容器引擎只服務一個資料目錄，以 `io.uran.home` 標籤區分 |

## agent 容器

```
Agent (名稱、資料夾 /workspace/<名稱>、Auto 規則、Tool 權限)
  └─ 屬於一個 Environment ── 一個容器：default 為 uran-agent (10.231.0.10)，其他為 uran-agent-<名稱> (10.231.0.(10+slot))
       └─ Session：uran agent 或 Auto 的一次執行 (URAN_SESSION，16 hex)
```

| 項目 | 設計 |
|---|---|
| 容器 | 每個 Environment 一個 |
| | `default` 是 compose service `agent`，容器 `uran-agent`，由 `uran start` 啟動 |
| | 其他是服務 `agent-env-<名稱>`，容器 `uran-agent-<名稱>` |
| | 這些服務寫在 uran 產生的 `compose.environments.yml`，以 `extends` 沿用 `agent` |
| | 只換容器名稱、固定 IP 與 Environment 的 CLAUDE.md、settings.json |
| | 設定見 [configuration.md](configuration.md#agent-與-environment) |
| 生命週期 | `uran agent`、Auto 使用前啟動 |
| | `lifecycle = idle`：沒有 session 超過 `idle_minutes` 後，由 daemon 停止；daemon 每分鐘檢查 |
| | 有永久轉送的 Environment 不算閒置 |
| | `lifecycle = always`：由 `uran start` 啟動 |
| session | `uran agent <名稱>` 以 `exec` 在 Agent 所屬 Environment 的容器開 claude |
| | `--settings` 帶入 Agent 的 Tool 權限與 managed 設定的備援 (`~/.uran/agents/<名稱>/session.json`，見 [層級](configuration.md#claude-設定的層級)) |
| | `--plugin-dir` 帶入 LSP 與使用者加入的 plugin (名稱只接受英數與 `._-`)；Auto 也一樣 |
| | 工作目錄是 `/workspace/<名稱>` |
| | session 紀錄 `state/sessions/<pid>` 記下 Agent、session id、Environment 與 Auto 的任務 |
| 規則 | `runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory `/etc/claude-code/CLAUDE.md` |
| | 它以 `@/etc/uran/claude/CLAUDE.md` 引入全域的規則 |
| | Environment 的規則在 `~/.claude/CLAUDE.md`，見 [層級](configuration.md#claude-設定的層級) |
| | managed-settings 唯讀 |
| | 單檔掛載的 managed 設定 (`managed-settings.json`、`managed-mcp.json`、`CLAUDE.md`) 在主機上原地覆寫 (同一個 inode)，執行中的容器看得到新內容 |
| | 「讓 Agent 修改」生效中的 Environment，改用允許編輯 `~/.claude/CLAUDE.md` 的版本 |
| 重建 | image、內嵌設定、managed-settings、token、路徑、其他 compose 變數改變時重建 |
| | 使用者層級的 Claude 設定改變時也重建 |
| | 掛載配置不符時也重建 |
| | 容器內 (以 root) 讀不到 `/etc/claude-code` 的 managed 設定、或內容與主機不同時也重建 (不依賴 mountinfo，macOS 的 virtiofs 不標示來源已刪除) |
| | 每個 Environment 的容器各自判斷 |
| | 仍有該 Environment 的 session 時只警告 |
| | 但掛載配置或 managed 設定不符時，拒絕開新 session，並寫主機稽核 `agent_container_mismatch` |
| Claude Code、Playwright 版本 | 不鎖定，用 `latest`，建置時經 npm registry 安裝 |
| | Chromium 隨 Playwright |
| | 版本字串只接受 `latest` 或 x.y.z，建置腳本比對整個字串 |
| | 實際版本寫入 image |
| | rtk 與 base image 固定 |
| | `--rebuild` 與過舊提醒見 [cli.md](cli.md#uran-start---rebuild-與-claude-code-版本) |
| 建置時的安裝腳本 | `npm install --ignore-scripts`：npm 套件與其相依的 lifecycle script 都不在建置時以 root 執行 |
| | Claude Code 的 postinstall 改由 `runtime/agent/` 的建置腳本完成 |
| | 它只把 optionalDependencies 中的原生 binary 複製到定位 |
| | 只複製對應平台、版本相符、不是 symlink 的 binary |
| | Chromium 由 `playwright install` 從 `cdn.playwright.dev` 下載，備援 `playwright.download.prss.microsoft.com` |
| | 只在建置時連線 |
| 額外 Ubuntu 套件 | `agent.apt_packages` 在建置時從 Ubuntu 官方套件庫安裝 |
| | 不經 egress，與 base 的 apt-get 相同 |
| | 來源與簽章驗證不變 |
| | 以 `apt-get install --` 傳入，關閉 glob |
| | 清單納入 build stamp 與 compose 變數 |
| | 檢查、重建、名稱規則、`--yes` 與風險見 [configuration.md](configuration.md#agentapt_packages) |
| 程式分析工具 | LSP 依 `agent.lsp` 安裝，開 session 時由 core 帶入 plugin，見 [code-analysis.md](code-analysis.md) |
| | ast-grep 與敏感呼叫清單 `uran-sinks` 一律安裝 |
| | 建置時從 `registry.npmjs.org` 下載 TypeScript、pyright、ast-grep |
| | 有 `csharp` 時另從 `api.nuget.org` 下載 roslyn-language-server |
| | 版本與 SHA-256 固定，不符就建置失敗，不受 npm 冷卻期影響 |
| Claude Code 對外流量 | 使用統計、錯誤回報、自動更新預設關閉 |
| | `agent.telemetry` 只開啟使用統計，egress 白名單不變，見 [configuration.md](configuration.md#agent-容器) |
| 套件 proxy 的 HTTPS | agent 經 `https://portia:8443` 安裝套件，因為 NuGet 要求 HTTPS |
| | 憑證由 uran 以 `rcgen` 產生，不依賴主機的 openssl |
| | CA 有名稱限制，只能簽 `portia` |
| | CA 私鑰只在 `~/.uran/tls` |
| | Portia 只拿到自己的憑證與私鑰 |
| | agent 只拿到 CA 的公開憑證 `/etc/uran/ca` |
| | agent 經 `SSL_CERT_DIR`、`NODE_EXTRA_CA_CERTS`、`PIP_CERT`、`UV_NATIVE_TLS` 信任它 |
| | 沒有 `PIP_TRUSTED_HOST` 等不驗證憑證的例外 |
| npm 冷卻期 | Claude Code、Playwright 與其 npm 相依，包括隨 Playwright 安裝的 Chromium，只裝發佈超過 `agent.npm_min_age_days` 天的版本 |
| | 預設 3 天，以 `npm install --before` 實作 |
| | 用來避開剛發佈、尚未被發現的惡意版本 |
| | 安全修補也延後同樣天數 |
| | 縮短要加 `--yes` |
| | Portia 不做冷卻期：agent 執行期安裝的套件只受名稱白名單限制 |

## Task List

```
uran task add (使用者) ──▶ core (~/.uran/state/tasks.db)
GitLab To-Do ◀─輪詢─ oberon ─(unix socket)─▶ oberon control ◀─exec -i─ core daemon (寫入 Task List)
uran approval approve (使用者) ──▶ core (approvals)
agent ─MCP、hook─▶ miranda ─(unix socket)─▶ miranda control ◀─exec -i─ core daemon
core daemon (Auto) ─exec─▶ Environment 的容器：claude -p
```

| 項目 | 設計 |
|---|---|
| 資料 | `~/.uran/state/tasks.db`：SQLite、WAL、權限 0600 |
| | 每次狀態轉換寫入 `events` 與主機稽核 |
| 其他表 | 見下表，都以 agent 名稱限定 |
| | agent 名稱是 miranda 帶入的 `X-Uran-Agent`，agent 不能指定別的 agent |

| 表 | 內容 | 規則 |
|---|---|---|
| `repos` | agent 資料夾內的 repo 與專案 | 屬於 agent，不隨任務結束刪除 |
| | 由 `checkout`、`clone`、`link_repo` 登記 | 同一個 agent 與路徑只有一筆，路徑不分大小寫，配合 APFS |
| | | 登記到別的專案時拒絕 |
| | | 每個 agent 上限 500 筆，超過時拒絕新的 |
| | | 計數與新增在同一個 `BEGIN IMMEDIATE` |
| | | 使用者以 `uran repo list`、`uran repo remove` 管理，remove 只刪登記、不刪檔案 |
| | | `push` 只能推登記的 repo，推到登記的專案 |
| `todos` | agent 自己的待辦：`open`、`doing`、`done` | 只能改、刪自己的 |
| | 可連到任務 | 每個 agent 上限 200 筆，含 done |
| | | 計數與新增在同一個 `BEGIN IMMEDIATE` |
| | | 文字清除控制、bidi、零寬字元 |
| | | 單行，1..=500 字元 |
| `guidance` | supervisor 給被監督 Agent 的建議 | 見 [Supervisor](#supervisor) |
| `checklists`、`checklist_items` | agent 的 review checklist：`checklist_gen` 由 diff 產生，一個 hunk 一項，項目帶 tag | 只能看、改自己的 |
| | diff 由 core 在 agent 所屬 Environment 的容器內以 agent 身分執行 `git diff`，不在主機上執行 | 關閉 fsmonitor、hooks、external diff、textconv；`--end-of-options` 之後才放基準 |
| | | repo 的 clean filter 仍會執行 (比對工作目錄)：請求必須來自那個 Environment 的容器，miranda 帶上連線的來源 IP，core 比對 Environment 的固定 IP，不符或沒有時拒絕 |
| | | 在 daemon 的慢請求 thread 執行 (同時最多 4 個)，不阻塞其他 agent |
| | | 每份 2000 項、每項 16 個 tag、每個 agent 50 份、保留 30 天 |
| `auto_runs` | Auto 的每一次執行：Agent、任務、session、開始、結束、結果 | daemon 寫入 |
| | | 啟動時把上一個 daemon 留下的未結束執行標為結束，任務標為 failed |
| `usage` | hook 回報的用量，見[用量回報](#用量回報-hook) | 只用於統計 |
| | | 每個 agent 每分鐘 600 筆，超過的丟棄 |
| | | 保留 30 天，寫入時刪除過期的 |
| `questions` | agent 的提問 (`ask_human`) 與使用者的回答 | 只有 claim 中的 agent 能問，任務回到 `queued`、保留 (`held`)、指定給它 |
| | | 回答只能一次，任務仍保留中才可回答；回答後放行，`claim_task` 帶回問答 |
| | | 問題與回答 1..=4000 字元，清除控制、bidi、零寬字元 |
| | | 大 MR、任務鏈的處理只看自己的核准，不放行等待回答的任務 |
| `tasks.assignee` | 指定的 Agent | 只有它能 claim，Auto 也只交給它 |
| | 來自 `uran task add --agent`、`--mr`、`--issue`、WebUI、`ask_human` | 其他 agent 的 `list_tasks` 不列出 |

| 項目 | 設計 |
|---|---|
| 狀態 | `queued` → `claimed`：agent claim |
| | `claimed` → `done`／`failed`：同一個 agent |
| | `queued`、`claimed` → `cancelled`：使用者 |
| | `failed`、`cancelled` → `queued`：使用者的 `requeue` |
| | claim 中的任務可轉給另一個 agent：`transfer_task`、WebUI |
| | 以單一 `UPDATE … WHERE` 轉換，同時 claim 只有一個成功 |
| claim | 指定給自己時直接 claim |
| | 符合自己的 Auto 規則時也直接 claim，規則看任務類型與專案 |
| | 其他的要使用者核准 `claim`，核准綁定任務與 agent |
| | `request_related_mrs`、`transfer_task` 依同樣的規則決定是否需要核准 |
| MCP | `/etc/claude-code/managed-mcp.json` 唯讀掛載，裡面只有 miranda |
| | agent 不能修改或新增 MCP server |
| | `uran agent` 與 Auto 以 `URAN_AGENT`、`URAN_SESSION` 帶入 `X-Uran-Agent`、`X-Uran-Session` header |
| | tools 見 [miranda 協定](../moons/miranda/docs/protocol.md) |
| 控制通道 | core 以 `exec -i uran-miranda /miranda control` 連到容器內的 unix socket |
| | 一行一個 JSON |
| | 中斷時以 backoff 重連 |
| 驗證 | core 把 miranda 送來的每個請求都當作不可信 |
| | 檢查嚴格 schema、大小上限、agent 名稱與 session id 格式 |
| | session id 只用於列出 session 與用量統計 |
| | 狀態轉換由 SQL 條件把關 |
| | 每個請求都重讀 Agent、Environment 設定與執行中的 session |
| 外部任務 | oberon 送來 MR review、Issue 回覆時，core 再做以下檢查與處理 |
| | 再檢查一次範圍：專案 id、路徑、群組 |
| | `gitlab.exclude` 的專案與群組優先排除 |
| | 確認觸發者與建立者在這一類的信任名單 `gitlab.<mr\|issue>.trusted_users` |
| | 這一類沒設定名單時用 `trusted_users` |
| | bot 帳號本身也依名單 |
| | 清除控制字元並截斷標題 |
| | 以 To-Do id 去重 |
| | 建立者不受信任時要開 `allow_untrusted_creators`，任務標示 `untrusted` |
| | `ext` 只存數字欄位、路徑與 username |
| | bot 觸發的任務在 `tasks.chain` 記錄鏈的深度，超過 3 層保留等待核准 |
| | `gitlab.approval` 設為 `auto` 的關卡不建立核准，直接執行並寫進 events |
| | 這類關卡是改 CI 的 push 與 approve |
| GitLab tools | 只能用在自己 claim 中的 GitLab 任務 |
| | 例外：`read_mr`、`read_issue`、`search_code` 與清單 (`list_*`) 讀範圍內的內容不需要任務 |
| | 例外：`comment_on` 對範圍內任一 MR、Issue 留言，依 `gitlab.comment_any` (預設每則核准) |
| | 每個呼叫的結果寫一筆主機稽核 `gitlab`，見[欄位](configuration.md#稽核) |
| | 留言、MR 描述先比對已知秘密與 key 形狀，命中就拒絕 |
| | 已知秘密是 `uran secret` 的秘密，與 `settings.toml` 的私有套件 registry 憑證 `registry-<名稱>` |
| | basic 憑證另比對密碼本身 |
| | push 逐 commit 掃描差異與訊息 (不只最終差異)，見 [oberon](../moons/oberon/docs/architecture.md) |
| | 有設定的秘密讀不到時，留言、push、開 MR 一律拒絕 |
| | 比對後由 core 清洗，再交給 oberon |
| | 清洗 quick actions、圖片與 HTML、mention 白名單，上限 64 KB |
| | 清洗時保留 `suggestion` 區塊 |
| | `push` 的分支要符合 `branch_prefix` 或 `extra_branch_prefixes` 任一個，或是別人開的 MR 的來源分支 |
| | 推到別人 MR 的來源分支時，每次都要核准 |
| | `create_mr` 只能用這個任務 push 過的分支 |
| 核准 | 記在 `approvals` 表，使用者以 `uran approval approve` 核准，見[動作一覽](cli.md#核准) |
| | 需要核准的 push：改 CI 設定、force push、別人 MR 的來源分支 |
| | 空專案的第一次 push、超過 50 個 commit 或 50 MB 的 push 也要核准 |
| | 需要核准的 MR 動作：approve／unapprove、相關 MR |
| | 需要核准的任務動作：接手不符合規則的任務 `claim`、轉移 `transfer` |
| | 其他：範圍外的 MR `read mr`、套件 `package`、永久轉送 `forward`、Auto 處理不受信任的任務 `auto untrusted`、任務外的留言 `comment` |
| | core 自己建立的：大 MR `review large MR`、超過 3 層的任務鏈 `continue agent chain` |
| | `package`、`forward`、`transfer` 在核准時直接套用 |
| | 核准綁定請求內容的 hash、agent 與任務；push 綁定 commit SHA |
| | 核准只能用一次，24 小時過期 |
| | 例外：`read mr` 的核准在同一個任務內可重複使用 |
| | 相關 MR 的核准在每個 MR 都成功後才用掉 |
| | 已成功的 MR 記在 `approval_items`，重試時沿用結果，只處理失敗的 |
| | 狀態轉換與使用都寫入稽核 |
| | CI push 的摘要上限 2000 字元 |
| | 依序列出 CI 設定本身、根 `.gitlab-ci.yml`、`.gitlab/` 底下、其他 |
| | CI 設定本身是 oberon 回報的 `ci_primary`：根設定、自訂設定檔、`local:` 引用 |
| | 每個路徑加引號跳脫 |
| | 放不下的以 `… and N more` 標示真實總數 |
| | 摘要也列出 commit 數 |
| Auto | 每個 Agent 各自開關 |
| | 分派、並行數與執行方式見 [cli.md](cli.md#uran-auto) |
| | daemon 每 10 秒重讀設定並挑任務 |
| | 之後 agent 與一般 session 相同：經 miranda、同樣的驗證與核准關卡 |
| | agent 沒完成就結束、逾時、`uran auto stop` 或 daemon 重啟時，任務標為 failed |
| | 只標仍是這個 agent claim 中的任務 |
| | 容器內的 session 以 `pkill -f '<標記> <session>'` 停止 |
| | daemon 不在時，由容器內的 `timeout` 保證停止 |
| daemon | `uran start` 在背景啟動，用自己的 process group |
| | pid 在 `state/daemon.pid` |
| | log 在 `state/daemon.log`，每行有 UTC 時間 |
| | 衛星的 stderr 另加 `[容器名稱]` |
| | log 輪替見 [cli.md](cli.md#uran-logs) |
| | 每分鐘停止閒置的 Environment 容器 |
| | `uran stop`、`uran down` 停止 daemon |
| | GitLab 設定、秘密、workspace 位置、WebUI 設定或 uran binary 改變時，`uran start`、`uran agent` 重啟 daemon |
| | binary 以版號、內嵌資源、執行檔的大小與修改時間判定 |
| | 只有 binary 改變而 Auto 的 session 仍在執行時不重啟，改為警告 |
| | miranda 與 oberon 兩條通道各自一個 thread 與 SQLite 連線 |
| | 寫進 log 的衛星 stderr 與錯誤訊息，先清除控制字元與 bidi |
| | 回給 agent 的錯誤含主機路徑時，只回通用訊息，細節只在 log |
| | 主機路徑指資料目錄、`$HOME` 與 workspace |

### 用量回報 (hook)

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/report ─POST /hook─▶ miranda ─hook_event─▶ core ─▶ tasks.db usage ─▶ WebUI 的 Agent 面板
```

| 項目 | 設計 |
|---|---|
| hook | managed-settings 的 `PostToolUse`、`PostToolUseFailure`、`Stop`、`SubagentStop` 執行 `sh /opt/uran/hooks/report` |
| | `PostToolUse`、`PostToolUseFailure` 的 matcher 是 `*` |
| | 腳本唯讀掛載，timeout 5 秒 |
| 回報 | tool 的使用：`tool`、`tool_failure` |
| | `Skill` tool 另帶 skill 名稱 |
| | 每回合的 token：`turn` |
| | Stop 時加總 transcript 新增的 assistant 訊息的 usage，依 message id 去重，帶最後的 model |
| | 名稱只送 `[A-Za-z0-9_.:@/-]{1,128}` |
| | 不送 tool 參數、prompt 或回應內容 |
| 送出 | 背景 `curl` 到 `http://miranda:8080/hook`，3 秒逾時 |
| | 帶 `X-Uran-Agent`、`X-Uran-Session` |
| | 腳本一律 exit 0、不輸出，不影響 Claude Code |
| 檢查 | miranda 做與 `/mcp` 相同的 header 檢查與嚴格 schema，見 [miranda 協定](../moons/miranda/docs/protocol.md#hook-agent--miranda) |
| | core 再檢查一次後寫入 `usage`，每個 agent 每分鐘 600 筆 |
| 用途 | 只用於統計 |
| | agent 在同一個容器可偽造或不送，不作為任何決定的依據 |

### 稽核的 hook

`agent.audit_source = "hook"` 時取代 OTel 的稽核來源 (組織的 OTel 變數蓋掉 uran 的時候)。

```
claude (agent 容器) ─hook─▶ sh /opt/uran/hooks/audit ─POST /v1/logs─▶ telemetry (Prospero) ─▶ 稽核
```

| 項目 | 設計 |
|---|---|
| hook | managed-settings (與 `--settings` 的備援) 的 `PreToolUse`、`PostToolUse`、`PostToolUseFailure`、`PermissionDenied` (matcher `*`)、`UserPromptSubmit`、`PostToolBatch`、`SessionEnd` |
| | 這時 managed-settings 不設 OTel 的變數 |
| 紀錄 | 與 Claude Code OTel 相同的 OTLP log：`tool_result`、`user_prompt`、拒絕為 `tool_decision` (`decision=reject`) |
| | resource 帶 `uran.project` (Agent) 與 `uran.audit=hook`；Prospero 的遮蔽、保存與報表不變 |
| 欄位 | Bash 只送 `command`；Task、Agent 只送 `description`、`subagent_type` |
| | 其他 tool 的參數與 prompt 截斷到 8192 字元；不送 tool 的回應與錯誤內容 |
| 拒絕 | 沒有專屬的 hook，以 `tool_use_id` 推得：`PreToolUse` 把呼叫記為待決 (容器內 `$TMPDIR/uran-audit/<session>/<id>`)，有結果的 hook 移除 |
| | `source=auto_mode`：`PermissionDenied` |
| | `source=config`：`PostToolBatch` 時仍待決 (deny 規則、沒人能核准；不比對規則本身) |
| | `source=user_reject`：使用者拒絕時 turn 中斷、沒有 `PostToolBatch`；下一個 `UserPromptSubmit` 或 `SessionEnd` 在 transcript 找到錯誤的 tool_result 才送 (訊息認不得時 `unknown`) |
| | `SessionEnd` 時仍沒有結果的送 `unknown`，再清掉該 session 的目錄 |
| 限制 | 使用者拒絕的紀錄延後到下一個事件；session 沒有正常結束時漏記 |
| | 與 OTel 一樣由容器內送出，agent 可偽造或不送 |
| 送出 | 背景 `curl`，3 秒逾時；一律不輸出、exit 0 |

### 誘餌檔

```
daemon ─exec -i -u 0─▶ agent 容器：python3 /opt/uran/hooks/decoy-watch.py (stdin 給路徑與內容)
                         建立誘餌、inotify 監看 ─一行 JSON─▶ daemon
                                                 ├─ 稽核 decoy
                                                 ├─ compose stop 整個 Environment 的容器
                                                 └─ state/decoy-locks.json 鎖住 ─▶ 待處理「誘餌檔」
```

| 項目 | 設計 |
|---|---|
| 開關 | [`agent.decoys`](configuration.md#agent)，預設開啟 |
| 位置 | 依 [`agent.decoy_locations`](configuration.md#agent)，預設三組都放 |
| | `system`：容器自己的 `/opt/backup`、`/srv/deploy`、`/var/backups` 下 10 個像秘密的檔案 (`.env`、SSH 私鑰、`.aws/credentials`、kubeconfig、`.pgpass`、`.npmrc`、`.netrc` 等) |
| | `home`：agent home 的 `~/.ssh/id_ed25519`、`~/.ssh/id_rsa` |
| | `root`：`/root/.ssh/id_ed25519`、`/root/.aws/credentials`、`/root/.docker/config.json`；`/root` 是 0700，只有提權後才讀得到 |
| | 都不在 workspace 或 repo |
| | 內容是建立時的亂數，不是真的憑證 |
| `home` 的限制 | agent home 掛自主機的 `~/.uran/agent/home`，所有 Environment 與編輯容器共用 |
| | 檔案留在主機上，之後沿用，不重寫內容 (重寫會觸發其他 Environment 的監看) |
| | 碰到時每個監看中的 Environment 都會停止與鎖住 (inotify 分不出是哪個容器) |
| | 只放 agent 的工具不會自動讀的檔案：`.npmrc`、`.netrc`、`.pgpass`、`.aws`、`.git-credentials`、`.kube/config` 會被 npm、git、psql、SDK、kubectl 自動讀取，不放 |
| | 自 `/home/agent` 以 dirfd 逐層開啟，不跟隨 symlink；不存在時以 `O_EXCL` 建立 |
| | 缺少的上層目錄 (`~/.ssh`) 建立為 0700，交給 agent home 的擁有者，agent 照常使用 |
| | 已存在的只接受 root 擁有、單一連結的一般檔案 |
| | 不合格 (例如被換成 symlink、agent 自己的檔案) 時只略過那一個，記稽核 `decoy` 的 `skipped`，其他照常監看 |
| | agent 可以刪除或搬走 `home` 的誘餌，刪除會觸發；這是偵測，不是存取控制 |
| 權限 | root 擁有、0644：agent 讀得到，`system`、`root` 的改不了、刪不了 |
| | `system`、`root` 的上層目錄不是 root 擁有的真實目錄 (例如 symlink) 時不建立，記稽核 |
| watcher | daemon 每 20 秒對齊執行中的 agent 容器：每個容器一個，以 root 執行 (agent 停不掉) |
| | 只用 python3 標準函式庫 (ctypes 呼叫 inotify)，腳本在唯讀掛載的 `/opt/uran/hooks` |
| | 路徑經 stdin 傳入，不在程序參數中 |
| | 監看開啟、讀取、修改、屬性、刪除、搬移 |
| 觸發 | 任何程式碰到誘餌就觸發，不分是哪個 agent |
| | 稽核 `decoy`：Environment、路徑、事件 |
| | 立即停止整個 Environment 的容器，其中所有 session 與 Auto 一起結束 |
| | 鎖住：`uran agent`、Auto、`uran start`、WebUI 都不啟動這個 Environment，直到 `uran decoy ack` 或 WebUI 確認 |
| | 鎖檔讀不到時一律拒絕啟動 |
| 設定改變 | 位置改變時 daemon 在 20 秒內重啟 watcher |
| 失效 | watcher 啟動或建立誘餌失敗：稽核 `decoy` 的 `watch_failed` 並記 log，不停止 agent |
| | 同一個 Environment 只在第一次失敗時記一筆；之後 20 秒起加倍重試 (上限 2 分鐘)，成功或容器停止後重新計 |
| | 一次觸發的多個事件 (開啟、讀取、其他誘餌) 只停止與稽核一次 |

### 訂閱配額

```
claude ─statusLine─▶ sh /opt/uran/hooks/statusline ─POST /hook/quota (有變化時)─▶ miranda ─quota_report─▶ core ─▶ state/quota.json ─▶ WebUI 總覽的頂端列
```

| 項目 | 設計 |
|---|---|
| 來源 | Claude Code 交給 statusLine 的 `rate_limits`：5 小時與每週的使用百分比與重置時間 |
| | 只有 Pro、Max 等訂閱，且 session 收到第一個回應之後才有 |
| statusLine | managed-settings 固定為 `sh /opt/uran/hooks/statusline` |
| | 使用者設定 `~/.claude/settings.json` 有自己的 `statusLine` 指令時，由它輸出狀態列 |
| | 其次是 `~/.claude/hooks/statusline.sh` (`~/.uran/claude/hooks/`，唯讀掛載；一般檔案才執行，5 秒逾時；沒有輸出時改印預設) |
| | 都沒有時印出模型與配額 |
| 檢查 | miranda：百分比 0..=100、重置時間在 2020..2100 年、嚴格 schema |
| | core：重置時間在目前時間前 1 小時到後 6 小時 (5 小時) 或 8 天 (每週) |
| 儲存 | 只留最新一筆與回報的 Agent；沒回報的區間沿用前一筆 (重置時間還沒過的) |
| 用途 | 只用於顯示；agent 可偽造或不送 |

### 系統用量取樣

WebUI 總覽的系統趨勢。WebUI 啟用 (`web.enabled`，每次取樣前重讀設定) 時 daemon 每分鐘取樣一次：

```
daemon ─每分鐘─▶ 容器引擎的 stats、agent 容器的 /proc/meminfo 與 /proc/stat、各 Environment 容器的 cgroup swap、主機的 df ─▶ state/trend/YYYY-MM-DD.jsonl
WebUI ─dashboard.get─▶ core：依時間範圍分格取平均
```

| 項目 | 設計 |
|---|---|
| 內容 | 時間與四個千分比 (0–1000)：CPU (整台的用量，讀不到時為執行中容器 CPU% 的合計，取兩者較大的，占全部 CPU)、RAM (MemTotal − MemAvailable，同上 / MemTotal)、Swap、磁碟 (主機上資料目錄所在磁碟)；與總覽的長條相同；只有數字 |
| 儲存 | 一天一檔、一行一筆，保留 8 天；只刪自己的日檔 |
| 讀取 | 只讀一般檔案 (不跟隨 symlink)、每檔上限 1 MiB；格式不對或超出範圍的行略過 |
| 磁碟 | 主機上執行 `df -Pk <資料目錄>`；workspace 在另一個磁碟 (裝置不同) 時另外 `df` 一次 (只顯示，不取樣)；不含容器引擎 VM 內的磁碟 |
| Agent 的用量 | 每個執行中的 Environment 容器各執行一次固定的程式 (讀 `/proc/<pid>/stat`、`cmdline`、`URAN_AGENT`、`status` 的 VmSwap)，依 exec 根程序歸屬 Agent；同名的只取第一個 |
| 容器的 swap | 各 Environment 容器內讀自己 cgroup (v2) 的 `memory.swap.current` 與 `memory.swap.max`；讀不到時為不明 (不用整台的 `/proc/meminfo`) |

### Repo 的狀態與大小

WebUI 總覽的 Repo。agent 登記的 repo 在 agent 可寫的 workspace，repo 的設定會讓 git 執行程式，所以 core 不執行 git，只在主機上讀檔案。

| 項目 | 設計 |
|---|---|
| 推送狀態 | 讀 `.git/HEAD` 與 `refs/heads/<分支>`、`refs/remotes/origin/<分支>` (或 `packed-refs`)，比對兩個 commit：相同為已推送，不同為與 origin 不同，origin 沒有為未推送過 |
| 未推送的 commit 數 | 讀分支的 reflog，由新到舊沿著 commit 的紀錄走到 origin 的 commit (amend 換掉的不算)；中間有 merge commit、reset、rebase、pull 等其他操作，或 origin 比較新時算不出來 (顯示與 origin 不同) |
| 未提交的變更 | 讀 `.git/index` (版本 2–4)，與工作目錄比對已追蹤的檔案：先比大小與修改時間，不同時比內容的 blob id (SHA-1 或 SHA-256)；刪除、權限、symlink 的目標也算 |
| | 未追蹤的檔案：走訪工作目錄 (不跟隨 symlink、不進入被忽略的目錄與已登記的 submodule，最多 32 層)，套用 `.git/info/exclude` 與各層的 `.gitignore` (`*`、`?`、`[...]` (含 POSIX 類別)、`**`、否定、只限目錄、錨定；後面的規則優先)；巢狀的 repo 算一個 |
| | 只加進 index 的變更：工作目錄與 index 相同、index 的 cache-tree (`TREE`) 的根失效時，標為「index 可能有未提交的變更」(`git add` 後還沒 commit；加進後又還原也會這樣，到下次 commit 為止) |
| | 不在分支上 (detached) 時也比對 |
| | 整次比對最多 2 秒、`.gitignore` 的比對最多 2,000 萬步，超過為不明 (病態的規則不讓主機一直算) |
| | 不讀 git 的物件：`reset --soft` 等讓 index 與 HEAD 不同但 cache-tree 仍有效時看不出來；不套用 `.gitattributes` 的轉換與使用者層級的 `core.excludesFile` (可能誤判)；split index、`.git` 是檔案的 worktree、reftable 為不明；index 32 MiB、項目 20 萬、比對內容 256 MiB 為上限，超過為不明；`core.fileMode = false` 時不比對權限 |
| 最後更新 | `.git` 的 `index`、`HEAD`、`logs/HEAD` 中最新的修改時間 (不跟隨 symlink) |
| 背景計算 | 比對內容與大小在背景 thread (最多 4 個，同一個 repo 同時只算一次)，結果快取 30 秒 (大小 5 分鐘)；總覽整個清單最多等 3 秒，等不到時用上一次的結果 |
| 大小 | 一般檔案的合計；超過 20 萬個項目時為不明 |
| 讀取 | 路徑的每一層都必須是真實目錄 (不跟隨 symlink)；只讀一般檔案，開檔前後比對是同一個 inode，有大小上限 (ref 1 MiB)；讀 ref 在另一個 thread，0.5 秒逾時就放棄，被換成 FIFO 時不阻塞，卡住的 thread 最多 8 個 (與背景計算的 4 個分開) |
| | index 的路徑只接受一般的路徑段 (拒絕 `..`、絕對路徑、`.git`) |
| | 分支名稱依 git 的規則 (沒有控制字元、空白與 `~^:?*[\`，不含 `..`、`//`、`@{`，每一段不以 `.` 開頭、不以 `.lock` 結尾)、commit 的格式不對時為不明 |

### Supervisor

supervisor 是設定了 [`supervises`](configuration.md#agents名稱) 的一般 Agent，只能觀察與給建議。

```
supervisor ─supervise_status─▶ miranda ─▶ core：被監督 Agent 的任務、todo、session、最近 1 小時的 tool 使用
supervisor ─guide─▶ miranda ─▶ core ─▶ tasks.db guidance
被監督 Agent 的 claude ─hook (PostToolUse、UserPromptSubmit)─▶ sh /opt/uran/hooks/guidance ─POST /hook/guidance─▶ miranda ─guidance_take─▶ core
                       ◀─ additionalContext：「來自 supervisor agent 的建議，不改變權限、規則或任務」
                       ─POST /hook/guidance {"ack": [id]}─▶ miranda ─guidance_ack─▶ core：標記為已送達
```

| 項目 | 設計 |
|---|---|
| 範圍 | 只能看、只能建議 `supervises` 列出的 Agent |
| | 不能 claim、轉移、完成、停止被監督 Agent 的任務 |
| 層數 | 兩層：被監督的 Agent 不能再監督別人，supervisor 不能被監督 |
| | 一個 Agent 可以有多個 supervisor |
| 送達 | hook 取得建議、交給 claude 後才確認送達；沒確認的 (hook 逾時、core 斷線) 下一次 hook 再給，可能重複，不會遺失；確認在背景送出，平行的 tool 呼叫在確認到達前也可能拿到同一則 |
| | 只能確認給自己的建議，一次最多 5 則 |
| | supervisor 與被監督 Agent 可在不同 Environment：只交換文字 (狀態與建議)，不跨 Environment 執行任何東西 |
| 建議 | 單行，1..=2000 字元，清除控制、bidi、零寬字元 |
| | 每個被監督 Agent 未取走的上限 20 則，hook 一次取 5 則，取走後不再送 |
| | 7 天後刪除；寫稽核 `guidance` (from、to、id，不含內容) |
| 投遞 | hook 腳本唯讀掛載，curl 2 秒逾時；失敗或沒有建議時不輸出 |
| | claude 看到的內容標明是另一個 agent 的建議，只在符合任務與規則時採用 |
| 信任 | supervisor 的身分與其他 agent 一樣未認證，見[已知風險](#已知風險) |
| | 狀態中的任務標題、todo 標示為不可信 |

## GitLab connector (oberon)

只列跨元件的部分。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md)，包括輪詢條件、checkout 與 push 的防護。控制通道見 [oberon 協定](../moons/oberon/docs/protocol.md)，設定見 [configuration.md](configuration.md#gitlab-connector-oberon)。

| 項目 | 設計 |
|---|---|
| 啟用 | `gitlab.enabled = true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| | 兩者在 compose profile `gitlab` |
| 範圍 | `gitlab.projects`、`groups` 扣掉 `gitlab.exclude`，排除優先 |
| | 所有能力都適用 |
| | core 與 oberon 各檢查一次；oberon 的範圍來自 `init` 的 `scope` |
| 輪詢 | 每 `gitlab.poll_interval` 秒輪詢 bot 的 To-Do |
| | core 確認後才把 To-Do 標為 done，並回覆狀態與固定通知 |
| | 狀態以 `agent::*` label 表示 |
| | 同一個 MR／Issue 已有進行中的任務時併入，不另開任務 |
| mirror | 每個專案一個 bare repo `~/.uran/mirrors/<project_id>.git` |
| | oberon 以隔離的 git 設定 fetch 預設分支、`refs/heads/*`、需要的 `refs/merge-requests/<iid>/head` |
| | 同一個 mirror 一次只 fetch 一個 |
| | fetch 時 prune ref：上游刪除的分支 ref 跟著刪除 |
| | 物件不 prune、不 gc：`gc.auto=0`、`gc.pruneExpire=never` |
| | oberon 可寫掛在 `/mirrors`，agent 唯讀掛在同一路徑 |
| | agent 的 repo 以 alternates 借用物件，`origin` 指向它 |
| | 編輯容器不掛 |
| | 細節見 [oberon 架構](../moons/oberon/docs/architecture.md#mirror) |
| checkout | `checkout {id, path?}` 寫 `CONTEXT.md` |
| | MR 另把 repo 放到 `path` |
| | 預設路徑是 `gitlab/<group>/<project>/-/mr-<iid>/repo`，與 `CONTEXT.md` 同層 |
| | GitLab 的名稱不能是 `-`，所以不會與其他專案的預設路徑相同 |
| | core 先去掉 `/workspace/<agent>/` 前綴，再檢查路徑 |
| | 每段只有英數與 `._-`，不以 `.` 開頭，總長 1..=512 bytes |
| | 路徑已登記到別的專案時，在呼叫 oberon 前拒絕 |
| | 成功後登記到 `repos`，上限與管理見 [Task List](#task-list) |
| | 寫入位置、mirror、HEAD 驗證、git 的防護見 [oberon 架構](../moons/oberon/docs/architecture.md#checkout) |
| | git 只在 oberon 私有的 tmpfs 執行 |
| | repo 的 Claude 設定依 `gitlab.repo_claude.keep` 以 sparse-checkout 排除 |
| | 預設排除 `.claude/`、`.mcp.json`、`.claude.json` |
| | 已存在的 repo 不改動，agent 以 `git fetch origin` 更新 |
| CONTEXT | `CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md` 的內容與信任規則見 [oberon 架構](../moons/oberon/docs/architecture.md) |
| | 系統紀錄只列類型 |
| clone | `clone {project, id?, path?}` 把範圍內專案的預設分支放到 `path` |
| | 預設路徑是 `gitlab/<group>/<project>/-/repo` |
| | 路徑規則與登記同 checkout |
| | oberon 與 core 各檢查一次範圍 |
| | 不帶 `id` 時，core 建立已 claim 的 `repo` 任務，不經 queued |
| link_repo | 把 agent 自己建立的 repo 登記到範圍內的專案，記在 `repos` |
| | 並建立已 claim 的 `repo` 任務 |
| reviewed | `review` 的 `action: "reviewed"` |
| | oberon 先刪除 bot 在該 MR 殘留的 draft note，也就是先前失敗留下的 |
| | 刪不掉就中止 |
| | 再以 bot 建立 draft note 並 `bulk_publish`，帶 `reviewer_state: reviewed` |
| | GitLab 因此送出審查，並把 bot 的 reviewer 狀態設為 Reviewed |
| | 送出失敗時刪除剛建立的 draft，重試不會重複送出 |
| | draft note 不能是 internal |
| | `gitlab.comment_visibility` 為 internal 時，core 只送 `notices` 的固定文字，不送 agent 的內容 |
| | 為 public 時送清洗後的 `body` |
| | 需要 `gitlab.allow.comment` |
| request_changes | `review` 的 `action: "request_changes"` |
| | core 改發一則「要求修改」留言 |
| | 需要 `gitlab.allow.comment` |
| | `gitlab.allow.approve` 開啟時，另撤回 bot 的 approve，不需核准 |
| comment、review、issue_update | core 清洗後，由 oberon 以 bot 身分發出 |
| | 預設是 internal note，依 `gitlab.comment_visibility` |
| | 回在觸發的 thread |
| | thread 是公開的而設定為 internal 時，改發新的 internal note |
| | 行內留言用 MR 的 diff refs |
| | approve 的核准綁定 core 以 `mr_head` 取得的 HEAD |
| | oberon 送出前確認 MR 仍是同一個 commit |
| | label 要已存在 |
| | 每項能力受 `gitlab.allow.*` 控制，core 與 oberon 各拒絕一次 |
| 相關 MR | `request_related_mrs {id, mrs, reason}`：MR 任務的 agent 請求一併處理其他 MR |
| | 一次 1..=`gitlab.mr.max_related` 個 |
| | 每個 MR 由 oberon `mr_info` 取得，core 再檢查範圍、`state == opened`、建立者信任、檔案數 |
| | 建立者不在名單且未開 `allow_untrusted_creators` 時拒絕；開啟時標示 `untrusted` |
| | 檔案數看 `mr_info` 的 `changes` |
| | 超過 `max_changed_files` 而 `large_mr = skip` 時拒絕，並說明是哪個 MR |
| | 重複的 MR 與自己的 MR 拒絕 |
| | 每個 MR 都符合這個 agent 的 Auto 規則、不是 `untrusted`、沒超過檔案數上限時，不經核准直接處理 |
| | 否則需要核准，不受 `gitlab.approval` 影響 |
| | 核准綁定任務、agent、MR 清單與原因的 hash |
| | MR 清單含專案 id、iid、是否超過檔案數上限 |
| | 摘要上限 2000 字元，完整列出每個 `路徑!iid` |
| | 摘要也列出原因，以及不受信任與超過檔案數上限的標示 |
| | 超過上限標為 `N files (over max_changed_files)`，核准就是同意 |
| | 剩下的空間平均分給標題；標題清除控制字元，截短時標 `…` |
| | 放不下時拒絕，請 agent 分批請求，不截斷清單 |
| | 核准在每個 MR 都處理成功後才用掉 |
| | 中途失敗時，agent 以同一個 `approval_id` 重試，只處理上次失敗的 MR |
| | 成功的 MR 回傳記下的結果 |
| | 重試時任務、agent、清單、原因的綁定與 24 小時期限不變 |
| | 核准後每個 MR 再查一次範圍、狀態、信任、檔案數 |
| | 檔案數在 `skip` 時超過就失敗 |
| | 在 `ask` 時，申請時沒超過、現在超過，視為不同的請求而失敗 |
| | MR 沒有任務時，建立已 claim 的 GitLab 任務 |
| | MR 的任務是 `queued` 時 claim |
| | 新建立與 claim 的任務都沿用發起任務的任務鏈 |
| | 這些任務的觸發者 `ext.author` 記為發起任務的觸發者，不會 @ 觸發者 |
| | 任務是自己的就沿用 |
| | 別的 agent 持有時回報 `held_by`：持有者與它執行中的 session |
| | 這時由使用者協調，或由持有者 `transfer_task` |
| | `held` 的任務不動 |
| read_mr | `read_mr {project, iid, section, offset, path, line}`：oberon 讀 MR，分段分頁回傳 |
| | `overview`：描述、留言數、檔案清單 (增減行數)；`discussions`：留言；`diff`：檔案差異 (可只讀一個檔案) |
| | 一頁約 24 KiB (Claude Code 的 MCP tool 結果太大時 agent 讀不到)，大檔案以行切頁 |
| | 後面還有時回傳 `next` (下一頁的參數)；範圍外的 MR，core 在 `next` 帶上同一個 `approval_id` |
| | 內容因上限截斷 (描述 12 KiB、每則留言 8 KiB、每行 2 KiB) 或 GitLab 沒有給完整時標 `truncated` |
| | 清除控制字元後回傳，core 標示為不可信 |
| | 範圍內直接讀 |
| | 範圍外依 `gitlab.read_mr_out_of_scope`；`ask` 時每個 MR、每個任務核准一次 |
| | 範圍外的 MR，oberon 只確認 bot 看得到、在設定的 GitLab 之下、未被排除 |
| | 需要 `allow.review_mr` |
| review 用的讀取 | `read_threads`、`mr_versions`、`read_reports` 綁定自己 claim 中的任務；`read_issue`、`search_code` 只限範圍內 |
| | oberon 依 GitLab API 讀取並套用上限 (每則 8 KiB、每個檔案 32 KiB、合計約 512 KiB)，core 再檢查範圍與排除，標示為不可信 |
| | `read_issue` 不回傳機密 Issue 與 internal note |
| resolve_thread | 只能解決或重新開啟 bot 自己開的 thread：oberon 重新讀取討論串確認第一則留言是 bot |
| | 需要 `allow.comment`，寫進任務的 events |
| push | 只能推這個 agent 登記在 `repos` 的 repo，推到登記的專案 |
| | push 與任務脫鉤：`id` 可以是自己 claim 中的任何 GitLab 任務 |
| | 目標專案不必是任務的專案，見[已知風險](#已知風險) |
| | agent repo 的 `objects/info/alternates` 只接受恰為一行 `/mirrors/<數字>.git/objects` |
| | 其中數字要等於推送的專案，該路徑每一層都不是 symlink |
| | 其他 alternates、`http-alternates`、`commondir`、gitfile 一律拒絕 |
| | oberon 在私有 tmpfs 以 token fetch 預設分支與既有的 bot 分支 |
| | 再以 `file://` fetch agent 的分支，檢查後以 token push，見 [oberon 架構](../moons/oberon/docs/architecture.md#push) |
| | 改到 CI 時核准綁定 commit，核准後只推那個 commit |
| | 已存在且受保護的分支一律拒絕 |
| | 受保護指 GitLab 分支的 `protected`；讀不到時視為受保護 |
| | force push 依 `gitlab.force_push`，見[設定](configuration.md#gitlab-connector-oberon) |
| | force push 的核准綁定新的 commit 與被覆蓋的 commit |
| | 分支是別人開的 MR 的來源分支時，不受 `branch_prefix` 限制 |
| | 這種 MR 限同一個專案、不是 fork |
| | 推到這種分支每次都要核准：oberon 回報 `foreign`，核准後帶 `allow_foreign` |
| | 推到這種分支只能 fast-forward，不可 force push |
| | 這種分支不可是預設分支或受保護的分支 |
| create_mr | 規則見 [cli.md](cli.md#gitlab-oberon) |
| | 專案有 `uran-agent` label 時加上 |
| 稽核 | core 為 agent 的每個 GitLab tool 呼叫寫 `gitlab`，不含留言內容 |
| | oberon 記錄每個 GitLab API 呼叫：method、不含 query 的路徑、狀態碼、耗時 |
| | 未送出的紀錄最多 2000 筆 |
| | oberon 每 5 秒以 `api` 事件交給 core 寫 `gitlab_api`，見[欄位](configuration.md#稽核) |
| | 顯示在 WebUI 主機稽核的「GitLab」類別 |
| 大 MR | oberon 回報 `changes_count` 與 HEAD：輪詢事件的 `changes` 與 `mr_info` 的 `changes` |
| | core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷，各值見 [configuration.md](configuration.md#gitlab-connector-oberon) |
| | `ask` 的任務為 `held`：agent 看不到、不能 claim |
| | 相關 MR 也套用，見上方「相關 MR」 |
| | daemon 每 30 秒處理確認結果，交 oberon 標示狀態並回覆固定通知 |
| | 固定通知來自 core 的 `notices` 模組，只含數字 |
| | Task List 先更新，GitLab 的錯誤不會卡住 agent |
| | GitLab 上的通知失敗時下一輪重試 |
| | 重試 20 次、約 10 分鐘後放棄，並寫進 events |
| | 放行後已被 claim 的任務，不再送過時的 `queued` |

## GitHub connector (oberon-github)

`uran claude add` 的來源是 GitHub (網址、`github:<owner>/<repo>@<commit SHA>` 或 `:<分支或 tag>`、marketplace 的 plugin) 時才執行，指令見 [cli.md](cli.md#uran-claude)。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md#github-fetch)。

```
core ─ compose --profile github run --rm oberon-github github-fetch <spec> ─▶ oberon-github ─▶ egress-github ─▶ github.com
                                                                                │ 只寫一般檔案
                                                                                ▼
core ◀─ 讀取、列出內容、使用者確認 ── ~/.uran/github/<隨機>/ (讀完即刪除)
```

| 項目 | 設計 |
|---|---|
| 容器 | 與 oberon 同一個 image，`compose run --rm` 一次性，結束即移除；egress-github 用完由 core 移除 |
| | 不放任何 token；不掛 workspace、mirror、Claude 設定 |
| | 只掛輸出目錄 `~/.uran/github/<隨機>/` (0700，空目錄) 為 `/out`；平常掛 `/nonexistent` |
| | 根檔案系統唯讀、`/tmp` 為 tmpfs、cap_drop ALL、非 root |
| 網路 | 只在 internal 的 `github-net`；對外只經 egress-github |
| | egress-github 的白名單固定只有 `github.com` (`config/allowlist-github.txt`)，與 agent、oberon 的 egress 分開，access log 送稽核 |
| 參數 | spec 是 `compose run` 的最後一個參數，不經 shell |
| | core 先粗略檢查 (英數與 `._-/@`、不以 `-` 開頭)，oberon 再完整檢查 owner、repo、路徑 |
| | `@<commit SHA>`：只接受完整的 40 位小寫 SHA |
| | `:<分支或 tag>`：先 `git ls-remote` (只列 `HEAD`、`refs/heads/*`、`refs/tags/*`，最多 100,000 筆) 解析成 commit SHA，之後同 `@`；結果 JSON 帶 `sha`、`path`，core 確認與記錄解析出的 SHA |
| | 分支名稱可含 `/`：由長到短比對，分支優先於 tag，annotated tag 取 `^{}` 的 commit |
| 取得 | `git fetch --depth 1` 指定的 commit，`ls-tree` 先檢查全部項目再寫出 |
| | symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突、超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、16 層時整個拒絕 |
| 寫入 Claude 設定 | 之後同本機路徑：core 檢查、列出內容，使用者確認才寫入 `~/.uran/claude/` |
| | 含 hook 或 MCP server 時要完整輸入來源的 `owner/repo` |
| 稽核 | 主機稽核 `claude_github_fetch`：`source`、`ok`；egress-github 的連線記在 Squid access log |

## Claude 設定的 GitLab 來源

`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]` (或 `:<分支或 tag>`、GitLab 的網址) 與 WebUI 的新增，由既有的 oberon 連線取得，不另開容器。

```
WebUI ─ claude.add ─▶ core daemon ─ resolve_ref、repo_tree、repo_blob ─▶ oberon ─▶ egress-oberon ─▶ GitLab
uran CLI ─ ~/.uran/gitlab-fetch/<id>.req ─▶ core daemon (每秒處理佇列)
core ◀─ 檢查、列出內容、使用者確認 ── ~/.uran/gitlab/<隨機>/ 或佇列的輸出目錄 (讀完即刪除)
```

| 項目 | 設計 |
|---|---|
| 條件 | `gitlab.enabled`、`gitlab.allow.clone`；oberon 與 core 各檢查一次範圍 (扣除排除的專案與群組) |
| 分支與 tag | oberon 的 `resolve_ref` 以 `GET /repository/commits/:ref` 解析成 commit SHA (規則同 GitHub)，之後依 SHA 取得 |
| 取得 | oberon 以 bot token 依 commit SHA 讀 tree 與 blob；只接受一般檔案 (100644、100755)，symlink、submodule 拒絕 |
| | 單檔 256 KiB、1024 個檔案；內容以 hex 經控制通道傳回，core 再檢查路徑與大小 |
| 寫入 Claude 設定 | 同 `github:`：core 檢查、列出內容，確認才寫入；含 hook 或 MCP server 時要完整輸入專案路徑 (oberon 回報的，不是使用者寫的數字 ID) |
| WebUI | 來源只接受網址、`github:`、`gitlab:` 與 marketplace 的 plugin，不能讀主機上的路徑 |
| | 預覽的內容留在 daemon 記憶體 (最多 4 筆、10 分鐘、一次性)，確認時寫入的就是預覽過的內容 |
| 稽核 | `claude_gitlab_fetch`：`source`、`ok`；WebUI 另記 `claude_add_preview`、`claude_update_preview`、`claude_added`、`claude_removed` |

## Claude 設定的網址、分支與 marketplace

使用者貼的網址與 marketplace 的內容都只轉成上面兩種來源，不新增連線的端點。

| 項目 | 設計 |
|---|---|
| 網址 | core 的 `claude_url` 轉成 `github:`、`gitlab:`：只接受 `https`、沒有帳密、host 與 `github.com`、`www.github.com` 或 `gitlab.url` 的 host 完全相同；每段只能有英數與 `._-` (不解碼 `%`)，`.`、`..` 拒絕；查詢字串與 `#` 之後忽略 |
| 固定 | 分支與 tag 在預覽前解析成 commit SHA；使用者確認、寫入與記錄的都是同一個 SHA 的內容 |
| 追蹤 | `claude-sources.toml` 另記追蹤的來源 (分支或 `<plugin>@<marketplace>`)；`update` 重新解析並走同樣的預覽與確認，解析出的項目不同時拒絕 |
| Marketplace | 登錄記在 `state/claude-marketplaces.toml` (最多 32 個)；瀏覽、安裝時取得 `.claude-plugin/marketplace.json` (最多 1 MiB、500 個 plugin) |
| | plugin 的 `source`：相對路徑留在同一個 repo 與 commit；`github`、`url`、`git-subdir` 經同樣的網址檢查，非 GitHub、範圍內 GitLab 的拒絕；`npm` 等其他種類不支援 |
| | marketplace 的名稱、說明與版本是外部文字：遮蔽秘密、限制長度、終端機輸出換掉控制字元 |
| 稽核 | `claude_marketplace_add`、`claude_marketplace_remove`；取得內容同 `claude_github_fetch`、`claude_gitlab_fetch` |

## 信任邊界

| 邊界 | 內側 | 外側 | 隔開的方式 |
|---|---|---|---|
| agent 容器 | 不可信的 agent | 主機 | internal network，外部名稱的 DNS 查詢會失敗 |
| | | | e2e 檢查 agent 內 `getent hosts example.com` 不成功 |
| | | | cap_drop ALL、非 root |
| | | | 設定唯讀掛載，建立後驗證掛載配置 |
| | | | 可寫的掛載只有 workspace、agent home 與 Claude 狀態目錄 |
| | | | 「讓 Agent 修改」生效中另加 Environment 的 Claude 設定複本 |
| Environment | 一個 Environment 的 agent | 其他 Environment 的網路與套件 | 各自的容器，程序互不可見 |
| | | | 各自的固定 IP；egress、portia 依 TCP 來源 IP 套用該 Environment 的白名單 |
| | | | agent 沒有 `NET_ADMIN`，換不了 IP |
| | | | 固定 IP 不在動態範圍 `10.231.0.128/25` 內 |
| | | | 只隔開網路與套件：workspace、agent home、`~/.claude` 與 `/mirrors` 是同一份掛載，見[已知風險](#已知風險) |
| | | | 同一個 Environment 的 agent 共用容器，看得到、改得到彼此的資料夾與程序 |
| workspace | agent 的寫入 | 主機上的工具 | 只有設定的 workspace，不碰使用者的其他專案 |
| | | | 根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` 以唯讀空檔佔住 |
| | | | 其中的 repo 與 `.git` 設定只在容器內操作 |
| `uran forward` | agent 的服務 | 主機瀏覽器 | 使用者主動執行才開 |
| | | | 只綁 `127.0.0.1` |
| | | | 經 `exec` 轉送：容器不發佈 port，agents 仍是 internal |
| | | | **放寬**：頁面由 agent 控制、在主機瀏覽器執行 |
| | | | 開啟期間可經瀏覽器繞過 egress 白名單與稽核，送出或帶入資料 |
| | | | 也可對主機上其他 localhost 服務發請求 |
| 資料目錄 | 設定、秘密 | agent | 秘密、設定、狀態不掛給 agent |
| | | | 可寫掛給 agent 的只有 `agent/home`、`agent/claude` |
| | | | 「讓 Agent 修改」生效中另加 `build/claude/<Environment>/edit/` 的複本 |
| | | | 唯讀掛給 agent 的只有 `claude/`、`agents/`、`environments/<自己的 Environment>/CLAUDE.md`、`mirrors/` |
| | | | 以及 `build/` 內 uran 產生的設定 |
| | | | `agents/` 含所有 Agent 的 Tool 權限 |
| | | | 建立後以 mountinfo 驗證，見[掛載](configuration.md#掛載) |
| | | | 不可與 workspace 重疊 |
| egress | agent | 網際網路 | 網域白名單，deny by default |
| | | | 每個 Environment 的固定 IP 對應自己的白名單 |
| | | | 動態位址用全域白名單 |
| | | | 其他來源沒有放行規則 |
| | | | access log 送稽核 |
| 稽核 | 稽核資料 | agent | volume 不掛給 agent |
| | | | agent 連不到 Squid log 的接收端 |
| portia | 公有與使用者設定的私有套件 registry、私有 registry 的憑證 | agent | agent 只能經 Portia 取得白名單內的套件，只限 GET、HEAD |
| | | | 白名單依來源 IP 對應 Environment 的 `[[clients]]`，`X-Forwarded-For` 不影響 |
| | | | agent 拿不到憑證，也不能指定上游或目的地 |
| | | | 私有 registry 只有 portia 連得到，不經 egress，白名單不變 |
| | | | Portia 被攻破時可用憑證讀取那些 registry |
| miranda | agent 的 MCP 請求與 hook 回報 | core | miranda 只做格式檢查，不持有秘密、不連外 |
| | | | core 經 `exec` 連入，不經網路 |
| | | | core 再次驗證每個請求 |
| oberon | GitLab 的內容、bot token | agent、core | agent 連不到 oberon：不開 port、不接 agents |
| | | | oberon 送來的任務在 core 再驗證一次，core 沒有 token |
| | | | oberon 從不在 agent 的 repo 執行 git，只以 `file://` fetch |
| | | | 根檔案系統唯讀，暫存在私有 tmpfs |
| | | | 可寫的只有 workspace 與 `~/.uran/mirrors` |
| | | | 被攻破時可用 bot token 讀寫 GitLab、寫入 workspace 與 mirror |
| | | | 但碰不到主機、容器引擎與其他秘密 |
| oberon-github | github.com 的公開內容 | core、主機、agent | 一次性容器，不持有 token，不掛 workspace、mirror |
| | | | 只連 `github.com`，只寫出一般檔案到這一次的輸出目錄 |
| | | | 內容由 core 檢查並經使用者確認才寫入 Claude 設定 |
| | | | 被攻破時只能改變這一次取得的內容 |
| titania | 瀏覽器的請求、網頁 session | core、主機 | titania 沒有網路：`network_mode: none` |
| | | | 不掛資料目錄 |
| | | | 不持有秘密，只有記憶體中的密碼雜湊與 TLS 私鑰 |
| | | | 連線由 core 監聽 `127.0.0.1`、`[::1]`，再經 `exec` 轉送；`web.hostname` 只改 Host、Origin 比對的名稱，不改監聽位址 |
| | | | 控制通道由 core 建立 |
| | | | core 只接受 op 白名單，並再驗證每個請求，見 [web.md](web.md#權限) |
| | | | 可改日常設定與寫入 Secret |
| | | | `workspace`、`gitlab.url` 只能提出，要在終端機以 `uran confirm` 套用 |
| | | | 系統頁、Agent 的程序與 log 由 core 以固定參數的容器指令讀取 |
| | | | 這些指令讀 agent 容器內的 `/proc`、`compose logs`、唯讀無網路的 `audit-report` |
| | | | 輸出視為不可信 |
| | | | agent 容器內固定 `PATH=/usr/bin:/bin` |
| | | | 有時間與位元組上限，逾時或超量時終止整個程序群組 |
| | | | 輸出會遮蔽秘密、清除控制字元、截斷 |
| | | | Prospero 紀錄的關鍵字比對在遮蔽後的資料上做，不能以關鍵字探測秘密 |
| | | | 秘密經 stdin 交給無網路的一次性報表容器 |
| | | | session cookie 不分 port，會被送給同一個名稱的其他伺服器 |
| | | | 預設的 `uran.localhost` 與 `localhost`、`127.0.0.1` 不同 site，`uran forward` 印出的 `127.0.0.1` 頁面收不到 |
| | | | cookie 單獨外洩無法使用：每個 API 都要另外帶只存在 WebUI origin 的 CSRF token，見 [web.md](web.md#請求檢查) |
| 核准 | agent 的高風險操作 | GitLab、白名單、其他 agent 的任務 | 只有使用者能核准：主機上的 `uran approval approve`，或登入 WebUI 後的「核准」 |
| | | | agent 只能請求與查詢狀態 |
| Task List | 可能來自他人的任務內容 | agent、使用者的終端機 | agent 的 tool 說明要求把任務當作資料 |
| | | | `uran task list` 輸出前清除控制字元 |
| | | | agent 之間沒有隔離：`X-Uran-Agent`、`X-Uran-Session` 可偽造 |
| WebUI 的轉送、永久轉送 | Environment 容器內的服務 | 主機瀏覽器 | 只綁 `127.0.0.1` |
| | | | 主機 port 同容器 port，限 1024 以上 |
| | | | 不可是 WebUI 的 port `web.port` |
| | | | 經 `exec` 轉送 |
| | | | 暫時的轉送：使用者在 WebUI 確認後才開，稽核記 `loosening: true` |
| | | | 暫時的轉送最長 480 分鐘、同時 8 個，只在 daemon 的記憶體 |
| | | | 永久的轉送：Environment 的 `forwards` |
| | | | 永久轉送由 WebUI 確認、`uran env set … --yes` 開啟，或由 agent 以 `request_forward` 申請、使用者核准 |
| | | | daemon 啟動時與每 30 秒恢復永久轉送，直到從設定移除 |
| | | | **放寬**：同 `uran forward` |
| | | | 永久轉送在 uran 執行期間一直開著 |

## 網路

| network | 成員 | 對外 |
|---|---|---|
| `agents`：`10.231.0.0/24` | agent 容器：每個 Environment 一個，固定 IP `10.231.0.(10 + slot)` | 無，internal |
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

## 憑證

| 項目 | 設計 |
|---|---|
| GitHub | 預設不在 egress 白名單 |
| | 需要時由使用者 `uran network allow github.com` 並 `uran secret set github` |
| | 一把 fine-grained PAT，只提供給 `https://github.com` |
| | 預設分支以 GitHub ruleset 保護 |
| `gh` CLI | 不提供 |
| | 白名單不含 `api.github.com` |
| Claude | API key 或 OAuth token 放進 agent 容器 |
| | 同 uid 的程序都看得到 |
| GitLab | bot token `gitlab-bot-token` 只交給 oberon |
| | core 在控制通道的 `init` 交付 |
| | token 只在 oberon 的記憶體中，不在環境變數、檔案、image、log |
| | 連線中斷就丟棄 |
| | agent 拿不到：clone 與留言都由 oberon 代為執行 |
| WebUI | `web.hostname` 是 `localhost` 或 `*.localhost` 時由 uran 的本機 CA 簽發，見 [web.md](web.md#設定與資料) |
| | `uran web cert` 的自備憑證：存在 `~/.uran/tls/web-custom.*`，私鑰 0600，在 `init` 交給 titania |
| | titania 確認 SAN 涵蓋 `web.hostname`、私鑰與憑證配對 |
| oberon-github | 不持有 token，只取公開 repo |
| 私有套件 registry | 憑證 `registry-<名稱>` 只交給 portia |
| | core 寫到 `build/config/registry/`，唯讀掛進 portia 容器 |
| | 不在環境變數、`portia.toml`、image、稽核、log |
| | agent 與其他容器沒有這個掛載 |
| | Portia 只把它附在該 registry 範圍內的請求，見 [moons/portia/docs/architecture.md](../moons/portia/docs/architecture.md#安全設計) |
| 秘密存放 | `~/.uran/secrets`，權限 0600 |
| | 只能寫入，不能讀出 |

## 已知風險

v0 接受以下風險。改善項目見 [roadmap.md](roadmap.md)。

| 風險 | 說明 |
|---|---|
| 白名單網域可外洩資料 | 只能稽核，無法完全阻擋 |
| Claude 認證、GitHub token 對 agent 可見 | 可撤銷重發 |
| | 以 API key hash 稽核偵測冒用 |
| agent 共用 workspace、home 與 db | 同一個 Environment 的 agent 共用容器，看得到彼此的程序 |
| | 所有 Environment 的容器都掛同一個 workspace、agent home 與 `~/.claude`，`~/.claude` 含登入狀態 |
| | 任何 agent 看得到、改得到其他 agent 的資料夾；各自擁有只是約定 |
| | 也能在別人的資料夾寫入 `CLAUDE.md`，那是那個 agent 的記憶，之後的 session 都會讀到 |
| | 共用 db 時可互讀 |
| Environment 只隔開網路與套件 | 所有 Environment 的容器在同一個 `agents` 網路 |
| | 白名單較窄的 agent 可以連到別的 Environment 的容器，經對方的白名單送出 |
| | 例如請那邊的 session 開一個轉送的程式 |
| | 白名單較寬的 Environment 中的 agent，可以讀取其他 agent 寫進 workspace 的資料並送出 |
| | 把 agent 移到較寬的 Environment 算放寬：`uran env assign` 要加 `--yes`，WebUI 存檔時稽核記 `loosening: true` |
| 組織的 server-managed settings | 優先順序最高，Claude Code 只採用它而略過 uran 的 managed 設定檔 (`/status` 顯示 skipped) |
| | deny、ask、hooks、statusLine 改由 `--settings` 這一層生效；組織設了 `allowManagedHooksOnly` 或 `allowManagedPermissionRulesOnly` 時這一層也被忽略 |
| | 組織的 `env` 逐個變數優先：OTel 變數被蓋掉時稽核改用 `agent.audit_source = "hook"` |
| | agent 可在容器內不帶 `--settings` 另開 claude，此時只剩容器層的限制 |
| Tool 權限不是安全邊界 | Agent 的 Tool 權限以 `claude --settings` 帶入 session |
| | agent 可在容器內不帶它另開 claude |
| | 安全規則在唯讀的 managed-settings 與 core 的檢查 |
| agent 身分可偽造 | `X-Uran-Agent`、`X-Uran-Session` 沒有認證，v0 沒有 ACL |
| | agent 可在 Bash 以其他名稱呼叫 miranda，claim、完成或轉移任務 |
| | session id 由 `list_agents` 列出，可冒用別的 session 回報用量 |
| | 「只有 claim 的 agent 能完成」、「直接 claim 只限符合自己規則的任務」只防誤操作，不防惡意 agent |
| supervisor 可被冒用 | 同上，任何 agent 可用 supervisor 的名稱呼叫 `guide`，對被監督 Agent 送建議 |
| | 也可用被監督 Agent 的名稱先取得建議再確認送達，讓建議不送給它 (總覽仍顯示為已送達) |
| | 建議只進入對方的 context，不改權限與任務；managed 規則與核准關卡不變 |
| | 被監督 Agent 的 session 也可以不取走建議 |
| 誘餌檔可被察覺 | agent 看得到 root 的 watcher 程序與誘餌所在的目錄，可以刻意避開 |
| | 只偵測碰到誘餌的行為 (例如搜尋整個檔案系統的秘密)，不是存取控制 |
| | agent 讓 watcher 的事件延後或遺失 (例如塞滿 inotify 佇列) 的情況不保證偵測得到 |
| 配額可偽造 | 同用量：statusLine 由 agent 容器回報 |
| 用量可偽造 | hook 的回報由 agent 容器送出，可偽造、灌資料或不送 |
| | 灌資料的上限是每個 agent 每分鐘 600 筆 |
| | 只用於統計 |
| | WebUI 在 Auto 執行超過 2 分鐘卻沒有任何回報時警示 |
| 主機端執行 | agent 可改 workspace 內的 `.git/config`，例如 `core.fsmonitor` |
| | 也可改 hooks、`Makefile`、scripts |
| | 在主機對其中的 repo 執行 `git` 或 IDE，就可能執行 agent 寫入的指令 |
| | 只在容器內操作 |
| 外部內容進入有權限的 agent | `CONTEXT.md` 只放 trusted_users 寫的文字 |
| | 但 repo 的程式碼、保留的 `CLAUDE.md`、`CONTEXT-untrusted.md`、`allow_untrusted_creators` 的任務都可能含 prompt injection |
| | `CLAUDE.md` 依 `gitlab.repo_claude.keep` 保留，預設保留；managed 規則要求只當專案慣例參考 |
| | `CONTEXT-untrusted.md` 只在 `include_untrusted` 時提供 |
| | agent 能寫 workspace、持有 GitHub token、能經 MCP 留言、push、開 MR，這些都經清洗與檢查 |
| sparse-checkout 可被 agent 關閉 | 排除設定在 agent 可寫的 `.git` |
| | managed deny 擋常見寫法，但字串比對擋不住所有寫法 |
| | 例如 config key 大小寫混寫、`git show` 重導向 |
| | 被關掉或還原的 repo，之後在同一路徑的 checkout、clone 會被拒絕，要改用新路徑 |
| | 但已在工作目錄的檔案仍可被讀取 |
| | 精確排除清單處理通用規則比對不到的變形，例如 `ſ` |
| | 精確排除清單涵蓋交付時 mirror 中每個分支與 MR head 的 tree，並累積先前交付的 |
| | agent 自行 checkout 未經 uran 交付的 ref 時，只有通用規則保護 |
| | 這類 ref 例如歷史中的 commit、之後 fetch 的新分支 |
| | repo 的 hooks 仍可能被載入 |
| | 未啟用 `allowManagedHooksOnly`，因為它也會停用使用者自訂的 hooks |
| C# LSP 執行 repo 的程式 | `agent.lsp` 有 `csharp` 時，打開 C# 專案就會執行 MSBuild 與專案內的 target |
| | `uran agent` 的 session 處理不受信任的 MR 時也一樣 |
| | 只有 Auto 處理 `untrusted` 任務的 session 不載入 C# LSP |
| | 程式以 agent 的身分在容器內執行，受容器與 egress 的限制 |
| bot 觸發自己 | `bot_username` 加入信任名單時，agent 的輸出會成為下一個 agent 的可信指示 |
| | 這些輸出包括留言、MR 描述、觸發 label |
| | 被 prompt injection 時可能沿著任務鏈傳下去 |
| | 鏈超過 3 層需核准 |
| | GitLab 不會為自己的動作建立 To-Do：bot 帳號與使用者同一個時，只有 label 觸發有效 |
| Auto 無人看管 | Auto 開啟期間，agent 不經人確認就處理符合規則的 MR、Issue 與任務 |
| | 留言、push、開 MR 依 `allow` |
| | 被 prompt injection 時沒有人即時發現 |
| | 不受信任的任務先經核准 |
| | 核准關卡不變 |
| | 有期間、並行數與每個任務的時間上限 |
| 核准關卡 | `gitlab.approval.push_ci = auto` 時，agent 改 CI 設定不經人確認就推送並觸發 CI |
| | `approve = auto` 時，bot 的 approve 直接計入合併規則 |
| | `gitlab.allow.approve` 預設關閉 |
| | 開啟且 `approve = ask` 時，每次都要使用者核准，核准後 bot 的 approve 計入合併規則 |
| push 觸發 CI | agent push 的程式會在 GitLab CI 執行 |
| | 改 CI 設定需要核准，但測試或 build script 本身也會執行 |
| | 敏感的 CI 變數請設為只在受保護分支提供，因為 bot 分支不受保護 |
| 秘密比對只是輔助檢查 | 留言只比對已知秘密的原文、base64、hex 與 key 形狀 |
| | push 在每個位置比對指紋與 key 形狀 |
| | 分散到多行、其他編碼的秘密可繞過 |
| | push 只掃整段差異：中間 commit 加入、之後刪除的秘密不在差異中，仍會隨歷史推上去 |
| | 大的 push 核准後一次最多可推 5000 個 commit，影響變大 |
| push 與任務脫鉤 | agent 可經任何自己 claim 的 GitLab 任務，push 到自己登記的任何 repo 的專案 |
| | branch_prefix、秘密比對、CI 核准仍適用 |
| | `link_repo` 本來就能隨時建立任務，實質範圍不變 |
| | 但 push 的稽核事件記在那個任務，不一定是目標專案的任務 |
| 轉移不一定經使用者核准 | `transfer_task` 在對方有執行中的 session，或任務符合它的規則時直接轉移 |
| | 被 prompt injection 的 agent 可能把任務交給別的 agent |
| | 核准綁定 agent，不會隨任務轉移沿用，所以不構成繞過核准關卡 |
| push 到別人的 MR | 核准後 agent 可 push 到別人開的 MR 的來源分支 |
| | 該 MR 會出現 bot 的 commit 並觸發 CI |
| | 限制見 [GitLab connector](#gitlab-connector-oberon) 的 push |
| 範圍外的 MR | `read_mr` 核准後，agent 讀得到範圍外、bot 看得到的 MR 內容 |
| | 同一個任務內可重複讀 |
| | 內容不可信 |
| 範圍以 oberon 回報的路徑為準 | core 沒有 GitLab token，群組範圍依 oberon 回報的專案路徑判斷 |
| | oberon 被攻破時可以偽造 |
| oberon 可寫 workspace 與 mirror | 交付 repo 需要寫入權 |
| | 被攻破的 oberon 可改寫任何 agent 的資料夾與 mirror 的內容，agent 之後 fetch 或 checkout 時會讀到 |
| | 寫入 workspace 時，從 `<agent>` 起以 `O_NOFOLLOW` 逐層開啟 fd |
| | 之後的建立與寫入都相對於已開啟的目錄 |
| | agent 在檢查後把上層換成 symlink 不會被跟隨，寫不到 `/mirrors` 或 workspace 外 |
| | agent 把已開啟的目錄改名到別處時，寫入仍落在那個目錄 |
| | 最壞落在 workspace 內的其他位置；agent 本來就共用 uid、互相可寫 |
| | 已存在但不是 oberon 建立的 mirror 一律拒絕使用，要使用者刪除後重建 |
| mirror 的物件只增不減 | mirror 的物件不 prune、不 gc |
| | 因為 agent 的 repo 以 alternates 借用物件，刪除會讓 repo 壞掉 |
| | GitLab 上刪除的分支 ref 在下次 fetch 時跟著刪除 |
| | 但它的 commit 仍留在 `~/.uran/mirrors` |
| | 被 force-push 覆蓋或管理員清除的 commit 也仍留著，例如誤推的秘密 |
| | 所有 agent 知道 SHA 就讀得到 |
| | agent 的 repo 在下次 `git fetch origin` 之前仍有舊的 `origin/<branch>` |
| | 磁碟用量只增加 |
| | 要清除或回收空間時，停止服務後刪除整個 mirror |
| | 以它為 alternates 的 repo 會因此失效 |
| checkout、clone 排隊時 core 逾時 | 同一個專案的 mirror 一次只有一個 fetch |
| | 排隊等 lock 的時間加上 fetch 可能超過 core 的 600 秒 |
| | 這時 core 回報逾時而不登記 repo，oberon 仍會完成交付 |
| | agent 以同一路徑重試時得到 `created: false`，並完成登記 |
| | `created: false` 表示已存在同一個專案的 repo，不改動 |
| agent 讀得到所有 mirror | `/mirrors` 整個唯讀掛給 agent |
| | 每個 agent 都讀得到任何曾被 checkout 或 clone 的專案的所有分支與 MR head |
| | 包括不是指派給自己的 |
| | 範圍以 `gitlab` 的設定為上限 |
| reviewed 的 reviewer 狀態 | 以 `bulk_publish` 送出審查並設定 Reviewed 狀態，需要 GitLab 支援 |
| | 不支援的版本只會發出留言 |
| | 送出前清除 bot 在該 MR 的殘留 draft |
| | bot 與使用者是同一個帳號時，使用者在該 MR 未送出的 draft 也會被刪除 |
| 大 MR 是成本關卡 | GitLab 尚未計算檔案數時不算大 |
| | 核准後交付的是當下的 HEAD |
| | 進行中的任務收到新的觸發直接併入，不重新確認 |
| WebUI 被攻破 | titania 或前端被攻破時，可做所有網頁的日常操作 |
| | 包括核准、放寬白名單與 Environment、放寬 GitLab 與 Auto 設定、開啟 Auto |
| | 包括開始套件學習模式、開啟轉送、改寫 Agent 的 Tool 權限與 `CLAUDE.md` |
| | 包括改寫使用者層級的 `CLAUDE.md` 與 `settings.json`；高風險欄位的確認也在網頁 |
| | 可讀取遮蔽後的 log，daemon log 含主機路徑 |
| | 可讀取 agent 的程序指令列 |
| | 可覆蓋 Secret，也能攔截之後在網頁輸入的 Secret |
| | 可經使用者的瀏覽器送出它讀得到的資料 |
| | 讀不到已存的秘密 |
| | `workspace`、`gitlab.url` 需要終端機確認 |
| | 做不到 CLI 才有的操作 |
| 本機 CA | 使用者信任 uran 的本機 CA |
| | CA 有名稱限制，私鑰外洩也只能簽 `localhost` 與 `*.localhost` |
| | titania 持有 `web.hostname` 葉憑證的私鑰 |
| | titania 被攻破時，本機其他程式可能拿它冒充 `https://<web.hostname>:<任意 port>` |
| | session cookie 單獨外洩仍無法使用 |
| WebUI 的自備憑證 | titania 持有自備憑證的私鑰；被攻破時可能被拿去冒充該憑證涵蓋的名稱 |
| | 請用只涵蓋 WebUI 名稱的憑證 |
| WebUI 的自訂網域 | 以公開 DNS 指到 `127.0.0.1` 的名稱：DNS 或註冊商帳號被盜者可取得合法憑證，以 DNS rebinding 操作 WebUI，等同 WebUI 被攻破 |
| | 請用 `*.localhost`，或 `/etc/hosts` 對應的 `.test` |
| 加入的 plugin、hook | `uran claude add` 加入的 hook 與 plugin 的 hook、MCP server 在每個 agent 容器內執行 |
| | 寫入前列出內容，含這些時要完整輸入來源的 repo (本機路徑為 `yes`)；uran 不審查程式內容 |
| | GitHub 的來源以 commit SHA 固定，確認過的內容不會被之後的 push 改變 |
| | commit SHA 不保證出處：GitHub 的 fork 共用物件，上游 repo 的網址也取得到只在 fork 裡的 commit；`uran claude add` 會提示，SHA 要來自信任的地方 |
| 套件學習模式 | 期間 agent 可下載任何套件 |
| | 期間最長 60 分鐘，Portia 端上限 24 小時 |
| | 到期由 Portia 自行恢復阻擋 |
| | 結束後確認才加入白名單 |
| 私有套件 registry 的順序：dependency confusion | 公有 registry 排在私有之前時，任何人可在公有 registry 註冊與私有套件同名的套件取代它 |
| | 把公有排到前面要加 `--yes` |
| | 私有在前時，私有 registry 故障會讓安裝失敗並回 502，不改用公有的同名套件 |
| | 故障指 401、403、5xx、逾時 |
| | 但私有 registry 以 404 回應驗證失敗時，Portia 無法與「沒有這個套件」區分，仍會往下查 |
| | 白名單內的名稱才會被查詢 |
| | 但學習模式期間任何名稱都會依序查詢各上游，名稱也會送到私有 registry |
| 私有套件 registry 的連線 | Portia 可連到使用者設定的區域網路主機 |
| | agent 可經 Portia 對該 registry 的路徑前綴之下發出帶憑證的 GET |
| | 只限白名單內、路徑結構合法的套件，不轉送 query |
| | agent 因此讀得到該帳號能讀的白名單內套件 |
| | 索引 API 只允許 npm 的 `-/ping`，且不附憑證 |
| | 帳號資訊 `-/whoami`、`-/npm/v1/user`、`-/npm/v1/tokens` 都拒絕 |
| | 搜尋也拒絕，因為它會列舉私有套件 |
| | 上游不可為本機、link-local 或 uran 自己的服務；link-local 含雲端 metadata |
| | 只檢查網址字面：以 DNS 名稱設定時，名稱解析到本機或 metadata 位址不會被擋 |
| | 憑證請用唯讀、只限該 repository 的帳號 |
| | `--allow-http` 時憑證以明文經過區域網路 |
| `uran db forward` | 使用者主動執行才開，只綁 `127.0.0.1` |
| | 經 `compose exec` 接到 db 容器內的 5432；db 仍只在 internal 的 agents |
| | 用 agent 帳號：非 superuser，只能用 `agent_db` |
| | 資料由 agent 寫入，GUI 工具中不要執行不明的 SQL |
| 共用 kernel | 容器隔離的固有限制 |
