//! `uran confirm`：逐筆確認 WebUI 提出的 `workspace`、`gitlab.url` 變更 (docs/cli/README.md「uran confirm」)。
//!
//! 只在終端機執行 (沒有 `--yes`)；摘要由 core 產生並清洗；套用當下取全域鎖、重讀設定、再確認提案仍有效，
//! 先刪除提案 (只能用一次) 再以 `uran config set` 的規則重新驗證並存檔。

use std::io::{BufRead, IsTerminal, Write};

use serde_json::json;

use super::{Context, agent, settings};
use crate::audit::Audit;
use crate::cli::Service;
use crate::config::{Config, gitlab_host};
use crate::error::{Error, Result};
use crate::proposals::{self, Proposal, State};
use crate::sanitize::terminal_safe;
use crate::{process, secrets, time};

pub fn run(ctx: &mut Context) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(Error::new(
            "uran confirm reads your answers from a terminal (not from a pipe or file)",
        ));
    }
    let stdin = std::io::stdin();
    review(ctx, &mut stdin.lock(), &mut std::io::stdout(), &stop_oberon)
}

/// oberon 停止 (容器引擎不能用時視為沒有在執行)
fn stop_oberon(ctx: &Context) -> Result<()> {
    if let Ok(mut cmd) = ctx.compose_all() {
        process::succeeds(cmd.args(["rm", "-s", "-f", Service::Oberon.name()]));
    }
    Ok(())
}

fn audit(ctx: &Context, fields: serde_json::Value) {
    if let Ok(a) = Audit::open_host(&ctx.home.root) {
        a.record("settings_changed", fields);
    }
}

/// 摘要：舊值 → 新值 (core 產生；終端機控制字元換成 `?`)。不能顯示的提案 (網址的 host 不合規則等) 為錯誤。
pub fn summary(cfg: &Config, p: &Proposal) -> Result<Vec<String>> {
    let new = settings::apply_web(cfg, &p.key, p.value.as_deref())?;
    let mut lines = Vec::new();
    match p.key.as_str() {
        "workspace" => {
            let old = agent::workspace_path(cfg).map_or_else(|_| "(invalid)".into(), |p| p.display().to_string());
            let ws = agent::workspace_path(&new)?;
            lines.push(format!(
                "  {} → {}",
                terminal_safe(&old),
                terminal_safe(&ws.display().to_string())
            ));
        }
        "gitlab.url" => {
            let shown = |u: &str| {
                if u.is_empty() {
                    "(none)".to_string()
                } else {
                    terminal_safe(u)
                }
            };
            lines.push(format!("  {} → {}", shown(&cfg.gitlab.url), shown(&new.gitlab.url)));
            if !new.gitlab.url.is_empty() {
                // ASCII 小寫的 host 才接受 (同 oberon 的規則；IDN 等看起來相似的名稱被拒)
                let host = gitlab_host(&new.gitlab.url)
                    .filter(|h| h.is_ascii())
                    .ok_or_else(|| Error::new("the proposed GitLab URL has no plain ASCII host"))?;
                lines.push(format!("  host: {host}"));
            }
            lines.push("  applying stops oberon and deletes gitlab-bot-token; set the token again afterwards".into());
        }
        other => return Err(Error::new(format!("{other} cannot be confirmed"))),
    }
    Ok(lines)
}

