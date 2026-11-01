# ADR 0001：Uran System 架構

| 項目 | 內容 |
|---|---|
| 狀態 | 已採納 |
| 日期 | 2026-11-01 |
| 取代 | yado (claude-dev) PoC |

## 背景

yado 以 Podman 在本機執行 Claude Code，網路 deny-by-default，驗證了「給 agent 安全執行的環境」可行。yado 的已知缺口：

| 缺口 | 對應的後續設計 |
|---|---|
| 白名單網域整個開放 (例如 registry) | 套件改走 Portia；egress 改由 Ariel 稽核 header 與 body |
| 稽核紀錄 agent 寫得到 | 稽核由 egress 容器寫入，volume 不掛給 agent |
| 所有 session 共用一個容器 | `uran claude` 每個專案一個容器 |
| OAuth token 對 agent 可見 | 後續 LLM gateway |
| 一個 session 被 prompt injection 後可經訊息影響其他 session | 跨容器預設不互通 |

## 決策

### 定位與命名

Uran System 提供給 agent 安全執行的環境，可外接自主開發、自主審核等工作。名稱取自天王星：**核心為 `uran`，周邊服務以天王星的衛星命名**。

| Repo | 角色 | 名稱由來 |
|---|---|---|
| `uran` | 核心：主機 CLI＋組裝設定 (agent 容器、compose) | 天王星 |
| `uran-portia` | 套件 proxy：npm、NuGet、PyPI 白名單與稽核 | 《威尼斯商人》的 Portia，嚴格依字面裁決 |
| `uran-ariel` | egress proxy：網域白名單、header 與 body 稽核 | 《暴風雨》替 Prospero 傳訊的精靈，所有對外傳遞都經過它 |

保留名稱：Ophelia (與 Cordelia 為 ε 環內外側牧羊犬衛星，適合另一個守邊界的服務，例如 LLM gateway)。

### 架構

```
Mac 主機 ── uran CLI (只在主機執行)
 │
 └─ Podman machine
    ├─ agent 容器 (每個專案一個，uran-<專案>) ─┐ internal network，無對外路由
    │                                        │
    ├─ egress ───────────────────────────────┼──▶ api.anthropic.com、github.com
    ├─ portia ───────────────────────────────┼──▶ npm、NuGet、PyPI
    └─ db (PostgreSQL)                       │
```

| 元件 | 生命週期 | 說明 |
|---|---|---|
| egress、portia、db | 常駐，`uran up` 啟動 | 守門類服務 |
| agent 容器 | `uran claude` 建立，最後一個 claude 結束時移除 | 主程序為閒置的 init，claude 一律以 `exec` 啟動 |

### Repo 與衛星的取得

| 項目 | 決策 | 理由 |
|---|---|---|
| Repo 結構 | 每個衛星一個 repo | 各自演進與審查 |
| 取得方式 | 主機腳本依 `satellites.lock` clone 到 `.build/<衛星>` (不進版控) 後建置 | 不需 submodule 操作，也不需 registry |
| 版本鎖定 | `satellites.lock` 記錄 repo 與**完整 commit SHA**；checkout 後驗證 `HEAD`，不一致即中止 | tag、branch 可被移動；fail closed |
| 認證 | 使用主機既有的 git 認證，不進 image | image 不放秘密 |
| 工作類 agent | 先放在 `uran` 內，長出獨立程式或 image 後再拆成衛星 | 初期只有 prompt 與腳本 |

### CLI

Rust，架構比照 `uran-portia`。測試與 lint 在容器內執行；macOS binary 於 macOS VM 原生建置 (不做跨平台編譯)。

| 指令 | 用途 |
|---|---|
| `uran build` | 依 `satellites.lock` clone 衛星、驗證 SHA、建置 image |
| `uran up`、`down`、`status` | 常駐服務的生命週期 |
| `uran claude [-p 專案] [-- 參數]` | 容器 `uran-<專案>` 不存在則建立，存在則 `exec` 進去再開一個 claude |
| `uran logs`、`audit` | 服務 log 與稽核紀錄 |

| 規則 | 說明 |
|---|---|
| 只在主機執行 | 不放進任何 image；修改白名單等操作只有主機能做 |
| 不綁定容器引擎 | 自動偵測 `podman compose` 或 `docker compose`，可由設定指定 |
| 同名共用容器 | 需要多個 Claude 協作時放在同一個容器；需要隔離時以名稱區分 (例如之後的 `--role review`) |

