# 部署

開發與試用見 [development.md](development.md)。

## Image

[`Containerfile`](../Containerfile) 以 musl 靜態編譯，runtime 為 `scratch`。以 uid 65532 執行，不含 shell 與 GPL 元件。第一次建置要在容器內編譯所有相依套件，耗時較久。

| 內容 | 路徑 | 備註 |
|---|---|---|
| binary | `/portia` | |
| CA 憑證 | `/etc/ssl/certs/ca-certificates.crt` | |
| 設定檔 | `/etc/portia/portia.toml` | 預設為範例設定 |
| 稽核目錄 | `/var/log/portia` | uid 65532 可寫 |

## 建置與執行

Podman、Docker 都可以，`podman` 換成 `docker` 指令相同：

```sh
podman build -f Containerfile -t portia .

podman run -d --name portia -p 8080:8080 \
  -v ./portia.toml:/etc/portia/portia.toml:ro \
  -v portia-audit:/var/log/portia \
  portia
```

最小的 `portia.toml`：

```toml
[server]
public_url = "https://portia.example.internal"

[audit]
dir = "/var/log/portia"

[npm]
mode = "enforce"
allow = ["react", "@company/*"]
```

| 項目 | 方式 |
|---|---|
| 設定 | 掛載到 `/etc/portia/portia.toml`，或以 `PORTIA_CONFIG` 指定 |
| 稽核 | stdout 在容器 log |
| | 檔案要設定 `audit.dir = "/var/log/portia"` 並掛 volume |
| | 實際位置用 `podman volume inspect portia-audit` 查 |
| Log 等級 | `RUST_LOG=debug` |
| 健康檢查 | `GET /healthz` 正常回 200 `ok` |
| | 稽核無法完整寫入時回 503 `audit-degraded`，[恢復的條件](audit-log.md#輸出) |
| | image 內執行 `/portia health` (給 compose 的 healthcheck)，不健康時結束碼不是 0 |
| 查 Claude Code 版本 | image 內執行 `/portia latest <UTC 時間>`，印出該時間之前發佈、可安裝的最新版本 |
| | 固定連 `registry.npmjs.org`，不看白名單與上游設定，不寫稽核 |
| 企業內部 CA | 掛載 CA bundle，並設 `SSL_CERT_FILE` 指向它 |
| 對外 proxy | 支援 `HTTPS_PROXY`、`NO_PROXY` |
| 停止 | SIGTERM 後最多等進行中的請求 8 秒，之後中斷連線 |
| | 再等稽核紀錄寫完，最多 1.5 秒 |
| 除錯 | 只能看 log |
| | 沒有 shell，`exec` 進不去 |

## 上線前檢查

| 項目 | 原因 |
|---|---|
| 設定 [`tls_cert`、`tls_key`](configuration.md#server) 或前面放 TLS reverse proxy | 加密傳輸 |
| 前面放 reverse proxy 時，留意連線與 metadata 的上限以 proxy 的 IP 計算 | 所有客戶端共用[一個來源的份](architecture.md) |
| 設定 [`public_url`](configuration.md#server) | `enforce` 模式必填 |
| `trust_forwarded` 只在有 reverse proxy 時開 | 否則來源 IP 可被偽造 |
| Nexus、Artifactory 的 `hosts` 寫到 repository 路徑 | 見[私有來源](configuration.md#npmnugetpypi) |
| 監控 `/healthz` | 503 代表稽核紀錄寫不進去或已不完整 |
