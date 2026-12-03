# 架構

整體設計、系統層級的信任邊界與已知風險見 [docs/architecture.md](../../../docs/architecture.md#gitlab-connector-oberon)；這裡是 oberon 內部的設計。

```
GitLab ◀─ egress-oberon (只放行 gitlab.url) ◀─ oberon ─(unix socket)─ oberon control ◀─exec -i─ core daemon
                                                   └─ ~/uran-workspace/<agent>/gitlab/… (clone)
```

## 信任邊界

| 項目 | 設計 |
|---|---|
| token | core 在 [`init`](protocol.md#請求) 交付，只在記憶體中；API 以 `PRIVATE-TOKEN` header、git 以環境變數的 `http.extraHeader` 傳送 |
| 輸入 | GitLab 的內容一律不可信：送給 core 的欄位有界、清除控制字元；core 再驗證一次 |
| 寫入 | 掛載 uran 的 workspace (可寫；預設 `~/uran-workspace`，可由 `uran config set workspace` 改變)，只寫入 `<agent>/gitlab/<group>/<project>/` 底下：`<mr\|issue>-<iid>/` (`CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md`) 與 slot `<n>/` (`repo/`、`update.bundle`) ([checkout](#checkout)) |

## 輪詢

| 條件 | 說明 |
|---|---|
| 類型 | MR：`review_requested`、`mentioned`、`directly_addressed`；Issue：`assigned`、`mentioned`、`directly_addressed` |
| 範圍 | 專案在範圍內 (`scope`：id、路徑，或在群組底下)；該類型開啟 (`allow.review_mr`、`process_issue`) |
| 觸發者 | 在 `trusted_users` (bot 本身也依名單判斷)；在該專案是 Developer 以上 (含繼承)、帳號與成員狀態為 active |
| 建立者 | 在 `trusted_users`，或該類型 `allow_untrusted_creators`；不符的 To-Do 記住，不再重查 |
| 時間 | To-Do 建立時間晚於第一次啟用 (`since`) |
| 完成 | core 確認 (寫入或已存在) 後才把 To-Do 標為 done；失敗時下次輪詢重送，core 以 To-Do id 去重 |
| label 觸發 | 該類型設定 `label` 時，另列出範圍內開啟且有此 label 的 MR／Issue；觸發者是這個 label 最新的事件 (必須是加上；事件 500 筆以上時不處理)，條件同上 |
| label 略過 | Draft、`skip-ai` label、機密 Issue (MR 的大小由 core 判斷)；MR 同一個 HEAD 只交出一次，新 commit 穩定 10 分鐘後才交出；每小時最多 20 個 |
| 狀態 label | `state_labels` 開啟時，依 core 的確認或 `set_state` 寫入 `agent::<state>` (只限範圍內，移除其他 `agent::` 狀態)；core 的固定通知 (例如大 MR 被略過) 回在觸發的 thread |

## checkout

| 防護 | 做法 |
|---|---|
| 目的地 | `CONTEXT.md` 在 `<agent>/gitlab/<group>/<project>/<mr\|issue>-<iid>/` (每次重建)；repo 在 core 分配的 slot `<agent>/gitlab/<group>/<project>/<n>/repo`。每一層都不可是 symlink。私有暫存目錄以 agent 與 slot 的 sha256 命名 |
| 重建 | slot 沒有完整的 repo 時整個重建 (不跟隨 symlink)，有時只寫 `update.bundle` 與 `repo/.git/info/sparse-checkout`。既有 repo 的 sparse-checkout 被關掉，或工作目錄出現排除的 Claude 設定時也整個重建 (只解析 `.git/config`，不執行 git) |
| repo 網址 | GitLab 回報的 `http_url_to_repo` 必須在設定的 GitLab 之下 (token 不會送到其他 host) |
| git | 不讀系統與全域設定、`core.hooksPath=/dev/null`、只允許 https、不跟隨 redirect、`transfer.fsckObjects`、停用 LFS filter、`core.symlinks=false` |
| 憑證 | 只在 git 程序的環境變數；`.git/config` 不含任何憑證 |
| 驗證 | HEAD 必須等於 GitLab 回報的 SHA (MR head 或預設分支) |
| repo 的 Claude 設定 | `keep_repo_claude` (core 的 `gitlab.repo_claude.keep`，預設只保留 `claude_md`) 以外的層以 sparse-checkout (non-cone) 排除：`claude_md` (`CLAUDE.md`、`CLAUDE.local.md`)、`claude_dir` (`.claude/`)、`mcp` (`.mcp.json`、`.claude.json`)。名稱不分大小寫並比照 Unicode case folding (`ſ` 視為 `s`)，因為 workspace 可能在不分大小寫的檔案系統 (macOS)：通用規則以字元類別比對大小寫，另逐一列出 repo 中屬於排除層的路徑；含換行的路徑拒絕。checkout 後再刪一次工作目錄中殘留的 (第二道防線) |
| `CONTEXT.md` | 只放標題與描述 (建立者受信任、且沒有其他人改過；依系統紀錄，討論串超過分頁上限時視為改過)、trusted_users @bot 的留言 (標示觸發的那則)、diff stat。commit message 的作者與 email 可偽造，一律不放 (repo 內仍可用 `git log` 查看) |
| `DISCUSSION.md`、`CONTEXT-untrusted.md` | `fetch_discussion` 寫入：前者是 trusted_users 沒有 @bot 的留言 (背景)；後者只在 `include_untrusted` 時寫，放不在 trusted_users 的人寫的內容，逐則標示，開頭警告是不可信內容 |
| 標記 | GitLab 使用者寫的內容以隨機標記包住，內容中的同名標記先移除；截斷描述與留言 |

## push

| 防護 | 做法 |
|---|---|
| agent 的 repo | 路徑每一層是目錄 (不是 symlink)、`.git` 是目錄 (不是 gitfile)、沒有 `objects/info/alternates`、`http-alternates`、`commondir`；fetch 前後各檢查一次 |
| 讀取 | 從不在 agent 的 repo 執行 git：在私有 tmpfs 建新 repo，以 `file://` fetch agent 的分支，對方只執行 `git-upload-pack` (不跑 hook)；我們的 `-c` (hooksPath、fsmonitor 等) 以 command scope 傳下去，蓋過對方的 repo 設定；不帶 token |
| 分支 | `branch_prefix` 開頭、合法的 ref、不是預設分支、不符合受保護分支的 pattern；既有的開啟中 MR 必須是 bot 建立的 |
| 內容 | 既有分支必須是祖先 (不可 force)；最多 50 個 commit、50 MB 新物件；diff hunk 內新增的行不可含秘密或 key 形狀 (`sk-ant-`、`glpat-`、`ghp_`、`github_pat_`、AWS、私鑰) |
| 秘密比對 | core 交付指紋 (原文、hex、base64 的長度、rolling hash 與 sha256)，oberon 不知道秘密本身；每個位置先比 rolling hash 再比 sha256 |
| CI | 改到下列檔案時不 push，回報 `needs_approval`：`.gitlab-ci.yml`、`*.gitlab-ci.yml`、`.gitlab/`、專案自訂的設定檔 (`ci_config_path`)、根設定 (新舊版本) 以 `local:` 引用的檔案；根設定有 `include` 時任何 `.yml`／`.yaml` 都算 (fail closed)。core 取得使用者核准後帶 `allow_ci` 與核准時的 `expect_head` 再呼叫 |
| 推送 | token 只在 push 的 git 環境變數；refspec 不帶 `+` |

## 已知限制

agent repo 的路徑競態：fetch 前後都檢查，但 agent 可在 fetch 期間換掉再換回；最壞讓 oberon 讀到 workspace 內其他 repo 的物件，且只會被推到 bot 自己的分支 (仍經秘密與 CI 檢查)。其他見 [docs/architecture.md](../../../docs/architecture.md#已知風險)。
