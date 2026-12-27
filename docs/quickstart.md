# 快速開始

[English](quickstart.en.md) | 台灣中文

從裝好 binary 到讓一段對話指揮多個 Thread 完成工作，日常操作都在 WebUI。安裝見 [installation.md](installation.md)。

## 1. 開啟 WebUI

只有這一步要用終端機：

```sh
uran web passwd                          # 設定 WebUI 密碼，帳號是 uran
uran config set web.enabled true --yes
uran start                               # 第一次會建置所有 image，要數分鐘
uran web trust                           # 顯示信任本機 CA 的指令，照著執行一次
uran web open                            # 開啟 https://uran.localhost:1781
```

以帳號 `uran` 與剛設定的密碼登入。連不上時見 [WebUI](web/README.md#前置條件)。

## 2. 設定 Claude 的認證

二選一：

- **Anthropic API key**：在「設定 → Secret」填入 `anthropic-api-key`。
- **claude.ai 帳號**：在終端機執行 `uran agent`，進入 session 後執行 `/login`。登入一次，所有對話共用。

## 3. 跟 Agent 對話

第一次 `uran start` 已建立名為 `default` 的 Agent。按左側的「新增對話」，輸入第一句：

```text
做一個倒數計時的網頁，存成 index.html
```

![對話頁：左邊是與 Agent 的對話，右邊是 Agent 的瀏覽器畫面](assets/screenshots/chat.png)

畫面即時顯示 Agent 的回覆與執行中的 tool。

- **接著說**：回合結束後直接輸入下一句，例如「加上暫停按鈕」。
- **中途補充**：回合進行中也能送出，Agent 做完目前這一步就收到。按「立即送出」會中斷它，馬上處理。
- **回答 Agent**：它要你允許操作或選擇時，在對話中按按鈕回答。
- **建議的回答**：輸入框上方有時會列出幾句可能的回覆，點了填入輸入框，不會直接送出。
- **看成品**：說「用瀏覽器打開給我看」，Agent 的瀏覽器畫面會顯示在對話旁。要先到「設定 → 管理環境」打開 `default`，在「環境元件」勾選 Playwright 並套用，下載約 1 GB。

檔案在主機的 `~/uran-workspace/default`，打開前先看[注意](#注意不要在主機上操作-agent-的-repo)。其他操作見[對話](web/chats.md)。

## 4. 用指揮把工作分出去

指揮讓一段對話把工作分給多段 Thread 同時進行。你下指令的是主對話，每段 Thread 是另一段對話，負責一件工作。

`default` 預設開著指揮。在剛才的對話輸入：

```text
開兩段 Thread 同時做：
1. 幫 index.html 加上深色主題
2. 寫 README.md，說明怎麼使用
都完成後，檢查結果並告訴我改了什麼
```

![主對話開出兩段 Thread，一段執行中、一段待審查](assets/screenshots/coordinator.png)

1. 主對話開出 Thread，每段顯示成一張卡片，標出狀態與進度。
2. Thread 做完或卡住時，uran 喚醒主對話。
3. 主對話看過結果，決定下一步，再回報給你。

點卡片可在右側打開那段 Thread，也能直接對它說話。

Thread 預設由同一個 Agent 執行。要分給其他 Agent 時：

1. 在「設定 → 管理 Agent」新增 Agent，例如 `reviewer`。
2. 打開 `default` 的「模式」，在指揮的「其他 Agent」勾選它並儲存。
3. 在對話中說「請 `reviewer` 檢查剛才的修改」。

Thread 的部分權限詢問與核准由主對話代你處理，範圍在同一處的「代你核准」調整。規則見 [Thread](web/threads.md)。

## 5. 放行網站與套件

Agent 只連得到白名單內的網站，只裝得到白名單內的套件。預設只放行 Claude 需要的 `api.anthropic.com` 與 `platform.claude.com`。

試試網站，在對話輸入：

```text
執行 curl -sI https://example.com，告訴我狀態碼
```

Agent 會回報 403。到「稽核紀錄 → 網站」找到 `example.com`，按「允許」，再請它試一次就連得到。

![稽核紀錄的網站分頁，被封鎖的網站旁有「允許」按鈕](assets/screenshots/audit.png)

再試套件：

```text
用 npm 安裝 dayjs
```

安裝會被擋下，由 Agent 提出申請。頂列的「待核准」出現數字，點開後按核准或拒絕。

![核准頁：一張套件申請與一張改到 CI 的推送](assets/screenshots/approvals.png)

也可以在「設定」的「網路白名單」與「套件白名單」直接加入。規則見 [CLI](cli/policy.md#uran-networkuran-package)。

## 6. 看稽核

「稽核紀錄」列出 Agent 的 tool 呼叫、連線、被擋的網站與套件下載，以及你改過的設定。欄位見 [Prospero 的稽核紀錄](../moons/prospero/docs/audit-log.md)。

## 7. 停止

啟動與停止整套服務只能在終端機：

```sh
uran stop    # 停止容器，保留狀態；下次 uran start 沿用
```

`uran down` 會再移除容器與網路，下次重建。兩者都保留設定、Task List 與 workspace。

## 注意：不要在主機上操作 agent 的 repo

workspace 內的檔案由 agent 寫入，包括 `.git/config` 與 hooks。在主機上執行 `git status`、用 IDE 開啟或執行 `Makefile`，都可能執行 agent 寫入的指令。請在 `uran agent --shell` 內檢查，見 [CLI](cli/agents.md#uran-agent)。

## 接下來

GitHub、GitLab 與流程預設關閉，開啟後才出現在畫面上。

| 想做 | WebUI | 文件 |
|---|---|---|
| 讓 Agent 用 GitHub | 「設定 → 功能」 | [GitHub](github/README.md) |
| 讓 Agent 處理 GitLab 的 MR 與 Issue | 「設定 → 功能」<br>「設定 → 任務佇列」 | [GitLab](gitlab/README.md) |
| 調整 Agent 的 Git 權限 | 「設定 → 權限」 | [GitLab 設定](gitlab/configuration.md)<br>[GitHub 設定](github/configuration.md) |
| 不同 Agent 用不同白名單 | 「設定 → 管理環境」 | [Environment](cli/agents.md#uran-env) |
| 先排好任務，再交給 Agent | 「任務」<br>「設定 → 工作模式」 | [工作模式](web/modes.md)、[Task List](tasks.md) |
| 固定步驟的多 Agent 流程 | 「設定 → 功能」<br>「流程」 | [流程](web/flows.md) |
| 加入 skill、plugin、CLAUDE.md | 「設定 → Claude」 | [Claude 設定](claude-settings.md) |
| 在終端機開 session | | [CLI](cli/agents.md#uran-agent) |
| 了解防護怎麼運作 | | [架構](architecture.md)、[安全](security.md) |
