# 送出前的審核

Agent 要送到 GitLab 的留言、label 與 reviewer 的變更先存在 uran，你在 WebUI 採用、修改或略過後才送出。Agent 不停下來等。

## 哪些會先審核

| 內容 | 由哪些 tool | 設定 |
|---|---|---|
| MR 的留言，含程式碼行、回覆、要求修改、審查的總結 | `comment`、`comment_on`、`review` | [`gitlab.mr.comments`](../gitlab/configuration.md) |
| Issue 的留言 | `comment`、`comment_on` | [`gitlab.issue.comments`](../gitlab/configuration.md) |
| MR、Issue 的 label | `label_on`、`issue_update` | [`gitlab.label_any`](../gitlab/configuration.md) |
| MR 的 reviewer | `mr_update` | [`gitlab.approval.mr_update`](../gitlab/configuration.md) |

- 四個都預設審核 (`ask`)，在「設定 → 權限」各自改成允許或拒絕
- **沒有地方可以審核時** (WebUI 沒有啟用，也不在對話中)：留言與 `label_on`、`mr_update` 照原本的權限與核准處理，`issue_update` 的 label 直接套用
- **不經審核的**：你在 GitLab 頁寫的留言、bot 的固定通知、解決 thread、開關 Issue
- [`gitlab.mr.comment_draft`](../gitlab/configuration.md) 只用在不審核的留言；你審核過的直接發出，不再成為 draft note

## 運作

```mermaid
sequenceDiagram
  participant A as Agent
  participant D as core daemon
  actor U as 你
  participant G as GitLab
  A->>D: comment、label_on 等
  D-->>A: review: 12，已存下
  Note over A: 繼續工作
  U->>D: 逐項採用、修改或略過，最後送出
  D->>G: 依目前的設定再檢查後，依序送出
  D-->>A: 略過的，在這段對話的下一個回合說明
```

- **為什麼與相關**：Agent 存下時附上理由 (`why`) 與依據的檔案、MR (`refs`)，只給你看，不送到 GitLab。不經審核直接送出時丟棄
- **存下時**先檢查一次：含秘密、範圍外、label 不存在、reviewer 不在信任名單的直接拒絕，不會排給你審核
- **送出時**以當時的設定再檢查：期間關閉留言、移出範圍、改掉信任名單的都不送
- 你修改過的內容照 Agent 的留言清洗：拿掉 quick actions、圖片與 HTML，限制 mention
- 同一個 MR、Issue 的依序送；前一則暫時送不出去時後面的也等。有留言送出失敗時，同一個 Agent 之後的總結與要求修改一起退回，不單獨送出
- **要求修改**：Agent 提出時就撤回 bot 先前的 approve，不等你送出留言
- **同樣的內容**：還在等你時不重複存；你略過的 7 天內不再存，並告訴 Agent。總結與要求修改在 MR 有新的 commit 後可以再提

### 狀態

| 狀態 | 何時進入 |
|---|---|
| 等你審核 `open` | 存下；送不出去時退回，附原因，決定清空 |
| 等著送出 `queued` | 你送出採用的；連不上 GitLab 時留在這裡再試 |
| 送出中 `sending` | daemon 正在送；這時 daemon 停止或結果不明，退回 `open` 並提醒先到 GitLab 查看 |
| 已送出 `sent` | GitLab 收下 |
| 略過 `dropped` | 你送出略過的 |

## 介面

