# 開發環境

編譯、測試、lint 都在容器內進行，主機只需要 Podman 或 Docker。設定見 [`compose.yml`](../compose.yml)。

## 服務

| 服務 | profile | 用途 |
|---|---|---|
| `dev` | `dev` | Rust 工具鏈，掛載原始碼，用來編譯與測試 |

> 備註：以下指令以 `podman compose` 為例，換成 `docker compose` 相同。

## 常用指令

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose run --rm dev` |
| 格式與 lint 檢查 | `podman compose run --rm dev sh -c "rustup component add rustfmt clippy && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings"` |
| 授權檢查 | `podman compose run --rm dev sh -c "cargo install --locked cargo-deny --version 0.20.2 && cargo deny check"` |
| 清除編譯快取 | `podman compose down -v` |

> 備註：授權檢查每次都會重新安裝 cargo-deny，較慢；CI 的 `licenses` job 也會執行。

## macOS binary

CLI 在主機 (Apple Silicon) 上執行，於 macOS VM 內原生建置，不做跨平台編譯：

```sh
cargo build --release --locked
```

產出 `target/release/uran`，複製到主機的 `PATH` 中。
