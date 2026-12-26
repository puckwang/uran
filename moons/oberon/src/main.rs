//! `oberon serve`：容器主程序 (控制通道的 unix socket、定期輪詢 GitLab)
//! `oberon serve-github`：同上，但連 GitHub (不輪詢)
//! `oberon control`：core 以 `exec -i` 執行，把 stdin/stdout 接到控制 socket
//! `oberon lockfiles <id>`：core 以 `exec` 讀走 push、checkout 改到的 lockfile
//! `oberon health`：compose healthcheck (image 沒有 shell)

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use oberon::control::Link;
use oberon::git::Git;
use oberon::poll;

/// 容器內 `/tmp` 為 tmpfs：socket 與心跳檔不與其他容器共用
const DEFAULT_SOCKET: &str = "/tmp/oberon/control.sock";
const HEARTBEAT: &str = "/tmp/oberon/alive";
const DEFAULT_WORKSPACE: &str = "/workspace";
/// oberon 私有的 tmpfs：git 在這裡 clone，完成後才複製到 workspace (agent 碰不到)
const DEFAULT_STAGE: &str = "/tmp/stage";
/// 唯讀 mirror (oberon 可寫、agent 唯讀；兩邊的路徑相同，agent repo 的 alternates 才有效)
const DEFAULT_MIRRORS: &str = "/mirrors";
const DEFAULT_GITHUB_OUT: &str = "/out";
const DEFAULT_GITHUB_WORK: &str = "/tmp/github";

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    // 在收到 token 之前 (`control` 也轉送 token)：git 與掃描程序是同一個 uid。做不到就不啟動 (fail closed)
    if let Err(e) = oberon::sinks::protect_memory() {
        eprintln!("oberon: {e}");
        return ExitCode::from(2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] | [] => serve(false).await,
        ["serve-github"] => serve(true).await,
        ["control"] => control().await,
        ["health"] => health(),
        ["lockfiles", id] => lockfiles(id),
        ["github-fetch", spec] => github_fetch(spec).await,
        _ => Err(
            "usage: oberon serve | serve-github | control | health | lockfiles <id> | github-fetch <owner>/<repo>@<sha>[/<path>] | github-fetch <owner>/<repo>:<branch or tag>[/<path>]"
                .to_string(),
        ),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oberon: {e}");
            ExitCode::from(2)
        }
    }
}

/// core 讀走改到的 lockfile ([`oberon::lockfiles`])
fn lockfiles(id: &str) -> Result<(), String> {
    use std::io::Write;
    let out = oberon::lockfiles::take(&PathBuf::from(env("OBERON_STAGE", DEFAULT_STAGE)), id)?;
    std::io::stdout().write_all(&out).map_err(|e| e.to_string())
}

/// `github-fetch` 容器 (一次性)：依 commit SHA 取得 github.com 公開 repo 的子目錄，寫到 `OBERON_GITHUB_OUT`。
/// 分支或 tag 先以 `git ls-remote` 解析成 commit。成功時 stdout 印一行 JSON
/// (`{"files":…,"bytes":…,"single_file":…,"sha":…,"path":…}`)。
async fn github_fetch(spec: &str) -> Result<(), String> {
    let target = oberon::github::Target::parse(spec)?;
    let out = PathBuf::from(env("OBERON_GITHUB_OUT", DEFAULT_GITHUB_OUT));
    let work = PathBuf::from(env("OBERON_GITHUB_WORK", DEFAULT_GITHUB_WORK));
    let res = async {
        let spec = oberon::github::pin(&Git::HTTPS, target, &work).await?;
        let sum = oberon::github::fetch(&Git::HTTPS, &spec.url(), &spec, &work, &out).await?;
        Ok::<_, String>((spec, sum))
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    let (spec, sum) = res?;
    println!(
        "{}",
        serde_json::json!({"files": sum.files, "bytes": sum.bytes, "single_file": sum.single_file,
                           "sha": spec.sha, "path": spec.path})
    );
    Ok(())
}

#[cfg(unix)]
async fn serve(github: bool) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let socket = PathBuf::from(env("OBERON_SOCKET", DEFAULT_SOCKET));
    // 正式 image 沒有 `insecure-test-transport` feature：一律 https
    let insecure = oberon::insecure_test_transport(std::env::var(oberon::INSECURE_TEST_TRANSPORT_ENV).ok().as_deref());
    if insecure {
        eprintln!("oberon: INSECURE TEST TRANSPORT (http) — test builds only");
    }
    let new = if github { Link::new_github } else { Link::new };
    let link = new(
        PathBuf::from(env("OBERON_WORKSPACE", DEFAULT_WORKSPACE)),
        PathBuf::from(env("OBERON_STAGE", DEFAULT_STAGE)),
        PathBuf::from(env("OBERON_MIRRORS", DEFAULT_MIRRORS)),
        if insecure { Git::HTTP_FOR_TESTS } else { Git::HTTPS },
        insecure,
    );
    let dir = socket.parent().ok_or("invalid OBERON_SOCKET")?;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", socket.display()))?;
    {
        let link = link.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let (r, w) = stream.into_split();
                        let link = link.clone();
                        tokio::spawn(async move { link.attach(r, w).await });
                    }
                    // 例如 fd 用完：稍等再試
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });
    }
    tokio::spawn(heartbeat());
    {
        let link = link.clone();
        tokio::spawn(async move { link.sweep_mirrors().await });
    }
    {
        // GitLab API 呼叫的稽核：每 5 秒交給 core 一次
        let link = link.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                link.send_api_calls().await;
            }
        });
    }
    if !github {
        tokio::spawn(poller(link));
    }
    eprintln!("oberon: waiting for uran core");
    shutdown().await;
    Ok(())
}

