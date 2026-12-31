# Claude 設定的層級

其他設定見 [configuration.md](configuration.md)。

| 層級 | 主機上 | 容器內 | 誰修改 | agent |
|---|---|---|---|---|
| managed：全域、安全 | 內嵌在 `build/` | `/etc/claude-code/` | uran | 唯讀 |
| Agent 的 Tool 權限 | `~/.uran/agents/<agent>/settings.json` | `/etc/uran/agents/<agent>/` | 使用者，在 WebUI 的 Agent 頁 | 唯讀 |
| 全域：所有 Environment 共用 | `~/.uran/claude/` | CLAUDE.md：`/etc/uran/claude/CLAUDE.md` | 使用者，在 WebUI「設定 → Claude」或 `--edit-claude` | 唯讀 |
| | | settings.json：合併進 Environment 的 | | |
| | | `rules/`、`skills/`、`hooks/` 等：`~/.claude/` 底下 | | |
| | | `plugins/`：`/etc/uran/plugins` | | |
| Environment | `~/.uran/environments/<名稱>/` | `~/.claude/CLAUDE.md`、`settings.json` | 使用者，在 WebUI 的 Environment 頁或 `uran env claude` | 唯讀 |
| | | | 開啟[讓 Agent 修改](#讓-agent-修改-environment-的-claude-設定)時：agent | 可寫複本 |
| 專案：單一 agent | workspace 的 `<agent>/` | `/workspace/<agent>/CLAUDE.md`、`CLAUDE.local.md`、`.claude/` | 使用者與 agent | 可寫 |
| agent 狀態 | `~/.uran/agent/` | `~/.claude/` 的其他內容、`~/.claude.json` | agent | 可寫，所有 session 共用 |

- session 以 `claude --settings` 帶入 `~/.uran/agents/<名稱>/session.json`：Agent 的 Tool 權限，加上 managed 設定的 deny、ask、hooks、statusLine。
- 同一個資料夾的 `lessons.md` 是你核准的[檢討](improve.md#核准之後)，由 managed 的 `SessionStart` hook 在 session 開始、清除或壓縮之後載入。
- [MCP Server](mcp-servers.md) 由 managed 的 `managed-mcp.json` 提供，每個 Environment 一份；session.json 的 `deniedMcpServers` 列出這個 Agent 沒有勾選的。
- 組織的 server-managed settings 使 Claude Code 略過 uran 的 managed 設定檔時，這些規則與 hook 仍由 `--settings` 生效。env (OTel) 與 autoMode 除外，見 [security.md](security.md#已知風險)。
- `~/.uran/agent/claude/` 下的 `settings.json`、`CLAUDE.md` 等是掛載點，不是設定，不要編輯。

<!-- -->

- **加入項目**：[`uran claude add`](cli/claude.md#uran-claude)：skill、rule、command、agent、output style、hook、plugin
- **在主機上編輯**：`uran config edit claude` 編輯 CLAUDE.md，`claude-settings` 編輯 settings.json
    - 用 `$VISUAL`、`$EDITOR`，都沒設定時用 `vi`
    - 檢查通過才取代原檔
    - 有錯時原檔不變，編輯內容留在 `<檔名>.rejected`
    - 其他項目直接編輯 `~/.uran/claude/` 下的檔案
- **在編輯容器內修改**：[`uran agent --edit-claude`](#uran-agent---edit-claude)
- **生效**：對話的下一個回合與新的 session，不重建 agent 容器
    - 執行中的 session 不中斷，看到的仍是原有的項目加上這次的變更；plugin 只在 session 啟動時載入
    - 遠端控制的 server 在閒下來時重新啟動，載入新的 plugin
    - 例外：`uran config edit` 會換掉單檔掛載的檔案，下次 `uran start` 重建容器
- **寫入**：`uran claude add`、更新、移除與 `--edit-claude` 只換掉有改變的項目
    - `~/.uran/claude/` 與各種類的目錄留在原處：它們掛在容器裡，換掉目錄會讓容器看到空的內容
    - 新的內容先完整寫到 `claude.new/` 並檢查，改名為 `claude.next/` 才開始換；中斷時下次使用接著換完
- **載入順序**：CLAUDE.md 全部載入：managed → 全域 → Environment → Agent 的 → repo 內的
    - settings.json：managed > Agent 的 Tool 權限 > 全域與 Environment 合併的
    - 權限不分層級：deny > ask > allow
- **合併全域與 Environment**：物件逐鍵合併，Environment 覆蓋全域
    - `permissions.allow`、`ask`、`deny`、`additionalDirectories` 取聯集
    - 其他值與陣列以 Environment 的為準
    - 任一份不是 JSON object 或是 symlink 時拒絕，fail closed
- **預設**：第一次使用時由內建預設值建立，之後不覆蓋
- **檢查**：目錄與檔案不可是 symlink 或硬連結
    - 擁有者為目前使用者，group、other 不可寫
    - UTF-8，每檔最多 256 KiB
    - `skills/`、`plugins/` 的檔案最多 8 MiB，可以是圖片、PDF 等二進位檔；`.md`、`.json` 與 `#!` 開頭的檔案仍要是 UTF-8、不含 NUL
    - `settings.json`、`CLAUDE.md` 以外合計最多 4096 個檔案，全部合計最多 64 MiB
    - 目錄最多 16 層，`rules/`、`plugins/` 等本身算第 1 層
    - `settings.json` 要是 JSON object
    - 不符合時拒絕啟動，不改用預設值
- **優先**：managed 設定一律優先，deny 規則、hook、telemetry 改不掉
    - 使用者設定可以加 hook、權限規則
    - hook 腳本放在 `hooks/`，agent 改不到
- **狀態列**：由 managed 設定提供 ([訂閱配額](tasks.md#訂閱配額))
    - 使用者設定有 `statusLine` 時由它輸出
    - 沒有時由 `hooks/statusline.sh` 輸出，在 WebUI「設定 → Claude → Status line」編輯
    - `statusline.sh` 是 symlink 時不執行
- **掛載檢查**：建立容器前，掛載點被換成 symlink 或型別不符時換回並警告
    - 建立後與每次開 session 前，驗證掛載與 managed 設定和主機相同
    - 建立後不符時移除容器並失敗
    - 執行中不符且仍有 session 時，`uran start`、`uran agent` 拒絕，結束 session 後再 `uran start`
- **Agent 的 Tool 權限**：只能有 `permissions.allow`、`ask`、`deny`，其他欄位拒絕
    - 每個清單最多 200 條，每條 1..=512 bytes，無控制字元
    - 新 Agent 的 `allow`：`mcp__uran`、`Bash`、`Read`、`Edit`、`Write`、`NotebookEdit`、`Glob`、`Grep`、`Skill`、`Agent`、`LSP`
    - `ask`、`deny` 為空，`WebFetch` 不預設允許
    - 任務回合遇到 `ask`：受信任的在 WebUI 詢問，10 分鐘沒回答視為拒絕；不受信任的一律拒絕
- **Environment 的 CLAUDE.md**：最多 64 KiB，第一次使用時建立空檔
- **symlink**：兩者是 symlink 或非一般檔案時拒絕讀寫

## 內建的 `uran` Skill

每個 agent 容器都有名為 `uran` 的 Skill：回答 uran 的用法、協助調整設定、排除故障、起草回報、降低用量。一般的程式工作不會載入，平常只有名稱與一行說明佔 context。

| 內容 | 位置 (`/etc/claude-code/.claude/skills/uran/`) |
|---|---|
| 判斷情況、共同的界線 | `SKILL.md` |
| 各情況的步驟 | `references/`：`settings.md`、`guide.md`、`troubleshoot.md`、`report.md`、`improve.md` |
| 與執行中的 uran 同版本的使用文件 | `docs/` |

- **唯讀**：內嵌在 binary，屬於 managed 層，優先於 `~/.claude/skills/` 的同名 Skill；agent 改不了
- **不附的文件**：安全設計、架構、開發、roadmap 與 WebUI 的 API；誘餌檔的位置也從附上的文件拿掉
- **現況與改設定**：Skill 使用 MCP 的 [`uran_info`、`propose_setting`](mcp-tools.md#查詢與提出設定)，放寬一律由你核准
- **更新**：隨 binary 升級，下次 `uran start` 重建 agent 容器
- **關閉**：Agent 頁的「uran 使用說明」([`uran_skill`](configuration.md#agents名稱))，其他 Skill 不受影響
- 編輯容器 (`uran agent --edit-claude`) 不掛載

## 讓 Agent 修改 Environment 的 Claude 設定

開啟後，這個 Environment 的 agent 可以修改容器內的 `~/.claude/CLAUDE.md`、`settings.json`。在 WebUI 的 Environment 頁或 `uran env claude <名稱> edit --minutes N --yes` 開啟。開啟是放寬，稽核記 `loosening`。

```mermaid
stateDiagram-v2
  [*] --> pending_on: 開啟 1–480 分鐘
  pending_on --> on: 沒有 session，daemon 每 30 秒檢查
  on --> pending_off: 到期或關閉
  pending_off --> review: 沒有 session
  review --> [*]: 套用或捨棄
  pending_on --> [*]: 關閉
```

- `on`、`pending_off`：重建容器，兩個檔案改掛可寫的複本
    - 複本開始時為 Environment 的 CLAUDE.md 與合併後的 settings.json
    - managed 設定拿掉禁止編輯 `~/.claude/CLAUDE.md` 的規則
    - 修改立即生效，但停用 bypassPermissions，不能略過 ask 規則
- `review`：重建回唯讀
    - 通知你檢視：列在待辦直到套用或捨棄，開啟「核准通知」時另發[瀏覽器通知](web/components.md#顯示與操作)
    - 讀回複本：不跟隨 symlink、有大小上限、要是 JSON object
    - 讀不到時保留原本的內容並列出原因
    - 算出 Environment 層的新內容成為提案，與開始時的全域設定相同的部分不寫入
    - 修改期間改了全域設定時，以新的全域設定為準，不會被提案蓋回
    - 刪除全域的鍵或清單項目無法表達，列為「無法套用的變更」
- **失敗**：設定檔格式錯誤等原因無法開始或讀回時，留在原本的階段，每 30 秒重試，不影響其他 Environment
    - 重建回唯讀失敗時移除容器，下次使用時重新建立
    - 狀態檔讀不到 (損壞或由較新版本寫入) 時不覆寫：開啟、關閉、檢視、刪除與改名都拒絕，容器維持唯讀
- **刪除、改名**：只要還在上述任一階段就拒絕，先關閉或檢視
- **套用、捨棄**：套用才寫回 Environment 的正本
    - 檢視期間不能直接編輯 Environment 的 Claude 設定

## `uran agent --edit-claude`

- **容器**：`uran-agent-edit`，與 agent 相同的 image、網路、身分、限制、agent home 與狀態
    - 用完就移除，同時只能有一個
    - 期間算一個 session：不重建 agent 容器，`uran stop`、`uran down` 拒絕
- **可寫**：全域設定的複本，不是正本
- **workspace**：空的專用目錄，看不到 agent 的 repo
- **managed 設定**：以 agent 的為基礎，移除保護使用者設定的規則
    - 沒有 MCP server
    - `Edit`、`Write`、`NotebookEdit`、`Bash` 前都先詢問
    - 預設模式固定為 `default`，停用 bypass 模式
    - `--no-ask` 不加上面兩項
- **結束後**：複本經同樣的檢查
    - 列出新增、刪除、修改的檔案與 diff，清除控制字元，輸入 `y` 套用
    - 改到會執行程式或放寬權限的部分另外列出，要輸入 `yes`
    - 例：`hooks/`，或 `settings.json` 的 `hooks`、`permissions`、`autoMode`、`statusLine`、`env`、`apiKeyHelper`、`gcpAuthRefresh`
    - 會執行程式的檔案同 `uran claude add` 的判定：plugin 的 `hooks/`、`.mcp.json`、`.lsp.json`、`monitors/`、`bin/` 與 `plugin.json` 的對應欄位，skill、subagent、command frontmatter 的 `hooks`、`mcpServers`，skill、command 內文的 `` !`指令` `` (叫用時先執行)
    - 新舊任一方有 hook、MCP server 宣告的資料夾內，任何檔案的變更也要輸入 `yes` (宣告執行的腳本)：plugin、skill 為 `<種類>/<名稱>/`，`commands/`、`agents/`、`rules/`、`output-styles/` 為整個目錄，不分大小寫
    - `settings.json`、`hooks/` 與上面的內容引用的路徑也要輸入 `yes`：`~/.claude/…`、`${CLAUDE_PLUGIN_ROOT}/…`、`/etc/uran/plugins/…`，含 `..` 與引號變形；`..` 超出掛載點或含變數、萬用字元時取較寬的範圍
    - `.md` 以外的檔案一律要輸入 `yes` (可能被執行)
    - 編輯期間正本被改過時不套用
    - 沒有套用成功時保留修改後的複本並印出位置，下次編輯時才移除
    - 套用時換掉 `~/.uran/claude/` 中有改變的項目，並寫入主機稽核
- **限制**：需要終端機
    - 以 `/login` 登入的憑證共用，編輯容器可直接使用
