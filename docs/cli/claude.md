# Claude 設定的命令

`uran claude`。共通行為與命令一覽見 [CLI](README.md)。

## `uran claude`

把 skill、rule、command、agent、output style、hook、plugin 加入所有 agent 共用的 `~/.uran/claude/`。

```
uran claude add ~/my-skills/review                                         # 本機路徑
uran claude add https://github.com/anthropics/skills/tree/main/skills/pdf  # 網址 (分支解析成 commit SHA)
uran claude add github:anthropics/skills@<40 位 commit SHA>/skills/pdf     # 固定的 commit
uran claude add ~/agent-skills                                             # 放了多個 skill 的資料夾：一次全部加入
uran claude add github:<owner>/<repo>:v1.2.0/plugins/review-kit            # 分支或 tag
uran claude add github:<owner>/<repo>@<commit SHA>/rules/style.md --as rule
uran claude add gitlab:<group>/<project>:main/skills/review                # 範圍內的 GitLab 專案
uran claude add review-kit@acme                                            # 已登錄的 marketplace 的 plugin
uran claude update plugins/review-kit                                      # 分支、tag、marketplace 加入的：重新解析
uran claude list
uran claude remove plugins/review-kit
uran claude marketplace add https://github.com/<owner>/<repo> [--name acme]
uran claude marketplace browse acme                                        # plugin、版本與狀態
uran claude marketplace list
uran claude marketplace remove acme
```

- **種類**：有 `.claude-plugin/plugin.json` 的資料夾自動判斷為 plugin，有 `SKILL.md` 的為 skill
    - 其他以 `--as skill|rule|command|agent|output-style|hook|plugin` 指定，單一檔案必填
    - 只有 `.claude-plugin/marketplace.json` 的 marketplace 拒絕，提示改加其中一個 plugin 的資料夾，或以 `--as skill` 加入裡面的 skill
- **放了多個 skill 的資料夾**：來源本身沒有 `SKILL.md` 時，找出底下每個最上層的 skill，一次加入，最多 256 個
    - 名稱為各自的資料夾名稱，不能用 `--name`
    - 不在任何 skill 裡的檔案不加入，預覽列出數量
    - 兩個 skill 同名 (不分大小寫) 時錯誤並列出兩個位置，改指定其中一個上層資料夾
    - 一次寫入：任何一項不符合就全部不寫入
    - 來源分別記錄，之後各自更新、移除；上層資料夾名稱含英數與 `._-` 以外的字元時不記錄，預覽會提示，要重新加入才能更新
- **名稱**：`--name`，省略時為來源的最後一段
    - GitHub 沒有路徑時為 repo 名稱
    - 英數與 `._-`，1 到 64 字元，不以 `.`、`-` 開頭
- **來源：本機路徑**：agent workspace 內的來源拒絕
- **來源：網址**：`https://github.com/<owner>/<repo>[/tree|blob/<分支、tag 或 SHA>[/<路徑>]]`
    - 或 `gitlab.url` 的 host 上同樣格式的網址，含 `/-/tree`、`/-/blob`
    - 轉成下面的 `github:`、`gitlab:`
    - 只接受 `https`、沒有帳密
    - host 要完全相同：`github.com`、`www.github.com` 或 `gitlab.url` 的 host 與路徑前綴
    - 路徑每段只能有英數與 `._-`，不接受 `%` 編碼、`.`、`..`
- **來源：分支與 tag**：`github:<owner>/<repo>:<分支或 tag>[/<路徑>]`，`gitlab:` 相同
    - 空白或 `HEAD` 為預設分支
    - 預覽前先解析成 commit SHA，確認與記錄的是解析出的 SHA
    - 分支優先於 tag
- **來源：marketplace**：`<plugin>@<marketplace>`：依已登錄 marketplace 的 `marketplace.json` 轉成來源
    - 種類固定為 plugin，名稱預設為 plugin 名稱
    - 支援的 `source`：相對路徑、`github`、`url`、`git-subdir`，網址的規則同上
    - `npm` 等其他種類與不安全的路徑標為不支援
