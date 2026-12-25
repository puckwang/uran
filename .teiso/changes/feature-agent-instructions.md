# feature/agent-instructions

## 已確定的決定
- [x] 標示給 AI 的惡意指示，只提醒、不擋 (Puck 2026-12-25 決定卡「照提案做」)

## 實作規格
- [x] `uran-sinks` 新增 `agent` (AI 的設定檔有異動) 與 `prompt` (像寫給 AI 的指示)，中文、英文
- [x] 去掉看不見的字元後再比對一次；測試的路徑也照列
- [x] `prompt` 不附原文，同一行的其他類別也不附
- [x] 核准頁、任務事件、通知、`SINKS.md` 沿用自動掃描

## 自行決定
- [x] 提案的一類拆成兩類：設定檔有異動很常見，指示文字很少見，混在一起會蓋掉後者
- [x] 只改 `CLAUDE.md`、`AGENTS.md` 等說明檔不通知，避免太吵；hook、MCP、Skill 等能執行程式的設定才通知
- [x] 沒有新設定：沿用 `gitlab.static_scan`、`github.static_scan`
- [x] 不收「AI 必須核准」這種敘述句 (在 uran 的 repo 有 11 筆誤報)，只收要求句
