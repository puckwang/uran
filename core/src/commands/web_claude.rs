//! WebUI 的「Skill、Rule 與 Plugin」：從 GitHub 或範圍內的 GitLab 加入 (先預覽、確認才寫入) 與移除。
//!
//! - 來源只接受 `github:`、`gitlab:` (proto 已檢查)：WebUI 不能讀主機上的任意路徑
//! - 預覽的內容留在 daemon 的記憶體 ([`MAX_PENDING`] 筆、[`PENDING_TTL`])，確認時寫入的就是預覽過的內容
//! - 會執行程式的內容 (hook、MCP server 等) 要輸入 `yes`，與 `uran claude add` 相同
//! - 加入、移除都先寫稽核

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::agents::{
    CLAUDE_CODE_TEXT, CLAUDE_CODE_TOTAL, ClaudeAdd, ClaudeAddConfirm, ClaudeAddKind, ClaudeAddPreview, ClaudeChanged,
    ClaudeFile, ClaudeRemove, MarketAdd, MarketName, MarketPlugin, MarketView,
};

use super::claude_cmd::{self, Prepared};
use super::web::{Masker, OpResult, audit_first, internal, to_value, write_lock};
use super::{Context, gitlab_src};
use crate::cli::ClaudeKind;

/// 同時保留的預覽數與有效時間
const MAX_PENDING: usize = 4;
const PENDING_TTL: Duration = Duration::from_secs(600);

