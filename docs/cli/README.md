# CLI

`uran` 在主機上建置、啟動與管理整個系統。

各命令的說明：

| 文件 | 命令 |
|---|---|
| [agents.md](agents.md) | `uran agent`、`uran repo`、`uran forward`、`uran env`、任務回合 |
| [tasks.md](tasks.md) | `uran task`、`uran chat`、`uran schedule`、`uran confirmations`、`uran flow`、agent 之間的協作、核准 |
| [policy.md](policy.md) | `uran network`、`uran package` (含學習模式、私有套件 registry)、`uran permission`、`uran scan` |
| [ssh.md](ssh.md) | `uran ssh` |
| [claude.md](claude.md) | `uran claude` |
| 本文件 | 其餘命令 |

## 共通行為

- **執行位置**：只在主機
- **資料目錄**：`~/.uran`，`URAN_HOME` 可改
- **容器引擎**：自動偵測，Podman 優先；啟動過服務後沿用同一個引擎，直到 `uran down` (不因另一個引擎後來啟動而換)
    - 沿用的引擎不能用時改用另一個；它還有 uran 的容器時拒絕啟動，沒有回應時只警告並附上清除的指令
    - 只選 `<engine> info` 成功、`<engine> compose version` 為 Docker Compose 的
    - 都不能用時說明原因
    - `uran config set engine podman|docker` 指定後不改用另一個
- **錯誤**：exit code 2
- **輸出被關閉** (例：`uran status | grep -q`)：不顯示錯誤，exit code 141
- **寫設定**：不蓋掉 WebUI 或另一個 uran 同時存的變更
    - 等待超過 30 秒時失敗
- **時間**：顯示為主機時區加相對時間，例：`2026-12-02 11:14 (3 min ago)`
    - 主機時區每小時重讀 (常駐的 daemon 跨過夏令時間切換後跟著改)；所有時間用現在的位移換算
    - 任何指令加 `--utc` 改用 UTC
    - 檔案一律記 UTC，例如 daemon.log、稽核檔

### Podman

