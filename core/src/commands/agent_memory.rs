//! Agent 頁的「記憶」(`docs/web/screens.md`)：查詢、修改、刪除 Claude Code 自己記的 `memory/*.md`。
//! 檔案在 agent 寫得到的位置，讀寫都經 [`crate::memory`] (不跟隨 symlink)；寫入走 [`super::memories::edit`]。

use std::collections::BTreeMap;

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::agents::Sha256Hex;
use uran_web_proto::memory::{
    MemoryDelete, MemoryGet, MemoryHit, MemoryList, MemoryNote, MemoryNotes, MemorySave, MemoryText,
};

use super::web::{self, Masker, OpResult};
use super::{Context, memories};
use crate::config::Config;
use crate::memory::{self, NOTES, Note};
use crate::{assets, sanitize};

/// Claude Code 的記憶索引
const INDEX: &str = "MEMORY.md";
/// 清單的長度：500 個檔案合計要在控制通道一行的上限 (1 MiB) 內
const MAX_ABOUT: usize = 120;
const MAX_HITS: usize = 2;
const MAX_HIT: usize = 100;

/// 整理前一次備份的上限
const MAX_BACKUP: u64 = 16 * 1024 * 1024;

const CHANGED: &str = "the memory changed after it was loaded (for example by the agent); load it again";

type Res<T> = std::result::Result<T, String>;

fn config(ctx: &Context, agent: &str) -> Res<Config> {
    let cfg = Config::load_readonly(&ctx.home).map_err(web::internal)?;
    if cfg.agents.contains_key(agent) {
        Ok(cfg)
    } else {
        Err(format!("no agent {agent}"))
    }
}

fn sha(text: &str) -> Res<Sha256Hex> {
    Sha256Hex::parse(&assets::sha256_hex(text.as_bytes())).map_err(|e| e.to_string())
}

/// 畫面上的樣子的 SHA-256；讀不到內容的以大小與時間代替
fn stamp(mask: &Masker, n: &Note) -> Res<Sha256Hex> {
    match &n.text {
        Some(t) => sha(&mask.editable(t)),
        None => sha(&format!("{}:{}", n.bytes, n.modified_ms)),
    }
}

/// 這個檔案在記什麼：front matter 的 `description`，沒有時為第一行文字
fn about(text: &str) -> &str {
    let mut rest = text;
    if let Some(body) = text.strip_prefix("---\n")
        && let Some((head, after)) = body.split_once("\n---")
    {
        let found = head.lines().find_map(|l| l.strip_prefix("description:"));
        if let Some(d) = found
            .map(|d| d.trim().trim_matches(['"', '\'']))
            .filter(|d| !d.is_empty())
        {
            return d;
        }
        rest = after;
    }
    rest.lines()
        .map(|l| l.trim_start_matches(['#', '-', '*', ' ']).trim())
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// 前幾個有 `q` (小寫) 的行，從找到的地方附近開始
fn hits(text: &str, q: &str) -> Vec<MemoryHit> {
    let found = |l: &str| {
        let low = l.to_lowercase();
        let at = low[..low.find(q)?].chars().count();
        let from = if at + q.chars().count() > MAX_HIT {
            at.saturating_sub(20)
        } else {
            0
        };
        let cut: String = l.chars().skip(from).take(MAX_HIT).collect();
        Some(if from > 0 { format!("…{cut}") } else { cut })
    };
    text.lines()
        .zip(1..)
        .filter_map(|(l, line)| found(l).map(|text| MemoryHit { line, text }))
        .take(MAX_HITS)
        .collect()
}

pub(super) fn list(ctx: &Context, mask: &Masker, a: &MemoryList) -> OpResult {
    let agent = a.name.as_str();
    config(ctx, agent)?;
    let (notes, more) = memory::notes_of(&ctx.home, agent).map_err(web::internal)?;
    let q = a.q.as_str().trim().to_lowercase();
    let mut files = Vec::new();
    // 檔名含秘密的不列：遮蔽後就不是那個檔案了
    for n in notes.iter().filter(|n| !mask.has_secret(&n.file)) {
        // 只在遮蔽後的內容找：搜尋不能用來猜秘密
        let text = mask.editable(n.text.as_deref().unwrap_or_default());
        let hits = if q.is_empty() { Vec::new() } else { hits(&text, &q) };
        if !q.is_empty() && hits.is_empty() && !n.file.to_lowercase().contains(&q) {
            continue;
        }
        files.push(MemoryNote {
            file: n.file.clone(),
            about: mask.text(about(&text), MAX_ABOUT),
            bytes: n.bytes,
            lines: text.lines().count() as u64,
            modified_ms: n.modified_ms,
            sha256: stamp(mask, n)?,
            readable: n.text.is_some(),
            hits,
        });
    }
    web::to_value(MemoryNotes { files, more })
}

/// 現在的檔案
fn find(ctx: &Context, agent: &str, file: &str) -> Res<Note> {
    memory::note(&ctx.home, agent, &format!("{NOTES}{file}")).ok_or_else(|| format!("no memory file {file}"))
}

pub(super) fn get(ctx: &Context, mask: &Masker, a: &MemoryGet) -> OpResult {
    config(ctx, a.name.as_str())?;
    let n = find(ctx, a.name.as_str(), a.file.as_str())?;
    let sha256 = stamp(mask, &n)?;
    let text = n
        .text
        .ok_or("this memory file cannot be read as text, or is larger than 256 KB")?;
    web::to_value(MemoryText {
        text: mask.editable(&text),
        sha256,
    })
}

fn audit(ctx: &Context, actor: &Username, agent: &str, files: &BTreeMap<String, Option<String>>) -> Res<()> {
    let files: BTreeMap<&str, Option<String>> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_ref().map(|t| assets::sha256_hex(t.as_bytes()))))
        .collect();
    web::audit_first(ctx, "memory_edit", Some(actor), json!({"agent": agent, "files": files}))
}

