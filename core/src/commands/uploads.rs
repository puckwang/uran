//! 使用者在對話中附加的檔案 (`docs/web/chats.md`「附加檔案」)：瀏覽器分段上傳，寫到
//! `~/.uran/uploads/<Environment 的 slot>/<id>/<檔名>`，只有那個 Environment 的 agent 容器唯讀掛在 `/uploads`。
//!
//! 從 GitLab 讀來的圖片 ([`save_gitlab_image`]) 也放在這裡。
//!
//! 送出訊息時只附上路徑，Agent 用 Read 開；uran 不解讀內容，也不掃描秘密 (使用者自己選的檔案)。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::json;
use uran_web_proto::Username;
use uran_web_proto::chats::{ChatUpload, ChatUploadRead, ChatUploaded, Files, ImagePart, MAX_UPLOAD, UPLOAD_PART};

use super::web::{OpResult, audit_first, internal, load_cfg, to_value};
use super::{Context, chat, chat_images, handoff};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::tasks::Store;
use crate::tasks::uploads::{MAX_TOTAL, Upload};

/// 容器內的掛載點
pub const MOUNT: &str = "/uploads";
/// 從 GitLab 讀來的圖片合計的上限
const MAX_GITLAB_IMAGES: u64 = 200 * 1024 * 1024;
/// 沒有副檔名的 SSH 私鑰
const SSH_KEYS: [&str; 4] = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
/// 訊息後面附上的清單的開頭 (WebUI 依此顯示檔案，`lib/chat.ts` 要一致)
const HEADER: &str = "Attached files (from the user, read-only):";

/// 收檔、清理不交錯
fn lock() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn dir(home: &Home) -> PathBuf {
    home.path(home::UPLOADS)
}

/// agent 不該讀的檔名 (憑證、環境變數、SSH 私鑰)
pub(super) fn is_private(name: &str) -> bool {
    handoff::is_credentials(name) || SSH_KEYS.contains(&handoff::fold(name).as_str())
}

fn slot_dir(home: &Home, slot: u32) -> PathBuf {
    dir(home).join(slot.to_string())
}

fn folder(home: &Home, u: &Upload) -> PathBuf {
    slot_dir(home, u.slot).join(&u.id)
}

/// Environment 的編號：改名不變，所以目錄不必搬
fn slot(cfg: &Config, env: &str) -> u32 {
    crate::agents::environment(&cfg.environments, env).map_or(0, |e| e.slot)
}

/// 每個 Environment 的目錄 (掛載的來源)：0700、非 symlink
pub fn ensure_dirs(home: &Home, cfg: &Config) -> Result<()> {
    home::ensure_private_dir(&dir(home))?;
    for env in crate::agents::environment_names(&cfg.environments) {
        home::ensure_private_dir(&slot_dir(home, slot(cfg, &env)))?;
    }
    Ok(())
}

/// 編號要分給新的 Environment 之前：刪掉用過這個編號、已刪除的 Environment 的檔案，新的看不到
pub fn clear(home: &Home, slot: u32) -> Result<()> {
    let _g = lock();
    Store::open(home)?.uploads_forget_slot(slot)?;
    crate::assets::remove_tree(&slot_dir(home, slot))
}

/// `chats.upload`
pub(super) fn receive(ctx: &Context, actor: &Username, a: &ChatUpload) -> OpResult {
    let data = crate::tls::base64_decode(&a.data)
        .filter(|d| d.len() <= UPLOAD_PART)
        .ok_or("the uploaded data is not valid")?;
    let _g = lock();
    let s = Store::open(&ctx.home).map_err(internal)?;
    let u = match (&a.id, &a.agent, &a.name, a.bytes) {
        (Some(id), None, None, None) => s
            .upload(id.as_str())
            .map_err(internal)?
            .filter(|u| !u.done)
            .ok_or("the upload is no longer there; attach the file again")?,
        (None, Some(agent), Some(name), Some(bytes)) if a.offset == 0 => {
            begin(ctx, &s, agent.as_str(), name.as_str(), bytes)?
        }
        _ => return Err("give either id, or agent, name and bytes with offset 0".into()),
    };
    let done = append(ctx, &s, actor, &u, a.offset, &data).inspect_err(|_| {
        let _ = s.upload_drop(&u.id);
        let _ = crate::assets::remove_tree(&folder(&ctx.home, &u));
    })?;
    to_value(ChatUploaded { id: u.id, done })
}

