# GitLab

讓 agent 處理 GitLab 的 MR 與 Issue。跨元件的設計見[架構](architecture.md)。

```
uran secret set gitlab-bot-token                                  # bot 的 token，見「建立 bot token」
uran config set gitlab.url https://gitlab.example.com --yes
uran config set gitlab.trigger_users alice --yes                   # 觸發者：可觸發任務、@bot 的留言是指示 (預設沒有人)
uran config set gitlab.trusted_users bob --yes                     # 信任的使用者：內容可信，只當參考 (選用)
uran config set gitlab.bot_username uran-bot --yes
uran config set gitlab.groups team --yes                           # bot 管的群組 (含子群組)
uran config set gitlab.projects team/app,34 --yes                  # bot 管的專案：路徑或 id
uran config set gitlab.enabled true --yes                          # 這之後建立的 To-Do 才處理
uran agent default --modes coordinate,tasks                        # 開任務佇列；沒有 Agent 開著時不輪詢 (coordinate 是 default 原有的指揮)
uran start
```

設定鍵見 [configuration.md](configuration.md)：範圍、`gitlab.allow.*`、觸發者與信任的使用者、觸發 label、狀態 label、建立者。

- **觸發**：MR：指定 bot 為 reviewer、留言 @bot
    - Issue：指派給 bot、留言 @bot
    - 加上觸發 label，預設 MR `ai-review`、Issue `ai-task`
- **觸發者**：@ 的人、加 label 的人、指定 reviewer 或指派的人，含 bot 帳號本身
    - 要在這一類的觸發者 `gitlab.<mr|issue>.trigger_users`
    - 沒設定時用 `trigger_users`；預設空 (沒有人能觸發)
    - 且是 Developer 以上
    - bot 觸發的任務鏈超過 3 層時要核准
- **觸發者與信任的使用者**：

    | | 觸發者 (`trigger_users`) | 信任的使用者 (`trusted_users`) |
    |---|---|---|
    | 觸發建任務、併入既有任務 | 可以 | 不可以 |
    | @bot 的留言 | 對 agent 說的話 (指示，`CONTEXT.md`) | 背景，只當參考 (`DISCUSSION.md`) |
    | 寫的內容 (建立者、標題、描述、留言) | 可信 | 可信 |
    | Claude 訂閱的觸發者人數 | 算 | 不算 |

    - 不在兩份名單的人寫的內容標為不受信任
- **對話**：只有觸發者 @bot 的留言是對 agent 說的話
    - agent 預設回在那則留言的 thread
    - 同一個 MR／Issue 處理中又被 @ 時併入原任務
    - agent 沒重新 `checkout` 看過併入的要求前，不能把任務標為 done
- **自動審查**：用 MR 範本或 GitLab 的自動化規則自動加上觸發 label
    - 範圍內的 MR 就都自動審查
    - 個別 MR 加 `skip-ai` 跳過
- **大 MR**：變更的檔案數超過 `gitlab.mr.max_changed_files` 時依 `gitlab.mr.large_mr`
    - `request_related_mrs` 也套用
    - `ask`：等你 `uran approval approve`
    - `skip`：不處理，在 MR 留言說明一次
    - `review`：照常
    - [預設值](configuration.md)
- **任務**：寫入 Task List
    - 標題為 `GitLab MR group/project!<iid> review: …` 或 `GitLab Issue group/project#<iid>: …` (路徑超過 100 個字元時只寫編號)
- `--yes`：放寬時需要，見[各鍵](configuration.md)
    - 放寬：啟用、改網址、bot 或分支前綴、觸發者或信任的使用者多了人
    - 擴大範圍或能力、改為公開留言、核准關卡改為 `auto`
- **輪詢**：每 `gitlab.poll_interval` 秒；只在有 Agent 開了[任務佇列](../web/modes.md)時進行
    - 處理後把 To-Do 標為 done
    - 沒有 Agent 開任務佇列時不輪詢，To-Do 留在 GitLab；開關後 10 秒內生效
- **套用**：改 `gitlab.*` 或秘密後執行 `uran start` 或 `uran agent`
    - 開關 `gitlab.enabled`、改 `gitlab.url`、設定或移除 bot token 時，重建 oberon 與 egress-oberon，並重啟 core daemon；其他只重新連線，不中斷執行中的回合
