//! GitHub connector 的設定 (`[github]`)、專案的識別與 App 的簽章 (JWT)。
//!
//! 範圍、權限、force push 與核准的規則和 GitLab 相同：[`GithubConfig::view`] 轉成 [`GitlabConfig`] 後共用同一套檢查。
//! GitHub 的專案在 core 裡的 id 是 [`ID_BASE`] 加上 GitHub 的 repo id，路徑是 `github:<owner>/<repo>`：
//! 兩邊的專案 id 都是數字，錯開才不會撞號；看 id 就知道該用哪一邊的設定與連線。

use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{
    AllowConfig, ApprovalConfig, ExcludeConfig, GitlabConfig, MAX_BRANCH_PREFIXES, MAX_GITLAB_LIST, ProjectRef,
    RepoClaudeConfig, valid_branch_pattern, valid_branch_prefix, valid_policy,
};
use crate::error::{Error, Result};
use crate::home::Home;

/// GitHub 專案 id 的起點 (與 `moons/oberon/src/host.rs` 的 `GITHUB_ID_BASE` 相同，測試確認)。
/// GitLab 的 id 不會這麼大；加上 repo id 後 JavaScript 與 SQLite 都能精確表示
pub const ID_BASE: u64 = 1 << 52;
/// 專案參照與路徑的前綴
pub const PREFIX: &str = "github:";
/// App 私鑰的秘密：DER 的 base64，一行
pub const KEY_SECRET: &str = "github-app-key";
pub const URL: &str = "https://github.com";
/// 階段 1 可用於 GitHub 專案的操作
pub const OPS: [&str; 5] = ["clone", "fetch_repo", "link_repo", "push", "create_mr"];

/// GitHub 的專案 (以 id 判斷)
pub fn is_id(project_id: u64) -> bool {
    project_id >= ID_BASE
}

/// `github:<owner>/<repo>` 的 `<owner>/<repo>`；不是 GitHub 的參照或格式不對時為 `None`
pub fn repo_of(project: &str) -> Option<&str> {
    project.strip_prefix(PREFIX).filter(|p| valid_repo(p))
}

/// 擁有者 (使用者或組織)：英數、`-` 與 `_` (企業帳號)，1..=39 字元，不以 `-` 開頭或結尾
pub fn valid_owner(s: &str) -> bool {
    (1..=39).contains(&s.len())
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// `<owner>/<repo>`：恰好兩段；repo 不可是 `.`、`..` 或以 `.git` 結尾
pub fn valid_repo(s: &str) -> bool {
    s.split_once('/').is_some_and(|(owner, repo)| {
        valid_owner(owner)
            && (1..=100).contains(&repo.len())
            && repo.bytes().any(|b| b != b'.')
            && !repo.starts_with('-')
            && !repo.to_ascii_lowercase().ends_with(".git")
            && repo
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

/// `[github]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct GithubConfig {
    pub enabled: bool,
    /// GitHub App 的 App ID；0 為未設定
    pub app_id: u64,
    /// 可以使用的 repo (`owner/repo`)；App 也要安裝在那裡
    pub repos: Vec<String>,
    /// 可以使用的擁有者 (底下 App 安裝到的所有 repo)
    pub owners: Vec<String>,
    /// 排除的 repo：優先於 `repos`、`owners`
    pub exclude: Vec<String>,
    /// 公開 repo 的 push、開 PR：`ask` (預設，每次經你核准) 或 `allow` (同私有 repo 的規則)
    pub public_repos: String,
    pub branch_prefix: String,
    pub extra_branch_prefixes: Vec<String>,
    pub force_push: String,
    pub force_push_branches: Vec<String>,
    pub push_foreign: String,
    pub push_key_shapes: String,
    pub push_secrets: String,
    pub static_scan: bool,
    pub allow: GithubAllow,
    pub approval: GithubApproval,
    pub repo_claude: RepoClaudeConfig,
}

/// `[github.allow]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct GithubAllow {
    pub clone: bool,
    pub push: bool,
    /// 開 PR (需要 `push`)
    pub create_pr: bool,
}

/// `[github.approval]`：`ask` 或 `auto`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct GithubApproval {
    pub clone: String,
    pub push: String,
    /// push 改到 GitHub Actions 的設定
    pub push_ci: String,
    pub create_pr: String,
}

impl Default for GithubAllow {
    fn default() -> Self {
        Self {
            clone: true,
            push: true,
            create_pr: true,
        }
    }
}

impl Default for GithubApproval {
    fn default() -> Self {
        let g = ApprovalConfig::default();
        Self {
            clone: g.clone,
            push: g.push,
            push_ci: g.push_ci,
            create_pr: g.create_mr,
        }
    }
}

impl Default for GithubConfig {
    fn default() -> Self {
        let g = GitlabConfig::default();
        Self {
            enabled: false,
            app_id: 0,
            repos: Vec::new(),
            owners: Vec::new(),
            exclude: Vec::new(),
            public_repos: "ask".into(),
            branch_prefix: g.branch_prefix,
            extra_branch_prefixes: Vec::new(),
            force_push: g.force_push,
            force_push_branches: Vec::new(),
            push_foreign: g.push_foreign,
            push_key_shapes: g.push_key_shapes,
            push_secrets: g.push_secrets,
            static_scan: g.static_scan,
            allow: GithubAllow::default(),
            approval: GithubApproval::default(),
            repo_claude: g.repo_claude,
        }
    }
}

/// [`GitlabConfig`] 是 GitHub 的設定時另外帶的欄位
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub id: u64,
    /// 公開 repo 的寫入不另外核准
    pub public_allow: bool,
}

