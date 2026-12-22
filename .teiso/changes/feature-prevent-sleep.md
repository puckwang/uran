# feature/prevent-sleep

## 已確定的決定
- [x] 工作中才阻止休眠：Agent 執行中或手機遠端控制開著時不休眠，結束後恢復；可在設定關閉 (Puck 2026-12-23 決定卡)

## 實作規格
- [x] core daemon 每 10 秒檢查，有工作時持有 `/usr/bin/caffeinate -i -w <daemon pid>`，沒有新的套件與端點
- [x] 對話與任務的回合看 daemon 自己的狀態 (含啟動容器)；互動 session 看 hook 回報與 Claude Code 的 session 紀錄的修改時間；其他種類的 session 執行期間都算 (合併 `feature/mobile-remote` 後，`remote` session 直接適用)

## 自行決定
- [x] 設定 `agent.prevent_sleep` 預設開啟，開關都不算放寬
- [x] 回合等使用者回答權限詢問時也算：10 分鐘後自動拒絕並繼續，平行的 subagent 也還在執行
- [x] `uran agent` 的終端機最近 30 分鐘 (比最久的 tool 長) 有動作才算，忘了關的終端機不會一直不休眠
- [x] 放開前多留 2 分鐘，涵蓋回合之間的空檔
- [x] 不用 `-s`、`-d`：不影響螢幕關閉與使用者自己選的休眠
- [x] Linux 不處理
- [x] 啟動容器也算工作中，但失敗後 90 秒內的重試不算：一直起不來的容器不會讓電腦一直不休眠
- [x] 不處理 (寫進文件)：接續 WebUI 對話或在子資料夾開的終端機，閒置 30 分鐘後第一個 tool 執行期間不算；分不出是誰寫的紀錄，寧可照常休眠
