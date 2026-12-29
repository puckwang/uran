//! `uran encrypt`：加密這台與遠端 uran 的 Secret、機密檔案與私鑰 (`docs/encryption.md`；格式在 [`crate::vault`])，
//! 以及 manager 經 SSH 對遠端做的解鎖與撤銷 (`uran host serve` 的 [`MODE`])。
//!
//! 遠端的一端不經 daemon：重開機後 daemon 要先解鎖才啟動得了。

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::host_link::{self, Link};
use super::{Context, daemon, db_pair, env_secret_files, host_follow, policy, services};
use crate::cli::EncryptCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::{self, Lock};
use crate::vault::{self, Code};
use crate::{assets, hosts, process, sanitize, secrets};

/// ssh 送來的指令：一行 [`Ask`]，回一行 [`Answer`]
pub const MODE: &str = "vault";
const MAX_LINE: u64 = 4096;
/// 解鎖、開關加密
const TIMEOUT: Duration = Duration::from_secs(120);
/// 撤銷：要先停止並移除容器
const WIPE_TIMEOUT: Duration = Duration::from_secs(600);
const DOWN_TIMEOUT: Duration = Duration::from_secs(480);
/// 鎖住時多久再看一次
const POLL: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    Unlock { code: String },
    Enable { code: String },
    Disable { code: String },
    Wipe {},
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Answer {
    /// 沒有做成的原因
    pub error: Option<String>,
    /// 沒有做成，而且這台確定沒有加密：對方存的解鎖碼用不到
    pub plain: bool,
    /// 撤銷時刪掉的秘密的名稱
    pub wiped: Vec<String>,
    /// 撤銷時沒有清掉的
    pub left: Vec<String>,
}

// ---------------------------------------------------------------- 命令

pub fn run(ctx: &mut Context, cmd: Option<EncryptCmd>) -> Result<()> {
    match cmd {
        None | Some(EncryptCmd::Status) => status(ctx),
        Some(EncryptCmd::On { host: None, yes }) => turn_on(ctx, yes),
        Some(EncryptCmd::On { host: Some(h), yes }) => turn_on_there(ctx, &h, yes),
        Some(EncryptCmd::Off { host: None }) => turn_off(ctx),
        Some(EncryptCmd::Off { host: Some(h) }) => turn_off_there(ctx, &h),
        Some(EncryptCmd::Unlock { host }) => unlock(ctx, host.as_deref()),
        Some(EncryptCmd::Rotate { yes }) => rotate(ctx, yes),
    }
}

fn status(ctx: &Context) -> Result<()> {
    let home = &ctx.home;
    if !vault::on(home) {
        println!("secrets, secret files and keys: not encrypted (uran encrypt on)");
    } else {
        let (sealed, plain) = vault::count(home)?;
        let place = if cfg!(target_os = "macos") {
            "the login keychain"
        } else if vault::manager(home)?.is_some() {
            "memory; after a restart the uran that manages this one unlocks them"
        } else {
            "memory; after a restart they need the recovery code (uran encrypt unlock)"
        };
        println!("secrets, secret files and keys: encrypted ({sealed} files); the key is in {place}");
        if vault::locked(home) {
            println!("\tlocked now: uran encrypt unlock");
        }
        if !plain.is_empty() {
            println!(
                "\tnot encrypted yet: {}; run `uran encrypt on` again",
                sanitize::terminal_safe(&plain.join(", "))
            );
        }
    }
    let kind = if cfg!(target_os = "macos") { "FileVault" } else { "LUKS" };
    println!(
        "this disk: {}",
        match vault::disk_encrypted(home) {
            Some(true) => format!("encrypted ({kind})"),
            Some(false) =>
                format!("not encrypted ({kind} is off): chats, tasks, the workspace and databases can be read from it"),
            None => format!("cannot tell whether {kind} is on"),
        }
    );
    for name in ctx.cfg.hosts.keys() {
        let known = secrets::is_set(home, &hosts::vault_secret(name))?;
        println!(
            "{name}: {}",
            if known {
                "encrypted; this computer unlocks it"
            } else {
                "not managed from here (uran encrypt on --host)"
            }
        );
    }
    Ok(())
}

fn needs_terminal(yes: bool) -> Result<()> {
    if !yes && !std::io::stdin().is_terminal() {
        return Err(Error::new(
            "this prints a recovery code to write down; add --yes when it is not run in a terminal",
        ));
    }
    Ok(())
}