impl GithubConfig {
    /// 共用檢查用的設定。GitHub 還不支援的能力 (留言、審查、接任務) 都關閉
    pub fn view(&self) -> GitlabConfig {
        let paths = |l: &[String]| l.iter().cloned().map(ProjectRef::Path).collect();
        GitlabConfig {
            enabled: self.enabled,
            url: URL.into(),
            github: Some(App {
                id: self.app_id,
                public_allow: self.public_repos == "allow",
            }),
            projects: paths(&self.repos),
            groups: self.owners.clone(),
            exclude: ExcludeConfig {
                projects: paths(&self.exclude),
                groups: Vec::new(),
            },
            branch_prefix: self.branch_prefix.clone(),
            extra_branch_prefixes: self.extra_branch_prefixes.clone(),
            force_push: self.force_push.clone(),
            force_push_branches: self.force_push_branches.clone(),
            push_foreign: self.push_foreign.clone(),
            push_key_shapes: self.push_key_shapes.clone(),
            push_secrets: self.push_secrets.clone(),
            static_scan: self.static_scan,
            repo_claude: self.repo_claude.clone(),
            allow: AllowConfig {
                clone: self.allow.clone,
                push: self.allow.push,
                create_mr: self.allow.create_pr,
                review_mr: false,
                process_issue: false,
                comment: false,
                issue_update: false,
                approve: false,
                mr_update: false,
                claim: false,
                pipeline: false,
                merge: false,
            },
            approval: ApprovalConfig {
                clone: self.approval.clone.clone(),
                push: self.approval.push.clone(),
                push_ci: self.approval.push_ci.clone(),
                create_mr: self.approval.create_pr.clone(),
                ..ApprovalConfig::default()
            },
            state_labels: false,
            ..GitlabConfig::default()
        }
    }

    /// oberon-github 的 `init`：不含私鑰，只有剛簽的 JWT、範圍與權限
    pub fn to_init(&self, jwt: &str) -> serde_json::Value {
        let view = self.view();
        let mut v = view.to_init();
        json!({
            "jwt": jwt,
            "app_id": self.app_id,
            "scope": v["scope"].take(),
            "allow": {"clone": view.allow.clone, "push": view.allow.push, "create_mr": view.allow.create_mr},
            "branch_prefix": self.branch_prefix,
            "extra_branch_prefixes": self.extra_branch_prefixes,
            "force_push_branches": v["force_push_branches"].take(),
            "keep_repo_claude": v["keep_repo_claude"].take(),
        })
    }

    /// 處理請求用的設定：同 [`GitlabConfig::current`]，讀不到設定時不處理 GitHub
    pub fn current(&self, home: &Home) -> GitlabConfig {
        match crate::config::Config::load_readonly(home) {
            Ok(now) => self.view().stricter(&now.github.view()),
            Err(_) => GitlabConfig {
                enabled: false,
                ..self.view()
            },
        }
    }

