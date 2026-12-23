//! Environment 的 Claude 使用者層級設定 (容器內的 `~/.claude/CLAUDE.md`、`~/.claude/settings.json`)。
//!
//! | 層 | 主機 | 容器內 |
//! |---|---|---|
//! | 全域 (所有 Environment 共用) | `~/.uran/claude/CLAUDE.md`、`settings.json` | CLAUDE.md：`/etc/uran/claude/CLAUDE.md` (managed CLAUDE.md 以 `@import` 載入)；settings.json：合併進下一列 |
//! | Environment | `~/.uran/environments/<名稱>/CLAUDE.md`、`settings.json` | `~/.claude/CLAUDE.md`；`~/.claude/settings.json` 為「全域 + Environment」合併的結果 (`build/claude/<名稱>/settings.json`) |
//!
//! 合併：物件逐鍵合併、Environment 覆蓋全域；`permissions` 的清單 (allow、ask、deny、additionalDirectories) 取聯集
//! (Claude Code 本來就跨層合併權限，且 deny > ask > allow)；其他值 (含其他陣列) 以 Environment 的為準。
//!
//! 「讓 Agent 修改」：使用者開啟後 (等 Environment 沒有 session 才生效) 容器改掛可寫的複本；關閉或到期後
//! (同樣等沒有 session) 讀回複本、算出 Environment 層的新內容，交給使用者檢視；套用前不影響正本。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::home::{self, Home};

/// Environment 的 settings.json (主機)
pub const SETTINGS: &str = "settings.json";
/// 合併結果 (`build/claude/<名稱>/settings.json`，掛到 `~/.claude/settings.json`)
pub const BUILD_DIR: &str = "claude";
/// 「讓 Agent 修改」期間的可寫複本 (`build/claude/<名稱>/edit/`)
pub const EDIT_DIR: &str = "edit";
/// 全域 CLAUDE.md 在容器內的位置 (managed CLAUDE.md 以 `@import` 載入)
pub const GLOBAL_MEMORY_MOUNT: &str = "/etc/uran/claude/CLAUDE.md";
/// 編輯開關的狀態 (`state/claude-edit.toml`)
pub const STATE_FILE: &str = "claude-edit.toml";
/// 檢視中的提案 (`state/claude-edit/<名稱>/`)
pub const PROPOSAL_DIR: &str = "claude-edit";
/// 開始修改時的全域 settings.json (同 [`PROPOSAL_DIR`]；主機端，容器看不到)：收回時以它分出 agent 改的部分
const BASE_FILE: &str = "global.json";
/// 開關的期間上限 (分鐘)
pub const MAX_EDIT_MINUTES: u64 = 480;
/// settings.json 的大小上限
pub const MAX_SETTINGS_BYTES: usize = 256 * 1024;

/// `permissions` 中取聯集的清單
const UNION_LISTS: [&str; 4] = ["allow", "ask", "deny", "additionalDirectories"];

/// 全域 + Environment：物件逐鍵合併 (Environment 覆蓋)；`permissions` 的清單取聯集 (不重複，全域的在前)
pub fn merge(global: &Value, env: &Value) -> Value {
    merge_at(global, env, &[])
}

fn merge_at(global: &Value, env: &Value, path: &[&str]) -> Value {
    match (global, env) {
        (Value::Object(g), Value::Object(e)) => {
            let mut out = g.clone();
            for (k, v) in e {
                let child: Vec<&str> = path.iter().copied().chain([k.as_str()]).collect();
                let merged = match out.get(k) {
                    Some(gv) => merge_at(gv, v, &child),
                    None => v.clone(),
                };
                out.insert(k.clone(), merged);
            }
            Value::Object(out)
        }
        (Value::Array(g), Value::Array(e)) if is_union(path) => {
            let mut out = g.clone();
            for v in e {
                if !out.contains(v) {
                    out.push(v.clone());
                }
            }
            Value::Array(out)
        }
        (_, e) => e.clone(),
    }
}

fn is_union(path: &[&str]) -> bool {
    matches!(path, ["permissions", list] if UNION_LISTS.contains(list))
}

/// [`merge`] 的反向：Agent 改過的合併結果 (`edited`) → Environment 層的新內容 (與全域相同的部分不寫入；
/// `permissions` 的清單只留全域沒有的)。回傳 (Environment 層, 無法表達的變更)：刪除全域的鍵或全域清單的項目
/// 不能由 Environment 層做到 (合併時全域的仍在)，列出來交給使用者。
/// `own` 是修改前的 Environment 層：其中刻意設定、和全域相同的值沒有被改時保留 (全域之後改了也不跟著變)。
pub fn layer_from(global: &Value, own: &Value, edited: &Value) -> (Value, Vec<String>) {
    let mut lost = Vec::new();
    let v = layer_at(global, Some(own), edited, &[], &mut lost).unwrap_or(Value::Object(Map::new()));
    (v, lost)
}

