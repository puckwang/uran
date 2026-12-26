# 資料驗證

WebUI 的其他行為見 [README.md](README.md)。

titania 與 core 用 `moons/titania/proto` 的同一套規則各驗一次。不符合就拒絕，不修正。前端在送出前把文字內容 (任務、對話、回答、GitLab 的留言與描述、CLAUDE.md) 轉成 NFC；名稱、密碼與秘密不轉。

- **所有 JSON**：無未知欄位、重複的 key
    - 型別相符，`"1"` 不等於 `1`
    - 深度 ≤ 8
- **帳號**：`[a-z][a-z0-9-]{2,31}`
- **密碼**：12 到 128 個字元，無控制字元
- **任務標題**：1 到 200 個字元，不全是空白
    - NFC
    - 無換行與看不見的字元：控制、bidi、零寬、tag 字元等
- **任務內文**：0 到 65536 bytes
    - 同標題，但允許 `\n`
- **加入的網域**：規則同 `uran network allow`
    - 已是小寫，前後無空白
    - 不以 `.` 開頭，子網域用勾選指定
    - 可為 `host:port` 或 IP，此時不能勾選子網域
- **移除的網域**：清單上的原樣，1 到 254 個可見 ASCII 字元
    - 現在被禁止的舊項目也能移除
