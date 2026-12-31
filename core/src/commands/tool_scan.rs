//! 呼叫工具前的掃描 ([`crate::tool_scan`])：hook 的 op、寫到 GitLab 與 GitHub 前的檢查、`uran scan` 與 WebUI 的規則。

use serde::Deserialize;
use serde_json::{Value, json};
use uran_web_proto::text::Username;
use uran_web_proto::tool_scan::{
    MAX_RULES, ScanAction, ScanRemove, ScanSave, ScanSource, ScanTool, ScanTried, ScanTry,
};

use super::daemon::{Env, payload_hash};
use super::web::{self, Masker, OpResult, audit_first, load_cfg, to_value, write_lock};
use super::{Context, policy, result_scan};
use crate::cli::ScanCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::Home;
use crate::sanitize::terminal_safe;
use crate::tasks::Store;
use crate::tool_scan::results::{Group, ResultScan};
use crate::tool_scan::{Part, Report, Rule, ToolScanConfig, scan, try_text};

/// 一次最多幾段、合計幾個 bytes (hook 的內容分段送；miranda 的 body 上限 256 KiB)
pub(super) const MAX_PARTS: usize = 200;
pub(super) const MAX_BYTES: usize = 512 * 1024;
pub(super) const MAX_NAME: usize = 200;
/// 通知的 `kind`，也是使用者核准的動作
pub const ACTION: &str = "tool scan";
pub(super) const NOTICE: &str = "tool_scan";
/// 每個 Agent 每分鐘最多幾則：反覆重試不會擠掉其他通知
pub(super) const NOTICES_PER_MINUTE: i64 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Args {
    /// 工具的名稱 (`Bash`、`WebFetch`、`mcp__…`)
    tool: String,
    /// 這次呼叫的 id：對到權限詢問 ([`super::chat::scan_asked`])
    #[serde(default)]
    tool_use_id: String,
    parts: Vec<Part>,
    /// hook 自己決定要詢問的原因 (太長、指令讀 git 記錄的作者)；沒有 `parts`
    #[serde(default)]
    why: Option<String>,
}

/// `tool_scan`：hook 在工具執行前送來的內容。回 `{"action": "block"|"ask"|"notify"|null, "message": …}`
pub fn op(store: &Store, env: &Env, (agent, session): (&str, &str), source: Option<&str>, a: Args) -> Result<Value> {
    let bytes: usize = a.parts.iter().map(|p| p.text.len()).sum();
    if a.parts.is_empty() != a.why.is_some()
        || a.tool_use_id.len() > MAX_NAME
        || a.parts.len() > MAX_PARTS
        || bytes > MAX_BYTES
        || a.parts
            .iter()
            .any(|p| p.name.len() > MAX_NAME || p.line == 0 || p.column == 0)
        || !valid_tool(&a.tool)
    {
        return Err(Error::new("invalid content to check"));
    }
    let cfg = env.strict_config()?;
    env.request_environment(&cfg, agent, source)?;
    if let Some(why) = &a.why {
        let why = shown_name(why);
        audit(env, agent, &a.tool, ScanAction::Ask, json!([{"at": why}]), "");
        super::chat::scan_asked(agent, session, &a.tool, &a.tool_use_id, &why);
        return Ok(json!({"action": "ask", "message": why}));
    }
    let parts: Vec<Part> = a
        .parts
        .into_iter()
        .map(|p| Part {
            name: shown_name(&p.name),
            ..p
        })
        .collect();
    let r = scan(&cfg.tool_scan, agent, cfg.agents.contains_key(agent), &parts)?;
    // 讀到疑似指示的對話：連到外部的要使用者核准，除非規則已經擋下或詢問
    if r.action().is_none_or(|a| a == ScanAction::Notify)
        && result_scan::goes_out(&parts)
        && let Some(why) = result_scan::held(store, agent, session)
    {
        let why = held_message(&why);
        audit(env, agent, &a.tool, ScanAction::Ask, json!([{"at": why}]), "");
        super::chat::scan_asked(agent, session, &a.tool, &a.tool_use_id, &why);
        return Ok(json!({"action": "ask", "message": why}));
    }
    let Some(action) = r.action() else {
        return Ok(json!({"action": null}));
    };
    record(store, env, agent, &a.tool, action, &r);
    if action == ScanAction::Ask {
        super::chat::scan_asked(agent, session, &a.tool, &a.tool_use_id, &r.places());
    }
    Ok(json!({"action": action, "message": message(action, &r)}))
}

