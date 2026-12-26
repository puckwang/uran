# feature/project-thread-8ugiut

## 已確定的決定
- [x] `docs/quickstart.md` 改為以 WebUI 對話為主，並介紹指揮 (專案聊天 2026-12-26)
- [x] quickstart 與 README 放 WebUI 截圖 (專案聊天 2026-12-26)
- [x] README 加上 Features，五項為隔離、權控、安全、整合、指揮；指揮的英文是 Coordinator (專案聊天 2026-12-26)
- [x] 先寫中文，經 concise 與 write-docs 後再翻成英文 (專案聊天 2026-12-26)

## 實作規格
- 截圖放 `docs/assets/screenshots/`，只用假資料
- 截圖共五個畫面：`hero` (淺色與深色)、`chat`、`coordinator`、`approvals`、`audit`
- 以前端 E2E 的假伺服器加上示範資料拍攝，不是執行中的 uran

## 自行決定的細項
- 英文 quickstart 是 `docs/quickstart.en.md`；WebUI 只有中文，畫面文字照原文寫並附英文
- README 的「防護」表併入 Features
- 詞彙表在 `docs/architecture.md` 的「名詞」加英文欄，不另開檔案
