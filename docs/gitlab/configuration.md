# GitLab 設定

`settings.toml` 中 `gitlab.*` 的設定鍵與 oberon 容器。其他設定見 [configuration.md](../configuration.md)。

執行中的 core daemon 以「套用中的設定」與「目前存檔的設定」中較嚴格的一方處理請求：

| 變更 | 生效 |
|---|---|
| 收緊：關閉 `enabled`、`allow.*`、`allow_untrusted_creators`；移除觸發者、信任的使用者、範圍；加入排除；`approval.*` 改回 `ask`；`force_push`、`comment_any`、`label_any`、`read_mr_out_of_scope`、`large_mr`、`push_foreign`、`push_key_shapes`、`push_secrets`、`comment_filters`、`read.job_logs`、`read.images` 變嚴；`read.exclude_jobs` 增加；移除 `push_ci_merge_base`、`push_merge_own_only` 的專案；`max_changed_files` 變小；開啟 `mr.comment_draft`；`comment_visibility` 改回 `internal` | 存檔後立即生效：新任務、已排入與進行中的任務 (claim、checkout、留言、push) 都依新的設定檢查，不再符合的任務留在佇列 |
| 改變 `url` | 立即停止處理 GitLab，下次 `uran start` 重啟 core daemon 並以新的值啟動 |
| 放寬與其他欄位 (含 `repo_claude.keep` 移除項目) | 下次 `uran start` 生效，不重啟 core daemon；執行中的回合之後的操作也依新的設定 |
| 設定讀不到 | 停止處理 GitLab |

- `gitlab.enabled` (預設 `false`)：為 `true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon
    - 停用或移除 token 後，下次 `uran start` 移除這兩個容器
    - 開啟需 `--yes`
- `gitlab.url` (預設 無)：`https://host[:port]`，host 小寫
    - 不含路徑、帳密、query
    - 改變需 `--yes`
- `gitlab.bot_username` (預設 無)：bot 帳號
    - 改變需 `--yes`
