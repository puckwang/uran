# feature/project-thread-18ff91

## 已確定的決定
- [x] 修正「nested deeper than 8 levels」「unsupported file name」，支援 Skill 資料夾 (Puck 2026-12-22 清單第 2、3、16 項)
- [x] GitLab 來源改用 git 取得，不再逐檔呼叫 API (Puck 2026-12-22：「改吧，否則不會安裝欸」)
- [x] 設計取捨由委員會合議，方向偏向開放，以通知或可調替代禁用 (Puck 2026-12-22：「有問題找委員會。我偏向開放」)

## 實作規格
- 層數：`MAX_DEPTH` 16 算安裝後的路徑；讀取來源另用 `MAX_SOURCE_DEPTH` 32
- `check_content` 依安裝後的路徑檢查大小與編碼，預覽 (`placed`) 與寫入後 (`check`) 用同一個函式
- `repo_files` 以 git 取得並回清單，`repo_data` 分段讀內容 (一次 256 KiB)；oberon 在記憶體保留最近 3 份
- 預覽的檔案清單 (不含內容) 128 KiB、內容 128 KiB、原因 100 項，整個回覆在一行 1 MiB 以內；列不下的會執行程式的檔案數寫在原因最前面
- 遠端來源寫到磁碟之前就檢查路徑碰撞 (`check_collisions`)
- 判斷檔案是否會執行程式時，路徑以 `path_key` 正規化 (Unicode case folding，同 macOS)：`hookſ/` 與 `hooks/` 相同
- 可能增加總大小的寫入 (WebUI 的檔案樹、`uran config edit`) 先檢查總量

## 自行決定的細項
委員會 (3 位獨立成員) 決定，待 Puck 追認；要改回來時改括號內的常數或函式：
- 層數固定 16，不做設定鍵 (3:0；`claude::MAX_DEPTH`)
- GitLab 檔名比照 GitHub 的規則 (3:0；`gitlab_src::check_file_path`)
- 二進位檔可以加入，和會執行程式的內容一樣要輸入來源的 repo (3:0；`claude::check_content`、`Prepared::strict`)
- `skills/`、`plugins/` 單檔 8 MiB，全部 4096 檔、64 MiB (方向 3:0；數字 2:1，另一位主張單檔 2 MiB；`claude::MAX_ASSET_BYTES`、`MAX_FILES`、`MAX_TOTAL_BYTES`)
- 資料夾內的 skill 一次全部加入，不做 `--only` (3:0；`claude_cmd::plan_skills`)
- GitHub 來源的層數 16 改為 32 (與本機、GitLab 的來源相同；`moons/oberon/src/github.rs` 的 `MAX_DEPTH`)
- GitLab 來源不經 mirror，而是 `--depth 1 --filter=blob:none` 取 tree 後只下載路徑底下的內容 (`moons/oberon/src/files.rs`)：mirror 第一次要抓全部歷史，而且 agent 讀得到；代價是每次更新都重抓那個資料夾
- Git LFS 的檔案照樣加入 pointer，只在預覽提示 (`Prepared::notes`)