pub(super) fn valid_tool(t: &str) -> bool {
    (1..=128).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic())
}

/// 位置的名稱是檔案路徑或參數名稱，由容器送來
pub(super) fn shown_name(s: &str) -> String {
    crate::approval_text::one_line(s, 120)
}

/// 給 Agent 的說明：哪一條規則、在哪裡、怎麼做；不含命中的內容
fn message(action: ScanAction, r: &Report) -> String {
    match action {
        ScanAction::Block => format!(
            "uran: blocked by {}. Remove it and use a generic value. Do not encode or split it. If it is needed, ask the user to change the rule.",
            r.places()
        ),
        ScanAction::Ask => format!("uran: needs the user's approval because of {}", r.places()),
        ScanAction::Notify => format!("uran: the user is notified because of {}", r.places()),
    }
}

fn held_message(why: &str) -> String {
    format!("uran: needs the user's approval because {why}")
}

/// 通知與稽核。擋下的結果不因為記錄失敗而改變；要核准的由核准的卡片告訴使用者
fn record(store: &Store, env: &Env, agent: &str, tool: &str, action: ScanAction, r: &Report) {
    let excerpt = super::chat::mask().field(&r.excerpt);
    let verb = match action {
        ScanAction::Block => "blocked",
        ScanAction::Ask => "asked about",
        ScanAction::Notify => "noticed",
    };
    if action != ScanAction::Ask {
        let since = crate::time::now_ms() - 60_000;
        let text = format!("{agent}: scan {verb} {tool}: {}: {excerpt}", r.places());
        let kept = store
            .notices_starting(agent, NOTICE, "", since)
            .is_ok_and(|n| n < NOTICES_PER_MINUTE);
        if kept && let Err(e) = store.notice_add(agent, NOTICE, &text, None) {
            dlog!("notice: {}", terminal_safe(&e.0));
        }
    }
    let hits: Vec<_> = r
        .found
        .iter()
        .map(|f| json!({"rule": f.rule, "action": f.action, "at": f.at}))
        .collect();
    audit(env, agent, tool, action, json!(hits), &excerpt);
}

fn audit(env: &Env, agent: &str, tool: &str, action: ScanAction, hits: Value, excerpt: &str) {
    if let Some(home) = env.home.as_ref()
        && let Ok(a) = crate::audit::Audit::open_host(&home.root)
    {
        a.record(
            "tool_scan",
            json!({"agent": agent, "tool": tool, "action": action, "hits": hits, "text": excerpt}),
        );
    }
}

/// 文字會寫到 GitLab、GitHub 的 op
const POSTS: &[&str] = &[
    "comment",
    "comment_on",
    "review",
    "create_mr",
    "propose_reply",
    "draft_issue",
];

/// 這些本來就由使用者看過全文才送出：要詢問的改為通知，不必決定兩次
const REVIEWED: &[&str] = &["propose_reply", "draft_issue"];

/// 掃描的核准以內容比對 ([`check_text`])，重送時帶的編號不能再交給 op 自己的關卡 (會當成那一關已經核准)
pub fn take_approval(store: &Store, agent: &str, op: &str, args: &mut Value) -> Result<()> {
    let id = args.get("approval_id").and_then(Value::as_i64);
    if (POSTS.contains(&op) || result_scan::is_outward(op))
        && let Some(id) = id
        && let Some(a) = store.approval(id)?
        && a.action == ACTION
    {
        if a.agent != agent {
            return Err(Error::new(format!("approval {id} belongs to another agent")));
        }
        if let Some(o) = args.as_object_mut() {
            o.remove("approval_id");
        }
    }
    Ok(())
}