/// 印出復原碼，要使用者證明抄下了
fn show_code(what: &str, code: &Code, yes: bool) -> Result<()> {
    let shown = code.show();
    println!("recovery code for {what}:\n\n\t{shown}\n");
    println!(
        "write it down and keep it away from this computer. without it, the secrets cannot be read when the key is lost; you would have to enter them again."
    );
    if yes {
        return Ok(());
    }
    eprint!("type the last 4 characters to confirm: ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    if !line.trim().eq_ignore_ascii_case(&shown[shown.len() - 4..]) {
        return Err(Error::new("that does not match; nothing was changed"));
    }
    Ok(())
}

fn read_code() -> Result<Code> {
    if std::io::stdin().is_terminal() {
        eprint!("recovery code: ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| Error::io("stdin", e))?;
        return Code::parse(&line);
    }
    Code::parse(&secrets::read_raw()?)
}

fn audit(ctx: &Context, op: &str, host: Option<&str>) {
    policy::audit(ctx, json!({"key": "encryption", "op": op, "host": host}));
}

fn turn_on(ctx: &mut Context, yes: bool) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    if vault::on(&ctx.home) {
        vault::resume(&ctx.home)?;
        println!("already encrypted; every file is now encrypted");
        return Ok(());
    }
    needs_terminal(yes)?;
    let code = Code::generate()?;
    show_code("this computer", &code, yes)?;
    enable(ctx, &code, None)?;
    audit(ctx, "on", None);
    println!("encrypted the secrets, secret files and keys of this uran.");
    println!(
        "values that containers use stay readable while uran runs, and copies made before now (backups, freed disk blocks) are not erased; replace a token if you are not sure."
    );
    if !cfg!(target_os = "macos") {
        println!("the key is only in memory: after a restart, run `uran encrypt unlock`.");
    }
    Ok(())
}

/// 持有全域鎖時呼叫
fn enable(ctx: &Context, code: &Code, manager: Option<&str>) -> Result<()> {
    // 先整理，同一個檔案不會在掛載的目錄與暫停的目錄各有一份；開啟後再清掉暫停的明文
    env_secret_files::sync(&ctx.home, &ctx.cfg)?;
    vault::enable(&ctx.home, code, manager)?;
    env_secret_files::sync(&ctx.home, &ctx.cfg)?;
    if daemon::running(ctx)?.is_none() {
        services::remove_plain(ctx)?;
    }
    Ok(())
}

fn turn_off(ctx: &mut Context) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    disable(ctx)?;
    audit(ctx, "off", None);
    println!("the secrets, secret files and keys of this uran are no longer encrypted; the recovery code is void");
    Ok(())
}

fn disable(ctx: &Context) -> Result<()> {
    vault::disable(&ctx.home, || env_secret_files::restore_plain(&ctx.home, &ctx.cfg))
}

fn unlock(ctx: &mut Context, host: Option<&str>) -> Result<()> {
    let Some(host) = host else {
        vault::unlock(&ctx.home, &read_code()?)?;
        println!("unlocked");
        return Ok(());
    };
    let code = saved_code(ctx, host)?;
    link(ctx, host)?.vault(&ctx.home, &Ask::Unlock { code })?;
    println!("unlocked {host}");
    Ok(())
}

fn rotate(ctx: &mut Context, yes: bool) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    if vault::manager(&ctx.home)?.is_some() {
        return Err(Error::new(
            "the uran that manages this one keeps the key; replace it there: uran encrypt off --host <this one>, then uran encrypt on --host <this one>",
        ));
    }
    if !vault::on(&ctx.home) {
        return Err(Error::new("nothing is encrypted here (uran encrypt on)"));
    }
    if vault::locked(&ctx.home) {
        return Err(Error::new(format!(
            "{}; unlock them first (uran encrypt unlock)",
            vault::LOCKED
        )));
    }
    needs_terminal(yes)?;
    let code = Code::generate()?;
    show_code("this computer", &code, yes)?;
    vault::rotate(&ctx.home, &code)?;
    audit(ctx, "rotate", None);
    println!("encrypted everything again with a new key; the old recovery code is void");
    Ok(())
}

// ---------------------------------------------------------------- 對遠端

fn link(ctx: &Context, host: &str) -> Result<Link> {
    host_link::connect(&ctx.home, &ctx.cfg, host)
}

