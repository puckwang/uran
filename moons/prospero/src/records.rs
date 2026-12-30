//! `prospero records`：逐筆輸出 (WebUI 的稽核頁)。篩選與分頁在這裡做，uran 只轉送一頁。
//!
//! ```text
//! prospero records --kind summary|tools|rejected|hosts|packages --days N
//!                  [--q TEXT] [--agent NAME] [--outcome failed|blocked|denied] [--page N] [--size 20|50|100] --secrets-stdin
//! ```
//!
//! - 不提供 prompt (只有 `uran audit --section prompts` 看得到)
//! - 參數嚴格：每個最多一次、數字只接受十進位 (不接受 `+`、前導 0、空白)、範圍外一律拒絕
//! - `--q`：最多 100 個字元，含控制、bidi、零寬等字元時拒絕；不分大小寫比對所有欄位
//! - `--agent`：agent 名稱規則 (`[a-z][a-z0-9-]{0,31}`)；網站 (只有來源 IP) 與套件沒有 agent，指定時拒絕
//! - `--outcome`：只要失敗 (tools、packages)、封鎖 (hosts) 或拒絕 (packages) 的；其他組合拒絕
//! - `--secrets-stdin` (必要)：stdin 一行 `{"secrets":[…]}` (uran 的 Masker 遮蔽的值)。每個欄位先把秘密換成
//!   `[secret]` 再比對 `--q`、`--agent` 與計算 `total`：不能以關鍵字逐字探測秘密 (讀不到或格式不符時拒絕)
//! - 輸出 JSON：`{"total":N,"entries":[…]}` (新到舊)，每個欄位清除危險字元並截斷

use serde_json::{Value, json};

use crate::report::{Report, Section, escape_json_output, has_unsafe, sanitize};
use crate::source::Data;
use crate::time::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Summary,
    Tools,
    Rejected,
    Hosts,
    Packages,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "summary" => Kind::Summary,
            "tools" => Kind::Tools,
            "rejected" => Kind::Rejected,
            "hosts" => Kind::Hosts,
            "packages" => Kind::Packages,
            _ => return None,
        })
    }

    fn has_agent(self) -> bool {
        matches!(self, Kind::Tools | Kind::Rejected)
    }
}

/// 只要這種結果的
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Failed,
    Blocked,
    Denied,
}

impl Outcome {
    fn parse(s: &str) -> Option<Outcome> {
        Some(match s {
            "failed" => Outcome::Failed,
            "blocked" => Outcome::Blocked,
            "denied" => Outcome::Denied,
            _ => return None,
        })
    }

    fn of(self, kind: Kind) -> bool {
        matches!(
            (kind, self),
            (Kind::Tools | Kind::Packages, Outcome::Failed)
                | (Kind::Hosts, Outcome::Blocked)
                | (Kind::Packages, Outcome::Denied)
        )
    }

