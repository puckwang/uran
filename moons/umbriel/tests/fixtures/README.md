# 測試用憑證

只給 `tests/proxy.rs` 使用，不是秘密，也不會進入 image：`ca.pem` 簽發 `dev.pem` (`app.localhost`、`api.localhost`)，`dev.key` 是它的私鑰。CA 的私鑰產生後就丟棄；有效 100 年。
