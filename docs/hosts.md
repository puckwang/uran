# 遠端的 uran

讓本機的 uran 連到其他電腦上的 uran，在同一個 WebUI 操作全部。檔案、容器、秘密與紀錄都留在各自那台，本機的 uran 照常使用。最多加入 16 台。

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
- 連線狀態另見「系統 → 其他主機」。加入、移除與下列設定只在終端機做
- 不讀本機的 `~/.ssh/config`：不能用裡面的別名、`ProxyJump` 與 key
- 步驟 4 的 key 是這台自己的時會拒絕，並說明要到哪台執行
- 停止使用：本機 `uran host remove vm`；遠端 `uran host allow --stop`，再刪掉 `authorized_keys` 中結尾為 `uran-host` 的行

### 連不上時

- **`ops: command not found`**：遠端的 `authorized_keys` 有一行 uran 的 key 沒帶 `command=`。刪掉那行，重做步驟 4、5

## 能做的事

| 操作 | 從別台 |
|---|---|
| 讀取、對話、[大廳](web/lobby.md)、任務、排程、流程、暫時轉送 | 可以 |
| 核准，含 push 與 Agent 申請的套件、元件與轉送 (加進那台的設定) | 可以 |
| 每台不同的設定、更新與重啟、移除只在那台允許的項目 | 那台的設定跟著這一台時可以 |
| 其他設定、功能的開關、白名單、權限詢問的「永久允許」、Agent 與 Environment 的內容、MCP Server、永久轉送 | 不行。跟著這一台時改這一台的，否則到那一台改 |
| Secret、機密檔案、SSH key、帶憑證的 registry | 不行，在那一台做 |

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
| Agent、Environment、MCP Server、環境元件、`~/.uran/claude/` 與各層 `CLAUDE.md`、`settings.json` | 跟著。改名也照著改，對話與檔案不受影響 |
| 每台不同的：`engine`、`workspace`、`auto_restart`、`updates.check`、`agent.memory`、`agent.cpus`、`agent.prevent_sleep`、`db.forward`、`gitlab.enabled`、`gitlab.url`、`github.enabled`、`github.app_id`、`web.dev_port`、`web.text_app`、WebUI 的登入與位址、`web.new_chat_agent` | 留在各台 |
| `hosts`、`host_access`、`ssh`、Secret、機密檔案的內容、金鑰、Claude 與 MCP Server 的登入 | 留在各台，不會送出 |
| 對話、大廳的話題、任務、排程、流程、Agent 的檢討 | 不是設定，留在各台 |