    /// `outcome` 欄：`failed`、`failed:<原因>`、`blocked`、`deny:<原因>`
    fn matches(self, outcome: &str) -> bool {
        match self {
            Outcome::Failed => outcome == "failed" || outcome.starts_with("failed:"),
            Outcome::Blocked => outcome == "blocked",
            Outcome::Denied => outcome.starts_with("deny:"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub kind: Kind,
    pub days: u32,
    pub q: String,
    pub agent: String,
    pub outcome: Option<Outcome>,
    pub page: u32,
    pub size: u32,
    /// 秘密由 stdin 傳入 (必要；沒有時拒絕，不在未遮蔽的資料上比對)
    pub secrets_stdin: bool,
}

/// stdin 的秘密清單 (位元組上限)：約 1000 個給 agent 的 secret (各 4095 bytes) 也放得下
pub const MAX_SECRETS_INPUT: u64 = 8 * 1024 * 1024;
/// 遮蔽後的替代字串 (與 uran 的 Masker 相同)
pub const SECRET_MARK: &str = "[secret]";

/// 秘密的遮蔽：長的先換 (一個秘密包含另一個時不留下片段)
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Secrets(Vec<String>);

impl Secrets {
    pub fn new(mut list: Vec<String>) -> Self {
        list.retain(|s| !s.is_empty());
        list.sort_by_key(|s| std::cmp::Reverse(s.len()));
        list.dedup();
        Self(list)
    }

    /// stdin 的一行 `{"secrets":["…"]}`：只接受這個鍵、值都是字串；其他一律拒絕
    pub fn parse(input: &[u8]) -> Result<Self, String> {
        let bad = || "--secrets-stdin: expected one line {\"secrets\":[...]}".to_string();
        if input.len() as u64 > MAX_SECRETS_INPUT {
            return Err(bad());
        }
        let text = std::str::from_utf8(input).map_err(|_| bad())?;
        let line = text.strip_suffix('\n').unwrap_or(text);
        if line.contains('\n') {
            return Err(bad());
        }
        let v: Value = serde_json::from_str(line).map_err(|_| bad())?;
        let obj = v.as_object().filter(|o| o.len() == 1).ok_or_else(bad)?;
        let list = obj.get("secrets").and_then(Value::as_array).ok_or_else(bad)?;
        let secrets = list
            .iter()
            .map(|s| s.as_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(bad)?;
        Ok(Self::new(secrets))
    }

    pub fn mask(&self, s: &str) -> String {
        let mut out = s.to_string();
        for secret in &self.0 {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), SECRET_MARK);
            }
        }
        out
    }
}

pub const SIZES: [u32; 3] = [20, 50, 100];
const MAX_Q: usize = 100;
/// 每個欄位輸出的上限 (字元)
const MAX_FIELD: usize = 1000;

/// 十進位、無前導 0、在範圍內
fn number(v: &str, lo: u32, hi: u32) -> Option<u32> {
    let ok =
        !v.is_empty() && v.len() <= 5 && v.bytes().all(|b| b.is_ascii_digit()) && !(v.len() > 1 && v.starts_with('0'));
    let n: u32 = if ok { v.parse().ok()? } else { return None };
    (lo..=hi).contains(&n).then_some(n)
}

fn agent_ok(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut seen: Vec<&str> = Vec::new();
    let (mut kind, mut days) = (None, None);
    let mut r = Args {
        kind: Kind::Summary,
        days: 1,
        q: String::new(),
        agent: String::new(),
        outcome: None,
        page: 1,
        size: 50,
        secrets_stdin: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let flag = a.as_str();
        if !matches!(
            flag,
            "--kind" | "--days" | "--q" | "--agent" | "--outcome" | "--page" | "--size" | "--secrets-stdin"
        ) {
            return Err(format!("unknown argument {:?}", sanitize(flag, 40)));
        }
        if seen.contains(&flag) {
            return Err(format!("{flag} given twice"));
        }
        seen.push(flag);
        if flag == "--secrets-stdin" {
            r.secrets_stdin = true;
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let bad = || format!("invalid {flag}");
        match flag {
            "--kind" => kind = Some(Kind::parse(v).ok_or_else(bad)?),
            "--days" => days = Some(number(v, 1, 90).ok_or_else(bad)?),
            "--q" => {
                if v.chars().count() > MAX_Q || has_unsafe(v) {
                    return Err(bad());
                }
                r.q = v.clone();
            }
            "--agent" => {
                if !agent_ok(v) {
                    return Err(bad());
                }
                r.agent = v.clone();
            }
            "--outcome" => r.outcome = Some(Outcome::parse(v).ok_or_else(bad)?),
            "--page" => r.page = number(v, 1, 1000).ok_or_else(bad)?,
            _ => r.size = number(v, 20, 100).filter(|n| SIZES.contains(n)).ok_or_else(bad)?,
        }
    }
    r.kind = kind.ok_or("--kind is required")?;
    r.days = days.ok_or("--days is required")?;
    if !r.secrets_stdin {
        return Err("--secrets-stdin is required (keywords are matched only after masking)".into());
    }
    if !r.agent.is_empty() && !r.kind.has_agent() {
        return Err("--agent is only for tools and rejected (hosts have only the source IP)".into());
    }
    if r.outcome.is_some_and(|o| !o.of(r.kind)) {
        return Err("--outcome does not apply to this --kind".into());
    }
    Ok(r)
}

/// 查詢區間：現在往前 `days` × 24 小時
pub fn range(days: u32, now_ms: i64) -> Range {
    Range {
        start_ms: now_ms - i64::from(days) * 86_400_000,
        end_ms: now_ms + 1,
    }
}

struct Row {
    ms: i64,
    agent: String,
    name: String,
    group: String,
    detail: String,
    outcome: String,
}

fn rows(d: &Data, kind: Kind) -> Vec<Row> {
    let mut out: Vec<Row> = match kind {
        Kind::Summary => Vec::new(),
        Kind::Tools => d
            .tools
            .iter()
            .map(|t| Row {
                ms: t.ms,
                agent: t.project.clone(),
                name: t.tool.clone(),
                group: String::new(),
                detail: t.input.clone().unwrap_or_default(),
                outcome: match t.success {
                    Some(true) => "ok".into(),
                    Some(false) => "failed".into(),
                    None => String::new(),
                },
            })
            .collect(),
        Kind::Rejected => d
            .rejections
            .iter()
            .map(|r| Row {
                ms: r.ms,
                agent: r.project.clone(),
                name: r.tool.clone(),
                group: String::new(),
                detail: r.input.clone().unwrap_or_default(),
                outcome: r.source.clone(),
            })
            .collect(),
        Kind::Hosts => d
            .egress
            .iter()
            .map(|e| Row {
                ms: e.ms,
                agent: e.client.clone(),
                name: e.host.clone(),
                group: e.method.clone(),
                detail: e.bytes.to_string(),
                outcome: if e.allowed { "allowed" } else { "blocked" }.into(),
            })
            .collect(),
        Kind::Packages => d
            .packages
            .iter()
            .map(|p| Row {
                ms: p.ms,
                agent: p.client.clone().unwrap_or_default(),
                name: p.package.clone(),
                group: p.ecosystem.clone(),
                detail: format!("{} {}", p.kind, p.version.as_deref().unwrap_or("-")),
                outcome: match (p.allowed, p.failed) {
                    (false, _) => format!("deny:{}", p.reason),
                    (true, true) => format!("failed:{}", failure(&p.reason)),
                    (true, false) => "allow".into(),
                },
            })
            .collect(),
    };
    // 新到舊 (同時間保持來源的順序)
    out.sort_by_key(|r| std::cmp::Reverse(r.ms));
    out
}

/// 放行的請求失敗的原因；上游直接回 4xx 時 Portia 的 reason 仍是放行的原因，改寫成 `upstream-status`
fn failure(reason: &str) -> &str {
    match reason {
        "allowlisted" | "record-mode" | "learn-mode" | "not-package-scoped" | "unattributed-request" => {
            "upstream-status"
        }
        r => r,
    }
}

/// 每個欄位遮蔽秘密 (比對與輸出都只用遮蔽後的值)
fn masked(r: Row, s: &Secrets) -> Row {
    Row {
        ms: r.ms,
        agent: s.mask(&r.agent),
        name: s.mask(&r.name),
        group: s.mask(&r.group),
        detail: s.mask(&r.detail),
        outcome: s.mask(&r.outcome),
    }
}

fn matches(r: &Row, a: &Args) -> bool {
    if a.kind.has_agent() && !a.agent.is_empty() && r.agent != a.agent {
        return false;
    }
    if a.outcome.is_some_and(|o| !o.matches(&r.outcome)) {
        return false;
    }
    if a.q.is_empty() {
        return true;
    }
    let q = a.q.to_lowercase();
    [&r.agent, &r.name, &r.group, &r.detail, &r.outcome]
        .iter()
        .any(|f| f.to_lowercase().contains(&q))
}

/// 一頁的 JSON (未跳脫)。篩選、`total` 與輸出都基於遮蔽後的欄位。
pub fn page(d: &Data, a: &Args, secrets: &Secrets, range: Range) -> Value {
    if a.kind == Kind::Summary {
        let r = Report {
            range,
            offset_s: 0,
            limit: 1,
        };
        return r.json(d, &[Section::Summary]);
    }
    let all: Vec<Row> = rows(d, a.kind)
        .into_iter()
        .map(|r| masked(r, secrets))
        .filter(|r| matches(r, a))
        .collect();
    let skip = (a.page as usize - 1) * a.size as usize;
    let entries: Vec<Value> = all
        .iter()
        .skip(skip)
        .take(a.size as usize)
        .map(|r| {
            json!({
                "ms": r.ms,
                "agent": sanitize(&r.agent, 64),
                "name": sanitize(&r.name, 300),
                "group": sanitize(&r.group, 32),
                "detail": sanitize(&r.detail, MAX_FIELD),
                "outcome": sanitize(&r.outcome, 120),
            })
        })
        .collect();
    json!({"total": all.len(), "entries": entries})
}

/// 輸出用的字串 (JSON，危險字元改寫為 `\uXXXX`)
pub fn render(d: &Data, a: &Args, secrets: &Secrets, range: Range) -> String {
    escape_json_output(&page(d, a, secrets, range).to_string()) + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::is_unsafe;
    use crate::source::{Egress, Package, ToolCall};

    const NONE: Secrets = Secrets(Vec::new());

    /// `--secrets-stdin` 之外的參數 (必要的旗標由這裡加上)
    fn args(v: &[&str]) -> Result<Args, String> {
        let mut all: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        all.push("--secrets-stdin".into());
        parse(&all)
    }

    #[test]
    fn secrets_are_required_and_strict() {
        let raw = |v: &[&str]| parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        // 沒有 --secrets-stdin：拒絕 (不在未遮蔽的資料上比對)
        assert!(raw(&["--kind", "tools", "--days", "7"]).is_err());
        assert!(raw(&["--kind", "tools", "--days", "7", "--secrets-stdin", "--secrets-stdin"]).is_err());
        assert!(raw(&["--secrets-stdin", "--kind", "tools", "--days", "7"]).is_ok());
        let s = Secrets::parse(b"{\"secrets\":[\"short\",\"\",\"longer-secret\",\"short\"]}\n").unwrap();
        assert_eq!(s, Secrets(vec!["longer-secret".into(), "short".into()]));
        assert_eq!(Secrets::parse(b"{\"secrets\":[]}").unwrap(), NONE);
        for bad in [
            &b""[..],
            b"\n",
            b"{}",
            b"[]",
            b"{\"secrets\":\"x\"}",
            b"{\"secrets\":[1]}",
            b"{\"secrets\":[],\"extra\":1}",
            b"{\"Secrets\":[]}",
            b"{\"secrets\":[]}\n{\"secrets\":[]}",
            b"{\"secrets\":[\"\xff\"]}",
        ] {
            assert!(Secrets::parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        let big = format!("{{\"secrets\":[\"{}\"]}}", "a".repeat(MAX_SECRETS_INPUT as usize));
        assert!(Secrets::parse(big.as_bytes()).is_err());
        // 一個秘密包含另一個：長的先換，不留下片段
        let s = Secrets::new(vec!["abcdef".into(), "abcdefghij".into()]);
        assert_eq!(s.mask("x abcdefghij y abcdef"), "x [secret] y [secret]");
    }

    /// 繞過：以 `--q` 逐字探測秘密的前綴 (total 不變)，或以 `--agent` 比對秘密
    #[test]
    fn keywords_cannot_probe_secrets() {
        let mut d = data();
        d.tools[0].input = Some("curl -H 'Authorization: ghp_SuperSecret123' https://x".into());
        d.tools[1].project = "ghp_SuperSecret123".into();
        d.egress[0].host = "ghp_SuperSecret123.test:443".into();
        let s = Secrets::new(vec!["ghp_SuperSecret123".into()]);
        let total = |kind: &str, q: &str| {
            page(&d, &args(&["--kind", kind, "--days", "1", "--q", q]).unwrap(), &s, ALL)["total"].clone()
        };
        for prefix in [
            "g",
            "gh",
            "ghp_",
            "ghp_S",
            "ghp_Super",
            "ghp_SuperSecret12",
            "ghp_SuperSecret123",
        ] {
            // 一般的字母 (g) 也可能出現在其他欄位：比較有秘密與沒有秘密的資料
            let mut clean = data();
            clean.tools[0].input = Some("curl -H 'Authorization: [secret]' https://x".into());
            clean.tools[1].project = "[secret]".into();
            clean.egress[0].host = "[secret].test:443".into();
            for kind in ["tools", "hosts"] {
                let expected = page(
                    &clean,
                    &args(&["--kind", kind, "--days", "1", "--q", prefix]).unwrap(),
                    &NONE,
                    ALL,
                )["total"]
                    .clone();
                assert_eq!(total(kind, prefix), expected, "{kind} {prefix}");
            }
        }
        assert_eq!(total("tools", "ghp_SuperSecret123"), 0);
        assert_eq!(total("tools", "GHP_SUPERSECRET"), 0);
        assert_eq!(total("tools", "Secret123"), 0);
        // 遮蔽後的文字可以搜尋
        assert_eq!(total("tools", "[secret]"), 2);
        assert_eq!(total("hosts", "[secret]"), 1);
        // 輸出也是遮蔽後的
        let p = page(&d, &args(&["--kind", "tools", "--days", "1"]).unwrap(), &s, ALL);
        assert!(!p.to_string().contains("SuperSecret"), "{p}");
    }

    #[test]
    fn arguments_are_strict() {
        let a = args(&[
            "--kind", "tools", "--days", "7", "--q", "git", "--agent", "main", "--page", "2", "--size", "20",
        ])
        .unwrap();
        assert_eq!(
            a,
            Args {
                kind: Kind::Tools,
                days: 7,
                q: "git".into(),
                agent: "main".into(),
                outcome: None,
                page: 2,
                size: 20,
                secrets_stdin: true
            }
        );
        assert_eq!(args(&["--kind", "hosts", "--days", "90"]).unwrap().size, 50);
        for bad in [
            &["--days", "7"][..],
            &["--kind", "tools"],
            // prompt 不提供
            &["--kind", "prompts", "--days", "7"],
            &["--kind", "Tools", "--days", "7"],
            &["--kind", "tools", "--days", "0"],
            &["--kind", "tools", "--days", "91"],
            &["--kind", "tools", "--days", "07"],
            &["--kind", "tools", "--days", "+7"],
            &["--kind", "tools", "--days", " 7"],
            &["--kind", "tools", "--days", "7.0"],
            &["--kind", "tools", "--days", "-1"],
            &["--kind", "tools", "--days", "99999999999"],
            &["--kind", "tools", "--days", "7", "--days", "8"],
            &["--kind", "tools", "--kind", "hosts", "--days", "7"],
            &["--kind", "tools", "--days", "7", "--page", "0"],
            &["--kind", "tools", "--days", "7", "--page", "1001"],
            &["--kind", "tools", "--days", "7", "--size", "21"],
            &["--kind", "tools", "--days", "7", "--size", "1000"],
            &["--kind", "tools", "--days", "7", "--size", "050"],
            // 控制字元、bidi、零寬、過長
            &["--kind", "tools", "--days", "7", "--q", "a\u{1b}[2Jb"],
            &["--kind", "tools", "--days", "7", "--q", "a\u{202e}b"],
            &["--kind", "tools", "--days", "7", "--q", "a\u{200b}b"],
            &["--kind", "tools", "--days", "7", "--q", "a\nb"],
            &["--kind", "tools", "--days", "7", "--q", "a\u{fe0f}"],
            &["--kind", "tools", "--days", "7", "--q", "\u{26a0}\u{fe0f}\u{fe0f}"],
            &["--kind", "tools", "--days", "7", "--agent", "Main"],
            &["--kind", "tools", "--days", "7", "--agent", "../etc"],
            &["--kind", "tools", "--days", "7", "--agent", ""],
            &["--kind", "tools", "--days", "7", "--agent", "--q"],
            // 網站只有來源 IP、套件沒有來源：不能依 agent 篩選
            &["--kind", "hosts", "--days", "7", "--agent", "main"],
            &["--kind", "packages", "--days", "7", "--agent", "main"],
            // 結果：只收這種紀錄有的，完全相等
            &["--kind", "tools", "--days", "7", "--outcome", "blocked"],
            &["--kind", "hosts", "--days", "7", "--outcome", "failed"],
            &["--kind", "packages", "--days", "7", "--outcome", "blocked"],
            &["--kind", "rejected", "--days", "7", "--outcome", "failed"],
            &["--kind", "summary", "--days", "7", "--outcome", "failed"],
            &["--kind", "tools", "--days", "7", "--outcome", "Failed"],
            &["--kind", "tools", "--days", "7", "--outcome", ""],
            &[
                "--kind",
                "tools",
                "--days",
                "7",
                "--outcome",
                "failed",
                "--outcome",
                "failed",
            ],
            &["--kind", "tools", "--days", "7", "--limit", "10"],
            &["--kind", "tools", "--days", "7", "--json"],
            &["--kind", "tools", "--days"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
        let long = "字".repeat(101);
        assert!(args(&["--kind", "tools", "--days", "7", "--q", &long]).is_err());
        assert!(args(&["--kind", "tools", "--days", "7", "--q", &long[3..]]).is_ok());
    }

    fn data() -> Data {
        let mut d = Data::default();
        for (i, (proj, tool, ok)) in [
            ("main", "Bash", true),
            ("auto-1", "Read", false),
            ("main", "Edit", true),
        ]
        .into_iter()
        .enumerate()
        {
            d.tools.push(ToolCall {
                ms: 1000 + i as i64,
                session: "s".into(),
                project: proj.into(),
                tool: tool.into(),
                success: Some(ok),
                input: Some(format!("input {i}\u{1b}[2J")),
            });
        }
        for i in 0..45 {
            d.egress.push(Egress {
                ms: 2000 + i,
                client: "172.19.0.5".into(),
                allowed: i % 3 != 0,
                result: "TCP_TUNNEL/200".into(),
                bytes: 10,
                method: "CONNECT".into(),
                host: format!("h{i}.test:443"),
            });
        }
        d.packages.push(Package {
            ms: 3000,
            ecosystem: "npm".into(),
            package: "left-pad".into(),
            version: Some("1.3.0".into()),
            kind: "download".into(),
            allowed: false,
            failed: false,
            reason: "not-allowlisted".into(),
            client: None,
        });
        d
    }

    const ALL: Range = Range {
        start_ms: i64::MIN,
        end_ms: i64::MAX,
    };

    /// 結果與其他條件一起篩選；數字與 `summary` 相同
    #[test]
    fn outcomes_are_exact() {
        let mut d = data();
        // 放行但上游失敗的，與名稱裡有 failed 的 (不能只比對文字)
        for (name, allowed, failed) in [("a", true, true), ("failed", true, false)] {
            d.packages.push(Package {
                ms: 3001,
                ecosystem: "npm".into(),
                package: name.into(),
                version: None,
                kind: "download".into(),
                allowed,
                failed,
                reason: "allowlisted".into(),
                client: None,
            });
        }
        let total = |v: &[&str]| {
            let a: Vec<&str> = [&["--days", "1", "--kind"], v].concat();
            page(&d, &args(&a).unwrap(), &NONE, ALL)["total"].as_u64().unwrap()
        };
        assert_eq!(total(&["tools", "--outcome", "failed"]), 1);
        assert_eq!(total(&["tools", "--outcome", "failed", "--agent", "main"]), 0);
        assert_eq!(total(&["hosts", "--outcome", "blocked"]), 15);
        assert_eq!(total(&["hosts", "--outcome", "blocked", "--q", "h3."]), 1);
        assert_eq!(total(&["packages", "--outcome", "denied"]), 1);
        assert_eq!(total(&["packages", "--outcome", "failed"]), 1);
        let s = page(&d, &args(&["--kind", "summary", "--days", "1"]).unwrap(), &NONE, ALL);
        assert_eq!(s["summary"]["egress_blocked"], 15);
        assert_eq!(s["summary"]["tool_failures"], 1);
        assert_eq!(s["summary"]["package_denied"], 1);
    }

    #[test]
    fn pages_filters_and_order_are_exact() {
        let d = data();
        let a = |v: &[&str]| args(v).unwrap();
        let p = page(&d, &a(&["--kind", "tools", "--days", "1"]), &NONE, ALL);
        assert_eq!(p["total"], 3);
        // 新到舊、控制字元換成 �
        assert_eq!(p["entries"][0]["name"], "Edit");
        assert_eq!(p["entries"][0]["detail"], "input 2�[2J");
        assert_eq!(p["entries"][1]["outcome"], "failed");
        let p = page(
            &d,
            &a(&["--kind", "tools", "--days", "1", "--agent", "main"]),
            &NONE,
            ALL,
        );
        assert_eq!(p["total"], 2);
        // agent 完全相等：前綴不算
        let p = page(
            &d,
            &a(&["--kind", "tools", "--days", "1", "--agent", "mai"]),
            &NONE,
            ALL,
        );
        assert_eq!(p["total"], 0);
        // 關鍵字不分大小寫
        let p = page(&d, &a(&["--kind", "tools", "--days", "1", "--q", "BASH"]), &NONE, ALL);
        assert_eq!(p["total"], 1);
        // 45 筆網站，每頁 20：第 3 頁 5 筆 (h4..h0)
        let p = page(
            &d,
            &a(&["--kind", "hosts", "--days", "1", "--page", "3", "--size", "20"]),
            &NONE,
            ALL,
        );
        assert_eq!(p["total"], 45);
        let e = p["entries"].as_array().unwrap();
        assert_eq!(e.len(), 5);
        assert_eq!(
            (e[0]["name"].as_str(), e[4]["name"].as_str()),
            (Some("h4.test:443"), Some("h0.test:443"))
        );
        // 封鎖的：i % 3 == 0 → 15 筆
        let p = page(
            &d,
            &a(&["--kind", "hosts", "--days", "1", "--q", "blocked"]),
            &NONE,
            ALL,
        );
        assert_eq!(p["total"], 15);
        assert_eq!(
            page(
                &d,
                &a(&["--kind", "hosts", "--days", "1", "--page", "4", "--size", "20"]),
                &NONE,
                ALL
            )["entries"],
            json!([])
        );
        let p = page(&d, &a(&["--kind", "packages", "--days", "1"]), &NONE, ALL);
        assert_eq!(
            p["entries"][0],
            json!({"ms": 3000, "agent": "", "name": "left-pad", "group": "npm", "detail": "download 1.3.0", "outcome": "deny:not-allowlisted"})
        );
        let s = page(&d, &a(&["--kind", "summary", "--days", "1"]), &NONE, ALL);
        assert_eq!(s["summary"]["tool_calls"], 3);
        assert_eq!(s["summary"]["egress_blocked"], 15);
        assert!(s.get("prompts").is_none());
    }

    /// emoji (含 U+FE0F) 可以當關鍵字，結果原樣顯示
    #[test]
    fn emoji_can_be_searched_and_shown() {
        let mut d = data();
        d.tools[0].input = Some("echo \u{26a0}\u{fe0f} done".into());
        let a = args(&["--kind", "tools", "--days", "1", "--q", "\u{26a0}\u{fe0f}"]).unwrap();
        let v: Value = serde_json::from_str(&render(&d, &a, &NONE, ALL)).unwrap();
        assert_eq!(v["total"], 1, "{v}");
        assert_eq!(v["entries"][0]["detail"], "echo \u{26a0}\u{fe0f} done");
    }

    #[test]
    fn output_has_no_raw_unsafe_characters() {
        let mut d = data();
        d.tools[0].input = Some("x\u{202e}y\u{9b}".into());
        let out = render(&d, &args(&["--kind", "tools", "--days", "1"]).unwrap(), &NONE, ALL);
        assert!(!out.chars().any(|c| is_unsafe(c) && c != '\n'), "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["entries"][2]["detail"], "x�y�");
    }

    #[test]
    fn range_is_the_last_days_times_24_hours() {
        let r = range(7, 1_000_000_000_000);
        assert_eq!(r.start_ms, 1_000_000_000_000 - 604_800_000);
        assert!(r.contains(1_000_000_000_000) && !r.contains(r.start_ms - 1));
    }

    /// 放行但失敗的套件請求看得到原因與 Environment；原因照樣遮蔽、清除控制字元
    #[test]
    fn failed_package_requests_show_the_reason() {
        let line = |status: u16, complete: bool, reason: &str| {
            json!({"ts": "2026-10-28T01:23:45Z", "ecosystem": "npm", "kind": "download", "package": "react",
                "version": "19.0.0", "decision": "allow", "reason": reason, "status": status,
                "complete": complete, "client_name": "web"})
            .to_string()
        };
        for (l, want) in [
            (line(200, true, "allowlisted"), "allow"),
            (line(304, true, "allowlisted"), "allow"),
            (line(502, true, "upstream-auth-failed"), "failed:upstream-auth-failed"),
            (line(404, true, "allowlisted"), "failed:upstream-status"),
            (line(200, false, "stream-interrupted"), "failed:stream-interrupted"),
        ] {
            let mut d = Data::default();
            d.packages.push(crate::source::parse_portia_line(&l).unwrap());
            let r = rows(&d, Kind::Packages).remove(0);
            assert_eq!(
                (r.agent.as_str(), r.detail.as_str(), r.outcome.as_str()),
                ("web", "download 19.0.0", want)
            );
        }
    }
}