**compose provider**：只支援 Docker Compose 的 `docker-compose`，偵測到 podman-compose 時拒絕。設定方式見 [installation.md](../installation.md#準備容器引擎)，或以環境變數 `PODMAN_COMPOSE_PROVIDER=docker-compose` 暫時指定。

**Podman machine**：執行中刪除再重建 `~/.uran` 或 workspace 時，會出現 `making volume mountpoint … no such file or directory`。要 `podman machine stop` 再 `start`。

### 容器引擎的時鐘

建置 image 前 (`uran start`、`uran start --rebuild`、`uran update claude`，與自動啟動時的建置) 比對這台電腦與容器引擎的時間：Podman 看使用中的 machine，Docker 看 daemon。

- 相差超過 5 分鐘時警告並說明修法，仍繼續建置；建置失敗時在錯誤後再說明一次
    - 原因通常是電腦休眠後虛擬機沒有重新校時：apt 出現 `Release file … is not valid yet`，或 TLS 憑證被當成無效
- uran 不會自己重新啟動虛擬機，因為會停掉裡面所有容器；Podman 執行 `podman machine stop` 再 `start`，Docker 重新啟動 Docker Desktop
- 查不到時間時略過，不影響建置；Podman 不是連到 machine 時 (例如 Linux 上直接執行、設了 `CONTAINER_HOST`) 也不檢查

## 命令一覽

- `uran start [--rebuild]`：啟動 egress、portia、稽核、miranda、agent 容器與背景的 core daemon
    - 一個 Agent 都沒有時先建立 `default` (對話＋指揮)，見 [Agent 與 Environment](../configuration.md#agent-與-environment)
    - db 依設定啟動
    - GitLab 啟用且設了 token 時另啟動 oberon、egress-oberon
    - WebUI 啟用且設了密碼時另啟動 titania
    - image 缺少或過期時先建置
    - [`--rebuild`](#uran-start---rebuild-與-claude-code-版本)
- `uran update [claude]`：查 Claude Code 與 uran 有沒有新版；`uran update claude` 更新 Claude Code
    - [說明](#uran-update)
- `uran stop`：停止 core daemon 與所有容器，容器保留
    - 下次 `uran start` 沿用
    - 停止期間設定改變時重建
    - 有 session 時拒絕
- `uran down`：停止並移除 core daemon、所有容器與網路
    - 保留 image、volume、workspace、Task List 與設定
    - 下次 `uran start` 重建
    - 有 session 時拒絕
- `uran agent [名稱] [--shell | --remote] [-- 參數]`：在 Agent 所屬 Environment 的容器內開 session；`--remote` 啟動 [Remote Control](agents.md#remote-control)
    - 系統沒啟動時自動 `start`
    - [說明](agents.md#uran-agent)
- `uran agent <名稱> --remove`：刪除設定 `[agents.<名稱>]`
    - 刪除 Tool 權限 `~/.uran/agents/<名稱>/`
    - 保留 workspace 的資料夾，含 CLAUDE.md
    - 有 session、持有或被指定 queued 任務時拒絕
    - 稽核 `agents` `remove`
- `uran agent <名稱> --model <模型>`：設定 Agent 的 [`model`](../configuration.md#agents名稱)
    - `default` 清除
    - 沒有設定的名稱自動建立 Agent
    - 稽核 `agents` `set`
- `uran agent <名稱> --modes <模式,…>`：設定 Agent 的[工作模式](../web/modes.md) ([`modes`](../configuration.md#agents名稱))：`chat`、`coordinate`、`tasks`
    - 取代整個清單：要列出想保留的模式，例如已開指揮時加開任務佇列為 `--modes coordinate,tasks`
    - `chat` 一律開，可寫可不寫；`--modes chat` 為只有對話
    - 稽核 `agents` `set`，開了新的模式時記 `loosening`
- `uran agent <名稱> --coordinate <Agent,…|*>`：設定開了指揮時可指揮的其他 Agent ([`coordinates`](../configuration.md#agents名稱))
- `uran agent <名稱> --mcp <Server,…>`：設定可以使用的 [MCP Server](../mcp-servers.md) (所在 Environment 的，整個取代；空字串為都不能用)
    - `*` 為全部 Agent；空字串為只有自己
    - 稽核 `agents` `set`，新增可指揮的 Agent 或改成 `*` 時記 `loosening`
- `uran agent <名稱> --thread-depth <N>`：設定 Thread 最多幾層 ([`thread_depth`](../configuration.md#agents名稱))，1..=3
    - 稽核 `agents` `set`，變大時記 `loosening`
- `uran agent <名稱> --effort <值>`：設定 [`effort`](../configuration.md#agents名稱)：`low`、`medium`、`high`、`xhigh`、`max`；`default` 清除
    - 下一個 session 或回合生效；稽核 `agents` `set`
- `uran agent <名稱> --parallel <N>`：設定同時執行的任務回合上限 ([`parallel`](../configuration.md#agents名稱))，1..=8
- `uran agent <名稱> --subagent-model <模型>`：設定 Agent 自己開的 subagent 的 [`subagent_model`](../configuration.md#agents名稱)；`default` 清除
- `uran agent <名稱> --compact on|off`：自動壓縮 context ([`compact`](../configuration.md#agents名稱))
- `uran agent <名稱> --pending-approvals <N>`、`--pending-per-action <N>`：設定等待中的核准上限 ([`pending_approvals`](../configuration.md#agents名稱) 1..=100，預設 20；同一種操作 `pending_per_action` 1..=20，預設 3)
    - 調高時需 `--yes`；稽核 `agents` `set`，調高時記 `loosening`
- `--model`、`--permission-mode`、`--modes`、`--coordinate`、`--mcp`、`--thread-depth`、`--effort`、`--parallel`、`--subagent-model`、`--compact`、`--pending-approvals`、`--pending-per-action` 可一起用，沒有設定的名稱自動建立 Agent
    - `compact_tokens`、`context_1m`、`read_gate`、`approves`、`conduct`、`disabled_tools`、`icon` 只能在 WebUI 的 Agent 頁修改 (部分欄位 Agent 可用 [`tune_self`](../mcp-tools.md#用量與自我調整) 調整)
- `uran agent <名稱> --permission-mode <mode>`：設定 Agent 的 [`permission_mode`](../configuration.md#agents名稱)：`default`、`acceptEdits`、`plan`、`auto`、`dontAsk`；`inherit` 清除
    - 不接受 `bypassPermissions`；下一個 session 生效
    - 稽核 `agents` `set`，改成較寬鬆的 mode 時記 `loosening`
- `uran agent <名稱> --rename <新名稱>`：Agent 改名：搬移 workspace 的資料夾與 Tool 權限，改寫設定
    - [說明](agents.md#改名)
- `uran agent --edit-claude [--no-ask]`：在編輯容器內修改所有 agent 共用的 Claude 設定 `~/.uran/claude/`
    - 確認差異後套用
    - [說明](../claude-settings.md#uran-agent---edit-claude)
- `uran forward <容器 port> [主機 port] [--env <名稱>]`：把 Environment (預設 `default`) 的 agent 容器內的服務轉送到主機 `127.0.0.1`
    - [說明](agents.md#uran-forward)
- `uran env list|add|remove|rename|set|assign`、`claude <名稱> show|edit|stop|review`、`components <名稱> list|add|remove|update`：Environment：agent 容器、網域與套件白名單、生命週期、Claude 設定、環境元件
    - [說明](agents.md#uran-env)
- `uran env secret list <環境>|set <環境> <名稱> [--about 說明]|pause|resume <環境> <名稱>…|unset <環境> <名稱>`：以環境變數給 agent 的 secret
- `uran env secret-file list <環境>|set <環境> <檔名> [來源檔] [--about 說明] [--mask KEY]… [--plain KEY]…|pause|resume <環境> <檔名>…|unset <環境> <檔名>`：給 agent 的機密檔案
    - [說明](agents.md#uran-env-secret)
- `uran env mcp list <環境>|add <環境> <名稱> <網址> [--secret 名稱] --yes|remove <環境> <名稱>|login <環境> <名稱>`：[MCP Server](../mcp-servers.md)
    - [說明](agents.md#uran-env-mcp)
- `uran status`：容器狀態、開著的 session 數
    - portia 為 `unhealthy`：稽核寫不進去，套件請求全部拒絕；清出磁碟空間後自動恢復，否則 `uran down` 後 `uran start`
    - agent image 的建置時間與 Claude Code 版本
    - 有設定時：`agent.apt_packages`、`agent.lsp`
    - npm 冷卻期
    - 使用者層級 Claude 設定的位置與掛載檢查：`mounted read-only` 或 `WARNING: …`
    - core daemon 是否執行；binary、設定或容器引擎在它啟動後改變時標示要再執行 `uran start` (binary 與設定的改變也可在 WebUI [套用](../web/README.md#套用設定))
    - 啟用時：WebUI 的網址，或沒有啟動的原因 (`uran start` 也會警告)
    - 等你回答的提問、待核准的數量 (不論 GitLab 是否啟用)
    - 啟用時：GitLab 輪詢狀態
- `uran task add <標題> [--body-file 檔案] [--agent 名稱]`、`add --mr <專案>!<iid>|--issue <專案>#<iid> [--agent 名稱]`、`list [--all]`、`show <id>`、`cancel <id>`、`requeue <id> [--agent 名稱]`、`questions [--all]`、`answer <提問編號> <回答>`：Task List
    - [說明](tasks.md#uran-task)
- `uran chat list [--all]`、`show <id>`、`stop <id>`：WebUI 的對話，不能開始或送出
    - [說明](tasks.md#uran-chat)
- `uran decoy list`、`ack <Environment>`：[誘餌檔](../tasks.md#誘餌檔)被碰到而鎖住的 Environment
    - `list`：Environment、時間、誘餌檔、事件
    - `ack`：解除鎖住，下一個 session 或任務回合再啟動
    - `ack` 稽核 `decoy` `ack`
    - 沒有被鎖住時 `ack` 錯誤
- `uran repo list [--agent 名稱]`、`remove <agent> <路徑>`：列出 agent 登記的 repo、刪除登記
    - [說明](agents.md#uran-repo)
- `uran audit [--since today|week|all|日期] [--section …] [--json]`：稽核報表
    - `--section requests --json`：每次 API 請求的金額與 4 種 token (原始值，供分析)
- `uran logs [-f] [服務]`：服務 log
    - [說明](#uran-logs)
- `uran network list|allow <網域>|remove <網域>|pause|resume <網域>…`：網站白名單
    - [說明](policy.md#uran-networkuran-package)
    - `<網域>` 可為 `<主機>:<port>`：[說明](policy.md#hostport)
- `uran host list|add <名稱> <帳號@主機[:port]> [--fingerprint <指紋>]|remove <名稱> [--wipe [--yes]]`：加入[遠端的 uran](../hosts.md)；`--wipe` 先[清除那一台](../encryption.md#撤銷主機)的 Secret 與金鑰
    - `allow <公鑰> [--name <名稱>] [--follow]|allow --stop`：在遠端執行，讓其他電腦的 uran 連到這台；`--name` 為那台在這裡的名稱，預設 `manager`；`--follow` 讓這台的設定[跟著](../hosts.md#設定跟著)那台，不帶時停止跟著
    - `direct <名稱> --agent <Agent>|--all|--stop`：讓那台的主對話與流程使用這台的 Agent，預設不行；`<主機>:<Agent>` 為另一台主機的，由這台轉送
    - `share-server <名稱> --env <Environment>|--stop`：讓那台的 Agent 連這台的 Agent [分享的 server](../hosts.md#連-server)，預設不行；`<主機>:<Environment>` 為另一台主機的
    - `egress <名稱> [--on|--off] [--allow <網域>]… [--revoke <網域>]…`：那台的[對外網路](../hosts.md#對外網路)由這台提供，預設關；不帶參數時顯示現況
    - `memory [<名稱> [<Agent> [--accept [--theirs <檔案>]…|--refuse] [--yes]]]|memory <名稱> --mode <ask|auto|off>`：那台的 Agent 改過的[記憶](../hosts.md#記憶)，看差異、收下或不收
- `uran ssh list|add <名稱> --to <帳號@主機[:port]> --key <檔> --known-hosts <檔> [--env 名稱] --yes|set <名稱> [--name 新名稱] [--to …] [--known-hosts <檔>] [--key <檔>] [--yes]|pause <名稱>…|resume <名稱>… --yes|remove <名稱>`：讓 agent 以 SSH 登入指定的主機；`list` 也列出公鑰
    - [說明](ssh.md)
- `uran package list|allow <npm|nuget|pypi> <名稱>|remove …|pause|resume <npm|nuget|pypi> <名稱>…`：套件白名單
- `uran package learn start|stop|review`：學習模式：暫時允許所有套件，結束後確認加入白名單
    - [說明](policy.md#學習模式)
- `uran package upstream list|add <npm|nuget> <名稱> <網址> …|remove <npm|nuget> <名稱>|public-redirect <npm|nuget> <名稱> <deny|next>|order <npm|nuget> <名稱>…`：私有套件 registry 與查詢順序
    - [說明](policy.md#私有套件-registry)
- `uran schedule list|add <agent> <名稱> <cron> <內容>|pause|resume|run|remove <id>`：[定期排程](../web/schedules.md)
- `uran flow list|show <流程>|run <流程> <任務>|stop <執行的 id>`：[流程](tasks.md#流程)
- `uran confirmations list|agree <id>…|change <id> <內容>|later <id>…`：Agent 先做、等你追認的[追認](../web/confirmations.md)
    - [說明](tasks.md#uran-confirmations)
- `uran improve list [--days <天>]|export [--days <天>] [--lesson <編號>]`：[自我改善](../improve.md)的狀況、檢討與匯出
    - [說明](tasks.md#uran-improve)
- `uran scan list|set|pause|resume|remove|try|release`：[呼叫工具前的掃描](policy.md#uran-scan)要找的內容
- `uran permission list|set <名稱> <模式> [--yes]|unset <名稱>`：權限模式 (詢問、通知、不通知、禁用)
    - [說明](policy.md#uran-permission)
- `uran encrypt [status]|on [--host <名稱>] [--yes]|off [--host <名稱>]|unlock [--host <名稱>]|rotate [--yes]`：[加密](../encryption.md) Secret、機密檔案與私鑰
- `uran secret list|set <名稱>|unset <名稱>`：秘密
    - [說明](#uran-secret)
- `uran config get [key]|set <key> <value> [--yes]|unset <key> [--yes]`：其他設定
    - [說明](#uran-config)
- `uran config migrate [--yes]`：顯示會放寬權限、等待確認的設定遷移，`--yes` 套用
    - [說明](../configuration.md#設定遷移)
- `uran confirm`：逐筆確認 WebUI 提出的 `workspace`、`gitlab.url` 變更
    - [說明](#uran-confirm)
- `uran config edit claude|claude-settings`：編輯所有 agent 共用的 `~/.uran/claude/CLAUDE.md`、`settings.json`
    - [說明](../claude-settings.md)
- `uran claude add <路徑>|<網址>|github:…|gitlab:…|<plugin>@<marketplace> [--as 種類] [--name 名稱] [--yes]`、`update <種類>/<名稱>`、`list`、`remove <種類>/<名稱>`、`marketplace list|add|remove|browse`：把 skill、plugin 等 Claude 設定加入 `~/.uran/claude/`
    - [說明](claude.md#uran-claude)
- `uran approval list [--all]|show <id>|approve <id>|deny <id>`：核准 agent 的高風險操作
    - [說明](tasks.md#核准)
- `uran backup list|restore <時間> [--host <名稱>]`：備份與還原對話、任務、記憶與設定
    - [說明](../backup.md)
- `uran db enable|disable`、`restore <時間>`、`standby [主機]`、`promote`、`keep <主機>`、`switch <主機>`、`forward [主機 port]`、`url [主機 port]`：內建 PostgreSQL
    - [說明](#uran-db)
- `uran web passwd|trust|open|cert`：WebUI
    - [說明](#uran-web)

## `uran start --rebuild` 與 Claude Code 版本

- **版本**：Claude Code 為 `latest`，建置時從 npm 取得
    - base image 以 digest 固定
    - 實際版本見 `uran status`
- `--rebuild`：agent image 不用快取重建，並重建 default 與常駐 (`lifecycle = always`) 的 agent 容器
    - 其他執行中的 Environment 在下次開 session 或系統頁的「套用」時重建
    - 其他 image 缺少或過期才建置
    - Playwright [元件](../architecture.md#環境元件)也換成最新的，其他元件不動
    - 有 session 時拒絕
    - 建置失敗時沿用舊 image 與容器
- **舊 image**：成功後清除 uran 自己被取代的 image
    - base image、build cache 與其他 image 不動
- **過舊提醒**：agent image 的系統套件或 Playwright 元件安裝超過 [`agent.image_max_age_days`](../configuration.md#agent-容器) 天時，`uran start`、`uran agent` 在 stderr 提醒

## `uran update`

容器內的 Claude Code 不自動更新 (`DISABLE_AUTOUPDATER`)，以 `uran update claude` 更新。

- `uran update`：立即查一次，列出 Claude Code 與 uran 目前與可用的版本，不更新
    - 有一個查不到時 exit code 不是 0
- `uran update claude`：先執行 `uran start` (在 WebUI 按「更新」時不執行)，有新版時只重裝 image 內的 Claude Code，其他步驟沿用建置快取
    - 開著的 session 不中斷：該 Environment 的容器在 session 都結束、下次使用時換上新版
    - 建置失敗時沿用舊 image 與容器
    - 也可以在 WebUI 的版本頁按[「更新」](../web/README.md#更新-claude-code)
    - 之後因設定改變而重建 image 時沿用這個版本，直到 `uran start --rebuild` 或 `agent.npm_min_age_days` 改變
- **可用的版本**：npm 的 `latest`；發佈未滿 [`agent.npm_min_age_days`](../configuration.md#agent-容器) 天時，是夠久的最新一版
- **每日檢查**：core daemon 執行時每 24 小時查一次，失敗後 6 小時再試，可用 [`updates.check`](../configuration.md#updates) 關閉
    - 有新版時 `uran start`、`uran agent` 在 stderr 提醒，WebUI 列在待辦與版本頁
    - 只通知，不自動更新
- **uran 的新版**：以 Homebrew 安裝時，第一次查到後 24 小時才通知，因為 formula 比 Release 晚更新

## GitLab (oberon)

設定與觸發見 [gitlab/README.md](../gitlab/README.md)，GitHub 見 [github/README.md](../github/README.md)，agent 可用的 tool 見 [mcp-tools.md](../mcp-tools.md)。

## `uran web`

畫面、權限與安全設計見 [WebUI](../web/README.md)。

- `passwd`：設定 `web.user` 的密碼
    - 從終端機不回顯讀兩次
    - 非 TTY、兩次不同時拒絕
    - 規則見 [WebUI](../web/validation.md)
    - 以 argon2id 雜湊儲存
    - 寫入主機稽核，不含密碼
    - 下次 `uran start` 套用
- `trust`：本機 CA 不存在時先產生
    - 印出 CA 憑證的位置與加入 macOS 鑰匙圈的 `security` 指令
    - uran 不自己修改鑰匙圈
    - 已設定自備憑證、或 `web.hostname` 不是 `localhost`、`*.localhost` 時，說明 WebUI 不使用本機 CA，指令仍照印 ([HTTPS 轉送](../architecture.md#https-轉送)要用)
- `cert <cert.pem> <key.pem>`：使用自備的憑證與未加密的私鑰
    - 憑證可含中繼憑證，SAN 要涵蓋 [`web.hostname`](../configuration.md#web)
    - 來源要是一般檔案，各 64 KiB 以內
    - 可經 symlink，例如 certbot 的 `live/`
    - 憑證檔含私鑰、私鑰加密、不是 PEM、已過期時拒絕
    - 30 天內到期或讀不出到期日時警告
    - 複製到 `~/.uran/tls/`，權限 0600
    - 下次 `uran start` 生效
    - SAN 不符或私鑰不配對時 WebUI 不啟動，原因在 `uran logs daemon`
    - 稽核 `settings_changed`：`key: web.cert`
- `cert --remove`：刪除自備憑證，改回本機 CA 簽發的憑證
    - `web.hostname` 是 `localhost` 時建議改用 `uran.localhost`
    - `web.hostname` 不是 `localhost`、`*.localhost` 時提醒 WebUI 不會啟動
- `open`：確認 `127.0.0.1:<web.port>` 有在監聽後，以預設瀏覽器開啟 `https://<web.hostname>:<web.port>/`
    - WebUI 沒有啟用、daemon 沒有監聽時說明原因並結束，exit 2

## `uran secret`

```
uran secret set anthropic-api-key          # 從 stdin 讀入 (終端機不回顯)
uran secret list
```

- `anthropic-api-key`、`claude-oauth-token`：agent 的認證，也可在容器內 `/login`
    - `anthropic-api-key` 有值時以 API key 執行；其他為 Claude 訂閱 (OAuth)，可觸發 GitLab 任務的人只能有一位 ([規則](../tasks.md#claude-訂閱的觸發者限制))
    - `unset anthropic-api-key` 後會停止處理 GitLab 任務時印出警告 (仍會移除)
- `github`：舊版直接交給 agent 的 GitHub PAT，不再使用，改用 [GitHub App](../github/README.md)
    - `set` 拒絕，`list` 只在還存著時列出，`uran start` 提醒移除
    - 移除：`uran secret unset github`，並到 GitHub 撤銷
- `github-app-key`：GitHub App 的私鑰：只留在主機，任何容器都拿不到
    - 從檔案讀入：`uran secret set github-app-key < <檔案>.pem`，不能在終端機貼上
- `gitlab-bot-token`：GitLab bot 的 token：只交給 oberon，agent 拿不到
- `db-password`、`db-agent-password`、`db-replica-password`：自動產生，不需要自己設定
    - 只在第一次建立資料庫的 volume 時寫進資料庫；之後 `set`、`unset` 會警告：資料庫內仍是舊密碼，要另外以 `ALTER ROLE` 改
- `registry-<名稱>`：[私有套件 registry](policy.md#私有套件-registry) 的憑證：只交給 portia，agent 拿不到
    - 只接受已設定且需要憑證的上游
    - `set` 後重建執行中的 portia
    - 上游還在時 `unset` 拒絕
- `web-password`：WebUI 的密碼雜湊
    - 只能以 `uran web passwd` 設定，`uran secret set web-password` 拒絕
    - `unset` 後的行為見 [WebUI](../web/README.md#前置條件)

值不能讀出，不接受放在參數。有設定卻因權限、格式不對而讀不到的秘密，會讓 GitLab 的留言、push 與開 MR 一律被拒，直到修好為止。

## `uran config`

```
uran config get                                        # 所有設定的實際值
uran config set agent.memory 16g
uran config set gitlab.trigger_users alice,bob --yes   # 清單以 `,` 分隔 (agent.apt_packages 也可用空白)
uran config unset agent.memory                         # 恢復預設值
```

- **設定鍵與預設**：見 [configuration.md](../configuration.md)
- `--yes`：放寬安全設定時要，各鍵的條件見 configuration.md
    - 少了時拒絕並說明
- **條款風險**：儲存後會停止處理 GitLab 任務 (Claude 訂閱且多人可觸發) 時，在 stderr 警告並列出名單；仍會儲存

## `uran confirm`

WebUI 對 `workspace`、`gitlab.url` 的變更只存成[提案](../web/README.md#設定)，在這裡確認後才套用。

```
$ uran confirm
gitlab.url (proposed 2026-12-03 10:02 (5 min ago) via WebUI by uran)
  https://gitlab.example.com → https://gitlab.corp.example
  host: gitlab.corp.example
  applying stops oberon and deletes gitlab-bot-token; set the token again afterwards
apply? [yes/no/skip]: yes
```

- **終端機**：stdin 與 stdout 都要是終端機，否則拒絕，exit 2
    - 沒有 `--yes`
- **回答**：`yes` 套用
    - `no` 拒絕並刪除提案
    - 其他或空白：略過，提案保留
- **摘要**：由 core 產生，控制、bidi、零寬字元換成 `?`
    - `gitlab.url` 只接受 ASCII 小寫的 host 並顯示
    - `workspace` 顯示展開後的絕對路徑
- **作廢**：超過 1 小時、或提出後該鍵的有效值 (套用預設值後) 改變的提案：顯示後刪除，不能套用
    - 其他設定的變更 (核准套件、白名單等) 不影響
- **套用**：每個提案只能用一次，套用前重新驗證
    - 有等待確認的遷移時拒絕
    - `workspace` 同 `uran config set workspace`：有 session 時拒絕、重跑 workspace 檢查、停止 core daemon
    - `gitlab.url` 刪除 `gitlab-bot-token`、停止 oberon 與 core daemon
    - 驗證失敗時設定不變、提案刪除，繼續下一筆
    - 新值與目前值相同時不存檔、不刪 token，顯示 `unchanged`
- **稽核**：`settings_changed`，含提案 id 與結果

## `uran logs`

| 指令 | 內容 |
|---|---|
| `uran logs [-f] <服務>` | `egress`、`portia`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`titania`、`umbriel`、`agent`、`db`、`db-relay`、`uplink`、`outlet`、`egress-hosts` |
| `uran logs [-f] agent-env-<名稱>` | default 以外的 Environment 的 agent 容器 |
| `uran logs [-f]` | 所有要啟動的服務 (含 titania) 與每個 Environment 的 agent 容器 |
| `uran logs daemon` | core daemon 與 miranda、oberon、titania 的 log，不需要容器引擎 |
| | 超過 10 MB 輪替，只保留一份；`-f` 會先讀完輪替前寫入的部分 |
| `uran logs tasks` | 任務回合每次執行的開始與結束，每行前綴 `[<agent> #<任務 id>]` |
| | agent 的輸出在[對話](../web/chats.md)，以 `uran chat show <id>` 或 WebUI 查看 |

- 輸出前把控制字元、bidi 與零寬字元換成 `?`，保留換行與 tab。
- 時間以主機時區顯示，`--utc` 時為 UTC。

## `uran db`

- `enable`、`disable`：啟用、停用內建 PostgreSQL
    - 停用時一併移除 WebUI 設的永久轉送 [`db.forward`](../configuration.md#db)
- `restore <時間>`：[還原 PostgreSQL 的備份](../backup.md#postgresql)
    - `--database <名稱>`：只還原這一個 database
- `standby <主機>`：讓那台主機的 PostgreSQL [跟著這台複製](../hosts.md#資料庫)，它現在的資料先備份再換掉
    - 不加參數：列出兩台的狀況
    - `--stop`：不再複製，兩台各用各的
- `promote`：連不上主庫時，把這台的備庫升為主庫
- `keep <主機>`：斷線時兩台都寫過，留下哪一台的資料。`manager` 是這台電腦
- `switch <主機>`：兩台都連著時換一台當主庫，不遺失資料
- 以上四個會先詢問，`--yes` 略過
- `forward [主機 port]`：把 db 轉送到主機 `127.0.0.1:<port>`，預設 port 15432
    - 給 TablePlus、DBeaver、psql 等工具，Ctrl-C 結束
    - 帳號 `agent_db_user`、資料庫 `agent_db`
- `url [主機 port]`：印出上面的連線網址
    - 含 agent 帳號的密碼，只印到終端機

## 安全設計

- **衛星與 image**：衛星原始碼內嵌在 binary，寫出時移除殘留檔案
    - `FROM` 與 `--from=` 要以 digest 鎖定
- **參數**：claude 的參數接在 `exec <Environment 的容器> claude --settings <Tool 權限>` 之後，不經 shell
- **資料目錄**：擁有者為目前使用者、0700、非 symlink
    - agent 可寫的目錄不跟隨 symlink
- **稽核**：設定變更寫入 `~/.uran/state/audit/`，放寬的記 `loosening`，不記錄秘密的值，見[稽核](../configuration.md#稽核)

compose 的執行方式見 [architecture.md](../architecture.md#安裝與資料)。
