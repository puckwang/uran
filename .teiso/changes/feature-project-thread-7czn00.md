# feature/project-thread-7czn00

## 已確定的決定

- 遠端控制的開關放在順手的位置，設定當總開關。
- 遠端控制的對話只做唯讀顯示，附「在 Claude 開啟」；不在 WebUI 接著聊。
- 系統頁保留清單，另加拓樸圖；每個容器說明用途、為什麼存在、連到哪裡。
- 複製按鈕放在訊息下方；tool 完成後仍顯示執行時間。
- 對話頁顯示背景執行、開發環境的 Reverse Proxy 只寫提案。

## 實作規格

- 總開關 `agent.remote_control` 預設開，關閉時各 Agent 的 `remote` 保留；重新開啟是放寬。
- 遠端對話由 `agents.remote_chat` 讀 Agent 的 session 紀錄：只收 `remote.chats` 列得出的 id，不跟隨 symlink，先遮蔽再送出。
- 建議的回答由 Agent 附在回覆最後的 `<replies>` 區塊，core 取出後另存，不留在文字裡。是否要求只看對話的固定屬性，每個回合的 system prompt 相同，不影響 prompt cache。
- 拓樸由現有的容器推出，不另外向 core 要資料。連線寫在 `web/src/lib/topology.ts`，網路的說明以測試和 `runtime/compose.yml` 比對。

## 自行決定的細項

- 遠端控制的開關放在對話標題列：聊天時就在旁邊，Agent 頁的保留。
- 建議的回答點了只填入輸入框，不直接送出；預設開啟。
- 不用 Claude Code 的 `--prompt-suggestions`：無法在這裡實測，而且另有用量。
- tool 的時間含等你允許的時間；同時執行的在合計中不重複算。
- 表情符號解讀為 Agent 的頭像，與圖示共用 `icon` 欄位。
- 拓樸的稽核與控制連線選了才畫，否則蓋過主要的連線。
- 順便修好 `uran config set web.chat_images false`。
