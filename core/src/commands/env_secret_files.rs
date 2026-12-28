//! 給 agent 的機密檔案：每個 Environment 各自的檔案，agent 在唯讀的 `/secrets/<檔名>` 讀 (`uran env secret-file`、WebUI 的環境頁)。
//!
//! 說明與遮蔽的選擇在 `environments.<名稱>.secret_files`，內容在 `~/.uran/secret-files/<Environment 的 slot>/<檔名>`，
//! 只有那個 Environment 的 agent 容器掛載那個目錄：改了立即生效，不必重建容器。同一個目錄的 [`MASK`] 列出要遮蔽的值，
//! 給容器內的 `mask-secrets.py` (agent 本來就讀得到這些檔案)。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::env_secret_files::{
    MAX_ALL_VALUES, MAX_BYTES, MAX_VALUE_BYTES, MAX_VALUES, SecretFile, SecretFileInspect, SecretFileSet,
    SecretFileUnset, SecretFileView, check_name,
};

use super::web::{Masker, OpResult, audit_first, internal, to_value, write_lock};
use super::{Context, policy};
use crate::agents::{self, EnvironmentConfig};
use crate::cli::EnvSecretFileCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::sanitize::terminal_safe;
use crate::secret_files::Content;

/// 容器內的掛載點
pub const MOUNT: &str = "/secrets";
/// 要遮蔽的值：`{"values": [["<檔名>:<key>", "<值>"], …]}`。`.` 開頭，不會與使用者的檔名相同
const MASK: &str = ".mask.json";

/// 寫檔與清理不交錯
fn lock() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn dir(home: &Home) -> PathBuf {
    home.path(home::SECRET_FILES)
}

fn slot_dir(home: &Home, slot: u32) -> PathBuf {
    dir(home).join(slot.to_string())
}

/// 名稱在用到路徑之前再檢查一次 (`settings.toml` 可以手動修改)
fn path(home: &Home, slot: u32, name: &str) -> Result<PathBuf> {
    check_name(name).map_err(|why| Error::new(format!("{name:?}: {why}")))?;
    Ok(slot_dir(home, slot).join(name))
}

/// 檔案的內容；不存在時為 `None`。symlink、權限被放寬、太大時為錯誤
fn read(home: &Home, slot: u32, name: &str) -> Result<Option<Vec<u8>>> {
    let p = path(home, slot, name)?;
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(p.display(), e)),
        Ok(_) => home::check_private(&p, false)?,
    }
    read_limited(home::open_nofollow(&p)?, &p).map(Some)
}

fn read_limited(f: std::fs::File, p: &Path) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    f.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| Error::io(p.display(), e))?;
    check_size(&body)?;
    Ok(body)
}

fn check_size(body: &[u8]) -> Result<()> {
    if body.is_empty() || body.len() > MAX_BYTES {
        return Err(Error::new("the file must have 1 byte to 64 KiB"));
    }
    Ok(())
}

/// 每個 Environment 的目錄 (掛載的來源)：0700、非 symlink
pub fn ensure_dirs(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    home::ensure_private_dir(&dir(home))?;
    for env in agents::environment_names(&cfg.environments) {
        let slot = agents::environment(&cfg.environments, &env).map_or(0, |e| e.slot);
        home::ensure_private_dir(&slot_dir(home, slot))?;
    }
    Ok(())
}

/// 編號要分給新的 Environment 之前：刪掉用過這個編號的檔案，新的看不到
pub fn clear(home: &Home, slot: u32) -> Result<()> {
    let _g = lock();
    crate::assets::remove_tree(&slot_dir(home, slot))
}

/// 依設定整理 (設定存檔後，持有全域鎖時呼叫)：刪掉沒有列出的檔案與已刪除的 Environment 的目錄，重寫 [`MASK`]。
/// 沒有列出的檔案 agent 仍讀得到，所以失敗要回報
pub fn sync(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    let root = dir(home);
    if std::fs::symlink_metadata(&root).is_err() {
        return Ok(());
    }
    let envs: Vec<&EnvironmentConfig> = agents::environment_names(&cfg.environments)
        .iter()
        .filter_map(|n| agents::environment(&cfg.environments, n))
        .collect();
    for p in list(&root)? {
        let e = envs.iter().find(|e| p == slot_dir(home, e.slot));
        let Some(e) = e.filter(|_| std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())) else {
            crate::assets::remove_tree(&p)?;
            continue;
        };
        for f in list(&p)? {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name != MASK && !e.secret_files.contains_key(name) {
                crate::assets::remove_tree(&f)?;
            }
        }
        write_mask(home, e, &[])?;
    }
    Ok(())
}

