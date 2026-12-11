# feature/gitlab

自 `feature/quirky-lovelace-fcndl0` (9d0688c) 分出。

## 已確定的決定
- [ ] 完成序列與頂端列的已完成、已失敗以任務結束為準，含 `uran agent`、對話完成的任務 (使用者回報「如果不是 Auto 完成 Task，畫面不會顯示在完成」)
- [ ] 核准後不用使用者通知 agent：miranda 等核准結果並自動帶 `approval_id` 重試；WebUI 對話在核准後自動接續 (使用者：「核准了不需要再自己通知 Agent」)
- [ ] 自動等核准上限 10 分鐘，之後回 `pending_approval`，agent 可呼叫 `wait_approval` 再等 (回覆 Propose 第 4 題：「可」)
- [ ] Auto 等核准的時間計入任務時限 (回覆 Propose 第 5 題：「可」)
- [ ] 新增 WebUI 的 GitLab 頁：MR、Issue、討論的讀取與更新，可指派給 Agent (使用者：「開發者可以直接在這個平台對 gitlab 的 MR, Issue, 留言做 Read / Update」)
- [ ] GitLab 頁的更新以 bot 帳號發出；使用者目前的 bot token 是自己的帳號 (回覆 Propose 第 1 題：「先暫時用 Bot，雖然目前都還是用我的帳號」)
- [ ] GitLab 頁的範圍與 agent 相同：`gitlab` 的範圍扣掉 `gitlab.exclude` (回覆 Propose 第 2 題：「相同」)
- [ ] GitLab 頁可做的更新要涵蓋多一點，不只建議的留言、label、關閉、標題描述、reviewer、assignee (回覆 Propose 第 3 題：「建議涵蓋多一點」)
- [ ] 總覽要有 GitLab 的 widget，方便工作時使用 (使用者：「uran 就是我的個人 deck」)
- [ ] 支援 markdown；圖片與其他 GitLab 的網址連回 GitLab 看 (使用者：「圖片或其他 gitlab URL 的，可回 gitlab 看」)
- [ ] GitLab 頁的樣式參考 GitLab 原本的樣式；總覽 widget 點開後也要能看到完整內容 (使用者：「參考一下原本 gitlab 的樣式」「Widget 也希望可以看到完整內容」)
- [ ] 「我的 GitLab」的「我」暫時就是 bot 帳號 (`gitlab.bot_username`)，不新增設定；之後再區分 bot 與使用者本人，記入 Roadmap (回覆 Propose 第三輪第 1 題：「先暫時用 Bot，未來在區分」)
- [ ] Merge 只開放給使用者在 WebUI 操作，agent 仍不能 merge；只在 GitLab 回報可以 merge 時開放，確認時列出 pipeline、未解決的討論與衝突，綁定畫面上的 HEAD commit (回覆 Propose 第三輪：「只由使用者在 WebUI 操作時開放 Merge」)
- [ ] 追蹤的項目存在 `tasks.db`，每個 WebUI 使用者最多 200 項，daemon 每 2 分鐘經 oberon 查新動態 (回覆 Propose 第三輪：「可以」)
- [ ] 審查模式：事前審查 (沿用 feature/quirky-lovelace-fcndl0；Puck 同意 force-push 後接著 amend 文件，未另外指定)

## 自行決定的細項
- 機密 Issue 在 GitLab 頁同樣不列出、不能讀寫，與 agent 相同；設為機密後 uran 不再列出 (保守一方，待 Puck 確認)
- 「提到我」取自 bot 的 GitLab To-Do (`mentioned`、`directly_addressed`，含 oberon 已標為 done 的)，最近 30 天
- Merge 的選項只有 squash；merge 後是否刪除來源分支照 MR 原本的設定，uran 不提供改動 (維持「不做刪除分支」)；不提供「pipeline 成功後 merge」，因為只在 `mergeable` 時開放
- WebUI 的留言照 agent 的規則清洗 (秘密比對、quick actions)，但不受 `gitlab.allow.*`、`gitlab.comment_any` 限制
- `resolve` 不限 bot 的討論串 (agent 的 `resolve_thread` 仍只限 bot 的)；`delete_note` 只限 bot 的留言
- 上限：寫入每分鐘 30 次、讀取每分鐘 120 次、清單與詳細快取 15 秒、開啟紀錄保存 30 天最多 2000 筆、「我的 GitLab」每分頁 50 筆、訂閱間隔 60 秒
- 等核准：miranda 每個 agent 同時等待最多 8 個呼叫；重試後再得到 `pending_approval` 不再等；miranda 重啟時中斷，agent 以 `approval_status`、`wait_approval` 接續
- 核准後自動接續的訊息：`[uran] 核准 #<id> (<類型>) 已核准，請繼續。` 或 `…已拒絕。`；同一回合多個核准時最後一個決定後送一次
- approve、merge、設為機密列為放寬的操作，稽核記 `loosening: true`

## 實作規格
- 完成序列：`auto.status` 新增 `finished`，最近結束 (`done`、`failed`、`cancelled`) 的 100 個任務，依結束時間新的在前；來源判斷順序：有 `auto_runs` 的為 `auto`，有 `chats.task_id` 的為 `chat`，其他為 `session`；Auto 執行沒有結束任務的 (重新排入、daemon 停止) 以執行列出
- 等核准：`approvals` 加 `session` 欄 (建立核准時記下請求的 `X-Uran-Session`，只記第一次)；不新增 core 的 op：miranda 的 `wait_approval` 與等待都以既有的 `approval_status` 每秒查詢 (同一個 agent 的核准才查得到)
- 核准後自動接續：`chats` 加 `last_session` (回合開始時記下) 與 `notified_approval`；daemon 的對話 thread 每 3 秒檢查 `idle`、`failed` 對話最後一個回合的核准：沒有 pending、且有回合結束 (`updated_ms`) 之後才決定 (不含 expired) 的，先把 `notified_approval` 推到最大的編號再送出下一句 (稽核 `chat action: auto_continue`)
- GitLab 頁：core 模組 `web_gitlab.rs`；oberon 新請求放在 `control.rs` 分派、GitLab API 在新模組 `web.rs` (oberon)；`tasks.db` 新表 `gitlab_watch (project_id, kind, iid, added_ms, state_json, news, news_ms)`、`gitlab_seen (project_id, kind, iid, seen_ms, state_json)`
- GitLab 專用 markdown：沿用 `markdown.tsx` 的 token 轉 React 元素，另加參數：基準網址 (`gitlab.url` + 專案路徑)，圖片 token 轉成「在 GitLab 看 ↗」連結
