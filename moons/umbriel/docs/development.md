# 開發環境

在本目錄執行。主機不需要 Rust。

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose --profile dev run --rm dev` |
| 建置 image | `podman build -f Containerfile -t umbriel:ci .` |

| 測試 | 內容 |
|---|---|
| `src/` 單元測試 | 名稱與 Host 的比對、錯誤頁的跳脫 |
| `tests/proxy.rs` | 啟動三個 socket、假的 core 與 dev server：header 的改寫、連線重複使用、串流、WebSocket、錯誤頁 |
| | 繞過：偽造與重複的 Host、絕對網址、`CONNECT`、長度有兩種說法的請求 (request smuggling)、搶控制通道 |
| core 的 `tests/protocol.rs` | 以真的 umbriel 走完 core、umbriel、dev server |

`tests/fixtures/` 的 CA 與私鑰只給測試用，產生方式見其中的 README。

修改 `src/`、`Containerfile` 後，新檔案要先 `git add`：`core/build.rs` 只內嵌 git 追蹤的檔案。