fn layer_at(
    global: &Value,
    own: Option<&Value>,
    edited: &Value,
    path: &[&str],
    lost: &mut Vec<String>,
) -> Option<Value> {
    let at = || path.join(".");
    match (global, edited) {
        (Value::Object(g), Value::Object(e)) => {
            let mut out = Map::new();
            for k in g.keys().filter(|k| !e.contains_key(*k)) {
                lost.push(if path.is_empty() {
                    k.clone()
                } else {
                    format!("{}.{k}", at())
                });
            }
            for (k, v) in e {
                let child: Vec<&str> = path.iter().copied().chain([k.as_str()]).collect();
                let part = match g.get(k) {
                    Some(gv) => layer_at(gv, own.and_then(|o| o.get(k)), v, &child, lost),
                    None => Some(v.clone()),
                };
                if let Some(p) = part {
                    out.insert(k.clone(), p);
                }
            }
            // 頂層一律回傳物件；空的子物件不寫
            (path.is_empty() || !out.is_empty()).then_some(Value::Object(out))
        }
        (Value::Array(g), Value::Array(e)) if is_union(path) => {
            for v in g.iter().filter(|v| !e.contains(v)) {
                lost.push(format!("{} {v}", at()));
            }
            let had = |v: &Value| own.and_then(Value::as_array).is_some_and(|o| o.contains(v));
            let list: Vec<Value> = e.iter().filter(|v| !g.contains(v) || had(v)).cloned().collect();
            (!list.is_empty()).then_some(Value::Array(list))
        }
        (g, e) if g == e && own != Some(e) => None,
        (_, e) => Some(e.clone()),
    }
}

/// settings.json 的文字 → JSON object (大小上限、必須是 object)
pub fn parse(text: &str) -> Result<Value> {
    if text.len() > MAX_SETTINGS_BYTES {
        return Err(Error::new(format!(
            "settings.json is larger than {MAX_SETTINGS_BYTES} bytes"
        )));
    }
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    crate::claude::check_settings(text)?;
    serde_json::from_str(text).map_err(|e| Error::new(format!("invalid JSON: {e}")))
}

pub fn settings_path(home: &Home, env: &str) -> PathBuf {
    home.path(crate::claude::ENVIRONMENTS_DIR).join(env).join(SETTINGS)
}

/// Environment 的 settings.json (沒有時為 `{}`)
pub fn read_settings(home: &Home, env: &str) -> Result<String> {
    crate::claude::ensure_environment_memory(home, env)?;
    let path = settings_path(home, env);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("{}\n".into()),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(_) => read_text(&path, MAX_SETTINGS_BYTES),
    }
}

pub fn write_settings(home: &Home, env: &str, text: &str) -> Result<()> {
    parse(text)?;
    crate::claude::ensure_environment_memory(home, env)?;
    home::write_atomic(&settings_path(home, env), text.as_bytes())?;
    // 合併後的 settings.json (容器的 `~/.claude/settings.json`) 原地更新
    let cfg = crate::config::Config::load_readonly(home)?;
    crate::assets::write_claude_layers(&home.build_dir(), &cfg)
}

/// 全域的 settings.json (沒有時為 `{}`)
pub fn read_global(home: &Home) -> Result<Value> {
    let path = crate::claude::dir(home).join(crate::claude::SETTINGS);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(_) => parse(&read_text(&path, MAX_SETTINGS_BYTES)?),
    }
}

