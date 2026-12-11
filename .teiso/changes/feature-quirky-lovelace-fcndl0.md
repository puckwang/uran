# feature/quirky-lovelace-fcndl0

## 已確定的決定
- [x] WebUI 新增「對話」：對 Agent 下指令、即時看輸出、接續下一句；Auto 的執行也成為可接續的對話；任務面板加「立即開始」 (通過 Propose)
- [x] 權限詢問 (Tool 權限的 `ask`) 可以在網頁回答，10 分鐘沒回答視為拒絕 (回覆 Propose 第 1 題：「其餘能幫助到我的功能都先加上去」)
- [x] 不做開機自動啟動 (launchd)；`uran start`、`uran stop` 由使用者在終端機執行 (回覆 Propose 第 2 題：「我可以接受自己執行 start stop」)
- [x] 網頁不提供「套用設定」與「重建 image」，改完設定仍以 `uran start` 套用 (回覆 Propose 第 3 題，同上)
- [x] `uran package upstream`、`uran repo remove`、`uran config migrate` 搬到 WebUI (回覆 Propose 第 4 題)
- [x] 對話頁顯示 repo 的 diff：core 在容器內以 agent 身分執行 `git diff`，唯讀 (回覆 Propose 第 5 題)
- [x] 功能一次開放、之後再收緊，不分批逐步開放，避免漏掉 (對話：「先開放再收緊，避免逐步開放漏掉」)
- [x] 審查模式：事前審查 (回覆提問：「兩個問題照你建議」)
- [x] 只有部分高敏感的設定與操作維持只在 CLI：`uran confirm` (workspace、`gitlab.url`)、WebUI 與 db 密碼、`uran web cert`、唯讀的鍵 (`web.enabled`、`web.port`、`web.hostname`、`web.user`、`agent.apt_packages`)、刪除 Secret、從主機路徑加入 skill；「先開放」不包含這些。`web.idle_minutes`、`web.max_hours`、`web.chat_minutes` 可在 WebUI 直接改，延長 `web.chat_minutes` 不另外確認 (回覆提問，同上；對話：「只有部分 web 高敏感設定才只能在 CLI 改」「不用要求確認」；已在 `docs/web/README.md`「設定」「權限」、`docs/security.md`)
- [x] 對話頁的畫面照示意圖：左側清單與右側對話並排；tool 呼叫預設收合；導覽的「對話」放在 Agent 與 Auto 之間，有待回答的權限詢問時顯示數字 (看過示意圖：「畫面暫時沒問題」)
- [x] 對話紀錄這次不加密，維持 0600 與存入前遮蔽秘密；「靜態資料加密」記進 Roadmap，範圍含對話紀錄與其他敏感資料 (對話：「或者也包含一些敏感資料？先寄到 roadmap」；已寫入 `docs/roadmap.md`)
- [x] 新對話同 Claude 網頁版：不開對話框，在對話頁直接輸入第一句、輸入框下方選 Agent；Enter 送出、Shift+Enter 換行；以頭像顏色與名稱區分 Agent (對話：「對話畫面仿照 Claude 網頁版對話操作流程，也在畫面上可以方便的區分是哪個 Agent」)
- [x] 開始對話時不再說明 Agent 在 Environment 的容器內執行 (對話：「不用在畫面再說明一次 Agent 會在環境跑之類的，這應該本來就要知道」)
- [x] 等待確認的設定遷移放在待處理 (鈴鐺) 套用，設定頁不顯示 (對話：「設定遷移確認應該放在待處理 (右上)」)
- [x] 對話另設每回合的時限 `web.chat_minutes`，預設 300 分鐘；Auto 仍用 Agent 的 `task_minutes` (對話：「對話另設時限，預設 300 分鐘」)
- [x] 等使用者回答權限詢問的時間不計入對話的時限 (對話：「認同」)

