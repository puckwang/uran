# uran 改善計畫

五批檢查結果。2026-12-11 rebase 到 `master` (7b1b9bd，#31 合併；`feature/gitlab` 由此分出)，移除已修的 bug 與已改善的項目後，共 106 項功能提案、1 個 bug 與 40 項 UI/UX 改善。第五批另審 `feature/gitlab` 每一輪的變更 (目前到 a338a84)。這是規劃用的資料，不是正式文件；決定要做的項目再依 teiso 流程寫進 `docs/roadmap.md` 或修正。

| 文件 | 基準 | 內容 |
|---|---|---|
| [features.md](features.md) | ad798d7 (2026-12-08) | 功能 1～20，剩 18 項 (移除 6、18)；介面類附 mockup |
| (bugs.md) | ad798d7 (2026-12-08) | bug 1～50：f69d3ae 全部修正，檔案已刪 |
| [features-2.md](features-2.md) | a7eae52 (2026-12-09) | 功能 21～40，剩 19 項 (移除 21，38 縮小範圍)；介面類附 mockup |
| [bugs-2.md](bugs-2.md) | a7eae52 (2026-12-09) | bug 51～100，剩 1 個 (低 1) |
| [features-3.md](features-3.md) | 4a6c2fd (2026-12-10) | 功能 41～60：介面 6、功能 7、Agent Coding 4、Agent Review 3；介面類附 mockup |
| (bugs-3.md) | 4a6c2fd (2026-12-10) | bug 101～125：7b1b9bd 全部修正，檔案已刪 |
| [features-4.md](features-4.md) | 4a6c2fd (2026-12-10) | 功能 61～110，剩 49 項 (移除 84)：介面 12、運維 11、安全 7、Agent Coding 10、Agent Review 9 (不附圖) |
| (bugs-4.md) | 4a6c2fd (2026-12-10) | bug 126～132：3edfb5d 全部修正，檔案已刪 |
| [ux.md](ux.md) | 4a6c2fd (2026-12-10) | UI/UX 改善 1～100，剩 40 項：版面、文字、表單、清單、回饋、手機、無障礙；重點 8 項附現況截圖 (`u*.png`) |
| [bugs-5.md](bugs-5.md) | `feature/gitlab` (2026-12-11) | bug 133～151：全部已在 `feature/gitlab` 修正 (d447dba、fb9ec86、68dff4e、a338a84)；附檢查過沒有問題的部分；附檢查過沒有問題的部分 |
| `images/` | | `f*.png`：功能的 mockup；`b*.png`、`now-*.png`：bug 與現況的截圖 (已修 bug 的截圖已刪)；`u*.png`：UI/UX 的現況截圖 |

編號在各批之間連續、不重複；移除的編號不再使用。是否已修，依各次 rebase 後 `CHANGELOG.md` `[Unreleased]` 的條目並以 grep 對照程式確認 (3edfb5d 修了 48 個 bug、改善 24 項 UI/UX；f69d3ae 修了 20 個 bug、改善 18 項 UI/UX；7b1b9bd 修了 4 個 bug、改善 17 項 UI/UX)。

## 檢查方式

| 項目 | 方式 |
|---|---|
| 程式 | 第一批：core (Task List、Auto、daemon、Environment、轉送、TLS、registry)、miranda、oberon (poll、push、github)、titania (session、stream、前端)、hooks。第二批另外看：留言清洗、oberon 的 GitLab API 與 mirror、核准的生命週期、凍結的設定與秘密、鎖與 session 紀錄、遷移、`--edit-claude`。第三批：這個分支新增的對話 (`chat.rs`、`chats.rs`、`web_chats.rs`、`useChat.ts`)、`propose_reply` 與 draft (`web_review.rs`、`send_replies`)、條款限制 (`terms.rs`)、私有 registry 與遷移 (`web_upkeep.rs`)、鈴鐺 (`alerts.ts`)、編輯器格式化 (`tidy.ts`)、留言前後綴 |
| 第三批的搜尋 | 為了省 token，先以 `grep -n "fn "`、特定樣式 (`unwrap_or(true)`、`let _ =`、`LIMIT`、`pkill`) 定位，只讀相關函式，不整檔閱讀 |
| 第四批 | bug：grep 截斷、上限、略過的錯誤、數值解析，只讀相關函式；多數模組已有完整檢查，產出很低。UI/UX：26 個畫面在 1440px、390px、深色模式截圖並做成縮圖總表 (省 token)，加上前端 grep (aria、clipboard、URL 篩選)；依程式推測而沒有重現的標「未實測」。功能：以 grep 確認不存在，並排除 `docs/roadmap.md` |
| 第五批 | 第 1 輪：#31 相對 f69d3ae 的程式變更 (約 3,600 行)：先讀 `CHANGELOG.md` 確認已修項目，再看風險最高的 egress 熱載、白名單位置、轉送、draft 追蹤、套件批次移除與前端網址篩選；UI/UX 以 grep 對照 CHANGELOG 條目，沒有重新截圖 |
| 第五批第 2 輪 | `feature/gitlab` 5bc2e38：miranda 的等核准與重試 (`after_approval`、`wait_decision`)、approvals 的 session 與對話自動接續 (`continue_after_approvals`、遷移 2026121101)、完成序列 (`finished`、`board.ts`)，以及 `docs/web/gitlab.md` 全文；其他文件的修改只看 diff |
| 第五批第 3 輪 | d447dba：逐項確認 133～144 的修正 (miranda 的時間預算、自動接續、轉送停止、完成序列、`ended_tasks`) 與 `docs/web/gitlab.md` 的修改 |
| 第五批第 4 輪 | c50a711：oberon `web.rs` 的 `web_update` 全部操作、`target`、`watch`；core `web_gitlab.rs` 的 update、seen、poll 與快取；`gitlab_watch.rs` 的上限與清理；`web.rs` 的 OpClass。`tests/web.rs` 與 proto 只看結構 |
| 第五批第 5 輪 | fb9ec86：146～148 的修正 (update 的範圍再檢查與繞過測試、`seen` 改用快取、自己的操作寫入 `seen`)，以及 titania 的 GitLab 路由與串流的間隔 |
| 第五批追加 | 0852928、68dff4e：GitLab 頁前端的 markdown 連結 (`gitlabHref`、`linkRefs`、`isUpload`)、approve 與 merge 的 HEAD 綁定與確認框、`seen` 的時機、label 對話框；`gitlab_view.rs` 只看結構 |
| 第五批收尾 | a338a84：149～151 的修正 |
| 畫面 | 以 `moons/titania/web/e2e/server.mjs` 的假資料啟動 WebUI，用 Playwright 截圖 (1440、900、390px) |
| 測試 | bug 尚未寫重現測試；第三批 110 為推測 |
| mockup | 在同一個 WebUI 換掉頁面內容後截圖，沿用 app 的 CSS；右下角標 `MOCKUP` |

## 重點

| 類別 | 摘要 |
|---|---|
| 剩下的 bug | 任務頁 900px 的標題欄太窄 (67，未重新確認) |
| UI/UX | 剩下最常見的是版面密度 (1、11、15～19)、GitLab 範圍與信任名單的輸入檢查 (37、38)、稽核的分組與篩選 (55～57、65、69)、手機版的核准按鈕與標題 (83、85、87、88) |
| 最值得做的功能 | 卡住偵測 (15)、建置／測試配方 (16)、增量 review (19)、GitLab 診斷 (24)、失敗自動重試 (31)、權限詢問的一律允許 (41)、對話轉任務 (48)、review 嚴重度 (59)、附條件核准 (62)、多帳號與唯讀角色 (68)、版本相容性檢查 (80)、異常自動暫停 (86)、session 交接筆記 (93)、專案知識庫 (99)、測試覆蓋差異 (104) |

## 需要確認的事

| 項目 | 說明 |
|---|---|
| 新套件 | 無。mockup 只用現有 WebUI 與 CSS；功能 42 的 FTS5 已含在 rusqlite bundled。第四批的功能 69 (TOTP、passkey)、89 (SBOM)、101 (import 分析) 可能需要新套件，動工前另行申請 |
| 新的外部端點 | 無。功能 23、24、38、51、53、60 只用已核准的 `gitlab.url`；功能 43 只連使用者已登記的私有 registry；功能 34 在主機執行 `osascript`，不連外；功能 98 只經 Portia 連已核准的 registry |
| 放寬安全設定 | 功能 41 寫入 Agent 的 allow 規則 (放寬，寫稽核、不產生 `Bash(*)`)；功能 54 讓使用者把檔案放進 workspace。其餘：功能 2、3 的重啟、15 的自動結束 session、26 的暫時白名單、31 的自動重試都要寫稽核。第四批：功能 64 的拖曳取消、76 的逾期自動轉交、78 的清除都要確認並寫稽核；功能 92 的 worktree 會改變 workspace 的掛載結構，需要另外評估 |
