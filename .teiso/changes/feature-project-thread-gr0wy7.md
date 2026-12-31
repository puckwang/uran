# feature/project-thread-gr0wy7

## 已確定的決定
- [x] 加設定讓 Agent 建立、刪除自己的 database，預設關閉，並納入備份與還原；帳號管理與 superuser 不開放 (Puck 2026-12-30)
- [x] 併入 0.12.0 (Puck 2026-12-31)

## 實作規格
- [x] `db.create_databases`：daemon 執行 `ALTER ROLE`，不重啟；一主一備以主庫那台為準
- [x] 開放之前先把 `agent_db` 的 owner 改為 `postgres`
- [x] 備份與還原含 Agent 建立的 database，`--database` 只還原一個
- [x] 換成備庫之前，每一個 database 都要備份到

## 自行決定
- [x] 合計上限 2 GiB：先 `agent_db`，再由小到大，其餘略過並通知
- [x] 關閉時保留已建立的
- [x] 還原時不刪除備份之後才建立的
