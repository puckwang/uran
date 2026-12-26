# GitHub 設定

`settings.toml` 中 `github.*` 的設定鍵。建立 App 與使用方式見 [README.md](README.md)，其他設定見 [configuration.md](../configuration.md)。

執行中的 core daemon 以「套用中的設定」與「目前存檔的設定」中較嚴格的一方處理請求：收緊立即生效，放寬在下次 `uran start` 生效，執行中的回合之後的操作也依新的設定。設定讀不到或 `app_id` 改變時停止處理 GitHub。

- `github.enabled` (預設 `false`)：為 `true`、有 `app_id` 且已設定 `github-app-key` 時，`uran start` 才啟動 oberon-github 與 egress-github
    - 啟用後 agent 不再拿到 `github` 這個 PAT，缺少私鑰時也一樣
    - 開啟需 `--yes`
- `github.app_id` (預設 無)：GitHub App 的 App ID
- `github.owners`、`github.repos` (預設 無)：可以使用的擁有者與 repo (`owner/repo`)，各最多 100
    - App 也要安裝在那裡
    - core 與 oberon 都檢查，不分大小寫
    - 增加需 `--yes`
- `github.exclude` (預設 無)：排除的 repo，優先於上面兩項，最多 100
    - 移除項目會讓範圍變大，需 `--yes`
- `github.public_repos` (預設 `ask`)：公開 repo 的 push 與開 PR
    - `ask`：每次都要核准。`approval.*` 設為 `auto` 時也要，主對話不能代核准
    - `allow`：照私有 repo 的規則；放寬，需 `--yes`
- `github.branch_prefix` (預設 `uran/`)、`github.extra_branch_prefixes` (預設 空)：以這些前綴開頭的既有分支視為 uran 的，可以直接推
    - 規則同 [`gitlab.branch_prefix`](../gitlab/configuration.md)
- `github.force_push` (預設 `ask`)、`github.force_push_branches` (預設 空)：不是 fast-forward 的 push，與可以 force push 的分支
    - 規則同 [`gitlab.force_push`](../gitlab/configuration.md)
- `github.push_foreign` (預設 `ask`)：push 到不是 uran 建立的既有分支：`deny`、`ask`、`allow`
- `github.push_key_shapes` (預設 `block`)：內容有 key 形狀時：`block`、`notify`
- `github.push_secrets` (預設 `ask`)：內容含已設定的秘密時：`block`、`ask`、`notify`。規則同 [`gitlab.push_secrets`](../gitlab/configuration.md)
- `github.static_scan` (預設 `true`)：push 時[自動掃描](../code-analysis.md#自動掃描)新增與修改的行，只提醒，不擋下；關閉需 `--yes`
- `github.repo_claude.keep` (預設 `claude_md`、`claude_rules`)：clone 的 repo 保留哪些 Claude 設定，同 [`gitlab.repo_claude.keep`](../gitlab/configuration.md)

## 操作的權限

每個操作為「允許、詢問、拒絕」三態，WebUI 的「設定 → 權限」直接切換。設定檔以兩個鍵表示：`github.allow.<操作>` 為 `false` 是拒絕；`github.approval.<操作>` 為 `auto` 是允許，`ask` 是詢問。

| 操作 | 內容 | 預設 |
|---|---|---|
| `clone` | clone 與更新範圍內的 repo (含 submodule) | 允許 |
| `push` | push 到登記的 repo；也用於 `link_repo` | 允許 |
| `create_pr` | 開 PR (需要 `push`) | 允許 |
| `push_ci` | push 改到 GitHub Actions 的設定 (開關跟著 `push`) | 詢問 |

- 預設分支與受保護的分支一律拒絕，不受權限影響
- 放寬需 `--yes`；WebUI 直接改，稽核記 `loosening: true`

## mirror

clone 的 repo 借用唯讀 mirror `~/.uran/mirrors-github` 的物件，作法同 [GitLab](../gitlab/configuration.md#agent-的-repo)。`gitlab.mirror_retention_days` 也決定 GitHub 的 mirror 保留多久。
