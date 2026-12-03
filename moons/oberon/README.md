# Oberon

Uran System 的 GitLab connector：唯一持有 GitLab bot token 的元件。

| 功能 | 說明 |
|---|---|
| 輪詢 | bot 的 To-Do：MR (指定 reviewer、@bot)、Issue (指派、@bot)；符合白名單的交給 core 寫入 Task List |
| checkout、clone | 在 claim 任務的 agent 的資料夾寫入 `CONTEXT.md`；MR 另把 repo、`clone` 把範圍內專案的預設分支交付到 agent 指定的路徑：從唯讀 mirror (`~/.uran/mirrors`) 以 alternates 建立 |
| comment、review | 以 bot 身分發出 core 清洗過的留言 (預設 internal note)；`reviewed` 送出審查並設定 Reviewed 狀態 |
| mr_info | 查詢 MR 的狀態、建立者與檔案數，供 core 檢查相關 MR |
| 部署 | Alpine 加 git，非 root、唯讀根檔案系統、`cap_drop: ALL`；不開 port，只經專用的 egress 連 GitLab |

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 信任邊界、輪詢條件、checkout 與 push 的防護 |
| [協定](docs/protocol.md#請求) | 與 core 的控制通道 (各 op 的參數與結果) |
| [開發](docs/development.md) | 編譯與測試 |

## 授權

[Apache-2.0](../../LICENSE)