fn saved_code(ctx: &Context, host: &str) -> Result<String> {
    secrets::get(&ctx.home, &hosts::vault_secret(host))?.ok_or_else(|| {
        Error::new(format!(
            "this computer does not have the key of {host} (uran encrypt on --host {host})"
        ))
    })
}

fn turn_on_there(ctx: &mut Context, host: &str, yes: bool) -> Result<()> {
    needs_terminal(yes)?;
    let _lock = policy::lock_and_reload(ctx)?;
    let link = link(ctx, host)?;
    let secret = hosts::vault_secret(host);
    let ask = |code: &str| link.vault(&ctx.home, &Ask::Enable { code: code.into() });
    // 已經有的 (上次沒做完)：再做一次
    if let Some(code) = secrets::get(&ctx.home, &secret)? {
        ask(&code)?;
        println!("{host} is encrypted; this computer unlocks it");
        return Ok(());
    }
    let code = Code::generate()?;
    // 先存起來：那一台加密之後才斷線時，這裡仍有解鎖碼
    secrets::set(&ctx.home, &secret, &code.show())?;
    let first = link.answer(&ctx.home, &Ask::Enable { code: code.show() })?;
    let plain = first.plain;
    let code = match link.checked(first) {
        Ok(_) => code,
        Err(e) if e.0.contains(vault::OTHER_CODE) => {
            secrets::unset(&ctx.home, &secret)?;
            println!("{host} is already encrypted; enter its recovery code to unlock it from this computer");
            let code = read_code()?;
            ask(&code.show())?;
            secrets::set(&ctx.home, &secret, &code.show())?;
            println!("this computer now unlocks {host}");
            audit(ctx, "adopt", Some(host));
            return Ok(());
        }
        Err(e) => {
            // 那一台可能已經加密 (例如之後的步驟才失敗)：這是唯一的解鎖碼，留著，再執行一次就會接著做
            if !plain {
                return Err(Error::new(format!(
                    "{e}\nthis computer keeps the key of {host}, because it may already be encrypted: run the command again to finish"
                )));
            }
            secrets::unset(&ctx.home, &secret)?;
            return Err(e);
        }
    };
    audit(ctx, "on", Some(host));
    println!("encrypted the secrets, secret files and keys on {host}; this computer unlocks it after a restart.");
    if !vault::on(&ctx.home) {
        println!("the key of {host} is not encrypted here yet: run `uran encrypt on` on this computer too");
    }
    // 沒有抄下也不影響：這台電腦有
    show_code(host, &code, yes).or_else(|e| {
        println!("{e}");
        println!("{host} stays encrypted. keep the code above in case this computer is lost.");
        Ok(())
    })
}

fn turn_off_there(ctx: &mut Context, host: &str) -> Result<()> {
    let _lock = policy::lock_and_reload(ctx)?;
    let code = saved_code(ctx, host)?;
    link(ctx, host)?.vault(&ctx.home, &Ask::Disable { code })?;
    secrets::unset(&ctx.home, &hosts::vault_secret(host))?;
    audit(ctx, "off", Some(host));
    println!("the secrets, secret files and keys on {host} are no longer encrypted");
    Ok(())
}

const NO_ANSWER: &str = "no answer from it";

impl Link {
    /// 另開一條 ssh 送一個 [`Ask`]
    pub fn vault(&self, home: &Home, ask: &Ask) -> Result<Answer> {
        self.checked(self.answer(home, ask)?)
    }

    /// 沒有做成時為錯誤
    fn checked(&self, answer: Answer) -> Result<Answer> {
        match answer.error {
            Some(why) => Err(Error::new(format!(
                "{}: {}",
                self.name(),
                sanitize::terminal_safe(&why)
            ))),
            None => Ok(answer),
        }
    }

    /// 沒有回覆時為錯誤：不知道那一台做了沒有
    fn answer(&self, home: &Home, ask: &Ask) -> Result<Answer> {
        let name = self.name();
        let mut line = serde_json::to_vec(ask).map_err(|e| Error::new(e.to_string()))?;
        line.push(b'\n');
        let limit = if matches!(ask, Ask::Wipe {}) {
            WIPE_TIMEOUT
        } else {
            TIMEOUT
        };
        let mut cmd = self.command(home, MODE)?;
        let out = process::ask(&mut cmd, &line, limit, 256 * 1024)
            .map_err(|why| Error::new(format!("{name}: {NO_ANSWER}: {}", why.trim_start_matches("error: "))))?;
        serde_json::from_slice(&out)
            .map_err(|_| Error::new(format!("{name}: {NO_ANSWER}: it did not answer like uran")))
    }

