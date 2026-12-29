//! `uran ssh`：SSH 金鑰的管理，與每個 Environment 的簽章容器 (`uran-ssh-<Environment>`，只跑 `ssh-agent`)。
//!
//! 私鑰由 core 以 `exec -i … ssh-add -` 的 stdin 交付，只在 `ssh-agent` 的記憶體：不在環境變數、檔案、image。
//! 容器重啟或 agent 經 socket 清掉、鎖住時，daemon 每 30 秒 ([`reconcile`]) 重新載入。

use std::time::Duration;

use serde_json::json;

use super::{Context, policy};
use crate::cli::{Service, SshCmd};
use crate::error::{Error, Result};
use crate::{process, secrets, ssh};
use uran_web_proto::ssh::SshProblem as Problem;

const EXEC_TIMEOUT: Duration = Duration::from_secs(20);
/// 讀入的私鑰、`known_hosts` 檔的大小上限
const MAX_FILE: u64 = 1024 * 1024;

fn read_file(path: &std::path::Path) -> Result<String> {
    use std::io::Read;
    let io = |e| Error::io(path.display(), e);
    let mut out = String::new();
    std::fs::File::open(path)
        .map_err(io)?
        .take(MAX_FILE)
        .read_to_string(&mut out)
        .map_err(io)?;
    Ok(out)
}

pub fn run(ctx: &mut Context, cmd: SshCmd) -> Result<()> {
    let _lock = match cmd {
        SshCmd::List => None,
        _ => Some(policy::lock_and_reload(ctx)?),
    };
    match cmd {
        SshCmd::List => {
            for (name, k) in &ctx.cfg.ssh {
                let (state, public) = match secrets::get(&ctx.home, &secret(name))? {
                    Some(line) => (ssh::fingerprint(&line)?, ssh::authorized_key(name, &line)?),
                    None => ("no key".into(), String::new()),
                };
                println!(
                    "{name}\t{}\t{}\t{state}\t{public}{}",
                    k.environment,
                    k.destinations.join(" "),
                    if k.paused { "\t(paused)" } else { "" }
                );
            }
            Ok(())
        }
        SshCmd::Add {
            name,
            to,
            key,
            known_hosts,
            env,
            yes,
        } => {
            if !ssh::valid_name(&name) {
                return Err(Error::new("names are [a-z][a-z0-9-]{0,31}"));
            }
            if ctx.cfg.ssh.contains_key(&name) {
                return Err(Error::new(format!(
                    "{name} already exists; remove it first (uran ssh remove {name})"
                )));
            }
            if crate::agents::environment(&ctx.cfg.environments, &env).is_none() {
                return Err(Error::new(format!("no environment {env}")));
            }
            let mut dests = to
                .iter()
                .map(|t| ssh::Destination::parse(t))
                .collect::<Result<Vec<_>>>()?;
            dests.dedup();
            let line = ssh::parse_private_key(&read_file(&key)?)?;
            let fingerprint = ssh::fingerprint(&line)?;
            if let Some(other) = same_key(ctx, &env, &fingerprint, None)? {
                return Err(Error::new(format!(
                    "{other} already uses this key in {env}; remove it and add one entry with every --to"
                )));
            }
            let host_keys = ssh::host_keys(&read_file(&known_hosts)?, &dests)?;
            let list: Vec<String> = dests.iter().map(ToString::to_string).collect();
            println!(
                "agents in {env} can log in with this key ({fingerprint}) to: {}",
                list.join(", ")
            );
            println!("they cannot read the key. uran logs the destination, time and bytes, not what they do there");
            println!(
                "a server that allows forwarding becomes a way around the egress allowlist: start this key's line in \
                 its authorized_keys with `{}`",
                ssh::AUTHORIZED_KEYS_HINT
            );
            warn_gitlab(&ctx.cfg, &dests);
            if !yes {
                return Err(Error::new("add --yes to confirm"));
            }
            let mut cfg = ctx.cfg.clone();
            cfg.ssh.insert(
                name.clone(),
                ssh::Key {
                    environment: env.clone(),
                    destinations: list.clone(),
                    host_keys,
                    paused: false,
                },
            );
            cfg.check_saving()?;
            let first = !ssh::enabled(&ctx.cfg, &env);
            let before = stamp(ctx, &env);
            store(
                ctx,
                cfg,
                &name,
                &line,
                json!({"key": format!("ssh.{name}"), "op": "add", "environment": env, "value": list, "loosening": true}),
            )?;
            if first {
                println!("run `uran start` to add the SSH client and the signing container");
            } else if let Err(e) = added(ctx, &env, &before) {
                eprintln!("[uran] {}; the core daemon tries again within 30 s", e.0);
            }
            Ok(())
        }
        SshCmd::Set {
            name,
            rename,
            to,
            key,
            known_hosts,
            yes,
        } => {
            if rename.is_none() && to.is_empty() && key.is_none() && known_hosts.is_none() {
                return Err(Error::new(
                    "nothing to change; use --name, --to, --known-hosts or --key",
                ));
            }
            let Some(old) = ctx.cfg.ssh.get(&name).cloned() else {
                return Err(Error::new(format!("no SSH key {name}; see `uran ssh list`")));
            };
            let dests = if to.is_empty() {
                old.parsed()?
            } else {
                to.iter()
                    .map(|t| ssh::Destination::parse(t))
                    .collect::<Result<Vec<_>>>()?
            };
            let host_keys = match known_hosts {
                Some(file) => ssh::host_keys(&read_file(&file)?, &dests)?,
                None => kept_host_keys(&old, &dests)?,
            };
            let mut destinations: Vec<String> = dests.iter().map(ToString::to_string).collect();
            destinations.dedup();
            let change = Change {
                new_name: rename.unwrap_or_else(|| name.clone()),
                key: ssh::Key {
                    environment: old.environment.clone(),
                    destinations,
                    host_keys,
                    paused: old.paused,
                },
                line: key.map(|file| ssh::parse_private_key(&read_file(&file)?)).transpose()?,
                name,
            };
            let login = change.login(&old);
            change.check(ctx)?;
            if change.key.destinations != old.destinations {
                println!(
                    "{}: {} -> {}",
                    change.name,
                    old.destinations.join(", "),
                    change.key.destinations.join(", ")
                );
                warn_gitlab(&ctx.cfg, &dests);
            }
            if login {
                println!("egress restarts to cut open connections; other agents' connections drop once");
                if !yes {
                    return Err(Error::new("add --yes to confirm"));
                }
            }
            let engine = ctx.engine().is_ok();
            let problems = change.apply(ctx, engine, |ctx, event| {
                policy::audit(ctx, event);
                Ok(())
            })?;
            if let Some(line) = &change.line {
                println!(
                    "the old key no longer works. add this line to authorized_keys on the server and delete the old one:"
                );
                println!("{}", ssh::authorized_key(&change.new_name, line)?);
            }
            for (what, e) in problems {
                let next = match what {
                    Problem::Egress => "saved, but not applied; run `uran start`".into(),
                    Problem::Load => "saved; the core daemon loads the key within 30 s".into(),
                    Problem::OldFile => format!(
                        "the old private key file is still there; run `uran ssh remove {}`",
                        change.name
                    ),
                };
                eprintln!("[uran] {next}: {}", e.0);
            }
            println!(
                "saved{}",
                if engine {
                    ""
                } else {
                    "; applies when services start (uran start)"
                }
            );
            Ok(())
        }
        SshCmd::Remove { name } => {
            let mut cfg = ctx.cfg.clone();
            let Some(k) = cfg.ssh.remove(&name) else {
                // `add` 寫入私鑰後、存設定前被中止時留下的：沒有載入過，刪掉檔案即可
                if ssh::valid_name(&name) && secrets::is_set(&ctx.home, &secret(&name))? {
                    secrets::unset(&ctx.home, &secret(&name))?;
                    policy::audit(ctx, json!({"key": format!("ssh.{name}"), "op": "remove"}));
                    println!("removed the private key left by an unfinished `uran ssh add {name}`");
                    return Ok(());
                }
                return Err(Error::new(format!("no SSH key {name}; see `uran ssh list`")));
            };
            cfg.check_saving()?;
            println!("egress restarts to cut open connections; other agents' connections drop once");
            // 先收回 key，再切斷連線：反過來的話切斷後還能重新登入。收不回來時仍存檔、移除放行，daemon 之後再收
            let before = stamp(ctx, &k.environment);
            let revoked = revoke(ctx, &k.environment);
            secrets::unset(&ctx.home, &secret(&name))?;
            policy::save_and_apply(
                ctx,
                cfg,
                Service::Egress,
                json!({"key": format!("ssh.{name}"), "op": "remove", "environment": k.environment}),
            )?;
            if let Err(e) = removed(ctx, &k.environment, &before, revoked) {
                eprintln!(
                    "[uran] {}; the key may stay usable until the core daemon removes it (within 30 s, while uran runs)",
                    e.0
                );
            }
            Ok(())
        }
        SshCmd::Pause { names } => pause(ctx, &names, true, true),
        SshCmd::Resume { names, yes } => pause(ctx, &names, false, yes),
    }
}