- **入口**：對話的最下方與[待辦](inbox.md)的「審核」，每個 MR、Issue 一張卡片；同一段對話寫的放在一起。待辦的卡片另列出標題、寫它的對話、時間與每則的第一句，多的只寫數量
- **審核視窗**：留言一次看一則，按「略過」「編輯」「採用」後看下一則
    - 上方是 MR、Issue 的標題與連結、開的人、狀態、分支或 label、寫它的對話；「MR 的說明」「Issue 的說明」展開才顯示
    - 留在程式碼行上的附前後文；回覆的附整串討論，可以在 GitLab 開啟
    - **為什麼**、**相關**：同[追認](confirmations.md#介面)，檔案點了直接看，MR、Issue 與 `https` 網址連過去
    - **當時的對話**：展開才讀取，內容同追認；按「到對話中的這一段」時關閉視窗，有沒存的修改時先確認
    - 讀不到 GitLab 時寫明，照樣能審核
    - label 與 reviewer 一起看：列出現在的，逐項勾選要加上、移除的；按「全部略過」或「採用 N 項」
    - 加上後 bot 會開始新任務的 (觸發 label、指定 bot 為 reviewer) 另外標示
    - 最後一步列出全部，按「送出 N 項」；還沒決定的留著。只有一則時直接「送出」
- 決定與修改存在 uran，關閉視窗或換裝置後可以「繼續審核」；編輯到一半關閉時先確認
- **送出後**：對話中留一行結果，「查看」看送了什麼、略過什麼

## 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/reviews` | 清單：還沒處理完的全部，7 天內處理完的最近 100 筆；可以訂閱 |
| `GET /api/reviews/context?id=<編號>` | 寫這一則時的對話：`{moment}`；對話已刪除或找不到時為 `null`。不能訂閱 |
| `POST /api/reviews/decide` | `{id, choice?, text?, keep?}`：記下決定，不送出任何東西；回 `{updated_ms}` |
| `POST /api/reviews/submit` | `{items: [{id, updated_ms}]}`：處理決定好的 |

| 欄位 | 規則 |
|---|---|
| `choice` | `send`、`drop`；省略為還沒決定 |
| `text` | 改過的留言，規則同[審查回覆](validation.md)；含秘密或 key 形狀時拒絕。label、reviewer 的變更不能帶 |
| `keep` | `{add, remove}`：留下的項目在變更中的順序，遞增、不重複，各最多 100 個，至少留一項。只能從 Agent 提出的挑，不能加新的；留言不能帶 |
| `items` | 1 到 200 筆，`id` 不重複；`updated_ms` 為你看過的版本，有一筆之後改過或還沒決定就整批不送 |

op：`reviews.list`、`reviews.context`、`reviews.decide`、`reviews.submit`。

## 稽核

- `reviews.decide`、`reviews.submit` 先寫入，寫不進去就不執行；內容只記 SHA-256
- 每則送出的結果另記 `comment_review` (`result` 為 `sent` 或 `open`)
- 任務的事件列出存下、送出、略過與送出的結果

## 上限

| 項目 | 上限 |
|---|---|
| 每個 Agent 等你審核的 | 200 筆，超過時拒絕並請 Agent 告訴你 |
| 為什麼 | 500 字元，單行純文字；遮蔽已登記的秘密 |
| 相關 | 8 個，各 200 字元，規則同上 |
| 告訴 Agent 的略過清單 | 每次 20 筆，其餘只寫數量 |
| 處理完的 | 保留 30 天 |

## 限制

- 送出的留言以 bot 的名義，等同你核准了它；內容仍是 Agent 寫的，送出前要看過
- 存下後 MR 有新的 commit 時，程式碼行可能已經移動，視窗顯示的是目前的變更
- 為什麼由 Agent 寫，不寫也會存下；同樣的內容重送時留著第一次的理由。0.11.0 以前存下的沒有
- 當時的對話以存下時的編號找，不另外存：對話刪除、那一段超過保留的大小後就找不到

## 實作位置

- `core/src/comment_reviews.rs` (資料)、`core/src/commands/comment_reviews.rs` (存下、WebUI、送出)、`core/src/commands/decided.rs` (找出當時的對話)
- `moons/titania/proto/src/reviews.rs`：欄位的規則，core 與 titania 共用
- `moons/titania/web/src/components/ReviewModal.tsx`、`Decision.tsx` (相關、當時的對話，與追認共用)、`web/src/lib/reviews.ts`
