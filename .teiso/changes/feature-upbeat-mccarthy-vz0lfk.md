# feature/upbeat-mccarthy-vz0lfk

## 已確定的決定
- [x] `web.hostname` 接受 `<名稱>.localhost`，沒有自備憑證時由既有的本機 CA 簽葉憑證，不需要 `uran web cert` (對話；另寫入 `docs/web.md`、`docs/configuration.md`)
- [x] `web.hostname` 預設改為 `uran.localhost` (回覆提問；另寫入 `docs/configuration.md`)
- [x] 新增設定遷移：`web.hostname = "localhost"` 且沒有自備憑證時改為 `uran.localhost`，有自備憑證或其他名稱時不變 (回覆提問；另寫入 `docs/configuration.md`)
- [x] 文件中「本機 CA 只能簽 `localhost`」更正為也能簽 `*.localhost` (對話；另寫入 `docs/web.md`、`docs/architecture.md`)
- [x] 公開 DNS 指到 `127.0.0.1` 的自訂網域列為已知風險 (對話；另寫入 `docs/architecture.md`)
- [x] 審查模式：事前審查 (回覆提問)
- [x] `.gitignore` 只忽略 `.teiso/branches/`，開發紀錄 `.teiso/changes/` 入庫 (回覆提問)

## 實作規格
- 判定：`WebHost::is_localhost()` (`moons/titania/proto`)，`localhost` 或以 `.localhost` 結尾；只在已通過 `WebHost` 驗證 (小寫、無尾點、無空 label) 的值上判定
- 本機 CA 不重發，名稱限制維持 `permitted;DNS:localhost`；葉憑證的 CN 與 SAN 只有 `web.hostname`
- `tls::ensure_web` 接收 `web.hostname`：不是 `is_localhost()` 時回錯誤，不簽；狀態檔 `web-state.json` 新增 `leaf_dns`，與 `web.hostname` 不同時重簽 (舊狀態檔沒有此欄位，升級後重簽一次)
- `uran web cert --remove`、`prepare`、`session`、`uran web trust` 原本以 `== DEFAULT_HOSTNAME` 判斷的地方改用 `is_localhost()`
- `DEFAULT_HOSTNAME` 改為 `uran.localhost`
- 遷移的 `run` 改收 `&Env { confirmed, web_custom_cert }`；`web_custom_cert` 是 `~/.uran/tls/web-custom.crt` 或 `.key` 任一存在 (含 symlink 等異常狀態，視為有，不遷移)
- `2026120801_web_hostname`：`web.hostname = "localhost"` 且沒有自備憑證 → `uran.localhost`；有自備憑證且沒有 `web.hostname` 鍵 → 明寫 `localhost`，維持舊行為；其他不變；不放寬權限，自動套用
- 測試：`tls.rs` 以 openssl 驗證 `uran.localhost`、`a.b.localhost` 葉憑證在名稱限制下通過；`ensure_web` 對 `uran.home.test`、`localhost.evil.example`、`xlocalhost.example`、`uran.localhost.example` 不簽；`xlocalhost`、`127.0.0.1` 等在 `WebHost::parse` 就被拒絕 (proto 測試)

## 自行決定的細項
- `web.hostname` 不是 `localhost`、`*.localhost` 時，`uran web trust` 只說明不使用本機 CA，不產生 CA
- `uran web cert --remove` 的提醒改為建議 `uran config set web.hostname uran.localhost --yes`
- titania 的整合測試 (`tests/server.rs`、`tests/cli.rs`) 的 init 明寫 `hostname: localhost`，因為 fixture 憑證只涵蓋 `localhost`
- `ensure_web` 對不是 `*.localhost` 的名稱回錯誤且不動既有的檔案 (呼叫端已先擋，這是第二道)
- `uran web cert --remove` 在 `web.hostname = localhost` 時建議改用 `uran.localhost` (code review)
- 未修的 nit：沒有 `web.hostname` 鍵但有自備憑證時遷移會明寫 `localhost`，行為不變；`leaf_dns` 讓降版時重新產生 CA，但 `config_version` 已讓舊版拒絕啟動