#[cfg(not(unix))]
async fn serve(_github: bool) -> Result<(), String> {
    Err("serve requires unix sockets".into())
}

async fn heartbeat() {
    loop {
        let _ = std::fs::write(HEARTBEAT, b"ok");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// 連線、初始化且 core 要求輪詢 (`poll`、`set_poll`) 時，每 `poll_secs` 查一次 To-Do；core 確認後才把 To-Do 標為 done。
/// 每次的結果 (成功與否、To-Do 數、新任務、略過的原因) 回報給 core。收到新的 `init` 時重設記憶，
/// 只留已成為任務的 label 項目 (例如換了 token 或權限後，之前因權限不足略過的 To-Do 會重新檢查)。
async fn poller(link: Arc<Link>) {
    let mut mem = poll::Memory::default();
    let mut current: Option<Arc<oberon::control::Ready>> = None;
    loop {
        let Some(r) = link.ready().await else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        if !current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &r)) {
            let same = current.as_ref().is_some_and(|c| c.cfg.url == r.cfg.url);
            mem = mem.renewed(same);
            current = Some(r.clone());
        }
        // 沒有 Agent 開任務佇列：不輪詢 To-Do 與觸發 label (To-Do 不會被標為 done)，也不回報
        if !link.polling() {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        let report = match poll::poll_once(&r.gl, &r.cfg, &mut mem).await {
            Ok(mut out) => {
                let mut delivered = 0;
                for t in &out.tasks {
                    if let Some(a) = link.send_task(t).await {
                        delivered += 1;
                        if let Err(e) = r.gl.mark_done(t.todo_id).await {
                            eprintln!("oberon: {e}");
                        }
                        link.after_delivery(&r, t, &a).await;
                    }
                }
                // 確定不會成為任務的 To-Do 標為 done (失敗時下一輪再標)
                for id in &out.dismiss {
                    if let Err(e) = r.gl.mark_done(*id).await {
                        eprintln!("oberon: {e}");
                    }
                }
                // label 觸發 (設定了 gitlab.<kind>.label 時)
                let now = oberon::time::now_ms();
                match poll::poll_labels(&r.gl, &r.cfg, &mut mem, now).await {
                    Ok((tasks, skipped)) => {
                        for lt in tasks {
                            if let Some(a) = link.send_task(&lt.task).await {
                                delivered += 1;
                                mem.delivered(lt.key, a.state == "skipped", (!a.existing).then_some(now));
                                link.after_delivery(&r, &lt.task, &a).await;
                            }
                        }
                        let room = poll::MAX_SKIPPED_REPORT.saturating_sub(out.skipped.len());
                        out.skipped.extend(skipped.into_iter().take(room));
                    }
                    Err(e) => eprintln!("oberon: label poll: {e}"),
                }
                serde_json::json!({
                    "ok": true, "todos": out.todos, "tasks": delivered, "skipped": out.skipped,
                })
            }
            Err(e) => {
                eprintln!("oberon: poll: {e}");
                serde_json::json!({"ok": false, "error": e, "todos": 0, "tasks": 0, "skipped": []})
            }
        };
        link.send_poll_report(&report).await;
        tokio::time::sleep(Duration::from_secs(r.cfg.poll_secs)).await;
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(unix)]
async fn control() -> Result<(), String> {
    let socket = env("OBERON_SOCKET", DEFAULT_SOCKET);
    let stream = tokio::net::UnixStream::connect(&socket)
        .await
        .map_err(|e| format!("{socket}: {e}"))?;
    let (mut sr, mut sw) = stream.into_split();
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    tokio::select! {
        r = tokio::io::copy(&mut stdin, &mut sw) => r.map(|_| ()),
        r = tokio::io::copy(&mut sr, &mut stdout) => r.map(|_| ()),
    }
    .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
async fn control() -> Result<(), String> {
    Err("control requires unix sockets".into())
}

/// 心跳檔在 30 秒內更新過才算健康。
fn health() -> Result<(), String> {
    let modified = std::fs::metadata(HEARTBEAT)
        .and_then(|m| m.modified())
        .map_err(|e| format!("{HEARTBEAT}: {e}"))?;
    match modified.elapsed() {
        Ok(age) if age < Duration::from_secs(30) => Ok(()),
        _ => Err("unhealthy".into()),
    }
}
