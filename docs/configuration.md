# 設定

設定只經子指令修改 ([cli.md](cli.md))，不手寫檔案。

## 資料目錄

```
~/.uran/                     0700 (URAN_HOME 可改)
├── settings.toml            設定
├── secrets/                 秘密 (0600)
├── tls/                     Portia 的 HTTPS：CA (私鑰 0600，名稱限制只能簽 portia；只在主機) 與 Portia 的憑證；uran start 時缺少、被換掉或剩不到 30 天自動重新產生 (rcgen；state.json 記到期日與簽發的 CA)
├── state/                   建置紀錄、session、Task List tasks.db (0600)、core daemon 的 pid 與 log、學習模式 learn.toml、主機稽核 audit/、全域鎖
├── agent/home/              agent 的 home (agent 可寫；~/.claude.json、~/.gitconfig；其中的 .claude/ 只是掛載點)
├── agent/claude/            agent 的 ~/.claude (agent 可寫：對話紀錄、登入狀態；不在 agent home 裡)
├── claude/                  使用者層級的 Claude 設定 (所有 agent 共用，agent 唯讀；uran config edit、uran agent --edit-claude)
├── claude-edit/             uran agent --edit-claude 進行中的複本與空的 workspace (結束後移除)
└── build/                   由 binary 寫出的 compose、設定與衛星原始碼 moons/

~/uran-workspace/            agent 的工作區 (掛在容器的 /workspace)；uran config set workspace 可改到其他位置
└── <agent>/                 每個 agent 一個資料夾 (預設 main)
```

`build/` 每次執行都由 binary 重新寫出；改了也會被蓋回。

## Claude 設定的層級

| 層級 | 容器內 | 主機上 | 誰控制 | agent |
|---|---|---|---|---|
| managed (全域、安全) | `/etc/claude-code/managed-settings.json`、`managed-mcp.json`、`CLAUDE.md` | 內嵌 (`build/`) | uran | 唯讀 |
| 使用者 (所有 agent 共用) | `~/.claude/settings.json`、`CLAUDE.md`、`rules/`、`output-styles/`、`skills/`、`commands/`、`agents/`、`hooks/` | `~/.uran/claude/` | 使用者 | 唯讀 |
| 專案 (單一 agent) | `/workspace/<agent>/CLAUDE.md`、`CLAUDE.local.md`、`.claude/` | workspace 的 `<agent>/` | 使用者 (agent 修改前會詢問) | 可寫 |
| agent 狀態 | `~/.claude/` 的其他內容 (對話紀錄、憑證、plugin)、`~/.claude.json` | `~/.uran/agent/claude/`、`~/.uran/agent/home/` | agent | 可寫 (所有 session 共用) |

| 項目 | 說明 |
|---|---|
| 在主機上編輯 | `uran config edit claude` (CLAUDE.md)、`uran config edit claude-settings` (settings.json)：以 `$VISUAL`、`$EDITOR` (都沒設定時 `vi`) 編輯複本，存檔後檢查才取代原檔；有錯時原檔不變，編輯內容留在 `<檔名>.rejected`。其他項目直接編輯 `~/.uran/claude/` 下的檔案 |
| 在編輯容器內修改 | `uran agent --edit-claude`：見下表 |
| 套用 | 內容納入 agent 容器的 stamp：下次 `uran start` (或 `uran agent`) 重建 agent 容器；仍有 session 時只警告 |
| 預設 | 第一次使用時由內建預設值 (`runtime/claude-defaults/`) 建立；之後不覆蓋 |
| 檢查 | 目錄與檔案不可是 symlink 或硬連結、擁有者為目前使用者、group/other 不可寫；UTF-8、每檔最多 256 KiB；`settings.json`、`CLAUDE.md` 以外合計最多 256 個檔案；目錄最多 8 層 (`rules/` 等本身算第 1 層)；`settings.json` 必須是 JSON object。不符合時拒絕啟動 (不改用預設值) |
| 優先 | managed 設定一律優先 (deny 規則、hook、telemetry 改不掉)；使用者設定可以加 hook、statusLine、權限規則 (hook 腳本放在 `hooks/`，以 `~/.claude/hooks/…` 參照，agent 改不到) |
| 掛載檢查 | 建立 agent 容器前，`~/.uran/agent/` 下的掛載點若被換成 symlink 或型別不符就換回 (並警告)；建立後以容器內 root 讀 mountinfo，確認每個掛載點恰好一個、讀寫方式正確，`~/.claude` 底下與 `/etc/claude-code` 沒有多出的掛載。不符時移除容器並失敗；容器執行中不符而仍有 session 時，`uran start`、`uran agent` 拒絕 (結束 session 後再 `uran start`) |
| 注意 | 不要編輯 `~/.uran/agent/claude/` 下的 `settings.json`、`CLAUDE.md` 等 (那是掛載點，不是設定)。舊版 agent 自己在 `~/.claude/skills` 等目錄建立的內容在 `~/.uran/agent/claude/` 下 (被唯讀掛載蓋住)；要沿用請檢查後複製到 `~/.uran/claude/` |

