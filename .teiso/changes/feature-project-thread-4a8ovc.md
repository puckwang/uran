# feature/project-thread-4a8ovc

## 已確定的決定
- [x] 寫入前自動修正 volume 的擁有者，核准一次性容器使用 `CAP_CHOWN` (Puck 2026-12-28 決定卡「兩項都做」)
- [x] WebUI 顯示 env-store 的實際錯誤 (同上)

## 實作規格
- env-store 開始前檢查 volume 的擁有者是不是自己，不是時以 4 結束；uran 在 Podman 才執行 env-owner，並重試一次
- 失敗的原因取自 stderr：去掉 compose 的進度、provider 提示與重複的指令，接成一行，最多 300 字元；沒有內容時顯示結束碼

## 自行決定的細項
- 擁有者不對時才修正，不在每次安裝前另開容器檢查：正常的情況不多花時間
- `CHOWN` 只給獨立的 env-owner，env-store 維持沒有 capability
- 原因：Podman 5.0 到 5.2 對 keep-id 的容器多做一次 uid 換算 (`fixVolumePermissions`)，5.3.0 已修正；在 Linux 以 5.0.1 重現
