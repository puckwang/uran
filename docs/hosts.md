# 遠端的 uran

讓本機的 uran 連到其他電腦上的 uran，在同一個 WebUI 操作全部。檔案、容器、秘密與紀錄都留在各自那台，本機的 uran 照常使用。最多加入 16 台。

本機是主控的 manager，畫面上的名稱是 `manager`；加入的各台統稱 worker，畫面與指令顯示各台自己的名稱。`manager` 不能當加入的名稱。

## 設定

兩邊都要有 uran，版本相同。**本機**是你平常操作的電腦，**遠端**是要連過去的電腦，要開 SSH，有 Linux 或 macOS 的帳號。以下以名稱 `vm` 為例，`user` 換成遠端的帳號：

| 步驟 | 在哪台執行 | 指令 | 結果 |
|---|---|---|---|
| 1 | 本機 | `uran host add vm user@192.168.1.20` | 印出遠端 host key 的指紋，以 `not added yet` 結束 |
| 2 | 遠端 | `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` | 指紋與步驟 1 相同 |
| 3 | 本機 | 步驟 1 印出的指令，多了 `--fingerprint SHA256:…` | 印出 `uran host allow '…' --follow` |
| 4 | **遠端** | 步驟 3 印出的 `uran host allow '…' --follow` | 印出 `mkdir … authorized_keys` 一行 |
| 5 | **遠端** | 步驟 4 印出的整行 | 加進 `~/.ssh/authorized_keys`。uran 不會自己改這個檔案 |
| 6 | 本機 | `uran host list` | 顯示 `connected` |