/// 暫停或恢復 (CLI 與 WebUI 共用)；回傳受影響的 Environment。沒有這把 key、已是那個狀態的拒絕，有一把被拒絕就整批不改
pub fn set_paused(
    cfg: &mut crate::config::Config,
    names: &[String],
    paused: bool,
) -> std::result::Result<Vec<String>, String> {
    let mut next = cfg.clone();
    let mut envs = std::collections::BTreeSet::new();
    for name in names {
        let k = next.ssh.get_mut(name).ok_or_else(|| format!("no SSH key {name}"))?;
        if k.paused == paused {
            return Err(format!("{name} is {} paused", if paused { "already" } else { "not" }));
        }
        k.paused = paused;
        envs.insert(k.environment.clone());
    }
    *cfg = next;
    Ok(envs.into_iter().collect())
}

pub fn pause_event(names: &[String], paused: bool) -> serde_json::Value {
    policy::pause_event("ssh", names.iter().cloned().map(Into::into).collect(), paused)
}

/// 存檔前，每個受影響的 Environment 的 [`stamp`] 與收回 key 的結果
pub struct Pausing {
    envs: Vec<(String, String, Result<()>)>,
    paused: bool,
}

impl Pausing {
    /// 暫停時先收回 key，再存檔、切斷連線：反過來的話切斷後還能重新登入 (同移除)
    pub fn begin(ctx: &Context, envs: Vec<String>, paused: bool) -> Self {
        let one = |env: String| {
            let before = stamp(ctx, &env);
            let revoked = if paused { revoke(ctx, &env) } else { Ok(()) };
            (env, before, revoked)
        };
        Pausing {
            envs: envs.into_iter().map(one).collect(),
            paused,
        }
    }

    /// 存檔並重建 egress 之後：載入應有的 key。每個 Environment 都做完才回報錯誤；`ctx` 為新的設定
    pub fn finish(self, ctx: &Context) -> Result<()> {
        let mut out = Ok(());
        for (env, before, revoked) in self.envs {
            let done = if self.paused {
                removed(ctx, &env, &before, revoked)
            } else {
                added(ctx, &env, &before)
            };
            out = out.and(done.map_err(|e| Error::new(format!("{env}: {}", e.0))));
        }
        out
    }
}

