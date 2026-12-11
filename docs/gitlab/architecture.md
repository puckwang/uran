# GitLab connector 架構

使用方式見 [GitLab](README.md)，agent 的 tool 見 [MCP tool](../mcp-tools.md#gitlab)。

只列跨元件的部分。oberon 內部見 [oberon 架構](../../moons/oberon/docs/architecture.md)，包括輪詢條件、checkout 與 push 的防護。控制通道見 [oberon 協定](../../moons/oberon/docs/protocol.md)，設定見 [configuration.md](configuration.md)。

| 項目 | 設計 |
|---|---|
| 啟用 | `gitlab.enabled = true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| 範圍 | `gitlab.projects`、`groups` 扣掉 `gitlab.exclude`，排除優先 |
| | 所有能力都適用 |
| | core 與 oberon 各檢查一次 |
| 輪詢 | 每 `gitlab.poll_interval` 秒輪詢 bot 的 To-Do |
| | core 確認後才把 To-Do 標為 done，並回覆狀態與固定通知 |
| | 範圍外、類型或觸發關閉、觸發者或建立者不受信任而略過的 To-Do 也標為 done，不累積 |
| | 狀態以 `agent::*` label 表示 |
| | 同一個 MR／Issue 的狀態依序設定，只送最新的；失敗時於 2、10、30 秒後重試，期間有更新的狀態就改送新的 |
| | 固定通知的確認逾時後重送時，最新的留言已是 bot 10 分鐘內的同一則就不再發出 |
| | 同一個 MR／Issue 已有進行中的任務時併入，不另開任務 |
| mirror | 每個專案一個 bare repo `~/.uran/mirrors/<project_id>.git` |
| | oberon 可寫，agent 唯讀，都掛在 `/mirrors` |
| | 編輯容器不掛 |
| | agent 的 repo 以 alternates 借用物件，`origin` 指向它 |
| | 細節見 [oberon 架構](../../moons/oberon/docs/architecture.md#mirror) |
| checkout、clone | repo 的路徑與登記見 [agent 的 repo](configuration.md#agent-的-repo) |
| | 路徑已登記到別的專案時，core 在呼叫 oberon 前拒絕 |
| | git 只在 oberon 私有的 tmpfs 執行 |
| | repo 的 Claude 設定依 `gitlab.repo_claude.keep` 以 sparse-checkout 排除 |
| | 預設排除 `.claude/`、`.mcp.json`、`.claude.json` |
| | 細節見 [oberon 架構](../../moons/oberon/docs/architecture.md#checkout) |
| CONTEXT | `CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md` 的內容與信任規則見 [oberon 架構](../../moons/oberon/docs/architecture.md) |
| clone、link_repo | 不帶任務時，core 建立已 claim 的 `repo` 任務，不經 queued |
| 留言 | `comment`、`review`、`issue_update` 由 core 清洗後，oberon 以 bot 身分發出 |
| | 預設是 internal note，依 `gitlab.comment_visibility` |
| | thread 是公開的而設定為 internal 時，改發新的 internal note |
| | 每項能力受 `gitlab.allow.*` 控制，core 與 oberon 各拒絕一次 |
| reviewed | 以 draft note 送出審查，把 bot 的 reviewer 狀態設為 Reviewed |
| | draft note 不能是 internal |
| | 所以 `gitlab.comment_visibility` 為 internal 時只送固定文字，不送 agent 的內容 |
| approve | 核准綁定 core 取得的 MR HEAD |
| | oberon 送出前確認 MR 仍是同一個 commit |
| 相關 MR | core 檢查每個 MR 的範圍、開啟中、建立者信任、檔案數 |
| | 建立者不在名單且未開 `allow_untrusted_creators` 時拒絕 |
| | 超過 `max_changed_files` 而 `large_mr = skip` 時拒絕 |
| | 重複的 MR 與自己的 MR 拒絕 |
| | 都符合 agent 的 Auto 規則、受信任、沒超過檔案數上限時直接處理 |
| | 否則要核准，不受 `gitlab.approval` 影響 |
| | 核准綁定任務、agent、MR 清單與原因 |
| | 摘要完整列出每個 `路徑!iid`、原因、不受信任與超過上限的標示 |
| | 摘要上限 2000 字元，放不下時拒絕，請 agent 分批請求，不截斷清單 |
| | 核准在每個 MR 都處理成功後才用掉，中途失敗可以同一個核准重試失敗的 MR |
| | 核准後每個 MR 再查一次範圍、狀態、信任、檔案數 |
| | MR 沒有任務時建立已 claim 的任務，沿用發起任務的任務鏈 |
| | 別的 agent 持有時回報持有者，由使用者協調或由持有者 `transfer_task` |
| read_mr | 範圍外的 MR，oberon 只確認 bot 看得到、在設定的 GitLab 之下、未被排除 |
| | core 先請 oberon 把專案 (id 或路徑) 解析成正規的 id，核准綁定 id：同一個專案的不同寫法共用核准，路徑別名繞不過排除 |
| | 上限：描述 12 KiB、每則留言 8 KiB、每行 2 KiB |
| | 清除控制字元，core 標示為不可信 |
| review 用的讀取 | `read_threads`、`mr_versions`、`read_reports` 綁定自己 claim 中的任務 |
| | `read_issue`、`search_code` 只限範圍內 |
| | 上限：每則 8 KiB、每個檔案 32 KiB、合計約 512 KiB |
| | core 再檢查範圍與排除，標示為不可信 |
| resolve_thread | oberon 重新讀取討論串，確認第一則留言是 bot |
| push | 只能推這個 agent 登記的 repo，推到登記的專案 |
| | `id` 可以是自己 claim 中的任何 GitLab 任務 |
| | 目標專案不必是任務的專案，見[已知風險](../security.md#已知風險) |
| | agent repo 的 `objects/info/alternates` 只接受恰為一行 `/mirrors/<數字>.git/objects` |
| | 其中數字要等於推送的專案，該路徑每一層都不是 symlink |
| | 其他 alternates、`http-alternates`、`commondir`、gitfile 一律拒絕 |
| | oberon 在私有 tmpfs 檢查後以 token push，見 [oberon 架構](../../moons/oberon/docs/architecture.md#push) |
| | 已存在且受保護的分支一律拒絕，讀不到 `protected` 時視為受保護 |
| | force push 的核准綁定新的 commit 與被覆蓋的 commit |
| | 別人開的 MR 的來源分支：oberon 回報 `foreign`，每次都要核准 |
| create_mr | 專案有 `uran-agent` label 時加上 |
| 稽核 | core 為 agent 的每個 GitLab tool 呼叫寫 `gitlab`，不含留言內容 |
| | oberon 記錄每個 GitLab API 呼叫：method、不含 query 的路徑、狀態碼、耗時 |
| | 交給 core 寫 `gitlab_api`，見[欄位](../configuration.md#稽核) |
| | 未送出的紀錄最多 2000 筆 |
| | 顯示在 WebUI 主機稽核的「GitLab」類別 |
| 大 MR | oberon 回報變更的檔案數與 HEAD，core 依 `gitlab.mr.max_changed_files`、`large_mr` 判斷 |
| | `ask` 的任務為 `held`：agent 看不到、不能 claim |
| | 固定通知由 core 產生，只含數字 |
| | Task List 先更新，GitLab 的錯誤不會卡住 agent |
