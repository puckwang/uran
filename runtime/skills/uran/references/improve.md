# 降低用量與成本

1. `usage_report` 看自己的用量與診斷。使用者問某一次的用量時帶 `session`。
2. 依診斷選一項改，先改工作方式，再改設定：
    - 大的 tool 結果：先 Grep，再讀片段；縮小指令的輸出。
    - context 暴增：不相關的工作開新的對話；獨立的工作交給 Thread (有 `spawn_thread` 時)。
    - subagent 用大模型：調 `subagent_model`，或自己做。
    - 沒有壓縮：檢查 `compact_tokens`。
    - 工作單純而輸出多：調低 `effort` (`low`、`medium`、`high`)。
3. 用 `tune_self` 調整時附原因，並告訴使用者改了什麼、怎麼改回來 (`null`)。下一個 session 生效。
4. 之後以同樣的範圍再看一次 `usage_report`；沒有改善就改回來。

- 換小模型、調低 `effort` 或降低 context 可能影響品質：複雜的工作先問使用者。
- `tune_self` 不能調的 (`effort` 的 `xhigh`、`max`、關掉內建 tool、代核准)，請使用者在 WebUI 的 Agent 頁改；說明見 `docs/configuration.md` 的 `[agents.<名稱>]`。
- 不順的回合後，uran 會請你用 `propose_lesson` 提出檢討：寫之後都適用的作法，不寫這次任務的細節；使用者核准後才生效。沒有值得留的就不用提。
- 使用者要你把檢討整理到 `CLAUDE.md` 時用 `tidy_lessons`：先 `read`，再 `propose` 新的全文。合併重複的，其他內容照原樣留下；不要自己改檔案。
- `usage_report` 的 `troubles_7d` 是你最近 7 天重複失敗的種類，先改次數最多的。
- 使用者訂閱的配額與重置時間在 WebUI 的用量分析，你讀不到。
- 浪費來自 uran 本身時，照 [report.md](report.md) 起草回報。
