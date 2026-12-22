//! `prospero records`：實際執行 binary，驗證最近 N 天、逐筆、新到舊、篩選與繞過 (偽造的控制字元、不合格的參數)。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// `stdin` 為 `None` 時 stdin 是空的
fn run(root: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prospero"))
        .arg("records")
        .args(args)
        .env("PROSPERO_CLAUDE_DIR", root.join("claude"))
        .env("PROSPERO_EGRESS_DIR", root.join("egress"))
        .env("PROSPERO_PORTIA_DIR", root.join("portia"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut w = child.stdin.take().unwrap();
    if let Some(s) = stdin {
        // 參數不合格時 prospero 不讀 stdin 就結束：寫入可能失敗，以結束碼判斷
        if let Err(e) = w.write_all(s.as_bytes()) {
            assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
        }
    }
    drop(w);
    child.wait_with_output().unwrap()
}

/// 秘密清單 `left-pad` 以外的一般查詢 (uran 一律加 `--secrets-stdin`)
fn records(root: &Path, args: &[&str]) -> Output {
    let mut all = args.to_vec();
    all.push("--secrets-stdin");
    run(root, &all, Some("{\"secrets\":[\"topsecretvalue\"]}\n"))
}

fn json(out: &Output) -> serde_json::Value {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout.clone()).unwrap();
    assert!(!text.contains('\u{1b}'), "{text}");
    serde_json::from_str(&text).unwrap()
}

/// Unix 秒 → RFC 3339 UTC (以 prospero 的 civil_from_days 驗算過的演算法；這裡只需要相對於現在的時間)
fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let t = secs % 86_400;
    let d = prospero::time::civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        d.year,
        d.month,
        d.day,
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

#[test]
fn records_are_paged_filtered_and_clean() {
    let tmp = tempfile::tempdir().unwrap();
    for d in ["claude", "egress", "portia"] {
        std::fs::create_dir_all(tmp.path().join(d)).unwrap();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let line = |secs: u64, eco: &str, pkg: &str, decision: &str| {
        serde_json::json!({"ts": rfc3339(secs), "ecosystem": eco, "kind": "download", "package": pkg,
            "version": "1.0.0", "decision": decision, "reason": if decision == "allow" { "allowlisted" } else { "not-allowlisted" }})
        .to_string()
    };
    let lines = [
        line(now - 3600, "npm", "left-pad", "deny"),
        // agent 可影響的名稱帶終端機控制字元
        line(now - 60, "pypi", "req\u{1b}[2Juests", "allow"),
        // 8 天前：--days 7 不含
        line(now - 8 * 86_400, "npm", "old", "deny"),
        // 名稱含秘密 (例如 agent 把 token 放進套件名稱)
        line(now - 120, "npm", "x-topsecretvalue", "deny"),
    ];
    std::fs::write(tmp.path().join("portia/audit-now.jsonl"), lines.join("\n") + "\n").unwrap();
    let v = json(&records(
        tmp.path(),
        &["--kind", "packages", "--days", "7", "--size", "20"],
    ));
    assert_eq!(v["total"], 3, "{v}");
    assert_eq!(v["entries"][0]["name"], "req�[2Juests");
    assert_eq!(v["entries"][1]["name"], "x-[secret]");
    assert_eq!(v["entries"][2]["outcome"], "deny:not-allowlisted");
    let v = json(&records(
        tmp.path(),
        &["--kind", "packages", "--days", "9", "--q", "OLD"],
    ));
    assert_eq!(v["total"], 1);
    // 繞過：以 q 逐字探測秘密 (套件名稱含秘密)，total 不變；沒有或格式不符的秘密清單一律拒絕
    for q in ["t", "top", "topsecret", "topsecretvalue", "TOPSECRETVALUE"] {
        let v = json(&records(tmp.path(), &["--kind", "packages", "--days", "7", "--q", q]));
        assert_eq!(v["total"], if q == "t" { 3 } else { 0 }, "{q} {v}");
    }
    let v = json(&records(
        tmp.path(),
        &["--kind", "packages", "--days", "7", "--q", "[secret]"],
    ));
    assert_eq!(v["total"], 1);
    assert_eq!(v["entries"][0]["name"], "x-[secret]");
    for (args, stdin) in [
        (&["--kind", "packages", "--days", "7"][..], Some("{\"secrets\":[]}")),
        (&["--kind", "packages", "--days", "7", "--secrets-stdin"], None),
        (
            &["--kind", "packages", "--days", "7", "--secrets-stdin"],
            Some("not json"),
        ),
        (
            &["--kind", "packages", "--days", "7", "--secrets-stdin"],
            Some("{\"secrets\":[1]}"),
        ),
    ] {
        let o = run(tmp.path(), args, stdin);
        assert_eq!(o.status.code(), Some(2), "{args:?} {stdin:?}");
        assert!(o.stdout.is_empty());
    }
    let v = json(&records(tmp.path(), &["--kind", "summary", "--days", "7"]));
    assert_eq!(v["summary"]["package_requests"], 3);
    assert!(v.get("prompts").is_none());
    for bad in [
        &["--kind", "prompts", "--days", "7"][..],
        &["--kind", "packages", "--days", "7", "--agent", "main"],
        &["--kind", "tools", "--days", "7", "--q", "a\u{202e}b"],
        &["--kind", "tools", "--days", "7", "--page", "1", "--page", "2"],
        &["--kind", "tools", "--days", "7", "--section", "prompts"],
    ] {
        let o = records(tmp.path(), bad);
        assert_eq!(o.status.code(), Some(2), "{bad:?}");
        assert!(o.stdout.is_empty(), "{bad:?}");
    }
}
