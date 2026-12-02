# 部署

開發與試用請見 [development.md](development.md)。

## Image

[`Containerfile`](../Containerfile) 以 musl 靜態編譯，runtime 為 `scratch`，以 uid 65532 執行，不含 shell 與 GPL 元件。

| 內容 | 路徑 | 備註 |
|---|---|---|
| binary | `/portia` | |
| CA 憑證 | `/etc/ssl/certs/ca-certificates.crt` | |
| 設定檔 | `/etc/portia/portia.toml` | 預設為範例設定 |
| 稽核目錄 | `/var/log/portia` | uid 65532 可寫 |

> 備註：第一次建置需在容器內編譯所有相依套件，耗時較久。

## 建置與執行

Podman、Docker 皆可，以下以 `podman` 為例，換成 `docker` 指令相同。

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

| 項目 | 方式 | 備註 |
|---|---|---|
| 設定 | 掛載到 `/etc/portia/portia.toml`，或以 `PORTIA_CONFIG` 指定 | |
| `public_url` | 填客戶端實際連線的網址 | 對外 port 或網域改變時要跟著改 |
| 稽核檔案 | 設定 `audit.dir = "/var/log/portia"` 並掛 volume | 實際位置用 `podman volume inspect portia-audit` 查 |
| 稽核 stdout | 容器 log 的 stdout；程式 log 在 stderr | |
| Log 等級 | `RUST_LOG=debug` | |
| 健康檢查 | `GET /healthz` 正常回 200 `ok`；稽核無法完整寫入時回 503 `audit-degraded` | |
| 企業內部 CA | 掛載 CA bundle，並設 `SSL_CERT_FILE` 指向它 | |
| 對外 proxy | 支援 `HTTPS_PROXY`、`NO_PROXY` | |
| 停止 | SIGTERM 後等進行中的請求與稽核紀錄寫完 | |
| 除錯 | 只能看 log | image 沒有 shell，`exec` 進不去 |

## 上線前檢查

| 項目 | 原因 |
|---|---|
| 前面放 TLS reverse proxy | 加密傳輸；也補上 header 讀取逾時，portia 本身尚未設定 |
| 設定 `public_url` | `enforce` 模式必填 |
| `trust_forwarded` 只在有 reverse proxy 時開 | 否則來源 IP 可被偽造 |
| Nexus、Artifactory 的 `hosts` 寫到 repository 路徑 | 避免存取同主機其他 repository |
| 監控 `/healthz` | 503 代表稽核紀錄已不完整，需重啟 |
