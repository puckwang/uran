# 架構

這裡是 oberon 內部的設計。跨元件的設計見 [docs/gitlab/architecture.md](../../../docs/gitlab/architecture.md)，系統層級的信任邊界與已知風險見 [docs/security.md](../../../docs/security.md)。

```
GitLab ◀─ egress-oberon (只放行 gitlab.url) ◀─ oberon ─(unix socket)─ oberon control ◀─exec -i─ core daemon
                                                   ├─ ~/.uran/mirrors/<project_id>.git (bare mirror；agent 唯讀)
                                                   └─ ~/uran-workspace/<agent>/… (CONTEXT.md、agent 的 repo)
```

## 信任邊界

- **token**：core 在 [`init`](protocol.md#請求) 交付，只在記憶體中
    - API 以 `PRIVATE-TOKEN` header 傳送
    - git 以環境變數的 `http.extraHeader` 傳送
- **輸入**：GitLab 的內容一律不可信
    - 送給 core 的欄位有界、清除控制字元
    - core 再驗證一次
- **寫入**：可寫的掛載只有下列兩個，其餘是唯讀根檔案系統，暫存在私有 tmpfs `/tmp`
    - workspace `/workspace`，預設 `~/uran-workspace`：寫 `<agent>/gitlab/<group>/<project>/-/<mr|issue>-<iid>/` 的 `CONTEXT.md`、`DISCUSSION.md`、`CONTEXT-untrusted.md`
    - 同上：agent 指定的 repo 路徑，只在路徑不存在時建立，見 [checkout](#checkout)
    - mirror `/mirrors` 即 `~/.uran/mirrors`：每個專案一個 bare repo `<project_id>.git`，見 [mirror](#mirror)

## 輪詢

- **類型**：MR：`review_requested`、`mentioned`、`directly_addressed`
    - Issue：`assigned`、`mentioned`、`directly_addressed`
- **觸發開關**：`init` 的 `mr.triggers`、`issue.triggers`：`reviewer` (`review_requested`)、`assignee` (`assigned`)、`mention` (`mentioned`、`directly_addressed`)
    - 不在清單的回報 `trigger_off`；沒有這個欄位時全部開啟
- **範圍**：專案在範圍內：`scope` 的 id、路徑，或在群組底下
    - 不在排除的專案與群組
    - 排除優先，所有 op 都適用
    - 該類型開啟：`allow.review_mr`、`process_issue`
- **觸發者**：在 `trigger_users` (`trusted_users` 不算)，bot 本身也依名單判斷
    - 該類型設定了自己的 `trigger_users` 時改用它；`trusted_users` 同樣以類型自己的取代全域的
    - 只差 ASCII 大小寫的視為同一人
    - 在該專案是 Developer 以上，含繼承
    - 帳號與成員狀態為 active
- **建立者**：在 `trigger_users` 或 `trusted_users` (內容可信)，或該類型 `allow_untrusted_creators`
    - 不符的 To-Do 記住，不再重查
- **時間**：To-Do 建立時間晚於第一次啟用 `since`
- **機密**：機密 Issue 不處理 (`confidential`)，不符的 To-Do 同樣記住
- **完成**：core 確認寫入或已存在後，才把 To-Do 標為 done
    - 範圍外、類型或觸發關閉、觸發者或建立者不受信任而略過的 To-Do 也標為 done，見[協定](protocol.md#事件)
    - 失敗時下次輪詢重送，core 以 To-Do id 去重
- **label 觸發**：該類型設定 `label` 時，另列出範圍內開啟且有此 label 的 MR、Issue
    - 觸發者是這個 label 最新的事件，必須是加上
    - 事件 500 筆以上時不處理
    - 條件同上
    - 一個群組或專案查詢失敗時略過它，其他範圍照常
    - 專案路徑每輪重新查詢 (改名、移到排除的群組)
- **label 略過**：Draft、`skip-ai` label、機密 Issue
    - MR 的大小由 core 判斷
    - MR 同一個 HEAD 只交出一次
    - 新 commit 穩定 10 分鐘後才交出
    - 每小時最多 20 個；重新 `init` (同一個 GitLab) 時保留已成為任務的項目、這個計數與 commit 第一次看到的時間，舊項目不重新佔用額度，等待中的不從頭等
    - 查過的項目 `updated_at` 沒變就不重查 label 事件；因額度用完而略過的，額度恢復後再查
- **狀態 label**：`state_labels` 開啟時，依 core 的確認或 `set_state` 寫入 `agent::<state>`
    - 只限範圍內，並移除其他 `agent::` 狀態
    - core 的固定通知回在觸發的 thread，例如大 MR 被略過

## mirror

- **位置**：bare repo `/mirrors/<project_id>.git`
    - `/mirrors` 與每個 mirror、`objects` 必須是目錄，不是 symlink
    - mirror 有 `objects/info/alternates`、`http-alternates`、`commondir` 時拒絕使用
- **已存在**：必須是 oberon 建立的：沒有 `.git`、`HEAD` 是一般檔案、`refs` 是目錄
    - `config` 有 `core.bare = true` 與下列每一項設定
    - 不符時拒絕使用，例如被寫成工作目錄
    - 錯誤訊息請使用者刪除 `~/.uran/mirrors/<id>.git` 後重試
- **建立**：在 `/mirrors/.new-<id>` `git init --bare`、寫入設定後 rename
    - 失敗時移除
- **設定**：`gc.auto=0`、`gc.pruneExpire=never`、`maintenance.auto=false`、`fetch.pruneTags=false`、`core.logAllRefUpdates=false`
    - 已存在時逐項檢查
    - 建立時另寫 `fetch.prune=true`，不檢查：fetch 一律明確帶 `--prune`
    - agent 的 repo 以 alternates 借用物件，mirror 不刪除任何物件
- **刪除**：先改名為 `.gone-<id>` 再刪；中途停止留下的，重試或下次啟動時清掉
- **更新**：在 MR 的 `checkout`、`clone` 時與 [push 成功後](#push) fetch
    - 以[隔離的 git 設定](#checkout)、token 帶在環境變數
    - `+refs/heads/*:refs/heads/*`，MR 另加 `refs/merge-requests/<iid>/head`
    - 帶 `--prune`：上游已刪除的分支 ref 先刪除，只刪 ref，物件保留
    - 上游刪除 `feature` 後再推 `feature/x`，不會因 ref 的目錄、檔案衝突而失敗
    - 同一個 mirror 以 mutex 序列化，不同專案可同時
- **中斷後的清理**：每次使用前 (持有同一個 mutex) 刪除上次中斷的 git 留下的 `objects/pack/tmp_*`、`.tmp-*`、`tmp_obj_*`、`*.lock`、`packed-refs.new`，不跟隨 symlink
- **整理**：MR 的 fetch 後刪除已不是開啟中的 MR 的 `refs/merge-requests/<iid>/head` (只刪 ref；清單取得失敗或超過上限時不刪)
    - loose object ≥ 5000 或 pack ≥ 30 時，交付後在背景 `repack -a -d --keep-unreachable`，持有同一個 mutex；物件不刪除
- **驗證**：fetch 後，MR 的 `refs/merge-requests/<iid>/head` 或 clone 的 `refs/heads/<預設分支>` 必須等於 GitLab 回報的 SHA

## checkout

- **目的地**：`CONTEXT.md` 在 `<agent>/gitlab/<group>/<project>/-/<mr|issue>-<iid>/`
    - `-` 不會是 GitLab 的名稱，與其他專案的路徑不撞名
    - 不清空
    - 移除前一次的 `DISCUSSION.md`、`CONTEXT-untrusted.md`
    - repo 在 `repo` 參數的路徑，是 agent 資料夾內的相對路徑
    - 路徑每段英數與 `._-`、不以 `.` 開頭、不可是 `..`，合計 ≤ 512
    - 從 `/workspace` 起逐層以 fd 開啟 `O_NOFOLLOW|O_DIRECTORY`，symlink 或非目錄就拒絕
    - 不存在時逐層建立
    - 之後的建立、寫入、刪除都相對於已開啟的目錄 `/proc/self/fd/<n>/<名稱>`
    - 不再以路徑字串解析上層
- **建立**：路徑不存在時，在私有 tmpfs 的 `repo-<sha256(agent, 路徑)>` `git init`
    - `objects/info/alternates` 寫入一行 `/mirrors/<id>.git/objects`
    - `origin` 設為 `/mirrors/<id>.git`
    - fetch：`+refs/heads/*:refs/remotes/origin/*`、`+refs/merge-requests/*/head:refs/remotes/origin/merge-requests/*`
    - `fetch.prune=true`：agent 自己 `git fetch origin` 時，也刪除 mirror 已刪除的分支
    - agent 的 `git fetch origin` 經 `git-remote-uran` 先以 `fetch_repo` 更新 mirror；`clone` 的權限不是允許時只讀目前的 mirror
    - 從 mirror fetch、sparse-checkout，以 detached checkout 目標 commit
    - `origin/HEAD` 指向目標分支
    - 再複製到目的地同一層的 `.uran-partial-<雜湊>`，完成後才改名：途中被強制結束不會留下像是完整的 repo，殘留的暫存目錄在下次交付同一個路徑時刪除
    - 上層的 fd 在 fetch 前開啟並持有
    - 每個目錄 `mkdir` 後以 fd 開啟，每個檔案 `O_CREAT|O_EXCL`
    - 不覆寫既有的、不跟隨 symlink
    - 中途失敗時移除這次建立的
- **已存在**：只接受同一個專案的 uran repo
    - `.git`、`objects`、`objects/info` 是目錄
    - `.git/config` ≤ 64 KiB，`[remote "origin"]` 恰好一個 `url` 且等於 `/mirrors/<id>.git`
    - `alternates` 恰為那一行
    - 符合時工作目錄與 ref 都不動，只更新 mirror 與 `.git/info/sparse-checkout`
    - 原因：新 commit 可能有新的 Claude 設定路徑
    - 既有清單的精確排除保留、只加不減，其他行捨棄後重新產生
    - 以 fd 讀取，symlink、非一般檔案、超過 16 MiB 時拒絕
    - 回 `created: false`，`CONTEXT.md` 提示 `git fetch origin`
    - mirror 更新前後各檢查一次
    - sparse-checkout 被關掉，或工作目錄出現排除的 Claude 設定時拒絕，請改用新路徑
    - 其他一律拒絕：一般目錄、空目錄、其他專案、檔案、symlink
    - 只解析檔案，不在 agent 的 repo 執行 git
- **repo 網址**：GitLab 回報的 `http_url_to_repo` 必須在設定的 GitLab 之下
    - token 不會送到其他 host
- **git**：不讀系統與全域設定
    - 只允許 https
    - 從 mirror fetch 時另允許本機路徑
    - 不跟隨 redirect、停用 LFS filter
    - `core.hooksPath=/dev/null`、`transfer.fsckObjects`、`core.symlinks=false`、`gc.auto=0`、`maintenance.auto=false`
- **憑證**：只在 git 程序的環境變數
    - `.git/config` 不含任何憑證
- **驗證**：HEAD 必須等於 GitLab 回報的 SHA：MR head 或預設分支
- **repo 的 Claude 設定**：`keep_repo_claude` 以外的層，以 non-cone 的 sparse-checkout 排除
    - `keep_repo_claude` 是 core 的 `gitlab.repo_claude.keep`，預設保留 `claude_md`、`claude_rules`
    - `claude_md` 層：`CLAUDE.md`、`CLAUDE.local.md`
    - `claude_rules` 層：`.claude/rules/`，只有這個資料夾；`.claude/` 底下的其他項目仍排除
    - `claude_dir` 層：整個 `.claude/`
    - `mcp` 層：`.mcp.json`、`.claude.json`
    - 名稱不分大小寫，並比照 Unicode case folding：`ſ` 視為 `s`
    - 因為 workspace 可能在不分大小寫的檔案系統，像 macOS
    - 通用規則以字元類別比對大小寫
    - 另逐一列出屬於排除層的路徑：精確清單
    - 範圍是這次交付的 commit 與 mirror 中每個分支、MR head 的 tree
    - agent 的 repo 會 fetch 這些 ref
    - 以一個 `git cat-file --batch` 讀 tree 物件，同一個 tree 只讀一次
    - 上限 100 萬個 tree、500 萬個項目、10 萬條路徑，超過時拒絕
    - 歷史中的 commit 不列，成本隨歷史長度增加，只有通用規則
    - 含換行的路徑拒絕
    - checkout 後再刪一次工作目錄中殘留的：第二道防線
- `CONTEXT.md`：網址、建立者、狀態、目標分支
    - 標題與描述：建立者可信 (觸發者或信任的使用者)，且沒有不可信的人改過
    - 依系統紀錄判斷，討論串超過分頁上限時視為改過
    - 系統紀錄只列類型
    - 觸發者 @bot 的留言，標示觸發的那則 (信任的使用者 @bot 的留言不放，在 `DISCUSSION.md`)
    - diff stat
    - repo 任何一層的 `.gitattributes` 有 `filter=lfs` 時，提示 LFS 的檔案只是 pointer、不要修改 (只是固定的提示，不含 repo 的內容)
    - commit 只列數量：message 的作者與 email 可偽造
    - repo 內仍可用 `git log` 查看
- `SINKS.md`：自動靜態掃描 MR 新增與修改的行的結果，見[靜態掃描](#靜態掃描)
- `DISCUSSION.md`、`CONTEXT-untrusted.md`：由 `fetch_discussion` 寫入
    - `DISCUSSION.md`：觸發者沒有 @bot 的留言與信任的使用者的留言 (含 @bot 的)，是背景、只當參考
    - `CONTEXT-untrusted.md`：只在 `include_untrusted` 時寫
    - `CONTEXT-untrusted.md` 放不是觸發者或信任的使用者寫的內容，逐則標示
    - 建立者不受信任時的標題與描述、commit message 也放在 `CONTEXT-untrusted.md`
    - `CONTEXT-untrusted.md` 開頭警告是不可信內容
- **Issue 的 internal note**：三個檔案都不寫入，只寫略過的則數
    - 觸發的 thread 是 internal 時保留整個 thread；公開的 thread 內只保留觸發的那則
- **順序**：留言依時間由舊到新，超過總量時先略過較舊的
- **標記**：GitLab 使用者寫的內容以隨機標記包住
    - 內容中的同名標記先移除
    - 截斷描述與留言

## push

- **agent 的 repo**：路徑每一層是目錄，不是 symlink
    - `.git` 是目錄，不是 gitfile
    - 沒有 `http-alternates`、`commondir`
    - `objects/info` 存在時必須是目錄
    - `objects/info/alternates` 只接受一般檔案，≤ 4 KiB、UTF-8
    - 內容恰為一行 `/mirrors/<id>.git/objects`，可有一個結尾換行
    - `<id>` 為 1..=20 位數、不以 0 開頭、等於推送的專案
    - `/mirrors/<id>.git/objects` 的每一層都是目錄，不是 symlink
    - 該 mirror 沒有自己的 alternates、`http-alternates`、`commondir`：git 會遞迴讀取
    - fetch 前後各檢查一次
- **讀取**：從不在 agent 的 repo 執行 git
    - 在私有 tmpfs 建新 repo，以 `file://` fetch agent 的分支
    - 對方只執行 `git-upload-pack`，不跑 hook
    - 我們的 `-c` 設定以 command scope 傳下去，蓋過對方的 repo 設定，如 hooksPath、fsmonitor
    - 不帶 token
    - 新 repo 以 alternates 借用專案的 mirror (要是 oberon 建立的、沒有自己的 alternates)，從 GitLab 只下載 mirror 沒有的物件；基準的 ref 照樣從 GitLab 取得，檢查的範圍不變
    - 沒有可借用的 mirror 時下載預設分支的整個歷史，要放得進 tmpfs (2 GB)
- **分支**：合法的 ref、不是預設分支；新分支不限名稱
    - 以 `branch_prefix` 或 `extra_branch_prefixes` 任一個開頭 (前綴之後至少一個字元)，或 GitLab 上仍是 uran 最後推上的 commit 的既有分支，視為 uran 的，直接推
    - 其他既有分支是別人的：core 沒帶 `allow_foreign` 時回報 `needs_approval` 的 `foreign`
    - 已存在的分支受保護時一律拒絕
    - 依 `GET /repository/branches/:branch` 的 `protected`，Developer 讀得到
    - 沒有欄位時視為受保護
    - 不讀受保護分支的設定清單：那需要 Maintainer 權限
    - 新分支符合受保護的 pattern 時，由 GitLab 依權限判斷
    - 分支有別人開的開啟中 MR 時，不論前綴都是別人的，另外要求：
    - 來源分支必須在同一個專案
    - `source_project_id` 明確是其他專案 (fork) 的 MR 不算：只是同名，push 到這個專案不會更新它；`create_mr` 也一樣
    - `source_project_id` 缺少、`null` 或 0 (例如 fork 已刪除) 時判斷不出來，拒絕，fail closed
    - 作者名稱合法、不是預設分支
    - 只能 fast-forward，不可 force push
- **內容**：既有分支必須是祖先
    - 例外：分支符合 `force_push_branches`
    - 沒帶 `allow_force` 時回報 `needs_approval` 的 `force`
    - force 時，比對與掃描的基準改為預設分支
    - 被覆蓋的 commit 與核准時的 `expect_replaces` 不同就拒絕
    - 超過 50 個 commit 或 50 MB 新物件時回報 `needs_approval`，上限見[協定](protocol.md#請求)
    - 新增的行與 commit 物件不可含秘密或 key 形狀：最終差異、每個 commit 的差異 (merge 以第一個 parent 為準)、每個 commit 的訊息與所有 header (含作者、committer) 都掃描
        - `merge_own_only` 時不掃 merge 進來、從 GitLab 的分支走得到的 commit 與最終差異；第一個 parent 以外都在 GitLab 上的 merge commit，對每個 parent 各掃一次差異，只取都有的行 (不用 combined diff：它略過二進位檔)。併入 agent 自己的 commit 時照常整個掃
        - 判斷是否在 GitLab 上只看剛 fetch 的 ref：先看預設分支，有認不出來的 parent 時再 fetch 所有分支 (失敗時當作不在)
        - commit 物件掃原始 bytes (`git cat-file --batch`)，另掃 git 依 `encoding` 轉成 UTF-8 的訊息與作者
        - 宣告 UTF-8 以外的 `encoding`，或有讀不懂的 header 的 commit 不能確定掃得完整：沒有命中時回報 `needs_approval` 的 `unscannable`
    - 新增的路徑 (含空檔、空目錄) 與 GitLab 上還沒有的分支名稱不可含已設定的秘密；不看 key 形狀 (以 `-` 連接的長檔名會誤擋)，既有目錄的名稱不算
    - 中間 commit 加入又刪除的秘密也擋下 (會留在推上去的歷史)；`link_repo` 或空專案的第一次 push 掃描整段歷史
    - `secrets` 為 `ask`、`notify` 時，已設定的秘密不直接擋下：整個掃完後回報所有命中的識別與位置，等核准或照常推送；分支名稱、掃描不完整、命中 10,000 處以上仍擋下
    - 擋下或等核准時回報每處的位置、類別與是否為 merge commit (合計最多 20 處，不含內容)，core 據此告訴 agent 與管理者
    - 以串流逐批掃描 (不整份載入記憶體)：單行超過 64 MiB 或合計超過 4 GiB 時拒絕
    - 推上去的每個 commit 中 Git LFS 管理的變更檔案 (`git check-attr --source=<該 commit> filter` 為 `lfs`，含子目錄的 `.gitattributes` 與巨集) 必須是 LFS pointer (spec v1，≤ 1024 bytes) 或空檔，否則拒絕：oberon 不上傳 LFS 物件 (中間 commit 放進原始內容也會留在歷史)；用到 LFS 的 commit 變更的路徑不是 UTF-8 時拒絕
    - 刪除的檔案不檢查；超過 2000 個時拒絕
    - 如 `sk-ant-`、`glpat-`、`ghp_`、`github_pat_`、AWS、私鑰
- **秘密比對**：core 交付指紋，oberon 不知道秘密本身
    - 每個秘密的原文、hex、base64 (含接在 `user:` 後面的寫法)，各有長度、rolling hash 與 sha256
    - 像亂數的 token 另有片段的指紋：連續 20 個字元以上就算。連線字串與一般密碼只比對整串
    - 指紋合計最多 6000 筆：秘密太多時 core 少給片段，整串的一定給
    - 每個位置先比 rolling hash，再比 sha256
- **CI**：改到下列檔案時不 push，回報 `needs_approval`
    - `.gitlab-ci.yml`、`*.gitlab-ci.yml`、`*.gitlab-ci.yaml`、`.gitlab/`
    - 專案自訂的設定檔 `ci_config_path`
    - 根設定的新舊版本以 `local:` 引用的檔案
    - 根設定有 `include` 時，任何 `.yml`、`.yaml` 都算，fail closed
    - 預設和 GitLab 上的這個分支 (新分支與 force push 為預設分支最新的 commit) 比對；`ci_merge_base` 時和預設分支的 merge base 比對
        - 既有分支：和它自己比對；這次併入預設分支時，不算與 merge base 相同、分支自己也沒改過的檔案
        - 分支自己改過：與它和預設分支原本的 merge base 不同；併入時換成預設分支的版本仍算
        - 沒有共同祖先或不只一個 merge base 時照預設
    - core 取得使用者核准或設定為自動核准後，帶 `allow_ci` 與核准時的 `expect_head` 再呼叫
- **推送**：token 只在 push 的 git 環境變數
    - refspec 不帶 `+`
    - force 只用 `--force-with-lease=refs/heads/<分支>:<剛 fetch 到的 commit>`
    - 期間有人 push 時，GitLab 拒絕
- **推送後**：push 成功或 GitLab 已是這個 commit 時同步，失敗只記 log，不影響結果
    - mirror 已存在時，持 mirror 的 lock 從 GitLab fetch `refs/heads/<分支>`；不存在時不建立
    - agent repo 的 `refs/remotes/origin/<分支>` 寫成推上去的 commit，不執行 git
    - 從 workspace 起逐層以 fd 開啟，任何一層是 symlink 即失敗；`.git`、`.git/refs` 必須已是目錄
    - 以 `<分支>.lock` 寫好再改名；lock 已存在 (git 正在更新) 時不寫；ref 是 symlink 時只取代連結

## 靜態掃描

checkout MR 與 push 時，`src/sinks.rs` 以 `uran-sinks` 掃描新增與修改的行。使用者看到的行為見[自動掃描](../../../docs/code-analysis.md#自動掃描)。

```
git diff-tree ─ 變更的檔案與行 ─┐
git cat-file ─ 原始內容 ─▶ /tmp 的私有目錄 ─▶ uran-sinks (另一個程序) ─▶ 類別、檔名、行號
```

- **程式與規則**：ast-grep 在 image 內 (`/opt/uran/bin`)；`uran-sinks` 與規則由 compose 唯讀掛在 `/opt/uran/sinks`，和 agent 容器用同一份
- **輸入**：直接讀 blob，不 checkout。`.gitattributes` 的轉換不生效；symlink、submodule 與檔名含控制字元的不掃，算進 `unscanned`
- **掃描程序**：不繼承環境變數，限制時間、記憶體、輸出與暫存檔的大小，一次只掃一個；逾時停掉整個 process group
- **oberon 的記憶體**：所有子指令啟動時先設 `PR_SET_DUMPABLE = 0`，做不到就不啟動。同 uid 的程序讀不到 token
- **失敗**：回報原因，不影響 checkout 與 push

## GitHub

oberon-github 容器的 `oberon serve-github`。mirror、checkout、push 的流程與上面相同，由 `RepoHost` 換掉 GitLab 與 GitHub 不同的部分。系統層級的設計見 [docs/architecture.md](../../../docs/architecture.md#github-connector-oberon-github)。

- **認證**：core 每個請求附上 JWT。oberon 以它查 App 在那個 repo 的 installation，再換 installation token
    - token 指定恰好一個 repo，權限依用途：

    | 用途 | 權限 (都含 Metadata 讀取) |
    |---|---|
    | clone、fetch、查詢 | Contents 讀、Pull requests 讀 |
    | push | Contents 寫 |
    | push 改到 `.github/workflows/`，且已核准 | Contents 寫、Workflows 寫 |
    | 開 PR | Contents 讀、Pull requests 寫 |

    - JWT 與 token 只在記憶體，請求結束即丟棄；不寫 log、不出現在錯誤訊息
    - git 以環境變數的 `http.extraHeader` 傳送，只送到這個 repo 的網址
- **repo 的身分**：core 送來專案 id 與 `owner/repo`，取得 repo 後以 id 核對
    - 不跟隨 redirect：改名或轉移後要重新登記
    - 每次都重新檢查範圍與是否公開；回應沒有寫明時視為公開
- **受保護的分支**：branch protection，或套用到這個分支的 ruleset 有限制推送的規則
    - 只檢查內容的規則 (例如 commit 訊息的格式) 不算，由 GitHub 自己拒絕
    - 不認得的規則視為受保護
- **CI 設定**：`.github/workflows/`、`.github/actions/`，與 workflow 以 `uses: ./<路徑>` 引用的整個目錄
    - 推送前後的版本引用的都算
    - 讀不懂引用的寫法，或設定檔超過 200 個時，所有 `action.yml` 所在的目錄都算
- **開 PR**：App 已從這個分支開過同一個目標的 PR 時回傳既有的；別人從這個分支開過時拒絕

## GitLab API 的限流與重試

| 回應 | 處理 |
|---|---|
| 429 | 任何 method 都重試 (GitLab 在處理前拒絕) |
| 502、503、504 | 只重試 GET、HEAD、PUT、DELETE；POST 與送出 draft (`PUT …/publish`) 可能已處理 (留言、建立 MR、公開 draft)，不重試，錯誤標示 `may have been applied` |
| 寫入的結果不明 | 請求送出後逾時或中斷、其他 5xx、回應讀不完或格式不對：不重試，錯誤標示 `may have been applied` |
| 重試後的 404 | 送出 draft 在 429 之後、其他寫入在 5xx 之後重試得到 404：可能已處理，錯誤標示 `may have been applied`；刪除 draft 時視為已刪除 |
| 等待 | 依 `Retry-After` (秒)，沒有時 1、2 秒；最多重試 2 次、合計 5 秒 |
| 總期限 | 寫入的控制請求 (`comment`、`review`、`draft_publish` 等) 內所有 API 呼叫的請求 (每次最多 30 秒) 與等待合計 45 秒，其他的每次呼叫 45 秒；小於 core 的留言逾時 60 秒 |
| 回應大小 | 一個 JSON 回應最多 64 MiB，超過時錯誤 |
| | 期限到時中止請求、不再重試：core 放棄等待後，oberon 不會再送出 |
| 超過上限 | 錯誤訊息標示 `retryable` 與 `Retry-After` |
| 確定沒送出 | 錯誤以 `not sent: ` 開頭：429、送出前期限已到、連線沒建立 (connection refused 等)、讀取 (GET、HEAD) 的失敗；寫入在 5xx 後重試過的不算 |
| 其他 | 不重試，訊息只有 HTTP 狀態 |

## GitLab API 呼叫的紀錄

oberon 把每個 API 請求記在記憶體的佇列，含失敗與分頁，每 5 秒以 [`api` 事件](protocol.md#gitlab-api-呼叫-api) 交給 core。欄位與上限見該節。不記 body、header 與 token。

## 讀取 skill 的檔案

`repo_files` (`src/files.rs`)：加入 GitLab 的 skill、plugin 時，讀出一個 commit 底下某個路徑的檔案。

1. 在 `OBERON_STAGE` 建立暫存的 bare repo，沿用[隔離的 git 設定](#checkout)；token 只在環境變數，不寫入 `.git/config`
2. `git fetch --depth 1 --filter=blob:none` 指定的 commit：只有 tree，沒有檔案內容
3. `ls-tree` 列出路徑底下的檔案，以與 [github-fetch](#github-fetch) 相同的規則檢查；不符時不下載內容
4. 一次 `git fetch` 取得這些檔案的內容，再檢查大小，讀進記憶體後刪除暫存的 repo

- **請求數與檔案數無關**：不受 GitLab API 的限流
- **GitLab 不支援 filter 時**：第 2 步會取得整個 commit 的內容，結果相同
- **暫存空間**：第 2 步最多 768 MiB，第 4 步最多 72 MiB，超過時中止下載
- **重試**：GitLab 回 429、502、503、504 時，等 2、10、30、60 秒後再試
- **期限**：合計 570 秒，含重試

## github-fetch

github-fetch 容器的一次性子指令 `oberon github-fetch <owner>/<repo>@<commit SHA>[/<路徑>]` 或 `<owner>/<repo>:<分支或 tag>[/<路徑>]` (`src/github.rs`)。系統層級的設計見 [docs/architecture.md](../../../docs/architecture.md#claude-設定的-github-來源-github-fetch)。

```
github.com ◀─ egress-github-fetch (只放行 github.com) ◀─ github-fetch ─▶ /out (~/.uran/github/<隨機>/)
```

- **啟動**：core 以 `compose --profile github-fetch run --rm github-fetch <spec>` 執行，結束即移除
    - 不持有 token、沒有控制通道；不掛 workspace 與 mirror
    - 可寫的只有 `/out` (`OBERON_GITHUB_OUT`) 與 tmpfs 的 git 暫存區 `/tmp/github` (`OBERON_GITHUB_WORK`，結束時刪除)
- **spec**：owner：英數與 `-`，1..=39 字元，不以 `-` 開頭或結尾
    - repo：英數與 `._-`，1..=100 字元，不以 `.` 開頭
    - `@`：完整的 40 位小寫 hex commit
    - `:`：分支或 tag (與路徑同一串，空白或 `HEAD` 為預設分支)；`git ls-remote -- <url> HEAD refs/heads/* refs/tags/*` (最多 100,000 筆) 後由長到短比對，分支優先於 tag，annotated tag 取 `^{}`；第一段是 40 位小寫 hex 時直接使用，之後同 `@`
    - 路徑：每段非空、不是 `.`、`..`，不含 `\`、控制、bidi、零寬字元，最多 1024 bytes、32 層
- **取得**：由 `https://github.com/<owner>/<repo>.git` 取得，與加入 GitLab 的來源共用 (`src/files.rs`)，沿用 [隔離的 git 設定](#checkout)
    - 先以 `fetch --depth 1 --filter=blob:none` 取得指定 commit 的清單，檢查後才一次下載路徑底下的內容；大 repo 也只下載需要的檔案
    - 寫出前以實際的大小再檢查一次：任何一項不符就什麼都不寫
- **拒絕**：symlink、submodule、其他非一般檔案
    - 非 UTF-8 或不安全的路徑、只差大小寫的路徑 (APFS 不分大小寫)、檔案與資料夾同名
    - 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、32 層；路徑底下沒有檔案
- **寫出**：`/out` 必須是已存在的空目錄、不是 symlink
    - 只建立新檔 (`O_NOFOLLOW`、`create_new`)，途中每一層都必須是自己建立的目錄
    - 保留可執行位元 (0755)，其他 0644
    - 路徑指向單一檔案時只寫出該檔名
- **結果**：成功時 stdout 印 `{"files":N,"bytes":N,"sha":"<commit>","path":"<路徑>"}`；core 檢查 `sha` 與 `path`，`@` 時 `sha` 必須與請求相同
    - 內容不檢查：core 列出內容、經使用者確認才寫入 Claude 設定

## 已知限制

- **分支名稱**：只處理 ASCII 英數與 `-_./` 的名稱 (`valid_branch`)：預設分支、MR 的目標分支、要 push 的分支是其他名稱 (例如含 `+`、`#`、`@` 或中文) 時拒絕，錯誤附上名稱
- **檔名**：checkout 的檔名必須是 UTF-8，錯誤附上跳脫後的路徑
- **不分大小寫的主機檔案系統** (macOS 預設)：只差大小寫的分支或檔案不能 checkout、clone，錯誤列出名稱
- **submodule**：只取分支可達的 commit，只有 tag 可達的略過 (留下空目錄，git 不視為刪除)；repo 已存在時補的是 GitLab 目前 HEAD 記錄的 commit，工作目錄在別的 commit 時 `git status` 可能顯示 submodule 已變更
- **checkout 的時間**：fetch 與 checkout 工作目錄合計約 540 秒 (工作目錄至少 60 秒)
- **merge commit 的掃描**：差異以第一個 parent 為準，把預設分支併入舊的分支時，併入的內容也算這次的變更：其中有 key 形狀或 LFS 原始檔時擋下，改用 rebase
- **push 時 agent repo 的路徑競態**：fetch 前後都檢查，但 agent 可在 fetch 期間換掉再換回
    - 最壞讓 oberon 讀到 workspace 內其他 repo 的物件
    - 且只會被推到 bot 自己的分支，仍經秘密與 CI 檢查
- **checkout、clone 時 repo 路徑的競態**：寫入一律經 fd 逐層開啟，檢查後被換成 symlink 不會被跟隨
    - 寫不到 `/mirrors` 與 workspace 外
    - agent 把已開啟的目錄改名到 workspace 內別處時，寫入跟著那個目錄
    - agent 共用 uid，本來就互相可寫

其他見 [docs/security.md](../../../docs/security.md#已知風險)，包括 `reviewed` 清除殘留 draft 的影響。
