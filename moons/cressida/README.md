# Cressida

[uran](../../README.md) 的套件檢查：比對新舊 lockfile，列出漏洞、惡意套件、授權、剛發佈的版本，以及來源或 hash 不對的套件。只陳述查到的事實，要不要提醒或核准由 core 決定。

使用者的說明見[套件檢查](../../docs/packages.md)。

## 快速開始

```sh
podman build -f Containerfile -t cressida:ci .
podman run -d --name cressida -v cressida-data:/data cressida:ci
echo '{"ecosystem":"npm","name":"lodash"}' | podman exec -i cressida /cressida info
```

第一次啟動先下載約 270 MB 的漏洞資料；下載完成前的結果標明沒有比對漏洞。

## 文件

| 文件 | 內容 |
|---|---|
| [架構](docs/architecture.md) | 流程、資料來源、安全設計 |
| [協定](docs/protocol.md) | `scan`、`info` 的輸入與輸出 |

## 授權

[Apache-2.0](../../LICENSE)。image 內另有 Alpine 套件的 [OSV-Scanner](https://github.com/google/osv-scanner) (Apache-2.0)。
