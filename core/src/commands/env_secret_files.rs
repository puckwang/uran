//! 給 agent 的機密檔案：每個 Environment 各自的檔案，agent 在唯讀的 `/secrets/<檔名>` 讀 (`uran env secret-file`、WebUI 的環境頁)。
//!
//! 說明與遮蔽的選擇在 `environments.<名稱>.secret_files`，內容在 `~/.uran/secret-files/<Environment 的 slot>/<檔名>`，
//! 只有那個 Environment 的 agent 容器掛載那個目錄：改了立即生效，不必重建容器。同一個目錄的 [`MASK`] 列出要遮蔽的值，
//! 給容器內的 `mask-secrets.py` (agent 本來就讀得到這些檔案)：`{"values": [["<檔名>:<key>", "<值>"], …]}`。
//! 暫停的檔案移到 `~/.uran/secret-files/<slot>.paused/`：沒有容器掛載它，agent 立即讀不到；[`MASK`] 也不列它的值。
//! 暫停中的值 (含 secret) 不進容器：[`PAUSED`] 告訴 hook 把 tool 的結果交給 core 比對 ([`mask_paused`])。
//!
//! 開啟加密時 ([`vault`])，正本都在 [`vault::FILES`] (暫停的也是，不搬動)，掛給 agent 的目錄只在 uran 執行時有明文
//! ([`ensure_dirs`]、[`remove_plain`])，不含暫停的。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::env_secret_files::{
    MAX_ALL_VALUES, MAX_BYTES, MAX_VALUE_BYTES, MAX_VALUES, SecretFile, SecretFileInspect, SecretFileSet,
    SecretFileUnset, SecretFileView, SecretFilesPause, check_name,
};

use super::web::{Masker, OpResult, audit_first, internal, to_value, write_lock};
use super::{Context, policy};
use crate::agents::{self, EnvironmentConfig};
use crate::cli::EnvSecretFileCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::sanitize::terminal_safe;
use crate::secret_files::{Content, MASK};
use crate::vault;

/// 容器內的掛載點
pub const MOUNT: &str = "/secrets";
/// 這個 Environment 有暫停中的 secret 或機密檔案時存在，沒有內容
const PAUSED: &str = ".paused";
/// 有內容要在呼叫工具前掃描時存在：要檢查的工具類別 ([`super::tool_scan::marker`])
const SCAN: &str = ".scan";
/// 要檢查工具的結果時存在：來源 ([`super::result_scan::marker`])
const RESULTS: &str = ".scan-results";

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

/// 暫停的檔案：不掛進任何容器
fn paused_dir(home: &Home, slot: u32) -> PathBuf {
    dir(home).join(format!("{slot}.paused"))
}

fn dir_of(home: &Home, slot: u32, paused: bool) -> PathBuf {
    if paused {
        paused_dir(home, slot)
    } else {
        slot_dir(home, slot)
    }
}

/// 正本的位置 (資料目錄下的相對路徑)。名稱在用到路徑之前再檢查一次 (`settings.toml` 可以手動修改)
fn path(home: &Home, e: &EnvironmentConfig, name: &str) -> Result<String> {
    check_name(name).map_err(|why| Error::new(format!("{name:?}: {why}")))?;
    let (dir, slot) = (home::SECRET_FILES, e.slot);
    Ok(if vault::on(home) {
        format!("{}/{slot}/{name}", vault::FILES)
    } else if e.secret_files.get(name).is_some_and(|f| f.paused) {
        format!("{dir}/{slot}.paused/{name}")
    } else {
        format!("{dir}/{slot}/{name}")
    })
}

/// 檔案的內容；不存在時為 `None`。symlink、權限被放寬、太大時為錯誤
fn read(home: &Home, e: &EnvironmentConfig, name: &str) -> Result<Option<Vec<u8>>> {
    let rel = path(home, e, name)?;
    let p = home.path(&rel);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(p.display(), e)),
        Ok(_) => home::check_private(&p, false)?,
    }
    let mut body = Vec::new();
    home::open_nofollow(&p)?
        .take((MAX_BYTES + vault::OVERHEAD) as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| Error::io(p.display(), e))?;
    let body = vault::open(home, &rel, body)?;
    check_size(&body)?;
    Ok(Some(body))
}

