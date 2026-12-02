# Roadmap

尚未實作的項目。v0 已完成，之後再逐步擴充。

v0 接受的風險：

| 風險 | 說明 |
|---|---|
| 外部內容進入有權限的 agent | `CONTEXT.md` 只放 trusted_users 的文字，但 repo 程式碼、保留的 repo `CLAUDE.md` (預設保留)、`CONTEXT-untrusted.md`、`allow_untrusted_creators` 的任務仍可能含 prompt injection；agent 能寫 workspace、持有 GitHub token、能經 MCP 留言、push、開 MR |
| bot 觸發自己 | `bot_username` 加入信任名單時，agent 的輸出 (留言、MR 描述、觸發 label) 會成為下一個 agent 的可信指示；被 prompt injection 時可能沿著任務鏈傳下去。鏈超過 3 層需核准；GitLab 不會為自己的動作建立 To-Do，bot 帳號與使用者同一個時只有 label 觸發有效 |
| auto mode 無人看管 | `uran auto` 期間 agent 不經人確認就處理可信的 MR／Issue (留言、push、開 MR 依 `allow`)；被 prompt injection 時沒有人即時發現。核准關卡不變，有時間、數量與每日上限 |
| 核准設為 auto | `gitlab.approval.push_ci = auto` 時 agent 改 CI 設定不經人確認就推送並觸發 CI；`approve = auto` 時 bot 的 approve 直接計入合併規則 |
| sparse-checkout 可被 agent 關閉 | repo 的 `.claude/`、`.mcp.json` 以 sparse-checkout 排除，排除設定在 agent 可寫的 `.git`；managed deny 是字串比對，擋不住所有寫法 (例如 config key 大小寫混寫、`git show` 重導向)。被關掉或還原的 slot 下次交付時整個重建，但在同一個任務內仍有效；repo 的 hooks 仍可能被載入 (未啟用 `allowManagedHooksOnly`，因為它也會停用使用者自訂的 hooks) |
| oberon 寫入 workspace 的競態 | oberon 逐層檢查路徑不是 symlink 後才寫入，agent 可在中間換成 symlink；agent 本來就共用 uid、互相可寫，沒有跨出 workspace |
| 大 MR 是成本關卡 | GitLab 尚未計算檔案數時不算大；核准後交付的是當下的 HEAD；進行中的任務收到新的觸發直接併入，不重新確認 |
| push 的秘密掃描只看整段差異 | 中間 commit 加入、之後刪除的秘密不在差異中，仍會隨歷史推上去；`link_repo` 核准後可推最多 5000 個 commit，影響變大 |
| push 觸發 CI | bot 分支上的程式會在 GitLab CI 執行；改 CI 設定需要核准，敏感 CI 變數請限定受保護分支 |
| oberon 可寫 workspace | clone 到 agent 的資料夾需要寫入權；被攻破的 oberon 可改寫任何 agent 的資料夾 |
| agent 身分可偽造 | `X-Uran-Agent` 沒有認證：agent 可用其他名稱 claim 或完成任務 |
| agent 共用容器 | 同一容器內的 agent 看得到彼此的資料夾與程序 |
| 共用 workspace | agent 之間看得到、改得到彼此的資料夾 (各自擁有只是約定)，也能在別人的資料夾寫入 `CLAUDE.md` |
| workspace 內的 `.git` 可寫 | agent 可寫入 `core.fsmonitor`、hooks 等，在主機對該 repo 執行 `git` 時被執行；只在容器內操作 |

## 之後

| 項目 | 內容 |
|---|---|
| 角色與 ACL | 每個任務標示需要的角色；外部來源的任務只交給沒有 token、沒有 workspace 寫入權的角色；agent 身分改由 core 發給每個 session 的一次性 token 認證 |
| GitHub connector | GitHub 也改由 connector 代為 clone、push、開 PR，agent 不再持有 GitHub PAT |
| daemon 監督 | core daemon 交給 launchd (macOS)／systemd user service：開機啟動、當掉重啟 |
| 更多 GitLab 範圍 | commit message 改以 GitLab 的 commit 與使用者關聯判斷信任 (目前一律不可信)；大 MR 另以變更行數判斷；每個專案各自的 `allow` 開關與唯讀專案；固定回覆的語言可設定；跨任務延續 agent 的對話 (目前每個任務是新的 session，靠留言紀錄延續) |
| 多層 agent | MCP tools `delegate`、`report`、`request_approval` (經 miranda)；待交付訊息、待核准事項、用量存在 core；子任務權限為父任務與角色的交集；子樹預算 (token、時間、併發、深度)；可自訂的核決權限表 (像公司一樣) |
| agent 隔離 | 每個 agent 獨立容器與資料夾 |
| 主機端防護 | workspace 內 repo 的 `.git` 設定與 hooks 唯讀，或 session 結束時比對並警告；oberon 寫 workspace 改用 `openat` 與 `O_NOFOLLOW` 逐層開啟；`allowManagedHooksOnly` 與使用者 hooks 改由 managed 設定提供 |
| Web 管理介面 | 只綁 loopback；報告、核准佇列、任務樹；需要特權的操作仍經 core |
| 主機 MCP | 給使用者自己的 Claude：只開放唯讀與「請求」類的 tool，核准仍在 CLI 或網頁確認 |
| 更多 connector | Slack、webhook (需要秒級反應或部署在可對外的主機時)；GitLab 的 reaction (👀、✅) 與處理結果通知 |
| oberon 寫入範圍 | 每個 agent 的資料夾以獨立 volume 交給 oberon，或由 core 以 `exec` 搬移 clone 結果，避免 oberon 掛整個 workspace |
| push 逐 commit 掃描 | 秘密指紋與 key 形狀改為逐一掃描每個 commit 的差異 (含 `link_repo` 的整段歷史)，不只掃最終差異 |
| egress body 稽核 | Ariel 加 Squid `ssl_bump` 與 ICAP：記錄 header (遮蔽認證) 與 body (sha256 存檔，100 MB 上限)；稽核失效時拒絕 |
| API gateway | Envoy：token 不交給 agent、依 method 與路徑放行 |
| osv-scanner | CI 從 github.com 下載固定版本的 release binary 並驗證 sha256，補上 GHSA 與 OSV MAL 資料 |
| 容器內 clone | git clone 改在容器內執行，主機不處理外部 repo |
| `uran tool` | 登記單一 binary 工具：`uran tool add <name> --url-x86_64 <https URL> --sha256-x86_64 <hex> --url-aarch64 … --sha256-aarch64 … --yes`、`list`、`remove`，存在 `settings.toml`。建置 agent image 時安裝到 `/opt/uran/tools/<name>/` (在 PATH)，驗證 SHA-256，不符或缺少架構時 build 失敗；檢查 name `[a-z0-9-]`、只接受 https、64 hex、URL 不含帳密／引號／空白，限制大小與個數；rtk 改為第一個內建項目；變更時重建 agent image。風險：信任只來自使用者提供的雜湊 |
| 自訂 image | 換 base (Debian／Ubuntu)、加安裝指令；Alpine (不含 Playwright) |
| 分發 | GitHub Releases、Homebrew；預建 image 並驗證簽章 |
