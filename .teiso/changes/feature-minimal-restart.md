# feature/minimal-restart

## 已確定的決定

- 依設定只重啟必要的服務，避免中斷 Agent。
- 執行中的回合立刻用新設定，包含放寬的，不等回合結束。

## 實作規格

- `daemon.stamp` 多一行 `cold`：不能在執行中換的設定的 hash。只有它相同、binary 與引擎沒變時才直接換上；沒有這一行 (舊版 daemon) 一律重啟。
- 沒有分類的設定預設要重啟：漏列時多重啟一次，而不是沒有生效。
- `uran start` 把設定的 hash 寫進 `state/reload.toml`，daemon 自己重讀 `settings.toml` 與秘密，hash 不符就拒絕。
- 順序：image → 服務 → daemon 換設定。請求端持有啟動鎖，daemon 不再取它。
- 服務的紀錄 (`services.stamp`) 每個選用的服務一行，只重建改變的。

## 自行決定的細項

- WebUI 按「套用」啟動的 `uran start` 不可重啟 daemon：按下後設定又改成要重啟的，回錯誤讓使用者重新決定。
- 執行中的 agent 容器由 daemon 重建，不由 `uran start`：只有 daemon 知道哪些回合正要開始。
- 等 GitLab 寫入：60 秒內只找空檔，之後 60 秒擋下新的，再不行就放棄。
- 換掉的秘密留在比對清單，到 daemon 重啟為止。