fn list(d: &Path) -> Result<Vec<PathBuf>> {
    std::fs::read_dir(d)
        .map_err(|e| Error::io(d.display(), e))?
        .map(|e| e.map(|e| e.path()).map_err(|e| Error::io(d.display(), e)))
        .collect()
}

/// (檔名與 key, 值)
type Values = Vec<(String, String)>;

fn values_of(name: &str, file: &SecretFile, content: &Content) -> Values {
    let named = |(key, v)| (format!("{name}:{key}"), v);
    content.values(file).into_iter().map(named).collect()
}

/// 這個 Environment 讀得到的檔案要遮蔽的值
fn mask_values(home: &Home, e: &EnvironmentConfig) -> Values {
    e.secret_files
        .iter()
        .filter_map(|(name, f)| Some((name, f, read(home, e.slot, name).ok()??)))
        .flat_map(|(name, f, body)| values_of(name, f, &Content::read(&body)))
        .collect()
}

/// 重寫 [`MASK`]；`more`：還沒寫進設定的值。沒有值時刪掉它，hook 就不必執行
fn write_mask(home: &Home, e: &EnvironmentConfig, more: &[(String, String)]) -> Result<()> {
    let p = slot_dir(home, e.slot).join(MASK);
    let mut values = mask_values(home, e);
    values.extend_from_slice(more);
    if values.is_empty() {
        return crate::assets::remove_tree(&p);
    }
    let text = json!({ "values": values }).to_string();
    if std::fs::read_to_string(&p).is_ok_and(|old| old == text) {
        return Ok(());
    }
    home::write_atomic(&p, text.as_bytes())
}

/// 回合與 `uran agent` 開始前：有一個檔案讀不到就是錯誤，同 [`super::env_secrets::values`]
pub fn check_ready(home: &Home, cfg: &Config, env: &str) -> Result<()> {
    let Some(e) = agents::environment(&cfg.environments, env) else {
        return Ok(());
    };
    for name in e.secret_files.keys() {
        let why = match read(home, e.slot, name) {
            Ok(Some(_)) => continue,
            // 設定跟著別台時，這台還沒有的先略過
            Ok(None) if cfg.host_access.follows.is_some() => continue,
            Ok(None) => "is missing",
            // 原因含主機路徑，agent 可能看得到這個錯誤
            Err(e) => {
                eprintln!("[uran] {}", terminal_safe(&e.0));
                "cannot be read"
            }
        };
        return Err(Error::new(format!(
            "the secret file {name} of environment {env} {why}; add it again (uran env secret-file set {env} {name} <file>, or the environment page of the WebUI) or remove it"
        )));
    }
    Ok(())
}

/// 留言、push 與交接要比對的 (`<Environment>/<檔名> (<key>)`, 值)，與讀不到的檔案 (`<Environment>/<檔名>`)
pub(super) fn known(home: &Home, cfg: &Config) -> (Values, Vec<(String, Error)>) {
    let (mut found, mut unreadable) = (Vec::new(), Vec::new());
    for (env, e) in &cfg.environments {
        for (name, f) in &e.secret_files {
            let file = format!("{env}/{name}");
            match read(home, e.slot, name) {
                Ok(Some(body)) => {
                    let c = Content::read(&body);
                    found.extend(c.values(f).into_iter().map(|(k, v)| (format!("{file} ({k})"), v)));
                    found.extend(c.sample().iter().map(|v| (file.clone(), v.clone())));
                }
                Ok(None) => {}
                Err(e) => unreadable.push((file, e)),
            }
        }
    }
    (found, unreadable)
}

/// 讀不到的檔案 (`<Environment>/<檔名>`)
pub(super) fn unreadable(home: &Home, cfg: &Config) -> Vec<String> {
    known(home, cfg).1.into_iter().map(|(n, _)| n).collect()
}

/// 設定列出、這台沒有的檔案 (設定跟著別台時)
pub(super) fn missing(home: &Home, e: &EnvironmentConfig) -> Vec<String> {
    let gone = |n: &&String| matches!(read(home, e.slot, n), Ok(None));
    e.secret_files.keys().filter(gone).cloned().collect()
}

/// `environments.list` 用：不含值
pub fn views(home: &Home, e: &EnvironmentConfig, mask: &Masker) -> Vec<SecretFileView> {
    e.secret_files
        .iter()
        .map(|(name, f)| {
            let body = read(home, e.slot, name).ok().flatten();
            SecretFileView {
                name: name.clone(),
                about: mask.text(&f.about, uran_web_proto::env_secrets::MAX_ABOUT),
                bytes: body.as_ref().map_or(0, |b| b.len() as u32),
                ready: body.is_some(),
            }
        })
        .collect()
}