- **`settings.json` 的 `env` 原樣送到遠端**，寫在裡面的 token 也會。token 改放 [Secret](cli/agents.md#uran-env-secret)，各台自己設定
- 遠端已有 GitLab 的 token，而且 `gitlab.url` 與本機不同時，整段 `gitlab` 留在遠端，在遠端改
- 本機移除 registry，或更換它的網址、CA 時，刪除遠端存的憑證，需要在遠端重新設定
- **第一次跟著時**：遠端原本的設定與 Claude 檔案換成本機的，備份在 `state/follow/before/`，不再跟著時也留著；再次跟著時，舊的備份改名為 `before-1/`、`before-2/`。只在遠端的 Agent 與 Environment 留著；`uran start` 自動建立、沒有改過也沒有對話的 Agent 除外
- **刪除**：本機刪除的 Agent、Environment，遠端也刪除。還有任務、session 或容器在使用時先留著，之後再試
- **缺的 Secret**：「系統 → 其他主機」列出遠端還缺哪些，以及補上的指令。缺 Environment 的 Secret 時，Agent 拿不到那個變數；缺機密檔案時，`/secrets` 裡沒有那個檔案；缺 registry 的憑證時，那個 registry 的套件不能安裝，不會改用公開的
- **只在遠端允許的**：核准遠端 Agent 的請求而加入的網域、套件、永久轉送與元件會留著，同一頁可以移除
- 不再跟著：在遠端再執行一次 `uran host allow`，不帶 `--follow`。目前的設定留在遠端，之後可以自己改

## 在 WebUI

- **合在一起**：總覽、任務、待辦、對話清單。其他主機的項目標上主機名稱，上方可以只看一台 (窄螢幕為下拉)
- **各台分開**：大廳、Agent、Environment、流程、排程、GitLab、稽核、用量、設定、系統。上方選主機。其他主機的設定頁只能看，[跟著這一台](#設定跟著)的可以改每台不同的設定；Secret 與 SSH 登入一律只能看。這台自己跟著別台時，設定頁也只能看
- 新增對話、任務時選主機。[`web.new_chat_agent`](configuration.md#web) 設成其他主機的 Agent 時，新增對話直接開在那一台
- 左側選單列出這台或任一台主機開著的功能，例如只有 `vm` 啟用 GitLab 時，GitLab 連到 `vm` 的
- 連不上時顯示最後收到的內容，頂端的橫幅寫是哪一台與資料的時間，其他台照常

## 轉送

其他主機[轉送](cli/agents.md#uran-forward)的 port，在本機的 `127.0.0.1` 也會開啟。

- 本機用相同的 port；已占用時往後找，最多 50 個。可以在 WebUI 指定。每台最多 64 個 port
- [HTTPS 轉送](architecture.md#https-轉送)只能用相同的 port，因為網址的 port 也要符合。這台自己有 HTTPS 轉送時會衝突：把其中一台的 `web.dev_port` 改成別的。憑證由那一台簽發：把那台的 `~/.uran/tls/web-ca.crt` 複製到本機，照 [`uran web trust`](web/README.md) 的指令信任它
- 另開一條 SSH，所有連線在裡面分流。同時 64 條連線，超過的排隊，最多等 15 秒
- 只接到那台 uran 正在轉送的 port，由那台檢查。不用 `ssh -L`，key 的權限不必放寬

## 指揮

主對話可以對其他主機的 Agent 開 [Thread](web/threads.md)。Agent 寫成 `<主機>/<Agent>`，例如 `vm/main`；`vm/*` 為 `vm` 的全部 Agent，`*` 不含其他主機。

**本機指揮 `vm`**：在主對話 Agent 的[可指揮的 Agent](configuration.md#agents名稱) 勾選 `vm/main`。

**`vm` 指揮本機**：預設不行。

1. 本機執行 `uran host direct vm --agent main`，全部的 Agent 用 `--all`
2. `vm` 執行 `uran host allow '<本機的公鑰>' --name laptop`，為本機取名。設定跟著本機時一併帶 `--follow`，不帶會停止跟著
3. `vm` 的 Agent 勾選 `laptop/main`。設定跟著本機時不必勾選：能指揮 `main` 的 Agent，在 `vm` 上也能指揮 `laptop/main`

- 收回：本機執行 `uran host direct vm --stop`
- Thread、檔案與執行都在被指揮的那台，工作量上限也由那台計算
- 代核准：本機的主對話照 [`approves`](configuration.md#agents名稱) 代 `vm` 的 Thread 核准。反過來不行，本機的核准與權限詢問都等你決定
- 引用使用者的話 (`quote`) 時，原文複製成主對話的文字再送。那一台不會當成使用者直接說的
- 只有最上層的主對話能指揮其他主機。遠端在本機開的 Thread 不能再開 Thread。Thread 互傳訊息只限同一台
- 斷線時：新的呼叫立刻失敗。送出後才斷線時回報結果不明，連上後不重送；Thread 的通知留到連上後送達

## 交接檔案

[`share_files`](mcp-tools.md#交接檔案) 的 `to` 可以是 `vm/main`，先在 `handoff_to` 勾選。

- 檔案複製到對方那台的 `/handoff/<id>/`，兩台都檢查一次檔名、大小與秘密
- `vm` 交給本機的 Agent 時，也要 `uran host direct vm` 允許那個 Agent
- 沒有連上時拒絕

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
- 斷線時的操作立刻失敗，不排隊
- 寫入送出後才斷線：重連後以同一個編號 (`request`) 重送，遠端回第一次的結果，不會執行兩次。80 秒內沒有連上時回報「結果不明」
- 遠端執行到一半時重啟：回報「結果不明」，不重做
- 編號與結果保留一天

## 安全

- **key 能做的事**：`authorized_keys` 的 `restrict,command=` 只允許執行 `uran host serve`，不能開 shell、執行其他指令或轉發。能操作那台的 uran，包含指揮全部 Agent、交檔案給它們。以 `--follow` 允許的也決定那台的設定
- **本機的連線**：只認加入時核對過的 host key，只用那一把 key，不用 ssh-agent
- **稽核**：遠端的主機稽核記 `via: host` 與對方 key 的指紋 (`host_key`)；指揮記 `host_direct`，流程的步驟記 `turn`
- **本機被攻破時**：攻擊者可以用你的名義指揮遠端的 Agent、核准它們的請求 (含 push)，核准 Agent 申請的套件、元件與轉送會加進遠端的設定。遠端的設定跟著本機時，也能放寬它的設定與白名單、加入 hook 與 plugin，再讓 Agent 把它拿得到的 Secret 送出去。Secret 與金鑰本身讀不到，也換不掉
- **遠端被攻破時**：
    - 它回傳的內容可以是假的，也會進到指揮它的主對話。通知的內容標為資料，不是指示
    - 你開啟的[檔案副本](web/chats.md#用電腦上的-app-開啟)內容由它決定，在本機只用固定的幾個 App 開，不會執行
    - 它轉送的網頁在本機的瀏覽器執行，風險同 [`uran forward`](security.md#信任邊界)
    - 只能指揮 `uran host direct` 允許的 Agent，不能核准、改設定或讀其他對話
    - 設定跟著本機時，它看得到本機的設定與 Claude 檔案 (不含 Secret)