/// 容器看到的 settings.json：全域 + Environment (讀不到或格式錯誤時為錯誤，不產生半套的設定)
pub fn merged_text(home: &Home, env: &str) -> Result<String> {
    let global = read_global(home)?;
    let own = parse(&read_settings(home, env)?)?;
    let mut text = serde_json::to_string_pretty(&merge(&global, &own)).map_err(|e| Error::new(e.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// 以資料目錄的根 (`~/.uran`) 計算 [`merged_text`] (`write_build_dir` 只有 `build/` 的路徑)
pub fn merged_text_at(root: &Path, env: &str) -> Result<String> {
    let read = |p: PathBuf| -> Result<Value> {
        match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
            Err(e) => Err(Error::io(p.display(), e)),
            Ok(m) if m.file_type().is_symlink() => Err(Error::new(format!(
                "{}: is a symlink (refusing to read it)",
                p.display()
            ))),
            Ok(_) => parse(&read_text(&p, MAX_SETTINGS_BYTES)?),
        }
    };
    let global = read(root.join(crate::claude::DIR).join(crate::claude::SETTINGS))?;
    let own = read(root.join(crate::claude::ENVIRONMENTS_DIR).join(env).join(SETTINGS))?;
    let mut text = serde_json::to_string_pretty(&merge(&global, &own)).map_err(|e| Error::new(e.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// 掛著可寫複本的 Environment (讀 `state/claude-edit.toml`；讀不到時為空：一律唯讀，fail closed)
pub fn editing_at(root: &Path) -> std::collections::BTreeSet<String> {
    let path = root.join(crate::home::STATE).join(STATE_FILE);
    read_text(&path, 64 * 1024)
        .ok()
        .and_then(|t| toml::from_str::<State>(&t).ok())
        .map(|s| {
            s.envs
                .into_iter()
                .filter(|(_, e)| matches!(e.phase, Phase::On | Phase::PendingOff))
                .map(|(n, _)| n)
                .collect()
        })
        .unwrap_or_default()
}

/// 一般檔案 (不跟隨 symlink)、UTF-8、不超過 `max` bytes
pub fn read_text(path: &Path, max: usize) -> Result<String> {
    use std::io::Read;
    let f = home::open_nofollow(path)?;
    let meta = f.metadata().map_err(|e| Error::io(path.display(), e))?;
    if !meta.is_file() || meta.len() > max as u64 {
        return Err(Error::new(format!(
            "{}: must be a regular file of at most {max} bytes",
            path.display()
        )));
    }
    let mut buf = String::new();
    f.take(max as u64 + 1)
        .read_to_string(&mut buf)
        .map_err(|e| Error::io(path.display(), e))?;
    Ok(buf)
}

// ---------------------------------------------------------------- 讓 Agent 修改的開關

/// 開關的階段 (每個 Environment)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// 使用者開啟，等 Environment 沒有 session 再重建容器
    PendingOn,
    /// 容器掛著可寫的複本
    On,
    /// 關閉或到期，等沒有 session 再讀回複本、重建容器
    PendingOff,
    /// 提案等使用者檢視 (容器已回到唯讀)
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvEdit {
    pub phase: Phase,
    /// 開啟的分鐘數 (On 開始時起算)
    pub minutes: u64,
    /// On 的到期時間 (unix 秒)；其他階段為 0
    #[serde(default)]
    pub until_unix: u64,
    pub actor: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    #[serde(default)]
    pub envs: BTreeMap<String, EnvEdit>,
}

pub fn load(home: &Home) -> State {
    home::read_state::<State>(home, STATE_FILE).unwrap_or_default()
}

/// 同 [`load`]，但讀不到 (損壞、較新版本寫的) 時為錯誤：決定能不能改變、或之後要寫回時用，
/// 不能當成空的而蓋掉其他 Environment 的狀態
pub fn load_strict(home: &Home) -> Result<State> {
    Ok(home::read_state_for_update::<State>(home, STATE_FILE)?.unwrap_or_default())
}

pub fn save(home: &Home, s: &State) -> Result<()> {
    home::write_state(home, STATE_FILE, s)
}

/// 等使用者檢視的 Environment 與提案寫好的時間 (epoch ms；讀不到時為 `None`)
pub fn reviews(home: &Home) -> Vec<(String, Option<i64>)> {
    let ready_at = |env: &str| {
        let t = std::fs::symlink_metadata(proposal_dir(home, env))
            .ok()?
            .modified()
            .ok()?;
        i64::try_from(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
    };
    load(home)
        .envs
        .into_iter()
        .filter(|(_, e)| e.phase == Phase::Review)
        .map(|(env, _)| {
            let at = ready_at(&env);
            (env, at)
        })
        .collect()
}

/// 容器要不要掛可寫的複本 (`On` 與等待關閉中)
pub fn editing(home: &Home, env: &str) -> bool {
    load(home)
        .envs
        .get(env)
        .is_some_and(|e| matches!(e.phase, Phase::On | Phase::PendingOff))
}

/// 開啟：`minutes` 分鐘 (1..=480)。已在修改或檢視中時拒絕
pub fn request_on(home: &Home, env: &str, minutes: u64, actor: &str) -> Result<()> {
    check_on(home, env, minutes)?;
    let mut s = load_strict(home)?;
    s.envs.insert(
        env.to_string(),
        EnvEdit {
            phase: Phase::PendingOn,
            minutes,
            until_unix: 0,
            actor: actor.to_string(),
        },
    );
    save(home, &s)
}

/// [`request_on`] 的檢查 (稽核之前：不留下沒發生的開啟)
pub fn check_on(home: &Home, env: &str, minutes: u64) -> Result<()> {
    if !(1..=MAX_EDIT_MINUTES).contains(&minutes) {
        return Err(Error::new(format!("minutes must be 1..={MAX_EDIT_MINUTES}")));
    }
    if let Some(e) = load_strict(home)?.envs.get(env) {
        return Err(Error::new(match e.phase {
            Phase::Review => format!("review the pending changes of {env} first"),
            _ => format!("agents can already change the Claude settings of {env} (or will once its sessions end)"),
        }));
    }
    Ok(())
}

/// 關閉：還沒生效的直接取消；生效中的改為等待關閉
pub fn request_off(home: &Home, env: &str) -> Result<()> {
    check_off(home, env)?;
    let mut s = load_strict(home)?;
    match s.envs.get(env).map(|e| e.phase) {
        Some(Phase::PendingOn) => {
            s.envs.remove(env);
            discard(home, env);
        }
        Some(Phase::On) => {
            if let Some(e) = s.envs.get_mut(env) {
                e.phase = Phase::PendingOff;
            }
        }
        _ => return Ok(()),
    }
    save(home, &s)
}

/// [`request_off`] 的檢查 (稽核之前)
pub fn check_off(home: &Home, env: &str) -> Result<()> {
    match load_strict(home)?.envs.get(env).map(|e| e.phase) {
        Some(Phase::Review) => Err(Error::new(format!("{env} is waiting for review"))),
        None => Err(Error::new(format!("agents cannot change the Claude settings of {env}"))),
        _ => Ok(()),
    }
}

/// 「讓 Agent 修改」的複本與提案的位置
pub fn edit_dir(build: &Path, env: &str) -> PathBuf {
    build.join(BUILD_DIR).join(env).join(EDIT_DIR)
}

pub fn proposal_dir(home: &Home, env: &str) -> PathBuf {
    home.path(crate::home::STATE).join(PROPOSAL_DIR).join(env)
}

/// 這一輪結束或沒有開始：刪除提案的目錄 (留著時 Environment 不能刪除或改名)
fn discard(home: &Home, env: &str) {
    let _ = crate::assets::remove_tree(&proposal_dir(home, env));
}

/// 檢視中的提案：(Environment 層的 settings.json, CLAUDE.md, 無法表達的變更)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub settings: String,
    pub memory: String,
    pub lost: Vec<String>,
}

pub fn read_proposal(home: &Home, env: &str) -> Result<Proposal> {
    let text = read_text(&proposal_dir(home, env).join("proposal.json"), 4 * MAX_SETTINGS_BYTES)?;
    serde_json::from_str(&text).map_err(|e| Error::new(format!("proposal: {e}")))
}

fn write_proposal(home: &Home, env: &str, p: &Proposal) -> Result<()> {
    let root = home.path(crate::home::STATE);
    let dir = home::create_dirs_nofollow(&root, &Path::new(PROPOSAL_DIR).join(env))?;
    let text = serde_json::to_string(p).map_err(|e| Error::new(e.to_string()))?;
    home::write_atomic(&dir.join("proposal.json"), text.as_bytes())
}

/// 讀回可寫的複本 → 提案 (Environment 沒有 session 之後由 [`advance`] 呼叫)。複本由 agent 寫入：不跟隨 symlink、限制大小、
/// 必須是 JSON object；讀不到時提案為「沒有變更」並記下原因
pub fn collect(home: &Home, env: &str) -> Result<Proposal> {
    let dir = edit_dir(&home.build_dir(), env);
    let global = read_base(home, env)?;
    let old_settings = read_settings(home, env)?;
    let old_memory = crate::claude::read_environment_memory(home, env)?;
    let mut lost = Vec::new();
    let settings = match read_text(&dir.join(crate::claude::SETTINGS), MAX_SETTINGS_BYTES).and_then(|t| parse(&t)) {
        Ok(edited) => {
            let (own, l) = layer_from(&global, &parse(&old_settings).unwrap_or(Value::Null), &edited);
            lost = l;
            let mut t = serde_json::to_string_pretty(&own).map_err(|e| Error::new(e.to_string()))?;
            t.push('\n');
            t
        }
        Err(e) => {
            lost.push(format!(
                "settings.json could not be read back ({}); kept as before",
                e.0
            ));
            old_settings
        }
    };
    let memory = match read_text(&dir.join(crate::claude::MEMORY), crate::claude::MAX_ENV_MEMORY) {
        Ok(t) => t,
        Err(e) => {
            lost.push(format!("CLAUDE.md could not be read back ({}); kept as before", e.0));
            old_memory
        }
    };
    let p = Proposal { settings, memory, lost };
    write_proposal(home, env, &p)?;
    Ok(p)
}

/// 開始修改時的全域設定；沒有紀錄 (舊版開始的) 時以現在的為準
fn read_base(home: &Home, env: &str) -> Result<Value> {
    let path = proposal_dir(home, env).join(BASE_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => read_global(home),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(_) => parse(&read_text(&path, 4 * MAX_SETTINGS_BYTES)?),
    }
}

/// [`decide`] 的檢查 (稽核之前)：有提案等檢視；套用時提案讀得到
pub fn check_decide(home: &Home, env: &str, apply: bool) -> Result<()> {
    if load_strict(home)?.envs.get(env).map(|e| e.phase) != Some(Phase::Review) {
        return Err(Error::new(format!("{env} has no changes to review")));
    }
    if apply {
        read_proposal(home, env)?;
    }
    Ok(())
}

/// 檢視的結果：套用 (寫回 Environment 的正本) 或捨棄；兩者都結束這一輪
pub fn decide(home: &Home, env: &str, apply: bool) -> Result<()> {
    check_decide(home, env, apply)?;
    let mut s = load_strict(home)?;
    if apply {
        let p = read_proposal(home, env)?;
        write_settings(home, env, &p.settings)?;
        crate::claude::write_environment_memory(home, env, &p.memory)?;
    }
    discard(home, env);
    s.envs.remove(env);
    save(home, &s)
}

/// [`advance`] 一步的結果
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// 開始：容器要改掛可寫的複本
    Started,
    /// 收回：提案已存檔 (`lost` 為無法套用的變更)，容器要回到唯讀
    Ended { lost: Vec<String> },
    /// Environment 已不存在：清除它的狀態 (之後同名的不會直接可寫)
    Dropped,
}

/// 階段的前進 (daemon 每 30 秒；呼叫端持有全域鎖)：`busy(env)` 為 Environment 有 session 或 Auto 的任務，
/// `exists(env)` 為它還在設定中。到期的 `On` 改為 `PendingOff`；複本或提案寫好後才進入下一階段。
/// 一個 Environment 失敗時留在原本的階段 (下一輪重試)，不影響其他的。回傳 (走了的步, 失敗的)
#[allow(clippy::type_complexity)]
pub fn advance(
    home: &Home,
    now_unix: u64,
    busy: &dyn Fn(&str) -> bool,
    exists: &dyn Fn(&str) -> bool,
) -> Result<(Vec<(String, Step)>, Vec<(String, Error)>)> {
    let mut s = load_strict(home)?;
    let before = s.clone();
    let (mut steps, mut failed) = (Vec::new(), Vec::new());
    s.envs.retain(|env, e| {
        // 檢視中的提案留著 (不再可寫，使用者可以捨棄)
        let keep = e.phase == Phase::Review || exists(env);
        if !keep {
            discard(home, env);
            steps.push((env.clone(), Step::Dropped));
        }
        keep
    });
    for (env, e) in s.envs.iter_mut() {
        if e.phase == Phase::On && now_unix >= e.until_unix {
            e.phase = Phase::PendingOff;
        }
        match e.phase {
            Phase::PendingOn if !busy(env) => match prepare_copies(home, env) {
                Ok(()) => {
                    e.phase = Phase::On;
                    e.until_unix = now_unix + e.minutes * 60;
                    steps.push((env.clone(), Step::Started));
                }
                Err(x) => {
                    discard(home, env);
                    failed.push((env.clone(), x));
                }
            },
            Phase::PendingOff if !busy(env) => match collect(home, env) {
                Ok(p) => {
                    e.phase = Phase::Review;
                    e.until_unix = 0;
                    steps.push((env.clone(), Step::Ended { lost: p.lost }));
                }
                Err(x) => failed.push((env.clone(), x)),
            },
            _ => {}
        }
    }
    if s != before {
        save(home, &s)?;
    }
    Ok((steps, failed))
}

/// 開始修改前：把目前的合併結果與 Environment 的 CLAUDE.md 複製到可寫的位置
fn prepare_copies(home: &Home, env: &str) -> Result<()> {
    let build = home.build_dir();
    let rel = Path::new(BUILD_DIR).join(env).join(EDIT_DIR);
    let _ = crate::assets::remove_tree(&build.join(&rel));
    let dir = home::create_dirs_nofollow(&build, &rel)?;
    let global = read_global(home)?;
    home::write_atomic(&dir.join(crate::claude::SETTINGS), merged_text(home, env)?.as_bytes())?;
    let state = home::create_dirs_nofollow(&home.path(crate::home::STATE), &Path::new(PROPOSAL_DIR).join(env))?;
    home::write_atomic(&state.join(BASE_FILE), global.to_string().as_bytes())?;
    home::write_atomic(
        &dir.join(crate::claude::MEMORY),
        crate::claude::read_environment_memory(home, env)?.as_bytes(),
    )?;
    set_writable(&dir)
}

/// 複本讓容器內的 agent 寫得到 (rootless 的 uid 對應下仍可寫)
fn set_writable(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in [crate::claude::SETTINGS, crate::claude::MEMORY] {
            let p = dir.join(name);
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o666))
                .map_err(|e| Error::io(p.display(), e))?;
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| Error::io(dir.display(), e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn environment_overrides_and_permissions_merge() {
        let global = json!({"model": "a", "env": {"X": "1", "Y": "2"}, "permissions": {"allow": ["Read"], "deny": ["Bash(rm *)"], "defaultMode": "default"}, "includeCoAuthoredBy": false});
        let env = json!({"model": "b", "env": {"Y": "3"}, "permissions": {"allow": ["Read", "Edit"], "defaultMode": "acceptEdits"}, "statusLine": {"type": "command"}});
        assert_eq!(
            merge(&global, &env),
            json!({"model": "b", "env": {"X": "1", "Y": "3"},
                "permissions": {"allow": ["Read", "Edit"], "deny": ["Bash(rm *)"], "defaultMode": "acceptEdits"},
                "includeCoAuthoredBy": false, "statusLine": {"type": "command"}})
        );
        // 其他陣列：Environment 的取代全域的
        assert_eq!(merge(&json!({"a": [1, 2]}), &json!({"a": [3]})), json!({"a": [3]}));
        // Environment 沒有設定：等於全域
        assert_eq!(merge(&global, &json!({})), global);
    }

    /// 反向：合併後再改的結果 → Environment 層；再合併回來等於修改的結果 (刪除全域的除外，列出來)
    #[test]
    fn layer_round_trips() {
        let global =
            json!({"model": "a", "env": {"X": "1"}, "permissions": {"allow": ["Read"], "deny": ["Bash(rm *)"]}});
        let edited = json!({"model": "a", "env": {"X": "1", "Z": "9"}, "permissions": {"allow": ["Read", "Edit"], "deny": ["Bash(rm *)"]}, "theme": "dark"});
        let (own, lost) = layer_from(&global, &json!({}), &edited);
        assert_eq!(
            own,
            json!({"env": {"Z": "9"}, "permissions": {"allow": ["Edit"]}, "theme": "dark"})
        );
        assert!(lost.is_empty());
        assert_eq!(merge(&global, &own), edited);
        // 刪除全域的鍵、全域清單的項目：Environment 層做不到 → 列出
        let removed = json!({"model": "b", "permissions": {"allow": []}});
        let (own, lost) = layer_from(&global, &json!({}), &removed);
        assert_eq!(own, json!({"model": "b"}));
        assert_eq!(lost, ["env", "permissions.deny", "permissions.allow \"Read\""]);
        // 沒有修改：空的 Environment 層
        assert_eq!(layer_from(&global, &json!({}), &global).0, json!({}));
    }

    /// Environment 層刻意設定、和全域相同的值 (含清單的項目)：編輯別的欄位後仍在，全域之後拿掉時不會跟著失去；
    /// 全域有而 Environment 層沒有的仍不寫入，被 agent 刪掉的也不留
    #[test]
    fn values_equal_to_the_global_stay_in_the_layer() {
        let global = json!({"model": "a", "theme": "x", "env": {"X": "1", "Y": "2"},
            "permissions": {"deny": ["Bash(x)", "Bash(y)"], "allow": ["Read"]}});
        let own = json!({"model": "a", "env": {"X": "1"}, "permissions": {"deny": ["Bash(x)", "Bash(z)"], "allow": ["Read"]}});
        let mut edited = merge(&global, &own);
        assert_eq!(layer_from(&global, &own, &edited), (own.clone(), vec![]));
        edited["theme"] = json!("dark");
        let (layer, lost) = layer_from(&global, &own, &edited);
        let mut want = own.clone();
        want["theme"] = json!("dark");
        assert_eq!((layer, lost.len()), (want, 0));
        edited["model"] = json!("b");
        edited["permissions"]["deny"] = json!(["Bash(y)", "Bash(x)"]);
        edited["permissions"]["allow"] = json!([]);
        let (layer, lost) = layer_from(&global, &own, &edited);
        assert_eq!(
            layer,
            json!({"model": "b", "theme": "dark", "env": {"X": "1"}, "permissions": {"deny": ["Bash(x)"]}})
        );
        assert_eq!(lost, ["permissions.allow \"Read\""]);
    }

    #[test]
    fn settings_text_is_checked() {
        assert_eq!(parse("").unwrap(), json!({}));
        assert!(parse("[]").is_err());
        assert!(parse("{").is_err());
        assert!(parse(&format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_SETTINGS_BYTES))).is_err());
    }

    /// 所有 Environment 都存在、都不失敗的 [`advance`]
    fn step(home: &Home, now: u64, busy: bool) -> Vec<(String, Step)> {
        let (steps, failed) = advance(home, now, &|_| busy, &|_| true).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        steps
    }

    /// 一個 Environment 失敗 (settings.json 不是 JSON) 時，其他的照常到期收回；收不回的 (開始時的全域設定壞掉) 留在
    /// PendingOff 重試，不會變成沒有提案的 Review；修好後照常完成
    #[test]
    fn one_failure_does_not_keep_others_writable() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        for env in ["api", "web"] {
            write_settings(&home, env, "{}").unwrap();
        }
        request_on(&home, "web", 10, "uran").unwrap();
        step(&home, 0, false);
        request_on(&home, "api", 10, "uran").unwrap();
        std::fs::write(settings_path(&home, "api"), "{").unwrap();
        let (steps, failed) = advance(&home, 601, &|_| false, &|_| true).unwrap();
        assert_eq!(steps, [("web".into(), Step::Ended { lost: Vec::new() })]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, "api");
        assert!(!editing(&home, "web"));
        assert_eq!(load(&home).envs["api"].phase, Phase::PendingOn, "retried");

        write_settings(&home, "api", "{}").unwrap();
        step(&home, 1000, false);
        let base = proposal_dir(&home, "api").join(BASE_FILE);
        let old = std::fs::read(&base).unwrap();
        std::fs::write(&base, "{").unwrap();
        let (steps, failed) = advance(&home, 1601, &|_| false, &|_| true).unwrap();
        assert!(steps.is_empty());
        assert_eq!(failed.len(), 1);
        assert_eq!(
            load(&home).envs["api"].phase,
            Phase::PendingOff,
            "not a review without a proposal"
        );
        std::fs::write(&base, old).unwrap();
        assert_eq!(step(&home, 1602, false).len(), 1);
        assert!(read_proposal(&home, "api").is_ok());
    }

    /// 繞過：開啟後刪掉 Environment，再新增同名的：狀態已清除，不會沒有確認就可寫；目錄也不會被重建
    #[test]
    fn state_of_a_missing_environment_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        request_on(&home, "web", 10, "uran").unwrap();
        let (steps, failed) = advance(&home, 0, &|_| false, &|_| false).unwrap();
        assert_eq!(steps, [("web".into(), Step::Dropped)]);
        assert!(failed.is_empty());
        assert!(!settings_path(&home, "web").parent().unwrap().exists());
        assert!(load(&home).envs.is_empty());
        assert!(step(&home, 1, false).is_empty());
        assert!(!editing(&home, "web"));
    }

    /// 開關的階段：開啟要等沒有 session；到期或關閉後等沒有 session 再收回；檢視後套用或捨棄
    #[test]
    fn an_unreadable_state_file_is_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        request_on(&home, "web", 10, "uran").unwrap();
        let path = home.path(home::STATE).join(STATE_FILE);
        // 較新版本寫的 (多一個欄位) 與損壞的
        let newer = format!("future = 1\n{}", std::fs::read_to_string(&path).unwrap());
        for text in [newer.as_str(), "[envs"] {
            std::fs::write(&path, text).unwrap();
            let e = request_on(&home, "api", 10, "uran").unwrap_err().0;
            assert!(e.contains("cannot be read"), "{e}");
            assert!(request_off(&home, "web").is_err());
            assert!(decide(&home, "web", false).is_err());
            assert!(advance(&home, 0, &|_| false, &|_| true).is_err());
            assert!(!editing(&home, "web"), "read-only");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn edit_phases_wait_for_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        write_settings(&home, "web", "{\"model\": \"b\"}").unwrap();
        crate::claude::write_environment_memory(&home, "web", "old rules\n").unwrap();
        assert!(request_on(&home, "web", 0, "uran").is_err());
        request_on(&home, "web", 10, "uran").unwrap();
        assert!(request_on(&home, "web", 10, "uran").is_err(), "already on");
        // 有 session：不生效
        assert!(step(&home, 1000, true).is_empty());
        assert!(!editing(&home, "web"));
        assert_eq!(step(&home, 1000, false), [("web".into(), Step::Started)]);
        assert!(editing(&home, "web"));
        let dir = edit_dir(&home.build_dir(), "web");
        assert!(
            read_text(&dir.join("settings.json"), 1 << 20)
                .unwrap()
                .contains("\"model\": \"b\"")
        );
        // agent 修改複本
        std::fs::write(dir.join("settings.json"), "{\"model\": \"c\", \"theme\": \"dark\"}").unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "new rules\n").unwrap();
        // 到期，但還有 session：等待
        assert!(step(&home, 1000 + 601, true).is_empty());
        assert_eq!(load(&home).envs["web"].phase, Phase::PendingOff);
        assert!(editing(&home, "web"), "still mounted until the sessions end");
        assert!(matches!(&step(&home, 1000 + 602, false)[..], [(env, Step::Ended { .. })] if env == "web"));
        assert_eq!(load(&home).envs["web"].phase, Phase::Review);
        let p = read_proposal(&home, "web").unwrap();
        assert_eq!(parse(&p.settings).unwrap(), json!({"model": "c", "theme": "dark"}));
        assert_eq!(p.memory, "new rules\n");
        // 套用前正本不變；套用後寫回
        assert_eq!(
            parse(&read_settings(&home, "web").unwrap()).unwrap(),
            json!({"model": "b"})
        );
        decide(&home, "web", true).unwrap();
        assert_eq!(
            parse(&read_settings(&home, "web").unwrap()).unwrap(),
            json!({"model": "c", "theme": "dark"})
        );
        assert_eq!(
            crate::claude::read_environment_memory(&home, "web").unwrap(),
            "new rules\n"
        );
        assert!(load(&home).envs.is_empty());
        assert!(decide(&home, "web", true).is_err(), "nothing to review");
    }

    /// 修改期間使用者改了全域設定 (換 model、收回一條 allow)：提案只含 agent 改的，不把舊的全域值寫進 Environment 層
    #[test]
    fn global_changes_during_the_edit_are_not_proposed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        let global = crate::claude::dir(&home).join(crate::claude::SETTINGS);
        let set_global = |v: Value| home::write_atomic(&global, v.to_string().as_bytes()).unwrap();
        set_global(json!({"model": "a", "permissions": {"allow": ["Read", "Bash(curl *)"]}}));
        request_on(&home, "web", 10, "uran").unwrap();
        step(&home, 0, false);
        let copy = edit_dir(&home.build_dir(), "web").join("settings.json");
        let mut edited = parse(&read_text(&copy, MAX_SETTINGS_BYTES).unwrap()).unwrap();
        edited["theme"] = json!("dark");
        std::fs::write(&copy, edited.to_string()).unwrap();
        set_global(json!({"model": "b", "permissions": {"allow": ["Read"]}}));
        request_off(&home, "web").unwrap();
        step(&home, 1, false);
        let p = read_proposal(&home, "web").unwrap();
        assert_eq!(parse(&p.settings).unwrap(), json!({"theme": "dark"}));
        assert!(p.lost.is_empty(), "{:?}", p.lost);
        decide(&home, "web", true).unwrap();
        assert_eq!(
            parse(&merged_text(&home, "web").unwrap()).unwrap(),
            json!({"model": "b", "permissions": {"allow": ["Read"]}, "theme": "dark"})
        );
        assert!(!proposal_dir(&home, "web").exists());
    }

    /// 繞過：agent 把複本換成 symlink (指向主機上的其他檔案)、寫入非 JSON：讀回失敗，提案保留原本的內容並說明
    #[cfg(unix)]
    #[test]
    fn copies_are_read_back_safely() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        write_settings(&home, "web", "{\"model\": \"b\"}").unwrap();
        request_on(&home, "web", 10, "uran").unwrap();
        step(&home, 0, false);
        let dir = edit_dir(&home.build_dir(), "web");
        let secret = tmp.path().join("secret.json");
        std::fs::write(&secret, "{\"token\": \"x\"}").unwrap();
        std::fs::remove_file(dir.join("settings.json")).unwrap();
        std::os::unix::fs::symlink(&secret, dir.join("settings.json")).unwrap();
        std::fs::write(dir.join("CLAUDE.md"), vec![b'a'; crate::claude::MAX_ENV_MEMORY + 1]).unwrap();
        request_off(&home, "web").unwrap();
        step(&home, 1, false);
        let p = read_proposal(&home, "web").unwrap();
        assert_eq!(parse(&p.settings).unwrap(), json!({"model": "b"}));
        assert!(!p.settings.contains("token"));
        assert_eq!(p.lost.len(), 2, "{:?}", p.lost);
        decide(&home, "web", false).unwrap();
        assert_eq!(
            parse(&read_settings(&home, "web").unwrap()).unwrap(),
            json!({"model": "b"})
        );
    }

    /// 沒有開始或中途消失的編輯不留下提案的目錄 (留著時 Environment 不能刪除、改名)：Environment 不在了、
    /// 開始前取消、複本準備失敗
    #[test]
    fn dropped_edits_leave_no_proposal() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        crate::claude::ensure(&home).unwrap();
        let dir = proposal_dir(&home, "web");
        write_settings(&home, "web", "{}").unwrap();
        request_on(&home, "web", 10, "uran").unwrap();
        step(&home, 0, false);
        assert!(dir.exists());
        advance(&home, 1, &|_| false, &|_| false).unwrap();
        assert!(!dir.exists(), "dropped");
        for cancel in [false, true] {
            request_on(&home, "web", 10, "uran").unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            if cancel {
                request_off(&home, "web").unwrap();
            } else {
                std::fs::write(settings_path(&home, "web"), "{").unwrap();
                let (_, failed) = advance(&home, 2, &|_| false, &|_| true).unwrap();
                assert_eq!(failed.len(), 1);
                write_settings(&home, "web", "{}").unwrap();
                request_off(&home, "web").unwrap();
            }
            assert!(!dir.exists(), "cancel: {cancel}");
        }
    }
}
