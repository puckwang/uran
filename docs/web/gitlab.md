# GitLab 頁

在 WebUI 讀寫範圍內 GitLab 的 MR、Issue 與留言，並指派給 Agent。總覽另有「我的 GitLab」與「追蹤」兩個 widget。整體的連線與權限見 [WebUI](README.md)，GitLab connector 見 [GitLab](../gitlab/README.md)。

範例：在「GitLab」選 `platform/api!128` → 讀完討論後回覆一則留言、加上 label `workflow::in review` → 按「指派給 Agent」交給 `amend`，勾「建立後立即開始」。

## 運作原理

讀寫都以 bot 的身分發出。titania 不直接連 GitLab，請求經 core 驗證後交給 oberon，與 agent 的 GitLab tool 走同一條路。

```mermaid
sequenceDiagram
  participant U as 瀏覽器
  participant T as titania
  participant D as core daemon
  participant O as oberon
  participant G as GitLab
  U->>T: GET /api/gitlab/…、POST /api/gitlab/update
  T->>D: op gitlab.*
  D->>D: 範圍、欄位、清洗、稽核
  D->>O: 控制通道的請求
  O->>G: REST API (bot token)
  G-->>O: 結果
  O-->>D: 嚴格解析、清除控制字元
  D-->>T: 遮蔽秘密，標示不受信任
  T-->>U: 顯示
```

追蹤的項目由 daemon 每 2 分鐘經 oberon 查一次新動態，存在 `tasks.db`，不靠瀏覽器開著。

## 行為

### 範圍與身分

- **範圍**：與 agent 相同，[`gitlab`](../gitlab/configuration.md) 的範圍扣掉 `gitlab.exclude`；core 與 oberon 各檢查一次 (更新前 core 先以 oberon 回報的專案路徑確認)
    - 範圍外的 MR、Issue 不能讀寫，連結也不能開
    - 機密 (confidential) Issue 不列出、不能讀寫，與 agent 相同
- **身分**：讀寫都以 bot 的 token；「我」就是 `gitlab.bot_username`
    - 使用者與 bot 是同一個帳號時，GitLab 上顯示的就是你的名字
- **前提**：GitLab 已啟用、oberon 已連線；否則頁面與 widget 顯示原因，不能操作
- **不受信任**：作者或留言者不是觸發者或信任的使用者時以 `!` 標示，內容只顯示，不會交給 Agent 當作指示

### 清單

| 項目 | 規則 |
|---|---|
| 類型 | `Merge requests`、`Issues` |
| 狀態 | MR：Open、Merged、Closed、All；Issue：Open、Closed、All |
| 篩選 | 專案 (點列或卡片上的專案)、搜尋 (標題與描述；停止輸入 300 ms 後才查)、更新 (1、7、30、90 天內) |
| | 點列上的 label、作者，或以「更多篩選」輸入：作者、Assignee、label (最多 10 個，要全部符合；含半形逗號的不能篩選)、Milestone (從清單選或輸入完整標題；`None` 為沒有 milestone 的)；MR 另有 Reviewer、目標分支、Draft |
| | Milestone 的清單來自篩選中的專案；沒有篩選專案時取目前列表上最先出現的 5 個專案 (列表是空的時取之前看過的)，其他的直接輸入 |
| | 類型、狀態、專案、搜尋寫進網址，其他不寫；套用中的列在篩選列，按一下移除。換類型時清除 label 與只有 MR 有的 |
| 每列 | 編號、標題、專案、作者、更新時間、label (`key::value` 顯示為 scoped label)、留言數 |
| | MR 另有 Draft 標示；有 uran 任務時顯示任務狀態 (pipeline 在詳細與追蹤顯示：GitLab 的清單不含 pipeline) |
| 排序 | 更新或建立時間，新的或舊的在前；預設最近更新的在前 |
| 分頁 | 每頁 50 筆；範圍有多個專案或群組且沒有選專案時，以 bot 看得到的全部查詢再去掉範圍外的，一頁可能少於 50 筆；整頁都在範圍外時往下讀幾頁，仍沒有時說明下一頁可能有 |