- **來源：`github:`**：`<owner>/<repo>@<commit SHA>[/<路徑>]`
    - `@` 後只接受完整的 40 位小寫 commit SHA，分支或 tag 用 `:<ref>`
    - SHA 只固定內容、不保證出處，加入前會提示
    - 要先 `uran start` 過
    - 以一次性容器 [github-fetch](../architecture.md#claude-設定的-github-來源-github-fetch) 取得
    - 不放 token，只經 egress-github-fetch 連 `github.com`
    - 有 symlink、submodule、不安全的路徑、大小寫衝突時整個拒絕
    - 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、32 層時也是
    - 稽核 `claude_github_fetch`
- **來源：`gitlab:`**：`<專案 id 或 group/project>@<commit SHA>[/<路徑>]`
    - `@` 與 `:<ref>` 的規則同 `github:`
    - 需要 `gitlab.enabled`、`gitlab.allow.clone` 與執行中的 core daemon
    - 專案要在範圍內：`gitlab.projects`、`groups`，扣除排除的專案與群組
    - oberon 以 bot token 用 git 讀取指定的 commit，只下載路徑底下的內容，agent 拿不到 token
    - 有 symlink、submodule、不安全的路徑時整個拒絕：空的、`.`、`..` 路徑段，`\`、控制字元與看不見的字元；中文與空白可以
    - 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、32 層時也是
    - 10 分鐘內沒有完成時錯誤
    - 稽核 `claude_gitlab_fetch`
- **檢查**：symlink、擁有者、大小、編碼、層數與數量，上限見 [Claude 設定的層級](../claude-settings.md)
    - 本機資料夾的 `.git`、`.hg`、`.svn` 略過，不複製
    - 來源最多 32 層；加入後的路徑另有上限，skill 之前的上層資料夾不算
    - 只差大小寫或 Unicode 正規化的路徑拒絕：macOS 上會互相覆蓋
    - Git LFS 的檔案只會加入 pointer，沒有內容；預覽會提示
    - `#!` 開頭的檔案寫入後可直接執行 (0700)，其他為 0600；不沿用來源的權限
- **套用**：列出內容，確認後才寫入，同名的取代
    - 和既有項目只差大小寫時拒絕：macOS 上是同一個位置，會混在一起
    - 會在 agent 容器內執行程式的內容，或有二進位檔 (不是 UTF-8 或含 NUL) 時，要完整輸入來源的 repo：uran 無法顯示、也不檢查二進位檔的內容，清單標示 `binary`
    - `github:` 為 `owner/repo`
    - `gitlab:` 為 oberon 回報的專案路徑，以數字 ID 指定也一樣
    - 本機路徑為 `yes`
    - 大小寫、空白都要相同
    - 範圍：hook 腳本、plugin 的 `hooks/`、`.mcp.json`、`.lsp.json`、`monitors/monitors.json` (背景執行)、`bin/` (加入 PATH)、`settings.json` 的 `subagentStatusLine`
    - `plugin.json` 的 `hooks`、`mcpServers`、`lspServers`、`monitors`、`experimental.monitors`、`binaries`、`settings.subagentStatusLine`
    - Markdown frontmatter 頂層的 `hooks`、`mcpServers`
    - skill、command 內文的 `` !`指令` `` 與 ```` ```! ```` 區塊 (叫用時先執行)
    - 解析不了的也算，檔名不分大小寫
    - `--yes` 略過確認，非終端機時沒有 `--yes` 拒絕
    - 下一個回合與新的 session [生效](../claude-settings.md)，不重建 agent 容器
    - 稽核 `claude_added`，每個項目一筆，含來源、是否取代、二進位檔數與會執行程式的內容
- **來源紀錄**：只有主機可寫，不掛進容器
    - `list` 在項目後顯示 `from <來源>` 與 `(uran claude update follows <追蹤的來源>)`
- `update <種類>/<名稱>`：以分支、tag 或 marketplace 加入的：重新解析成最新的 commit
    - 內容沒有改變時印出 `already up to date`，不寫入
    - 列出內容、確認後取代，檢查與 `add` 相同
    - 解析出的項目與原本的不同時拒絕
    - 以固定 commit 加入的：以新的 commit SHA 再 `add` 一次
- `marketplace add <網址> [--name 名稱]`：登錄含 `.claude-plugin/marketplace.json` 的 repo
    - 來源可為網址、`github:`、`gitlab:`
    - 名稱預設為 `marketplace.json` 的 `name`
    - 最多 32 個
    - `marketplace.json` 最多 1 MiB、500 個 plugin
- `marketplace browse <名稱>`：列出 plugin、版本、說明與狀態
    - 狀態：未加入、已加入、有新版本、不支援
- `marketplace remove <名稱>`：只移除登錄
    - 已加入的 plugin 保留，但不能再以 `update` 從 marketplace 更新
- **plugin**：唯讀掛進 agent 容器，`uran agent`、對話與任務回合都載入
    - 裡面的 MCP server 不會載入，加入時會提示：改以 [`uran env mcp add`](agents.md#uran-env-mcp) 加入
- `remove <種類>/<名稱>`：種類為 `skills`、`rules`、`commands`、`agents`、`output-styles`、`hooks`、`plugins`
    - 稽核 `claude_removed`

WebUI 的「設定 → Claude」也能新增、更新與移除，並登錄、瀏覽 marketplace，見 [WebUI](../web/README.md)。主機上的路徑只能用 CLI。