    pub fn check(&self) -> Result<()> {
        let bad = |why: &str| Err(Error::new(format!("github: {why}")));
        for (name, list, ok) in [
            ("repos", &self.repos, valid_repo as fn(&str) -> bool),
            ("exclude", &self.exclude, valid_repo),
            ("owners", &self.owners, valid_owner),
        ] {
            if list.len() > MAX_GITLAB_LIST {
                return bad(&format!("{name}: at most {MAX_GITLAB_LIST} items"));
            }
            if let Some(x) = list.iter().find(|x| !ok(x)) {
                let form = if name == "owners" { "owner names" } else { "owner/repo" };
                return bad(&format!("{name} must be {form}: {x:?}"));
            }
        }
        for (name, v, allowed) in [
            ("public_repos", &self.public_repos, &["ask", "allow"][..]),
            ("push_key_shapes", &self.push_key_shapes, &["block", "notify"]),
            ("push_secrets", &self.push_secrets, &["block", "ask", "notify"]),
            ("approval.clone", &self.approval.clone, &["ask", "auto"]),
            ("approval.push", &self.approval.push, &["ask", "auto"]),
            ("approval.push_ci", &self.approval.push_ci, &["ask", "auto"]),
            ("approval.create_pr", &self.approval.create_pr, &["ask", "auto"]),
        ] {
            if !allowed.contains(&v.as_str()) {
                return bad(&format!("{name} must be {}", allowed.join(" or ")));
            }
        }
        for (name, v) in [("push_foreign", &self.push_foreign), ("force_push", &self.force_push)] {
            if !valid_policy(v) {
                return bad(&format!("{name} must be deny, ask or allow"));
            }
        }
        if self.force_push_branches.len() > MAX_GITLAB_LIST
            || !self.force_push_branches.iter().all(|p| valid_branch_pattern(p))
        {
            return bad("force_push_branches must be at most 100 branch patterns (* is a wildcard)");
        }
        let prefixes = self.view().branch_prefixes();
        if self.extra_branch_prefixes.len() > MAX_BRANCH_PREFIXES
            || !prefixes.iter().all(|p| valid_branch_prefix(p))
            || prefixes.iter().enumerate().any(|(i, p)| prefixes[..i].contains(p))
        {
            return bad(&format!(
                "branch_prefix and extra_branch_prefixes (at most {MAX_BRANCH_PREFIXES}) must be distinct prefixes like uran/ (lowercase, ending with / or -)"
            ));
        }
        self.repo_claude
            .check()
            .map_err(|e| Error::new(format!("github: {}", e.0)))?;
        if self.allow.create_pr && !self.allow.push {
            return bad("allow.create_pr needs allow.push");
        }
        if self.enabled {
            if self.app_id == 0 {
                return bad("app_id is required when enabled");
            }
            if self.repos.is_empty() && self.owners.is_empty() {
                return bad("set github.repos or github.owners");
            }
        }
        Ok(())
    }
}

/// connector 會啟動：已啟用且設定了私鑰。
pub fn ready(home: &Home, cfg: &crate::config::Config) -> bool {
    cfg.github.enabled && crate::secrets::is_set(home, KEY_SECRET).unwrap_or(false)
}

// ---------------------------------------------------------------- App 的私鑰與 JWT

const PEM_KINDS: [&str; 2] = ["RSA PRIVATE KEY", "PRIVATE KEY"];

/// GitHub 下載的私鑰檔 (PEM，PKCS#1 或 PKCS#8) 或已轉成一行的 DER base64 → 存成秘密的一行。
/// 不是 RSA 私鑰時拒絕；錯誤訊息不含內容
pub fn parse_key(text: &str) -> Result<String> {
    let text = text.trim();
    let body = PEM_KINDS
        .iter()
        .find_map(|k| {
            text.strip_prefix(&format!("-----BEGIN {k}-----"))?
                .strip_suffix(&format!("-----END {k}-----"))
        })
        .unwrap_or(text);
    let line: String = body.split_whitespace().collect();
    key_pair(&line)?;
    Ok(line)
}

fn key_pair(line: &str) -> Result<RsaKeyPair> {
    let bad = || Error::new("not the private key of a GitHub App (the .pem file GitHub generates, RSA)");
    let der = crate::ssh::decode64(line).ok_or_else(bad)?;
    RsaKeyPair::from_der(&der)
        .or_else(|_| RsaKeyPair::from_pkcs8(&der))
        .map_err(|_| bad())
}

/// JWT 的有效時間 (秒)：GitHub 最多接受 10 分鐘。開始時間往前 60 秒，容許時鐘誤差
const JWT_SECS: i64 = 540;
const JWT_SKEW: i64 = 60;

