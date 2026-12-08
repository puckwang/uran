# CLI

`uran` 在主機上建置、啟動與管理整個系統。

## 共通行為

| 項目 | 行為 |
|---|---|
| 執行位置 | 只在主機 |
| 資料目錄 | `~/.uran`，`URAN_HOME` 可改 |
| 容器引擎 | 自動偵測，Podman 優先 |
| | 只選服務在執行的：`<engine> info` 成功 |
| | 且 compose 是 Docker Compose 的：`<engine> compose version` 顯示 `Docker Compose version …` |
| | 都不能用時說明原因 |
| | `uran config set engine podman\|docker` 指定後不改用另一個 |
| 錯誤 | exit code 2 |
| 寫設定 | 下列指令先取得全域鎖並重讀 `settings.toml` 再修改 |
| | `config set\|unset`、`network allow\|remove`、`package allow\|remove`、`package upstream add\|remove\|order`、`package learn stop\|review` |
| | `secret set registry-<名稱>`、`db enable\|disable`、`confirm` |
| | `env` 除了 `list` 的子指令、`auto rule add\|remove\|limits`、`auto order`、`agent <名稱> --remove` |
| | `uran agent` 自動建立 Agent 時、`approval approve` 核准 `package`、`forward` 時 |
| | 全域鎖最多等 30 秒，逾時失敗 |
| | 不蓋掉 WebUI 或另一個 uran 剛存的變更 |
| 時間 | 顯示為主機時區加相對時間，例：`2026-12-02 11:14 (3 min ago)` |
| | 任何指令加 `--utc` 改用 UTC |
| | 檔案一律記 UTC，例如 daemon.log、稽核檔 |

### Podman

**compose provider**：只支援 Docker Compose 的 `docker-compose`，偵測到 podman-compose 時拒絕執行。macOS 設定：

```sh
brew install docker-compose
# ~/.config/containers/containers.conf (已有 [engine] 段落時，把這行加進去)
[engine]
compose_providers = ["/opt/homebrew/bin/docker-compose"]   # 以 `which docker-compose` 的路徑為準
podman compose version   # 應顯示 Docker Compose version …
```

或以環境變數 `PODMAN_COMPOSE_PROVIDER=docker-compose` 暫時指定。

**Podman machine**：只在啟動時掛載資料目錄與 workspace。執行中刪除再重建 `~/.uran` 或 workspace 時，machine 內看到的是已刪除的舊目錄，錯誤如 `making volume mountpoint … no such file or directory`。要 `podman machine stop` 再 `start`。

## 命令一覽

