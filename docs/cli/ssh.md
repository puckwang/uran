# SSH 的命令

`uran ssh`：讓 agent 登入你指定的主機，但讀不到私鑰。也可以在 WebUI 的[環境頁](../web/screens.md#environment-頁)加入與修改，不用自己產生 key。共通行為見 [CLI](README.md)。

```
ssh-keygen -t ed25519 -N '' -f ./uran-prod                       # 專用的 key，不要用你自己的
ssh-keyscan -p 22 prod.example.com > ./known                     # 以 ssh-keygen -lf ./known 與主機核對
uran ssh add prod --to deploy@prod.example.com --key ./uran-prod --known-hosts ./known --yes
uran start                                                       # 第一把 key：安裝 SSH client、建立簽章容器
uran ssh list                                                    # 名稱、Environment、目的地、fingerprint、要加進主機的公鑰
uran ssh set prod --to deploy@192.168.1.35 --known-hosts ./known --yes   # 換主機，key 不變
uran ssh set prod --name web                                     # 改名
uran ssh pause web                                               # 暫停：留著設定與私鑰，但不能登入
uran ssh resume web --yes
uran ssh remove web
```

主機上把公鑰加進 `~/.ssh/authorized_keys`，行首加 `restrict,pty` (`uran ssh list` 的最後一欄就是這一行)：

```
restrict,pty ssh-ed25519 AAAA… uran-prod
```

`restrict` 關閉轉發。沒有加時，agent 可以經這台主機連到它連得到的任何地方，不受 egress 白名單限制。

之後 agent 直接使用 `ssh deploy@prod.example.com`。

## 行為

- `add`：一律要 `--yes`
    - `--to user@host[:port]`：可重複，最多 16 個，port 預設 22；主機的規則同[白名單的 `host:port`](policy.md#hostport)
    - `--key`：沒有密語的 OpenSSH 私鑰，內容複製成秘密 `ssh-<名稱>`，原檔不變
    - `--known-hosts`：每個目的地都要有 host key，不收雜湊過的主機名稱
    - `--env`：可使用的 Environment，預設 `default`；同一個 Environment 的 agent 都能用
    - 目的地自動放行，不必另外 `uran network allow`
    - 同一個 Environment 不能重複加入同一把 key；要多個目的地時一次列出
- `set`：修改名稱 (`--name`)、目的地 (`--to`、`--known-hosts`) 或換 key (`--key`)，可以一起用，沒寫的不變
    - 改名稱以外的都要 `--yes`
    - `--to` 取代原本全部的目的地。有新的 `主機:port` 時要附 `--known-hosts`；只換帳號時沿用原本的 host key。同一台主機少了一個 port 時也要附
    - 主機重灌、host key 改變時，只給 `--known-hosts`
    - 先收回原本的 key，再存檔，並重建 egress 切斷既有的連線；收不回來時不修改。其他 agent 的連線也會中斷一次
    - 換 key 後舊的立刻失效，把印出的公鑰加到主機後 agent 才能登入
    - 只改名稱時不中斷連線
    - 所屬的 Environment 不能改：移除後再 `add`
- `pause`、`resume`：暫停、恢復，一次可以給多個；`resume` 要 `--yes`
    - 暫停：收回 key，並重建 egress 切斷既有的連線；其他 agent 的連線也會中斷一次。收不回來時不修改
    - 私鑰、目的地與 host key 都留著，公鑰不變，恢復後不必再改主機
    - 有一個不行就都不改；只重建 egress 一次
    - 暫停中仍可 `set`，維持暫停
    - 其他白名單放行同一個目的地時，連線仍通，但沒有 key 可以登入
- `remove`：清掉簽章容器記憶體中的 key、刪除秘密，並重建 egress 切斷既有的連線
    - 其他 agent 的連線也會中斷一次
    - `add` 中途被中止而留下的私鑰也以 `remove` 刪除
    - 要完全撤銷時，也從主機的 `authorized_keys` 移除
- **權限**：有任何一把 key 後，`Bash(ssh *)` 的預設由 `deny` 改為 `notify`，對所有 Environment 生效
    - 以 `uran permission set 'Bash(ssh *)' ask` 改為每次詢問；自己設定過的模式優先
    - `scp`、`sftp`、`rsync` 仍為 `deny`；要傳檔時以 `uran permission set 'Bash(scp *)' notify --yes` 開放。`rsync` 不在 image 內
    - `sftp` 放行後仍每次詢問 (可由輸入執行本機指令)，傳檔用 `scp`
- **Agent 換到有 key 的 Environment**：算放寬，`uran env assign` 要 `--yes`，WebUI 先確認
- **刪除 Environment**：還有 key 時拒絕，先 `uran ssh remove`；改名時 key 跟著改

## 運作

```mermaid
sequenceDiagram
  participant A as agent 容器
  participant S as uran-ssh-<Environment><br/>ssh-agent，沒有網路
  participant E as egress
  participant H as 主機
  participant C as core
  C->>S: 私鑰 (exec 的 stdin)，限定帳號@主機
  A->>E: CONNECT host:22
  E->>H: 白名單內才連線
  A->>H: SSH 交握，核對 host key
  A->>S: 請求簽章 (唯讀掛載的 socket)
  S-->>A: host key 與帳號符合才簽章
  A->>H: 登入
```

- **私鑰**：只在主機的 `~/.uran/secrets` 與簽章容器的記憶體
    - 簽章容器：`network_mode: none`、唯讀、無 capability、非 root，每個 Environment 各一個
    - 停用 PKCS#11 與 FIDO 程式庫的載入
    - SELinux 主機 (含 Podman machine)：與同一個 Environment 的 agent 使用同一組固定的 MCS 類別，agent 才連得到 socket；其他 Environment 仍被擋下
- **限定**：以 `ssh-add -h` 綁定 host key 與帳號，連到別的主機、別的帳號，或拿去簽其他資料時拒絕
    - port 不在簽章的限定內，由 egress 限制
- **重新載入**：agent 能經 socket 清掉或鎖住 `ssh-agent`；core daemon 每 30 秒檢查，缺少時重新載入，鎖住或多了別的 key 時重啟簽章容器
- **ssh 的設定**：image 的 `/etc/ssh/ssh_config`，連線經 `uran-connect`，不讀 `~/.ssh` 的 key (那裡有[誘餌檔](../tasks.md))
    - agent 可以用自己的選項覆寫，實際的限制在 egress 與簽章容器

風險見[安全](../security.md#已知風險)。