- `gitlab.trigger_users` (預設 無，沒有人能觸發)：觸發者，最多 100
    - 他們的 @bot、觸發 label、指定 reviewer、指派會建任務或併入既有的任務
    - 只有他們 @bot 的留言是對 agent 說的話
    - 他們寫的內容也視為可信 (同 `trusted_users`)
    - 加人需 `--yes`
    - bot 帳號也依名單判斷
    - `bot_username` 在名單內時，agent 開的 MR 指定 bot 審查、或 bot 加的觸發 label 就成為新任務
    - [Claude 訂閱的觸發者限制](../tasks.md#claude-訂閱的觸發者限制)只算這份名單
- `gitlab.trusted_users` (預設 無)：信任的使用者，最多 100
    - 寫的內容可信：建立的 MR、Issue 不標為 untrusted，留言放進 `DISCUSSION.md`
    - 只當參考，不是指示：@bot 的留言也不是對 agent 說的話，不能觸發任務
    - 加人需 `--yes`
- `gitlab.mr.trigger_users`、`gitlab.issue.trigger_users`、`gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` (預設 未設定)：最多 100
    - 有設定時這一類完全以它取代全域的同名名單
    - `unset` 後回到全域名單
    - 空字串表示這一類沒有人 (觸發者為空時這一類沒有人能觸發)
    - 實際名單多了人需 `--yes`，unset 後變大也算
    - 以 Claude 訂閱 (OAuth) 執行時，三個名單合起來 (不含 bot) 只能有一人，否則停止處理 GitLab 任務：[規則](../tasks.md#claude-訂閱的觸發者限制)
- `gitlab.projects`、`gitlab.groups` (預設 無)：bot 管的範圍，各最多 100
    - 專案為路徑或 id，群組含子群組
    - 路徑可以有 `.` 開頭的區段 (`group/.github`)；`.`、`..`、`.git` 不行。agent 資料夾中的預設路徑在這種區段前加 `-` (`gitlab/group/-.github/-/repo`)
    - MR、Issue、clone、push、開 MR 都只限範圍內
    - core 與 oberon 都檢查
    - 新增項目需 `--yes`
- `gitlab.exclude.projects`、`gitlab.exclude.groups` (預設 無)：排除的專案與群組，各最多 100，格式同範圍
    - 優先於範圍，core 與 oberon 都檢查
    - 所有能力都適用：輪詢、checkout、clone、push、`read_mr` 等
    - 移除項目會讓範圍變大，需 `--yes`
- `gitlab.read_mr_out_of_scope` (預設 `ask`)：`read_mr` 讀範圍外的 MR：bot 看得到、未被排除的
    - `ask`：每個 MR 每個任務核准一次，核准動作 `read mr`
    - `deny`：拒絕
    - 改為 `ask` 需 `--yes`
- `gitlab.since` (預設 第一次啟用時自動寫入)：例：`2026-11-27T00:00:00.000Z`
    - 之前建立的 To-Do、加上的 label 不處理
- `gitlab.poll_interval` (預設 `60`)：輪詢間隔，60..3600 秒
- `gitlab.mirror_retention_days` (預設 `30`)：沒有 repo 使用、超過這麼多天沒有 fetch 的 mirror，daemon 自動刪除，0..3650，`0` 為不自動刪除 ([mirror](#agent-的-repo))；也用於 GitHub 的 mirror
- `gitlab.branch_prefix` (預設 `uran/`)：這個前綴或 `gitlab.extra_branch_prefixes` 開頭的既有分支視為 uran 的，可直接推
    - 小寫，以 `/` 或 `-` 結尾；改變需 `--yes`
    - 例外是別人開的 MR 的來源分支
    - 不限制新分支的名稱；其他既有分支依 `gitlab.push_foreign`，見 [push 的分支](README.md#push-的分支)
- `gitlab.extra_branch_prefixes` (預設 空)：另外視為 uran 的分支前綴，例：`fix/`、`feat-`
    - 最多 10 個，不可重複
    - 增加需 `--yes`
    - 規則同 `branch_prefix`
- `gitlab.comment_visibility` (預設 `internal`)：`internal`：只有專案成員看得到的 internal note
    - `public`：需 `--yes`，下次 `uran start` 生效
    - `uran status` 顯示目前的設定
    - 觸發的 thread 是 internal 時，回覆與新的 thread 都是 internal
- `gitlab.comment_prefix` (預設 空)：agent 的留言與回覆、送出審查的總結、MR 描述之前加上的文字，以空行分隔；空白時不加任何文字
    - 例：`<sub>此內容由 {agent} 產生。</sub>`；`{agent}` 換成 Agent 名稱
    - 清洗 agent 的內容之後才加上，不改寫；改以留言清洗的規則檢查，不合時拒絕
    - 一行、最多 255 字，不可有控制字元與隱藏字元
    - 開頭 (略過空白) 不可是 `/`：GitLab 會當成 quick action
    - 不可有 @mention (`@all` 等；`@` 前面要是 ASCII 英數或 `_`，`{agent}` 後面不可接 `@`)、`&`、圖片與影音嵌入 (`![`)
    - HTML 只限不帶屬性的 `<sub>`、`<sup>`、`<b>`、`<i>`、`<em>`、`<strong>`、`<small>`、`<br>`
    - bot 的固定通知與 internal 時送出審查的固定文字不加
    - 下次 `uran start` 生效
- `gitlab.comment_suffix` (預設 空)：加在上述內容之後，規則同 `comment_prefix`
    - 空白時 MR 描述仍以 `---` 與「由 uran agent 產生」結尾
- `gitlab.state_labels` (預設 `true`)：以 `agent::queued`、`awaiting-approval`、`reviewing`、`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped` 顯示狀態
    - MR 用 `reviewing`，Issue 用 `working`
    - 換狀態時移除其他 `agent::` label
    - 任務的核准被拒絕或逾期、沒有其他等待中的時，由 `awaiting-approval` 改回處理中
    - 任務無法開始時標 `needs-human`
- `gitlab.allow.review_mr`、`process_issue` (預設 `true`)：處理 MR、處理 Issue 的任務
- **操作的權限**：每個操作為「允許、詢問、拒絕」三態，WebUI 的「設定 → 權限」直接切換；設定檔以兩個鍵表示
    - `gitlab.allow.<操作>` (預設 `true`)：`false` 為拒絕
    - `gitlab.approval.<操作>`：`auto` 為允許，`ask` 為詢問 (每次 `uran approval approve` 或 WebUI 核准)
    - 詢問的核准綁定 agent、任務與參數；agent 帶 `approval_id` 重試同一個呼叫，參數不同時拒絕
    - 同時等待核准的詢問最多 20 個

| 操作 | 內容 | 預設 |
|---|---|---|
| `clone` | clone 範圍內的 repo (含 submodule) | 允許 |
| `push` | push 到登記的 repo；也用於 `link_repo` | 允許 |
| `create_mr` | 開 MR (需要 `push`) | 允許 |
| `comment` | 任務內的留言 (含行內、回覆、`review` 的要求修改與 Reviewed、解決 thread) | 允許 |
| `issue_update` | Issue 的 label、關閉與重新開啟 | 允許 |
| `claim` | 接手不是指定給自己的任務 (`claim_task`、`request_related_mrs`) | 允許 |
| `mr_update` | 設定 MR 的 reviewer (只限觸發者、信任的使用者與 bot)；詢問時改為[送出前審核](../web/reviews.md) | 詢問 |
| `approve` | approve、unapprove MR | 詢問 |
| `merge` | 合併範圍內的 MR (不需 claim；GitLab 認定可以合併時才會合併)。合併後收不回 | 詢問 |
| `push_ci` | push 改到 CI 設定 (開關跟著 `push`) | 詢問 |
| `pipeline` | 重跑 MR 的 pipeline 或觸發新的 ([`run_pipeline`](../mcp-tools.md#gitlab)) | 詢問 |

- 推到專案的預設分支一律拒絕，不受權限影響
- 放寬 (拒絕 → 詢問 → 允許) 需 `--yes`；WebUI 直接改，稽核記 `loosening: true`
- 從舊版升級時，舊值比新預設嚴的保留 (例如原本 `allow.approve = false` 仍為拒絕)
- `gitlab.mr.comments`、`gitlab.issue.comments` (預設 `ask`)：Agent 在 MR、Issue 的留言，含任務內與任務外的
    - `ask`：先存下，你在 WebUI [審核](../web/reviews.md)後才送出，不再另外核准；WebUI 沒有啟用又不在對話中時同 `allow`
    - `allow`：不審核，依 `comment` 的權限與 `gitlab.comment_any` 處理
    - `deny`：不能留言
    - 放寬需 `--yes`：`deny` → `ask` → `allow`；收緊立即生效
- `gitlab.comment_any` (預設 `ask`)：`comment_on`：對範圍內任一 MR、Issue 留言，不需 claim
    - `deny` 拒絕，`allow` 直接發出
    - `ask`：每則都要 `uran approval approve`
    - 核准綁定 agent、專案、iid 與清洗後的內容
    - 整則放進核准的摘要；放不下時寫明只顯示多少，核准前以 WebUI 或 `uran approval show` 看全文
    - 另需 `allow.comment` 與對應的 `review_mr`、`process_issue`
    - 放寬需 `--yes`：`deny` → `ask` → `allow`
- `gitlab.label_any` (預設 `ask`)：`label_on`：加或移除範圍內任一 MR、Issue 的 label，不需 claim
    - `deny` 拒絕，`allow` 直接送出
    - `ask`：先存下，你在 WebUI [審核](../web/reviews.md)後才送出；沒有地方可以審核時 `label_on` 每次都要 `uran approval approve`
    - 也用於 `issue_update` 改 label；沒有地方可以審核時依 `issue_update` 的權限
    - `mr_update` (MR)、`issue_update` (Issue) 為拒絕時，那一類一律不能改
- `gitlab.read.job_logs` (預設 `all`)：Agent 讀得到範圍內 MR 哪些 job 的 log
    - `all` 全部，`failed` 只有失敗的，`off` 不給讀
- `gitlab.read.exclude_jobs` (預設空白)：不給讀 log 的 job，填名稱或 stage，`*` 為萬用字元，不分大小寫，以 `,` 分隔，最多 100 個
    - 例：`deploy*,release`
    - 兩項只管 log：job 的名稱、狀態與測試報告照樣看得到
    - 放寬 (`off` → `failed` → `all`、移除一項排除) 需 `--yes`；收緊立即生效
- `gitlab.read.images` (預設 `trusted`)：Agent 看得到 MR、Issue 描述與留言中誰貼的圖片
    - `all` 所有人，`trusted` 觸發者與信任的使用者，`off` 不給讀
    - 不給讀的，文字中仍有標記，Agent 讀取時得到原因；要讓 Agent 看同事貼的圖，把同事加入 `gitlab.trusted_users`
    - 描述以建立者為準：GitLab 不提供是誰後來改的
    - 放寬 (`off` → `trusted` → `all`) 需 `--yes`；收緊立即生效
- `gitlab.mr.triggers` (預設 `reviewer mention`)：MR 的 To-Do 觸發，各自開關：`reviewer` 指定 bot 為 reviewer，`mention` 在 MR 或留言 @bot
- `gitlab.issue.triggers` (預設 `assignee mention`)：Issue 的 To-Do 觸發：`assignee` 指派給 bot，`mention` @bot
    - 以空白或 `,` 分隔，空字串為全部關閉：只剩觸發 label、`uran task add --mr`、`--issue` 與 WebUI 建立的任務
    - 開啟需 `--yes`，unset 恢復預設也算，關閉不需
    - 關閉的 To-Do 不建任務，log 記 `trigger_off`
    - 觸發只負責建立任務：由你指派、立即開始，或在對話中請 Agent 接手 (`list_tasks`、`claim_task`)
- `gitlab.mr.label`、`gitlab.issue.label` (預設 `ai-review`、`ai-task`)：觸發 label：範圍內開啟中、帶這個 label 的 MR 或 Issue 成為任務，不需 @bot
    - 空字串關閉，改名需 `--yes`
    - 最後一次加上 label 的人視為觸發者
    - 觸發者同樣要在 `trigger_users`、Developer 以上、晚於 `since`
    - 略過草稿 MR、帶 `skip-ai` 的、機密的 Issue
    - MR 的最新 commit 穩定 10 分鐘後才審，同一個 commit 只審一次
    - 每小時最多 20 個
- `gitlab.mr.allow_untrusted_creators`、`gitlab.issue.allow_untrusted_creators` (預設 `false`)：建立者不是觸發者或信任的使用者也處理，任務標為 untrusted
    - 開啟需 `--yes`
- `gitlab.mr.max_changed_files` (預設 `200`)：1..=1000，提高需 `--yes`
- `gitlab.mr.max_related` (預設 `5`)：`request_related_mrs` 一次最多幾個 MR，1..=20
    - 提高需 `--yes`
    - WebUI 直接改，稽核記 `loosening: true`
    - 每次請求仍需核准
- `gitlab.mr.reviewed_note` (預設 `true`)：`review` 的 `reviewed` 沒有可送的說明時，留下固定的「審查完成，詳見其他留言」
    - `false`：只設定 bot 的 reviewer 狀態，不留言；有說明且可以公開時照送
    - 只設定狀態後讀回確認；bot 不是 reviewer 或 GitLab 不支援時，結果附警告
    - `comment_draft` 也開啟時，`reviewed` 什麼都不做，結果附說明
    - 存檔後立即生效，不需 `--yes`
- `gitlab.mr.comment_draft` (預設 `false`)：agent 在 MR 上的 `comment`、`comment_on`、`review` 的 `request_changes` 存成 bot 的 draft note，不直接發出；`gitlab.mr.comments` 為審核時不適用
    - 前後綴與清洗照常；Issue 不受影響
    - 你在 WebUI 的任務面板檢視 (純文字)、全部送出或逐則刪除，都先確認、寫主機稽核
    - 全部送出只送清單上看過的 (最多 20 則)，檢視後才新增的不送
    - 任務取消、失敗或被新的 commit 取代時 draft 保留，不自動刪除
    - 清單標示不是本任務建立的 draft (別的任務、已結束、來源不明)，可以只送出本任務的；全部送出前列出這些 draft
    - 還沒送出的 draft 列在 WebUI 待辦的通知，連到最早那則所屬的任務
    - 直接在 GitLab 上送出或刪除的，daemon 每 2 分鐘對齊一次後不再列出；讀不到那個 MR 時 (例如已移出範圍) 維持原樣
    - 來源依任務事件 `comment (draft N)`、`review request_changes (draft N)` 判斷；`comment_on` 建立的與這個版本之前的為來源不明
    - draft note 沒有 internal：送出後是一般留言，看得到 MR 的人都看得到
    - `reviewed` 只送固定通知；還有 draft note 時拒絕，先送出或刪除
    - `reviewed` 只送出自己那一則 (單則 publish，不設 Reviewed 狀態)，並行新增的 draft 留給你
    - `propose_reply` 核准的回覆一律直接發出
    - 關閉需 `--yes`，WebUI 直接改，稽核記 `loosening: true`
    - 開啟存檔後立即生效，關閉下次 `uran start` 生效
- `gitlab.mr.large_mr` (預設 `ask`)：變更的檔案數超過上限時的處理
    - GitLab 的 `1000+` 或讀不懂的值視為超過
    - 所有觸發方式與 `request_related_mrs` 都套用
    - 相關 MR 的 `ask` 以該請求的核准確認
    - `skip`：不處理，標 `agent::skipped` 並回覆
    - `ask`：保留任務等 `uran approval approve`，標 `agent::awaiting-approval`
    - `ask` 的核准綁定當時的 commit，有新 commit 時重新確認
    - `ask` 被拒絕標 `agent::declined`、逾期標 `agent::expired`，都會回覆
    - `review`：照常處理，需 `--yes`
- `gitlab.approval.push_ci`、`gitlab.approval.approve` 設為 `auto` (允許) 時
    - push 只推剛檢查過的 commit，approve 綁定當下的 HEAD
    - 執行寫進 events 與主機稽核：`auto-approved …`
    - `uran status` 會顯示設為 `auto` 的關卡
- `gitlab.push_foreign` (預設 `ask`)：push 到不是 uran 建立的既有分支 (別人的分支或別人開的 MR)
    - uran 建立的分支：bot 以 `push` 建立、而且 GitLab 上的分支仍是 uran 最後推上的 commit (記在任務事件 `branch_head`)；之後有人推過、或刪掉後別人建立同名分支，都算別人的
    - `deny`：拒絕；`ask`：每次核准；`allow`：直接推
    - 一律只能 fast-forward；force push 依 `force_push`
    - 放寬需 `--yes`
- `gitlab.comment_filters`：代 agent 與你 (WebUI) 發出的留言、描述的清洗規則，預設都開；關閉或放寬需 `--yes`，寫稽核 (loosening)
    - `mentions` (預設 `trusted`)：`trusted` 只有觸發者與信任的使用者、`users` 任何名稱 (`@all`、`@here` 與子群組仍跳脫；頂層群組與使用者無法分辨，會通知群組)、`any` 不限；前兩者最多 3 個
    - `refs` (預設 `true`)：跳脫跨專案引用 (`proj#1`、`group/proj!2`)，`[issue:group/proj/1]` 的 `:` 換成全形
    - 連結的目的地還原反斜線與 percent-encoding 後含 mention 或跨專案引用時 (`[x](%40all)`、`[x](group/proj#1)`)，或寫在下一行時，不成為連結；`http(s)://` 與 `mailto:` 的連結不受影響
    - `links` (預設 `true`)：GitLab 網址去連結化 (`gitlab[.]example[.]com`)，含編碼過的 host (`gitlab%2Eexample.com`)
        - 只關閉 `links` 而 `refs` 開著時，Issue、MR 等會成為引用的網址仍去連結化；只保留 `/-/blob|tree|raw|pipelines|jobs|tags|branches/` 的網址
    - `embeds` (預設 `true`)：擋圖片與影音嵌入、HTML、圍欄的 info string (PlantUML、Kroki 等由伺服器渲染，會向外部發出請求)
        - 關閉後 HTML 仍跳脫，直到 `refs`、`links` 也關閉且 `mentions = any`：HTML 區塊會改變 GitLab 的區塊切分，讓其他規則被繞過
    - agent 開 MR 的標題同樣依 `mentions`、`refs`、`links` 清洗：GitLab 不解析標題的 markdown，反引號不能保護，不允許的 mention 與跨專案引用的符號換成全形 (`＠all`、`proj＃1`)
    - 不受這些設定影響：行首的 quick action (`/merge` 等) 與內容開頭的 front matter 分隔線 (`---`、`+++`、`;;;`) 一律跳脫、含秘密的拒絕、看不見的字元移除
- `gitlab.push_key_shapes` (預設 `block`)：push 的內容有 key 形狀 (`glpat-`、`PRIVATE KEY` 等) 時
    - `block`：擋下，錯誤列出位置
    - `notify`：照常推送；WebUI 待辦的通知、稽核 (`push_key_shape`) 與總覽的安全事件列出位置，agent 的結果也列出
    - 已設定的秘密 (`uran secret`) 依 `gitlab.push_secrets`，不受這個設定影響
    - 只管 push：agent 的留言、MR 的標題與描述有 key 形狀時一律拒絕；你在 WebUI 寫的[確認後可送](../web/gitlab.md#內容像金鑰)
    - 改為 `notify` 是放寬，需 `--yes`
- `gitlab.push_secrets` (預設 `ask`)：push 的內容和已設定的秘密相同，或含像亂數的 token 連續 20 個字元以上時。短的或常見的秘密可能誤判
    - `ask`：先不推，核准的內容列出檔案與行號；核准後只放行這次列出的位置，內容再變就重新核准。`gitlab.approval.push = "auto"` 也要，主對話不能代核准
    - `block`：擋下，錯誤列出位置
    - `notify`：照常推送；WebUI 待辦的通知、稽核 (`push_secret_allowed`) 列出位置，agent 的結果也列出
    - 一律擋下：分支名稱含秘密、內容掃描不完整、命中 10,000 處以上，以及 `push_key_shapes = "block"` 時另有 key 形狀
    - 只管 push：留言、MR 的標題與描述含已設定的秘密時一律拒絕
    - 往 `notify` 改是放寬，需 `--yes`
- `gitlab.static_scan` (預設 `true`)：checkout MR 與 push 時[自動掃描](../code-analysis.md#自動掃描)新增與修改的行，列出要多看一眼的位置
    - 只提醒，不擋下 checkout 與 push
    - 關閉是放寬，需 `--yes`
- `gitlab.push_ci_merge_base` (預設 空)：判斷 push 是否改到 CI 時以 merge base 比對的專案
    - 專案為路徑 (不分大小寫) 或 id，`*` 為全部，最多 100；不含群組
    - 不在清單的專案：新分支與 force push 和預設分支最新的 commit 比對，既有分支和 GitLab 上的它自己比對。預設分支上別人之後改了 CI 時也要核准
    - 清單內的專案：和預設分支的 merge base 比對，只看 agent 自己的修改。merge base 由 oberon 以剛從 GitLab 取得的預設分支計算
        - 既有分支併入預設分支時，與 merge base 相同的檔案不算；沒有併入時仍和 GitLab 上的它自己比對
        - 例外：分支自己改過的 CI，併入時換成預設分支的版本仍要核准
        - 沒有共同祖先，或有不只一個 merge base 時，照不在清單的規則
    - 核准摘要寫出比對的基準與 commit
    - 增加是放寬，需 `--yes`：從舊 commit 開的分支不經核准就以當時的舊 CI 設定執行
- `gitlab.push_merge_own_only` (預設 空)：push 的秘密與 LFS 掃描略過 merge 進來、已在 GitLab 上的內容的專案，格式同上
    - 不在清單的專案全部掃：併入預設分支時，別人早已在 GitLab 上的內容也算這次的
    - 清單內的專案：merge 進來、從 GitLab 的分支走得到的 commit 不掃；merge commit 只掃與每個 parent 都不同的內容
    - agent 自己的 commit 一律全掃。併入的有任何一個不在 GitLab 的分支上時，那個 merge commit 照常整個掃
    - 增加是放寬，需 `--yes`
- `gitlab.force_push` (預設 `ask`)：不是 fast-forward 的 push
    - `deny`：拒絕
    - `ask`：每次 `uran approval approve`，核准綁定新的 commit 與被覆蓋的 commit
    - `ask` 核准後 GitLab 上的分支又變了就拒絕
    - `allow`：直接推
    - 推送時一律以 `--force-with-lease` 只覆蓋 oberon 剛讀到的 commit
    - 分支要符合 `force_push_branches`
    - 容器內的 `git push --force`、`-f`、`+refspec` 也依這個值寫進 managed-settings 的 deny、ask 或不限制，下次 `uran start` 生效
    - 放寬需 `--yes`
- `gitlab.force_push_branches` (預設 空)：可以 force push 的分支 pattern，`*` 為萬用字元，最多 100
    - pattern 不限於 `branch_prefix`
    - 別人開的 MR 的分支一律不可 force push
    - 空為 `branch_prefix` 與 `extra_branch_prefixes` 各加 `*`
    - `force_push = deny` 時不交給 oberon 任何 pattern
    - 增加需 `--yes`
- `gitlab.repo_claude.keep` (預設 `claude_md`、`claude_rules`)：clone 的 repo 保留哪些 Claude 設定
    - `claude_md`：`CLAUDE.md`、`CLAUDE.local.md`
    - `claude_rules`：`.claude/rules/` (只有這個資料夾；`.claude/` 底下其他項目，以及 `.claude/` 底下任何深度再出現的 `.claude/` (含其中的 `rules/`) 仍排除)
    - `claude_dir`：整個 `.claude/` (skills、commands、agents、rules、settings 與 hooks)
    - `mcp`：`.mcp.json`、`.claude.json`
    - 其餘以 git sparse-checkout 排除，不進工作目錄
    - 大小寫與 Unicode 變形也排除；`rules` 只接受 ASCII 大小寫變形，`ruleſ` 等變形排除
    - 保留的 `rules/` 內若有不保留的層 (例如 `.mcp.json`、巢狀的 `.claude/settings.json`) 仍排除
    - 保留更多層需 `--yes`

`gitlab.allow.*` 開啟需 `--yes`。core 先拒絕，oberon 再拒絕一次。

- **任務鏈**：bot 自己觸發的任務記錄鏈的深度
    - 人觸發為 0
    - bot 觸發為同一個 MR、Issue 或開出它的任務的深度 + 1
    - 超過 3 層時保留任務等 `uran approval approve`，核准動作 `continue agent chain`
    - 拒絕時標 `agent::declined`
    - 併入進行中任務的 bot 觸發也算一層，超過時不併入，人再觸發才繼續
    - 人觸發後深度從 0 重新算
    - 同時是大 MR 時只請求一次確認，摘要附上鏈的深度
- **固定回覆**：大 MR 的 skipped、declined、expired 由 core 產生，只含數字
    - 回在觸發的 thread
    - 設定為 internal 但 thread 是公開的時，改發新的 internal note
    - 需要 `allow.comment`

## agent 的 repo

- **mirror**：`/mirrors/<project_id>.git`，見[架構](architecture.md)
    - `checkout`、`clone` 時更新，上游刪除的分支跟著刪除
    - 沒有 repo 使用的 mirror 可在 WebUI 的「設定 → 維護」刪除 (取消登記的 repo 資料夾若還在，要一併刪除：它以 alternates 讀 mirror 的物件，mirror 刪了會壞)：有登記的 repo 使用、10 分鐘內 fetch 過或不是 oberon 建立的不刪；刪除時持有 mirror 的鎖並重新檢查
    - 自動刪除：daemon 啟動 10 分鐘後與之後每小時，刪除沒有登記的 repo 使用、最後一次 fetch 超過 `gitlab.mirror_retention_days` 天的 mirror (規則同手動刪除；讀不到 fetch 時間的不刪；workspace 裡仍有資料夾以 alternates 借用的不刪 (登記已移除的也算，含 submodule；不跟隨 symlink，略過 `node_modules` 與有 `CACHEDIR.TAG` 的目錄)，有讀不到的目錄、超過 50 萬個目錄項目或 16 層時整次不刪；稽核 `mirror` 記 `via: daemon`，寫不進去就不刪)
- **submodule**：`clone` 與 `checkout` 時一併取得 `.gitmodules` 列出的 submodule
    - repo 已存在時只補仍是空目錄的 (上次中斷或失敗)，已有內容的不動
    - 只取同一個 GitLab、在範圍內的專案 (相對路徑、`https://`、`git@`、`ssh://git@` 且 host 相同)，以各自的 mirror 取得，固定在父 repo 記錄的 commit
    - 範圍外、其他 host、`file:`、`ext::`、帶帳號密碼、`-` 開頭、含 `%`、`?`、`#`、`\` 的網址略過，結果的 `skipped_submodules` 列出路徑與原因
    - 路徑要在 repo 內 (不可穿越、不可是 `.git`)；最多 2 層、共 20 個
    - 取得的 submodule 也登記給 agent
- **push**：agent 以 `push` tool 或容器內的 `git push origin <分支>` 推送
    - 容器內的 `origin` 以 `url.uran::.insteadOf` 改走 `git-remote-uran`：push 轉成 MCP 的 `push`，fetch 與 pull 先以 `fetch_repo` 更新 mirror 再讀 mirror (不經網路、不帶 token)
    - 不必帶任務：沒有時用同一個專案最近 claim 的任務，沒有則建立一個 `push` 任務
    - 刪除分支、tag 與非 `refs/heads/` 的 refspec 拒絕
- **預設路徑**：MR 的 `checkout`：`/workspace/<agent>/gitlab/<group>/<project>/-/mr-<iid>/repo`，與 `CONTEXT.md` 同層
    - `clone`：`/workspace/<agent>/gitlab/<group>/<project>/-/repo`
- **指定路徑**：`path`：agent 資料夾內的相對路徑，或 `/workspace/<agent>/` 開頭
    - 每段英數與 `._-`，不以 `.` 開頭
    - 1..=512 bytes
- **建立**：路徑不存在時建立，`origin` 為 mirror
    - detached HEAD 在目標 commit
- **已存在**：同一個專案的 uran repo 不改動，只更新 mirror 與排除清單，回 `created: false`
    - agent 自己 `git fetch origin`，MR head 在 `origin/merge-requests/<iid>`
    - 拒絕：sparse-checkout 被關掉、出現排除的 Claude 設定、不是這個專案的 uran repo
- **登記**：`checkout`、`clone`、`link_repo` 成功後登記給 agent，不隨任務結束刪除
    - 登記到別的專案時拒絕
    - `push` 只能推登記的 repo
    - 上限與管理見 [`uran repo`](../cli/agents.md#uran-repo)

oberon 執行 git 的方式與 push 的防護見 [oberon 架構](../../moons/oberon/docs/architecture.md#checkout)。

## oberon 容器

- **身分**：與 agent 相同的 uid，agent 才能改 clone 的檔案
    - `cap_drop: ALL`、`no-new-privileges`、唯讀根檔案系統
- **掛載**：workspace `/workspace` 與 `~/.uran/mirrors` → `/mirrors`，都可寫
- **token**：由 core 在控制通道交付，只在記憶體中