pub(super) fn save(ctx: &Context, mask: &Masker, actor: &Username, a: &MemorySave) -> OpResult {
    let (agent, file, text) = (a.name.as_str(), a.file.as_str(), a.text.as_str());
    let cfg = config(ctx, agent)?;
    memories::edit(&ctx.home, &cfg, agent, || {
        let now = find(ctx, agent, file)?;
        let old = now.text.as_deref().ok_or(CHANGED)?;
        if stamp(mask, &now)? != a.base {
            return Err(CHANGED.into());
        }
        mask.check_edit(old, text)?;
        let files = BTreeMap::from([(format!("{NOTES}{file}"), Some(text.to_string()))]);
        audit(ctx, actor, agent, &files)?;
        Ok(files)
    })
    .map_err(|e| sanitize::terminal_safe(&e))?;
    let text = mask.editable(text);
    web::to_value(MemoryText {
        sha256: sha(&text)?,
        text,
    })
}

/// 索引中只指到 `file` 的項目 (`- [標題](file.md) …`) 拿掉；沒有這樣的項目時為 `None`
fn unlisted(index: &str, file: &str) -> Option<String> {
    let links = [format!("]({file})"), format!("](./{file})")];
    let only = |l: &str| {
        let l = l.trim_start();
        (l.starts_with("- ") || l.starts_with("* "))
            && l.matches("](").count() == 1
            && links.iter().any(|x| l.contains(x.as_str()))
    };
    let kept: String = index.split_inclusive('\n').filter(|l| !only(l)).collect();
    (kept != index).then_some(kept)
}

pub(super) fn delete(ctx: &Context, mask: &Masker, actor: &Username, a: &MemoryDelete) -> OpResult {
    let (agent, file) = (a.name.as_str(), a.file.as_str());
    let cfg = config(ctx, agent)?;
    memories::edit(&ctx.home, &cfg, agent, || {
        if stamp(mask, &find(ctx, agent, file)?)? != a.base {
            return Err(CHANGED.into());
        }
        let mut files = BTreeMap::from([(format!("{NOTES}{file}"), None)]);
        let index = find(ctx, agent, INDEX).ok().and_then(|n| n.text);
        if let Some(new) = index.filter(|_| file != INDEX).and_then(|i| unlisted(&i, file)) {
            files.insert(format!("{NOTES}{INDEX}"), Some(new));
        }
        audit(ctx, actor, agent, &files)?;
        Ok(files)
    })
    .map_err(|e| sanitize::terminal_safe(&e))?;
    Ok(json!({}))
}