fn begin(ctx: &Context, s: &Store, agent: &str, name: &str, bytes: u64) -> std::result::Result<Upload, String> {
    let cfg = load_cfg(ctx)?;
    let entry = cfg
        .agents
        .get(agent)
        .ok_or_else(|| format!("agent {agent} does not exist"))?;
    if bytes == 0 {
        return Err("the file is empty".into());
    }
    if bytes > MAX_UPLOAD {
        return Err(format!("the file is larger than {} MiB", MAX_UPLOAD / (1024 * 1024)));
    }
    if is_private(name) {
        return Err(format!(
            "{name} is not accepted: agents may not read files with this name (credentials or environment)"
        ));
    }
    let u = Upload {
        id: chat::new_uuid().map_err(internal)?,
        agent: agent.into(),
        slot: slot(&cfg, &entry.environment),
        name: name.into(),
        bytes,
        mime: String::new(),
        done: false,
    };
    ensure_dirs(&ctx.home, &cfg).map_err(internal)?;
    for old in s.upload_begin(&u, MAX_TOTAL).map_err(|e| e.0)? {
        crate::assets::remove_tree(&folder(&ctx.home, &old)).map_err(internal)?;
    }
    let make = || -> Result<()> {
        home::ensure_private_dir(&folder(&ctx.home, &u))?;
        home::write_new_private(&folder(&ctx.home, &u).join(&u.name), b"")
    };
    make().map_err(|e| {
        let _ = s.upload_drop(&u.id);
        internal(e)
    })?;
    Ok(u)
}

/// 附加一段；收完時先寫稽核 (寫不進去就不收)，才可以附在訊息。回傳是否收完
fn append(
    ctx: &Context,
    s: &Store,
    actor: &Username,
    u: &Upload,
    offset: u64,
    data: &[u8],
) -> std::result::Result<bool, String> {
    let path = folder(&ctx.home, u).join(&u.name);
    let mut f = home::open_append_nofollow(&path).map_err(internal)?;
    let have = f.metadata().map_err(|e| internal(Error::io(path.display(), e)))?.len();
    if have != offset || have + data.len() as u64 > u.bytes || data.is_empty() {
        return Err("the upload was interrupted; attach the file again".into());
    }
    f.write_all(data).map_err(|e| internal(Error::io(path.display(), e)))?;
    if have + (data.len() as u64) < u.bytes {
        return Ok(false);
    }
    f.sync_all().map_err(|e| internal(Error::io(path.display(), e)))?;
    let body = read(&path).map_err(internal)?;
    audit_first(
        ctx,
        "chat",
        Some(actor),
        json!({"action": "upload", "upload": u.id, "agent": u.agent, "name": u.name, "bytes": u.bytes,
               "sha256": crate::assets::sha256_hex(&body)}),
    )?;
    let mime = image_type(&body).unwrap_or_default();
    s.upload_done(&u.id, mime).map_err(internal)?;
    Ok(true)
}

/// 看檔頭是不是可以顯示的圖片 (PNG、JPEG、WebP、GIF，尺寸在上限內)
fn image_type(body: &[u8]) -> Option<&'static str> {
    chat_images::sniff(body)
        .filter(|(_, w, h)| {
            (*w).max(*h) <= chat_images::MAX_SIDE && u64::from(*w) * u64::from(*h) <= chat_images::MAX_PIXELS
        })
        .map(|(m, _, _)| m)
}

