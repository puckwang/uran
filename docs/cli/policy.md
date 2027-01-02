# 網路與套件白名單的命令

`uran network`、`uran package`。共通行為與命令一覽見 [CLI](README.md)。

## `uran network`、`uran package`

```
uran network allow example.com
uran network allow .example.com --yes      # 含所有子網域
uran network allow github.com              # agent 直接讀公開 repo 時；私有 repo 與 push 用 GitHub connector
uran network allow db.example.com:5432 --yes   # 指定 port 的 TCP 連線
uran network pause github.com              # 暫停：留在清單上，但不允許連線
uran network resume github.com             # 恢復 (含子網域的需 --yes)
uran package allow npm @types/* --yes      # 含 * 需 --yes
uran package pause npm react vue           # 一次多個，全部成功才存檔
uran package resume npm react vue          # 含 * 的需 --yes
uran package allow npm JSONStream          # npm 名稱區分大小寫
```

- **預設**：只有 `api.anthropic.com` 與 `platform.claude.com`
    - `platform.claude.com`：claude.ai 帳號 `/login` 的 OAuth
    - 其他網域都要自行加入，含 GitHub
    - 執行過 `allow` 或 `remove` 後，之後新增的預設網域不自動加入
    - Environment 的 agent 容器另外一律允許上面兩個網域
- **拒絕的網域**：頂級網域
    - 公共後綴，例如 `com.tw`
    - 萬用 DNS，例如 `nip.io`
    - 指向主機或區域網路的名稱，例如 `host.docker.internal`
    - 這類名稱的頂級網域：`internal`、`localhost`、`local`、`arpa`、`lan`、`home`、`corp`
    - WebUI 用同一套規則
