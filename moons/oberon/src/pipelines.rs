//! agent 讀得到的 pipeline 與 job：只限這個 MR 的 (含同一個 commit 的 child pipeline)，
//! 以及使用者設定的 job log 範圍 (`gitlab.read.*`，core 每次呼叫時帶來)。另有重跑與觸發 pipeline 的檢查。

use serde::Deserialize;

use crate::gitlab::{GitLab, Job, MergeRequest, PipelineRef};

/// 一個 pipeline 最多看幾個 child pipeline (含 child 的 child)
pub const MAX_CHILDREN: usize = 10;
/// 找 child pipeline 時最多看幾個同一個 commit 的 pipeline
const MAX_ROOTS: usize = 5;

const NOT_OURS: &str = "no such job or pipeline in this merge request (list them with jobs = true)";
pub const IN_FORK: &str =
    "the pipeline ran in the fork the merge request comes from; its test report and job logs are not available";

/// 哪些 job 的 log 給 agent 讀
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRules {
    /// `all`、`failed`；其他為不給讀 (fail closed)
    mode: String,
    /// 名稱或 stage 符合的不給讀 (`*` 為任意文字，不分大小寫)
    exclude: Vec<String>,
}

impl LogRules {
    /// 不給讀的原因；可以讀時為 `None`
    pub fn refuse(&self, j: &Job) -> Option<String> {
        match self.mode.as_str() {
            "all" => {}
            "failed" if j.status == "failed" => {}
            "failed" => {
                return Some("only the logs of failed jobs are readable (gitlab.read.job_logs = failed)".into());
            }
            _ => return Some("job logs are turned off (gitlab.read.job_logs = off)".into()),
        }
        self.exclude
            .iter()
            .find(|p| matches(p, &j.name) || matches(p, &j.stage))
            .map(|p| format!("the job matches {p:?} in gitlab.read.exclude_jobs"))
    }
}

