# feature/project-thread-88r9ee

## 已確定的決定
- [x] `uran start` 建置前比對主機與虛擬機的時鐘，差太多時說明原因與修法，放下一版 (決定卡；另寫入 `docs/cli/README.md`)

## 實作規格
- 門檻 5 分鐘；查詢各有 10 秒時限，查詢花的時間不算誤差
- Podman：`podman info` 確認連到遠端、`podman machine info` 找執行中的 machine、`podman system connection list` 確認它是預設連線，再 `podman machine ssh <名稱> date +%s`；Docker：`docker info` 的 `SystemTime`

## 自行決定的細項
- 只警告，不擋建置：快取命中時不下載，仍可能成功；建置失敗時在錯誤後再說明一次
- 不自動重新啟動虛擬機 (會停掉其他容器)；查不到時間時略過
- 需要建置時才檢查，平常的 `uran start` 不多花時間