- **bot 帳號**：用**獨立的使用者帳號**，見[建立 bot token](#建立-bot-token)
    - 用自己的帳號時，自己對自己的 @ 或指派不會產生 To-Do
- `uran status`：`gitlab poll:` 一行：最後一次輪詢的時間與結果 (沒有 Agent 開任務佇列時為 `gitlab polling: off`)
    - 待處理的 To-Do 數與新任務數
    - 失敗時附原因
    - 超過 3 個間隔沒有回報時標示 STALE
- **沒有任務時**：`~/.uran/state/daemon.log` 列出每個被略過的 To-Do 與原因
    - 範圍外、類型或觸發關閉、觸發者或建立者不可信的 To-Do 會標為 done，之後改設定也不再處理，要重新 @ bot
    - 用自己的帳號當 bot 時，這些 To-Do 也會從你的 To-Do 清單消失
    - 例如不在範圍、觸發者不在 trigger_users、不是 Developer
    - 或建立者不可信、早於啟用時間
    - 換了 token 或權限後，之前因權限略過的 To-Do 會重新檢查
- **CI 變數**：push 會觸發 GitLab CI
    - 部署金鑰等敏感的 CI 變數要設為只在受保護分支提供
    - bot 的分支不受保護

## 建立 bot token

1. 建立獨立的使用者帳號，例如 `uran-bot`，以 Developer 加入範圍內的群組或專案。
2. 以 bot 帳號登入，建立 personal access token：
    - WebUI「設定 → Secret」或「設定 → GitLab」的「怎麼建立」列出步驟、連結與要勾的權限。
    - 頭像 → **Edit profile** → **Access** → **Personal access tokens** → **Generate token**。
    - 較舊的版本 (17.x)：**Access tokens** → **Add new token**。
3. 選類型與權限：
    - **Fine-grained token** (建議)：
        - **Name** 和 **Description** 都要填，例如 `uran-bot`
        - **Group and project access** 選 **All groups and projects I have access to**
        - 依下表在三個分頁勾選資源與權限
    - **Legacy token**：沒有 Fine-grained token 時使用，只勾 `api` scope，含 git over HTTPS 的 clone 與 push

    | 分頁 | 資源 | 權限 |
    |---|---|---|
    | Group and project | Branch | Read、Create |
    | Group and project | Code | Download、Push |
    | Group and project | Commit | Read |
    | Group and project | Global Search | Use |
    | Group and project | Job | Read |
    | Group and project | Label | Read |
    | Group and project | Markdown Upload | Read |
    | Group and project | Member | Read |
    | Group and project | Merge Request | Read、Create、Update、Approve、Merge |
    | Group and project | Pipeline | Read、Update |
    | Group and project | Project | Read |
    | Group and project | Repository | Read |
    | Group and project | Work Item | Read、Create、Update |
    | User | Merge Request | Read |
    | User | Project | Read |
    | User | Todo | Read、Update |
    | User | User | Read |
    | User | Work Item | Read |
    | Global | User | Read |

    Fine-grained token 在 GitLab 19.2 正式提供，之前的版本是 beta；名稱依版本可能不同，以 [GitLab 的權限表](https://docs.gitlab.com/auth/tokens/fine_grained_access_tokens_rest/)為準。少了這些權限時：

    - Pipeline 的 Read：看不到 job 與測試報告
    - Pipeline 的 Update：不能重新執行 pipeline
    - Merge Request 的 Update：不能更新 MR，也不能觸發新的 pipeline
    - Merge Request 的 Merge：不能合併
    - Job 的 Read：Agent 看不到 job 的 log
    - Markdown Upload 的 Read：Agent 看不到 MR、Issue 裡的圖片
    - User 分頁的 Project、Merge Request、Work Item：列不出跨專案的清單
    - Global 分頁的 User：不能設定 reviewer
4. 設定到期日：建立頁預設 30 天後，上限 365 天，管理員可調整。到期前重建 token，再做第 5 步。
5. token 只顯示一次。複製後在主機執行，依提示貼上 (值不接受放在參數)：

    ```sh
    uran secret set gitlab-bot-token
    uran config set gitlab.bot_username uran-bot --yes
    uran start
    ```

6. 用 `uran status` 的 `gitlab poll:` 確認輪詢成功。顯示 `gitlab polling: off` 時先開任務佇列：`uran agent <名稱> --modes coordinate,tasks`。

token 的擁有者要等於 `gitlab.bot_username`，否則 oberon 拒絕設定，`~/.uran/state/daemon.log` 說明原因。

## 能力與核准

agent 不持有 GitLab token，由 oberon 以 bot 身分執行，只限範圍內。每個 tool 的細節見 [MCP tool](../mcp-tools.md#gitlab)。

| agent 能做的事 | 開關 `gitlab.allow.*` | 核准 |
|---|---|---|
| 讀 MR、審查 | `review_mr` | 範圍外的 MR 依 `gitlab.read_mr_out_of_scope` |
| 讀 MR 的 pipeline 與 job log | `review_mr` | 哪些 log 可以讀依 `gitlab.read.job_logs`、`exclude_jobs` |
| 看 MR、Issue 裡的圖片 | `review_mr`、`process_issue` | 誰貼的可以讀依 `gitlab.read.images`，預設信任的人 |
| 重跑 MR 的 pipeline 或觸發新的 | `pipeline`、`review_mr` | 每次，`gitlab.approval.pipeline = auto` 時免 (不信任的人開的 MR 仍要) |
| 處理 Issue | `process_issue` | |
| 留言、要求修改、標為已審查 | `comment` | 預設[送出前審核](../web/reviews.md) |
| 對沒有 claim 的 MR、Issue 留言 | `comment` | 預設送出前審核；不審核時依 `gitlab.comment_any` |
| approve、unapprove MR | `approve` | 每次，`gitlab.approval.approve = auto` 時免 |
| 改沒有 claim 的 MR、Issue 的 label | `mr_update`、`issue_update` | 依 `gitlab.label_any`，預設送出前審核 |
| 更新 Issue 的 label、狀態 | `issue_update` | label 同上 |
| 設定 MR 的 reviewer | `mr_update` | 送出前審核，`gitlab.approval.mr_update = auto` 時免 |
| clone 範圍內的專案 | `clone` | |
| push 分支 | `push` | 見 [`push`](../mcp-tools.md#repo-與-push) |
| 開 MR | `create_mr`、`push` | |
| 合併 MR | `merge`、`review_mr` | 每次，`gitlab.approval.merge = auto` 時免；主對話預設不能代核准 |
| 一併處理其他 MR | `review_mr` | 有 MR 不能直接接手時 |

權限 (允許、詢問、拒絕) 與預設值見 [GitLab 設定](configuration.md)。

## push 的分支

- **可以直接推**：預設分支以外、沒有保護的分支
    - 新分支 (GitLab 上還沒有；GitLab 再依 bot 的權限判斷)
    - uran 建立的分支：這個 uran 推過而建立、GitLab 上仍是 uran 最後推上的 commit (之後有人推過或同名重建的算別人的)，或以 `gitlab.branch_prefix` (預設 `uran/`)、`gitlab.extra_branch_prefixes` 開頭的 (大小寫要相同)
- **別人的分支**：已存在、不是 uran 建立的分支，或別人開的 MR 的來源分支
    - 依 [`gitlab.push_foreign`](configuration.md)：`ask` (預設) 每次都要核准，核准綁定 commit；`allow` 直接推；`deny` 拒絕
    - 只能 fast-forward，不可 force push
    - 只限同一個專案的分支，不能更新 fork 的 MR
        - 來源明確是其他專案 (fork) 的 MR 只是分支同名，不影響這個專案的分支：push 不會更新那個 MR，既有的分支照上面的規則判斷是不是別人的
        - GitLab 沒有給來源專案時 (例如 fork 已刪除) 拒絕 push 與開 MR
    - 別人的 MR 的核准摘要 `OTHER'S MR: pushes to the source branch of !<iid> opened by @<作者>`
- **預設分支**：一律拒絕，不受權限影響
- **名稱**：只接受英數與 `-_./`；預設分支或 MR 的目標分支是其他名稱時，也不能 clone、checkout、push，見 [oberon 的已知限制](../../moons/oberon/docs/architecture.md#已知限制)
- **空專案**：第一次 push 的分支成為預設分支，之後不能再 push 到它
    - 修改推到新的分支再開 MR
- **force push**：不是 fast-forward 的 push 依 [`gitlab.force_push`](configuration.md)：`deny`、`ask` 或 `allow`
    - `ask` 的核准摘要為 `FORCE PUSH: replaces <commit> …`
