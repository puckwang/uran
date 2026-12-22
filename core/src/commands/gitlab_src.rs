//! `gitlab:<project>@<commit SHA>[/<path>]` 或 `gitlab:<project>:<branch 或 tag>[/<path>]` (由 oberon 解析成當下的 commit)：從設定的 GitLab (範圍內、未排除的專案) 取得 skill、plugin 等，
//! 之後與本機路徑相同 (`claude_cmd`：檢查、列出內容、確認才寫入)。
//!
//! - 由 oberon 以 bot token 依 commit SHA 讀取 (`repo_tree`、`repo_blob`)：token 不離開 oberon
//! - oberon 與 core 各檢查一次範圍與排除；symlink、submodule 拒絕；檔案數與大小上限同 `~/.uran/claude/`
//! - WebUI 直接經 daemon 的 oberon 連線；CLI 把請求放進 `~/.uran/gitlab-fetch/`，由 daemon 取得後交回
//! - 輸出目錄 (0700) 讀完即刪除

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Context;
use super::github::Fetched;
use super::oberon::{self, Oberon};
use crate::audit::Audit;
use crate::config::GitlabConfig;
use crate::error::{Error, Result};
use crate::home::{self, Home};

/// `uran claude add` 的來源前綴
pub const PREFIX: &str = "gitlab:";
/// WebUI 取得的內容的暫存位置 (資料目錄下)
pub const DIR: &str = "gitlab";
/// CLI 的請求與 daemon 的結果 (資料目錄下)
pub const QUEUE: &str = "gitlab-fetch";
/// CLI 等待 daemon 接手、取得完成的時間
const PICKUP: Duration = Duration::from_secs(10);
/// daemon 處理佇列時持有的鎖 (CLI 依它判斷 daemon 是在忙，不是沒有執行)
const BUSY: &str = "state/gitlab-fetch.lock";
const DONE: Duration = Duration::from_secs(600);
/// 佇列內超過這個時間的項目視為殘留 (中斷的 CLI)
const STALE: Duration = Duration::from_secs(900);

/// 解析後的來源
#[derive(Debug, PartialEq, Eq)]
pub struct Spec {
    pub project: String,
    /// 空字串時尚未固定：`rest` 為 `<branch 或 tag>[/<path>]`，取得前由 oberon (`resolve_ref`) 解析
    pub sha: String,
    pub rest: String,
    pub path: String,
    /// 預設名稱：路徑的最後一段，沒有路徑時為專案名稱
    pub name: String,
}

/// `<project>@<40 hex>[/<path>]` 或 `<project>:<ref>[/<path>]`：project 為數字 id 或 `group/project`；
/// 只含英數與 `._-/@:`，`@`、`:` 只能有一個
pub fn parse_spec(spec: &str) -> Result<Spec> {
    let bad = || {
        Error::new(format!(
            "invalid GitLab source {:?}; use a GitLab URL or gitlab:<project id or group/project>@<full commit SHA>[/<path>]",
            crate::sanitize::terminal_safe(spec)
        ))
    };
    if spec.is_empty()
        || spec.len() > 1200
        || !spec
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'@' | b':'))
        || spec.matches(['@', ':']).count() != 1
    {
        return Err(bad());
    }
    let (project, rest) = spec.split_once(['@', ':']).ok_or_else(bad)?;
    let numeric = !project.is_empty() && project.len() <= 20 && project.bytes().all(|b| b.is_ascii_digit());
    if !(numeric && project != "0" && !project.starts_with('0') || crate::config::valid_gitlab_path(project, 2)) {
        return Err(bad());
    }
    if spec.contains(':') {
        let rest = rest.trim_end_matches('/');
        if !rest.is_empty() && !valid_rel(rest) {
            return Err(bad());
        }
        return Ok(Spec {
            project: project.to_string(),
            sha: String::new(),
            rest: rest.to_string(),
            path: String::new(),
            name: String::new(),
        });
    }
    let (sha, path) = rest.split_once('/').unwrap_or((rest, ""));
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(Error::new(
            "the commit must be a full 40-character lowercase SHA (branches and tags can move)",
        ));
    }
    let path = path.trim_end_matches('/');
    if !path.is_empty() && !valid_rel(path) {
        return Err(bad());
    }
    let last = |s: &str| s.rsplit('/').next().unwrap_or_default().to_string();
    let name = if path.is_empty() { last(project) } else { last(path) };
    Ok(Spec {
        project: project.to_string(),
        sha: sha.to_string(),
        rest: String::new(),
        path: path.to_string(),
        name,
    })
}

