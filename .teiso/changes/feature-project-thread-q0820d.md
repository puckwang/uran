# feature/project-thread-q0820d

從 WebUI 設定 SSH 登入。

## 已確定的決定
- [x] 在 WebUI 新增 SSH 登入的設定 (Puck 2026-12-23：「介面呢」「新增吧」)
- [x] uran 從使用者的電腦連到使用者填的主機抓取指紋，按「加入」就生效，不必 `uran confirm` (Puck 2026-12-23：「更正，照你建議」，取代先前選擇卡的「指紋自己貼」)
- [x] 事後審查：文件與 code 一起完成，push 前先問 Puck

## 實作規格
- 三個 op：`ssh.scan`、`ssh.add`、`ssh.remove`；型別在 `moons/titania/proto/src/ssh.rs`，core 在 `core/src/commands/web_ssh.rs`，移除與重新載入共用 `core/src/commands/ssh.rs`
- key 以既有的 `rcgen` 產生 ed25519，自行編成 OpenSSH 格式，不加新套件
- `ssh.scan` 只解析一次名稱，檢查所有位址後以 IP 連線，避免檢查後改指向本機 (DNS rebinding)

## 自行決定的細項
- 提案寫「加入時的指紋與剛才抓到的不同就拒絕」；改為 `ssh.add` 直接固定使用者核對過的 host key，不再抓第二次。效果相同：登入時主機的 key 不符就拒絕
- 一把 key 只設一個目的地，不能修改，移除後重加
- `uran ssh list` 多一欄公鑰，讓使用者在 WebUI 之外核對
- `ssh.scan` 的上限為每分鐘 10 次，避免用來掃描網路
