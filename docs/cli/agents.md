# Agent 與 Environment 的命令

`uran agent`、`uran repo`、`uran forward`、`uran auto`、`uran env`。共通行為與命令一覽見 [CLI](README.md)。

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
| Tool 權限 | claude 一律帶 Agent 的 [Tool 權限](../claude-settings.md)與[已加入的 plugin](claude.md#uran-claude) |
| | `--shell` 不帶 |
| workspace | 掛在 `/workspace`，見[檢查規則](../architecture.md#安裝與資料) |
| | agent 的資料夾被換成 symlink 時拒絕 |
| home | `~/.uran/agent/home`，所有 session 共用 |
| 對外流量 | 關閉自動更新、使用統計、錯誤回報 |
| | 以 claude.ai 帳號 `/login` 時可用 Remote Control：`/remote-control` |
| | 只限帳號擁有者本人，不要共用 Claude 帳號；沙箱限制不變 |

網路見 [architecture.md](../architecture.md#網路)，容器重建條件見 [architecture.md](../architecture.md#agent-容器)。撤銷 token 時要同時在 GitHub 或 Anthropic Console 端撤銷。

**主機端風險**：workspace 內的 repo 由 agent 寫入，含 `.git/config` 與 hooks。在主機上的下列操作都可能執行 agent 寫入的指令，見[已知風險](../security.md#已知風險)：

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
| | 其他 Environment 的容器用 [WebUI 的轉送](../web/screens.md) |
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
| 條款風險 | [Claude 訂閱的觸發者限制](../tasks.md#claude-訂閱的觸發者限制)：OAuth 多人時不啟動 GitLab 任務、觸發者不在名單的取消；API key 多人時容器要有 key |
| | `uran start`、`uran status`、`uran auto start` 在停止處理 GitLab 任務時 (警告 A、D) 印到 stderr |
| | `uran status` 另印 `claude auth: subscription (oauth)\|api key (<n> can trigger GitLab tasks)` |
| 權限 | Agent 的 Tool 權限 |
| | Agent 的 [`permission_mode`](../configuration.md#agents名稱)，未設定時為使用者層級 `settings.json` 的 `permissions.defaultMode`，預設 `auto` |
| | `ask` 規則一律拒絕 |
| | `permission_mode` 為 `plan` 的 Agent 不交給它；`uran auto start` 時警告 |
| `status` | 每個開啟中的 Agent 的到期時間與執行中的任務數 |
| | 關閉後仍在收尾的任務 |
| `rule` | `list [agent]`、`add <agent> --kind mr\|issue\|task (可重複) [--project …] [--group …]`、`remove <agent> <n>`、`limits <agent> [--concurrency 1..4] [--task-minutes 1..120]` |
| | `<n>` 從 1 起 |
| | 規則見 [configuration.md](../configuration.md#agents名稱) |
| `order` | 依新的順序列出 Agent，不重複 |
| | 印出實際的分派順序 |
| 其他 | 系統沒啟動時自動 `uran start` |
| | Auto 的 session 執行中時 `uran stop`、`uran down` 拒絕，先 `uran auto stop` |

WebUI 的 [Auto 頁](../web/screens.md)另有等待中的任務與原因、執行紀錄與開關紀錄。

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
| | 使用它的 Agent、永久轉送、[對話](../web/chats.md)跟著改 |
| | 暫時轉送：CLI 改名時停止，WebUI 改名時跟著改 |
| | 稽核 `environments` `rename` |
| `claude <名稱> show` | 各層 CLAUDE.md、settings.json 的[位置](../claude-settings.md)與「讓 Agent 修改」的階段 |
| `claude <名稱> edit [--minutes N] --yes` | [讓 Agent 修改](../claude-settings.md#讓-agent-修改-environment-的-claude-設定) Environment 的 Claude 設定 N 分鐘 |
| | N 為 1..=480，預設 30 |
| | 等這個 Environment 沒有 session 才生效 |
| `claude <名稱> stop` | 結束 |
| | 還沒生效的直接取消 |
| | 生效中的等沒有 session 才收回 |
| `claude <名稱> review [--apply\|--discard]` | 顯示 Agent 修改後的 Environment 層與無法套用的變更 |
| | Environment 層會清除控制字元 |
| | `--apply` 寫回正本、`--discard` 捨棄 |
| 套用 | 寫入主機稽核 `settings_changed` |
| | 立即套用到執行中的 egress (重新載入) 與 portia (重建)，見 [architecture.md](../architecture.md#白名單的套用) |

`set` 的欄位：

| 欄位 | 值 |
|---|---|
| `domains_mode`、`packages_mode` | `inherit`、`append`、`ignore` |
| `domains`、`npm`、`nuget`、`pypi` | 以空白或 `,` 分隔，整個取代 |
| `package_requests` | `approve`、`deny` |
| `lifecycle` | `idle`、`always` |
| `idle_minutes` | 5..=1440 |
| `forwards` | 永久轉送的 port，以空白或 `,` 分隔，整個取代 |

欄位與 egress、portia 的對應見 [configuration.md](../configuration.md#environments名稱)。