/// 存下從 GitLab 讀來的圖片，回傳 agent 容器內的路徑。檔名由 uran 取 (不用貼圖的人取的)
pub(super) fn save_gitlab_image(home: &Home, cfg: &Config, agent: &str, body: &[u8]) -> Result<String> {
    let mime = image_type(body)
        .ok_or_else(|| Error::new("not an image that can be shown (PNG, JPEG, WebP or GIF, up to 40 megapixels)"))?;
    let entry = cfg
        .agents
        .get(agent)
        .ok_or_else(|| Error::new(format!("agent {agent} does not exist")))?;
    let u = Upload {
        id: chat::new_uuid()?,
        agent: agent.into(),
        slot: slot(cfg, &entry.environment),
        name: format!("image.{}", mime.trim_start_matches("image/")),
        bytes: body.len() as u64,
        mime: mime.into(),
        done: false,
    };
    let _g = lock();
    let s = Store::open(home)?;
    ensure_dirs(home, cfg)?;
    for old in s.upload_begin_gitlab(&u, MAX_GITLAB_IMAGES, MAX_TOTAL)? {
        crate::assets::remove_tree(&folder(home, &old))?;
    }
    let save = || -> Result<()> {
        home::ensure_private_dir(&folder(home, &u))?;
        home::write_new_private(&folder(home, &u).join(&u.name), body)?;
        s.upload_done(&u.id, mime)
    };
    save().inspect_err(|_| {
        let _ = s.upload_drop(&u.id);
        let _ = crate::assets::remove_tree(&folder(home, &u));
    })?;
    Ok(format!("{MOUNT}/{}/{}", u.id, u.name))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    std::io::Read::read_to_end(&mut home::open_nofollow(path)?, &mut b).map_err(|e| Error::io(path.display(), e))?;
    Ok(b)
}

/// `chats.upload_read`：只給看得出是圖片的 (PNG、JPEG、WebP、GIF)，其他內容不送到瀏覽器
pub(super) fn image(ctx: &Context, a: &ChatUploadRead) -> OpResult {
    let s = Store::open(&ctx.home).map_err(internal)?;
    let gone = || {
        to_value(ImagePart {
            mime: String::new(),
            data: String::new(),
            parts: 0,
        })
    };
    let Some(u) = s.upload(a.id.as_str()).map_err(internal)?.filter(|u| u.done) else {
        return gone();
    };
    if u.mime.is_empty() {
        return Err("the file is not an image that can be shown".into());
    }
    let Ok(body) = read(&folder(&ctx.home, &u).join(&u.name)) else {
        return gone();
    };
    let part = body
        .chunks(chat_images::PART)
        .nth(a.part as usize)
        .ok_or("the image has no such part")?;
    to_value(ImagePart {
        mime: u.mime,
        data: crate::sanitize::base64(part),
        parts: body.len().div_ceil(chat_images::PART) as u32,
    })
}

/// 附在一則訊息的檔案：沒有 [`Attached::sent`] 就離開時放回去，可以再附
pub(super) struct Attached<'a> {
    store: &'a Store,
    files: Vec<Upload>,
    sent: std::cell::Cell<bool>,
}

impl<'a> Attached<'a> {
    pub fn take(
        store: &'a Store,
        cfg: &Config,
        agent: &str,
        chat: &str,
        files: &Files,
    ) -> std::result::Result<Self, String> {
        let slot = cfg.agents.get(agent).map_or(0, |a| slot(cfg, &a.environment));
        Ok(Self {
            store,
            files: store.uploads_take(files.iter(), agent, slot, chat).map_err(|e| e.0)?,
            sent: false.into(),
        })
    }

    pub fn sent(&self) {
        self.sent.set(true);
    }

    pub fn ids(&self) -> Vec<&str> {
        self.files.iter().map(|u| u.id.as_str()).collect()
    }

