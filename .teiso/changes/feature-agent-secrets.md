# feature/agent-secrets

## 已確定的決定

- 給 Agent 的 secret 用環境變數，Agent 看得到值；不做由 proxy 代入的版本。
- 所有任務都拿得到，含不受信任的。
- 加上防護：自動掃描並換掉已設定的 secret。

## 實作規格

- 每個 Environment 各自設定。`settings.toml` 只存名稱與說明，值存 `~/.uran/secrets/env-<Environment>.<名稱>` (0600)。
- 值在每次 `exec` 時帶入：`-e <名稱>` 不含值，值放在容器引擎 CLI 的環境。容器不重建，下一個 session 或回合生效。
- 名稱同時會是主機上容器引擎 CLI 的環境變數，所以兩邊會讀的名稱都不收。
- 讀不到值時不開始，不以缺少變數的狀態執行。
- `URAN_SECRETS` 列出名稱，讓容器內的 PostToolUse hook 知道要換掉哪些值。

## 自行決定的細項

- 值至少 8 個字元：uran 不遮蔽更短的值，收下會讓人以為有保護。
- 換值不算「要套用的設定」：daemon 每次開始回合時重讀，並監看檔案以更新比對清單。換掉的舊值留在比對清單，到 daemon 重啟為止。
- 防護的 hook 出錯時放行原來的結果：它防不小心，不是安全邊界；擋下會讓所有 tool 失效。
- 指令失敗的輸出，Claude Code 2.1.358 不接受 hook 替換 (實測)，改為提醒 Agent 不要引用。
- Agent 換到有 secret 的 Environment 一律當成放寬，不比對兩邊的名稱：同名的值可能不同。
