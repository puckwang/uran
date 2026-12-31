//! 不重啟 daemon 就換上新的設定；見 docs/web/README.md「套用設定」。
//!
//! 回合由 daemon 執行，重啟就會中斷。只改了可以換的設定時 ([`daemon::cold_stamp_of`] 沒變)，`uran start` 寫下請求
//! ([`request`])，由 daemon ([`serve`]) 換上設定與秘密、重新連線到 oberon 與 titania，再更新 stamp。
//! 請求只有設定的 hash：內容一律由 daemon 自己讀 `settings.toml`。

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::daemon::{self, Env, Replaced};
use super::web::Masker;
use super::{Context, restart};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::{sanitize, secrets};

/// 有這個環境變數的 `uran start` 只換設定：要重啟 daemon 才能套用時失敗 (使用者沒有同意中斷回合)
pub const ONLY_ENV: &str = "URAN_RELOAD_ONLY";

const REQUEST_FILE: &str = "reload.toml";
const RESULT_FILE: &str = "reload-result.toml";
const POLL: Duration = Duration::from_millis(300);
/// 等進行中的 GitLab 寫入送完：先不擋新的，一直沒有空檔才擋
const DRAIN_OPEN: Duration = Duration::from_secs(60);
const DRAIN_CLOSED: Duration = Duration::from_secs(120);
/// `uran agent` 不為了套用設定讓使用者久等：只等這麼久，而且不擋新的
const DRAIN_BRIEF: Duration = Duration::from_secs(5);
/// 等結果的時間：上面的，加上換設定本身
const WAIT: Duration = Duration::from_secs(240);
/// GitLab 的寫入一直沒送完 ([`busy`])
const BUSY: &str = "a GitLab or GitHub operation is still running";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    id: String,
    /// 要換上的設定 ([`daemon::config_stamp`])
    config: String,
    /// 只等 [`DRAIN_BRIEF`]
    brief: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Outcome {
    id: String,
    /// 空的為成功
    error: String,
}

// ---------------------------------------------------------------- 重新連線

/// 一條控制通道的子程序，換設定時結束它，由 [`daemon::reconnect_forever`] 以新的設定重新連線
#[derive(Debug, Default)]
pub struct Reconnect(Mutex<Link>);

#[derive(Debug)]
struct Link {
    pid: Option<u32>,
    /// 讀設定之後又換過：這次的連線不能用
    stale: bool,
}

impl Default for Link {
    fn default() -> Self {
        Self::NEW
    }
}

impl Link {
    const NEW: Self = Self {
        pid: None,
        stale: false,
    };
}

