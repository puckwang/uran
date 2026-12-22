/// 環境不足 (缺工具、不是 root) 時略過測試並印出原因；環境變數 `require` 為 1 (CI) 時改為失敗，不會默默略過
pub fn skip(require: &str, why: &str) {
    assert!(std::env::var(require).as_deref() != Ok("1"), "{why} ({require}=1)");
    eprintln!("skipped: {why}");
}
