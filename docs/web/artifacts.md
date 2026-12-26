# Artifact 與專案網站

Agent 可以把報告、圖表或開發中的網站放到對話旁邊給你看。你在上面圈出位置、寫下要改的地方，再連同訊息送出。

| | Artifact | 專案網站 |
|---|---|---|
| Agent 的 tool | [`show_artifact`](../mcp-tools.md#thread)，指定自己資料夾內的檔案 | [`show_site`](../mcp-tools.md#thread)，指定 port 與路徑 |
| 內容 | HTML、SVG、Markdown、Mermaid | 容器內 `http://localhost:<port>` 的網站 |
| 在哪裡執行 | 你的瀏覽器，隔離在另一個網域 | Agent 容器內的 Chromium，你只收到畫面 |
| 容器停止後 | 看得到 | 看不到 |

兩者在對話中都是一張卡片，按「開啟」才顯示。位置與[瀏覽器畫面](chats.md#瀏覽器畫面)相同：預設在對話右邊，可以換到上方，也可以拖曳調整大小。一次只開一個。

## Artifact

- **換版**：同一段對話再交一次同一個檔案就是新的一版。內容沒變時不另存。面板預設顯示最新版，可以切回舊版。
- **找回來**：「⋯ → Artifact」列出這段對話的全部。
- **下載**：下載的是 Agent 交出的原檔。直接用瀏覽器打開它時，沒有下面的隔離。
- **按鈕**：頁面上的按鈕可以操作，但不會回傳給 Agent。
- **Mermaid**：由 uran 提供，不必連外。`.mmd`、Markdown 內的 ` ```mermaid `，以及以 `import` 從 jsDelivr 載入 Mermaid 12 的 HTML (例如 figdoc) 都能畫圖。

| 不能用的 | 原因 |
|---|---|
| 其他從 CDN 載入的 script、樣式、字型、圖片 | 不能連外，Agent 要寫在檔案內 (圖片用 `data:`) |
| 外部連結 | 點了不會開啟 |
| `localStorage`、cookie | 沒有儲存空間，偏好不會記住 |

### 隔離

Artifact 的 script 可以執行，但連不到任何外部位置，也碰不到 uran。靠四層一起擋：

1. **另一個網域**：由 `https://uran-artifact.localhost:<web.port>` 提供，不帶 uran 的 cookie。它只有固定的檔案 (空白頁、uran 的 script 與 Mermaid)，沒有登入與 API；內容由 uran 的頁面以 `postMessage` 傳進去。
2. **sandbox**：只有 `allow-scripts`、`allow-downloads`、`allow-modals`。讀不到 uran 的頁面，也不能開新視窗。
3. **CSP**：`default-src 'none'`。頁面自帶的 CSP 會移除，不能自己放寬。
4. **`Connection-Allowlist`**：Chrome 152 起支援的 header，擋下 CSP 漏掉的 WebRTC、DNS 預查與預先連線。

載入前先試一個應該被第 4 層擋下的連線。沒被擋下 (瀏覽器不支援) 或試不出結果時，改成只顯示靜態內容：不執行 Agent 的 script，移除 `<link>`、`<meta>`、內嵌的框架與連結的網址，並顯示原因。Mermaid 這時顯示原始碼。

不用 `artifact.uran.localhost`：瀏覽器把它和 `uran.localhost` 當成同一個 site。`web.hostname` 因此不能是 `uran-artifact.localhost` 或它的子網域。

### 憑證

`uran-artifact.localhost` 的憑證由 uran 的本機 CA 簽發，信任過 CA 就不必再做。使用[自備憑證](README.md#設定與資料)時，另外執行一次 `uran web trust`。

面板 10 秒內連不上這個網域時顯示原因：憑證還沒信任，或瀏覽器不會把 `*.localhost` 指到本機。後者要在 `/etc/hosts` 加上 `127.0.0.1 uran-artifact.localhost`。不會改用 uran 自己的網域顯示。

### 接收檔案

core 在 Agent 的容器內以 agent 的身分讀檔，不在主機上讀 workspace。只收一般檔案，路徑上不能有 symlink。內容中 uran 保存的秘密會遮蔽。

| 上限 | 超過時 |
|---|---|
| 每版 5 MiB，要是 UTF-8 文字 | 拒絕 |
| 每份 20 版 | 刪除最舊的一版 |
| 每段對話 50 份 | 拒絕新的，舊的仍可以換版 |
| 合計 1 GiB | 先刪已封存對話的，仍超過就拒絕 |

檔案存在 `~/.uran/artifacts/<id>/<版本>` (0600)，不掛進任何容器，也不上傳到外部。隨對話刪除。

## 專案網站

Agent 在容器內啟動開發伺服器後，以 `show_site` 給你一張卡片。按「開啟」時，core 才在容器內啟動 Chromium。關閉面板，或 10 秒沒有讀取畫面，它就結束，登入狀態與 cookie 一併刪除。

- 操作：按「操作」後可以點、捲動與打字，規則與[接手瀏覽器](chats.md#接手瀏覽器)相同，每次先提醒風險。
- 網址：顯示完整的網址，可以改 `localhost` 的 port 與路徑、重新載入。頁面內的連結照常運作，外部網站受 Environment 的[網路白名單](../cli/policy.md)限制。
- 切到別的瀏覽器分頁超過 10 秒也算沒有讀取，回來時從卡片的網址重新開始；操作中不會。
- 寬度：桌面 (1280×800) 或手機 (390×844)。
- 開發伺服器要一直執行，所以 tool 說明要 Agent 以 `uran-bg` 啟動。連不上時畫面是 Chromium 的錯誤頁，按「重新載入」再試。
- Agent 的 image 沒有 Chromium 時顯示「要先安裝 Chromium」。

## 標註

按「標註」，在當時的畫面上指出位置。瀏覽器畫面、Artifact 與專案網站用同一套。

- 工具：選元素、方框、箭頭、畫筆。每個標記有編號，可以各寫一句話。
- 按「加入對話」後，圖片成為輸入框的[附加檔案](chats.md#附加檔案)，文字列出每個標記。你補完再送出。

```text
訂單頁 (localhost:5173/orders) 的標註，元素名稱取自頁面：
1. button.export「匯出 CSV」：按鈕放到「新增訂單」右邊
2. td.amount「NT$ 1,280」：金額靠右對齊
```

- 方框、箭頭、畫筆的元素名稱取自方框中央、箭頭尖端與筆畫的中央。
- Artifact 的畫面由頁面自己重畫。畫不出來時底圖是空白，只有元素的外框與你畫的線條。
- 讀不到元素時沒有「選元素」，其他工具照常。
- 畫面裡的秘密不遮蔽。

## 介面

### 前端 API

| Method 與路徑 | 用途 |
|---|---|
| `GET /api/chats/artifacts?id=` | 這段對話的 Artifact：`{artifacts: [{id, title, name, kind, versions: [{version, bytes, created_ms}]}]}`，最近更新的在前，版本由新到舊；`kind` 為 `html`、`svg`、`markdown`、`mermaid` |
| `GET /api/chats/artifact?id=&version=&part=` | 一版的第 `part` 段 (從 0，一段 512 KiB)：`{data, parts}`，`data` 為 base64；已刪除時 `parts` 為 0 |
| `GET /api/chats/browser?…&site=` | 有 `site` 時是專案網站，沒有開著就啟動；格式 `<port>[/路徑]`。其他欄位見[瀏覽器畫面](chats.md#前端-api)，`problem` 為 `chromium` 時沒有安裝 Chromium |
| `POST /api/chats/browser/go` | 專案網站換網址、換寬度或重新載入：`{id, site?, phone?}`；兩個都沒有時重新載入目前的頁面 |
| `POST /api/chats/browser/elements` | 畫面上的元素：`{id, site?}`，回 `{width, height, elements: [{x, y, w, h, label}]}`，最多 1500 個 |

`browser/hold`、`browser/input`、`browser/elements` 的 `site: true` 指專案網站，省略為 Agent 的瀏覽器。

`uran-artifact.localhost` 只接受 `GET`：`/` (空白頁)、`/static` (不執行 script 的空白頁)、`/probe` 與 `/lib/` 下的固定檔案，其他一律 404。uran 自己的網域另有 `/probe` 供偵測使用，回空的 204，是唯一接受跨站請求的路徑。

### op

`chats.artifacts`、`chats.artifact`、`chats.browser_go`、`chats.browser_elements`。

### 稽核

| 事件 | 內容 |
|---|---|
| `chat`，`action: artifact`，`via: agent` | 對話 id、Artifact 的 id、版本、檔名、大小、SHA-256，寫不進去就不收 |
| `chat`，`action: site`，`via: agent` | `show_site`：對話 id、port |

## 限制

風險見[已知風險](../security.md#已知風險)。

- 偵測與四層隔離只在 Chromium 159 實測。目前沒有查到 Firefox 與 Safari 支援 `Connection-Allowlist`，它們顯示靜態內容。
