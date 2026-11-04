# Oberon

Uran System 的 GitLab connector **Oberon**：唯一持有 GitLab bot token 的元件。

> 備註：名稱取自天王星的衛星 Oberon，即《仲夏夜之夢》的精靈王。

| 功能 | 說明 |
|---|---|
| 輪詢 | bot 的 To-Do：MR (指定 reviewer、@bot)、Issue (指派、@bot)；符合白名單的交給 core 寫入 Task List |
| checkout | clone MR (或 Issue 所在專案的預設分支) 到 claim 任務的 agent 的資料夾，並寫入 `CONTEXT.md` |
| comment | 以 bot 身分發出 core 清洗過的留言 (預設 internal note) |
| 部署 | Alpine 加 git，非 root、唯讀根檔案系統、`cap_drop: ALL`；不開 port，只經專用的 egress 連 GitLab |

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 信任邊界、輪詢條件、clone 的防護 |
| [協定](docs/protocol.md) | 與 core 的控制通道 |
| [開發](docs/development.md) | 編譯與測試 |

## 授權

[Apache-2.0](../../LICENSE)