/// 寫到 GitLab、GitHub 前的檢查
pub enum Gate {
    /// 可以做。`held`：讀到疑似指示的對話，使用者核准的這一次 ([`once`])
    Go { held: Option<i64> },
    /// 等使用者核准：先回給 Agent 的
    Wait(Value),
}

/// 核准只給一次：呼叫的參數沒有要 push 的 commit，再 push 就是別的內容。沒做成的放回去
pub fn once(store: &Store, held: Option<i64>, act: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let Some(id) = held else { return act() };
    if !store.take_approval(id)? {
        return Err(Error::new("the approval was used or has expired; call this tool again"));
    }
    let done = act();
    if done.as_ref().map_or(true, |v| v.get("pending_approval").is_some()) {
        store.untake_approval(id)?;
    }
    done
}

/// 寫到 GitLab、GitHub 前
pub fn check_post(store: &Store, env: &Env, (agent, session): (&str, &str), op: &str, args: &Value) -> Result<Gate> {
    let go = Ok(Gate::Go { held: None });
    let posts = POSTS.contains(&op);
    if !posts && !result_scan::is_outward(op) {
        return go;
    }
    let mut args = args.clone();
    // 同一份內容帶著別的關卡的核准重送時，沿用這裡已核准的
    if let Some(o) = args.as_object_mut() {
        o.remove("approval_id");
        o.remove("confirm");
    }
    let mut parts = Vec::new();
    strings(&args, "", &mut parts);
    if posts && let Some(wait) = check_text(store, env, agent, op, &args, parts.clone())? {
        return Ok(Gate::Wait(wait));
    }
    if REVIEWED.contains(&op) {
        return go;
    }
    let Some(why) = result_scan::held(store, agent, session) else {
        return go;
    };
    let summary = |full: &str| crate::approval_text::held(agent, op, &why, full);
    let (id, approved) = approval(store, env, agent, (op, "held"), &args, &parts, summary)?;
    if approved {
        return Ok(Gate::Go { held: Some(id) });
    }
    Ok(Gate::Wait(json!({"pending_approval": id, "message": format!(
        "{}; nothing was done. When approval_status {id} is approved, call this tool again with exactly the same arguments",
        held_message(&why)
    )})))
}

/// 請使用者核准這份內容：編號，與是不是已經核准
fn approval(
    store: &Store,
    env: &Env,
    agent: &str,
    (op, why): (&str, &str),
    bound: &Value,
    parts: &[Part],
    summary: impl Fn(&str) -> String,
) -> Result<(i64, bool)> {
    let hash = payload_hash(
        &json!({"op": ACTION, "of": op, "why": why, "agent": agent, "args": bound,
        "text": parts.iter().map(|p| &p.text).collect::<Vec<_>>()}),
    );
    let full = parts
        .iter()
        .map(|p| format!("{}:\n{}", p.name, p.text))
        .collect::<Vec<_>>()
        .join("\n\n");
    let id = env.request_approval_of(store, 0, agent, ACTION, &hash, &summary(&full), "", &full)?;
    let done = store.approval(id)?.is_some_and(|a| a.status == "approved");
    Ok((id, done))
}

/// uran 自己組成的文字 (由 commit 產生的 MR 描述)
pub fn check_text(
    store: &Store,
    env: &Env,
    agent: &str,
    op: &str,
    bound: &Value,
    parts: Vec<Part>,
) -> Result<Option<Value>> {
    let cfg = env.strict_config()?;
    let r = scan(&cfg.tool_scan, agent, cfg.agents.contains_key(agent), &parts)?;
    let Some(action) = r.action() else {
        return Ok(None);
    };
    let action = if action == ScanAction::Ask && REVIEWED.contains(&op) {
        ScanAction::Notify
    } else {
        action
    };
    match action {
        ScanAction::Notify => {
            record(store, env, agent, op, action, &r);
            Ok(None)
        }
        ScanAction::Block => {
            record(store, env, agent, op, action, &r);
            Err(Error::new(message(action, &r)))
        }
        ScanAction::Ask => {
            let summary = |full: &str| crate::approval_text::tool_scan(agent, op, &r.places(), full);
            // 規則核准的是這份內容：到期前重送都可以
            let (ap, approved) = approval(store, env, agent, (op, "rule"), bound, &parts, summary)?;
            if approved {
                return Ok(None);
            }
            record(store, env, agent, op, action, &r);
            Ok(Some(json!({"pending_approval": ap, "message": format!(
                "{}; it was not sent. When approval_status {ap} is approved, call this tool again with exactly the same arguments",
                message(action, &r)
            )})))
        }
    }
}