struct Pending {
    token: String,
    at: Instant,
    prep: Prepared,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

fn safe(e: crate::error::Error) -> String {
    crate::sanitize::terminal_safe(&e.0)
}

fn kind(k: ClaudeAddKind) -> ClaudeKind {
    match k {
        ClaudeAddKind::Skill => ClaudeKind::Skill,
        ClaudeAddKind::Rule => ClaudeKind::Rule,
        ClaudeAddKind::Command => ClaudeKind::Command,
        ClaudeAddKind::Agent => ClaudeKind::Agent,
        ClaudeAddKind::OutputStyle => ClaudeKind::OutputStyle,
        ClaudeAddKind::Hook => ClaudeKind::Hook,
        ClaudeAddKind::Plugin => ClaudeKind::Plugin,
    }
}

/// 預覽的代號：16 bytes 的亂數 (讀不到亂數時拒絕，不退回可預測的值)
fn new_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .map_err(|_| "no random source for the preview token".to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// 會執行程式的檔案在預覽中的內容：先遮蔽秘密 (截斷不會切開秘密)，再截到每個檔案 [`CLAUDE_CODE_TEXT`]、
/// 合計 `budget` bytes 以內 (字元邊界)；截斷時加上標示
fn code_text(mask: &Masker, data: &[u8], budget: &mut usize) -> String {
    const CUT: &str = "\n… (truncated; read the rest in the source)";
    let full = mask.text(&String::from_utf8_lossy(data), usize::MAX);
    let max = CLAUDE_CODE_TEXT.min(*budget);
    if full.len() <= max {
        *budget -= full.len();
        return full;
    }
    // 標示本身不計入 (每個檔案固定長度，回覆仍在上限內)
    let mut end = max;
    while !full.is_char_boundary(end) {
        end -= 1;
    }
    *budget -= end;
    format!("{}{CUT}", &full[..end])
}

/// `claude.add`：取得、檢查並預覽 (不寫入)
pub(super) fn claude_add(ctx: &Context, mask: &Masker, actor: &Username, a: &ClaudeAdd) -> OpResult {
    let source = a.source.as_str();
    // 取得會啟動容器 (github) 或讀 GitLab：先寫稽核
    audit_first(ctx, "claude_add_preview", Some(actor), json!({"source": source}))?;
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let current = crate::claude::check(&dir).map_err(safe)?;
    let prep = claude_cmd::prepare(
        ctx,
        &current,
        source,
        a.kind.map(kind),
        a.name.as_ref().map(|n| n.as_str().to_string()),
        false,
        &|spec| gitlab_src::web_fetch(ctx, spec),
    )
    .map_err(safe)?;
    // WebUI 不能讀主機上的路徑：proto 只放行網址、github:、gitlab:、marketplace，這裡再確認取得的是遠端的內容
    if !(prep.source.starts_with(super::github::PREFIX) || prep.source.starts_with(gitlab_src::PREFIX)) {
        return Err("only GitHub and GitLab sources can be added from the WebUI".into());
    }
    preview(mask, prep)
}

/// `claude.update`：以分支、tag 或 marketplace 重新取得並預覽 (確認同 `claude.add_confirm`)
pub(super) fn claude_update(ctx: &Context, mask: &Masker, actor: &Username, a: &ClaudeRemove) -> OpResult {
    let item = claude_cmd::check_item(a.item.as_str()).map_err(safe)?;
    audit_first(ctx, "claude_update_preview", Some(actor), json!({"item": item}))?;
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let current = crate::claude::check(&dir).map_err(safe)?;
    let prep =
        claude_cmd::prepare_update(ctx, &current, &item, &|spec| gitlab_src::web_fetch(ctx, spec)).map_err(safe)?;
    if !(prep.source.starts_with(super::github::PREFIX) || prep.source.starts_with(gitlab_src::PREFIX)) {
        return Err("only GitHub and GitLab sources can be updated from the WebUI".into());
    }
    preview(mask, prep)
}

/// 預覽 (保留在記憶體，`claude.add_confirm` 寫入)
fn preview(mask: &Masker, prep: Prepared) -> OpResult {
    let token = new_token()?;
    let preview = ClaudeAddPreview {
        token,
        item: mask.text(&prep.base, 200),
        source: mask.text(&prep.source, 2000),
        replacing: prep.replacing,
        files: {
            // 會執行程式的檔案附上內容：使用者看過才輸入來源的 repo
            let code: Vec<&str> = claude_cmd::code_files(&prep.base, &prep.add)
                .into_iter()
                .map(|(_, rel)| rel)
                .collect();
            let mut budget = CLAUDE_CODE_TOTAL;
            prep.add
                .iter()
                .map(|(rel, data)| ClaudeFile {
                    path: mask.text(rel, 400),
                    bytes: data.len() as u64,
                    text: code.contains(&rel.as_str()).then(|| code_text(mask, data, &mut budget)),
                })
                .collect()
        },
        runs_code: prep.risky.iter().map(|r| mask.text(r, 300)).collect(),
        note: Some(prep.notes().join(" ")).filter(|n| !n.is_empty()),
        expires_in: PENDING_TTL.as_secs() as u32,
        confirm: (!prep.risky.is_empty()).then(|| mask.text(&prep.confirm, 300)),
    };
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    p.retain(|x| x.at.elapsed() < PENDING_TTL);
    if p.len() >= MAX_PENDING {
        p.remove(0);
    }
    p.push(Pending {
        token: preview.token.clone(),
        at: Instant::now(),
        prep,
    });
    to_value(preview)
}

/// `claude.add_confirm`：寫入預覽過的內容 (一次性)
pub(super) fn claude_add_confirm(ctx: &Context, actor: &Username, a: &ClaudeAddConfirm) -> OpResult {
    let check = || -> Result<(), String> {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|x| x.at.elapsed() < PENDING_TTL);
        let x = p
            .iter()
            .find(|x| x.token == a.token.as_str())
            .ok_or("this preview has expired; add it again")?;
        // 會執行程式的內容：輸入 yes 才寫入 (預覽保留，可以再確認一次)
        if !x.prep.risky.is_empty() && a.typed != x.prep.confirm {
            return Err(format!(
                "this runs programs inside every agent container; type {} to add it",
                x.prep.confirm
            ));
        }
        Ok(())
    };
    check()?;
    // 先取得寫入鎖 (忙碌時預覽保留)，再取出預覽 (一次性)
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    check()?;
    let pending = {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let i = p
            .iter()
            .position(|x| x.token == a.token.as_str())
            .ok_or("this preview has expired; add it again")?;
        p.remove(i)
    };
    let prep = pending.prep;
    let item = prep.base.clone();
    audit_first(
        ctx,
        "claude_added",
        Some(actor),
        json!({"item": item, "source": prep.source, "track": prep.track, "replacing": prep.replacing,
               "files": prep.add.len(), "runs_code": prep.risky}),
    )?;
    claude_cmd::apply(ctx, prep).map_err(safe)?;
    to_value(ClaudeChanged { item })
}

/// `claude.market_add`：登錄 marketplace (取得 marketplace.json 確認可讀)
pub(super) fn market_add(ctx: &Context, actor: &Username, a: &MarketAdd) -> OpResult {
    audit_first(
        ctx,
        "claude_marketplace_add_request",
        Some(actor),
        json!({"source": a.source.as_str()}),
    )?;
    let (name, _) = super::claude_market::add(ctx, a.source.as_str(), a.name.as_ref().map(|n| n.as_str()), &|spec| {
        gitlab_src::web_fetch(ctx, spec)
    })
    .map_err(safe)?;
    to_value(ClaudeChanged { item: name })
}

/// `claude.market_remove`
pub(super) fn market_remove(ctx: &Context, actor: &Username, a: &MarketName) -> OpResult {
    audit_first(
        ctx,
        "claude_marketplace_remove_request",
        Some(actor),
        json!({"name": a.name.as_str()}),
    )?;
    super::claude_market::remove(ctx, a.name.as_str()).map_err(safe)?;
    to_value(ClaudeChanged {
        item: a.name.as_str().to_string(),
    })
}

/// `claude.market_browse`：重新取得 marketplace.json，附上安裝狀態
pub(super) fn market_browse(ctx: &Context, mask: &Masker, actor: &Username, a: &MarketName) -> OpResult {
    let name = a.name.as_str();
    // 取得會啟動容器 (github) 或讀 GitLab：先寫稽核
    audit_first(ctx, "claude_market_browse", Some(actor), json!({"name": name}))?;
    let (m, root) = super::claude_market::browse(ctx, name, &|spec| gitlab_src::web_fetch(ctx, spec)).map_err(safe)?;
    let infos = claude_cmd::infos(&ctx.home);
    to_value(MarketView {
        name: mask.text(&m.name, 64),
        description: mask.text(&m.description, 300),
        root: mask.text(&root, 2000),
        plugins: m
            .plugins
            .iter()
            .map(|e| {
                let (status, item) = claude_cmd::plugin_status(&infos, name, e);
                MarketPlugin {
                    name: mask.text(&e.name, 64),
                    description: mask.text(&e.description, 300),
                    version: e.version.as_ref().map(|v| mask.text(v, 64)),
                    status: if e.source.is_err() && item.is_none() {
                        "unsupported"
                    } else {
                        status
                    }
                    .to_string(),
                    item,
                    reason: e.source.as_ref().err().map(|r| mask.text(r, 300)),
                }
            })
            .collect(),
    })
}

/// `claude.remove`
pub(super) fn claude_remove(ctx: &Context, actor: &Username, a: &ClaudeRemove) -> OpResult {
    let item = claude_cmd::check_item(a.item.as_str()).map_err(safe)?;
    let (_g, _lock, _cfg) = write_lock(ctx)?;
    let dir = crate::claude::ensure(&ctx.home).map_err(safe)?;
    let current = crate::claude::check(&dir).map_err(safe)?;
    if !claude_cmd::items(&current).iter().any(|(k, _, _)| *k == item) {
        return Err(format!("{item} is not installed"));
    }
    audit_first(ctx, "claude_removed", Some(actor), json!({"item": item}))?;
    claude_cmd::remove(ctx, &item).map_err(internal)?;
    to_value(ClaudeChanged { item })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::Context;
    use super::super::oberon::Oberon;
    use super::super::web::{Limiter, Masker, handle};
    use crate::config::Config;

    /// 範圍內有專案 7 (g/p) 的設定與假的 oberon (gitlab_src 的連線是全域、只設定一次：所有測試共用同一個)
    fn gitlab_ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        cfg.gitlab.enabled = true;
        cfg.gitlab.url = "https://gitlab.example.com".into();
        cfg.gitlab.projects = vec![crate::config::ProjectRef::Id(7)];
        let ctx = Context::for_test(home, cfg);
        let blobs: std::collections::HashMap<&str, &str> = [
            ("s1", "# review"),
            ("p1", r#"{"name":"kit"}"#),
            ("h1", r#"{"hooks":{}}"#),
            (
                "m1",
                r#"{"name":"kitmarket","plugins":[{"name":"kit","source":"./plugins/kit","version":"2.0"},
                    {"name":"far","source":{"source":"npm","package":"x"}}]}"#,
            ),
        ]
        .into_iter()
        .collect();
        super::gitlab_src::set_link(Oberon::fake(move |op, args| {
            // 分支：main → d…、預設分支 (HEAD) → e…
            if op == "resolve_ref" {
                let rest = args["rest"].as_str().unwrap_or_default();
                let (sha, file) = match rest.split_once('/').unwrap_or((rest, "")) {
                    ("main", f) => ("d".repeat(40), f.to_string()),
                    ("HEAD", f) => ("e".repeat(40), f.to_string()),
                    _ => return Err("no such branch or tag".into()),
                };
                return Ok(json!({"project_id": 7, "path": "g/p", "sha": sha, "file_path": file}));
            }
            let files = match (op, args["path"].as_str(), args["project"].as_str()) {
                ("repo_tree", Some(".claude-plugin/marketplace.json"), _) => {
                    return Ok(json!({"project_id": 7, "path": "g/p", "single_file": true,
                                     "files": [{"path": "", "blob": "m1"}]}));
                }
                ("repo_tree", _, Some("g/q")) => return Ok(json!({"project_id": 99, "path": "g/q", "files": []})),
                ("repo_tree", Some("skills/review"), _) => json!([{"path": "SKILL.md", "blob": "s1"}]),
                // 100 個 128 KiB 的 hook 腳本 (全是控制字元：JSON 跳脫後最長)
                ("repo_tree", Some("hooks/many"), _) => (0..100)
                    .map(|i| json!({"path": format!("h{i}.sh"), "blob": "big"}))
                    .collect::<Vec<_>>()
                    .into(),
                ("repo_blob", _, _) if args["blob"] == "big" => return Ok(json!({"hex": "01".repeat(128 * 1024)})),
                ("repo_tree", Some("plugins/kit"), _) => json!([{"path": ".claude-plugin/plugin.json", "blob": "p1"},
                    {"path": "hooks/hooks.json", "blob": "h1"}]),
                ("repo_blob", _, _) => {
                    let d = blobs[args["blob"].as_str().unwrap()];
                    return Ok(json!({"hex": d.bytes().map(|b| format!("{b:02x}")).collect::<String>()}));
                }
                _ => return Err("no".into()),
            };
            Ok(json!({"project_id": 7, "path": "g/p", "single_file": false, "files": files}))
        }));
        (tmp, ctx)
    }

