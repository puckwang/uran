# 開發環境

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose --profile dev run --rm dev` |
| 建置含前端的 image | `podman build -f Containerfile -t titania:dev .` |

| 測試 | 內容 |
|---|---|
| `src/` 單元測試 | base64、nonce 與 SRI 注入 |
| | 請求檢查：Host、Origin、Sec-Fetch-Site、Content-Type、查詢字串 |
| | 路徑白名單、session 過期、cookie 屬性 |
| | 登入退避的精確數值、安全 header |
| | 控制通道的行長度與 init |
| `tests/server.rs` | 在測試中啟動 `serve` 與假的 core，以 TLS client 送原始 HTTP/1.1 |
| | 端到端行為 |
| | 繞過案例：Host 變形、Sec-Fetch-Site、Origin、CSRF、Content-Type |
| | 繞過案例：多欄位、重複 key、路徑穿越、未登入 |
| | 繞過案例：HTTP/2 與 h2c、平文 HTTP |
| | 只有 cookie 時，以 route 表列舉每個 API 都被拒 |
| | 新 API 的查詢字串與 body 的繞過：未知、重複、型別、範圍、prompt、萬用字元 |
| | WebUI 事件：查看的合併、輪詢不記 |
| | 登出其他 session |
| | `X-Uran-CSRF` 與 `X-Uran-Poll` 的變形 |
| | 即時更新：與 GET 相同的資料與 `age`、共用抓取 (含正規化後相同的 topic)、寫入後重取、抓取的並行上限、登出與 session 被換掉後結束、串流與 topic 的上限、topic 的白名單與正規化 |
| | 送往 core 的請求：同時最多 8 個，逾時不釋放名額 |
| | 登出、淘汰、重新登入後的舊 token |
| | 任何回應都不含 token |
| `tests/cli.rs` | 執行 binary |
| | `control`：stdin 立即結束時 exit 0 |
| | `pipe` 經 stdio 轉送 TLS |
| | `health` |
| | `serve` 未啟動時，`control`、`health`、`pipe` exit 2 |

- `tests/fixtures/` 的 CA 與 `localhost` 憑證、私鑰只供測試，以 openssl 產生，有效 100 年。
- SRI 的期望值以 `openssl dgst -sha384 -binary <檔案> | base64` 獨立驗算。

沒有 core 時的手動確認：

```sh
export TITANIA_SOCKET=/tmp/t/control.sock TITANIA_LISTEN=127.0.0.1:18443 TITANIA_WEB=web/dist
cargo run -- serve &
# 以 control 送出 init 的一行 JSON (格式見 protocol.md)
curl --cacert tests/fixtures/ca.pem --connect-to localhost:1781:127.0.0.1:18443 \
  -H 'Sec-Fetch-Site: none' https://localhost:1781/
```
