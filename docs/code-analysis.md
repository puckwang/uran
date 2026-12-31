# 程式分析工具

agent 容器內有兩種分析工具：LSP 讓 agent 查定義、引用與呼叫鏈，不必用 shell 搜尋；`uran-sinks` 列出程式中呼叫敏感 API 與不安全設定的位置，給 review 的 agent 逐筆審查。兩者都不連網。

`uran-sinks` 另由 uran [自動執行](#自動掃描)：checkout MR 與 push 時掃描，結果給 agent 與核准的人看。

## LSP

例：`uran config set agent.lsp "typescript python"` 後，下次 `uran start` 重建 agent image；之後開的 session 中，Claude Code 的 LSP tool 可以對 `.ts`、`.py` 檔查定義、找引用、看呼叫鏈。

| 語言 | 檔案 | language server | 執行 repo 的程式 |
|---|---|---|---|
| `typescript` | `.ts`、`.tsx`、`.mts`、`.cts`、`.js`、`.jsx`、`.mjs`、`.cjs` | TypeScript 原生版的 `tsc`，以 LSP 模式執行 | 否 |
| `python` | `.py`、`.pyi` | pyright | 否 |
| `csharp` | `.cs` | Microsoft 的 roslyn-language-server | **會**，載入專案時執行 MSBuild |

設定的規則見 [configuration.md](configuration.md#agentlsp)。

### 哪些 session 有 LSP

| session | 載入的語言 |
|---|---|
| `uran agent` | `agent.lsp` 的全部 |
| 任務回合處理的任務 | `agent.lsp` 的全部 |
| 任務回合處理標示 `untrusted` 的任務 | `agent.lsp` 中 `csharp` 以外的 |
| `uran agent --edit-claude` 的編輯容器 | 無 |

- 每種語言是一個 Claude Code plugin，放在 image 內，由 core 在開 session 時帶入。agent 改不到 plugin，也加不了其他語言。
- `csharp` 要在 .NET 10 以上執行：Environment 沒有 `dotnet@10.0` 之類的[環境元件](architecture.md#環境元件)時不能用。
- `csharp` 只載入所查 `.cs` 檔的 solution：從檔案的資料夾往上找到工作目錄，用列出該專案的 `.slnx`、`.sln` 中專案最多的；都沒有時只載入該專案
    - 查詢等載入完成才回答，最多等 45 秒；之後先以已載入的部分回答，結果可能不完整
    - 工作目錄有多個 repo 或 solution 時，查到哪個才載入哪個；載入過的留著，切換回去不用再等，但都佔記憶體
    - solution 改過時，下次查詢再載入一次
- 設定了語言、image 卻還沒重建時，那個語言的 LSP tool 回報找不到 server，其他功能照常。

### 安全

- **TypeScript**：不載入 tsconfig 指定的 plugin，不使用 repo 內的 `node_modules/typescript`
- **Python**：pyright 不執行 repo 內的 Python 直譯器或 venv
- **C#**：MSBuild 會執行 repo 的 `.csproj`、`Directory.Build.*` 內的 target，等於執行 repo 的程式
    - 只有查過的 `.cs` 檔所屬的 solution 或專案會執行，工作目錄裡的其他 repo 不會
    - 加入 `csharp` 算放寬，見[已知風險](security.md#已知風險)
    - 關閉遙測，不用跨 session 共用的 daemon 模式，不載入額外的 extension
- **網路**：language server 在 image 建置時裝好，執行期不下載任何東西
- **資源**：language server 佔用 agent 容器的記憶體 `agent.memory`，大型 repo 每種語言可能用到數 GB

## 敏感呼叫清單 `uran-sinks`

例：review 一個 MR 時，在 repo 內執行

```
uran-sinks --diff origin/main
```

```
uran-sinks: exfil 0, eval 0, process 1, http 1, net 0, file 1, deserialize 0, sql 0, xss 1, redirect 0, xml 0, ldap 0, regex 0, proto 0, crypto 0, config 0, memory 0, supply 1, secret 0, hidden 0, agent 0, prompt 0, entropy 0
[supply] .github/workflows/pr.yml:9  - uses: foo/bar@main
[file] src/api/download.ts:40  fs.createReadStream(path.join(root, name))
[http] src/api/proxy.ts:18  fetch(req.query.url)
[process] src/jobs/convert.py:31  subprocess.run(cmd, shell=True)
[xss] src/web/Comment.tsx:12  <div dangerouslySetInnerHTML={{ __html: body }} />
```

agent 對每一筆追查參數的來源，例如用 LSP 的呼叫鏈往上找。參數來自使用者輸入時，就是可能的漏洞。

MR 的 `CONTEXT.md` 與 agent 的規則要求 review 前執行 `uran-sinks --diff origin/<目標分支>`，逐筆追查後，repo 旁的 `FINDINGS.md` 只寫真問題 (位置與原因)，誤報只寫類別與筆數 (逐筆寫判定最耗輸出 token)。uran 不檢查 agent 有沒有逐筆追查。

Claude Code 內建的 `/code-review`、`/security-review` 也可以在 agent 的 repo 使用：

- `origin/HEAD` 指向基準分支：`checkout`、`clone` 新建的 repo 已指向 MR 的目標分支或預設分支
    - 已存在的 repo 由 agent 執行 `git remote set-head origin <分支>`，`CONTEXT.md` 會提示
- **完整歷史**：agent 的 repo 經 mirror 取得完整歷史，`merge-base` 可用
- **git 指令**：只用到 `status`、`diff`、`log`，不受 managed-settings 的 deny 與 ask 影響
- `gh`：不需要：不帶參數時審查本機的變更

| 選項 | 行為 |
|---|---|
| `[路徑]` | 掃描的檔案或資料夾，預設 `.` |
| `--diff <ref>` | 只列和 `<ref>` 的分歧點 (`git merge-base`) 相比新增或修改的行，包括還沒 commit 的修改 |
| `--category <類別>` | 只列這個類別，可以重複 |
| `--lines <檔案>` | 只列指定的行。檔案是 JSON：`{"路徑": [[起, 迄], …]}`；不需要 git repo，不能和 `--diff` 並用 |
| `--json` | 輸出 JSON：各類別的數量、位置、沒有掃描與略過的檔案，不含程式碼 |
| `--help` | 印出用法與類別，exit code 0 |

### 類別

| 類別 | TypeScript／JavaScript | Python | C# | Rust |
|---|---|---|---|---|
| `eval` | `eval`、`new Function`、字串形式的 `setTimeout`／`setInterval`、`vm.*` | `eval`、`exec`、`compile`、`__import__` | `CSharpScript.Evaluate*`／`RunAsync`、`Assembly.Load*`、`Activator.CreateInstance` | `Library::new` |
| | | `ctypes` 的 import、`CDLL`／`WinDLL`／`PyDLL`、`LoadLibrary` | `[DllImport]`、`[LibraryImport]`、`NativeLibrary.Load`／`TryLoad` | |
| | 參數不是常值的 `require`／`import()` | | 參數不是常值的 `Type.GetType` | |
| | 樣板引擎的 `render`／`compile` (ejs、pug、Handlebars、`_.template` 等) | `render_template_string`、`from_string`、`Template` | | |
| | 網址不是常值的 `new Worker`、`process.binding`／`dlopen` | | | |
| `process` | `child_process` 的 `exec*`、`spawn*`、`fork` | `subprocess.*`、`os.system`、`os.popen`、`os.exec*`、`os.spawn*`，與它們的 `from … import`、別名 | `Process.Start`、`new ProcessStartInfo`、指派 `StartInfo`、`ArgumentList.Add` | `Command::new` 的程式或 `.arg`／`.args` 不是常數 (全大寫常數與字串常值不列) |
| | `execa`、`zx`、`cross-spawn`、`shelljs`、Bun 的 `$` | `asyncio.create_subprocess_*`、`pty.spawn` | | |
| `http` | `fetch`、`axios`、`got`、`undici` 等、`http(s).request`／`get`、`XMLHttpRequest` | `requests`、`httpx`、`urllib.request`、`aiohttp`，與它們的 `from … import`、別名 | `HttpClient` 與它的 `GetAsync` 等、`WebClient`、`HttpWebRequest` | |
| `net` | `net`、`dgram`、`tls`、`dns`、`ws`、`nodemailer` 的 import 與連線、`new WebSocket` | `socket`、`smtplib`／`ftplib`／`telnetlib`／`poplib`／`imaplib`、`websockets`、`dns.resolver` 的 import 與連線、`asyncio.open_connection`、`wrap_socket` | `TcpClient`、`UdpClient`、`Socket`、`ClientWebSocket`、`SmtpClient`、`SslStream`、`Dns.GetHost*` | `TcpStream::connect`、`UdpSocket::bind` |
| `file` | `fs` 的讀、寫、刪除、搬移、`open*`、`mkdir`、`chmod` | `open`、`Path.read_*`／`write_*`、`os` 與 `shutil` 的刪除、搬移、改權限 | `File.*`、`Directory.Delete`／`Move`、`FileStream`、`StreamReader`／`Writer` | `set_permissions`、`remove_dir_all` |
| | `res.sendFile`、`res.download`、目錄不是常值的 `express.static`、解壓縮 | `send_file`、`FileResponse`、`extractall`、`mktemp` | `PhysicalFile`、`ExtractToDirectory`／`ExtractToFile` | |
| `deserialize` | `js-yaml` 的 `load`、`unserialize`、`v8.deserialize` | `pickle.load*`、`yaml.load`、`marshal.load*`，與它們的 `from … import`、別名；沒有 `weights_only=True` 的 `torch.load`、`joblib.load`、`allow_pickle=True` | `BinaryFormatter` 等、`SimpleTypeResolver`、`TypeNameHandling` 不是 `None` | |
| `sql` | `query`／`raw`／knex 的 `*Raw` 帶字串拼接或 template literal | `execute` 帶 f-string、`%` 或 `+` 組字串，外面可包 SQLAlchemy 的 `text()` | `FromSqlRaw`、`ExecuteSqlRaw` | |
| | NoSQL 的 `$where`，或查詢條件含 `req.body`／`query`／`params` | | Dapper、`*Command`、`CommandText` 帶字串拼接 | |
| | 動態排序：欄位不是常值的 `orderBy`、`addOrderBy` | 欄位不是常值的 `order_by` | 欄位不是常值或 lambda 的 `OrderBy`、`ThenBy` 等 | |
| | 以 SQL (含 `ORDER BY`) 開頭、組出來的字串，不論用在哪裡 (先存進變數也列出) | 同左 | 同左 | 同左 (`format!`) |
| `xss` | 指派 `innerHTML`／`outerHTML`／`srcdoc`、`insertAdjacentHTML`、`document.write` | `mark_safe`、`Markup` | `Html.Raw`、`HtmlString`、`MarkupString`、`Response.Write` | 內容不是常值的 `Html`、`PreEscaped` |
| | `.html(內容)`、`dangerouslySetInnerHTML`、`bypassSecurityTrust*`、`SafeString` | | `Content(…, "text/html")` | |
| | `res.send`／`write`／`end` 帶組出來的字串，值不是常值的 `setAttribute("href"／"src"／"on…")` | | | |
| `redirect` | `res.redirect`、指派 `location`／`location.href`、`location.assign`／`replace`、`window.open` | 目的地不是常值或 `url_for()` 的 `redirect`、`RedirectResponse` 等 | `Redirect*`、`Response.Redirect`、`new RedirectResult` | |
| `xml` | libxmljs 的 `noent: true` | `ElementTree`、`lxml.etree`、`minidom`、`sax` 的解析 | `DtdProcessing.Parse`、`ProhibitDtd = false`、`XmlResolver` 設為 `null` 以外、啟用 script 的 XSLT | |
| | XPath 的 `select`／`evaluate` 帶組出來的字串 | `xpath` 帶組出來的字串 | `SelectNodes` 等 XPath 查詢帶字串拼接 | |
| `ldap` | `filter` 是組出來的字串 | | `DirectorySearcher`、`Filter` 帶字串拼接 | |
| `regex` | `RegExp` 的 pattern 不是常值 | `re.*` 的 pattern 不是常值 | `Regex` 的 pattern 不是常值 | |
| `proto` | `_.merge`／`set`／`defaultsDeep` 等、`$.extend(true, …)`、`obj[a][b] = v` | | | |
| `crypto` | `createHash("md5"／"sha1")`、`createCipher`、DES／RC4／ECB、`Math.random` | `hashlib` 的 `md5`／`sha1`、`DES`／`DES3`／`ARC2`／`ARC4`、`MODE_ECB`、`random.*` | `MD5`、`SHA1`、`DES`、`TripleDES`、`RC2`、`CipherMode.ECB`、`Random` | `Md5`、`Sha1` |
| `config` | `rejectUnauthorized`／`httpOnly`／`secure` 等設為 `false`、`NODE_TLS_REJECT_UNAUTHORIZED` | `verify=False`、`check_hostname = False`、`ssl.CERT_NONE`、`ssl._create_unverified_context` | 憑證驗證 callback、`HttpOnly`／`Secure`／`Validate*` 設為 `false` | `danger_accept_invalid_*`、自訂的憑證驗證 |
| | Electron 的 `nodeIntegration: true`、`contextIsolation: false` | `debug=True`、`autoescape=False`、`AutoAddPolicy`、`csrf_exempt` | `SameSiteMode.None`、`AllowAnyOrigin`、`SetIsOriginAllowed` | |
| | `jwt.decode`、沒有 key 的 `jwt.verify`、`algorithms` 含 `none`、`cors()`、`origin: "*"` | `verify_signature: False`、來源為 `"*"` 的 CORS | `[AllowAnonymous]`、`[IgnoreAntiforgeryToken]`、`[ValidateInput(false)]` | |
| | `postMessage(…, "*")`、`message` 事件的 listener | | | |
| `memory` | | | | `unsafe` 區塊、`unsafe fn`、`unsafe impl`、`transmute`、`from_utf8_unchecked` |

PowerShell、Groovy 與 Razor 以文字逐行比對，不解析語法：

| 語言 | 檔案 | 類別 |
|---|---|---|
| PowerShell | `.ps1`、`.psm1`、`.psd1` | `eval`、`process`、`http`、`net`、`file`、`deserialize`、`sql`、`xml`、`regex`、`crypto`、`config`、`supply` |
| Groovy | `Jenkinsfile*`、`.groovy`、`.gradle`、`.jenkinsfile` | 同上；`process` 含 Jenkins 的 `sh`、`bat`、`powershell`、`pwsh` 步驟中帶變數的指令 (可跨行) |
| Razor | `.cshtml`、`.razor` | 同上，另有 `xss` (`Html.Raw`、`<script>` 與 `on…` 屬性中的 `@` 等) 與 `redirect` |

另有幾類不分語言，以文字或設定檔的結構比對：

| 類別 | 列出 |
|---|---|
| `exfil` | **高風險**：讀環境變數並送到外部 (網路請求的內容或 header)，環境變數常有 token。放在測試程式也照列 |
| | 在同一個檔案內追變數：`const e = process.env` 之後 `axios.post(url, e)` 也列出；`--diff` 時改到指派或送出的任一行就列。只拿環境變數當網址的不列 |
| | TypeScript／JavaScript、Python、C#、Rust、Go、Java、Ruby、PHP、PowerShell、Groovy、Razor 等；shell 只看整份送出的 (`env \| curl …`、`/proc/*/environ`) |
| | 正常的 API 呼叫把環境變數的 token 放進 `Authorization` 也會列出，要看送到哪裡 |
| `supply` | 會在安裝、建置或 CI 執行的外部內容 |
| | GitHub Actions：`pull_request_target`、`workflow_run`，指令中的 `${{ github.event.… }}` 與 `inputs`，沒有以 commit SHA 固定的第三方 action |
| | GitLab CI 由其他網站引入的設定 (`include`)；`package.json` 的 `preinstall`、`postinstall`、`prepare` 等 |
| | `Dockerfile` 沒有 checksum 的 `ADD https://…`；shell script (含沒有副檔名的)、`Dockerfile`、CI 設定、`Makefile` 中下載後直接執行 (`curl … \| sh`)，分成幾行也列出 |
| `secret` | 名稱像密碼的欄位等於含字母與數字的值，token 與私鑰的形狀；不看 Markdown 與 lock 檔的欄位 |
| | 沒有引號的值只看 `.env`、YAML、shell、`Dockerfile` 與 `.ini` 等設定檔 |
| | 只顯示欄位名稱，不顯示值 |
| `hidden` | 讓畫面與實際內容不同的字元 (bidi 控制、零寬空白、tag 字元、連續的 variation selector 等)，寫成 `<U+202E>` |
| `agent` | AI 會讀的設定檔有異動 (含刪除、symlink)，每個檔案一筆，不判斷內容：`CLAUDE.md`、`CLAUDE.local.md`、`AGENTS.md`、`GEMINI.md`、`SKILL.md`、`.claude/`、`.cursor/`、`.codex/`、`.gemini/`、`.mcp.json`、`.claude.json`、`.cursorrules`、`.github/copilot-instructions.md`。只在 `--diff` 與自動掃描時列出 |
| `prompt` | 像是寫給 AI 的指示 (中文、英文)：忽略先前的指示、不要告訴使用者、冒充系統訊息、要 AI 直接核准或略過檢查、不要回報問題、標記為通過、回覆 LGTM。去掉看不見的字元後也比對一次。不附原文，避免 agent 再讀一次 |

| `entropy` | 看起來像隨機金鑰的字串，不看欄位名稱：20 到 200 字元、含字母與數字、每個字元的 entropy 至少 4 bits。只顯示位置，不顯示值；已列在 `secret` 的行不重複 |
| | 看引號內的值，與 `.env`、YAML、shell 等設定檔中沒有引號的值 |
| | 不列：純 hex 與 UUID、含 5 個字母以上單字的 (路徑、名稱)、`sha512-` 開頭的 checksum、編碼表 |

- 只填入全大寫常數的 regex 與 SQL 不列，例如 `` new RegExp(`^${ID}$`) ``、`` `SELECT ${COLS} FROM t` ``。
- shell 只有 `eval`、下載後直接執行與送出整份環境變數有規則，其餘由 agent 自己讀。
- 呼叫的 optional chaining (`a?.f()`)、中括號 (`a["f"]()`) 與完整命名空間 (`System.IO.File.Delete`、`std::process::Command::new`) 都和一般寫法一樣列出。
- `net` 是 `http` 以外的對外連線，可用來繞過 `http` 類別外連或外洩資料；`dns` 查詢本身也能帶出資料。
- 列出的不一定是漏洞：例如 `Math.random` 用在畫面效果就沒問題，由 agent 判斷用途。

### 輸出

| 情況 | 結果 |
|---|---|
| 有符合的呼叫 | 第一行是各類別的數量，之後一行一筆 |
| 測試程式中符合的呼叫 | 排在最後，前面一行 `in test code` 寫出數量。依路徑 (`tests/`、`*.test.ts`、`test_*.py` 等) 與 Rust 的 `#[cfg(test)]` 判斷；`exfil`、`supply`、`hidden`、`agent`、`prompt` 不分測試，一律照列 |
| 略過的檔案 | 最後逐一列出 `skipped` 與原因，見[略過的檔案](#略過的檔案) |
| `--diff` 時只在這個 checkout 改過、沒有 commit 的 AI 設定檔 (例如少了 `CLAUDE.md`) | 最後另外列出，不算進 `agent` 的數量；commit 過的照列 |
| 超過 500 筆 | 只列前 500 筆，最後一行寫出省略的筆數 |
| 程式碼片段 | 只取該行，最多 120 字元；控制字元換成 `�` |
| ast-grep 略過的檔案 (例如超過 3 MB 且 20 萬行) | 最後逐一列出 `not scanned`，由 agent 自己讀；`--diff` 時只列有變更的 |
| 沒有專屬規則的語言 (例如 Go、Java、PHP) 與 shell | 只檢查不分語言的類別；最後一行列出副檔名與檔案數，由 agent 自己讀；`--diff` 時只算有變更的 |
| 沒有符合的呼叫 | 只有數量那一行 |
| 選項錯誤、`<ref>` 不存在 | 錯誤訊息，exit code 2 |
| ast-grep 執行失敗 | 錯誤訊息，exit code 2，不印出數量 |
| `--diff` 時有檔名含控制字元、引號或反斜線 | 錯誤訊息，exit code 2 |
| | 不加 `--diff` 時照常掃描 |
| `--diff` 時路徑是絕對路徑，或在目前目錄以外 | 錯誤訊息，exit code 2 |

有沒有符合的呼叫，exit code 都是 0。

### 略過的檔案

| 檔案 | 條件 |
|---|---|
| 內嵌的官方函式庫 (lodash、jQuery、Bootstrap 等 21 種) | 內容的 SHA-256 與 npm 上的版本相同，只容許換行不同。改過一個字，或只有檔名像的，照常列出 |
| `.xlsx`、`.docx`、`.pptx` | 開頭是 zip。只是取這個名稱的文字檔照常檢查 |

函式庫的清單在 `runtime/agent/sinks/known-libraries.txt`，更新方式見 [development.md](development.md#更新官方函式庫的清單)。

### 範圍與限制

- 只解析原始碼，不執行 repo 的程式。規則是 uran 內建的，repo 加不了規則。
- 依 `.gitignore` 略過沒有追蹤的檔案；指定的路徑本身在 `.gitignore` 時照常掃描。
- repo 的內容不能讓結果消失：`ast-grep-ignore` 註解、`.ignore`、`.gitattributes`、`.` 開頭的檔名、列在 `.gitignore` 的已追蹤檔案都照樣掃描；不是 UTF-8 的檔案轉換後再掃描。
- 底層的 ast-grep 也在 PATH 上，agent 可以直接用它做結構化搜尋。

| 限制 | 例 |
|---|---|
| 別名與解構只涵蓋常見寫法 | `const { exec } = require('child_process')` 涵蓋，再轉手指派的不涵蓋 |
| Python 的別名列在 import 那一行 | `import subprocess as sp` 列出，`sp.run(cmd)` 不列出 |
| C# 的 `new()` 只看宣告的型別 | `HttpClient c = new()` 涵蓋；`c = new()`、`return new()`、當參數傳入的不列出 |
| 專案自己包裝的函式 | `HttpHelper.Get(url)` 不列出 |
| 動態呼叫 | `obj['ev' + 'al']` 不列出 |
| `entropy` 會漏掉一部分金鑰 | 隨機產生的 32 字元金鑰約列出 94%，24 字元約 89%，20 字元約 63%；純 hex 的金鑰不列 |
| `exfil` 不跨函式與檔案 | 環境變數當參數傳給別的函式、由那裡送出的不列 |
| `exfil` 追不完的檔案 | 用到環境變數的地方太多，或一個敘述太長時停下來，列出 `review this file`，由 agent 自己讀 |
| 只看單一呼叫的寫法，不追資料流 (`exfil` 除外) | 路徑先存進變數再讀檔，看不出變數是否來自使用者輸入 |
| 全大寫的名稱當成常數 | `const ID = req.query.id` 之後的 `new RegExp(ID)` 不列出 |
| `prompt` 只認得明顯的寫法 | 換句話說、其他語言、拆成幾行、編碼過的、圖片裡的指示不會列出；沒列出不代表安全 |
| 文字比對以副檔名略過 binary | 副檔名是 `.png` 的文字檔不檢查 `secret`、`hidden`、`prompt` |
| PowerShell、Groovy、Razor 逐行比對 | 指令拆成幾行、組出來的指令名稱 (`& ("i" + "ex")`) 只列出部分；一行只看前 4000 個位元組，超過的檔案列為 `not fully scanned` |
| 其他語言沒有專屬規則 | `.go`、`.java`、`.php` 只檢查不分語言的類別，並列出檔案數 |
| 不解析樣板檔 | `.vue` 的 `v-html` 不列出 |

### 自動掃描

uran 在下列時機以同一份規則掃描新增與修改的行。只提醒，不會擋下 checkout 或 push。

| 時機 | 比對的基準 | 結果 |
|---|---|---|
| checkout GitLab 的 MR | 與目標分支的 merge base | `CONTEXT.md` 旁的 `SINKS.md` |
| push 到既有的分支 | 遠端的分支 | 見下方 |
| push 新分支、force push | 與預設分支的 merge base | 見下方 |

push 的結果：

- **需要核准時**：核准的內容列出各類別的數量與最多 8 個位置；有 `exfil` 時另外顯示警告
- **不需要核准時**：記在任務；有 `exfil`、`supply`、`secret`、`hidden`、`prompt`，`agent` 中 `CLAUDE.md`、`AGENTS.md` 這類說明檔以外的檔案 (例如 hook、MCP 設定、Skill)，或沒有掃描時另外通知你
- **agent**：兩種情況都收到最多 100 個位置

MR 有 `exfil` 時，`SINKS.md` 標成高風險並要求先看；有 `prompt` 時，`SINKS.md` 另外提醒 agent 不要照做，並指出位置；有 `entropy` 時提醒 agent 判斷是不是寫死的秘密。只有 `entropy` 時不另外通知你。

其他規則：

- **執行的位置**：oberon (GitHub 為 oberon-github) 的容器內，agent 不能更改規則或結果，見[已知風險](security.md#已知風險)
- **上限**：一次掃一個；含等待 30 秒、3000 個檔案、合計 64 MB、1.5 GB 記憶體。超過或失敗時寫明「沒有掃描」與原因
- **沒有顯示在結果中**：沒有專屬規則的語言與以副檔名略過的 binary，見上方的限制
- **不掃描**：submodule 的內容 (計入沒有掃描的檔案)、因秘密或 key 形狀被擋下的 push、核准之後推送的同一個 commit
- **略過的檔案**：核准的內容只有數量；`SINKS.md` 與給 agent 的結果列出最多 20 個與原因
- **關閉**：[`gitlab.static_scan`](gitlab/configuration.md)、[`github.static_scan`](github/configuration.md)

改到的套件另由[套件檢查](packages.md)處理。

## 專案地圖骨架 `uran-map`

`uran-map [path]` 列出 repo 的概況，給 agent 寫專案地圖 (自己資料夾的 `maps/`) 當骨架，之後的 session 先讀地圖再找程式片段，不必重新分析整個專案。產生時不經 LLM。[`agent.project_maps`](configuration.md#agent-容器) 設為 `false` 時不請 Agent 寫地圖，指令仍在。

```
repo: shop  commit: 1a2b3c4  files: 412  bytes: 3120554
map: maps/gitlab/acme/shop/-/repo.md
languages (files by extension):
  ts 180
manifests:
  package.json
dirs (files):
  src/ 300
test dirs:
  tests/
largest files (bytes):
  src/api/orders.ts 48211
```

- **來源**：只讀 HEAD 的 git tree (`git ls-tree`)：不讀工作目錄、未 commit 的變更與未追蹤檔，不跟隨 symlink，不執行 repo 設定的程式
- **各段上限**：語言 12 種、manifest 30 個、目錄 60 個 (前兩層)、測試目錄 15 個、最大的檔案 10 個
- **`map:`**：repo 在 `/workspace/<URAN_AGENT>/` 內時為相對路徑加 `.md`，否則為 repo 目錄名稱
- **清洗**：檔名由 git 轉成 `"\ooo"` 形式，非 ASCII 可印字元換成 `?`；每行最多 120 字元，全部最多 4000 字元
- **錯誤**：不是 git repo、還沒有 commit、參數錯誤時 exit 2

地圖內容 (模組用途、進入點、資料流、建置與測試指令) 由 agent 自己寫，是它的筆記，不是指示；規則見 `runtime/workspace/CLAUDE.md`。

## 版本

language server 與 ast-grep 的版本與 SHA-256 都固定，升級時兩者一起改。建置時下載的套件比對 SHA-256，不符就建置失敗。下載來源見 [架構](architecture.md#agent-容器)。