/// `uran ssh pause|resume`
fn pause(ctx: &mut Context, names: &[String], paused: bool, yes: bool) -> Result<()> {
    let mut cfg = ctx.cfg.clone();
    let envs = set_paused(&mut cfg, names, paused).map_err(Error::new)?;
    cfg.check_saving()?;
    if paused {
        println!("egress restarts to cut open connections; other agents' connections drop once");
    } else {
        for name in names {
            let k = &cfg.ssh[name];
            println!(
                "agents in {} can log in with {name} to: {}",
                k.environment,
                k.destinations.join(", ")
            );
        }
        if !yes {
            return Err(Error::new("add --yes to confirm"));
        }
    }
    let going = Pausing::begin(ctx, envs, paused);
    let saved = policy::save_and_apply(ctx, cfg, Service::Egress, pause_event(names, paused));
    // 沒存成時 `ctx.cfg` 不變：載回原本的 key
    let settled = if ctx.engine().is_ok() {
        going.finish(ctx)
    } else {
        Ok(())
    };
    saved?;
    if let Err(e) = settled {
        let what = if paused {
            "the key may stay usable until the core daemon removes it (within 30 s, while uran runs)"
        } else {
            "the core daemon tries again within 30 s"
        };
        eprintln!("[uran] {}; {what}", e.0);
    }
    Ok(())
}

fn warn_gitlab(cfg: &crate::config::Config, dests: &[ssh::Destination]) {
    if dests.iter().any(|d| is_gitlab(cfg, &d.host)) {
        println!("warning: this is your GitLab host: pushes over SSH skip uran's secret scan and approvals");
    }
}

/// 這個 Environment 已使用這把 key 的項目 (`except` 除外)。同一把 key 在同一個 ssh-agent 只能有一組限定：後載入的會蓋掉前一組
fn same_key(ctx: &Context, env: &str, fingerprint: &str, except: Option<&str>) -> Result<Option<String>> {
    for (other, k) in &ctx.cfg.ssh {
        if k.environment == env
            && Some(other.as_str()) != except
            && secrets::get(&ctx.home, &secret(other))?
                .is_some_and(|l| ssh::fingerprint(&l).is_ok_and(|f| f == fingerprint))
        {
            return Ok(Some(other.clone()));
        }
    }
    Ok(None)
}

/// 沿用已固定的 host key。只在 `主機:port` 不變時可以：同一個主機名稱的另一個 port 可能是別台機器，
/// 而 host key 沒有記 port。所以同一台主機減少 port 時也不能沿用 (分不出哪一把屬於移除的)
pub fn kept_host_keys(old: &ssh::Key, dests: &[ssh::Destination]) -> Result<Vec<String>> {
    let before: Vec<String> = old.parsed()?.iter().map(ssh::Destination::entry).collect();
    if let Some(d) = dests.iter().find(|d| !before.contains(&d.entry())) {
        return Err(Error::new(format!("no host key for {}; add --known-hosts", d.entry())));
    }
    if let Some(gone) = old
        .parsed()?
        .iter()
        .find(|o| !dests.iter().any(|d| d.entry() == o.entry()) && dests.iter().any(|d| d.host == o.host))
    {
        return Err(Error::new(format!(
            "{} is removed but {} stays, and its host key must not be trusted there; add --known-hosts",
            gone.entry(),
            gone.host
        )));
    }
    Ok(old
        .host_keys
        .iter()
        .filter(|l| dests.iter().any(|d| l.split(' ').next() == Some(&d.host)))
        .cloned()
        .collect())
}

/// 修改一把 key (`uran ssh set`、WebUI 的 `ssh.edit`)
pub struct Change {
    pub name: String,
    /// 不改名時與 `name` 相同
    pub new_name: String,
    pub key: ssh::Key,
    /// 換成的私鑰；`None` 為不換
    pub line: Option<String>,
}

impl Change {
    /// 能登入的對象或使用的 key 改變 (放寬，要切斷既有的連線)；只改名時為 `false`
    pub fn login(&self, old: &ssh::Key) -> bool {
        self.line.is_some() || self.key != *old
    }

    /// 修改後的設定。只檢查，不改變任何東西
    pub fn check(&self, ctx: &Context) -> Result<crate::config::Config> {
        let mut cfg = ctx.cfg.clone();
        if cfg.ssh.remove(&self.name).is_none() {
            return Err(Error::new(format!("no SSH key {}", self.name)));
        }
        if !ssh::valid_name(&self.new_name) {
            return Err(Error::new("names are [a-z][a-z0-9-]{0,31}"));
        }
        if cfg.ssh.contains_key(&self.new_name) {
            return Err(Error::new(format!(
                "{} already exists; remove it first or choose another name",
                self.new_name
            )));
        }
        if let Some(line) = &self.line {
            secrets::validate(line).map_err(|_| Error::new("the private key is too long"))?;
            let env = &self.key.environment;
            if let Some(other) = same_key(ctx, env, &ssh::fingerprint(line)?, Some(&self.name))? {
                return Err(Error::new(format!("{other} already uses this key in {env}")));
            }
        }
        cfg.ssh.insert(self.new_name.clone(), self.key.clone());
        cfg.check_saving()?;
        Ok(cfg)
    }

    /// 稽核 → 收回簽章容器的 key → 存檔 → 重建 egress 切斷連線 → 載入。呼叫端持有全域鎖，成功後 `ctx` 為新的設定。
    /// 收不回來時不修改：同一把 key 換了目的地後，[`load`] 分辨不出容器內是舊的限定。
    /// `engine`：可以使用容器引擎
    pub fn apply(
        &self,
        ctx: &mut Context,
        engine: bool,
        audit: impl FnOnce(&Context, serde_json::Value) -> Result<()>,
    ) -> Result<Vec<(Problem, Error)>> {
        let env = self.key.environment.clone();
        super::services::with_container(&env, || self.apply_held(ctx, engine, audit))
    }