    /// 給 Agent 的訊息：文字之後列出檔案的路徑
    pub fn message(&self, text: &str) -> String {
        if self.files.is_empty() {
            return text.into();
        }
        let list: Vec<String> = self
            .files
            .iter()
            .map(|u| {
                let mime = if u.mime.is_empty() { "file" } else { u.mime.as_str() };
                format!("- {MOUNT}/{}/{} ({mime}, {} bytes)", u.id, u.name, u.bytes)
            })
            .collect();
        let gap = if text.is_empty() { "" } else { "\n\n" };
        format!("{text}{gap}{HEADER}\n{}", list.join("\n"))
    }

    /// 新對話的標題：只有檔案時用檔名
    pub fn title(&self, text: &str) -> String {
        match self.files.first() {
            Some(u) if text.is_empty() => u.name.clone(),
            _ => text.into(),
        }
    }
}

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        if !self.sent.get() {
            let _ = self.store.uploads_release(&self.files);
        }
    }
}

/// 刪除一天內沒有送出的、對話已刪除的，以及資料庫沒有的目錄
pub fn prune(home: &Home, store: &Store, now_ms: i64) -> Result<()> {
    let _g = lock();
    let keep: std::collections::HashSet<PathBuf> =
        store.uploads_prune(now_ms)?.iter().map(|u| folder(home, u)).collect();
    home::ensure_private_dir(&dir(home))?;
    let list = |d: &Path| -> Result<Vec<PathBuf>> {
        std::fs::read_dir(d)
            .map_err(|e| Error::io(d.display(), e))?
            .map(|e| e.map(|e| e.path()).map_err(|e| Error::io(d.display(), e)))
            .collect()
    };
    for slot in list(&dir(home))? {
        // 掛載的來源本身不刪
        if !std::fs::symlink_metadata(&slot).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        for p in list(&slot)?.iter().filter(|p| !keep.contains(*p)) {
            crate::assets::remove_tree(p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::web::{Limiter, Masker, handle};
    use super::*;
    use crate::agents::{AgentEntry, EnvironmentConfig};
    use crate::tasks::chats::Transition;
    use crate::time;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x03rest";

    /// `main`、`other` 在 default，`web` 在 Environment `web` (slot 1)
    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        let web = EnvironmentConfig {
            slot: 1,
            ..Default::default()
        };
        cfg.environments.insert("web".into(), web);
        for (name, environment) in [("main", "default"), ("other", "default"), ("web", "web")] {
            let entry = AgentEntry {
                environment: environment.into(),
                ..Default::default()
            };
            cfg.agents.insert(name.into(), entry);
        }
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn call(ctx: &Context, op: &str, args: Value) -> Value {
        let line = json!({"id": 1, "op": op, "actor": "uran", "args": args}).to_string();
        serde_json::from_str(&handle(ctx, &Masker::new(&[]), &Limiter::default(), line.as_bytes())).unwrap()
    }

    fn err(v: &Value) -> &str {
        assert_eq!(v["ok"], false, "{v}");
        v["error"].as_str().unwrap()
    }

    fn first(ctx: &Context, agent: &str, name: &str, bytes: usize, data: &[u8]) -> Value {
        let data = crate::sanitize::base64(data);
        call(
            ctx,
            "chats.upload",
            json!({"agent": agent, "name": name, "bytes": bytes, "offset": 0, "data": data}),
        )
    }

    fn next(ctx: &Context, id: &str, offset: usize, data: &[u8]) -> Value {
        let data = crate::sanitize::base64(data);
        call(ctx, "chats.upload", json!({"id": id, "offset": offset, "data": data}))
    }

    fn put(ctx: &Context, agent: &str, name: &str, body: &[u8]) -> String {
        let v = first(ctx, agent, name, body.len(), body);
        assert_eq!(v["result"]["done"], true, "{v}");
        v["result"]["id"].as_str().unwrap().into()
    }

    /// 回合進行中的對話：送出的訊息會排入，不需要容器
    fn running(ctx: &Context, agent: &str, env: &str) -> String {
        let s = Store::open(&ctx.home).unwrap();
        let id = chat::new_uuid().unwrap();
        s.chat_create(&id, agent, env, "web", None, "hi").unwrap();
        s.chat_transition(&id, Transition::StartTurn).unwrap();
        id
    }

    fn stored(ctx: &Context) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for slot in std::fs::read_dir(dir(&ctx.home)).into_iter().flatten().flatten() {
            out.extend(std::fs::read_dir(slot.path()).unwrap().map(|e| e.unwrap().path()));
        }
        out
    }

    /// 從 GitLab 讀來的圖片：只在 agent 所在的 Environment、不能附到訊息、一天後刪除，放不下時只擠掉同類的
    #[test]
    fn gitlab_images_are_kept_apart_from_what_the_user_attached() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let save = |agent: &str, body: &[u8]| save_gitlab_image(&c.home, &c.cfg, agent, body);
        let id = |p: &str| p.split('/').nth(2).unwrap().to_string();
        let path = save("web", PNG).unwrap();
        assert_eq!(path, format!("/uploads/{}/image.png", id(&path)));
        let real = dir(&c.home).join("1").join(id(&path)).join("image.png");
        assert!(read(&real).unwrap() == PNG);
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        // 不是圖片、尺寸太大、不存在的 Agent：什麼都不留
        let huge = [&PNG[..16], &[0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff], b"rest"].concat();
        for body in [b"<svg onload=x>".as_slice(), b"", b"%PDF-1.7", &huge] {
            assert!(save("web", body).unwrap_err().0.contains("not an image"));
        }
        assert!(save("nobody", PNG).is_err());
        assert_eq!(stored(&c).len(), 1);
        // 不能附到訊息
        let chat = running(&c, "web", "web");
        let v = call(&c, "chats.send", json!({"id": chat, "text": "x", "files": [id(&path)]}));
        assert!(err(&v).contains("attach it again"), "{v}");

        // 滿了：使用者的檔案先擠掉圖片；圖片不會擠掉使用者的
        let mine = put(&c, "main", "a.txt", b"hello");
        s.uploads_age(&mine, 1);
        let n = PNG.len() as u64;
        let new = |bytes: u64| Upload {
            id: chat::new_uuid().unwrap(),
            agent: "main".into(),
            slot: 0,
            name: "x".into(),
            bytes,
            mime: String::new(),
            done: false,
        };
        assert!(s.upload_begin_gitlab(&new(n + 1), 1000, n + 5).is_err());
        assert!(s.upload(&mine).unwrap().is_some() && s.upload(&id(&path)).unwrap().is_some());
        let second = id(&save("web", PNG).unwrap());
        s.uploads_age(&id(&path), 5);
        // 圖片自己的上限：刪最舊的一張
        let gone = s.upload_begin_gitlab(&new(1), 2 * n, 1000).unwrap();
        assert_eq!(gone.iter().map(|u| u.id.clone()).collect::<Vec<_>>(), [id(&path)]);
        let gone = s.upload_begin(&new(1), n + 6).unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(
            (gone[0].id.clone(), s.upload(&mine).unwrap().is_some()),
            (second.clone(), true)
        );

        let last = save("web", PNG).unwrap();
        prune(&c.home, &s, time::now_ms()).unwrap();
        assert!(s.upload(&id(&last)).unwrap().is_some());
        prune(&c.home, &s, time::now_ms() + time::DAY_MS + 1000).unwrap();
        assert!(s.upload(&id(&last)).unwrap().is_none());
        assert!(!dir(&c.home).join("1").join(id(&last)).exists());
    }

    #[test]
    fn parts_become_one_private_file_that_a_message_points_to() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, c) = ctx();
        let body: Vec<u8> = PNG.iter().copied().chain((0..UPLOAD_PART).map(|i| i as u8)).collect();
        let v = first(&c, "web", "螢幕 1.png", body.len(), &body[..UPLOAD_PART]);
        assert_eq!(v["result"]["done"], false, "{v}");
        let id = v["result"]["id"].as_str().unwrap().to_string();
        let chat = running(&c, "web", "web");
        let send = |id: &str| call(&c, "chats.send", json!({"id": chat, "text": "看這張", "files": [id]}));
        assert!(err(&send(&id)).contains("attach it again"), "not complete yet");
        assert_eq!(next(&c, &id, UPLOAD_PART, &body[UPLOAD_PART..])["result"]["done"], true);
        // 只在 agent 所在的 Environment 的目錄
        let path = dir(&c.home).join("1").join(&id).join("螢幕 1.png");
        assert!(read(&path).unwrap() == body);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
        // 收完後不能再改
        assert!(err(&next(&c, &id, body.len(), b"x")).contains("no longer there"));

        assert_eq!(send(&id)["ok"], true);
        let q = Store::open(&c.home).unwrap().inbox(&chat).unwrap();
        assert_eq!(
            q[0].text,
            format!(
                "看這張\n\nAttached files (from the user, read-only):\n- /uploads/{id}/螢幕 1.png (image/png, {} bytes)",
                body.len()
            )
        );
        // 只有檔案、沒有文字也可以；兩者都沒有不行
        let only = put(&c, "web", "a.txt", b"hello");
        assert_eq!(call(&c, "chats.send", json!({"id": chat, "files": [only]}))["ok"], true);
        let q = Store::open(&c.home).unwrap().inbox(&chat).unwrap();
        assert!(q[1].text.starts_with(HEADER) && q[1].text.ends_with("/a.txt (file, 5 bytes)"));
        assert_eq!(call(&c, "chats.send", json!({"id": chat}))["ok"], false);

        // 圖片可以分段讀回，其他檔案不行
        let part = |id: &str, n: u64| call(&c, "chats.upload_read", json!({"id": id, "part": n}));
        let mut got = Vec::new();
        for n in 0..2 {
            let v = part(&id, n);
            assert_eq!(
                (&v["result"]["mime"], &v["result"]["parts"]),
                (&json!("image/png"), &json!(2))
            );
            assert!(v.to_string().len() < uran_web_proto::wire::MAX_LINE);
            got.extend(crate::tls::base64_decode(v["result"]["data"].as_str().unwrap()).unwrap());
        }
        assert!(got == body);
        assert!(err(&part(&id, 2)).contains("no such part"));
        assert!(err(&part(&only, 0)).contains("not an image"));
        assert_eq!(part(&chat, 0)["result"]["parts"], 0, "no such upload");
    }

    /// 滿了：放久沒送出的先刪，剛上傳的與對話中的留著
    #[test]
    fn a_full_area_gives_up_old_unsent_files_first() {
        let (_t, c) = ctx();
        let chat = running(&c, "main", "default");
        let (old, fresh, used) = (
            put(&c, "main", "old", b"12345"),
            put(&c, "main", "fresh", b"12345"),
            put(&c, "main", "used", b"12345"),
        );
        assert_eq!(call(&c, "chats.send", json!({"id": chat, "files": [used]}))["ok"], true);
        let s = Store::open(&c.home).unwrap();
        let ago = crate::time::now_ms() - 11 * 60 * 1000;
        s.uploads_age(&old, ago);
        s.uploads_age(&used, ago);
        let new = Upload {
            id: chat::new_uuid().unwrap(),
            bytes: 5,
            ..s.upload(&old).unwrap().unwrap()
        };
        let gone = s.upload_begin(&new, 15).unwrap();
        assert_eq!(gone.iter().map(|u| &u.id).collect::<Vec<_>>(), [&old]);
        assert!(s.upload(&fresh).unwrap().is_some() && s.upload(&used).unwrap().is_some());
        assert!(
            s.upload_begin(
                &Upload {
                    id: chat::new_uuid().unwrap(),
                    ..new
                },
                15
            )
            .is_err()
        );
    }

    /// 繞過：路徑、檔名、大小、順序、宣稱的類型
    #[test]
    fn hostile_uploads_are_refused_and_leave_nothing() {
        let (_t, c) = ctx();
        for name in [
            "../x",
            "..",
            "/etc/passwd",
            "a/../../b",
            "a\\b",
            "a\u{202e}gnp.sh",
            "a\nb",
            "a.\u{212a}ey",
            "",
        ] {
            assert_eq!(first(&c, "main", name, 1, b"x")["ok"], false, "{name:?}");
        }
        for name in [
            ".env",
            ".ENV.local",
            "id.PEM",
            "x.pfx",
            "NuGet.Config",
            "secrets.json",
            ".npmrc",
            "id_rsa",
            "ID_ED25519",
        ] {
            assert!(err(&first(&c, "main", name, 1, b"x")).contains("credentials"), "{name}");
        }
        assert!(err(&first(&c, "ghost", "a", 1, b"x")).contains("does not exist"));
        assert!(err(&first(&c, "main", "a", 0, b"")).contains("empty"));
        assert!(err(&first(&c, "main", "a", MAX_UPLOAD as usize + 1, b"x")).contains("larger than 20 MiB"));
        assert!(
            err(&first(&c, "main", "a", 2, b"xyz")).contains("interrupted"),
            "more than announced"
        );
        let big = vec![0; UPLOAD_PART + 1];
        assert!(err(&first(&c, "main", "a", big.len(), &big)).contains("not valid"));
        for args in [
            json!({"agent": "main", "name": "a", "bytes": 1, "offset": 0, "data": "@@"}),
            json!({"agent": "main", "name": "a", "bytes": 1, "offset": 1, "data": "eA=="}),
            json!({"agent": "main", "name": "a", "offset": 0, "data": "eA=="}),
            json!({"id": chat::new_uuid().unwrap(), "agent": "web", "offset": 0, "data": "eA=="}),
            json!({"id": chat::new_uuid().unwrap(), "offset": 0, "data": "eA=="}),
        ] {
            assert_eq!(call(&c, "chats.upload", args.clone())["ok"], false, "{args}");
        }
        // 順序錯的一段：整個檔案作廢
        let v = first(&c, "main", "a", 4, b"ab");
        let id = v["result"]["id"].as_str().unwrap();
        assert!(err(&next(&c, id, 0, b"ab")).contains("interrupted"));
        assert!(err(&next(&c, id, 2, b"cd")).contains("no longer there"));
        assert_eq!(stored(&c), Vec::<PathBuf>::new());
        // 內容不是圖片時，副檔名與宣稱都不算
        let svg = put(&c, "main", "a.png", b"<svg onload=alert(1)>");
        assert!(err(&call(&c, "chats.upload_read", json!({"id": svg, "part": 0}))).contains("not an image"));
    }

    /// 稽核寫不進去時不收 (fail closed)
    #[test]
    fn an_upload_without_an_audit_record_is_refused() {
        let (_t, c) = ctx();
        let audit = c.home.path(crate::audit::HOST_DIR);
        let _ = std::fs::remove_dir_all(&audit);
        std::fs::create_dir_all(audit.parent().unwrap()).unwrap();
        std::fs::write(&audit, "").unwrap();
        assert_eq!(first(&c, "main", "a", 1, b"x")["ok"], false);
        assert_eq!(stored(&c), Vec::<PathBuf>::new());
    }

    /// 只能附在同一個 Agent、同一個 Environment 的一段對話；沒送出去的可以再附
    #[test]
    fn a_file_belongs_to_one_agent_and_one_chat() {
        let (_t, c) = ctx();
        let (a, b) = (running(&c, "main", "default"), running(&c, "main", "default"));
        let (other, web) = (running(&c, "other", "default"), running(&c, "web", "web"));
        let send = |chat: &str, files: Value| call(&c, "chats.send", json!({"id": chat, "text": "x", "files": files}));
        let (one, two) = (put(&c, "main", "1", b"1"), put(&c, "main", "2", b"2"));
        assert_eq!(send(&other, json!([one]))["ok"], false);
        assert_eq!(send(&web, json!([one]))["ok"], false);
        // 有一個不符：全部不附
        assert_eq!(send(&a, json!([one, chat::new_uuid().unwrap()]))["ok"], false);
        assert_eq!(send(&b, json!([one, two]))["ok"], true);
        assert!(err(&send(&a, json!([two]))).contains("another chat"));
        // 取消排入後在同一段對話再送
        assert_eq!(send(&b, json!([two]))["ok"], true);
        // 排入的已滿：放回去，之後仍可以附在別的對話
        let three = put(&c, "main", "3", b"3");
        while send(&b, json!([]))["ok"] == true {}
        assert_eq!(send(&b, json!([three]))["ok"], false);
        assert_eq!(send(&a, json!([three]))["ok"], true);
    }

    #[test]
    fn files_are_deleted_with_their_chat_or_after_a_day() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let chat = running(&c, "main", "default");
        let (kept, unsent) = (put(&c, "main", "1", b"1"), put(&c, "main", "2", b"2"));
        assert_eq!(call(&c, "chats.send", json!({"id": chat, "files": [kept]}))["ok"], true);
        let stray = dir(&c.home).join("0/stray");
        std::fs::create_dir(&stray).unwrap();
        let now = crate::time::now_ms();
        prune(&c.home, &s, now).unwrap();
        assert!(!stray.exists());
        assert_eq!(stored(&c).len(), 2);
        prune(&c.home, &s, now + 2 * crate::time::DAY_MS).unwrap();
        assert_eq!(stored(&c), [dir(&c.home).join("0").join(&kept)]);
        assert!(s.upload(&unsent).unwrap().is_none());
        // 掛載的來源留著
        assert!(dir(&c.home).join("1").is_dir());
    }

    /// 滿了：先刪已封存對話的，還在用的不刪而是拒絕
    #[test]
    fn a_full_area_only_drops_files_of_archived_chats() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let (open, closed) = (running(&c, "main", "default"), running(&c, "main", "default"));
        let (a, b) = (put(&c, "main", "a", b"1234"), put(&c, "main", "b", b"1234"));
        for (chat, id) in [(&open, &a), (&closed, &b)] {
            assert_eq!(call(&c, "chats.send", json!({"id": chat, "files": [id]}))["ok"], true);
        }
        s.chat_transition(&closed, Transition::TurnFailed).unwrap();
        s.chat_transition(&closed, Transition::Close).unwrap();
        let new = |id: &str| Upload {
            id: id.into(),
            agent: "main".into(),
            slot: 0,
            name: "n".into(),
            bytes: 4,
            mime: String::new(),
            done: false,
        };
        let gone = s.upload_begin(&new("n1"), 10).unwrap();
        assert_eq!(gone.iter().map(|u| &u.id).collect::<Vec<_>>(), [&b]);
        assert!(s.upload_begin(&new("n2"), 10).unwrap_err().0.contains("full"));
        assert!(s.upload(&a).unwrap().is_some());
    }

    /// 編號重新分配前清掉：新的 Environment 看不到已刪除的那一個的檔案
    #[test]
    fn a_reused_slot_starts_empty() {
        let (_t, c) = ctx();
        let (web, main) = (put(&c, "web", "a", b"1"), put(&c, "main", "b", b"1"));
        clear(&c.home, 1).unwrap();
        assert_eq!(stored(&c), [dir(&c.home).join("0").join(&main)]);
        assert!(Store::open(&c.home).unwrap().upload(&web).unwrap().is_none());
    }
}
