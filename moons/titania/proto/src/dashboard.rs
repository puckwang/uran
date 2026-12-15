//! 總覽的回覆 (`quota.get`、`dashboard.get`)：titania 以這些 struct 解析後再序列化給前端 (固定結構)。
//! Agent 回報的內容 (配額、tool 次數、token、指導的文字) 可以偽造，僅供參考；文字已由 core 遮蔽並換掉隱藏字元。

use serde::{Deserialize, Serialize};

/// 一個配額窗口：已用百分比 (0–100，整數) 與重置時間 (epoch 秒)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuotaWindowView {
    #[serde(deserialize_with = "crate::wire::bounded::<_, 0, 100>")]
    pub used: u16,
    pub resets_at: u64,
}

/// `quota.get`：最新一筆回報 (沒有時三個欄位都是 null)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QuotaView {
    /// 回報的 Agent 與時間 (epoch 秒)
    pub agent: Option<String>,
    pub updated: Option<u64>,
    pub five_hour: Option<QuotaWindowView>,
    pub seven_day: Option<QuotaWindowView>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrendBucket {
    pub done: u32,
    pub failed: u32,
    pub approvals: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalStats {
    pub requested: u32,
    pub decided: u32,
    pub avg_response_s: Option<u64>,
    pub expired: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentActivity {
    pub name: String,
    pub run_ms: u64,
    pub done: u32,
    pub failed: u32,
    pub tools: u64,
    pub tool_failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// 金額 (百萬分之一 USD)
    #[serde(default)]
    pub cost_micro_usd: u64,
    /// 每格：0 無、1 有活動、2 送出核准請求、3 tool 失敗
    pub strip: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewView {
    pub agent: String,
    pub name: String,
    pub repo: String,
    pub items: u32,
    pub tagged: u32,
    pub tags: std::collections::BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GuidanceView {
    pub from: String,
    pub to: String,
    pub text: String,
    pub created_ms: u64,
    pub delivered: bool,
}

/// 誘餌檔被碰到而鎖住的 Environment
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DecoyLockView {
    pub environment: String,
    pub path: String,
    pub events: Vec<String>,
    /// RFC 3339
    pub at: String,
}

/// 設定中的 Agent：Environment、模型、登記的 repo 數
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentMeta {
    pub name: String,
    pub environment: String,
    pub model: Option<String>,
    pub repos: u32,
}

/// Environment 的固定 IP (egress 紀錄的來源 IP → Environment)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnvIp {
    pub environment: String,
    pub ip: String,
}

/// 安全事件 (主機稽核最近 7 天)：`kind` 為 `decoy` (誘餌檔被碰到)、`watch_failed` (誘餌監看失敗)、
/// `login_failed` (WebUI 登入失敗)、`secret` (push 被秘密掃描擋下)。
/// `action` 為 `stopped`、`stop_failed` (停止失敗)、`unwatched`、`refused`、`blocked`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecurityEvent {
    pub ts_ms: u64,
    pub kind: String,
    pub target: String,
    pub action: String,
    /// 相關的 Environment (誘餌)；沒有時為空字串
    #[serde(default)]
    pub environment: String,
    /// 原因 (監看失敗) 或次數 (登入失敗)；沒有時為空字串
    #[serde(default)]
    pub detail: String,
}

/// agent 經 oberon 的 GitLab 操作 (主機稽核)：`kind` 為 `issue`、`mr`、`push`、`pull`、`other`；
/// `result` 為 `ok`、`pending`、`error`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitlabEvent {
    pub ts_ms: u64,
    pub kind: String,
    pub op: String,
    pub project: String,
    pub agent: String,
    pub result: String,
    /// MR 或 Issue 的編號
    #[serde(default)]
    pub iid: Option<u64>,
    /// 動作 (review 的 action、push 的分支等)；沒有時為空字串
    #[serde(default)]
    pub detail: String,
    /// 被拒或失敗的原因；沒有時為空字串
    #[serde(default)]
    pub reason: String,
    /// 任務的來源 (`mr`、`issue`、`repo`)；沒有任務時為空字串
    #[serde(default)]
    pub source: String,
}

/// 範圍內 GitLab 操作的數量 (清單截斷前)
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GitlabCounts {
    pub issue: u64,
    pub mr: u64,
    pub push: u64,
    pub pull: u64,
    pub other: u64,
}

/// agent 登記的 repo (`uran repo list`)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentRepoView {
    pub agent: String,
    pub path: String,
    pub project: String,
    pub created_ms: u64,
    /// 推送狀態：`synced`、`diverged` (與 origin 不同)、`no_remote` (origin 沒有同名分支)、`detached`、`unknown`
    pub state: String,
    /// 未推送的 commit 數 (依分支的 reflog)；算不出來時為 null
    #[serde(default)]
    pub ahead: Option<u32>,
    /// 已追蹤的檔案有沒有未提交的變更 (工作目錄與 index 比對)；讀不到時為 null
    #[serde(default)]
    pub dirty: Option<bool>,
    /// `dirty` 只因 index 改過還沒寫成 tree (可能有只加進 index 的變更；加進後又還原也會這樣)
    #[serde(default)]
    pub index_only: bool,
    /// 最後更新 (`.git` 的 index、HEAD 的修改時間)；讀不到時為 null
    #[serde(default)]
    pub updated_ms: Option<u64>,
    /// 大小 (bytes；一般檔案、不跟隨 symlink)；讀不到或檔案太多時為 null
    pub bytes: Option<u64>,
}