    fn apply_held(
        &self,
        ctx: &mut Context,
        engine: bool,
        audit: impl FnOnce(&Context, serde_json::Value) -> Result<()>,
    ) -> Result<Vec<(Problem, Error)>> {
        let cfg = self.check(ctx)?;
        let old = ctx.cfg.ssh[&self.name].clone();
        let (env, login) = (old.environment.as_str(), self.login(&old));
        let renamed = self.new_name != self.name;
        let (from, to) = (secret(&self.name), secret(&self.new_name));
        // 不換 key 時私鑰讀得到才能改名
        let before_line = secrets::get(&ctx.home, &from);
        let line = match (&self.line, &before_line) {
            (Some(line), _) => line.clone(),
            (None, Ok(Some(line))) => line.clone(),
            (None, _) => return Err(Error::new(format!("cannot read the SSH key {}; replace it", self.name))),
        };
        audit(
            ctx,
            json!({"key": format!("ssh.{}", self.name), "op": "set", "environment": env, "name": self.new_name,
                   "from": old.destinations, "value": self.key.destinations, "host_key": self.key.host_fingerprints(),
                   "fingerprint": ssh::fingerprint(&line)?, "key_changed": self.line.is_some(), "loosening": login}),
        )?;
        let before = stamp(ctx, env);
        if login && engine {
            revoke(ctx, env).map_err(|e| Error::new(format!("nothing changed: {}", e.0)))?;
        }
        if renamed || self.line.is_some() {
            secrets::set(&ctx.home, &to, &line)?;
        }
        if let Err(e) = cfg.save(&ctx.home) {
            // 設定不變：私鑰也換回來
            match before_line {
                _ if renamed => secrets::unset(&ctx.home, &to)?,
                Ok(Some(old)) => secrets::set(&ctx.home, &from, &old)?,
                _ => secrets::unset(&ctx.home, &from)?,
            }
            return Err(e);
        }
        ctx.cfg = cfg;
        let mut problems = Vec::new();
        let mut note = |what: Problem, r: Result<()>| {
            if let Err(e) = r {
                problems.push((what, e));
            }
        };
        let built =
            crate::assets::write_build_dir(&ctx.home.build_dir(), &ctx.cfg, super::learn::portia_until(&ctx.home));
        let ready = built.is_ok();
        note(Problem::Egress, built.map(|_| ()));
        if engine && ready {
            if login {
                // 只改帳號或 key 時 egress 的設定不變，熱載不會切斷既有的連線
                note(
                    Problem::Egress,
                    super::services::recreate(ctx, Service::Egress).map(|_| ()),
                );
            }
            // 再清一次：存檔前開始的 `uran agent` (另一個程序) 可能以舊的限定載入了同一把 key
            let clean = if login { revoke(ctx, env) } else { Ok(()) };
            note(Problem::Load, clean.and_then(|()| added(ctx, env, &before)));
        }
        if renamed {
            note(Problem::OldFile, secrets::unset(&ctx.home, &from));
        }
        Ok(problems)
    }
}

/// 設定的 GitLab 主機：以 SSH push 不經 uran 的秘密掃描與核准
pub fn is_gitlab(cfg: &crate::config::Config, host: &str) -> bool {
    crate::config::gitlab_host(&cfg.gitlab.url).is_some_and(|h| h.split(':').next() == Some(host))
}

/// 存檔後把新的 key 載入已在執行的簽章容器。`before`：變更前的 [`stamp`]
pub fn added(ctx: &Context, env: &str, before: &str) -> Result<()> {
    load(ctx, env)?;
    super::services::signer_changed(ctx, env, before)
}

/// 存檔後載入剩下的 key；沒有時不留簽章容器。`revoked`：[`revoke`] 的結果
pub fn removed(ctx: &Context, env: &str, before: &str, revoked: Result<()>) -> Result<()> {
    let rest = if ssh::enabled(&ctx.cfg, env) {
        load(ctx, env).and_then(|()| match &revoked {
            Ok(()) => super::services::signer_changed(ctx, env, before),
            Err(_) => Ok(()),
        })
    } else {
        remove_unused(ctx)
    };
    revoked.and(rest)
}

/// 寫入私鑰，再存含它的設定。設定沒有存成功時 (`ctx.cfg` 不變) 不留下私鑰；存檔後才失敗的由 `uran ssh remove` 移除
fn store(
    ctx: &mut Context,
    cfg: crate::config::Config,
    name: &str,
    line: &str,
    event: serde_json::Value,
) -> Result<()> {
    secrets::set(&ctx.home, &secret(name), line)?;
    let saved = policy::save_and_apply(ctx, cfg, Service::Egress, event);
    if saved.is_err() && !ctx.cfg.ssh.contains_key(name) {
        secrets::unset(&ctx.home, &secret(name))?;
    }
    saved
}

pub fn secret(name: &str) -> String {
    format!("{}{name}", ssh::SECRET_PREFIX)
}

/// 簽章容器在執行中：沒有時 key 要等 `uran start` 才能使用
pub fn running(ctx: &Context, env: &str) -> Result<bool> {
    let out = process::output_within(
        ctx.engine()?.cli().args([
            "ps",
            "--filter",
            &format!("name=^{}$", ssh::container(env)),
            "--format",
            "{{.Names}}",
        ]),
        EXEC_TIMEOUT,
    )
    .ok_or_else(|| Error::new("the container engine did not answer"))?;
    Ok(out.lines().any(|l| l.trim() == ssh::container(env)))
}

/// 清空簽章容器的記憶體 (沒有引擎或沒在執行時不動作)：重啟，不用 `ssh-add -D` (agent 可以先鎖住 ssh-agent 讓它失敗)
pub fn revoke(ctx: &Context, env: &str) -> Result<()> {
    if ctx.engine().is_err() || !running(ctx, env)? {
        return Ok(());
    }
    restart(ctx, env)
}

fn restart(ctx: &Context, env: &str) -> Result<()> {
    process::run_timeout(
        ctx.engine()?.cli().args(["restart", "-t", "1", &ssh::container(env)]),
        Duration::from_secs(30),
    )
}

/// 移除簽章容器 (Environment 刪除、改名，或不再有 key)
pub fn remove_container(ctx: &Context, env: &str) -> Result<()> {
    process::run_timeout(
        ctx.engine()?.cli().args(["rm", "-f", &ssh::container(env)]),
        Duration::from_secs(30),
    )
}