    /// 那一台重開機後鎖住了：有它的解鎖碼時送過去。回傳有沒有解開
    pub(super) fn unlock(&self, home: &Home) -> bool {
        let Ok(Some(code)) = secrets::get(home, &hosts::vault_secret(self.name())) else {
            return false;
        };
        let done = self.vault(home, &Ask::Unlock { code });
        match &done {
            Ok(_) => dlog!("host {}: unlocked its secrets", self.name()),
            Err(e) => dlog!("{}", sanitize::terminal_safe(&e.0)),
        }
        done.is_ok()
    }
}

// ---------------------------------------------------------------- 遠端的一端

/// `uran host serve` 的 [`MODE`]：從 stdin 讀一個 [`Ask`]，結果寫到 stdout
pub fn serve(key: &str) -> Result<()> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_LINE)
        .read_until(b'\n', &mut line)
        .map_err(|e| Error::io("stdin", e))?;
    let home = Home::open()?;
    let answer = answer(&home, key, &line, &remove_containers).unwrap_or_else(|e| failed(&home, e));
    println!(
        "{}",
        serde_json::to_string(&answer).map_err(|e| Error::new(e.to_string()))?
    );
    Ok(())
}

fn failed(home: &Home, e: Error) -> Answer {
    Answer {
        error: Some(e.0),
        plain: !vault::on(home),
        ..Default::default()
    }
}

fn answer(home: &Home, key: &str, line: &[u8], down: &dyn Fn() -> Result<()>) -> Result<Answer> {
    let ask: Ask =
        serde_json::from_slice(line).map_err(|_| Error::new("the request does not match this version of uran"))?;
    let access = || Config::load_readonly(home).map(|c| c.host_access).unwrap_or_default();
    if !access().enabled {
        return Err(Error::new("this uran does not accept connections (uran host allow)"));
    }
    if let Ask::Unlock { code } = &ask {
        vault::unlock(home, &Code::parse(code)?)?;
        return Ok(Answer::default());
    }
    if matches!(ask, Ask::Wipe {}) {
        // 移除容器的命令自己取得鎖
        follows(&access(), key)?;
        let left = down()
            .err()
            .map(|e| format!("the containers there, which still have the values they were started with: {e}"));
        let _lock = lock(home)?;
        follows(&access(), key)?;
        return wipe(home, left);
    }
    let _lock = lock(home)?;
    // 取得鎖之後才看：期間可能已收回
    follows(&access(), key)?;
    let ctx = Context::with(home.clone(), Config::load(home)?);
    match ask {
        Ask::Enable { code } => {
            if cfg!(target_os = "macos") && !vault::on(home) {
                return Err(Error::new(
                    "a Mac keeps its own key in its keychain, which does not work over SSH; run `uran encrypt on` there",
                ));
            }
            enable(&ctx, &Code::parse(&code)?, Some(key))?;
            audit(&ctx, "on", Some(key));
        }
        Ask::Disable { code } => {
            vault::unlock(home, &Code::parse(&code)?)?;
            disable(&ctx)?;
            audit(&ctx, "off", Some(key));
        }
        Ask::Unlock { .. } | Ask::Wipe {} => {}
    }
    Ok(Answer::default())
}

fn lock(home: &Home) -> Result<Lock> {
    Lock::wait_at(&home.path(lock::START_FILE), "another uran is starting services", 60)
}

fn follows(access: &hosts::HostAccess, key: &str) -> Result<()> {
    if access.enabled && access.follows.as_deref() == Some(key) {
        return Ok(());
    }
    Err(Error::new(
        "the settings there do not follow this computer, so it cannot do that (uran host allow --follow)",
    ))
}

/// 另外執行：它的輸出不能混進給對方的回覆
fn remove_containers() -> Result<()> {
    let exe = std::env::current_exe().map_err(|e| Error::io("uran", e))?;
    process::output_bytes_or_reason(std::process::Command::new(exe).arg("down"), DOWN_TIMEOUT)
        .map(|_| ())
        .map_err(Error::new)
}

