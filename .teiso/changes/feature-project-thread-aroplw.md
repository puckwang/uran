# feature/project-thread-aroplw

## 已確定的決定

- 「立即送出」立即中斷回合，直接插話。
- 一般送出，以及 Agent 與 Thread 之間的訊息，都以 `additionalContext` 告訴 Agent 有訊息，請它先停下來讀。
- Enter 照舊排入；⌘Enter 或排入那一列的「立即送出」才中斷。
- 不加傳話的則數限制與防互相打斷。

## 實作規格

- 中斷與插話用同一個 claude 程序的 stdin：先 `control_request` `interrupt`，再一行使用者訊息；以 `--replay-user-messages` 的 uuid 確認送達。
- hook 拿到的訊息附送達碼。claude 的輸出出現含這個碼的 hook 結果，才從排入中移除，否則之後再交。
- core 只回給進行中的回合，請求要來自那個 Environment 的固定 IP。
- 附加檔案存在 `uploads/<Environment 的編號>/`，每個 Environment 只掛自己的；編號重複使用之前清空。

## 自行決定的細項

- 平行的 tool 同時做完時只由一個帶訊息。
- 超過 9000 bytes 的訊息不截斷，請 Agent 結束回合再送：Claude Code 的 `additionalContext` 有長度上限。
- `/名稱` 自己成為一個回合：前後有其他文字時 claude 不展開。
- 不在清單上的 `/名稱` 當成文字：避免 `/clear` 在對話中執行。
- 附加的檔案不掃描秘密：是使用者自己選的，擋下會影響正常使用；憑證檔名仍拒絕。