impl Reconnect {
    pub const fn new() -> Self {
        Self(Mutex::new(Link::NEW))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Link> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 讀設定之前呼叫
    pub fn begin(&self) {
        self.lock().stale = false;
    }

    /// 子程序已啟動；[`Reconnect::begin`] 之後設定換過時為 `false`
    pub fn attach(&self, pid: u32) -> bool {
        let mut l = self.lock();
        l.pid = Some(pid);
        !l.stale
    }

    /// 在回收子程序之前呼叫：之後 pid 可能被重用
    pub fn detach(&self) {
        self.lock().pid = None;
    }

    fn kick(&self) {
        let mut l = self.lock();
        l.stale = true;
        if let Some(pid) = l.pid {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

// ---------------------------------------------------------------- `uran start`

/// 這個 `uran start` 不可重啟 daemon 時的錯誤 ([`ONLY_ENV`])
pub fn refuse_restart() -> Result<()> {
    if std::env::var_os(ONLY_ENV).is_none() {
        return Ok(());
    }
    Err(Error::new(
        "the settings changed again and now need a restart; apply them again on the System page",
    ))
}

/// 沒有換上是因為 GitLab 的寫入還沒送完：之後再試就可能成功
pub fn busy(error: &str) -> bool {
    error.contains(BUSY)
}

/// 請執行中的 daemon 換上設定 (`config`：[`daemon::config_stamp`])，等它完成。`brief`：GitLab 還在寫入時不多等。
/// 呼叫端持有全域鎖
pub fn request(ctx: &Context, config: &str, brief: bool) -> Result<()> {
    let pid = daemon::running(ctx)?;
    let req = Request {
        id: super::agent::new_session_id(),
        config: config.into(),
        brief,
    };
    home::write_state(&ctx.home, REQUEST_FILE, &req)?;
    let result = wait(ctx, &req.id, WAIT, || daemon::running(ctx).ok().flatten() == pid);
    let _ = home::remove_state(&ctx.home, REQUEST_FILE);
    result
}

fn wait(ctx: &Context, id: &str, limit: Duration, alive: impl Fn() -> bool) -> Result<()> {
    let started = Instant::now();
    let mut told = false;
    loop {
        if let Some(r) = home::read_state::<Outcome>(&ctx.home, RESULT_FILE).filter(|r| r.id == id) {
            return if r.error.is_empty() {
                Ok(())
            } else {
                Err(Error::new(format!("the new settings were not applied: {}", r.error)))
            };
        }
        if !alive() {
            return Err(Error::new(
                "the core daemon stopped while applying the settings; run `uran start` again",
            ));
        }
        if started.elapsed() > limit {
            return Err(Error::new(
                "the core daemon did not apply the new settings in time; run `uran start` again",
            ));
        }
        if !told && started.elapsed() > Duration::from_secs(5) {
            told = true;
            eprintln!("[uran] waiting for running GitLab operations before applying the settings");
        }
        std::thread::sleep(POLL);
    }
}

// ---------------------------------------------------------------- daemon

/// daemon 啟動時：上一個 daemon 沒處理的請求不沿用 (它讀入的就是目前的設定)
pub fn forget(home: &Home) {
    for f in [REQUEST_FILE, RESULT_FILE] {
        let _ = home::remove_state(home, f);
    }
}

/// daemon 的 thread：處理 [`request`]
pub fn serve(ctx: &Context, env: &Env, mask: &Masker) -> ! {
    let mut done = None;
    let mut learned = None;
    loop {
        std::thread::sleep(POLL);
        learn_env_secrets(&ctx.home, env, mask, &mut learned);
        let Some(req) = home::read_state::<Request>(&ctx.home, REQUEST_FILE).filter(|r| Some(&r.id) != done.as_ref())
        else {
            continue;
        };
        let result = apply(ctx, env, mask, &req);
        match &result {
            Ok(()) => dlog!("settings applied without a restart"),
            Err(e) => dlog!("settings not applied: {}", sanitize::terminal_safe(&e.0)),
        }
        let out = Outcome {
            id: req.id.clone(),
            error: result.err().map(|e| sanitize::terminal_safe(&e.0)).unwrap_or_default(),
        };
        if let Err(e) = home::write_state(&ctx.home, RESULT_FILE, &out) {
            dlog!("settings: {}", sanitize::terminal_safe(&e.0));
        }
        done = Some(req.id);
    }
}

type Modified = [Option<std::time::SystemTime>; 2];

/// 給 agent 的 secret 有變更時 (`uran env secret`、WebUI) 加入遮蔽與比對；換掉、移除的舊值仍留在清單 (執行中的程式還有它)。
/// 以秘密的目錄與設定檔的修改時間判斷；設定讀不到時下次再試
fn learn_env_secrets(home: &Home, env: &Env, mask: &Masker, learned: &mut Option<Modified>) {
    let now = [home::SECRETS, home::SETTINGS].map(|f| std::fs::metadata(home.path(f)).and_then(|m| m.modified()).ok());
    if *learned == Some(now) {
        return;
    }
    let Ok(cfg) = Config::load_readonly(home) else {
        return;
    };
    let found = daemon::env_secret_values(home, &cfg);
    for (_, s) in &found {
        mask.add(s);
        super::chat::add_secret(s);
    }
    env.learn(&found, None);
    // 手動改了設定檔的也算
    if let Err(e) = super::env_secret_files::mark_all(home, &cfg) {
        dlog!("tool scan: {}", sanitize::terminal_safe(&e.0));
        return;
    }
    env.forget_files(&found, &super::env_secret_files::unreadable(home, &cfg));
    *learned = Some(now);
}

/// 換上 `settings.toml` 與秘密 (`want`：請求的設定)。任何一步失敗時沿用原本的，stamp 不更新 (仍顯示待套用)
fn apply(ctx: &Context, env: &Env, mask: &Masker, req: &Request) -> Result<()> {
    let kind = ctx.engine()?.kind;
    let drain = if req.brief {
        (DRAIN_BRIEF, Duration::ZERO)
    } else {
        (DRAIN_OPEN, DRAIN_CLOSED)
    };
    apply_with(ctx, env, mask, &req.config, drain, |cfg| ctx.engine_with(kind, cfg))
}

fn apply_with(
    ctx: &Context,
    env: &Env,
    mask: &Masker,
    want: &str,
    (open, closed): (Duration, Duration),
    engine: impl FnOnce(&Config) -> Result<crate::engine::Engine>,
) -> Result<()> {
    let cfg = Config::load_readonly(&ctx.home)?;
    if cfg.pending_migration.is_some() {
        return Err(Error::new(
            "settings.toml needs a confirmed migration first; run `uran config migrate --yes`",
        ));
    }
    let changed = || Error::new("the settings changed while they were being applied; try again");
    if daemon::config_stamp_of(&ctx.home, &cfg)? != want {
        return Err(changed());
    }
    let recorded = std::fs::read_to_string(ctx.path(daemon::STAMP_FILE)).unwrap_or_default();
    let cold = daemon::Stamp::parse(&recorded).and_then(|s| s.cold);
    if cold.is_none() || cold != Some(daemon::cold_stamp_of(&ctx.home, &cfg)?) {
        return Err(Error::new("these settings need a restart of the core daemon"));
    }
    let engine = engine(&cfg)?;
    let (named, unreadable) = daemon::daemon_secrets(&ctx.home, &cfg);
    // 讀不到時同 daemon 啟動：照常換上，但比對清單不完整，留言與 push 都拒絕 (fail closed)
    let token = secrets::get(&ctx.home, "gitlab-bot-token").unwrap_or_else(|_| env.token());
    let old = ctx.applied();
    let web = (old.web.idle_minutes, old.web.max_hours) != (cfg.web.idle_minutes, cfg.web.max_hours)
        || restart::password_changed(&ctx.home).unwrap_or(true);
    let gitlab = old.gitlab != cfg.gitlab || token != env.token();
    let github = old.github != cfg.github;

    // 先遮蔽、比對新的秘密，不等 GitLab：之後沒換上時也有效
    for (_, s) in &named {
        mask.add(s);
        super::chat::add_secret(s);
    }
    env.learn(&named, unreadable.as_ref());
    let _quiet =
        restart::quiesce(open, closed).ok_or_else(|| Error::new(format!("{BUSY}; try again when it finishes")))?;
    crate::audit::Audit::open_host(&ctx.home.root)?.try_record(
        "settings_changed",
        json!({
            "key": "core",
            "op": "reload",
            "via": "daemon",
            "loosening": super::settings::loosening(&old, &cfg),
        }),
    )?;
    let (secret_names, secrets) = named.into_iter().unzip();
    env.replace(Replaced {
        gitlab: cfg.gitlab.clone(),
        github: cfg.github.clone(),
        token,
        secrets,
        secret_names,
        secrets_error: unreadable,
    });
    ctx.apply(cfg, engine);
    if let Some(link) = env.oberon.as_ref().filter(|_| gitlab) {
        link.reconnect.kick();
    }
    if let Some(link) = env.oberon_github.as_ref().filter(|_| github) {
        link.reconnect.kick();
    }
    if web {
        super::web::TITANIA.kick();
    }
    // 期間秘密又改了：剛讀到的不一定是新的，留著待套用
    let now = daemon::Stamp::current(ctx)?;
    if now.config != want {
        return Err(changed());
    }
    home::write_atomic(&ctx.path(daemon::STAMP_FILE), now.render().as_bytes())?;
    // agent 容器由 daemon 重建：它知道哪些回合正要開始
    super::web_agents::apply_after_sessions(ctx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Kind};

    const SOON: (Duration, Duration) = (Duration::ZERO, Duration::ZERO);
    const TOKEN: &str = "ghp_0123456789abcdef0123456789abcdef0123";

    /// 以 `old` 執行中的 daemon
    fn daemon_with(old: Config) -> (tempfile::TempDir, Context, Env) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        old.save(&home).unwrap();
        let ctx = Context::for_test(home, old.clone());
        std::fs::create_dir_all(ctx.path("state")).unwrap();
        stamp(&ctx);
        let env = Env {
            home: Some(ctx.home.clone()),
            gitlab: old.gitlab.clone(),
            github: old.github.clone(),
            ..Default::default()
        };
        (tmp, ctx, env)
    }

    fn stamp(ctx: &Context) {
        let s = daemon::Stamp::current(ctx).unwrap().render();
        home::write_atomic(&ctx.path(daemon::STAMP_FILE), s.as_bytes()).unwrap();
    }

    fn engine(ctx: &Context) -> impl FnOnce(&Config) -> Result<Engine> + '_ {
        |cfg| ctx.engine_with(Kind::Docker, cfg)
    }

    fn want(ctx: &Context) -> String {
        daemon::config_stamp_of(&ctx.home, &Config::load_readonly(&ctx.home).unwrap()).unwrap()
    }

    fn needed(ctx: &Context) -> bool {
        daemon::start_needed(&ctx.home, &Config::load_readonly(&ctx.home).unwrap())
    }

    fn audit_log(ctx: &Context) -> String {
        std::fs::read_dir(ctx.path("state/audit"))
            .unwrap()
            .flatten()
            .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
            .collect()
    }

    /// 放寬在換上之後才生效，之後的請求立刻用它；新舊秘密都遮蔽
    #[test]
    fn settings_and_secrets_are_replaced_while_running() {
        let (_t, ctx, env) = daemon_with(Config::default());
        let mask = Masker::new(&[]);
        let mut new = Config::default();
        new.gitlab.comment_visibility = "public".into();
        new.agent.memory = "3g".into();
        new.save(&ctx.home).unwrap();
        secrets::set(&ctx.home, "claude-oauth-token", TOKEN).unwrap();
        assert_eq!(
            env.gitlab().comment_visibility,
            "internal",
            "looser: not before it is applied"
        );
        assert!(needed(&ctx));

        apply_with(&ctx, &env, &mask, &want(&ctx), SOON, engine(&ctx)).unwrap();
        assert_eq!(env.gitlab().comment_visibility, "public");
        assert_eq!(ctx.applied().agent.memory, "3g");
        assert!(ctx.applied_engine().is_some(), "containers get the new variables");
        assert!(env.secrets().unwrap().contains(&TOKEN.to_string()));
        assert!(!mask.text(TOKEN, 999).contains(TOKEN));
        assert!(!needed(&ctx));
        let log = audit_log(&ctx);
        assert!(
            log.contains(r#""op":"reload""#) && log.contains(r#""loosening":true"#),
            "{log}"
        );

        // 換掉的舊值仍不能出現在留言中
        let next = TOKEN.replace('0', "9");
        secrets::set(&ctx.home, "claude-oauth-token", &next).unwrap();
        apply_with(&ctx, &env, &mask, &want(&ctx), SOON, engine(&ctx)).unwrap();
        let known = env.secrets().unwrap();
        assert!(known.contains(&next) && known.contains(&TOKEN.to_string()));
        // 之後收緊仍立即生效
        Config::default().save(&ctx.home).unwrap();
        assert_eq!(env.gitlab().comment_visibility, "internal");
    }

    /// 換掉的機密檔案照樣比對，太多時由最舊的開始不比對；目前的與讀不到的一定留著，編號不變
    #[test]
    fn replaced_secret_files_do_not_pile_up() {
        let (_t, _ctx, env) = daemon_with(Config::default());
        let before = env.secrets().unwrap().len();
        let batch = |n: usize, file: &str| -> Vec<(String, String)> {
            (0..200)
                .map(|i| (format!("web/{file} KEY_{i}"), format!("value-{n}-{i:04}")))
                .collect()
        };
        let lost = batch(9, "lost.env");
        env.learn(&lost, None);
        for n in 0..5 {
            let found = batch(n, "app.env");
            env.learn(&found, None);
            env.forget_files(&found, &["web/lost.env".into()]);
            let known = env.secrets().unwrap();
            assert_eq!(known.len(), before + 200 * (n + 2), "indexes do not move");
            assert!(found.iter().chain(&lost).all(|(_, v)| known.contains(v)), "{n}");
            let live = known.iter().skip(before).filter(|v| !v.is_empty()).count();
            assert_eq!(live, 800.min(200 * (n + 2)));
        }
        let known = env.secrets().unwrap();
        assert!(known.contains(&"value-2-0000".into()) && !known.contains(&"value-1-0199".into()));
    }

    /// 終端機加入給 agent 的 secret：daemon 不必套用就遮蔽與比對，換掉、移除的舊值也是；讀不到的要修好後套用
    #[test]
    fn agent_secrets_are_learned_without_applying() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, ctx, env) = daemon_with(Config::default());
        let (mask, mut learned) = (Masker::new(&[]), None);
        learn_env_secrets(&ctx.home, &env, &mask, &mut learned);
        let file = secrets::env_file("default", "SENTRY_TOKEN");
        let mut cfg = Config::default();
        let e = cfg.environments.entry("default".into()).or_default();
        e.secrets.insert("SENTRY_TOKEN".into(), String::new());
        for v in ["first-value-1", "second-value-2"] {
            std::thread::sleep(Duration::from_millis(20));
            secrets::set(&ctx.home, &file, v).unwrap();
            cfg.save(&ctx.home).unwrap();
            assert!(!needed(&ctx), "nothing to apply");
            learn_env_secrets(&ctx.home, &env, &mask, &mut learned);
        }
        std::thread::sleep(Duration::from_millis(20));
        Config::default().save(&ctx.home).unwrap();
        secrets::unset(&ctx.home, &file).unwrap();
        learn_env_secrets(&ctx.home, &env, &mask, &mut learned);
        for v in ["first-value-1", "second-value-2"] {
            assert!(env.secrets().unwrap().contains(&v.to_string()), "{v}");
            assert_eq!(mask.text(v, 99), "[secret]");
        }
        let r = env.applied();
        assert_eq!(r.secret_names, [file.clone(), file.clone()], "the user sees which one");

        // daemon 啟動時讀不到：留言與 push 拒絕，修好後顯示要套用
        secrets::set(&ctx.home, &file, "third-value-3").unwrap();
        cfg.save(&ctx.home).unwrap();
        let p = secrets::path(&ctx.home, &file).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(daemon::daemon_secrets(&ctx.home, &cfg).1.is_some());
        ctx.apply(cfg.clone(), engine(&ctx)(&cfg).unwrap());
        stamp(&ctx);
        assert!(!needed(&ctx));
        secrets::set(&ctx.home, &file, "third-value-3").unwrap();
        assert!(needed(&ctx));
    }

    /// 繞過：要重啟的設定、與請求不同的設定、讀不出的檔案、沒有分級紀錄的 stamp 都不換，原本的照舊
    #[test]
    fn anything_else_is_refused() {
        let (_t, ctx, env) = daemon_with(Config::default());
        let mask = Masker::new(&[]);
        let before = std::fs::read_to_string(ctx.path(daemon::STAMP_FILE)).unwrap();
        let mut new = Config::default();
        new.gitlab.comment_visibility = "public".into();
        new.save(&ctx.home).unwrap();
        let asked = want(&ctx);
        let refused = |want: &str, why: &str| {
            let e = apply_with(&ctx, &env, &mask, want, SOON, engine(&ctx)).unwrap_err().0;
            assert!(e.contains(why), "{e}");
            assert_eq!(env.gitlab().comment_visibility, "internal");
            assert_eq!(ctx.applied().gitlab.comment_visibility, "internal");
        };
        for w in ["", "x", &asked.to_uppercase(), &format!("{asked}\n")] {
            refused(w, "changed while");
        }
        new.web.port = 1999;
        new.save(&ctx.home).unwrap();
        refused(&asked, "changed while");
        refused(&want(&ctx), "need a restart");
        new.web.port = Config::default().web.port;
        new.save(&ctx.home).unwrap();
        assert_eq!(std::fs::read_to_string(ctx.path(daemon::STAMP_FILE)).unwrap(), before);
        // 舊版 daemon 的 stamp
        let old: String = before
            .lines()
            .filter(|l| !l.starts_with("cold "))
            .map(|l| format!("{l}\n"))
            .collect();
        for s in [old.as_str(), "", "garbage"] {
            std::fs::write(ctx.path(daemon::STAMP_FILE), s).unwrap();
            refused(&asked, "need a restart");
        }
        std::fs::write(ctx.path(daemon::STAMP_FILE), &before).unwrap();
        let e = apply_with(&ctx, &env, &mask, &asked, SOON, |_| Err(Error::new("no engine")));
        assert_eq!(e.unwrap_err().0, "no engine");
        assert_eq!(env.gitlab().comment_visibility, "internal");
        std::fs::write(ctx.path("settings.toml"), "x = [").unwrap();
        assert!(apply_with(&ctx, &env, &mask, &asked, SOON, engine(&ctx)).is_err());
    }

    /// GitLab 的寫入還沒送完：不換，之後可以再試；新的秘密已經不能出現在留言與畫面
    #[test]
    fn running_writes_postpone_the_change() {
        let (_t, ctx, env) = daemon_with(Config::default());
        let mut new = Config::default();
        new.gitlab.comment_visibility = "public".into();
        new.save(&ctx.home).unwrap();
        secrets::set(&ctx.home, "claude-oauth-token", TOKEN).unwrap();
        let mask = Masker::new(&[]);
        let held = restart::hold();
        let e = apply_with(&ctx, &env, &mask, &want(&ctx), SOON, engine(&ctx))
            .unwrap_err()
            .0;
        assert!(busy(&e), "{e}");
        assert!(env.secrets().unwrap().contains(&TOKEN.to_string()));
        assert!(!mask.text(TOKEN, 999).contains(TOKEN));
        assert_eq!(env.gitlab().comment_visibility, "internal");
        assert!(needed(&ctx));
        drop(held);
        apply_with(&ctx, &env, &mask, &want(&ctx), SOON, engine(&ctx)).unwrap();
        assert!(!busy("these settings need a restart of the core daemon"));
    }

    /// 有秘密讀不到：設定照常換上，但留言與 push 都拒絕
    #[cfg(unix)]
    #[test]
    fn unreadable_secrets_stop_comments() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, ctx, env) = daemon_with(Config::default());
        secrets::set(&ctx.home, "gitlab-bot-token", TOKEN).unwrap();
        stamp(&ctx);
        let path = secrets::path(&ctx.home, "gitlab-bot-token").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(env.secrets().is_ok());
        apply_with(&ctx, &env, &Masker::new(&[]), &want(&ctx), SOON, engine(&ctx)).unwrap();
        assert!(env.secrets().is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        apply_with(&ctx, &env, &Masker::new(&[]), &want(&ctx), SOON, engine(&ctx)).unwrap();
        assert!(env.secrets().unwrap().contains(&TOKEN.to_string()));
    }

