# 加密

`uran encrypt on` 把這台 uran 的 Secret、機密檔案與私鑰加密後才存進硬碟。硬碟或備份被別人拿到時，沒有金鑰就讀不到。預設關閉；存了 token 還沒開啟時，[待辦](web/inbox.md)會提醒。

## 加密什麼

| 內容 | 開啟後 |
|---|---|
| `secrets/`：Claude、GitLab、GitHub、registry 的 token，SSH 私鑰，給 agent 的 secret，密碼 | 加密 |
| `tls/` 的私鑰：WebUI、HTTPS 轉送與 Portia 的 CA | 加密 |
| 機密檔案 | 加密 |
| 給容器與 `ssh` 用的副本：`/secrets` 的機密檔案、registry 的憑證、Portia 的私鑰、連到其他主機的私鑰 | 執行時是明文；`uran stop`、`uran down` 後刪除 |
| 交給容器的環境變數：Claude 的 token、API key、資料庫密碼 | 明文。容器引擎會寫進硬碟 (Docker 在容器的設定檔)，`uran down` 移除容器後才消失 |
| Claude 在容器內 `/login` 的登入 | 明文，Claude Code 要讀寫它 |
| 備庫的複製密碼：在 PostgreSQL volume 的 `postgresql.auto.conf` | 明文 |
| 對話、`tasks.db`、稽核、workspace、PostgreSQL、備份 | 不加密 |

後五列要靠整顆硬碟的加密：macOS 用 FileVault，Linux 用 LUKS。`uran encrypt` 會顯示有沒有開。

- 突然斷電或當機時，來不及刪掉執行時的副本，到下次 `uran stop` 才刪
- 開啟前的明文可能還留在備份、快照或硬碟已釋放的區塊。擔心時換掉 token
- 擋不住能以你的帳號執行程式的人：他拿得到金鑰

## 這台電腦

```console
$ uran encrypt on
recovery code for this computer:

	5Z1M-JYVC-Q29J-2EA2-0DAX-SY81-A3EJ
…
type the last 4 characters to confirm:
```

抄下復原碼，不要存在這台電腦。金鑰不見又沒有復原碼時，資料讀不回來，只能重新輸入每個 Secret。

| | macOS | Linux |
|---|---|---|
| 金鑰放在 | 登入鑰匙圈 | 記憶體 (`/run/user/<uid>` 或 `/dev/shm`) |
| 重開機後 | 登入後自動可用 | 由 [manager 解鎖](#遠端的-uran)，或執行 `uran encrypt unlock` 輸入復原碼 |

- 鎖住時 `uran start` 會等到解鎖才繼續；要讀 Secret 的命令會失敗並說明原因
- `uran encrypt rotate`：換金鑰與復原碼，全部重新加密，舊的都不能用
- `uran encrypt off`：改回明文
- 中斷後再執行一次同一個命令就會做完

## 遠端的 uran

設定[跟著](hosts.md#設定跟著)這台電腦的 Linux 主機，由這台電腦保管金鑰，不寫進那台的硬碟：

```sh
uran encrypt on --host vm
```

- `vm` 重開機後，在 `vm` 執行 `uran start` (或由你設定的服務執行)。它會等這台電腦連上，送出金鑰後繼續啟動。這台電腦沒開時，在 `vm` 輸入復原碼
- 金鑰存在這台電腦的 `secrets/vault-vm`，所以這台也要開啟加密
- 換了電腦：再執行一次 `uran encrypt on --host vm`，輸入 `vm` 的復原碼
- 換金鑰：`uran encrypt off --host vm` 後再 `on`
- 遠端是 macOS 時不能這樣做，因為 SSH 用不到鑰匙圈；到那台執行 `uran encrypt on`

只要那台還在主機清單，開機就會自動解鎖。**整台電腦或 VM 被拿走時，先執行 `uran host remove vm`**，否則它連得到這台的網路時仍會解鎖。

## 撤銷主機

```sh
uran host remove vm --wipe
```

1. 停止 `vm` 的 uran 並移除容器
2. 刪除那台的 Secret、機密檔案、私鑰、解鎖用的金鑰、Claude 與手機遙控台的登入，不再接受連線
3. 從這台的清單移除
4. 列出要到 GitLab、GitHub、Claude 等處停用的 token 與要換掉的密碼：刪除檔案不會讓已經外流的 token 失效

- 那台是[備庫](hosts.md#資料庫)時，也刪除它的資料庫。主庫在那台時拒絕，先以 `uran db switch manager` 換回來
- 對話、workspace、備份與其他資料庫會留在那台
- 清不掉的會列出來，例如還有 agent session 時容器不會移除
- 只有設定跟著這台電腦的主機可以清除
- 連不上時不會移除，並列出要停用的 token；那台已經遺失時，照著停用後以不帶 `--wipe` 的 `uran host remove vm` 移除

## 檔案

- `vault/key.json`：以復原碼包住的資料金鑰。沒有復原碼解不開
- 每個檔案以 ChaCha20-Poly1305 加密，並綁定檔名：改過、互換或搬到別台的檔案都解不開，不會當成沒有設定
- 復原碼是 128 bits 的亂數，附檢查碼；不分大小寫