/// repo 內的相對路徑：每段非空、不是 `.`、`..`，不以 `-` 開頭，只含英數與 `._-`；深度上限同 `~/.uran/claude/`
fn valid_rel(p: &str) -> bool {
    (1..=1024).contains(&p.len())
        && p.split('/').count() <= crate::claude::MAX_DEPTH
        && p.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let v = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes().chunks(2).map(|p| Some(v(p[0])? << 4 | v(p[1])?)).collect()
}

/// 只有自己能讀寫的檔案 (新建，已存在時錯誤)
fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| Error::io(parent.display(), e))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| Error::io(path.display(), e))?;
    f.write_all(data).map_err(|e| Error::io(path.display(), e))
}

/// 取得的結果：預設名稱、單一檔案的路徑、專案路徑、固定 commit 的來源 (`gitlab:<專案>@<SHA>[/<path>]`)
pub type Got = (String, Option<PathBuf>, String, String);

/// oberon 取得 `spec` 寫進 `dir` (已存在、空的)；分支或 tag 先由 oberon 解析成 commit
pub fn fetch_into(gitlab: &GitlabConfig, link: &Oberon, spec: &str, dir: &Path) -> Result<Got> {
    let mut s = parse_spec(spec)?;
    gitlab.require(gitlab.enabled, "enabled")?;
    gitlab.require(gitlab.allow.clone, "clone")?;
    if !link.connected_now() {
        return Err(Error::new(
            "not connected to GitLab (oberon); try again after `uran start`",
        ));
    }
    if s.sha.is_empty() {
        let r = link.call(
            "resolve_ref",
            json!({"project": s.project, "rest": s.rest}),
            oberon::CHECKOUT_TIMEOUT,
        )?;
        let sha = r.get("sha").and_then(Value::as_str).unwrap_or_default();
        let path = r.get("file_path").and_then(Value::as_str).unwrap_or("-");
        let project = r.get("path").and_then(Value::as_str).unwrap_or_default();
        let pinned = format!(
            "{project}@{sha}{}",
            if path.is_empty() {
                String::new()
            } else {
                format!("/{path}")
            }
        );
        // oberon 的結果再以固定的格式檢查一次 (SHA、路徑)
        s = parse_spec(&pinned).map_err(|_| Error::new("invalid result from oberon (resolve_ref)"))?;
    }
    let tree = link.call(
        "repo_tree",
        json!({"project": s.project, "sha": s.sha, "path": s.path}),
        oberon::CHECKOUT_TIMEOUT,
    )?;
    let project_id = tree.get("project_id").and_then(Value::as_u64).unwrap_or(0);
    let path = tree.get("path").and_then(Value::as_str).unwrap_or_default();
    if gitlab.excluded(project_id, path) || !gitlab.contains(project_id, path) {
        return Err(Error::new(format!(
            "{} is not in the gitlab scope",
            crate::sanitize::terminal_safe(path)
        )));
    }
    let single = tree.get("single_file").and_then(Value::as_bool) == Some(true);
    let files = tree.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
    if files.is_empty() || files.len() > crate::claude::MAX_FILES || (single && files.len() != 1) {
        return Err(Error::new("unexpected file list from oberon"));
    }
    let mut out_file = None;
    for f in &files {
        let rel = f.get("path").and_then(Value::as_str).unwrap_or("-");
        let blob = f.get("blob").and_then(Value::as_str).unwrap_or_default();
        let target = if single && rel.is_empty() {
            dir.join(&s.name)
        } else if !single && valid_rel(rel) {
            dir.join(rel)
        } else {
            return Err(Error::new(format!(
                "unsupported file name {:?} (letters, digits, . _ - only)",
                crate::sanitize::terminal_safe(rel)
            )));
        };
        let got = link.call(
            "repo_blob",
            json!({"project_id": project_id, "blob": blob}),
            oberon::CHECKOUT_TIMEOUT,
        )?;
        let data = got
            .get("hex")
            .and_then(Value::as_str)
            .and_then(unhex)
            .filter(|d| d.len() as u64 <= crate::claude::MAX_FILE_BYTES)
            .ok_or_else(|| Error::new("unexpected file content from oberon"))?;
        write_new(&target, &data)?;
        if single {
            out_file = Some(target);
        }
    }
    let pinned = format!(
        "{PREFIX}{path}@{}{}",
        s.sha,
        if s.path.is_empty() {
            String::new()
        } else {
            format!("/{}", s.path)
        }
    );
    Ok((s.name, out_file, path.to_string(), pinned))
}

