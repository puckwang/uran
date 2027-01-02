# 調整設定

1. `uran_info` 看目前值；預設值不列，查 `docs/configuration.md`、`docs/gitlab/configuration.md` 與 `docs/github/configuration.md`。
2. 說明這個設定做什麼、改了有什麼影響；放寬的要說會多允許什麼。使用者同意後再提出。
3. 依下表選方式。

| 要改的 | 方式 |
|---|---|
| 自己的模型、context、同時任務數 | `tune_self`，見 [improve.md](improve.md) |
| 允許一個套件 | `request_package {ecosystem, name, reason}` |
| 一次要裝很多白名單外的套件 | `request_learn_mode {minutes, reason}`；期間所有 Agent 都不擋套件，選夠用的最短時間 |
| 允許一個網域 | `propose_setting {key: "network", value: "<網域>", reason}` |
| 其他 `uran config` 的設定 | `propose_setting {key, value, reason}` |
| 把容器的服務開給使用者看 | `request_forward {port, name?, reason}`；有 `name` 時以 `https://<name>.localhost` 開啟 |
| 讓其他主機的 Agent 連自己容器的 server | `share_server {port, to, minutes?}`；使用者要先執行一次 `uran host share-server` |
| `propose_setting` 拒絕的 | 給使用者指令，或 WebUI 的位置 |

## `propose_setting`

- 使用者核准後由 uran 寫入，不要自己重試。被拒絕就停下。
- `value` 取代整個值。清單要先讀目前值，加上新的項目，整份送出；漏掉的項目會被移除。
- `null` 恢復預設值。
- 回 `restart_needed` 或說明要 `uran start` 時，告訴使用者：有 session 時容器可能要等它結束才重建。
- 一次只提一個改動，讓使用者看得懂。

## 只能由使用者改的

- 監督 Agent 的設定、權限 (`uran permission`)、內容掃描的規則與工具結果的檢查 (`uran scan`)、秘密、`workspace`、`gitlab.url`、WebUI 的登入與位址、`agent.apt_packages`、SSH 金鑰。
- 其他 Agent 與其他 Environment 的設定。
- 含 port 的 `<主機>:<port>` 與 IP (只寫 IP 為 80、443)：`uran network allow <主機>:<port> --yes`。

指令在 `docs/cli/`：網路與套件看 `policy.md`，Agent 與 Environment 看 `agents.md`，其他看 `README.md`。