### `uran agent --edit-claude`

| 項目 | 說明 |
|---|---|
| 容器 | `uran-agent-edit` (compose service `agent-edit`，profile `edit`)：與 agent 相同的 image、網路、身分、限制、agent home 與狀態；用完即移除。同時只能有一個；期間算一個 session (不重建 agent 容器、`uran stop`、`uran down` 拒絕) |
| 可寫 | `~/.claude/` 下的使用者設定 (上表的 8 項) 掛的是複本 `~/.uran/claude-edit/claude/`，不是正本 |
| workspace | 空的專用目錄 (`~/.uran/claude-edit/workspace/`)，看不到 agent 的 repo |
| managed 設定 | 以 agent 的為基礎，移除保護使用者設定的規則；MCP 沒有任何 server。預設 agent 改檔 (`Edit`、`Write`、`NotebookEdit`) 與執行指令 (`Bash`) 前都先詢問，預設模式固定為 `default`、停用 bypass 模式；`--no-ask` 不加這些 |
| 結束後 | 複本經同樣的檢查；列出新增、刪除、修改的檔案與 `diff -ruN` (清除控制字元)，`y` 套用。改到 `hooks/` 或 `settings.json` 的 `hooks`、`permissions`、`statusLine`、`env`、`apiKeyHelper` 等會執行程式或放寬權限的欄位時另外列出，需輸入 `yes`。編輯期間正本被改過時不套用。套用時整個取代 `~/.uran/claude/` (檔案重新寫入)，並寫入主機稽核 |
| 限制 | 需要終端機。以 `/login` 登入的憑證在共用的狀態目錄，編輯容器可直接使用 |

## workspace

```toml
workspace = "/Volumes/Work/uran-workspace"   # 未設定時為 ~/uran-workspace
```

| 項目 | 說明 |
|---|---|
| 設定 | `uran config set workspace <絕對路徑> --yes`；`uran config unset workspace` 恢復預設值 |
| 檢查 | 見 [architecture.md](architecture.md) 的 workspace；設定時與每次 `uran start`、`uran agent` 前都檢查 |
| 掛載 | agent 與 oberon 的 `/workspace` |
| Podman machine (macOS) | VM 只看得到 `podman machine init` 時掛載的目錄：資料目錄與 workspace 各加一個 `-v "$PATH:$PATH"` (例：`podman machine init -v "$HOME/.uran:$HOME/.uran" -v "/Volumes/Work/uran-workspace:/Volumes/Work/uran-workspace"`)；workspace 改變時需重新建立 machine |

| 掛載 (build/ 內) | 容器 |
|---|---|
| `config/allowlist.txt` (由 `uran network` 產生；預設只有 `api.anthropic.com` 與 `platform.claude.com`) | egress |
| `config/portia.toml` (由 `uran package` 產生) | portia |
| `config/allowlist-oberon.txt` (由 `gitlab.url` 產生；未啟用時為空) | egress-oberon |
| `config/managed-settings.json`、`managed-mcp.json`、`hooks/` (掛在 `/etc/claude-code/`、`/opt/uran/hooks`) | agent |
| `workspace/CLAUDE.md` (掛為 `/etc/claude-code/CLAUDE.md`) | agent |
| `db/init/` | db |

