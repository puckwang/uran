# feature/project-thread-61fosx

## 已確定的決定

- WebUI 加「套用並重啟」按鈕，預設等執行中的回合結束，可改為立即。
- 自動重啟是另外的開關，預設關閉。
- 放寬的 GitLab 設定按下就生效，不另外到終端機確認；`workspace`、`gitlab.url` 維持 `uran confirm`。

## 實作規格

- `core/src/commands/restart.rs`：`Gate` 在等待與進行重啟時不發 `Pass`；所有開始回合的入口先 `enter()`，拿不到就不開始，排入的留在 `tasks.db`。
- 關卡先關、再檢查有沒有回合；`Pass` 放開前算作正在開始的回合，避免檢查與登記之間的空隙。
- 重啟由獨立 process group 的 `<current_exe> start` 進行，環境變數 `URAN_RESTART_RESULT=1` 讓它把結果寫到 `state/restart.json`；新的 daemon 啟動時移除這個變數。
- op `system.restart` 只接受 `{action: wait|now|cancel}`，不接受其他欄位；先寫稽核，寫不進去就拒絕。

## agent 自行決定的細項

- 自動重啟的安靜時間 2 分鐘，每 10 秒檢查。
- 會重建 image、所有服務或執行中的 agent 容器、執行檔換過、有開著的 session、暫時轉送或排定的代核准時不自動重啟；同一份設定只自動試一次。
- 自動重啟不擋新的回合，只在剛好沒有回合時進行。
- 失敗的原因在橫幅顯示 1 小時。