/// 提案列表與逐筆詢問：`yes` 套用、`no` 拒絕、其他略過。
pub fn review(
    ctx: &mut Context,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    stop_oberon: &dyn Fn(&Context) -> Result<()>,
) -> Result<()> {
    let w = |out: &mut dyn Write, s: &str| out.write_all(s.as_bytes()).map_err(|e| Error::io("stdout", e));
    let list = proposals::load(&ctx.home)?;
    if list.is_empty() {
        return w(out, "no pending changes from the WebUI\n");
    }
    for p in list {
        // 每一筆重算：提出後這個鍵的值改變 (例如前一筆套用了同一個鍵) 就作廢 (要重新提出)
        let hash = proposals::key_hash(&ctx.home, &p.key)?;
        let now = time::now_ms();
        match p.state(now, &hash) {
            State::Valid => {}
            state => {
                let (why, op) = if state == State::Expired {
                    ("expired", "expire")
                } else {
                    ("void: its value in settings.toml changed after it was proposed", "void")
                };
                w(out, &format!("{} ({why}); removed\n", terminal_safe(&p.key)))?;
                let _lock = super::policy::lock_and_reload(ctx)?;
                if proposals::take(&ctx.home, &p.id)?.is_some() {
                    audit(ctx, json!({"key": p.key, "op": op, "proposal": p.id}));
                }
                continue;
            }
        }
        let lines = match summary(&ctx.cfg, &p) {
            Ok(l) => l,
            Err(e) => {
                w(
                    out,
                    &format!("{}: {}; removed\n", terminal_safe(&p.key), terminal_safe(&e.0)),
                )?;
                let _lock = super::policy::lock_and_reload(ctx)?;
                if proposals::take(&ctx.home, &p.id)?.is_some() {
                    audit(ctx, json!({"key": p.key, "op": "invalid", "proposal": p.id}));
                }
                continue;
            }
        };
        w(
            out,
            &format!(
                "{} (proposed {} via WebUI by {})\n{}\napply? [yes/no/skip]: ",
                terminal_safe(&p.key),
                time::friendly(p.created_ms),
                terminal_safe(&p.actor),
                lines.join("\n")
            ),
        )?;
        out.flush().map_err(|e| Error::io("stdout", e))?;
        let mut answer = String::new();
        input.read_line(&mut answer).map_err(|e| Error::io("stdin", e))?;
        match answer.trim_end_matches(['\n', '\r']) {
            // 失敗 (有 session、已作廢等) 只影響這一筆，繼續處理下一筆
            "yes" => match apply(ctx, &p.id, stop_oberon) {
                Ok(true) => w(out, "applied\n")?,
                Ok(false) => w(out, "unchanged (already the current value); removed\n")?,
                Err(e) => w(out, &format!("not applied: {}\n", terminal_safe(&e.0)))?,
            },
            "no" => {
                let _lock = super::policy::lock_and_reload(ctx)?;
                if proposals::take(&ctx.home, &p.id)?.is_some() {
                    audit(ctx, json!({"key": p.key, "op": "reject", "proposal": p.id}));
                }
                w(out, "rejected\n")?;
            }
            _ => w(out, "skipped\n")?,
        }
    }
    Ok(())
}