- **套用**：網域：執行中的 egress 重新載入，不中斷其他連線 (移除、暫停 `host:port` 時[例外](#hostport))；套件：重建執行中的 portia
    - 確認不到新白名單生效就改為重建 egress，重建也失敗時回報錯誤 (白名單已存檔)，見 [architecture.md](../architecture.md#白名單的套用)
- **暫停**：`pause` 的網域與套件留在清單 (`list` 標 `(paused)`)，但不寫進 egress、portia 的白名單，套用方式同 `allow`
    - 一次可以給多個：先逐一檢查，有一個不行就都不改；只套用一次，稽核也只寫一筆，多個時以 `items` 列出
    - 只比對清單上的原樣 (小寫、含子網域時以 `.` 開頭)：`github.com` 與 `.github.com` 是不同的兩筆
    - 只影響全域白名單：Environment 自己的清單 (`append`、`ignore`) 有同一項時仍允許
    - 套件只擋下載，已經裝好的不受影響；名稱的比對同下方的「套件名稱」
    - `api.anthropic.com`、`platform.claude.com` 不能暫停，也不能 `remove`
    - 不在清單上、已是那個狀態的拒絕；`remove` 時暫停狀態一併清除
    - 仍被生效中的其他項目涵蓋時拒絕 (例：有 `.github.com` 時暫停 `github.com`，有 `10.0.0.5` 時暫停 `10.0.0.5:80`；有 `@types/*` 時暫停 `@types/node`)，要先暫停涵蓋的那筆，或一起暫停
    - 套件：`allow`、`resume` 會連帶允許暫停中的項目時拒絕 (例：暫停 `Dapper` 後允許 `dapper`，暫停 `@types/node` 後允許 `@types/*`)，暫停的範圍內也不能另外允許一個；先恢復或移除那筆
    - 暫停中的 `allow` 時拒絕，用 `resume` 恢復；Agent 也不能以 `request_package`、`add_package` 要求它
    - 稽核 `settings_changed` 的 `op` 為 `pause`、`resume`；`resume` 記 `loosening`
- **移除**：仍被生效中的其他項目放行 (含只有一部分 port) 時照樣移除，並列出是哪一筆仍允許它
- **舊項目**：白名單有現在的規則不允許的項目時，`uran start` 逐項警告並提示 `uran network remove <網域>`
    - 移除前仍然生效

- **套件名稱**：最長 214 字元，`*` 代表任意長度字元，不收編碼過的字元 (`%2f`)
    - npm：英數字與 `@ / . _ ~ -`；大小寫要完全相同，允許 `JSONStream` 不會放行 `jsonstream`，反之亦然
    - NuGet 不分大小寫，PyPI 依 PEP 503 正規化

### `host:port`

放行一台主機的一個 TCP port，例如資料庫、SSH、內部服務。沒寫 port 的項目只放行 80、443。

- **寫法**：`<主機>:<port>`，一律要 `--yes`；`uran env` 的 `domains` 也可以
    - 主機：網域，或 IPv4 (可在區域網路)；可用 `.internal`、`.lan` 等內部名稱
    - 只寫 IPv4 (`192.168.1.10`) 時放行那台的 80、443，同樣要 `--yes`，以下的規則也適用
    - 一筆只有一台主機：不接受子網域、CIDR、port 範圍、IPv6
- **拒絕**：loopback、link-local (含雲端 metadata)、multicast、uran 自己的網段與名稱，port 3128、5140
    - 名稱解析到這些位址時，egress 在連線時拒絕
    - 主機自己的區域網路 IP 分辨不出來，加入前確認
- **移除、暫停**：重建 egress，切斷既有的連線；其他 agent 的連線也會中斷一次
    - 仍由 [`uran ssh`](ssh.md) 的金鑰放行時會提示是哪一把
- **agent 端**：沒有直接對外的網路，連線要經 egress
    - 使用 `HTTP_PROXY` 的程式照常使用：`http://192.168.1.10:8080` 可直接連，不用改網址
    - 其他程式：`uran-connect --listen 5432 db.example.com:5432`，再連 `127.0.0.1:5432`
    - `uran-connect` 的規則預設 `notify`
- **稽核**：只有 method、目的地、時間與位元組數，看不到內容；CONNECT 在連線結束時才寫入
    - `http://` 的原始紀錄另有網址的路徑，不含 query 與帳密；報表與 WebUI 的稽核頁只顯示主機
- SSH 用 [`uran ssh`](ssh.md)：會一併放行 (只收 CONNECT)，agent 讀不到私鑰

### 學習模式

相依樹太大、逐一允許不實際時使用。

```
uran package learn start --yes             # 預設 15 分鐘 (--minutes 1..60)
uran agent                                 # 讓 agent 安裝套件
uran package learn stop                    # 提早結束並審查；到期則用 review
```

- **start**：要 `--yes`，稽核記 `loosening`
    - Portia 對不在白名單的套件只記錄不阻擋，稽核 reason `learn-mode`
    - 待審查時不能再 start
    - 其他指令會提示學習中或待審查
- **Agent 申請**：Agent 也能以 [`request_learn_mode`](../mcp-tools.md#請求) 提出分鐘數與原因，你核准才開始，結束與審查相同
    - 以 [`agents.<名稱>.request_learn_mode`](../configuration.md#agents名稱) 關閉
- **結束**：到期由 Portia 自行恢復阻擋，不依賴 uran
    - `stop` 提早結束
    - 容器時鐘落後時，主機時鐘到期後的下一個 uran 指令也會結束
- **review**：確認 Portia 已恢復阻擋
    - 列出期間下載、不在白名單的套件；下載它的 Environment 都已自己允許的不列
    - 確認後加入全域白名單，拒絕則全部捨棄；`packages_mode = ignore` 的 Environment 不看全域白名單，要另外以 `uran env set` 加入
    - 等待確認期間在 WebUI 審查完或重新開始學習時中止，不變更
    - 可能含開始當天稍早的下載

期間 agent 可下載任何套件，含惡意套件。只在信任當下工作時使用。

### 私有套件 registry

Portia 依序查詢各上游，以第一個有該套件的為準。只限 npm 與 NuGet。設定欄位見 [configuration.md](../configuration.md#私有套件-registry)，Portia 的行為見 [moons/portia/docs/configuration.md](../../moons/portia/docs/configuration.md#npmupstreamsnugetupstreams)。

```
uran package upstream add npm nexus https://nexus.example.internal/repository/npm-group/ --auth bearer --yes   # 接著從 stdin 讀 token
uran package upstream add nuget feed https://nexus.example.internal/repository/nuget-group/index.json --auth basic --yes   # 帳號:密碼
uran package upstream list                 # 生態系、順序、名稱、網址
uran package upstream order npm nexus public
uran package upstream public-redirect npm nexus next --yes   # 被轉向公有 registry 的套件改查下一個上游
uran package upstream remove npm nexus --yes
uran secret set registry-nexus             # 更換憑證
```

- `list`：每行 `<生態系> <順序> <名稱> <網址>`，另標示認證、`ca`、`http`、`public_redirect=next`
- `add`：一律要 `--yes`
    - 新的上游排在最前面
    - 清單原本是空的時候，公有 registry `public` 補在它後面
    - `--auth` 不是 `none` 時從 stdin 讀憑證，終端機不回顯
    - 憑證存成秘密 `registry-<名稱>`
- `add` 的選項：`--auth none|basic|bearer|apikey`，預設 `none`
    - `basic` 的值為 `帳號:密碼`
    - `apikey` 為 `X-NuGet-ApiKey`，只限 nuget
    - `--ca <PEM 檔>`：私有 CA，這個上游只信任它
    - `--allow-http`：接受 `http://`，憑證以明文傳送
    - `--public-redirect deny|next`：同下方 `public-redirect`，預設 `deny`
- `public-redirect <npm|nuget> <名稱> <deny|next>`：改既有 registry 的設定；改成 `next` 要 `--yes`
- `remove`：`public` 為公有 registry
    - 移除私有 registry 後，公有 registry 仍在清單或清單變空時要 `--yes`
    - 它的套件名稱改由公有 registry 解析
    - 憑證一併刪除
    - 只剩 `public` 時清單清空，等同預設
- `order`：依新的順序列出該生態系所有名稱
    - `public` 排到任何私有 registry 之前時要 `--yes`
- **名稱**：小寫英數字與 `-`，最長 32 字元
    - npm 與 nuget 之間也不重複
    - `public` 保留
- **網址**：只接受 `https://<小寫主機或 IPv4>[:port]/<路徑>`
    - `http` 要 `--allow-http`
    - 不含帳密、query、fragment、編碼字元、`.` 與 `..`
    - nuget 要是 service index，結尾 `.json`
    - 拒絕主機本身：`localhost`、`127.*`、`0.*`、`host.docker.internal` 等
    - 拒絕 `169.254.*`、雲端 metadata 位址與 uran 的服務名稱，如 `portia`、`egress`、`db`
    - 只檢查網址字面
    - 以 DNS 名稱設定時，名稱解析到本機或 metadata 位址不會被擋
    - IPv4 只接受點分十進位，數字、十六進位、八進位等其他寫法拒絕
- **套用**：立即重建執行中的 portia
    - agent 的 egress 白名單不變
    - npm registry 的主機改變時，agent 容器在重建後才指到 Portia：沒有開著的 session 時執行 `uran start`
- **專案的 `.npmrc` 為 scope 指定 registry** (`@corp:registry=https://npm.corp.example/npm/`)：以同一個網址 `add` 之後照常 `npm install`，不必改 `.npmrc` 或 lock 檔
    - 套件仍要在白名單內，如 `uran package allow npm '@corp/*' --yes`
    - 以 `add` 設定的憑證為準，`.npmrc` 裡的 token 不會送到 registry
    - `.npmrc` 的網址要在設定的網址之下，否則 npm 顯示 `registry-path-not-configured`
    - `.npmrc` 指定的 registry 排在另一個私有 registry 之後，而前面的也有這個套件時，以前面的為準
    - registry 的主機也在網域白名單 (含 MCP Server) 時，那個 Environment 照舊直接連線，不經 Portia，讓同一主機上的 git、API 繼續可用。要經 Portia 就把它移出白名單
    - `http` 或非標準 port 也可以：`uran package upstream add npm nexus http://nexus.corp.example:8081/npm/ --allow-http --yes`，`.npmrc` 寫同一個網址
    - 不支援以 IP 位址表示的 registry (`http://10.0.0.5:8081/`)：uran 依主機名稱把連線指到 Portia。專案與這裡都改用主機名稱
    - 其他不支援的：`http` 用 8443；同一個 port 有的 registry 用 `http`、有的用 `https` (先設定的有效)；套件檔的網址不在設定的網址之下的 registry
    - 子網域也不經 egress：registry 是 `corp.example` 時，agent 連不到白名單內的 `api.corp.example`
- **redirect 到公有 registry**：預設只有上游回 404 才查下一個，redirect 到其他主機時安裝失敗 (502)
    - GitLab 的 npm registry 開著 package forwarding 時，找不到的套件會 redirect 到 npmjs。建議在 GitLab 關閉 (群組或管理員設定)
    - 關不掉時把那個 registry 設為 `public-redirect next`：轉向公有 registry 的同一個套件視為沒有，改查下一個上游；其他 redirect 仍拒絕，白名單照舊，Portia 不跟隨 redirect
    - 風險 (dependency confusion)：私有套件被刪除、憑證失效或權限不足而被轉向時，別人在公有 registry 註冊的同名套件會取代它
- **缺少憑證**：`uran start`、`uran agent` 拒絕執行，並提示 `uran secret set registry-<名稱>`

順序的風險見 [security.md](../security.md#已知風險)。

## `uran permission`

要核准的動作與 managed-settings 規則的[權限模式](../configuration.md#權限模式) (`deny`、`ask`、`notify`、`silent`)。

```console
$ uran permission set forward notify --yes
saved; applies to the next request
$ uran permission list
package	ask	default ask
forward	notify	default ask
…
Bash(tmux kill-*)	notify	default notify
Bash(git config *)	deny	default deny	high risk
```

- `list`：動作與規則目前的模式、預設，高風險的規則標 `high risk`
- `set <名稱> <模式>`：名稱是動作 (`package`、`component`、`forward`、`transfer`、`schedule`) 或規則 (例：`'Bash(tmux kill-*)'`)
    - 動作只有 `forward` 能 `deny`；規則要是內嵌的 (force push、丟棄變更的規則由 `gitlab.force_push`、`agent.git_discard` 設定)
    - 放寬要 `--yes`
- 整組規則以 `uran config set permissions.redefine|permissions.package_source <模式>` 一次設定，`list` 在每條規則後標出所屬的鍵 ([分類](../configuration.md#權限模式))
- `unset <名稱>`：回到預設；預設比目前寬時要 `--yes`
- WebUI 的「設定 → 內建規則」可做同樣的修改
- **生效**：動作立即生效；規則重寫 managed-settings，agent 下次啟動時生效
- **稽核**：寫入主機稽核 (`settings_changed`，`key` 為 `permissions`)

## `uran scan`

[呼叫工具前的掃描](../security.md#呼叫工具前的掃描)的規則：找什麼、命中時怎麼辦。

```console
$ uran scan set "我的 Email" --pattern me@example.com
saved; applies to the next tool call
$ uran scan set 手機 --pattern '09[0-9]{2}-?[0-9]{3}-?[0-9]{3}' --regex --action ask --tool web --tool mcp
saved; applies to the next tool call
$ uran scan list
scan: on; checks commands, scripts, web, mcp, posts
results: on; checks web, mcp, hosts, output, agents
uran:overrides	notify
…
我的 Email	block	string me@example.com
手機	ask	regex 09[0-9]{2}-?[0-9]{3}-?[0-9]{3}	tools: web, mcp
$ uran scan try "我的 Email" "寄給 ME@example.com"
match: characters 4-17
```

- `set <名稱>`：新增或修改，修改時沒寫的選項不變。欄位見[設定](../configuration.md#tool_scan)
    - `--action block|ask|notify`、`--regex [true|false]`
    - `--agent <名稱>` 可重複，`all` 為全部；`--tool <類別>` 可重複，`shared` 為跟著共用的設定；`--except <文字>` 可重複，`none` 清空
- `pause`、`resume`、`remove <名稱>`
- `try <名稱> <文字>`：看會不會命中，不送出也不記錄
- 檢查得比原本少的修改要 `--yes`，包括換掉 `--pattern`、加例外、暫停與移除
- 要檢查哪些工具以 `uran config set tool_scan.<類別> true|false` 設定
- `set <名稱> --results`：檢查 Agent 讀到的內容，不是送出的 (`--results false` 改回)
- 內建規則以 `uran config set tool_scan.results.<組> off|notify|ask|block` 設定，`list` 會列出目前的值，見[工具結果的掃描](../security.md#工具結果的掃描)
- `release [<對話>]`：解除一段對話「對外的動作都要核准」；省略時列出這些對話與原因。稽核記為 `settings_changed`，`op` 為 `release`
- WebUI 的「設定 → 內容掃描」可做同樣的修改
- **生效**：下一次使用工具
- **稽核**：`settings_changed`，`key` 為 `tool_scan.rules`，不含要找的內容
