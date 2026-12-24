# 快速開始

從裝好 binary 到 agent 在沙箱內完成第一個任務，日常操作都在 WebUI。安裝見 [installation.md](installation.md)。

## 1. 開啟 WebUI

只有這一步要用終端機：

```sh
uran web passwd                          # 設定 WebUI 密碼，帳號是 uran
uran config set web.enabled true --yes
uran start                               # 第一次會建置所有 image，要數分鐘
uran web trust                           # 顯示信任本機 CA 的指令，照著執行一次
uran web open                            # 開啟 https://uran.localhost:1781
```

以帳號 `uran` 與剛設定的密碼登入。之後 `uran start` 只在 image 缺少或過期時重建。

總覽頁看得到每個 Agent 在做什麼，以及等你處理的事。前置條件與連不上時的原因見 [WebUI](web/README.md#前置條件)。

## 2. 設定 Claude 的認證

二選一：

- **Anthropic API key**：WebUI「設定 → Secret」填入 `anthropic-api-key`
- **claude.ai 帳號**：在終端機執行 `uran agent`，進入 session 後執行 `/login` (開的是第 3 步的 `default`)
    - 登入狀態所有 session 共用，登入一次即可

Secret 只能寫入、不能讀出，見 [CLI](cli/README.md#uran-secret)。

## 3. 打開 Agent 的任務佇列

第一次 `uran start` 已自動建立 Agent `default`，開著對話與指揮。要把任務交給它，在「設定 → 管理 Agent」選 `default`，在「模式」打開「任務佇列」並儲存。

| 項目 | 值 |
|---|---|
| 容器內的工作目錄 | `/workspace/default` |
| 主機上的位置 | `~/uran-workspace/default` |
| Environment | `default` |

三種模式見[工作模式](web/modes.md)。

## 4. 交一個任務

在「任務」按「新增」：

| 欄位 | 值 |
|---|---|
| 標題 | 寫 README |
| 內容 | 在 README.md 寫一段自我介紹 |
| Agent | `default` |

建立後在任務面板按「立即開始」。uran 在背景開 session 處理，不用開終端機；也可以在對話中請 Agent 接手 (「把任務 3 做完」)。

| 想看 | 在哪裡 |
|---|---|
| 進度與結果 | 總覽的處理序列、完成序列；點任務開啟任務面板 |
| agent 的提問 | 任務標「等待回答」，在任務面板回答，任務重新排隊 |
| agent 的輸出 | 任務面板的對話、「稽核紀錄 → 任務執行」、「稽核紀錄 → Tool」 |

想在旁邊看著 agent 做事，改在終端機執行 `uran agent`，對它說「查 Task List，有任務就 claim 並處理」，見 [CLI](cli/agents.md#uran-agent)。

## 5. 試試沙箱

再交一個任務，內容寫「執行 `curl -sI https://example.com`，回報狀態碼」。

agent 只連得到白名單內的網站，預設只有 `api.anthropic.com` 與 `platform.claude.com`，所以會回報 403。放行的方式：

| 方式 | 操作 |
|---|---|
| 從稽核放行 | 「稽核紀錄 → 網站」找到被擋的 `example.com`，按「允許」 |
| 直接加入 | 「設定 → 網路白名單」加入 `example.com` |

再交一次同樣的任務，這次就連得到。

套件也一樣，只裝得到「設定 → 套件白名單」內的。agent 也可以自己申請套件，申請停在「核准」頁，由你按核准或拒絕。總覽的「待處理」也會列出等你核准的項目。

規則見 [CLI](cli/policy.md#uran-networkuran-package)。

## 6. 看稽核

「稽核紀錄」依分頁列出 Claude Code 的 tool 呼叫、被拒的操作、連線與被擋的網站、套件下載，以及在 CLI、WebUI 做的變更。欄位見 [Prospero 的稽核紀錄](../moons/prospero/docs/audit-log.md)。

## 7. 停止

啟動與停止整套服務只能在終端機：

```sh
uran stop    # 停止容器，保留狀態；下次 uran start 沿用
```

`uran down` 會再移除容器與網路，下次重建。兩者都保留設定、Task List 與 workspace。

## 注意：不要在主機上操作 agent 的 repo

workspace 內的檔案由 agent 寫入，包括 `.git/config` 與 hooks。在主機上執行 `git status`、用 IDE 開啟或執行 `Makefile`，都可能執行 agent 寫入的指令。請在 `uran agent --shell` 內檢查，見 [CLI](cli/agents.md#uran-agent)。

## 接下來

| 想做 | WebUI | 文件 |
|---|---|---|
| 讓 agent 用 GitHub | 「設定 → GitHub」建立 App 並填入範圍，「設定 → Secret」填入 `github-app-key` | [GitHub](github/README.md) |
| 多個 agent 各自分工 | 「設定 → 管理 Agent」新增，任務指定給它 | [CLI](cli/agents.md#uran-agent) |
| 不同 agent 用不同白名單 | 「設定 → 管理 Environment」新增，在 Agent 頁選用 | [Environment](cli/agents.md#uran-env) |
| 調整 agent 的 GitLab 權限 | 「設定 → 權限」 (允許、詢問、拒絕) | [GitLab 設定](gitlab/configuration.md) |
| 讓 agent review GitLab 的 MR | 「設定 → GitLab」、「設定 → 任務佇列」 | [GitLab](gitlab/README.md) |
| 加入 skill、plugin、CLAUDE.md | 「設定 → Claude」 | [Claude 設定](claude-settings.md) |
| WebUI 各頁的操作 | | [WebUI 畫面](web/screens.md) |
| 了解防護怎麼運作 | | [架構](architecture.md)、[安全](security.md) |