fn audit(home: &Home, spec: &str, ok: bool) {
    if let Ok(a) = Audit::open_host(&home.root) {
        a.record("claude_gitlab_fetch", json!({"source": spec, "ok": ok}));
    }
}

/// daemon 內 (WebUI)：取得到 `~/.uran/gitlab/<隨機>/`，結束時刪除
pub fn fetch(home: &Home, gitlab: &GitlabConfig, link: &Oberon, spec: &str) -> Result<Fetched> {
    let base = home.path(DIR);
    home::ensure_private_dir(&base)?;
    let dir = base.join(super::agent::new_session_id());
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| Error::io(dir.display(), e))?;
    let mut fetched = Fetched {
        dir,
        name: String::new(),
        file: None,
        repo: String::new(),
        pinned: String::new(),
        _lock: None,
    };
    let res = fetch_into(gitlab, link, spec, &fetched.dir);
    audit(home, spec, res.is_ok());
    let (name, file, repo, pinned) = res?;
    fetched.name = name;
    fetched.file = file;
    fetched.repo = repo;
    fetched.pinned = pinned;
    Ok(fetched)
}

/// daemon 的 oberon 連線 (WebUI 的 op 用；daemon 啟動 GitLab 時設定一次)
static LINK: std::sync::OnceLock<std::sync::Arc<Oberon>> = std::sync::OnceLock::new();

pub fn set_link(link: std::sync::Arc<Oberon>) {
    let _ = LINK.set(link);
}

/// WebUI 用的 daemon 的 oberon 連線 (GitLab 沒有啟用或沒有 token 時錯誤)
pub fn web_link() -> Result<std::sync::Arc<Oberon>> {
    LINK.get()
        .cloned()
        .ok_or_else(|| Error::new("GitLab is not connected (gitlab.enabled and gitlab-bot-token)"))
}

/// WebUI：經 daemon 的 oberon 連線取得 (GitLab 沒有啟用或沒有 token 時錯誤)
pub fn web_fetch(ctx: &Context, spec: &str) -> Result<Fetched> {
    // 啟動後收緊的範圍立即生效 (同 CLI 的 serve_queue)
    fetch(&ctx.home, &ctx.cfg.gitlab.current(&ctx.home), &*web_link()?, spec)
}

/// 佇列的項目 id (16 個小寫 hex)
fn valid_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// daemon 正在處理佇列中的請求 (剛取得鎖、還沒寫入 pid 也算)
fn busy(lock: &Path) -> bool {
    crate::lock::holder(lock).map_or(true, |h| h.is_some())
}

