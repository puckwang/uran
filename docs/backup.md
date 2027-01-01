# 備份與還原

uran 執行時每 15 分鐘備份一次，壞掉或改錯時可以回到之前的時間。備份放在 `~/.uran/backups/`，沒有加密，也沒有存到別的地方：整個磁碟壞掉時會一起不見。

```console
$ uran backup list
2026-12-29T23:45:03	this computer	102 MB
2026-12-29T23:40:12	vm	38 MB
2026-12-29T03:00:41	PostgreSQL	12 MB
$ uran stop
$ uran backup restore 2026-12-29T23:45
restored 42 chats
3 unfinished items are paused and 1 approvals wait again, …
the data before the restore: uran backup restore 2026-12-30T00:10:22
next: uran start
```

## 備份什麼

| 內容 | 多久一次 | 保留 |
|---|---|---|
| 對話、任務、排程、流程、核准<br/>Agent 的記憶與 `CLAUDE.md`<br/>設定、`~/.uran/claude/` | 有變更時每 15 分鐘 | 最近 7 天每天一份<br/>最近 4 週每週一份 |
| 內建 PostgreSQL 的 `agent_db` 與 Agent [建立的 database](configuration.md#db) | 每天 | 7 份 |
| [放在虛擬機](architecture.md#檔案放在虛擬機)的 Agent 的檔案，push 救不回來的部分 | 每天 | 7 份 |

- **不含**：Secret、機密檔案、金鑰、登入、workspace 的檔案、附加與交接的檔案、GitLab 與 GitHub 的 mirror。Agent home 只有記憶與 `CLAUDE.md`
- 沒有改變的內容各份共用，多一份只多出改變的部分
- PostgreSQL 一份最多 2 GiB
    - 合計超過時先備份 `agent_db`，再由小到大，放不下的略過。`agent_db` 自己就超過時只略過它
    - `agent_db` 以外最多 100 個。讀不到的也略過，例如不接受連線的
    - 只是這次失敗的 (例如資料表被鎖住) 每小時重做，最多三次；同一天只留一份
    - 略過的列在通知與 `uran backup list`
- 一小時都沒有備份成功時，在[待辦](web/inbox.md)發通知；原因也列在 `uran backup list`
- 不需要時以 [`backup.enabled`](configuration.md#backup) 關閉：不再產生新的，舊的留著，還原前另存的那一份照做
- 一份最多 8 GiB。太大或讀不到的檔案略過，`uran backup list` 寫出幾個

### 虛擬機裡的檔案

刪除或重建虛擬機 (例如 `podman machine rm`) 時，放在裡面的檔案會一起消失。已經 push 的可以重新 clone，uran 每天備份其他的，存在 `~/.uran/backups/files/<Agent>/<時間>.tar.gz`：

- 每個 repo 沒 push 的 commit 與最新的 stash (`.uran-unpushed.bundle`)，較舊的 stash (`.uran-stash-<N>.patch`，最多 20 個)
- 每個 repo 改過、還沒 commit 與未追蹤的檔案
- 不在 repo 裡的檔案，`node_modules`、`.venv`、`__pycache__`、`target` 除外

**不備份 `.gitignore` 排除的檔案**，例如 `.env`：多半可以重建，也可能含有秘密。單一檔案超過 1 GiB、合計超過 8 GiB 的也不備份。沒備份到的列在備份裡的 `.uran-not-backed-up.txt`。失敗的 Agent 每小時再試，不影響其他 Agent。以 [`backup.agent_files`](configuration.md#backup) 關閉。

沒有還原指令，解開後自己挑：

```sh
mkdir ~/uran-workspace/dev-restored
tar -xzf ~/.uran/backups/files/dev/<時間>.tar.gz -C ~/uran-workspace/dev-restored
```

Agent 在 `/workspace/dev-restored` 看得到，可以請它重新 clone，再以 `git fetch <路徑>/.uran-unpushed.bundle '+refs/*:refs/saved/*'` 取回 commit 與 stash。

## 還原

1. `uran stop`
2. `uran backup restore <時間>`，時間照 `uran backup list` 印出的，秒可以省略
3. `uran start`

- 還原前先另存目前的資料，保留 7 天；改變主意時還原那一份
- 目前的資料庫壞了、不能另存時，資料庫、對話、設定與記憶原樣留在 `~/.uran/backups/broken-<時間>/`，不會自動清除
- 先讀完整份並核對，有任何損壞就不動現有的資料
- 新版 uran 做的備份，舊版不能還原；舊的備份會自動升級
- 備份之後新增的對話會不見。備份之後才有的 Secret 留著

### 還原之後

備份之後可能已經做過的事，不會自動再做一次：

- 排入的訊息、排程、喚醒、流程與沒做完的任務先暫停，在「待辦 → 審核」逐一選「繼續」或「不做」
- 已核准但還沒做完的，變回等待核准
- 正在送出的審核與追認，變回還沒送出

### PostgreSQL

有[備庫](hosts.md#資料庫)時在主庫那台還原，備庫跟著改變。

`uran db restore <時間>`，uran 要在執行中。先還原到新的資料庫，成功才換過去；目前的資料先另存一份。Agent 的資料庫連線會中斷一次。

- 預設還原那份備份的每個 database，`uran backup list` 列出名稱。只還原一個：`uran db restore <時間> --database <名稱>`
- 備份之後才建立的 database 不動
- 會被換掉、但目前的內容備份不了的 database：不還原，先處理它。其他備份不了的不影響
- `uran_restore_`、`uran_replaced_` 加 16 位十六進位的名稱是還原暫用的：不備份，下次還原時刪除
- 某個 database 換不過去時，它保持原樣，並列出已經換好的
- 以 `ALTER DATABASE … SET` 設的參數不在備份裡

## 其他主機

設定[跟著這台](hosts.md#設定跟著)的主機，它的備份另存一份在這台，連上時約每 5 分鐘檢查一次。這台自己的備份不會送出去。

連不上超過 30 秒時，它的對話改由最新的備份讀出，只能看。頂端的橫幅寫出是幾點的。

那台重灌或資料壞掉時，在這台還原給它：

1. 那台裝好 uran，照[設定](hosts.md#設定)重新連線，再執行 `uran stop`
2. 這台執行 `uran backup restore <時間> --host vm`
3. 那台執行 `uran start`

- 只還原對話、任務與記憶；設定由這台送過去。Secret 要在那台重設
- 不含那台的 PostgreSQL。例外是那台成為[備庫](hosts.md#資料庫)前的資料，`uran backup list` 列為 `PostgreSQL of vm`，以 `uran db restore` 還原到這台
- 每台最多佔用 16 GiB，超過時不再收新的
- 移除主機後，它的備份留在 `~/.uran/backups/hosts/<名稱>/`，不需要時自己刪除

## 運作

備份的內容切成 1 MiB 的塊，以 SHA-256 命名。每份備份是一個清單，記下每個檔案由哪些塊組成。`tasks.db` 以 SQLite 的 online backup 複製，所以執行中也能備份。

主機之間另開一條 SSH，在那台執行 `uran host serve` 的 `backup` 模式。它不經過 daemon，所以 uran 停著時也能還原。只回應設定跟著的那一把 key，收到的路徑、大小與雜湊都檢查過才寫入。