/// 參數中的每個字串；名稱是它的路徑 (`comments.0.body`)
fn strings(v: &Value, at: &str, out: &mut Vec<Part>) {
    // key 由 Agent 寫，會顯示在核准摘要：只留參數名稱會有的字元
    let inner = |k: &str| {
        let k: String = k
            .chars()
            .take(40)
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '?' })
            .collect();
        if at.is_empty() { k } else { format!("{at}.{k}") }
    };
    match v {
        Value::String(s) => out.push(Part::new(ScanTool::Posts, at, s.as_str())),
        Value::Array(l) => l
            .iter()
            .enumerate()
            .for_each(|(i, v)| strings(v, &inner(&i.to_string()), out)),
        Value::Object(m) => m.iter().for_each(|(k, v)| strings(v, &inner(k), out)),
        _ => {}
    }
}

/// 容器內的標記檔內容：要檢查的工具類別 (沒有規則的名稱與值)；不用檢查時為 `None`
pub fn marker(cfg: &Config) -> Option<String> {
    let mut on = cfg.tool_scan.tools_on();
    // 讀到疑似指示後要詢問的 ([`result_scan::goes_out`])
    if result_scan::holds(cfg) {
        for t in [ScanTool::Commands, ScanTool::Web, ScanTool::Mcp] {
            if !on.contains(&t) {
                on.push(t);
            }
        }
    }
    (!on.is_empty()).then(|| on.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(" "))
}

/// 設定存檔後：讓容器內的 hook 立即開始或停止。寫不進去時由 daemon 再試
fn apply_now(home: &Home, cfg: &Config) {
    if let Err(e) = super::env_secret_files::mark_all(home, cfg) {
        eprintln!("[uran] warning: {}", terminal_safe(&e.0));
    }
}

// ---------------------------------------------------------------- 規則的修改 (CLI 與 WebUI 共用)

/// 新增 (`old` 為 `None`) 或修改；改名時 `old` 是原本的名稱
fn put(cfg: &Config, old: Option<&str>, name: &str, rule: Rule) -> Result<Config> {
    let mut new = cfg.clone();
    let rules = &mut new.tool_scan.rules;
    if let Some(o) = old
        && rules.remove(o).is_none()
    {
        return Err(Error::new(format!("no scan rule {o:?}")));
    }
    if rules.contains_key(name) {
        return Err(Error::new(format!("the scan rule {name:?} already exists")));
    }
    if rules.len() >= MAX_RULES {
        return Err(Error::new(format!("at most {MAX_RULES} scan rules")));
    }
    let known = old
        .and_then(|o| cfg.tool_scan.rules.get(o))
        .map_or(&[][..], |r| &r.agents);
    if let Some(a) = rule
        .agents
        .iter()
        .find(|a| !cfg.agents.contains_key(*a) && !known.contains(a))
    {
        return Err(Error::new(format!("no agent {a:?}")));
    }
    rules.insert(name.to_string(), rule);
    new.tool_scan.check()?;
    Ok(new)
}

fn remove(cfg: &Config, name: &str) -> Result<Config> {
    let mut new = cfg.clone();
    match new.tool_scan.rules.remove(name) {
        Some(_) => Ok(new),
        None => Err(Error::new(format!("no scan rule {name:?}"))),
    }
}

/// 稽核：只寫名稱與改了哪些，不寫比對的內容
fn event(op: &str, name: &str, old: &ToolScanConfig, new: &ToolScanConfig) -> Value {
    let action = new.rules.get(name).map(|r| r.action);
    json!({"key": "tool_scan.rules", "op": op, "name": name, "action": action, "loosening": new.loosens(old)})
}

