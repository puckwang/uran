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
                    "{name}\t{}\t{}\t{state}\t{public}",
                    k.environment,
                    k.destinations.join(" ")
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
            // 同一把 key 在同一個 ssh-agent 只能有一組限定：後載入的會蓋掉前一組
            for (other, k) in &ctx.cfg.ssh {
                if k.environment == env
                    && secrets::get(&ctx.home, &secret(other))?
                        .is_some_and(|l| ssh::fingerprint(&l).is_ok_and(|f| f == fingerprint))
                {
                    return Err(Error::new(format!(
                        "{other} already uses this key in {env}; remove it and add one entry with every --to"
                    )));
                }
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
            if dests.iter().any(|d| is_gitlab(&ctx.cfg, &d.host)) {
                println!("warning: this is your GitLab host: pushes over SSH skip uran's secret scan and approvals");
            }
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

/// 簽章容器應有的 key：名稱、fingerprint (公開) 與目的地的雜湊。`uran start` 依它判斷要不要重建簽章容器
pub fn stamp(ctx: &Context, env: &str) -> String {
    let mut text = String::new();
    for (name, k) in ssh::keys_of(&ctx.cfg, env) {
        let key = match secrets::get(&ctx.home, &secret(name)) {
            Ok(Some(line)) => ssh::fingerprint(&line).unwrap_or_default(),
            _ => String::new(),
        };
        text.push_str(&format!("{name} {key} {}\n", k.destinations.join(" ")));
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
