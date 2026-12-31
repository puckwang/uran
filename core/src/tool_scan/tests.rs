use super::*;

const MAIL: &str = "me@example.com";

fn rule(pattern: &str) -> Rule {
    Rule {
        pattern: pattern.into(),
        ..Default::default()
    }
}

fn cfg(rules: &[(&str, Rule)]) -> ToolScanConfig {
    let c = ToolScanConfig {
        rules: rules.iter().map(|(n, r)| (n.to_string(), r.clone())).collect(),
        ..Default::default()
    };
    c.check().unwrap();
    c
}

fn command(text: &str) -> Vec<Part> {
    vec![Part::new(ScanTool::Commands, "Bash command", text)]
}

fn hit(c: &ToolScanConfig, text: &str) -> bool {
    scan(c, "main", true, &command(text)).unwrap().action().is_some()
}

#[test]
fn the_position_is_where_the_text_is() {
    let c = cfg(&[("我的 Email", rule(MAIL))]);
    let at = |text: &str| scan(&c, "main", true, &command(text)).unwrap().places();
    // `curl -A "my-app (` 是 17 個字，之後 14 個字是 Email
    assert_eq!(
        at(r#"curl -A "my-app (me@example.com)" https://api.example.org/v1/items"#),
        r#"rule "我的 Email": Bash command, line 1, columns 18-31"#
    );
    assert_eq!(
        at("echo 中文\ncurl x?m=me%40example.com"),
        r#"rule "我的 Email": Bash command, line 2, columns 10-25"#
    );
    let mut p = command("x me@example.com");
    (p[0].line, p[0].column) = (7, 101);
    assert!(
        scan(&c, "main", true, &p)
            .unwrap()
            .places()
            .ends_with("line 7, columns 103-116"),
        "a later piece of a long text"
    );
}

#[test]
fn encoded_forms_of_a_string_are_found() {
    let c = cfg(&[("mail", rule(MAIL))]);
    let hex: String = MAIL.bytes().map(|b| format!("{b:02x}")).collect();
    let b64 = |s: &str| crate::sanitize::base64(s.as_bytes());
    for text in [
        MAIL.to_string(),
        "ME@Example.COM".into(),
        "mailto:me@example.com?x".into(),
        "me%40example.com".into(),
        "me%2540example%2ecom".into(),
        "%6d%65%40example.com".into(),
        r#"{"m":"me\u0040example.com"}"#.into(),
        r"me\x40example.com".into(),
        r"me\u{40}example.com".into(),
        "me&#64;example.com".into(),
        "me&#x40;example.com".into(),
        hex.clone(),
        hex.to_uppercase(),
        b64(MAIL),
        // Basic 認證：前面、後面有別的字
        b64(&format!("{MAIL}:pw")),
        b64(&format!("a{MAIL}")),
        b64(&format!("ab{MAIL}z")),
    ] {
        assert!(hit(&c, &text), "{text}");
        assert!(hit(&c, &format!("curl -d 'x {text} y' https://x.test")), "{text}");
    }
    for text in [
        "",
        "me@example.org",
        "me at example.com",
        "someone@example.co",
        "100%",
        "%4",
        r"\u00",
        "&#;",
        "&#99999999;",
    ] {
        assert!(!hit(&c, text), "{text}");
    }
}

#[test]
fn broken_escapes_do_not_hide_what_follows() {
    let c = cfg(&[("mail", rule(MAIL))]);
    for text in [
        "%zz me%40example.com",
        "%ffme%40example.com",
        r"\ud83d me\u0040example.com",
        "%é%40 me@example.com",
        "&#x; me&#64;example.com",
    ] {
        assert!(hit(&c, text), "{text}");
        // 位置、摘錄不會切在字元中間
        let r = scan(&c, "main", true, &command(text)).unwrap();
        assert!(
            r.excerpt.contains("[mail]") && !r.excerpt.contains("example"),
            "{}",
            r.excerpt
        );
    }
}

#[test]
fn patterns_match_the_text_and_its_decoded_form() {
    let c = cfg(&[(
        "company",
        Rule {
            regex: true,
            except: vec!["noreply@acme.test".into()],
            ..rule(r"[a-z0-9.]+@acme\.test")
        },
    )]);
    assert!(hit(&c, "a.b@acme.test") && hit(&c, "a.b%40acme.test"));
    assert!(!hit(&c, "A@ACME.TEST"), "a pattern keeps its own case rules");
    assert!(!hit(&c, "noreply@acme.test") && !hit(&c, "NoReply%40acme.test"));
    assert!(hit(&c, "xnoreply@acme.test"), "an exception is a whole word");
    assert!(
        hit(&c, "noreply@acme.test a@acme.test"),
        "only the excepted one is skipped"
    );
    let anchored = cfg(&[(
        "word",
        Rule {
            regex: true,
            ..rule(r"\bpuck\b")
        },
    )]);
    assert!(hit(&anchored, "hi puck!") && !hit(&anchored, "puckwang"));
}

#[test]
fn unusable_rules_are_refused_when_saved() {
    let bad = |r: Rule| {
        ToolScanConfig {
            rules: [("x".to_string(), r)].into(),
            ..Default::default()
        }
        .check()
        .unwrap_err()
        .0
    };
    let re = |p: &str| Rule { regex: true, ..rule(p) };
    for (r, why) in [
        (rule("abc"), "at least 4"),
        (rule(""), "one line"),
        (rule("ab\ncd"), "one line"),
        (rule(" abcd"), "spaces"),
        (re("("), "invalid regex"),
        (re("a*"), "empty text"),
        (re("x|"), "empty text"),
        (re("(a{1000}){1000}"), "too large"),
        (re(r"(a)\1"), "invalid regex"),
        (
            Rule {
                tools: Some(vec![]),
                ..rule(MAIL)
            },
            "at least one tool",
        ),
        (
            Rule {
                except: vec!["".into()],
                ..rule(MAIL)
            },
            "exceptions",
        ),
    ] {
        let e = bad(r.clone());
        assert!(e.contains(why), "{r:?}: {e}");
    }
    let named = |n: &str| {
        ToolScanConfig {
            rules: [(n.to_string(), rule(MAIL))].into(),
            ..Default::default()
        }
        .check()
    };
    assert!(named("我的 Email").is_ok() && named("a\nb").is_err() && named(&"x".repeat(41)).is_err());
}

/// 線性時間：會讓回溯式的引擎卡住的 Pattern 也很快做完
#[test]
fn a_costly_pattern_does_not_hang() {
    let c = cfg(&[(
        "slow",
        Rule {
            regex: true,
            ..rule("(a+)+$x")
        },
    )]);
    let start = std::time::Instant::now();
    assert!(!hit(&c, &"a".repeat(200_000)));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn what_is_checked_follows_the_settings() {
    let text = |t: ScanTool| vec![Part::new(t, "x", MAIL)];
    let hit = |c: &ToolScanConfig, agent: &str, t| scan(c, agent, true, &text(t)).unwrap().action().is_some();
    let mut c = cfg(&[("mail", rule(MAIL))]);
    for t in ScanTool::ALL {
        assert_eq!(hit(&c, "a", t), t != ScanTool::Files, "{t:?}");
    }
    c.web = false;
    c.files = true;
    assert!(!hit(&c, "a", ScanTool::Web) && hit(&c, "a", ScanTool::Files));
    // 規則自己選的不受共用設定影響
    c.rules.get_mut("mail").unwrap().tools = Some(vec![ScanTool::Web]);
    assert!(hit(&c, "a", ScanTool::Web) && !hit(&c, "a", ScanTool::Files) && !hit(&c, "a", ScanTool::Commands));
    assert_eq!(c.tools_on(), [ScanTool::Web]);
    c.rules.get_mut("mail").unwrap().agents = vec!["b".into()];
    assert!(!hit(&c, "a", ScanTool::Web) && hit(&c, "b", ScanTool::Web));
    // 沒有登記的名稱 (可以偽造) 不能避開只給別的 Agent 的規則
    assert!(scan(&c, "zzz", false, &text(ScanTool::Web)).unwrap().action().is_some());
    c.enabled = false;
    assert!(!hit(&c, "b", ScanTool::Web) && c.tools_on().is_empty());
    c.enabled = true;
    c.rules.get_mut("mail").unwrap().paused = true;
    assert!(!hit(&c, "b", ScanTool::Web) && c.tools_on().is_empty());
}

#[test]
fn the_strictest_action_wins_and_every_rule_is_listed() {
    let c = cfg(&[
        (
            "a",
            Rule {
                action: ScanAction::Notify,
                ..rule(MAIL)
            },
        ),
        (
            "b",
            Rule {
                action: ScanAction::Ask,
                regex: true,
                ..rule(r"@example\.com")
            },
        ),
        (
            "c",
            Rule {
                action: ScanAction::Block,
                ..rule("nothing")
            },
        ),
    ]);
    let r = scan(&c, "main", true, &command("x me@example.com")).unwrap();
    assert_eq!(r.action(), Some(ScanAction::Ask));
    assert_eq!(
        r.places(),
        r#"rule "b": Bash command, line 1, columns 5-16; rule "a": Bash command, line 1, columns 3-16"#
    );
    assert_eq!(r.excerpt, "x [a]");
}

#[test]
fn the_excerpt_never_shows_the_value() {
    let c = cfg(&[("mail", rule(MAIL)), ("host", rule("example.com:8443"))]);
    let text = format!(
        "{} me%40example.com and me@example.com:8443 {}",
        "前".repeat(300),
        "x".repeat(300)
    );
    let r = scan(&c, "main", true, &command(&text)).unwrap();
    assert!(!r.excerpt.contains("example"), "{}", r.excerpt);
    assert!(r.excerpt.starts_with('…') && r.excerpt.ends_with('…'));
    assert!(r.excerpt.chars().count() <= EXCERPT + 1);
}

#[test]
fn trying_a_rule_gives_character_positions() {
    let t = |pattern: &str, regex, text: &str| {
        try_text(&proto::ScanTry {
            pattern: pattern.into(),
            regex,
            except: vec![],
            text: text.into(),
        })
    };
    assert_eq!(
        t(MAIL, false, "中 me@example.com、me%40example.com").unwrap(),
        [(2, 16), (17, 33)]
    );
    assert_eq!(t("a+", true, "b").unwrap(), []);
    assert!(t("(", true, "b").is_err());
}

/// 設定檔的寫法 (docs/configuration.md)：只有名稱與 pattern 必填，不認得的欄位拒絕
#[test]
fn the_settings_file_can_be_written_by_hand() {
    let c: ToolScanConfig =
        toml::from_str("files = true\n[rules.\"我的 Email\"]\npattern = \"me@example.com\"\n").unwrap();
    assert!(c.enabled && c.commands && c.files);
    assert_eq!(c.rules["我的 Email"], rule(MAIL));
    let back = toml::to_string(&c).unwrap();
    assert_eq!(toml::from_str::<ToolScanConfig>(&back).unwrap(), c);
    for bad in [
        "[rules.a]\npattern = \"abcd\"\naction = \"allow\"\n",
        "[rules.a]\nregex = true\n",
        "read = true\n",
        "[rules.a]\npattern = \"abcd\"\nfile = true\n",
    ] {
        assert!(toml::from_str::<ToolScanConfig>(bad).is_err(), "{bad}");
    }
}

/// 位元組的 regex 可以停在一個字的中間：位置算到那個字，不 panic
#[test]
fn a_match_inside_a_character_does_not_panic() {
    let r = Rule {
        regex: true,
        ..rule(r"(?-u:\xAD)")
    };
    if Matcher::new(&r.pattern, true, &[]).is_err() {
        return;
    }
    let c = cfg(&[("raw", r.clone())]);
    let found = scan(&c, "main", true, &command("a字b")).unwrap();
    assert!(found.places().contains("line 1, columns 2-"), "{}", found.places());
    let t = proto::ScanTry {
        pattern: r.pattern,
        regex: true,
        except: vec![],
        text: "a字b".into(),
    };
    assert_eq!(try_text(&t).unwrap().len(), 1);
}

/// WebUI 不收重複的值：存進去會讓整頁讀不到
#[test]
fn repeated_values_are_refused() {
    let web = Some(vec![ScanTool::Web, ScanTool::Web]);
    let two = vec!["abcd".to_string(); 2];
    for r in [
        Rule {
            tools: web,
            ..rule(MAIL)
        },
        Rule {
            agents: two.clone(),
            ..rule(MAIL)
        },
        Rule {
            except: two,
            ..rule(MAIL)
        },
    ] {
        assert!(r.check("mail").unwrap_err().0.contains("twice"));
    }
}

#[test]
fn checking_less_is_a_loosening() {
    let old = cfg(&[(
        "mail",
        Rule {
            action: ScanAction::Ask,
            except: vec!["a@b.c".into()],
            ..rule(MAIL)
        },
    )]);
    let with = |f: &dyn Fn(&mut ToolScanConfig)| {
        let mut c = old.clone();
        f(&mut c);
        c.loosens(&old)
    };
    fn mail(c: &mut ToolScanConfig) -> &mut Rule {
        c.rules.get_mut("mail").unwrap()
    }
    assert!(with(&|c| c.enabled = false) && with(&|c| c.web = false) && with(&|c| c.rules.clear()));
    assert!(with(&|c| mail(c).paused = true) && with(&|c| mail(c).action = ScanAction::Notify));
    assert!(with(&|c| mail(c).agents = vec!["a".into()]) && with(&|c| mail(c).except.push("d".into())));
    assert!(with(&|c| mail(c).tools = Some(vec![ScanTool::Web])));
    assert!(!with(&|_| ()) && !with(&|c| c.files = true) && !with(&|c| mail(c).action = ScanAction::Block));
    assert!(!with(&|c| mail(c).except.clear()));
    assert!(with(&|c| mail(c).pattern = "zzzzzzzz".into()) && with(&|c| mail(c).regex = true));
    // 原本就沒有在檢查的
    let off = ToolScanConfig {
        enabled: false,
        ..old.clone()
    };
    assert!(
        !ToolScanConfig {
            rules: BTreeMap::new(),
            ..off.clone()
        }
        .loosens(&off)
    );
}
