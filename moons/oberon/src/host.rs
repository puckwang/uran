//! 程式碼託管 (GitLab、GitHub) 對 clone、push、submodule 的差異。共用的流程在 `checkout.rs`、`push.rs`、`submodule.rs`。

use std::future::Future;

use crate::git;
use crate::gitlab::{GitLab, MrRef, Project};

/// GitHub repo 在 uran 內的專案 id：這個值加上 GitHub 的 repo id。GitLab 與 GitHub 的 id 都從 1 開始編，
/// 分開後 mirror、登記的 repo、核准與推送紀錄不會混用。小於 2^53：JavaScript 的數字也放得下。core 有相同的定義
pub const GITHUB_ID_BASE: u64 = 1 << 52;

/// git 憑證的用途：GitHub 依此換取權限最小的 token；GitLab 只有一個 token
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Push,
    /// 推送改到 `.github/workflows/` 的 commit (使用者已核准)
    PushWorkflows,
}

/// CI 設定的規則
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ci {
    GitLab,
    GitHub,
}

pub trait RepoHost: Sync {
    /// 錯誤訊息中的名稱
    const NAME: &'static str;
    const CI: Ci;

    fn project(&self, id: u64) -> impl Future<Output = Result<Project, String>> + Send;
    /// 呼叫端已以 `valid_path` 檢查
    fn project_by_path(&self, path: &str) -> impl Future<Output = Result<Project, String>> + Send;
    /// 以 `branch` 為來源分支、開啟中的 MR (PR)
    fn open_mrs_from(&self, project: u64, branch: &str) -> impl Future<Output = Result<Vec<MrRef>, String>> + Send;
    /// 分支最新的 commit 與是否受保護；不存在為 `None`
    fn branch_state(
        &self,
        project: u64,
        branch: &str,
    ) -> impl Future<Output = Result<Option<(String, bool)>, String>> + Send;
    /// 分支最新的 commit；不存在為 `None`
    fn branch_tip(&self, project: u64, branch: &str) -> impl Future<Output = Result<Option<String>, String>> + Send;
    /// git 的 `Authorization` header (只送到這個專案的網址)
    fn git_header(&self, project: u64, access: Access) -> impl Future<Output = Result<String, String>> + Send;
}

impl RepoHost for GitLab {
    const NAME: &'static str = "GitLab";
    const CI: Ci = Ci::GitLab;

    async fn project(&self, id: u64) -> Result<Project, String> {
        // 這個範圍的 id 是 GitHub 的 repo
        if id >= GITHUB_ID_BASE {
            return Err("invalid project".into());
        }
        GitLab::project(self, id).await
    }

    async fn project_by_path(&self, path: &str) -> Result<Project, String> {
        GitLab::project_by_path(self, path).await
    }

    async fn open_mrs_from(&self, project: u64, branch: &str) -> Result<Vec<MrRef>, String> {
        GitLab::open_mrs_from(self, project, branch).await
    }

    async fn branch_state(&self, project: u64, branch: &str) -> Result<Option<(String, bool)>, String> {
        self.branch_state_opt(project, branch).await
    }

    async fn branch_tip(&self, project: u64, branch: &str) -> Result<Option<String>, String> {
        self.branch_head_opt(project, branch).await
    }

    async fn git_header(&self, _project: u64, _access: Access) -> Result<String, String> {
        Ok(git::auth_header(self.token()))
    }
}
