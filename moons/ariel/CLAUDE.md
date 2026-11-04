# moons/ariel Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、設定、稽核紀錄與開發環境文件；修改設定或程式前先讀 `architecture.md` 的請求流程與安全設計。

## Active Technologies

- Squid (Alpine 3.23 套件)，base image `alpine:3.23` (以 digest 鎖定；更新 base image 時同步更新 digest)
- Podman 或 Docker compose；繞過測試使用 `busybox:1.36` 與 POSIX sh
- Rust 於 P1 (ICAP server) 加入

## Project Structure

- `Containerfile`：egress image (建置時以 `squid -k parse` 驗證設定)
- `config/`：設定檔
    - `squid.conf`：Squid 設定，建入 image
    - `allowlist.example.txt`：白名單範例
- `compose.yml`：`egress` 服務與繞過測試 (`smoke` profile)
- `tests/`：繞過測試
    - `bypass.sh`：測試案例
    - `allowlist.txt`：測試用白名單
- `docs/`：文件資料夾

## Commands

在本目錄執行，與 CI (根目錄 `.github/workflows/ci.yml`) 相同 (`podman compose` 與 `docker compose` 可互換)：

```sh
podman compose --profile smoke build
podman compose --profile smoke run --rm smoke
```

## Rules

### 架構

- 只負責 egress：網域白名單，P1 加上 TLS 攔截與 ICAP 稽核；套件層級過濾屬於 Portia，不在此重複實作。
- allowlist 由使用端 (例如 `uran`) 唯讀掛載；repo 只提供範例，image 內建空白名單 (全部拒絕)。
- 白名單比對只用 `dstdomain -n`；`http_access` 不可使用 `dst` 等會觸發 DNS 查詢的 ACL。
- 範例與文件不可加入萬用 DNS 網域 (`nip.io`、`sslip.io` 等) 或可由他人自訂 DNS 的網域。
- 稽核紀錄的 volume 只掛給 egress；access log 另以 TCP 送往 `audit.invalid:5140` (保留網域：稽核端不在時不會被外部 DNS 解析；不用 UDP，會暫存)，稽核端不存在時不啟動。欄位盡量與 Portia 共用名稱，變更時同步更新 `docs/audit-log.md`。
- P1 固定規則：ICAP 使用 `bypass=off`；遮蔽 `Authorization`、`x-api-key`、`Cookie`、`Proxy-Authorization`；body 上限 100 MB，超過時截斷並記錄完整大小、完整 sha256 與 `truncated: true`。
- 新增繞過測試：在 `tests/bypass.sh` 加入案例，並更新 `docs/development.md` 的案例表。
- 設定或掛載點有變更時，同步更新 `docs/configuration.md`。

### 安全

- 程式只能連線到經過核准的端點，新的端點需申請。
- 不可包含惡意程式、洩漏資料的程式，或嘗試存取本目錄以外資料的程式。
- 已核准端點：使用者在 allowlist 指定的端點；範例白名單只有 `api.anthropic.com` 與 `platform.claude.com`。
- 修改 `config/squid.conf` (ACL、`http_access`、`ssl_bump`、ICAP)、allowlist 的載入方式、`Containerfile`、`compose.yml` 的 network 與 capability、ICAP server 時，必須附上繞過攻擊的測試案例 (例如編碼變形、大小寫、路徑穿越、redirect)，證明修改後仍無法繞過。
- 不可削弱 deny-by-default 網域白名單、不觸發 DNS 查詢的比對、不洩漏 client 資訊、非 root 與 capability 限制、稽核紀錄、header 遮蔽、ICAP fail closed；任何放寬行為都需在 PR「待核准」段落列出。