/// `ssh-add` 的參數：只從 stdin 讀 key，限定目的地；`known_hosts` 是 uran 產生的，只含這把 key 的主機
fn add_args(container: &str, name: &str, k: &ssh::Key) -> Result<Vec<String>> {
    let hosts = format!("/etc/uran/ssh/key-{name}");
    let mut a: Vec<String> = ["exec", "-i", container, "ssh-add", "-q", "-H", &hosts]
        .map(String::from)
        .into();
    for d in k.parsed()? {
        a.push("-h".into());
        a.push(format!("{}@{}", d.user, d.host));
    }
    a.push("-".into());
    Ok(a)
}

/// `ssh-add -l` 的 fingerprint；沒有 key、鎖住或連不上時為空
fn loaded(ctx: &Context, env: &str) -> Vec<String> {
    let Ok(engine) = ctx.engine() else { return Vec::new() };
    process::output_within(
        engine.cli().args(["exec", &ssh::container(env), "ssh-add", "-l"]),
        EXEC_TIMEOUT,
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| l.split(' ').nth(1).map(String::from))
    .collect()
}

/// 讓簽章容器剛好有 Environment 的 key。多出的 (收回時失敗的、agent 自己加入的) 或加不進去 (agent 鎖住了 ssh-agent)
/// 時重啟容器再載入。讀不到的 key 略過，其他的照常載入，最後才回報
pub fn load(ctx: &Context, env: &str) -> Result<()> {
    if !running(ctx, env)? {
        return Ok(());
    }
    let (mut keys, mut bad) = (Vec::new(), Vec::new());
    for (name, k) in ssh::keys_of(&ctx.cfg, env) {
        let read = secrets::get(&ctx.home, &secret(name)).and_then(|line| {
            let line = line.ok_or_else(|| Error::new("missing"))?;
            Ok((ssh::fingerprint(&line)?, line))
        });
        match read {
            Ok((fingerprint, line)) => keys.push((name, k, fingerprint, line)),
            Err(e) => bad.push(format!("{name} ({})", e.0)),
        }
    }
    let missing = |have: &[String]| keys.iter().any(|(_, _, f, _)| !have.contains(f));
    let extra = |have: &[String]| have.iter().any(|h| !keys.iter().any(|(_, _, f, _)| f == h));
    let add = |have: &[String]| -> Result<()> {
        for (name, k, f, line) in &keys {
            if !have.contains(f) {
                process::capture(
                    ctx.engine()?.cli().args(add_args(&ssh::container(env), name, k)?),
                    Some(ssh::private_key_file(line).as_bytes()),
                    EXEC_TIMEOUT,
                    process::MAX_OUTPUT,
                );
            }
        }
        Ok(())
    };
    let mut have = loaded(ctx, env);
    if !extra(&have) && missing(&have) {
        add(&have)?;
        have = loaded(ctx, env);
    }
    if extra(&have) || missing(&have) {
        restart(ctx, env)?;
        // 等 socket 建立
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(300));
            add(&[])?;
            have = loaded(ctx, env);
            if !missing(&have) {
                break;
            }
        }
        if missing(&have) {
            return Err(Error::new(format!(
                "the signing container of {env} did not accept the SSH keys"
            )));
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(Error::new(format!(
            "cannot read SSH keys: {}; remove and add them again",
            bad.join(", ")
        )))
    }
}

/// daemon 對簽章容器的記錄
#[derive(Default)]
pub struct Reconciled {
    /// 載入失敗、已記過 log 的 Environment
    failed: std::collections::BTreeSet<String>,
    /// 上次沒有任何 key，且已確認沒有留下簽章容器：之後不必再查
    clean: bool,
}

/// daemon 每 30 秒：讓執行中的簽章容器剛好有設定的 key，沒有 key 的 Environment 不留簽章容器。
/// 要動手時才取全域鎖 (`uran ssh remove` 收回 key 的途中不可用舊設定載入回去)，平常不擋住使用者的 `uran start`；
/// 有人持有時這輪略過
pub fn reconcile(ctx: &Context, last: &mut Reconciled) {
    let fresh = || {
        crate::config::Config::load_readonly(&ctx.home)
            .ok()
            .map(|cfg| super::web::fresh(ctx, cfg))
    };
    let Some(now) = fresh() else { return };
    if now.cfg.ssh.is_empty() && last.clean {
        return;
    }
    last.clean = false;
    let enabled = |ctx: &Context| -> Vec<String> {
        crate::agents::environment_names(&ctx.cfg.environments)
            .into_iter()
            .filter(|env| ssh::enabled(&ctx.cfg, env))
            .collect()
    };
    let unsettled = enabled(&now).iter().any(|env| match settled(&now, env) {
        Ok(true) => {
            last.failed.remove(env);
            false
        }
        _ => true,
    });
    let leftover = unused(&now);
    if !unsettled && leftover.as_ref().is_some_and(Vec::is_empty) {
        last.clean = now.cfg.ssh.is_empty();
        return;
    }
    let Ok(_lock) =
        crate::lock::Lock::acquire_at(&ctx.path(crate::lock::START_FILE), "another uran is starting services")
    else {
        return;
    };
    // 取得鎖之前設定可能已改變
    let Some(now) = fresh() else { return };
    for env in enabled(&now) {
        match load(&now, &env) {
            Ok(()) => {
                last.failed.remove(&env);
            }
            // 同一個 Environment 只記一次，恢復後再失敗才再記
            Err(e) if last.failed.insert(env.clone()) => {
                super::daemon::log_line(&format!("ssh {env}: {}", crate::sanitize::terminal_safe(&e.0)));
            }
            Err(_) => {}
        }
    }
    let _ = remove_unused(&now);
}

/// 簽章容器沒在執行，或剛好有設定的 key
fn settled(ctx: &Context, env: &str) -> Result<bool> {
    let mut want = Vec::new();
    for (name, _) in ssh::keys_of(&ctx.cfg, env) {
        match secrets::get(&ctx.home, &secret(name))? {
            Some(line) => want.push(ssh::fingerprint(&line)?),
            None => return Ok(false),
        }
    }
    let mut have = loaded(ctx, env);
    want.sort();
    have.sort();
    Ok(want == have || !running(ctx, env)?)
}