/// 一次新增、換內容，或改說明與遮蔽的選擇
struct Change<'a> {
    env: &'a str,
    name: &'a str,
    file: SecretFile,
    /// `None`：內容不變
    data: Option<Vec<u8>>,
    /// `Some(true)`：已有同名的就拒絕；`Some(false)`：沒有就拒絕；`None`：都可以
    create: Option<bool>,
}

/// 檢查過、還沒存檔的變更
struct Ready {
    new: bool,
    /// 新的檔案，或遮蔽的選擇改變
    loosening: bool,
    content: Content,
    values: Values,
}

impl Change<'_> {
    /// 檢查並改 `cfg`
    fn edit(&self, home: &Home, cfg: &mut Config) -> Result<Ready> {
        check_name(self.name).map_err(|why| Error::new(format!("{}: {why}", self.name)))?;
        let Some(e) = agents::environment(&cfg.environments, self.env) else {
            return Err(Error::new(format!("no environment {}", self.env)));
        };
        let new = !e.secret_files.contains_key(self.name);
        if !new && self.create == Some(true) {
            return Err(Error::new(format!(
                "{} already exists in {}; replace it instead",
                self.name, self.env
            )));
        }
        let gone = || Error::new(format!("no secret file {} in {}", self.name, self.env));
        let old;
        let body = match &self.data {
            _ if new && self.create == Some(false) => return Err(gone()),
            Some(d) => d,
            None if new => return Err(gone()),
            None => {
                old = read(home, e.slot, self.name)?.ok_or_else(gone)?;
                &old
            }
        };
        check_size(body)?;
        let content = Content::read(body);
        let file = match e.secret_files.get(self.name) {
            // 設定跟著別台時，這台只能放內容
            Some(f) if cfg.host_access.follows.is_some() => f.clone(),
            // 換了內容後已經沒有的 key 不留在設定
            _ => {
                let mut f = self.file.clone();
                f.mask.retain(|k| content.has_key(k));
                f.plain.retain(|k| content.has_key(k));
                f
            }
        };
        let values = values_of(self.name, &file, &content);
        let old = e.secret_files.get(self.name);
        let loosening = old.is_none_or(|o| (&o.mask, &o.plain) != (&file.mask, &file.plain));
        let e = cfg.environments.entry(self.env.to_string()).or_default();
        e.secret_files.insert(self.name.to_string(), file);
        let others = EnvironmentConfig {
            secret_files: e
                .secret_files
                .iter()
                .filter(|(n, _)| *n != self.name)
                .map(|(n, f)| (n.clone(), f.clone()))
                .collect(),
            ..e.clone()
        };
        let all: Vec<_> = mask_values(home, &others).into_iter().chain(values.clone()).collect();
        if all.len() > MAX_VALUES || all.iter().map(|(_, v)| v.len()).sum::<usize>() > MAX_VALUE_BYTES {
            return Err(Error::new(format!(
                "the secret files of {} have too many values to mask (at most {MAX_VALUES}, 16 KiB together); mask fewer keys, or use a smaller file",
                self.env
            )));
        }
        // push 的指紋是所有 Environment 一起比對
        let slot = e.slot;
        let rest = cfg.environments.values().filter(|o| o.slot != slot);
        let total = all.len() + rest.map(|o| mask_values(home, o).len()).sum::<usize>();
        if total > MAX_ALL_VALUES {
            return Err(Error::new(format!(
                "the secret files of all environments have too many values to compare in pushes (at most {MAX_ALL_VALUES}); mask fewer keys, or use a smaller file"
            )));
        }
        cfg.check()?;
        Ok(Ready {
            new,
            loosening,
            content,
            values,
        })
    }

    fn event(&self, ready: &Ready) -> serde_json::Value {
        json!({"key": format!("environments.{}.secret_files", self.env), "op": if ready.new { "add" } else { "set" },
               "name": self.name, "bytes": self.data.as_ref().map(Vec::len), "value_changed": self.data.is_some(),
               "loosening": ready.loosening})
    }

    /// 先把新的值加進遮蔽的清單，再寫檔案，最後存設定。設定沒存成時，新的檔案不留下
    fn save(&self, home: &Home, cfg: &Config, ready: &Ready) -> Result<()> {
        ensure_dirs(home, cfg)?;
        let e = agents::environment(&cfg.environments, self.env).expect("checked by edit");
        {
            let _g = lock();
            write_mask(home, e, &ready.values)?;
            if let Some(d) = &self.data {
                home::write_atomic(&path(home, e.slot, self.name)?, d)?;
            }
        }
        let saved = cfg.save(home);
        // 讀不到設定時保留：可能已被引用
        let now = Config::load_readonly(home);
        now.and_then(|now| sync(home, &now)).and(saved)
    }
}