pub fn cli(ctx: &mut Context, cmd: ScanCmd) -> Result<()> {
    if let ScanCmd::Release { chat } = &cmd {
        return result_scan::cli(ctx, chat.as_deref());
    }
    if cmd == ScanCmd::List {
        return list(&ctx.cfg);
    }
    if let ScanCmd::Try { name, text } = &cmd {
        let r = ctx.cfg.tool_scan.rules.get(name);
        let r = r.ok_or_else(|| Error::new(format!("no scan rule {name:?}")))?;
        let hits = try_text(&ScanTry {
            pattern: r.pattern.clone(),
            regex: r.regex,
            except: r.except.clone(),
            text: text.clone(),
        })?;
        match hits.as_slice() {
            [] => println!("no match"),
            l => l.iter().for_each(|(a, b)| println!("match: characters {}-{b}", a + 1)),
        }
        return Ok(());
    }
    let _lock = policy::lock_and_reload(ctx)?;
    let old = ctx.cfg.clone();
    let current = |n: &str| {
        let r = old.tool_scan.rules.get(n).cloned();
        r.ok_or_else(|| Error::new(format!("no scan rule {n:?}")))
    };
    let paused = |n: &str, paused: bool| put(&old, Some(n), n, Rule { paused, ..current(n)? });
    let (op, name, new, yes) = match cmd {
        ScanCmd::List | ScanCmd::Try { .. } | ScanCmd::Release { .. } => unreachable!("handled above"),
        ScanCmd::Set {
            name,
            pattern,
            regex,
            action,
            agents,
            except,
            tools,
            results,
            yes,
        } => {
            let was = old.tool_scan.rules.get(&name);
            let Some(pattern) = pattern.or_else(|| was.map(|r| r.pattern.clone())) else {
                return Err(Error::new("a new rule needs --pattern"));
            };
            let kept = was.cloned().unwrap_or_default();
            // `--agent all`、`--tool shared` 回到預設；`--except none` 清空
            let cleared = |l: Vec<String>, word: &str| if l == [word] { vec![] } else { l };
            let tools = match tools {
                None => kept.tools.clone(),
                Some(l) if l == ["shared"] => None,
                Some(l) => Some(l.iter().map(|t| tool(t)).collect::<Result<_>>()?),
            };
            let rule = Rule {
                pattern,
                regex: regex.unwrap_or(kept.regex),
                action: action.map_or(Ok(kept.action), |a| action_of(&a))?,
                agents: agents.map_or(kept.agents, |l| cleared(l, "all")),
                except: except.map_or(kept.except, |l| cleared(l, "none")),
                tools,
                results: results.unwrap_or(kept.results),
                paused: kept.paused,
            };
            let new = put(&old, was.map(|_| name.as_str()), &name, rule)?;
            ("set", name, new, yes)
        }
        ScanCmd::Remove { name, yes } => ("remove", name.clone(), remove(&old, &name)?, yes),
        ScanCmd::Pause { name, yes } => ("pause", name.clone(), paused(&name, true)?, yes),
        ScanCmd::Resume { name } => ("resume", name.clone(), paused(&name, false)?, false),
    };
    if new.tool_scan.loosens(&old.tool_scan) && !yes {
        return Err(Error::new(format!(
            "the scan rule {name:?} would check less; add --yes to confirm"
        )));
    }
    new.save(&ctx.home)?;
    apply_now(&ctx.home, &new);
    policy::audit(ctx, event(op, &name, &old.tool_scan, &new.tool_scan));
    ctx.cfg = new;
    println!("saved; applies to the next tool call");
    Ok(())
}

fn action_of(s: &str) -> Result<ScanAction> {
    serde_json::from_value(json!(s)).map_err(|_| Error::new("--action is block, ask or notify"))
}

fn tool(s: &str) -> Result<ScanTool> {
    let all = ScanTool::ALL.map(ScanTool::as_str).join(", ");
    serde_json::from_value(json!(s)).map_err(|_| Error::new(format!("--tool is one of {all}, or shared")))
}

