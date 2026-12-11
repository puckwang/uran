# 架構

## 資料流

| 來源 | 接收端 | 協定 | 寫入 | 可連線者 |
|---|---|---|---|---|
| agent 容器的 Claude Code | `telemetry` | OTLP/HTTP `:4318` | volume `audit-claude` → `claude/claude.jsonl` | agent |
| Ariel 的 Squid | `egress`，主機名稱 `audit.invalid` | TCP `:5140`，一行一筆 | volume `audit-egress` → `egress/egress.jsonl` | 只有 egress |
| Portia | 不經 collector | — | Portia 自己寫 `portia-audit` volume | — |

- 接收端的設定是 `config/telemetry.yaml` 與 `config/egress.yaml`。
- 報表 `prospero report` 唯讀掛載稽核 volume，uran 另掛 Portia 的 `portia-audit`。
- 報表容器為 `network_mode: none`。
- 來源目錄不存在或 worker 稽核傳輸不完整時，報表會明示，不當作「沒有紀錄」。

## 安全設計

| 項目 | 做法 |
|---|---|
| 刪改紀錄 | volume 只掛給 collector 與報表 |
| | agent 只能透過 OTLP 送出新事件 |
| 兩個接收端互不影響 | 各自一個 volume |
| | telemetry 被攻破或被灌資料，也寫不到 egress 紀錄 |
| 灌資料塞滿磁碟 | telemetry 單一請求 ≤ 512 KiB |
| | telemetry 總量 ≤ 約 5 GB，見[輪替](configuration.md#collector) |
| | egress 不設上限 |
| 偽造網站紀錄 | Squid log 接收端只接 egress 所在的 network，agent 連不到 |
| 關閉 Claude Code telemetry | 設定寫在 uran 提供的唯讀 managed-settings `env` |
| | 實測 shell `export` 與專案 `.claude/settings.json` 都無法關閉或改送他處 |
| 終端機注入 | 輸出前清除 C0、DEL、C1 控制字元、零寬字元與行分隔 |
| | 輸出前清除 bidi 控制：U+202A–U+202E、U+2066–U+2069 |
| | Markdown 跳脫 `\` 與 `\|` |
| | JSON 改寫為 `\uXXXX` |
| 網址內容 | 只記 host，不輸出可能含 token 的路徑、query 與 userinfo |
| | 適用於 Squid 的目的地網址，以及 tool 參數與 prompt 中的網址 |
| 讀檔錯誤 | 權限等錯誤直接報錯，exit 2 |
| | 不是 UTF-8 的行計入「無法解析」，不吞掉後續紀錄 |
| 執行身分 | collector image 以 uid 10001 執行、唯讀根檔案系統、`cap_drop: ALL` |
| 對外連線 | collector 與報表都不對外連線 |
| | health_check 只綁 `127.0.0.1` |
| 報表資源 | 參數最多保留 4096 字 |
| | 最後修改早於查詢區間的檔案不讀 |
| 逐筆紀錄 `records` | 篩選與分頁在報表程式內做，參數規則嚴格，見[設定](configuration.md#逐筆紀錄-webui) |
| | 不輸出 prompt |
| worker 稽核 | 不掛 volume，只由 stdin 讀入，參數為 `--worker-stdin` |
| | 目前 uran 不傳入 |
| | 只採用 `source=worker` 的行 |
| | 輸出前同樣清除控制字元 |
| | 大小上限與結尾行驗證見[稽核紀錄](audit-log.md#uran-worker-稽核) |
| 敏感內容 | prompt 與 tool 參數以明文保存在稽核 volume |
| | tool 參數含 Write 寫入的內容、指令中的字面 token |
| | 報表預設不顯示 prompt |

## 已知限制

| 限制 | 說明 |
|---|---|
| agent 可偽造 Claude 事件或灌資料 | OTLP 端點對 agent 開放，可送出假事件 |
| | `uran.project` 也可填成其他專案 |
| | 無法直接刪改既有紀錄 |
| | 可大量灌資料，讓較舊的 Claude 事件被輪替刪除，上限約 5 GB |
| | 分析時以 `session.id` 與 Squid、Portia 紀錄交叉比對 |
| | egress 與 Portia 紀錄不受影響 |
| collector 當掉時 | Squid 會重連並補送，中斷當下的一筆可能遺失 |
| | Claude Code 事件在 collector 不可用期間遺失 |
| 磁碟真的滿了 | collector 寫入失敗只記 log |
| | Squid 無法偵測，仍放行 |
| | 請監控主機或 VM 磁碟 |
| 只看得到 host | Ariel 不做 TLS 攔截，看不到網址、header、body |