/// 從 `cfg` 移除；沒有這一個時為錯誤
fn take(cfg: &mut Config, env: &str, name: &str) -> Result<()> {
    match cfg.environments.get_mut(env).and_then(|e| e.secret_files.remove(name)) {
        Some(_) => Ok(()),
        None => Err(Error::new(format!("no secret file {name} in {env}"))),
    }
}

fn unset_event(env: &str, name: &str) -> serde_json::Value {
    json!({"key": format!("environments.{env}.secret_files"), "op": "remove", "name": name})
}

// ---------------------------------------------------------------- CLI

/// `uran env secret-file …`
pub fn cli(ctx: &mut Context, cmd: EnvSecretFileCmd) -> Result<()> {
    match cmd {
        EnvSecretFileCmd::List { env } => {
            let e = agents::environment(&ctx.cfg.environments, &env)
                .ok_or_else(|| Error::new(format!("no environment {env}")))?;
            for (name, f) in &e.secret_files {
                let state = match read(&ctx.home, e.slot, name) {
                    Ok(Some(b)) => format!("{} bytes", b.len()),
                    Ok(None) => "missing".into(),
                    Err(_) => "unreadable".into(),
                };
                println!("{name:<24} {state:<12} {}", terminal_safe(&f.about));
            }
            Ok(())
        }
        EnvSecretFileCmd::Set {
            env,
            name,
            file,
            about,
            mask,
            plain,
        } => {
            let data = file
                .map(|p| {
                    let f = std::fs::File::open(&p).map_err(|e| Error::io(p.display(), e))?;
                    read_limited(f, &p).map_err(|e| Error::new(format!("{}: {}", p.display(), e.0)))
                })
                .transpose()?;
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            let old = agents::environment(&cfg.environments, &env).and_then(|e| e.secret_files.get(&name).cloned());
            let mut chosen = old.unwrap_or_default();
            if let Some(a) = about {
                chosen.about = a;
            }
            chosen.mask.retain(|k| !plain.contains(k) && !mask.contains(k));
            chosen.plain.retain(|k| !plain.contains(k) && !mask.contains(k));
            chosen.mask.extend(mask.iter().cloned());
            chosen.plain.extend(plain.iter().cloned());
            let change = Change {
                env: &env,
                name: &name,
                file: chosen,
                data,
                create: None,
            };
            let ready = change.edit(&ctx.home, &mut cfg)?;
            if let Some(k) = mask.iter().chain(&plain).find(|k| !ready.content.has_key(k)) {
                return Err(Error::new(format!("{name} has no key {}", terminal_safe(k))));
            }
            change.save(&ctx.home, &cfg, &ready)?;
            ctx.cfg = cfg;
            policy::audit(ctx, change.event(&ready));
            report(&env, &name, &ready.content, &ctx.cfg);
            Ok(())
        }
        EnvSecretFileCmd::Unset { env, name } => {
            let _lock = policy::lock_and_reload(ctx)?;
            let mut cfg = ctx.cfg.clone();
            take(&mut cfg, &env, &name)?;
            cfg.save(&ctx.home)?;
            ctx.cfg = cfg;
            policy::audit(ctx, unset_event(&env, &name));
            sync(&ctx.home, &ctx.cfg)?;
            println!(
                "removed {name}; programs that already read it keep its content, so revoke it at its provider to stop its use"
            );
            Ok(())
        }
    }
}