/// 結果的檢查與內建規則；修改用 `uran config set tool_scan.results.<鍵>`
fn print_results(r: &ResultScan) {
    let on: Vec<_> = ScanSource::ALL
        .into_iter()
        .filter(|s| r.source(*s))
        .map(ScanSource::as_str)
        .collect();
    let on = if on.is_empty() { "nothing".into() } else { on.join(", ") };
    println!("results: {}; checks {on}", if r.enabled { "on" } else { "off" });
    for g in Group::ALL {
        println!(
            "uran:{}\t{}",
            g.as_str(),
            json!(r.group(g)).as_str().unwrap_or_default()
        );
    }
}

fn list(cfg: &Config) -> Result<()> {
    let on = cfg
        .tool_scan
        .tools_shared()
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    let state = if cfg.tool_scan.enabled { "on" } else { "off" };
    println!(
        "scan: {state}; checks {}",
        if on.is_empty() { "nothing".into() } else { on.join(", ") }
    );
    print_results(&cfg.tool_scan.results);
    for (name, r) in &cfg.tool_scan.rules {
        let kind = if r.regex { "regex" } else { "string" };
        let mut line = format!(
            "{name}\t{}\t{kind} {}",
            json!(r.action).as_str().unwrap_or_default(),
            r.pattern
        );
        if !r.agents.is_empty() {
            line += &format!("\tagents: {}", r.agents.join(", "));
        }
        if let Some(t) = &r.tools {
            line += &format!(
                "\ttools: {}",
                t.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ")
            );
        }
        if !r.except.is_empty() {
            line += &format!("\texcept: {}", r.except.join(", "));
        }
        if r.results {
            line += "\tchecks results";
        }
        if r.paused {
            line += "\tpaused";
        }
        println!("{}", line.split('\t').map(terminal_safe).collect::<Vec<_>>().join("\t"));
    }
    Ok(())
}

// ---------------------------------------------------------------- WebUI

/// `tool_scan.list`
pub fn rules(ctx: &Context) -> OpResult {
    let cfg = load_cfg(ctx)?;
    to_value(cfg.tool_scan.rules.iter().map(|(n, r)| r.view(n)).collect::<Vec<_>>())
}

/// `tool_scan.save`：放寬記在稽核 (網頁先確認)
pub fn save(ctx: &Context, mask: &Masker, actor: &Username, a: &ScanSave) -> OpResult {
    // 秘密已另外遮蔽與比對：不要明文再存一份在 settings.toml
    // (名稱會給 Agent 看)
    let r = &a.rule;
    if [&r.name, &r.pattern]
        .into_iter()
        .chain(&r.except)
        .any(|s| mask.field(s) != *s)
    {
        return Err("the rule contains a configured secret; uran already masks and blocks secrets".into());
    }
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let new = put(&cfg, a.old.as_deref(), &a.rule.name, Rule::of(&a.rule)).map_err(|e| terminal_safe(&e.0))?;
    store_web(ctx, actor, &cfg, &new, "set", &a.rule.name)
}

/// `tool_scan.remove`
pub fn unset(ctx: &Context, actor: &Username, a: &ScanRemove) -> OpResult {
    let (_g, _lock, cfg) = write_lock(ctx)?;
    let new = remove(&cfg, &a.name).map_err(|e| terminal_safe(&e.0))?;
    store_web(ctx, actor, &cfg, &new, "remove", &a.name)
}

fn store_web(ctx: &Context, actor: &Username, old: &Config, new: &Config, op: &str, name: &str) -> OpResult {
    if new != old {
        audit_first(
            ctx,
            "settings_changed",
            Some(actor),
            event(op, name, &old.tool_scan, &new.tool_scan),
        )?;
        new.save(&ctx.home).map_err(web::internal)?;
        apply_now(&ctx.home, new);
    }
    Ok(json!({}))
}

/// `tool_scan.try`
pub fn try_rule(a: &ScanTry) -> OpResult {
    to_value(ScanTried {
        hits: try_text(a).map_err(|e| terminal_safe(&e.0))?,
    })
}

#[cfg(test)]
pub(super) mod tests;