/// 套用一筆提案：全域鎖 → 重讀設定 → 確認提案仍有效 → 刪除提案 → 重新驗證 → 存檔。
/// 新值與目前值相同時不存檔、不刪 token，回傳 `false`。
pub fn apply(ctx: &mut Context, id: &str, stop_oberon: &dyn Fn(&Context) -> Result<()>) -> Result<bool> {
    let lock = super::policy::lock_and_reload(ctx)?;
    if let Some(m) = &ctx.cfg.pending_migration {
        return Err(Error::new(format!(
            "settings.toml needs a confirmed migration first ({} {}); run `uran config migrate`",
            m.id, m.name
        )));
    }
    let p = proposals::load(&ctx.home)?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| Error::new("the change was cancelled or already handled"))?;
    let state = p.state(time::now_ms(), &proposals::key_hash(&ctx.home, &p.key)?);
    // 只能用一次：有效與否都先刪除
    proposals::take(&ctx.home, id)?;
    if state != State::Valid {
        return Err(Error::new(
            "the change expired or its value in settings.toml changed after it was proposed",
        ));
    }
    // 重新驗證 (格式、ASCII host)
    summary(&ctx.cfg, &p)?;
    let new = settings::apply_web(&ctx.cfg, &p.key, p.value.as_deref())?;
    let (old_v, new_v) = (
        settings::current_value(&ctx.cfg, &p.key),
        settings::current_value(&new, &p.key),
    );
    if old_v == new_v {
        audit(ctx, json!({"key": p.key, "op": "unchanged", "proposal": p.id}));
        return Ok(false);
    }
    let as_json = |v: Option<toml::Value>| {
        v.and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(serde_json::Value::Null)
    };
    let fields = json!({"key": p.key, "op": "confirm", "proposal": p.id, "old": as_json(old_v), "new": as_json(new_v)});
    if p.key == "gitlab.url" {
        // token 不可送到新的主機：先刪除 token、停掉 oberon，再存新的網址
        secrets::unset(&ctx.home, "gitlab-bot-token")?;
        stop_oberon(ctx)?;
        settings::save(ctx, &p.key, new, true, fields)?;
        super::agent::stop_daemon_until_start(ctx)?;
        println!("gitlab-bot-token was deleted; set it with `uran secret set gitlab-bot-token`, then run `uran start`");
    } else {
        // workspace：有 session 時拒絕、重跑 workspace 檢查 (不跟隨 symlink)、停止 core daemon
        settings::save(ctx, &p.key, new, true, fields)?;
    }
    drop(lock);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::Home;

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        (tmp, Context::for_test(home, Config::default()))
    }

    fn no_oberon(_: &Context) -> Result<()> {
        Ok(())
    }

    fn run_review(c: &mut Context, answers: &str) -> String {
        let mut out = Vec::new();
        review(c, &mut answers.as_bytes(), &mut out, &no_oberon).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn gitlab_url_applies_and_deletes_the_token() {
        let (_t, mut c) = ctx();
        secrets::set(&c.home, "gitlab-bot-token", "glpat-abcdefghij").unwrap();
        proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://gitlab.corp.example".into()),
            "uran",
            time::now_ms(),
        )
        .unwrap();
        let stopped = std::cell::Cell::new(false);
        let mut out = Vec::new();
        review(&mut c, &mut "yes\n".as_bytes(), &mut out, &|_| {
            stopped.set(true);
            Ok(())
        })
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("host: gitlab.corp.example"), "{text}");
        assert!(text.contains("applied"), "{text}");
        assert!(stopped.get(), "oberon is stopped");
        assert!(
            !secrets::is_set(&c.home, "gitlab-bot-token").unwrap(),
            "token is deleted"
        );
        assert_eq!(Config::load(&c.home).unwrap().gitlab.url, "https://gitlab.corp.example");
        assert!(proposals::load(&c.home).unwrap().is_empty(), "used once");
    }

    #[test]
    fn same_value_does_not_delete_the_token() {
        let (_t, mut c) = ctx();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.url = "https://a.example".into();
        cfg.save(&c.home).unwrap();
        c.cfg = cfg;
        secrets::set(&c.home, "gitlab-bot-token", "glpat-abcdefghij").unwrap();
        proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://a.example".into()),
            "uran",
            time::now_ms(),
        )
        .unwrap();
        let text = run_review(&mut c, "yes\n");
        assert!(text.contains("unchanged"), "{text}");
        assert!(secrets::is_set(&c.home, "gitlab-bot-token").unwrap(), "token kept");
        assert!(proposals::load(&c.home).unwrap().is_empty());
        let log: String = std::fs::read_dir(c.home.root.join(crate::audit::HOST_DIR))
            .map(|d| {
                d.flatten()
                    .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        assert!(log.contains(r#""op":"unchanged""#), "{log}");
        assert!(!log.contains(r#""op":"confirm""#), "{log}");
    }

    /// 套用一筆不讓其他鍵的提案作廢 (綁定的是各自的值)；提出後值改變的提案作廢：不詢問、移除，不以錯誤結束
    #[test]
    fn applying_one_keeps_the_others_and_voids_changed_keys() {
        let (_t, mut c) = ctx();
        let now = time::now_ms();
        proposals::propose(&c.home, "gitlab.url", Some("https://a.example".into()), "uran", now).unwrap();
        proposals::propose(&c.home, "workspace", Some("/nonexistent/uran-ws".into()), "uran", now).unwrap();
        let text = run_review(&mut c, "yes\nno\n");
        assert!(text.contains("applied") && text.contains("rejected"), "{text}");
        assert!(!text.contains("void"), "{text}");
        assert_eq!(text.matches("apply? [yes/no/skip]").count(), 2, "{text}");
        assert!(proposals::load(&c.home).unwrap().is_empty());
        // 提出後 gitlab.url 被改掉：作廢
        proposals::propose(&c.home, "gitlab.url", Some("https://b.example".into()), "uran", now).unwrap();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.url = "https://c.example".into();
        cfg.save(&c.home).unwrap();
        let text = run_review(&mut c, "yes\n");
        assert!(text.contains("void"), "{text}");
        assert_eq!(text.matches("apply? [yes/no/skip]").count(), 0, "{text}");
        assert!(proposals::load(&c.home).unwrap().is_empty());
        assert_eq!(Config::load(&c.home).unwrap().gitlab.url, "https://c.example");
    }

    #[test]
    fn no_rejects_and_other_answers_skip() {
        let (_t, mut c) = ctx();
        proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://a.example".into()),
            "uran",
            time::now_ms(),
        )
        .unwrap();
        for skip in ["\n", "y\n", "YES\n", " yes\n", "yes please\n", ""] {
            let text = run_review(&mut c, skip);
            assert!(text.contains("skipped"), "{skip:?}: {text}");
            assert_eq!(proposals::load(&c.home).unwrap().len(), 1, "{skip:?}");
        }
        assert!(run_review(&mut c, "no\n").contains("rejected"));
        assert!(proposals::load(&c.home).unwrap().is_empty());
        assert_eq!(Config::load(&c.home).unwrap().gitlab.url, "");
        assert!(run_review(&mut c, "").contains("no pending changes"));
    }

    #[test]
    fn stale_and_expired_proposals_cannot_be_applied() {
        let (_t, mut c) = ctx();
        let p = proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://a.example".into()),
            "uran",
            time::now_ms(),
        )
        .unwrap();
        // 提出後這個鍵改變：作廢
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.url = "https://b.example".into();
        cfg.save(&c.home).unwrap();
        assert!(apply(&mut c, &p.id, &no_oberon).is_err());
        assert_eq!(Config::load(&c.home).unwrap().gitlab.url, "https://b.example");
        cfg.gitlab.url = String::new();
        cfg.save(&c.home).unwrap();
        assert!(proposals::load(&c.home).unwrap().is_empty(), "removed even when void");
        // 過期
        proposals::propose(
            &c.home,
            "gitlab.url",
            Some("https://a.example".into()),
            "uran",
            time::now_ms() - proposals::TTL_MS,
        )
        .unwrap();
        let text = run_review(&mut c, "yes\n");
        assert!(text.contains("expired"), "{text}");
        assert_eq!(Config::load(&c.home).unwrap().gitlab.url, "");
    }

    #[test]
    fn summaries_are_sanitized_and_hosts_must_be_ascii() {
        let cfg = Config::default();
        let p = |key: &str, v: &str| Proposal {
            id: "0".repeat(32),
            key: key.into(),
            value: Some(v.into()),
            created_ms: 0,
            settings_sha256: String::new(),
            actor: "uran".into(),
        };
        for bad in [
            "https://gitlab.ex\u{430}mple.com", // Cyrillic a (U+0430)
            "https://GITLAB.example.com",
            "https://gitlab.example.com\u{202e}moc",
            "http://gitlab.example.com",
            "https://user@gitlab.example.com",
        ] {
            assert!(summary(&cfg, &p("gitlab.url", bad)).is_err(), "{bad}");
        }
        let lines = summary(&cfg, &p("gitlab.url", "https://gitlab.example.com:8443")).unwrap();
        assert_eq!(lines[1], "  host: gitlab.example.com");
        assert!(summary(&cfg, &p("agent.memory", "4g")).is_err());
        assert!(summary(&cfg, &p("web.port", "2000")).is_err());
    }

    /// TOCTOU：提出時是一般目錄，確認前換成 symlink → 套用時重新檢查而拒絕
    #[cfg(unix)]
    #[test]
    fn workspace_swapped_for_a_symlink_is_refused_at_confirm() {
        let (t, mut c) = ctx();
        let ws = t.path().canonicalize().unwrap().join("ws");
        std::fs::create_dir(&ws).unwrap();
        let target = ws.display().to_string();
        // 提出時檢查通過
        let checked = settings::apply_web(&c.cfg, "workspace", Some(&target)).unwrap();
        let home_dir = t.path().join("home");
        std::fs::create_dir(&home_dir).unwrap();
        agent::check_workspace(&agent::workspace_path(&checked).unwrap(), &c.home.root, &home_dir).unwrap();
        let p = proposals::propose(&c.home, "workspace", Some(target.clone()), "uran", time::now_ms()).unwrap();
        // 換成指向其他位置的 symlink
        std::fs::remove_dir(&ws).unwrap();
        let elsewhere = t.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &ws).unwrap();
        let e = apply(&mut c, &p.id, &no_oberon).unwrap_err();
        assert!(e.0.contains("symlink"), "{}", e.0);
        assert_eq!(Config::load(&c.home).unwrap().workspace, None);
        assert!(proposals::load(&c.home).unwrap().is_empty(), "used once");
    }
}