/// 清除這台的秘密、金鑰與登入，不再接受連線。清不掉的列出來，其餘照做
fn wipe(home: &Home, left: Option<String>) -> Result<Answer> {
    let mut answer = Answer {
        left: left.into_iter().collect(),
        ..Default::default()
    };
    // 名稱給 manager 列出要到別處停用的 token
    if let Ok(l) = std::fs::read_dir(home.path(home::SECRETS)) {
        answer.wiped = l.flatten().filter_map(|f| f.file_name().into_string().ok()).collect();
    }
    // 讀不到設定時少列，不擋下清除
    if let Ok(cfg) = Config::load(home) {
        answer.wiped.extend(file_names(&cfg));
    }
    answer.wiped.sort();
    let mut gone = |what: &str, r: Result<()>| {
        if let Err(e) = r {
            answer.left.push(format!("{what}: {e}"));
        }
    };
    // 備庫的內容與複製的密碼都在 volume 裡：先刪，失敗時照樣清除其餘的
    let db = Config::load(home).and_then(|cfg| db_pair::wipe(&Context::with(home.clone(), cfg)));
    gone("the database copied from the other computer", db);
    gone("the encryption key", vault::destroy(home));
    let build = home.build_dir();
    for p in [
        home.path(home::SECRETS),
        home.path(home::SECRET_FILES),
        home.path(crate::tls::DIR),
        build.join(crate::tls::BUILD_DIR),
        build.join(assets::REGISTRY_DIR),
        home.path(host_link::FILES_DIR),
    ] {
        gone(&p.display().to_string(), assets::remove_tree(&p));
    }
    // agent 可寫的目錄：`remove_tree` 不跟隨 symlink，上層由 uran 建立
    let login = super::agent::agent_claude_path(home).join(".credentials.json");
    gone("the Claude login", assets::remove_tree(&login));
    gone("the login of the phone console", super::console::forget(home));
    let closed = Config::load(home).and_then(|mut cfg| {
        cfg.host_access.enabled = false;
        cfg.host_access.follows = None;
        cfg.console.enabled = false;
        cfg.save(home)?;
        host_follow::forget(home)?;
        audit(&Context::with(home.clone(), cfg), "wipe", None);
        Ok(())
    });
    gone("the setting that lets this computer connect", closed);
    Ok(answer)
}

// ---------------------------------------------------------------- 撤銷

/// `uran host remove --wipe`：清除那一台。做不到時為錯誤，設定留著，可以再試
pub fn wipe_there(ctx: &Context, host: &str) -> Result<()> {
    db_pair::may_wipe(&ctx.home, host)?;
    let link = link(ctx, host)?;
    // 停止容器要讀它的秘密：鎖住時先解鎖；沒有解鎖碼也照樣清除
    if secrets::is_set(&ctx.home, &hosts::vault_secret(host))? {
        link.unlock(&ctx.home);
    }
    println!("wiping {host} (this can take a few minutes) ...");
    let answer = link.vault(&ctx.home, &Ask::Wipe {}).map_err(|e| {
        for line in revoke(&ctx.cfg, &known_names(&ctx.cfg)) {
            println!("{line}");
        }
        Error::new(format!(
            "{e}\n{host} was not wiped and is still in the list: try again when it is on. if it is lost, do the steps above, then remove it without --wipe"
        ))
    })?;
    audit(ctx, "wipe", Some(host));
    println!(
        "{host}: removed its secrets, secret files, keys and Claude login, and its database if it was a standby. chats, the workspace, backups and other databases are still there."
    );
    for l in &answer.left {
        println!("\tnot removed: {}", sanitize::terminal_safe(l));
    }
    for line in revoke(&ctx.cfg, &answer.wiped) {
        println!("{line}");
    }
    Ok(())
}

/// 連不上時：依這台的設定，那一台可能有的
fn known_names(cfg: &Config) -> Vec<String> {
    let mut out = vec!["claude-oauth-token".to_string(), "anthropic-api-key".into()];
    if cfg.gitlab.enabled {
        out.push("gitlab-bot-token".into());
    }
    if cfg.github.enabled {
        out.push(crate::github::KEY_SECRET.into());
    }
    out.extend(cfg.package.upstreams.private().filter_map(|u| u.secret()));
    for (env, e) in &cfg.environments {
        out.extend(e.secrets.keys().map(|n| secrets::env_file(env, n)));
    }
    out.extend(file_names(cfg));
    out
}

/// 機密檔案的名稱：`/secrets/<檔名>`，與 `secrets/` 的名稱區分
fn file_names(cfg: &Config) -> Vec<String> {
    let files = cfg.environments.values().flat_map(|e| e.secret_files.keys());
    files.map(|n| format!("/secrets/{n}")).collect()
}

