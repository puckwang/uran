//! WebUI 的 SSH 登入 (`ssh.*`)：抓取主機的 host key、產生並加入 key、修改、移除。規則同 `uran ssh` (`docs/cli/ssh.md`)。
//! 私鑰由 core 產生；修改時也可以由使用者貼上 (經過 titania)。沒有讀出私鑰的 op。

use std::net::{IpAddr, ToSocketAddrs};
use std::process::Command;
use std::time::Duration;

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::ssh::{
    SshAdd, SshAdded, SshEdit, SshEdited, SshNewKey, SshPause, SshPaused, SshRemove, SshScan, SshScanned,
};

use super::Context;
use super::ssh as cli;
use super::web::{Masker, OpResult, apply_settings, audit_first, fresh, internal, load_cfg, to_value, write_lock};
use crate::cli::Service;
use crate::{process, secrets, ssh};

/// `ssh-keyscan` 每次連線的上限 (秒) 與整個程序的上限
const SCAN_SECONDS: &str = "5";
const SCAN_TIMEOUT: Duration = Duration::from_secs(15);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SCAN_OUTPUT: usize = 64 * 1024;
/// 連不上、解析不到、位址不允許都是這一句：不讓呼叫端分辨 port 的狀態
const UNREACHABLE: &str = "no SSH host key from this host; check the host and port, or use `uran ssh add`";

/// `ssh.scan`：連線前先寫稽核
pub(super) fn scan(ctx: &Context, actor: &Username, a: &SshScan) -> OpResult {
    let host = a.host.as_str();
    audit_first(ctx, "web", Some(actor), json!({"op": "ssh.scan", "value": host}))?;
    let cfg = load_cfg(ctx)?;
    let host_key = scan_with("ssh-keyscan", host, resolve)?;
    let name = uran_web_proto::split_port(host).0;
    to_value(SshScanned {
        fingerprint: ssh::host_key_fingerprint(&host_key).map_err(internal)?,
        host_key,
        gitlab: cli::is_gitlab(&cfg, name),
    })
}

/// 有時間上限的名稱解析 (逾時的執行緒自己結束)
fn resolve(host: &str) -> Vec<IpAddr> {
    let (tx, rx) = std::sync::mpsc::channel();
    let host = host.to_string();
    std::thread::spawn(move || {
        let found = host.to_socket_addrs().map(|l| l.map(|a| a.ip()).collect());
        let _ = tx.send(found.unwrap_or_default());
    });
    rx.recv_timeout(RESOLVE_TIMEOUT).unwrap_or_default()
}

/// 只解析一次，並以檢查過的位址連線：名稱之後改指向本機也不會連過去
fn scan_with(program: &str, host: &str, resolve: impl Fn(&str) -> Vec<IpAddr>) -> std::result::Result<String, String> {
    let (_, Some(port)) = uran_web_proto::split_port(host) else {
        return Err(UNREACHABLE.into());
    };
    let Some(ip) = ssh::scan_address(&resolve(host)) else {
        return Err(UNREACHABLE.into());
    };
    let mut cmd = Command::new(program);
    cmd.args(["-T", SCAN_SECONDS, "-t", "ed25519,ecdsa,rsa", "-p", &port.to_string()])
        .arg(ip.to_string());
    process::capture(&mut cmd, None, SCAN_TIMEOUT, MAX_SCAN_OUTPUT)
        .and_then(|out| ssh::scanned_host_key(&String::from_utf8_lossy(&out)))
        .ok_or_else(|| {
            if installed(program) {
                UNREACHABLE.into()
            } else {
                "ssh-keyscan is not installed on this computer; use `uran ssh add`".into()
            }
        })
}

fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// `ssh.add`：放寬。私鑰先寫成秘密再存設定 (同 CLI)；設定沒有存成時不留下私鑰
pub(super) fn add(ctx: &Context, mask: &Masker, actor: &Username, a: &SshAdd) -> OpResult {
    let (name, env) = (a.name.as_str(), a.environment.as_str());
    let dest = ssh::Destination::parse(&format!("{}@{}", a.user, a.host.as_str())).map_err(safe)?;
    let (_g, _lock, cfg) = write_lock(ctx)?;
    if cfg.ssh.contains_key(name) {
        return Err(format!("{name} already exists; remove it first or choose another name"));
    }
    if crate::agents::environment(&cfg.environments, env).is_none() {
        return Err(format!("no environment {env}"));
    }
    let key = ssh::Key {
        environment: env.into(),
        destinations: vec![dest.to_string()],
        host_keys: vec![format!("{} {}", dest.host, a.host_key)],
        paused: false,
    };
    // 存檔前的檢查 (上限、host key 的內容) 先做：不通過時不產生私鑰
    let mut check = cfg.clone();
    check.ssh.insert(name.into(), key.clone());
    check.check_savable().map_err(safe)?;
    let pinned = ssh::host_key_fingerprint(&a.host_key).map_err(safe)?;
    let before = cli::stamp(&fresh(ctx, cfg.clone()), env);
    let line = ssh::generate(name).map_err(internal)?;
    mask.add(&line);
    super::chat::add_secret(&line);
    let secret = cli::secret(name);
    secrets::set(&ctx.home, &secret, &line).map_err(internal)?;
    let saved = apply_settings(
        ctx,
        cfg,
        actor,
        Service::Egress,
        json!({"key": format!("ssh.{name}"), "op": "add", "environment": env, "value": key.destinations,
               "host_key": pinned, "loosening": true}),
        |cfg| {
            cfg.ssh.insert(name.into(), key.clone());
            Ok(())
        },
    );
    if let Err(e) = saved {
        // 讀不到設定時保留私鑰：可能已被引用，沒有用到的由 `uran ssh remove` 刪除
        if load_cfg(ctx).is_ok_and(|c| !c.ssh.contains_key(name)) {
            secrets::unset(&ctx.home, &secret).map_err(internal)?;
        }
        return Err(e);
    }
    let now = fresh(ctx, load_cfg(ctx)?);
    // 之前的 key 加入後還沒 `uran start` 時也沒有簽章容器；查不到時照樣提示
    let running = now.engine.get().is_some() && cli::running(&now, env).unwrap_or(false);
    if running && let Err(e) = cli::added(&now, env, &before) {
        // daemon 30 秒內再試
        dlog!("ssh {env}: {}", crate::sanitize::terminal_safe(&e.0));
    }
    to_value(SshAdded {
        key: ssh::view(&ctx.home, name, &key),
        start: !running,
    })
}

/// `ssh.edit`：改名、改登入對象、換 key (同 `uran ssh set`)。改登入對象與換 key 是放寬
pub(super) fn edit(ctx: &Context, mask: &Masker, actor: &Username, a: &SshEdit) -> OpResult {
    let name = a.name.as_str();
    // 先遮蔽再處理：之後的錯誤與紀錄都不會帶出貼上的值
    let line = match &a.new_key {
        None => None,
        Some(SshNewKey::Generate) => Some(ssh::generate(a.new_name.as_str()).map_err(internal)?),
        Some(SshNewKey::Paste(key)) => Some(ssh::parse_private_key(key.expose()).map_err(safe)?),
    };
    if let Some(line) = &line {
        mask.add(line);
        super::chat::add_secret(line);
    }
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let Some(old) = cfg.ssh.get(name).cloned() else {
        return Err(format!("no SSH key {name}"));
    };
    let mut key = old.clone();
    if let Some(login) = &a.login {
        if old.destinations.len() != 1 {
            return Err(format!("{name} has several destinations; use `uran ssh set`"));
        }
        let dest = ssh::Destination::parse(&format!("{}@{}", login.user, login.host.as_str())).map_err(safe)?;
        key.host_keys = match &login.host_key {
            Some(k) => vec![format!("{} {k}", dest.host)],
            None => cli::kept_host_keys(&old, std::slice::from_ref(&dest))
                .map_err(|_| "the host changed; check its fingerprint first".to_string())?,
        };
        key.destinations = vec![dest.to_string()];
    }
    let env = old.environment.clone();
    let change = cli::Change {
        name: name.into(),
        new_name: a.new_name.as_str().into(),
        key,
        line,
    };
    let mut now = fresh(ctx, cfg);
    let engine = now.engine.get().is_some();
    let problems = change
        .apply(&mut now, engine, |ctx, event| {
            audit_first(ctx, "settings_changed", Some(actor), event).map_err(crate::error::Error::new)
        })
        .map_err(safe)?;
    for (what, e) in &problems {
        dlog!("ssh {env} {what:?}: {}", crate::sanitize::terminal_safe(&e.0));
    }
    let running = engine && cli::running(&now, &env).unwrap_or(false);
    to_value(SshEdited {
        key: ssh::view(&ctx.home, &change.new_name, &change.key),
        start: !running,
        problems: problems.into_iter().map(|(what, _)| what).collect(),
    })
}

