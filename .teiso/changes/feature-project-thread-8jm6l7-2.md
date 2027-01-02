# feature/project-thread-8jm6l7 (整理到 CLAUDE.md)

## 已確定的決定

- 整理到 Agent 自己的 `CLAUDE.md`，不含 repo 的與所有 Agent 共用的。

## 實作規格

- MCP tool `tidy_lessons` (`read`、`propose`)，核准動作 `tidy lessons`，由 uran 套用；不能自動核准或代核准。
- 核准綁定提出時 `CLAUDE.md` 的 SHA-256、新的全文與檢討的編號；任一個變了就拒絕。
- 先備份，再寫 `CLAUDE.md`，最後在一個交易中移除檢討；移除失敗時把檔案改回來。檔案已是新的內容時只移除檢討。

## 自行決定的細項

- 由使用者在 Agent 頁按按鈕開始；超過 4,000 字時照原本的方式提醒。
- 整理過的檢討移除，不留兩份：兩份都會載入，多花 token，之後也可能互相矛盾。
- Agent 交出全文，不直接改檔案：核准前看得到差異，也留得下備份。
- 開關沿用 `retro`。
