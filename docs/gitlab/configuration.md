# GitLab 設定

`settings.toml` 中 `gitlab.*` 的設定鍵與 oberon 容器。其他設定見 [configuration.md](../configuration.md)。

執行中的 core daemon 以「啟動時的設定」與「目前存檔的設定」中較嚴格的一方處理請求：

| 變更 | 生效 |
|---|---|
| 收緊：關閉 `enabled`、`allow.*`、`allow_untrusted_creators`；移除信任的人、範圍；加入排除；`approval.*` 改回 `ask`；`force_push`、`comment_any`、`read_mr_out_of_scope`、`large_mr` 變嚴；`max_changed_files` 變小；`comment_visibility` 改回 `internal` | 存檔後立即生效：新任務、已排入與進行中的任務 (claim、checkout、留言、push、Auto 啟動) 都依新的設定檢查，不再符合的任務留在佇列 |
| 改變 `url` | 立即停止處理 GitLab，下次 `uran start` 以新的值啟動 |
| 放寬與其他欄位 (含 `repo_claude.keep` 移除項目) | 下次 `uran start` 生效 |
| 設定讀不到 | 停止處理 GitLab |

| key | 預設 | 說明 |
|---|---|---|
| `gitlab.enabled` | `false` | 為 `true` 且已設定 `gitlab-bot-token` 時，`uran start` 才啟動 oberon 與 egress-oberon |
| | | 開啟需 `--yes` |
| `gitlab.url` | 無 | `https://host[:port]`，host 小寫 |
| | | 不含路徑、帳密、query |
| | | 改變需 `--yes` |
| `gitlab.bot_username` | 無 | bot 帳號 |
| | | 改變需 `--yes` |
| `gitlab.trusted_users` | 無 | 最多 100，可觸發任務 |
| | | 加人需 `--yes` |
| | | 只有他們 @bot 的留言是對 agent 說的話 |
| | | bot 帳號也依名單判斷 |
| | | `bot_username` 在名單內時，agent 開的 MR 指定 bot 審查、或 bot 加的觸發 label 就成為新任務 |
| `gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` | 未設定 | 最多 100 |
| | | 有設定時這一類完全以它取代 `trusted_users`：觸發者、建立者、`CONTEXT.md` 的文字 |
| | | `unset` 後回到全域名單 |
| | | 空字串表示這一類沒有人可信 |
| | | 實際名單多了人需 `--yes`，unset 後變大也算 |
| | | 以 Claude 訂閱 (OAuth) 執行時，三個名單合起來 (不含 bot) 只能有一人，否則停止處理 GitLab 任務：[規則](../tasks.md#claude-訂閱的觸發者限制) |
| `gitlab.projects`、`gitlab.groups` | 無 | bot 管的範圍，各最多 100 |
| | | 專案為路徑或 id，群組含子群組 |
| | | MR、Issue、clone、push、開 MR 都只限範圍內 |
| | | core 與 oberon 都檢查 |
| | | 新增項目需 `--yes` |
| `gitlab.exclude.projects`、`gitlab.exclude.groups` | 無 | 排除的專案與群組，各最多 100，格式同範圍 |
| | | 優先於範圍，core 與 oberon 都檢查 |
| | | 所有能力都適用：輪詢、checkout、clone、push、`read_mr` 等 |
| | | 移除項目會讓範圍變大，需 `--yes` |
| `gitlab.read_mr_out_of_scope` | `ask` | `read_mr` 讀範圍外的 MR：bot 看得到、未被排除的 |
| | | `ask`：每個 MR 每個任務核准一次，核准動作 `read mr` |
| | | `deny`：拒絕 |
| | | 改為 `ask` 需 `--yes` |
| `gitlab.since` | 第一次啟用時自動寫入 | 例：`2026-11-27T00:00:00.000Z` |
| | | 之前建立的 To-Do、加上的 label 不處理 |
| `gitlab.poll_interval` | `60` | 輪詢間隔，60..3600 秒 |
| `gitlab.branch_prefix` | `uran/` | agent 只能 push 這個前綴或 `gitlab.extra_branch_prefixes` 的分支 |
| `gitlab.extra_branch_prefixes` | 空 | 另外允許 push 的分支前綴，例：`fix/`、`feat-` |
| | | 最多 10 個，不可重複 |
| | | 增加需 `--yes` |
| | | 規則同 `branch_prefix`：小寫，以 `/` 或 `-` 結尾 |
| | | 改變需 `--yes` |
| | | 例外是別人開的 MR 的來源分支，見 [push 的分支](README.md#push-的分支) |
| `gitlab.comment_visibility` | `internal` | `internal`：只有專案成員看得到的 internal note |
| | | `public`：需 `--yes`，下次 `uran start` 生效 |
| | | `uran status` 顯示目前的設定 |
| | | 觸發的 thread 是 internal 時，回覆與新的 thread 都是 internal |
| `gitlab.comment_prefix` | 空 | agent 的留言與回覆、送出審查的總結、MR 描述之前加上的文字，以空行分隔 |
| | | 例：`<sub>此內容由 {agent} 產生。</sub>`；`{agent}` 換成 Agent 名稱 |
| | | 清洗 agent 的內容之後才加上，不改寫；改以留言清洗的規則檢查，不合時拒絕 |
| | | 一行、最多 255 字，不可有控制字元與隱藏字元 |
| | | 開頭 (略過空白) 不可是 `/`：GitLab 會當成 quick action |
| | | 不可有 @mention (`@all` 等；`@` 前面要是 ASCII 英數或 `_`，`{agent}` 後面不可接 `@`)、`&`、圖片與影音嵌入 (`![`) |
| | | HTML 只限不帶屬性的 `<sub>`、`<sup>`、`<b>`、`<i>`、`<em>`、`<strong>`、`<small>`、`<br>` |
| | | bot 的固定通知與 internal 時送出審查的固定文字不加 |
| | | 下次 `uran start` 生效 |
| `gitlab.comment_suffix` | 空 | 加在上述內容之後，規則同 `comment_prefix` |
| | | 空白時 MR 描述仍以 `---` 與「由 uran agent 產生」結尾 |
| `gitlab.state_labels` | `true` | 以 `agent::queued`、`awaiting-approval`、`reviewing`、`working`、`done`、`needs-human`、`cancelled`、`declined`、`expired`、`skipped` 顯示狀態 |
| | | MR 用 `reviewing`，Issue 用 `working` |
| | | 換狀態時移除其他 `agent::` label |
| `gitlab.allow.review_mr`、`process_issue`、`comment`、`issue_update`、`clone`、`push`、`create_mr` | `true` | 能力開關：處理 MR、處理 Issue、留言、更新 Issue、clone、push、開 MR |
| | | `push` 也用於 `link_repo` |
| | | `create_mr` 需要 `push` |
| `gitlab.allow.approve`、`mr_update` | `false` | approve MR、設定 MR 的 reviewer |
| `gitlab.comment_any` | `ask` | `comment_on`：對範圍內任一 MR、Issue 留言，不需 claim |
| | | `deny` 拒絕，`allow` 直接發出 |
| | | `ask`：每則都要 `uran approval approve` |
| | | 核准綁定 agent、專案、iid 與清洗後的內容 |
| | | 整則放進核准的摘要，清洗後超過 1500 字元的拒絕 |
| | | 另需 `allow.comment` 與對應的 `review_mr`、`process_issue` |
| | | 放寬需 `--yes`：`deny` → `ask` → `allow` |
| `gitlab.mr.triggers` | `reviewer mention` | MR 的 To-Do 觸發，各自開關：`reviewer` 指定 bot 為 reviewer，`mention` 在 MR 或留言 @bot |
| `gitlab.issue.triggers` | `assignee mention` | Issue 的 To-Do 觸發：`assignee` 指派給 bot，`mention` @bot |
| | | 以空白或 `,` 分隔，空字串為全部關閉：只剩觸發 label、`uran task add --mr`、`--issue` 與 WebUI 建立的任務 |
| | | 開啟需 `--yes`，unset 恢復預設也算，關閉不需 |
| | | 關閉的 To-Do 不建任務，log 記 `trigger_off` |
| | | 觸發只負責建立任務，要不要自動處理由各 Agent 的 [Auto](../configuration.md#agents名稱) 決定 |
| `gitlab.mr.label`、`gitlab.issue.label` | `ai-review`、`ai-task` | 觸發 label：範圍內開啟中、帶這個 label 的 MR 或 Issue 成為任務，不需 @bot |
| | | 空字串關閉，改名需 `--yes` |
| | | 最後一次加上 label 的人視為觸發者 |
| | | 觸發者同樣要在 `trusted_users`、Developer 以上、晚於 `since` |
| | | 略過草稿 MR、帶 `skip-ai` 的、機密的 Issue |
| | | MR 的最新 commit 穩定 10 分鐘後才審，同一個 commit 只審一次 |
| | | 每小時最多 20 個 |
| `gitlab.mr.allow_untrusted_creators`、`gitlab.issue.allow_untrusted_creators` | `false` | 建立者不在 `trusted_users` 也處理，任務標為 untrusted |
| | | 開啟需 `--yes` |
| `gitlab.mr.max_changed_files` | `200` | 1..=1000，提高需 `--yes` |
| `gitlab.mr.max_related` | `5` | `request_related_mrs` 一次最多幾個 MR，1..=20 |
| | | 提高需 `--yes` |
| | | WebUI 直接改，稽核記 `loosening: true` |
| | | 每次請求仍需核准 |
| `gitlab.mr.comment_draft` | `false` | agent 在 MR 上的 `comment`、`comment_on`、`review` 的 `request_changes` 存成 bot 的 draft note，不直接發出 |
| | | 前後綴與清洗照常；Issue 不受影響 |
| | | 你在 WebUI 的任務面板檢視 (純文字)、全部送出或逐則刪除，都先確認、寫主機稽核 |
| | | 全部送出只送清單上看過的 (最多 20 則)，檢視後才新增的不送 |
| | | 任務取消、失敗或被新的 commit 取代時 draft 保留，不自動刪除 |
| | | 清單標示不是本任務建立的 draft (別的任務、已結束、來源不明)，可以只送出本任務的；全部送出前列出這些 draft |
| | | 還沒送出的 draft 列在 WebUI 的待處理 (鈴鐺)，連到最早那則所屬的任務 |
| | | 來源依任務事件 `comment (draft N)`、`review request_changes (draft N)` 判斷；`comment_on` 建立的與這個版本之前的為來源不明 |
| | | draft note 沒有 internal：送出後是一般留言，看得到 MR 的人都看得到 |
| | | `reviewed` 只送固定通知；還有 draft note 時拒絕，先送出或刪除 |
| | | `reviewed` 只送出自己那一則 (單則 publish，不設 Reviewed 狀態)，並行新增的 draft 留給你 |
| | | `propose_reply` 核准的回覆一律直接發出 |
| | | 關閉需 `--yes`，WebUI 直接改，稽核記 `loosening: true` |
| | | 下次 `uran start` 生效 |
| `gitlab.mr.large_mr` | `ask` | 變更的檔案數超過上限時的處理 |
| | | GitLab 的 `1000+` 或讀不懂的值視為超過 |
| | | 所有觸發方式與 `request_related_mrs` 都套用 |
| | | 相關 MR 的 `ask` 以該請求的核准確認 |
| | | `skip`：不處理，標 `agent::skipped` 並回覆 |
| | | `ask`：保留任務等 `uran approval approve`，標 `agent::awaiting-approval` |
| | | `ask` 的核准綁定當時的 commit，有新 commit 時重新確認 |
| | | `ask` 被拒絕標 `agent::declined`、逾期標 `agent::expired`，都會回覆 |
| | | `review`：照常處理，需 `--yes` |
| `gitlab.approval.push_ci`、`gitlab.approval.approve` | `ask` | `ask`：push 改到 CI 設定、bot approve 或 unapprove MR 都要 `uran approval approve` |
| | | `auto`：不經核准直接執行，需 `--yes` |
| | | `auto` 的 push 只推剛檢查過的 commit，approve 綁定當下的 HEAD |
| | | `auto` 的執行寫進 events 與主機稽核：`auto-approved …` |
| | | `uran status` 會顯示設為 `auto` 的關卡 |
| | | approve 仍需 `allow.approve` |
| `gitlab.force_push` | `ask` | 不是 fast-forward 的 push |
| | | `deny`：拒絕 |
| | | `ask`：每次 `uran approval approve`，核准綁定新的 commit 與被覆蓋的 commit |
| | | `ask` 核准後 GitLab 上的分支又變了就拒絕 |
| | | `allow`：直接推 |
| | | 推送時一律以 `--force-with-lease` 只覆蓋 oberon 剛讀到的 commit |
| | | 分支要符合 `force_push_branches` |
| | | 容器內的 `git push --force`、`-f`、`+refspec` 也依這個值寫進 managed-settings 的 deny、ask 或不限制，下次 `uran start` 生效 |
| | | 放寬需 `--yes` |
| `gitlab.force_push_branches` | 空 | 可以 force push 的分支 pattern，`*` 為萬用字元，最多 100 |
| | | pattern 不限於 `branch_prefix` |
| | | 別人開的 MR 的分支一律不可 force push |
| | | 空為 `branch_prefix` 與 `extra_branch_prefixes` 各加 `*` |
| | | `force_push = deny` 時不交給 oberon 任何 pattern |
| | | 增加需 `--yes` |
| `gitlab.repo_claude.keep` | `claude_md` | clone 的 repo 保留哪些 Claude 設定 |
| | | `claude_md`：`CLAUDE.md`、`CLAUDE.local.md` |
| | | `claude_dir`：`.claude/` 的 skills、commands、agents、settings 與 hooks |
| | | `mcp`：`.mcp.json`、`.claude.json` |
| | | 其餘以 git sparse-checkout 排除，不進工作目錄 |
| | | 大小寫與 Unicode 變形也排除 |
| | | 保留更多層需 `--yes` |

`gitlab.allow.*` 開啟需 `--yes`。core 先拒絕，oberon 再拒絕一次。

| 行為 | 說明 |
|---|---|
| 任務鏈 | bot 自己觸發的任務記錄鏈的深度 |
| | 人觸發為 0 |
| | bot 觸發為同一個 MR、Issue 或開出它的任務的深度 + 1 |
| | 超過 3 層時保留任務等 `uran approval approve`，核准動作 `continue agent chain` |
| | 拒絕時標 `agent::declined` |
| | 併入進行中任務的 bot 觸發也算一層，超過時不併入，人再觸發才繼續 |
| | 人觸發後深度從 0 重新算 |
| | 同時是大 MR 時只請求一次確認，摘要附上鏈的深度 |
| 固定回覆 | 大 MR 的 skipped、declined、expired 由 core 產生，只含數字 |
| | 回在觸發的 thread |
| | 設定為 internal 但 thread 是公開的時，改發新的 internal note |
| | 需要 `allow.comment` |

## agent 的 repo

| 項目 | 說明 |
|---|---|
| mirror | `/mirrors/<project_id>.git`，見[架構](architecture.md) |
| | `checkout`、`clone` 時更新，上游刪除的分支跟著刪除 |
| 預設路徑 | MR 的 `checkout`：`/workspace/<agent>/gitlab/<group>/<project>/-/mr-<iid>/repo`，與 `CONTEXT.md` 同層 |
| | `clone`：`/workspace/<agent>/gitlab/<group>/<project>/-/repo` |
| 指定路徑 | `path`：agent 資料夾內的相對路徑，或 `/workspace/<agent>/` 開頭 |
| | 每段英數與 `._-`，不以 `.` 開頭 |
| | 1..=512 bytes |
| 建立 | 路徑不存在時建立，`origin` 為 mirror |
| | detached HEAD 在目標 commit |
| 已存在 | 同一個專案的 uran repo 不改動，只更新 mirror 與排除清單，回 `created: false` |
| | agent 自己 `git fetch origin`，MR head 在 `origin/merge-requests/<iid>` |
| | 拒絕：sparse-checkout 被關掉、出現排除的 Claude 設定、不是這個專案的 uran repo |
| 登記 | `checkout`、`clone`、`link_repo` 成功後登記給 agent，不隨任務結束刪除 |
| | 登記到別的專案時拒絕 |
| | `push` 只能推登記的 repo |
| | 上限與管理見 [`uran repo`](../cli/agents.md#uran-repo) |

oberon 執行 git 的方式與 push 的防護見 [oberon 架構](../../moons/oberon/docs/architecture.md#checkout)。

## oberon 容器

| 項目 | 設定 |
|---|---|
| 身分 | 與 agent 相同的 uid，agent 才能改 clone 的檔案 |
| | `cap_drop: ALL`、`no-new-privileges`、唯讀根檔案系統 |
| 掛載 | workspace `/workspace` 與 `~/.uran/mirrors` → `/mirrors`，都可寫 |
| token | 由 core 在控制通道交付，只在記憶體中 |