/// CLI：把請求交給 daemon (它持有 oberon 的連線)，等結果
pub fn request(ctx: &Context, spec: &str) -> Result<Fetched> {
    parse_spec(spec)?;
    let q = ctx.home.path(QUEUE);
    home::ensure_private_dir(&q)?;
    let id = super::agent::new_session_id();
    let req = q.join(format!("{id}.req"));
    home::write_atomic(&req, json!({"spec": spec}).to_string().as_bytes())?;
    let out = q.join(format!("{id}.out"));
    let done = q.join(format!("{id}.done"));
    eprintln!("[uran] asking the core daemon to fetch from GitLab (oberon, by commit SHA)");
    let started = Instant::now();
    let mut idle = Instant::now();
    let result = loop {
        if let Ok(text) = std::fs::read_to_string(&done) {
            let _ = std::fs::remove_file(&done);
            break serde_json::from_str::<Value>(&text)
                .map_err(|_| Error::new("invalid result from the core daemon"))?;
        }
        // 依序處理：daemon 正在處理別的請求時繼續等
        if busy(&ctx.home.path(BUSY)) {
            idle = Instant::now();
        }
        if req.exists() && idle.elapsed() > PICKUP {
            let _ = std::fs::remove_file(&req);
            return Err(Error::new(
                "the core daemon did not pick up the request; run `uran start` (GitLab must be enabled)",
            ));
        }
        if started.elapsed() > DONE {
            let _ = std::fs::remove_file(&req);
            return Err(Error::new("timed out waiting for the core daemon"));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    // 交回的目錄由這裡刪除 (錯誤時也是)
    let mut fetched = Fetched {
        dir: out,
        name: result["name"].as_str().unwrap_or_default().to_string(),
        file: None,
        repo: String::new(),
        pinned: String::new(),
        _lock: None,
    };
    if result["ok"] != true {
        return Err(Error::new(
            result["error"]
                .as_str()
                .unwrap_or("fetch failed")
                .chars()
                .take(500)
                .collect::<String>(),
        ));
    }
    fetched.repo = result["repo"]
        .as_str()
        .filter(|r| crate::config::valid_gitlab_path(r, 2))
        .ok_or_else(|| Error::new("invalid result from the core daemon"))?
        .to_string();
    fetched.pinned = result["source"]
        .as_str()
        .and_then(|s| s.strip_prefix(PREFIX))
        .filter(|s| parse_spec(s).is_ok_and(|p| !p.sha.is_empty()))
        .map(|s| format!("{PREFIX}{s}"))
        .ok_or_else(|| Error::new("invalid result from the core daemon"))?;
    let file = result["file"].as_str().filter(|f| super::claude_cmd::valid_name(f));
    fetched.file = file.map(|f| fetched.dir.join(f));
    Ok(fetched)
}

/// daemon：處理佇列中的請求 (每次呼叫處理目前所有的)，並清掉殘留的項目
pub fn serve_queue(home: &Home, gitlab: &GitlabConfig, link: &Oberon) {
    // WebUI 的取得目錄：正常在讀完時刪除，daemon 中途結束時留下的在這裡清掉
    if let Ok(entries) = std::fs::read_dir(home.path(DIR)) {
        for e in entries.flatten() {
            if e.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().unwrap_or_default() > STALE)
            {
                let _ = crate::assets::remove_tree(&e.path());
            }
        }
    }
    let q = home.path(QUEUE);
    let Ok(entries) = std::fs::read_dir(&q) else {
        return;
    };
    let entries: Vec<_> = entries.flatten().collect();
    // 有請求時才持有鎖：等待中的 CLI 依它知道 daemon 在忙 (拿不到鎖時照常處理)
    let _busy = entries
        .iter()
        .any(|e| e.path().extension().is_some_and(|x| x == "req"))
        .then(|| crate::lock::Lock::acquire_at(&home.path(BUSY), "another uran daemon is fetching").ok());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let path = e.path();
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().unwrap_or_default() > STALE);
        let Some(id) = name.strip_suffix(".req").filter(|i| valid_id(i)) else {
            if stale {
                let _ = crate::assets::remove_tree(&path);
            }
            continue;
        };
        let spec = std::fs::read(&path)
            .ok()
            .filter(|d| d.len() <= 4096)
            .and_then(|d| serde_json::from_slice::<Value>(&d).ok())
            .and_then(|v| v["spec"].as_str().map(str::to_string));
        let _ = std::fs::remove_file(&path);
        let Some(spec) = spec else { continue };
        let out = q.join(format!("{id}.out"));
        let res = std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&out)
            .map_err(|e| Error::io(out.display(), e))
            .and_then(|()| fetch_into(gitlab, link, &spec, &out));
        audit(home, &spec, res.is_ok());
        let reply = match res {
            Ok((name, file, repo, pinned)) => json!({"ok": true, "name": name, "repo": repo, "source": pinned,
                "file": file.and_then(|f| f.file_name().map(|n| n.to_string_lossy().to_string()))}),
            Err(e) => json!({"ok": false, "error": e.0}),
        };
        let _ = home::write_atomic(&q.join(format!("{id}.done")), reply.to_string().as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_are_strict() {
        let sha = "a".repeat(40);
        let s = parse_spec(&format!("g/sub/p@{sha}/skills/review/")).unwrap();
        assert_eq!(
            s,
            Spec {
                project: "g/sub/p".into(),
                sha: sha.clone(),
                rest: String::new(),
                path: "skills/review".into(),
                name: "review".into()
            }
        );
        let r = parse_spec("g/p:feature/x/skills/a/").unwrap();
        assert_eq!((r.sha.as_str(), r.rest.as_str()), ("", "feature/x/skills/a"));
        assert_eq!(parse_spec("7:").unwrap().rest, "");
        assert_eq!(parse_spec(&format!("42@{sha}")).unwrap().name, "42");
        assert_eq!(parse_spec(&format!("g/kit@{sha}")).unwrap().name, "kit");
        for bad in [
            format!("p@{sha}"),
            format!("0@{sha}"),
            format!("007@{sha}"),
            format!("g/p@{sha}/../x"),
            format!("g/p@{sha}/a/./b"),
            format!("g/p@{sha}/-x"),
            format!("g/../p@{sha}"),
            format!("g/p@{sha}/a b"),
            format!("g/p@{sha}/a%2F.."),
            format!("g/p@{sha}/a\\b"),
            format!("-g/p@{sha}"),
            format!("g/p@{}", "A".repeat(40)),
            "g/p@main".into(),
            "g/p:main/../x".into(),
            "g/p:-main".into(),
            "g/p:a:b".into(),
            format!("g/p:main@{sha}"),
            "g/p:main/a b".into(),
            format!("g/p{sha}"),
            format!("g/p@{sha}/{}", "a/".repeat(9)),
            String::new(),
        ] {
            assert!(parse_spec(&bad).is_err(), "{bad}");
        }
    }

    /// 處理請求時持有鎖 (CLI 依它知道 daemon 在忙，不會誤報沒有回應)，處理完放開；沒有請求時不持有
    #[test]
    fn the_daemon_holds_a_lock_while_it_fetches() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let q = home.path(QUEUE);
        home::ensure_private_dir(&q).unwrap();
        let lock = home.path(BUSY);
        let (seen, l) = (std::sync::Arc::new(std::sync::Mutex::new(Vec::new())), lock.clone());
        let s2 = seen.clone();
        let link = Oberon::fake(move |_, _| {
            s2.lock().unwrap().push(busy(&l));
            Err("no".into())
        });
        let gitlab = GitlabConfig {
            enabled: true,
            ..Default::default()
        };
        serve_queue(&home, &gitlab, &link);
        assert!(!lock.exists(), "nothing to do");
        let spec = json!({"spec": format!("g/p@{}", "a".repeat(40))}).to_string();
        std::fs::write(q.join(format!("{}.req", "0".repeat(16))), spec).unwrap();
        serve_queue(&home, &gitlab, &link);
        assert_eq!(*seen.lock().unwrap(), [true]);
        assert!(q.join(format!("{}.done", "0".repeat(16))).exists());
        // 平行的測試 fork 子程序時，放開要等它 exec
        let start = Instant::now();
        while busy(&lock) && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!busy(&lock));
    }

    #[test]
    fn hex_round_trips_and_rejects_garbage() {
        assert_eq!(unhex("68690a00").unwrap(), b"hi\n\0");
        assert_eq!(unhex("").unwrap(), b"");
        for bad in ["6", "6g", "AA", "0x"] {
            assert!(unhex(bad).is_none(), "{bad}");
        }
    }

    /// 分支或 tag：oberon 的 resolve_ref 結果固定成 commit 後才取得；結果的 SHA、路徑格式不合就拒絕 (不呼叫 repo_tree)
    #[test]
    fn refs_are_pinned_before_fetching() {
        let sha = "c".repeat(40);
        let mut gitlab = GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            ..Default::default()
        };
        gitlab.projects = vec![crate::config::ProjectRef::Id(7)];
        let run = |resolved: Value| {
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
            let c2 = calls.clone();
            let link = Oberon::fake(move |op, args| {
                c2.lock().unwrap().push((op.to_string(), args.clone()));
                Ok(match op {
                    "resolve_ref" => resolved.clone(),
                    "repo_tree" => json!({"project_id": 7, "path": "g/p", "single_file": false,
                                          "files": [{"path": "SKILL.md", "blob": "1"}]}),
                    _ => json!({"hex": "6869"}),
                })
            });
            let tmp = tempfile::tempdir().unwrap();
            let r = fetch_into(&gitlab, &link, "g/p:feature/x/skills/review", tmp.path());
            (r, calls.lock().unwrap().clone())
        };
        let (r, calls) = run(json!({"project_id": 7, "path": "g/p", "sha": sha, "file_path": "skills/review"}));
        let (name, _, _, pinned) = r.unwrap();
        assert_eq!(
            (name.as_str(), pinned),
            ("review", format!("gitlab:g/p@{sha}/skills/review"))
        );
        assert_eq!(calls[0].1, json!({"project": "g/p", "rest": "feature/x/skills/review"}));
        assert_eq!(calls[1].1["sha"], json!(sha));
        for bad in [
            json!({"project_id": 7, "path": "g/p", "sha": "C".repeat(40), "file_path": ""}),
            json!({"project_id": 7, "path": "g/p", "sha": "main", "file_path": ""}),
            json!({"project_id": 7, "path": "g/p", "sha": sha, "file_path": "../x"}),
            json!({"project_id": 7, "path": "g/p", "sha": sha, "file_path": "a@b"}),
            json!({"project_id": 7, "path": "g/p:x", "sha": sha, "file_path": ""}),
            json!({"project_id": 7, "path": "g/p", "file_path": ""}),
        ] {
            let (r, calls) = run(bad.clone());
            assert!(r.is_err(), "{bad}");
            assert_eq!(calls.len(), 1, "{bad}");
        }
    }

    /// oberon 的結果：範圍外、排除、不合法的名稱、筆數不符、過大的內容一律拒絕；正常時以 0600 寫出
    #[test]
    fn fetched_files_are_checked_again_and_written_privately() {
        use std::os::unix::fs::PermissionsExt;
        let sha = "c".repeat(40);
        let mut gitlab = GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            ..Default::default()
        };
        gitlab.projects = vec![crate::config::ProjectRef::Id(7)];
        gitlab.exclude.projects = vec![crate::config::ProjectRef::Path("g/ex".into())];
        let run = |gitlab: &GitlabConfig, tree: Value, blob: Value, spec: &str| {
            let (t, b) = (tree.clone(), blob.clone());
            let link = Oberon::fake(move |op, _| Ok(if op == "repo_tree" { t.clone() } else { b.clone() }));
            let tmp = tempfile::tempdir().unwrap();
            let r = fetch_into(gitlab, &link, spec, tmp.path()).map(|(n, f, repo, _)| (n, f.is_some(), repo));
            (tmp, r)
        };
        let ok_blob = json!({"hex": "6869"});
        let spec = format!("g/p@{sha}/skills/review");
        let (tmp, r) = run(
            &gitlab,
            json!({"project_id": 7, "path": "g/p", "single_file": false,
                "files": [{"path": "SKILL.md", "blob": "1"}, {"path": "docs/a.md", "blob": "2"}]}),
            ok_blob.clone(),
            &spec,
        );
        assert_eq!(r.unwrap(), ("review".to_string(), false, "g/p".to_string()));
        let f = tmp.path().join("docs/a.md");
        assert_eq!(std::fs::read(&f).unwrap(), b"hi");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(tmp.path().join("docs")).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let (tmp, r) = run(
            &gitlab,
            json!({"project_id": 7, "path": "g/p", "single_file": true, "files": [{"path": "", "blob": "1"}]}),
            ok_blob.clone(),
            &format!("g/p@{sha}/rules/style.md"),
        );
        assert_eq!(r.unwrap(), ("style.md".to_string(), true, "g/p".to_string()));
        assert!(tmp.path().join("style.md").is_file());
        for (tree, blob, why) in [
            (
                json!({"project_id": 99, "path": "other/x", "files": [{"path": "a", "blob": "1"}]}),
                ok_blob.clone(),
                "scope",
            ),
            (
                json!({"project_id": 7, "path": "g/ex", "files": [{"path": "a", "blob": "1"}]}),
                ok_blob.clone(),
                "scope",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "../a", "blob": "1"}]}),
                ok_blob.clone(),
                "file name",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "/etc/a", "blob": "1"}]}),
                ok_blob.clone(),
                "file name",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "", "blob": "1"}]}),
                ok_blob.clone(),
                "file name",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "single_file": true,
                "files": [{"path": "", "blob": "1"}, {"path": "", "blob": "2"}]}),
                ok_blob.clone(),
                "file list",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": []}),
                ok_blob.clone(),
                "file list",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "a", "blob": "1"}]}),
                json!({"hex": "zz"}),
                "content",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "a", "blob": "1"}]}),
                json!({"hex": "61".repeat(256 * 1024 + 1)}),
                "content",
            ),
            (
                json!({"project_id": 7, "path": "g/p", "files": [{"path": "a", "blob": "1"}, {"path": "a", "blob": "2"}]}),
                ok_blob.clone(),
                "exists",
            ),
        ] {
            let (_tmp, r) = run(&gitlab, tree.clone(), blob, &spec);
            let e = r.unwrap_err().0;
            assert!(e.contains(why), "{tree}: {e}");
        }
        // 設定：GitLab 停用、allow.clone 關閉
        gitlab.allow.clone = false;
        let (_tmp, r) = run(&gitlab, json!({}), json!({}), &spec);
        assert!(r.unwrap_err().0.contains("allow.clone is off"));
    }
}