| volume | 掛給 |
|---|---|
| `uran_db-data` | db |
| `uran_portia-audit` | portia、audit-report (唯讀) |
| `uran_audit-egress` | audit、audit-report (唯讀) |
| `uran_audit-claude` | telemetry、audit-report (唯讀) |

稽核保存 90 天；稽核 volume 都不掛給 agent。

## 網路

| 容器 | 網路 | 對外 |
|---|---|---|
| `uran-agent` | agent-net (internal) | 經 egress |
| egress | outbound、audit、agent-net | 白名單網域 |
| portia | outbound、agent-net | npm、NuGet、PyPI |
| audit | audit (internal) | 無；agent 連不到 |
| telemetry | agent-net (internal) | 無 |
| db (選用) | agent-net (internal) | 無；不 publish (從主機連線用 `uran db forward`，經 `compose exec` 轉送，不改網路) |
| oberon (選用) | oberon-net (internal) | 經 egress-oberon |
| egress-oberon (選用) | outbound、audit、oberon-net | 只有 `gitlab.url` 的 host |

## GitLab connector (oberon)

```toml
[gitlab]
enabled = true
url = "https://gitlab.example.com"
trusted_users = ["alice", "bob"]
bot_username = "uran-bot"
branch_prefix = "uran/"
poll_interval = 60
comment_visibility = "internal"
since = "2026-11-27T00:00:00.000Z"   # 第一次啟用時自動寫入
projects = ["team/app", 34]          # bot 管的專案：路徑或 id
groups = ["team"]                    # bot 管的群組 (含子群組)
state_labels = true

[gitlab.allow]                       # 能力開關 (下列為預設值)
review_mr = true
process_issue = true
comment = true
issue_update = true
clone = true
push = true
create_mr = true
approve = false
mr_update = false

[gitlab.mr]
label = "ai-review"                  # 空字串為關閉
allow_untrusted_creators = false
max_changed_files = 200              # 1..=1000
large_mr = "ask"                     # skip | ask | review
# trusted_users = ["alice"]          # 選用：MR 專用的信任名單 (取代全域的)

[gitlab.issue]
label = "ai-task"
allow_untrusted_creators = false
# trusted_users = ["alice", "carol"] # 選用：Issue 專用的信任名單

[gitlab.approval]                    # 需要 uran approval 的操作：ask (預設) | auto
push_ci = "ask"
approve = "ask"

[gitlab.repo_claude]
keep = ["claude_md"]                 # claude_md | claude_dir | mcp
```