/// 刪掉檔案不會讓外流的 token 失效：各自要到哪裡停用
fn revoke(cfg: &Config, names: &[String]) -> Vec<String> {
    let mut by: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for n in names {
        let place = match n.as_str() {
            "claude-oauth-token" => "claude.ai > Settings > Claude Code: revoke the token".into(),
            "anthropic-api-key" => "platform.claude.com > API keys: delete the key".into(),
            "gitlab-bot-token" => format!("{} > the bot's access tokens: revoke it", cfg.gitlab.url),
            n if n == crate::github::KEY_SECRET => "GitHub > the App's settings > Private keys: delete the key".into(),
            n if secrets::ssh_key(n).is_some() => {
                "the SSH hosts it logs in to: delete its line from authorized_keys".into()
            }
            n if secrets::host_key(n).is_some() => {
                "the computers it connects to: uran host allow --stop, or delete its line from authorized_keys".into()
            }
            n if secrets::registry_upstream(n).is_some() => "your package registry: revoke the credential".into(),
            n if secrets::env_secret(n).is_some() => "the service that issued it: revoke it".into(),
            n if n.starts_with("/secrets/") => "the services whose passwords or keys are in it: replace them".into(),
            // 只在那一台有用的
            _ => continue,
        };
        by.entry(place).or_default().push(n);
    }
    let mut out = vec!["if someone else may have had access to it, also make these unusable (values used on more than one computer must be replaced everywhere):".to_string()];
    out.push("\tclaude.ai > Settings > Claude Code: log out the sessions of that computer".into());
    for (place, names) in by {
        out.push(format!("\t{place} ({})", sanitize::terminal_safe(&names.join(", "))));
    }
    out
}

// ---------------------------------------------------------------- 啟動時

