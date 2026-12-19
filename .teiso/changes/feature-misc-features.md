# feature/misc-features

## 已確定的決定
- [x] 範圍：AskUserQuestion 可點選項、git mirror 自動清除與定期整理、每個 Agent 開關內建 tool、sparse-checkout 拆層、白名單暫停／停用、PWA 多視窗 (coordinator 轉述 Puck 2026-12-19 「"還沒派" 是否都可派了」)
- [x] 登入表單的 CSRF token 不做：`/api/login` 已有 `Sec-Fetch-Site`、`Origin`、JSON `Content-Type` 檢查，評估沒有風險 (回覆 Propose 第 1 題：「評估沒風險就可以」)
- [x] 白名單可暫停／停用而不移除，這次要做 (回覆 Propose 第 2 題：「做」)
- [x] `.claude/rules/` 可設定是否保留，預設保留 (回覆 Propose 第 3 題：「可以設定保留，預設保留」)
- [x] 自 master 開 `feature/misc-features`，PR 40、41、42 合併後 rebase (回覆 Propose 第 4 題：「可」)
- [x] AskUserQuestion 用 PreToolUse hook 攔截、WebUI 顯示選項、點選即送出下一則訊息 (Propose 建議，Puck 通過)
- [x] PWA 串流以 Web Locks＋BroadcastChannel 共用，不開 HTTP/2 (Propose 建議，Puck 通過)
- [x] mirror 定期整理只 `repack -a -d -k`，不 prune (Propose 建議，Puck 通過)
- [x] 採事後審查：文件與 code 一起完成，合併前由 Puck 審查；push 與開 PR 前先問 (專案慣例)

## 自行決定
- AskUserQuestion 不用 PreToolUse hook，改在 `permit_ask` 處理：`claude -p` 的選擇題本來就送到 permission prompt tool；在這裡以固定訊息拒絕、WebUI 由對話事件顯示選項。互動式 TUI 不受影響。沒人回答的回合與 Thread (主對話讀不到 tool 輸入) 以 `--disallowedTools` 關掉
- mirror 的定期 `repack` master 已有 (交付後 needs_repack)，這次只做自動刪除；預設 30 天。刪除前另掃 workspace 的 alternates (登記已移除但資料夾還在的也不刪)，掃不完 (50 萬項目或 16 層) 整次不刪
- 內建 tool 開關不顯示 token 估計 (沒有可靠來源)；`tune_self` 不開放改 `disabled_tools`；重新開啟 tool 記為放寬
- `claude_rules` 預設保留但不加遷移：既有 settings.toml 明寫的 `keep` 照舊；`.claude/` 底下任何深度再出現的 `.claude/` (含 rules) 一律排除
- 白名單暫停只作用在全域清單 (Environment 的 `domains` 不受影響)；Claude Code 必要網域不能暫停；仍被生效中的萬用項目涵蓋時拒絕
- 串流共用：聯集超過 32 個 topic 拆成多條；共用連線被 400 拒絕後該 leader 改為每個分頁各一條；瀏覽器不支援 Web Locks 或 BroadcastChannel 時退回每分頁一條