/// 以私鑰簽 App 的 JWT (RS256)。私鑰只在主機上使用，容器只拿到這個短期的 JWT
pub fn jwt(key: &str, app_id: u64, now_ms: i64) -> Result<String> {
    let pair = key_pair(key)?;
    let now = now_ms.div_euclid(1000);
    let part = |v: serde_json::Value| base64url(v.to_string().as_bytes());
    let signed = format!(
        "{}.{}",
        part(json!({"alg": "RS256", "typ": "JWT"})),
        part(json!({"iat": now - JWT_SKEW, "exp": now + JWT_SECS, "iss": app_id.to_string()}))
    );
    let mut sig = vec![0; pair.public().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signed.as_bytes(),
        &mut sig,
    )
    .map_err(|_| Error::new("cannot sign with the GitHub App key"))?;
    Ok(format!("{signed}.{}", base64url(&sig)))
}

fn base64url(b: &[u8]) -> String {
    crate::sanitize::base64(b)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// 私鑰檔中間的一行 (64 字元)：檔案的任一大段外洩時，push 與留言的秘密比對都認得
pub fn key_fragment(line: &str) -> Option<&str> {
    let at = line.len() / 128 * 64;
    line.get(at..at + 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只用於測試的 RSA 2048 私鑰 (`openssl genrsa`)，沒有用在任何地方：PKCS#1 與同一把的 PKCS#8
    const PKCS1: &str = "MIIEpAIBAAKCAQEAj3fk/FqNjoFRwei3dSE83rLeFmeIiWZR0eLcV8opODAGtsst8D5fW5Ka9M0VE5qaDVdPPfjZUYjfQszCGPvx\
        hykjob2by+3gvaMgxtRoTw6sm1oQepSC/u/lIhIuhLahJYTrTTquKV6h2jmaK0YJuzngtyqy4giyjsvoK73P3xUKITStL3XfHRCN\
        Izae9jjBBR/9wOR8DopP6MA0aPMw/5WVZZyzxa1KLeIzBhDjJpA22y34mPoob3C+A0ymDw6drUb3YGpVhbW835eO7kJUhnIXWH0F\
        edWbT6K4Mruh/hLmmsTLlwGMYCkz8CGXFWVGHxMX6C0NmwKs99yBcj5GXwIDAQABAoIBACH1bqGe63/OM2RzKa2TYv2RmAj0k7h2\
        HCrSiHZNN0mB8Kzm1eZWVSrvPjdwrar4vrsmre6Mzx/CBpqgrdbNF+P2xGTd5Rk1oqswiCsYDuKbphaVkG37ZjBi5zkT1af7NJSV\
        bD7ZA21uZWAqn0fb6aTD8+FXPYVMKrurHzbvVFtInGAqW27bcH6NHHPjAEuDLUKg+aOK9OknlNHiGHg/Y6vRN/t8EJh+TmjEX6jv\
        HOEnsc0vYbzHTVfj8GZcSFrAGzGoXrXw2sblzDRdTlZtDQnzGglqZQ8F3e5DfqIyo9E6vnj14bf36fxhqvOfCa18D0lCQfrQavhk\
        KEc28Y3KN2ECgYEAw/iJtyMdaGC5zFYdkj2cHeG66o89Hbx2Yk74nGeONqJgV/v+QbckzBVJMQbouU+sKSe2xX+cftfIeNVbHqZy\
        Psw0CXTWsWtyukTVGRgQl2VLly79fTlNL46OaaSxFOkdPvcAOiI6CPE0Til8EP6qAqgycTKv9Ho7aR9riPROIP8CgYEAu2pDP13h\
        PdvfwFB6Qa2v/ZXOE/gjzwh1egpQVI+eOkSSMgF6I1RAPqyuWvurmFApHDvXhyD5F58tjOuoKX+wz26s4uhfxOGbOWyZ3kd60FjW\
        Oyv5h546mClBLgITh0RMAsG01G1VmnulD0aZ80u8EVTwUy/d9O6oPsPEkcyeeqECgYEAqdtuYlIJV0MfR8EMeIj2G+BfhpcIvhFv\
        +t3AFrCbTzeGkjxUsNjxCAMbIWd/p78q1bEadiyZlEer9y/WfsZ+F3gfUmL3A2jCVDj9C3cUSmT+E9gi1rsn76R8Q4z//8PeGYk1\
        pS2tZ7rJP0Ytxv00loD616q7YAfiHsehCV/XqDkCgYBhJXTUPOKLgRSbiFvG/bQzG1rmCQLuxzC14PDA1G0tQOwTFabs9zgSBMqg\
        CMJqwmp84xwWRGY5813WJTVWxYSuEW12dQNnd5ZRjtS3Xo/vvYzWwTWoMcGnrALISXU78ZABAc2tKztrR1pI78zPS1uiFEg6pp5D\
        3w3A8xNKjCk94QKBgQCzk1xEscDHtn9sfUYvaKxK4dlJIVbJ27igRWenD65+bFRGtslFOvANHG2qpiRiViHIcSe9yUgUkw/r71wM\
        v1wSHNMQ+Clik3TlMBpoMOXTaBberIBH27TR4WHmxTZGqqToP+Q40pCdnZlc+5pkHuk3EYefzN4lKvN8kWv+yFfc8g==";
    const PKCS8: &str = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQCPd+T8Wo2OgVHB6Ld1ITzest4WZ4iJZlHR4txXyik4MAa2yy3w\
        Pl9bkpr0zRUTmpoNV089+NlRiN9CzMIY+/GHKSOhvZvL7eC9oyDG1GhPDqybWhB6lIL+7+UiEi6EtqElhOtNOq4pXqHaOZorRgm7\
        OeC3KrLiCLKOy+grvc/fFQohNK0vdd8dEI0jNp72OMEFH/3A5HwOik/owDRo8zD/lZVlnLPFrUot4jMGEOMmkDbbLfiY+ihvcL4D\
        TKYPDp2tRvdgalWFtbzfl47uQlSGchdYfQV51ZtPorgyu6H+EuaaxMuXAYxgKTPwIZcVZUYfExfoLQ2bAqz33IFyPkZfAgMBAAEC\
        ggEAIfVuoZ7rf84zZHMprZNi/ZGYCPSTuHYcKtKIdk03SYHwrObV5lZVKu8+N3Ctqvi+uyat7ozPH8IGmqCt1s0X4/bEZN3lGTWi\
        qzCIKxgO4pumFpWQbftmMGLnORPVp/s0lJVsPtkDbW5lYCqfR9vppMPz4Vc9hUwqu6sfNu9UW0icYCpbbttwfo0cc+MAS4MtQqD5\
        o4r06SeU0eIYeD9jq9E3+3wQmH5OaMRfqO8c4SexzS9hvMdNV+PwZlxIWsAbMahetfDaxuXMNF1OVm0NCfMaCWplDwXd7kN+ojKj\
        0Tq+ePXht/fp/GGq858JrXwPSUJB+tBq+GQoRzbxjco3YQKBgQDD+Im3Ix1oYLnMVh2SPZwd4brqjz0dvHZiTvicZ442omBX+/5B\
        tyTMFUkxBui5T6wpJ7bFf5x+18h41VsepnI+zDQJdNaxa3K6RNUZGBCXZUuXLv19OU0vjo5ppLEU6R0+9wA6IjoI8TROKXwQ/qoC\
        qDJxMq/0ejtpH2uI9E4g/wKBgQC7akM/XeE929/AUHpBra/9lc4T+CPPCHV6ClBUj546RJIyAXojVEA+rK5a+6uYUCkcO9eHIPkX\
        ny2M66gpf7DPbqzi6F/E4Zs5bJneR3rQWNY7K/mHnjqYKUEuAhOHREwCwbTUbVWae6UPRpnzS7wRVPBTL9307qg+w8SRzJ56oQKB\
        gQCp225iUglXQx9HwQx4iPYb4F+Glwi+EW/63cAWsJtPN4aSPFSw2PEIAxshZ3+nvyrVsRp2LJmUR6v3L9Z+xn4XeB9SYvcDaMJU\
        OP0LdxRKZP4T2CLWuyfvpHxDjP//w94ZiTWlLa1nusk/Ri3G/TSWgPrXqrtgB+Iex6EJX9eoOQKBgGEldNQ84ouBFJuIW8b9tDMb\
        WuYJAu7HMLXg8MDUbS1A7BMVpuz3OBIEyqAIwmrCanzjHBZEZjnzXdYlNVbFhK4RbXZ1A2d3llGO1Ldej++9jNbBNagxwaesAshJ\
        dTvxkAEBza0rO2tHWkjvzM9LW6IUSDqmnkPfDcDzE0qMKT3hAoGBALOTXESxwMe2f2x9Ri9orErh2UkhVsnbuKBFZ6cPrn5sVEa2\
        yUU68A0cbaqmJGJWIchxJ73JSBSTD+vvXAy/XBIc0xD4KWKTdOUwGmgw5dNoFt6sgEfbtNHhYebFNkaqpOg/5DjSkJ2dmVz7mmQe\
        6TcRh5/M3iUq83yRa/7IV9zy";
    /// P-256 的私鑰 (不是 RSA)
    const EC: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgZc2giL5jZaX3zdd/+4KFfsnws1ei8bkYeqCR6JXJVzKhRANCAARWHjhRbOStSIU8eo8JAAXp4YuzSmn0PpkltaaLYW+ZdVzLfe7d4fUCc7Tq1JJ5HFXdcSAP6KUO5rG5KOedsb+d";

    /// App ID 12345、2027-01-15T08:00:00Z 的 JWT：claims 與簽章由 openssl 產生 (`openssl dgst -sha256 -sign`)
    const JWT: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjE4MDAwMDA1NDAsImlhdCI6MTc5OTk5OTk0MCwiaXNzIjoiMTIzNDU\
        ifQ.ZL9MCMMZitkEZXHVVzJpVA125rqQFYKcqRt3kme2m9rsbBndSkTLGf1CaCMzfA7EVkFC4yMuyML57R4mSvIj9W9wId9sNJKU\
        okCWGzoa3Ac_3pik02A6QaKYyddDlCFFMaMT2SmwzdT14Y3jYvaeQd8Zp8oVs3Ivo6AHiWp3wENb-v5OBrUWu-8qZGdtMB3G0gED\
        Trer10E6HYx2giCHp1a-wHPXIGdfMMpHuzhcZ0BUF8BT2B2CD096Pa1BUeVT2NyNZ8TKsExtW-2RWbt-m6mLjRscNBpCA4rpNJWK\
        zLdJCiQxaZPKF_N9VT0c3901Vof36fVduFspdkikVUp5eA";

    fn pem(kind: &str, body: &str) -> String {
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        format!("-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n", lines.join("\n"))
    }

    #[test]
    fn jwt_matches_openssl() {
        for key in [PKCS1, PKCS8] {
            assert_eq!(jwt(key, 12345, 1_800_000_000_000).unwrap(), JWT);
            // 毫秒不影響秒
            assert_eq!(jwt(key, 12345, 1_800_000_000_999).unwrap(), JWT);
        }
        assert_ne!(jwt(PKCS1, 12346, 1_800_000_000_000).unwrap(), JWT);
    }

    #[test]
    fn keys_are_read_from_pem_or_one_line() {
        for (text, want) in [
            (pem("RSA PRIVATE KEY", PKCS1), PKCS1),
            (pem("PRIVATE KEY", PKCS8), PKCS8),
            (pem("RSA PRIVATE KEY", PKCS1).replace('\n', "\r\n"), PKCS1),
            (format!("  {PKCS1}\n"), PKCS1),
        ] {
            assert_eq!(parse_key(&text).unwrap(), want);
        }
        let cut = &PKCS1[..PKCS1.len() - 40];
        for bad in [
            String::new(),
            "ghp_abcdefghijklmnop".into(),
            cut.into(),
            pem("PRIVATE KEY", EC),
            pem("CERTIFICATE", PKCS1),
            pem("ENCRYPTED PRIVATE KEY", PKCS8),
            // 頭尾不成對、前後有別的內容
            pem("RSA PRIVATE KEY", PKCS1).replace("END RSA PRIVATE KEY", "END PRIVATE KEY"),
            format!("{}{}", pem("RSA PRIVATE KEY", PKCS1), pem("RSA PRIVATE KEY", PKCS1)),
            format!("x{}", pem("RSA PRIVATE KEY", PKCS1)),
        ] {
            let e = parse_key(&bad).unwrap_err().0;
            // 錯誤訊息不含內容
            assert!(!e.contains("ghp_") && !e.contains(&PKCS1[..12]), "{e}");
        }
    }

    /// 私鑰檔中間的一整行：與 PEM 檔的換行對齊，單獨外洩時也比對得到
    #[test]
    fn the_fragment_is_a_line_of_the_key_file() {
        for (kind, key) in [("RSA PRIVATE KEY", PKCS1), ("PRIVATE KEY", PKCS8)] {
            let part = key_fragment(key).unwrap();
            assert_eq!(part.len(), 64);
            assert!(pem(kind, key).lines().any(|l| l == part));
        }
        assert_eq!(key_fragment("short"), None);
        assert_eq!(key_fragment(""), None);
    }

    /// 路徑穿越、編碼、別的 host、大小寫變形、多段路徑都不是 repo
    #[test]
    fn repo_references_are_strict() {
        for ok in [
            "github:o/r",
            "github:example-group/app.js",
            "github:a_b/.github",
            "github:O/R_-.x",
        ] {
            assert_eq!(repo_of(ok), ok.strip_prefix("github:"), "{ok}");
        }
        for bad in [
            "o/r",
            "github:",
            "github:o",
            "github:o/",
            "github:/r",
            "github:o/r/x",
            "github:o/..",
            "github:o/.",
            "github:../r",
            "github:o/r.git",
            "github:o/r.GIT",
            "github:o%2Fr",
            "github:o/r%2e",
            "github:o/r?x",
            "github:o/r#1",
            "github:o/r x",
            "github:o/r\n",
            "github:-o/r",
            "github:o-/r",
            "github:o/-r",
            "GitHub:o/r",
            "github://o/r",
            "github:github:o/r",
            "github:o/ｒ",
            "https://github.com/o/r",
        ] {
            assert_eq!(repo_of(bad), None, "{bad:?}");
        }
        assert_eq!(repo_of(&format!("github:{}/r", "a".repeat(40))), None);
        assert_eq!(repo_of(&format!("github:o/{}", "a".repeat(101))), None);
    }

    fn cfg() -> GithubConfig {
        GithubConfig {
            enabled: true,
            app_id: 12345,
            repos: vec!["o/r".into()],
            owners: vec!["team".into()],
            exclude: vec!["team/secret".into()],
            ..Default::default()
        }
    }

    /// 兩邊的範圍不互通：GitHub 的設定只認 GitHub 的 id 與路徑，GitLab 的反之 (GitLab 上也可以有叫 `o/r` 的專案)
    #[test]
    fn scopes_do_not_cross_between_the_forges() {
        let gh = cfg().view();
        for path in ["github:o/r", "github:O/R", "github:team/x"] {
            assert!(gh.contains(ID_BASE + 7, path), "{path}");
        }
        for (id, path) in [
            (ID_BASE + 7, "github:o/other"),
            (ID_BASE + 7, "github:o/r2"),
            (ID_BASE + 7, "github:teams/x"),
            (ID_BASE + 7, "github:team/secret"),
            (ID_BASE + 7, "github:Team/SECRET"),
            // 路徑或 id 有一邊是 GitLab 的
            (ID_BASE + 7, "o/r"),
            (ID_BASE + 7, "team/x"),
            (7, "github:o/r"),
            (7, "o/r"),
        ] {
            assert!(!gh.contains(id, path), "{id} {path}");
        }
        let gl = GitlabConfig {
            projects: vec![ProjectRef::Path("o/r".into()), ProjectRef::Id(ID_BASE + 7)],
            groups: vec!["team".into()],
            ..Default::default()
        };
        assert!(gl.contains(7, "o/r"));
        for path in ["github:o/r", "o/r", "team/x", "github:team/x"] {
            assert!(!gl.contains(ID_BASE + 7, path), "{path}");
        }
    }

    #[test]
    fn config_is_checked() {
        cfg().check().unwrap();
        GithubConfig::default().check().unwrap();
        type Change = fn(&mut GithubConfig);
        for (name, change) in [
            ("app_id", (|c| c.app_id = 0) as Change),
            ("no scope", |c| (c.repos, c.owners) = (vec![], vec![])),
            ("repo", |c| c.repos = vec!["o".into()]),
            ("repo path", |c| c.repos = vec!["o/../x".into()]),
            ("repo prefix", |c| c.repos = vec!["github:o/r".into()]),
            ("wildcard", |c| c.owners = vec!["*".into()]),
            ("owner", |c| c.owners = vec!["o/r".into()]),
            ("exclude", |c| c.exclude = vec!["secret".into()]),
            ("public_repos", |c| c.public_repos = "Allow".into()),
            ("force_push", |c| c.force_push = "auto".into()),
            ("push_foreign", |c| c.push_foreign = String::new()),
            ("push_secrets", |c| c.push_secrets = "allow".into()),
            ("push_key_shapes", |c| c.push_key_shapes = "ask".into()),
            ("approval", |c| c.approval.push_ci = "allow".into()),
            ("branch_prefix", |c| c.branch_prefix = "main".into()),
            ("prefix twice", |c| c.extra_branch_prefixes = vec!["uran/".into()]),
            ("pattern", |c| c.force_push_branches = vec!["a b".into()]),
            ("keep", |c| c.repo_claude.keep = vec!["all".into()]),
            ("pr without push", |c| c.allow.push = false),
        ] {
            let mut c = cfg();
            change(&mut c);
            assert!(c.check().is_err(), "{name}");
        }
    }

    /// 收緊立即生效、放寬要重啟：執行中的設定與檔案的設定取較嚴的；換了 App 時整個停用
    #[test]
    fn running_daemon_uses_the_stricter_settings() {
        let run = cfg().view();
        let with = |f: fn(&mut GithubConfig)| {
            let mut c = cfg();
            f(&mut c);
            run.stricter(&c.view())
        };
        assert!(with(|_| {}).enabled);
        assert!(!with(|c| c.enabled = false).enabled);
        assert!(!with(|c| c.app_id = 999).enabled);
        assert!(!with(|c| c.repos.clear()).contains(ID_BASE + 7, "github:o/r"));
        assert!(!with(|c| c.repos.push("o/new".into())).contains(ID_BASE + 8, "github:o/new"));
        assert!(!with(|c| c.allow.push = false).allow.push);
        assert!(!with(|c| c.public_repos = "allow".into()).github.unwrap().public_allow);
        let mut open = cfg();
        open.public_repos = "allow".into();
        assert!(open.view().stricter(&open.view()).github.unwrap().public_allow);
        assert!(!open.view().stricter(&run).github.unwrap().public_allow);
    }

    /// `init` 只有 JWT、範圍與權限：私鑰不交給容器
    #[test]
    fn init_has_no_key() {
        let v = cfg().to_init("h.c.s");
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "allow",
                "app_id",
                "branch_prefix",
                "extra_branch_prefixes",
                "force_push_branches",
                "jwt",
                "keep_repo_claude",
                "scope"
            ]
        );
        assert_eq!(v["scope"]["project_paths"], json!(["o/r"]));
        assert_eq!(v["scope"]["groups"], json!(["team"]));
        assert_eq!(v["scope"]["exclude_project_paths"], json!(["team/secret"]));
        assert_eq!(v["allow"], json!({"clone": true, "push": true, "create_mr": true}));
    }

    #[test]
    fn id_base_matches_oberon() {
        let src = include_str!("../../moons/oberon/src/host.rs");
        assert!(src.contains("pub const GITHUB_ID_BASE: u64 = 1 << 52;"));
        assert_eq!(ID_BASE, 1 << 52);
    }

    /// 舊版存著的 PAT 不論有沒有啟用都不給 agent (以它 push 會略過掃描與核准)；容器只在啟用、App ID 與私鑰都有時啟動
    #[test]
    fn services_start_with_the_key_and_the_old_token_is_never_given() {
        use crate::cli::Service;
        use crate::commands::{compose_env, services_for};
        use crate::config::Config;
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let old = crate::secrets::path(&home, crate::secrets::OLD_GITHUB_PAT).unwrap();
        crate::home::write_atomic(&old, b"ghp_personal_token\n").unwrap();
        let mut cfg = Config::with_workspace(Some("/Volumes/Work/agents"));
        let env = |cfg: &Config| compose_env(&home, cfg).unwrap();
        let withheld = |cfg: &Config| env(cfg).iter().all(|(_, v)| !v.contains("ghp_personal_token"));
        let started = |cfg: &Config| services_for(&home, cfg).contains(&Service::OberonGithub);
        assert!(withheld(&cfg));
        cfg.github = GithubConfig {
            enabled: true,
            app_id: 12345,
            owners: vec!["acme".into()],
            ..Default::default()
        };
        // 還沒有私鑰：不啟動，也不退回 PAT
        assert!(withheld(&cfg) && !started(&cfg));
        for bad in ["", "not a key", &pem("PRIVATE KEY", EC)] {
            assert!(crate::secrets::set(&home, KEY_SECRET, bad).is_err(), "{bad:?}");
        }
        crate::secrets::set(&home, KEY_SECRET, &pem("RSA PRIVATE KEY", PKCS1)).unwrap();
        assert!(started(&cfg) && services_for(&home, &cfg).contains(&Service::EgressGithub));
        // 私鑰不進任何容器的環境變數
        let key = crate::secrets::get(&home, KEY_SECRET).unwrap().unwrap();
        assert!(!key.contains('\n'), "stored in one line");
        let part = key_fragment(&key).unwrap();
        assert!(env(&cfg).iter().all(|(_, v)| !v.contains(part)));
        cfg.github.enabled = false;
        assert!(withheld(&cfg) && !started(&cfg));
    }
}