## 實作規格
- 對話 id：小寫 UUID v4，同時是 claude 的 `--session-id`；與 16 個 hex 的 `URAN_SESSION` 是兩個值，每回合各產生一個新的 `URAN_SESSION`
- `tasks.db` 新表 `chats`：`id`、`agent`、`environment`、`origin` (`web`、`auto`)、`state`、`task_id`、`title` (第一句的前 200 個字元或任務標題)、`turn` (從 1 起)、`bytes`、`created`、`updated`；`auto_runs` 加 `chat_id`
- 事件檔：`~/.uran/state/chats/<id>.jsonl`，0600，目錄 0700，不跟隨 symlink；每行 `{seq, ts, turn, kind, …}`，`kind` 為 `user`、`text`、`tool_use`、`tool_result`、`permit` (詢問與回答，`allow` 為 `null`、`true`、`false`)、`turn_end`
- 事件來源：`claude -p --output-format stream-json --verbose` 的 stdout 逐行解析；只取 `assistant` 的 `text`、`tool_use`，`user` 的 `tool_result`，以及 `result`；`thinking` 與不認得的型別丟棄；解析失敗的行丟棄並在 `daemon.log` 記一次
- 存入前：遮蔽秘密 (`Masker`)、控制字元換掉、單一事件截到 64 KiB 並標 `truncated`
- 回合的指令：沿用 Auto 的 `timeout -k 30s <分鐘*60*(可回答權限詢問的回合為 2，其他 1)+寬限>s claude --settings … [LSP] [plugin] [--model]`，再加 `--output-format stream-json --verbose`、claude 的 session 還沒建立 (沒看到 stream-json 的 `system` `init`) 時 `--session-id <id>`，建立後 `--resume <id>`、`-p <提示>`
- 提示一律以 `[uran chat <URAN_SESSION> <agent>…]` 的標記開頭，使用者的文字接在後面：參數不會以 `-` 開頭
- 可回答權限詢問的回合 (`web` 來源、且不是不受信任的任務與它留下的對話) 加 `--permission-prompt-tool mcp__uran__permission_prompt`；其他回合不加，`ask` 維持拒絕
- session 紀錄的種類：新對話為 `chat`，立即開始與 Auto 為 `auto`；觸發者限制把 `chat` 視為互動 session
- 權限詢問不讓 core 的請求卡住：miranda 的 tool 先呼叫 `permit_ask` 取得 `request_id`，再每秒呼叫 `permit_poll`，直到有答案或 core 回逾時；等待中的詢問只在 daemon 的記憶體
- `permit_ask` 的檢查順序：`URAN_SESSION` 是主機紀錄中執行中的 `web` 回合 → 來源 IP 是該 Environment 的固定 IP → 這段對話沒有等待中的詢問；任一不符回拒絕，不建立詢問
- tool 的回覆：允許 `{"behavior":"allow","updatedInput":<原輸入>}`，拒絕 `{"behavior":"deny","message":…}`；不修改輸入
- 回答以 `request_id` 對應等待中的詢問；`sha256(chat_id ‖ turn ‖ tool_name ‖ 正規化的輸入 JSON)` 只記在稽核的 `bind_sha256`
- `chats.diff`：沿用 checklist `gen` 在容器內執行 `git diff` 的函式，對 `HEAD`、帶 3 行上下文，含未追蹤的檔案
- 保留：daemon 每小時清一次；先把 30 天沒有活動的 `idle`、`failed` 改為 `closed`，再刪 `closed` 滿 30 天的，合計仍 > 2 GiB 時依 `updated` 由舊到新刪 `closed`，仍超過再刪 `idle`、`failed` (回合進行中的不刪)
- op 分類：`chats.start`、`chats.send` 新類別，每分鐘 20；`chats.diff` 歸啟動容器的讀取，每分鐘 30；`upstreams.add` 歸 Secret 寫入；其餘依讀取、寫入
- 前端：新頁 `pages/Chats.tsx`，事件的顯示邏輯放 `lib/chat.ts` 並有 vitest；設定頁新增的每個欄位都有 ⓘ 說明
- 測試：core 的整合測試以假的 `claude` (shell script，輸出固定的 stream-json) 驗證回合、接續、停止、逾時；`protocol.rs` 加 miranda 的權限詢問來回；繞過測試見各任務

- 回合的時限：`web` 回合用 `web.chat_minutes`，`auto` 回合用 Agent 的 `auto.task_minutes`；daemon 以「經過時間 − 已回答與正在等的權限詢問」比對，扣除的合計最多等於時限 (`auto` 為 0)，逾時沒回答的等待計入