/// `uran start` 之前：鎖住時等到解鎖 (manager 連上，或在另一個終端機輸入復原碼)
pub fn wait_unlocked(home: &Home) {
    if !vault::locked(home) {
        return;
    }
    let who = match vault::manager(home) {
        Ok(Some(_)) => "waiting for the uran that manages this one to connect",
        _ => "waiting",
    };
    eprintln!(
        "[uran] {}: {who}; or enter the recovery code in another terminal: uran encrypt unlock",
        vault::LOCKED
    );
    while vault::locked(home) {
        std::thread::sleep(POLL);
    }
    eprintln!("[uran] unlocked");
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const OTHER: &str = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    fn home(follow: bool) -> (tempfile::TempDir, Home) {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        let mut cfg = Config::default();
        cfg.host_access.enabled = true;
        cfg.host_access.follows = follow.then(|| KEY.into());
        cfg.save(&h).unwrap();
        (tmp, h)
    }

    fn ask(h: &Home, key: &str, a: &Ask) -> Result<Answer> {
        answer(h, key, &serde_json::to_vec(a).unwrap(), &|| Ok(()))
    }

    #[test]
    fn a_manager_encrypts_and_unlocks_this_computer() {
        let (_t, h) = home(true);
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        let code = Code::generate().unwrap().show();
        ask(&h, KEY, &Ask::Enable { code: code.clone() }).unwrap();
        ask(&h, KEY, &Ask::Enable { code: code.clone() }).unwrap();
        assert_eq!(vault::manager(&h).unwrap().as_deref(), Some(KEY));
        let other = Code::generate().unwrap().show();
        let why = ask(&h, KEY, &Ask::Enable { code: other.clone() }).unwrap_err().0;
        assert!(why.contains(vault::OTHER_CODE), "{why}");

        vault::forget_until_unlocked(&h);
        assert!(ask(&h, KEY, &Ask::Unlock { code: other.clone() }).is_err());
        assert!(vault::locked(&h));
        ask(&h, OTHER, &Ask::Unlock { code: code.clone() }).unwrap();
        wait_unlocked(&h);
        assert!(ask(&h, KEY, &Ask::Disable { code: other }).is_err());
        ask(&h, KEY, &Ask::Disable { code }).unwrap();
        assert!(!vault::on(&h));
        assert_eq!(secrets::get(&h, "gitlab-bot-token").unwrap().unwrap(), "glpat-abcdefgh");
    }

    /// 失敗時說明有沒有加密：沒有才能丟掉解鎖碼，已經加密的那一份是唯一的
    #[test]
    fn a_failure_tells_whether_the_key_is_still_needed() {
        let (_t, h) = home(true);
        let e = || Error::new("x");
        assert!(failed(&h, e()).plain);
        let code = Code::generate().unwrap().show();
        ask(&h, KEY, &Ask::Enable { code }).unwrap();
        assert!(!failed(&h, e()).plain);
        // 之前的版本與其他回覆沒有這個欄位：當成需要
        assert!(!serde_json::from_str::<Answer>(r#"{"error":"x"}"#).unwrap().plain);
    }

    /// 只有設定跟著的那台能加密與清除；收回後都不行
    #[test]
    fn others_cannot_encrypt_or_wipe() {
        let (_t, h) = home(true);
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        let code = Code::generate().unwrap().show();
        let all = || {
            [
                Ask::Enable { code: code.clone() },
                Ask::Disable { code: code.clone() },
                Ask::Wipe {},
            ]
        };
        for a in all() {
            assert!(ask(&h, OTHER, &a).unwrap_err().0.contains("do not follow"));
        }
        for bad in [
            &b""[..],
            b"{}",
            b"{\"do\":\"wipe\",\"x\":1}",
            b"[]",
            b"{\"do\":\"unlock\"}",
        ] {
            assert!(answer(&h, KEY, bad, &|| panic!("not reached")).is_err());
        }
        let mut cfg = Config::load(&h).unwrap();
        cfg.host_access.enabled = false;
        cfg.save(&h).unwrap();
        for a in all().into_iter().chain([Ask::Unlock { code: code.clone() }]) {
            assert!(ask(&h, KEY, &a).is_err());
        }
        assert!(!vault::on(&h));
        assert!(secrets::is_set(&h, "gitlab-bot-token").unwrap());
    }

    #[test]
    fn wiping_removes_secrets_keys_and_logins_only() {
        let (_t, h) = home(true);
        secrets::set(&h, "gitlab-bot-token", "glpat-abcdefgh").unwrap();
        vault::enable(&h, &Code::generate().unwrap(), Some(KEY)).unwrap();
        let mut cfg = Config::load(&h).unwrap();
        let env = cfg.environments.entry("default".into()).or_default();
        env.secret_files.insert("app.env".into(), Default::default());
        cfg.save(&h).unwrap();
        for f in [
            "tls/web-ca.key",
            "secret-files/0/app.env",
            "build/config/registry/nexus",
            "build/config/tls/portia.key",
            "state/hosts/vm-1/key",
            "agent/claude/.credentials.json",
            "console/home/.claude/.credentials.json",
            "agent/claude/projects/a.jsonl",
            "state/chats/1.jsonl",
        ] {
            let p = h.path(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let stuck = |_: ()| Err(Error::new("an agent session is running"));
        let a = answer(&h, KEY, b"{\"do\":\"wipe\"}", &|| stuck(())).unwrap();
        assert_eq!(a.wiped, ["/secrets/app.env", "gitlab-bot-token"]);
        assert!(
            a.left.len() == 1 && a.left[0].contains("an agent session is running"),
            "{a:?}"
        );
        for f in [
            "secrets",
            "tls",
            "vault",
            "secret-files",
            "build/config/registry",
            "build/config/tls",
            "state/hosts",
            "agent/claude/.credentials.json",
            "console",
        ] {
            assert!(!h.path(f).exists(), "{f}");
        }
        for f in ["agent/claude/projects/a.jsonl", "state/chats/1.jsonl"] {
            assert!(h.path(f).exists(), "{f}");
        }
        let cfg = Config::load(&h).unwrap();
        assert!(!cfg.host_access.enabled && cfg.host_access.follows.is_none());
        assert!(ask(&h, KEY, &Ask::Wipe {}).is_err(), "it no longer accepts connections");
    }

    #[test]
    fn revoking_lists_where_to_go() {
        let mut cfg = Config::default();
        cfg.gitlab.url = "https://gitlab.example".into();
        let names = [
            "gitlab-bot-token",
            "ssh-prod",
            "env-default.API_KEY",
            "/secrets/app.env",
            "db-password",
        ]
        .map(String::from);
        let text = revoke(&cfg, &names).join("\n");
        assert!(text.contains("https://gitlab.example") && text.contains("ssh-prod") && text.contains("API_KEY"));
        assert!(text.contains("/secrets/app.env"));
        assert!(!text.contains("db-password"));
    }
}