| 欄位 | 說明 |
|---|---|
| `enabled` | 啟用且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| `url` | `https://host[:port]`，host 小寫；不含路徑、帳密、query |
| `trusted_users` | 最多 100；可觸發任務，只有他們 @bot 的留言是對 agent 說的話。bot 帳號本身也依名單判斷：把 `bot_username` 加入名單，agent 開的 MR 指定 bot 審查、或 bot 加的觸發 label 就會成為新任務 (例：一個 agent 處理 Issue、另一個審它開的 MR) |
| `mr.trusted_users`、`issue.trusted_users` | 選用 (最多 100)：有設定時，這一類完全以它取代 `trusted_users` (觸發者、建立者、`CONTEXT.md` 的文字都用它)；`uran config unset` 後回到全域名單。實際名單多了人 (含 unset 後變大) 需 `--yes`；設成空字串表示這一類沒有人可信 |
| 任務鏈 | bot 自己觸發的任務記錄鏈的深度：人觸發為 0，bot 觸發為同一個 MR／Issue (或開出它的任務) 的深度 + 1。超過 3 層時保留任務等你 `uran approval approve` (`continue agent chain`)，避免 agent 一直觸發自己；拒絕時標 `agent::declined`。併入進行中任務的 bot 觸發也算一層，超過時不併入 (人再觸發才繼續)；人觸發後深度從 0 重新算。同時是大 MR 時只請求一次確認，摘要附上鏈的深度。`uran status` 會顯示設為 `auto` 的核准關卡 |
| `approval.push_ci`、`approval.approve` | `ask` (預設) 時 push 改到 CI 設定、bot approve／unapprove MR 都要 `uran approval approve`；`auto` 時不經核准直接執行 (push 只推剛檢查過的 commit、approve 綁定當下的 HEAD)，寫進 events 與主機稽核 (`auto-approved …`)。改成 `auto` 需 `--yes`；approve 仍需 `allow.approve` |
| `branch_prefix` | agent 只能 push 這個前綴的分支 (小寫，以 `/` 或 `-` 結尾) |
| `comment_visibility` | `internal` (預設，只有專案成員看得到的 internal note) 或 `public`；改成 public：`uran config set gitlab.comment_visibility public --yes`，下次 `uran start` 生效。GitLab 規定 internal thread 裡的回覆一律 internal，觸發的 thread 是 internal 時新的 thread 也維持 internal；`uran status` 顯示目前的設定 |
| `projects`、`groups` | bot 管的範圍 (各最多 100)：MR、Issue、clone、push、開 MR 都只限範圍內。core 與 oberon 都檢查；core 沒有 token，專案路徑以 oberon 回報的為準 |
| `allow` | 能力開關：`review_mr`、`process_issue` (處理 MR／Issue 任務)、`comment`、`issue_update`、`clone`、`push` (也用於 `link_repo`)、`create_mr` 預設開，`approve`、`mr_update` (設定 MR 的 reviewer) 預設關；開啟需 `--yes`，`create_mr` 需要 `push`。core 先拒絕、oberon 再拒絕一次 |
| `since` | 之前建立的 To-Do、加上的 label 不處理 |
| `mr.label`、`issue.label` | 觸發 label (預設 `ai-review`、`ai-task`；空字串關閉；改名需 `--yes`)：範圍內開啟中、帶這個 label 的 MR 或 Issue 成為任務，不需 @bot。最後一次加上這個 label 的人視為觸發者 (同樣要在 `trusted_users`、Developer 以上，且晚於 `since`)。略過草稿 MR、帶 `skip-ai` 的、機密的 Issue。MR 的最新 commit 穩定 10 分鐘後才審，同一個 commit 只審一次；每小時最多 20 個 |
| `allow_untrusted_creators` | 建立者不在 `trusted_users` 也處理 (任務標為 untrusted)；預設 false |
| `mr.max_changed_files`、`mr.large_mr` | 變更的檔案數超過上限 (GitLab 的 `1000+` 或讀不懂的值視為超過) 時：`skip` 不處理 (標 `agent::skipped` 並回覆)；`ask` 保留任務等你 `uran approval approve` (標 `agent::awaiting-approval`；核准綁定當時的 commit，有新 commit 時重新確認；拒絕標 `agent::declined`、逾期標 `agent::expired`，都會回覆)；`review` 照常 (需 `--yes`)。提高上限需 `--yes`。所有觸發方式都套用 |
| `state_labels` | 預設 `true`：以 `agent::queued`、`awaiting-approval`、`reviewing` (MR)／`working` (Issue)、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped` 顯示狀態，換狀態時移除其他 `agent::` label |
| `repo_claude.keep` | clone 下來的 repo 保留哪些 Claude 設定：`claude_md` (`CLAUDE.md`、`CLAUDE.local.md`)、`claude_dir` (`.claude/`：skills、commands、agents、settings 與 hooks)、`mcp` (`.mcp.json`、`.claude.json`)。其餘以 git sparse-checkout 排除 (不進工作目錄、`git status` 乾淨、`commit -a` 不會當成刪除)，大小寫與 Unicode 變形也排除。保留更多層需 `--yes` |

bot 的固定回覆 (大 MR 的 skipped、declined、expired) 由 core 產生、只含數字，文字集中在 `core/src/notices.rs`；回在觸發的 thread (設定為 internal 但 thread 是公開的時改發新的 internal note)，需要 `allow.comment`。

### `[auto]`

```toml
[auto]                               # uran auto (下列為預設值)
duration_minutes = 30                # uran auto start 沒給 --minutes 時 (1..=1440)
max_agents = 2                       # 同時執行的 agent (1..=4)
task_minutes = 15                    # 每個任務的時間上限 (1..=120)
daily_limit = 20                     # 24 小時內最多啟動的任務 (1..=200)
```

提高任一個需 `--yes`。core daemon 每 10 秒重讀 (不必重啟)；讀不到或格式錯誤時這一輪不啟動新的任務。期間存在 `~/.uran/state/auto.toml` (只有主機可寫；格式錯誤、不是一般檔案或期間超過 24 小時時視為關閉)。

### clone 的 slot

| 項目 | 說明 |
|---|---|
| 路徑 | `/workspace/<agent>/gitlab/<group>/<project>/<n>/repo`；`CONTEXT.md` 在 `.../<project>/<mr\|issue>-<iid>/` |
| 權杖 | `clone` 與 MR 的 `checkout` 為任務取得一個 slot 的權杖 (同一個任務、同一個專案沿用)；閒置的 slot 優先重用 (編號最小)，都在使用中時開新的；不限數量。任務結束 (done、failed、cancelled) 或 `release_clone` 時歸還 |
| 交付 | slot 沒有 repo 時完整複製；已有 repo 時寫 `update.bundle` (從上次交付的 commit 起的增量) 並更新 `.git/info/sparse-checkout`，agent 自己 `git fetch`。oberon 只在私有 tmpfs 執行 git，不在 agent 的 repo 執行 |
| push、開 MR | 只能推這個任務持有的 slot，推到 slot 的專案；從 Issue 開的 MR 描述加上 `Related to <專案>#<iid>` |

