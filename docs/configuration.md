# 設定

設定存在 `~/.uran/settings.toml`，只經子指令 ([CLI](cli/README.md)) 或 WebUI 修改，不手寫檔案。Agent 可以[提出變更](mcp-tools.md#查詢與提出設定)，由你核准。容器的網路見 [architecture.md](architecture.md#網路)。

## 資料目錄

```
~/.uran/                     0700 (URAN_HOME 可改)
├── settings.toml            設定
├── secrets/                 秘密 (0600；`uran encrypt on` 後為加密的內容)
├── vault/                   開啟加密時才有：`key.json` (包住的金鑰) 與加密的機密檔案
├── tls/                     Portia 與 WebUI 的憑證
├── state/                   Task List tasks.db (0600)、session、daemon 的 log、主機稽核 audit/ 等狀態
├── agent/home/              agent 的 home (agent 可寫)
├── agent/claude/            agent 的 ~/.claude (agent 可寫：對話紀錄、登入狀態)
├── agents/<名稱>/           Agent 的 Tool 權限、已核准的檢討 (agent 唯讀)
├── environments/<名稱>/     Environment 的 CLAUDE.md 與 settings.json
├── claude/                  全域的 Claude 設定 (agent 唯讀)
├── artifacts/               Agent 給你看的 [Artifact](web/artifacts.md) (`<id>/<版本>`，只有 core 寫入，不掛給 agent，隨對話刪除)
├── handoff/                 Agent 之間交接的檔案 (`<id>/`，只有 core 寫入，agent 唯讀，7 天後刪除)
├── uploads/                 使用者在對話附加的檔案 (`<Environment 的編號>/<id>/`，只有 core 寫入，那個 Environment 的 agent 唯讀；開啟加密時，只在執行中有)
├── secret-files/            給 agent 的機密檔案 (`<Environment 的編號>/<檔名>`，0600，那個 Environment 的 agent 唯讀)；暫停的在 `<編號>.paused/`，不掛載
├── mirrors/                 GitLab 專案的 bare mirror (oberon 可寫、agent 唯讀)
├── mirrors-github/          GitHub repo 的 bare mirror (oberon-github 可寫、agent 唯讀)
└── build/                   由 binary 寫出的 compose、設定與衛星原始碼

~/uran-workspace/            agent 的工作區，掛在容器的 /workspace，見 workspace
└── <agent>/                 每個 agent 一個資料夾 (預設 main)
```

- `build/` 每次執行都由 binary 重新寫出，改了也會被蓋回。
- Portia 的憑證在 `uran start`、`uran agent` 時產生，缺少、被換掉或剩不到 30 天時重新產生。CA 的限制見 [architecture.md](architecture.md#agent-容器)。
- WebUI 的憑證見 [WebUI](web/README.md#設定與資料)。

## Claude 設定的層級

見 [claude-settings.md](claude-settings.md)。

## engine

- `engine` (預設 `auto`)：`auto`、`podman`、`docker`，偵測規則見 [CLI](cli/README.md#共通行為)
    - 改變後執行 `uran start` 生效 (重啟 daemon)
    - 舊引擎上還有 uran 的容器 (含已停止的) 時，`uran config set engine` 拒絕：先 `uran down`，之後的指令管不到它們。WebUI 儲存時不檢查，改由下次 `uran start` 拒絕，同樣先 `uran down`

## auto_restart

- `auto_restart` (預設 `false`)：改了要套用才生效的設定時，由 core daemon 自動套用，必要時重啟，條件見[自動套用](web/README.md#自動套用)
    - CLI 與 WebUI 的修改都適用；只在 daemon 執行時
    - 開啟要 `--yes`：之後放寬的設定會自動生效
    - 立即生效，不需重啟

## workspace

- `workspace` (預設 `~/uran-workspace`)：主機上的絕對路徑，掛在 agent 與 oberon 的 `/workspace`

| 操作 | 指令 |
|---|---|
| 設定 | `uran config set workspace <路徑> --yes`，改到預設以外的位置要 `--yes` |
| 恢復預設值 | `uran config unset workspace` |

| 改變時 | 行為 |
|---|---|
| 有 session | 拒絕 |
| 套用 | 停止 core daemon，下次 `uran start` 或 `uran agent` 以新位置重建容器 |
| 舊資料 | 不搬移，輸出舊位置 |
| 手動改出的錯誤值 | `uran start`、`uran agent` 拒絕，`uran config unset workspace` 仍可用 |

- 檢查規則見 [architecture.md](architecture.md#安裝與資料)。`$HOME` 以外的 symlink 不解析，macOS 的 `/tmp`、`/var` 請用 `/private/...`。
- macOS 的 Podman machine 只看得到 `podman machine init` 時掛載的目錄。資料目錄與 workspace 各加一個 `-v "$PATH:$PATH"`，例：`podman machine init -v "$HOME/.uran:$HOME/.uran" -v "/Volumes/Work/uran-workspace:/Volumes/Work/uran-workspace"`。workspace 改變時要重建 Podman machine。

## 白名單

- `network` (預設 內建清單)：egress 允許的網域，以 [`uran network`](cli/policy.md) 修改
- `network_paused` (預設 空)：`network` 中暫停的項目 (原樣比對)，以 `uran network pause|resume` 修改；不寫進 egress 的白名單
- `package.npm`、`package.nuget`、`package.pypi`：套件白名單，以 [`uran package`](cli/policy.md) 修改
- `package.npm_paused`、`package.nuget_paused`、`package.pypi_paused` (預設 空)：上面三項中暫停的項目 (原樣比對)，以 `uran package pause|resume` 修改；不寫進 portia 的白名單

## 功能

基本功能 (對話、任務、待辦、用量、稽核) 一律可用。其他功能預設關閉，在 WebUI「設定 → 功能」或以 `uran config set` 開啟：

| 功能 | 鍵 | 生效 | 關閉時 |
|---|---|---|---|
| [流程](web/flows.md) | `flows.enabled` | 立即 | 不能新增、修改與開始流程 (含 `uran flow run`)，agent 看不到 `start_flow`、`edit_flow`；進行中的執行停在目前的步驟，重新開啟後接著做，仍可停止 |
| [排程](web/schedules.md) | `schedules.enabled` | 立即 | 定期排程與盯 MR 不執行也不能新增；仍可看清單、暫停與刪除。對話的稍後喚醒照常 |
| [大廳](web/lobby.md) | `lobby.enabled` | 立即 | 進行中的回合會做完，之後不再接力與送出；話題保留，見[下方](#lobby) |
| [GitLab](gitlab/README.md) | `gitlab.enabled` | `uran start` | 不啟動 connector，任務佇列不輪詢 |
| [GitHub](github/README.md) | `github.enabled` | `uran start` | 不啟動 connector |
| [資料庫](#db) | `db.enabled` | `uran start` | 移除 db 容器，保留資料 |
| [遠端控制](cli/agents.md#remote-control) | `agent.remote_control` | 約 5 秒內 | 所有 Agent 都不能用，見[下方](#agent) |

- 關閉的功能在 WebUI 沒有頁面、選單與設定，直接開網址時說明沒有開啟。資料都保留
- 開啟流程、排程、大廳、遠端控制要 `--yes`：Agent 的回合之後會自己開始，或可從其他裝置操作
- GitLab 要先填網址、Bot 帳號與專案 (或群組)，GitHub 要先填 App ID 與 Repo (或擁有者)，才能開啟
- 重新開啟排程時，關閉期間錯過的依[錯過](web/schedules.md#錯過)的規則處理；盯的 MR 在關閉期間的變動一起比對
- **升級**：從沒有這些開關的版本升級時，已有流程或定期排程、盯 MR 的保持開啟，遠端控制也保持開啟 (除非寫過 `agent.remote_control`)

## db

- `db.enabled` (預設 `false`)：內建 PostgreSQL，以 [`uran db enable`、`disable`](cli/README.md#uran-db) 修改
    - 啟用後下次 `uran start` 啟動
    - 停用時移除 db 容器，保留 volume `uran_db-data`
    - agent 的帳號是一般 role，只能連自己的 DB (不含 `postgres`、`template1`)。初始化只在 volume 建立時執行，較早建立的 volume 可能仍可連 `template1`
- `db.create_databases` (預設 `false`)：Agent 可以建立與刪除自己的 database
    - core daemon 幾秒內套用，不必重啟。開啟要 `--yes`
    - 關閉後不能再建立或改名；已建立的都保留，照常使用與[備份](backup.md#postgresql)，Agent 也仍可刪除
    - 所有 Agent 共用一個帳號，任何 Agent 都能刪除其他 Agent 建立的。`agent_db` 不能刪除或改名
    - 帳號管理與 superuser 維持不開放
    - 和另一台一主一備時，以主庫那台的設定為準
- 和另一台主機[一主一備](hosts.md#資料庫)：不在 `settings.toml`，以 `uran db standby` 或 WebUI 設定；有備庫時不能停用資料庫
- `db.forward` (預設 未設定)：永久把 db 轉送到主機 `127.0.0.1:<port>`，只能由 WebUI「設定 → 資料庫」設定與停止 (`uran config` 不可改)
    - 1024 以上，不可等於 `web.port` 或 Environment 的 `forwards`；停用 db 時移除

## 掛載

| 資料目錄、workspace | agent | 編輯容器 | oberon | oberon-github | github-fetch |
|---|---|---|---|---|---|
| workspace → `/workspace` | 可寫 | 空的專用目錄 | 可寫 | 可寫 | — |
| `agent/home`、`agent/claude` | 可寫 | 可寫 | — | — | — |
| `claude/` 的使用者設定 | 唯讀 | 複本，可寫 | — | — | — |
| `agents/`、自己 Environment 的 CLAUDE.md 與 settings.json | 唯讀 | — | — | — | — |
| `mirrors/` → `/mirrors` | 唯讀 | — | 可寫 | — | — |
| `mirrors-github/` → `/mirrors-github` | 唯讀 | — | — | 可寫 | — |
| `handoff/` → `/handoff` | 唯讀 | — | — | — | — |
| 自己 Environment 的 `uploads/<編號>/` → `/uploads` | 唯讀 | — | — | — | — |
| 自己 Environment 的 `secret-files/<編號>/` → `/secrets` | 唯讀 | — | — | — | — |
| `github/` 的暫存目錄 → `/out` | — | — | — | — | 可寫，只在執行的那一次 |

| `build/` 產生的設定 | 掛給 |
|---|---|
| 網域白名單：預設只有 `api.anthropic.com`、`platform.claude.com` | egress |
| GitLab 白名單：由 `gitlab.url` 產生 | egress-oberon |
| GitHub 白名單：固定只有 `github.com`、`api.github.com` | egress-github |
| github-fetch 的白名單：固定只有 `github.com` | egress-github-fetch |
| 官方 image 的 registry 與 Rust 元件的白名單：固定 | egress-components |
| [套件檢查](packages.md)的白名單：固定 | egress-cressida |
| 套件白名單、私有 registry 的憑證與 CA | 只有 portia，唯讀 |
| managed 設定、規則、hook、Portia 的 CA 公開憑證 | agent，唯讀 |
| workspace 根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` | agent，以唯讀空檔佔住 |

- 「讓 Agent 修改」生效中的掛載見[Claude 設定的層級](claude-settings.md#讓-agent-修改-environment-的-claude-設定)。
- agent 與編輯容器的掛載建立後以 mountinfo 驗證。`/mirrors`、`/mirrors-github`、`/handoff`、`/uploads`、`/secrets` 要恰好各一筆且唯讀，編輯容器不可有這五個。

| volume | 掛給 |
|---|---|
| `uran_db-data` | db |
| `uran_portia-audit` | portia、audit-report (唯讀) |
| `uran_env-components`：[環境元件](architecture.md#環境元件) | env-store、env-owner、agent 的 `/opt/env` (唯讀) |
| `uran-agent-cache`：[套件快取](architecture.md#檔案放在虛擬機)，刪除後重新下載 | agent |
| `uran-files-<Agent>-…`：[放在虛擬機的 Agent 的檔案](architecture.md#檔案放在虛擬機) | agent、oberon、oberon-github、vm-owner、vm-files |
| `uran_cressida-data`：漏洞資料，刪除後重新下載 | cressida |
| `uran_audit-egress` | audit、audit-report (唯讀) |
| `uran_audit-claude` | telemetry、audit-report (唯讀) |

稽核保存 90 天，稽核 volume 都不掛給 agent。

## 私有套件 registry

`[[package.upstreams.npm]]`、`[[package.upstreams.nuget]]` 是 Portia 的上游，依順序查詢。以 [`uran package upstream`](cli/policy.md#私有套件-registry) 修改，網址與名稱的規則也在那裡。沒有設定時只用公有 registry。

- `name` (預設 必填)：`public` 為公有 registry，不帶其他欄位
- `url` (預設 必填，`public` 除外)：不可為本機、link-local、metadata 服務或 uran 的服務、容器 (含其他 Environment 與 agent 網段)
    - 區域網路的私有位址可用
- `auth` (預設 `none`)：`basic`、`bearer`、`apikey`
- `allow_http` (預設 `false`)：接受 `http://`
- `ca` (預設 無)：私有 CA 的 PEM，不可含私鑰，64 KiB 以內
- `public_redirect` (預設 `deny`)：這個 registry 把套件 redirect 到公有 registry 時的處理，以 registry 為單位
    - `deny`：拒絕，安裝失敗
    - `next`：視為它沒有這個套件，改查下一個上游；放寬，有 [dependency confusion](security.md#已知風險) 的風險

<!-- -->

- **憑證**：存在秘密 `registry-<名稱>`，只交給 portia ([security.md](security.md#憑證))
    - 列入已知秘密，basic 另含密碼本身，用於 GitLab 留言與 push 的比對、WebUI 與 Prospero 紀錄的遮蔽
    - 少於 8 個字元的不遮蔽也不比對，設定時警告
    - 讀不到時 GitLab 留言與 push 拒絕
- **檢查**：手動改成不合規則的值時所有指令拒絕
- **上限**：每個生態系 8 個上游
- **套用**：清單、憑證或 CA 改變時重建 portia
- **連線**：只有 portia 連到私有 registry，不經 egress，agent 的白名單不變
    - agent 容器內，`registry.npmjs.org` 與每個 npm 上游的主機都指到 portia，見 [architecture.md](architecture.md#網路)

## sca

[套件檢查](packages.md)的設定見 [packages.md](packages.md#設定)。`sca.enabled` 變更後要重新啟動，其他的下一次檢查就生效。

## tool_scan

[呼叫工具前的掃描](security.md#呼叫工具前的掃描)：Agent 使用工具前，找出要送出的內容裡你指定的文字。以 [`uran scan`](cli/policy.md#uran-scan)、WebUI 的「設定 → 內容掃描」或直接改檔案設定，下一次使用工具就生效。

```toml
[tool_scan]
files = false

[tool_scan.rules."我的 Email"]
pattern = "me@example.com"
action = "block"
except = ["noreply@example.com"]

[tool_scan.rules."手機"]
pattern = "09[0-9]{2}-?[0-9]{3}-?[0-9]{3}"
regex = true
action = "ask"
agents = ["main"]
tools = ["web", "mcp"]
```

| 鍵 | 預設 | 說明 |
|---|---|---|
| `enabled` | `true` | 檢查送出內容的總開關。沒有規則時什麼都不查 |
| `commands`、`scripts`、`web`、`mcp`、`posts` | `true` | 檢查[哪些工具](security.md#呼叫工具前的掃描) |
| `files` | `false` | 檢查 Write、Edit 寫入的內容 |

每條規則 (最多 50 條，名稱 40 個字元以內，Agent 看得到名稱)：

- `pattern` (必填)：要找的文字，4 到 500 個字元，不分大小寫。`regex = true` 時是 [Rust regex](https://docs.rs/regex/latest/regex/#syntax)，分大小寫，`(?i)` 開頭時不分
- `action`：`block` 擋下 (預設)、`ask` 你核准才執行、`notify` 照常執行並通知你。同時命中好幾條時用最嚴的
    - 寫到 GitLab、GitHub 的 `ask` 建立[核准](cli/tasks.md#核准) (`tool scan`)，只對那份內容有效
    - `propose_reply`、`draft_issue` 本來就會先給你看，`ask` 只另外通知
- `except`：不算命中的寫法，最多 20 個
- `agents`：只查這些 Agent，省略時全部
- `tools`：只查這些工具，省略時跟著上表。這裡列的不受上表影響，`enabled` 除外
- `results`：`true` 時檢查 Agent 讀到的內容，不是送出的 (預設 `false`)。`tools` 不適用，看下方的 `tool_scan.results`；`action` 的意思見[命中時](security.md#工具結果的掃描)
- `paused`：暫停

不要放已設定的 Secret：uran 已經會[遮蔽與擋下](security.md#秘密的比對)，WebUI 會拒絕。內容以明文存在 `settings.toml`，也會進[備份](backup.md)與跟著這台設定的主機。

`[tool_scan.results]`：[工具結果的掃描](security.md#工具結果的掃描)，找出 Agent 讀到的內容裡疑似給它的指示。不受上面的 `enabled` 影響。

| 鍵 | 預設 | 說明 |
|---|---|---|
| `enabled` | `true` | 總開關 |
| `web`、`mcp`、`hosts`、`output`、`agents` | `true` | 檢查網頁與搜尋、外部 MCP Server、GitLab 與 GitHub、檔案與指令輸出、其他 Agent 的訊息 |
| `except` | `[]` | 不檢查的檔案、資料夾、專案或網址，最多 50 個。連續的幾段相同就算，例如 `docs/security.md`、`group/project`；網址由主機開始比，例如 `docs.example.com/api` |
| `overrides`、`identity`、`conceal`、`exfil`、`commands`、`verdict`、`hidden` | `"notify"` | 每組內建規則命中時：`off` 不查、`notify` 通知、`ask` 之後對外的動作要你核准、`block` 移除那一行 |
| `hold_after_read` | `false` | 讀過網頁或外部 MCP Server 之後，對外的動作都要你核准 |

之後的版本新增內建規則時預設為 `notify`；`enabled = false` 時不會開啟。

## agent 容器

- `agent.memory`、`agent.cpus` (預設 `8g`、`4`)：`agent.memory` 需單位 (`k`、`m`、`g`)，至少 `512m`；`agent.cpus` 超過可用的 CPU 數時自動調降並警告
    - 下次 `uran start` 重建 agent 容器後生效，不中斷執行中的回合
- `agent.git_user_name`、`agent.git_user_email` (預設 `Claude Agent`、`claude-agent@localhost`)：同上
- `agent.image_max_age_days` (預設 `7`)：0..365，`0` 不提醒
    - image 的系統套件或使用中的 Playwright 元件安裝超過這個天數時提醒 `uran start --rebuild` ([CLI](cli/README.md#uran-start---rebuild-與-claude-code-版本))
    - `uran update claude` 不重裝它們，天數繼續計算
- `agent.apt_packages` (預設 空)：agent image 額外安裝的 Ubuntu 套件，見[下方](#agentapt_packages)
- `agent.telemetry` (預設 `false`)：使用統計關閉
    - 依 feature gate 開放的功能無法使用，例如 Advisor，設為 `true` 也一樣 ([待查](roadmap.md#待查))
    - 設為 `true` 要 `--yes`，使用資料送到 Anthropic
    - `true` 時錯誤回報與自動更新仍關閉
    - 下一個 session 生效，`uran status` 顯示
- `agent.audit_source` (預設 `otel`)：Tool、Prompt、拒絕操作的稽核來源：`otel` 或 `hook`
    - 組織的 server-managed settings 蓋掉 uran 的 OTel 變數時用 `hook` ([稽核的 hook](tasks.md#稽核的-hook))
    - `hook` 的使用者拒絕紀錄在下一個 prompt 才送出
    - 改為 `hook` 要 `--yes`，下次 `uran start` 生效
- `agent.git_discard` (預設 `ask`)：丟棄未提交變更的 `git reset --hard`、`git clean -fd`
    - `deny`、`ask`、`allow`
    - 放寬要 `--yes`，下次 `uran start` 生效
    - 任務回合遇到 `ask` 時在[對話中詢問](web/chats.md#權限詢問)；不受信任的任務等於拒絕
- `agent.decoys` (預設 `true`)：[誘餌檔](tasks.md#誘餌檔)：碰到時停止並鎖住整個 Environment
    - 關閉是放寬，要 `--yes`，daemon 20 秒內套用
- `agent.decoy_locations` (預設 `system home root`)：三者的子集合
    - `system`：`/opt/backup`、`/srv/deploy`、`/var/backups`
    - `home`：agent home 的 `~/.ssh`，所有 Environment 共用，碰到時每個執行中的 Environment 都停止
    - `root`：`/root`，提權後才讀得到
    - 移除位置是放寬，要 `--yes`，daemon 20 秒內套用
    - 手動改成不合法的值時用全部
- `agent.prevent_sleep` (預設 `true`)：Agent 工作時阻止 Mac 閒置休眠，結束約 2 分鐘後恢復 (`uran agent` 的終端機開著時約 30 分鐘沒有動作後)，見[工作中不休眠](#工作中不休眠)
- `agent.vm_cache` (macOS 預設 `true`，Linux 預設 `false`)：套件快取與 Cargo 的編譯中間檔[放在虛擬機](architecture.md#檔案放在虛擬機)，安裝與編譯較快
    - `uran start` 後生效，第一次安裝重新下載
    - 所有 Agent 共用。[自動清理](#cleanup)，也可以在「設定 → 自動清理」立即清，有 session 時拒絕
    - 各台主機各自設定
- `agent.remote_control` (預設 `false`)：[遠端控制](cli/agents.md#remote-control)的總開關。關閉時所有 Agent 都不能用，進行中的 (含終端機的 `--remote`) 約 5 秒內停止；各 Agent 的設定保留，再打開就恢復 (要 `--yes`)
- `agent.browser_view` (預設 `true`)：在對話中看、標註與接手 Agent 的[瀏覽器](web/chats.md#瀏覽器畫面)
    - `false` 時 WebUI 看不到畫面、不能接手，`show_browser` 不列出；Agent 照常用瀏覽器
    - 之後啟動的 Chromium 不多開 DevTools 連線，從下一個回合開始；已經開著的要重開才會關掉連線
    - 重新開啟是放寬，要 `--yes`
- `agent.project_maps` (預設 `true`)：請 Agent 為 repo 寫[專案地圖](code-analysis.md#專案地圖骨架-uran-map)，之後先讀它。`false` 時共用規則不提地圖，寫過的檔案留著；下一個 session 生效
- `agent.lsp` (預設 空)：開 session 時載入的 LSP 語言，見[下方](#agentlsp)與 [code-analysis.md](code-analysis.md#lsp)
- `agent.npm_min_age_days` (預設 `3`)：0..365
    - 建置 image 時 Claude Code 與其相依只用發佈超過這個天數的版本
    - 縮短或設為 `0` 要 `--yes`，`0` 是不冷卻
    - 下次 `uran start` 重建 image

清單類的值以 `uran config set` 設定時用空白或 `,` 分隔，重複的只留一個。

- **身分**：以 `~/.uran/agent/home` 擁有者的 uid、gid 執行，擁有者是 root 時拒絕啟動
    - `cap_drop: ALL`、`no-new-privileges`、`pids_limit`、`agent.memory`、`agent.cpus`
- **image**：Claude Code 用 `latest`，見 [architecture.md](architecture.md#agent-容器)
- **掛載**：可寫：workspace、agent home、`~/.claude`，其餘唯讀
- **套件**：npm、PyPI、NuGet 指向 Portia，不跑 install script
    - 沒有私有 npm 上游時，`package-lock.json` 的 `resolved` 保留 `registry.npmjs.org`，下載仍經 Portia
    - 有私有 npm 上游時，網址改寫成 Portia
    - PyPI 的 `uv.lock`、`poetry.lock` 記錄 Portia 的網址
- **程式分析工具**：ast-grep 與 `uran-sinks` 一律安裝 ([code-analysis.md](code-analysis.md))
- **Claude Code 對外流量**：容器固定設 `DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`、`DISABLE_AUTOUPDATER`
    - 在使用者層級 settings 的 `env` 設 `"0"` 無效
    - 使用統計的 host 不在 egress 白名單時仍會被擋
- **權限規則**：managed deny：網路工具、環境變數列印、憑證檔、改套件來源、發佈套件
    - managed ask：修改 Claude 設定
    - 預設 notify (執行並通知)：刪除遠端分支與 `git push --mirror`，見[權限模式](#權限模式)
    - force push 依 `gitlab.force_push`，丟棄變更依 `agent.git_discard`，放進 deny、ask 或移除
    - 其他規則依[權限模式](#權限模式)放進 deny、ask 或移除
    - managed 設定改變時重建 agent 容器
- **用量回報**：managed 設定的 hook 回報，agent 改不掉 ([用量回報](tasks.md#用量回報-hook))
- **稽核**：OTel 設定在 managed 設定，agent 無法關閉

### 工作中不休眠

`agent.prevent_sleep` 開啟時，core daemon 在 Agent 工作期間執行 macOS 內建的 `caffeinate -i`。Linux 上沒有作用。

| 情況 | 不休眠 |
|---|---|
| 對話、Thread、任務的回合執行中，含等你回答權限詢問或核准 (每次最多 10 分鐘)、啟動容器 | 是 |
| `uran agent` 的終端機 | 最近 30 分鐘內有動作 (送出 prompt、執行 tool、回覆) 才算 |
| Agent 頁的[遠端控制](cli/agents.md#在-webui-開啟)開著，可以連線時 | 是 |
| `uran agent --edit-claude`，以及 `--shell` 中 Claude 以外的指令 | 否 |
| 沒有回合在執行，只在等排程、稍後喚醒或核准 | 否 |

- 背景執行的指令 (例如建置、`uran-bg`) 不算：回合結束後照常計時；終端機中超過 30 分鐘沒有動作的長指令也會讓電腦休眠。需要時另外執行 `caffeinate -i`。
- 容器啟動失敗後 90 秒內的重試，執行超過 30 秒才算；連續失敗 30 分鐘後都不算：容器一直起不來時照常休眠。
- 終端機中接續 WebUI 的對話 (`--resume`)，或在 Agent 資料夾以外的目錄 (含子資料夾) 開的 Claude，要等第一個 tool 結束才算有動作。
- 只阻止閒置休眠：螢幕照常關閉；闔上筆電、自己選「休眠」時照常休眠。
- 用電池時同樣有作用。
- 改變後 10 秒內生效，不用 `uran start`。
- core daemon 結束時一併結束。
- 開始與結束記在 `uran logs daemon`；`pmset -g assertions` 可看到執行中的 `caffeinate`。

### `agent.apt_packages`

例：`uran config set agent.apt_packages "ffmpeg imagemagick" --yes`

- **名稱**：Debian 套件名稱 `[a-z0-9][a-z0-9+.-]+`，2..64 字元，不以 `-` 結尾
    - 最多 32 個
    - 不接受版本 `pkg=1.0`、架構 `pkg:amd64`、選項、路徑、空白與 shell 字元
- `--yes`：加入任何新套件都要
    - 移除、清空 `""` 與 `unset` 不需要
- **套用**：下次 `uran start` 或 `uran agent` 重建 agent image 與容器
    - 有 session 時沿用舊容器並警告
- **手動改出的錯誤值**：`uran start`、`uran agent` 在建置前拒絕
    - `uran config unset agent.apt_packages` 仍可用
- **風險**：套件的 postinst 在建置時以 root 執行
    - 信任 Ubuntu 官方套件庫，簽章驗證不變
    - 順帶裝入 `nc`、`ssh` 等網路工具時 build 失敗 (`uran ssh` 設定了金鑰時允許 `ssh`、`scp`、`sftp`)

### `agent.lsp`

例：`uran config set agent.lsp "typescript python csharp" --yes`

- **值**：全小寫的 `typescript`、`python`、`csharp` 的子集合
- `--yes`：加入 `csharp` 時要，它會執行 repo 的程式 ([風險](security.md#已知風險))
- `csharp` 另外需要 .NET 10 的[環境元件](architecture.md#環境元件)
    - 其他語言與移除不需要
- **套用**：下次 `uran start` 或 `uran agent` 重建 agent image 與容器，只安裝設定的語言
    - 有 session 時沿用舊容器並警告
    - 下一個 session 依新設定載入 LSP
- **手動改出的錯誤值**：`uran start`、`uran agent` 在建置前拒絕
    - `uran config unset agent.lsp` 仍可用

## updates

- `updates.check` (預設 `true`)：每天查一次 Claude Code 與 uran 有沒有新版，只通知，見 [CLI](cli/README.md#uran-update)
    - Claude Code 由 Portia 查 `registry.npmjs.org`；uran 由主機連 `github.com`
    - 儲存後立即生效，不用重啟
    - `false` 時不連線也不通知，`uran update` 仍可手動查

## backup

- `backup.enabled` (預設 `true`)：定時[備份](backup.md)對話、任務、記憶、設定與 PostgreSQL
    - `false` 時不再產生新的，舊的留著，仍可還原；daemon 20 秒內套用
    - 還原前、換掉資料庫前自動存的那一份照做
- `backup.agent_files` (預設 `true`)：每天備份[放在虛擬機的檔案](backup.md#虛擬機裡的檔案)中 push 救不回來的部分；`backup.enabled` 關閉時也不做
    - 各台主機各自設定

## cleanup

自動清理快取與暫存檔，由 core daemon 執行。設定的是每幾天清一次，0 到 365，`0` 為不自動清；儲存後一分鐘內套用，各台主機各自設定。

| 設定 | 預設 | 清什麼 |
|---|---|---|
| `cleanup.package_cache_days` | 30 | 虛擬機裡的[套件快取](architecture.md#檔案放在虛擬機)，`agent.vm_cache` 開啟時才有 |
| `cleanup.package_cache_min_gb` | 10 | 套件快取沒有這麼大時不清 (0 到 10000 GB)；`0` 為一律清 |
| `cleanup.build_cache_days` | 30 | 建置 uran 的 image 留下的快取 |
| `cleanup.tmp_days` | 7 | 執行中的 agent 容器的 `/tmp` 裡，也超過這麼多天沒用的檔案 |
| `cleanup.trim_days` | 7 | 在 Podman 的虛擬機執行 `fstrim`，把刪掉的空間還給 Mac |

- 從第一次啟動這個版本開始計時，不會一更新就清
- 現在不能清的 (有 session、有程式正在用套件快取、正在建置、沒有執行中的容器) 每分鐘再看一次；失敗的一小時後再試，原因顯示在「設定 → 自動清理」
- 套件快取：有 session 或程式 (例如 `uran-bg` 的編譯) 正在使用時不清。清掉後，下次安裝重新下載
- 建置快取：只清有 uran 記號的，其他專案的不動
    - 加上記號之前建置的舊快取不會清
    - Podman 上改用 buildx 的容器 (`buildx_buildkit_default`) 建置時，那個容器裡的快取不會清
- 暫存檔：`/tmp` 的每一項整個一起判斷，Claude Code 的 `/tmp/claude-<uid>` 則以 session 為單位。只要裡面有一個檔案最近用過，或有程式正在使用，就整個留著；別的使用者的檔案不刪
- `fstrim`：只用在 macOS 的 Podman。Docker Desktop 與 OrbStack 自己處理

## GitLab connector (oberon)

見 [gitlab/configuration.md](gitlab/configuration.md)。

## Agent 與 Environment

```mermaid
flowchart LR
  A1["Agent reviewer<br/>模型、指揮"] --> E1["Environment default<br/>uran-agent、10.231.0.10"]
  A2["Agent main"] --> E1
  A3["Agent web"] --> E2["Environment frontend<br/>uran-agent-frontend、10.231.0.11"]
  S1["Session：16 hex<br/>uran agent、對話或任務回合"] -.-> A1
  E1 --> P["egress、portia<br/>依來源 IP 套用該 Environment 的白名單"]
  E2 --> P
```

- **Agent**：名稱 `[a-z][a-z0-9-]{0,31}`、資料夾 `/workspace/<名稱>`、所屬 Environment、Tool 權限
    - `uran agent <名稱>` 遇到沒有設定的名稱時以預設值加入，稽核 `agents` `create`
    - 一個 Agent 都沒有時，`uran start` 與 WebUI 讀 Agent 清單時建立 `default` (Environment `default`，`modes = ["coordinate"]`，其他為預設)，稽核 `agents` `create`
        - 可改名、刪除；刪到一個都不剩時下次再建立；等待確認的設定遷移時不建立
- **Environment**：一個 agent 容器與它的網域、套件白名單，同一個 Environment 的 Agent 共用容器
    - `default` 一律存在，容器為 `uran-agent`，其他為 `uran-agent-<名稱>`
- **Session**：Agent 的一次執行：`uran agent` 的互動 session、WebUI 的對話或任務回合 (任務面板的「開始」)
    - id 為 16 個小寫 hex，容器內為 `URAN_SESSION`
    - 同一個 Agent 可同時有多個

### `[agents.<名稱>]`

以 `uran env assign`、`uran agent <名稱> --model`／`--permission-mode`／`--modes`／`--coordinate`／`--thread-depth`／`--effort`／`--parallel`／`--subagent-model`／`--compact`／`--pending-approvals`／`--pending-per-action` 或 WebUI 的 Agent 頁 (含模型、permission mode、工作模式、指揮、頭像、同時執行的任務、關掉的內建 tool) 修改。最多 64 個 Agent。

- `environment` (預設 `default`)：所屬 Environment，要已存在，下一個 session 生效
- `model` (預設 無)：claude 的 `--model`，例：`opus`、`sonnet`、`claude-opus-5-5`
    - 小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64
    - session 與任務回合都帶，`uran agent -- --model …` 優先
    - 下一個 session 生效
- `modes` (預設 空)：[工作模式](web/modes.md)，可列 `coordinate` (指揮)、`tasks` (任務佇列)；對話一律開，不列
    - 空為只有對話
    - 大小寫完全相等、不重複；不認得的值拒絕
    - 開 `coordinate`、`tasks` 屬於放寬
- `coordinates` (預設 空)：開了 `coordinate` 時它的 WebUI 對話可以指揮 (開 [Thread](web/threads.md)) 的其他 Agent
    - 空為只有自己；`["*"]` 為這台的全部 Agent；自己一律可以，不列
    - 其他主機的 Agent 寫成 `<主機>:<Agent>`，逐個列出，見[遠端的 uran](hosts.md#指揮)
    - 最多 16 個，要已存在，不能是自己或重複；`*` 只能單獨一項
    - 沒開 `coordinate` 時沒有作用
    - 也可以用 [`share_files`](mcp-tools.md#交接檔案) 把檔案交給它們
    - 新增或改成 `*` 屬於放寬；Agent 刪除時自動移除，改名時跟著改
- `mcp` (預設 空)：可以使用的 [MCP Server](mcp-servers.md)，為所在 Environment 的 `mcp` 的名稱
    - 換到另一個 Environment 時清空；Server 移除時一併移除
    - 增加是放寬，下一個回合或 session 生效
- `handoff_to` (預設 空)：可以用 [`share_files`](mcp-tools.md#交接檔案) 把檔案交給哪些 Agent，加在能指揮的之外：開了 `coordinate` 時，`coordinates` 的對象不必再列
    - 空為只能交給能指揮的；`["*"]` 為全部；名稱的規則同 `coordinates`
    - 只限這個方向，對方要交回來時另外設定
    - 新增或改成 `*` 屬於放寬；在 WebUI 的 Agent 頁改，Agent 不能自己改。tool 清單下一個 session 生效
- `thread_depth` (預設 `1`)：Thread 最多幾層，1..=3；`1` 為 Thread 不再開 Thread。以整棵樹最上層主對話的 Agent 為準 (見 [Thread 的層數](web/threads.md#層數))。變大屬於放寬
- `effort` (省略為 Claude Code 的預設)：`low`、`medium`、`high`、`xhigh`、`max` 之一，以 `CLAUDE_CODE_EFFORT_LEVEL` 寫進 session.json 的 `env`，session 與回合都帶；可用的值依 Claude Code 的版本
- `approves` (省略為預設：下列全部，扣掉 `push_force`、`mr_merge`、`label_any`、`package`、`claude_files`)：它的主對話可以代你核准 Thread 的哪些請求 ([`approve_request`](mcp-tools.md#thread))，空清單為關閉。WebUI 的 Agent 頁可改；多了名稱屬於放寬
    - GitLab：`comment`、`create_mr`、`issue_update`、`mr_update`、`clone`、`mr_approve` (MR 的 approve)、`mr_merge` (合併 MR)、`comment_any` (任意 MR、Issue 的留言)、`label_any` (任意 MR、Issue 的 label)、`read_mr` (讀範圍外的 MR)、`related_mrs`、`reply` (以 bot 回覆)
    - push 依要核准的原因：`push` (改 CI 檔)、`push_ask` (權限設為詢問)、`push_initial` (空專案的第一次)、`push_large` (大量變更)、`push_foreign` (別人的分支)、`push_force` (force push，含以 Bash 執行的，以及刪除或覆寫遠端分支的)；有多個原因時每個都要列
    - 其他：`claim`、`transfer`、`forward`、`package` (含 Bash 指令臨時換套件來源)、`ask` (`request_approval`)
    - 權限詢問：`bash`、`edit` (Edit、Write、NotebookEdit)、`web` (WebFetch、WebSearch)、`mcp` (MCP tool)、`tool` (其他 tool)、`claude_files` (碰到 `CLAUDE.md`、`.claude/`，或檔案路徑是相對路徑的)；只允許那一次。同時符合幾類時每一類都要列，例如 Bash 的 force push 要 `bash` 與 `push_force`。push、套件工具的指令含變數、命令替換、大括號、萬用字元或 `xargs` 時看不出選項，也分別要 `push_force`、`package`
    - 不能重複；新增屬於放寬
- `conduct` (省略為預設)：指揮的細項，`[agents.<名稱>.conduct]`。以整棵樹最上層主對話的 Agent 為準，只能在 WebUI 的 Agent 頁改。調大、改成 `any`、縮短等待、開 `approve_nested` 或 `peers` 屬於放寬

    | 欄位 | 範圍 | 預設 | 作用 |
    |---|---|---|---|
    | `max_threads` | 1..=100 | `20` | 一段對話未封存的 Thread |
    | `max_active` | 1..=16 | `4` | 一段對話同時進行的 Thread，不能超過 `max_tree` |
    | `max_tree` | 1..=32 | `8` | 整棵樹同時進行的 Thread |
    | `wakes_per_hour` | 1..=120 | `60` | 一段對話每小時的喚醒 |
    | `approve_model` | `opus`、`any` | `opus` | 可以代核准的模型：`opus` 為 Opus 與 Fable |
    | `approve_delay` | 0..=300 | `0` | 代核准後等幾秒生效，期間通知你並可以取消；`0` 立即生效，不通知、不能取消 |
    | `approve_per_turn` | 0..=50 | `0` | 一個回合最多代核准幾筆；`0` 為不限 |
    | `approve_nested` | 布林 | `false` | Thread 也能代核准它開的 Thread |
    | `peers` | 布林 | `false` | 同一棵樹的 Thread 可以[互傳訊息](web/threads.md#互傳訊息) |

- `confirm_later` (省略為 `true`)：可以把先做的決定記成[追認](web/confirmations.md)；`false` 時 tool 不列出，已記下的仍可處理。在 WebUI 的 Agent 頁改，下一個回合生效，兩個方向都不算放寬
- `retro` (省略為 `true`)：不順的回合後請 Agent 提出[檢討](improve.md#檢討)；`false` 時不請、tool 不列出、不能[整理到 `CLAUDE.md`](improve.md#整理到-claudemd)，已核准的仍會載入。在 WebUI 的 Agent 頁改，下一個回合生效，兩個方向都不算放寬
- `files` (省略為 `mac`)：檔案放在哪裡
    - `mac`：workspace 的資料夾
    - `vm`：[容器引擎的 volume](architecture.md#檔案放在虛擬機)。macOS 上讀寫大量小檔案較快，但 Finder 看不到，刪除或重建虛擬機時會一起刪除
    - 下次 `uran start` 才搬移；[`uran agent <名稱> --files`](cli/agents.md#檔案放在哪裡) 立即搬
    - 只能由你改，不跟著其他主機
- `tune_self`、`propose_setting`、`draft_issue`、`request_learn_mode` (省略為 `true`)：可以用同名的 MCP tool：[調整自己的設定](mcp-tools.md#用量與自我調整)、[提出設定變更](mcp-tools.md#查詢與提出設定)、起草 uran 的 Issue、[申請學習模式](mcp-tools.md#請求)
    - `false` 時不列出，直接呼叫也拒絕；`usage_report`、`uran_info` 不受影響
    - 在 WebUI 的 Agent 頁改，下一個回合生效
- `browse` (省略為 `true`)：可以用 `uran-browser` [操作瀏覽器查資料](web/chats.md#agent-用瀏覽器查資料)；`false` 時這個指令拒絕執行。由環境變數傳入，Agent 自己可以改，也仍可寫 Playwright 腳本：要限制連線請用網路白名單。在 WebUI 的 Agent 頁改，下一個回合生效
- `uran_skill` (省略為 `true`)：載入[內建的 `uran` Skill](claude-settings.md#內建的-uran-skill)；`false` 時不列出，也不能用 `/uran`。在 WebUI 的 Agent 頁改，下一個回合生效
- `learn_flows` (省略為 `true`)：[從你的對話學流程](web/flows.md#從對話學流程)，包含每週最多一次的回顧。只在流程開啟、Agent 開著指揮時有作用；在 WebUI 的 Agent 頁改，下一個回合生效，兩個方向都不算放寬
- `icon` (預設 無)：WebUI 頭像的圖示，`bot`、`term`、`branch`、`shield`、`doc`、`globe`、`wand`、`chart`、`server`、`key`、`star`、`bolt`、`bug`、`rocket`、`book`、`eye`、`chat`、`home`、`box`、`sun`、`moon`、`tool`、`flow`、`diamond`、`heart`、`flame`、`leaf`、`tree`、`mountain`、`cloud`、`umbrella`、`planet`、`cat`、`paw`、`fish`、`feather`、`ghost`、`smile`、`crown`、`gift`、`cup`、`music`、`headphones`、`gamepad`、`puzzle`、`palette`、`camera`、`bulb`、`flask`、`target`、`compass`、`map`、`anchor`、`flag`、`mail`、`plane` 之一，或 64 個表情符號之一 (清單見 WebUI 的 Agent 頁)；無為名稱的第一個字
- `color` (預設 無)：WebUI 頭像的顏色，`blue`、`violet`、`fuchsia`、`rose`、`orange`、`amber`、`green`、`teal`、`indigo`、`sky`、`cyan`、`lime`、`pink`、`red`、`brown`、`gray` 之一；無為由名稱決定
- `icon_only` (預設 `false`)：WebUI 頭像只有圖示上色；`false` 為圓框底色加白色圖示
- `parallel` (預設 `1`)：同時執行的任務回合上限，1..=8
    - 計入這個 Agent 所有還沒結束的任務回合 (WebUI 開始的、批次分派的)；互動的對話不算
    - 開始任務時已達上限則拒絕；[批次分派](tasks.md#批次分派)超過的排隊，前面的結束後依序開始
- `pending_approvals` (省略為 `20`)：這個 Agent 等待中的核准上限 (所有對話、Thread 與 tool 合計)，1..=100；超過時拒絕新的請求，錯誤說明目前的上限與在哪裡調
- `pending_per_action` (省略為 `3`)：其中同一種操作 (留言、回覆、提問、每種 GitLab 操作；push、接任務與套件等只算總數) 的上限，1..=20
    - 兩者都立即生效；調高是放寬：CLI 需 `--yes`，WebUI 先確認，稽核記 `loosening`
    - Agent 不能自己改 (`tune_self` 不接受)；`settings.toml` 讀不到時拒絕新的請求
- `notify` (省略為 `true`)：`false` 時這個 Agent 不能以 [`notify_user`](mcp-tools.md#thread) 發瀏覽器通知，tool 也不列出；`settings.toml` 讀不到時一律不能發。重新允許時稽核記 `loosening`
- `quota_resume` (省略為 `auto`)：headless 回合因訂閱配額用完而中斷時，`auto` 重置後自動續跑、`notify` 只在對話中通知、`off` 不處理 ([配額用完後續跑](tasks.md#配額用完後續跑))；Agent 不能自己改。改成 `auto` (含刪掉這一行) 是放寬：`uran config` 需要 `--yes`、WebUI 先確認，稽核記 `loosening`
- `remote` (省略為 `false`)：core daemon 讓這個 Agent 的 [Remote Control](cli/agents.md#在-webui-開啟) 一直開著，用 Claude app 或 claude.ai/code 對它開對話。在 WebUI 的 Agent 頁改，約 5 秒後生效，不必重啟；開啟時稽核記 `loosening`，Agent 不能自己改
- `compact` (省略為開啟)：只能設 `0`，關閉自動壓縮 (`DISABLE_AUTO_COMPACT`，仍可手動 `/compact`)
- `compact_tokens` (省略為 `400000`)：context 接近這個 token 數時自動壓縮 (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`)，`100000..=1000000`
    - 自動壓縮開啟時一律帶這個值；`compact = 0` 時不帶
    - 預設同 Claude Code 對 1M 模型的 `auto` (約 367k 開始壓縮)；明確帶值，是因為 `auto` 在 resume 已超過 400k 的對話時會放大到 1M
    - `context_1m = false` 時 Claude Code 最多用到 200k
- `context_1m` (省略為 Claude Code 的預設)：`false` 關閉 1M context (`CLAUDE_CODE_DISABLE_1M_CONTEXT`，模型的 context 為 200k)
- `subagent_model` (省略為 Claude Code 的預設)：Agent 自己開的 subagent 的模型 (`CLAUDE_CODE_SUBAGENT_MODEL`)，規則同 `model`；例：`sonnet`
- `read_gate` (省略為 `40000`)：Read 不帶 `limit` 讀超過這個大小 (bytes) 的檔案時，hook (`read-gate`) 擋下並請 Agent 先 grep 再以 `offset`/`limit` 分段讀；`0` 關閉，否則 `10000..=1000000`。帶 `limit` 仍可讀整份，只用來省用量，不是安全邊界 (`URAN_READ_GATE`)
- 以上都寫進 session.json 的 `env`，下一個 session 或回合生效；沒有 `agents.<名稱>` 的 Agent 也帶預設的 `compact_tokens`
- Agent 可用 MCP 的 [`tune_self`](mcp-tools.md#用量與自我調整) 調整自己的 `model`、`subagent_model`、`effort` (`low`、`medium`、`high`)、`parallel`、`compact_tokens` (100000..=400000)、`context_1m`、`read_gate` (10000..=100000)，範圍比上面窄
- `disabled_tools` (預設 空)：關掉的 Claude Code 內建 tool，寫進 session.json 的 `permissions.deny` (只寫名稱，tool 從 context 拿掉，省下 tool 清單的 token)
    - session 與任務回合都套用，下一個 session 或回合生效
    - 只接受這些名稱 (大小寫完全相等、不重複)：`Agent`、`AskUserQuestion`、`Bash`、`CronCreate`、`CronDelete`、`CronList`、`Edit`、`EnterPlanMode`、`EnterWorktree`、`ExitPlanMode`、`ExitWorktree`、`Glob`、`Grep`、`LSP`、`Monitor`、`NotebookEdit`、`PushNotification`、`Read`、`Skill`、`TaskCreate`、`TaskGet`、`TaskList`、`TaskStop`、`TaskUpdate`、`TodoWrite`、`ToolSearch`、`WebFetch`、`WebSearch`、`Workflow`、`Write`
    - 只能再關掉；managed 設定的 deny、ask 不受影響
- `permission_mode` (預設 無)：session 與任務回合的 `permissions.defaultMode`：`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`
    - 無：沿用合併後 `settings.json` 的 `defaultMode` (預設 `auto`)
    - 寫進 `--settings` 的 `session.json`，優先於 `settings.json`；使用者在 `uran agent -- --permission-mode …` 自己指定時以使用者的為準
    - 不可為 `bypassPermissions`：managed 設定一律 `disableBypassPermissionsMode: "disable"`
    - 任務回合：需要詢問的操作在[對話中詢問](web/chats.md#權限詢問)；不受信任的任務一律拒絕
    - `plan`：任務回合只會產生計畫，WebUI 以 `!` 提示
    - 改成 `acceptEdits`、`auto` 時稽核記 `loosening` (未設定以 `default` 計)
    - 下一個 session 生效
<!-- -->

指定給這個 Agent 的任務，`claim_task`、`request_related_mrs`、`transfer_task` 不需核准；未指派的任務依 `claim` 權限 ([GitLab 設定](gitlab/configuration.md)) ([CLI](cli/tasks.md#uran-task))。

### `[environments.<名稱>]`

以 `uran env` 或 WebUI 的 Environment 設定修改 ([CLI](cli/agents.md#uran-env))。`default` 沒有設定時用預設值。最多 32 個。

- `domains_mode` (預設 `inherit`)：網域白名單
    - `inherit`：用全域的 `uran network` (暫停的除外)
    - `append`：全域加上 `domains`
    - `ignore`：只用 `domains`
- `domains` (預設 空)：規則同 `uran network allow` (含 `host:port` 與 IP)，最多 500
- `packages_mode` (預設 `inherit`)：套件白名單，同 `domains_mode`
- `npm`、`nuget`、`pypi` (預設 空)：規則同 `uran package allow`，各最多 500
- `package_requests` (預設 `approve`)：agent 以 `request_package` 申請白名單外的套件時
    - `approve`：建立核准 `package`，核准後加入白名單
    - `inherit` 的 Environment 加到全域，其他加到自己的清單
    - `deny`：拒絕，也不能申請[學習模式](mcp-tools.md#請求)
- `components` (預設 `[]`)：[環境元件](architecture.md#環境元件)，例如 `["node@26", "node@24", "rust@1.100"]`，最多 12 個
    - 種類為 `node`、`python`、`rust`、`dotnet`、`playwright`，版本為一到三段數字；同種的第一個是預設版本
    - 以 `uran env components` 或 WebUI 修改：安裝成功才寫入設定，不要手動改
    - agent 以 `request_component` 申請時依 `package_requests`：`approve` 建立核准 `component`，核准後安裝並加入
- `lifecycle` (預設 `idle`)：`idle`：沒有 session、轉送 (永久或 WebUI 的暫時轉送) 超過 `idle_minutes` 時停止容器，下次使用時再啟動
    - `always`：`uran start` 一併啟動，不停止
- `idle_minutes` (預設 `30`)：5..=1440
- `forwards` (預設 `[]`)：永久轉送的 port，1024..=65535，最多 16 個
    - 每筆是 port，或 `{ port = 5173, host = "app" }`：以 `https://app.localhost:<web.dev_port>` 開啟
    - `host`：1 到 63 個字元，小寫英數與 `-`，頭尾不能是 `-`，不收 `xn--` 開頭；所有 Environment 不可重複，也不可與 `web.hostname` 衝突
    - 沒有 `host` 的：不同 Environment 不可重複，也不可是 `web.port`；主機的 `127.0.0.1:<port>` 轉送到容器內的同一個 port
    - port 被占用或容器沒在執行時，之後再試
    - 有永久轉送的 Environment 不因閒置停止
    - 增加是放寬：`uran env set` 要 `--yes`，WebUI 要確認
    - agent 以 `request_forward` 經核准加入
- `secrets` (預設 空)：給 agent 的 secret，`<環境變數名稱> = "<說明>"`，最多 32 個
    - 以 [`uran env secret`](cli/agents.md#uran-env-secret) 或 WebUI 的環境頁修改；值不在 `settings.toml`，存在 `~/.uran/secrets/env-<Environment>.<名稱>`
- `secrets_paused` (預設 空)：`secrets` 中暫停的名稱，以 `uran env secret pause|resume` 修改。不在 `secrets`、或有 `mcp` 用它登入的拒絕
- `secret_files` (預設 空)：給 agent 的機密檔案，`<檔名> = { about = "<說明>", mask = ["<key>"], plain = ["<key>"] }`，最多 16 個
    - `paused = true`：暫停，以 `uran env secret-file pause|resume` 修改；檔案移到沒有掛載的 `secret-files/<編號>.paused/`。直接改這個檔案時，`uran start` 後才移走，在那之前不開始回合
    - `mask`：另外要遮蔽的 key；`plain`：不要遮蔽的 key。沒列的依[預設](security.md#秘密的比對)
    - 以 [`uran env secret-file`](cli/agents.md#uran-env-secret-file) 或 WebUI 的環境頁修改；內容不在 `settings.toml`
- `mcp` (預設 空)：agent 可接的 [MCP Server](mcp-servers.md)，`<名稱> = { url = "https://…", secret = "<secret 的名稱>" }`，最多 16 個
    - `secret` 可省略：以 OAuth 登入，或不用登入。要是同一個 Environment 的 `secrets`
    - 網址的主機一併開放，不列在 `domains`
    - 以 [`uran env mcp`](cli/agents.md#uran-env-mcp) 或 WebUI 的環境頁修改；增加是放寬
- `slot` (預設 自動分配)：固定 IP 的編號，`default` 為 0，其他為 1..=32
    - 之後不變，不要手動修改

<!-- -->

- **實際的網域**：依 `domains_mode` 合併後一律加上 `api.anthropic.com`、`platform.claude.com`，與 `mcp` 的網址的主機
- **網路**：agent 容器的固定 IP 為 `10.231.0.(10 + slot)`
    - portia 固定為 `10.231.0.9`
    - 其他服務與編輯容器從 `10.231.0.128/25` 動態分配
- **白名單**：egress、portia 依來源 IP 套用該 Environment 的白名單
    - 動態位址與不符的來源用全域白名單
    - egress 對其他位址沒有放行規則
    - Portia 稽核的 `client_name` 為 Environment 名稱
- **套用**：網域改變時重新載入執行中的 egress，套件改變時重建 portia，見 [architecture.md](architecture.md#白名單的套用)
- **放寬**：實際的網域或套件多了任何一個，改為 `append`、`ignore` 也算
    - `uran env set` 要 `--yes`，WebUI 稽核記 `loosening: true`
- **新增**：容器在第一次使用時建立，`lifecycle = always` 時由 `uran start` 建立
- **刪除**：還有 Agent 屬於它或有執行中的 session 時拒絕
    - 移除它的容器，固定 IP 之後可能分給新的 Environment
    - `uran start` 移除已刪除的 Environment 留下的容器，有 session 時保留並警告
- **重建**：每個 Environment 的容器各自判斷，仍有 session 時沿用舊容器
    - 沿用時掛載或 managed 設定不符就拒絕開新 session；排入的回合等重建後[自動開始](web/chats.md#回合)

## `[hosts.<名稱>]`

加入的[遠端 uran](hosts.md)，以 `uran host add`、`remove` 修改，2 秒內生效，不必 `uran start`。最多 16 台。私鑰在 `secrets/host-<名稱>`，由這台[解鎖](encryption.md#遠端的-uran)時金鑰在 `secrets/vault-<名稱>`。

- `destination`：`帳號@主機:port`，主機可以是區域網路或本機的位址，IPv6 寫成 `[::1]`
- `host_key`：`類型 base64`，不同時不連線
- `directs` (預設 空)：那台可以[指揮](hosts.md#指揮)、交接檔案與用在流程的本機 Agent，`["*"]` 為全部；以 `uran host direct` 修改，新增屬於放寬。`<主機>:<Agent>` 為另一台主機的，由這台[轉送](hosts.md#兩台-worker-之間)，不含在 `*` 內
- `servers` (預設 空)：那台可以連哪些 Environment [分享的 server](hosts.md#連-server)；另一台主機的寫成 `<主機>:<Environment>`。以 `uran host share-server` 修改，新增屬於放寬
- `egress` (預設 沒有)：那台的[對外網路](hosts.md#對外網路)由這台提供；以 `uran host egress` 修改，開啟屬於放寬
    - `slot`：0 到 199，uran 分配，稽核以它分辨是哪一台
    - `allow` (預設 空)：另外只給那一台的網域、`host:port`，最多 200 個，新增屬於放寬
- `memory` (預設 `ask`)：那台的 Agent 改的[記憶](hosts.md#記憶)怎麼進這台。`ask` 等你決定，`auto` 直接收下 (放寬)，`off` 不同步；以 `uran host memory <名稱> --mode` 修改

## `[host_access]`

- `enabled`：讓其他電腦的 uran 連到這台，預設 `false`；`uran host allow` 開啟 (放寬)，`uran host allow --stop` 關閉並切斷現有的連線
- `follows`：這台的設定[跟著](hosts.md#設定跟著)哪一台電腦 (key 的指紋)，預設沒有；`uran host allow --follow` 設定 (放寬)，不帶時停止
- `uplink`：這台的對外網路由 `follows` 那台提供，由它決定，不能自己改
- `names`：連進來的電腦 (key 的指紋) 在這台的名稱，以 `uran host allow --name` 設定，沒有指定時為 `manager` (已有別台用這個名稱時沒有)；這台的 Agent 以 `<名稱>:<Agent>` 指揮它的 Agent

## `[ssh.<名稱>]`

以 `uran ssh` ([CLI](cli/ssh.md)) 或 WebUI 的環境頁修改，私鑰在 `secrets/ssh-<名稱>`。最多 32 個。

- `environment`：可使用的 Environment
- `destinations`：`帳號@主機:port`，1 到 16 個
- `host_keys`：`主機 類型 base64`，每台主機至少一個
- `paused` (預設 `false`)：暫停，以 `uran ssh pause|resume` 修改；不放行目的地，也不載入 key
- 不合格的項目在存檔時拒絕；手動改出的不放行、不載入

## 權限模式

`[permissions]`：要核准的動作與 managed-settings 的規則，各自設定怎麼處理。原則是以通知取代禁用。以 `uran permission` ([CLI](cli/policy.md#uran-permission)) 或 WebUI 的「設定 → 內建規則」逐條修改。

| 模式 | 行為 |
|---|---|
| `deny` | 拒絕 (只用於規則與 `forward`) |
| `ask` | 詢問：核准，或 WebUI 對話的權限詢問 |
| `notify` | 直接執行，WebUI 的待辦顯示通知 |
| `silent` | 直接執行，只留稽核 |

- `permissions.<動作>` (預設 `ask`)：`package`、`component`、`forward`、`transfer`、`schedule`
    - `schedule`：Agent 建立[定期排程](web/schedules.md#狀態)與[盯 MR](web/schedules.md#盯-mr)。`ask` 時等你啟用，`notify`、`silent` 時立即生效；不經核准
    - `forward` 可設 `deny`：Agent 申請轉送 port 時直接拒絕，不建立核准；你自己仍可轉送
    - 其他的 `notify`、`silent`：請求立即核准 (核准者 `auto`) 並套用，失敗時每 30 秒重試
- `permissions.redefine` (預設 `notify`)、`permissions.package_source` (預設 `ask`)：一次設定下表同一分類的所有 `Bash(...)` 規則，以 `uran config set` 或 WebUI 的「設定 → 權限」修改
    - 不另外存，等於逐條設定 `permissions.rules`；各條模式不同時顯示 `mixed`
    - 設為 `ask` 的指令，在沒有人能回答的地方 (不受信任的任務回合) 等於拒絕
- `permissions.rules."<規則>"`：內嵌 managed-settings 的 deny、ask 規則 (`uran permission list` 列出)，下次 session 生效
    - 預設依風險分類 (寫死在程式，設定不能改分類)

| 分類 | 例子 | 預設 |
|---|---|---|
| 高風險：讀秘密、改 credential、registry 或 remote、連到遠端或發佈、繞過規則比對 | `Read(~/.netrc)`、`Bash(npm * --registry*)`、`Bash(git config *)`、`Bash(ssh *)`、`WebSearch` | `deny` |
| 高風險：在主機上會執行的 workspace 檔案 (你執行 git、開 VS Code、進入資料夾、用 Claude Code 時) | `.git/hooks`、`.vscode`、`.envrc`、`.husky`、`.pre-commit-config.yaml`、`.mcp.json` | `deny` |
| 編輯 workspace 的 `CLAUDE.md`、`.claude/` | `Edit(//workspace/**/CLAUDE.md)` | `ask` |
| 臨時換套件來源 (`permissions.package_source`)：不經過 uran 的套件代理 | `Bash(npx --registry*)`、`Bash(npm *--userconfig*)`、`Bash(*UV_EXTRA_INDEX_URL*)`、`Bash(dotnet restore*--configfile*)` | `ask` |
| 由 stdin 執行 shell | `Bash(sh)`、`Bash(bash)`、`Bash(zsh)`、`Bash(sh -s*)`、`Bash(bash -s*)` | `ask` |
| 由 stdin 執行程式 | `Bash(python -)`、`Bash(python3 -)`、`Bash(node -)` | `notify` |
| 以 curl、wget 上傳 | `Bash(curl*-d *)`、`Bash(curl*--upload-file*)`、`Bash(wget*--post-*)` | `notify` |
| 以完整路徑執行 | `Bash(/usr/*)`、`Bash(/bin/*)`、`Bash(/sbin/*)`、`Bash(/opt/*)` | `silent` |
| 讓之後的指令代表別的 (`permissions.redefine`) | `Bash(alias *=*)`、`Bash(hash -p *)`、`Bash(git -c include*.path=*)` | `notify` |
| 背景執行 | `Bash(uran-bg start*)` | `notify` |
| 其他內嵌在 deny 的 | `Bash(tmux kill-*)`、`Bash(uran-connect *)`、`Edit(//workspace/**/.gitlab-ci.yml)`、`Edit(~/.claude/CLAUDE.md)` | `notify` |
| 其他內嵌在 ask 的 | `Bash(claude mcp *)` | `ask` |

- 有 SSH 金鑰 (`[ssh]`) 時，`Bash(ssh *)`、`Bash(*/bin/ssh *)` 的預設改為 `notify`
- 放寬 (`deny` < `ask` < `notify` < `silent`) 需 `--yes`；不認得的值視為內嵌的位置 (動作為 `ask`)
- **通知**：符合 `notify` 規則時通知，存遮蔽秘密後的前 300 字元 (hook 可被 agent 偽造，只用於通知)
    - Bash 指令在執行前由 hook 拆開後比對 (heredoc、`cd x && …`、包裝指令內的也算)，指令失敗也通知；被拒絕的不通知
    - 檔案路徑 (前 256 字元) 在執行後比對
- `agents.<名稱>.approves` 多了可代核准的名稱、[`conduct`](#agents名稱) 放寬也是放寬
- **暫時允許**：WebUI 對話中編輯 `CLAUDE.md`、`.claude/` 的詢問可選「允許 1 小時」、「這段對話都允許」、「永久允許」
    - 1 小時與這段對話記在 core daemon 的記憶體，daemon 重啟後失效
    - 永久允許把那條規則改為 `notify` (放寬，寫稽核)
    - 不受信任的任務回合與 `uran agent` 的 session 沒有 WebUI 的權限詢問，照 managed-settings 處理

## web

- `web.enabled` (預設 `false`)：啟用要 `--yes`
- `web.port` (預設 `1781`)：1024..65535，WebUI 啟用時改變要 `--yes`
- `web.dev_port` (預設 `1782`)：1024..65535，[HTTPS 轉送](architecture.md#https-轉送)的 port；WebUI 沒啟用也能用
    - 有 HTTPS 轉送時，不可是 `web.port`、`db.forward` 或其他轉送的 port
    - 改變後幾秒內換 port
- `web.hostname` (預設 `uran.localhost`)：瀏覽器網址的網域，Host 與 Origin 以 `<web.hostname>:<web.port>` 比對
    - 小寫的 DNS 名稱：`localhost` 或含 `.` 的名稱，IDN 用 punycode
    - 不接受 IP、尾點、萬用字元、埠號
    - 仍只監聽 `127.0.0.1` 與 `[::1]`
    - `localhost`、`*.localhost` 由瀏覽器解析到 loopback，用本機 CA 的憑證
    - 其他名稱要自己解析到 `127.0.0.1`，並要有 [`uran web cert`](cli/README.md#uran-web) 的自備憑證，否則 WebUI 不啟動
    - WebUI 啟用時改變要 `--yes`，WebUI 上唯讀
- `web.user` (預設 `uran`)：登入帳號：`[a-z][a-z0-9-]{2,31}`
- `web.idle_minutes` (預設 `30`)：閒置多久登出：5..=480，延長要 `--yes`
- `web.max_hours` (預設 `12`)：登入後的有效時間，一直有操作也要重新登入：1..=72，延長要 `--yes`
- `web.chat_minutes` (預設 `300`)：[對話](web/chats.md#回合)每個回合的時限 (分鐘)：1..=1440，延長要 `--yes`
    - 等使用者回答權限詢問的時間不計入，最多不計入同樣的長度；逾時沒回答的計入
- `web.background_minutes` (預設 `10`)：回合已回答完、留下的背景指令閒置多久就[停止](web/chats.md#回合)並通知 (分鐘)：0..=1440，`0` 為不停止
- `web.self_wakes` (預設 `20`)：你沒有回覆的期間，Agent 在一段對話 (含它的 Thread) 最多可以設幾次[稍後喚醒](web/schedules.md#稍後喚醒)：0..=1000，提高要 `--yes`。`0` 為不能設定，已經約好的照常喚醒
- `web.watch_wakes_per_day` (預設 `40`)：[盯的 MR](web/schedules.md#盯-mr) 有變動時，每段對話 24 小時內最多喚醒幾次：1..=1000，提高要 `--yes`
- `web.watch_pipelines` (預設 `"all"`)：Agent [盯 MR](web/schedules.md#pipeline-結束) 時，最多可以選哪些 pipeline 結果來喚醒：`off`、`failed`、`success`、`all`。Agent 沒選時不喚醒；範圍變大要 `--yes`
- `web.chat_images` (預設 `true`)：保存 Agent 讀到的圖片，在[對話](web/chats.md#圖片)中顯示；圖片不能遮蔽秘密，不想存在主機時關閉。已保存的留到對話刪除
- `web.text_app` (預設 `"default"`)：[文字檔用哪個 App 開](web/chats.md#用電腦上的-app-開啟)，`default` (系統預設的文字編輯器)、`zed`、`vscode`、`cursor`、`sublime`，限 macOS。App 要裝在「應用程式」資料夾
- `web.artifacts` (預設 `true`)：Agent 可以給你看[頁面、圖片與開發中的網站](web/artifacts.md)。關閉後 Agent 沒有這兩個 tool，連結顯示成文字，左側也沒有「Artifacts」；已保存的留著
- `web.artifact_comments` (預設 `true`)：可以[在 Artifact 上留言](web/artifacts.md#留言與選方案)。`web.artifacts` 關閉時無效
- `web.reply` (預設 `true`)：可以[回覆對話中的某一則](web/chats.md#回覆某一則)
- `web.agent_reply` (預設 `true`)：請 Agent 標出它在回覆哪一則，每個回合多用一點 token。`web.reply` 關閉時無效
- `web.suggest_replies` (預設 `true`)：請 Agent 在回覆最後附上[建議的回答](web/chats.md#建議的回答)，每個回合多用一點 token
- `web.relay_words` (預設 `true`)：請主對話盡量[轉傳原文](web/threads.md#轉給-thread-的原文)，沒必要就不重寫你的話與 Thread 的回覆。只是偏好，不限制它自己寫。只用在開了[指揮](web/modes.md)的 Agent
- `web.step_reminder` (預設 `true`)：上一回合有[步驟](web/chats.md#計畫)沒標完成時，在你或主對話的下一則訊息附一句，請 Agent 更新。約 100 token，步驟沒有變動時只附一次
- `web.search` (預設 `true`)：頂列的[搜尋](web/screens.md#搜尋)與快捷鍵。只影響這台的 WebUI，儲存後立即生效
- `web.new_chat_agent` (預設空字串)：WebUI 新增對話時 Agent 選單先選哪個。空字串為清單的第一個，其他主機的寫成 `<主機>:<agent>`，例如 `vm:main`
    - Agent 不存在或那台連不上時，選這台的第一個。從某個 Agent 新增時仍用那個 Agent
    - 只影響這台的 WebUI，儲存後立即生效

<!-- -->

- `web.enabled = true` 且已執行 `uran web passwd` 時，`uran start` 啟動 WebUI。
- 改變後執行 `uran start` 套用，會重啟 core daemon；`web.idle_minutes`、`web.max_hours` 不重啟。`web.chat_minutes`、`web.background_minutes`、`web.chat_images`、`web.suggest_replies`、`web.artifacts`、`web.artifact_comments`、`web.reply`、`web.agent_reply`、`web.relay_words`、`web.step_reminder`、`web.text_app`、`web.self_wakes`、`web.watch_wakes_per_day`、`web.watch_pipelines` 不用套用，下一個回合、下一次設定喚醒、下一次檢查、下一次開檔時生效。
- 手動改出錯誤值時所有 uran 指令都拒絕，`uran config` 也是，要手動修正 `settings.toml`。

WebUI 上哪些設定能直接改、要確認或唯讀見 [WebUI](web/README.md#設定)。

## lobby

```toml
[lobby]
enabled = true
mentions = 6
```

- `lobby.enabled` (預設 `false`)：開啟[對話大廳](web/lobby.md)，開啟要 `--yes`，因為 Agent 可以互相 `@`。關閉時 WebUI 不顯示大廳、Agent 沒有大廳的 tool，話題保留
- `lobby.mentions` (預設 `6`)：你的每則訊息，Agent 之間最多接力幾次：0..=20，提高要 `--yes`；`0` 為 Agent 不能互相 `@`
- 不用套用，儲存後立即生效

## 設定遷移

升級後讀取 `settings.toml` 時自動套用新的遷移，先備份為 `settings.toml.bak-<毫秒>`，權限 0600，只留最新的 3 個。設定比 binary 新時拒絕啟動。

會放寬權限的遷移停在那一步 (`2026122801_approve_at_once`、`2026123101_looser_coordinator` 除外)：

| 項目 | 行為 |
|---|---|
| 相關功能 | 停用，fail closed |
| `uran status` | 顯示 |
| `uran config migrate` | 顯示內容，`--yes` 套用 |
| `uran config set` | 拒絕存檔 |

- `2026110401_legacy_settings`：移除舊版的 `project_roots`、`[job]`、`[worker]`、`[oberon]`
- `2026111501_gitlab_scope_by_kind`：舊的 `gitlab.projects` 與 `authors` 轉成 `mr`、`issue` 的專案與 `trusted_users`
- `2026120101_gitlab_single_scope`：`mr`、`issue` 的範圍合併成 `gitlab.projects`、`groups`
    - 設 `allow.clone = false`，要用時以 `uran config set gitlab.allow.clone true --yes` 開啟
    - 兩類的範圍不同時要 `uran config migrate --yes`，因為合併後只在其中一類的專案也能做另一類的事
- `2026120501_agents`：移除 `auto.max_agents`、`auto.task_minutes`、`auto.daily_limit`，自動套用
    - 改為各 Agent 的 `auto.concurrency`、`auto.task_minutes`，舊值不轉移
- `2026121401_remove_auto`：移除 `[auto]` 與各 Agent 的 `auto` (規則、並行數、分鐘數)，自動套用
    - 沒寫的 `gitlab.allow.approve`、`gitlab.allow.mr_update` 寫成 `false`，`gitlab.approval.claim` 寫成 `ask` (保留舊版較嚴的行為)
- `2026122103_split_gitlab_triggers`：拆開觸發者與信任的使用者，自動套用
    - `gitlab.trigger_users` 設為空 (沒有人能觸發，要用時以 `uran config set gitlab.trigger_users ... --yes` 設定)；`trusted_users` 保持原樣，之後只決定內容是否可信
- `2026122101_compact_window`：移除各 Agent 的 `compact` 百分比 (1–100，改用預設的容量；`0` 不動)，`compact_tokens` 低於 100000 的改成 100000，自動套用
- `2026120801_web_hostname`：`web.hostname = "localhost"` 且沒有自備憑證時改為 `uran.localhost`，自動套用
- `2026122110_remove_supervises`：移除各 Agent 的 `supervises` (Supervisor 已移除)，自動套用
- `2026122120_work_modes`：`coordinates` 不是空的 Agent 加上 `modes = ["coordinate"]` (清單保留)，其他 Agent 不加 (只有對話、任務佇列關閉)，自動套用
- `2026122201_rule_names`：`permissions.rules` 中改寫過的規則換成新的名稱，模式不變，自動套用
    - `Bash(*/ssh *)` 等 15 條網路工具 → `Bash(*/bin/ssh *)`
    - `Bash(*PARSE*)` → `Bash(*PARSECHECKOUT*)`、`Bash(*PARSE-CHECKOUT*)`、`Bash(*CORE.SPARSE*)`
- `2026122801_approve_at_once`：各 Agent 的 `conduct.approve_delay` 是 `30` (原本的預設) 時改為 `0`，其他數值不動，自動套用
    - 這會放寬 (代核准不再等待)，但不停下來等你確認；分不出特意設的 `30`，要等待的在 Agent 頁再調回來
- `2026123101_looser_coordinator`：各 Agent 的 `conduct.approve_per_turn` 是 `5` 時改為 `0` (不限)、`conduct.wakes_per_hour` 是 `12` 時改為 `60` (都是原本的預設)，其他數值不動，自動套用
    - 這會放寬，但不停下來等你確認；分不出特意設的，要原本上限的在 Agent 頁再調回來

`tasks.db` 的遷移自動套用，不需確認。既有的 `tasks.db` 改 schema 前先以 `VACUUM INTO` 備份為同目錄的 `tasks.db.bak-<原本的版本>` (0600，只留最新的 3 個)，備份失敗時不遷移。退回上一版時，`uran stop` 後以備份取代 `tasks.db`，並刪除同目錄的 `tasks.db-wal`、`tasks.db-shm` (留著時 SQLite 會把備份之後的內容寫回來)；之後新增的任務與核准不在備份內。

## 稽核

- **Claude Code**：tool 與參數、拒絕、prompt
- **egress**：每個連線的 host、放行或封鎖
- **egress-oberon**：oberon 連 GitLab 的 host、放行或封鎖
- **egress-github**：oberon-github 連 GitHub 的 host、放行或封鎖
- **egress-github-fetch**：github-fetch 連 `github.com` 的 host、放行或封鎖
- **Portia**：套件、版本、決策
- **uran：`state/audit/`**：設定變更、Task List 的狀態轉換、GitLab 操作
    - WebUI 的操作，見 [WebUI](web/README.md#webui-的稽核)
    - 日檔以 UTC 分日，保存 90 天

<!-- -->

- `gitlab`：agent 的每個 GitLab tool 呼叫一筆
    - `agent`、`op`、`task_id`、`project`、`iid`、`detail`、`session`、`redacted`、`result`、`reason`
    - `detail`：`review` 的 `action`、`push` 的分支或 `resolve_thread` 的 `discussion_id`
    - `result`：`ok`、`pending`、`error`，`pending` 是建立了核准
    - `reason`：錯誤原因，主機路徑換成通用訊息
    - `redacted`：結果中遮蔽了憑證時的位置與類別，最多 20 處，不含憑證本身
    - 不含留言與描述的內容
- `gitlab_api`：oberon 的每個 GitLab API 呼叫：`at`、`method`、`path`、`status`、`ms`
    - `path` 不含 query，連線失敗時 `status` 為 0
- `gitlab_api_dropped`：oberon 未送出的紀錄超過 2000 筆而丟棄的筆數 `count`
- `reply_sent`：daemon 發出核准的回覆 (`propose_reply`)：`approval_id`、`task_id`、`agent`、`kind`、`project_id`、`iid`
    - `original_sha256`、`final_sha256`、`edited`，不含內容
    - `key_shapes_confirmed`：是否為你編輯並確認過含 key 形狀的內容

<!-- -->

- **偽造 Claude 事件**：agent 可送假事件或灌資料
    - 網站與套件紀錄無法偽造
- **collector 中斷**：中斷期間的 Claude 事件遺失
- **磁碟滿**：寫入失敗只記 log
    - WebUI 的寫入類操作例外：稽核寫不進去就拒絕該操作