/// 系統用量的一格 (取樣的平均，千分比 0–1000)：CPU、RAM、Swap、磁碟；讀不到的為 null
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SystemPoint {
    #[serde(deserialize_with = "crate::wire::bounded_opt::<_, 0, 1000>")]
    pub cpu: Option<u16>,
    #[serde(deserialize_with = "crate::wire::bounded_opt::<_, 0, 1000>")]
    pub ram: Option<u16>,
    #[serde(deserialize_with = "crate::wire::bounded_opt::<_, 0, 1000>")]
    pub swap: Option<u16>,
    #[serde(deserialize_with = "crate::wire::bounded_opt::<_, 0, 1000>")]
    pub disk: Option<u16>,
}

/// `dashboard.get`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DashboardView {
    pub from_ms: u64,
    pub bucket_ms: u64,
    pub trend: Vec<TrendBucket>,
    pub approvals: ApprovalStats,
    pub agents: Vec<AgentActivity>,
    pub reviews: Vec<ReviewView>,
    pub guidance: Vec<GuidanceView>,
    /// 鎖檔讀不到時為 null (前端顯示錯誤)
    pub decoys: Option<Vec<DecoyLockView>>,
    pub agent_meta: Vec<AgentMeta>,
    pub env_ips: Vec<EnvIp>,
    /// 新到舊，最多 100 筆
    pub security: Vec<SecurityEvent>,
    /// 範圍內，新到舊，最多 200 筆
    pub gitlab: Vec<GitlabEvent>,
    /// 範圍內各類型的數量 (`gitlab` 截斷前)
    #[serde(default)]
    pub gitlab_counts: GitlabCounts,
    /// 最後一次 GitLab API 呼叫 (oberon)
    pub gitlab_polled_ms: Option<u64>,
    pub repos: Vec<AgentRepoView>,
    /// 與 `trend` 同格數；沒有取樣的格為 null
    pub system: Vec<Option<SystemPoint>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_are_strict() {
        let ok = r#"{"agent":"main","updated":1,"five_hour":{"used":42,"resets_at":2},"seven_day":null}"#;
        assert!(serde_json::from_str::<QuotaView>(ok).is_ok());
        for bad in [
            r#"{"agent":"main","updated":1,"five_hour":{"used":420,"resets_at":2},"seven_day":null}"#,
            r#"{"agent":"main","updated":1,"five_hour":{"used":-1,"resets_at":2},"seven_day":null}"#,
            r#"{"agent":"main","updated":1,"five_hour":{"used":101,"resets_at":2},"seven_day":null}"#,
            r#"{"agent":"main","updated":1,"five_hour":{"used":"42","resets_at":2},"seven_day":null}"#,
            r#"{"agent":"main","updated":1,"five_hour":null,"seven_day":null,"x":1}"#,
        ] {
            assert!(serde_json::from_str::<QuotaView>(bad).is_err(), "{bad}");
        }
    }

    /// 系統用量的一格：千分比 0–1000 或 null；範圍外、型別不對、未知欄位、缺欄位都拒絕
    #[test]
    fn system_points_are_bounded() {
        let ok = r#"{"cpu":0,"ram":1000,"swap":null,"disk":731}"#;
        assert_eq!(
            serde_json::from_str::<SystemPoint>(ok).unwrap(),
            SystemPoint {
                cpu: Some(0),
                ram: Some(1000),
                swap: None,
                disk: Some(731)
            }
        );
        for bad in [
            r#"{"cpu":1001,"ram":0,"swap":0,"disk":0}"#,
            r#"{"cpu":-1,"ram":0,"swap":0,"disk":0}"#,
            r#"{"cpu":"5","ram":0,"swap":0,"disk":0}"#,
            r#"{"cpu":5.5,"ram":0,"swap":0,"disk":0}"#,
            r#"{"cpu":5,"ram":0,"swap":0,"disk":0,"x":1}"#,
            r#"{"cpu":5,"ram":0,"swap":0}"#,
        ] {
            assert!(serde_json::from_str::<SystemPoint>(bad).is_err(), "{bad}");
        }
    }
}