- **套件**：生態系：`npm`、`nuget`、`pypi`
    - 名稱規則同 [`uran package allow`](../cli/policy.md#uran-networkuran-package)；npm 可含大寫，大小寫不同是不同的套件
- **ID**：1 到 2^53−1
- **設定鍵**：[級別表](README.md#設定)內的鍵，位元組完全相等
    - 大小寫、空白、多的 `.`、全形字元都拒絕
    - 一次 1 到 64 個，不可重複
- **設定值**：開關：`true`、`false`
    - 數字：0 到 10^9 的整數；`web.dev_port` 為 1024 到 65535
    - 文字：0 到 255 個字元，規則同標題，可為空
    - 選項：只能是列出的值
    - 清單：0 到 100 項，每項 1 到 255 個字元
    - 每項不含 `,` 與空白
    - `null`：恢復預設
    - core 再以 `uran config set` 的規則檢查範圍與格式
- **Secret 名稱**：`anthropic-api-key`、`claude-oauth-token`、`github`、`gitlab-bot-token`、`github-app-key`
- **Secret 值**：1 到 4095 個可見 ASCII 字元，不含空白
    - 錯誤訊息不含值
- **稽核查詢**：`source`：`host`、`tasks`
    - `days`：1 到 90
    - `q`：≤ 100 個字元，規則同標題
    - `page`：1 到 1000
    - `size`：每頁筆數，20、50、100
- **任務清單**：`status`：`open`、`all`
    - `q`：同稽核查詢，可為空；core 去掉前後空白，不分大小寫比對遮蔽後的標題
    - `agent`：空白或 agent 名稱規則
- **用量**：`range`：`1h`、`5h`、`24h`、`7d`、`30d`
    - `agent`：空白或 agent 名稱規則
- **Agent 的 CLAUDE.md 與 Tool 權限的基準**：`base`：64 個小寫 hex (開頁時內容的 SHA-256)
    - core 以目前檔案遮蔽後的內容重算，不相符就拒絕 (不寫檔、不寫稽核)
- **主機稽核篩選**：同稽核查詢，另加
    - `category`：`main`、`changes`、`logins`、`views`、`gitlab`、`all`
    - `origin`：`all`、`cli`、`web`、`daemon`
    - `event`：空白，或 1 到 64 個 `[a-z_]`，完全相等
- **Prospero 紀錄**：`kind`：`tools`、`rejected`、`hosts`、`packages`，沒有 prompt
    - `agent`：空白或 agent 名稱規則
    - `hosts`、`packages` 的 `agent` 只能空白
    - `outcome`：`all`，或這種紀錄有的結果 (`tools` 為 `failed`、`hosts` 為 `blocked`、`packages` 為 `failed`、`denied`)，其他組合拒絕
    - 其他同稽核查詢
- **log**：`service`：`egress`、`portia`、`db`、`db-relay`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`agent`、`titania`、`tasks`、`daemon`
    - `lines`：100、500、1000
- **分鐘數，整數**：學習模式：1 到 60
    - 讓 Agent 修改：1 到 480
- **流程**：步驟、連線與結果的數量、長度與連法，見[流程的內容](flows.md#流程的內容)與[限制](flows.md#限制)
- **排程**：名稱同任務標題；內容 1 到 8 KiB；cron 為 5 欄，見[排程](schedules.md#時間)
- **追認**：見[追認的 API](confirmations.md#前端-api)；送出的文字 1 到 2000 bytes，id 不重複
- **送出前的審核**：見[審核的 API](reviews.md#前端-api)；留下的項目以順序指定，遞增、不重複
- **移除檢討**：Agent 名稱與正整數的 id
- **對話附加的檔案**：
    - 檔名：1 到 200 bytes，NFC，無 `/`、`\` 與看不見的字元，前後無空白，不是 `.`、`..`
    - 大小：1 bytes 到 20 MiB；每段解碼後最多 512 KiB，合計要等於宣告的大小
    - `files`：0 到 10 個不重複的 id；core 再檢查已上傳完、屬於同一個 Environment、沒有用過
- **對話中的檔案路徑**：1 到 1024 bytes、單行、無看不見的字元；能不能開由 core 依[實際的位置](chats.md#檔案)判斷
- **[Artifact 與專案網站](artifacts.md#前端-api)**：Artifact 的 `id` 為小寫 UUID，`version` 從 1
    - `artifact.choice`：1 到 80 字元、一行，無看不見的字元
    - `site`：`<port>[/路徑]`，port 1 到 65535、不以 0 開頭；全部 1024 bytes 以內的可見 ASCII，無 `\`
    - 前端把隔離網域傳來的訊息當成不可信：只收格式正確的留言位置 (名稱 200 字以內)、同一份裡的頁面，與沒有帳號密碼的 http、https 網址 (4000 字以內)，只當文字顯示
- **Agent、Environment 名稱**：`[a-z][a-z0-9-]{0,31}`
    - Environment 不可為 `edit`
- **改名**：`{name, to}`，兩者都是上面的名稱規則
- **Agent 的頭像圖示**：`null` 、56 個圖示名稱之一或 64 個表情符號之一 (見 [`icon`](../configuration.md#agents名稱))，位元組完全相等
- **Agent 的頭像顏色、樣式**：`color` 省略、`null` 或 16 個顏色名稱之一 (見 [`color`](../configuration.md#agents名稱))，位元組完全相等；`icon_only` 省略或布林，`null` 拒絕
- **關掉的內建 tool (`disabled_tools`)**：省略或陣列，每個都是 [`disabled_tools`](../configuration.md#agents名稱) 清單內的名稱 (位元組完全相等)，不重複；`null` 拒絕
- **Agent 的同時執行數**：1 到 8 的整數
- **批次分派**：`items` 1 到 50 個，同一個 `kind`、`project`、`iid` 不重複；`kind` 為 `mr`、`issue`，`project` 為專案 id 或路徑 (core 以[由既有的 MR 建立任務](api.md#前端-api)的規則檢查)，`iid` 同 ID；`body` 0 到 16 KiB，可換行與 tab，不含其他控制、bidi、零寬字元；`start` 為布林
- **Environment**：`domains_mode`、`packages_mode`：`inherit`、`append`、`ignore`
- **給 agent 的 secret**
    - 名稱：`[A-Z][A-Z0-9_]{0,63}`，不可為系統、uran 或容器引擎使用的名稱，見 [`uran env secret`](../cli/agents.md#uran-env-secret)
    - 值：8 到 4095 個可見的 ASCII 字元，一行，不含空白；或 `null`
    - 說明：0 到 200 個字元，一行，頭尾沒有空白，無看不見的字元
- **暫停、恢復**：`paused` 必填；名稱依各自的規則，不重複，1 個到清單的上限 (網域、套件 500，secret、SSH 登入 32，機密檔案 16)
- **機密檔案**
    - 檔名：`[A-Za-z0-9][A-Za-z0-9._-]{0,63}`
    - 內容：標準的 base64，解碼後 1 byte 到 64 KiB；或 `null`
    - `mask`、`plain`：各最多 200 個 key，每個 1 到 128 個字元，無看不見的字元；同一個 key 不可兩邊都有
    - 說明：同上
- **MCP Server**
    - 名稱：同 Environment 的名稱規則，不可為 `uran`、`workspace`、`computer-use`、`ide`，不以 `uran-`、`claude-` 開頭
    - 網址：`https://` 開頭，最多 1024 個可見的 ASCII 字元，不含 `$`、`#`、`\`、引號、`{}` 等；主機為小寫的公開網域，不可帶帳號，不可為 IP 位址或內網名稱，可帶 port
    - `secret`：`null` 或上面的 secret 名稱規則
    - Agent 的 `mcp`：省略或名稱的陣列，最多 16 個，不重複；`null` 拒絕
- **SSH 登入**
    - 帳號：1 到 32 個字元，`A-Z`、`a-z`、`0-9`、`.`、`_`、`-`，不以 `-` 開頭
    - 主機：小寫的 `host:port`，規則同網域的 `host:port`，port 必填
    - host key：`<類型> <base64>`，類型為 `ssh-ed25519`、`ecdsa-sha2-nistp256`、`-nistp384`、`-nistp521`、`ssh-rsa`；core 再檢查內容與類型相符
    - 貼上的私鑰：1 到 5120 個 ASCII 字元 (含換行)；core 再檢查是完整、沒有密語的 OpenSSH 私鑰，而且同一個 Environment 沒有別的項目使用它
    - `domains`：0 到 500 項，每項 ≤ 254 bytes，網域規則同上
    - `npm`、`nuget`、`pypi`：各 0 到 500 項，每項 ≤ 214 bytes，套件規則同上
    - `package_requests`：`approve`、`deny`
    - `lifecycle`：`idle`、`always`
    - `idle_minutes`：5 到 1440
- **環境元件**：`{name, from, components, update, crates_io, allow_recent}`
    - `from`、`components`：0 到 12 項，每項 `<種類>@<版本>`，不重複；種類為 `node`、`python`、`rust`、`dotnet`、`playwright`，版本為一到三段、每段最多 5 位、開頭不補 0 的數字
    - core 再檢查 `from` 與目前的清單相同、`crates_io` 只在有 `rust` 時可用
- **Agent、Environment 的 CLAUDE.md 與 Tool 權限**：0 到 64 KiB
    - 可換行與 tab，無其他看不見的字元
    - Tool 權限另依 [Agent 的 Tool 權限](../claude-settings.md) 檢查
- **使用者層級、Environment 的 CLAUDE.md、settings.json**：0 到 256 KiB，同上
    - settings.json 依 `uran config edit` 的規則檢查
    - core 再把 Environment 的 CLAUDE.md 限制為 64 KiB
- **MR 指定**：`project`：1 到 255 bytes，id 或 `group/project`，core 再檢查
    - `iid`：同 ID
    - `body`：0 到 64 KiB
- **回覆的編輯**：1 到 64 KiB，不全是空白，NFC
    - 前端把原文同樣 NFC、CRLF 換成 LF 後比較，相同就不送內容 (發出原文)
    - 可換行與 tab，無其他看不見的字元
    - 只能在核准回覆時送出，拒絕或其他核准帶內容都拒絕
    - core 再拒絕含 uran 秘密與遮蔽記號 `[secret]`、`�` 的內容
- **draft note 的刪除**：`draft_id`：同 ID
    - core 只用任務的 MR，oberon 以 GitLab 上 bot 的 draft note 清單確認屬於這個 MR
- **套件的移除**：1 到 500 個不重複的套件，名稱規則同加入
- **draft note 的送出**：`draft_ids`：清單上看過的 id，1 到 20 個 (清單的顯示上限)，各為 ID，不可重複
    - oberon 重新列出這個 MR 的 draft，有一個不在就整批拒絕；只逐則送出這些 id
- **權限規則**：1 到 400 個不重複的名稱，各 1 到 128 個可見 ASCII 字元與空白；`mode` 必填 (可為 `null`)
    - 名稱要是內建的規則或動作；force push、丟棄變更的規則不接受，動作不能 `deny`
- **私有 registry**：生態系：`npm`、`nuget`
    - 名稱、網址、`auth`、`allow_http`、`public_redirect` (`deny`、`next`) 的規則同 [`uran package upstream add`](../cli/policy.md#私有套件-registry)
    - 憑證：1 到 4095 個可見 ASCII 字元，`basic` 可含一個 `:`
    - `ca`：0 到 64 KiB 的 PEM，只含憑證
    - 順序：該生態系所有名稱，不重複
- **repo 的刪除**：Agent 名稱與登記的路徑，路徑 1 到 1024 bytes
- **設定遷移的套用**：遷移的名稱，要是等待確認的那一個
- **轉送**：Environment 名稱
    - 容器 port：1 到 65535
    - 主機 port：1024 到 65535，省略時同容器 port；`null`、字串、重複或不認得的欄位拒絕
    - 分鐘數：1 到 480，必填
    - HTTPS 名稱：選用，1 到 63 個字元，小寫英數與 `-`，頭尾不能是 `-`，不收 `xn--` 開頭；`null` 拒絕
    - core 再拒絕小於 1024 的主機 port，永久轉送的主機 port 要等於容器 port
- **停止轉送**：主機 port：1 到 65535；Environment 名稱，省略時是 db 的 (`null` 拒絕)；HTTPS 名稱同上，選用
- **內容掃描的規則**：名稱 1 到 40 個、內容 1 到 500 個字元，一行，頭尾沒有空白，沒有看不見的字元
    - 例外最多 20 個、Agent 最多 64 個，都不可重複；`tools` 為 `null` 或 1 到 6 個不重複的類別；`results` 必填
    - core 再檢查 regex 的寫法、文字至少 4 個字元、Agent 存在、最多 50 條
- **學習模式的勾選**：0 到 500 個不重複的套件
    - 名稱規則同上，不可含 `*`

<!-- -->

- `category` 的 `main` 是變更與登入。
- `category` 的 `gitlab` 是 agent 的 GitLab 操作與 oberon 的 GitLab API 呼叫。

顯示 agent 或 GitLab 產生的文字時，core 遮蔽 8 bytes 以上的秘密。前端只以純文字顯示，看不見的字元換成 `�`；其中的 [GitLab 參照](components.md#gitlab-參照)成為連結，網址由前端組成，一律在 `gitlab.url` 之下。

例外是 Agent 提出的回覆的預覽：以 markdown-it 解析成 token，再組成 React 元素，不產生 HTML 字串，CSP 不變。

| 項目 | 處理 |
|---|---|
| HTML | 不解析，原樣顯示為文字 |
| 圖片 | 不載入 (`image` 規則關閉)：`![替代文字](網址)` 剩下 `!` 與一般的連結，同樣只有 `https:` 才是連結 |
| 網址 | 回覆預覽與 GitLab 內容不自動連結；對話的回覆自動連結有 scheme 的網址 (不猜網域)，同樣只有 `https:` 才是連結 |
| 連結 | 只有絕對的 `https:`，帶帳密的不算；其他只顯示文字 |
| | 另開分頁，`rel="noopener noreferrer"` |
| Thread | 只有對話的回覆：[提到的 Thread](threads.md#對話頁) 換成連到 uran 自己的對話頁 (`#/chats/…`) 的標籤，網址由已知的 Thread id 組成，不取自文字 |
| 其他 token | 只認得段落、標題、清單、引用、強調、刪除線、表格、程式碼、分隔線；其他的顯示內容 |
| 程式碼區塊 | 右上角有「複製」按鈕 (複製區塊的原文；滑過或聚焦時出現，觸控裝置一直顯示) |
