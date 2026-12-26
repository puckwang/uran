# GitHub

讓 agent 以 GitHub App 的身分 clone、push 與開 PR。agent 拿不到 token。跨元件的設計見[架構](../architecture.md#github-connector-oberon-github)。

```
uran secret set github-app-key < my-app.private-key.pem   # App 的私鑰，見「建立 GitHub App」
uran config set github.app_id 123456 --yes
uran config set github.owners example-group --yes          # 可以使用的擁有者 (個人或組織)
uran config set github.repos octo/app --yes                # 或個別的 repo
uran config set github.enabled true --yes
uran start
```

之後 agent 以 `github:<owner>/<repo>` 指定 repo，例如「clone `github:octo/app`，修好測試後開 PR」。設定鍵見 [configuration.md](configuration.md)。

- **網路白名單**：不必加入 `github.com`
- **從 PAT 換過來**：舊版以 `uran secret set github` 存的 PAT 不再交給 agent
    - agent 以 PAT clone 的私有 repo 無法再 fetch、push：請它重新 `clone`，或以 `link_repo` 登記既有的資料夾
    - 移除存著的 PAT：`uran secret unset github`，並到 GitHub 撤銷
- **範圍**：要同時符合 App 安裝到的 repo 與 `github.owners`、`github.repos`，再扣掉 `github.exclude`
- **公開的 repo**：push 與開 PR 每次都要你核准，因為送出後所有人都看得到
    - 核准頁標為高風險。主對話不能代核准
    - `github.public_repos = "allow"` 關閉這項核准，改照私有 repo 的規則
    - 每次寫入前重查 repo 是否公開；查不到時視為公開
- **套用**：改 `github.*` 或私鑰後執行 `uran start`；只有 `github.enabled`、`github.app_id` 與私鑰會重啟 core daemon
- `uran status` 的 `github:` 一行：App ID、範圍的數量、公開 repo 的規則與關閉的操作

## 建立 GitHub App

1. WebUI「設定 → GitHub」的「建立 App」會開啟 GitHub 的建立頁，並帶入需要的權限。App 的名稱要改成沒有人用過的。
2. 自己建立時，關閉 Webhook，只選這些 Repository permissions：

    | 權限 | 等級 | 用途 |
    |---|---|---|
    | Contents | Read and write | clone、push |
    | Pull requests | Read and write | 開 PR、查分支是否已有 PR |
    | Workflows | Read and write | 推送改到 `.github/workflows/` 的 commit (選用) |
    | Metadata | Read-only | GitHub 規定必選 |

3. 建立後在 App 的 **General** 記下 **App ID**。
4. 在左側的 **Credentials** 找到 Private keys，按 **Generate a private key** 下載 `.pem`。舊版頁面沒有 Credentials，在 General 的下方。
5. 在 **Install App** 把它安裝到要用的 repo。
6. 設定私鑰，成功後刪除下載的檔案：

    ```sh
    uran secret set github-app-key < my-app.private-key.pem
    ```

    也可以在 WebUI「設定 → Secret」貼上 `.pem` 全文。只接受 RSA 私鑰。
7. 執行 `uran start`，再看 `uran status`。私鑰與 `github.app_id` 不屬於同一個 App 時，`~/.uran/state/daemon.log` 會說明。

PR 與 push 顯示的作者是 `<App 名稱>[bot]`。commit 的作者仍是 `agent.git_user_name`、`agent.git_user_email`。

## 能力與核准

| agent 能做的事 | 開關 `github.allow.*` | 私有 repo | 公開 repo |
|---|---|---|---|
| clone、更新範圍內的 repo | `clone` | 直接 | 直接 |
| push 分支 | `push` | 直接，例外見下 | 每次核准 |
| 開 PR | `create_pr`、`push` | 直接 | 每次核准 |
| merge | 不能 | | |

`gitlab_list`、`read_mr`、留言、審查等其他 tool 不支援 GitHub，會說明原因並拒絕。任務佇列也只處理 GitLab。

push 的規則與 [GitLab](../gitlab/README.md#push-的分支) 相同，設定換成 `github.*`。與 GitLab 不同的地方：

- **受保護的分支**：branch protection 或 ruleset 限制誰能推送時拒絕。讀不懂的規則也視為受保護
- **改到 CI 時要核准** (`github.approval.push_ci`)，包含：
    - `.github/workflows/`、`.github/actions/` 底下的檔案
    - workflow 以 `uses: ./<路徑>` 引用的本機 action
    - 不含 workflow 執行的一般腳本。repo 根目錄的 action (`uses: ./`) 只算 `action.yml`，不算它執行的檔案
- **比對的基準**：新分支與 force push 和預設分支比對，既有分支和 GitHub 上的它自己比對
- **submodule**：只取 `github.com` 上、範圍內的 repo
- **Git LFS**：不上傳物件。把 LFS 檔案改成一般內容的 push 會被拒絕

PR 的標題與描述先清洗：

- `@mention`、跨 repo 的引用 (`owner/repo#1`) 與 GitHub 網址不會成為連結
- 同一個 repo 的 `#12` 保留，所以 `Fixes #12` 有效
- 含秘密或 key 形狀的內容拒絕

## 限制

- 只支援 `github.com`，不支援 GitHub Enterprise Server
- repo 改名或轉移後，先前登記的資料夾會被拒絕：以新的名稱重新 `clone` 或 `link_repo`
- 只處理 ASCII 英數與 `-_./` 的分支名稱