- **檢視**：列表或卡片 (同總覽的處理序列：編號、狀態、標題、label、作者、留言數、更新時間，有 uran 任務時底部為任務與 Agent 頭像)，存在這個瀏覽器
    - 列表以上一頁、下一頁換頁；卡片捲到底自動讀下一頁 (無限捲動)，底部顯示已載入的筆數，換篩選或檢視時從第一頁開始
    - 卡片在操作後與按「重新整理」時從第一頁重讀；某一頁讀取失敗時保留已載入的卡片，底部可重試
    - 兩種檢視都有 ☆ (追蹤)
- **選取**：列表的勾選欄或卡片左上角的勾選框，最多 50 個 (換頁、換檢視保留，重新整理瀏覽器清空)；選滿後其他勾選框停用；已有進行中任務的項目不能選。表頭的勾選框選取這頁所有能選的

網址記錄目前的選擇：`#/gitlab?kind=mr|issue&state=&project=&q=&item=<project_id>!<iid>&tab=commits|pipelines|changes|uran` (Issue 為 `#`，分頁只有 `uran`；概要不寫)，重新整理後保留。不合格的參數整個忽略。

### 詳細

選一列在右側開啟。版面參考 GitLab：標題列 (狀態徽章、編號、標題、作者與分支)、分頁、右側屬性欄。

| 分頁 | MR | Issue |
|---|---|---|
| 概要 | 描述、merge 區塊、活動 (留言與討論串) | 描述、活動 |
| Commits | commit 清單：sha、標題、作者、時間 | — |
| Pipelines | 最近的 pipeline 與每個 job 的狀態；讀不到 job 時照列 pipeline 並顯示原因；在 fork 執行的標示「在 fork 執行」，不列 job | — |
| 變更 | 每個檔案的 diff，大檔案收合；收起屬性欄 | — |
| uran | 相關的任務、待核准 | 相關的任務、待核准 |

- **屬性欄**：面板寬度 600 px 以下時接在內容下方。Assignee、Reviewers (只限 MR)、Labels、Milestone；Issue 另有到期日。各有「編輯」
    - Milestone 從清單選一個或選「無」：專案與上層群組進行中的 milestone，最多 100 個，超過時以搜尋縮小