/// `ssh.remove`：先收回 key 再切斷連線 (同 CLI)；設定存檔後才刪除私鑰
pub(super) fn remove(ctx: &Context, actor: &Username, a: &SshRemove) -> OpResult {
    let name = a.name.as_str();
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let Some(env) = cfg.ssh.get(name).map(|k| k.environment.clone()) else {
        return Err(format!("no SSH key {name}"));
    };
    let old = fresh(ctx, cfg.clone());
    let engine = old.engine.get().is_some();
    let before = cli::stamp(&old, &env);
    let revoked = if engine { cli::revoke(&old, &env) } else { Ok(()) };
    let saved = apply_settings(
        ctx,
        cfg,
        actor,
        Service::Egress,
        json!({"key": format!("ssh.{name}"), "op": "remove", "environment": env}),
        |cfg| {
            cfg.ssh.remove(name);
            Ok(())
        },
    );
    let now = fresh(ctx, load_cfg(ctx)?);
    // 刪不掉私鑰時仍要載回其他的 key、切斷連線，最後才回報
    let unset = if now.cfg.ssh.contains_key(name) {
        Ok(())
    } else {
        secrets::unset(&ctx.home, &cli::secret(name))
    };
    let settled = if engine {
        cli::removed(&now, &env, &before, revoked)
    } else {
        Ok(())
    };
    saved?;
    if let Err(e) = settled {
        dlog!("ssh {env}: {}", crate::sanitize::terminal_safe(&e.0));
        return Err("removed, but the key may stay usable for up to 30 seconds".into());
    }
    if let Err(e) = unset {
        dlog!("ssh {name}: {}", crate::sanitize::terminal_safe(&e.0));
        return Err(format!(
            "removed, but the private key file is still there; run `uran ssh remove {name}`"
        ));
    }
    Ok(json!({}))
}

/// `ssh.pause`：一次收回 (或載入) 整批的 key，只重建一次 egress；私鑰留著
pub(super) fn pause(ctx: &Context, actor: &Username, a: &SshPause) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let envs = cli::set_paused(&mut cfg.clone(), &a.names, a.paused)?;
    let old = fresh(ctx, cfg.clone());
    let engine = old.engine.get().is_some();
    let going = cli::Pausing::begin(&old, envs.clone(), a.paused && engine);
    let saved = apply_settings(
        ctx,
        cfg,
        actor,
        Service::Egress,
        cli::pause_event(&a.names, a.paused),
        |cfg| cli::set_paused(cfg, &a.names, a.paused).map(|_| ()),
    );
    let now = fresh(ctx, load_cfg(ctx)?);
    let settled = if engine { going.finish(&now) } else { Ok(()) };
    saved?;
    if let Err(e) = settled {
        dlog!("ssh pause: {}", crate::sanitize::terminal_safe(&e.0));
        if a.paused {
            return Err("paused, but the key may stay usable for up to 30 seconds".into());
        }
    }
    let running = |env: &String| engine && cli::running(&now, env).unwrap_or(false);
    to_value(SshPaused {
        start: !a.paused && !envs.iter().all(running),
    })
}

