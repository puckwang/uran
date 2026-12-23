# feature/project-thread-9aewj1

## 已確定的決定
- [x] 以單一 Skill 涵蓋調整設定、使用指南、解決問題、故障排除與回報、自我改善 (Puck 2026-12-23：「看是一個 Skill 就足夠是否」；決定卡)
- [x] 加上 `propose_setting` 與唯讀的 `uran_info`，一律由使用者核准 (Puck 2026-12-23 決定卡：「再加 propose_setting」)
- [x] 開始實作，採事後審查 (Puck 2026-12-23 決定卡：「開始實作」)

## 實作規格
- Skill 在 `runtime/skills/uran/`，附上的文件是 `core/src/skill.rs` 的 `DOCS` 白名單；寫到 `build/skills/uran/`，唯讀掛在 `/etc/claude-code/.claude/skills/uran`
- 掛載檢查恰好一筆、唯讀，旁邊不可多出其他 managed Skill；內容納入 agent 容器的 hash
- 核准動作 `setting`：不在 `permits::ACTIONS` 與 `parent_may_approve`；內容存在 `approvals.detail`，套用時在鎖內重讀設定，舊值、新值、放寬與否或清單範圍不同就作廢

## 自行決定的細項
- `permissions.*` 兩個鍵也不能提出，與 `permissions.rules` 一致
- `uran_info` 列出與預設不同、可提出變更的全域設定目前值：清單是整份取代，Agent 需要目前值
- `<主機>:<port>`、萬用網域、使用者暫停的網域不能提出
- 接手過不受信任任務的對話或 session (含已結束的) 不能提出，也看不到設定
- `draft_issue` 擋下設定中的名稱；普通的字 (`main`、`web` 等) 與公開服務不擋
- 附給 Agent 的文件拿掉誘餌檔的位置與假主機