/// 沒有加密的檔案
fn read_private(p: &Path) -> Result<Vec<u8>> {
    home::check_private(p, false)?;
    read_limited(home::open_nofollow(p)?, p)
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

/// 每個 Environment 的目錄 (掛載的來源)：0700、非 symlink。開啟加密時寫入明文
pub fn ensure_dirs(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    write_plain(home, cfg)
}

fn write_plain(home: &Home, cfg: &Config) -> Result<()> {
    home::ensure_private_dir(&dir(home))?;
    for env in agents::environment_names(&cfg.environments) {
        let slot = agents::environment(&cfg.environments, &env).map_or(0, |e| e.slot);
        home::ensure_private_dir(&slot_dir(home, slot))?;
        if let Some(e) = agents::environment(&cfg.environments, &env) {
            mark(home, e)?;
        }
        mark_scan(home, cfg, slot)?;
    }
    if !vault::on(home) {
        return Ok(());
    }
    cfg.environments.values().try_for_each(|e| expose(home, e))
}

fn write_changed(p: &Path, body: &[u8]) -> Result<()> {
    if std::fs::read(p).is_ok_and(|old| old == body) {
        return Ok(());
    }
    home::write_atomic(p, body)
}

/// 開啟加密時，uran 停止後刪掉給 agent 的明文
pub fn remove_plain(home: &Home) -> Result<()> {
    let _g = lock();
    if !vault::on(home) {
        return Ok(());
    }
    crate::assets::remove_tree(&dir(home))
}

/// 關閉加密前：明文改回正本
pub fn restore_plain(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    write_plain(home, cfg)?;
    // 讀不到的不能當作沒有：加密的正本接著會刪除
    for (env, e) in &cfg.environments {
        for (name, f) in &e.secret_files {
            let body = read(home, e, name).map_err(|e| Error::new(format!("the secret file {name} of {env}: {e}")))?;
            // 暫停的不放進掛載的目錄
            if let Some(body) = body.filter(|_| f.paused) {
                home::ensure_private_dir(&paused_dir(home, e.slot))?;
                write_changed(&paused_dir(home, e.slot).join(name), &body)?;
            }
        }
    }
    Ok(())
}

/// 依設定寫入或刪掉 [`PAUSED`]
fn mark(home: &Home, e: &EnvironmentConfig) -> Result<()> {
    let p = slot_dir(home, e.slot).join(PAUSED);
    if e.secrets_paused.is_empty() && !e.secret_files.values().any(|f| f.paused) {
        return crate::assets::remove_tree(&p);
    }
    // 開啟加密時，目錄只在 uran 執行時存在 (由 ensure_dirs 建立)：先建立的話，停著時也會寫入明文
    if vault::on(home) && std::fs::symlink_metadata(slot_dir(home, e.slot)).is_err() {
        return Ok(());
    }
    home::ensure_private_dir(&dir(home))?;
    home::ensure_private_dir(&slot_dir(home, e.slot))?;
    home::write_atomic(&p, b"")
}

/// 依設定寫入或刪掉 [`SCAN`]、[`RESULTS`]
fn mark_scan(home: &Home, cfg: &Config, slot: u32) -> Result<()> {
    // 目錄不在時沒有容器掛著它；啟動時由 [`ensure_dirs`] 建立
    if std::fs::symlink_metadata(slot_dir(home, slot)).is_err() {
        return Ok(());
    }
    for (name, text) in [
        (SCAN, super::tool_scan::marker(cfg)),
        (RESULTS, super::result_scan::marker(cfg)),
    ] {
        let p = slot_dir(home, slot).join(name);
        match text {
            None => crate::assets::remove_tree(&p)?,
            Some(text) if std::fs::read_to_string(&p).is_ok_and(|old| old == text) => {}
            Some(text) => home::write_atomic(&p, text.as_bytes())?,
        }
    }
    Ok(())
}

/// 掃描的規則改變後，每個 Environment 的 [`SCAN`]
pub(super) fn mark_all(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    for env in agents::environment_names(&cfg.environments) {
        let slot = agents::environment(&cfg.environments, &env).map_or(0, |e| e.slot);
        mark_scan(home, cfg, slot)?;
    }
    Ok(())
}

/// secret 暫停、恢復或移除後
pub(super) fn mark_env(home: &Home, cfg: &Config, env: &str) -> Result<()> {
    let _g = lock();
    agents::environment(&cfg.environments, env).map_or(Ok(()), |e| mark(home, e))
}

/// 編號要分給新的 Environment 之前：刪掉用過這個編號的檔案，新的看不到
pub fn clear(home: &Home, slot: u32) -> Result<()> {
    let _g = lock();
    crate::assets::remove_tree(&slot_dir(home, slot))?;
    crate::assets::remove_tree(&paused_dir(home, slot))?;
    crate::assets::remove_tree(&home.path(vault::FILES).join(slot.to_string()))
}

/// 檔案放到該在的目錄：暫停的移出掛載的目錄，恢復的移回去。目的地已有時以它為準，另一份由 [`sync`] 刪掉。
/// 只處理 `pick` 選的；一個失敗不影響其他的
fn arrange(home: &Home, e: &EnvironmentConfig, pick: impl Fn(&SecretFile) -> bool) -> Vec<Error> {
    let mut more = Vec::new();
    let mut one = |name: &str, f: &SecretFile| {
        let Some((from, to)) = misplaced(home, e, name, f)? else {
            return Ok(());
        };
        home::ensure_private_dir(&dir_of(home, e.slot, f.paused))?;
        if !f.paused {
            // 先加入要遮蔽的值，agent 才看得到檔案 (同新增)
            more.extend(values_of(name, f, &Content::read(&read_private(&from)?)));
            write_mask(home, e, &more)?;
        }
        std::fs::rename(&from, &to).map_err(|e| Error::io(from.display(), e))
    };
    let picked = e.secret_files.iter().filter(|(_, f)| pick(f));
    picked.filter_map(|(name, f)| one(name, f).err()).collect()
}

/// 不在該在的目錄的檔案：(現在的位置, 該在的位置)。加密的正本不搬動，掛載的目錄裡的只是副本
fn misplaced(home: &Home, e: &EnvironmentConfig, name: &str, f: &SecretFile) -> Result<Option<(PathBuf, PathBuf)>> {
    let to = home.path(&path(home, e, name)?);
    if vault::on(home) {
        return Ok(None);
    }
    let from = dir_of(home, e.slot, !f.paused).join(name);
    let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    Ok((there(&from) && !there(&to)).then_some((from, to)))
}

/// 存設定之前，先把要暫停的移出掛載的目錄：存好後不會顯示暫停卻還讀得到
fn move_out(home: &Home, e: &EnvironmentConfig) -> Result<()> {
    mark(home, e)?;
    if vault::on(home) {
        let paused = e.secret_files.iter().filter(|(_, f)| f.paused);
        return paused
            .map(|(name, _)| {
                check_name(name)
                    .map(|()| name)
                    .map_err(|why| Error::new(format!("{name:?}: {why}")))
            })
            .try_for_each(|name| crate::assets::remove_tree(&slot_dir(home, e.slot).join(name?)));
    }
    arrange(home, e, |f| f.paused).into_iter().next().map_or(Ok(()), Err)
}

/// [`move_out`] 全部的 Environment (設定跟著別台時)
pub(super) fn move_paused_out(home: &Home, cfg: &Config) -> Result<()> {
    let _g = lock();
    environments(cfg).iter().try_for_each(|e| move_out(home, e))
}

fn environments(cfg: &Config) -> Vec<&EnvironmentConfig> {
    agents::environment_names(&cfg.environments)
        .iter()
        .filter_map(|n| agents::environment(&cfg.environments, n))
        .collect()
}

/// 依設定整理 (持有全域鎖時呼叫)：檔案放到該在的目錄 ([`arrange`])，刪掉沒有列出的檔案與已刪除的 Environment 的目錄，
/// 重寫 [`MASK`]。沒有列出與暫停的檔案留在原處時 agent 仍讀得到，所以失敗要回報；其他的照樣整理
pub fn sync(home: &Home, cfg: &Config) -> Result<()> {
    settle(home, cfg).into_iter().next().map_or(Ok(()), |(_, e)| Err(e))
}

/// 同 [`sync`]，只回報這個 Environment 的失敗：別的有問題時不擋這裡的操作
pub(super) fn sync_for(home: &Home, cfg: &Config, env: &str) -> Result<()> {
    let own = agents::environment(&cfg.environments, env).map(|e| e.slot);
    let mut failed = settle(home, cfg).into_iter();
    failed
        .find(|(slot, _)| slot.is_none() || *slot == own)
        .map_or(Ok(()), |(_, e)| Err(e))
}

/// 沒做到的：(Environment 的編號，不屬於任何一個時為 `None`；原因)
fn settle(home: &Home, cfg: &Config) -> Vec<(Option<u32>, Error)> {
    let _g = lock();
    let root = dir(home);
    let envs = environments(cfg);
    let mut failed = Vec::new();
    for e in &envs {
        failed.extend(mark(home, e).err().map(|why| (Some(e.slot), why)));
    }
    // 加密的正本不分暫停；掛載的目錄旁也不該有暫停的明文
    let sealed = vault::on(home);
    if sealed {
        failed.extend(prune_sealed(home, &envs));
    }
    if std::fs::symlink_metadata(&root).is_err() {
        return failed;
    }
    for e in &envs {
        failed.extend(arrange(home, e, |_| true).into_iter().map(|why| (Some(e.slot), why)));
    }
    let dirs = list(&root).unwrap_or_else(|why| {
        failed.push((None, why));
        Vec::new()
    });
    for p in dirs {
        let of = |paused: bool| {
            let mut all = envs.iter();
            all.find(|e| p == dir_of(home, e.slot, paused)).map(|e| (*e, paused))
        };
        let kept = of(false).or_else(|| of(true).filter(|_| !sealed));
        let Some((e, paused)) = kept.filter(|_| std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())) else {
            failed.extend(crate::assets::remove_tree(&p).err().map(|why| (None, why)));
            continue;
        };
        failed.extend(tidy(home, e, &p, paused).into_iter().map(|why| (Some(e.slot), why)));
    }
    if sealed {
        // 恢復的立即給執行中的 agent
        failed.extend(
            envs.iter()
                .filter_map(|e| expose(home, e).err().map(|why| (Some(e.slot), why))),
        );
    }
    failed
}

