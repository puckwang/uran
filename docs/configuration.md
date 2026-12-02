# 設定

設定存在 `~/.uran/settings.toml`，只經子指令修改 ([cli.md](cli.md))，不手寫檔案。容器的網路見 [architecture.md](architecture.md#網路)。

## 資料目錄

```
~/.uran/                     0700 (URAN_HOME 可改)
├── settings.toml            設定
├── secrets/                 秘密 (0600)；WebUI 的密碼雜湊 web-password
├── tls/                     Portia 與 WebUI 的憑證 (見下表)
├── state/                   建置紀錄、session、Task List tasks.db (0600)、core daemon 的 pid 與 log、學習模式 learn.toml、主機稽核 audit/、WebUI 的待確認提案 web-proposals.json、全域鎖
├── agent/home/              agent 的 home (agent 可寫；~/.claude.json、~/.gitconfig；其中的 .claude/ 只是掛載點)
├── agent/claude/            agent 的 ~/.claude (agent 可寫：對話紀錄、登入狀態)
├── claude/                  使用者層級的 Claude 設定 (所有 agent 共用，agent 唯讀)
├── claude-edit/             uran agent --edit-claude 進行中的複本與空的 workspace (結束後移除)
└── build/                   由 binary 寫出的 compose、設定與衛星原始碼 moons/

~/uran-workspace/            agent 的工作區 (掛在容器的 /workspace；可設定，見 workspace)
└── <agent>/                 每個 agent 一個資料夾 (預設 main)
```

| 路徑 | 說明 |
|---|---|
| `build/` | 每次執行都由 binary 重新寫出；改了也會被蓋回 |
| `tls/` (Portia) | CA (私鑰 0600，名稱限制只能簽 `portia`，只在主機) 與 Portia 的憑證 (rcgen)。`uran start`、`uran agent` 時產生；缺少、被換掉或剩不到 30 天時重新產生 (`state.json` 記到期日與簽發的 CA) |
| `tls/` (WebUI) | `web-ca.*`、`web.*`、`web-state.json`：見 [web.md](web.md#設定與資料) |

## Claude 設定的層級

| 層級 | 容器內 | 主機上 | 誰控制 | agent |
|---|---|---|---|---|
| managed (全域、安全) | `/etc/claude-code/managed-settings.json`、`managed-mcp.json`、`CLAUDE.md` | 內嵌 (`build/`) | uran | 唯讀 |
| 使用者 (所有 agent 共用) | `~/.claude/settings.json`、`CLAUDE.md`、`rules/`、`output-styles/`、`skills/`、`commands/`、`agents/`、`hooks/` | `~/.uran/claude/` | 使用者 | 唯讀 |
| 專案 (單一 agent) | `/workspace/<agent>/CLAUDE.md`、`CLAUDE.local.md`、`.claude/` | workspace 的 `<agent>/` | 使用者 (agent 修改前會詢問) | 可寫 |
| agent 狀態 | `~/.claude/` 的其他內容 (對話紀錄、憑證、plugin)、`~/.claude.json` | `~/.uran/agent/claude/`、`~/.uran/agent/home/` | agent | 可寫 (所有 session 共用) |

| 項目 | 說明 |
|---|---|
| 在主機上編輯 | `uran config edit claude` (CLAUDE.md)、`claude-settings` (settings.json)：以 `$VISUAL`、`$EDITOR` (都沒設定時 `vi`) 編輯複本，檢查通過才取代原檔；有錯時原檔不變，編輯內容留在 `<檔名>.rejected`。其他項目直接編輯 `~/.uran/claude/` 下的檔案 |
| 在編輯容器內修改 | [`uran agent --edit-claude`](#uran-agent---edit-claude) |
| 套用 | 內容納入 agent 容器的 stamp：下次 `uran start` (或 `uran agent`) 重建 agent 容器；仍有 session 時只警告 |
| 預設 | 第一次使用時由內建預設值 (`runtime/claude-defaults/`) 建立，之後不覆蓋 |
| 檢查 | 目錄與檔案不可是 symlink 或硬連結、擁有者為目前使用者、group/other 不可寫；UTF-8、每檔最多 256 KiB；`settings.json`、`CLAUDE.md` 以外合計最多 256 個檔案；目錄最多 8 層 (`rules/` 等本身算第 1 層)；`settings.json` 必須是 JSON object。不符合時拒絕啟動 (不改用預設值) |
| 優先 | managed 設定一律優先 (deny 規則、hook、telemetry 改不掉)；使用者設定可以加 hook、statusLine、權限規則 (hook 腳本放在 `hooks/`，以 `~/.claude/hooks/…` 參照，agent 改不到) |
| 掛載檢查 | 建立 agent 容器前，`~/.uran/agent/` 下的掛載點被換成 symlink 或型別不符時換回並警告；建立後以容器內 root 讀 mountinfo，確認每個掛載點恰好一個、讀寫方式正確，`~/.claude` 底下與 `/etc/claude-code` 沒有多出的掛載。不符時移除容器並失敗；容器執行中不符而仍有 session 時，`uran start`、`uran agent` 拒絕 (結束 session 後再 `uran start`) |
| 注意 | `~/.uran/agent/claude/` 下的 `settings.json`、`CLAUDE.md` 等是掛載點，不是設定，不要編輯。舊版 agent 自己在 `~/.claude/skills` 等目錄建立的內容留在 `~/.uran/agent/claude/` (被唯讀掛載蓋住)；要沿用請檢查後複製到 `~/.uran/claude/` |

### `uran agent --edit-claude`

| 項目 | 說明 |
|---|---|
| 容器 | `uran-agent-edit` (compose service `agent-edit`，profile `edit`)：與 agent 相同的 image、網路、身分、限制、agent home 與狀態；用完即移除。同時只能有一個；期間算一個 session (不重建 agent 容器，`uran stop`、`uran down` 拒絕) |
| 可寫 | `~/.claude/` 下的使用者設定 (上表的 8 項) 掛的是複本 `~/.uran/claude-edit/claude/`，不是正本 |
| workspace | 空的專用目錄 (`~/.uran/claude-edit/workspace/`)，看不到 agent 的 repo |
| managed 設定 | 以 agent 的為基礎，移除保護使用者設定的規則；MCP 沒有任何 server。預設改檔 (`Edit`、`Write`、`NotebookEdit`) 與執行指令 (`Bash`) 前都先詢問，預設模式固定為 `default`、停用 bypass 模式；`--no-ask` 不加這些 |
| 結束後 | 複本經同樣的檢查；列出新增、刪除、修改的檔案與 `diff -ruN` (清除控制字元)，`y` 套用。改到 `hooks/` 或 `settings.json` 的 `hooks`、`permissions`、`statusLine`、`env`、`apiKeyHelper` 等會執行程式或放寬權限的欄位時另外列出，需輸入 `yes`。編輯期間正本被改過時不套用。套用時整個取代 `~/.uran/claude/` (檔案重新寫入)，並寫入主機稽核 |
| 限制 | 需要終端機。以 `/login` 登入的憑證在共用的狀態目錄，編輯容器可直接使用 |

## engine

| key | 預設 | 說明 |
|---|---|---|
| `engine` | `auto` | `auto`、`podman`、`docker`；偵測規則見 [cli.md](cli.md#共通行為) |

## workspace

| key | 預設 | 說明 |
|---|---|---|
| `workspace` | `~/uran-workspace` | 主機上的絕對路徑，例：`/Volumes/Work/uran-workspace`。`uran config set workspace <路徑> --yes` 設定 (改到預設以外的位置需 `--yes`)、`unset` 恢復預設值；掛在 agent 與 oberon 的 `/workspace` |

改變時：

| 項目 | 行為 |
|---|---|
| session | 有 session 時拒絕 |
| 套用 | 停止 core daemon；下次 `uran start` (或 `uran agent`) 以新位置重建 agent 與 oberon 容器 |
| 舊資料 | 不搬移，輸出舊位置 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 拒絕執行；`uran config unset workspace` 仍可使用 |

- 檢查規則見 [architecture.md](architecture.md#安裝與資料) 的 workspace；設定時與每次 `uran start`、`uran agent` 前都檢查。`$HOME` 以外的 symlink 不解析 (macOS 的 `/tmp`、`/var` 請用 `/private/...`)，錯誤訊息附實際路徑。
- Podman machine (macOS)：VM 只看得到 `podman machine init` 時掛載的目錄，資料目錄與 workspace 各加一個 `-v "$PATH:$PATH"` (例：`podman machine init -v "$HOME/.uran:$HOME/.uran" -v "/Volumes/Work/uran-workspace:/Volumes/Work/uran-workspace"`)；workspace 改變時需重新建立 machine。

## 掛載

| 掛載 (build/ 內) | 容器 |
|---|---|
| `config/allowlist.txt` (`uran network` 產生；預設只有 `api.anthropic.com` 與 `platform.claude.com`) | egress |
| `config/portia.toml` (`uran package` 產生) | portia |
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

## agent 容器

| key | 預設 | 說明 |
|---|---|---|
| `agent.memory`、`agent.cpus` | `8g`、`4` | `agent.cpus` 超過容器引擎可用的 CPU 數時自動調降並警告 |
| `agent.git_user_name`、`agent.git_user_email` | `Claude Agent`、`claude-agent@localhost` | |
| `agent.image_max_age_days` | `7` | 0..365；建置超過這麼多天時 `uran start`、`uran agent` 提醒 ([過舊提醒](cli.md#uran-start---rebuild-與-claude-code-版本))，`0` 不提醒 |
| `agent.apt_packages` | 空 | agent image 額外安裝的 Ubuntu 套件，`uran config set` 時以空白或 `,` 分隔 ([規則](#agentapt_packages)) |
| `agent.telemetry` | `false` | 使用統計關閉 (`DISABLE_TELEMETRY=1`)，依 feature gate 開放的功能 (例如 Advisor) 無法使用。`true` (需 `--yes`) 時 `uran agent`、`uran agent --edit-claude` 開 session 前移除這個變數，使用資料送到 Anthropic；錯誤回報與自動更新仍關閉。下一個 session 生效，`uran status` 顯示 |
| `agent.npm_min_age_days` | `3` | 0..365；建置 agent image 時 Claude Code、Playwright 與其相依只用發佈超過這麼多天的版本。縮短或設為 `0` (不冷卻) 需 `--yes`；改變後下次 `uran start` 重建 image |

| 項目 | 設定 |
|---|---|
| 身分 | 非 root (與 agent home 擁有者相同，root 時拒絕)、`cap_drop: ALL`、`no-new-privileges`、`pids_limit`、`agent.memory`、`agent.cpus` |
| image | Claude Code 與 Playwright `latest` (實際版本記在 `/opt/uran/claude-code-version`、`/opt/uran/playwright-version`，Chromium build 記在 `/opt/uran/chromium-build`)；建置超過 `agent.image_max_age_days` 天時 `uran start`、`uran agent` 提醒執行 `uran start --rebuild` |
| 掛載 | workspace (`/workspace`)、agent home、Claude 狀態目錄 (`~/.claude`)；其餘唯讀 |
| 套件 | npm、PyPI、NuGet 指向 Portia；不跑 install script |
| 額外 Ubuntu 套件 | `agent.apt_packages` (TOML 字串陣列)：建置 agent image 時 `apt-get install --no-install-recommends --`；名稱規則與 `--yes` 見[下方](#agentapt_packages)。CLI 檢查後設為 build arg `URAN_APT_PACKAGES`，Containerfile 內的 `check-apt-packages.sh` 再以整個字串比對檢查；清單改變時重建 agent image 與容器 |
| Claude Code 對外流量 | 容器固定設 `DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`、`DISABLE_AUTOUPDATER` (`runtime/compose.yml`)。`agent.telemetry = true` 時，`uran agent` 以 `/usr/bin/env -u DISABLE_TELEMETRY` 啟動 session (Claude Code 只要有這個變數就關閉，在使用者層級 settings 的 `env` 設 `"0"` 無效)。使用統計的 host 不在 egress 白名單時仍會被擋 |
| npm 冷卻期 | `agent.npm_min_age_days`：以 build arg `URAN_NPM_MIN_AGE_DAYS` 傳入，`check-versions.sh --before` 檢查天數並算出 now − N 天的 UTC 時間，以 `npm install -g --before=<時間>` 安裝 (`0` 時不加)。Chromium 版本隨 Playwright 一併冷卻；值納入 build.stamp |
| 權限規則 | `managed-settings.json`：deny 遠端破壞性 git、網路工具、環境變數列印、憑證檔；ask 修改 Claude 設定 |
| 稽核 | OTel 設定在 managed-settings，agent 無法關閉；`uran.project` 欄位為 agent 名稱 |

### `agent.apt_packages`

例：`uran config set agent.apt_packages "ffmpeg imagemagick" --yes`

| 項目 | 行為 |
|---|---|
| 名稱 | Debian 套件名稱 `[a-z0-9][a-z0-9+.-]+`，2..64 字元，不以 `-` 結尾 (apt-get 視為移除)，最多 32 個；重複的只留一個。不接受版本 (`pkg=1.0`)、架構 (`pkg:amd64`)、選項 (`-` 開頭)、路徑、空白與 shell 字元 |
| `--yes` | 加入任何新套件都需要；移除、清空 (`""`) 與 `unset` 不需要 |
| 套用 | 下次 `uran start` (或 `uran agent`) 重建 agent image (只重跑安裝這一步) 與 agent 容器；有 session 時沿用舊容器並警告 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 在建置前拒絕執行；`uran config unset agent.apt_packages` 仍可使用 |
| 風險 | 套件的 postinst 在建置時以 root 執行；信任 Ubuntu 官方套件庫 (簽章驗證不變)。順帶裝入 `nc`、`ssh` 等網路工具時 build 失敗 |

## GitLab connector (oberon)

| key | 預設 | 說明 |
|---|---|---|
| `gitlab.enabled` | `false` | 為 `true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| `gitlab.url` | 無 | `https://host[:port]`，host 小寫；不含路徑、帳密、query |
| `gitlab.bot_username` | 無 | bot 帳號 |
| `gitlab.trusted_users` | 無 | 最多 100；可觸發任務，只有他們 @bot 的留言是對 agent 說的話。bot 帳號也依名單判斷：`bot_username` 在名單內時，agent 開的 MR 指定 bot 審查、或 bot 加的觸發 label 就成為新任務 (例：一個 agent 處理 Issue、另一個審它開的 MR) |
| `gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` | 未設定 | 最多 100；有設定時這一類完全以它取代 `trusted_users` (觸發者、建立者、`CONTEXT.md` 的文字)，`unset` 後回到全域名單；空字串表示這一類沒有人可信。實際名單多了人 (含 unset 後變大) 需 `--yes` |
| `gitlab.projects`、`gitlab.groups` | 無 | bot 管的範圍 (各最多 100)：專案為路徑或 id，群組含子群組。MR、Issue、clone、push、開 MR 都只限範圍內；core 與 oberon 都檢查 (core 沒有 token，專案路徑以 oberon 回報的為準) |
| `gitlab.since` | 第一次啟用時自動寫入 | 例：`2026-11-27T00:00:00.000Z`；之前建立的 To-Do、加上的 label 不處理 |
| `gitlab.poll_interval` | `60` | 輪詢間隔 (秒，60..3600) |
| `gitlab.branch_prefix` | `uran/` | agent 只能 push 這個前綴的分支 (小寫，以 `/` 或 `-` 結尾) |
| `gitlab.comment_visibility` | `internal` | `internal` (只有專案成員看得到的 internal note) 或 `public` (需 `--yes`)；下次 `uran start` 生效，`uran status` 顯示目前的設定。GitLab 規定 internal thread 裡的回覆一律 internal；觸發的 thread 是 internal 時，新的 thread 也維持 internal |
| `gitlab.state_labels` | `true` | 以 `agent::queued`、`awaiting-approval`、`reviewing` (MR)／`working` (Issue)、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped` 顯示狀態，換狀態時移除其他 `agent::` label |
| `gitlab.allow.review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr` | `true` | 能力開關：處理 MR、處理 Issue、留言、更新 Issue、clone、push (也用於 `link_repo`)、開 MR；`create_mr` 需要 `push` |
| `gitlab.allow.approve`、`mr_update` | `false` | approve MR、設定 MR 的 reviewer |
| `gitlab.mr.label`、`gitlab.issue.label` | `ai-review`、`ai-task` | 觸發 label (空字串關閉；改名需 `--yes`)：範圍內開啟中、帶這個 label 的 MR 或 Issue 成為任務，不需 @bot。最後一次加上 label 的人視為觸發者 (同樣要在 `trusted_users`、Developer 以上，且晚於 `since`)。略過草稿 MR、帶 `skip-ai` 的、機密的 Issue。MR 的最新 commit 穩定 10 分鐘後才審，同一個 commit 只審一次；每小時最多 20 個 |
| `gitlab.mr.allow_untrusted_creators`、`gitlab.issue.allow_untrusted_creators` | `false` | 建立者不在 `trusted_users` 也處理 (任務標為 untrusted) |
| `gitlab.mr.max_changed_files` | `200` | 1..=1000；提高需 `--yes` |
| `gitlab.mr.large_mr` | `ask` | 變更的檔案數超過上限 (GitLab 的 `1000+` 或讀不懂的值視為超過) 時，所有觸發方式都套用：`skip` 不處理 (標 `agent::skipped` 並回覆)；`ask` 保留任務等你 `uran approval approve` (標 `agent::awaiting-approval`；核准綁定當時的 commit，有新 commit 時重新確認；拒絕標 `agent::declined`、逾期標 `agent::expired`，都會回覆)；`review` 照常 (需 `--yes`) |
| `gitlab.approval.push_ci`、`gitlab.approval.approve` | `ask` | `ask` 時 push 改到 CI 設定、bot approve／unapprove MR 都要 `uran approval approve`；`auto` (需 `--yes`) 時不經核准直接執行 (push 只推剛檢查過的 commit、approve 綁定當下的 HEAD)，寫進 events 與主機稽核 (`auto-approved …`)，`uran status` 會顯示設為 `auto` 的關卡。approve 仍需 `allow.approve` |
| `gitlab.repo_claude.keep` | `claude_md` | clone 的 repo 保留哪些 Claude 設定：`claude_md` (`CLAUDE.md`、`CLAUDE.local.md`)、`claude_dir` (`.claude/`：skills、commands、agents、settings 與 hooks)、`mcp` (`.mcp.json`、`.claude.json`)。其餘以 git sparse-checkout 排除 (不進工作目錄、`git status` 乾淨、`commit -a` 不會當成刪除)，大小寫與 Unicode 變形也排除。保留更多層需 `--yes` |

`gitlab.allow.*` 開啟需 `--yes`；core 先拒絕、oberon 再拒絕一次。

| 行為 | 說明 |
|---|---|
| 任務鏈 | bot 自己觸發的任務記錄鏈的深度：人觸發為 0，bot 觸發為同一個 MR／Issue (或開出它的任務) 的深度 + 1。超過 3 層時保留任務等你 `uran approval approve` (`continue agent chain`)，避免 agent 一直觸發自己；拒絕時標 `agent::declined`。併入進行中任務的 bot 觸發也算一層，超過時不併入 (人再觸發才繼續)；人觸發後深度從 0 重新算。同時是大 MR 時只請求一次確認，摘要附上鏈的深度 |
| 固定回覆 | 大 MR 的 skipped、declined、expired 由 core 產生、只含數字 (文字在 `core` 的 `notices` 模組)；回在觸發的 thread (設定為 internal 但 thread 是公開的時改發新的 internal note)，需要 `allow.comment` |

### clone 的 slot

| 項目 | 說明 |
|---|---|
| 路徑 | `/workspace/<agent>/gitlab/<group>/<project>/<n>/repo`；`CONTEXT.md` 在 `.../<project>/<mr\|issue>-<iid>/` |
| 權杖 | `clone` 與 MR 的 `checkout` 為任務取得一個 slot 的權杖 (同一個任務、同一個專案沿用)；優先重用閒置的 slot (編號最小)，都在使用中時開新的，不限數量。任務結束 (done、failed、cancelled) 或 `release_clone` 時歸還 |
| 交付 | slot 沒有 repo 時完整複製；已有時寫 `update.bundle` (從上次交付的 commit 起的增量) 並更新 `.git/info/sparse-checkout`，agent 自己 `git fetch` |

oberon 執行 git 的方式與 push 的防護見 [oberon 架構](../moons/oberon/docs/architecture.md#checkout)，開 MR 的規則見 [cli.md](cli.md#gitlab-oberon)。

### oberon 容器

| 項目 | 設定 |
|---|---|
| 身分 | 與 agent 相同的 uid (clone 的檔案 agent 才能修改)、`cap_drop: ALL`、`no-new-privileges`、唯讀根檔案系統 |
| 掛載 | 只有 workspace (可寫) |
| token | 由 core 在控制通道交付，只在記憶體中 |

## `[auto]`

`uran auto` 的設定 ([cli.md](cli.md#uran-auto))：

| key | 預設 | 說明 |
|---|---|---|
| `auto.duration_minutes` | `30` | `uran auto start` 沒給 `--minutes` 時的期間 (1..=1440) |
| `auto.max_agents` | `2` | 同時執行的 agent (1..=4) |
| `auto.task_minutes` | `15` | 每個任務的時間上限 (1..=120) |
| `auto.daily_limit` | `20` | 24 小時內最多啟動的任務 (1..=200) |

- 提高任一個需 `--yes`。core daemon 每 10 秒重讀 (不必重啟)；讀不到或格式錯誤時這一輪不啟動新的任務。
- 期間存在 `~/.uran/state/auto.toml` (只有主機可寫)；格式錯誤、不是一般檔案或期間超過 24 小時時視為關閉。

## web

| key | 預設 | 說明 |
|---|---|---|
| `web.enabled` | `false` | 啟用需 `--yes` |
| `web.port` | `1781` | 1024..65535；WebUI 啟用時改變需 `--yes` |
| `web.user` | `uran` | 登入帳號：`[a-z][a-z0-9-]{2,31}` |

- 啟動條件：`web.enabled = true` 且已執行 `uran web passwd`。`uran start` 時建置並啟動 titania (compose profile `web`)，core daemon 監聽 `127.0.0.1:<port>` 與 `[::1]:<port>`。
- 改變後執行 `uran start` (重啟 core daemon) 套用。
- 手動改出錯誤值時所有 uran 指令都拒絕執行 (含 `uran config`)，需手動修正 `settings.toml`。

WebUI 能改哪些設定鍵 (直接改、待確認、唯讀) 見 [web.md](web.md#設定)；行為與安全設計見 [web.md](web.md)。

## 設定遷移

`settings.toml` 的 `config_version` 記錄套用過的遷移 (`core/src/migrations/`)。讀取時依序套用較新的遷移，有變更時先備份原檔 (`settings.toml.bak-<毫秒>`，0600) 再寫回。`config_version` 比 binary 新時拒絕啟動。

會放寬權限的遷移停在那一步：相關功能停用 (fail closed)，`uran status` 顯示；`uran config migrate` 顯示內容、`--yes` 套用，在那之前 `uran config set` 拒絕存檔。

| 遷移 | 內容 |
|---|---|
| `2026110401_legacy_settings` | 移除舊版的 `project_roots`、`[job]`、`[worker]`、`[oberon]` |
| `2026111501_gitlab_scope_by_kind` | 舊版的 `gitlab.projects` (數字)、`authors` 轉成 `mr`／`issue` 的專案與 `trusted_users` |
| `2026120101_gitlab_single_scope` | `mr`／`issue` 的範圍合併成 `gitlab.projects`、`groups`；`mode = "off"` → `allow.review_mr`／`process_issue = false`；`allow_approve` → `allow.approve`；沒設 `label` 的寫成空字串 (維持關閉)；`allow.clone = false` (舊版沒有 clone；它可用在範圍內任一專案、不需要 GitLab 上的觸發，升級者需以 `uran config set gitlab.allow.clone true --yes` 開啟)。兩類都有範圍但不同時需要 `uran config migrate --yes` (合併後只在其中一類的專案也能做另一類的事，例如 push) |

`tasks.db` 的遷移在 `core/src/migrations/tasks/`，版本記在 SQLite 的 `user_version`，自動套用、不需確認：

| 遷移 | 內容 |
|---|---|
| `2026110401_create_tasks`、`2026110402_external_tasks`、`2026111001_approvals` | Task List、外部任務欄位、核准 (舊版 v1..v3) |
| `2026120102_clone_slots` | clone 的 slot 與權杖 |
| `2026120103_held_tasks` | `held` (等待確認的任務)；既有已取消的 GitLab 任務標為已通知 |
| `2026120201_task_chain` | `chain` (bot 自己觸發的任務鏈深度，既有任務為 0) |
| `2026120202_linked_slots` | slot 的 `repo` (`link_repo` 登記的資料夾；編號為負數、任務結束時刪除) |

## 稽核

| 來源 | 內容 |
|---|---|
| Claude Code | tool 與參數、拒絕、prompt |
| egress | 每個連線的 host、放行或封鎖 |
| egress-oberon | oberon 連 GitLab 的 host、放行或封鎖 |
| Portia | 套件、版本、決策 |
| uran (`state/audit/`) | 設定變更、Task List 的狀態轉換與 `checkout`、`comment`。WebUI 的操作：設定、白名單與 Secret 的變更記為 `settings_changed`、任務與核准記為 `web` (都帶 `via: web` 與 `actor`)；登入失敗記為 `web_login_failed`，設定帳號的登入失敗超過每分鐘上限時記為 `web_login_failed_suppressed` ([web.md](web.md#限制)) |

| 限制 | 說明 |
|---|---|
| 偽造 Claude 事件 | agent 可送假事件或灌資料；網站與套件紀錄無法偽造 |
| collector 中斷 | 中斷期間的 Claude 事件遺失 |
| 磁碟滿 | 寫入失敗只記 log；WebUI 的寫入類操作例外：稽核寫不進去就拒絕該操作 |