| 指令 | 用途 | 說明 |
|---|---|---|
| `uran start [--rebuild]` | 啟動 egress、portia、稽核、miranda、agent 容器與背景的 core daemon | [`--rebuild`](#uran-start---rebuild-與-claude-code-版本) |
| | db 依設定啟動 | |
| | GitLab 啟用且設了 token 時另啟動 oberon、egress-oberon | |
| | WebUI 啟用且設了密碼時另啟動 titania | |
| | image 缺少或過期時先建置 | |
| `uran stop` | 停止 core daemon 與所有容器，容器保留 | |
| | 下次 `uran start` 沿用 | |
| | 停止期間設定改變時重建 | |
| | 有 session 時拒絕 | |
| `uran down` | 停止並移除 core daemon、所有容器與網路 | |
| | 保留 image、volume、workspace、Task List 與設定 | |
| | 下次 `uran start` 重建 | |
| | 有 session 時拒絕 | |
| `uran agent [名稱] [--shell] [-- 參數]` | 在 Agent 所屬 Environment 的容器內開 session | [說明](#uran-agent) |
| | 沒有設定的名稱自動建立 Agent | |
| | 系統沒啟動時自動 `start` | |
| `uran agent <名稱> --remove` | 刪除設定 `[agents.<名稱>]`、`auto.order` | |
| | 刪除 Tool 權限 `~/.uran/agents/<名稱>/` | |
| | 保留 workspace 的資料夾，含 CLAUDE.md | |
| | 有 session、Auto 開啟、持有或被指定 queued 任務時拒絕 | |
| | 稽核 `agents` `remove` | |
| `uran agent <名稱> --model <模型>` | 設定 Agent 的 [`model`](configuration.md#agents名稱)；`default` 清除 | |
| | 沒有設定的名稱自動建立 Agent；稽核 `agents` `set` | |
| `uran agent <名稱> --supervise <Agent,…>` | 設定 Agent 的 [`supervises`](configuration.md#agents名稱)；空字串清除 | |
| | 不符合兩層的規則時拒絕；可與 `--model` 一起 | |
| `uran agent <名稱> --rename <新名稱>` | Agent 改名：搬移 workspace 的資料夾與 Tool 權限，改寫設定 | [說明](#改名) |
| | 有 session、Auto 開啟、持有任務或待核准時拒絕 | |
| `uran agent --edit-claude [--no-ask]` | 在編輯容器內修改所有 agent 共用的 Claude 設定 `~/.uran/claude/` | [說明](configuration.md#uran-agent---edit-claude) |
| | 確認差異後套用 | |
| `uran forward <容器 port> [主機 port]` | 把 default Environment 的 agent 容器內的服務轉送到主機 `127.0.0.1` | [說明](#uran-forward) |
| `uran auto start <agent> [--minutes N] --yes`、`stop <agent>\|--all`、`status`、`rule list\|add\|remove\|limits`、`order` | 一段時間內由 core daemon 以 Agent 的名義處理 | [說明](#uran-auto) |
| | 指定給它或符合它的規則的 queued 任務 | |
| `uran env list\|add\|remove\|rename\|set\|assign`、`claude <名稱> show\|edit\|stop\|review` | Environment：agent 容器、網域與套件白名單、生命週期、Claude 設定 | [說明](#uran-env) |
| `uran status` | 容器狀態、開著的 session 數 | |
| | Auto 開啟中的 Agent | |
| | agent image 的建置時間與 Claude Code、Playwright 版本與 Chromium build 編號 | |
| | 有設定時：`agent.apt_packages`、`agent.lsp` | |
| | npm 冷卻期 | |
| | 使用者層級 Claude 設定的位置與掛載檢查：`mounted read-only` 或 `WARNING: …` | |
| | core daemon 是否執行 | |
| | 啟用時：GitLab 輪詢狀態 | |
| `uran task add <標題> [--body-file 檔案] [--agent 名稱]`、`add --mr <專案>!<iid>\|--issue <專案>#<iid> [--agent 名稱]`、`list [--all]`、`cancel <id>`、`requeue <id>`、`questions [--all]`、`answer <id> <回答>` | Task List | [說明](#uran-task) |
| `uran todo list [--agent 名稱] [--all]` | agent 的 todo，唯讀 | [說明](#uran-todo) |
| `uran decoy list`、`ack <Environment>` | [誘餌檔](architecture.md#誘餌檔)被碰到而鎖住的 Environment | |
| | `list`：Environment、時間、誘餌檔、事件 | |
| | `ack`：解除鎖住，下一個 session 或 Auto 再啟動；稽核 `decoy` `ack` | |
| | 沒有被鎖住時 `ack` 錯誤 | |
| `uran repo list [--agent 名稱]`、`remove <agent> <路徑>` | 列出 agent 登記的 repo、刪除登記 | [說明](#uran-repo) |
| `uran audit [--since today\|week\|all\|日期] [--section …] [--json]` | 稽核報表 | |
| `uran logs [-f] [服務]` | 服務 log | [說明](#uran-logs) |
| `uran network list\|allow <網域>\|remove <網域>` | 網站白名單 | [說明](#uran-networkuran-package) |
| `uran package list\|allow <npm\|nuget\|pypi> <名稱>\|remove …` | 套件白名單 | |
| `uran package learn start\|stop\|review` | 學習模式：暫時允許所有套件，結束後確認加入白名單 | [說明](#學習模式) |
| `uran package upstream list\|add <npm\|nuget> <名稱> <網址> …\|remove <npm\|nuget> <名稱>\|order <npm\|nuget> <名稱>…` | 私有套件 registry 與查詢順序 | [說明](#私有套件-registry) |
| `uran secret list\|set <名稱>\|unset <名稱>` | 秘密 | [說明](#uran-secret) |
| `uran config get [key]\|set <key> <value> [--yes]\|unset <key> [--yes]` | 其他設定 | [說明](#uran-config) |
| | `get` 顯示實際使用的值 | |
| | `unset` 恢復預設值 | |
| `uran config migrate [--yes]` | 顯示會放寬權限、等待確認的設定遷移，`--yes` 套用 | [說明](configuration.md#設定遷移) |
| `uran confirm` | 逐筆確認 WebUI 提出的 `workspace`、`gitlab.url` 變更 | [說明](#uran-confirm) |
| `uran config edit claude\|claude-settings` | 編輯所有 agent 共用的 `~/.uran/claude/CLAUDE.md`、`settings.json` | [說明](configuration.md#claude-設定的層級) |
| `uran claude add <路徑>\|<網址>\|github:…\|gitlab:…\|<plugin>@<marketplace> [--as 種類] [--name 名稱] [--yes]`、`update <種類>/<名稱>`、`list`、`remove <種類>/<名稱>`、`marketplace list\|add\|remove\|browse` | 把主機上、GitHub 公開 repo、範圍內 GitLab 專案或 marketplace 的 skill、rule、command、agent、output style、hook、plugin 加入 `~/.uran/claude/` | [說明](#uran-claude) |
| `uran approval list [--all]\|approve <id>\|deny <id>` | 核准 agent 的高風險操作 | [說明](#核准) |
| `uran db enable\|disable`、`forward [主機 port]`、`url [主機 port]` | 內建 PostgreSQL | [說明](#uran-db) |
| `uran web passwd\|trust\|open\|cert` | WebUI | [說明](#uran-web) |

## `uran start --rebuild` 與 Claude Code 版本

| 項目 | 說明 |
|---|---|
| 版本 | Claude Code 與 Playwright 為 `latest`，建置時從 npm 取得 |
| | Chromium 隨 Playwright |
| | rtk 與 base image 固定 |
| | 實際版本寫在 image 的 `/opt/uran/claude-code-version`、`/opt/uran/playwright-version`、`/opt/uran/chromium-build` |
| `--rebuild` | agent image 不用快取重建，並重建 agent 容器 |
| | 其他 image 缺少或過期才建置 |
| | 有 session 時拒絕 |
| | 建置失敗時沿用舊 image 與容器 |
| 舊 image | 建置時加標籤 `io.uran.image=uran` |
| | 成功後以不帶 `-a` 的 `image prune --filter label=…` 清除 uran 自己被取代、沒有 tag 的 image |
| | base image、build cache 與其他 image 不動 |
| | 沒有這個標籤的舊版 image 可手動 `podman image prune -f` |
| 過舊提醒 | `uran start`、`uran agent` 時，agent image 建置超過 [`agent.image_max_age_days`](configuration.md#agent-容器) 天就在 stderr 提醒 |
| | 例：``agent image 已建置 8 天 (Claude Code 2.1.318)；執行 `uran start --rebuild` 取得最新版`` |
| | 建置時間取自 `<engine> image inspect`，查不到時不提醒、不影響執行 |
| `uran status` | `agent image: built <時間> (<相對時間>); Claude Code <版本>` |
| | agent 容器沒在執行時版本為 `unknown` |

## `uran agent`

```
uran agent                         # agent「main」，工作目錄 <workspace>/main/
uran agent reviewer                # 另一個 agent，工作目錄 <workspace>/reviewer/
uran agent reviewer -- -p "修 bug"  # `--` 之後的參數原樣交給 claude
uran agent --shell                 # bash (不讀 agent 可寫的 ~/.bashrc)
```

| 項目 | 說明 |
|---|---|
| 名稱 | 小寫英數與 `-`，英文字母開頭，最長 32 字元 |
| | 預設 `main` |
| | 沒有設定的名稱以預設值加入 `settings.toml` 的 `[agents.<名稱>]`，印出 `created agent <名稱>` |
| | 預設值：Default Environment、沒有 Auto 規則 |
| session | 每次以 `exec` 在 Agent 所屬 Environment 的容器開一個新的 session，可同時開多個 |
| | 容器：`uran-agent` 或 `uran-agent-<Environment>` |
| | 容器沒在執行時先啟動，如閒置停止 |
| | 每個 session 有新的 id，是 16 個小寫 hex |
| | 容器內的環境變數為 `URAN_AGENT`、`URAN_SESSION`、`URAN_ENVIRONMENT` |
| Tool 權限 | claude 一律帶 `--settings /etc/uran/agents/<名稱>/session.json` (Tool 權限與 managed 設定的備援)，[規則](configuration.md#claude-設定的層級) |
| | `--shell` 不帶 |
| plugin | claude 另帶每個[已加入的 plugin](#uran-claude) 的 `--plugin-dir /etc/uran/plugins/<名稱>`，接在 LSP plugin 之後；Auto 啟動的也一樣 |
| | `--shell` 不帶 |
| workspace | 掛在 `/workspace`，[檢查規則](architecture.md#安裝與資料) |
| | agent 的資料夾被換成 symlink 時拒絕 |
| home | `~/.uran/agent/home`，所有 session 共用 |
| | `~/.claude` 的掛載見 [configuration.md](configuration.md#claude-設定的層級) |
| 對外流量 | 關閉自動更新、使用統計、錯誤回報 |
| | 保留走 `api.anthropic.com` 的 feature flag |
| | 以 claude.ai 帳號 `/login` 時可用 Remote Control：`/remote-control` |
| | 登入同一帳號的人可從 claude.ai 或手機操作 session，沙箱限制不變 |
| 重建 | 服務起不來時，例如舊的已停止容器，自動以 `--force-recreate` 重建一次再判斷 |
| | 其他重建條件見 [architecture.md](architecture.md#agent-容器) |

網路見 [architecture.md](architecture.md#網路)，MCP 見 [Task List](architecture.md#task-list)。撤銷 token 時請同時在 GitHub 或 Anthropic Console 端撤銷。

**主機端風險**：workspace 內的 repo 由 agent 寫入，含 `.git/config` 與 hooks。在主機上的下列操作都可能執行 agent 寫入的指令 ([已知風險](architecture.md#已知風險))：

- 執行 `git`。連 `git status`、`git diff` 也會執行 `core.fsmonitor`、`core.pager`、hooks。
- 用 IDE 開啟。
- 執行 `Makefile`、scripts。

請在 `uran agent --shell` 內檢查，或 push 到 GitHub 後在別處 review。

### 改名

```
uran agent reviewer --rename review    # 只有閒置時
```

| 項目 | 行為 |
|---|---|
| 條件 | 新名稱符合名稱規則、與舊名不同、沒有被其他 Agent 使用 |
| | 沒有 session、Auto 關閉、沒有 claim 中的任務、沒有待核准，否則拒絕 |
| 搬移 | `<workspace>/<舊名>/` (含 CLAUDE.md、repo) 與 Tool 權限 `~/.uran/agents/<舊名>/` |
| | 來源必須是真的目錄 (symlink 拒絕)，目的地已存在 (含 symlink) 時拒絕 |
| | 任一步失敗時還原已搬移的資料夾 |
| 跟著改 | `[agents.<名稱>]`、`auto.order` |
| | Task List：登記的 repo、todo、指定給它的未結束任務 (`queued`、`claimed`)，每個任務各記一筆事件 |
| 維持舊名 | 已結束的任務、Auto 執行紀錄、用量、核准、稽核、Claude 的對話紀錄 (`--resume`) |
| 稽核 | `settings_changed`：`key: agents`、`op: rename`、`agent` (舊名)、`value` (新名) |

WebUI 的 Agent 頁「改名」相同。

## `uran task`

```
uran task add "review MR !3" < note.md     # 內文從 stdin (上限 64 KB)
uran task list                             # 未結束的任務 (含最後更新時間)；--all 含已結束
uran task add "改 README" --agent docs < note.md   # 指定給 Agent
uran task add --mr team/app!12 --agent amend < review.md   # 把 MR 指定給 Agent (例如依 review 修改)
uran task add --issue team/app#7 < /dev/null                # 由 Issue 建立任務，交給 Auto 的規則
uran task questions                        # agent 的提問 (ask_human)；--all 含已回答
uran task answer 4 "用 PostgreSQL"          # 回答：任務重新排隊給提問的 agent
uran task cancel 3
uran task requeue 3                        # 失敗或取消的任務送回佇列
```

| 項目 | 說明 |
|---|---|
| 狀態 | `queued` → `claimed` → `done`／`failed` |
| | 使用者可取消 `queued`、`claimed`，可把 `failed`、`cancelled` 送回 `queued` |
| claim | 一個任務只會被一個 agent claim |
| | 只有 claim 的 agent 能完成它 |
| | agent 名稱沒有認證，見[已知風險](architecture.md#已知風險) |
| 直接 claim 或核准 | 任務指定給這個 agent，或符合它的 [Auto 規則](configuration.md#agents名稱)：直接 claim |
| | 其他的第一次回傳 `pending_approval`，核准動作 `claim`，綁定任務與 agent |
| | 指定給別的 agent 的任務不能 claim，`list_tasks` 也不列出 |
| | 設定讀不到時一律要核准 |
| `--agent` | 指定給 Agent，必須已設定 |
| | 只有它能 claim，Auto 只交給它 |
| `--mr <專案>!<iid>`、`--issue <專案>#<iid>` | 由既有的 MR 或 Issue 建立任務 (觸發關閉時的備援) |
| | `--agent` 省略時不指定，由 Auto 的規則挑選 |
| | 專案為 id 或 `group/project` |
| | 內文為 stdin 或 `--body-file`，例如 review 的結論 |
| | 任務先保留，core daemon 經 oberon 取得 MR 或 Issue，確認範圍、開啟中與建立者信任 (`allow_untrusted_creators`) 後放行 |
| | Issue 另需 `gitlab.allow.process_issue`，機密 Issue 拒絕 |
| | 標題為 `GitLab MR !<iid>: …`、`GitLab Issue #<iid>: …` |
| | 不符或讀不到時關閉並寫明原因 |
| | 同一個 MR 已有進行中的任務時拒絕 |
| `questions`、`answer` | agent 以 `ask_human` 提問時，自己 claim 中的任務回到 `queued` 並保留、指定給它 |
| | 回答 (≤ 4000 字元，只能一次) 後放行；之後只有它能 claim，`claim_task`、`list_tasks` 的 `questions` 帶回問答 (Auto 再啟動時由 `list_tasks` 取得) |
| | 取消或結束的任務不能回答；WebUI 任務頁的詳細也可回答 |
| `requeue` | `failed`、`cancelled` 的任務回到 `queued`，同一個任務 |
| | 清除 claim、結果與保留，舊的結果寫進事件 |
| | 還沒經 core daemon 確認的 `--mr`、`--issue` 任務重新保留，再確認一次 (範圍與信任) |
| | GitLab 任務另送 `agent::queued` |
| | 同一個 MR／Issue 已有其他進行中的任務時拒絕 |
| | `repo` 任務拒絕 |
| 輸出 | `uran task list` 把控制字元、bidi、換行換成 `?` |
| | 建立者不受信任的 GitLab 任務在 source 欄加 `!` |
| | 保留中的任務，status 欄為 `question` (等待回答) 或 `approval`：等待核准，或 `--mr`、`--issue` 任務等待 core daemon 確認 |
| daemon | `uran task` 直接讀寫 `~/.uran/state/tasks.db` |
| | 只有 agent 端的 MCP 需要 daemon |

agent 以 MCP 的 `list_tasks`、`claim_task`、`complete_task` 處理任務，GitLab 任務另有 `approval_status` 與[下方的 tool](#gitlab-oberon)。例如對 agent 說「每隔幾分鐘查一次 Task List，有任務就 claim 並處理」。Agent 的 Tool 權限預設允許 uran 的 MCP tool `mcp__uran` 與 Bash、檔案讀寫等 ([預設值](configuration.md#claude-設定的層級))，uran 的每個 tool 另有 core 的檢查與核准關卡。

## `uran todo`

```
uran todo list                 # 所有 agent 未完成的 todo；--agent main 只看一個，--all 含 done
```

| 項目 | 說明 |
|---|---|
| todo | agent 以 MCP 的 `todo_list`、`todo_add`、`todo_update`、`todo_delete` 管理自己的 todo |
| | 只能看、改自己的 |
| | 單行 ≤ 500 字元 |
| | 每個 agent ≤ 200 筆，含 done |
| 唯讀 | 只列出 |
| 輸出 | agent 寫的文字把控制字元、bidi、換行換成 `?` |

## agent 之間的協作

agent 以 MCP 協調，沒有對應的 CLI。使用者以 `uran approval` 核准需要核准的轉移。

| MCP tool | 說明 |
|---|---|
| `list_agents` | 所有 Agent 的名稱、Environment、claim 中的任務 |
| | 執行中的 session：id、`agent`／`auto`、Auto 的任務 |
| `transfer_task {id, to}` | 把自己 claim 的任務轉給另一個 Agent |
| | 對方有執行中的 session，或任務符合它的 Auto 規則：直接轉移 |
| | 否則回傳 `pending_approval`，動作 `transfer`，核准時直接轉移 |

## `uran repo`

```
uran repo list                                   # 所有 agent 登記的 repo；--agent main 只看一個
uran repo remove main gitlab/g/p/-/mr-3/repo     # 刪除登記 (也接受 /workspace/main/… 的寫法)
```

| 項目 | 說明 |
|---|---|
| 登記 | `checkout`、`clone`、`link_repo` 成功後登記給 agent |
| | 路徑不分大小寫 |
| | push 只能推登記的 repo |
| 上限 | 每個 agent 500 筆 |
| | 超過時新的 `checkout`、`clone`、`link_repo` 拒絕，錯誤訊息提示 `uran repo remove` |
| | 已登記的路徑照常使用 |
| `remove` | 只刪登記，不刪 workspace 的檔案。要刪檔案時自己刪 |
| | 之後這個路徑不能 push，直到再次 `checkout`、`clone` 或 `link_repo` |
| | 寫入稽核 `repo` |
| 輸出 | agent 給的路徑把控制字元、bidi、換行換成 `?` |

## `uran forward`

```sh
uran forward 3000          # http://127.0.0.1:3000 → 容器內的 3000
uran forward 5173 8080     # http://127.0.0.1:8080 → 容器內的 5173
```

| 項目 | 說明 |
|---|---|
| 運作方式 | 在主機監聽 `127.0.0.1` |
| | 每個連線以 `exec` 接到 default Environment 的容器 `uran-agent` 內的 `127.0.0.1:<port>` |
| | 其他 Environment 的容器用 [WebUI 的轉送](web.md#畫面) |
| | 容器網路不變：agents 仍是 internal、不發佈 port |
| | 服務只聽容器的 localhost 也可以 |
| 主機 port | 預設同容器 port |
| | 1024 以上 |
| 開關 | 只在使用者於主機執行時轉送，Ctrl-C 關閉 |
| | agent 無法自己開啟 |
| 開啟方式 | 用印出的 `http://127.0.0.1:<port>`，不要改成 `localhost` |
| | 以 `web.hostname` 的名稱開啟的頁面會收到 WebUI 的 session cookie，例如 `uran.localhost:<port>` |
| | cookie 單獨無法使用 |
| 上限 | 同時 64 個連線 |

**轉送期間 egress 白名單與稽核對這個頁面無效**。頁面在主機瀏覽器執行 agent 寫的 JavaScript，可：

- 把 workspace 的內容送到任何網站。
- 從任何網站下載資料送回容器，繞過 Portia。
- 對主機上其他 localhost 服務發請求。

獨立的瀏覽器 profile 或無痕視窗擋不住。只在信任當下工作時使用，只開預期的頁面，用完立即 Ctrl-C。

## GitLab (oberon)

```
uran secret set gitlab-bot-token                                  # bot 的 token (api scope)
uran config set gitlab.url https://gitlab.example.com --yes
uran config set gitlab.trusted_users alice,bob --yes               # 可觸發任務、其文字會交給 agent 的 username
uran config set gitlab.bot_username uran-bot --yes
uran config set gitlab.groups team --yes                           # bot 管的群組 (含子群組)
uran config set gitlab.projects team/app,34 --yes                  # bot 管的專案：路徑或 id
uran config set gitlab.enabled true --yes                          # 這之後建立的 To-Do 才處理
uran start
```

設定鍵見 [configuration.md](configuration.md#gitlab-connector-oberon)：範圍、`gitlab.allow.*`、信任名單、觸發 label、狀態 label、建立者。

| 項目 | 說明 |
|---|---|
| 觸發 | MR：指定 bot 為 reviewer、留言 @bot |
| | Issue：指派給 bot、留言 @bot |
| | 加上觸發 label，預設 MR `ai-review`、Issue `ai-task` |
| 觸發者 | @ 的人、加 label 的人，含 bot 帳號本身 |
| | 要在這一類的信任名單 `gitlab.<mr\|issue>.trusted_users` |
| | 沒設定時用 `trusted_users` |
| | 且是 Developer 以上 |
| | bot 觸發的任務鏈超過 3 層時需核准 |
| 對話 | 只有 trusted_users @bot 的留言是對 agent 說的話 |
| | agent 預設回在那則留言的 thread |
| | 同一個 MR／Issue 處理中又被 @ 時併入原任務 |
| 自動審查 | 用 MR 範本或 GitLab 的自動化規則自動加上觸發 label |
| | 範圍內的 MR 就都自動審查 |
| | 個別 MR 加 `skip-ai` 跳過 |
| 大 MR | 變更的檔案數超過 `gitlab.mr.max_changed_files` 時依 `gitlab.mr.large_mr` |
| | `request_related_mrs` 也套用 |
| | `ask`：等你 `uran approval approve` |
| | `skip`：不處理 |
| | `review`：照常 |
| | [預設值](configuration.md#gitlab-connector-oberon) |
| 任務 | 寫入 Task List |
| | 標題為 `GitLab MR !<iid> review: …` 或 `GitLab Issue #<iid>: …` |
| `--yes` | 放寬時需要 ([各鍵](configuration.md#gitlab-connector-oberon)) |
| | 放寬：啟用、改網址、bot 或分支前綴、信任名單多了人 |
| | 擴大範圍或能力、改為公開留言、核准關卡改為 `auto` |
| 輪詢 | 每 `gitlab.poll_interval` 秒 |
| | 處理後把 To-Do 標為 done |
| 套用 | 改 `gitlab.*` 或秘密後執行 `uran start` 或 `uran agent` |
| | 重建 oberon 與 egress-oberon，並重啟 core daemon |
| bot 帳號 | 用**獨立的使用者帳號**，例如 `uran-bot` |
| | 以 Developer 加入範圍內的群組或專案，以它建立 token |
| | classic token：`api` scope |
| | fine-grained token：To-Do 讀寫、Code、Merge Request、Work Item、Member 讀、User 讀 |
| | token 擁有者必須等於 `gitlab.bot_username`，否則 oberon 拒絕設定，daemon.log 說明原因 |
| | 用自己的帳號時，自己對自己的 @ 或指派不會產生 To-Do |
| `uran status` | `gitlab poll:` 一行：最後一次輪詢的時間、成功與否、待處理的 To-Do 數與新任務數 |
| | 失敗時附原因 |
| | 超過 3 個間隔沒有回報時標示 STALE |
| 沒有任務時 | `~/.uran/state/daemon.log` 列出每個被略過的 To-Do 與原因 |
| | 如不在範圍、觸發者不在 trusted_users、不是 Developer、建立者不可信、早於啟用時間 |
| | 換了 token 或權限後，之前因權限略過的 To-Do 會重新檢查 |
| CI 變數 | push 會觸發 GitLab CI |
| | 部署金鑰等敏感的 CI 變數請設為只在受保護分支提供 |
| | bot 的分支不受保護 |

agent 不持有 GitLab token。GitLab 任務的 MCP tool：

| MCP tool | 說明 |
|---|---|
| `checkout` | 寫 `CONTEXT.md` 到 `/workspace/<agent>/gitlab/<group>/<project>/-/<mr\|issue>-<iid>/` |
| | 內容：標題、建立者受信任時的描述、trusted_users @bot 的留言、diff stat |
| | 留言中標示這次要回應的 |
| | MR 另把 repo 放到 `path`，預設同層的 `repo/` |
| | `-` 這一層是分隔：GitLab 的群組與專案名稱不能是 `-`，不同專案的預設路徑不會相同 |
| `fetch_discussion` | trusted_users 沒有 @bot 的留言寫入 `DISCUSSION.md`，當背景 |
| | 帶 `include_untrusted` 時，另把不在 trusted_users 的人寫的內容逐則標示，寫入 `CONTEXT-untrusted.md` |
| `clone` | `clone {project, id?, path?}`：把預設分支放到 `path` |
| | `project` 為 id 或 `group/project`，限範圍內 |
| | `path` 預設 `/workspace/<agent>/gitlab/<group>/<project>/-/repo` |
| | 帶 `id` 時綁在自己 claim 的任務，例如 Issue 要改其他專案 |
| | 否則建立 agent 持有的任務：source `agent`，只能 `push`、`create_mr` |
| repo 的位置 | `checkout`、`clone` 的 `path` 是 agent 資料夾內的路徑 |
| | 每段英數與 `._-`，不以 `.` 開頭 |
| | 成功後登記給這個 agent，不隨任務結束消失 |
| | 每個 agent ≤ 500 筆，見 [`uran repo`](#uran-repo) |
| | 已登記到別的專案的路徑拒絕 |
| | 已存在的 repo 不改動，回傳 `created: false` |
| | agent 以 `git fetch origin` 從唯讀 mirror 更新 |
| | GitLab 上刪除的分支也跟著刪除 |
| `list_tasks` | 可 claim 的與自己 claim 的任務，不含指定給別的 agent 的；自己 claim 中的任務帶 `ask_human` 的問答 (`questions`) |
| | `kind` 篩選：`mr`、`issue`、`repo`、`user` |
| | `new_triggers` 表示處理中又被 @ 或再次觸發 |
| `comment` | 預設回在觸發的 thread |
| | `new_thread` 另發一則 |
| | 或程式碼行上的留言：`file`、`line`、`side` |
| | 保留 `suggestion` 區塊 |
| | 清洗後以 bot 身分發出，預設 internal note |
| | 觸發的 thread 是 internal 時，新的 thread 與行上留言也是 internal |
| | 含秘密的拒絕 |
| `review` | `request_changes`：以「要求修改」開頭留言，需要 `gitlab.allow.comment` |
| | `request_changes` 在 `gitlab.allow.approve` 開啟時一併撤回 bot 的 approve，不需核准 |
| | `reviewed`：審查完成，把 bot 的 reviewer 狀態設為 Reviewed |
| | `reviewed` 送出 draft note 時帶 `reviewer_state: reviewed` |
| | `reviewed` 送出前清除 bot 在該 MR 殘留的 draft |
| | `reviewed` 失敗時刪除這次的 draft，可直接重試 |
| | `reviewed` 在 `gitlab.comment_visibility = internal` 時只送固定文字，不送 agent 的 `body` |
| | `reviewed` 需要 `gitlab.allow.comment` |
| | `approve`、`unapprove` 需要 `gitlab.allow.approve` |
| | `approve`、`unapprove` 每次都要 `uran approval approve`，`gitlab.approval.approve = auto` 時免核准 |
| | 核准綁定當時的 MR commit，有新的 push 就要重新核准 |
| `issue_update` | 加或移除既有的 label、關閉或重新開啟 Issue |
| `mr_update` | 設定或移除 MR 的 reviewer：`add_reviewers`、`remove_reviewers`，合計 ≤ 10 |
| | MR 任務本身，或這個任務開的 MR，`mr` 為 iid |
| | 只能指定 MR 信任名單內的人與 bot 自己 |
| | 指定 bot 等於請另一個 agent 審查，套用任務鏈上限 |
| | 需要 `gitlab.allow.mr_update`，預設關，開啟需 `--yes` |
| `link_repo` | `link_repo {path, project}`：把 agent 資料夾內自己建立的 repo 登記到範圍內的專案 |
| | 已登記到別的專案的路徑拒絕 |
| | 建立 agent 持有的任務 |
| | 之後 `push`、`create_mr` 照同樣的規則 |
| | 空專案的第一次 push、超過 50 個 commit 或 50 MB 需要 `uran approval approve`，`gitlab.approval.push_ci = auto` 也一樣 |
| | 核准後的絕對上限：5000 個 commit、500 MB |
| | 第一次 push 的分支成為預設分支，之後不能再 push 到它 |
| | 修改推到新的分支再開 MR |
| | 需要 `gitlab.allow.push`，不需要 `allow.clone` |
| `push` | 把這個 agent 登記的 repo 的分支推到登記的專案 |
| | 任務要是自己 claim 中的 GitLab 任務 |
| | 超過 50 個 commit 或 50 MB 需要 `uran approval approve` |
| | 核准後的絕對上限：5000 個 commit、500 MB |
| | 含秘密或 key 形狀的拒絕 |
| | 改到 CI 設定需要 `uran approval approve`，核准後只推核准時的 commit |
| | CI 設定：`.gitlab-ci.yml`、`*.gitlab-ci.yml`、`*.gitlab-ci.yaml`、`.gitlab/`、專案自訂的設定檔、被 `include` 的 YAML |
| | 只改到 CI 設定且 `gitlab.approval.push_ci = auto` 時，直接推剛檢查過的 commit |
| | 分支與 force push 見下表 |
| `create_mr` | 從這個任務 push 過的分支開 MR |
| | 開在 push 的專案，預設目標為預設分支 |
| | 描述經清洗並註明由 agent 產生 |
| | Issue 任務另加 `Related to <專案>#<iid>` |
| | agent 不能 merge |
| `request_related_mrs` | MR 任務的 agent 請求一併處理範圍內其他開啟中的 MR |
| | 一次 1..=`gitlab.mr.max_related` 個，預設 5 |
| | 每個 MR 都符合這個 agent 的 Auto 規則，且不是不受信任、超過檔案數上限的，就直接接手 |
| | 否則需要 `uran approval approve`，`gitlab.approval` 設為 auto 也一樣 |
| | 摘要列出每個 `專案!iid`、標題與原因 |
| | 放不下時拒絕，請 agent 分批請求 |
| | 大 MR 依 `gitlab.mr.large_mr` |
| | 別的 agent 持有的 MR 回報 `held_by`：持有者與它執行中的 session |
| | 由持有者以 `transfer_task` 轉移 |
| | 檢查、重試與核准後的處理見 [architecture.md](architecture.md#gitlab-connector-oberon) 的「相關 MR」 |
| `read_mr` | `read_mr {project, iid}`：唯讀取得 MR；預設只回描述與檔案清單 (增減行數)，討論與差異要以 `section` 另外讀 (不相容：之前一次回傳全部) |
| | 分段分頁：`section` 為 `overview` (預設)、`discussions`、`diff` (`path` 只讀一個檔案)，結果有 `next` 時以它讀下一頁 |
| | 結果標示為不可信 |
| | 範圍內的直接讀，扣掉 `gitlab.exclude` |
| | 範圍外但 bot 看得到的依 `gitlab.read_mr_out_of_scope` |
| | `ask`：綁定自己 claim 中的任務請求核准 `read mr` |
| | 同一個任務內可重複讀，任務不再是自己的就失效 |
| | `deny`：拒絕 |
| | 需要 `gitlab.allow.review_mr` |
| `read_threads` | `read_threads {id}`：任務的 MR 或 Issue 的討論串，含 bot 開的、是否已解決、回覆數 |
| `resolve_thread` | `resolve_thread {id, discussion_id, resolved?}`：解決或重新開啟 bot 自己開的 thread |
| | 需要 `gitlab.allow.comment` |
| `mr_versions` | `mr_versions {id, from?, to?}`：MR 的版本 (每次 push)，給 `from`、`to` 時回傳兩次 push 之間的差異 |
| `read_issue` | `read_issue {project, iid}`：範圍內 Issue 的標題、label、描述與公開留言 |
| | 機密 Issue 與 internal note 不回傳 |
| `read_reports` | `read_reports {id}`：MR 最新 pipeline 的狀態、coverage、測試數字與失敗的測試 |
| `search_code` | `search_code {project, query}`：在範圍內的專案搜尋程式碼，最多 50 筆 |
| `list_projects` | `list_projects {search?, page?}`：bot 是成員、未封存且在範圍內的專案 (每頁 50 筆，`page` 1..=50) |
| `list_mrs`、`list_issues` | `{project, state?, labels?, author?, search?, page?}`，MR 另可 `reviewer`、Issue 另可 `assignee` |
| | 機密 Issue 不列出 |
| `list_branches` | `{project, search?, page?}`：分支與是否受保護 |
| `list_pipelines` | `{project, ref?, status?, page?}` |
| | 清單需要 `gitlab.allow.review_mr` 或 `process_issue` (MR、Issue 的清單需要對應的那一個)，扣掉 `gitlab.exclude` |
| | 這些 tool 的結果都標示為不可信 |
| `comment_on` | `comment_on {project, kind, iid, body}`：對範圍內任一 MR (`kind: mr`) 或 Issue (`issue`) 留言，不需 claim |
| | 依 [`gitlab.comment_any`](configuration.md#gitlab)：`deny` 拒絕，`ask` (預設) 建立核准 `comment`，`allow` 直接發出 |
| | 清洗與可見度同 `comment`，需要 `gitlab.allow.comment` |
| `ask_human` | `ask_human {id, question}`：缺少只有你知道的資訊時提問 (≤ 4000 字元) |
| | 自己 claim 中的任務回到佇列並保留，以 `uran task answer` 或 WebUI 回答後重新排隊給同一個 agent |
| `request_human_takeover` | `request_human_takeover {id, reason}`：只有人能處理時交給你 |
| | 任務標為 `failed`，結果為 `needs a human: <reason>`，Auto 不再挑選；`uran task requeue` 送回 |
| `request_forward` | `request_forward {port, reason}`：申請把 Agent 所屬 Environment 容器內的 port 永久轉送到主機的 `127.0.0.1:<port>` |
| | port 為 1024..=65535，WebUI 的 `web.port` 拒絕 |
| | 已由這個 Environment 轉送時回 `forwarded` |
| | 別的 Environment 已轉送時拒絕 |
| | 否則建立核准 `forward`，摘要標明永久與「在你的瀏覽器執行、不受 egress 白名單限制」 |
| | 核准就寫進 Environment 的 [`forwards`](configuration.md#environments名稱) |
| | daemon 30 秒內開始轉送 |
| `request_approval` | `request_approval {question, task_id}`：請你決定一件事 (同意或不同意) |
| | `question`：1..=1000 字元，可多行 |
| | `task_id`：選用，必須是自己 claim 中的任務；省略時綁定自己 claim 中的第一個任務，沒有則為 0 |
| | 建立核准 `ask`，摘要為 `<agent> asks: <question>` |
| | 同一個問題在等待中時回傳同一個 id；已回答的再問一次是新的提問 |
| | 每個 agent 最多 3 個等待中的 `ask`，超過時拒絕 |
| | 核准不執行任何操作；agent 以 `approval_status` 查結果：`approved` 同意、`denied` 不同意、`expired` 24 小時內沒有回覆 |
| | 已核准的不過期 |
| `request_package` | `request_package {ecosystem, name, reason}`：申請 Environment 白名單外的套件 |
| | 一次一個，不可含 `*` |
| | Environment 的 `package_requests = deny` 時拒絕 |
| | 已在白名單時回 `allowed` |
| | 否則建立核准 `package` |
| | 核准就加入白名單 ([規則](configuration.md#environments名稱)) |

`push` 的分支：

| 分支 | 規則 |
|---|---|
| bot 的分支 | `gitlab.branch_prefix` (預設 `uran/`) 或 `gitlab.extra_branch_prefixes` 任一個開頭 |
| | 不是預設分支 |
| | 已存在的分支沒有保護：GitLab 分支的 `protected` |
| | 新分支由 GitLab 依權限判斷 |
| | 已有的開啟中 MR 由 bot 建立 |
| 別人開的 MR 的來源分支 | 不受 `branch_prefix` 限制 |
| | 只限同一個專案的分支，fork 的 MR 拒絕 |
| | 不是預設分支、沒有保護 |
| | 只能 fast-forward，不可 force push |
| | **每次 push 都要核准** `push ci`，核准綁定 commit |
| | 摘要 `OTHER'S MR: pushes to the source branch of !<iid> opened by @<作者>` |
| force push | 不是 fast-forward 的 push 依 [`gitlab.force_push`](configuration.md#gitlab-connector-oberon)：`deny`、`ask` 或 `allow` |
| | `ask` 的核准摘要為 `FORCE PUSH: replaces <commit> …` |

### 核准

`uran approval` 核准 agent 的高風險操作。核准 `package`、`transfer`、`forward` 時直接套用：加入白名單、轉移任務、寫進轉送設定。其他由 agent 帶 `approval_id` 重試時使用。

| 動作 | 來源 |
|---|---|
| `push ci` | `push`：改 CI 設定、空專案的第一次 push |
| | `push`：超過一般上限、force push、別人 MR 的來源分支 |
| `review approve`、`review unapprove` | `review` |
| `related mrs` | `request_related_mrs` |
| `review large MR`、`continue agent chain` | oberon 的任務：大 MR、任務鏈超過 3 層 |
| | 拒絕時標 `agent::declined` |
| `claim` | `claim_task`：不是指定給自己、也不符合自己的 Auto 規則 |
| `transfer` | `transfer_task`：對方沒有執行中的 session 且規則不符 |
| `read mr` | `read_mr`：範圍外的 MR |
| `package` | `request_package` |
| `forward` | `request_forward` |
| `ask` | `request_approval`：核准只代表同意，不執行任何操作 |
| `comment` | `comment_on` (`gitlab.comment_any = ask`)：綁定 agent、專案、iid 與清洗後的內容；摘要是整則留言 (清洗後最多 1500 字元，超過的拒絕) |
| `auto untrusted` | [Auto](#uran-auto) 交給 Agent 不受信任的 MR、Issue 之前 |

| 項目 | 說明 |
|---|---|
| 流程 | agent 第一次呼叫得到 `pending_approval: <id>` → 你執行 `uran approval approve <id>` → agent 帶 `approval_id` 再呼叫 |
| 綁定 | 核准綁定請求內容，push 綁定當時的 commit |
| | 內容不同、別的 agent、超過 24 小時都不適用 |
| | 只能用一次 (`ask` 除外：只供 `approval_status` 查詢，核准後不過期) |
| | 相關 MR 的核准在每個 MR 都成功後才算用掉，之前可重試失敗的 MR |
| `list` | 附到期時間 |
| | CI push 的摘要先列 CI 設定本身 |
| | 路徑加引號跳脫，未列出的以 `… and N more` 標示 |

## `uran auto`

```
uran auto rule add reviewer --kind mr --group team      # 規則：reviewer 處理 team 底下的 MR
uran auto rule limits reviewer --concurrency 2 --task-minutes 30
uran auto order reviewer main                           # 同一個任務符合多個 Agent 時的順序
uran auto start reviewer --yes                          # 期間為 auto.duration_minutes
uran auto start reviewer --minutes 120 --yes
uran auto status                                        # 開啟中的 Agent、執行中的任務
uran logs auto -f                                       # agent 的輸出
uran auto stop reviewer                                 # 或 --all；執行中的 session 一併停止
```

| 項目 | 說明 |
|---|---|
| 開關 | 每個 Agent 各自開啟，需 `--yes` |
| | 期間 1..=1440 分鐘 |
| | 已開啟時以新的期間取代 |
| | Agent 必須已設定 |
| | 沒有規則時只處理指定給它的任務 |
| | 開關寫入主機稽核：`key: auto`，`start`、`stop` |
| 挑哪些任務 | 依 id 先後挑 `queued`、未保留的 GitLab MR、Issue 與 `uran task add` 的任務 |
| | `repo` 任務不挑 |
| | 保留的：大 MR、任務鏈、MR 指定等待確認的 |
| | GitLab 任務需要 oberon 連線中 |
| 交給誰 | `--agent` 指定的 Agent |
| | 或依分派順序 `auto.order`，第一個規則符合的 Agent |
| | 沒列出的依名稱 |
| | 它的 Auto 沒開或忙碌時等它，不交給下一個 |
| | 忙碌：執行中的 Auto 與互動 session 數達到 `auto.concurrency` |
| 不受信任的任務 | `untrusted` 的 MR、Issue 先建立核准 `auto untrusted` |
| | 核准綁定任務的標題、內文、GitLab 對應與 MR 的 HEAD |
| | 同一個內容只建立一次 |
| | 核准後才交給 Agent，有新的 commit 時重新核准 |
| 怎麼執行 | core daemon 以 Agent 的名義 claim，資料夾 `/workspace/<名稱>` |
| | 在它的 Environment 的容器內以新的 session 執行 `timeout <task_minutes 分鐘 + 30 秒> claude --settings <Agent 的 Tool 權限> -p <提示>` |
| | 容器沒在執行時先啟動 |
| | 提示以 `[uran-auto-run <session> <agent> task <id>]` 開頭 |
| | 只含 session、Agent、任務 id、類型與分鐘數，不含 GitLab 上的文字 |
| | agent 照常以 `checkout` 讀 `CONTEXT.md` |
| 紀錄 | 每次執行寫進 `auto_runs`：Agent、任務、session、開始與結束時間、結果 |
| | 寫不進去時不啟動，任務標為 failed |
| 結束 | 期間到了不再啟動新任務，執行中的跑完，最多 `task_minutes` |
| | `uran auto stop` 在 10 秒內停止 |
| | agent 沒有 `complete_task` 就結束時，任務標為 failed，GitLab 任務標 `agent::needs-human` |
| | 含逾時、停止、daemon 重啟 |
| 核准 | 照常等你核准 |
| | agent 不等待，在回覆中說明後結束 |
| | 任務結束後核准不再適用，需要時重新觸發 |
| 權限 | Agent 的 Tool 權限 |
| | 使用者層級 `settings.json` 的 `permissions.defaultMode`，預設 `auto` |
| | `ask` 規則一律拒絕 |
| `status` | 每個開啟中的 Agent 的到期時間與執行中的任務數 |
| | 關閉後仍在收尾的任務 |
| `rule` | `list [agent]`、`add <agent> --kind mr\|issue\|task (可重複) [--project …] [--group …]`、`remove <agent> <n>`、`limits <agent> [--concurrency 1..4] [--task-minutes 1..120]` |
| | `<n>` 從 1 起 |
| | 規則見 [configuration.md](configuration.md#agents名稱) |
| | Agent 必須已設定 |
| `order` | 依新的順序列出 Agent，每個都必須已設定、不重複 |
| | 印出實際的分派順序 |
| 其他 | 系統沒啟動時自動 `uran start` |
| | Auto 的 session 執行中時 `uran stop`、`uran down` 拒絕，先 `uran auto stop` |

WebUI 的 [Auto 頁](web.md#畫面)另有等待中的任務與原因、執行紀錄與開關紀錄。

## `uran env`

```
uran env add frontend                                  # 新的 Environment (網域與套件繼承全域)
uran env set frontend domains_mode append
uran env set frontend domains "registry.example.com" --yes
uran env set frontend npm "react,vite" --yes
uran env set frontend lifecycle always
uran env set frontend forwards 5173 --yes             # 永久轉送到主機的 127.0.0.1:5173
uran env assign web frontend --yes                     # Agent web 移到 frontend (下一個 session 生效)
uran env list
uran env rename frontend web-ui                       # 改名 (容器沒在執行時)
uran env remove frontend
```

| 指令 | 行為 |
|---|---|
| `list` | 每個 Environment：網域與套件的模式與實際數量、`package_requests`、生命週期、所屬的 Agent |
| `add <名稱>` | 名稱規則同 Agent |
| | `default` 保留 |
| | `edit` 不可用：容器名稱會與編輯容器相撞 |
| | 分配固定 IP 的 slot |
| | 建立空的 `~/.uran/environments/<名稱>/CLAUDE.md` |
| | 容器在第一次使用時建立 |
| `set <名稱> <欄位> <值> [--yes]` | 實際的網域或套件變多、或多了轉送的 port 時需 `--yes` |
| `assign <agent> <Environment> [--yes]` | 改 Agent 的 `environment`，下一個 session 生效 |
| | 沒有設定的 Agent 以預設值加入 |
| | 新的 Environment 的網域或套件比原本的多時為放寬，需 `--yes`，稽核記 `loosening` |
| `remove <名稱>` | `default` 不能刪除 |
| | 還有 Agent 屬於它、或有執行中的 session 時拒絕 |
| | 移除它的容器 |
| | 確認不了容器是否存在時拒絕：留下的容器會在固定 IP 重用時套用新 Environment 的白名單 |
| `rename <名稱> <新名稱>` | `default` 不能改名，新名稱不可為 `default` 或已存在的名稱，規則同 `add` |
| | 容器在執行、有 session、正在「讓 Agent 修改」或有未檢視的修改、有待核准的套件或轉送請求時拒絕 |
| | 確認不了容器狀態時拒絕 (fail closed) |
| | 移除停止的容器 (容器名稱含 Environment 名稱)，下次使用時以新名稱建立，`/tmp` 與背景程序不保留 |
| | 搬移 `~/.uran/environments/<名稱>/` (CLAUDE.md、settings.json) |
| | 使用它的 Agent、永久轉送跟著改；暫時轉送在 CLI 改名時停止 (WebUI 改名時跟著改) |
| | 稽核 `environments` `rename`，`value` 為舊名、`to` 為新名 |
| `claude <名稱> show` | 各層 CLAUDE.md、settings.json 的[位置](configuration.md#claude-設定的層級)與「讓 Agent 修改」的階段 |
| `claude <名稱> edit [--minutes N] --yes` | [讓 Agent 修改](configuration.md#讓-agent-修改-environment-的-claude-設定) Environment 的 Claude 設定 N 分鐘 |
| | N 為 1..=480，預設 30 |
| | 等這個 Environment 沒有 session 才生效 |
| `claude <名稱> stop` | 結束 |
| | 還沒生效的直接取消 |
| | 生效中的等沒有 session 才收回 |
| `claude <名稱> review [--apply\|--discard]` | 顯示 Agent 修改後的 Environment 層與無法套用的變更。Environment 層會清除控制字元 |
| | `--apply` 寫回正本、`--discard` 捨棄 |
| 套用 | 寫入 `settings.toml` 與主機稽核 `settings_changed` |
| | 重寫 `build/` 並重建執行中的 egress、portia |

`set` 的欄位：

| 欄位 | 值 |
|---|---|
| `domains_mode`、`packages_mode` | `inherit`、`append`、`ignore` |
| `domains`、`npm`、`nuget`、`pypi` | 以空白或 `,` 分隔，整個取代 |
| `package_requests` | `approve`、`deny` |
| `lifecycle` | `idle`、`always` |
| `idle_minutes` | 5..=1440 |
| `forwards` | 永久轉送的 port，以空白或 `,` 分隔，整個取代 |

欄位與 egress、portia 的對應見 [configuration.md](configuration.md#environments名稱)。

## `uran web`

畫面、權限與安全設計見 [web.md](web.md)。

| 指令 | 行為 |
|---|---|
| `passwd` | 設定 `web.user` 的密碼 |
| | 從終端機不回顯讀兩次 |
| | 非 TTY、兩次不同時拒絕 |
| | 規則見 [web.md](web.md#資料驗證) |
| | 以 argon2id 存成 `secrets/web-password` |
| | 寫入主機稽核，不含密碼 |
| | 下次 `uran start` 套用 |
| `trust` | 本機 CA 不存在時先產生 |
| | 印出 CA 憑證的位置與加入 macOS 鑰匙圈的 `security` 指令 |
| | uran 不自己修改鑰匙圈 |
| | 已設定自備憑證時只說明不使用本機 CA |
| | `web.hostname` 不是 `localhost`、`*.localhost` 時只說明不使用本機 CA，不產生 CA |
| `cert <cert.pem> <key.pem>` | 使用自備的憑證 (可含中繼憑證) 與未加密的私鑰，SAN 要涵蓋 [`web.hostname`](configuration.md#web) |
| | 來源必須是一般檔案 (可經 symlink，例如 certbot 的 `live/`)，各 64 KiB 以內 |
| | 憑證檔含私鑰、私鑰加密、不是 PEM 時拒絕 |
| | 複製到 `~/.uran/tls/web-custom.crt`、`web-custom.key` (0600)，下次 `uran start` 生效 |
| | SAN 與私鑰配對由 titania 在 init 時檢查，不符時 WebUI 不啟動，原因在 `uran logs daemon` |
| | 稽核 `settings_changed`：`key: web.cert`、`op: set`、`cert_sha256` |
| `cert --remove` | 刪除自備憑證，改回本機 CA 簽發的憑證；稽核 `op: remove` |
| | `web.hostname` 是 `localhost` 時建議改用 `uran.localhost` |
| | `web.hostname` 不是 `localhost`、`*.localhost` 時提醒 WebUI 不會啟動 |
| `open` | 確認 `127.0.0.1:<web.port>` 有在監聽後，以預設瀏覽器開啟 `https://<web.hostname>:<web.port>/` |
| | macOS 用 `open`，其他用 `xdg-open` |
| | WebUI 沒有啟用、daemon 沒有監聽時說明原因並結束，exit 2 |

## `uran network`、`uran package`

```
uran network allow example.com
uran network allow .example.com --yes      # 含所有子網域
uran network allow github.com              # agent 要用 GitHub 時 (另需 uran secret set github)
uran package allow npm @types/* --yes      # 含 * 需 --yes
```

| 項目 | 行為 |
|---|---|
| 預設 | 只有 `api.anthropic.com` 與 `platform.claude.com` |
| | `platform.claude.com`：claude.ai 帳號 `/login` 的 OAuth token 交換、更新與撤銷 |
| | 其他網域都要自行加入，含 GitHub |
| 內建預設值 | 從未執行 `uran network allow` 或 `remove` 時，`settings.toml` 沒有 `network`，用內建預設值 |
| | 執行過之後以 `settings.toml` 為準 |
| | Environment 的 agent 容器另外一律允許 `api.anthropic.com` 與 `platform.claude.com` |
| | 編輯容器只用這份清單：之後新增的預設網域不自動加入 |
| 拒絕的網域 | IP、頂級網域 |
| | 公共後綴，例如 `com.tw` |
| | 萬用 DNS，例如 `nip.io` |
| | 指向主機或區域網路的名稱，例如 `host.docker.internal` |
| | 這類名稱的頂級網域：`internal`、`localhost`、`local`、`arpa`、`lan`、`home`、`corp` |
| | WebUI 用同一套規則 |
| 套用 | 立即重建執行中的 egress 或 portia |
| | egress 另確認容器內的白名單已更新 |
| 舊項目 | 白名單有現在的規則不允許的項目時，`uran start` 逐項印出警告與原因 |
| | 例如舊版加入的 `host.docker.internal` |
| | 提示 `uran network remove <網域>` |
| | 移除前仍然生效 |

### 學習模式

相依樹太大、逐一允許不實際時使用。

```
uran package learn start --yes             # 預設 15 分鐘 (--minutes 1..60)
uran agent                                 # 讓 agent 安裝套件
uran package learn stop                    # 提早結束並審查；到期則用 review
```

| 步驟 | 說明 |
|---|---|
| start | 需 `--yes` |
| | Portia 對不在白名單的套件只記錄不阻擋，稽核 reason `learn-mode` |
| | 待審查時不能再 start |
| | 其他指令會提示學習中或待審查 |
| 結束 | 到期由 Portia 自行恢復阻擋，不依賴 uran |
| | `stop` 提早結束 |
| | 容器或 macOS 的 VM 時鐘落後時，主機時鐘到期後的下一個 uran 指令會重建 Portia，移除學習設定 |
| review | 確認 Portia 已恢復阻擋 |
| | 列出期間下載、不在白名單的套件 |
| | 略過已在白名單的、含 `*` 等不合法名稱 |
| | 確認後加入白名單，拒絕則全部捨棄 |
| | 以主機時區開始當天的稽核為準 |
| | 可能含同一天稍早的下載 |

期間 agent 可下載任何套件，含惡意套件。只在信任當下工作時使用。

### 私有套件 registry

Portia 依序查詢各上游，以第一個有該套件的為準。只限 npm 與 NuGet。設定欄位見 [configuration.md](configuration.md#私有套件-registry)，Portia 的行為見 [moons/portia/docs/configuration.md](../moons/portia/docs/configuration.md#npmupstreamsnugetupstreams)。

```
uran package upstream add npm nexus https://nexus.example.internal/repository/npm-group/ --auth bearer --yes   # 接著從 stdin 讀 token
uran package upstream add nuget feed https://nexus.example.internal/repository/nuget-group/index.json --auth basic --yes   # 帳號:密碼
uran package upstream list                 # 生態系、順序、名稱、網址
uran package upstream order npm nexus public
uran package upstream remove npm nexus --yes
uran secret set registry-nexus             # 更換憑證
```

| 指令 | 行為 |
|---|---|
| `list` | 每行 `<生態系> <順序> <名稱> <網址>` |
| | 另標示 `auth=<方式> secret=<秘密名稱>`、`ca`、`http` |
| | 沒有設定時為 `public … (default)` |
| `add` | 一律需 `--yes` |
| | 新的上游排在最前面 |
| | 清單原本是空的時候，公有 registry `public` 補在它後面 |
| | `--auth` 不是 `none` 時從 stdin 讀憑證，終端機不回顯 |
| | 憑證存成秘密 `registry-<名稱>` |
| `add` 的選項 | `--auth none\|basic\|bearer\|apikey`，預設 `none` |
| | `basic` 的值為 `帳號:密碼` |
| | `apikey` 為 `X-NuGet-ApiKey`，只限 nuget |
| | `--ca <PEM 檔>`：私有 CA，內容存進 `settings.toml`，這個上游只信任它 |
| | `--allow-http`：接受 `http://`，憑證以明文傳送 |
| `remove` | `public` 為公有 registry |
| | 移除私有 registry 後，公有 registry 仍在清單或清單變空時需 `--yes` |
| | 它的套件名稱改由公有 registry 解析 |
| | 憑證一併刪除 |
| | 只剩 `public` 時清單清空，等同預設 |
| `order` | 依新的順序列出該生態系所有名稱 |
| | `public` 排到任何私有 registry 之前時需 `--yes` |
| 名稱 | 小寫英數字與 `-`，最長 32 字元 |
| | npm 與 nuget 之間也不重複 |
| | `public` 保留 |
| 網址 | 只接受 `https://<小寫主機或 IPv4>[:port]/<路徑>` |
| | `http` 需 `--allow-http` |
| | 不含帳密、query、fragment、編碼字元、`.` 與 `..` |
| | npm 補上結尾的 `/` |
| | nuget 要是 service index，結尾 `.json` |
| | 拒絕主機本身：`localhost`、`127.*`、`0.*`、`host.docker.internal` 等 |
| | 拒絕 `169.254.*`、雲端 metadata 位址與 uran 的服務名稱，如 `portia`、`egress`、`db` |
| | 只檢查網址字面：以 DNS 名稱設定時，名稱解析到本機或 metadata 位址不會被擋 |
| | IPv4 只接受點分十進位，數字、十六進位、八進位等其他寫法拒絕 |
| 套用 | 立即重建執行中的 portia |
| | agent 的 egress 白名單不變 |
| 缺少憑證 | `uran start`、`uran agent` 拒絕執行，並提示 `uran secret set registry-<名稱>` |

順序的風險見 [architecture.md](architecture.md#已知風險)。

## `uran secret`

```
uran secret set anthropic-api-key          # 從 stdin 讀入 (終端機不回顯)
uran secret set github
uran secret list
```

| 名稱 | 用途 |
|---|---|
| `anthropic-api-key`、`claude-oauth-token` | agent 的認證，也可在容器內 `/login` |
| `github` | agent 的 GitHub fine-grained PAT，只對 `https://github.com` 提供 |
| | `github.com` 需另加入白名單 |
| `gitlab-bot-token` | GitLab bot 的 token：只交給 oberon，agent 拿不到 |
| `db-password`、`db-agent-password` | 自動產生 |
| `registry-<名稱>` | [私有套件 registry](#私有套件-registry) 的憑證：只交給 portia，agent 拿不到 |
| | 只接受已設定且需要憑證的上游 |
| | `set` 後重建執行中的 portia |
| | 上游還在時 `unset` 拒絕 |
| `web-password` | WebUI 的密碼雜湊 |
| | 只能以 `uran web passwd` 設定，`uran secret set web-password` 拒絕 |
| | `unset` 後的行為見 [web.md](web.md#前置條件) |

值不能讀出，不接受放在參數。有設定卻因權限、格式不對而讀不到的秘密，會讓 GitLab 的留言、push 與開 MR 一律被拒，直到修好為止。

## `uran config`

```
uran config get                                        # 所有設定的實際值
uran config set agent.memory 16g
uran config set gitlab.trusted_users alice,bob --yes   # 清單以 `,` 分隔 (agent.apt_packages 也可用空白)
uran config unset agent.memory                         # 恢復預設值
```

| 項目 | 行為 |
|---|---|
| 設定鍵與預設 | 見 [configuration.md](configuration.md) |
| `--yes` | 放寬安全設定時需要，各鍵的條件見 configuration.md |
| | 少了時拒絕並說明 |

## `uran confirm`

WebUI 對 `workspace`、`gitlab.url` 的變更只存成[提案](web.md#設定)，在這裡確認後才套用。

```
$ uran confirm
gitlab.url (proposed 2026-12-03 10:02 (5 min ago) via WebUI by uran)
  https://gitlab.example.com → https://gitlab.corp.example
  host: gitlab.corp.example
  applying stops oberon and deletes gitlab-bot-token; set the token again afterwards
apply? [yes/no/skip]: yes
```

| 項目 | 行為 |
|---|---|
| 終端機 | stdin 與 stdout 都要是終端機，否則拒絕，exit 2 |
| | 沒有 `--yes` |
| 回答 | `yes` 套用 |
| | `no` 拒絕並刪除提案 |
| | 其他或空白：略過，提案保留 |
| 摘要 | 由 core 產生，經清洗：控制、bidi、零寬字元換成 `?` |
| | `gitlab.url` 只接受 ASCII 小寫的 host 並顯示 |
| | `workspace` 顯示展開後的絕對路徑 |
| | 恢復預設時為 `~/uran-workspace` 的實際位置 |
| 作廢 | 超過 1 小時或 `settings.toml` 在提出後改變的提案：顯示後刪除，不能套用 |
| | 每筆都重新比對，所以套用一筆後其餘的提案作廢，要從 WebUI 重新提出 |
| 套用 | 取全域鎖、重讀設定、再確認提案仍有效、先刪除提案、再重新驗證 |
| | 只能用一次 |
| | 重讀時有等待確認的遷移就拒絕 |
| | `workspace` 同 `uran config set workspace`：有 session 時拒絕、重跑 workspace 檢查、停止 core daemon |
| | `gitlab.url` 刪除 `gitlab-bot-token`、停止 oberon 與 core daemon |
| | 驗證失敗時設定不變，提案已刪除，繼續處理下一筆 |
| | 新值與目前值相同時不存檔、不刪 token，顯示 `unchanged` |
| 稽核 | `settings_changed`，含提案 id |
| | `op: confirm`：`old`、`new` 為 JSON 值 |
| | `op`：`reject`、`unchanged`、`expire` |
| | `op: void`：設定已改變 |
| | `op: invalid`：摘要驗證失敗 |

## `uran claude`

把 skill、rule、command、agent、output style、hook、plugin 加入所有 agent 共用的 `~/.uran/claude/`。

```
uran claude add ~/my-skills/review                                         # 本機路徑
uran claude add https://github.com/anthropics/skills/tree/main/skills/pdf  # 網址 (分支解析成 commit SHA)
uran claude add github:anthropics/skills@<40 位 commit SHA>/skills/pdf     # 固定的 commit
uran claude add github:<owner>/<repo>:v1.2.0/plugins/review-kit            # 分支或 tag
uran claude add github:<owner>/<repo>@<commit SHA>/rules/style.md --as rule
uran claude add gitlab:<group>/<project>:main/skills/review                # 範圍內的 GitLab 專案
uran claude add review-kit@acme                                            # 已登錄的 marketplace 的 plugin
uran claude update plugins/review-kit                                      # 分支、tag、marketplace 加入的：重新解析
uran claude list
uran claude remove plugins/review-kit
uran claude marketplace add https://github.com/<owner>/<repo> [--name acme]
uran claude marketplace browse acme                                        # plugin、版本與狀態
uran claude marketplace list
uran claude marketplace remove acme
```

| 項目 | 行為 |
|---|---|
| 種類 | 有 `.claude-plugin/plugin.json` 的資料夾自動判斷為 plugin，有 `SKILL.md` 的為 skill |
| | 其他以 `--as skill\|rule\|command\|agent\|output-style\|hook\|plugin` 指定，單一檔案必填 |
| | 只有 `.claude-plugin/marketplace.json` 的 marketplace 拒絕，提示改加其中一個 plugin 的資料夾 |
| 名稱 | `--name`，省略時為來源的最後一段 (GitHub 沒有路徑時為 repo 名稱) |
| | 英數與 `._-`，1 到 64 字元，不以 `.`、`-` 開頭 |
| 來源：本機路徑 | agent workspace 內的來源拒絕：agent 可在檢查與複製之間把它換成 symlink |
| 來源：網址 | `https://github.com/<owner>/<repo>[/tree\|blob/<分支、tag 或 SHA>[/<路徑>]]` 或 `gitlab.url` 的 host 上同樣格式 (含 `/-/tree`、`/-/blob`) 的網址，轉成下面的 `github:`、`gitlab:` |
| | 只接受 `https`、沒有帳密、host 完全相同 (`github.com`、`www.github.com` 或 `gitlab.url` 的 host 與路徑前綴)；路徑每段只能有英數與 `._-`，不接受 `%` 編碼、`.`、`..`；查詢字串與 `#` 之後忽略 |
| 來源：分支與 tag | `github:<owner>/<repo>:<分支或 tag>[/<路徑>]` (`gitlab:` 相同；空白或 `HEAD` 為預設分支)：預覽前先解析成 commit SHA，確認與記錄的是解析出的 SHA |
| | 分支名稱可含 `/`：由長到短比對，分支優先於 tag；annotated tag 取它指向的 commit；第一段是 40 位小寫 SHA 時直接使用 |
| | GitHub 由 oberon-github 以 `git ls-remote` 解析；GitLab 由 oberon 的 `resolve_ref` (`GET /repository/commits/:ref`) |
| 來源：marketplace | `<plugin>@<marketplace>`：讀已登錄 marketplace 的 `marketplace.json`，依 plugin 的 `source` 轉成來源，種類固定為 plugin、名稱預設為 plugin 名稱 |
| | 支援的 `source`：同 repo 的相對路徑 (`pluginRoot`)、`github` (`repo`、`ref`、`sha`、`path`)、`url` 與 `git-subdir` (網址的規則同上)；`npm` 等其他種類與不安全的路徑標為不支援 |
| 來源：`github:` | `<owner>/<repo>@<commit SHA>[/<路徑>]`：`@` 後只接受完整的 40 位小寫 commit SHA；分支或 tag 用 `:<ref>` (見上方的分支、tag) |
| | SHA 只固定內容、不保證出處 (GitHub 也提供只在 fork 裡的 commit)，加入前會提示 |
| | 需要 `uran start` 過 (image 與稽核服務) |
| | 以一次性容器 [oberon-github](architecture.md#github-connector-oberon-github) 取得：不放 token，只經 egress-github 連 `github.com` |
| | 輸出到 `~/.uran/github/<隨機>/`，讀完即刪除；egress-github 用完即移除 |
| | symlink、submodule、不安全的路徑、大小寫衝突、超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、16 層時整個拒絕 |
| | 稽核 `claude_github_fetch`：`source`、`ok` |
| 來源：`gitlab:` | `<專案 id 或 group/project>@<commit SHA>[/<路徑>]`：`@` 後同樣只接受完整的 40 位小寫 commit SHA；分支或 tag 用 `:<ref>` |
| | 需要 `gitlab.enabled`、`gitlab.allow.clone` 與執行中的 core daemon；專案要在範圍內 (`gitlab.projects`、`groups`，扣除排除的專案與群組) |
| | CLI 經 `~/.uran/gitlab-fetch/` 的佇列交給 daemon，由 oberon 以 bot token 依 commit SHA 讀取，agent 拿不到 token |
| | 輸出到 `~/.uran/gitlab/<隨機>/` (WebUI) 或佇列內 (CLI)，讀完即刪除 |
| | symlink、submodule、不安全的路徑、超過 1024 個檔案、單檔 256 KiB 時整個拒絕 |
| | daemon 10 秒內沒有接手或 10 分鐘內沒有完成時錯誤；WebUI 也等 10 分鐘 |
| | 稽核 `claude_gitlab_fetch`：`source`、`ok` |
| 檢查 | symlink、擁有者、大小、UTF-8 與數量：每個檔案 256 KiB 以內、`~/.uran/claude/` 合計 1024 個檔案 |
| 套用 | 列出內容，確認後整個取代，同名的取代 |
| | 會在 agent 容器內執行程式的內容要完整輸入來源的 repo (`github:` 為 `owner/repo`，`gitlab:` 為 oberon 回報的專案路徑，即使以數字 ID 指定)，本機路徑為 `yes`；大小寫、空白都要相同。範圍：hook 腳本、plugin 的 `hooks/hooks.json`、`.mcp.json`、`.lsp.json`、`plugin.json` 的 `hooks`、`mcpServers`、`lspServers` (解析不了的 `plugin.json` 也算)、Markdown frontmatter 頂層的 `hooks`、`mcpServers` (沒有結尾 `---` 也算)；檔名不分大小寫 |
| | `--yes` 略過確認；非終端機時沒有 `--yes` 拒絕 |
| | 下次 `uran start` 重建 agent 容器 |
| 來源紀錄 | `github:`、`gitlab:` 加入的項目記下固定的來源 (含 commit SHA)；以分支、tag 或 marketplace 加入的另記追蹤的來源，marketplace 的再記 marketplace、plugin 與版本；在 `~/.uran/state/claude-sources.toml` (只有主機可寫，不掛進容器)；本機路徑不記，移除時刪除 |
| | `list` 在項目後顯示 `from <來源>` 與 `(uran claude update follows <追蹤的來源>)`；格式不符的紀錄 (被改過的檔案) 不顯示 |
| `update <種類>/<名稱>` | 以追蹤的來源重新解析成最新的 commit，列出內容、確認後取代 (與 `add` 相同的檢查)；解析出的項目與原本的不同時拒絕 |
| | 以固定 commit 加入的：以新的 commit SHA 再 `add` 一次同一個路徑與名稱，即取代 |
| `marketplace add <網址> [--name 名稱]` | 登錄含 `.claude-plugin/marketplace.json` 的 repo (網址、`github:`、`gitlab:`)；先取得一次確認格式，名稱預設為 `marketplace.json` 的 `name` |
| | 記在 `~/.uran/state/claude-marketplaces.toml`，最多 32 個；以分支登錄的每次瀏覽、安裝都重新解析 |
| | `marketplace.json` 最多 1 MiB、500 個 plugin；名稱不合規則的 plugin 略過 |
| `marketplace browse <名稱>` | 列出 plugin、版本、說明與狀態：未加入、已加入、有新版本 (版本不同；沒有版本時比較固定的來源)、不支援 (附原因) |
| `marketplace remove <名稱>` | 只移除登錄；已加入的 plugin 保留，但不能再以 `update` 從 marketplace 更新 |
| plugin | 存在 `~/.uran/claude/plugins/<名稱>/`，唯讀掛在 agent 容器的 `/etc/uran/plugins` |
| | session 與 Auto 啟動 claude 時以 `--plugin-dir /etc/uran/plugins/<名稱>` 載入，不經 `~/.claude/plugins`，不在容器內執行 `claude plugin install` |
| `remove <種類>/<名稱>` | 種類為 `skills`、`rules`、`commands`、`agents`、`output-styles`、`hooks`、`plugins` |

WebUI 的「設定 → Claude」可貼網址或 `github:`、`gitlab:`、`<plugin>@<marketplace>` 新增、更新 (先預覽、確認) 與移除，並登錄、瀏覽 marketplace，見 [web.md](web.md)；主機上的路徑只能用 CLI。

## `uran logs`

| 指令 | 內容 |
|---|---|
| `uran logs [-f] <服務>` | `egress`、`portia`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`agent`、`db` |
| `uran logs [-f]` | 所有要啟動的服務，含 titania |
| `uran logs daemon` | core daemon 的 log `~/.uran/state/daemon.log`，不需要容器引擎 |
| | 超過 10 MB 輪替為 `daemon.log.1`，只保留一份 |
| `uran logs auto` | Auto 的 agent 輸出 `state/auto.log` |
| | 每行前綴時間與 `[<agent> #<任務 id>]` |
| | 同樣輪替 |

- 輸出前把控制字元、bidi 與零寬字元換成 `?`，保留換行與 tab。
- 時間以主機時區的 `YYYY-MM-DD HH:MM:SS` 顯示，`--utc` 時為 UTC。
- 容器的 log 以 `--timestamps` 取得，檔案內仍存 UTC。
- daemon.log 中衛星 miranda、oberon、titania 的 stderr，每行前綴時間與 `[容器名稱]`。

## `uran db`

| 指令 | 行為 |
|---|---|
| `enable`、`disable` | 啟用、停用內建 PostgreSQL |
| `forward [主機 port]` | 把 db 轉送到主機 `127.0.0.1:<port>`，預設 port 15432 |
| | 給 TablePlus、DBeaver、psql 等工具，Ctrl-C 結束 |
| | 帳號 `agent_db_user`、資料庫 `agent_db` |
| `url [主機 port]` | 印出上面的連線網址 |
| | 含 agent 帳號的密碼，只印到終端機 |

## 安全設計

| 項目 | 做法 |
|---|---|
| 衛星與 image | 衛星原始碼內嵌在 binary，寫出時移除殘留檔案 |
| | `FROM` 與 `--from=` 必須以 digest 鎖定 |
| 參數 | claude 的參數接在 `exec <Environment 的容器> claude --settings <Tool 權限>` 之後，不經 shell |
| 資料目錄 | 擁有者為目前使用者、0700、非 symlink |
| | agent 可寫的目錄不跟隨 symlink |
| 稽核 | 設定變更寫入 `~/.uran/state/audit/`，不記錄秘密的值 ([稽核](configuration.md#稽核)) |

compose 的執行方式見 [architecture.md](architecture.md#安裝與資料)。
