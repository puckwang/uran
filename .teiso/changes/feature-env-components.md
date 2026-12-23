# feature/env-components

## 已確定的決定
- [x] 只做快速選環境 (.NET、Node.js、Rust、Python，可複選)；使用者自己的 `Containerfile` 之後再談 (Puck 2026-12-23 決定卡)
- [x] 不用 mise，工具取自官方 container image (Puck 2026-12-23：「好，改曲官方 Image 好了」)
- [x] 核准新端點：`registry-1.docker.io`、`auth.docker.io`、`mcr.microsoft.com`、`static.rust-lang.org`；crates.io 勾 Rust 時才問 (Puck 2026-12-23 決定卡)

## 實作規格
- 元件放在共用的 named volume `env-components`，agent 唯讀掛在 `/opt/env`
    - `t/<種類>/<完整版本>-<digest 前 12 碼>/`：一個版本的檔案，寫好後不再改變
    - `g/<slot>.<亂數>/`：一個 Environment 的內容；`e/<slot>` 是指向它的 symlink，以 rename 切換
- `create` 不啟動官方 image 的容器，以引擎的 `cp` 取出；Rust 例外，執行 `rustup component add clippy rustfmt`
- 設定在安裝成功後才寫入；核准的元件由 daemon 的 `retry_approvals` 在背景安裝
- 鎖的順序：`state/env-components.lock` → `state/env-components-egress.lock` 或全域鎖；持有全域鎖時只嘗試取得

## 自行決定的細項
- uran 自己用的 Node.js 不搬到 `/opt/uran/node`：都以絕對路徑 `/usr/local/bin/node` 執行，與 `/opt/env` 不衝突
- 用 bookworm 版的官方 image：trixie 的 Python `ssl` 在 Ubuntu 24.04 載入失敗
- 相同 `<種類>@<版本>` 由所有 Environment 共用一份，更新時一起變
- `request_component` 沿用 `package_requests` 開關，不另加設定
- `component` 不能由主對話代核准，留給使用者；`permissions.component` 可改成 `notify`、`silent`
- 每個 Environment 最多 12 個；版本只收數字，不收 `lts`、`stable`
- `bash-rules` hook 改以 `/usr/bin/python3 -I` 執行：PATH 上的 `python3` 可能是使用者選的版本
- env-store 以容器內的 root 執行 (沒有 capability 與網路)：檔案的擁有者不能是 agent
- 失敗分成暫時的 (鎖、服務未啟動、稽核) 與確定的：暫時的保持 approved，下一輪再試
- 更新時已安裝的同一個 image 重用，不重新取出；清除前確認沒有 session 與程式使用 `/opt/env`