/// 請 Agent 整理之前：留下全部記憶檔原本的內容。Agent 本來就能改自己的記憶，不另外核准；留不下來就不開始
pub(super) fn backup(ctx: &Context, actor: &Username, agent: &str) -> OpResult {
    config(ctx, agent)?;
    let run = || {
        let all = memory::raw_notes(&ctx.home, agent, MAX_BACKUP)?;
        let all: Vec<_> = all.iter().map(|(n, d)| (n.as_str(), d)).collect();
        memories::keep(&ctx.home, agent, &all)
    };
    web::audit_first(ctx, "memory_backup", Some(actor), json!({"agent": agent}))?;
    run().map_err(|e| sanitize::terminal_safe(&e.0))?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::Value;

    use super::*;
    use crate::home::{self, Home};

    struct T {
        _tmp: tempfile::TempDir,
        ctx: Context,
        mask: Masker,
        dir: PathBuf,
    }

    fn setup() -> T {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = Home::open_at(&root.join("u")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        let mut cfg = Config::load(&home).unwrap();
        cfg.workspace = Some(root.join("ws").to_string_lossy().into_owned());
        cfg.agents.entry("main".into()).or_default();
        cfg.save(&home).unwrap();
        let dir = home.path(home::AGENT).join("claude/projects/-workspace-main/memory");
        std::fs::create_dir_all(&dir).unwrap();
        T {
            _tmp: tmp,
            ctx: Context::for_test(home, cfg),
            mask: Masker::new(&["topsecretvalue".into()]),
            dir,
        }
    }

    impl T {
        fn put(&self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
        }
        fn on_disk(&self, file: &str) -> Option<String> {
            std::fs::read_to_string(self.dir.join(file)).ok()
        }
        fn list(&self, q: &str) -> Vec<Value> {
            let a = serde_json::from_value(json!({"name": "main", "q": q})).unwrap();
            let v = list(&self.ctx, &self.mask, &a).unwrap();
            v["files"].as_array().unwrap().clone()
        }
        fn names(&self, q: &str) -> Vec<String> {
            self.list(q)
                .iter()
                .map(|f| f["file"].as_str().unwrap().into())
                .collect()
        }
        fn get(&self, file: &str) -> OpResult {
            let a = serde_json::from_value(json!({"name": "main", "file": file})).unwrap();
            get(&self.ctx, &self.mask, &a)
        }
        fn save(&self, file: &str, text: &str, base: &Value) -> OpResult {
            let a = serde_json::from_value(json!({"name": "main", "file": file, "text": text, "base": base})).unwrap();
            save(&self.ctx, &self.mask, &Username::parse("uran").unwrap(), &a)
        }
        fn delete(&self, file: &str, base: &Value) -> OpResult {
            let a = serde_json::from_value(json!({"name": "main", "file": file, "base": base})).unwrap();
            delete(&self.ctx, &self.mask, &Username::parse("uran").unwrap(), &a)
        }
        fn kept(&self) -> Vec<String> {
            let Ok(d) = std::fs::read_dir(self.ctx.home.path("backups/memory/main")) else {
                return vec![];
            };
            d.flatten()
                .flat_map(|e| std::fs::read_dir(e.path().join("memory")).unwrap().flatten())
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect()
        }
    }

    #[test]
    fn lists_sizes_and_finds_words() {
        let t = setup();
        t.put("MEMORY.md", "# Index\n- [pnpm](pm.md) use pnpm\n");
        t.put(
            "pm.md",
            "---\nname: pm\ndescription: \"用 PNPM 安裝\"\n---\n\n第一行\n用 pnpm\nPnpm again\npnpm 3\n",
        );
        t.put("note.md", "\n## 標題\n內容 topsecretvalue\n");
        t.put("other.txt", "pnpm");
        let all = t.list("");
        assert_eq!(t.names(""), ["MEMORY.md", "note.md", "pm.md"]);
        assert_eq!(
            (all[2]["about"].as_str(), all[2]["lines"].as_u64()),
            (Some("用 PNPM 安裝"), Some(9))
        );
        assert_eq!(all[2]["bytes"], std::fs::metadata(t.dir.join("pm.md")).unwrap().len());
        assert_eq!(
            (all[1]["about"].as_str(), all[1]["lines"].as_u64()),
            (Some("標題"), Some(3))
        );
        assert_eq!(all[0]["hits"], json!([]));
        // 內容與檔名都找，不分大小寫，最多兩行
        let found = t.list("PNPM");
        assert_eq!(t.names("PNPM"), ["MEMORY.md", "pm.md"]);
        assert_eq!(found[1]["hits"][1], json!({"line": 7, "text": "用 pnpm"}));
        assert_eq!(found[1]["hits"].as_array().unwrap().len(), 2);
        assert_eq!(t.names("NOTE"), ["note.md"]);
        // 秘密不顯示，也不能用搜尋猜
        assert!(t.names("topsecret").is_empty());
        assert!(!t.get("note.md").unwrap().to_string().contains("topsecret"));
    }

    #[test]
    fn a_hit_far_into_a_line_is_still_shown() {
        let h = hits(&format!("{}İNEEDLE", "x".repeat(500)), "needle");
        assert!(h[0].text.starts_with('…') && h[0].text.contains("NEEDLE"), "{h:?}");
    }

    /// 500 個檔案、每個欄位都是最長：仍在控制通道一行的上限內
    #[test]
    fn a_full_list_fits_one_reply() {
        let t = setup();
        let line = "\"長".repeat(200);
        for i in 0..memory::MAX_FILES + 1 {
            t.put(
                &format!("{i:03}{}.md", "長".repeat(60)),
                &format!("{line}\n{line}\n{line}\n"),
            );
        }
        let a = serde_json::from_value(json!({"name": "main", "q": "長"})).unwrap();
        let v = list(&t.ctx, &t.mask, &a).unwrap();
        assert_eq!(
            (v["files"].as_array().unwrap().len(), &v["more"]),
            (memory::MAX_FILES, &json!(true))
        );
        assert!(v.to_string().len() < 1000 * 1024, "{}", v.to_string().len());
    }

    #[test]
    fn edits_need_what_you_read_and_keep_the_old_text() {
        let t = setup();
        t.put("a.md", "one\n");
        let base = t.get("a.md").unwrap()["sha256"].clone();
        let saved = t.save("a.md", "two\n", &base).unwrap();
        assert_eq!(t.on_disk("a.md").unwrap(), "two\n");
        assert_eq!(t.kept(), ["one\n"]);
        assert_eq!(saved["sha256"], t.get("a.md").unwrap()["sha256"]);
        // Agent 之後改過：不寫、不刪
        t.put("a.md", "agent\n");
        assert!(
            t.save("a.md", "three\n", &saved["sha256"])
                .unwrap_err()
                .contains("changed")
        );
        assert!(t.delete("a.md", &saved["sha256"]).unwrap_err().contains("changed"));
        assert_eq!(t.on_disk("a.md").unwrap(), "agent\n");
        // 已經刪除的不會寫回來
        let base = t.get("a.md").unwrap()["sha256"].clone();
        std::fs::remove_file(t.dir.join("a.md")).unwrap();
        assert!(t.save("a.md", "x", &base).is_err());
        assert!(t.on_disk("a.md").is_none());
        // 遮蔽的記號不寫回
        t.put("s.md", "k topsecretvalue\n");
        let got = t.get("s.md").unwrap();
        assert!(t.save("s.md", got["text"].as_str().unwrap(), &got["sha256"]).is_err());
        assert!(t.on_disk("s.md").unwrap().contains("topsecretvalue"));
    }

    #[test]
    fn deleting_also_removes_its_index_line() {
        let t = setup();
        let index =
            "# I\n- [A](a.md) — x\n  * [A2](./a.md)\n- [B](ba.md) y\n- [A](a.md) and [B](ba.md)\n見 [A](a.md)\n";
        t.put("MEMORY.md", index);
        t.put("a.md", "a");
        t.put("ba.md", "b");
        t.delete("a.md", &t.list("")[1]["sha256"]).unwrap();
        assert!(t.on_disk("a.md").is_none());
        assert_eq!(
            t.on_disk("MEMORY.md").unwrap(),
            "# I\n- [B](ba.md) y\n- [A](a.md) and [B](ba.md)\n見 [A](a.md)\n"
        );
        let mut kept = t.kept();
        kept.sort();
        assert_eq!(kept, [index, "a"]);
        // 刪除索引本身
        t.delete("MEMORY.md", &t.list("")[0]["sha256"]).unwrap();
        assert_eq!(t.names(""), ["ba.md"]);
        let log = std::fs::read_dir(t.ctx.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten();
        let log: String = log.map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        assert_eq!(log.matches("memory_edit").count(), 2);
    }

    #[test]
    fn files_that_cannot_be_read_can_only_be_deleted() {
        let t = setup();
        std::fs::write(t.dir.join("big.md"), vec![b'a'; memory::MAX_FILE as usize + 1]).unwrap();
        std::fs::write(t.dir.join("bin.md"), [0xff, 0xfe]).unwrap();
        let all = t.list("");
        assert!(all.iter().all(|f| f["readable"] == false));
        assert_eq!(all[0]["bytes"], memory::MAX_FILE + 1);
        assert!(t.get("big.md").is_err());
        assert!(t.save("big.md", "x", &all[0]["sha256"]).is_err());
        t.delete("big.md", &all[0]["sha256"]).unwrap();
        assert_eq!(t.names(""), ["bin.md"]);
    }

    /// agent 寫得到那個資料夾：symlink、hard link 指到的檔案讀不到也改不到
    #[test]
    fn links_lead_nowhere() {
        use std::os::unix::fs::symlink;
        let t = setup();
        let out = t.ctx.home.path("outside.md");
        std::fs::write(&out, "outside").unwrap();
        symlink(&out, t.dir.join("l.md")).unwrap();
        std::fs::hard_link(&out, t.dir.join("h.md")).unwrap();
        let all = t.list("outside");
        assert!(all.is_empty());
        let all = t.list("");
        assert_eq!(all.len(), 1, "a symlink is not listed");
        assert_eq!((&all[0]["file"], &all[0]["readable"]), (&json!("h.md"), &json!(false)));
        assert!(t.get("l.md").is_err() && t.get("h.md").is_err());
        assert!(t.save("h.md", "x", &all[0]["sha256"]).is_err());
        assert!(t.save("l.md", "x", &all[0]["sha256"]).is_err());
        assert!(t.delete("l.md", &all[0]["sha256"]).is_err());
        t.delete("h.md", &all[0]["sha256"]).unwrap();
        // 整個資料夾是 symlink
        std::fs::remove_dir_all(&t.dir).unwrap();
        symlink(out.parent().unwrap(), &t.dir).unwrap();
        assert!(t.list("").is_empty());
        assert!(t.get("outside.md").is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"outside");
    }

    #[test]
    fn everything_is_kept_before_the_agent_tidies_up() {
        let t = setup();
        let who = Username::parse("uran").unwrap();
        t.put("MEMORY.md", "- [A](a.md)\n");
        t.put("a.md", "k topsecretvalue\n");
        // 在頁面上讀不到的也要留
        t.put("big.md", &"x".repeat(memory::MAX_FILE as usize + 1));
        backup(&t.ctx, &who, "main").unwrap();
        let mut kept: Vec<usize> = t.kept().iter().map(String::len).collect();
        kept.sort();
        assert_eq!(kept, [12, 17, memory::MAX_FILE as usize + 1]);
        assert_eq!(t.names("").len(), 3, "nothing is removed");
        // 有一個留不下來就拒絕，不讀 agent 換上的連結
        std::os::unix::fs::symlink(t.ctx.home.path("settings.toml"), t.dir.join("l.md")).unwrap();
        assert!(backup(&t.ctx, &who, "main").unwrap_err().contains("l.md"));
        std::fs::remove_file(t.dir.join("l.md")).unwrap();
        t.put("big.md", &"x".repeat(MAX_BACKUP as usize));
        assert!(backup(&t.ctx, &who, "main").unwrap_err().contains("cannot back up"));
        assert_eq!(t.kept().len(), 3);
        assert!(backup(&t.ctx, &who, "gone").is_err());
    }

    #[test]
    fn only_configured_agents() {
        let t = setup();
        let a = serde_json::from_value(json!({"name": "gone", "q": ""})).unwrap();
        assert!(list(&t.ctx, &t.mask, &a).unwrap_err().contains("no agent"));
    }
}