### 設定遷移

`settings.toml` 的 `config_version` 記錄套用過的遷移 (`core/src/migrations/yyyymmddNN_<名稱>.rs`)；讀取時依序套用較新的遷移，有變更時備份原檔 (`settings.toml.bak-<毫秒>`，0600) 再寫回。會放寬權限的遷移停在那一步：相關功能停用 (fail closed)，`uran status` 顯示，`uran config migrate` 顯示內容、`--yes` 套用；在那之前 `uran config set` 拒絕存檔。`config_version` 比 binary 新時拒絕啟動。`tasks.db` 的遷移在 `core/src/migrations/tasks/`，版本記在 SQLite 的 `user_version`。

| 遷移 | 內容 |
|---|---|
| `2026110401_legacy_settings` | 移除舊版的 `project_roots`、`[job]`、`[worker]`、`[oberon]` |
| `2026111501_gitlab_scope_by_kind` | 舊版的 `gitlab.projects` (數字)、`authors` 轉成 `mr`／`issue` 的專案與 `trusted_users` |
| `2026120101_gitlab_single_scope` | `mr`／`issue` 的範圍合併成 `gitlab.projects`、`groups`；`mode = "off"` → `allow.review_mr`／`process_issue = false`；`allow_approve` → `allow.approve`；沒設 `label` 的寫成空字串 (維持關閉)；`allow.clone = false` (舊版沒有 clone；它可用在範圍內任一專案、不需要 GitLab 上的觸發，升級者需以 `uran config set gitlab.allow.clone true --yes` 開啟)。兩類都有範圍但不同時需要 `uran config migrate --yes` (合併後只在其中一類的專案也能做另一類的事，例如 push) |

`tasks.db` 的遷移 (`core/src/migrations/tasks/`，自動套用，不需確認)：