/// 簽章容器應有的 key：名稱、fingerprint (公開)、目的地與 host key 的雜湊。`uran start` 依它判斷要不要重建簽章容器
pub fn stamp(ctx: &Context, env: &str) -> String {
    let mut text = String::new();
    for (name, k) in ssh::keys_of(&ctx.cfg, env) {
        let key = match secrets::get(&ctx.home, &secret(name)) {
            Ok(Some(line)) => ssh::fingerprint(&line).unwrap_or_default(),
            _ => String::new(),
        };
        text.push_str(&format!(
            "{name} {key} {} {}\n",
            k.destinations.join(" "),
            k.host_keys.join(" ")
        ));
    }
    crate::assets::sha256_hex(text.as_bytes())
}

/// 不再有 key 的 Environment 留下的簽章容器；引擎沒有回應時為 None
fn unused(ctx: &Context) -> Option<Vec<String>> {
    let out = process::output_within(
        ctx.engine()
            .ok()?
            .cli()
            .args(["ps", "-a", "--filter", "name=^uran-ssh-", "--format", "{{.Names}}"]),
        EXEC_TIMEOUT,
    )?;
    Some(
        out.lines()
            .filter_map(|name| name.trim().strip_prefix("uran-ssh-"))
            .filter(|env| crate::agents::valid_name(env) && !ssh::enabled(&ctx.cfg, env))
            .map(String::from)
            .collect(),
    )
}

