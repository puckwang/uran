# 架構

整體設計、系統層級的信任邊界與已知風險見 [docs/architecture.md](../../../docs/architecture.md#gitlab-connector-oberon)；這裡是 oberon 內部的設計。

```
GitLab ◀─ egress-oberon (只放行 gitlab.url) ◀─ oberon ─(unix socket)─ oberon control ◀─exec -i─ core daemon
                                                   ├─ ~/.uran/mirrors/<project_id>.git (bare mirror；agent 唯讀)
                                                   └─ ~/uran-workspace/<agent>/… (CONTEXT.md、agent 的 repo)
```

## 信任邊界

| 項目 | 設計 |
|---|---|
| token | core 在 [`init`](protocol.md#請求) 交付，只在記憶體中；API 以 `PRIVATE-TOKEN` header、git 以環境變數的 `http.extraHeader` 傳送 |
| 輸入 | GitLab 的內容一律不可信：送給 core 的欄位有界、清除控制字元；core 再驗證一次 |
| 寫入 | 兩個掛載 (其餘唯讀根檔案系統，暫存在私有 tmpfs `/tmp`)：<br>• workspace `/workspace` (預設 `~/uran-workspace`)：`<agent>/gitlab/<group>/<project>/-/<mr\|issue>-<iid>/` 的 `CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md`，與 agent 指定的 repo 路徑 (只在路徑不存在時建立) ([checkout](#checkout))<br>• mirror `/mirrors` (`~/.uran/mirrors`)：每個專案一個 bare repo `<project_id>.git` ([mirror](#mirror)) |

## 輪詢

| 條件 | 說明 |
|---|---|
| 類型 | MR：`review_requested`、`mentioned`、`directly_addressed`；Issue：`assigned`、`mentioned`、`directly_addressed` |
| 範圍 | 專案在範圍內 (`scope`：id、路徑，或在群組底下) 且不在排除的專案與群組 (排除優先，所有 op 都適用)；該類型開啟 (`allow.review_mr`、`process_issue`) |
| 觸發者 | 在 `trusted_users` (bot 本身也依名單判斷)；在該專案是 Developer 以上 (含繼承)、帳號與成員狀態為 active |
| 建立者 | 在 `trusted_users`，或該類型 `allow_untrusted_creators`；不符的 To-Do 記住，不再重查 |
| 時間 | To-Do 建立時間晚於第一次啟用 (`since`) |
| 完成 | core 確認 (寫入或已存在) 後才把 To-Do 標為 done；失敗時下次輪詢重送，core 以 To-Do id 去重 |
| label 觸發 | 該類型設定 `label` 時，另列出範圍內開啟且有此 label 的 MR／Issue；觸發者是這個 label 最新的事件 (必須是加上；事件 500 筆以上時不處理)，條件同上 |
| label 略過 | Draft、`skip-ai` label、機密 Issue (MR 的大小由 core 判斷)；MR 同一個 HEAD 只交出一次，新 commit 穩定 10 分鐘後才交出；每小時最多 20 個 |
| 狀態 label | `state_labels` 開啟時，依 core 的確認或 `set_state` 寫入 `agent::<state>` (只限範圍內，移除其他 `agent::` 狀態)；core 的固定通知 (例如大 MR 被略過) 回在觸發的 thread |

## mirror

| 項目 | 做法 |
|---|---|
| 位置 | `/mirrors/<project_id>.git` (bare)。`/mirrors` 與每個 mirror、`objects` 必須是目錄 (不是 symlink)；mirror 不可有 `objects/info/alternates`、`http-alternates`、`commondir` (否則拒絕使用) |
| 已存在 | 必須是 oberon 建立的：沒有 `.git`、`HEAD` 是一般檔案、`refs` 是目錄，`config` 有 `core.bare = true` 與下列每一項設定；不符 (例如被寫成工作目錄) 時拒絕使用，錯誤訊息請使用者刪除 `~/.uran/mirrors/<id>.git` 後重試 |
| 建立 | 在 `/mirrors/.new-<id>` `git init --bare`、寫入設定後 rename；失敗時移除 |
| 設定 | `gc.auto=0`、`gc.pruneExpire=never`、`maintenance.auto=false`、`fetch.pruneTags=false`、`core.logAllRefUpdates=false` (已存在時逐項檢查)；建立時另寫 `fetch.prune=true` (不檢查：fetch 一律明確帶 `--prune`)。agent 的 repo 以 alternates 借用物件，mirror 不刪除任何物件 |
| 更新 | 只在 `checkout` (MR) 與 `clone` 時，以[隔離的 git 設定](#checkout)、token 帶在環境變數 fetch：`+refs/heads/*:refs/heads/*`，MR 另加 `refs/merge-requests/<iid>/head`；帶 `--prune`：上游已刪除的分支 ref 先刪除 (只刪 ref，物件保留)，上游刪除 `feature` 後再推 `feature/x` 不會因 ref 的目錄／檔案衝突而失敗。同一個 mirror 以 mutex 序列化 (不同專案可同時) |
| 驗證 | fetch 後 `refs/merge-requests/<iid>/head` (MR) 或 `refs/heads/<預設分支>` (clone) 必須等於 GitLab 回報的 SHA |

## checkout

| 防護 | 做法 |
|---|---|
| 目的地 | `CONTEXT.md` 在 `<agent>/gitlab/<group>/<project>/-/<mr\|issue>-<iid>/` (`-` 不會是 GitLab 的名稱，與其他專案的路徑不撞名；不清空；移除前一次的 `DISCUSSION.md`、`CONTEXT-untrusted.md`)。repo 在 `repo` 參數的路徑 (agent 資料夾內的相對路徑：每段英數與 `._-`、不以 `.` 開頭、不可是 `..`、合計 ≤ 512)。從 `/workspace` 起逐層以 fd 開啟 (`O_NOFOLLOW\|O_DIRECTORY`，symlink 或非目錄即拒絕)，不存在時逐層建立；之後的建立、寫入、刪除都相對於已開啟的目錄 (`/proc/self/fd/<n>/<名稱>`)，不再以路徑字串解析上層 (`src/dirfd.rs`) |
| 建立 | 路徑不存在時，在私有 tmpfs (`repo-<sha256(agent, 路徑)>`) `git init`，`objects/info/alternates` 寫入一行 `/mirrors/<id>.git/objects`，`origin` 設為 `/mirrors/<id>.git` (fetch：`+refs/heads/*:refs/remotes/origin/*`、`+refs/merge-requests/*/head:refs/remotes/origin/merge-requests/*`；`fetch.prune=true`，agent 自己 `git fetch origin` 時也刪除 mirror 已刪除的分支)，從 mirror fetch、sparse-checkout、checkout 目標 commit (detached)、`origin/HEAD` 指向目標分支，再複製到目的地 (上層的 fd 在 fetch 前開啟並持有；每個目錄 `mkdir` 後以 fd 開啟、每個檔案 `O_CREAT\|O_EXCL`，不覆寫既有的、不跟隨 symlink；中途失敗時移除這次建立的) |
| 已存在 | 只接受同一個專案的 uran repo：`.git`、`objects`、`objects/info` 是目錄，`.git/config` (≤ 64 KiB) 的 `[remote "origin"]` 恰好一個 `url` 且等於 `/mirrors/<id>.git`，`alternates` 恰為那一行。符合時工作目錄與 ref 都不動，只更新 mirror 與 `.git/info/sparse-checkout` (新 commit 可能有新的 Claude 設定路徑；既有清單的精確排除保留、只加不減，其他行捨棄後重新產生；以 fd 讀取，symlink、非一般檔案、超過 16 MiB 時拒絕)，回 `created: false`，`CONTEXT.md` 提示 `git fetch origin`；mirror 更新前後各檢查一次。sparse-checkout 被關掉或工作目錄出現排除的 Claude 設定時拒絕 (請改用新路徑)；其他 (一般目錄、空目錄、其他專案、檔案、symlink) 一律拒絕。只解析檔案，不在 agent 的 repo 執行 git |
| repo 網址 | GitLab 回報的 `http_url_to_repo` 必須在設定的 GitLab 之下 (token 不會送到其他 host) |
| git | 不讀系統與全域設定、`core.hooksPath=/dev/null`、只允許 https (從 mirror fetch 時另允許本機路徑)、不跟隨 redirect、`transfer.fsckObjects`、停用 LFS filter、`core.symlinks=false`、`gc.auto=0`、`maintenance.auto=false` |
| 憑證 | 只在 git 程序的環境變數；`.git/config` 不含任何憑證 |
| 驗證 | HEAD 必須等於 GitLab 回報的 SHA (MR head 或預設分支) |
| repo 的 Claude 設定 | `keep_repo_claude` (core 的 `gitlab.repo_claude.keep`，預設只保留 `claude_md`) 以外的層以 sparse-checkout (non-cone) 排除：`claude_md` (`CLAUDE.md`、`CLAUDE.local.md`)、`claude_dir` (`.claude/`)、`mcp` (`.mcp.json`、`.claude.json`)。名稱不分大小寫並比照 Unicode case folding (`ſ` 視為 `s`)，因為 workspace 可能在不分大小寫的檔案系統 (macOS)：通用規則以字元類別比對大小寫，另逐一列出屬於排除層的路徑 (精確清單)：範圍是這次交付的 commit 與 mirror 中每個分支、MR head 的 tree (agent 的 repo 會 fetch 這些 ref)，以一個 `git cat-file --batch` 讀 tree 物件、同一個 tree 只讀一次 (上限 100 萬個 tree、500 萬個項目、10 萬條路徑，超過時拒絕)；歷史中的 commit 不列 (成本隨歷史長度增加)，只有通用規則。含換行的路徑拒絕。checkout 後再刪一次工作目錄中殘留的 (第二道防線) |
| `CONTEXT.md` | 只放標題與描述 (建立者受信任、且沒有其他人改過；依系統紀錄，討論串超過分頁上限時視為改過)、trusted_users @bot 的留言 (標示觸發的那則)、diff stat。commit message 的作者與 email 可偽造，一律不放 (repo 內仍可用 `git log` 查看) |
| `DISCUSSION.md`、`CONTEXT-untrusted.md` | `fetch_discussion` 寫入：前者是 trusted_users 沒有 @bot 的留言 (背景)；後者只在 `include_untrusted` 時寫，放不在 trusted_users 的人寫的內容，逐則標示，開頭警告是不可信內容 |
| 標記 | GitLab 使用者寫的內容以隨機標記包住，內容中的同名標記先移除；截斷描述與留言 |

## push

| 防護 | 做法 |
|---|---|
| agent 的 repo | 路徑每一層是目錄 (不是 symlink)、`.git` 是目錄 (不是 gitfile)、沒有 `http-alternates`、`commondir`；`objects/info` 存在時必須是目錄。`objects/info/alternates` 只接受一般檔案 (≤ 4 KiB、UTF-8)，內容恰為一行 `/mirrors/<id>.git/objects` (`<id>` 為 1..=20 位數、不以 0 開頭、等於推送的專案；可有一個結尾換行)，且 `/mirrors/<id>.git/objects` 的每一層都是目錄 (不是 symlink)、該 mirror 沒有自己的 alternates、`http-alternates`、`commondir` (git 會遞迴讀取)。fetch 前後各檢查一次 |
| 讀取 | 從不在 agent 的 repo 執行 git：在私有 tmpfs 建新 repo，以 `file://` fetch agent 的分支，對方只執行 `git-upload-pack` (不跑 hook)；我們的 `-c` (hooksPath、fsmonitor 等) 以 command scope 傳下去，蓋過對方的 repo 設定；不帶 token |
| 分支 | `branch_prefix` 開頭、合法的 ref、不是預設分支；已存在的分支受保護時一律拒絕 (`GET /repository/branches/:branch` 的 `protected`，Developer 讀得到；沒有欄位時視為受保護。不讀受保護分支的設定清單：那需要 Maintainer 權限；新分支符合受保護的 pattern 時由 GitLab 依權限判斷)。分支有別人開的開啟中 MR 時：來源分支必須在同一個專案 (fork 拒絕：push 到這個專案不會更新那個 MR)、作者名稱合法、不是預設分支、只能 fast-forward (不可 force push)，不要求 `branch_prefix`；core 沒帶 `allow_foreign` 時回報 `needs_approval` (`foreign`) |
| 內容 | 既有分支必須是祖先，除非分支符合 `force_push_branches` 且 core 允許 (`allow_force`)：force 時比對與掃描的基準改為預設分支，核准時的被覆蓋 commit (`expect_replaces`) 不同即拒絕；最多 50 個 commit、50 MB 新物件；diff hunk 內新增的行不可含秘密或 key 形狀 (`sk-ant-`、`glpat-`、`ghp_`、`github_pat_`、AWS、私鑰) |
| 秘密比對 | core 交付指紋 (原文、hex、base64 的長度、rolling hash 與 sha256)，oberon 不知道秘密本身；每個位置先比 rolling hash 再比 sha256 |
| CI | 改到下列檔案時不 push，回報 `needs_approval`：`.gitlab-ci.yml`、`*.gitlab-ci.yml`、`.gitlab/`、專案自訂的設定檔 (`ci_config_path`)、根設定 (新舊版本) 以 `local:` 引用的檔案；根設定有 `include` 時任何 `.yml`／`.yaml` 都算 (fail closed)。core 取得使用者核准後帶 `allow_ci` 與核准時的 `expect_head` 再呼叫 |
| 推送 | token 只在 push 的 git 環境變數；refspec 不帶 `+`；force 只以 `--force-with-lease=refs/heads/<分支>:<剛 fetch 到的 commit>` (期間有人 push 時 GitLab 拒絕) |

## GitLab API 呼叫的紀錄

每個 API 請求 (含失敗與分頁) 記下時間、method、不含 query 的路徑 (≤ 512 字元)、狀態碼 (連線失敗為 0) 與耗時，放在記憶體的佇列 (最多 2000 筆，滿時丟掉最舊的並計數)，每 5 秒以 [`api` 事件](protocol.md#gitlab-api-呼叫-api) 交給 core；不記 body、header 與 token。

## 已知限制

| 限制 | 說明 |
|---|---|
| agent repo 的路徑競態 (push) | fetch 前後都檢查，但 agent 可在 fetch 期間換掉再換回；最壞讓 oberon 讀到 workspace 內其他 repo 的物件，且只會被推到 bot 自己的分支 (仍經秘密與 CI 檢查) |
| repo 路徑的競態 (checkout、clone) | 寫入一律經 fd 逐層開啟，檢查後被換成 symlink 不會被跟隨 (寫不到 `/mirrors` 與 workspace 外)；agent 把已開啟的目錄改名到 workspace 內別處時，寫入跟著那個目錄 (agent 共用 uid，本來就互相可寫) |

其他 (含 `reviewed` 清除殘留 draft 的影響) 見 [docs/architecture.md](../../../docs/architecture.md#已知風險)。