/// 存檔後：哪些遮蔽、哪些沒有
fn report(env: &str, name: &str, content: &Content, cfg: &Config) {
    let file = agents::environment(&cfg.environments, env).and_then(|e| e.secret_files.get(name).cloned());
    let found = content.keys(&file.unwrap_or_default());
    let names = |pick: &dyn Fn(&uran_web_proto::env_secret_files::FileKey) -> bool| -> String {
        let l: Vec<String> = found
            .keys
            .iter()
            .filter(|k| pick(k))
            .map(|k| terminal_safe(&k.key))
            .collect();
        l.join(", ")
    };
    let rows = [
        ("masked", names(&|k| k.masked)),
        ("not masked", names(&|k| !k.masked && !k.short)),
        ("too short to mask", names(&|k| k.short)),
    ];
    for (what, keys) in rows.iter().filter(|(_, k)| !k.is_empty()) {
        println!("{what}: {keys}");
    }
    if found.always > 0 {
        println!("masked without a key (private keys, tokens): {}", found.always);
    }
    if found.binary && content.sample().is_empty() {
        println!("not text: it is neither masked nor compared in pushes");
    } else if found.binary {
        println!("not text: it is not masked, only compared in pushes and handoffs");
    }
    println!("saved; agents in {env} can read {MOUNT}/{name} now");
    if found.ssh_key {
        eprintln!(
            "[uran] warning: this is an SSH private key; with `uran ssh add`, agents can log in without reading it"
        );
    }
    if found.connector {
        eprintln!(
            "[uran] warning: with a GitLab or GitHub token, agents can call the API directly, without uran's approvals and secret scan"
        );
    }
}

// ---------------------------------------------------------------- WebUI

fn safe(e: Error) -> String {
    terminal_safe(&e.0)
}

fn decode(data: &uran_web_proto::env_secret_files::FileData) -> std::result::Result<Vec<u8>, String> {
    crate::tls::base64_decode(data.expose()).ok_or_else(|| "the uploaded data is not valid".into())
}

/// `env_secret_files.inspect`：只回 key 的名稱
pub(super) fn inspect(ctx: &Context, mask: &Masker, a: &SecretFileInspect) -> OpResult {
    let cfg = Config::load_readonly(&ctx.home).map_err(internal)?;
    let env = a.environment.as_str();
    let e = agents::environment(&cfg.environments, env).ok_or_else(|| format!("no environment {env}"))?;
    let gone = |n: &str| format!("no secret file {n} in {env}");
    let file = match &a.name {
        Some(n) => e.secret_files.get(n).ok_or_else(|| gone(n))?.clone(),
        None => SecretFile::default(),
    };
    let body = match (&a.data, &a.name) {
        (Some(d), _) => decode(d)?,
        (None, Some(n)) => read(&ctx.home, e.slot, n).map_err(internal)?.ok_or_else(|| gone(n))?,
        (None, None) => return Err("a name or data is required".into()),
    };
    check_size(&body).map_err(safe)?;
    let mut found = Content::read(&body).keys(&file);
    // key 本身是已設定的秘密時不顯示
    found.keys.retain(|k| !mask.has_secret(&k.key));
    to_value(found)
}

/// `env_secret_files.set`：內容不出現在錯誤、稽核與回覆中
pub(super) fn set(ctx: &Context, mask: &Masker, actor: &Username, a: &SecretFileSet) -> OpResult {
    let change = Change {
        env: a.environment.as_str(),
        name: &a.name,
        file: SecretFile {
            about: a.about.clone(),
            mask: a.mask.clone(),
            plain: a.plain.clone(),
        },
        data: a.data.as_ref().map(decode).transpose()?,
        create: Some(a.create),
    };
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    let ready = change.edit(&ctx.home, &mut cfg).map_err(safe)?;
    audit_first(ctx, "settings_changed", Some(actor), change.event(&ready))?;
    // 先加入遮蔽，再寫檔：之後任何回覆都不會含新的值
    for (_, v) in &ready.values {
        mask.add(v);
        super::chat::add_secret(v);
    }
    change.save(&ctx.home, &cfg, &ready).map_err(internal)?;
    Ok(json!({}))
}

