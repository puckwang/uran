# 測試用 fixture

| 檔案 | 用途 |
|---|---|
| `ca.pem` | 測試用的 CA 憑證 (`tests/server.rs` 的 TLS client 信任它) |
| `localhost.pem`、`localhost.key` | 測試伺服器的 `localhost` 憑證與私鑰 |
| `custom.pem`、`custom.key` | 自訂網域 (`web.hostname`) 測試用的自簽憑證與私鑰 (`uran.home.test`) |
| `artifact.pem`、`artifact.key` | Artifact 專用網域測試用的自簽憑證與私鑰 (`uran-artifact.localhost`) |
| `web/` | 測試用的前端檔案 |

- 只供 `cargo test` 使用；私鑰已公開在 repo，任何人都能用它簽發或冒充。
- 不可把 `ca.pem` 加入 macOS 鑰匙圈或任何系統、瀏覽器的信任清單；不可用在測試以外的地方。
- 實際使用的憑證由 core 在 `~/.uran/tls/` 產生 (`docs/web/README.md`「設定與資料」)。
