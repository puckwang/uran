# Oberon

Uran System 的 GitLab 與 GitHub connector。同一個 image 有三種執行方式：`serve` (GitLab，唯一持有 bot token 的元件)、`serve-github` (GitHub App)、`github-fetch` (一次性下載)。

- **輪詢**：bot 的 To-Do，符合白名單的交給 core 寫入 Task List
    - MR：指定 reviewer、@bot
    - Issue：指派、@bot
    - 該類型設定 label 時，另列出帶此 label 的 MR、Issue
- **checkout**：在 claim 任務的 agent 資料夾寫 `CONTEXT.md`
    - MR 另把 repo 交付到 agent 指定的路徑
- `clone`：範圍內專案的預設分支，交付同上
- **comment、review**：以 bot 身分發出 core 清洗過的留言，預設 internal note
    - `reviewed` 送出審查並設定 Reviewed 狀態
    - `approve`、`unapprove`：核准 MR 或撤回
- **push、create_mr**：推送 bot 的分支、開 MR，見 [push](docs/architecture.md#push)
- **mr_info**：查詢 MR 的狀態、建立者與檔案數，供 core 檢查相關 MR
- **serve-github**：GitHub 的 clone、push、開 PR，見 [GitHub](docs/architecture.md#github)
- **github-fetch**：`uran claude add github:…` 時依 commit SHA 取得 github.com 公開 repo 的子目錄，不持有 token，見 [github-fetch](docs/architecture.md#github-fetch)
- **部署**：Alpine 加 git
    - 非 root、唯讀根檔案系統、`cap_drop: ALL`
    - 不開 port，只經各自專用的 egress 連 GitLab 或 GitHub

<!-- -->

- repo 從唯讀 mirror `~/.uran/mirrors` 以 alternates 建立。

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 信任邊界、輪詢條件、checkout 與 push 的防護 |
| [協定](docs/protocol.md#請求) | 與 core 的控制通道：各 op 的參數與結果 |
| [開發](docs/development.md) | 編譯與測試 |

## 授權

[Apache-2.0](../../LICENSE)