    fn call(ctx: &Context, op: &str, args: Value) -> Value {
        let m = Masker::new(&["topsecretvalue".into()]);
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(ctx, &m, &Limiter::default(), line.as_bytes())).unwrap()
    }

    /// 網址與分支：預覽與記錄的是固定的 commit，「更新」重新解析同一個分支；marketplace 的登錄、瀏覽 (安裝狀態)、
    /// 以 `<plugin>@<marketplace>` 安裝與移除登錄；設定的 GitLab 以外的網址與本機路徑拒絕
    #[test]
    fn urls_branches_and_marketplaces() {
        let (_t, ctx) = gitlab_ctx();
        let (d, e) = ("d".repeat(40), "e".repeat(40));
        let r = call(
            &ctx,
            "claude.add",
            json!({"source": "https://gitlab.example.com/g/p/-/tree/main/skills/review"}),
        );
        assert_eq!(
            r["result"]["source"],
            json!(format!("gitlab:g/p@{d}/skills/review")),
            "{r}"
        );
        assert_eq!(r["result"]["item"], "skills/review");
        let token = r["result"]["token"].clone();
        assert_eq!(call(&ctx, "claude.add_confirm", json!({"token": token}))["ok"], true);
        let item = |key: &str| {
            let r = call(&ctx, "claude.get", json!({}));
            r["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["key"] == key)
                .cloned()
        };
        let i = item("skills/review").unwrap();
        assert_eq!(i["source"], json!(format!("gitlab:g/p@{d}/skills/review")));
        assert_eq!(i["track"], "gitlab:g/p:main/skills/review");
        let r = call(&ctx, "claude.update", json!({"item": "skills/review"}));
        assert_eq!(
            (r["result"]["item"].clone(), r["result"]["replacing"].clone()),
            (json!("skills/review"), json!(true)),
            "{r}"
        );
        // 固定 commit 加入的 (沒有分支) 不能「更新」
        assert!(call(&ctx, "claude.update", json!({"item": "skills/none"}))["error"].is_string());

        for bad in [
            "https://evil.example.com/g/p/-/tree/main/skills/review",
            "https://gitlab.example.com/g/p/-/tree/main/../x",
            "https://gitlab.example.com/g/p/-/tree/nope/skills/review",
            "./skills/review",
            "/etc",
        ] {
            assert!(
                call(&ctx, "claude.add", json!({"source": bad}))["error"].is_string(),
                "{bad}"
            );
        }

        let r = call(
            &ctx,
            "claude.market_add",
            json!({"source": "https://gitlab.example.com/g/p"}),
        );
        assert_eq!(r["result"]["item"], "kitmarket", "{r}");
        assert!(
            call(
                &ctx,
                "claude.market_add",
                json!({"source": "https://gitlab.example.com/g/p"})
            )["error"]
                .is_string()
        );
        let r = call(&ctx, "claude.get", json!({}));
        assert_eq!(
            r["result"]["marketplaces"],
            json!([{"name": "kitmarket", "source": "gitlab:g/p:"}])
        );
        let browse = || call(&ctx, "claude.market_browse", json!({"name": "kitmarket"}));
        let r = browse();
        assert_eq!(r["result"]["root"], json!(format!("gitlab:g/p@{e}")), "{r}");
        let plugins = r["result"]["plugins"].clone();
        assert_eq!(plugins[0]["status"], "not_installed");
        assert_eq!(plugins[1]["status"], "unsupported");
        let r = call(&ctx, "claude.add", json!({"source": "kit@kitmarket"}));
        assert_eq!(
            r["result"]["source"],
            json!(format!("gitlab:g/p@{e}/plugins/kit")),
            "{r}"
        );
        let token = r["result"]["token"].clone();
        assert_eq!(
            call(&ctx, "claude.add_confirm", json!({"token": token, "typed": "g/p"}))["ok"],
            true
        );
        let r = browse();
        assert_eq!(
            (
                r["result"]["plugins"][0]["status"].clone(),
                r["result"]["plugins"][0]["item"].clone()
            ),
            (json!("installed"), json!("plugins/kit"))
        );
        assert_eq!(item("plugins/kit").unwrap()["track"], "kit@kitmarket");
        assert!(
            call(&ctx, "claude.add", json!({"source": "far@kitmarket"}))["error"]
                .as_str()
                .unwrap()
                .contains("cannot be installed")
        );
        assert!(call(&ctx, "claude.add", json!({"source": "kit@other"}))["error"].is_string());
        assert_eq!(
            call(&ctx, "claude.market_remove", json!({"name": "kitmarket"}))["ok"],
            true
        );
        assert!(browse()["error"].is_string());
        // 已安裝的 plugin 不受影響
        assert!(item("plugins/kit").is_some());
    }

    /// 預覽的內容：每個檔案、合計都有上限 (位元組、字元邊界)；先遮蔽秘密再截斷 (秘密不會被切成看得到的一半)；
    /// 很多個大的 hook 腳本的回覆仍在控制通道的一行以內
    #[test]
    fn code_text_is_bounded() {
        use uran_web_proto::agents::{CLAUDE_CODE_TEXT, CLAUDE_CODE_TOTAL};
        let m = Masker::new(&["topsecretvalue".into()]);
        let mut budget = CLAUDE_CODE_TOTAL;
        assert_eq!(super::code_text(&m, b"echo hi", &mut budget), "echo hi");
        assert_eq!(budget, CLAUDE_CODE_TOTAL - 7);
        // 多位元組字元：截在字元邊界
        let big = "中".repeat(CLAUDE_CODE_TEXT);
        let t = super::code_text(&m, big.as_bytes(), &mut budget);
        let shown = t.split('\n').next().unwrap();
        assert!(
            shown.len() <= CLAUDE_CODE_TEXT && shown.len() > CLAUDE_CODE_TEXT - 3 && shown.chars().all(|c| c == '中')
        );
        assert!(t.ends_with("(truncated; read the rest in the source)"));
        // 秘密跨越截斷點：先遮蔽
        let mut data = "a".repeat(CLAUDE_CODE_TEXT - 5).into_bytes();
        data.extend_from_slice(b"topsecretvalue");
        let t = super::code_text(&m, &data, &mut CLAUDE_CODE_TOTAL.clone());
        assert!(!t.contains("topse"), "{}", &t[t.len() - 80..]);
        // 合計用完後只剩標示
        let mut budget = 10;
        assert_eq!(
            super::code_text(&m, b"0123456789abc", &mut budget).split('\n').next(),
            Some("0123456789")
        );
        assert_eq!(super::code_text(&m, b"x", &mut budget).split('\n').next(), Some(""));
        assert_eq!(budget, 0);
    }

    #[test]
    fn many_large_hooks_fit_in_one_reply() {
        let (_tmp, ctx) = gitlab_ctx();
        let r = call(
            &ctx,
            "claude.add",
            json!({"source": format!("gitlab:g/p@{}/hooks/many", "c".repeat(40)), "kind": "hook"}),
        );
        assert_eq!(r["ok"], true, "{}", &r.to_string()[..300.min(r.to_string().len())]);
        assert_eq!(r["result"]["files"].as_array().unwrap().len(), 100);
        assert!(r.to_string().len() < uran_web_proto::wire::MAX_LINE);
    }

    /// WebUI 的加入：只接受 github:、gitlab: (本機路徑在 proto 拒絕)；預覽不寫入、確認才寫入且只能用一次；
    /// 會執行程式的內容要輸入 yes；範圍外的 GitLab 專案拒絕；移除不存在或穿越的項目拒絕；每一步都寫稽核
    #[test]
    fn web_adds_preview_first_and_confirm_once() {
        let (_tmp, ctx) = gitlab_ctx();
        let sha = "c".repeat(40);
        let dir = crate::claude::ensure(&ctx.home).unwrap();

        let r = call(
            &ctx,
            "claude.add",
            json!({"source": format!("gitlab:g/p@{sha}/skills/review")}),
        );
        assert_eq!(r["ok"], true, "{r}");
        let p = &r["result"];
        assert_eq!(
            (p["item"].clone(), p["runs_code"].clone()),
            (json!("skills/review"), json!([]))
        );
        assert!(!dir.join("skills/review").exists(), "preview does not write");
        let token = p["token"].as_str().unwrap().to_string();
        let r = call(&ctx, "claude.add_confirm", json!({"token": token}));
        assert_eq!(r["result"]["item"], "skills/review", "{r}");
        assert_eq!(
            std::fs::read_to_string(dir.join("skills/review/SKILL.md")).unwrap(),
            "# review"
        );
        let r = call(&ctx, "claude.add_confirm", json!({"token": token}));
        assert!(r["error"].as_str().unwrap().contains("expired"), "one use: {r}");

        // 帶 hook 的 plugin：要輸入 yes
        let r = call(
            &ctx,
            "claude.add",
            json!({"source": format!("gitlab:7@{sha}/plugins/kit")}),
        );
        let token = r["result"]["token"].as_str().unwrap().to_string();
        assert!(!r["result"]["runs_code"].as_array().unwrap().is_empty(), "{r}");
        // 會執行程式的檔案附上內容，其他的不附
        let files = r["result"]["files"].as_array().unwrap();
        let text = |p: &str| files.iter().find(|f| f["path"] == p).unwrap().get("text").cloned();
        assert_eq!(
            text("plugins/kit/hooks/hooks.json"),
            Some(json!(r#"{"hooks":{}}"#)),
            "{r}"
        );
        // 要輸入來源的專案路徑 (oberon 回報的，不是使用者寫的數字 ID)：yes、大小寫、空白、只有專案名都拒絕
        assert_eq!(r["result"]["confirm"], "g/p", "{r}");
        for typed in ["", "yes", "G/P", "g/p ", " g/p", "p", "7", "g/p/"] {
            let r = call(&ctx, "claude.add_confirm", json!({"token": token, "typed": typed}));
            assert!(r["error"].as_str().unwrap().contains("type g/p"), "{typed:?}: {r}");
        }
        assert!(!dir.join("plugins/kit").exists());
        let r = call(&ctx, "claude.add_confirm", json!({"token": token, "typed": "g/p"}));
        assert_eq!(r["result"]["item"], "plugins/kit", "{r}");
        // 清單附上來源 (「更新」的預設值)
        let source = |item: &str| {
            let r = call(&ctx, "claude.get", json!({}));
            let items = r["result"]["items"].as_array().cloned().unwrap_or_default();
            items
                .into_iter()
                .find(|i| i["key"] == item)
                .map(|i| i["source"].clone())
        };
        assert_eq!(
            source("plugins/kit"),
            Some(json!(format!("gitlab:g/p@{sha}/plugins/kit")))
        );
        assert_eq!(
            source("skills/review"),
            Some(json!(format!("gitlab:g/p@{sha}/skills/review")))
        );
        // 更新：換 commit SHA 再加入一次 (取代同名的項目，來源跟著換)
        let new_sha = "d".repeat(40);
        let r = call(
            &ctx,
            "claude.add",
            json!({"source": format!("gitlab:g/p@{new_sha}/skills/review")}),
        );
        assert_eq!(r["result"]["replacing"], true, "{r}");
        let token = r["result"]["token"].as_str().unwrap().to_string();
        assert_eq!(call(&ctx, "claude.add_confirm", json!({"token": token}))["ok"], true);
        assert_eq!(
            source("skills/review"),
            Some(json!(format!("gitlab:g/p@{new_sha}/skills/review")))
        );

        for (args, why) in [
            (
                json!({"source": format!("gitlab:g/q@{sha}/x")}),
                "not in the gitlab scope",
            ),
            (json!({"source": "/etc"}), "do not match"),
            (
                json!({"source": format!("gitlab:g/p@{sha}/skills/review"), "name": "../x"}),
                "do not match",
            ),
            (
                json!({"source": format!("gitlab:g/p@{sha}/skills/review"), "path": "/x"}),
                "do not match",
            ),
        ] {
            let r = call(&ctx, "claude.add", args.clone());
            assert!(r["error"].as_str().unwrap_or_default().contains(why), "{args}: {r}");
        }
        let r = call(&ctx, "claude.add_confirm", json!({"token": "0".repeat(32)}));
        assert!(r["error"].as_str().unwrap().contains("expired"));

        for (item, why) in [
            ("skills/none", "not installed"),
            ("skills/../x", "do not match"),
            ("settings.json", "do not match"),
        ] {
            let r = call(&ctx, "claude.remove", json!({"item": item}));
            assert!(r["error"].as_str().unwrap_or_default().contains(why), "{item}: {r}");
        }
        let r = call(&ctx, "claude.remove", json!({"item": "skills/review"}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(!dir.join("skills/review").exists());
        assert!(dir.join("plugins/kit/.claude-plugin/plugin.json").exists());
        assert_eq!(
            super::claude_cmd::infos(&ctx.home).keys().collect::<Vec<_>>(),
            ["plugins/kit"],
            "removing drops the source"
        );

        // 兩個「新增」的預覽：先確認的寫入，另一個已不是「新增」(要重新預覽)
        let src = json!({"source": format!("gitlab:g/p@{sha}/skills/review")});
        let t1 = call(&ctx, "claude.add", src.clone())["result"]["token"]
            .as_str()
            .unwrap()
            .to_string();
        let t2 = call(&ctx, "claude.add", src)["result"]["token"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(t1, t2);
        assert_eq!(call(&ctx, "claude.add_confirm", json!({"token": t1}))["ok"], true);
        let r = call(&ctx, "claude.add_confirm", json!({"token": t2}));
        assert!(
            r["error"].as_str().unwrap().contains("changed after the preview"),
            "{r}"
        );

        let mut audit = String::new();
        for e in std::fs::read_dir(ctx.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
        {
            audit.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        for event in [
            "claude_add_preview",
            "claude_added",
            "claude_removed",
            "claude_gitlab_fetch",
        ] {
            assert!(audit.contains(event), "{event}");
        }
    }
}