fn safe(e: crate::error::Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::web::{Limiter, handle};
    use crate::config::Config;
    use crate::ssh::tests::HOST;
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt;

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let cfg = Config::default();
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call_with(ctx: &Context, limiter: &Limiter, op: &str, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(ctx, &Masker::new(&[]), limiter, line.as_bytes())).unwrap()
    }

    fn call(ctx: &Context, op: &str, args: Value) -> Value {
        call_with(ctx, &Limiter::default(), op, args)
    }

    fn err(v: &Value) -> String {
        assert_eq!(v["ok"], false, "{v}");
        v["error"].as_str().unwrap().to_string()
    }

    fn audits(ctx: &Context) -> String {
        std::fs::read_dir(ctx.home.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    fn args(name: &str) -> Value {
        json!({"name": name, "environment": "default", "user": "deploy", "host": "prod.example.com:22", "host_key": HOST})
    }

    #[test]
    fn a_key_is_generated_listed_and_removed_without_showing_the_private_key() {
        let (_t, c) = ctx();
        let r = call(&c, "ssh.add", args("prod"));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["start"], true);
        let line = secrets::get(&c.home, "ssh-prod").unwrap().unwrap();
        let shown = ssh::authorized_key("prod", &line).unwrap();
        assert!(shown.starts_with("restrict,pty ssh-ed25519 ") && shown.ends_with(" uran-prod"));
        assert_eq!(r["result"]["key"]["authorized_key"], shown);
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(cfg.ssh["prod"].destinations, ["deploy@prod.example.com:22"]);
        assert_eq!(cfg.ssh["prod"].host_keys, [format!("prod.example.com {HOST}")]);
        let second = call(&c, "ssh.add", args("second"));
        // 還沒有簽章容器：第二把也要提示 `uran start`
        assert_eq!(second["result"]["start"], true, "{second}");
        assert_ne!(
            second["result"]["key"]["fingerprint"],
            r["result"]["key"]["fingerprint"]
        );

        let list = call(&c, "environments.list", json!({}));
        assert_eq!(list["result"][0]["ssh"][0], r["result"]["key"], "{list}");
        // 私鑰不在任何回覆與稽核
        let seen = format!("{r}{second}{list}{}", audits(&c));
        assert!(!seen.contains(&line) && !seen.contains(&line[line.len() - 60..]));
        let log = audits(&c);
        assert!(log.contains(r#""key":"ssh.prod","loosening":true"#), "{log}");

        // 同名的不覆蓋
        assert!(err(&call(&c, "ssh.add", args("prod"))).contains("already exists"));
        assert_eq!(secrets::get(&c.home, "ssh-prod").unwrap().unwrap(), line);

        assert_eq!(call(&c, "ssh.remove", json!({"name": "prod"}))["ok"], true);
        assert!(!secrets::is_set(&c.home, "ssh-prod").unwrap());
        assert!(!Config::load(&c.home).unwrap().ssh.contains_key("prod"));
        assert!(secrets::is_set(&c.home, "ssh-second").unwrap());
        assert!(err(&call(&c, "ssh.remove", json!({"name": "prod"}))).contains("no SSH key"));
    }

    /// 批次暫停：一個稽核事件、一次存檔；有一把不能改就都不改。私鑰與列表都留著，編輯不會恢復
    #[test]
    fn keys_are_paused_in_one_batch() {
        let (_t, c) = ctx();
        for n in ["prod", "stage"] {
            assert_eq!(call(&c, "ssh.add", args(n))["ok"], true);
        }
        let pause = |names: Value, paused: bool| call(&c, "ssh.pause", json!({"names": names, "paused": paused}));
        let before = audits(&c);
        for (names, paused) in [
            (json!(["prod", "missing"]), true),
            (json!(["prod", "PROD"]), true),
            (json!(["prod", "../github"]), true),
            (json!(["prod", "prod"]), true),
            (json!([]), true),
            (json!(["prod"]), false),
        ] {
            assert_eq!(pause(names.clone(), paused)["ok"], false, "{names}");
        }
        assert_eq!(audits(&c), before);
        let r = pause(json!(["prod", "stage"]), true);
        assert_eq!(r["result"], json!({"start": false}), "{r}");
        let line = audits(&c).lines().last().unwrap().to_string();
        assert!(
            line.contains(r#""items":["prod","stage"]"#) && line.contains(r#""loosening":false"#),
            "{line}"
        );
        let cfg = Config::load(&c.home).unwrap();
        assert!(ssh::grants(&cfg, "default").is_empty() && ssh::enabled(&cfg, "default"));
        assert!(secrets::is_set(&c.home, "ssh-prod").unwrap());
        let list = call(&c, "environments.list", json!({}))["result"][0]["ssh"].clone();
        assert_eq!((&list[0]["paused"], &list[1]["paused"]), (&json!(true), &json!(true)));
        let edit = json!({"name": "prod", "new_name": "web", "new_key": null,
            "login": {"user": "root", "host": "prod.example.com:22", "host_key": null}});
        let r = call(&c, "ssh.edit", edit);
        assert_eq!(r["result"]["key"]["paused"], true, "{r}");
        let r = pause(json!(["web"]), false);
        assert_eq!(r["result"]["start"], true, "no signing container is running: {r}");
        assert!(audits(&c).lines().last().unwrap().contains(r#""loosening":true"#));
        let cfg = Config::load(&c.home).unwrap();
        assert_eq!(ssh::logins(&cfg, "default"), ["root@prod.example.com:22"]);
    }

    /// 繞過：titania 被攻破時直接送的參數。都不留下設定與私鑰
    #[test]
    fn bad_requests_leave_nothing_behind() {
        let (_t, c) = ctx();
        let blob = HOST.split(' ').nth(1).unwrap();
        for (k, v) in [
            ("environment", json!("missing")),
            ("environment", json!("../default")),
            ("name", json!("../github")),
            ("name", json!("Prod")),
            ("user", json!("*")),
            ("user", json!("deploy,root")),
            ("user", json!("-oProxyCommand=x")),
            ("host", json!("localhost:22")),
            ("host", json!("127.0.0.1:22")),
            ("host", json!("169.254.169.254:80")),
            ("host", json!("PROD.example.com:22")),
            ("host", json!("prod.example.com:22 evil.example:22")),
            ("host", json!(".example.com:22")),
            ("host_key", json!(format!("ssh-rsa {blob}"))),
            ("host_key", json!(format!("{HOST}\n* {HOST}"))),
            ("host_key", json!(format!("@cert-authority {HOST}"))),
            ("host_key", json!("ssh-ed25519 AAAAAAAAAAAAAAAAAAAA")),
            ("host_keys", json!([HOST])),
            ("private_key", json!("x")),
        ] {
            let mut a = args("prod");
            a[k] = v;
            err(&call(&c, "ssh.add", a.clone()));
            assert!(Config::load(&c.home).unwrap().ssh.is_empty(), "{a}");
            assert!(!secrets::is_set(&c.home, "ssh-prod").unwrap(), "{a}");
        }
        // 移除只認得設定中的 key：其他秘密刪不掉
        secrets::set(&c.home, "claude-oauth-token", "sk-xxxxxxxxxxxx").unwrap();
        for name in ["claude-oauth-token", "../claude-oauth-token", "ssh-prod", ""] {
            err(&call(&c, "ssh.remove", json!({"name": name})));
        }
        assert!(secrets::is_set(&c.home, "claude-oauth-token").unwrap());
    }

    fn edited(name: &str, new_name: &str, login: Value, new_key: Value) -> Value {
        json!({"name": name, "new_name": new_name, "login": login, "new_key": new_key})
    }

    #[test]
    fn edits_change_only_what_was_asked() {
        let (_t, c) = ctx();
        let added = call(&c, "ssh.add", args("prod"));
        let line = |n: &str| secrets::get(&c.home, &format!("ssh-{n}")).unwrap();
        let first = line("prod").unwrap();
        let cfg = || Config::load(&c.home).unwrap();

        // 只改名：key、登入對象不變，不是放寬
        let r = call(&c, "ssh.edit", edited("prod", "web", json!(null), json!(null)));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["key"]["fingerprint"], added["result"]["key"]["fingerprint"]);
        assert!(line("prod").is_none() && line("web").unwrap() == first);
        assert_eq!(cfg().ssh.keys().collect::<Vec<_>>(), ["web"]);
        assert!(audits(&c).contains(r#""loosening":false"#));

        // 換主機：key 不變
        let login = json!({"user": "root", "host": "new.example.com:2222", "host_key": HOST});
        let r = call(&c, "ssh.edit", edited("web", "web", login, json!(null)));
        assert_eq!(
            r["result"]["key"]["destinations"],
            json!(["root@new.example.com:2222"]),
            "{r}"
        );
        assert_eq!(cfg().ssh["web"].host_keys, [format!("new.example.com {HOST}")]);
        assert_eq!(
            r["result"]["key"]["host_fingerprints"],
            json!([ssh::host_key_fingerprint(HOST).unwrap()])
        );
        assert_eq!(line("web").unwrap(), first);

        // 產生與貼上
        let r = call(&c, "ssh.edit", edited("web", "web", json!(null), json!("generate")));
        let second = line("web").unwrap();
        assert!(r["ok"] == true && second != first);
        let pasted = ssh::generate("mine").unwrap();
        let file = ssh::private_key_file(&pasted).replace('\n', "\r\n");
        let r2 = call(
            &c,
            "ssh.edit",
            edited("web", "web", json!(null), json!({"paste": file})),
        );
        assert_eq!(line("web").unwrap(), pasted, "{r2}");
        assert_eq!(r2["result"]["key"]["fingerprint"], ssh::fingerprint(&pasted).unwrap());

        let seen = format!("{r}{r2}{}", audits(&c));
        for l in [&first, &second, &pasted] {
            assert!(!seen.contains(&l[l.len() - 60..]));
        }
    }

    /// 繞過：不能藉修改略過指紋、碰到別的秘密、覆寫別的 key。被拒絕時都不變，錯誤不含貼上的值
    #[test]
    fn refused_edits_change_nothing() {
        let (_t, c) = ctx();
        call(&c, "ssh.add", args("prod"));
        call(&c, "ssh.add", args("other"));
        secrets::set(&c.home, "claude-oauth-token", "sk-xxxxxxxxxxxx").unwrap();
        let state = || {
            let get = |n: &str| secrets::get(&c.home, n).unwrap();
            let settings = std::fs::read_to_string(c.home.path(crate::home::SETTINGS)).unwrap();
            (settings, get("ssh-prod"), get("ssh-other"), get("claude-oauth-token"))
        };
        let before = state();
        let blob = HOST.split(' ').nth(1).unwrap();
        let login = |user: &str, host: &str, key: Value| json!({"user": user, "host": host, "host_key": key});
        let other = ssh::private_key_file(before.2.as_ref().unwrap());
        let damaged = other.replacen(&other[200..230], "", 1);
        for (name, to, l, k) in [
            ("missing", "x", json!(null), json!(null)),
            ("claude-oauth-token", "x", json!(null), json!(null)),
            ("prod", "other", json!(null), json!(null)),
            ("prod", "../github", json!(null), json!(null)),
            // 換了主機或 port，沒有附核對過的 host key
            (
                "prod",
                "prod",
                login("deploy", "new.example.com:22", json!(null)),
                json!(null),
            ),
            (
                "prod",
                "prod",
                login("deploy", "prod.example.com:2222", json!(null)),
                json!(null),
            ),
            (
                "prod",
                "prod",
                login("*", "prod.example.com:22", json!(null)),
                json!(null),
            ),
            (
                "prod",
                "prod",
                login("deploy", "127.0.0.1:22", json!(HOST)),
                json!(null),
            ),
            (
                "prod",
                "prod",
                login("deploy", "a.example:22", json!(format!("ssh-rsa {blob}"))),
                json!(null),
            ),
            (
                "prod",
                "prod",
                login("deploy", "a.example:22", json!(format!("{HOST}\n* {HOST}"))),
                json!(null),
            ),
            // 同一個 Environment 已在用的 key、壞掉的 key、不是 key
            ("prod", "prod", json!(null), json!({"paste": other})),
            ("prod", "prod", json!(null), json!({"paste": damaged})),
            ("prod", "prod", json!(null), json!({"paste": "sk-xxxxxxxxxxxx"})),
        ] {
            let e = err(&call(&c, "ssh.edit", edited(name, to, l, k)));
            assert!(!e.contains("sk-xxxx") && !e.contains(&other[80..120]), "{e}");
            assert_eq!(state(), before, "{name} {to}: {e}");
        }
        // 有多個目的地的不能從網頁改登入對象，其他可以
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.ssh
            .get_mut("prod")
            .unwrap()
            .destinations
            .push("root@prod.example.com:22".into());
        cfg.save(&c.home).unwrap();
        let to = login("a", "prod.example.com:22", json!(null));
        assert!(err(&call(&c, "ssh.edit", edited("prod", "prod", to, json!(null)))).contains("several"));
        assert_eq!(
            call(&c, "ssh.edit", edited("prod", "web", json!(null), json!(null)))["ok"],
            true
        );
    }

    /// 稽核寫不進去：不加入、不移除、不連線
    #[test]
    fn nothing_changes_without_the_audit_log() {
        let (_t, c) = ctx();
        assert_eq!(call(&c, "ssh.add", args("prod"))["ok"], true);
        let dir = c.home.path(crate::audit::HOST_DIR);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "not a directory").unwrap();
        assert!(err(&call(&c, "ssh.add", args("second"))).contains("audit"));
        assert!(!secrets::is_set(&c.home, "ssh-second").unwrap());
        assert!(err(&call(&c, "ssh.remove", json!({"name": "prod"}))).contains("audit"));
        assert!(
            err(&call(
                &c,
                "ssh.edit",
                edited("prod", "web", json!(null), json!("generate"))
            ))
            .contains("audit")
        );
        assert!(!secrets::is_set(&c.home, "ssh-web").unwrap());
        assert!(secrets::is_set(&c.home, "ssh-prod").unwrap());
        assert!(Config::load(&c.home).unwrap().ssh.contains_key("prod"));
        assert!(err(&call(&c, "ssh.scan", json!({"host": "prod.example.com:22"}))).contains("audit"));
    }

    /// 只連到檢查過的位址；參數固定，主機名稱不進入指令
    #[test]
    fn scans_connect_only_to_the_checked_address() {
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("scan");
        let log = tmp.path().join("log");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$*\" >> {}\necho \"10.0.0.5 {HOST}\"\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = program.to_str().unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(
            scan_with(program, "prod.example.com:2222", |_| vec![ip("10.0.0.5")]).unwrap(),
            HOST
        );
        for bad in ["127.0.0.1", "169.254.169.254", "10.231.0.10", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(
                scan_with(program, "prod.example.com:22", |_| vec![ip("10.0.0.5"), ip(bad)]),
                Err(UNREACHABLE.into()),
                "{bad}"
            );
        }
        assert_eq!(
            scan_with(program, "prod.example.com:22", |_| vec![]),
            Err(UNREACHABLE.into())
        );
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "-T 5 -t ed25519,ecdsa,rsa -p 2222 10.0.0.5\n"
        );
        // 沒有輸出 host key、程式不存在
        assert_eq!(
            scan_with("true", "prod.example.com:22", |_| vec![ip("10.0.0.5")]),
            Err(UNREACHABLE.into())
        );
        let e = scan_with("uran-no-such-program", "prod.example.com:22", |_| vec![ip("10.0.0.5")]).unwrap_err();
        assert!(e.contains("not installed"), "{e}");
    }

    #[test]
    fn scans_are_rate_limited_and_strict() {
        let (_t, c) = ctx();
        for host in [
            "localhost:22",
            "127.0.0.1:22",
            "a@prod.example.com:22",
            "prod.example.com",
            "-p:22",
        ] {
            err(&call(&c, "ssh.scan", json!({"host": host})));
        }
        assert!(!audits(&c).contains("ssh.scan"), "refused before the audit");
        assert_eq!(crate::commands::web::OpClass::Scan.per_minute(), 10);
    }
}
