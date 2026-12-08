# 設定

設定存在 `~/.uran/settings.toml`，只經子指令修改 ([cli.md](cli.md))，不手寫檔案。容器的網路見 [architecture.md](architecture.md#網路)。

## 資料目錄

```
~/.uran/                     0700 (URAN_HOME 可改)
├── settings.toml            設定
├── secrets/                 秘密 (0600)；WebUI 的密碼雜湊 web-password
├── tls/                     Portia 與 WebUI 的憑證 (見下表)
├── state/                   建置紀錄、session (sessions/)、Task List tasks.db (0600)、core daemon 的 pid 與 log、Auto 的開關 auto.toml 與輸出 auto.log、學習模式 learn.toml、Claude 設定項目的來源 claude-sources.toml、登錄的 plugin marketplace claude-marketplaces.toml、主機稽核 audit/、WebUI 的待確認提案 web-proposals.json、訂閱配額 quota.json、誘餌檔的鎖 decoy-locks.json、系統用量的取樣 trend/、全域鎖
├── agent/home/              agent 的 home (agent 可寫；~/.claude.json、~/.gitconfig；其中的 .claude/ 只是掛載點)
├── agent/claude/            agent 的 ~/.claude (agent 可寫：對話紀錄、登入狀態)
├── agents/<名稱>/           Agent 的 Tool 權限 settings.json (agent 唯讀)
├── environments/<名稱>/     Environment 的 CLAUDE.md 與 settings.json，掛載方式見下方「掛載」
├── claude/                  全域的 Claude 設定 (所有 Environment 共用，agent 唯讀)；plugin 在 plugins/<名稱>/
├── github/                  uran claude add github:… 的暫存輸出 (0700，讀完即刪除)
├── claude-edit/             uran agent --edit-claude 進行中的複本與空的 workspace (結束後移除)
├── mirrors/                 GitLab 專案的 bare mirror <project_id>.git (oberon 可寫、agent 唯讀；只增不減)
└── build/                   由 binary 寫出的 compose、設定與衛星原始碼 moons/

~/uran-workspace/            agent 的工作區 (掛在容器的 /workspace；可設定，見 workspace)
└── <agent>/                 每個 agent 一個資料夾 (預設 main)
```

| 路徑 | 說明 |
|---|---|
| `build/` | 每次執行都由 binary 重新寫出，改了也會被蓋回 |
| `tls/` | Portia 的 CA 與憑證，見下表 |
| `tls/web-ca.*`、`web.*`、`web-state.json`、`web-custom.*` | WebUI 的憑證 (`web-custom.*` 為 `uran web cert` 的自備憑證)，見 [web.md](web.md#設定與資料) |

| Portia 的憑證 | 說明 |
|---|---|
| CA 的私鑰 | 0600，只在主機 |
| CA 的名稱限制 | 只能簽 `portia` |
| 產生 | `uran start`、`uran agent` 時 |
| 重新產生 | 缺少、被換掉或剩不到 30 天時 |
| `state.json` | 記到期日與簽發的 CA |

## Claude 設定的層級

| 層級 | 容器內 | 主機上 | 誰控制 | agent |
|---|---|---|---|---|
| managed：全域、安全 | `/etc/claude-code/managed-settings.json`、`managed-mcp.json`、`CLAUDE.md` | 內嵌在 `build/` | uran | 唯讀 |
| Agent 的 Tool 權限 | `/etc/uran/agents/<agent>/settings.json` | `~/.uran/agents/<agent>/settings.json` | 使用者，在 WebUI 的 Agent 頁 | 唯讀 |
| 全域：所有 Environment 共用 | CLAUDE.md：`/etc/uran/claude/CLAUDE.md` | `~/.uran/claude/` | 使用者，在 WebUI「設定 → Claude」或 `--edit-claude` | 唯讀 |
| | settings.json：合併進 Environment 的 | | | |
| | `rules/`、`output-styles/`、`skills/`、`commands/`、`agents/`、`hooks/`：在 `~/.claude/` 底下 | | | |
| | `plugins/`：`/etc/uran/plugins`，claude 以 `--plugin-dir` 逐一載入 | | | |
| Environment | `~/.claude/CLAUDE.md` | `~/.uran/environments/<名稱>/CLAUDE.md` | 使用者，在 WebUI 的 Environment 頁或 `uran env claude` | 唯讀 |
| | `~/.claude/settings.json`：全域與 Environment 合併的 `build/claude/<名稱>/settings.json` | `~/.uran/environments/<名稱>/settings.json` | | |
| | | | 開啟[讓 Agent 修改](#讓-agent-修改-environment-的-claude-設定)時：agent | 可寫複本 |
| 專案：單一 agent | `/workspace/<agent>/CLAUDE.md`：agent 的記憶 | workspace 的 `<agent>/` | 使用者與 agent | 可寫 |
| | `CLAUDE.local.md`、`.claude/` | | | |
| agent 狀態 | `~/.claude/` 的其他內容：對話紀錄、憑證、plugin | `~/.uran/agent/claude/` | agent | 可寫，所有 session 共用 |
| | `~/.claude.json` | `~/.uran/agent/home/` | | |

- managed-settings 的 git 規則依設定產生。
- session 以 `claude --settings` 帶入 `~/.uran/agents/<名稱>/session.json`：開 session 前由 Agent 的 Tool 權限與 managed 設定的 deny、ask、hooks、statusLine 產生 (`disableAllHooks: false`)。組織的 server-managed settings 使 Claude Code 略過 uran 的 managed 設定檔時，規則與 hook 仍由這一層生效；env (OTel) 與 autoMode 不在這一層。
- managed `CLAUDE.md` 以 `@` 引入全域的 CLAUDE.md。
- 使用者經 WebUI 在容器內讀寫專案層的 `CLAUDE.md`。

| 項目 | 說明 |
|---|---|
| 加入項目 | [`uran claude add`](cli.md#uran-claude)：本機路徑、GitHub 或範圍內 GitLab 的網址、`github:`、`gitlab:` 或 marketplace 的 skill、rule、command、agent、output style、hook、plugin；`uran claude marketplace` 登錄 marketplace |
| 在主機上編輯 | `uran config edit claude` 編輯 CLAUDE.md，`claude-settings` 編輯 settings.json |
| | 以 `$VISUAL`、`$EDITOR` 編輯複本，都沒設定時用 `vi` |
| | 檢查通過才取代原檔 |
| | 有錯時原檔不變，編輯內容留在 `<檔名>.rejected` |
| | 其他項目直接編輯 `~/.uran/claude/` 下的檔案 |
| 在編輯容器內修改 | [`uran agent --edit-claude`](#uran-agent---edit-claude) |
| 套用 | WebUI 改 settings.json 與全域、Environment 的 CLAUDE.md 時原地覆寫 |
| | WebUI 的修改，新的 session 立即生效 |
| | `uran config edit`、`--edit-claude` 改的在下次 `uran start` 生效 |
| | 其他項目納入 agent 容器的 stamp，重建容器後生效：WebUI 系統頁的「套用」、`uran start` 或 `uran agent` |
| | 重建時仍有 session：WebUI 等它們結束，CLI 只警告 |
| 載入順序 | CLAUDE.md 全部載入：managed → 全域 → Environment → Agent 的 `/workspace/<agent>/CLAUDE.md` → repo 內的 |
| | settings.json 的值：managed > Agent 的 Tool 權限 > 合併的 `~/.claude/settings.json` |
| | 權限不分層級：deny > ask > allow |
| 合併全域與 Environment | 物件逐鍵合併，Environment 覆蓋全域 |
| | `permissions.allow`、`ask`、`deny`、`additionalDirectories` 取聯集，全域的在前、不重複 |
| | 其他值以 Environment 的為準，其他陣列也是 |
| | 任一份不是 JSON object 或是 symlink 時拒絕產生，fail closed |
| 預設 | 第一次使用時由內建預設值 `runtime/claude-defaults/` 建立，之後不覆蓋 |
| 檢查 | 目錄與檔案不可是 symlink 或硬連結 |
| | 擁有者為目前使用者，group、other 不可寫 |
| | UTF-8，每檔最多 256 KiB |
| | `settings.json`、`CLAUDE.md` 以外合計最多 1024 個檔案 |
| | 目錄最多 8 層，`rules/`、`plugins/` 等本身算第 1 層 |
| | `settings.json` 必須是 JSON object |
| | 不符合時拒絕啟動，不改用預設值 |
| 優先 | managed 設定一律優先，deny 規則、hook、telemetry 改不掉 |
| | 使用者設定可以加 hook、權限規則 |
| | statusLine 固定由 managed 設定提供 ([訂閱配額](architecture.md#訂閱配額))；使用者設定的 `statusLine` 指令仍由它輸出狀態列 |
| | 沒有自己的 `statusLine` 時，改由 `hooks/statusline.sh` (WebUI「設定 → Claude → Status line」編輯；一般檔案，symlink 不執行) 輸出 |
| | hook 腳本放在 `hooks/`，以 `~/.claude/hooks/…` 參照，agent 改不到 |
| 掛載檢查 | 建立 agent 容器前，`~/.uran/agent/` 下的掛載點被換成 symlink 或型別不符時換回並警告 |
| | 建立後以容器內 root 讀 mountinfo：每個掛載點恰好一個、讀寫方式正確，`~/.claude` 底下與 `/etc/claude-code` 沒有多出的掛載 |
| | 建立後與每次開 session 前，以容器內 root 讀 `/etc/claude-code/managed-settings.json`、`managed-mcp.json`、`CLAUDE.md`，必須與 `~/.uran/build/` 的來源完全相同 |
| | 建立後不符時移除容器並失敗 |
| | 容器執行中不符且仍有 session 時，`uran start`、`uran agent` 拒絕，結束 session 後再 `uran start` |
| 注意 | `~/.uran/agent/claude/` 下的 `settings.json`、`CLAUDE.md` 等是掛載點，不是設定，不要編輯 |
| | 舊版 agent 自己在 `~/.claude/skills` 等目錄建立的內容留在 `~/.uran/agent/claude/`，被唯讀掛載蓋住 |
| | 要沿用舊內容，請檢查後複製到 `~/.uran/claude/` |
| Agent 的 Tool 權限 | 只能有 `permissions.allow`、`ask`、`deny` |
| | 其他欄位拒絕，例如 hooks、env、apiKeyHelper、defaultMode |
| | 每個清單是字串清單，最多 200 條 |
| | 每條 1..=512 bytes，無控制字元 |
| | 第一次使用 Agent 時建立預設值，比照開發用的沙箱：`allow` 為 `mcp__uran`、`Bash`、`Read`、`Edit`、`Write`、`NotebookEdit`、`Glob`、`Grep`、`Skill`、`Agent`、`LSP`，`ask`、`deny` 為空 |
| | 用意是讓 headless 的 Auto 能執行 Bash 與 `/code-review` 等 skill；managed 的 deny、ask 仍然優先 |
| | `WebFetch` 不預設允許 |
| | 既有的 Agent 不改，要在 WebUI 的 Agent 頁自己加入 |
| | headless 的 Auto 遇到 `ask` 等於拒絕 |
| Environment 的 CLAUDE.md | ≤ 64 KiB |
| | Environment 第一次使用時建立空檔 |
| 不跟隨 symlink | 兩者的目錄與檔案是 symlink 或非一般檔案時拒絕讀寫 |

### 讓 Agent 修改 Environment 的 Claude 設定

使用者開啟後，這個 Environment 的 agent 可以修改容器內的 `~/.claude/CLAUDE.md`、`settings.json`。在 WebUI 的 Environment 頁或以 `uran env claude <名稱> edit --minutes N --yes` 開啟。開啟是放寬，稽核記 `loosening`。

```mermaid
stateDiagram-v2
  [*] --> pending_on: 開啟 1–480 分鐘
  pending_on --> on: 沒有 session，daemon 每 30 秒檢查
  on --> pending_off: 到期或關閉
  pending_off --> review: 沒有 session
  review --> [*]: 套用或捨棄
  pending_on --> [*]: 關閉
```

| 階段 | 容器 |
|---|---|
| `on`、`pending_off` | 重建，`~/.claude/CLAUDE.md`、`settings.json` 改掛 `build/claude/<名稱>/edit/` 的可寫複本 |
| | 複本開始時為 Environment 的 CLAUDE.md 與合併後的 settings.json |
| | managed-settings 改用 `config/managed-settings.claude-edit.json`：拿掉 `Edit(~/.claude/CLAUDE.md)` 禁止規則，並設 `disableBypassPermissionsMode: "disable"` |
| | 可寫的 settings.json 立即生效，但不能以 bypassPermissions 略過 ask 規則 |
| `review` | 重建回唯讀 |
| | uran 讀回複本：不跟隨 symlink、有大小上限、必須是 JSON object |
| | 讀不到時保留原本的內容並列出原因 |
| | 算出 Environment 層的新內容，成為提案，存在 `state/claude-edit/<名稱>/`；與全域相同的部分不寫入 |
| | 刪除全域的鍵或全域清單的項目無法由 Environment 層表達，列為「無法套用的變更」 |
| 套用、捨棄 | 套用才寫回 Environment 的正本，之前不影響正本 |
| | 檢視期間不能直接編輯 Environment 的 Claude 設定 |

### `uran agent --edit-claude`

| 項目 | 說明 |
|---|---|
| 容器 | `uran-agent-edit`，compose service `agent-edit`、profile `edit` |
| | 與 agent 相同的 image、網路、身分、限制、agent home 與狀態 |
| | 用完即移除，同時只能有一個 |
| | 期間算一個 session：不重建 agent 容器，`uran stop`、`uran down` 拒絕 |
| 可寫 | `~/.claude/` 下全域層的 8 項使用者設定掛的是複本 `~/.uran/claude-edit/claude/`，不是正本 |
| workspace | 空的專用目錄 `~/.uran/claude-edit/workspace/`，看不到 agent 的 repo |
| managed 設定 | 以 agent 的為基礎，移除保護使用者設定的規則 |
| | MCP 沒有任何 server |
| | 改檔的 `Edit`、`Write`、`NotebookEdit` 與執行指令的 `Bash` 前都先詢問 |
| | 預設模式固定為 `default`，停用 bypass 模式 |
| | `--no-ask` 不加上面兩項 |
| 結束後 | 複本經同樣的檢查 |
| | 列出新增、刪除、修改的檔案與 `diff -ruN`，清除控制字元；輸入 `y` 套用 |
| | 改到會執行程式或放寬權限的部分時另外列出，需輸入 `yes`：`hooks/`，或 `settings.json` 的 `hooks`、`permissions`、`statusLine`、`env`、`apiKeyHelper` 等欄位 |
| | 編輯期間正本被改過時不套用 |
| | 套用時整個取代 `~/.uran/claude/`，檔案重新寫入，並寫入主機稽核 |
| 限制 | 需要終端機 |
| | 以 `/login` 登入的憑證在共用的狀態目錄，編輯容器可直接使用 |

## engine

| key | 預設 | 說明 |
|---|---|---|
| `engine` | `auto` | `auto`、`podman`、`docker`，偵測規則見 [cli.md](cli.md#共通行為) |

## workspace

| key | 預設 | 說明 |
|---|---|---|
| `workspace` | `~/uran-workspace` | 主機上的絕對路徑，例：`/Volumes/Work/uran-workspace` |
| | | 掛在 agent 與 oberon 的 `/workspace` |

| 操作 | 指令 |
|---|---|
| 設定 | `uran config set workspace <路徑> --yes`，改到預設以外的位置需 `--yes` |
| 恢復預設值 | `uran config unset workspace` |

改變時：

| 項目 | 行為 |
|---|---|
| session | 有 session 時拒絕 |
| 套用 | 停止 core daemon |
| | 下次 `uran start` 或 `uran agent` 以新位置重建 agent 與 oberon 容器 |
| 舊資料 | 不搬移，輸出舊位置 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 拒絕執行，`uran config unset workspace` 仍可使用 |

- 檢查規則見 [architecture.md](architecture.md#安裝與資料) 的 workspace。設定時與每次 `uran start`、`uran agent` 前都檢查。
- `$HOME` 以外的 symlink 不解析。macOS 的 `/tmp`、`/var` 請用 `/private/...`。
- 錯誤訊息附實際路徑。
- macOS 的 Podman machine：VM 只看得到 `podman machine init` 時掛載的目錄。資料目錄與 workspace 各加一個 `-v "$PATH:$PATH"`，例：`podman machine init -v "$HOME/.uran:$HOME/.uran" -v "/Volumes/Work/uran-workspace:/Volumes/Work/uran-workspace"`。
- workspace 改變時需重新建立 Podman machine。

## db

| key | 預設 | 說明 |
|---|---|---|
| `db.enabled` | `false` | 內建 PostgreSQL，以 [`uran db enable`、`disable`](cli.md#uran-db) 修改 |
| | | 啟用後下次 `uran start` 啟動，compose profile 為 `db` |
| | | 停用時移除 db 容器，保留 volume `uran_db-data` |

## 掛載

| `build/` 內的掛載 | 容器 | 說明 |
|---|---|---|
| `config/allowlist.txt` | egress | `uran network` 產生，預設只有 `api.anthropic.com` 與 `platform.claude.com` |
| `config/access.conf`、`config/egress/<Environment>.txt` | egress | 依 [`[environments]`](#environments名稱) 產生 |
| | | 掛在 `/etc/squid/access.conf`、`/etc/squid/env/` |
| `config/portia.toml` | portia | `uran package` 產生 |
| `config/registry/` | portia | 私有套件 registry 的憑證 `<名稱>` 與 CA `<名稱>.ca.pem`，唯讀 |
| | | 沒有設定時是空目錄 |
| `config/allowlist-oberon.txt` | egress-oberon | 由 `gitlab.url` 產生，未啟用時為空 |
| `config/allowlist-github.txt` | egress-github | 固定只有 `github.com` (`uran claude add github:…`) |
| `config/managed-settings.json`、`managed-mcp.json` | agent | 掛在 `/etc/claude-code/` |
| | | managed-settings 內嵌的版本依 `gitlab.force_push`、`agent.git_discard` 調整 git 規則 |
| `config/managed-settings.claude-edit.json` | agent | 「讓 Agent 修改」生效中的 Environment 改掛在 `/etc/claude-code/managed-settings.json` |
| `config/hooks/` | agent | 掛在 `/opt/uran/hooks` |
| `config/tls/ca/` | agent | Portia 的 CA 公開憑證，掛在 `/etc/uran/ca` |
| `config/tls/portia.crt`、`portia.key` | portia | Portia 的憑證與私鑰 |
| `config/empty.md`、`config/empty/` | agent | 唯讀佔住 `/workspace/CLAUDE.md`、`CLAUDE.local.md`、`.claude` |
| `compose.environments.yml`、`compose.environments.podman.yml` | compose | 依 `[environments]` 產生：`default` 以外每個 Environment 一個 agent 服務 |
| `workspace/CLAUDE.md` | agent | 掛為 `/etc/claude-code/CLAUDE.md` |
| `db/init/` | db | |

| 資料目錄、workspace 的掛載 | agent | 編輯容器 | oberon | oberon-github |
|---|---|---|---|---|
| workspace → `/workspace` | 可寫 | `claude-edit/` 的空專用目錄 | 可寫 | — |
| `agent/home` → `/home/agent`、`agent/claude` → `~/.claude` | 可寫 | 可寫 | — | — |
| `claude/` → `~/.claude/` 底下的使用者設定 | 唯讀 | 複本，可寫 | — | — |
| `claude/plugins/` → `/etc/uran/plugins` | 唯讀 | — | — | — |
| `agents/` → `/etc/uran/agents` | 唯讀 | — | — | — |
| `claude/CLAUDE.md` → `/etc/uran/claude/CLAUDE.md` | 唯讀 | — | — | — |
| `environments/<Environment>/CLAUDE.md` → `~/.claude/CLAUDE.md` | 唯讀 | — | — | — |
| `build/claude/<Environment>/settings.json` → `~/.claude/settings.json` | 唯讀 | — | — | — |
| `mirrors/` → `/mirrors` | 唯讀 | — | 可寫 | — |
| `github/<隨機>/` → `/out` | — | — | — | 可寫，只在執行的那一次 |

- 「讓 Agent 修改」生效中，agent 的 `~/.claude/CLAUDE.md`、`settings.json` 改掛 `build/claude/<Environment>/edit/` 的可寫複本。
- agent 與編輯容器的掛載建立後以 mountinfo 驗證。
- `/mirrors` 必須恰好一筆且唯讀，其下不可有其他掛載。
- 編輯容器不可有 `/mirrors`。

| volume | 掛給 |
|---|---|
| `uran_db-data` | db |
| `uran_portia-audit` | portia、audit-report (唯讀) |
| `uran_audit-egress` | audit、audit-report (唯讀) |
| `uran_audit-claude` | telemetry、audit-report (唯讀) |

稽核保存 90 天。稽核 volume 都不掛給 agent。

## 私有套件 registry

`[[package.upstreams.npm]]`、`[[package.upstreams.nuget]]` 是 Portia 的上游，依檔案中的順序查詢。以 `uran package upstream` 修改 ([cli.md](cli.md#私有套件-registry))。沒有設定時 Portia 只用公有 registry。

| 欄位 | 預設 | 說明 |
|---|---|---|
| `name` | 必填 | 上游名稱 |
| | | `public` 為公有 registry `registry.npmjs.org`、`api.nuget.org`，不帶其他欄位 |
| `url` | 必填，`public` 除外 | 正規化後的網址 |
| | | host 不可為本機：`localhost`、`127.0.0.0/8`、`0.0.0.0/8` |
| | | host 不可為 link-local `169.254.0.0/16`，包括雲端 metadata |
| | | host 不可為 metadata 服務或 uran 自己的服務 |
| | | IPv4 只接受點分十進位，`2130706433`、`0x7f.0.0.1` 等數字形式拒絕 |
| | | 區域網路的私有位址可用 |
| `auth` | `none` | `basic`、`bearer`、`apikey` |
| `allow_http` | `false` | 接受 `http://` |
| `ca` | 無 | 私有 CA 的 PEM 憑證，不可含私鑰，64 KiB 以內 |

| 項目 | 行為 |
|---|---|
| 憑證 | 存在秘密 `registry-<名稱>` |
| | 不在 `settings.toml`、`portia.toml`、環境變數與 image |
| | 與其他秘密一樣列入已知秘密，用於 GitLab 留言與 push 的比對、WebUI 與 Prospero 紀錄的遮蔽 |
| | basic 另含密碼本身 |
| | 讀不到時 GitLab 留言與 push 拒絕 |
| 交付 | 每次執行寫到 `build/config/registry/<名稱>`，0644，`build/` 為 0700 |
| | 整個目錄唯讀掛到 portia 容器的 `/etc/portia/registry`，其他容器都沒有這個掛載 |
| | 不屬於目前設定的檔案會被移除 |
| `portia.toml` | 清單不是空的生態系寫出 `[[<生態系>.upstreams]]`，`credential_file`、`ca_file` 指向掛載的檔案 |
| | 白名單與 `enforce` 不變 |
| 檢查 | 存檔與產生 `portia.toml` 前檢查名稱、網址、CA |
| | 手動改成不合規則的值時所有指令拒絕執行 |
| 上限 | 每個生態系 8 個上游 |
| 重建 | 清單、憑證或 CA 改變時重建 portia |
| 連線 | 只有 portia 連到私有 registry，不經 egress |
| | agent 的 egress 白名單不變 |

## agent 容器

| key | 預設 | 說明 |
|---|---|---|
| `agent.memory`、`agent.cpus` | `8g`、`4` | `agent.cpus` 超過容器引擎可用的 CPU 數時自動調降並警告 |
| `agent.git_user_name`、`agent.git_user_email` | `Claude Agent`、`claude-agent@localhost` | |
| `agent.image_max_age_days` | `7` | 0..365，`0` 不提醒 |
| | | 建置超過這麼多天時 `uran start`、`uran agent` 提醒執行 `uran start --rebuild` ([過舊提醒](cli.md#uran-start---rebuild-與-claude-code-版本)) |
| `agent.apt_packages` | 空 | agent image 額外安裝的 Ubuntu 套件 ([規則](#agentapt_packages)) |
| | | `uran config set` 時以空白或 `,` 分隔 |
| `agent.telemetry` | `false` | 使用統計關閉，設 `DISABLE_TELEMETRY=1` |
| | | 依 feature gate 開放的功能無法使用，例如 Advisor |
| | | 設為 `true` 需 `--yes` |
| | | `true` 時 `uran agent`、`uran agent --edit-claude` 與 Auto 開 session 前移除這個變數，使用資料送到 Anthropic |
| | | `true` 時錯誤回報與自動更新仍關閉 |
| | | 開啟後 feature gate 的功能仍未開放 ([待查](roadmap.md#待查)) |
| | | 下一個 session 生效，`uran status` 顯示 |
| `agent.audit_source` | `otel` | 稽核 (Prospero 的 Tool、Prompt、拒絕的操作) 的來源：`otel` 或 `hook` |
| | | `otel`：managed-settings 的 OTel 變數把 Claude Code 的事件送到 telemetry |
| | | `hook`：不設 OTel 變數，改由 `/opt/uran/hooks/audit` 送出同樣格式的紀錄 ([architecture.md](architecture.md#稽核的-hook)) |
| | | 組織的 server-managed settings 以自己的 OTel 變數蓋掉 uran 的時候用 `hook` |
| | | `hook` 的拒絕以 hook 推得 (deny 規則、使用者拒絕、auto mode)，使用者拒絕的在下一個 prompt 才送出；改為 `hook` 需 `--yes` |
| | | 下次 `uran start` 重建 agent 容器後生效 |
| `agent.git_discard` | `ask` | 容器內丟棄未提交變更的 `git reset --hard`、`git clean -fd`，含 `rtk` 前綴 |
| | | `deny`、`ask`、`allow` 寫進 agent 的 managed-settings：deny、ask 或不限制 |
| | | 放寬需 `--yes`，下次 `uran start` 重建 agent 容器後生效 |
| | | headless 的 auto 遇到 `ask` 等於拒絕 |
| `agent.decoys` | `true` | [誘餌檔](architecture.md#誘餌檔)：碰到時停止並鎖住整個 Environment |
| | | 關閉是放寬，需 `--yes`；daemon 20 秒內套用 |
| `agent.decoy_locations` | `system home root` | 誘餌的位置，三者的子集合，見[誘餌檔](architecture.md#誘餌檔) |
| | | `system`：`/opt/backup`、`/srv/deploy`、`/var/backups` |
| | | `home`：agent home 的 `~/.ssh`，所有 Environment 共用，碰到時每個執行中的 Environment 都停止 |
| | | `root`：`/root`，提權後才讀得到 |
| | | `uran config set` 時以空白或 `,` 分隔，重複的只留一個 |
| | | 移除位置是放寬，需 `--yes`；daemon 20 秒內套用 |
| | | 手動改成不合法的值時用全部 |
| `agent.lsp` | 空 | 開 session 時載入的 LSP 語言 ([規則](#agentlsp)、[功能](code-analysis.md#lsp)) |
| | | `uran config set` 時以空白或 `,` 分隔 |
| `agent.npm_min_age_days` | `3` | 0..365 |
| | | 建置 agent image 時 Claude Code、Playwright 與其相依只用發佈超過這麼多天的版本 |
| | | 縮短或設為 `0` 需 `--yes`，`0` 是不冷卻 |
| | | 改變後下次 `uran start` 重建 image |

| 項目 | 設定 |
|---|---|
| 身分 | 以 `~/.uran/agent/home` 擁有者的 uid、gid 執行 |
| | 擁有者是 root 時拒絕啟動 |
| | Podman 在容器內為 1000，以 keep-id 對應到主機使用者 |
| | `cap_drop: ALL`、`no-new-privileges`、`pids_limit`、`agent.memory`、`agent.cpus` |
| image | Claude Code 與 Playwright 用 `latest` |
| | 實際版本記在 `/opt/uran/claude-code-version`、`/opt/uran/playwright-version` |
| | Chromium build 記在 `/opt/uran/chromium-build` |
| 掛載 | 可寫：workspace `/workspace`、agent home、Claude 狀態目錄 `~/.claude` |
| | 其餘唯讀，包括 `/mirrors` |
| 套件 | npm、PyPI、NuGet 指向 Portia，不跑 install script |
| | 容器一律設 `NPM_CONFIG_REPLACE_REGISTRY_HOST=npmjs` |
| | 沒有私有 npm 上游時，`portia.toml` 設 `restore_tarball_urls = true` |
| | 這時 `package-lock.json` 的 `resolved` 保留 `registry.npmjs.org`，下載仍經 Portia ([Portia 設定](../moons/portia/docs/configuration.md#npmnugetpypi)) |
| | 有私有 npm 上游時網址照常改寫成 Portia |
| | PyPI 的 `uv.lock`、`poetry.lock` 記錄 Portia 的網址 |
| 程式分析工具 | ast-grep 與 `uran-sinks` 一律安裝 ([功能](code-analysis.md)) |
| | `agent.lsp` 的語言以 build arg `URAN_LSP` 傳入，Containerfile 的檢查腳本再以整個字串比對檢查 |
| 額外 Ubuntu 套件 | 建置 agent image 時以 `apt-get install --no-install-recommends --` 安裝 `agent.apt_packages`，值為 TOML 字串陣列 |
| | 名稱規則與 `--yes` 見[下方](#agentapt_packages) |
| | CLI 檢查後設為 build arg `URAN_APT_PACKAGES`，Containerfile 內的 `check-apt-packages.sh` 再以整個字串比對檢查 |
| | 清單改變時重建 agent image 與容器 |
| Claude Code 對外流量 | `runtime/compose.yml` 為容器固定設 `DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`、`DISABLE_AUTOUPDATER` |
| | `agent.telemetry = true` 時，`uran agent` 以 `/usr/bin/env -u DISABLE_TELEMETRY` 啟動 session |
| | Claude Code 只要有這個變數就關閉，在使用者層級 settings 的 `env` 設 `"0"` 無效 |
| | 使用統計的 host 不在 egress 白名單時仍會被擋 |
| npm 冷卻期 | `agent.npm_min_age_days` 以 build arg `URAN_NPM_MIN_AGE_DAYS` 傳入 |
| | `check-versions.sh --before` 檢查天數，算出 now − N 天的 UTC 時間 |
| | 以 `npm install -g --before=<時間>` 安裝，`0` 時不加 |
| | Chromium 版本隨 Playwright 一併冷卻 |
| | 值納入 build.stamp |
| 權限規則 | `managed-settings.json` deny 遠端破壞性 git、網路工具、環境變數列印、憑證檔 |
| | `managed-settings.json` ask 修改 Claude 設定 |
| | force push 依 `gitlab.force_push` 放進 deny、ask 或移除：`git push --force`、`-f`、`+refspec`，含 `rtk` 前綴 |
| | 丟棄變更依 `agent.git_discard` 放進 deny、ask 或移除 |
| | managed-settings 改變時重建 agent 容器 |
| 用量回報 | managed-settings 的 hook 執行 `sh /opt/uran/hooks/report` ([architecture.md](architecture.md#用量回報-hook)) |
| | hook 事件：`PostToolUse`、`PostToolUseFailure`、`Stop`、`SubagentStop` |
| 稽核 | OTel 設定在 managed-settings，agent 無法關閉 |
| | `uran.project` 欄位為 agent 名稱 |

### `agent.apt_packages`

例：`uran config set agent.apt_packages "ffmpeg imagemagick" --yes`

| 項目 | 行為 |
|---|---|
| 名稱 | Debian 套件名稱 `[a-z0-9][a-z0-9+.-]+`，2..64 字元 |
| | 不以 `-` 結尾，apt-get 視為移除 |
| | 最多 32 個，重複的只留一個 |
| | 不接受版本 `pkg=1.0`、架構 `pkg:amd64`、`-` 開頭的選項、路徑、空白與 shell 字元 |
| `--yes` | 加入任何新套件都需要 |
| | 移除、清空 `""` 與 `unset` 不需要 |
| 套用 | 下次 `uran start` 或 `uran agent` 重建 agent image 與 agent 容器，image 只重跑安裝這一步 |
| | 有 session 時沿用舊容器並警告 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 在建置前拒絕執行 |
| | `uran config unset agent.apt_packages` 仍可使用 |
| 風險 | 套件的 postinst 在建置時以 root 執行 |
| | 信任 Ubuntu 官方套件庫，簽章驗證不變 |
| | 順帶裝入 `nc`、`ssh` 等網路工具時 build 失敗 |

### `agent.lsp`

例：`uran config set agent.lsp "typescript python csharp" --yes`

| 項目 | 行為 |
|---|---|
| 值 | `typescript`、`python`、`csharp` 的子集合，TOML 字串陣列 |
| | 只接受全小寫的這三個名稱，重複的只留一個 |
| `--yes` | 加入 `csharp` 時需要，因為它會執行 repo 的程式 ([風險](architecture.md#已知風險)) |
| | 其他語言與移除不需要 |
| 套用 | 下次 `uran start` 或 `uran agent` 重建 agent image 與 agent 容器，只安裝設定的語言 |
| | 有 session 時沿用舊容器並警告 |
| | 下一個 session 依新設定載入 LSP |
| 手動修改的錯誤值 | `uran start`、`uran agent` 在建置前拒絕執行 |
| | `uran config unset agent.lsp` 仍可使用 |

## GitLab connector (oberon)

| key | 預設 | 說明 |
|---|---|---|
| `gitlab.enabled` | `false` | 為 `true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| | | 開啟需 `--yes` |
| `gitlab.url` | 無 | `https://host[:port]`，host 小寫 |
| | | 不含路徑、帳密、query |
| | | 改變需 `--yes` |
| `gitlab.bot_username` | 無 | bot 帳號 |
| | | 改變需 `--yes` |
| `gitlab.trusted_users` | 無 | 最多 100，可觸發任務 |
| | | 加人需 `--yes` |
| | | 只有他們 @bot 的留言是對 agent 說的話 |
| | | bot 帳號也依名單判斷 |
| | | `bot_username` 在名單內時，agent 開的 MR 指定 bot 審查、或 bot 加的觸發 label 就成為新任務 |
| | | 例：一個 agent 處理 Issue、另一個審它開的 MR |
| `gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` | 未設定 | 最多 100 |
| | | 有設定時這一類完全以它取代 `trusted_users`：觸發者、建立者、`CONTEXT.md` 的文字 |
| | | `unset` 後回到全域名單 |
| | | 空字串表示這一類沒有人可信 |
| | | 實際名單多了人需 `--yes`，unset 後變大也算 |
| `gitlab.projects`、`gitlab.groups` | 無 | bot 管的範圍，各最多 100 |
| | | 專案為路徑或 id，群組含子群組 |
| | | MR、Issue、clone、push、開 MR 都只限範圍內 |
| | | core 與 oberon 都檢查 |
| | | core 沒有 token，專案路徑以 oberon 回報的為準 |
| | | 新增項目需 `--yes` |
| `gitlab.exclude.projects`、`gitlab.exclude.groups` | 無 | 排除的專案與群組，各最多 100 |
| | | 專案為路徑或 id，群組含子群組 |
| | | 優先於範圍 |
| | | 所有能力都適用：輪詢、checkout、clone、push、`read_mr` 等 |
| | | core 與 oberon 都檢查 |
| | | 移除項目會讓範圍變大，需 `--yes` |
| `gitlab.read_mr_out_of_scope` | `ask` | `read_mr` 讀範圍外的 MR：bot 看得到、未被排除的 |
| | | `ask`：每個 MR 每個任務核准一次，核准動作 `read mr` |
| | | `deny`：拒絕 |
| | | 改為 `ask` 需 `--yes` |
| `gitlab.since` | 第一次啟用時自動寫入 | 例：`2026-11-27T00:00:00.000Z` |
| | | 之前建立的 To-Do、加上的 label 不處理 |
| `gitlab.poll_interval` | `60` | 輪詢間隔，60..3600 秒 |
| `gitlab.branch_prefix` | `uran/` | agent 只能 push 這個前綴 (或 `gitlab.extra_branch_prefixes`) 的分支 |
| `gitlab.extra_branch_prefixes` | 空 | 另外允許 push 的分支前綴 (例：`fix/`、`feat-`)，最多 10 個，規則同 `branch_prefix`，不可重複 |
| | | 增加需 `--yes` |
| | | 小寫，以 `/` 或 `-` 結尾 |
| | | 改變需 `--yes` |
| | | 例外是別人開的 MR 的來源分支，每次 push 都要核准 ([cli.md](cli.md#gitlab-oberon) 的 `push`) |
| `gitlab.comment_visibility` | `internal` | `internal`：只有專案成員看得到的 internal note |
| | | `public`：需 `--yes` |
| | | 下次 `uran start` 生效，`uran status` 顯示目前的設定 |
| | | GitLab 規定 internal thread 裡的回覆一律 internal |
| | | 觸發的 thread 是 internal 時，新的 thread 也維持 internal |
| `gitlab.state_labels` | `true` | 以 `agent::queued`、`awaiting-approval`、`reviewing`、`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped` 顯示狀態 |
| | | MR 用 `reviewing`，Issue 用 `working` |
| | | 換狀態時移除其他 `agent::` label |
| `gitlab.allow.review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr` | `true` | 能力開關：處理 MR、處理 Issue、留言、更新 Issue、clone、push、開 MR |
| | | `push` 也用於 `link_repo` |
| | | `create_mr` 需要 `push` |
| `gitlab.allow.approve`、`mr_update` | `false` | approve MR、設定 MR 的 reviewer |
| `gitlab.comment_any` | `ask` | `comment_on`：對範圍內任一 MR、Issue 留言 (不需 claim)。`deny` 拒絕、`ask` 每則都要 `uran approval approve` (核准綁定 agent、專案、iid 與清洗後的內容；整則放進核准的摘要，清洗後超過 1500 字元的拒絕)、`allow` 直接發出 |
| | | 另需 `allow.comment` 與對應的 `review_mr`、`process_issue`；清洗同 `comment` |
| | | 放寬 (`deny` → `ask` → `allow`) 需 `--yes` |
| `gitlab.mr.triggers` | `reviewer mention` | MR 的 To-Do 觸發，各自開關：`reviewer` 指定 bot 為 reviewer，`mention` 在 MR 或留言 @bot |
| `gitlab.issue.triggers` | `assignee mention` | Issue 的 To-Do 觸發：`assignee` 指派給 bot，`mention` @bot |
| | | 以空白或 `,` 分隔，空字串為全部關閉：只剩觸發 label、`uran task add --mr`、`--issue` 與 WebUI 建立的任務 |
| | | 開啟 (含 unset 恢復預設) 需 `--yes`，關閉不需 |
| | | 關閉的 To-Do 不建任務，log 記 `trigger_off` |
| | | 觸發只負責建立任務，要不要自動處理由各 Agent 的 [Auto](#agents名稱) 決定 |
| `gitlab.mr.label`、`gitlab.issue.label` | `ai-review`、`ai-task` | 觸發 label：範圍內開啟中、帶這個 label 的 MR 或 Issue 成為任務，不需 @bot |
| | | 空字串關閉，改名需 `--yes` |
| | | 最後一次加上 label 的人視為觸發者 |
| | | 觸發者同樣要在 `trusted_users`、Developer 以上，且晚於 `since` |
| | | 略過草稿 MR、帶 `skip-ai` 的、機密的 Issue |
| | | MR 的最新 commit 穩定 10 分鐘後才審，同一個 commit 只審一次 |
| | | 每小時最多 20 個 |
| `gitlab.mr.allow_untrusted_creators`、`gitlab.issue.allow_untrusted_creators` | `false` | 建立者不在 `trusted_users` 也處理，任務標為 untrusted |
| | | 開啟需 `--yes` |
| `gitlab.mr.max_changed_files` | `200` | 1..=1000，提高需 `--yes` |
| `gitlab.mr.max_related` | `5` | `request_related_mrs` 一次最多幾個 MR，1..=20 |
| | | 提高需 `--yes` |
| | | WebUI 直接改，稽核記 `loosening: true` |
| | | 每次請求仍需核准 |
| `gitlab.mr.large_mr` | `ask` | 變更的檔案數超過上限時的處理 |
| | | GitLab 的 `1000+` 或讀不懂的值視為超過 |
| | | 所有觸發方式與 `request_related_mrs` 都套用 |
| | | 相關 MR 的 `ask` 以該請求的核准確認 |
| | | `skip`：不處理，標 `agent::skipped` 並回覆 |
| | | `ask`：保留任務等你 `uran approval approve`，標 `agent::awaiting-approval` |
| | | `ask` 的核准綁定當時的 commit，有新 commit 時重新確認 |
| | | `ask` 被拒絕標 `agent::declined`、逾期標 `agent::expired`，都會回覆 |
| | | `review`：照常處理，需 `--yes` |
| `gitlab.approval.push_ci`、`gitlab.approval.approve` | `ask` | `ask`：push 改到 CI 設定、bot approve 或 unapprove MR 都要 `uran approval approve` |
| | | `auto`：不經核准直接執行，需 `--yes` |
| | | `auto` 的 push 只推剛檢查過的 commit，approve 綁定當下的 HEAD |
| | | `auto` 的執行寫進 events 與主機稽核：`auto-approved …` |
| | | `uran status` 會顯示設為 `auto` 的關卡 |
| | | approve 仍需 `allow.approve` |
| `gitlab.force_push` | `ask` | 不是 fast-forward 的 push |
| | | `deny`：拒絕 |
| | | `ask`：每次 `uran approval approve`，核准綁定新的 commit 與被覆蓋的 commit |
| | | `ask` 核准後 GitLab 上的分支又變了就拒絕 |
| | | `allow`：直接推 |
| | | 推送時一律以 `--force-with-lease` 只覆蓋 oberon 剛讀到的 commit |
| | | 分支要符合 `force_push_branches` |
| | | 容器內的 `git push --force`、`-f`、`+refspec` 也依這個值寫進 managed-settings 的 deny、ask 或不限制，下次 `uran start` 生效 |
| | | 放寬需 `--yes` |
| `gitlab.force_push_branches` | 空 | 可以 force push 的分支 pattern，`*` 為萬用字元，最多 100 |
| | | pattern 不限於 `branch_prefix` |
| | | 別人開的 MR 的分支一律不可 force push |
| | | 空為每個分支前綴加 `*` (`branch_prefix` 與 `extra_branch_prefixes`) |
| | | `force_push = deny` 時不交給 oberon 任何 pattern |
| | | 增加需 `--yes` |
| `gitlab.repo_claude.keep` | `claude_md` | clone 的 repo 保留哪些 Claude 設定 |
| | | `claude_md`：`CLAUDE.md`、`CLAUDE.local.md` |
| | | `claude_dir`：`.claude/` 的 skills、commands、agents、settings 與 hooks |
| | | `mcp`：`.mcp.json`、`.claude.json` |
| | | 其餘以 git sparse-checkout 排除：不進工作目錄、`git status` 乾淨、`commit -a` 不會當成刪除 |
| | | 大小寫與 Unicode 變形也排除 |
| | | 保留更多層需 `--yes` |

`gitlab.allow.*` 開啟需 `--yes`。core 先拒絕，oberon 再拒絕一次。

| 行為 | 說明 |
|---|---|
| 任務鏈 | bot 自己觸發的任務記錄鏈的深度 |
| | 人觸發為 0 |
| | bot 觸發為同一個 MR、Issue 或開出它的任務的深度 + 1 |
| | 超過 3 層時保留任務等你 `uran approval approve`，核准動作 `continue agent chain` |
| | 用意是避免 agent 一直觸發自己 |
| | 拒絕時標 `agent::declined` |
| | 併入進行中任務的 bot 觸發也算一層，超過時不併入，人再觸發才繼續 |
| | 人觸發後深度從 0 重新算 |
| | 同時是大 MR 時只請求一次確認，摘要附上鏈的深度 |
| 固定回覆 | 大 MR 的 skipped、declined、expired 由 core 產生，只含數字 |
| | 回在觸發的 thread |
| | 設定為 internal 但 thread 是公開的時，改發新的 internal note |
| | 需要 `allow.comment` |

### agent 的 repo

| 項目 | 說明 |
|---|---|
| mirror | `~/.uran/mirrors/<project_id>.git`，容器內為 `/mirrors/<project_id>.git` |
| | MR 的 `checkout` 與 `clone` 時由 oberon 更新預設分支、`refs/heads/*`、MR head |
| | 上游刪除的分支 ref 跟著刪除 |
| | 物件不 prune、不 gc |
| 預設路徑 | MR 的 `checkout`：`/workspace/<agent>/gitlab/<group>/<project>/-/mr-<iid>/repo`，與 `CONTEXT.md` 同層 |
| | `clone`：`/workspace/<agent>/gitlab/<group>/<project>/-/repo` |
| 指定路徑 | `path`：agent 資料夾內的相對路徑，或 `/workspace/<agent>/` 開頭 |
| | 每段英數與 `._-`，不以 `.` 開頭 |
| | 1..=512 bytes |
| 建立 | 路徑不存在時建立 |
| | `origin` 為 `/mirrors/<id>.git`，設 `fetch.prune=true` |
| | 物件以 alternates 借用 mirror |
| | sparse-checkout 依 `gitlab.repo_claude.keep` 排除 Claude 設定 |
| | detached HEAD 在目標 commit |
| 已存在 | 同一個專案的 uran repo 不改動，只更新 mirror 與排除清單，回 `created: false` |
| | agent 自己 `git fetch origin`，MR head 在 `origin/merge-requests/<iid>` |
| | 拒絕：sparse-checkout 被關掉、出現排除的 Claude 設定、不是這個專案的 uran repo |
| 登記 | tasks.db 的 `repos` 記錄 agent、路徑、專案 |
| | `checkout`、`clone`、`link_repo` 成功後登記 |
| | 屬於 agent，不隨任務結束刪除 |
| | 同一 agent 與路徑一筆，路徑不分大小寫 |
| | 登記到別的專案時拒絕 |
| | `push` 只能推登記的 repo |

oberon 執行 git 的方式與 push 的防護見 [oberon 架構](../moons/oberon/docs/architecture.md#checkout)，開 MR 的規則見 [cli.md](cli.md#gitlab-oberon)。

### oberon 容器

| 項目 | 設定 |
|---|---|
| 身分 | 與 agent 相同的 uid，clone 的檔案 agent 才能修改 |
| | `cap_drop: ALL`、`no-new-privileges`、唯讀根檔案系統 |
| 掛載 | workspace `/workspace` 與 `~/.uran/mirrors` → `/mirrors`，都可寫 |
| token | 由 core 在控制通道交付，只在記憶體中 |

## Agent 與 Environment

```mermaid
flowchart LR
  A1["Agent reviewer<br/>Auto 規則、並行數"] --> E1["Environment default<br/>uran-agent、10.231.0.10"]
  A2["Agent main"] --> E1
  A3["Agent web"] --> E2["Environment frontend<br/>uran-agent-frontend、10.231.0.11"]
  S1["Session：16 hex<br/>uran agent 或 Auto 的一次執行"] -.-> A1
  E1 --> P["egress、portia<br/>依來源 IP 套用該 Environment 的白名單"]
  E2 --> P
```

| 名詞 | 說明 |
|---|---|
| Agent | 名稱 `[a-z][a-z0-9-]{0,31}`、資料夾 `/workspace/<名稱>`、所屬 Environment、Auto 規則、Tool 權限 |
| | `uran agent <名稱>` 遇到沒有設定的名稱時以預設值加入：Default Environment、沒有規則 |
| | 加入時稽核 `agents` `create` |
| Environment | 一個 agent 容器與它的網域、套件白名單 |
| | 同一個 Environment 的 Agent 共用容器 |
| | `default` 一律存在 |
| | 容器：`default` 為 `uran-agent`，其他為 `uran-agent-<名稱>` |
| Session | Agent 的一次執行：`uran agent` 的互動 session 或 Auto 的一個任務 |
| | id 為 16 個小寫 hex，容器內為 `URAN_SESSION` |
| | 經 miranda 的 `X-Uran-Session` 送到 core |
| | 同一個 Agent 可同時有多個 |

### `[agents.<名稱>]`

以 `uran auto rule`、`uran env assign`、`uran agent <名稱> --model`／`--supervise` 或 WebUI 的 Agent 頁 (含模型與監督) 修改。最多 64 個 Agent。

| key | 預設 | 說明 |
|---|---|---|
| `environment` | `default` | 所屬 Environment，必須存在 |
| | | 下一個 session 生效 |
| `auto.concurrency` | `1` | 1..=4：Auto 同時執行的任務數 |
| | | 這個 Agent 執行中的互動 session 也各佔一個 |
| `auto.task_minutes` | `15` | 1..=120：Auto 每個任務的時間上限 |
| `model` | 無 | claude 的 `--model`，例：`opus`、`sonnet`、`claude-opus-5-5` |
| | | 小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64 |
| | | session 與 Auto 都帶；使用者在 `uran agent -- --model …` 自己指定時以使用者的為準 |
| | | 下一個 session 生效 |
| `supervises` | 空 | 監督的 Agent，最多 16 個，見 [Supervisor](architecture.md#supervisor) |
| | | 必須存在，不能是自己或重複 |
| | | 兩層：列出的 Agent 不能再有 `supervises`，自己也不能被別人監督 |
| `auto.rules` | 空 | 最多 20 條 `{kinds, projects, groups}` |
| | | `kinds`：`mr`、`issue`、`task`，至少一個 |
| | | `projects`：id 或 `group/project`，最多 100 |
| | | `groups`：含子群組，最多 100 |
| | | `projects`、`groups` 都空時為 GitLab 範圍內的全部 |
| | | `task` 是 `uran task add` 的任務，不看專案 |

| 規則的用途 | 說明 |
|---|---|
| Auto 分派 | 見 [cli.md](cli.md#uran-auto) |
| 直接 claim | 任務指定給這個 Agent，或符合它的規則：`claim_task`、`request_related_mrs`、`transfer_task` 不需核准 ([cli.md](cli.md#uran-task)) |

### `[environments.<名稱>]`

以 `uran env` 或 WebUI 的 Environment 設定修改 ([cli.md](cli.md#uran-env))。`default` 沒有設定時用預設值。最多 32 個。

| key | 預設 | 說明 |
|---|---|---|
| `domains_mode` | `inherit` | 網域白名單 |
| | | `inherit`：用全域的 `uran network` |
| | | `append`：全域加上 `domains` |
| | | `ignore`：只用 `domains` |
| `domains` | 空 | 規則同 `uran network allow`，最多 500 |
| `packages_mode` | `inherit` | 套件白名單，同 `domains_mode` |
| `npm`、`nuget`、`pypi` | 空 | 規則同 `uran package allow`，各最多 500 |
| `package_requests` | `approve` | agent 以 `request_package` 申請白名單外的套件時的處理 |
| | | `approve`：建立核准，核准動作 `package` |
| | | 核准後加入白名單並重建 portia：`inherit` 的 Environment 加到全域，其他加到自己的清單 |
| | | `deny`：拒絕 |
| `lifecycle` | `idle` | `idle`：沒有 session 超過 `idle_minutes` 時 daemon 停止容器，每分鐘檢查 |
| | | `idle` 的容器在下次 `uran agent` 或 Auto 時再啟動 |
| | | `always`：`uran start` 一併啟動，不停止 |
| `idle_minutes` | `30` | 5..=1440 |
| `forwards` | `[]` | 永久轉送的 port，1024..=65535，最多 8 個 |
| | | 不同 Environment 不可重複，也不可是 `web.port` |
| | | core daemon 一直把主機的 `127.0.0.1:<port>` 轉送到這個容器內的同一個 port |
| | | 啟動時與每 30 秒對齊設定 |
| | | port 被占用或容器沒在執行時，之後再試 |
| | | 有永久轉送的 Environment 不因閒置停止 |
| | | 增加是放寬 |
| | | `uran env set <名稱> forwards …` 需 `--yes` |
| | | WebUI 要經確認對話框 |
| | | agent 以 `request_forward` 經核准加入 |
| `slot` | 新增時自動分配 | 固定 IP 的編號 |
| | | `default` 為 0，其他為 1..=32 且不重複 |
| | | 之後不變，新增或刪除其他 Environment 不改變既有的 IP |
| | | 不要手動修改 |

| 項目 | 行為 |
|---|---|
| 實際的網域 | 依 `domains_mode` 合併後一律加上 `api.anthropic.com`、`platform.claude.com` |
| 網路 | agent 容器在 `agents` 網路的固定 IP `10.231.0.(10 + slot)` |
| | 其他服務與編輯容器從 `10.231.0.128/25` 動態分配 |
| egress | `config/access.conf` 每個 Environment 一條 `src <IP>/32`，對應 `config/egress/<名稱>.txt` |
| | 動態位址用全域白名單 |
| | 其他位址沒有放行規則 ([Ariel 設定](../moons/ariel/docs/configuration.md#掛載點)) |
| portia | `portia.toml` 每個 Environment 一筆 `[[clients]]`：`ips` 為固定 IP，白名單為實際的套件 |
| | 不符的來源用全域白名單 ([Portia 設定](../moons/portia/docs/configuration.md#clients)) |
| | 稽核的 `client_name` 為 Environment 名稱 |
| 套用 | 網域或套件改變時重寫 `build/` 並重建執行中的 egress、portia |
| 放寬 | 實際的網域或套件多了任何一個，改為 `append`、`ignore` 也算 |
| | 放寬時 `uran env set` 需 `--yes`，WebUI 稽核記 `loosening: true` |
| 新增 | 容器在第一次使用時建立 |
| | `lifecycle = always` 時由 `uran start` 建立 |
| 刪除 | 還有 Agent 屬於它時拒絕 |
| | 有執行中的 session 時拒絕 |
| | 刪除時移除它的容器，固定 IP 之後可能分給新的 Environment |
| | `uran start` 移除設定中已不存在的 Environment 留下的容器 |
| | 這些容器有 session 時保留並警告 |
| 重建 | 每個 Environment 的容器各自比對 stamp：`state/agent-<名稱>.stamp`，default 為 `state/agent.stamp` |
| | 仍有該 Environment 的 session 時沿用舊容器 |
| | 沿用時掛載配置或 managed 設定不符就拒絕開新 session |

## `[auto]`

Auto 的開關、並行數與每個任務的分鐘數在各 Agent ([上方](#agents名稱)、[cli.md](cli.md#uran-auto))。

| key | 預設 | 說明 |
|---|---|---|
| `auto.duration_minutes` | `30` | `uran auto start` 沒給 `--minutes` 時的期間，1..=1440 |
| | | 延長需 `--yes` |
| `auto.order` | 空 | 分派順序：同一個任務符合多個 Agent 的規則時交給最前面的 |
| | | 沒列出的 Agent 依名稱排在後面 |
| | | 每個名稱必須是已設定的 Agent，不可重複 |
| | | 以 `uran auto order` 設定 |

- 以 `uran auto rule` 或 WebUI 改 Agent 的規則、並行數與分鐘數，不需 `--yes`。開啟 Auto 本身需要。
- core daemon 每 10 秒重讀，不必重啟。讀不到或格式錯誤時，這一輪不啟動新的任務。
- 開關存在 `~/.uran/state/auto.toml` 的 `[agents.<名稱>]`，只有主機可寫。
- 下列情況視為關閉：格式錯誤、不是一般檔案、名稱不合規則、期間超過 1440 分鐘。

## web

| key | 預設 | 說明 |
|---|---|---|
| `web.enabled` | `false` | 啟用需 `--yes` |
| `web.port` | `1781` | 1024..65535 |
| | | WebUI 啟用時改變需 `--yes` |
| `web.hostname` | `uran.localhost` | 瀏覽器網址的網域；Host 與 Origin 以 `<web.hostname>:<web.port>` 比對 |
| | | 小寫的 DNS 名稱：`localhost` 或含 `.` 的名稱，IDN 用 punycode；不接受 IP、尾點、萬用字元、埠號 |
| | | 仍只監聽 `127.0.0.1` 與 `[::1]`；`localhost`、`*.localhost` 由瀏覽器解析到 loopback，其他名稱由使用者解析到 `127.0.0.1`，例如 `/etc/hosts` |
| | | `localhost`、`*.localhost` 沒有自備憑證時用本機 CA 簽發的憑證 |
| | | 其他名稱需要 [`uran web cert`](cli.md#uran-web) 的自備憑證，否則 WebUI 不啟動 |
| | | WebUI 啟用時改變需 `--yes`；WebUI 上唯讀 |
| `web.user` | `uran` | 登入帳號：`[a-z][a-z0-9-]{2,31}` |
| `web.idle_minutes` | `30` | 閒置多久登出：5..=480 |
| | | 延長需 `--yes` |
| `web.max_hours` | `12` | 登入後的有效時間，一直有操作也要重新登入：1..=72 |
| | | 延長需 `--yes` |

- 啟動條件：`web.enabled = true` 且已執行 `uran web passwd`。
- `uran start` 時建置並啟動 titania，compose profile 為 `web`。core daemon 監聽 `127.0.0.1:<port>` 與 `[::1]:<port>`。
- 改變後執行 `uran start` 套用，會重啟 core daemon。
- 手動改出錯誤值時所有 uran 指令都拒絕執行，`uran config` 也是。這時需手動修正 `settings.toml`。

WebUI 能改哪些設定鍵 (直接改、待確認、唯讀) 見 [web.md](web.md#設定)；行為與安全設計見 [web.md](web.md)。

## 設定遷移

`settings.toml` 的 `config_version` 記錄套用過的遷移，遷移在 `core/src/migrations/`。讀取時依序套用較新的遷移。有變更時先備份原檔再寫回，備份為 `settings.toml.bak-<毫秒>`，權限 0600。`config_version` 比 binary 新時拒絕啟動。

會放寬權限的遷移停在那一步：

| 項目 | 行為 |
|---|---|
| 相關功能 | 停用，fail closed |
| `uran status` | 顯示 |
| `uran config migrate` | 顯示內容，`--yes` 套用 |
| `uran config set` | 套用前拒絕存檔 |

| 遷移 | 內容 |
|---|---|
| `2026110401_legacy_settings` | 移除舊版的 `project_roots`、`[job]`、`[worker]`、`[oberon]` |
| `2026111501_gitlab_scope_by_kind` | 舊版數字的 `gitlab.projects` 與 `authors` 轉成 `mr`、`issue` 的專案與 `trusted_users` |
| `2026120101_gitlab_single_scope` | `mr`、`issue` 的範圍合併成 `gitlab.projects`、`groups` |
| | `mode = "off"` → `allow.review_mr`、`process_issue = false` |
| | `allow_approve` → `allow.approve` |
| | 沒設 `label` 的寫成空字串，維持關閉 |
| | 設 `allow.clone = false`，因為舊版沒有 clone |
| | clone 可用在範圍內任一專案，不需要 GitLab 上的觸發 |
| | 升級者需以 `uran config set gitlab.allow.clone true --yes` 開啟 |
| | 兩類都有範圍但不同時，需要 `uran config migrate --yes` |
| | 因為合併後只在其中一類的專案也能做另一類的事，例如 push |
| `2026120501_agents` | 移除 `auto.max_agents`、`auto.task_minutes`、`auto.daily_limit` |
| | 改為各 Agent 的 `auto.concurrency`、`auto.task_minutes`，沒有每日上限 |
| | 舊值不轉到任何 Agent |
| | 沒有規則的 Agent 只會收到指定給它的任務，不放寬，自動套用 |
| `2026120801_web_hostname` | `web.hostname = "localhost"` 且沒有自備憑證 (`uran web cert`) 時改為 `uran.localhost`，自動套用 |
| | 有自備憑證或其他名稱時不變 |

`tasks.db` 的遷移在 `core/src/migrations/tasks/`，版本記在 SQLite 的 `user_version`。自動套用，不需確認：

| 遷移 | 內容 |
|---|---|
| `2026110401_create_tasks`、`2026110402_external_tasks`、`2026111001_approvals` | Task List、外部任務欄位、核准，即舊版 v1..v3 |
| `2026120102_clone_slots` | clone 的 slot 與權杖，已由 `2026120301_repos` 取代 |
| `2026120103_held_tasks` | `held`：等待確認的任務 |
| | 既有已取消的 GitLab 任務標為已通知 |
| `2026120201_task_chain` | `chain`：bot 自己觸發的任務鏈深度，既有任務為 0 |
| `2026120202_linked_slots` | slot 的 `repo`：`link_repo` 登記的資料夾 |
| `2026120301_repos` | `repos`：agent 登記的 repo |
| | 舊 slot 的 repo `gitlab/<專案路徑>/<n>/repo` 與 `link_repo` 的資料夾登記進來 |
| | 同一 agent 的路徑只差大小寫時保留最早的 |
| | 刪除 `slots` |
| `2026120302_todos` | `todos`：agent 的 todo |
| `2026120303_handovers` | `handovers`：任務交接請求，已由 `2026120501_agents` 刪除 |
| `2026120304_approval_items` | `approval_items`：分項處理的核准中已成功的項目與結果，用於相關 MR 的重試 |
| `2026120501_agents` | `tasks.assignee`：指定的 Agent |
| | `auto_runs`：Auto 的每一次執行 |
| | 等待中的交接寫一筆任務事件後刪除 `handovers` |
| `2026120502_usage` | `usage`：hook 回報的用量，保留 30 天 |
| `2026120601_auto_run_slot` | `auto_runs.slot`：同一個 Agent 的第幾個執行，既有紀錄為 0 |
| `2026120701_checklists` | `checklists`、`checklist_items`：review checklist |
| `2026120702_guidance` | `guidance`：supervisor 的建議 |

## 稽核

| 來源 | 內容 |
|---|---|
| Claude Code | tool 與參數、拒絕、prompt |
| egress | 每個連線的 host、放行或封鎖 |
| egress-oberon | oberon 連 GitLab 的 host、放行或封鎖 |
| egress-github | oberon-github 連 `github.com` 的 host、放行或封鎖 |
| Portia | 套件、版本、決策 |
| uran：`state/audit/` | 設定變更、Task List 的狀態轉換 |
| | GitLab 操作：`gitlab`、`gitlab_api`、`gitlab_api_dropped`，見下表 |
| | WebUI 的操作，見 [web.md](web.md#webui-的稽核) |
| | 日檔以 UTC 分日，保存 90 天 |

| GitLab 稽核事件 | 欄位 |
|---|---|
| `gitlab` | core 處理 agent 的每個 GitLab tool 呼叫後寫一筆 |
| | tool：`checkout`、`fetch_discussion`、`clone`、`comment`、`review`、`issue_update`、`mr_update`、`link_repo`、`push`、`create_mr`、`request_related_mrs`、`read_mr`、`read_threads`、`resolve_thread`、`mr_versions`、`read_issue`、`read_reports`、`search_code` |
| | 欄位：`agent`、`op`、`task_id`、`project`、`iid`、`detail`、`session`、`result`、`reason` |
| | `project`：任務的專案路徑，沒有任務時為參數 |
| | `detail`：`review` 的 `action`、`push` 的分支或 `resolve_thread` 的 `discussion_id` |
| | `result`：`ok`、`pending`、`error`，`pending` 是建立了核准 |
| | `reason`：錯誤原因，主機路徑換成通用訊息 |
| | 不含留言與描述的內容 |
| `gitlab_api` | oberon 的每個 GitLab API 呼叫：`at`、`method`、`path`、`status`、`ms` |
| | `path` 不含 query |
| | 連線失敗時 `status` 為 0 |
| | oberon 每 5 秒經控制通道交給 core ([oberon 協定](../moons/oberon/docs/protocol.md#事件)) |
| `gitlab_api_dropped` | oberon 未送出的紀錄超過 2000 筆而丟棄的筆數 `count` |

| 限制 | 說明 |
|---|---|
| 偽造 Claude 事件 | agent 可送假事件或灌資料 |
| | 網站與套件紀錄無法偽造 |
| collector 中斷 | 中斷期間的 Claude 事件遺失 |
| 磁碟滿 | 寫入失敗只記 log |
| | WebUI 的寫入類操作例外：稽核寫不進去就拒絕該操作 |
