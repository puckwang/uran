# 設定

設定存在 `~/.uran/settings.toml`，只經子指令修改 ([cli.md](cli.md))，不手寫檔案。容器的網路見 [architecture.md](architecture.md#網路)。

## 資料目錄

```
~/.uran/                     0700 (URAN_HOME 可改)
├── settings.toml            設定
├── secrets/                 秘密 (0600)
├── tls/                     Portia 與 WebUI 的憑證
├── state/                   Task List tasks.db (0600)、session、daemon 的 log、Auto 的開關、主機稽核 audit/ 等狀態
├── agent/home/              agent 的 home (agent 可寫)
├── agent/claude/            agent 的 ~/.claude (agent 可寫：對話紀錄、登入狀態)
├── agents/<名稱>/           Agent 的 Tool 權限 (agent 唯讀)
├── environments/<名稱>/     Environment 的 CLAUDE.md 與 settings.json
├── claude/                  全域的 Claude 設定 (agent 唯讀)
├── mirrors/                 GitLab 專案的 bare mirror (oberon 可寫、agent 唯讀)
└── build/                   由 binary 寫出的 compose、設定與衛星原始碼

~/uran-workspace/            agent 的工作區，掛在容器的 /workspace，見 workspace
└── <agent>/                 每個 agent 一個資料夾 (預設 main)
```

- `build/` 每次執行都由 binary 重新寫出，改了也會被蓋回。
- Portia 的憑證在 `uran start`、`uran agent` 時產生，缺少、被換掉或剩不到 30 天時重新產生。CA 的限制見 [architecture.md](architecture.md#agent-容器)。
- WebUI 的憑證見 [WebUI](web/README.md#設定與資料)。

## Claude 設定的層級

| 層級 | 主機上 | 容器內 | 誰修改 | agent |
|---|---|---|---|---|
| managed：全域、安全 | 內嵌在 `build/` | `/etc/claude-code/` | uran | 唯讀 |
| Agent 的 Tool 權限 | `~/.uran/agents/<agent>/settings.json` | `/etc/uran/agents/<agent>/` | 使用者，在 WebUI 的 Agent 頁 | 唯讀 |
| 全域：所有 Environment 共用 | `~/.uran/claude/` | CLAUDE.md：`/etc/uran/claude/CLAUDE.md` | 使用者，在 WebUI「設定 → Claude」或 `--edit-claude` | 唯讀 |
| | | settings.json：合併進 Environment 的 | | |
| | | `rules/`、`skills/`、`hooks/` 等：`~/.claude/` 底下 | | |
| | | `plugins/`：`/etc/uran/plugins` | | |
| Environment | `~/.uran/environments/<名稱>/` | `~/.claude/CLAUDE.md`、`settings.json` | 使用者，在 WebUI 的 Environment 頁或 `uran env claude` | 唯讀 |
| | | | 開啟[讓 Agent 修改](#讓-agent-修改-environment-的-claude-設定)時：agent | 可寫複本 |
| 專案：單一 agent | workspace 的 `<agent>/` | `/workspace/<agent>/CLAUDE.md`、`CLAUDE.local.md`、`.claude/` | 使用者與 agent | 可寫 |
| agent 狀態 | `~/.uran/agent/` | `~/.claude/` 的其他內容、`~/.claude.json` | agent | 可寫，所有 session 共用 |

- session 以 `claude --settings` 帶入 `~/.uran/agents/<名稱>/session.json`：Agent 的 Tool 權限，加上 managed 設定的 deny、ask、hooks、statusLine。
- 組織的 server-managed settings 使 Claude Code 略過 uran 的 managed 設定檔時，這些規則與 hook 仍由 `--settings` 生效。env (OTel) 與 autoMode 除外，見 [security.md](security.md#已知風險)。
- `~/.uran/agent/claude/` 下的 `settings.json`、`CLAUDE.md` 等是掛載點，不是設定，不要編輯。

| 項目 | 說明 |
|---|---|
| 加入項目 | [`uran claude add`](cli.md#uran-claude)：skill、rule、command、agent、output style、hook、plugin |
| 在主機上編輯 | `uran config edit claude` 編輯 CLAUDE.md，`claude-settings` 編輯 settings.json |
| | 用 `$VISUAL`、`$EDITOR`，都沒設定時用 `vi` |
| | 檢查通過才取代原檔 |
| | 有錯時原檔不變，編輯內容留在 `<檔名>.rejected` |
| | 其他項目直接編輯 `~/.uran/claude/` 下的檔案 |
| 在編輯容器內修改 | [`uran agent --edit-claude`](#uran-agent---edit-claude) |
| 生效 | WebUI 的修改：新的 session 立即生效 |
| | `uran config edit`、`--edit-claude`：下次 `uran start` |
| | 其他項目：重建 agent 容器後，由 WebUI 系統頁的「套用」、`uran start` 或 `uran agent` 重建 |
| | 重建時仍有 session：WebUI 等它們結束，CLI 只警告 |
| 載入順序 | CLAUDE.md 全部載入：managed → 全域 → Environment → Agent 的 → repo 內的 |
| | settings.json：managed > Agent 的 Tool 權限 > 全域與 Environment 合併的 |
| | 權限不分層級：deny > ask > allow |
| 合併全域與 Environment | 物件逐鍵合併，Environment 覆蓋全域 |
| | `permissions.allow`、`ask`、`deny`、`additionalDirectories` 取聯集 |
| | 其他值與陣列以 Environment 的為準 |
| | 任一份不是 JSON object 或是 symlink 時拒絕，fail closed |
| 預設 | 第一次使用時由內建預設值建立，之後不覆蓋 |
| 檢查 | 目錄與檔案不可是 symlink 或硬連結 |
| | 擁有者為目前使用者，group、other 不可寫 |
| | UTF-8，每檔最多 256 KiB |
| | `settings.json`、`CLAUDE.md` 以外合計最多 1024 個檔案 |
| | 目錄最多 8 層，`rules/`、`plugins/` 等本身算第 1 層 |
| | `settings.json` 要是 JSON object |
| | 不符合時拒絕啟動，不改用預設值 |
| 優先 | managed 設定一律優先，deny 規則、hook、telemetry 改不掉 |
| | 使用者設定可以加 hook、權限規則 |
| | hook 腳本放在 `hooks/`，agent 改不到 |
| 狀態列 | 由 managed 設定提供 ([訂閱配額](architecture.md#訂閱配額)) |
| | 使用者設定有 `statusLine` 時由它輸出 |
| | 沒有時由 `hooks/statusline.sh` 輸出，在 WebUI「設定 → Claude → Status line」編輯 |
| | `statusline.sh` 是 symlink 時不執行 |
| 掛載檢查 | 建立容器前，掛載點被換成 symlink 或型別不符時換回並警告 |
| | 建立後與每次開 session 前，驗證掛載與 managed 設定和主機相同 |
| | 建立後不符時移除容器並失敗 |
| | 執行中不符且仍有 session 時，`uran start`、`uran agent` 拒絕，結束 session 後再 `uran start` |
| Agent 的 Tool 權限 | 只能有 `permissions.allow`、`ask`、`deny`，其他欄位拒絕 |
| | 每個清單最多 200 條，每條 1..=512 bytes，無控制字元 |
| | 新 Agent 的 `allow`：`mcp__uran`、`Bash`、`Read`、`Edit`、`Write`、`NotebookEdit`、`Glob`、`Grep`、`Skill`、`Agent`、`LSP` |
| | `ask`、`deny` 為空，`WebFetch` 不預設允許 |
| | headless 的 Auto 遇到 `ask` 等於拒絕 |
| Environment 的 CLAUDE.md | 最多 64 KiB，第一次使用時建立空檔 |
| symlink | 兩者是 symlink 或非一般檔案時拒絕讀寫 |

### 讓 Agent 修改 Environment 的 Claude 設定

開啟後，這個 Environment 的 agent 可以修改容器內的 `~/.claude/CLAUDE.md`、`settings.json`。在 WebUI 的 Environment 頁或 `uran env claude <名稱> edit --minutes N --yes` 開啟。開啟是放寬，稽核記 `loosening`。

```mermaid
stateDiagram-v2
  [*] --> pending_on: 開啟 1–480 分鐘
  pending_on --> on: 沒有 session，daemon 每 30 秒檢查
  on --> pending_off: 到期或關閉
  pending_off --> review: 沒有 session
  review --> [*]: 套用或捨棄
  pending_on --> [*]: 關閉
```

| 階段 | 行為 |
|---|---|
| `on`、`pending_off` | 重建容器，兩個檔案改掛可寫的複本 |
| | 複本開始時為 Environment 的 CLAUDE.md 與合併後的 settings.json |
| | managed 設定拿掉禁止編輯 `~/.claude/CLAUDE.md` 的規則 |
| | 修改立即生效，但停用 bypassPermissions，不能略過 ask 規則 |
| `review` | 重建回唯讀 |
| | 讀回複本：不跟隨 symlink、有大小上限、要是 JSON object |
| | 讀不到時保留原本的內容並列出原因 |
| | 算出 Environment 層的新內容成為提案，與全域相同的部分不寫入 |
| | 刪除全域的鍵或清單項目無法表達，列為「無法套用的變更」 |
| 套用、捨棄 | 套用才寫回 Environment 的正本 |
| | 檢視期間不能直接編輯 Environment 的 Claude 設定 |

### `uran agent --edit-claude`

| 項目 | 說明 |
|---|---|
| 容器 | `uran-agent-edit`，與 agent 相同的 image、網路、身分、限制、agent home 與狀態 |
| | 用完就移除，同時只能有一個 |
| | 期間算一個 session：不重建 agent 容器，`uran stop`、`uran down` 拒絕 |
| 可寫 | 全域設定的複本，不是正本 |
| workspace | 空的專用目錄，看不到 agent 的 repo |
| managed 設定 | 以 agent 的為基礎，移除保護使用者設定的規則 |
| | 沒有 MCP server |
| | `Edit`、`Write`、`NotebookEdit`、`Bash` 前都先詢問 |
| | 預設模式固定為 `default`，停用 bypass 模式 |
| | `--no-ask` 不加上面兩項 |
| 結束後 | 複本經同樣的檢查 |
| | 列出新增、刪除、修改的檔案與 diff，清除控制字元，輸入 `y` 套用 |
| | 改到會執行程式或放寬權限的部分另外列出，要輸入 `yes` |
| | 例：`hooks/`，或 `settings.json` 的 `hooks`、`permissions`、`statusLine`、`env`、`apiKeyHelper` |
| | 會執行程式的檔案同 `uran claude add` 的判定：plugin 的 `hooks/hooks.json`、`.mcp.json`、`plugin.json` 的 `hooks`、`mcpServers`，skill、subagent、command frontmatter 的 `hooks`、`mcpServers` |
| | 新舊任一方有這些宣告的資料夾內，任何檔案的變更也要輸入 `yes` (宣告執行的腳本)：plugin、skill 為 `<種類>/<名稱>/`，`commands/`、`agents/`、`rules/`、`output-styles/` 為整個目錄，不分大小寫 |
| | `settings.json`、`hooks/` 與上面的內容引用的路徑也要輸入 `yes`：`~/.claude/…`、`${CLAUDE_PLUGIN_ROOT}/…`、`/etc/uran/plugins/…`，含 `..` 與引號變形；`..` 超出掛載點或含變數、萬用字元時取較寬的範圍 |
| | `.md` 以外的檔案一律要輸入 `yes` (可能被執行) |
| | 編輯期間正本被改過時不套用 |
| | 套用時整個取代 `~/.uran/claude/`，並寫入主機稽核 |
| 限制 | 需要終端機 |
| | 以 `/login` 登入的憑證共用，編輯容器可直接使用 |

## engine

| key | 預設 | 說明 |
|---|---|---|
| `engine` | `auto` | `auto`、`podman`、`docker`，偵測規則見 [cli.md](cli.md#共通行為) |

## workspace

| key | 預設 | 說明 |
|---|---|---|
| `workspace` | `~/uran-workspace` | 主機上的絕對路徑，掛在 agent 與 oberon 的 `/workspace` |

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

## db

| key | 預設 | 說明 |
|---|---|---|
| `db.enabled` | `false` | 內建 PostgreSQL，以 [`uran db enable`、`disable`](cli.md#uran-db) 修改 |
| | | 啟用後下次 `uran start` 啟動 |
| | | 停用時移除 db 容器，保留 volume `uran_db-data` |
| `db.forward` | 未設定 | 永久把 db 轉送到主機 `127.0.0.1:<port>`，只能由 WebUI「設定 → 資料庫」設定與停止 (`uran config` 不可改) |
| | | 1024 以上，不可等於 `web.port` 或 Environment 的 `forwards`；停用 db 時移除 |

## 掛載

| 資料目錄、workspace | agent | 編輯容器 | oberon | oberon-github |
|---|---|---|---|---|
| workspace → `/workspace` | 可寫 | 空的專用目錄 | 可寫 | — |
| `agent/home`、`agent/claude` | 可寫 | 可寫 | — | — |
| `claude/` 的使用者設定 | 唯讀 | 複本，可寫 | — | — |
| `agents/`、自己 Environment 的 CLAUDE.md 與 settings.json | 唯讀 | — | — | — |
| `mirrors/` → `/mirrors` | 唯讀 | — | 可寫 | — |
| `github/` 的暫存目錄 → `/out` | — | — | — | 可寫，只在執行的那一次 |

| `build/` 產生的設定 | 掛給 |
|---|---|
| 網域白名單：預設只有 `api.anthropic.com`、`platform.claude.com` | egress |
| GitLab 白名單：由 `gitlab.url` 產生 | egress-oberon |
| GitHub 白名單：固定只有 `github.com` | egress-github |
| 套件白名單、私有 registry 的憑證與 CA | 只有 portia，唯讀 |
| managed 設定、規則、hook、Portia 的 CA 公開憑證 | agent，唯讀 |
| workspace 根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` | agent，以唯讀空檔佔住 |

- 「讓 Agent 修改」生效中的掛載見[上方](#讓-agent-修改-environment-的-claude-設定)。
- agent 與編輯容器的掛載建立後以 mountinfo 驗證。`/mirrors` 要恰好一筆且唯讀，編輯容器不可有 `/mirrors`。

| volume | 掛給 |
|---|---|
| `uran_db-data` | db |
| `uran_portia-audit` | portia、audit-report (唯讀) |
| `uran_audit-egress` | audit、audit-report (唯讀) |
| `uran_audit-claude` | telemetry、audit-report (唯讀) |

稽核保存 90 天，稽核 volume 都不掛給 agent。

## 私有套件 registry

`[[package.upstreams.npm]]`、`[[package.upstreams.nuget]]` 是 Portia 的上游，依順序查詢。以 [`uran package upstream`](cli.md#私有套件-registry) 修改，網址與名稱的規則也在那裡。沒有設定時只用公有 registry。

| 欄位 | 預設 | 說明 |
|---|---|---|
| `name` | 必填 | `public` 為公有 registry，不帶其他欄位 |
| `url` | 必填，`public` 除外 | 不可為本機、link-local、metadata 服務或 uran 的服務 |
| | | 區域網路的私有位址可用 |
| `auth` | `none` | `basic`、`bearer`、`apikey` |
| `allow_http` | `false` | 接受 `http://` |
| `ca` | 無 | 私有 CA 的 PEM，不可含私鑰，64 KiB 以內 |

| 項目 | 行為 |
|---|---|
| 憑證 | 存在秘密 `registry-<名稱>`，只交給 portia ([security.md](security.md#憑證)) |
| | 列入已知秘密，basic 另含密碼本身，用於 GitLab 留言與 push 的比對、WebUI 與 Prospero 紀錄的遮蔽 |
| | 讀不到時 GitLab 留言與 push 拒絕 |
| 檢查 | 手動改成不合規則的值時所有指令拒絕 |
| 上限 | 每個生態系 8 個上游 |
| 套用 | 清單、憑證或 CA 改變時重建 portia |
| 連線 | 只有 portia 連到私有 registry，不經 egress，agent 的白名單不變 |

## agent 容器

| key | 預設 | 說明 |
|---|---|---|
| `agent.memory`、`agent.cpus` | `8g`、`4` | `agent.memory` 需單位 (`k`、`m`、`g`)，至少 `512m`；`agent.cpus` 超過可用的 CPU 數時自動調降並警告 |
| | | 下次 `uran start` 重建 agent 容器並重啟 core daemon 後生效 |
| `agent.git_user_name`、`agent.git_user_email` | `Claude Agent`、`claude-agent@localhost` | 下次 `uran start` 重建 agent 容器並重啟 core daemon 後生效 |
| `agent.image_max_age_days` | `7` | 0..365，`0` 不提醒 |
| | | image 超過這個天數時提醒 `uran start --rebuild` ([cli.md](cli.md#uran-start---rebuild-與-claude-code-版本)) |
| `agent.apt_packages` | 空 | agent image 額外安裝的 Ubuntu 套件，見[下方](#agentapt_packages) |
| `agent.telemetry` | `false` | 使用統計關閉 |
| | | 依 feature gate 開放的功能無法使用，例如 Advisor，設為 `true` 也一樣 ([待查](roadmap.md#待查)) |
| | | 設為 `true` 要 `--yes`，使用資料送到 Anthropic |
| | | `true` 時錯誤回報與自動更新仍關閉 |
| | | 下一個 session 生效，`uran status` 顯示 |
| `agent.audit_source` | `otel` | Tool、Prompt、拒絕操作的稽核來源：`otel` 或 `hook` |
| | | 組織的 server-managed settings 蓋掉 uran 的 OTel 變數時用 `hook` ([稽核的 hook](architecture.md#稽核的-hook)) |
| | | `hook` 的使用者拒絕紀錄在下一個 prompt 才送出 |
| | | 改為 `hook` 要 `--yes`，下次 `uran start` 生效 |
| `agent.git_discard` | `ask` | 丟棄未提交變更的 `git reset --hard`、`git clean -fd` |
| | | `deny`、`ask`、`allow` |
| | | 放寬要 `--yes`，下次 `uran start` 生效 |
| | | headless 的 Auto 遇到 `ask` 等於拒絕 |
| `agent.decoys` | `true` | [誘餌檔](architecture.md#誘餌檔)：碰到時停止並鎖住整個 Environment |
| | | 關閉是放寬，要 `--yes`，daemon 20 秒內套用 |
| `agent.decoy_locations` | `system home root` | 三者的子集合 |
| | | `system`：`/opt/backup`、`/srv/deploy`、`/var/backups` |
| | | `home`：agent home 的 `~/.ssh`，所有 Environment 共用，碰到時每個執行中的 Environment 都停止 |
| | | `root`：`/root`，提權後才讀得到 |
| | | 移除位置是放寬，要 `--yes`，daemon 20 秒內套用 |
| | | 手動改成不合法的值時用全部 |
| `agent.lsp` | 空 | 開 session 時載入的 LSP 語言，見[下方](#agentlsp)與 [code-analysis.md](code-analysis.md#lsp) |
| `agent.npm_min_age_days` | `3` | 0..365 |
| | | 建置 image 時 Claude Code、Playwright 與其相依、Chromium 只用發佈超過這個天數的版本 |
| | | 縮短或設為 `0` 要 `--yes`，`0` 是不冷卻 |
| | | 下次 `uran start` 重建 image |

清單類的值以 `uran config set` 設定時用空白或 `,` 分隔，重複的只留一個。

| 項目 | 設定 |
|---|---|
| 身分 | 以 `~/.uran/agent/home` 擁有者的 uid、gid 執行，擁有者是 root 時拒絕啟動 |
| | `cap_drop: ALL`、`no-new-privileges`、`pids_limit`、`agent.memory`、`agent.cpus` |
| image | Claude Code 與 Playwright 用 `latest`，見 [architecture.md](architecture.md#agent-容器) |
| 掛載 | 可寫：workspace、agent home、`~/.claude`，其餘唯讀 |
| 套件 | npm、PyPI、NuGet 指向 Portia，不跑 install script |
| | 沒有私有 npm 上游時，`package-lock.json` 的 `resolved` 保留 `registry.npmjs.org`，下載仍經 Portia |
| | 有私有 npm 上游時，網址改寫成 Portia |
| | PyPI 的 `uv.lock`、`poetry.lock` 記錄 Portia 的網址 |
| 程式分析工具 | ast-grep 與 `uran-sinks` 一律安裝 ([code-analysis.md](code-analysis.md)) |
| Claude Code 對外流量 | 容器固定設 `DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`、`DISABLE_AUTOUPDATER` |
| | 在使用者層級 settings 的 `env` 設 `"0"` 無效 |
| | 使用統計的 host 不在 egress 白名單時仍會被擋 |
| 權限規則 | managed deny：遠端破壞性 git、網路工具、環境變數列印、憑證檔 |
| | managed ask：修改 Claude 設定 |
| | force push 依 `gitlab.force_push`，丟棄變更依 `agent.git_discard`，放進 deny、ask 或移除 |
| | managed 設定改變時重建 agent 容器 |
| 用量回報 | managed 設定的 hook 回報，agent 改不掉 ([用量回報](architecture.md#用量回報-hook)) |
| 稽核 | OTel 設定在 managed 設定，agent 無法關閉 |

### `agent.apt_packages`

例：`uran config set agent.apt_packages "ffmpeg imagemagick" --yes`

| 項目 | 行為 |
|---|---|
| 名稱 | Debian 套件名稱 `[a-z0-9][a-z0-9+.-]+`，2..64 字元，不以 `-` 結尾 |
| | 最多 32 個 |
| | 不接受版本 `pkg=1.0`、架構 `pkg:amd64`、選項、路徑、空白與 shell 字元 |
| `--yes` | 加入任何新套件都要 |
| | 移除、清空 `""` 與 `unset` 不需要 |
| 套用 | 下次 `uran start` 或 `uran agent` 重建 agent image 與容器 |
| | 有 session 時沿用舊容器並警告 |
| 手動改出的錯誤值 | `uran start`、`uran agent` 在建置前拒絕 |
| | `uran config unset agent.apt_packages` 仍可用 |
| 風險 | 套件的 postinst 在建置時以 root 執行 |
| | 信任 Ubuntu 官方套件庫，簽章驗證不變 |
| | 順帶裝入 `nc`、`ssh` 等網路工具時 build 失敗 |

### `agent.lsp`

例：`uran config set agent.lsp "typescript python csharp" --yes`

| 項目 | 行為 |
|---|---|
| 值 | 全小寫的 `typescript`、`python`、`csharp` 的子集合 |
| `--yes` | 加入 `csharp` 時要，它會執行 repo 的程式 ([風險](security.md#已知風險)) |
| | 其他語言與移除不需要 |
| 套用 | 下次 `uran start` 或 `uran agent` 重建 agent image 與容器，只安裝設定的語言 |
| | 有 session 時沿用舊容器並警告 |
| | 下一個 session 依新設定載入 LSP |
| 手動改出的錯誤值 | `uran start`、`uran agent` 在建置前拒絕 |
| | `uran config unset agent.lsp` 仍可用 |

## GitLab connector (oberon)

見 [gitlab/configuration.md](gitlab/configuration.md)。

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
| | `uran agent <名稱>` 遇到沒有設定的名稱時以預設值加入，稽核 `agents` `create` |
| Environment | 一個 agent 容器與它的網域、套件白名單，同一個 Environment 的 Agent 共用容器 |
| | `default` 一律存在，容器為 `uran-agent`，其他為 `uran-agent-<名稱>` |
| Session | Agent 的一次執行：`uran agent` 的互動 session 或 Auto 的一個任務 |
| | id 為 16 個小寫 hex，容器內為 `URAN_SESSION` |
| | 同一個 Agent 可同時有多個 |

### `[agents.<名稱>]`

以 `uran auto rule`、`uran env assign`、`uran agent <名稱> --model`／`--permission-mode`／`--supervise` 或 WebUI 的 Agent 頁 (含模型、permission mode 與監督) 修改。最多 64 個 Agent。

| key | 預設 | 說明 |
|---|---|---|
| `environment` | `default` | 所屬 Environment，要已存在，下一個 session 生效 |
| `auto.concurrency` | `1` | 1..=4：Auto 同時執行的任務數；使用者開的 (`uran agent`、WebUI 的對話與立即開始) 不計入，也不受限制 |
| | | 這個 Agent 的互動 session 也各佔一個 |
| `auto.task_minutes` | `15` | 1..=120：Auto 每個任務的時間上限 |
| `model` | 無 | claude 的 `--model`，例：`opus`、`sonnet`、`claude-opus-5-5` |
| | | 小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64 |
| | | session 與 Auto 都帶，`uran agent -- --model …` 優先 |
| | | 下一個 session 生效 |
| `supervises` | 空 | 監督的 Agent，最多 16 個，見 [Supervisor](architecture.md#supervisor) |
| | | 要已存在，不能是自己或重複 |
| | | 只有兩層：列出的 Agent 不能再有 `supervises`，自己也不能被監督 |
| `permission_mode` | 無 | session 與 Auto 的 `permissions.defaultMode`：`default`、`acceptEdits`、`plan`、`auto`、`dontAsk` |
| | | 無：沿用合併後 `settings.json` 的 `defaultMode` (預設 `auto`) |
| | | 寫進 `--settings` 的 `session.json`，優先於 `settings.json`；使用者在 `uran agent -- --permission-mode …` 自己指定時以使用者的為準 |
| | | 不可為 `bypassPermissions`：managed 設定一律 `disableBypassPermissionsMode: "disable"` |
| | | Auto 為 headless：需要詢問的操作一律拒絕 |
| | | `plan`：Auto 不把任務交給這個 Agent；`uran agent --permission-mode plan`、`uran auto start` 警告，WebUI 以 `!` 提示 |
| | | 改成 `acceptEdits`、`auto` 時稽核記 `loosening` (未設定以 `default` 計) |
| | | 下一個 session 生效 |
| `auto.rules` | 空 | 最多 20 條 `{kinds, projects, groups}` |
| | | `kinds`：`mr`、`issue`、`task`，至少一個 |
| | | `projects`：id 或 `group/project`，最多 100 |
| | | `groups`：含子群組，最多 100 |
| | | `projects`、`groups` 都空時為 GitLab 範圍內的全部 |
| | | `task` 是 `uran task add` 的任務，不看專案 |

規則用於 [Auto 分派](cli.md#uran-auto)，也用於直接 claim：任務指定給這個 Agent 或符合它的規則時，`claim_task`、`request_related_mrs`、`transfer_task` 不需核准 ([cli.md](cli.md#uran-task))。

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
| `package_requests` | `approve` | agent 以 `request_package` 申請白名單外的套件時 |
| | | `approve`：建立核准 `package`，核准後加入白名單 |
| | | `inherit` 的 Environment 加到全域，其他加到自己的清單 |
| | | `deny`：拒絕 |
| `lifecycle` | `idle` | `idle`：沒有 session、轉送 (永久或 WebUI 的暫時轉送) 超過 `idle_minutes` 時停止容器，下次使用時再啟動 |
| | | `always`：`uran start` 一併啟動，不停止 |
| `idle_minutes` | `30` | 5..=1440 |
| `forwards` | `[]` | 永久轉送的 port，1024..=65535，最多 8 個 |
| | | 不同 Environment 不可重複，也不可是 `web.port` |
| | | 主機的 `127.0.0.1:<port>` 轉送到容器內的同一個 port |
| | | port 被占用或容器沒在執行時，之後再試 |
| | | 有永久轉送的 Environment 不因閒置停止 |
| | | 增加是放寬：`uran env set` 要 `--yes`，WebUI 要確認 |
| | | agent 以 `request_forward` 經核准加入 |
| `slot` | 自動分配 | 固定 IP 的編號，`default` 為 0，其他為 1..=32 |
| | | 之後不變，不要手動修改 |

| 項目 | 行為 |
|---|---|
| 實際的網域 | 依 `domains_mode` 合併後一律加上 `api.anthropic.com`、`platform.claude.com` |
| 網路 | agent 容器的固定 IP 為 `10.231.0.(10 + slot)` |
| | 其他服務與編輯容器從 `10.231.0.128/25` 動態分配 |
| 白名單 | egress、portia 依來源 IP 套用該 Environment 的白名單 |
| | 動態位址與不符的來源用全域白名單 |
| | egress 對其他位址沒有放行規則 |
| | Portia 稽核的 `client_name` 為 Environment 名稱 |
| 套用 | 網域改變時重新載入執行中的 egress，套件改變時重建 portia，見 [architecture.md](architecture.md#白名單的套用) |
| 放寬 | 實際的網域或套件多了任何一個，改為 `append`、`ignore` 也算 |
| | `uran env set` 要 `--yes`，WebUI 稽核記 `loosening: true` |
| 新增 | 容器在第一次使用時建立，`lifecycle = always` 時由 `uran start` 建立 |
| 刪除 | 還有 Agent 屬於它或有執行中的 session 時拒絕 |
| | 移除它的容器，固定 IP 之後可能分給新的 Environment |
| | `uran start` 移除已刪除的 Environment 留下的容器，有 session 時保留並警告 |
| 重建 | 每個 Environment 的容器各自判斷，仍有 session 時沿用舊容器 |
| | 沿用時掛載或 managed 設定不符就拒絕開新 session |

## `[auto]`

Auto 的開關、並行數與每個任務的分鐘數在各 Agent ([上方](#agents名稱)、[cli.md](cli.md#uran-auto))。

| key | 預設 | 說明 |
|---|---|---|
| `auto.duration_minutes` | `30` | `uran auto start` 沒給 `--minutes` 時的期間，1..=1440 |
| | | 延長要 `--yes` |
| `auto.order` | 空 | 同一個任務符合多個 Agent 的規則時交給最前面的 |
| | | 沒列出的 Agent 依名稱排在後面 |
| | | 每個名稱要是已設定的 Agent，不可重複 |
| | | 以 `uran auto order` 設定 |

- 改 Agent 的規則、並行數與分鐘數不需 `--yes`，開啟 Auto 要。
- core daemon 每 10 秒重讀。讀不到或格式錯誤時，這一輪不啟動新的任務。
- 開關存在 `~/.uran/state/auto.toml`，只有主機可寫。格式錯誤、不是一般檔案、名稱不合規則、期間超過 1440 分鐘時視為關閉。讀改寫時以 `state/auto.lock` (flock) 互斥，CLI 與 WebUI 同時開關不會互相蓋掉。

## web

| key | 預設 | 說明 |
|---|---|---|
| `web.enabled` | `false` | 啟用要 `--yes` |
| `web.port` | `1781` | 1024..65535，WebUI 啟用時改變要 `--yes` |
| `web.hostname` | `uran.localhost` | 瀏覽器網址的網域，Host 與 Origin 以 `<web.hostname>:<web.port>` 比對 |
| | | 小寫的 DNS 名稱：`localhost` 或含 `.` 的名稱，IDN 用 punycode |
| | | 不接受 IP、尾點、萬用字元、埠號 |
| | | 仍只監聽 `127.0.0.1` 與 `[::1]` |
| | | `localhost`、`*.localhost` 由瀏覽器解析到 loopback，用本機 CA 的憑證 |
| | | 其他名稱要自己解析到 `127.0.0.1`，並要有 [`uran web cert`](cli.md#uran-web) 的自備憑證，否則 WebUI 不啟動 |
| | | WebUI 啟用時改變要 `--yes`，WebUI 上唯讀 |
| `web.user` | `uran` | 登入帳號：`[a-z][a-z0-9-]{2,31}` |
| `web.idle_minutes` | `30` | 閒置多久登出：5..=480，延長要 `--yes` |
| `web.max_hours` | `12` | 登入後的有效時間，一直有操作也要重新登入：1..=72，延長要 `--yes` |
| `web.chat_minutes` | `300` | [對話](web/chats.md#回合)每個回合的時限 (分鐘)：1..=1440，延長要 `--yes` |
| | | 等使用者回答權限詢問的時間不計入，最多不計入同樣的長度；逾時沒回答的計入 |

- `web.enabled = true` 且已執行 `uran web passwd` 時，`uran start` 啟動 WebUI。
- 改變後執行 `uran start` 套用，會重啟 core daemon；`web.chat_minutes` 不用，下一個回合生效。
- 手動改出錯誤值時所有 uran 指令都拒絕，`uran config` 也是，要手動修正 `settings.toml`。

WebUI 上哪些設定能直接改、要確認或唯讀見 [WebUI](web/README.md#設定)。

## 設定遷移

升級後讀取 `settings.toml` 時自動套用新的遷移，先備份為 `settings.toml.bak-<毫秒>`，權限 0600，只留最新的 3 個。設定比 binary 新時拒絕啟動。

會放寬權限的遷移停在那一步：

| 項目 | 行為 |
|---|---|
| 相關功能 | 停用，fail closed |
| `uran status` | 顯示 |
| `uran config migrate` | 顯示內容，`--yes` 套用 |
| `uran config set` | 拒絕存檔 |

| 遷移 | 內容 |
|---|---|
| `2026110401_legacy_settings` | 移除舊版的 `project_roots`、`[job]`、`[worker]`、`[oberon]` |
| `2026111501_gitlab_scope_by_kind` | 舊的 `gitlab.projects` 與 `authors` 轉成 `mr`、`issue` 的專案與 `trusted_users` |
| `2026120101_gitlab_single_scope` | `mr`、`issue` 的範圍合併成 `gitlab.projects`、`groups` |
| | 設 `allow.clone = false`，要用時以 `uran config set gitlab.allow.clone true --yes` 開啟 |
| | 兩類的範圍不同時要 `uran config migrate --yes`，因為合併後只在其中一類的專案也能做另一類的事 |
| `2026120501_agents` | 移除 `auto.max_agents`、`auto.task_minutes`、`auto.daily_limit`，自動套用 |
| | 改為各 Agent 的 `auto.concurrency`、`auto.task_minutes`，舊值不轉移 |
| `2026120801_web_hostname` | `web.hostname = "localhost"` 且沒有自備憑證時改為 `uran.localhost`，自動套用 |

`tasks.db` 的遷移自動套用，不需確認。既有的 `tasks.db` 改 schema 前先以 `VACUUM INTO` 備份為同目錄的 `tasks.db.bak-<原本的版本>` (0600，只留最新的 3 個)，備份失敗時不遷移。退回上一版時，停止 daemon 後以備份取代 `tasks.db` (之後新增的任務與核准不在備份內)。

## 稽核

| 來源 | 內容 |
|---|---|
| Claude Code | tool 與參數、拒絕、prompt |
| egress | 每個連線的 host、放行或封鎖 |
| egress-oberon | oberon 連 GitLab 的 host、放行或封鎖 |
| egress-github | oberon-github 連 `github.com` 的 host、放行或封鎖 |
| Portia | 套件、版本、決策 |
| uran：`state/audit/` | 設定變更、Task List 的狀態轉換、GitLab 操作 |
| | WebUI 的操作，見 [WebUI](web/README.md#webui-的稽核) |
| | 日檔以 UTC 分日，保存 90 天 |

| GitLab 稽核事件 | 欄位 |
|---|---|
| `gitlab` | agent 的每個 GitLab tool 呼叫一筆 |
| | `agent`、`op`、`task_id`、`project`、`iid`、`detail`、`session`、`result`、`reason` |
| | `detail`：`review` 的 `action`、`push` 的分支或 `resolve_thread` 的 `discussion_id` |
| | `result`：`ok`、`pending`、`error`，`pending` 是建立了核准 |
| | `reason`：錯誤原因，主機路徑換成通用訊息 |
| | 不含留言與描述的內容 |
| `gitlab_api` | oberon 的每個 GitLab API 呼叫：`at`、`method`、`path`、`status`、`ms` |
| | `path` 不含 query，連線失敗時 `status` 為 0 |
| `gitlab_api_dropped` | oberon 未送出的紀錄超過 2000 筆而丟棄的筆數 `count` |
| `reply_sent` | daemon 發出核准的回覆 (`propose_reply`)：`approval_id`、`task_id`、`agent`、`kind`、`project_id`、`iid` |
| | `original_sha256`、`final_sha256`、`edited`，不含內容 |

| 限制 | 說明 |
|---|---|
| 偽造 Claude 事件 | agent 可送假事件或灌資料 |
| | 網站與套件紀錄無法偽造 |
| collector 中斷 | 中斷期間的 Claude 事件遺失 |
| 磁碟滿 | 寫入失敗只記 log |
| | WebUI 的寫入類操作例外：稽核寫不進去就拒絕該操作 |
