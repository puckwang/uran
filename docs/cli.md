# CLI

`uran` 只在主機執行。資料目錄 `~/.uran` (`URAN_HOME` 可改)；容器引擎自動偵測：Podman 優先，但只選服務真的在執行的 (`<engine> info` 成功)，且 compose 必須是 Docker Compose (`<engine> compose version` 顯示 `Docker Compose version …`)；都不能用時說明原因。可用 `uran config set engine podman|docker` 指定，指定後不改用另一個。錯誤時 exit code 為 2。

給人看的時間一律是主機時區加相對時間 (例：`2026-12-02 11:14 (3 min ago)`)；任何指令加 `--utc` 改用 UTC。檔案 (daemon.log、稽核檔) 一律記 UTC。

| 指令 | 用途 |
|---|---|
| `uran start [--rebuild]` | 啟動整個系統：image 缺少或過期時先建置，再啟動 egress、portia、稽核、miranda 與 agent 容器 (db 依設定)，以及背景的 core daemon；`--rebuild` 見下方 |
| `uran stop` | 停止 core daemon 與所有容器，容器保留；下次 `uran start` 沿用 (停止期間設定改變時重建)。有 session 時拒絕 |
| `uran down` | 停止並移除 core daemon、所有容器與網路 (image、volume、workspace、Task List 與設定保留)；下次 `uran start` 重建。想要乾淨的狀態或遇到容器問題時使用。有 session 時拒絕 |
| `uran agent [名稱] [--shell] [-- 參數]` | 在 agent 容器內開一個 session (claude)；系統沒啟動時自動 `start` |
| `uran agent --edit-claude [--no-ask]` | 在專用的編輯容器內修改所有 agent 共用的 Claude 設定 (`~/.uran/claude/`)；結束後顯示差異，確認才套用。預設 agent 改檔與執行指令前先詢問 ([configuration.md](configuration.md#uran-agent---edit-claude)) |
| `uran forward <容器 port> [主機 port]` | 把 agent 容器內的服務 (例如 dev server) 轉送到主機的 `127.0.0.1:<主機 port>` (預設同容器 port，1024 以上)，Ctrl-C 結束 ([說明](#uran-forward)) |
| `uran auto start [--minutes N] --yes`、`stop`、`status` | 一段時間內 (預設 `auto.duration_minutes` 30 分，最長 1440) 由 core daemon 自動啟動 agent 處理 queued 的 GitLab 任務 ([說明](#uran-auto)) |
| `uran status` | 容器狀態、開著的 session 數、auto mode、agent image 的建置時間與安裝的 Claude Code 版本、`agent.apt_packages` (有設定時)、npm 冷卻期、使用者層級 Claude 設定的位置與掛載檢查結果 (`mounted read-only` 或 `WARNING: …`)、core daemon 是否執行、GitLab 輪詢狀態 (啟用時) |
| `uran task add <標題> [--body-file 檔案]\|list [--all]\|cancel <id>` | Task List：新增 (內文也可從 stdin 讀入)、列出 (含最後更新時間)、取消 |
| `uran audit [參數]` | 稽核報表 (`--since today\|week\|all\|日期`、`--section`、`--json`) |
| `uran logs [-f] [服務]` | 服務 log (`egress`、`portia`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`agent`、`db`)；`uran logs daemon` 是 core daemon 的 log (`~/.uran/state/daemon.log`，不需要容器引擎；超過 10 MB 時輪替為 `daemon.log.1`，只保留一份)，`uran logs auto` 是 auto mode 的 agent 輸出 (`auto.log`，每行前綴 `[auto-<n> task <id>]`，同樣輪替)；輸出前把控制字元、bidi 與零寬字元換成 `?` (保留換行與 tab) |
| `uran network list\|allow <網域>\|remove <網域>` | 網站白名單 |
| `uran package list\|allow <npm\|nuget\|pypi> <名稱>\|remove …` | 套件白名單 |
| `uran package learn start\|stop\|review` | 學習模式：暫時允許所有套件，結束後確認加入白名單 |
| `uran secret list\|set <名稱>\|unset <名稱>` | 秘密 |
| `uran config get [key]\|set <key> <value> [--yes]\|unset <key> [--yes]` | 其他設定 (含 workspace、GitLab connector)；`get` 顯示實際使用的值，`unset` 恢復預設值 |
| `uran config migrate [--yes]` | 顯示等待確認的設定遷移 (會放寬權限的，例如合併 GitLab 範圍)；`--yes` 套用 ([configuration.md](configuration.md#設定遷移)) |
| `uran claude add <路徑> [--as 種類] [--name 名稱] [--yes]`、`list`、`remove <種類>/<名稱>` | 把主機上的 skill (有 `SKILL.md` 的資料夾自動判斷)、rule、command、agent、output style、hook 加入所有 agent 共用的 `~/.uran/claude/`：只接受本機路徑 (不連網路)，檢查 symlink、擁有者、大小、UTF-8 與數量 (agent workspace 內的來源拒絕：agent 可在讀取途中換成 symlink，先檢查後複製到別處)，列出內容、確認才整個取代 (同名的取代)，下次 `uran start` 重建 agent 容器 |
| `uran config edit claude\|claude-settings` | 以 `$VISUAL`、`$EDITOR` (都沒設定時 `vi`) 編輯所有 agent 共用的 Claude 設定 (`~/.uran/claude/CLAUDE.md`、`settings.json`)；存檔後檢查格式，下次 `uran start` 套用 ([configuration.md](configuration.md#claude-設定的層級)) |
| `uran approval list [--all]\|approve <id>\|deny <id>` | 核准 agent 的高風險操作 (改 CI 設定的 push、approve MR、大 MR)，清單附到期時間；CI push 的摘要先列 CI 設定本身，路徑加引號跳脫，未列出的以 `… and N more` 標示 |
| `uran db enable\|disable` | 內建 PostgreSQL |
| `uran db forward [主機 port]` | 把 db 轉送到主機的 `127.0.0.1:<port>` (預設 15432)，給 TablePlus、DBeaver、psql 等工具；Ctrl-C 結束。帳號 `agent_db_user`、資料庫 `agent_db` |
| `uran db url [主機 port]` | 印出上面的連線網址 (含 agent 帳號的密碼，只印到終端機) |

## `uran start --rebuild` 與 Claude Code 版本

| 項目 | 說明 |
|---|---|
| 版本 | Claude Code 與 Playwright 為 `latest` (建置時從 npm 取得最新版；Chromium 版本隨 Playwright，舊版有已知漏洞)；rtk 與 base image 固定。實際裝到的版本寫在 image 的 `/opt/uran/claude-code-version`、`/opt/uran/playwright-version`、`/opt/uran/chromium-build`，`uran status` 顯示 |
| 舊 image | 建置成功後自動清除 uran 自己被新版取代、沒有 tag 的 image (建置時加上標籤 `io.uran.image=uran`，以 `image prune --filter label=…` 清除，不帶 `-a`)；base image、build cache 與其他 image 不動。這個版本之前留下的舊 image 沒有標籤，可手動執行 `podman image prune -f` |
| `--rebuild` | agent image 不用快取重建 (重新安裝最新的 Claude Code) 並重建 agent 容器；其他 image 照常 (缺少或過期才建置)。有 session 時拒絕；建置失敗時沿用舊 image 與容器 |
| 過舊提醒 | `uran start`、`uran agent` 時 agent image 建置超過 `agent.image_max_age_days` 天 (預設 7，`0` 不提醒) 就在 stderr 提醒，例：``agent image 已建置 8 天 (Claude Code 2.1.318)；執行 `uran start --rebuild` 取得最新版``。建置時間取自 `<engine> image inspect`，查不到時不提醒、不影響執行 |
| `uran status` | `agent image: built <時間> (<相對時間>); Claude Code <版本>`；agent 容器沒在執行時版本為 `unknown` |

## `uran agent`

```
uran agent                         # agent「main」，工作目錄 <workspace>/main/ (預設 ~/uran-workspace/main/)
uran agent reviewer                # 另一個 agent，工作目錄 <workspace>/reviewer/
uran agent reviewer -- -p "修 bug"  # `--` 之後的參數原樣交給 claude
uran agent --shell                 # bash (不讀 agent 可寫的 ~/.bashrc)
```

| 項目 | 說明 |
|---|---|
| 名稱 | 小寫英數與 `-`，英文字母開頭，最長 32 字元；預設 `main` |
| 容器 | 固定一個 `uran-agent`；每次 `uran agent` 以 `exec` 開一個新的 session，可同時開多個 |
| workspace | `workspace` 設定的目錄 (預設 `~/uran-workspace`) 掛在 `/workspace`；每一層都不可是 symlink、擁有者為目前使用者、與 `~/.uran` 互不包含；agent 的資料夾若被換成 symlink 則拒絕 |
| home | `~/.uran/agent/home` (所有 session 共用)；`~/.claude` 是獨立掛載點 (`~/.uran/agent/claude`：登入狀態、對話紀錄)，其中的 `settings.json`、`CLAUDE.md`、`rules/`、`output-styles/`、`skills/`、`commands/`、`agents/`、`hooks/` 是 `~/.uran/claude/` 的唯讀掛載 |
| 網路 | `agent-net` (internal)：只連得到 egress、portia、telemetry、miranda，db 啟用時加 db |
| MCP | 只有 `uran` server (miranda)，由 managed 設定固定；session 名稱帶入 `X-Uran-Agent` |
| 對外流量 | 關閉自動更新 (版本隨 image，`uran start --rebuild` 更新)、使用統計、錯誤回報；保留 feature flag (走 `api.anthropic.com`)，以 claude.ai 帳號 `/login` 時可用 Remote Control (`/remote-control`)。Remote Control 讓登入同一帳號的人從 claude.ai 或手機操作 session，沙箱限制不變 |
| 重建 | 服務起不來時 (例如舊的已停止容器) 自動以 `--force-recreate` 重建一次再判斷。image、內嵌設定、token、Claude 設定或其他設定改變時，下次 `start` 或 `agent` 重建容器；仍有 session 時只警告、沿用舊容器。掛載配置不符 (掛載點被換掉、主機上改了掛載點) 時也重建；仍有 session 時拒絕開新 session |

所有 agent 在同一個容器，看得到彼此的資料夾；「各自擁有資料夾」目前只是約定。撤銷 token 請同時在 GitHub 或 Anthropic Console 端撤銷。

**Podman 的 compose provider**：`podman compose` 會轉交給外部的 compose 程式；uran 只支援 Docker Compose (docker-compose)，偵測到 podman-compose 時拒絕執行 (指令與隔離設定只以 Docker Compose 驗證過)。macOS 設定方式：

```sh
brew install docker-compose
# ~/.config/containers/containers.conf (已有 [engine] 段落時，把這行加進去)
[engine]
compose_providers = ["/opt/homebrew/bin/docker-compose"]   # 以 `which docker-compose` 的路徑為準
podman compose version   # 應顯示 Docker Compose version …
```

也可以用環境變數 `PODMAN_COMPOSE_PROVIDER=docker-compose` 暫時指定。

**Podman machine**：machine 只在啟動時掛載資料目錄與 workspace；machine 執行中刪除再重建 `~/.uran` 或 workspace，machine 內看到的是已刪除的舊目錄 (錯誤如 `making volume mountpoint … no such file or directory`)，需 `podman machine stop` 再 `start`。

**主機端風險**：workspace 整個由 agent 寫入，包含 repo 的 `.git/config` 與 hooks。在主機上對其中的 repo 執行 `git` (連 `git status`、`git diff` 也會執行 `core.fsmonitor`、`core.pager`、hooks)、用 IDE 開啟或執行 `Makefile`、scripts，都可能執行 agent 寫入的指令。檢查改動請在容器內進行 (`uran agent --shell`)，或改用 push 到 GitHub 後在別處 review。

## `uran task`

```
uran task add "review MR !3" < note.md     # 內文從 stdin (上限 64 KB)
uran task list                             # 未結束的任務；--all 含已結束
uran task cancel 3
```

agent 透過 MCP (`list_tasks`、`claim_task`、`complete_task`；GitLab 任務另有 `checkout`、`fetch_discussion`、`clone`、`comment`、`review`、`issue_update`、`push`、`create_mr`、`approval_status`) 取得並完成任務，例如對 agent 說「每隔幾分鐘查一次 Task List，有任務就 claim 並處理」。tool 呼叫依 Claude Code 的權限設定詢問你 (managed settings 不預先允許)。

| 項目 | 說明 |
|---|---|
| 狀態 | `queued` → `claimed` → `done`／`failed`；使用者可取消 `queued`、`claimed` |
| claim | 一個任務只會被一個 agent claim；只有 claim 的 agent 能完成它 |
| 輸出 | `uran task list` 把控制字元、bidi、換行換成 `?`；外部來源 (GitLab) 的任務在 source 欄加上 `!` |
| daemon | 只有 agent 端的 MCP 需要 daemon；`uran task` 直接讀寫 `~/.uran/state/tasks.db` |

v0 沒有 ACL：agent 名稱 (`X-Uran-Agent`) 沒有認證，agent 可以用別的名稱 claim 或完成任務。

## `uran forward`

```sh
uran forward 3000          # http://127.0.0.1:3000 → 容器內的 3000
uran forward 5173 8080     # http://127.0.0.1:8080 → 容器內的 5173
```

| 項目 | 說明 |
|---|---|
| 運作方式 | uran 在主機監聽 `127.0.0.1` (只有本機)，每個連線以 `exec` 接到容器內的 `127.0.0.1:<port>`。容器的網路設定不變 (agent-net 仍是 internal、沒有發佈 port)；服務只聽容器的 localhost 也可以 |
| 開關 | 只有使用者在主機上執行時才轉送，Ctrl-C 即關閉；agent 無法自己開啟 |
| 上限 | 同時 64 個連線 |
| 注意 | **轉送期間 egress 白名單與稽核對這個頁面無效**：頁面由 agent 產生，在主機的瀏覽器執行 agent 寫的 JavaScript，可把 workspace 的內容送到任何網站，或從任何網站下載資料再送回容器 (繞過 Portia)；來源是 `localhost`，也可對主機上其他服務發請求。獨立的瀏覽器 profile 或無痕視窗只隔離 cookie 與儲存，擋不住這些。只在信任當下工作時使用，只開預期的頁面，用完立即 Ctrl-C |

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

| 項目 | 說明 |
|---|---|
| 範圍 | `gitlab.projects` (路徑或 id)、`gitlab.groups` (含子群組) 一組；能做的事由 `gitlab.allow.*` 開關控制 (見 [configuration.md](configuration.md#gitlab-connector-oberon)) |
| 觸發 | MR：指定 bot 為 reviewer、留言 @bot；Issue：指派給 bot、留言 @bot。或加上觸發 label (預設 MR `ai-review`、Issue `ai-task`)。觸發者 (@ 的人、加 label 的人) 要在這一類的信任名單 (`gitlab.<mr\|issue>.trusted_users`，沒設定時為 `trusted_users`) 且是 Developer 以上；bot 帳號本身也一樣，在名單內才算 (bot 觸發的任務鏈超過 3 層時需核准) |
| 對話 | 只有 trusted_users @bot 的留言是對 agent 說的話；agent 預設回在那則留言的 thread。同一個 MR／Issue 處理中又被 @ 時併入原任務 (不另開任務) |
| 自動審查 | 在 MR 範本或 GitLab 的自動化規則自動加上觸發 label，就等於範圍內的 MR 都自動審查；個別 MR 加 `skip-ai` 跳過 |
| 大 MR | 變更的檔案數超過 `gitlab.mr.max_changed_files` (預設 200) 時依 `gitlab.mr.large_mr`：`ask` (預設) 等你 `uran approval approve`、`skip` 不處理、`review` 照常 |
| 狀態 | `gitlab.state_labels` (預設開)：`agent::queued`、`awaiting-approval`、`reviewing`／`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped`，GitLab 看板上就看得到進度 |
| 建立者 | MR 或 Issue 的建立者也要在這一類的信任名單；`allow_untrusted_creators = true` 時不限，任務標為 untrusted |
| 任務 | 寫入 Task List，標題為 `GitLab MR !<iid> review: …` 或 `GitLab Issue #<iid>: …` |

| MCP tool | 說明 |
|---|---|
| `checkout` | 寫 `CONTEXT.md` 到 `/workspace/<agent>/gitlab/<group>/<project>/<mr\|issue>-<iid>/`：標題、描述 (建立者受信任時)、trusted_users @bot 的留言 (標示這次要回應的)、diff stat；MR 另把 repo 放在這個任務的 slot (`.../<project>/<n>/repo`)。agent 不持有 GitLab token |
| `fetch_discussion` | trusted_users 沒有 @bot 的留言寫入 `DISCUSSION.md` (背景)；`include_untrusted` 時另把不在 trusted_users 的人寫的內容寫入 `CONTEXT-untrusted.md`，逐則標示 |
| `clone` | `clone {project, id?}` (id 或 `group/project`，限範圍內)：把預設分支放到一個 slot，回傳權杖 (`lease`)。帶 `id` 時綁在自己 claim 的任務 (例如 Issue 要改其他專案)，否則建立一個由 agent 持有的任務 (source `agent`，只能 `push`、`create_mr`)。slot 已有 repo 時交付 `update.bundle` |
| `release_clone` | 提早歸還 slot 的權杖 (`complete_task` 會歸還全部) |
| `list_tasks` | `kind` 篩選 (`mr`、`issue`、`repo`、`user`)；`new_triggers` 表示處理中又被 @ 或再次觸發 |
| `comment` | 預設回在觸發的 thread (`new_thread` 另發一則)，或程式碼行上的留言 (`file`、`line`、`side`)；`suggestion` 區塊保留；清洗後以 bot 身分發出 (預設 internal note；觸發的 thread 是 internal 時，新的 thread 與行上留言也是 internal)；含秘密的拒絕 |
| `review` | `request_changes` (留言)；`approve`、`unapprove` 需 `gitlab.allow.approve`，且每次都要 `uran approval approve` (`gitlab.approval.approve = auto` 時不需要)；核准綁定當時的 MR commit，之後有新的 push 就要重新核准 |
| `issue_update` | 加或移除既有的 label、關閉或重新開啟 Issue |
| `mr_update` | 設定或移除 MR 的 reviewer (`add_reviewers`、`remove_reviewers`，合計 ≤ 10)：MR 任務本身，或這個任務開的 MR (`mr` 為 iid)；只能指定 MR 的信任名單內的人與 bot 自己 (指定 bot 等於請另一個 agent 審查，套用任務鏈上限)；需要 `gitlab.allow.mr_update` (預設關，開啟需 `--yes`) |
| `link_repo` | `link_repo {path, project}`：把 agent 資料夾內 (`gitlab/` 以外) 自己建立的 repo 登記到範圍內的專案，建立一個 agent 持有的任務；之後 `push`、`create_mr` 照 slot 的規則 (只推登記的路徑、推到登記的專案)。空專案的第一次 push (分支會成為預設分支)、超過 50 個 commit 或 50 MB 需要 `uran approval approve` (`approval.push_ci = auto` 也一樣)；核准後的絕對上限 5000 個 commit、500 MB。第一次 push 的分支會成為預設分支，之後不能再 push 到它：後續的修改推到新的分支，再開 MR 到預設分支。需要 `allow.push` (不需要 `allow.clone`) |
| `push` | 推這個任務持有的 clone (slot) 的分支，推到該 clone 的專案：只限 `gitlab.branch_prefix` (預設 `uran/`)、不可 force、最多 50 個 commit 與 50 MB、含秘密或 key 形狀的拒絕；改到 CI 設定 (`.gitlab-ci.yml`、`.gitlab/`、專案自訂的設定檔、被 `include` 的 YAML) 需要 `uran approval approve`，核准後只推核准時的 commit (`gitlab.approval.push_ci = auto` 時直接推剛檢查過的 commit) |
| `create_mr` | 從這個任務 push 過的分支開 MR (開在 push 的專案，預設目標為預設分支)；描述經清洗並註明由 agent 產生，Issue 任務另加 `Related to <專案>#<iid>`。agent 不能 merge |

| 核准 | 說明 |
|---|---|
| 流程 | agent 第一次呼叫得到 `pending_approval: <id>` → 你執行 `uran approval approve <id>` → agent 帶 `approval_id` 再呼叫 |
| 綁定 | 核准綁定請求內容 (push 綁定當時的 commit)；內容不同、別的 agent、超過 24 小時都不適用；只能用一次 |

| 項目 | 說明 |
|---|---|
| `--yes` | 啟用、改網址、bot 或分支前綴、加入 trusted_users、擴大範圍 (專案、群組、`mode`、`allow_*`)、改為公開留言時需要 |
| 輪詢 | `gitlab.poll_interval` 秒 (60..3600)，處理後把 To-Do 標為 done |
| 套用 | 改 `gitlab.*` 或秘密後執行 `uran start` (或 `uran agent`)：重建 oberon 與 egress-oberon，並重啟 core daemon |
| bot 帳號 | 用**獨立的使用者帳號** (例如 `uran-bot`)，加入範圍內的群組或專案 (Developer)，以它建立 token (classic：`api` scope；fine-grained：To-Do 讀寫、Code、Merge Request、Work Item、Member 讀、User 讀)。To-Do 屬於 token 的擁有者：擁有者必須等於 `gitlab.bot_username`，否則 oberon 拒絕設定 (daemon.log 會說明)；用自己的帳號時，自己對自己的 @ 或指派不會產生 To-Do |
| 狀態 | `uran status` 的 `gitlab poll:` 一行顯示最後一次輪詢的時間、成功與否 (失敗時附原因)、待處理的 To-Do 數與新任務數；超過 3 個間隔沒有回報標示 STALE |
| 沒有任務時 | `~/.uran/state/daemon.log` 列出每個被略過的 To-Do 與原因 (不在範圍、觸發者不在 trusted_users、不是 Developer、建立者不可信、早於啟用時間等)；換了 token 或權限後，之前因權限略過的 To-Do 會重新檢查 |
| CI 變數 | push 會觸發 GitLab CI。請把部署金鑰等敏感的 CI 變數設為只在受保護分支提供 (bot 的分支不是受保護分支) |

## `uran auto`

```
uran auto start --yes              # 30 分鐘 (auto.duration_minutes)
uran auto start --minutes 120 --yes
uran auto status                   # 剩餘時間、執行中的 agent、24 小時內啟動的任務數
uran logs auto -f                  # agent 的輸出
uran auto stop                     # 立即結束，執行中的 agent 一併停止
```

| 項目 | 說明 |
|---|---|
| 挑哪些任務 | queued、未保留 (大 MR、任務鏈等待確認的不挑)、可信的 GitLab MR／Issue 任務 (建立者不可信的 untrusted 任務、使用者 `uran task add` 的、clone 的 repo 任務不挑)，依 id 先後 |
| 怎麼執行 | core daemon 以 `auto-1`..`auto-<max_agents>` 的名義 claim (資料夾 `/workspace/auto-<n>`)，在 agent 容器內執行 `timeout <task_minutes> claude -p <提示>`；提示只含任務 id 與類型，不含任何 GitLab 上的文字 (agent 照常以 `checkout` 讀 `CONTEXT.md`) |
| 上限 (`[auto]`) | 同時 `max_agents` (預設 2，最多 4)、每個任務 `task_minutes` (預設 15，最多 120)、24 小時內 `daily_limit` (預設 20，最多 200)；提高需 `--yes`，每 10 秒重讀，不必重啟 |
| 結束 | 期間到了不再啟動新的任務，執行中的跑完 (最多 `task_minutes`)；`uran auto stop` 立即停止。agent 沒有 `complete_task` 就結束 (含逾時、停止、daemon 重啟) 時，任務標為 failed (GitLab 標 `agent::needs-human`) |
| 核准 | 不變：需要 `uran approval` 的操作照常等你核准；agent 不會等待，會在回覆中說明後結束 (任務結束後核准不再適用，需要時重新觸發) |
| 權限 | 依使用者層級 `settings.json` 的 `permissions.defaultMode` (預設 `auto`)；`ask` 規則在無人看管時一律拒絕 |
| 其他 | 開始時系統沒啟動就自動 `uran start`；需要 GitLab 已啟用；`uran agent auto-…` 的名稱保留給 auto mode；auto mode 的 session 執行中時 `uran stop`、`uran down` 拒絕 (先 `uran auto stop`) |

## `uran network`、`uran package`

```
uran network allow example.com
uran network allow .example.com --yes      # 含所有子網域
uran network allow github.com              # agent 要用 GitHub 時 (另需 uran secret set github)
uran package allow npm @types/* --yes      # 含 * 需 --yes
```

- 預設白名單只有 Claude 的 `api.anthropic.com` 與 `platform.claude.com` (claude.ai 帳號 `/login` 的 OAuth token 交換、更新與撤銷)；其他網域 (含 GitHub) 都要自行加入。
- 從未執行 `uran network allow` 或 `remove` 時，`settings.toml` 沒有 `network`，使用內建預設值；執行過之後以 `settings.toml` 的 `network` 為準 (預設值之後新增的網域不會自動加入，需要時以 `uran network allow` 加入，例如 `platform.claude.com`)。
- 網域拒絕 IP、頂級網域、公共後綴 (`com.tw` 等)、萬用 DNS (`nip.io` 等)。
- 立即套用：重建執行中的 egress 或 portia，並確認容器內的白名單已更新。

### 學習模式

相依樹太大、逐一允許不實際時使用。

```
uran package learn start --yes             # 預設 15 分鐘 (--minutes 1..60)
uran agent                                 # 讓 agent 安裝套件
uran package learn stop                    # 提早結束並審查；到期則用 review
```

| 步驟 | 說明 |
|---|---|
| start | 需 `--yes`；Portia 對不在白名單的套件只記錄不阻擋 (稽核 reason `learn-mode`) |
| 結束 | 到期由 Portia 自行恢復阻擋 (不依賴 uran)；`stop` 提早結束。容器 (macOS 為 VM) 時鐘可能落後，主機時鐘到期後的下一個 uran 指令會重建 Portia 移除學習設定 |
| review | 確認 Portia 已恢復阻擋後，列出期間下載、不在白名單的套件 (含 `*` 等不合法名稱略過)；確認後加入白名單，拒絕則全部捨棄 |

- 期間 agent 可下載任何套件，含惡意套件；只在信任當下工作時使用。
- 審查以開始當天 (主機時區) 的稽核為準，可能含同一天稍早的下載，加入前請看清單。
- 待審查時不能再 start；其他指令會提示學習中或待審查。

## `uran secret`

```
uran secret set anthropic-api-key          # 從 stdin 讀入 (終端機不回顯)
uran secret set github
uran secret list
```

| 名稱 | 用途 |
|---|---|
| `anthropic-api-key`、`claude-oauth-token` | agent 的認證 (也可在容器內 `/login`) |
| `github` | agent 的 GitHub fine-grained PAT (只對 `https://github.com` 提供；`github.com` 需另以 `uran network allow` 加入白名單) |
| `gitlab-bot-token` | GitLab bot 的 token：只交給 oberon，agent 拿不到 |
| `db-password`、`db-agent-password` | 自動產生 |

值不能讀出；不接受放在參數。

## `uran config`

| key | 預設 |
|---|---|
| `engine` | `auto` (`podman`、`docker`) |
| `workspace` | `~/uran-workspace` (主機上的絕對路徑；改到其他位置需 `--yes`) |
| `agent.memory`、`agent.cpus` | `8g`、`4` (`agent.cpus` 超過容器引擎可用的 CPU 數時，自動調降並警告) |
| `agent.git_user_name`、`agent.git_user_email` | `Claude Agent`、`claude-agent@localhost` |
| `agent.image_max_age_days` | `7` (天，0..365；`0` 不提醒) |
| `agent.apt_packages` | 無 (agent image 額外安裝的 Ubuntu 套件，以空白或 `,` 分隔；加入套件需 `--yes`，見下方) |
| `agent.telemetry` | `false`：Claude Code 的使用統計關閉 (`DISABLE_TELEMETRY=1`)，依 feature gate 開放的功能 (例如 Advisor) 無法使用。`true` (需 `--yes`) 時 `uran agent`、`uran agent --edit-claude` 開 session 前移除這個變數，使用資料會送到 Anthropic；錯誤回報與自動更新仍關閉。下一個 session 生效，`uran status` 顯示 |
| `agent.npm_min_age_days` | `3` (天，0..365；建置 agent image 時 Claude Code、Playwright 與其相依只用發佈超過這麼多天的版本；縮短或設為 `0` (不冷卻) 需 `--yes`；改變後下次 `uran start` 重建 image) |
| `gitlab.enabled` | `false` |
| `gitlab.url` | 無 (`https://host[:port]`) |
| `gitlab.trusted_users` | 無 (以 `,` 分隔) |
| `gitlab.bot_username` | 無 |
| `gitlab.branch_prefix` | `uran/` |
| `gitlab.projects` | 無 (路徑或 id，以 `,` 分隔) |
| `gitlab.groups` | 無 (群組路徑，含子群組) |
| `gitlab.allow.review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr` | `true` (開啟需 `--yes`；`create_mr` 需要 `push`) |
| `gitlab.allow.approve`、`gitlab.allow.mr_update` | `false` |
| `gitlab.mr.label`、`gitlab.issue.label` | `ai-review`、`ai-task` (空字串關閉；改名需 `--yes`) |
| `gitlab.mr.allow_untrusted_creators`、`gitlab.issue.allow_untrusted_creators` | `false` |
| `gitlab.mr.max_changed_files` | `200` (1..=1000；提高需 `--yes`) |
| `gitlab.mr.large_mr` | `ask` (`skip`、`review`；`review` 需 `--yes`) |
| `gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` | 未設定 (用 `gitlab.trusted_users`)；名單多了人需 `--yes` |
| `gitlab.approval.push_ci`、`gitlab.approval.approve` | `ask` (`auto` 需 `--yes`) |
| `gitlab.repo_claude.keep` | `claude_md` (`claude_dir`、`mcp`；以 `,` 分隔；保留更多層需 `--yes`) |
| `gitlab.state_labels` | `true` |
| `gitlab.poll_interval` | `60` (秒，60..3600) |
| `gitlab.comment_visibility` | `internal` (`public`) |

`workspace` 改變時：

| 項目 | 行為 |
|---|---|
| 檢查 | 見 [architecture.md](architecture.md) 的 workspace；`$HOME` 以外的 symlink 不解析 (macOS 的 `/tmp`、`/var` 請用 `/private/...`)，錯誤訊息附實際路徑 |
| session | 有 session 時拒絕 |
| 套用 | 停止 core daemon；下次 `uran start` (或 `uran agent`) 以新位置重建 agent 與 oberon 容器 |
| 舊資料 | 不搬移，輸出舊位置 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 拒絕執行；`uran config unset workspace` 仍可使用 |

`agent.apt_packages` (例：`uran config set agent.apt_packages "ffmpeg imagemagick" --yes`)：

| 項目 | 行為 |
|---|---|
| 名稱 | Debian 套件名稱 `[a-z0-9][a-z0-9+.-]+`，2..64 字元，不以 `-` 結尾 (apt-get 視為移除)，最多 32 個；重複的只留一個。不接受版本 (`pkg=1.0`)、架構 (`pkg:amd64`)、選項 (`-` 開頭)、路徑、空白與 shell 字元 |
| `--yes` | 加入任何新套件都需要 (agent 可用的工具變多)；移除、清空 (`""`) 與 `unset` 不需要 |
| 套用 | 下次 `uran start` (或 `uran agent`) 重建 agent image (只重跑安裝這一步) 與 agent 容器；有 session 時沿用舊容器並警告 |
| 手動修改的錯誤值 | `uran start`、`uran agent` 在建置前拒絕執行；`uran config unset agent.apt_packages` 仍可使用 |
| 風險 | 套件的 postinst 在建置時以 root 執行；信任 Ubuntu 官方套件庫 (簽章驗證不變)。順帶裝入 `nc`、`ssh` 等網路工具時 build 失敗 |

## 安全設計

| 項目 | 做法 |
|---|---|
| 衛星 | 原始碼內嵌在 binary；寫出時移除殘留檔案；base image 必須以 digest 鎖定 |
| image | `FROM` 與 `--from=` 必須以 digest 鎖定 |
| compose | 內嵌在 binary，在 `~/.uran/build` 執行；所有變數由 CLI 設定，不讀 `.env` |
| 參數 | claude 的參數接在 `exec uran-agent claude` 之後，不經 shell |
| 資料目錄 | 擁有者為目前使用者、0700、非 symlink；agent 可寫的目錄不跟隨 symlink |
| 稽核 | 設定變更寫入 `~/.uran/state/audit/`，不記錄秘密的值；agent 的行為經 telemetry 送 Prospero (`uran.project` 欄位為 agent 名稱) |
