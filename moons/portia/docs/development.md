# 開發環境

開發、測試、試用都在容器內進行，主機只需要 Podman 或 Docker。設定見 [`compose.yml`](../compose.yml)。以下以 `podman compose` 為例，換成 `docker compose` 相同。

## 服務

| 服務 | profile | 用途 |
|---|---|---|
| `portia` | 預設 | proxy 本體，使用 [`config/portia.dev.toml`](../config/portia.dev.toml) |
| | | 對外 port 8080 |
| `dev` | `dev` | Rust 工具鏈，掛載原始碼，用來編譯與測試 |
| `npm`、`pip` | `smoke` | 經 portia 實際安裝套件的冒煙測試 |

## 常用指令

| 目的 | 指令 |
|---|---|
| 啟動 portia、修改程式後重建 | `podman compose up -d --build portia` |
| 看稽核紀錄與 log | `podman compose logs -f portia` |
| 跑測試 | `podman compose run --rm dev` |
| 格式與 lint 檢查 | `podman compose run --rm dev sh -c "rustup component add rustfmt clippy && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings"` |
| npm 冒煙測試 | `podman compose run --rm npm` |
| pip 冒煙測試 | `podman compose run --rm pip` |
| 停止並保留資料 | `podman compose down` |
| 停止並清除 volume | `podman compose down -v` |

冒煙測試前要先啟動 portia。image 內沒有 shell，無法設定 healthcheck，`depends_on` 無法等待就緒。

## 從主機試用

portia 啟動後，主機上的工具可直接連 `http://localhost:8080`：

```sh
npm install lodash --registry http://localhost:8080/npm/
pip install requests --index-url http://localhost:8080/pypi/simple/
curl localhost:8080/healthz
```

dotnet 見[客戶端設定](configuration.md#客戶端設定)。

## 試用 enforce 模式

| # | 步驟 |
|---|---|
| 1 | 先以 record 模式安裝一輪，用[常用查詢](audit-log.md#常用查詢)列出用到的套件 |
| 2 | 在 `config/portia.dev.toml` 加上 `[server]` 的 `public_url = "http://localhost:8080"` |
| 3 | 把要測試的生態系改為 `mode = "enforce"`，並填入 `allow` |
| 4 | `podman compose restart portia` |
| 5 | 從主機安裝，不在白名單的套件會得到 403 |

設定 `public_url` 後，回應中的網址都指向 `localhost:8080`。compose 內的冒煙測試容器連不到，只能從主機測試。

## 稽核檔案

image 沒有 shell，要看檔案得借用其他有 shell 的容器掛載同一個 volume：

| 目的 | 指令 |
|---|---|
| 查 volume 位置 | `podman volume inspect uran-portia_audit` |
| 不經 shell 讀檔 | `podman compose run --rm -v uran-portia_audit:/audit:ro --entrypoint cat npm /audit/audit-YYYY-MM-DD.jsonl` |