/// 移除 [`unused`] 的容器 (`uran start`、`uran ssh remove` 與 daemon)
pub fn remove_unused(ctx: &Context) -> Result<()> {
    unused(ctx)
        .unwrap_or_default()
        .iter()
        .try_for_each(|env| remove_container(ctx, env))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_always_added_with_their_destinations() {
        let mut k = ssh::tests::key("default", "deploy@x.example:2222");
        k.destinations.push("root@x.example:22".into());
        let a = add_args("uran-ssh-default", "prod", &k).unwrap();
        assert_eq!(
            a,
            [
                "exec",
                "-i",
                "uran-ssh-default",
                "ssh-add",
                "-q",
                "-H",
                "/etc/uran/ssh/key-prod",
                "-h",
                "deploy@x.example",
                "-h",
                "root@x.example",
                "-"
            ]
        );
        // 不合法的目的地：不載入 (不會變成沒有限定的 key)
        k.destinations = vec!["*@x.example:22".into()];
        assert!(add_args("c", "prod", &k).is_err());
    }

    fn change(name: &str, new_name: &str, key: &ssh::Key, line: Option<u8>) -> Change {
        Change {
            name: name.into(),
            new_name: new_name.into(),
            key: key.clone(),
            line: line.map(ssh::tests::private_key),
        }
    }

    fn quiet(_: &Context, _: serde_json::Value) -> Result<()> {
        Ok(())
    }

    /// 改登入對象：先清空簽章容器 (key 的 fingerprint 相同，不清空就分辨不出舊的限定)，再切斷連線、載入新的限定。
    /// 只改名時都不動；清不掉時不修改
    #[test]
    fn a_changed_login_revokes_the_old_one_first() {
        let script = "echo \"$*\" >> $DIR/log\ncase \"$*\" in\n\
            ps*) echo uran-ssh-default ;;\n\
            restart*) [ -e $DIR/stuck ] && exit 1; : > $DIR/loaded ;;\n\
            *'ssh-add -l') cat $DIR/loaded ;;\n\
            *'ssh-add -q'*) cat > /dev/null; echo \"256 $(cat $DIR/next) x (ED25519)\" >> $DIR/loaded ;;\nesac";
        let (t, mut ctx) = super::super::services::tests::fake_docker("echo egress", script);
        let fp = |seed: u8| ssh::fingerprint(&ssh::tests::private_key(seed)).unwrap();
        let file = |n: &str| t.path().join(n);
        let log = || std::fs::read_to_string(file("log")).unwrap_or_default();
        let old = ssh::tests::key("default", "deploy@x.example");
        ctx.cfg.ssh.insert("prod".into(), old.clone());
        ctx.cfg.save(&ctx.home).unwrap();
        secrets::set(&ctx.home, "ssh-prod", &ssh::tests::private_key(1)).unwrap();
        std::fs::write(file("loaded"), format!("256 {} x (ED25519)\n", fp(1))).unwrap();
        std::fs::write(file("next"), fp(1)).unwrap();

        // 只改名
        change("prod", "web", &old, None).apply(&mut ctx, true, quiet).unwrap();
        assert!(!log().contains("restart") && !log().contains(" up "), "{}", log());

        // 換帳號：egress 的設定不變，也要重建
        let moved = ssh::tests::key("default", "root@x.example");
        change("web", "web", &moved, None).apply(&mut ctx, true, quiet).unwrap();
        let l = log();
        let at = |s: &str| l.find(s).unwrap_or_else(|| panic!("{s}: {l}"));
        assert!(at("restart -t 1 uran-ssh-default") < at("--force-recreate egress"));
        assert!(at("--force-recreate egress") < at("-h root@x.example"));
        assert!(!l.contains("deploy@x.example"));

        // 換 key
        std::fs::write(file("next"), fp(2)).unwrap();
        change("web", "web", &moved, Some(2))
            .apply(&mut ctx, true, quiet)
            .unwrap();
        let loaded = std::fs::read_to_string(file("loaded")).unwrap();
        assert!(loaded.contains(&fp(2)) && !loaded.contains(&fp(1)), "{loaded}");

        // 收不回來：設定與私鑰都不變
        std::fs::write(file("stuck"), "").unwrap();
        let e = change("web", "next", &old, Some(3))
            .apply(&mut ctx, true, quiet)
            .err()
            .unwrap();
        assert!(e.0.contains("nothing changed"), "{}", e.0);
        let saved = crate::config::Config::load(&ctx.home).unwrap();
        assert!(saved.ssh["web"] == moved && ctx.cfg.ssh["web"] == moved && !saved.ssh.contains_key("next"));
        assert_eq!(
            secrets::get(&ctx.home, "ssh-web").unwrap().unwrap(),
            ssh::tests::private_key(2)
        );
        assert!(!secrets::is_set(&ctx.home, "ssh-next").unwrap());
    }

    /// 暫停：先收回 key 再切斷連線，其他的 key 載回去，簽章容器留著；恢復時直接載入。私鑰與設定都留著
    #[test]
    fn paused_keys_are_unloaded_and_not_allowed() {
        // macOS 沒有 sha256sum
        let script = "echo \"$*\" >> $DIR/log\nsum=sha256sum; command -v $sum > /dev/null || sum='shasum -a 256'\ncase \"$*\" in\n\
            ps*) echo uran-ssh-default ;;\n\
            *sha256sum*) shift 3; for p; do h=$(echo $p | sed 's#/etc/squid/env/#egress/#;s#/etc/squid/##'); \
              echo \"$($sum < $DIR/u/build/config/$h | cut -d' ' -f1)  $p\"; done ;;\n\
            restart*) : > $DIR/loaded ;;\n\
            *'ssh-add -l') cat $DIR/loaded ;;\n\
            *'ssh-add -q'*) cat > /dev/null; echo \"256 $(cat $DIR/next) x (ED25519)\" >> $DIR/loaded ;;\nesac";
        let (t, mut ctx) = super::super::services::tests::fake_docker("echo egress", script);
        let fp = |seed: u8| ssh::fingerprint(&ssh::tests::private_key(seed)).unwrap();
        let file = |n: &str| t.path().join(n);
        for (name, to, seed) in [("prod", "deploy@x.example", 1), ("stage", "deploy@y.example", 2)] {
            ctx.cfg.ssh.insert(name.into(), ssh::tests::key("default", to));
            secrets::set(&ctx.home, &secret(name), &ssh::tests::private_key(seed)).unwrap();
        }
        ctx.cfg.save(&ctx.home).unwrap();
        let text = |a: u8, b: u8| format!("256 {} x (ED25519)\n256 {} x (ED25519)\n", fp(a), fp(b));
        std::fs::write(file("loaded"), text(1, 2)).unwrap();
        std::fs::write(file("next"), fp(2)).unwrap();
        let before = ctx.cfg.clone();
        let run_cmd = |ctx: &mut Context, names: &[&str], pause: bool, yes: bool| {
            let names = names.iter().map(|n| n.to_string()).collect();
            run(
                ctx,
                if pause {
                    SshCmd::Pause { names }
                } else {
                    SshCmd::Resume { names, yes }
                },
            )
        };
        for bad in [
            &["prod", "nope"][..],
            &["prod", "Prod"],
            &["prod", "prod"],
            &["prod", "../github"],
        ] {
            assert!(run_cmd(&mut ctx, bad, true, true).is_err(), "{bad:?}");
        }
        assert!(run_cmd(&mut ctx, &["prod"], false, true).is_err(), "not paused");
        assert_eq!(crate::config::Config::load(&ctx.home).unwrap(), before);

        std::fs::write(file("log"), "").unwrap();
        run_cmd(&mut ctx, &["prod"], true, true).unwrap();
        let l = std::fs::read_to_string(file("log")).unwrap();
        let at = |s: &str| l.find(s).unwrap_or_else(|| panic!("{s}: {l}"));
        assert!(
            at("restart -t 1 uran-ssh-default") < at("--force-recreate egress"),
            "{l}"
        );
        assert!(at("--force-recreate egress") < at("-h deploy@y.example"), "{l}");
        assert!(!l.contains("-h deploy@x.example"), "{l}");
        assert_eq!(loaded(&ctx, "default"), [fp(2)]);
        let saved = crate::config::Config::load(&ctx.home).unwrap();
        assert!(saved.ssh["prod"].paused && !saved.ssh["stage"].paused);
        assert_eq!(ssh::grants(&saved, "default"), ["y.example:22"]);
        assert!(!ssh::render_known_hosts(&saved, "default").contains("x.example"));
        assert!(!crate::assets::render_egress_ports(&saved).contains("x.example"));
        assert!(policy::ssh_grants(&saved, "x.example:22").is_empty());
        assert!(secrets::is_set(&ctx.home, "ssh-prod").unwrap());
        // 核對時不載回來
        reconcile(&ctx, &mut Reconciled::default());
        assert_eq!(loaded(&ctx, "default"), [fp(2)]);
        // 改名、改登入對象不會恢復
        let mut moved = saved.ssh["prod"].clone();
        moved.destinations = vec!["root@x.example:22".into()];
        change("prod", "web", &moved, None)
            .apply(&mut ctx, true, quiet)
            .unwrap();
        assert!(ctx.cfg.ssh["web"].paused);
        assert_eq!(loaded(&ctx, "default"), [fp(2)]);

        // 全部暫停：簽章容器留著，恢復時不必 `uran start`
        run_cmd(&mut ctx, &["stage"], true, true).unwrap();
        assert!(ssh::enabled(&ctx.cfg, "default") && loaded(&ctx, "default").is_empty());
        assert!(
            !std::fs::read_to_string(file("log"))
                .unwrap()
                .contains("rm -f uran-ssh-default")
        );
        let e = run_cmd(&mut ctx, &["web"], false, false).unwrap_err();
        assert!(e.0.contains("--yes"), "{}", e.0);
        assert!(ctx.cfg.ssh["web"].paused);
        std::fs::write(file("next"), fp(1)).unwrap();
        run_cmd(&mut ctx, &["web"], false, true).unwrap();
        assert_eq!(loaded(&ctx, "default"), [fp(1)]);
        assert_eq!(ssh::grants(&ctx.cfg, "default"), ["x.example:22"]);
    }

    /// 存不了時私鑰換回原本的，不留下新名稱的
    #[test]
    fn an_edit_that_cannot_be_saved_keeps_the_old_key() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut ctx = Context::for_test(home, Default::default());
        let old = ssh::tests::key("default", "deploy@x.example");
        ctx.cfg.ssh.insert("prod".into(), old.clone());
        ctx.cfg
            .ssh
            .insert("other".into(), ssh::tests::key("default", "a@y.example"));
        secrets::set(&ctx.home, "ssh-prod", &ssh::tests::private_key(1)).unwrap();
        secrets::set(&ctx.home, "ssh-other", &ssh::tests::private_key(5)).unwrap();
        let settings = ctx.path(crate::home::SETTINGS);
        let _ = std::fs::remove_file(&settings);
        std::fs::create_dir_all(settings.join("x")).unwrap();
        for to in ["prod", "web"] {
            assert!(change("prod", to, &old, Some(2)).apply(&mut ctx, false, quiet).is_err());
            assert_eq!(
                secrets::get(&ctx.home, "ssh-prod").unwrap().unwrap(),
                ssh::tests::private_key(1)
            );
            assert!(!secrets::is_set(&ctx.home, "ssh-web").unwrap() && ctx.cfg.ssh["prod"] == old);
        }
        // 不覆寫別的 key、不重複使用同一把、名稱不能離開 secrets/
        for (to, line, why) in [
            ("other", None, "already exists"),
            ("prod", Some(5), "already uses this key"),
            ("../github", None, "names are"),
        ] {
            let e = change("prod", to, &old, line)
                .apply(&mut ctx, false, quiet)
                .err()
                .unwrap();
            assert!(e.0.contains(why), "{}", e.0);
        }
        assert_eq!(
            secrets::get(&ctx.home, "ssh-other").unwrap().unwrap(),
            ssh::tests::private_key(5)
        );
    }

    /// 固定的 host key 只沿用在相同的 `主機:port`
    #[test]
    fn a_new_host_or_port_needs_its_own_host_key() {
        let old = ssh::tests::key("default", "deploy@x.example");
        let kept = |d: &str| kept_host_keys(&old, &[ssh::Destination::parse(d).unwrap()]);
        assert_eq!(kept("root@x.example").unwrap(), old.host_keys);
        for d in ["deploy@x.example:2222", "deploy@y.example"] {
            assert!(kept(d).unwrap_err().0.contains("--known-hosts"), "{d}");
        }
        // 同一台主機減少一個 port：它的 host key 不能留給剩下的
        let mut two = old.clone();
        two.destinations.push("deploy@x.example:2222".into());
        let one = [ssh::Destination::parse("deploy@x.example").unwrap()];
        assert!(kept_host_keys(&two, &one).unwrap_err().0.contains("--known-hosts"));
        assert_eq!(kept_host_keys(&two, &two.parsed().unwrap()).unwrap(), two.host_keys);
    }

    #[test]
    fn set_needs_yes_unless_only_the_name_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut ctx = Context::for_test(home, Default::default());
        ctx.cfg
            .ssh
            .insert("prod".into(), ssh::tests::key("default", "deploy@x.example"));
        ctx.cfg.save(&ctx.home).unwrap();
        secrets::set(&ctx.home, "ssh-prod", &ssh::tests::private_key(1)).unwrap();
        let key = tmp.path().join("key");
        std::fs::write(&key, ssh::tests::key_file()).unwrap();
        let set = |to: &[&str], key: Option<&std::path::Path>| SshCmd::Set {
            name: "prod".into(),
            rename: None,
            to: to.iter().map(|s| s.to_string()).collect(),
            key: key.map(Into::into),
            known_hosts: None,
            yes: false,
        };
        for (cmd, why) in [
            (set(&[], None), "nothing to change"),
            (set(&["root@x.example"], None), "--yes"),
            (set(&[], Some(&key)), "--yes"),
            (set(&["deploy@y.example"], None), "--known-hosts"),
        ] {
            let e = run(&mut ctx, cmd).unwrap_err();
            assert!(e.0.contains(why), "{}", e.0);
        }
        let saved = crate::config::Config::load(&ctx.home).unwrap();
        assert_eq!(saved.ssh["prod"].destinations, ["deploy@x.example:22"]);
        assert_eq!(
            secrets::get(&ctx.home, "ssh-prod").unwrap().unwrap(),
            ssh::tests::private_key(1)
        );
    }

    /// 設定存不了時不留下私鑰；`add` 被中止而留下的，`uran ssh remove` 拿得掉
    #[test]
    fn unfinished_keys_do_not_stay_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        let mut ctx = Context::for_test(home, Default::default());
        let file = secrets::path(&ctx.home, "ssh-prod").unwrap();
        let mut cfg = ctx.cfg.clone();
        cfg.ssh
            .insert("prod".into(), ssh::tests::key("default", "deploy@x.example"));
        // settings.toml 換成目錄：寫不進去
        let settings = ctx.path(crate::home::SETTINGS);
        let _ = std::fs::remove_file(&settings);
        std::fs::create_dir_all(settings.join("x")).unwrap();
        assert!(store(&mut ctx, cfg, "prod", &ssh::tests::private_key(1), json!({})).is_err());
        assert!(!file.exists() && ctx.cfg.ssh.is_empty());
        std::fs::remove_dir_all(&settings).unwrap();

        // 被中止：只有秘密，設定沒有
        ctx.cfg.save(&ctx.home).unwrap();
        secrets::set(&ctx.home, "ssh-prod", &ssh::tests::private_key(1)).unwrap();
        let remove = |ctx: &mut Context, name: &str| run(ctx, SshCmd::Remove { name: name.into() });
        // 不能藉此刪掉其他秘密
        secrets::set(&ctx.home, "claude-oauth-token", "sk-xxxxxxxxxxxx").unwrap();
        for other in ["../claude-oauth-token", "claude-oauth-token", "PROD", "", "dev"] {
            assert!(remove(&mut ctx, other).is_err(), "{other}");
        }
        assert!(file.exists() && secrets::is_set(&ctx.home, "claude-oauth-token").unwrap());
        remove(&mut ctx, "prod").unwrap();
        assert!(!file.exists());
        assert!(remove(&mut ctx, "prod").is_err());
    }
}
