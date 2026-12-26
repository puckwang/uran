# Artifact 與專案網站

Agent 可以把提案、報告、圖表或開發中的網站給你看。點對話中的連結，在 Modal 裡看頁面，右邊就是同一段對話：在頁面上留言、選方案，和打的字一次送出。

| | Artifact | 專案網站 |
|---|---|---|
| Agent 怎麼給 | 在回覆寫[連結](#連結)，或用 [`show_artifact`](../mcp-tools.md#thread) | [`show_site`](../mcp-tools.md#thread)，指定 port 與路徑 |
| 內容 | HTML、SVG、Markdown、Mermaid、圖片，含頁面用到的檔案 | 容器內 `http://localhost:<port>` 的網站 |
| 在哪裡執行 | 你的瀏覽器，隔離在另一個網域 | Agent 容器內的 Chromium，你只收到畫面 |
| 容器停止後 | 看得到 | 看不到 |
| 指出位置 | [留言](#留言與選方案) | [標註](#標註) |

[`web.artifacts`](../configuration.md#web) 關閉時兩者都不能用，[`web.artifact_comments`](../configuration.md#web) 只關留言。

## 連結

Agent 在回覆中用一般的 Markdown 連結，顯示成有圖示的標籤：

```markdown
[匯出頁提案](artifact:export/index.html)        自己資料夾內的檔案
[方案 B](artifact:export/index.html#b)          打開後捲到 id 為 b 的位置
[匯出頁提案](artifact:0f8fad5b-d9cb-469f-a165-70867728950e)   別的 Thread 做的，用它的編號
```

- **送出時存一份**：uran 收到回覆時讀檔，連結固定指向那一版。之後檔案改了，舊的連結仍是舊的內容。
- **換版**：同一段對話再給一次同一個檔案就是新的一版。內容沒變時不另存。
- **打不開的**顯示成一般文字，滑過去寫原因 (找不到、太大、種類不支援等)，也告訴 Agent。
- 一則回覆最多 10 個連結。
- 對話中一般的 HTML [檔案路徑](chats.md#檔案)點了也用 Modal 打開，看的是檔案現在的內容，並存成 Artifact。

## Modal

- **頁面**在左，**對話**在右，寬度可以拖曳，對話可以收起。窄螢幕以「頁面」「對話」切換。
- 對話是點連結的那一段。從 [Artifacts 頁](#artifacts-頁)或待辦打開時，是做出它的那一段。
- 標題列可以換版本與下載。下載的是 uran 存下的這一版 (秘密已遮蔽)，有好幾個檔案時是 zip。用瀏覽器直接打開它時，沒有下面的隔離。
- Agent 交了新版：看的是最新版而且沒有未送出的留言時直接換過去，有的話先問。
- 頁面裡的連結：同一份的別頁直接切換；外部網站先顯示完整的網址，你按「開啟」才在新分頁打開。其他打不開的留在原頁。
- 頁面上的按鈕可以操作，但不會回傳給 Agent。
- 兩張圖可以並排，或拖曳前後對照。
- **Mermaid** 由 uran 提供，不必連外。`.mmd`、Markdown 內的 ` ```mermaid `，以及以 `import` 從 jsDelivr 載入 Mermaid 12 的 HTML (例如 figdoc) 都能畫圖。

| 不能用的 | 原因 |
|---|---|
| 從 CDN 載入的 script、樣式、字型、圖片 (Mermaid 除外) | 不能連外，Agent 要放在同一個資料夾 |
| `localStorage`、cookie、worker | 沒有儲存空間；worker 不受同一組規則限制 |

## 留言與選方案

按「留言」後點頁面上的位置，或選一段文字，寫要怎麼改。

- 留言與方案列在輸入框上方，和你打的字一次送出。按鈕會寫出送了什麼，例如「送出選擇和 2 則留言」。
- 編號標在頁面上。點清單中的一則，捲到那個位置。一份最多 30 則。
- 還沒送出的留著，關掉 Modal 再開還在；重新整理頁面就沒有了。
- 方案由 Agent 列出，可以標一個推薦；都不滿意時選「都要再改」。選了方案不等於核准 push、合併或改設定。
- Agent 等你選的列在[待辦](inbox.md)的「提問」。你在那段對話回話後就不再列出。

送出的文字，Agent 收到的和你在對話中看到的相同：

```text
「匯出頁提案」 第 2 版：選「B 分頁」
1. 「匯出 CSV」button：放到「新增訂單」右邊
2. 「圖」img#chart (左 50%、上 20%)：標題加上單位

先做這個，其他之後再說
```

## Artifacts 頁

左側導覽的「Artifacts」列出所有對話做的，等你選的在最前面，其他依更新時間。可以搜尋名稱、檔名與對話，也可以依 Agent 篩選。刪除對話時一起刪除。

## 接收檔案

core 在 Agent 的容器內以 agent 的身分讀檔，不在主機上讀 workspace。只收一般檔案，路徑上不能有 symlink。

- **一起帶上**：頁面寫到的 CSS、JS、JSON、圖片、字型、影音與別頁，只限主檔所在的資料夾與子資料夾。讀不到的告訴 Agent。
- **秘密**：文字檔中 uran 保存的秘密會遮蔽。二進位檔含有秘密時不收那個檔案。

| 上限 | 超過時 |
|---|---|
| 每版合計 16 MiB；頁面要是 UTF-8 文字 | 拒絕 |
| 每版 200 個檔案，往下找 5 層 | 其他的不帶 |
| 一組 12 張圖片、6 個方案 | 拒絕 |
| 每份 20 版 | 刪除最舊的一版 |
| 每段對話 50 份 | 拒絕新的，舊的仍可以換版 |
| 合計 1 GiB | 先刪已封存對話的，仍超過就拒絕 |

檔案存在 `~/.uran/artifacts/<id>/<版本>` (0600)，不掛進任何容器，也不上傳到外部。

## 隔離

Artifact 的 script 可以執行，但連不到任何外部位置，也碰不到 uran。靠四層一起擋：

1. **另一個網域**：由 `https://uran-artifact.localhost:<web.port>` 提供，不帶 uran 的 cookie。它只有固定的檔案 (空白頁、uran 的 script 與 Mermaid)，沒有登入與 API；內容由 uran 的頁面以 `postMessage` 傳進去。
2. **sandbox**：只有 `allow-scripts`、`allow-downloads`、`allow-modals`。讀不到 uran 的頁面，也不能開新視窗。
3. **CSP**：`default-src 'none'`、`worker-src 'none'`。頁面自帶的 CSP 會移除，不能自己放寬。子頁以 `srcdoc` 放進同一份文件，沿用同一組規則。
4. **`Connection-Allowlist`**：Chrome 152 起支援的 header，擋下 CSP 漏掉的 WebRTC、DNS 預查與預先連線。

頁面用到的檔案換成 `data:` 後放進去，所以 `script-src` 允許 `data:`。頁面本來就能執行 inline script，`data:` 不會多出能力。

外部連結只送網址給 uran 的頁面，由它檢查是 `https://` 或 `http://`、沒有帳號密碼，再問你。

載入前先試一個應該被第 4 層擋下的連線。沒被擋下 (瀏覽器不支援) 或試不出結果時，改成只顯示靜態內容：不執行 Agent 的 script，移除 `<link>`、`<meta>`、內嵌的框架與連結的網址，並顯示原因。Mermaid 這時顯示原始碼。留言與連結照樣能用。

不用 `artifact.uran.localhost`：瀏覽器把它和 `uran.localhost` 當成同一個 site。`web.hostname` 因此不能是 `uran-artifact.localhost` 或它的子網域。

### 憑證

`uran-artifact.localhost` 的憑證由 uran 的本機 CA 簽發，信任過 CA 就不必再做。使用[自備憑證](README.md#設定與資料)時，另外執行一次 `uran web trust`。

10 秒內連不上這個網域時顯示原因：憑證還沒信任，或瀏覽器不會把 `*.localhost` 指到本機。後者要在 `/etc/hosts` 加上 `127.0.0.1 uran-artifact.localhost`。不會改用 uran 自己的網域顯示。

## 專案網站

Agent 在容器內啟動開發伺服器後，以 `show_site` 給你一張卡片。按「開啟」時，core 才在容器內啟動 Chromium，畫面在同一個 Modal。關閉 Modal，或 10 秒沒有讀取畫面，它就結束，登入狀態與 cookie 一併刪除。

- 操作：按「操作」後可以點、捲動與打字，規則與[接手瀏覽器](chats.md#接手瀏覽器)相同，每次先提醒風險。
- 網址：顯示完整的網址，可以改 `localhost` 的 port 與路徑、重新載入。頁面內的連結照常運作，外部網站受 Environment 的[網路白名單](../cli/policy.md)限制。
- 切到別的瀏覽器分頁超過 10 秒也算沒有讀取，回來時從卡片的網址重新開始；操作中不會。
- 寬度：桌面 (1280×800) 或手機 (390×844)。
- 開發伺服器要一直執行，所以 tool 說明要 Agent 以 `uran-bg` 啟動。連不上時畫面是 Chromium 的錯誤頁，按「重新載入」再試。
- Environment 沒有安裝 Chromium 時顯示「要先安裝 Chromium」。

## 標註

[瀏覽器畫面](chats.md#標註畫面)與專案網站按「標註」，在當時的畫面上指出位置。

- 工具：選元素、方框、箭頭、畫筆。每個標記有編號，可以各寫一句話。
- 按「加入對話」後，圖片成為輸入框的[附加檔案](chats.md#附加檔案)，文字列出每個標記。你補完再送出。

```text
訂單頁 (localhost:5173/orders) 的標註，元素名稱取自頁面：
1. button.export「匯出 CSV」：按鈕放到「新增訂單」右邊
2. td.amount「NT$ 1,280」：金額靠右對齊
```

- 方框、箭頭、畫筆的元素名稱取自方框中央、箭頭尖端與筆畫的中央。
- 讀不到元素時沒有「選元素」，其他工具照常。
- 畫面裡的秘密不遮蔽。

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats/artifacts?id=&artifact=` | 一段對話的 (`id`)、一份 (`artifact`)，都空白時為全部：`{artifacts: [{id, title, name, kind, chat, chat_title, agent, main, updated_ms, options, recommended, waiting, answer, versions: [{version, bytes, created_ms}]}], truncated}`。最近更新的在前，版本由新到舊；查全部時等你選的在前，只有最新的一版，最多 200 份或 768 KiB，還有沒列出的時 `truncated` 為 `true`；`kind` 為 `html`、`svg`、`markdown`、`mermaid`、`image`；做出它的是 Thread 時 `main` 為主對話 |
| `GET /api/chats/artifact?id=&version=&part=` | 一版的第 `part` 段 (從 0，一段 512 KiB)：`{data, parts}`，`data` 為 base64；已刪除時 `parts` 為 0。接起來的格式見[下面](#一版的格式) |
| `POST /api/chats/artifact/open` | 存下對話中寫到的檔案現在的內容：`{id, path}`，回 `{id, version, problem}`；打不開時 `problem` 為 `missing`、`kind`、`refused`、`large`、`text`、`many` (這段對話已達上限)、`full` (空間滿了)、`failed` (存不了)、`stopped` |
| `POST /api/chats/send` 的 `artifact` | 這一則是看著哪一份寫的：`{id, choice?}`。只用來記下選了哪一個與不再等你，不會加字給 Agent |
| `GET /api/chats/browser?…&site=` | 有 `site` 時是專案網站，沒有開著就啟動；格式 `<port>[/路徑]`。其他欄位見[瀏覽器畫面](chats.md#前端-api)，`problem` 為 `chromium` 時沒有安裝 Chromium |
| `POST /api/chats/browser/go` | 專案網站換網址、換寬度或重新載入：`{id, site?, phone?}`；兩個都沒有時重新載入目前的頁面 |
| `POST /api/chats/browser/elements` | 畫面上的元素：`{id, site?}`，回 `{width, height, elements: [{x, y, w, h, label}]}`，最多 1500 個 |

`browser/hold`、`browser/input`、`browser/elements` 的 `site: true` 指專案網站，省略為 Agent 的瀏覽器。

`uran-artifact.localhost` 只接受 `GET`：`/` (空白頁)、`/static` (不執行 script 的空白頁)、`/probe` 與 `/lib/` 下的固定檔案，其他一律 404。uran 自己的網域另有 `/probe` 供偵測使用，回空的 204，是唯一接受跨站請求的路徑。

### 一版的格式

第一行是 JSON `{"files": [{"path", "bytes"}], "labels": []}`，換行後依序接上各檔的內容。第一個檔案是主檔，`labels` 是一組圖片各自的說明。

### op

`chats.artifacts`、`chats.artifact`、`chats.artifact_open`、`chats.browser_go`、`chats.browser_elements`。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: artifact` | 對話 id、Artifact 的 id、版本、檔名、大小、SHA-256，寫不進去就不收 |
| `chat`，`action: site`，`via: agent` | `show_site`：對話 id、port |

## 限制

風險見[已知風險](../security.md#已知風險)。

- 偵測與四層隔離只在 Chromium 159 實測。目前沒有查到 Firefox 與 Safari 支援 `Connection-Allowlist`，它們顯示靜態內容。