/// `env_secret_files.unset`
pub(super) fn unset(ctx: &Context, actor: &Username, a: &SecretFileUnset) -> OpResult {
    let env = a.environment.as_str();
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    take(&mut cfg, env, &a.name).map_err(safe)?;
    audit_first(ctx, "settings_changed", Some(actor), unset_event(env, &a.name))?;
    cfg.save(&ctx.home).map_err(internal)?;
    sync(&ctx.home, &cfg).map_err(internal)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::web::{Limiter, handle};
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt;

    const VALUE: &str = "hunter2 correct-horse";
    const ENV_FILE: &str = "DB_PASSWORD=hunter2 correct-horse\nMODE=production\n";

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        for (name, slot) in [("web", 1), ("api", 2)] {
            let e = EnvironmentConfig {
                slot,
                ..Default::default()
            };
            cfg.environments.insert(name.into(), e);
        }
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call_with(c: &Context, mask: &Masker, op: &str, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(c, mask, &Limiter::default(), line.as_bytes())).unwrap()
    }

    fn call(c: &Context, op: &str, args: Value) -> Value {
        call_with(c, &Masker::new(&[]), op, args)
    }

    fn b64(text: &str) -> Value {
        json!(crate::sanitize::base64(text.as_bytes()))
    }

    fn args(name: &str, data: Value, create: bool) -> Value {
        json!({"environment": "web", "name": name, "about": "for the API", "data": data, "mask": [], "plain": [], "create": create})
    }

    fn audits(c: &Context) -> String {
        std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    fn names(d: &Path) -> Vec<String> {
        let mut l: Vec<String> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().into_string().unwrap())
            .collect();
        l.sort();
        l
    }

    fn cfg(c: &Context) -> Config {
        Config::load_readonly(&c.home).unwrap()
    }

    fn masked(c: &Context) -> Value {
        let text = std::fs::read_to_string(slot_dir(&c.home, 1).join(MASK)).unwrap_or("{}".into());
        serde_json::from_str::<Value>(&text).unwrap()["values"].clone()
    }

    #[test]
    fn a_file_is_added_changed_replaced_and_removed_without_showing_its_content() {
        let (_t, c) = ctx();
        let mask = Masker::new(&[]);
        let r = call_with(&c, &mask, "env_secret_files.set", args("app.env", b64(ENV_FILE), true));
        assert_eq!(r["ok"], true, "{r}");
        let p = slot_dir(&c.home, 1).join("app.env");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), ENV_FILE);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(
            names(&slot_dir(&c.home, 2)).is_empty(),
            "other environments do not get it"
        );
        assert!(!mask.text(VALUE, 99).contains("hunter2"), "masked at once");
        assert_eq!(masked(&c), json!([["app.env:DB_PASSWORD", VALUE]]));
        assert!(check_ready(&c.home, &cfg(&c), "web").is_ok());
        assert_eq!(
            known(&c.home, &cfg(&c)).0,
            [("web/app.env (DB_PASSWORD)".into(), VALUE.into())]
        );

        let e = call(&c, "env_secret_files.set", args("app.env", b64("A=b"), true));
        assert!(e["error"].as_str().unwrap().contains("already exists"), "{e}");
        // 不換內容，只改遮蔽的選擇；檔案裡沒有的 key 不留下
        let mut choose = args("app.env", Value::Null, false);
        choose["mask"] = json!(["MODE", "GONE"]);
        assert_eq!(call(&c, "env_secret_files.set", choose)["ok"], true);
        assert_eq!(cfg(&c).environments["web"].secret_files["app.env"].mask, ["MODE"]);
        assert_eq!(masked(&c).as_array().unwrap().len(), 2);

        let list = call(&c, "environments.list", json!({}));
        let web = list["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "web")
            .unwrap();
        assert_eq!(
            web["secret_files"],
            json!([{"name": "app.env", "about": "for the API", "bytes": ENV_FILE.len(), "ready": true}])
        );
        // 存著的選擇，換內容時也看得到
        for data in [Value::Null, b64("MODE=staging-1")] {
            let a = json!({"environment": "web", "name": "app.env", "data": data});
            let r = call(&c, "env_secret_files.inspect", a);
            let keys = r["result"]["keys"].as_array().unwrap();
            let mode = keys.iter().find(|k| k["key"] == "MODE").unwrap();
            assert_eq!(
                (&mode["masked"], &mode["default"]),
                (&json!(true), &json!(false)),
                "{r}"
            );
        }

        let new = call(
            &c,
            "env_secret_files.set",
            args("app.env", b64("API_KEY=replaced-value"), false),
        );
        assert_eq!(new["ok"], true, "{new}");
        assert_eq!(masked(&c), json!([["app.env:API_KEY", "replaced-value"]]));

        let toml = std::fs::read_to_string(c.home.path(home::SETTINGS)).unwrap();
        let seen = format!("{r}{e}{list}{new}{toml}{}", audits(&c));
        for v in ["hunter2", "replaced-value", "production"] {
            assert!(!seen.contains(v), "{v} is shown");
        }
        assert!(audits(&c).contains("environments.web.secret_files"));

        let gone = json!({"environment": "web", "name": "app.env"});
        assert_eq!(call(&c, "env_secret_files.unset", gone.clone())["ok"], true);
        assert!(names(&slot_dir(&c.home, 1)).is_empty());
        assert_eq!(call(&c, "env_secret_files.unset", gone)["ok"], false);
        // 已經移除的不能以「更換」加回來
        let r = call(&c, "env_secret_files.set", args("app.env", b64(ENV_FILE), false));
        assert!(r["error"].as_str().unwrap().contains("no secret file"), "{r}");
        assert!(cfg(&c).environments["web"].secret_files.is_empty());
    }

    /// 繞過：titania 被攻破時直接送的參數。都不留下設定與檔案，也不寫到別的地方
    #[test]
    fn bad_requests_leave_nothing_behind() {
        let (_t, c) = ctx();
        let before = std::fs::read_to_string(c.home.path(home::SETTINGS)).unwrap();
        let many: String = (0..=MAX_VALUES)
            .map(|i| format!("KEY_{i}=value-number-{i}\n"))
            .collect();
        for (k, v) in [
            ("environment", json!("missing")),
            ("environment", json!("../web")),
            ("environment", json!("2")),
            ("name", json!("../2/app.env")),
            ("name", json!("..")),
            ("name", json!(".mask.json")),
            ("name", json!(".MASK.json")),
            ("name", json!("/etc/passwd")),
            ("name", json!("a/b")),
            ("name", json!("a\\b")),
            ("name", json!("%2e%2e%2fapp.env")),
            ("name", json!("a\nb")),
            ("name", json!("a\u{0}")),
            ("name", json!("")),
            ("data", json!("")),
            ("data", json!("not base64!")),
            ("data", Value::Null),
            ("data", b64(&"x".repeat(MAX_BYTES + 1))),
            ("data", b64(&many)),
            ("mask", json!(["a\nb"])),
            ("extra", json!(1)),
        ] {
            let mut a = args("app.env", b64(ENV_FILE), true);
            a[k] = v.clone();
            let r = call(&c, "env_secret_files.set", a);
            assert_eq!(r["ok"], false, "{k}: {v}");
            assert!(!r.to_string().contains("hunter2"));
        }
        assert_eq!(std::fs::read_to_string(c.home.path(home::SETTINGS)).unwrap(), before);
        assert!(names(&dir(&c.home)).is_empty());
        // 只差大小寫的在 macOS 是同一個檔案
        assert_eq!(
            call(&c, "env_secret_files.set", args("app.env", b64("A=b"), true))["ok"],
            true
        );
        assert_eq!(
            call(&c, "env_secret_files.set", args("App.env", b64("A=c"), true))["ok"],
            false
        );
        assert_eq!(names(&slot_dir(&c.home, 1)), ["app.env"]);
    }

    /// symlink 換掉的檔案不讀、不跟著寫；檔案不見時回合不開始
    #[test]
    fn a_link_is_refused_and_a_missing_file_stops_the_turn() {
        let (t, c) = ctx();
        call(&c, "env_secret_files.set", args("app.env", b64(ENV_FILE), true));
        let p = slot_dir(&c.home, 1).join("app.env");
        let outside = t.path().join("outside");
        std::fs::write(&outside, "TOKEN=from-outside").unwrap();
        std::fs::remove_file(&p).unwrap();
        let why = check_ready(&c.home, &cfg(&c), "web").unwrap_err().0;
        assert!(
            why.contains("is missing") && why.contains("uran env secret-file set web app.env"),
            "{why}"
        );
        assert!(check_ready(&c.home, &cfg(&c), "api").is_ok());
        assert!(crate::commands::env_secrets::values(&c.home, &cfg(&c), "web").is_err());
        assert_eq!(missing(&c.home, &cfg(&c).environments["web"]), ["app.env"]);

        std::os::unix::fs::symlink(&outside, &p).unwrap();
        let why = check_ready(&c.home, &cfg(&c), "web").unwrap_err().0;
        assert!(why.contains("cannot be read") && !why.contains("outside"), "{why}");
        let (values, unreadable) = known(&c.home, &cfg(&c));
        assert!(values.is_empty() && unreadable[0].0 == "web/app.env");
        let r = call(&c, "env_secret_files.set", args("app.env", b64("A=new"), false));
        assert_eq!(r["ok"], false, "{r}");
        let gone = json!({"environment": "web", "name": "app.env"});
        assert_eq!(call(&c, "env_secret_files.unset", gone)["ok"], true);
        assert!(std::fs::symlink_metadata(&p).is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "TOKEN=from-outside");
    }

    /// 不在設定裡的檔案、已刪除的 Environment 的目錄都刪掉，編號重用時看不到
    #[test]
    fn unlisted_files_and_directories_are_removed() {
        let (_t, c) = ctx();
        call(&c, "env_secret_files.set", args("app.env", b64(ENV_FILE), true));
        std::fs::write(slot_dir(&c.home, 1).join("left.pem"), "x").unwrap();
        std::fs::create_dir(slot_dir(&c.home, 9)).unwrap();
        sync(&c.home, &cfg(&c)).unwrap();
        assert_eq!(names(&slot_dir(&c.home, 1)), [MASK, "app.env"]);
        assert!(!slot_dir(&c.home, 9).exists());
        let mut without = cfg(&c);
        without.environments.remove("web");
        sync(&c.home, &without).unwrap();
        assert!(!slot_dir(&c.home, 1).exists());
        ensure_dirs(&c.home, &cfg(&c)).unwrap();
        assert_eq!(names(&dir(&c.home)), ["0", "1", "2"]);
    }

    #[test]
    fn inspect_lists_keys_only() {
        let (_t, c) = ctx();
        let r = call(
            &c,
            "env_secret_files.inspect",
            json!({"environment": "web", "name": null, "data": b64(ENV_FILE)}),
        );
        assert_eq!(
            r["result"]["keys"][0],
            json!({"key": "DB_PASSWORD", "default": true, "masked": true, "short": false})
        );
        assert!(!r.to_string().contains("hunter2") && !r.to_string().contains("production"));
        assert!(names(&dir(&c.home)).is_empty(), "nothing is saved");
        // key 本身是已設定的秘密時不顯示
        let mask = Masker::new(&["correct-horse-battery".to_string()]);
        let data = b64(r#"{"users": {"correct-horse-battery": "administrator"}}"#);
        let a = json!({"environment": "web", "name": null, "data": data});
        assert_eq!(
            call_with(&c, &mask, "env_secret_files.inspect", a)["result"]["keys"],
            json!([])
        );
        for name in [Value::Null, json!("gone")] {
            let a = json!({"environment": "web", "name": name, "data": null});
            assert_eq!(call(&c, "env_secret_files.inspect", a)["ok"], false);
        }
    }

    /// 所有 Environment 合計的上限；daemon 的設定不因此變成待套用
    #[test]
    fn files_of_all_environments_share_the_push_limit() {
        let (_t, c) = ctx();
        let keys = |n: usize, v: &str| -> String { (0..n).map(|i| format!("KEY_{i}={v}-number-{i}\n")).collect() };
        let set = |env: &str, text: &str, create: bool| {
            let mut a = args("a.env", b64(text), create);
            a["environment"] = json!(env);
            call(&c, "env_secret_files.set", a)
        };
        let stamp = || crate::commands::daemon::config_stamp_of(&c.home, &cfg(&c)).unwrap();
        let before = stamp();
        assert_eq!(set("web", &keys(MAX_VALUES, "value"), true)["ok"], true);
        assert_eq!(stamp(), before);
        let mut full = cfg(&c);
        for slot in 3..=(MAX_ALL_VALUES / MAX_VALUES + 1) as u32 {
            let mut e = full.environments["web"].clone();
            e.slot = slot;
            full.environments.insert(format!("e{slot}"), e);
            home::ensure_private_dir(&slot_dir(&c.home, slot)).unwrap();
            let text = keys(MAX_VALUES, &format!("v{slot}"));
            home::write_atomic(&slot_dir(&c.home, slot).join("a.env"), text.as_bytes()).unwrap();
        }
        full.save(&c.home).unwrap();
        let r = set("api", &keys(1, "one-more"), true);
        assert!(r["error"].as_str().unwrap().contains("all environments"), "{r}");
        let r = set("web", &keys(MAX_VALUES, "other"), false);
        assert_eq!(r["ok"], true, "replacing still fits: {r}");
    }

    /// 內容 (含不是文字的) 貼到留言或交接時擋下
    #[test]
    fn copies_are_found() {
        let (_t, c) = ctx();
        let mut raw: Vec<u8> = (0..900u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        raw[0] = 0;
        call(&c, "env_secret_files.set", args("app.env", b64(ENV_FILE), true));
        call(
            &c,
            "env_secret_files.set",
            args("key.p12", json!(crate::sanitize::base64(&raw)), true),
        );
        let secrets: Vec<String> = known(&c.home, &cfg(&c)).0.into_iter().map(|(_, v)| v).collect();
        assert_eq!(secrets.len(), 3);
        for text in ["pw: hunter2 correct-horse", "hunter2\ncorrect-horse"] {
            assert!(crate::sanitize::has_secret(text, &secrets), "{text}");
        }
        raw.extend_from_slice(b"edited elsewhere");
        assert!(crate::sanitize::has_secret(&String::from_utf8_lossy(&raw), &secrets));
        assert!(!crate::sanitize::has_secret("MODE=production", &secrets));
    }
}
