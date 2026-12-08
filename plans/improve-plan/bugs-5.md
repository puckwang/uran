# Bug 清單：第五批 (133～151，全部已修正)

基準：`feature/gitlab`。133 來自 `master` (7b1b9bd)，134～144 來自 5bc2e38 (等核准與自動接續、完成序列、`docs/web/gitlab.md`)，145 來自 d447dba，146～148 來自 c50a711 (GitLab 頁的後端)，149～151 來自 68dff4e (GitLab 頁的前端)。2026-12-11 讀程式碼找到的，都還沒寫重現測試。

d447dba 已修正 133～144，這些編號不再使用：
- 133：`ForwardStop` 加 `permanent`
- 134：`TOOL_BUDGET`
- 135：記最後一次提出的 session
- 136：成功後才標記，失敗時寫對話事件
- 137：接續改在獨立 thread
- 138：停止時清除 session
- 139：outcome 分三類，由 core 計算今日數字
- 140：改用一次 JOIN
- 141～144：修改文件

fb9ec86 已修正 146～148：
- 146：update 前以 `current` 再跑 core 的 `in_scope`，並補了大小寫、尾斜線、`..` 等繞過測試
- 147：`seen` 只用快取中的 `item` 狀態，不再呼叫 GitLab
- 148：update 成功後寫入這個使用者的 `seen`

68dff4e 已修正 145：label 對話框以 `section=labels&q=` 搜尋。

a338a84 已修正 149～151：
- 149：概要載入後才送 `seen`；core 的快取沒有概要時不記錄，也不清掉新動態
- 150：相對路徑改指 `-/blob/HEAD/`
- 151：搜尋加 300 ms debounce

嚴重度：**高**＝資料錯誤、安全或任務必定失敗；**中**＝功能不如預期，有繞過方法；**低**＝顯示或效能。

## 統計

目前沒有未修正的 bug。

## 檢查過、沒有發現問題的部分

- egress 熱載 (`services.rs` 的 `reload_or_recreate`)：
  - `access.conf` 不同時直接重建。
  - 只在 Squid 的 cache log 出現新的開始與接受連線標記後才算成功；任一步失敗都改為重建，重建也失敗時回報錯誤。
  - 移除網域後，已建立的 CONNECT tunnel 不會中斷。這點已寫在 `docs/security.md` 的已知風險。
- 全域白名單改放在目錄掛載 (`config/egress/_global.txt`)：
  - 舊的 `config/allowlist.txt` 與過期的白名單檔會移除。
  - image 內建的白名單是空的 (fail closed)。
- 套件一次移除多個：先在複本上全部檢查，任何一個不存在就整批拒絕，稽核只寫一筆。
- draft note 的追蹤 (`tasks.rs` 的 `open_drafts`、`draft_owner`，`web_review.rs` 的 `forget_gone`)：
  - 只有 `web:` 送出的刪除與 `uran` 送出的 gone 會被計入。
  - 列出 draft 期間新建立的 draft 不會被誤記為 gone。
  - 送出後由面板重新載入清掉。
- 轉送的 `find_forward` 與 `serves`：db 與 Environment 不會互相誤停。
- 前端：任務篩選寫進網址 (`taskQuery`) 的解析，以及任務排序 (`taskValue`)。
- 5bc2e38：
  - miranda 等核准時每個 agent 最多 8 個等待 (`Slot`)；只重試 `RETRY_OPS`，重試時帶同一組參數加 `approval_id`。
  - 拒絕或過期時回錯誤，不執行。
  - `wait_approval` 拒絕 `approval_id` 0。
  - `chat_notified` 只往前推進，不會重複接續。
  - 接續只看回合結束後才決定的核准，有任何一個還在等待時不接續。
- d447dba：
  - miranda 的 `TOOL_BUDGET` (1290 秒) 由測試對照 compose 的 `MCP_TOOL_TIMEOUT`；等待只用剩下的時間，放不進的 op 核准後不自動重試。
  - 自動接續改在獨立 thread；成功後才推進 `notified_approval`，失敗時寫一則對話事件。
  - 使用者停止的回合清除 `last_session`。
  - `ForwardStop.permanent` 分開永久與暫時；`find_forward` 排除永久的。
  - 今日統計改由 `ended_counts` 依顯示時區計算。
- c50a711：
  - oberon `web_update`：
    - 欄位 `deny_unknown_fields`，MR 與 Issue 專用的操作互相拒絕。
    - approve、merge 綁定 HEAD sha；merge 前檢查 `detailed_merge_status`。
    - 刪除留言只限 bot 自己的非系統留言；重跑 pipeline 只限這個 MR 的。
    - label 不存在時拒絕；機密只能設為 true；`create_mr` 檢查分支前綴與既有分支。
  - core：留言與描述先比對秘密再清洗，稽核先寫，結果另記。
  - 追蹤上限每人 200、開啟紀錄 30 天 2000 筆；輪詢遇到 GitLab 錯誤時整次跳過，不誤刪。
- fb9ec86：
  - titania 的 GitLab 路由：寫入為 POST，查詢參數有白名單，更新的 body 上限為 `DOCUMENT_BODY`。
  - 我的 GitLab、追蹤每 60 秒抓取一次。
- 68dff4e：
  - markdown 連結經 `gitlabHref`：只接受 https，或 `gitlab.url` 本身是 http 時在它之下的網址；含帳密的拒絕，`//` 開頭的拒絕。
  - 附件改成「在 GitLab 看 ↗」；連結內不再換參照，不會產生巢狀連結。
  - approve、unapprove、merge 都帶畫面上的 `o.sha`。merge 的確認框列出分支、HEAD、pipeline、未解決的討論、衝突、核准與刪除來源分支。
- a338a84：`seen` 的快取來源是 oberon 概要的結果，`kind`、`project_id`、`iid`、`user_notes_count` 都有。
