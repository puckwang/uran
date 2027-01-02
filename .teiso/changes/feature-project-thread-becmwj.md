# feature/project-thread-becmwj

## 已確定的決定

- 支援設定各項自動清理的時間：套件快取、建置快取、Agent 的暫存檔、`fstrim`。

## 實作規格

- 每一項設定「每幾天一次」，0 為不清；由 core daemon 的一個 thread 依序執行，「立即清理」也交給它。
- 狀態存在 `state/cleanup.toml`。第一次看到的項目從現在開始計時。
- 建置快取以記號認出 uran 的：Podman 看 label，BuildKit 看階段的第一個指令與它之後的步驟。

## 自行決定的細項

- 預設 30、30、7、7 天；套件快取滿 10 GB 才清。
- 設定間隔的天數，不設定幾點：電腦可能關著，改成到期後能清時就清。
- 有 session 時不清套件快取；等待時每分鐘再看，失敗一小時後再試。
- 不用 `docker builder prune`：它會清到其他專案的快取。
- `/tmp` 以每一項整個判斷，不刪資料夾裡的部分檔案：Agent 解開的專案少了幾個檔案比整個不見更難查。
- `fstrim` 只用在 Podman machine：Docker Desktop 與 OrbStack 自己會還。
