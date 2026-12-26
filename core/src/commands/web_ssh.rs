//! WebUI 的 SSH 登入 (`ssh.*`)：抓取主機的 host key、產生並加入 key、移除。規則同 `uran ssh` (`docs/cli/ssh.md`)。
//! 私鑰由 core 產生，不經過 titania，也沒有讀出它的 op。

use std::net::{IpAddr, ToSocketAddrs};
use std::process::Command;
use std::time::Duration;

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::ssh::{SshAdd, SshAdded, SshRemove, SshScan, SshScanned};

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
