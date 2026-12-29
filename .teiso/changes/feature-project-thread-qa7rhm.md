# feature/project-thread-qa7rhm

## 已確定的決定

- 三項低風險都修：轉送的 Host 檢查、`settings.json` 的 `env` 會送到跟著的主機 (寫明)、不必信任遠端的 CA (使用者 12-30「可都修，盡量少 PR」)
- worker 重開機後等 manager 解鎖，金鑰不寫進它的硬碟；另有復原碼
- 只加密 Secret、機密檔案、token 與私鑰。對話、`tasks.db`、PostgreSQL 不由 uran 加密；送進容器的內容維持明文，寫進已知風險 (使用者 12-30「先加密一些機密資料就好，送進 podman 就先不加密」)

## 實作規格

- `core/src/vault.rs`：解鎖碼 (128 bits，即復原碼) 以 HKDF 導出金鑰，包住資料金鑰；檔案以 ChaCha20-Poly1305 加密，附加資料為檔名。用現有的 ring，沒有新套件
- 解鎖碼的位置：macOS 為登入鑰匙圈 (`security`，值經 stdin)；Linux 為 `/run/user/<uid>` 或 `/dev/shm`，以 `/proc/mounts` 確認是記憶體檔案系統
- 開關與換金鑰先原子寫入 `key.json`，再逐檔轉換；期間明文與加密的都讀得到，中斷後重做
- `uran host serve` 新增 `vault`：不經 daemon。解鎖對所有允許的 key 開放 (解鎖碼本身就是憑據)；加密、關閉與清除只限設定跟著的那台

## 自行決定的細項

- HTTPS 不改在 manager 解開 TLS，改由 manager 簽憑證、經 SSH 借給 worker：結果相同 (只信任 Mac 的 CA)，改動小很多
- 不自動開啟加密，由待辦提醒
- 遠端是 macOS 時不能從 manager 加密：SSH 下用不到鑰匙圈
- 清除連不上時不移除主機，可以再試
- 給 `ssh` 與容器用的明文副本在 `uran stop`、`uran down` 刪除；斷電時會留下
