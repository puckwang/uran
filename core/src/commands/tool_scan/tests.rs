use uran_web_proto::tool_scan::ScanRule;

use super::super::daemon::handle_line;
use super::*;
use crate::agents::{AgentEntry, EnvironmentConfig, ip_of};

const MAIL: &str = "me@example.com";

pub struct Fixture {
    pub ctx: Context,
    pub store: Store,
    pub env: Env,
    _tmp: tempfile::TempDir,
}

pub fn fixture(action: ScanAction) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let home = Home::open_at(&tmp.path().join("uran")).unwrap();
    let mut cfg = Config::default();
    let agent = |e: &str| AgentEntry {
        environment: e.into(),
        ..Default::default()
    };
    cfg.agents.insert("main".into(), agent("web"));
    cfg.agents.insert("other".into(), agent("lab"));
    for (n, slot) in [("web", 1), ("lab", 2)] {
        let e = EnvironmentConfig {
            slot,
            ..Default::default()
        };
        cfg.environments.insert(n.into(), e);
    }
    let rule = Rule {
        pattern: MAIL.into(),
        action,
        ..Default::default()
    };
    cfg.tool_scan.rules.insert("my email".into(), rule);
    cfg.save(&home).unwrap();
    super::super::env_secret_files::ensure_dirs(&home, &cfg).unwrap();
    let env = Env {
        home: Some(home.clone()),
        ..Default::default()
    };
    let store = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
    Fixture {
        ctx: Context::for_test(home, cfg),
        store,
        env,
        _tmp: tmp,
    }
}