## 自行決定的細項
- 對話的時限放在 `[web]` (只有 WebUI 開始對話)，範圍 1..=1440 (同 Auto 的最長期間)；延長是放寬 (`--yes`，稽核記 loosening)，下一個回合生效不用 `uran start`
- 不受信任的任務 (立即開始、接續它留下的對話) 與 Auto 一樣不開權限詢問 (`ask` 一律拒絕)：被注入的 agent 不能藉詢問要使用者放行；時限仍用 `web.chat_minutes`
- 權限詢問的稽核分成 `input_sha256` (畫面顯示的完整輸入 hash) 與 `bind_sha256` (綁定 hash)，`permit_expired` 也記 `input_sha256`
- 不計入的等待最多等於時限本身、逾時沒回答的計入：避免 agent 反覆發出沒人回答的權限詢問而無限延長；容器內的 `timeout` 因此放寬為時限的兩倍
- 這個功能在文件、op、API、CLI 都叫「對話」(`chats.*`、`/api/chats`、`uran chat`)，不叫 session，避免與 `uran agent` 的 session、網頁登入的 session 混淆；Propose 寫的是 `sessions.*`、`uran session`
- 被使用者停止的回合，對話回到 `idle` 而不是 `failed` (Propose 寫 `failed`)
- 新增上限：在 WebUI 開始的未結束對話 200 段 (Auto 的不算，由 30 天清理關閉)；開始與送出每分鐘 20 次
- 已在 Claude Code 2.1.341 實測 (主機外的容器，非 agent image)：`claude -p --session-id <id> --permission-prompt-tool mcp__<server>__<tool> --output-format stream-json --verbose` 遇到 `ask` 規則時呼叫該 tool，參數為 `tool_name`、`input`、`tool_use_id`；回 `{"behavior":"allow","updatedInput":…}` 就執行，回 `{"behavior":"deny","message":…}` 就不執行；下一個程序以 `--resume <id>` 接續時記得上一回合。agent image 內還要再測一次
- 對話的 API 用固定路徑、id 放在 body 或查詢參數 (`/api/chats/send {id, text}` 等)，不用 `/api/chats/{id}/send`：titania 的路由表只有數字 id 的樣板
- Auto 的每次執行也走對話的執行機制 (`chat::begin`)，`auto.log` 只記開始與結束；「立即開始」的執行由 Auto 接手 (結束時同樣更新任務)
- `uran chat stop`：CLI 在 `~/.uran/state/chats/<id>.stop` 建立停止要求，daemon 每秒檢查後停止並刪除；新回合開始前清掉舊的要求；15 秒內沒停止時錯誤
- `repos.remove` 的路徑以位元組完全相等比對登記的路徑 (CLI 不分大小寫)，稽核 `repo` 先寫
- `migrations.apply` 不停止 daemon (CLI 會停止)：網頁回覆後提示下次 `uran start` 生效
- 「變更」的 repo 選單：先用總覽 (`/api/dashboard`) 的 `repos` 篩出這個 Agent 的，讀到 diff 後以 `chats.diff` 回傳的清單為準 (沒有另開只列 repo 的 API)
- `#/chats` 沒有指定 id 時，開最早到期的權限詢問那段，沒有就開最近的一段 (鈴鐺的「回答」靠這個)
- 對話事件的訂閱帶 `after=<最後 seq>`，每有新事件串流重連一次 (50 ms 合併)；先維持，負載有問題時改為只訂閱 `/api/chats` 再 GET 事件
- 回合結束的用量取 stream-json `result.usage` 的 `input_tokens`、`output_tokens`，存進 `turn_end` 事件
- 對話清單可收合、分隔線可拖拉 (180–560px) 與用鍵盤 ←→ 調寬，存在 localStorage；收合時對話與 diff 佔滿寬度。總覽的側邊欄已有 50% 切換，不改
- repo 登記放在 Agent 頁的「負責的 Repository」(使用者：「改放到 Agent 頁不就好了？然後寫『負責的 Repository』」)，以總覽的 `repos` 為來源，路徑經遮蔽與截斷 (300)；被遮蔽或超過 300 的路徑刪除會被拒絕，改用 `uran repo remove`。不為此另開不遮蔽的 op
- 私有 registry 的移除一律先確認 (CLI 只在放寬時要 `--yes`)，放寬時用 danger 樣式
- 待處理的設定遷移不能略過 (處理後才消失)，與誘餌檔、條款風險相同