### 網路與稽核

| 階段 | egress | 可見度 |
|---|---|---|
| P0 | `uran-ariel`：由 yado 遷移的 Squid CONNECT 白名單 | 時間、來源、`host:port`、bytes |
| P1 | `uran-ariel`：原地加上 Squid `ssl_bump`＋Rust ICAP REQMOD server | 另含 request header 與 body |

Ariel 的設計：

| 項目 | 決策 |
|---|---|
| 實作 | Squid 負責 TLS 與 HTTP；Rust 只實作 ICAP server (記錄後回 204)。不自寫 MITM proxy，以縮小攻擊面 |
| 稽核失效 | ICAP `bypass=off`，稽核服務無法使用時拒絕請求 (fail closed) |
| CA 私鑰 | 只在 egress 容器 (執行期產生或由主機掛入)，不進 image |
| header | `Authorization`、`x-api-key`、`Cookie`、`Proxy-Authorization` 遮蔽，只記錄是否存在或 hash |
| body | 邊收邊寫入磁碟、邊算 sha256，不整份放在記憶體；以 sha256 命名存檔，JSONL 只記 hash 與大小 |
| body 上限 | 100 MB；超過時截斷並放行，記錄完整大小、完整 sha256 與 `truncated: true` |
| response | 只記錄 header 與大小 |
| 稽核存放 | volume 只掛給 egress 容器 |
| 欄位 | 與 Portia 共用 `ts`、`client_ip`、`method`、`decision`、`reason`、`status`、`duration_ms` 等名稱 |

### Git 與憑證

| 項目 | 決策 |
|---|---|
| 平台 | GitHub |
| Token | fine-grained PAT，只授權指定 repo，只給 `contents: write`；只提供給 `github.com` |
| 預設分支保護 | GitHub ruleset 於伺服器端強制，不只靠 deny 規則 |
| `gh` CLI | 不提供；白名單不含 `api.github.com`。之後擴充需列入「待核准」 |

### Session 間溝通

先驗證共用 `claude-home` 能否跨容器使用 SendMessage；不行時以「同名共用容器」滿足協作需求，mailbox 衛星留待日後。

## 階段

| 階段 | 範圍 |
|---|---|
| P0 | 專案骨架 (本 ADR)；CLI `build`、`up`、`down`、`status`、`claude`、`logs`；由 yado 遷移 agent 容器、db、managed-settings；Squid 白名單遷移至 `uran-ariel`；接上 Portia 與 Ariel；GitHub 憑證 |
| P1 | `uran-ariel` 的 TLS 攔截與 ICAP 稽核；`uran audit` |
| P2 | 工作類 agent (自主開發、自主審核)、`--role`、無人看守任務 |
| P3 | 容器外的 audit collector、LLM gateway、必要時的 mailbox |

## 待核准

| 項目 | 內容 |
|---|---|
| 新 crate | CLI 實作時批次申請，附證據 |
| CI 工具 | 加入 shellcheck、hadolint 等時申請 |
| 外部端點 | 已核准：`api.anthropic.com`、`github.com`；其他新增需申請 |

## 待驗證

| 項目 | 驗證方式 |
|---|---|
| 共用 `claude-home` 能否跨容器 SendMessage | P0 實測 |
| Squid `ssl_bump`＋ICAP 在 `bypass=off` 下的行為 | P1 實測 |
| 稽核紀錄的磁碟用量 | P1 實測後決定保存天數與是否壓縮 |
| macOS VM 建置的 binary 在主機上可直接執行 | P0 實測 |

## 已知風險

| 風險 | 說明 |
|---|---|
| 白名單網域可外洩資料 | P1 以 body 稽核偵測，無法完全阻擋 |
| 以攻擊者的 API key 呼叫 `api.anthropic.com` | header 稽核可發現 (key hash 不同)；LLM gateway 才能阻擋 |
| TLS 攔截後稽核目錄等同所有 prompt 與程式碼的副本 | 只掛給 egress，主機端訂定保存期限 |
| OAuth token 對 agent 可見 | LLM gateway 之前無法隱藏 |
| 與 Podman VM 共用 kernel | 容器隔離的固有限制 |
