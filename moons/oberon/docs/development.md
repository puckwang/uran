# 開發環境

| 目的 | 指令 |
|---|---|
| 測試 | `cargo test --locked` (或 `podman compose --profile dev run --rm dev`) |
| image | `podman build -f Containerfile -t oberon:ci .` |
| 啟動檢查 | `podman run -d --name oberon --read-only --tmpfs /tmp --cap-drop ALL oberon:ci`，再 `podman exec oberon /oberon health` |

| 測試 | 內容 |
|---|---|
| `src/` 單元測試 | 設定驗證 (網址、token、白名單)、To-Do 條件、repo 路徑 (symlink、路徑穿越、絕對路徑)、mirror (不 gc、被竄改的 mirror)、push 的 alternates (多行、相對路徑、`../`、workspace、`/tmp`、symlink 的 mirror、nested alternates、http-alternates、commondir、gitfile)、移除 Claude 設定、`CONTEXT.md` 的標記、git 參數、時間 (以 `date -u` 驗算) |
| `tests/gitlab.rs` | wiremock：輪詢與權限、redirect 不跟隨、token 不出現在錯誤、外部 repo 網址拒絕、控制通道 (init、comment、`mr_info`、`reviewed`、事件、超過上限)；mirror 與 agent repo 的交付 (wiremock 以 dumb HTTP 提供上游：建立、已存在、拒絕其他 repo) |
| `tests/git.rs` | 本機上游：憑證不寫入 `.git/config`、repo 內的 symlink 不會變成 symlink、只允許指定協定、sparse-checkout |

## 跨程序與端到端測試

執行方式見[根目錄的開發文件](../../../docs/development.md#整合測試)。oberon 提供：

| 項目 | 說明 |
|---|---|
| `examples/fake_gitlab.rs` | 假 GitLab：REST API (oberon 用到的部分)、`git http-backend` 提供 git smart HTTP、`GET /__log` 記錄寫入請求。只給測試：不在 `src/`、不內嵌進 uran、正式 image 不包含 |
| feature `insecure-test-transport` | 預設關閉。啟用且 `OBERON_INSECURE_TEST_TRANSPORT=1` 時接受 http 的 GitLab；正式 image 的 `cargo build` 不帶任何 feature，有測試檢查 `Containerfile` 與預設 feature |
