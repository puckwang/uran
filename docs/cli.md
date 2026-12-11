# CLI

`uran` 在主機上建置、啟動與管理整個系統。

## 共通行為

| 項目 | 行為 |
|---|---|
| 執行位置 | 只在主機 |
| 資料目錄 | `~/.uran`，`URAN_HOME` 可改 |
| 容器引擎 | 自動偵測，Podman 優先 |
| | 只選 `<engine> info` 成功、`<engine> compose version` 為 Docker Compose 的 |
| | 都不能用時說明原因 |
| | `uran config set engine podman\|docker` 指定後不改用另一個 |
| 錯誤 | exit code 2 |
| 寫設定 | 不蓋掉 WebUI 或另一個 uran 同時存的變更 |
| | 等待超過 30 秒時失敗 |
| 時間 | 顯示為主機時區加相對時間，例：`2026-12-02 11:14 (3 min ago)` |
| | 主機時區每小時重讀 (常駐的 daemon 跨過夏令時間切換後跟著改)；所有時間用現在的位移換算 |
| | 任何指令加 `--utc` 改用 UTC |
| | 檔案一律記 UTC，例如 daemon.log、稽核檔 |

### Podman

**compose provider**：只支援 Docker Compose 的 `docker-compose`，偵測到 podman-compose 時拒絕。設定方式見 [installation.md](installation.md#準備容器引擎)，或以環境變數 `PODMAN_COMPOSE_PROVIDER=docker-compose` 暫時指定。

**Podman machine**：執行中刪除再重建 `~/.uran` 或 workspace 時，會出現 `making volume mountpoint … no such file or directory`。要 `podman machine stop` 再 `start`。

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
| | 系統沒啟動時自動 `start` | |
| `uran agent <名稱> --remove` | 刪除設定 `[agents.<名稱>]`、`auto.order` | |
| | 刪除 Tool 權限 `~/.uran/agents/<名稱>/` | |
| | 保留 workspace 的資料夾，含 CLAUDE.md | |
| | 有 session、Auto 開啟、持有或被指定 queued 任務時拒絕 | |
| | 稽核 `agents` `remove` | |
| `uran agent <名稱> --model <模型>` | 設定 Agent 的 [`model`](configuration.md#agents名稱) | |
| | `default` 清除 | |
| | 沒有設定的名稱自動建立 Agent | |
| | 稽核 `agents` `set` | |
| `uran agent <名稱> --supervise <Agent,…>` | 設定 Agent 的 [`supervises`](configuration.md#agents名稱)，空字串清除 | |
| | 不符合兩層的規則時拒絕 | |
| | 可與 `--model` 一起用 | |
| `uran agent <名稱> --permission-mode <mode>` | 設定 Agent 的 [`permission_mode`](configuration.md#agents名稱)：`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`；`inherit` 清除 | |
| | 不接受 `bypassPermissions`；可與 `--model`、`--supervise` 一起；下一個 session 生效 | |
| | 稽核 `agents` `set`，改成較寬鬆的 mode 時記 `loosening` | |
| `uran agent <名稱> --rename <新名稱>` | Agent 改名：搬移 workspace 的資料夾與 Tool 權限，改寫設定 | [說明](#改名) |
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
| `uran chat list [--all]`、`show <id>`、`stop <id>` | WebUI 的對話，不能開始或送出 | [說明](#uran-chat) |
| `uran todo list [--agent 名稱] [--all]` | agent 的 todo，唯讀 | [說明](#uran-todo) |
| `uran decoy list`、`ack <Environment>` | [誘餌檔](architecture.md#誘餌檔)被碰到而鎖住的 Environment | |
| | `list`：Environment、時間、誘餌檔、事件 | |
| | `ack`：解除鎖住，下一個 session 或 Auto 再啟動 | |
| | `ack` 稽核 `decoy` `ack` | |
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
| `uran config migrate [--yes]` | 顯示會放寬權限、等待確認的設定遷移，`--yes` 套用 | [說明](configuration.md#設定遷移) |
| `uran confirm` | 逐筆確認 WebUI 提出的 `workspace`、`gitlab.url` 變更 | [說明](#uran-confirm) |
| `uran config edit claude\|claude-settings` | 編輯所有 agent 共用的 `~/.uran/claude/CLAUDE.md`、`settings.json` | [說明](configuration.md#claude-設定的層級) |
| `uran claude add <路徑>\|<網址>\|github:…\|gitlab:…\|<plugin>@<marketplace> [--as 種類] [--name 名稱] [--yes]`、`update <種類>/<名稱>`、`list`、`remove <種類>/<名稱>`、`marketplace list\|add\|remove\|browse` | 把 skill、plugin 等 Claude 設定加入 `~/.uran/claude/` | [說明](#uran-claude) |
| `uran approval list [--all]\|approve <id>\|deny <id>` | 核准 agent 的高風險操作 | [說明](#核准) |
| `uran db enable\|disable`、`forward [主機 port]`、`url [主機 port]` | 內建 PostgreSQL | [說明](#uran-db) |
| `uran web passwd\|trust\|open\|cert` | WebUI | [說明](#uran-web) |

## `uran start --rebuild` 與 Claude Code 版本

| 項目 | 說明 |
|---|---|
| 版本 | Claude Code 與 Playwright 為 `latest`，建置時從 npm 取得 |
| | Chromium 隨 Playwright |
| | base image 以 digest 固定 |
| | 實際版本見 `uran status` |
| `--rebuild` | agent image 不用快取重建，並重建 agent 容器 |
| | 其他 image 缺少或過期才建置 |
| | 有 session 時拒絕 |
| | 建置失敗時沿用舊 image 與容器 |
| 舊 image | 成功後清除 uran 自己被取代的 image |
| | base image、build cache 與其他 image 不動 |
| 過舊提醒 | agent image 建置超過 [`agent.image_max_age_days`](configuration.md#agent-容器) 天時，`uran start`、`uran agent` 在 stderr 提醒 |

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
| | 沒有設定的名稱自動建立，印出 `created agent <名稱>` |
| | 預設：Default Environment、沒有 Auto 規則 |
| session | 每次在 Agent 所屬 Environment 的容器開新的 session |
| | 可同時開多個 |
| | 容器沒在執行時先啟動，例如閒置停止 |
| Tool 權限 | claude 一律帶 Agent 的 [Tool 權限](configuration.md#claude-設定的層級)與[已加入的 plugin](#uran-claude) |
| | `--shell` 不帶 |
| workspace | 掛在 `/workspace`，見[檢查規則](architecture.md#安裝與資料) |
| | agent 的資料夾被換成 symlink 時拒絕 |
| home | `~/.uran/agent/home`，所有 session 共用 |
| 對外流量 | 關閉自動更新、使用統計、錯誤回報 |
| | 以 claude.ai 帳號 `/login` 時可用 Remote Control：`/remote-control` |
| | 只限帳號擁有者本人，不要共用 Claude 帳號；沙箱限制不變 |

網路見 [architecture.md](architecture.md#網路)，容器重建條件見 [architecture.md](architecture.md#agent-容器)。撤銷 token 時要同時在 GitHub 或 Anthropic Console 端撤銷。

**主機端風險**：workspace 內的 repo 由 agent 寫入，含 `.git/config` 與 hooks。在主機上的下列操作都可能執行 agent 寫入的指令，見[已知風險](security.md#已知風險)：

- 執行 `git`。連 `git status`、`git diff` 也會執行 `core.fsmonitor`、`core.pager`、hooks。
- 用 IDE 開啟。
- 執行 `Makefile`、scripts。

要在 `uran agent --shell` 內檢查，或 push 到 GitHub 後在別處 review。

### 改名

```
uran agent reviewer --rename review    # 只有閒置時
```

| 項目 | 行為 |
|---|---|
| 條件 | 新名稱符合名稱規則、與舊名不同、沒有被其他 Agent 使用 |
| | 沒有 session、Auto 關閉、沒有 claim 中的任務、沒有待核准，否則拒絕 |
| 搬移 | `<workspace>/<舊名>/`，含 CLAUDE.md、repo |
| | Tool 權限 `~/.uran/agents/<舊名>/` |
| | 來源是 symlink、目的地已存在時拒絕 |
| | 任一步失敗時還原 |
| 跟著改 | `[agents.<名稱>]`、`auto.order` |
| | 登記的 repo、todo |
| | 指定給它的 `queued`、`claimed` 任務 |
| 維持舊名 | 已結束的任務、Auto 執行紀錄、用量 |
| | 核准、稽核、Claude 的對話紀錄 `--resume` |
| 稽核 | `settings_changed`：`key: agents`、`op: rename` |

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
| | agent 名稱沒有認證，見[已知風險](security.md#已知風險) |
| 直接 claim 或核准 | 任務指定給這個 agent，或符合它的 [Auto 規則](configuration.md#agents名稱)：直接 claim |
| | 其他的第一次回傳 `pending_approval`，核准動作 `claim`，綁定任務與 agent |
| | 指定給別的 agent 的任務不能 claim，`list_tasks` 也不列出 |
| | 設定讀不到時一律要核准 |
| `--agent` | 指定給 Agent，要已設定 |
| | 只有它能 claim，Auto 只交給它 |
| `--mr <專案>!<iid>`、`--issue <專案>#<iid>` | 由既有的 MR 或 Issue 建立任務 |
| | 觸發關閉時用這個補建 |
| | `--agent` 省略時不指定，由 Auto 的規則挑選 |
| | 專案為 id 或 `group/project` |
| | 內文為 stdin 或 `--body-file`，例如 review 的結論 |
| | core daemon 確認範圍、開啟中與建立者信任後才放行 |
| | 建立者信任依 `allow_untrusted_creators` |
| | Issue 另要 `gitlab.allow.process_issue`，機密 Issue 拒絕 |
| | 不符或讀不到時關閉並寫明原因 |
| | 同一個 MR 已有進行中的任務時拒絕 |
| `questions`、`answer` | agent 以 `ask_human` 提問時，任務回到 `queued`，等回答後只交給它 |
| | 回答 ≤ 4000 字元，只能回答一次 |
| | 取消或結束的任務不能回答 |
| | WebUI 任務頁也可回答 |
| `requeue` | `failed`、`cancelled` 的任務回到 `queued`，同一個任務 |
| | 清除 claim 與結果，舊的結果寫進事件 |
| | `--mr`、`--issue` 任務還沒確認時重新確認範圍與信任 |
| | 同一個 MR／Issue 已有其他進行中的任務時拒絕 |
| | `repo` 任務拒絕 |
| 輸出 | `uran task list` 把控制字元、bidi、換行換成 `?` |
| | 建立者不受信任的 GitLab 任務在 source 欄加 `!` |
| | status 欄 `question`：等待回答 |
| | `approval`：等待核准或 core daemon 確認 |
| daemon | `uran task` 不需要 core daemon 執行 |

agent 以 [MCP tool](mcp-tools.md#任務) 處理任務，例如對 agent 說「每隔幾分鐘查一次 Task List，有任務就 claim 並處理」。

## `uran chat`

WebUI 的[對話](web/chats.md)。開始、送出與回答權限詢問只在 WebUI。

| 指令 | 行為 |
|---|---|
| `list` | 未結束的對話：id、Agent、任務、來源、狀態、最後活動 |
| | `--all` 含 `closed` |
| | 最多 1,000 段，超過時在 stderr 說明只列出最近有活動的 |
| `show <id>` | 對話的事件，控制字元、bidi、零寬字元換成 `?` |
| `stop <id>` | 停止執行中的回合，稽核 `chat` `stop` |
| | 由 core daemon 停止，15 秒內沒有停止時錯誤 (例如服務未執行) |
| | 沒有執行中的回合時錯誤 |

## `uran todo`

```
uran todo list                 # 所有 agent 未完成的 todo；--agent main 只看一個，--all 含 done
```

| 項目 | 說明 |
|---|---|
| todo | agent 以 [MCP tool](mcp-tools.md#todo) 管理自己的 todo |
| 唯讀 | 只列出 |
| 輸出 | agent 寫的文字把控制字元、bidi、換行換成 `?` |

## agent 之間的協作

agent 以 MCP 協調，沒有對應的 CLI，見 [MCP tool](mcp-tools.md#協作)。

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
| `remove` | 只刪登記，不刪 workspace 的檔案 |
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
| 運作方式 | 在主機監聽 `127.0.0.1`，接到 default Environment 容器內的 `127.0.0.1:<port>`，連不上時改連 `[::1]:<port>` (只聽 IPv6 loopback 的 dev server) |
| | 其他 Environment 的容器用 [WebUI 的轉送](web/screens.md) |
| | 容器網路不變：agents 仍是 internal、不發佈 port |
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

獨立的瀏覽器 profile 或無痕視窗擋不住。只在信任當下工作時使用，只開預期的頁面，用完馬上 Ctrl-C。

## GitLab (oberon)

設定與觸發見 [gitlab/README.md](gitlab/README.md)，agent 可用的 tool 見 [mcp-tools.md](mcp-tools.md)。

## 核准

`uran approval` 核准 agent 的高風險操作。核准 `package`、`transfer`、`forward` 時直接套用，其他由 agent 帶 `approval_id` 重試時使用。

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
| `comment` | `comment_on`，`gitlab.comment_any = ask` 時 |
| | 綁定 agent、專案、iid 與清洗後的內容 |
| | 摘要是整則留言，清洗後超過 1500 字元時拒絕 |
| `auto untrusted` | [Auto](#uran-auto) 交給 Agent 不受信任的 MR、Issue 之前 |
| `reply` | `propose_reply`：核准後 daemon 以 bot 身分發出，agent 不重試 |
| | CLI 核准發出原文；要先預覽、編輯請用 WebUI 的核准頁 |
| | 摘要只有第一行，整則在 WebUI 看 |

| 項目 | 說明 |
|---|---|
| 流程 | agent 第一次呼叫得到 `pending_approval: <id>` → 你執行 `uran approval approve <id>` → agent 帶 `approval_id` 再呼叫 |
| 綁定 | 核准綁定請求內容，push 綁定當時的 commit |
| | 內容不同、別的 agent 都不適用 |
| | 等待中的請求 24 小時未處理即過期；核准後 24 小時內有效，從核准時起算 |
| | 任務取消、Agent 刪除或改名時，它的核准失效 |
| | 只能用一次 |
| | `ask` 例外：只供 `approval_status` 查詢，核准後不過期 |
| | `auto untrusted` 例外：核准後不過期 (排隊等並行名額時不必再核准)；任務內容或 MR 的 HEAD 改變時要重新核准 |
| | 相關 MR 的核准在每個 MR 都成功後才用掉 |
| 直接套用 | `package`、`forward`、`transfer` 核准後由 uran 套用 |
| | 暫時失敗 (等鎖逾時、讀不到設定、稽核或存檔失敗) 時保持核准：daemon 每 30 秒重試 (有 Environment 被誘餌檔鎖住時不重試)，或再 `approve` 一次 |
| | 不能套用 (Environment 已刪除、任務已不是 agent 的) 時改為拒絕，任務事件記 `approval_failed` |
| `list` | 附到期時間 |
| | CI push 的摘要先列 CI 設定本身 |

## `uran auto`

```
uran auto rule add reviewer --kind mr --group team      # 規則：reviewer 處理 team 底下的 MR
uran auto rule limits reviewer --concurrency 2 --task-minutes 30
uran auto order reviewer main                           # 同一個任務符合多個 Agent 時的順序
uran auto start reviewer --yes                          # 期間為 auto.duration_minutes
uran auto start reviewer --minutes 120 --yes
uran auto status                                        # 開啟中的 Agent、執行中的任務
uran logs auto -f                                       # 每次執行的開始與結束；輸出用 uran chat show <id>
uran auto stop reviewer                                 # 或 --all；執行中的 session 一併停止
```

| 項目 | 說明 |
|---|---|
| 開關 | 每個 Agent 各自開啟，要 `--yes` |
| | 期間 1..=1440 分鐘 |
| | 已開啟時以新的期間取代 |
| | Agent 要已設定 |
| | 沒有規則時只處理指定給它的任務 |
| | 開關寫入主機稽核：`key: auto`，`start`、`stop` |
| 挑哪些任務 | 依 id 先後挑 `queued` 的 GitLab MR、Issue 與 `uran task add` 的任務 |
| | 等待核准或確認的、`repo` 任務不挑 |
| | GitLab 任務需要 oberon 連線中 |
| | MR、Issue 啟動前向 GitLab 確認仍開啟：已合併或關閉的取消 (原因記在結果)，不開 session、不改 label |
| | 讀不到狀態時不啟動，同一個任務 60 秒後再查 |
| 交給誰 | `--agent` 指定的 Agent |
| | 或依分派順序 `auto.order`，第一個規則符合的 Agent |
| | 沒列出的依名稱 |
| | 它的 Auto 沒開或忙碌時等它，不交給下一個 |
| | 忙碌：Auto 自己開始、執行中的任務數達到 `auto.concurrency` |
| | 使用者開的 (`uran agent`、WebUI 的對話與立即開始) 不計入，也不受限制 |
| 不受信任的任務 | `untrusted` 的 MR、Issue 先建立核准 `auto untrusted` |
| | 核准綁定任務的標題、內文、GitLab 對應與 MR 的 HEAD |
| | 同一個內容只建立一次 |
| | 核准後才交給 Agent，有新的 commit 時重新核准 |
| | 你拒絕後不再請求，直到內容或 HEAD 改變，或你把任務送回佇列 |
| | 從 GitLab 取不到 MR 的 HEAD 時不建立核准，下一輪再試 |
| 怎麼執行 | core daemon 以 Agent 的名義 claim |
| | 在它的 Environment 的容器內以新的 session 執行 `claude -p`，帶 Agent 的 Tool 權限 |
| | 提示不含 GitLab 上的文字 |
| | 每次執行留下紀錄，寫不進去時不啟動，任務標為 failed |
| 結束 | 期間到了不再啟動新任務，執行中的跑完，最多 `task_minutes` |
| | `uran auto stop` 在 10 秒內停止 |
| | 任務被取消、轉移或交給別人時，也在 10 秒內停止 |
| | agent 沒有 `complete_task` 就結束時，任務標為 failed，GitLab 任務標 `agent::needs-human` |
| | 逾時、停止都算 |
| | daemon 重啟時中斷的任務送回佇列一次 (事件記原因)，再次因重啟中斷時標為 failed；「立即開始」的不送回，標為 failed |
| 核准 | 照常等你核准 |
| | agent 不等待，在回覆中說明後結束 |
| | 任務結束後核准不再適用，需要時重新觸發 |
| 條款風險 | [Claude 訂閱的觸發者限制](architecture.md#claude-訂閱的觸發者限制)：OAuth 多人時不啟動 GitLab 任務、觸發者不在名單的取消；API key 多人時容器要有 key |
| | `uran start`、`uran status`、`uran auto start` 在停止處理 GitLab 任務時 (警告 A、D) 印到 stderr |
| | `uran status` 另印 `claude auth: subscription (oauth)\|api key (<n> can trigger GitLab tasks)` |
| 權限 | Agent 的 Tool 權限 |
| | Agent 的 [`permission_mode`](configuration.md#agents名稱)，未設定時為使用者層級 `settings.json` 的 `permissions.defaultMode`，預設 `auto` |
| | `ask` 規則一律拒絕 |
| | `permission_mode` 為 `plan` 的 Agent 不交給它；`uran auto start` 時警告 |
| `status` | 每個開啟中的 Agent 的到期時間與執行中的任務數 |
| | 關閉後仍在收尾的任務 |
| `rule` | `list [agent]`、`add <agent> --kind mr\|issue\|task (可重複) [--project …] [--group …]`、`remove <agent> <n>`、`limits <agent> [--concurrency 1..4] [--task-minutes 1..120]` |
| | `<n>` 從 1 起 |
| | 規則見 [configuration.md](configuration.md#agents名稱) |
| `order` | 依新的順序列出 Agent，不重複 |
| | 印出實際的分派順序 |
| 其他 | 系統沒啟動時自動 `uran start` |
| | Auto 的 session 執行中時 `uran stop`、`uran down` 拒絕，先 `uran auto stop` |

WebUI 的 [Auto 頁](web/screens.md)另有等待中的任務與原因、執行紀錄與開關紀錄。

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
| | 名稱留有之前的誘餌鎖時拒絕，先 `uran decoy ack <名稱>` |
| | `edit` 不可用 |
| | 建立空的 `~/.uran/environments/<名稱>/CLAUDE.md` |
| | 容器在第一次使用時建立 |
| `set <名稱> <欄位> <值> [--yes]` | 實際的網域或套件變多、或多了轉送的 port 時要 `--yes` |
| `assign <agent> <Environment> [--yes]` | 改 Agent 的 `environment`，下一個 session 生效 |
| | 沒有設定的 Agent 以預設值加入 |
| | 新的 Environment 的網域或套件比原本的多時為放寬，要 `--yes`，稽核記 `loosening` |
| `remove <名稱>` | `default` 不能刪除 |
| | 還有 Agent 屬於它、或有執行中的 session 時拒絕 |
| | 被誘餌鎖住時拒絕，先確認稽核並 `uran decoy ack <名稱>` |
| | 正在「讓 Agent 修改」或有未檢視的修改時拒絕 |
| | 有待核准的套件或轉送請求時拒絕 |
| | 移除它的容器，確認不了容器是否存在時拒絕 |
| | 刪除 `~/.uran/environments/<名稱>/`，之後同名的 Environment 不繼承 |
| | 暫時轉送：WebUI 刪除時立即停止，CLI 刪除時由 daemon 在 30 秒內停止 |
| `rename <名稱> <新名稱>` | `default` 不能改名，新名稱規則同 `add` |
| | 容器在執行或有 session 時拒絕 |
| | 被誘餌鎖住、或新名稱留有之前的誘餌鎖時拒絕，先 `uran decoy ack` |
| | 正在「讓 Agent 修改」或有未檢視的修改時拒絕 |
| | 有待核准的套件或轉送請求時拒絕 |
| | 確認不了容器狀態時拒絕 |
| | 容器下次使用時重建，`/tmp` 與背景程序不保留 |
| | 搬移 `~/.uran/environments/<名稱>/` |
| | 使用它的 Agent、永久轉送、[對話](web/chats.md)跟著改 |
| | 暫時轉送：CLI 改名時停止，WebUI 改名時跟著改 |
| | 稽核 `environments` `rename` |
| `claude <名稱> show` | 各層 CLAUDE.md、settings.json 的[位置](configuration.md#claude-設定的層級)與「讓 Agent 修改」的階段 |
| `claude <名稱> edit [--minutes N] --yes` | [讓 Agent 修改](configuration.md#讓-agent-修改-environment-的-claude-設定) Environment 的 Claude 設定 N 分鐘 |
| | N 為 1..=480，預設 30 |
| | 等這個 Environment 沒有 session 才生效 |
| `claude <名稱> stop` | 結束 |
| | 還沒生效的直接取消 |
| | 生效中的等沒有 session 才收回 |
| `claude <名稱> review [--apply\|--discard]` | 顯示 Agent 修改後的 Environment 層與無法套用的變更 |
| | Environment 層會清除控制字元 |
| | `--apply` 寫回正本、`--discard` 捨棄 |
| 套用 | 寫入主機稽核 `settings_changed` |
| | 立即套用到執行中的 egress (重新載入) 與 portia (重建)，見 [architecture.md](architecture.md#白名單的套用) |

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

畫面、權限與安全設計見 [WebUI](web/README.md)。

| 指令 | 行為 |
|---|---|
| `passwd` | 設定 `web.user` 的密碼 |
| | 從終端機不回顯讀兩次 |
| | 非 TTY、兩次不同時拒絕 |
| | 規則見 [WebUI](web/README.md#資料驗證) |
| | 以 argon2id 雜湊儲存 |
| | 寫入主機稽核，不含密碼 |
| | 下次 `uran start` 套用 |
| `trust` | 本機 CA 不存在時先產生 |
| | 印出 CA 憑證的位置與加入 macOS 鑰匙圈的 `security` 指令 |
| | uran 不自己修改鑰匙圈 |
| | 已設定自備憑證、或 `web.hostname` 不是 `localhost`、`*.localhost` 時，只說明不使用本機 CA |
| `cert <cert.pem> <key.pem>` | 使用自備的憑證與未加密的私鑰 |
| | 憑證可含中繼憑證，SAN 要涵蓋 [`web.hostname`](configuration.md#web) |
| | 來源要是一般檔案，各 64 KiB 以內 |
| | 可經 symlink，例如 certbot 的 `live/` |
| | 憑證檔含私鑰、私鑰加密、不是 PEM、已過期時拒絕 |
| | 30 天內到期或讀不出到期日時警告 |
| | 複製到 `~/.uran/tls/`，權限 0600 |
| | 下次 `uran start` 生效 |
| | SAN 不符或私鑰不配對時 WebUI 不啟動，原因在 `uran logs daemon` |
| | 稽核 `settings_changed`：`key: web.cert` |
| `cert --remove` | 刪除自備憑證，改回本機 CA 簽發的憑證 |
| | `web.hostname` 是 `localhost` 時建議改用 `uran.localhost` |
| | `web.hostname` 不是 `localhost`、`*.localhost` 時提醒 WebUI 不會啟動 |
| `open` | 確認 `127.0.0.1:<web.port>` 有在監聽後，以預設瀏覽器開啟 `https://<web.hostname>:<web.port>/` || | WebUI 沒有啟用、daemon 沒有監聽時說明原因並結束，exit 2 |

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
| | `platform.claude.com`：claude.ai 帳號 `/login` 的 OAuth |
| | 其他網域都要自行加入，含 GitHub |
| | 執行過 `allow` 或 `remove` 後，之後新增的預設網域不自動加入 |
| | Environment 的 agent 容器另外一律允許上面兩個網域 |
| 拒絕的網域 | IP、頂級網域 |
| | 公共後綴，例如 `com.tw` |
| | 萬用 DNS，例如 `nip.io` |
| | 指向主機或區域網路的名稱，例如 `host.docker.internal` |
| | 這類名稱的頂級網域：`internal`、`localhost`、`local`、`arpa`、`lan`、`home`、`corp` |
| | WebUI 用同一套規則 |
| 套用 | 網域：執行中的 egress 重新載入，不中斷其他連線；套件：重建執行中的 portia |
| | 確認不到新白名單生效就改為重建 egress，重建也失敗時回報錯誤 (白名單已存檔)，見 [architecture.md](architecture.md#白名單的套用) |
| 舊項目 | 白名單有現在的規則不允許的項目時，`uran start` 逐項警告並提示 `uran network remove <網域>` |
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
| start | 要 `--yes` |
| | Portia 對不在白名單的套件只記錄不阻擋，稽核 reason `learn-mode` |
| | 待審查時不能再 start |
| | 其他指令會提示學習中或待審查 |
| 結束 | 到期由 Portia 自行恢復阻擋，不依賴 uran |
| | `stop` 提早結束 |
| | 容器時鐘落後時，主機時鐘到期後的下一個 uran 指令也會結束 |
| review | 確認 Portia 已恢復阻擋 |
| | 列出期間下載、不在白名單的套件 |
| | 確認後加入白名單，拒絕則全部捨棄 |
| | 可能含開始當天稍早的下載 |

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
| `list` | 每行 `<生態系> <順序> <名稱> <網址>`，另標示認證、`ca`、`http` |
| `add` | 一律要 `--yes` |
| | 新的上游排在最前面 |
| | 清單原本是空的時候，公有 registry `public` 補在它後面 |
| | `--auth` 不是 `none` 時從 stdin 讀憑證，終端機不回顯 |
| | 憑證存成秘密 `registry-<名稱>` |
| `add` 的選項 | `--auth none\|basic\|bearer\|apikey`，預設 `none` |
| | `basic` 的值為 `帳號:密碼` |
| | `apikey` 為 `X-NuGet-ApiKey`，只限 nuget |
| | `--ca <PEM 檔>`：私有 CA，這個上游只信任它 |
| | `--allow-http`：接受 `http://`，憑證以明文傳送 |
| `remove` | `public` 為公有 registry |
| | 移除私有 registry 後，公有 registry 仍在清單或清單變空時要 `--yes` |
| | 它的套件名稱改由公有 registry 解析 |
| | 憑證一併刪除 |
| | 只剩 `public` 時清單清空，等同預設 |
| `order` | 依新的順序列出該生態系所有名稱 |
| | `public` 排到任何私有 registry 之前時要 `--yes` |
| 名稱 | 小寫英數字與 `-`，最長 32 字元 |
| | npm 與 nuget 之間也不重複 |
| | `public` 保留 |
| 網址 | 只接受 `https://<小寫主機或 IPv4>[:port]/<路徑>` |
| | `http` 要 `--allow-http` |
| | 不含帳密、query、fragment、編碼字元、`.` 與 `..` |
| | nuget 要是 service index，結尾 `.json` |
| | 拒絕主機本身：`localhost`、`127.*`、`0.*`、`host.docker.internal` 等 |
| | 拒絕 `169.254.*`、雲端 metadata 位址與 uran 的服務名稱，如 `portia`、`egress`、`db` |
| | 只檢查網址字面 |
| | 以 DNS 名稱設定時，名稱解析到本機或 metadata 位址不會被擋 |
| | IPv4 只接受點分十進位，數字、十六進位、八進位等其他寫法拒絕 |
| 套用 | 立即重建執行中的 portia |
| | agent 的 egress 白名單不變 |
| 缺少憑證 | `uran start`、`uran agent` 拒絕執行，並提示 `uran secret set registry-<名稱>` |

順序的風險見 [security.md](security.md#已知風險)。

## `uran secret`

```
uran secret set anthropic-api-key          # 從 stdin 讀入 (終端機不回顯)
uran secret set github
uran secret list
```

| 名稱 | 用途 |
|---|---|
| `anthropic-api-key`、`claude-oauth-token` | agent 的認證，也可在容器內 `/login` |
| | `anthropic-api-key` 有值時以 API key 執行；其他為 Claude 訂閱 (OAuth)，可觸發 GitLab 任務的人只能有一位 ([規則](architecture.md#claude-訂閱的觸發者限制)) |
| | `unset anthropic-api-key` 後會停止處理 GitLab 任務時印出警告 (仍會移除) |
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
| | `unset` 後的行為見 [WebUI](web/README.md#前置條件) |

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
| `--yes` | 放寬安全設定時要，各鍵的條件見 configuration.md |
| | 少了時拒絕並說明 |
| 條款風險 | 儲存後會停止處理 GitLab 任務 (Claude 訂閱且多人可觸發) 時，在 stderr 警告並列出名單；仍會儲存 |

## `uran confirm`

WebUI 對 `workspace`、`gitlab.url` 的變更只存成[提案](web/README.md#設定)，在這裡確認後才套用。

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
| 摘要 | 由 core 產生，控制、bidi、零寬字元換成 `?` |
| | `gitlab.url` 只接受 ASCII 小寫的 host 並顯示 |
| | `workspace` 顯示展開後的絕對路徑 |
| 作廢 | 超過 1 小時、或提出後該鍵的有效值 (套用預設值後) 改變的提案：顯示後刪除，不能套用 |
| | 其他設定的變更 (核准套件、白名單等) 不影響 |
| 套用 | 每個提案只能用一次，套用前重新驗證 |
| | 有等待確認的遷移時拒絕 |
| | `workspace` 同 `uran config set workspace`：有 session 時拒絕、重跑 workspace 檢查、停止 core daemon |
| | `gitlab.url` 刪除 `gitlab-bot-token`、停止 oberon 與 core daemon |
| | 驗證失敗時設定不變、提案刪除，繼續下一筆 |
| | 新值與目前值相同時不存檔、不刪 token，顯示 `unchanged` |
| 稽核 | `settings_changed`，含提案 id 與結果 |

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
| 名稱 | `--name`，省略時為來源的最後一段 |
| | GitHub 沒有路徑時為 repo 名稱 |
| | 英數與 `._-`，1 到 64 字元，不以 `.`、`-` 開頭 |
| 來源：本機路徑 | agent workspace 內的來源拒絕 |
| 來源：網址 | `https://github.com/<owner>/<repo>[/tree\|blob/<分支、tag 或 SHA>[/<路徑>]]` |
| | 或 `gitlab.url` 的 host 上同樣格式的網址，含 `/-/tree`、`/-/blob` |
| | 轉成下面的 `github:`、`gitlab:` |
| | 只接受 `https`、沒有帳密 |
| | host 要完全相同：`github.com`、`www.github.com` 或 `gitlab.url` 的 host 與路徑前綴 |
| | 路徑每段只能有英數與 `._-`，不接受 `%` 編碼、`.`、`..` |
| 來源：分支與 tag | `github:<owner>/<repo>:<分支或 tag>[/<路徑>]`，`gitlab:` 相同 |
| | 空白或 `HEAD` 為預設分支 |
| | 預覽前先解析成 commit SHA，確認與記錄的是解析出的 SHA |
| | 分支優先於 tag |
| 來源：marketplace | `<plugin>@<marketplace>`：依已登錄 marketplace 的 `marketplace.json` 轉成來源 |
| | 種類固定為 plugin，名稱預設為 plugin 名稱 |
| | 支援的 `source`：相對路徑、`github`、`url`、`git-subdir`，網址的規則同上 |
| | `npm` 等其他種類與不安全的路徑標為不支援 |
| 來源：`github:` | `<owner>/<repo>@<commit SHA>[/<路徑>]` |
| | `@` 後只接受完整的 40 位小寫 commit SHA，分支或 tag 用 `:<ref>` |
| | SHA 只固定內容、不保證出處，加入前會提示 |
| | 要先 `uran start` 過 |
| | 以一次性容器 [oberon-github](architecture.md#github-connector-oberon-github) 取得 |
| | 不放 token，只經 egress-github 連 `github.com` |
| | 有 symlink、submodule、不安全的路徑、大小寫衝突時整個拒絕 |
| | 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、16 層時也是 |
| | 稽核 `claude_github_fetch` |
| 來源：`gitlab:` | `<專案 id 或 group/project>@<commit SHA>[/<路徑>]` |
| | `@` 與 `:<ref>` 的規則同 `github:` |
| | 需要 `gitlab.enabled`、`gitlab.allow.clone` 與執行中的 core daemon |
| | 專案要在範圍內：`gitlab.projects`、`groups`，扣除排除的專案與群組 |
| | oberon 以 bot token 依 commit SHA 讀取，agent 拿不到 token |
| | 有 symlink、submodule、不安全的路徑時整個拒絕 |
| | 超過 1024 個檔案、單檔 256 KiB 時也是 |
| | 10 分鐘內沒有完成時錯誤 |
| | 稽核 `claude_gitlab_fetch` |
| 檢查 | symlink、擁有者、大小、UTF-8 與數量 |
| | 每個檔案 256 KiB 以內，`~/.uran/claude/` 合計 1024 個檔案 |
| 套用 | 列出內容，確認後整個取代，同名的取代 |
| | 會在 agent 容器內執行程式的內容，要完整輸入來源的 repo |
| | `github:` 為 `owner/repo` |
| | `gitlab:` 為 oberon 回報的專案路徑，以數字 ID 指定也一樣 |
| | 本機路徑為 `yes` |
| | 大小寫、空白都要相同 |
| | 範圍：hook 腳本、plugin 的 `hooks/hooks.json`、`.mcp.json`、`.lsp.json` |
| | `plugin.json` 的 `hooks`、`mcpServers`、`lspServers` |
| | Markdown frontmatter 頂層的 `hooks`、`mcpServers` |
| | 解析不了的也算，檔名不分大小寫 |
| | `--yes` 略過確認，非終端機時沒有 `--yes` 拒絕 |
| | 下次 `uran start` 重建 agent 容器 |
| 來源紀錄 | 只有主機可寫，不掛進容器 |
| | `list` 在項目後顯示 `from <來源>` 與 `(uran claude update follows <追蹤的來源>)` |
| `update <種類>/<名稱>` | 以分支、tag 或 marketplace 加入的：重新解析成最新的 commit |
| | 列出內容、確認後取代，檢查與 `add` 相同 |
| | 解析出的項目與原本的不同時拒絕 |
| | 以固定 commit 加入的：以新的 commit SHA 再 `add` 一次 |
| `marketplace add <網址> [--name 名稱]` | 登錄含 `.claude-plugin/marketplace.json` 的 repo |
| | 來源可為網址、`github:`、`gitlab:` |
| | 名稱預設為 `marketplace.json` 的 `name` |
| | 最多 32 個 |
| | `marketplace.json` 最多 1 MiB、500 個 plugin |
| `marketplace browse <名稱>` | 列出 plugin、版本、說明與狀態 |
| | 狀態：未加入、已加入、有新版本、不支援 |
| `marketplace remove <名稱>` | 只移除登錄 |
| | 已加入的 plugin 保留，但不能再以 `update` 從 marketplace 更新 |
| plugin | 唯讀掛進 agent 容器，`uran agent` 與 Auto 都載入 |
| `remove <種類>/<名稱>` | 種類為 `skills`、`rules`、`commands`、`agents`、`output-styles`、`hooks`、`plugins` |

WebUI 的「設定 → Claude」也能新增、更新與移除，並登錄、瀏覽 marketplace，見 [WebUI](web/README.md)。主機上的路徑只能用 CLI。

## `uran logs`

| 指令 | 內容 |
|---|---|
| `uran logs [-f] <服務>` | `egress`、`portia`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`titania`、`agent`、`db` |
| `uran logs [-f] agent-env-<名稱>` | default 以外的 Environment 的 agent 容器 |
| `uran logs [-f]` | 所有要啟動的服務 (含 titania) 與每個 Environment 的 agent 容器 |
| `uran logs daemon` | core daemon 與 miranda、oberon、titania 的 log，不需要容器引擎 |
| | 超過 10 MB 輪替，只保留一份；`-f` 會先讀完輪替前寫入的部分 |
| `uran logs auto` | Auto 每次執行的開始與結束，每行前綴 `[<agent> #<任務 id>]` |
| | agent 的輸出在[對話](web/chats.md)，以 `uran chat show <id>` 或 WebUI 查看 |

- 輸出前把控制字元、bidi 與零寬字元換成 `?`，保留換行與 tab。
- 時間以主機時區顯示，`--utc` 時為 UTC。

## `uran db`

| 指令 | 行為 |
|---|---|
| `enable`、`disable` | 啟用、停用內建 PostgreSQL |
| | 停用時一併移除 WebUI 設的永久轉送 [`db.forward`](configuration.md#db) |
| `forward [主機 port]` | 把 db 轉送到主機 `127.0.0.1:<port>`，預設 port 15432 |
| | 給 TablePlus、DBeaver、psql 等工具，Ctrl-C 結束 |
| | 帳號 `agent_db_user`、資料庫 `agent_db` |
| `url [主機 port]` | 印出上面的連線網址 |
| | 含 agent 帳號的密碼，只印到終端機 |

## 安全設計

| 項目 | 做法 |
|---|---|
| 衛星與 image | 衛星原始碼內嵌在 binary，寫出時移除殘留檔案 |
| | `FROM` 與 `--from=` 要以 digest 鎖定 |
| 參數 | claude 的參數接在 `exec <Environment 的容器> claude --settings <Tool 權限>` 之後，不經 shell |
| 資料目錄 | 擁有者為目前使用者、0700、非 symlink |
| | agent 可寫的目錄不跟隨 symlink |
| 稽核 | 設定變更寫入 `~/.uran/state/audit/`，不記錄秘密的值，見[稽核](configuration.md#稽核) |

compose 的執行方式見 [architecture.md](architecture.md#安裝與資料)。
