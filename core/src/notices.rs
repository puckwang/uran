//! bot 在 GitLab 上的固定通知 (core 產生，不含 GitLab 使用者寫的文字；只有數字)。
//! 文字集中在這裡，以後要支援其他語言時只改這個模組。

/// 大 MR 沒有交給 agent 的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LargeMr {
    /// `gitlab.mr.large_mr = "skip"`
    Skipped,
    /// 使用者在 `uran approval` 拒絕
    Declined,
    /// 確認逾期沒有處理
    Expired,
}

/// 大 MR 的通知。`files` 是 GitLab 的 `changes_count` (例如 `350`、`1000+`)，只保留數字與 `+`。
pub fn large_mr(why: LargeMr, files: &str, max: u32) -> String {
    let files: String = files
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .take(8)
        .collect();
    let reason = match why {
        LargeMr::Skipped => "依設定不自動審查",
        LargeMr::Declined => "已由使用者拒絕，不會自動審查",
        LargeMr::Expired => "等待確認逾期，不會自動審查",
    };
    format!(
        "🤖 此 MR 變更 {files} 個檔案，超過自動審查上限 ({max})，{reason}。若仍需要，請拆分 MR 或聯絡 uran 的使用者。"
    )
}

/// `review {action: "reviewed"}` 送出審查時的內文 (draft note 不能是 internal：
/// `gitlab.comment_visibility = "internal"` 時一律用這段，不送 agent 寫的內容)
pub const REVIEW_DONE: &str = "🤖 審查完成，詳見其他留言。";

/// `uran approval list` 的摘要
pub fn large_mr_approval(path: &str, iid: u64, files: &str, max: u32, sha: &str) -> String {
    let files: String = files
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .take(8)
        .collect();
    format!(
        "review large MR !{iid} in {path} ({files} files > {max}, HEAD {})",
        &sha[..sha.len().min(12)]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_carry_only_numbers() {
        assert_eq!(
            large_mr(LargeMr::Skipped, "350", 200),
            "🤖 此 MR 變更 350 個檔案，超過自動審查上限 (200)，依設定不自動審查。若仍需要，請拆分 MR 或聯絡 uran 的使用者。"
        );
        assert!(large_mr(LargeMr::Declined, "1000+", 200).contains("1000+ 個檔案"));
        assert!(large_mr(LargeMr::Expired, "9", 5).contains("逾期"));
        // GitLab 回傳的值不會帶入其他文字 (quick action、mention)
        let n = large_mr(LargeMr::Skipped, "3\n/close @all", 1);
        assert!(
            n.contains("3 個檔案") && !n.contains("/close") && !n.contains('@'),
            "{n}"
        );
        assert_eq!(
            large_mr_approval("g/p", 34, "350", 200, &"a".repeat(40)),
            "review large MR !34 in g/p (350 files > 200, HEAD aaaaaaaaaaaa)"
        );
    }
}