/// 刪掉設定沒有列出的加密的正本
fn prune_sealed(home: &Home, envs: &[&EnvironmentConfig]) -> Vec<(Option<u32>, Error)> {
    let root = home.path(vault::FILES);
    if std::fs::symlink_metadata(&root).is_err() {
        return Vec::new();
    }
    let mut failed = Vec::new();
    for d in list(&root).unwrap_or_else(|why| {
        failed.push((None, why));
        Vec::new()
    }) {
        let own = envs.iter().find(|e| d == root.join(e.slot.to_string()));
        let Some(e) = own.filter(|_| std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir())) else {
            failed.extend(crate::assets::remove_tree(&d).err().map(|why| (None, why)));
            continue;
        };
        let gone = |f: &PathBuf| {
            !f.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| e.secret_files.contains_key(n))
        };
        let removed = list(&d).and_then(|l| {
            l.iter()
                .filter(|f| gone(f))
                .try_for_each(|f| crate::assets::remove_tree(f))
        });
        failed.extend(removed.err().map(|why| (Some(e.slot), why)));
    }
    failed
}

/// 開啟加密時，把沒有暫停的明文放進掛載的目錄。目錄不在 (uran 停著) 時不寫；讀不到的由 [`check_ready`] 說明
fn expose(home: &Home, e: &EnvironmentConfig) -> Result<()> {
    let to = slot_dir(home, e.slot);
    if std::fs::symlink_metadata(&to).is_err() {
        return Ok(());
    }
    // 先寫遮蔽的清單，agent 才看得到檔案
    write_mask(home, e, &[])?;
    for (name, _) in e.secret_files.iter().filter(|(_, f)| !f.paused) {
        if let Ok(Some(body)) = read(home, e, name) {
            write_changed(&to.join(name), &body)?;
        }
    }
    Ok(())
}

/// 一個目錄：刪掉不該在這裡的檔案，重寫 [`MASK`]。移不過去的留著 (唯一的一份)，由 [`arrange`] 回報
fn tidy(home: &Home, e: &EnvironmentConfig, p: &Path, paused: bool) -> Vec<Error> {
    let files = match list(p) {
        Ok(files) => files,
        Err(why) => return vec![why],
    };
    let mut failed = Vec::new();
    for f in files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let keep = match e.secret_files.get(name) {
            Some(s) => s.paused == paused || !matches!(misplaced(home, e, name, s), Ok(None)),
            None => !paused && [MASK, PAUSED, SCAN, RESULTS].contains(&name),
        };
        if !keep {
            failed.extend(crate::assets::remove_tree(&f).err());
        }
    }
    if !paused {
        failed.extend(write_mask(home, e, &[]).err());
    }
    failed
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

/// 這個 Environment 的檔案要遮蔽的值，含暫停的 (恢復時不會超過上限)
fn mask_values(home: &Home, e: &EnvironmentConfig) -> Values {
    values_where(home, e, |_| true)
}

fn values_where(home: &Home, e: &EnvironmentConfig, pick: impl Fn(&SecretFile) -> bool) -> Values {
    e.secret_files
        .iter()
        .filter(|(_, f)| pick(f))
        .filter_map(|(name, f)| Some((name, f, read(home, e, name).ok()??)))
        .flat_map(|(name, f, body)| values_of(name, f, &Content::read(&body)))
        .collect()
}