- **切換分頁**：打到一半的留言、各討論串的回覆與展開的討論保留
- **草稿**：打到一半的留言與回覆在換項目、關閉或換頁後仍在，只留在記憶體，登出或重新整理時清除 ([更新 uran 後的「重新整理」](README.md#前端是舊版時)會保留)；送出失敗時還原。編輯標題與描述等對話框改過後，關閉前先確認
- **重新整理**：標題列的按鈕重讀概要、追蹤與目前的分頁；送出操作與指派後也會重讀
- **merge 區塊**：pipeline 結果、核准數 (已核准 n/m 與誰)、Approve、Merge…，見 [Merge](#merge)
    - GitLab 還在檢查能不能 merge 時每 5 秒重讀，最多 6 次
- **活動**：討論串依時間排序，已解決的可展開、收合；行內留言顯示檔案與行號
- **上限**：描述 64 KiB、每則留言 16 KiB、每頁討論 200 則、diff 每個檔案 1 MiB，一頁的留言或 diff 合計 600 KiB；超過的截斷並標示，附「在 GitLab 看 ↗」；GitLab 沒有提供 diff 的檔案同樣說明並附連結。討論截斷時仍可讀下一頁，放不下的討論串保留最新的留言

### 內容的顯示

描述與留言以 markdown 顯示，規則同[回覆的預覽](validation.md)，另外：

| 項目 | 處理 |
|---|---|
| 圖片、影片、附件 (`/uploads/…`) | 不在 uran 載入，改成「在 GitLab 看 ↗」的連結 |
| 相對路徑 | `/` 開頭補成 `gitlab.url` 之下；`uploads/` 補成專案之下；其他視為 repo 預設分支的檔案 (`<專案>/-/blob/HEAD/…`)；只有 `#`、`?` 的不成為連結 |
| `!123`、`#45`、`group/project!12`、`@user` | 連到 GitLab 上對應的頁面 (前面是開頭、空白、括號或標點，含全形) |
| 待辦清單 (`- [ ]`、`- [x]`) | 顯示為不能勾選的核取方塊 |
| 連結 | `https:` 網址，或在 `gitlab.url` 之下 (`gitlab.url` 是 `http:` 時也可)；另開分頁 |
| GitLab 專有語法 (Mermaid、數學式、`[[_TOC_]]` 等) | 顯示原文 |

### 操作

所有更新以 bot 身分發出，經 core 再驗證並寫稽核。

| 操作 | MR | Issue | 確認 |
|---|---|---|---|
| 留言 (可選 internal note)、回覆討論串 | ✓ | ✓ | |
| 解決、重新開啟討論串 | ✓ | — | |
| label 的新增、移除 (只能選專案已有的 label) | ✓ | ✓ | |
| reviewer | ✓ | — | |
| assignee、milestone、標題、描述 | ✓ | ✓ | |
| Draft、Ready | ✓ | — | |
| approve、unapprove | ✓ | — | 先確認 |
| merge | ✓ | — | 先確認，見 [Merge](#merge) |
| 重新執行 pipeline | ✓ | — | 在 fork 執行的不行 |
| 關閉、重新開啟 | ✓ | ✓ | 先確認 |
| 刪除 bot 的留言 (只在 `gitlab.bot_username` 的留言顯示) | ✓ | ✓ | 先確認 |
| 到期日、機密 | — | ✓ | 設為機密先確認，之後 uran 不再列出，面板關閉 |
| 由 Issue 建立分支與 MR | — | ✓ | |
| 指派給 Agent | ✓ | ✓ | 見[指派給 Agent](#指派給-agent) |

- **不提供**：push、刪除分支、刪除 MR 或 Issue、改其他人的留言
- **留言**：照 agent 的規則清洗 (不加 `gitlab.comment_prefix`、`comment_suffix`)：比對秘密 (含有時拒絕)、清掉 quick actions，見 [GitLab](../gitlab/README.md#能力與核准)
    - 預覽為 markdown 的原文；送出的是清洗後的內容
    - 不受 `gitlab.allow.*`、`gitlab.comment_any` 限制：那是 agent 的開關，這裡是你本人操作
- **衝突**：編輯描述、標題時帶開啟時的 `updated_at`；GitLab 上之後有更新 (含留言) 時回 409，頁面自動重讀並保留草稿
    - 標題或描述沒被改過：直接再儲存
    - 你改的欄位也被別人改過：儲存前列出兩邊的值，確認後才蓋掉
- **內容檢查**：留言、回覆、標題、描述與分支送出前先檢查，不合格時在欄位下方寫原因
    - 描述過長被截斷時只能改標題，描述在 GitLab 編輯
- **送出中**：只有按下的按鈕轉圈，其他操作停用
- **結果**：成功後重新讀取這個項目；失敗時顯示 GitLab 的錯誤 (遮蔽秘密、截到 500 字元)
    - 結果不明 (GitLab 回 5xx、逾時或斷線) 時說明操作可能已生效並重讀，先確認再決定要不要重試
    - 由 Issue 建立分支與 MR 後附 MR 的連結；分支已建立但 MR 失敗時說明下一步

### Merge

你在 WebUI 按 Merge 時如下，不受 `gitlab.allow.merge` 限制。Agent 以 [`merge_mr`](../mcp-tools.md#留言與審查) 合併，預設每次經你核准，檢查相同。

| 情況 | 結果 |
|---|---|
| GitLab 的 `detailed_merge_status` 不是 `mergeable` | Merge 停用，顯示原因 (pipeline 失敗、有未解決的討論、衝突、需要核准等) |
| 按 Merge… | 確認對話框列出：來源與目標分支、HEAD sha、pipeline 結果、未解決的討論數、衝突、核准數，以及開這個 MR 或接手它任務的對話還沒回答的[追認](confirmations.md) (只提醒) |
| | 可選 squash；merge 後是否刪除來源分支照 MR 原本的設定，不能在 uran 改 |
| 確認 | 綁定對話框顯示的 HEAD：之後有新的 push 時 GitLab 拒絕，顯示「有新的 commit，請重新整理」 |
| approve | 同樣綁定畫面上的 HEAD |

### 指派給 Agent

- **指派**：沿用[由既有的 MR 或 Issue 建立任務](api.md#前端-api)：選 Agent (預設為上次選的，記在瀏覽器)、填指示 (選填)
    - 勾「建立後立即開始」(預設勾選) 時排入[分派佇列](../tasks.md#批次分派)，daemon 向 GitLab 確認範圍與信任後開始 (確認前任務保留中)，規則同批次分派；建立後開啟這個任務
    - 不受信任的作者：只建立任務，不自動開始；在任務頁按「立即開始」並確認
    - 已有進行中的任務時不另開 (以專案 id 確認)，附那個任務的連結

### 批次分派

選取後按「分派給 Agent (N)」：選 Agent、填共用的指示 (選填)、「立即開始」(預設勾選)。

- 每個項目以[指派](#指派給-agent)的規則建立任務，結果逐項列出；已有進行中任務的項目失敗 (以專案 id 確認)
- 部分失敗時，成功的取消選取、清單重新讀取，對話框只留失敗的項目可重試
- 立即開始時排入[分派佇列](../tasks.md#批次分派)，daemon 依 Agent 的 [`parallel`](../configuration.md#agents名稱) 依序開始，不超過同時執行數；oberon 未連線、容器啟動失敗等暫時的問題每分鐘再試，約 30 分鐘後放棄，並發通知說明原因 (同一批合併成一則)
- 不受信任的項目只建立任務，不自動開始 (daemon 開始前檢查，移出佇列並記在任務事件；照現有規則在任務清單開始)
- 一次最多 50 個；op `tasks.dispatch`，稽核先記一筆 `tasks.dispatch` (立即開始時標 `loosening`)，開始時另記 `start`

### 我的 GitLab (總覽 widget)

| 分頁 | 內容 |
|---|---|
| 待我 Review | reviewer 包含 bot、Open 的 MR |
| 我的 MR | bot 建立、Open 的 MR |
| 指派給我 | assignee 包含 bot、Open 的 MR 與 Issue |
| 提到我 | bot 最近 30 天被 @ 的 MR 與 Issue (GitLab 的 To-Do，含 oberon 已標為 done 的) |

- **每列**：標題、新動態 (例如「2 則新留言」「新的 push」)、專案與編號、作者、label (側邊欄的完整清單)、uran 任務的狀態、留言數、更新時間
- **新動態**：你 (目前登入的 WebUI 使用者) 上次在 WebUI 開啟這個項目之後的變化；沒開過的不標
- **操作**：「⇢ Agent」指派、「☆」追蹤、「↗」在 GitLab 開啟
- **點一列**：在總覽的側邊欄看完整內容，分頁與操作同 GitLab 頁 (概要、討論、變更、uran)；可放大到畫面寬度的 50%
- **資料**：每 60 秒更新一次，各分頁最多 50 筆

### 追蹤 (總覽 widget)

- **加入**：在清單、詳細或「我的 GitLab」按 ☆；再按一次取消。追蹤清單每個 WebUI 使用者各自一份
- **內容**：每項顯示最近一次的新動態與時間，有新動態的排在前面；點開同「我的 GitLab」
- **新動態**：新留言、新的 push、pipeline 結果改變、狀態改變 (merge、關閉、重新開啟)
    - daemon 每 2 分鐘查一次；看過 (在 WebUI 開啟) 後清除標示
    - 你在 WebUI 的操作 (留言、改狀態等) 不算新動態
- **上限**：每個 WebUI 使用者 200 項；滿了再加入時 409
- **移除**：MR、Issue 已刪除、移出範圍或變成機密時自動移除，任務事件不記

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/gitlab/list?kind=&state=&project=&q=&labels=&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=&page=` | 清單 |
| `GET /api/gitlab/item?kind=&project=&iid=&section=&page=&q=` | 詳細：`section` 為 `overview`、`commits`、`pipelines`、`changes`、`uran`、`labels` (專案可用的 label，最多 200 個，給 label 的選單；`q` 依名稱與說明搜尋，超過 200 個時以搜尋縮小) |
| `GET /api/gitlab/milestones?project=&q=` | 專案可用的 milestone (含上層群組的，只列進行中的，最多 100 個)，給篩選與設定的選單；`q` 依標題與說明搜尋 |
| `GET /api/gitlab/mine?tab=` | 我的 GitLab：`tab` 為 `review`、`mine`、`assigned`、`mention` |
| `GET /api/gitlab/watch` | 追蹤的項目與新動態 |
| `POST /api/gitlab/update` | 更新：`{kind, project, iid, action, …}`，見下表 |
| `POST /api/gitlab/watch` | 追蹤、取消：`{kind, project, iid, watch}` |
| `POST /api/gitlab/seen` | 記下已開啟：`{kind, project, iid}`，詳細的概要載入後自動送出 |

`/api/gitlab/mine`、`/api/gitlab/watch` 可以訂閱，抓取間隔 60 秒。

| `action` | 參數 |
|---|---|
| `comment` | `body`，選用 `discussion_id` (回覆)、`internal` |
| `resolve` | `discussion_id`、`resolved` |
| `labels` | `add`、`remove`：合計 1..=20；`add` 只接受專案 (含上層群組) 已有的 label，不存在時拒絕，不會自動建立 |
| `reviewers`、`assignees` | `add`、`remove`：合計 1..=10，GitLab username 格式；GitLab 沒有照做時 (例如 GitLab Free 只能有一位) 回錯誤 |
| `milestone` | `milestone_id` 或 `null` |
| `edit` | `title`、`description` 至少一個，`updated_at` |
| `draft` | `draft`：`true`、`false` |
| `approve`、`unapprove` | `sha` |
| `merge` | `sha`、`squash` |
| `retry_pipeline` | `pipeline_id` |
| `state` | `close`、`reopen` |
| `delete_note` | `note_id` |
| `due_date` | `YYYY-MM-DD` 或 `null` |
| `confidential` | `true` |
| `create_mr` | `branch`、`title` |

`comment`、`edit`、`create_mr` 另有選用的 `confirm`，見[內容像金鑰](#內容像金鑰)。

| 欄位 | 規則 |
|---|---|
| `kind` | `mr`、`issue` |
| `project` | 範圍內的專案 id |
| `iid`、`note_id`、`pipeline_id`、`milestone_id` | 1 到 2^53−1 |
| `body`、`description` | 1 到 64 KiB (`description` 可為空)，NFC，可換行與 tab，無其他看不見的字元 |
| `title` | 同[任務標題](validation.md)，但上限為 255 個字元 (同 GitLab) |
| `sha` | 40 位小寫 hex |
| `discussion_id` | 1 到 64 個 hex 字元 |
| `branch` | 同 agent 的分支規則 (英數與 `- _ . /`)，要以 `gitlab.branch_prefix` 開頭 |

### 內容像金鑰

你寫的文字 (留言、回覆、internal note、標題、描述、建立 MR 的分支與標題，以及核准前編輯過的 Agent 回覆) 送到 GitLab 前由 core 檢查：

| 內容 | 行為 |
|---|---|
| 含 `uran secret` 設定的秘密 | 拒絕，指出欄位，不能確認略過 |
| 含 key 形狀 (`glpat-`、`PRIVATE KEY` 等) | 先不送出，警告列出欄位、第幾行與類別 (不列內容)；按「仍要送出」才送 |
| 含 key 形狀，但有設定的秘密讀不到 | 拒絕：無法確認它不是設定的秘密 |

- 取消、關閉警告或換頁都不送出，草稿保留。
- 警告為 409：`{error, key_warning: {confirm, hits: [{field, line, kind}], total}}`，`hits` 最多 20 處。以同一份內容加上 `confirm` 重送即為確認。
- `confirm` 是操作、目標與內容的 SHA-256：內容、欄位、項目或 internal 改了就不符，重新警告。
- 核准沒有編輯的 Agent 回覆時照 Agent 的規則：含 key 形狀就拒絕，帶 `confirm` 也拒絕。

### op

`gitlab.list`、`gitlab.item`、`gitlab.milestones`、`gitlab.mine`、`gitlab.watch_list` 為讀取；`gitlab.update`、`gitlab.watch`、`gitlab.seen` 為寫入。`gitlab.update` 的 `approve`、`merge`、`confidential` 屬於放寬的操作。讀取都算慢的 op (要等 GitLab)。

### 稽核

| 事件 | 內容 |
|---|---|
| `gitlab_web`，`action` 同上 | 專案 id、iid、`action`；`comment`、`edit` 另記內容的 SHA-256，不記內容；確認過 key 形狀的記 `key_shapes_confirmed` (欄位、行、類別) |
| | `approve`、`merge` 另記 `sha`；`merge` 記 `squash` |
| | 結果 `ok` 或錯誤原因 |
| `gitlab_web`，`action: watch` | 專案 id、iid、`watch` |

都帶 `via: web`、`actor`，先寫入，寫不進去就不送出。`approve`、`merge`、`confidential` 記 `loosening: true`。讀取不另記，同其他頁的 `web_view`；oberon 的 API 呼叫照常記 `gitlab_api`。

## 設定與資料

沒有新的設定鍵，沿用 [`gitlab.*`](../gitlab/configuration.md)。

| 資料 | 位置 | 說明 |
|---|---|---|
| 追蹤的項目 | `tasks.db` | WebUI 使用者、專案 id、類型、iid、加入時間、最後一次看到的狀態 (`updated_at`、留言數、HEAD、pipeline 狀態)、最近的新動態 |
| 開啟紀錄 | `tasks.db` | 每個 WebUI 使用者、每個項目最後一次在 WebUI 開啟的時間與當時的狀態，保存 30 天、最多 2000 筆 (全部使用者合計) |

| 上限 | 超過時 |
|---|---|
| 更新 (`gitlab.update`) 每個 WebUI 使用者每分鐘 30 次 | 429 |
| 清單與詳細的讀取每個 WebUI 使用者每分鐘 120 次 | 429 |
| 開啟紀錄 (`gitlab.seen`) | 不計入上面的上限：不查 GitLab，狀態取自詳細的快取 (快取沒有概要時不記，也不清除新動態)；同一個項目 10 秒內狀態沒變時只記一次；停留時重讀到新的狀態再記一次 |
| 同一個清單、詳細 | core 快取 15 秒 (GitLab 還在檢查能不能 merge 的概要為 2 秒)，寫入後清除 |

## 限制

- 以 bot 身分操作：GitLab 上看不出是你本人或 Agent。要區分時看 uran 的稽核。
- titania 被攻破時可以 bot 的權限讀寫範圍內的 MR、Issue，含 approve 與 merge，見[已知風險](../security.md#已知風險)。
- 「提到我」只有 GitLab 的 To-Do，不含沒有產生 To-Do 的提及 (例如 bot 自己的留言)。
- 新動態每 2 分鐘查一次，可能晚 2 分鐘才出現。每個專案以一次清單查詢取得最多 100 項，MR 的 pipeline 另外逐項查；追蹤 200 個 MR 時每次最多約 200 個 GitLab API 呼叫 (估計)。
- 圖片、影片與附件要到 GitLab 看。

## 實作位置

- `core/src/commands/`：op 在 `web` 一系列模組，追蹤的查詢在 daemon
- `moons/oberon`：GitLab API 的讀寫
- `moons/titania`：`web/` 的 GitLab 頁與總覽 widget、`proto/` 的驗證