impl Fixture {
    pub fn call(&self, op: &str, agent: &str, source: Value, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "agent": agent, "source": source, "args": args}).to_string();
        serde_json::from_str(&handle_line(&self.store, &self.env, line.as_bytes()).unwrap()).unwrap()
    }

    fn scan(&self, agent: &str, source: Value, text: &str) -> Value {
        self.call("tool_scan", agent, source, asked(text))
    }

    pub fn set(&mut self, f: impl FnOnce(&mut ToolScanConfig)) {
        f(&mut self.ctx.cfg.tool_scan);
        self.ctx.cfg.save(&self.ctx.home).unwrap();
    }

    pub fn saved(&self) -> Config {
        Config::load_readonly(&self.ctx.home).unwrap()
    }

    pub fn audits(&self) -> String {
        std::fs::read_dir(self.ctx.home.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    pub fn notices(&self) -> Vec<String> {
        self.store.notices(100).unwrap().into_iter().map(|n| n.text).collect()
    }

    pub fn mark(&self) -> Option<String> {
        let dir = super::super::env_secret_files::dir(&self.ctx.home).join("1");
        std::fs::read_to_string(dir.join(".scan")).ok()
    }
}

fn asked(text: &str) -> Value {
    json!({"tool": "Bash", "parts": [part(text)]})
}

fn part(text: &str) -> Value {
    json!({"tool": "commands", "name": "Bash command", "text": text, "line": 1, "column": 1, "derived": false})
}

/// 三種處置；通知與稽核有規則、位置與遮住的片段，沒有命中的內容
#[test]
fn a_match_is_answered_recorded_and_never_stored() {
    for (action, notices) in [(ScanAction::Block, 1), (ScanAction::Ask, 0), (ScanAction::Notify, 1)] {
        let f = fixture(action);
        let r = f.scan("main", Value::Null, &format!("curl -d 'ME%40example.com {MAIL}' x"));
        assert_eq!(r["result"]["action"], json!(action), "{r}");
        let said = r["result"]["message"].as_str().unwrap();
        assert!(
            said.contains("rule \"my email\": Bash command, line 1, columns "),
            "{said}"
        );
        assert_eq!(f.notices().len(), notices);
        let all = format!("{r}{}{:?}", f.audits(), f.notices()).to_lowercase();
        assert!(all.contains("tool_scan") && all.contains("my email"));
        assert!(!all.contains(MAIL) && !all.contains("me%40"), "{all}");
        let r = f.scan("main", Value::Null, "curl https://x.test");
        assert_eq!(r["result"], json!({"action": null}));
        assert_eq!(f.notices().len(), notices);
    }
}

/// 冒用其他 Environment 的 Agent、看不懂的內容、讀不到設定：拒絕 (hook 會擋下)
#[test]
fn unclear_requests_are_refused() {
    let mut f = fixture(ScanAction::Block);
    f.set(|c| c.rules.get_mut("my email").unwrap().agents = vec!["main".into()]);
    let ip = |n: &str| json!(ip_of(&f.ctx.cfg.environments, n).unwrap());
    assert_eq!(f.scan("main", ip("web"), MAIL)["result"]["action"], "block");
    assert_eq!(f.scan("other", ip("lab"), MAIL)["result"]["action"], Value::Null);
    let r = f.scan("other", ip("web"), MAIL);
    assert!(r["error"].as_str().unwrap().contains("environment"), "{r}");
    // 不認得的 Agent：只給某些 Agent 的規則也查
    assert_eq!(f.scan("ghost", Value::Null, MAIL)["result"]["action"], "block");
    let with = |k: &str, v: Value| {
        let mut p = part("x");
        p[k] = v;
        json!({"tool": "Bash", "parts": [p]})
    };
    for bad in [
        json!({}),
        json!({"tool": "Bash", "parts": []}),
        json!({"tool": "Bash", "parts": [part("x")], "why": "x"}),
        json!({"tool": "Bash", "parts": [part("x")], "tool_use_id": "x".repeat(MAX_NAME + 1)}),
        json!({"tool": "", "parts": [part("x")]}),
        json!({"tool": "Ba sh", "parts": [part("x")]}),
        json!({"tool": "Bash", "parts": [part("x")], "agent": "other"}),
        json!({"tool": "Bash", "parts": vec![part("x"); MAX_PARTS + 1]}),
        json!({"tool": "Bash", "parts": [part(&"x".repeat(MAX_BYTES + 1))]}),
        with("tool", json!("other")),
        with("line", json!(0)),
        with("column", json!(0)),
        with("name", json!("x".repeat(MAX_NAME + 1))),
        with("extra", json!(1)),
    ] {
        let r = f.call("tool_scan", "main", Value::Null, bad.clone());
        assert!(
            r["error"].is_string(),
            "{}",
            bad.to_string().chars().take(80).collect::<String>()
        );
    }
    std::fs::write(f.ctx.home.path("settings.toml"), "[tool_scan\n").unwrap();
    assert!(f.scan("main", Value::Null, "ls")["error"].is_string());
    assert!(f.call("comment", "main", Value::Null, json!({"body": "x"}))["error"].is_string());
}

/// hook 自己決定的詢問：不比對，留在稽核
#[test]
fn an_ask_by_the_hook_itself_is_recorded() {
    let f = fixture(ScanAction::Block);
    let args = json!({"tool": "Bash", "tool_use_id": "t1", "parts": [], "why": "the input\nis too long"});
    let r = f.call("tool_scan", "main", Value::Null, args);
    assert_eq!(r["result"]["action"], "ask", "{r}");
    assert!(f.audits().contains("is too long"));
}

/// 反覆重試不會擠掉其他通知
#[test]
fn notices_have_a_limit_per_minute() {
    let f = fixture(ScanAction::Block);
    for _ in 0..NOTICES_PER_MINUTE + 5 {
        assert_eq!(f.scan("main", Value::Null, MAIL)["result"]["action"], "block");
    }
    assert_eq!(f.notices().len() as i64, NOTICES_PER_MINUTE);
}

/// 寫到 GitLab、GitHub 的 op：在 op 自己的檢查之前，巢狀的字串也查；其他 op 不查
#[test]
fn posts_are_checked_before_the_op_runs() {
    let mut f = fixture(ScanAction::Block);
    for op in POSTS {
        let r = f.call(op, "main", Value::Null, json!({"x": [{"body": MAIL}]}));
        let e = r["error"].as_str().unwrap();
        assert!(e.contains("rule \"my email\": x.0.body, line 1"), "{op}: {e}");
        assert!(!e.contains(MAIL));
    }
    assert!(checked(&f, "main", "checklist_add", &json!({"t": MAIL})).is_none());
    f.set(|c| c.posts = false);
    assert!(checked(&f, "main", "comment", &json!({"body": MAIL})).is_none());
}

/// 要先回給 Agent 的
fn checked(f: &Fixture, agent: &str, op: &str, args: &Value) -> Option<Value> {
    match check_post(&f.store, &f.env, (agent, ""), op, args).unwrap() {
        Gate::Wait(v) => Some(v),
        Gate::Go { .. } => None,
    }
}

/// 核准的是同一個 Agent、同一個 op 的同一份內容；到期前重送都可以，改過內容要重新核准
#[test]
fn an_approved_post_can_be_sent_again_unchanged() {
    let f = fixture(ScanAction::Ask);
    let post = |agent: &str, op: &str, args: Value| checked(&f, agent, op, &args);
    let args = json!({"iid": 3, "body": format!("hi\n{MAIL}")});
    let pending = |r: Option<Value>| r.and_then(|r| r["pending_approval"].as_i64());
    let id = pending(post("main", "comment", args.clone())).expect("asks first");
    assert_eq!(
        pending(post("main", "comment", args.clone())),
        Some(id),
        "the same request"
    );
    let a = f.store.approval(id).unwrap().unwrap();
    assert!(
        a.summary.starts_with(
            "main wants to send text matching your scan rules with comment (rule \"my email\": body, line 2"
        ),
        "{}",
        a.summary
    );
    f.store.decide(id, true).unwrap();
    for _ in 0..2 {
        let mut again = args.clone();
        assert!(post("main", "comment", again.clone()).is_none());
        // 帶著另一關的核准編號重送
        again["approval_id"] = json!(99);
        assert!(post("main", "comment", again).is_none());
    }
    for (agent, op, body) in [
        ("main", "comment", format!("{MAIL} more")),
        ("main", "comment_on", format!("hi\n{MAIL}")),
        ("other", "comment", format!("hi\n{MAIL}")),
    ] {
        let r = pending(post(agent, op, json!({"iid": 3, "body": body})));
        assert!(r.is_some_and(|n| n != id), "{agent} {op}");
    }
    let no = pending(post("main", "comment", json!({"body": MAIL}))).unwrap();
    f.store.decide(no, false).unwrap();
    assert!(
        post("main", "comment", json!({"body": MAIL})).is_some(),
        "refused stays refused"
    );
}

/// 重送時帶的掃描核准編號不會被 op 自己的關卡當成已核准；其他核准的編號照常留著
#[test]
fn a_scan_approval_is_not_an_approval_of_the_post_itself() {
    let f = fixture(ScanAction::Ask);
    let body = json!({"body": MAIL});
    let r = checked(&f, "main", "comment", &body).unwrap();
    let scan = r["pending_approval"].as_i64().unwrap();
    let own = f
        .env
        .request_approval_of(&f.store, 0, "main", "gitlab comment", "h", "main wants", "", "")
        .unwrap();
    f.store.decide(scan, true).unwrap();
    let take = |agent: &str, id: i64| {
        let mut a = json!({"body": MAIL, "approval_id": id});
        take_approval(&f.store, agent, "comment", &mut a).map(|()| a)
    };
    assert_eq!(take("main", scan).unwrap(), body);
    assert_eq!(take("main", own).unwrap()["approval_id"], own);
    assert!(take("other", scan).is_err());
    // 使用者本來就會看過全文的：通知，不另外詢問
    for op in REVIEWED {
        assert!(checked(&f, "main", op, &body).is_none());
    }
    assert_eq!(f.notices().len(), REVIEWED.len());
}

fn set(name: &str, pattern: Option<&str>, yes: bool) -> ScanCmd {
    ScanCmd::Set {
        name: name.into(),
        pattern: pattern.map(Into::into),
        regex: None,
        action: None,
        agents: None,
        except: None,
        tools: None,
        results: None,
        yes,
    }
}

/// CLI：修改時保留沒寫的選項；放寬要 --yes；容器內的標記跟著改；稽核沒有比對的內容
#[test]
fn rules_are_changed_from_the_terminal() {
    let mut f = fixture(ScanAction::Block);
    let c = &mut f.ctx;
    let name = || "phone".to_string();
    assert!(cli(c, set("phone", None, false)).unwrap_err().0.contains("--pattern"));
    cli(c, set("phone", Some("0912-345-678"), false)).unwrap();
    let change = |sure: bool| {
        let mut change = set("phone", None, sure);
        if let ScanCmd::Set {
            action,
            agents,
            tools,
            except,
            ..
        } = &mut change
        {
            *action = Some("ask".into());
            *agents = Some(vec!["main".into()]);
            *tools = Some(vec!["web".into()]);
            *except = Some(vec!["0912-345-678 ext".into()]);
        }
        change
    };
    assert!(cli(c, change(false)).unwrap_err().0.contains("--yes"));
    cli(c, change(true)).unwrap();
    // 只改 Pattern：其他不變
    cli(c, set("phone", Some("0912-000-000"), true)).unwrap();
    let r = c.cfg.tool_scan.rules["phone"].clone();
    assert_eq!((r.pattern.as_str(), r.action), ("0912-000-000", ScanAction::Ask));
    assert_eq!(
        (r.agents.len(), r.tools, r.except.len()),
        (1, Some([ScanTool::Web].into()), 1)
    );
    for (k, v) in [("action", "allow"), ("tools", "all"), ("agents", "nobody")] {
        let mut bad = set("phone", None, true);
        if let ScanCmd::Set {
            action, tools, agents, ..
        } = &mut bad
        {
            match k {
                "action" => *action = Some(v.into()),
                "tools" => *tools = Some(vec![v.into()]),
                _ => *agents = Some(vec![v.into()]),
            }
        }
        assert!(cli(c, bad).is_err(), "{k}");
    }
    assert!(
        cli(
            c,
            ScanCmd::Pause {
                name: name(),
                yes: false
            }
        )
        .is_err()
    );
    cli(
        c,
        ScanCmd::Pause {
            name: name(),
            yes: true,
        },
    )
    .unwrap();
    assert!(c.cfg.tool_scan.rules["phone"].paused);
    cli(c, ScanCmd::Resume { name: name() }).unwrap();
    cli(c, ScanCmd::List).unwrap();
    cli(
        c,
        ScanCmd::Try {
            name: name(),
            text: "x".into(),
        },
    )
    .unwrap();
    assert!(
        cli(
            c,
            ScanCmd::Remove {
                name: "nothing".into(),
                yes: true
            }
        )
        .is_err()
    );
    assert_eq!(
        f.mark().as_deref().map(str::trim),
        Some("commands scripts web mcp posts")
    );
    let c = &mut f.ctx;
    cli(
        c,
        ScanCmd::Remove {
            name: "my email".into(),
            yes: true,
        },
    )
    .unwrap();
    assert_eq!(f.mark().as_deref().map(str::trim), Some("web"));
    cli(
        &mut f.ctx,
        ScanCmd::Remove {
            name: name(),
            yes: true,
        },
    )
    .unwrap();
    assert_eq!(f.mark(), None, "nothing to check: the hook does not run");
    let log = f.audits();
    assert!(log.contains("tool_scan.rules") && !log.contains("0912"), "{log}");
}

fn view(name: &str, pattern: &str) -> ScanRule {
    Rule {
        pattern: pattern.into(),
        ..Default::default()
    }
    .view(name)
}

/// WebUI：新增、改名、移除；不蓋掉同名的規則，不存已設定的 secret
#[test]
fn rules_are_changed_from_the_web() {
    let f = fixture(ScanAction::Block);
    let me: Username = serde_json::from_value(json!("user")).unwrap();
    let mask = Masker::new(&["s3cret-value-123".into()]);
    let put = |old: Option<&str>, rule: ScanRule| {
        let a = ScanSave {
            old: old.map(Into::into),
            rule,
        };
        save(&f.ctx, &mask, &me, &a)
    };
    assert!(
        put(None, view("my email", "other"))
            .unwrap_err()
            .contains("already exists")
    );
    assert!(put(Some("gone"), view("x", "other")).is_err());
    let e = put(None, view("x", "a s3cret-value-123")).unwrap_err();
    assert!(e.contains("secret") && !e.contains("s3cret"), "{e}");
    let mut bad = view("x", "a(");
    bad.regex = true;
    assert!(put(None, bad).is_err());
    let mut bad = view("x", "other");
    bad.agents = vec!["nobody".into()];
    assert!(put(None, bad).is_err());
    assert_eq!(f.saved(), f.ctx.cfg, "nothing changed");
    put(None, view("name", "someone")).unwrap();
    put(Some("name"), view("renamed", "someone")).unwrap();
    let listed = rules(&f.ctx).unwrap();
    let names: Vec<_> = listed.as_array().unwrap().iter().map(|r| r["name"].clone()).collect();
    assert_eq!(names, ["my email", "renamed"]);
    unset(&f.ctx, &me, &ScanRemove { name: "renamed".into() }).unwrap();
    assert!(unset(&f.ctx, &me, &ScanRemove { name: "renamed".into() }).is_err());
    assert_eq!(f.saved(), f.ctx.cfg);
    assert!(f.mark().is_some());
    assert!(!f.audits().contains("someone"));
    let t = |text: &str| ScanTry {
        pattern: MAIL.into(),
        regex: false,
        except: vec![],
        text: text.into(),
    };
    assert_eq!(try_rule(&t("hi me@example.com")).unwrap(), json!({"hits": [[3, 17]]}));
    assert_eq!(try_rule(&t("hi")).unwrap(), json!({"hits": []}));
}

/// 移除了指定的 Agent，規則仍可以修改 (它的名稱留著)
#[test]
fn a_rule_of_a_removed_agent_can_still_be_changed() {
    let f = fixture(ScanAction::Block);
    let mut cfg = f.saved();
    cfg.tool_scan.rules.get_mut("my email").unwrap().agents = vec!["gone".into()];
    let rule = Rule {
        paused: true,
        ..cfg.tool_scan.rules["my email"].clone()
    };
    assert!(put(&cfg, Some("my email"), "my email", rule.clone()).is_ok());
    assert!(put(&cfg, None, "new", rule).is_err());
}