/// 一次最多幾段、合計幾個 bytes (miranda 的 `/hook/mask` 先擋)
const MASK_TEXTS: usize = 1000;
const MASK_BYTES: usize = 512 * 1024;

/// `mask_paused`：tool 的結果中這個 Environment 暫停的 secret 與機密檔案的值在哪裡，每段文字為 `[[頭, 尾, 名稱], …]`
/// (以字元計)。值不能放進容器，所以由 core 比對；agent 也能直接來問，所以只比對整串 ([`crate::mask::WHOLE`])。Environment 只依來源 IP 判斷：agent 名稱可以偽造
pub(super) fn mask_paused(
    home: &Home,
    cfg: &Config,
    source: Option<&str>,
    texts: &[String],
) -> Result<serde_json::Value> {
    if texts.is_empty() || texts.len() > MASK_TEXTS || texts.iter().map(String::len).sum::<usize>() > MASK_BYTES {
        return Err(Error::new("too much text"));
    }
    let names = agents::environment_names(&cfg.environments);
    let env = names
        .iter()
        .find(|n| source.is_some() && agents::ip_of(&cfg.environments, n).as_deref() == source)
        .ok_or_else(|| Error::new("this request does not come from an agent container"))?;
    let values = agents::environment(&cfg.environments, env).map_or_else(Vec::new, |e| {
        let mut all = values_where(home, e, |f| f.paused);
        all.extend(super::env_secrets::paused_values(home, env, e));
        all
    });
    let finder = |v: &[&str]| crate::mask::Finder::new(v, crate::mask::WHOLE);
    let each: Vec<_> = values.iter().map(|(n, v)| (n, finder(&[v]))).collect();
    let all = finder(&values.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>());
    let spans = texts.iter().map(|text| {
        // 位置依序：字數由上一處接著數
        let (mut at, mut chars) = (0, 0);
        let mut count = |to: usize| {
            chars += text[at..to].chars().count();
            at = to;
            chars
        };
        let hits = all.spans(text).into_iter().map(|(start, end)| {
            let hit = &text[start..end];
            let name = each.iter().find(|(_, f)| !f.spans(hit).is_empty());
            json!([count(start), count(end), name.map_or("paused", |(n, _)| n)])
        });
        hits.collect::<Vec<_>>()
    });
    Ok(json!({ "spans": spans.collect::<Vec<_>>() }))
}