    /// `uran start` 只看自己的請求的結果；daemon 停止或沒有回應時失敗
    #[test]
    fn waiting_for_the_daemon() {
        let (_t, ctx, _env) = daemon_with(Config::default());
        let answer = |id: &str, error: &str| {
            let out = Outcome {
                id: id.into(),
                error: error.into(),
            };
            home::write_state(&ctx.home, RESULT_FILE, &out).unwrap();
        };
        answer("other", "");
        assert!(
            wait(&ctx, "a", Duration::ZERO, || true)
                .unwrap_err()
                .0
                .contains("in time")
        );
        assert!(wait(&ctx, "a", WAIT, || false).unwrap_err().0.contains("stopped"));
        answer("a", "boom");
        assert!(wait(&ctx, "a", WAIT, || true).unwrap_err().0.contains("boom"));
        answer("a", "");
        wait(&ctx, "a", WAIT, || true).unwrap();
        forget(&ctx.home);
        assert!(wait(&ctx, "a", Duration::ZERO, || true).is_err());
    }

    /// 換設定結束現在的連線；讀了舊設定才啟動的也不能用
    #[cfg(unix)]
    #[test]
    fn a_connection_with_old_settings_is_closed() {
        use std::os::unix::process::ExitStatusExt;
        let link = Reconnect::new();
        link.begin();
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        assert!(link.attach(child.id()));
        link.kick();
        assert_eq!(child.wait().unwrap().signal(), Some(15));
        link.detach();
        link.kick();
        link.begin();
        link.kick();
        assert!(!link.attach(1), "changed after the settings were read");
        link.detach();
        link.begin();
        assert!(link.attach(1));
    }
}