/// `pattern` 的 `*` 為任意文字，其他字元逐字比對，不分大小寫
fn matches(pattern: &str, s: &str) -> bool {
    let (pattern, s) = (pattern.to_lowercase(), s.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = s.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for p in middle {
        let Some(i) = rest.find(p) else { return false };
        rest = &rest[i + p.len()..];
    }
    rest.ends_with(last)
}

/// `root` 之下的 child pipeline
#[derive(Debug, Default)]
pub struct Children {
    pub ids: Vec<u64>,
    /// 觸發了幾個不在這裡的 (其他專案或其他 commit)
    pub others: usize,
    /// 超過 [`MAX_CHILDREN`]
    pub more: bool,
}

/// 只認同一個專案、同一個 commit 的：`trigger` 也能啟動其他專案或分支的 pipeline，那些不屬於這個 MR
pub async fn children(gl: &GitLab, project: u64, root: u64, sha: &str) -> Result<Children, String> {
    let mut out = Children::default();
    if !crate::git::valid_sha(sha) {
        return Ok(out);
    }
    // GitLab 的 child pipeline 最多兩層
    let mut level = vec![root];
    for _ in 0..2 {
        let mut next = Vec::new();
        for id in level {
            for p in gl
                .bridges(project, id)
                .await?
                .into_iter()
                .filter_map(|b| b.downstream_pipeline)
            {
                if p.id == 0 || p.project_id != project || p.sha != sha {
                    out.others += 1;
                } else if p.id != root && !out.ids.contains(&p.id) {
                    if out.ids.len() == MAX_CHILDREN {
                        out.more = true;
                        return Ok(out);
                    }
                    out.ids.push(p.id);
                    next.push(p.id);
                }
            }
        }
        level = next;
    }
    Ok(out)
}

/// 確認 pipeline `id` (commit 為 `sha`) 屬於這個 MR，而且不是在 fork 執行：編號不能用來讀同專案的其他 pipeline
pub async fn belongs(gl: &GitLab, project: u64, mr: &MergeRequest, id: u64, sha: &str) -> Result<(), String> {
    let head = mr.head_pipeline.iter().cloned();
    if let Some(p) = head.clone().find(|p| p.id == id && id > 0) {
        return in_project(&p, project);
    }
    let list = gl.mr_pipelines(project, mr.iid).await?;
    if let Some(p) = list.iter().find(|p| p.id == id && id > 0) {
        return in_project(p, project);
    }
    let mut roots: Vec<u64> = Vec::new();
    for p in head
        .chain(list)
        .filter(|p| p.id > 0 && p.sha == sha && !p.elsewhere(project))
    {
        if !roots.contains(&p.id) && roots.len() < MAX_ROOTS {
            roots.push(p.id);
        }
    }
    for root in roots {
        if children(gl, project, root, sha).await?.ids.contains(&id) {
            return Ok(());
        }
    }
    Err(NOT_OURS.into())
}

fn in_project(p: &PipelineRef, project: u64) -> Result<(), String> {
    if p.elsewhere(project) {
        return Err(IN_FORK.into());
    }
    Ok(())
}

/// 這個 MR 的一個 job (任何狀態)
pub async fn job(gl: &GitLab, project: u64, mr: &MergeRequest, id: u64) -> Result<Job, String> {
    let j = gl.job(project, id).await.map_err(not_found)?;
    let p = j.pipeline.as_ref().filter(|_| j.id == id).ok_or(NOT_OURS)?;
    belongs(gl, project, mr, p.id, &p.sha).await?;
    Ok(j)
}

/// 不存在的和不屬於這個 MR 的回同樣的說明
pub fn not_found(e: String) -> String {
    if e.contains("HTTP 404") { NOT_OURS.into() } else { e }
}

/// 還在執行 (或等著執行) 的 pipeline
const ACTIVE: [&str; 7] = [
    "created",
    "waiting_for_resource",
    "preparing",
    "pending",
    "running",
    "canceling",
    "scheduled",
];

/// 對 MR 的 pipeline 做的事
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunAction {
    /// 重跑最新的 pipeline 中失敗與取消的 job
    Retry,
    /// 建立新的 pipeline
    New,
}

/// 可以執行時的對象
#[derive(Debug)]
pub struct Run {
    /// MR 目前的 commit
    pub sha: String,
    /// 最新的 pipeline (`retry` 一定有)
    pub latest: Option<PipelineRef>,
}

/// 檢查能不能執行。pipeline 以 bot 的權限執行來源分支的 CI，所以條件和 bot 能 push 的一樣：來源分支在這個專案、
/// 沒有受保護 (受保護的分支拿得到 protected variables)。不能指定 job：GitLab 重跑單一 job 時會執行失敗過的手動 job
pub async fn plan(gl: &GitLab, project: u64, mr: &MergeRequest, action: RunAction) -> Result<Run, String> {
    if mr.state != "opened" {
        return Err("the merge request is not open".into());
    }
    let Some(sha) = mr.sha.clone().filter(|s| crate::git::valid_sha(s)) else {
        return Err("the merge request has no commit".into());
    };
    if mr.source_project_id != Some(project) {
        return Err(
            "the merge request comes from a fork; its pipelines can only be started by a person on GitLab".into(),
        );
    }
    match gl.branch_state_opt(project, &mr.source_branch).await? {
        None => return Err("the source branch no longer exists".into()),
        Some((_, true)) => {
            return Err(
                "the source branch is protected (its jobs can use protected variables); start the pipeline on GitLab"
                    .into(),
            );
        }
        Some((_, false)) => {}
    }
    let latest = gl
        .mr_pipelines(project, mr.iid)
        .await?
        .into_iter()
        .filter(|p| p.id > 0)
        .max_by_key(|p| p.id);
    if let Some(p) = &latest {
        in_project(p, project)?;
        if ACTIVE.contains(&p.status.as_str()) {
            return Err(format!("pipeline {} has not finished yet; wait for it first", p.id));
        }
    }
    if action == RunAction::Retry {
        let Some(p) = &latest else {
            return Err("the merge request has no pipeline yet; use action new".into());
        };
        if !matches!(p.status.as_str(), "failed" | "canceled") {
            return Err(format!(
                "the latest pipeline {} has no failed jobs to run again (its status is not failed or canceled); use action new",
                p.id
            ));
        }
    }
    Ok(Run { sha, latest })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(name: &str, stage: &str, status: &str) -> Job {
        serde_json::from_value(serde_json::json!({"id": 1, "name": name, "stage": stage, "status": status})).unwrap()
    }

    #[test]
    fn patterns() {
        for (p, s, want) in [
            ("deploy", "Deploy", true),
            ("deploy", "deploy-prod", false),
            ("deploy*", "deploy-prod", true),
            ("*prod", "deploy-prod", true),
            ("*prod", "deploy-prod 1/2", false),
            ("d*y*d", "deploy-prod", true),
            ("ab*ba", "aba", false),
            ("a*b*b", "ab", false),
            ("*", "", true),
            ("test: [*, 1.2]", "test: [linux, 1.2]", true),
            ("a.c", "abc", false),
            ("部署*", "部署 正式", true),
        ] {
            assert_eq!(matches(p, s), want, "{p} {s}");
        }
    }

    /// 不認得的值視為關閉；排除清單優先於狀態，stage 也算
    #[test]
    fn rules_fail_closed() {
        let rules = |mode: &str, exclude: &[&str]| LogRules {
            mode: mode.into(),
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
        };
        let (ok, bad) = (job("build", "test", "success"), job("build", "release", "failed"));
        assert!(rules("all", &[]).refuse(&ok).is_none());
        assert!(rules("failed", &[]).refuse(&ok).unwrap().contains("failed jobs"));
        assert!(rules("failed", &[]).refuse(&bad).is_none());
        for mode in ["off", "", "ALL", "all "] {
            assert!(
                rules(mode, &[]).refuse(&bad).unwrap().contains("turned off"),
                "{mode:?}"
            );
        }
        assert!(
            rules("all", &["RELEASE"])
                .refuse(&bad)
                .unwrap()
                .contains("\"RELEASE\" in gitlab.read.exclude_jobs")
        );
        assert!(rules("all", &["release"]).refuse(&ok).is_none());
    }
}
