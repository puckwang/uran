# feature/optional-browser

## 已確定的決定
- [x] 移除內建 .NET，Chromium 與 Playwright 改成可選 (Puck 2026-12-24)
- [x] 元件取自官方 container image，固定 digest (Puck 2026-12-23，沿用)

## 自行決定的細項
- 現有的 Environment 由設定遷移加上 `dotnet@10.0`、`playwright@1`，新的不預設安裝
- 用 `mcr.microsoft.com/playwright` 而不自己建置：與其他元件同一套檢查，不增加端點；代價是下載約 1 GB (含用不到的 Firefox、WebKit)
- 自動補裝遇到建立未滿 3 天的 image 時用前一個完整版本：`dotnet/sdk:10.0` 常重建，否則升級後可能幾天沒有 .NET
- 函式庫由 env-store 以 `readelf` 找出，glibc 用 agent image 的；`DEPENDENCIES_VALIDATED` 標記讓 Playwright 不檢查系統函式庫