/// 重寫 [`MASK`]；`more`：還沒寫進設定的值。沒有值時刪掉它，hook 就不必執行。
/// agent 讀得到它，所以不含暫停的檔案的值
fn write_mask(home: &Home, e: &EnvironmentConfig, more: &[(String, String)]) -> Result<()> {
    if std::fs::symlink_metadata(slot_dir(home, e.slot)).is_err() {
        return Ok(());
    }
    let p = slot_dir(home, e.slot).join(MASK);
    let mut values = values_where(home, e, |f| !f.paused);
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
    // 暫停的不交給 agent，讀不到也不影響；還在掛載的目錄時 (手動改了設定) agent 讀得到
    let shown = |name: &str| std::fs::symlink_metadata(slot_dir(home, e.slot).join(name)).is_ok();
    if let Some((name, _)) = e.secret_files.iter().find(|(n, f)| f.paused && shown(n)) {
        return Err(Error::new(format!(
            "the secret file {name} of environment {env} is paused, but agents can still read it; run `uran start`"
        )));
    }
    for (name, _) in e.secret_files.iter().filter(|(_, f)| !f.paused) {
        let why = match read(home, e, name) {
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
            match read(home, e, name) {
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
    let gone = |n: &&String| matches!(read(home, e, n), Ok(None));
    e.secret_files.keys().filter(gone).cloned().collect()
}

/// `environments.list` 用：不含值
pub fn views(home: &Home, e: &EnvironmentConfig, mask: &Masker) -> Vec<SecretFileView> {
    e.secret_files
        .iter()
        .map(|(name, f)| {
            let body = read(home, e, name).ok().flatten();
            SecretFileView {
                name: name.clone(),
                about: mask.text(&f.about, uran_web_proto::env_secrets::MAX_ABOUT),
                bytes: body.as_ref().map_or(0, |b| b.len() as u32),
                ready: body.is_some(),
                paused: f.paused,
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
                old = read(home, e, self.name)?.ok_or_else(gone)?;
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
                // 改內容不會恢復
                f.paused = e.secret_files.get(self.name).is_some_and(|o| o.paused);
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
        if !vault::on(home) {
            ensure_dirs(home, cfg)?;
        }
        let e = agents::environment(&cfg.environments, self.env).expect("checked by edit");
        {
            let _g = lock();
            let paused = e.secret_files.get(self.name).is_some_and(|f| f.paused);
            write_mask(home, e, if paused { &[] } else { &ready.values })?;
            if let Some(d) = &self.data {
                let rel = path(home, e, self.name)?;
                vault::write_file(home, &rel, &vault::seal(home, &rel, d)?)?;
                // 執行中 (目錄還在)：立即給 agent
                let plain = slot_dir(home, e.slot);
                if vault::on(home) && !paused && std::fs::symlink_metadata(&plain).is_ok() {
                    write_changed(&plain.join(self.name), d)?;
                }
            }
        }
        let saved = cfg.save(home);
        // 讀不到設定時保留：可能已被引用
        let now = Config::load_readonly(home);
        now.and_then(|now| sync_for(home, &now, self.env)).and(saved)
    }
}

/// 從 `cfg` 移除；沒有這一個時為錯誤
fn take(cfg: &mut Config, env: &str, name: &str) -> Result<()> {
    match cfg.environments.get_mut(env).and_then(|e| e.secret_files.remove(name)) {
        Some(_) => Ok(()),
        None => Err(Error::new(format!("no secret file {name} in {env}"))),
    }
}

/// 暫停或恢復 (CLI 與 WebUI 共用)。沒有這一個、已是那個狀態的拒絕；有一個被拒絕就整批不改
fn set_paused(cfg: &mut Config, env: &str, names: &[String], paused: bool) -> Result<()> {
    let mut next = cfg.clone();
    for name in names {
        let e = next.environments.get_mut(env);
        let f = e
            .and_then(|e| e.secret_files.get_mut(name))
            .ok_or_else(|| Error::new(format!("no secret file {name} in {env}")))?;
        if f.paused == paused {
            let is = if paused { "already" } else { "not" };
            return Err(Error::new(format!("{name} is {is} paused")));
        }
        f.paused = paused;
    }
    next.check()?;
    *cfg = next;
    Ok(())
}

/// 暫停時先移走檔案再存設定：中斷時不會顯示暫停卻還讀得到。恢復時相反，先確認檔案都讀得到。設定沒存成時檔案放回原處
fn save_paused(home: &Home, cfg: &Config, env: &str, paused: bool) -> Result<()> {
    let ready = agents::environment(&cfg.environments, env).map_or(Ok(()), |e| {
        let _g = lock();
        if paused {
            return move_out(home, e);
        }
        let old = Config::load_readonly(home)?;
        let was = agents::environment(&old.environments, env).map_or_else(Default::default, |e| e.secret_files.clone());
        e.secret_files
            .iter()
            .filter(|(_, f)| !f.paused)
            .try_for_each(|(name, f)| {
                if vault::on(home) && was.get(name).is_some_and(|f| f.paused) {
                    return read(home, e, name).map(|_| ());
                }
                let from = misplaced(home, e, name, f)?;
                from.map_or(Ok(()), |(from, _)| read_private(&from).map(|_| ()))
            })
    });
    let saved = ready.and_then(|()| cfg.save(home));
    let now = Config::load_readonly(home);
    now.and_then(|now| sync_for(home, &now, env)).and(saved)
}

fn pause_event(env: &str, names: &[String], paused: bool) -> serde_json::Value {
    let items = names.iter().cloned().map(Into::into).collect();
    policy::pause_event(&format!("environments.{env}.secret_files"), items, paused)
}

/// `uran env secret-file pause|resume`
fn pause_cli(ctx: &mut Context, env: &str, names: &[String], paused: bool) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    let mut cfg = ctx.cfg.clone();
    set_paused(&mut cfg, env, names, paused)?;
    save_paused(&ctx.home, &cfg, env, paused)?;
    ctx.cfg = cfg;
    policy::audit(ctx, pause_event(env, names, paused));
    let list = names.join(", ");
    if paused {
        println!(
            "paused {list}: agents in {env} cannot read it now; programs that already read it keep its content, so revoke it at its provider to stop its use"
        );
    } else {
        println!("resumed {list}: agents in {env} can read it now");
    }
    Ok(())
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
                let state = match read(&ctx.home, e, name) {
                    Ok(Some(b)) => format!("{} bytes", b.len()),
                    Ok(None) => "missing".into(),
                    Err(_) => "unreadable".into(),
                };
                let paused = if f.paused { " (paused)" } else { "" };
                println!("{name:<24} {state:<12} {}{paused}", terminal_safe(&f.about));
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
            sync_for(&ctx.home, &ctx.cfg, &env)?;
            println!(
                "removed {name}; programs that already read it keep its content, so revoke it at its provider to stop its use"
            );
            Ok(())
        }
        EnvSecretFileCmd::Pause { env, names } => pause_cli(ctx, &env, &names, true),
        EnvSecretFileCmd::Resume { env, names } => pause_cli(ctx, &env, &names, false),
    }
}

/// 存檔後：哪些遮蔽、哪些沒有
fn report(env: &str, name: &str, content: &Content, cfg: &Config) {
    let file = agents::environment(&cfg.environments, env).and_then(|e| e.secret_files.get(name).cloned());
    let file = file.unwrap_or_default();
    let found = content.keys(&file);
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
    if file.paused {
        println!("saved; {name} is still paused (uran env secret-file resume {env} {name})");
    } else {
        println!("saved; agents in {env} can read {MOUNT}/{name} now");
    }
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
        (None, Some(n)) => read(&ctx.home, e, n).map_err(internal)?.ok_or_else(|| gone(n))?,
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
            paused: false,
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
    sync_for(&ctx.home, &cfg, env).map_err(internal)?;
    Ok(json!({}))
}

/// `env_secret_files.pause`：內容留著，遮蔽 (WebUI) 與 push 的比對不變
pub(super) fn pause(ctx: &Context, actor: &Username, a: &SecretFilesPause) -> OpResult {
    let env = a.environment.as_str();
    let (_g, _lock, mut cfg) = write_lock(ctx)?;
    set_paused(&mut cfg, env, &a.names, a.paused).map_err(safe)?;
    audit_first(
        ctx,
        "settings_changed",
        Some(actor),
        pause_event(env, &a.names, a.paused),
    )?;
    save_paused(&ctx.home, &cfg, env, a.paused).map_err(internal)?;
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

    /// [`RESULTS`] 預設就有，不列；它留著由 [`unlisted_files_and_directories_are_removed`] 確認
    fn names(d: &Path) -> Vec<String> {
        let mut l: Vec<String> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().into_string().unwrap())
            .filter(|n| n != RESULTS)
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
            json!([{"name": "app.env", "about": "for the API", "bytes": ENV_FILE.len(), "ready": true, "paused": false}])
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

    /// 開啟加密：正本加密，明文只在執行中的目錄；停止後刪除，鎖住時回合不能開始
    #[test]
    fn encrypted_files_are_only_plain_while_uran_runs() {
        let (_t, c) = ctx();
        let set = |name: &str, text: &str, create| {
            let r = call(&c, "env_secret_files.set", args(name, b64(text), create));
            assert_eq!(r["ok"], true, "{r}");
        };
        let plain = slot_dir(&c.home, 1);
        let sealed = c.home.path(vault::FILES).join("1");
        let has = |d: &Path, what: &str| {
            names(d)
                .iter()
                .any(|f| String::from_utf8_lossy(&std::fs::read(d.join(f)).unwrap()).contains(what))
        };
        set("app.env", ENV_FILE, true);
        let code = vault::Code::generate().unwrap();
        vault::enable(&c.home, &code, None).unwrap();
        assert_eq!(names(&sealed), ["app.env"]);
        // 執行中：換掉的立即給 agent
        set("app.env", "API_KEY=replaced-value", false);
        assert!(has(&plain, "replaced-value") && !has(&sealed, "replaced-value"));
        remove_plain(&c.home).unwrap();
        assert!(!dir(&c.home).exists());
        // 停著的時候加入：不留明文
        set("b.env", "API_KEY=second-value", true);
        assert!(!dir(&c.home).exists() && !has(&sealed, "second-value"));
        assert!(check_ready(&c.home, &cfg(&c), "web").is_ok());
        ensure_dirs(&c.home, &cfg(&c)).unwrap();
        assert_eq!(names(&plain), [MASK, "app.env", "b.env"]);
        assert_eq!(masked(&c).as_array().unwrap().len(), 2);

        let gone = json!({"environment": "web", "name": "b.env"});
        assert_eq!(call(&c, "env_secret_files.unset", gone)["ok"], true);
        assert_eq!(names(&plain), [MASK, "app.env"]);
        assert_eq!(names(&sealed), ["app.env"]);

        remove_plain(&c.home).unwrap();
        vault::forget_until_unlocked(&c.home);
        assert!(check_ready(&c.home, &cfg(&c), "web").is_err());
        assert!(restore_plain(&c.home, &cfg(&c)).is_err());
        ensure_dirs(&c.home, &cfg(&c)).unwrap();
        assert!(names(&plain).is_empty(), "no ciphertext for the agent");
        vault::unlock(&c.home, &code).unwrap();
        vault::disable(&c.home, || restore_plain(&c.home, &cfg(&c))).unwrap();
        assert!(has(&plain, "replaced-value") && !sealed.exists());
        assert!(check_ready(&c.home, &cfg(&c), "web").is_ok());
        // 換了 slot 的內容也一併清掉
        vault::enable(&c.home, &code, None).unwrap();
        clear(&c.home, 1).unwrap();
        assert!(!plain.exists() && !sealed.exists());
    }

    /// 暫停與加密一起用：開啟、停止、啟動、恢復、關閉都不遺失，暫停中找不到明文
    #[test]
    fn paused_files_stay_encrypted_and_survive() {
        let (_t, c) = ctx();
        for (name, text) in [("app.env", "API_KEY=paused-value"), ("b.env", "API_KEY=other-value")] {
            assert_eq!(
                call(&c, "env_secret_files.set", args(name, b64(text), true))["ok"],
                true
            );
        }
        let pause = |paused: bool| {
            let a = json!({"environment": "web", "names": ["app.env"], "paused": paused});
            let r = call(&c, "env_secret_files.pause", a);
            assert_eq!(r["ok"], true, "{r}");
        };
        let (plain, aside) = (slot_dir(&c.home, 1), paused_dir(&c.home, 1));
        let sealed = c.home.path(vault::FILES).join("1");
        let body = || read(&c.home, &cfg(&c).environments["web"], "app.env").unwrap().unwrap();
        let hidden = || {
            assert!(!aside.exists());
            for f in names(&plain) {
                let text = std::fs::read(plain.join(&f)).unwrap();
                assert!(!String::from_utf8_lossy(&text).contains("paused-value"), "{f}");
            }
        };
        let code = vault::Code::generate().unwrap();
        let on = || {
            sync(&c.home, &cfg(&c)).unwrap();
            vault::enable(&c.home, &code, None).unwrap();
            sync(&c.home, &cfg(&c)).unwrap();
        };
        pause(true);
        assert_eq!(names(&aside), ["app.env"]);
        on();
        assert_eq!(names(&sealed), ["app.env", "b.env"]);
        hidden();
        assert!(names(&plain).contains(&"b.env".into()));
        assert_eq!(body(), b"API_KEY=paused-value");
        // 停止、啟動、換內容都不會讓 agent 看到
        remove_plain(&c.home).unwrap();
        ensure_dirs(&c.home, &cfg(&c)).unwrap();
        hidden();
        assert!(names(&plain).contains(&PAUSED.into()));
        assert_eq!(
            call(
                &c,
                "env_secret_files.set",
                args("app.env", b64("API_KEY=paused-value-2"), false)
            )["ok"],
            true
        );
        hidden();
        // 執行中恢復：立即給 agent；再暫停就拿走
        pause(false);
        assert_eq!(std::fs::read(plain.join("app.env")).unwrap(), b"API_KEY=paused-value-2");
        assert_eq!(masked(&c).as_array().unwrap().len(), 2);
        // 存設定之前就先拿走
        let mut next = cfg(&c);
        set_paused(&mut next, "web", &["app.env".into()], true).unwrap();
        move_out(&c.home, &next.environments["web"]).unwrap();
        assert!(!plain.join("app.env").exists() && plain.join("b.env").exists());
        pause(true);
        hidden();
        // 停著時恢復：不留明文，啟動後才有
        remove_plain(&c.home).unwrap();
        pause(false);
        assert!(!dir(&c.home).exists());
        pause(true);
        assert!(!dir(&c.home).exists());
        // 關閉後暫停的不在掛載的目錄
        vault::disable(&c.home, || restore_plain(&c.home, &cfg(&c))).unwrap();
        assert!(!sealed.exists() && !names(&plain).contains(&"app.env".into()));
        assert_eq!(std::fs::read(aside.join("app.env")).unwrap(), b"API_KEY=paused-value-2");
        pause(false);
        assert_eq!(body(), b"API_KEY=paused-value-2");
        // 編號分給別的 Environment 之前，兩處都清掉
        pause(true);
        on();
        clear(&c.home, 1).unwrap();
        assert!(!plain.exists() && !aside.exists() && !sealed.exists());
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

    /// 一個 Environment 有搬不動的檔案：不影響別的 Environment 移除、暫停；搬不動的留著，它自己的操作會回報
    #[test]
    fn one_bad_file_does_not_stop_the_others() {
        let (_t, c) = ctx();
        for (env, n) in [
            ("web", "app.env"),
            ("api", "a.env"),
            ("api", "b.env"),
            ("api", "gone.env"),
        ] {
            let mut a = args(n, b64(ENV_FILE), true);
            a["environment"] = json!(env);
            assert_eq!(call(&c, "env_secret_files.set", a)["ok"], true);
        }
        let act = |env: &str, name: &str, paused: bool| {
            let a = json!({"environment": env, "names": [name], "paused": paused});
            call(&c, "env_secret_files.pause", a)["ok"] == true
        };
        let (mounted, aside) = (slot_dir(&c.home, 1), paused_dir(&c.home, 1));
        assert!(act("web", "app.env", true));
        // 權限被放寬的檔案不恢復：設定不變，內容留著，agent 仍看不到
        std::fs::set_permissions(aside.join("app.env"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!act("web", "app.env", false));
        assert!(cfg(&c).environments["web"].secret_files["app.env"].paused);
        assert!(aside.join("app.env").exists() && !mounted.join("app.env").exists());

        // 手動改成恢復：每次整理都失敗
        let mut now = cfg(&c);
        let file = |c: &mut Config, paused: bool| {
            let e = c.environments.get_mut("web").unwrap();
            e.secret_files.get_mut("app.env").unwrap().paused = paused;
        };
        file(&mut now, false);
        now.save(&c.home).unwrap();
        assert!(sync(&c.home, &now).is_err() && sync_for(&c.home, &now, "web").is_err());
        assert!(aside.join("app.env").exists(), "the only copy stays");
        assert!(act("api", "b.env", true));
        let gone = json!({"environment": "api", "name": "gone.env"});
        assert_eq!(call(&c, "env_secret_files.unset", gone)["ok"], true);
        assert_eq!(names(&slot_dir(&c.home, 2)), [MASK, PAUSED, "a.env"]);
        assert_eq!(names(&paused_dir(&c.home, 2)), ["b.env"]);

        // 手動改成暫停、還沒整理：agent 仍讀得到，不開始回合
        std::fs::rename(aside.join("app.env"), mounted.join("app.env")).unwrap();
        std::fs::set_permissions(mounted.join("app.env"), std::fs::Permissions::from_mode(0o600)).unwrap();
        file(&mut now, true);
        let why = check_ready(&c.home, &now, "web").unwrap_err().0;
        assert!(why.contains("paused") && !why.contains(VALUE), "{why}");
        sync_for(&c.home, &now, "web").unwrap();
        check_ready(&c.home, &now, "web").unwrap();
        assert!(!mounted.join("app.env").exists());
    }

    /// 暫停中的值由 core 比對：只回位置與名稱，只看來源是哪個 Environment 的容器
    #[test]
    fn paused_values_are_found_by_core() {
        use crate::commands::env_secrets as secrets;
        // 像亂數，其他地方會比對片段
        const TOKEN: &str = "sntrys-7Kq2mX9vB4tR8nW3cL6z";
        let (_t, c) = ctx();
        assert_eq!(
            call(&c, "env_secret_files.set", args("app.env", b64(ENV_FILE), true))["ok"],
            true
        );
        let token = json!({"environment": "web", "name": "SENTRY", "about": "x", "value": TOKEN, "create": true});
        assert_eq!(call(&c, "env_secrets.set", token)["ok"], true);
        let pause = |op: &str, name: &str, paused: bool| {
            let a = json!({"environment": "web", "names": [name], "paused": paused});
            assert_eq!(call(&c, op, a)["ok"], true);
        };
        let ip = |env: &str| agents::ip_of(&cfg(&c).environments, env).unwrap();
        let ask = |from: Option<&str>, texts: &[&str]| {
            let texts: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
            mask_paused(&c.home, &cfg(&c), from, &texts).map(|v| v["spans"].clone())
        };
        let web = ip("web");
        let hex: String = VALUE.bytes().map(|b| format!("{b:02x}")).collect();
        let text = format!("密碼={VALUE}; {TOKEN}");
        let texts = [text.as_str(), "nothing here", hex.as_str()];
        assert_eq!(
            ask(Some(&web), &texts).unwrap(),
            json!([[], [], []]),
            "nothing is paused"
        );

        pause("env_secret_files.pause", "app.env", true);
        pause("env_secrets.pause", "SENTRY", true);
        // 以字元計，不是 byte
        let at = 3 + VALUE.len();
        let want = json!([
            [[3, at, "app.env:DB_PASSWORD"], [at + 2, at + 2 + TOKEN.len(), "SENTRY"]],
            [],
            [[0, hex.len(), "app.env:DB_PASSWORD"]]
        ]);
        assert_eq!(ask(Some(&web), &texts).unwrap(), want);
        assert!(!ask(Some(&web), &texts).unwrap().to_string().contains(VALUE));
        // 繞過：直接來問片段，逐字猜不出來。差一個字元、各種編碼與大小寫都和猜錯的一樣
        assert!(crate::mask::is_token(TOKEN));
        let wrong = json!([[]]);
        let forms = |t: &str| {
            let b = crate::sanitize::base64(t.as_bytes());
            [
                t.to_string(),
                crate::mask::hex(t),
                crate::mask::hex(t).to_uppercase(),
                b.trim_end_matches('=').to_string(),
            ]
        };
        for secret in [TOKEN, VALUE] {
            for n in 1..secret.len() {
                for part in [&secret[..n], &secret[n..]] {
                    for text in forms(part) {
                        assert_eq!(ask(Some(&web), &[text.as_str()]).unwrap(), wrong, "{text}");
                        let padded = format!("{text}#{text}");
                        assert_eq!(ask(Some(&web), &[padded.as_str()]).unwrap(), wrong, "{padded}");
                    }
                }
            }
        }
        // 別的 Environment 問不到這裡的；來源不是 agent 容器時拒絕
        assert_eq!(ask(Some(&ip("api")), &texts).unwrap(), json!([[], [], []]));
        for from in [None, Some(""), Some("127.0.0.1"), Some("web"), Some("10.231.0.11, x")] {
            assert!(ask(from, &texts).is_err(), "{from:?}");
        }
        assert!(ask(Some(&web), &[]).is_err());
        assert!(ask(Some(&web), &["x"; MASK_TEXTS + 1]).is_err());
        assert!(ask(Some(&web), &["x".repeat(MASK_BYTES + 1).as_str()]).is_err());

        // 只剩 secret 暫停時也要標記；都恢復或移除後不再問 core
        let mark = slot_dir(&c.home, 1).join(PAUSED);
        pause("env_secret_files.pause", "app.env", false);
        assert!(mark.exists());
        sync(&c.home, &cfg(&c)).unwrap();
        assert!(mark.exists());
        pause("env_secrets.pause", "SENTRY", false);
        assert!(!mark.exists());
        pause("env_secrets.pause", "SENTRY", true);
        assert!(mark.exists());
        let gone = json!({"environment": "web", "name": "SENTRY"});
        assert_eq!(call(&c, "env_secrets.unset", gone)["ok"], true);
        assert!(!mark.exists());
        assert!(secrets::paused_values(&c.home, "web", &cfg(&c).environments["web"]).is_empty());
    }

    /// 暫停：檔案離開掛載的目錄，agent 讀得到的遮蔽清單也不含它的值；內容、push 的比對與上限不變。
    /// 換內容不會恢復，恢復時先遮蔽。有一個不能改就都不改
    #[test]
    fn paused_files_leave_the_mounted_directory() {
        let (_t, c) = ctx();
        for n in ["app.env", "b.env"] {
            let text = if n == "b.env" {
                "API_TOKEN=another-long-token\n"
            } else {
                ENV_FILE
            };
            assert_eq!(call(&c, "env_secret_files.set", args(n, b64(text), true))["ok"], true);
        }
        let (mounted, aside) = (slot_dir(&c.home, 1), paused_dir(&c.home, 1));
        let pause = |env: &str, names: Value, paused: bool| {
            let a = json!({"environment": env, "names": names, "paused": paused});
            call(&c, "env_secret_files.pause", a)["ok"] == true
        };
        let mask = || std::fs::read_to_string(mounted.join(MASK)).unwrap_or_default();
        let before = audits(&c);
        for (env, list, paused) in [
            ("web", json!(["app.env", "missing"]), true),
            ("web", json!(["app.env", "APP.env"]), true),
            ("web", json!(["app.env", ".mask.json"]), true),
            ("web", json!(["app.env", ".paused"]), true),
            ("web", json!(["app.env", "../1/app.env"]), true),
            ("api", json!(["app.env"]), true),
            ("web", json!(["app.env"]), false),
        ] {
            assert!(!pause(env, list.clone(), paused), "{env} {list}");
        }
        assert_eq!(names(&mounted), [MASK, "app.env", "b.env"]);
        assert_eq!(audits(&c), before);

        assert!(pause("web", json!(["app.env"]), true));
        assert_eq!(names(&mounted), [MASK, PAUSED, "b.env"]);
        assert_eq!(std::fs::read(mounted.join(PAUSED)).unwrap(), b"", "no names, no values");
        assert!(
            !mask().contains(VALUE) && mask().contains("another-long-token"),
            "{}",
            mask()
        );
        assert_eq!(names(&aside), ["app.env"]);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&aside), mode(&aside.join("app.env"))), (0o700, 0o600));
        let now = cfg(&c);
        assert!(known(&c.home, &now).0.iter().any(|(_, v)| v == VALUE), "still compared");
        check_ready(&c.home, &now, "web").unwrap();
        // 整理與換內容都不放回去
        sync(&c.home, &now).unwrap();
        let set = call(
            &c,
            "env_secret_files.set",
            args("app.env", b64("DB_PASSWORD=replaced-long\n"), false),
        );
        assert_eq!(set["ok"], true, "{set}");
        assert_eq!(
            (names(&mounted), names(&aside)),
            (vec![MASK.into(), PAUSED.into(), "b.env".into()], vec!["app.env".into()])
        );
        assert!(!mask().contains("replaced-long"));
        let web = &call(&c, "environments.list", json!({}))["result"];
        let web = web
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "web")
            .unwrap()
            .clone();
        assert_eq!(
            (&web["secret_files"][0]["paused"], &web["secret_files"][0]["ready"]),
            (&json!(true), &json!(true))
        );

        assert!(pause("web", json!(["b.env"]), true));
        assert_eq!(names(&mounted), [PAUSED], "no values left, no mask");
        assert!(pause("web", json!(["b.env", "app.env"]), false));
        assert_eq!(
            (names(&mounted), names(&aside)),
            (vec![MASK.into(), "app.env".into(), "b.env".into()], vec![])
        );
        assert!(mask().contains("replaced-long"));
        assert!(audits(&c).contains(r#""op":"resume""#) && audits(&c).contains(r#""items":["b.env","app.env"]"#));

        // 中斷留下的：暫停的檔案還在掛載的目錄時由整理移走；設定沒存成時放回去
        let mut stopped = cfg(&c);
        let e = stopped.environments.get_mut("web").unwrap();
        e.secret_files.get_mut("app.env").unwrap().paused = true;
        sync(&c.home, &stopped).unwrap();
        assert_eq!(names(&aside), ["app.env"]);
        sync(&c.home, &cfg(&c)).unwrap();
        assert!(names(&mounted).contains(&"app.env".to_string()));

        // 移除暫停中的、編號重用時都不留下內容
        assert!(pause("web", json!(["app.env", "b.env"]), true));
        let gone = json!({"environment": "web", "name": "app.env"});
        assert_eq!(call(&c, "env_secret_files.unset", gone)["ok"], true);
        assert_eq!(names(&aside), ["b.env"]);
        clear(&c.home, 1).unwrap();
        assert!(!aside.exists() && !mounted.exists());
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
        assert!(slot_dir(&c.home, 1).join(RESULTS).exists(), "checking goes on");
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