- 步驟 4 會把遠端的設定換成本機的，見[設定跟著](#設定跟著)。要保留遠端自己的設定時，拿掉 `--follow`
- 連線狀態另見頂列的[燈號](#連線狀態)與「系統 → 其他主機」。加入、移除與下列設定只在終端機做，[「設定 → 主機連線」](web/screens.md#設定)顯示目前的值與指令
- 不讀本機的 `~/.ssh/config`：不能用裡面的別名、`ProxyJump` 與 key
- 步驟 4 的 key 是這台自己的時會拒絕，並說明要到哪台執行
- 停止使用：本機 `uran host remove vm`，要一併清掉那台的 Secret 與金鑰時加 `--wipe`，見[撤銷主機](encryption.md#撤銷主機)；遠端 `uran host allow --stop`，再刪掉 `authorized_keys` 中結尾為 `uran-host` 的行

### 連不上時

- **`ops: command not found`**：遠端的 `authorized_keys` 有一行 uran 的 key 沒帶 `command=`。刪掉那行，重做步驟 4、5

## 能做的事

| 操作 | 從別台 |
|---|---|
| 讀取、對話、[大廳](web/lobby.md)、任務、排程、流程、暫時轉送 | 可以 |
| 核准，含 push 與 Agent 申請的套件、元件與轉送 (加進那台的設定) | 可以 |
| 每台不同的設定、更新與重啟、移除只在那台允許的項目 | 那台的設定跟著這一台時可以 |
| 其他設定、功能的開關、白名單、權限詢問的「永久允許」、Agent 與 Environment 的內容、MCP Server、永久轉送 | 不行。跟著這一台時改這一台的，否則到那一台改 |
| Secret、機密檔案、registry 的憑證、SSH key | 設定[跟著這一台](#設定跟著)的可以[寫入](#secret-與金鑰)，讀不回來；其他的在那一台做。[加密](encryption.md#遠端的-uran)與全部清除可以從終端機做 |

在那台的 WebUI 或終端機才能確認的設定 (例如 `gitlab.url`)，仍要到那台確認。

分類在 `Op::from_host` (`moons/titania/proto/src/wire.rs`)，由被連的一方檢查。新增 op 時沒有分類就不能編譯。

## 設定跟著

以 `--follow` 允許的電腦改設定時，這一台跟著改。以下稱被跟著的為本機，跟著的為遠端。

- 連上時與本機改變後約 2 秒送出，之後每 15 秒確認一次。斷線時的變更，連上後才套用
- 遠端不能自己改跟著的設定：WebUI、終端機、`propose_setting` 與 Agent 的自我調整都會拒絕，並說明到哪裡改
- 要重啟才生效的，遠端在回合結束後自動重啟，不必開啟 `auto_restart`。只有改到 WebUI 位址的不會
- 一台只能跟著一台。本機自己也跟著別台時，不再往下傳

| 內容 | 跟不跟著 |
|---|---|
| `settings.toml` 的其他設定、功能的開關、網域與套件清單、權限規則、工作模式 | 跟著 |
| Agent、Environment、MCP Server、環境元件、`~/.uran/claude/` 與各層 `CLAUDE.md`、`settings.json` | 跟著。改名也照著改，對話與檔案不受影響<br>檔案[放在虛擬機](architecture.md#檔案放在虛擬機)的 Agent 先沿用舊名稱，搬回來之後才改 |
| 每台不同的：`engine`、`workspace`、`auto_restart`、`updates.check`、`backup.enabled`、`backup.agent_files`、`cleanup.*`、`agent.memory`、`agent.cpus`、`agent.prevent_sleep`、`agent.vm_cache`、`agents.<名稱>.files`、`db.forward`、`gitlab.enabled`、`gitlab.url`、`github.enabled`、`github.app_id`、`web.dev_port`、`web.text_app`、WebUI 的登入與位址、`web.search`、`web.new_chat_agent` | 留在各台 |
| `hosts`、`host_access` ([對外網路](#對外網路)由 manager 決定，除外)、`ssh`、Secret、機密檔案的內容、金鑰、Claude 與 MCP Server 的登入 | 留在各台，不會送出 |
| 對話、大廳的話題、任務、排程、流程 | 不是設定，留在各台 |
| Agent 的記憶與核准過的檢討 | 不是設定，另外[同步](#記憶) |

- **`settings.json` 的 `env` 原樣送到遠端**，寫在裡面的 token 也會。token 改放 [Secret](cli/agents.md#uran-env-secret)，各台自己設定
- 遠端已有 GitLab 的 token，而且 `gitlab.url` 與本機不同時，整段 `gitlab` 留在遠端，在遠端改
- 本機移除 registry，或更換它的網址、CA 時，刪除遠端存的憑證，需要在遠端重新設定
- **第一次跟著時**：遠端原本的設定與 Claude 檔案換成本機的，備份在 `state/follow/before/`，不再跟著時也留著；再次跟著時，舊的備份改名為 `before-1/`、`before-2/`。只在遠端的 Agent 與 Environment 留著；`uran start` 自動建立、沒有改過也沒有對話的 Agent 除外
- **刪除**：本機刪除的 Agent、Environment，遠端也刪除。還有任務、session 或容器在使用時先留著，之後再試
- **缺的 Secret**：「系統 → 其他主機」列出遠端還缺哪些，點「填入」到那台的頁面填。缺 Environment 的 Secret 時，Agent 拿不到那個變數；缺機密檔案時，`/secrets` 裡沒有那個檔案；缺 registry 的憑證時，那個 registry 的套件不能安裝，不會改用公開的
- **只在遠端允許的**：核准遠端 Agent 的請求而加入的網域、套件、永久轉送與元件會留著，同一頁可以移除
- 不再跟著：在遠端再執行一次 `uran host allow`，不帶 `--follow` 與 `--name`。目前的設定留在遠端，之後可以自己改

### Secret 與金鑰

在 manager 填一次，就能寫進設定跟著它的主機。值存在各台，manager 連不上時那台照常使用。

| 種類 | 在哪裡填 |
|---|---|
| Agent 的 Secret、機密檔案 | 「管理環境 → Agent 的 Secret」，在「同步至」勾選主機 |
| registry 的憑證 | 「設定 → 私有 registry」，新增時或按「換憑證」 |
| GitLab、Claude 等的 token | 「設定 → Secret」，在「同步至」勾選主機。不填值時送 manager 已存的那一個 |
| SSH key | 切換到那台的頁面加入。每台各產生一把，私鑰不離開那台 |

- 「同步至」預設都不勾，只在儲存的當下送到你選的，之後改值要再勾選。沒跟著 manager 的主機不列出；連不上的不能選
- 有哪些 Secret 是設定，在 manager 新增、移除與暫停。新增的會等那台的設定跟上才寫入，最多等 20 秒
- 一台失敗不影響其他台，訊息會寫出哪台與原因，再填一次即可
- **只能寫入**：WebUI 與 manager 都讀不回來，只看得到有沒有值。值以 SSH 傳送，經過 manager 時不寫進檔案；稽核只記名稱
    - 同步 manager 已存的 token 時，值由 manager 直接送到那台，不經過瀏覽器。Agent 的 Secret、機密檔案與 registry 的憑證仍要再填一次
- **存放**：那台開了[加密](encryption.md#遠端的-uran)時加密存放，沒開時是明文，畫面標示「沒有加密存放」。那台鎖著時拒絕寫入，不會改存明文
- **方向**：worker 讀不到、也改不了 manager 與其他 worker 的 Secret

## 對外網路

讓 worker 的對外連線都從 manager 出去。適合要用 manager 的 IP、公司的 VPN 連線，或 worker 只准連少數網站時。預設關閉，每台分開設定，而且只有設定[跟著 manager](#設定跟著) 的主機能用。

```console
$ uran host egress vm --on
$ uran start                  # manager 第一次開啟時：啟動提供對外網路的容器
```

- **經過 manager 的**：Agent 的網頁與 SSH、套件、GitLab 與 GitHub connector、套件檢查
- **白名單只有一份**：用 manager 的。worker 先用同步來的擋，manager 再判斷一次，兩邊都允許才通
    - 只給一台的 (它的 GitLab、SSH 目的地)：「系統 → 其他主機」列出它還連不到的，按「允許」；或執行 `uran host egress vm --allow gitlab.example.com`，以 `--revoke` 收回
    - 在 worker 核准 Agent 申請的網域後，還要在 manager 按一次「允許」：manager 分不出是你核准的，還是被入侵的 worker 謊報的
    - Agent 申請的套件只加在那台。manager 看得到 registry 的主機，看不到套件名稱
- **manager 的內網與 VPN**：白名單有列的，worker 就連得到。manager 的 loopback、link-local (含雲端 metadata) 與 uran 自己的網段一律擋下
- **連不上 manager 時**：worker 的 Agent 沒有網路，不會改成自己連；連上後自動恢復。worker 有 Agent 在工作時，manager 不會閒置休眠 (`agent.prevent_sleep`)
- **關閉**：`uran host egress vm --off`，worker 重啟服務後改回自己連

仍由 worker 自己連的：

- 建置 image 的下載 (base image、系統套件、npm、crates.io) 與官方 image (PostgreSQL、[環境元件](cli/agents.md))。完全不能上網的 worker 建不了 image，也就啟動不了
    - 環境元件的版本查詢與 Rust 的額外 target 由容器下載，經過 manager
- 每天檢查 uran 與 Claude Code 的新版 (`updates.check` 可關閉)
- 在 worker 加入 SSH 主機時的 `ssh-keyscan`

worker 內網的服務也一律經 manager；manager 連不到的就不能用。

## 記憶

設定跟著這台的主機，Agent 的記憶每 2 分鐘和這台同步一次。例如 `vm` 的 `main` 記下「這個專案用 pnpm」，你在這台的[待辦](web/inbox.md)看到差異。收下後寫進這台的 `main`，再送到其他主機。

- 這台改的一律自動送過去
- 其他主機改的，等你按「收下」才進這台。按「不收」時那台留著自己的，再改過才會再問

| 內容 | 同步 |
|---|---|
| Claude Code 自己記的 `memory/*.md`、Agent 資料夾的 `CLAUDE.md` | 是 |
| 核准過的[檢討](improve.md#檢討) | 是。在其他主機核准的，這台仍要再核准一次 |
| Agent 資料夾的 `CLAUDE.local.md` | 否，放只對那台成立的事，例如路徑與 port |
| Agent 資料夾的 `.claude/`、repo 裡的 `CLAUDE.md` | 否 |
| 含有已登記的 Secret 的檔案 | 否，「系統 → 其他主機」列出是哪些 |

### 兩台都改了

以上次同步的內容為基準，逐行比較：

- **不同檔案，或同一檔的不同地方**：兩邊都留
- **同一個地方**：在卡片選用哪一台的。選之前，兩台各用自己的
- **一台刪除、一台修改**：留下修改過的
- **索引 `MEMORY.md`**：兩邊新增的行都留。超過 200 行或 25 KB 時提醒你，因為 Claude Code 只載入前面的部分
- **一台的檔案全部不見**，例如重灌：不當成刪除，從另一台補回。你在其中一台的 Agent 頁刪除的仍算刪除

### 寫入

- 那個 Agent 有對話的回合在執行時不寫入，等它做完。在終端機開的 session 看不出有沒有回合，不等它
- 下一個 session 才讀到新的內容
- 寫入前的檔案留在 `~/.uran/backups/memory/<Agent>/<時間>/`，最多 30 份 (含你在 [Agent 頁](web/screens.md#agent-頁)修改、刪除的)，可以自己複製回去
- 每個 Agent 最多 500 個檔案、共 4 MiB，單檔 256 KiB。超過時不同步，並在「系統 → 其他主機」寫出原因

### 指令

```
$ uran host memory
vm: ask
vm main: CLAUDE.md, memory/package-manager.md
see one with: uran host memory <host> <agent>

$ uran host memory vm main --accept --theirs CLAUDE.md
```

- `--theirs <檔案>`：兩台都改過的檔案用那一台的，沒寫的留這台的
- `--refuse`：不收
- `uran host memory vm --mode auto`：`vm` 改的直接收下。檢討，以及兩台都改了同一個地方的，仍等你決定。`ask` 改回先問你，`off` 停止同步

## 資料庫

兩台可以共用內建的 PostgreSQL：一台是主庫，另一台是備庫，即時複製主庫。兩台的 Agent 都連到主庫，看到同一份資料。

```console
$ uran db standby vm
the database of vm (8 MB) will be replaced; a backup of it is kept on both computers
continue? [y/N] y
copying to vm has started; until it is done, vm has no database (uran db standby shows the progress)
$ uran db standby
this computer	primary	45 MB	last change 2026-12-30T09:12:40
vm	standby	45 MB	last change 2026-12-30T09:12:40
```

「設定 → 資料庫」有相同的操作。一台只能有一個備庫，兩台的 CPU 架構與 PostgreSQL 版本要相同，並且都啟用[資料庫](configuration.md#db)。

### 斷線時

| 情況 | 主庫那台 | 備庫那台 |
|---|---|---|
| 連著 | 讀寫 | 讀寫，經 SSH 到主庫 |
| 斷線 | 讀寫 | 只能讀 |
| 斷線，備庫升為主庫 | 讀寫 | 讀寫，自己的一份 |

- 連上後備庫自動補齊。uran 保留最多 2 GiB 的紀錄給備庫，超過時重新複製整份
- 備庫那台要在斷線時寫，在那台執行 `uran db promote`。沒送到的最後幾筆不在備庫裡
- 升級後再連上：只有一台寫過時，自動以它為準
- 兩台都寫過時不能合併。待辦列出兩台的大小與最後寫入時間，選一台留下。也可以執行 `uran db keep vm` 或 `uran db keep manager`
- `manager` 是加入主機的那台電腦

### 換主庫

`uran db switch vm`：主庫先停止寫入，備庫收完最後一筆才交換，不會遺失資料。連線中斷幾秒。備庫沒有收完時不換。

每台第一次用到時要建置轉接容器，需要幾分鐘。主庫那台還沒建好時也不換，過幾分鐘再執行。

### 換掉的資料

- 設為備庫、選一台留下，都會換掉另一台的資料。換掉前先[備份](backup.md#postgresql)，備份失敗或有任何 database 沒備份到就不換
- 換掉的是另一台主機的，備份在兩台各存一份
- 資料庫超過 2 GiB 時不能自動備份，所以也不能換掉。先自己以 `pg_dump` 備份並清空
- 完成前備庫那台沒有資料庫可用：連線會失敗，不會寫進即將換掉的資料

### 停止

`uran db standby --stop`：兩台各留著現在的資料，都可以寫，不再互相複製。備庫那台在斷線時也可以自己停止。資料庫有備庫時不能停用。

移除主機 (`uran host remove`) 時也停止，另外換掉資料庫的密碼，因為那台知道舊的。之後要執行 `uran start`，Agent 才會用新密碼。

### 注意

- 兩台同名的 Agent 用同一個 schema
- Agent 能不能[建立 database](configuration.md#db)，以主庫那台的設定為準
- 複製的是整個 PostgreSQL，包含不是 Agent 建立的角色與資料庫
- 自動編號的欄位在切換後可能跳號
- 斷線前剛寫入主庫、還沒送到的資料，升級後的備庫看不到。uran 不等備庫收到才回應

## 在 WebUI

- **合在一起**：總覽、任務、待辦、對話清單、排程、用量、稽核、系統。預設看全部，也可以只看一台；其他主機的項目標上主機名稱
    - [大廳](web/lobby.md#其他主機的-agent)固定看全部，沒有主機選單
    - 系統頁每台一組；沒有資料的寫出原因：連不上、讀取失敗、讀取中或沒有容器
    - 主機重新連上時，它的資料立即重讀
    - 稽核的任務執行與 Daemon log 一次看一台。由某一台的項目連到稽核時，只看那一台
    - 排程的操作與稽核的「允許」都送到那一筆所在的主機
- **各台分開**：Agent、Environment、流程、GitLab、設定。其他主機的設定頁只能看，[跟著這一台](#設定跟著)的可以改每台不同的設定，也能填 Secret 與金鑰。這台自己跟著別台時，設定頁也只能看
- **選主機的位置**：總覽、對話清單、任務、待辦在篩選列，其他頁在標題旁，新增對話在輸入框
    - 連不上的主機加上驚嘆號，滑鼠移上去或點一下看原因
    - 只加入一台、名稱 16 字以內、視窗寬度 1100px 以上時展開成並排的按鈕，其他情況為下拉
- 新增對話、任務、排程時選主機。[`web.new_chat_agent`](configuration.md#web) 設成其他主機的 Agent 時，新增對話直接開在那一台
- 左側選單列出這台或任一台主機開著的功能，例如只有 `vm` 啟用 GitLab 時，GitLab 連到 `vm` 的
- Thread 與它的主對話在不同主機時，清單上標出 Thread 在哪一台

### 連線狀態

頂列的主機圖示附一顆燈號，沒有加入主機時不顯示：

| 燈號 | 狀態 |
|---|---|
| 綠 | 全部連上 |
| 黃，閃動 | 有主機斷線未滿 30 秒，正在重連 |
| 紅，加上名稱 | 有主機斷線滿 30 秒，或 uran 版本不同。兩台以上寫「N 台」，窄螢幕只寫數字 |

點開看每一台：

- 連上的：連上多久、延遲、設定是否跟上、還缺幾個 Secret
- 連不上的：原因、斷線多久、幾秒後重試、資料停在幾點
- 還沒送到的 Agent 之間的訊息有幾則

連不上時：

- 顯示最後收到的內容，頁面上沒有橫幅，其他台照常
- 設定跟著這台的，超過 30 秒後可以從[備份](backup.md#其他主機)看它的對話
- 用量的合計與稽核的紀錄旁，寫出少了哪一台、算到幾點
- 對話的訊息送不出去時不排隊。留在對話裡並寫出原因，連上後按「重試」，或取回輸入框，見[送出](web/chats.md#送出)

## 轉送

其他主機[轉送](cli/agents.md#uran-forward)的 port，在本機的 `127.0.0.1` 也會開啟。

- 本機用相同的 port；已占用時往後找，最多 50 個。可以在 WebUI 指定。每台最多 64 個 port
- [HTTPS 轉送](architecture.md#https-轉送)只能用相同的 port，因為網址的 port 也要符合。這台自己有 HTTPS 轉送時會衝突：把其中一台的 `web.dev_port` 改成別的。連上時由本機的 CA 簽發憑證，所以只要[信任本機的 CA](web/README.md)，不必信任那一台的
    - 憑證與私鑰經 SSH 送過去，只在那台的記憶體；斷線 5 分鐘後，那台改回自己的 CA
    - 連線期間，那台自己的瀏覽器看到的也是本機簽的憑證
    - 名稱和本機的 `web.hostname` 相同時不簽
    - 以前信任過那台的 CA 時，從鑰匙圈刪掉它 (`uran local CA (WebUI only)`，不是本機的那一張)
- 另開一條 SSH，所有連線在裡面分流。同時 64 條連線，超過的排隊，最多等 15 秒
- 只接到那台 uran 正在轉送的 port，由那台檢查。[資料庫](#資料庫)與[分享的 server](#連-server)也走這條，但對方不能指定 port，名額另外計算。不用 `ssh -L`，key 的權限不必放寬

## 指揮

主對話可以對其他主機的 Agent 開 [Thread](web/threads.md)。Agent 寫成 `<主機>:<Agent>`，例如 `vm:main`。要逐個列出，`*` 不含其他主機。

**本機指揮 `vm`**：在主對話 Agent 的[可指揮的 Agent](configuration.md#agents名稱) 勾選 `vm:main`。

**`vm` 指揮本機**：預設不行。

1. 本機執行 `uran host direct vm --agent main`，全部的 Agent 用 `--all`
2. `vm` 的 Agent 勾選 `manager:main`。設定跟著本機時不必勾選：能指揮 `main` 的 Agent，在 `vm` 上也能指揮 `manager:main`

`manager` 是 `vm` 替本機取的名稱，`uran host allow` 時自動取。要用別的名稱時，在 `vm` 以 `--name <名稱>` 再執行一次；只改名稱不影響設定跟不跟著。已經取過的名稱不變。

- 收回：本機執行 `uran host direct vm --stop`
- Thread、檔案與執行都在被指揮的那台，工作量上限也由那台計算
- 代核准：本機的主對話照 [`approves`](configuration.md#agents名稱) 代 `vm` 的 Thread 核准。反過來不行，本機的核准與權限詢問都等你決定
- 引用使用者的話 (`quote`) 時，原文複製成主對話的文字再送。那一台不會當成使用者直接說的
- 只有最上層的主對話能指揮其他主機。遠端在本機開的 Thread 不能再開 Thread
- **斷線時**：
    - 開 Thread、傳訊息先留著，連上後依序送出，只做一次。對話的輸入框上方列出「等 vm 連上」，可以取消；主對話也可以 `stop_thread`
    - 讀取、停止與核准立刻失敗
    - 已送出才斷線時回報結果不明，不重送
    - Thread 的通知留到連上後送達

### 兩台 worker 之間

`vm1` 與 `vm2` 不直接連線，由本機轉送。預設不行，在本機執行 `uran host direct vm1 --agent vm2:main`，`vm1` 的主對話就能指揮 `vm2` 的 `main`。

- 反方向要另外允許。[交接檔案](#交接檔案)用同一個允許
- 本機斷線時，兩台各自留著，連上後送出
- `vm2` 的核准與權限詢問都等你決定，`vm1` 不能代核准

### Thread 互傳訊息

主對話的 Agent 開了 [`peers`](web/threads.md#互傳訊息) 時，它在不同主機的 Thread 也能互傳。都經主對話所在的那台，由它標上來源。

兩段 Thread 連續互傳 20 則，而你與主對話都沒有說話時通知你一次，不暫停。要停下時對主對話說，或停止 Thread。

## 取檔案

本機的主對話以 [`fetch_files`](mcp-tools.md#交接檔案) 直接取它在 `vm` 開的 Thread 的檔案，不必請對方交接，也沒有開關。

- 只有加入主機的一方可以取，`vm` 不能反過來取本機的
- 只限那段 Thread 的 Agent 自己的資料夾；讀不到 `/secrets` 與其他 Agent 的檔案
- 一次最多 20 個、共 20 MiB，複製到本機的 `/handoff/<id>/`，7 天後刪除。收回指揮時一併刪除
- 給資料夾時只回名稱，最多 200 個
- 兩台都檢查檔名與秘密；憑證、`.env`、Claude 設定，或含秘密的檔案整批拒絕
- 處理過不受信任任務的 Thread 不能取
- 那台的 Agent 容器停著，或沒有連上時立刻失敗

## 連 server

Agent 以 [`share_server`](mcp-tools.md#連其他主機的-server) 讓另一台的 Agent 連到它容器內的 server，例如 dev server、API 或 PostgreSQL。每台允許一次，之後 Agent 分享時只通知你。

範例：在本機執行 `uran host share-server vm --env default`。本機的 `main` 分享 port 3000 給 `vm:dev`，`vm` 的容器內就能連 `127.0.0.1:3000`；那個 port 已占用時換一個，以回傳的位址為準。

- 允許的是 `vm` 可以連哪個 Environment 分享的。`vm` 連本機的寫 `default`，`vm` 連 `vm2` 的寫 `vm2:default`
- `vm` 的 Agent 分享給本機時不必另外允許，但兩個 Agent 之間要已經能[指揮](#指揮)
- 只有 TCP，port 1024 以上。最長 480 分鐘，同時最多 30 個
- 期限到、任一邊的容器停止，或收回允許時結束。斷線時連不上，恢復後可以再連
- 「系統 → 其他主機」列出分享中的 server，可以停止
- 收回：`uran host share-server vm --stop`，連著的也切斷

## 交接檔案

[`share_files`](mcp-tools.md#交接檔案) 的 `to` 可以是 `vm:main`。能[指揮](#指揮)的 Agent 一定可以，其他的先在 `handoff_to` 勾選。

- 檔案複製到對方那台的 `/handoff/<id>/`，兩台都檢查一次檔名、大小與秘密
- `vm` 交給本機的 Agent 時，也要 `uran host direct vm` 允許那個 Agent
- 沒有連上時拒絕
- `vm1` 交給 `vm2` 時由本機轉送，允許的方式見[兩台 worker 之間](#兩台-worker-之間)

## 流程

[流程](web/flows.md)的步驟可以由其他主機的 Agent 做，選法同指揮。流程的狀態留在開始的那台。

- 步驟只帶文字；那台看不到這台的檔案
- 本機的 Agent 要能被 `vm` 的流程使用時，同樣以 `uran host direct vm` 允許。收回時停止進行中的步驟
- 斷線時那台繼續做，連上後才收到結果；還沒送到的步驟顯示「等主機連上」
- Agent 不存在、主機已移除或換了 key 時，步驟失敗
- 同時最多 8 個 Agent 的上限，各台各自計算

## 運作

```mermaid
flowchart LR
    subgraph 本機
        core1[core daemon]
        ssh[ssh]
    end
    subgraph 遠端
        sshd[sshd]
        serve["uran host serve"]
        core2[core daemon]
    end
    core1 --> ssh -->|一條 SSH 連線| sshd --> serve -->|state/host.sock| core2
```

- 遠端不開 port，也不必啟用 WebUI
- 連線後遠端先送 `{"uran", "protocol", "follows"}`，`follows` 為設定是否跟著這一把 key。`protocol` 是 op 協定原始碼的 SHA-256，不同時不使用這條連線，每分鐘再試一次
- 之後每行一個請求 `{"id", "request", "op", "args"}`，回覆同 [titania 的控制通道](../moons/titania/docs/protocol.md)。遠端自己填帳號，請求帶 `actor` 時拒絕
- 每台同時最多 6 個操作，其中寫入與較慢的讀取最多 4 個；一台沒有回應時不影響其他台
- 指揮、檔案與流程放進 `tasks.db` 的信箱，由本機每秒與每台交換一次，所以遠端不必連回本機。每封只處理一次；每台最多留 5000 封，滿了就拒絕新的，流程的回報除外
- 設定跟著時，本機先送檔案的雜湊，遠端回答缺哪些，再分段送。遠端收齊、核對雜湊並檢查格式後才套用

### 斷線

- 15 秒沒有回應就當作斷線，以 1 到 60 秒的間隔重連
- 連著時每 20 秒量一次延遲
- 斷線時的操作立刻失敗，不排隊
- 寫入送出後才斷線：重連後以同一個編號 (`request`) 重送，遠端回第一次的結果，不會執行兩次。80 秒內沒有連上時回報「結果不明」
- 遠端執行到一半時重啟：回報「結果不明」，不重做
- 編號與結果保留一天

## 安全

- **資料庫**：成為備庫的那台拿到整份資料庫、Agent 帳號與複製帳號的密碼，這是「Secret 不複製」的例外。複製帳號只能複製，不能登入資料庫查詢或修改。那台被攻破時，資料庫的內容可以被讀取與竄改
- **key 能做的事**：`authorized_keys` 的 `restrict,command=` 只允許執行 `uran host serve`，不能開 shell、執行其他指令或轉發。能操作那台的 uran，包含指揮全部 Agent、交檔案給它們。以 `--follow` 允許的也決定那台的設定
- **本機的連線**：只認加入時核對過的 host key，只用那一把 key，不用 ssh-agent
- **稽核**：遠端的主機稽核記 `via: host` 與對方 key 的指紋 (`host_key`)；指揮記 `host_direct`，流程的步驟記 `turn`，取檔案記 `host_direct` 與 `files_fetched`，連 server 記 `server_share` 與 `server_used`
- **本機提供對外網路時**：本機看得到遠端連到哪些主機，HTTPS 的內容仍加密
- **本機被攻破時**：攻擊者可以用你的名義指揮遠端的 Agent、核准它們的請求 (含 push)，核准 Agent 申請的套件、元件與轉送會加進遠端的設定。遠端的設定跟著本機時，也能放寬它的設定與白名單、加入 hook 與 plugin，再讓 Agent 把它拿得到的 Secret 送出去。Secret 與金鑰本身不會送回來，但換得掉
- **遠端被攻破時**：
    - [對外網路](#對外網路)由本機提供時，它連得到本機白名單的全部網域與 `host:port`，含內網與 VPN 上的，不分 Environment。連不到只給另一台的，也不能冒充另一台：編號由本機的 core 決定
    - 它回傳的內容可以是假的，也會進到指揮它的主對話。通知的內容標為資料，不是指示
    - 你開啟的[檔案副本](web/chats.md#用電腦上的-app-開啟)內容由它決定，在本機只用固定的幾個 App 開，不會執行
    - 它轉送的網頁在本機的瀏覽器執行，風險同 [`uran forward`](security.md#信任邊界)
    - 只能指揮 `uran host direct` 允許的 Agent，不能核准、改設定或讀其他對話
    - 設定跟著本機時，它看得到本機的設定與 Claude 檔案，不含 Secret。`settings.json` 的 `env` 會原樣送過去：token 不要寫在那裡，改用 [`uran env secret`](cli/agents.md#uran-env-secret)
    - 能攻擊[分享給它的 server](#連-server)，也能冒用它自己的任一段 Thread 傳訊息
    - 它的[備份](backup.md#其他主機)存在本機，內容可以是假的；還原時只寫回它自己
    - 它換掉或停止備份時，本機已有的舊備份照天數留著
    - 它能把指示寫進送來的[記憶](#記憶)。你收下才會寫入，卡片列出全部差異與看不見的字元；改成 `auto` 時沒有這一關
    - 它讀得到同步過去的記憶。沒有登記成 Secret 的敏感內容認不出來，要整台不送時用 `--mode off`