| 遷移 | 內容 |
|---|---|
| `2026110401_create_tasks`、`2026110402_external_tasks`、`2026111001_approvals` | Task List、外部任務欄位、核准 (舊版 v1..v3) |
| `2026120102_clone_slots` | clone 的 slot 與權杖 |
| `2026120103_held_tasks` | `held` (等待確認的任務)；既有已取消的 GitLab 任務標為已通知 |
| `2026120201_task_chain` | `chain` (bot 自己觸發的任務鏈深度，既有任務為 0) |
| `2026120202_linked_slots` | slot 的 `repo` (`link_repo` 登記的資料夾；編號為負數、任務結束時刪除) |

| oberon 容器 | 設定 |
|---|---|
| 身分 | 與 agent 相同的 uid (clone 的檔案 agent 才能修改)、`cap_drop: ALL`、`no-new-privileges`、唯讀根檔案系統 |
| 掛載 | workspace (可寫)；沒有其他掛載 |
| token | 由 core 在控制通道交付，只在記憶體中 |

## agent 容器

| 項目 | 設定 |
|---|---|
| 身分 | 非 root (與 agent home 擁有者相同，root 時拒絕)、`cap_drop: ALL`、`no-new-privileges`、`pids_limit`、`agent.memory`、`agent.cpus` |
| image | Claude Code 與 Playwright `latest` (實際版本記在 `/opt/uran/claude-code-version`、`/opt/uran/playwright-version`，Chromium build 記在 `/opt/uran/chromium-build`)；建置超過 `agent.image_max_age_days` 天 (預設 7，0..365，`0` 不提醒) 時 `uran start`、`uran agent` 提醒執行 `uran start --rebuild` |
| 掛載 | workspace (`/workspace`)、agent home、Claude 狀態目錄 (`~/.claude`)；其餘唯讀 |
| 套件 | npm、PyPI、NuGet 指向 Portia；不跑 install script |
| 額外 Ubuntu 套件 | `agent.apt_packages` (TOML 字串陣列，預設空)：建置 agent image 時 `apt-get install --no-install-recommends --`；名稱規則與 `--yes` 見 [cli.md](cli.md#uran-config)。build arg `URAN_APT_PACKAGES` 由 CLI 檢查後設定，Containerfile 內 `check-apt-packages.sh` 再以整個字串比對檢查；清單改變時 agent image 與容器重建 |
| Claude Code 對外流量 | 容器固定設 `DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`、`DISABLE_AUTOUPDATER` (`runtime/compose.yml`)。`agent.telemetry = true` 時，`uran agent` 以 `/usr/bin/env -u DISABLE_TELEMETRY` 啟動 session (exec 不能移除容器的環境變數，Claude Code 只要有這個變數就關閉；在使用者層級 settings 的 `env` 設 `"0"` 無效)。使用統計的 host 不在 egress 白名單時仍會被擋 |
| npm 冷卻期 | `agent.npm_min_age_days` (預設 `3`，0..365)：CLI 以 build arg `URAN_NPM_MIN_AGE_DAYS` 傳入，`check-versions.sh --before` 檢查天數並算出 now − N 天的 UTC 時間，以 `npm install -g --before=<時間>` 安裝 (`0` 時不加)。Chromium 版本隨 Playwright 一併冷卻；值納入 build.stamp |
| 權限規則 | `managed-settings.json`：deny 遠端破壞性 git、網路工具、環境變數列印、憑證檔；ask 修改 Claude 設定 |
| 稽核 | OTel 設定在 managed-settings，agent 無法關閉；`uran.project` 欄位為 agent 名稱 |

## 稽核

| 來源 | 內容 |
|---|---|
| Claude Code | tool 與參數、拒絕、prompt |
| egress | 每個連線的 host、放行或封鎖 |
| Portia | 套件、版本、決策 |
| uran | 設定變更、Task List 的狀態轉換與 `checkout`、`comment` (`state/audit/`) |
| egress-oberon | oberon 連 GitLab 的 host、放行或封鎖 |

| 限制 | 說明 |
|---|---|
| 偽造 Claude 事件 | agent 可送假事件或灌資料；網站與套件紀錄無法偽造 |
| collector 中斷 | 中斷期間的 Claude 事件遺失 |
| 磁碟滿 | 寫入失敗只記 log |
