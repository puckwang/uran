//! 對話中的圖片 (`docs/web/chats.md`「圖片」)：tool 的結果帶的圖片 (Agent 以 Read、MCP tool 讀到的)，
//! 存在事件檔旁的 `state/chats/<id>.images` (只附加的原始內容，0600；滿了換下為 `<id>.old.images`，只留一個)，事件只記位置與 SHA-256。
//!
//! 內容是 agent 給的：類型只看檔頭 (PNG、JPEG、WebP、GIF；SVG 等一律不收)，大小、邊長、像素、張數都有上限，
//! 不收的記下原因。uran 不解碼圖片，也不依 agent 給的路徑讀檔。

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use uran_web_proto::chats::{ChatEvent, ChatImage};

use crate::error::{Error, Result};
use crate::home::{self, Home};

/// 副檔名 (與事件檔同一個目錄)
pub const EXT: &str = "images";
/// 一張的上限 (bytes)
pub const MAX_IMAGE: usize = 4 * 1024 * 1024;
/// 一個 tool 結果最多保存的張數
pub const MAX_PER_RESULT: usize = 20;
/// 一個 tool 結果最多列出的張數 (含不保存的)
const MAX_LISTED: usize = 50;
/// 單一檔案的上限：放不下時換新的檔案，每段對話保留目前的與上一個
pub const MAX_FILE: u64 = 32 * 1024 * 1024;
/// 全部對話的上限：超過時由最久沒有新圖片的對話開始清除
pub const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
/// 邊長與像素的上限 (瀏覽器解碼要的記憶體)
pub const MAX_SIDE: u32 = 16_384;
pub const MAX_PIXELS: u64 = 40_000_000;
/// 一次讀取的上限 (base64 後仍在控制通道一行的上限內)
pub const PART: usize = 512 * 1024;

pub fn path(home: &Home, id: &str) -> Result<PathBuf> {
    Ok(crate::tasks::chats::event_path(home, id)?.with_extension(EXT))
}

/// 換下來的檔案。`path` 為目前的檔案 ([`path`])
pub fn old_path(path: &Path) -> PathBuf {
    path.with_extension(format!("old.{EXT}"))
}

/// 圖片檔 (含換下來的) 屬於哪段對話；不是圖片檔時為 `None`
pub fn file_chat(name: &str) -> Option<&str> {
    let id = name.strip_suffix(EXT)?.strip_suffix('.')?;
    Some(id.strip_suffix(".old").unwrap_or(id))
}

fn skipped(reason: &str) -> ChatImage {
    ChatImage {
        skipped: Some(reason.into()),
        ..ChatImage::default()
    }
}

/// 類型與大小只看檔頭；不是支援的格式或寬高讀不到時為 `None`
pub(super) fn sniff(b: &[u8]) -> Option<(&'static str, u32, u32)> {
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le16 = |i: usize| Some(u32::from(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?)));
    let le24 = |i: usize| b.get(i..i + 3).map(|x| u32::from_le_bytes([x[0], x[1], x[2], 0]));
    let (mime, w, h) = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        if b.get(12..16)? != b"IHDR" {
            return None;
        }
        ("image/png", be(16)?, be(20)?)
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        ("image/gif", le16(6)?, le16(8)?)
    } else if b.starts_with(b"\xff\xd8\xff") {
        let (w, h) = jpeg_size(b)?;
        ("image/jpeg", w, h)
    } else if b.starts_with(b"RIFF") && b.get(8..12)? == b"WEBP" {
        let (w, h) = match b.get(12..16)? {
            b"VP8 " if b.get(23..26)? == b"\x9d\x01\x2a" => (le16(26)? & 0x3fff, le16(28)? & 0x3fff),
            b"VP8L" if *b.get(20)? == 0x2f => {
                let n = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                ((n & 0x3fff) + 1, ((n >> 14) & 0x3fff) + 1)
            }
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1),
            _ => return None,
        };
        ("image/webp", w, h)
    } else {
        return None;
    };
    (w > 0 && h > 0).then_some((mime, w, h))
}

/// JPEG 的寬高：依序跳過區段，到第一個 SOF
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    loop {
        if *b.get(i)? != 0xff {
            return None;
        }
        // 標記前可以有多個 0xff
        while *b.get(i)? == 0xff {
            i += 1;
        }
        let marker = b[i];
        i += 1;
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let u16_at = |i: usize| Some(u32::from(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?)));
        let len = u16_at(i)? as usize;
        match marker {
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => return Some((u16_at(i + 5)?, u16_at(i + 3)?)),
            // 到了影像資料或結尾還沒有 SOF
            0xd8..=0xda => return None,
            _ if len < 2 => return None,
            _ => i += len,
        }
    }
}

/// 一個 tool 結果的圖片：`Ok` 為可保存的內容，`Err` 為不保存的紀錄
fn decode(block: &Value) -> std::result::Result<(ChatImage, Vec<u8>), ChatImage> {
    let source = &block["source"];
    let data = match (source["type"].as_str(), source["data"].as_str()) {
        (Some("base64"), Some(d)) => d,
        _ => return Err(skipped("type")),
    };
    // 解碼前先擋太大的
    if data.len() / 4 * 3 > MAX_IMAGE + 3 {
        return Err(skipped("size"));
    }
    let bytes = crate::tls::base64_decode(data).ok_or_else(|| skipped("type"))?;
    if bytes.len() > MAX_IMAGE {
        return Err(skipped("size"));
    }
    let (mime, width, height) = sniff(&bytes).ok_or_else(|| skipped("type"))?;
    if width.max(height) > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(skipped("pixels"));
    }
    let image = ChatImage {
        mime: mime.into(),
        width,
        height,
        bytes: bytes.len() as u64,
        sha256: crate::assets::sha256_hex(&bytes),
        ..ChatImage::default()
    };
    Ok((image, bytes))
}

/// 把一行 stream-json 的圖片存檔，記在對應的 `tool_result` 事件 (`events` 為同一行 [`crate::tasks::chats::parse_line`] 的結果)。
/// `keep` 為 false (`web.chat_images`) 時不存，只記下原因
pub fn attach(path: &Path, line: &str, events: &mut [ChatEvent], keep: bool) {
    // 大部分的行沒有圖片：不再解析一次
    if !line.contains("\"image\"") || !events.iter().any(|e| e.kind == "tool_result") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let results = v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "tool_result");
    // parse_line 對每個 tool_result 依序產生一個事件
    for (result, event) in results.zip(events.iter_mut().filter(|e| e.kind == "tool_result")) {
        let blocks = result["content"].as_array().into_iter().flatten();
        let mut stored = 0;
        for block in blocks.filter(|b| b["type"] == "image").take(MAX_LISTED) {
            let image = if !keep {
                skipped("off")
            } else if stored == MAX_PER_RESULT {
                skipped("count")
            } else {
                match decode(block) {
                    Err(why) => why,
                    Ok((image, bytes)) => match append(path, &bytes) {
                        Ok(offset) => {
                            stored += 1;
                            ChatImage { offset, ..image }
                        }
                        Err(e) => {
                            dlog!("chat image: {}", crate::sanitize::terminal_safe(&e.0));
                            skipped("error")
                        }
                    },
                }
            };
            event.images.push(image);
        }
    }
}

/// 換檔不和讀寫、清理交錯
static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 附加一張，回傳開始的位置；放不下 ([`MAX_FILE`]) 時先換新的檔案，取代上次換下來的。寫到一半失敗時截回原本的長度
fn append(path: &Path, bytes: &[u8]) -> Result<u64> {
    let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let io = |e| Error::io(path.display(), e);
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() + bytes.len() as u64 > MAX_FILE) {
        std::fs::rename(path, old_path(path)).map_err(io)?;
    }
    if std::fs::symlink_metadata(path).is_err() {
        home::write_new_private(path, b"")?;
    }
    let mut f = home::open_append_nofollow(path)?;
    let len = f.metadata().map_err(io)?.len();
    if let Err(e) = f.write_all(bytes) {
        let _ = f.set_len(len);
        return Err(io(e));
    }
    Ok(len)
}

/// 讀一張 (目前的檔案沒有時看換下來的)；檔案已清除，或內容和事件記的不同時為 `None`
pub fn read(path: &Path, image: &ChatImage) -> Result<Option<Vec<u8>>> {
    if image.skipped.is_some() || image.bytes == 0 || image.bytes > MAX_IMAGE as u64 {
        return Ok(None);
    }
    let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    match read_from(path, image)? {
        None => read_from(&old_path(path), image),
        found => Ok(found),
    }
}

fn read_from(path: &Path, image: &ChatImage) -> Result<Option<Vec<u8>>> {
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(None);
    }
    let io = |e| Error::io(path.display(), e);
    let mut f = home::open_nofollow(path)?;
    f.seek(SeekFrom::Start(image.offset)).map_err(io)?;
    let mut out = Vec::new();
    f.take(image.bytes).read_to_end(&mut out).map_err(io)?;
    Ok((crate::assets::sha256_hex(&out) == image.sha256).then_some(out))
}

/// 合計超過 `max` 時，由最久沒有寫入的檔案開始刪除 (對話的文字保留，圖片顯示為已清除)
pub fn prune(dir: &Path, max: u64) -> Result<()> {
    // 列出之後換檔的話，同一個路徑已是最新的圖片
    let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let io = |e| Error::io(dir.display(), e);
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if path.extension().is_none_or(|e| e != EXT) {
            continue;
        }
        // 不跟隨 symlink
        if let Ok(m) = std::fs::symlink_metadata(&path)
            && m.is_file()
        {
            files.push((m.modified().map_err(io)?, m.len(), path));
        }
    }
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= max {
            break;
        }
        std::fs::remove_file(&path).map_err(|e| Error::io(path.display(), e))?;
        total -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::sanitize::base64;

    /// 只有檔頭的 PNG (寬高為 `w`、`h`)，後面補 `pad` bytes
    fn png(w: u32, h: u32, pad: usize) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend(vec![7; pad]);
        b
    }

    fn block(bytes: &[u8]) -> Value {
        json!({"type": "image", "source": {"type": "base64", "media_type": "image/svg+xml", "data": base64(bytes)}})
    }

    fn line(results: &[Vec<Value>]) -> String {
        let content: Vec<Value> = results
            .iter()
            .map(|r| json!({"type": "tool_result", "tool_use_id": "t", "content": r}))
            .collect();
        json!({"type": "user", "message": {"content": content}}).to_string()
    }

    fn run(path: &Path, results: &[Vec<Value>], keep: bool) -> Vec<Vec<ChatImage>> {
        let l = line(results);
        let mut ev = crate::tasks::chats::parse_line(&l, &|s| s.to_string()).unwrap();
        attach(path, &l, &mut ev, keep);
        ev.into_iter().map(|e| e.images).collect()
    }

    fn why(i: &ChatImage) -> &str {
        i.skipped.as_deref().unwrap_or("stored")
    }

    #[test]
    fn sizes_come_from_the_header() {
        let vp8 = [
            b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".as_slice(),
            &[0x20, 0x43, 0x58, 0x02],
        ]
        .concat();
        // 0x4320 去掉上面 2 個 bit (縮放) = 800，0x0258 = 600
        assert_eq!(sniff(&vp8), Some(("image/webp", 800, 600)));
        // 799 | 599 << 14 = 0x0095C31F
        let vp8l = [
            b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".as_slice(),
            &[0x1f, 0xc3, 0x95, 0x00],
        ]
        .concat();
        assert_eq!(sniff(&vp8l), Some(("image/webp", 800, 600)));
        let vp8x = [
            b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".as_slice(),
            &[0x1f, 0x03, 0, 0x57, 0x02, 0],
        ]
        .concat();
        assert_eq!(sniff(&vp8x), Some(("image/webp", 800, 600)));
        assert_eq!(sniff(b"GIF89a\x20\x03\x58\x02"), Some(("image/gif", 800, 600)));
        assert_eq!(sniff(&png(800, 600, 0)), Some(("image/png", 800, 600)));
        // APP0 (長度 4) 後面接 SOF2
        let jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc2\0\x11\x08\x02\x58\x03\x20";
        assert_eq!(sniff(jpeg), Some(("image/jpeg", 800, 600)));
        for bad in [
            b"".as_slice(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"\x89PNG\r\n\x1a\n\0\0\0\rIDAT\0\0\0\x01\0\0\0\x01",
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0",
            b"\xff\xd8\xff\xe0\0\0",
            b"\xff\xd8\xff\xda\0\x04ab",
            b"\xff\xd8\xff\xff\xff",
            b"RIFF\0\0\0\0WAVEfmt ",
            b"BM\0\0\0\0",
            b"%PDF-1.7",
        ] {
            assert_eq!(sniff(bad), None, "{bad:?}");
        }
        assert_eq!(sniff(&png(0, 5, 0)), None);
    }

    #[test]
    fn images_go_to_their_own_result_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.images");
        let (a, b) = (png(1, 2, 10), png(3, 4, 20));
        let text = json!({"type": "text", "text": "hi"});
        let out = run(
            &p,
            &[vec![text.clone()], vec![block(&a), text, block(&b)], vec![block(&a)]],
            true,
        );
        assert_eq!(out.iter().map(Vec::len).collect::<Vec<_>>(), [0, 2, 1]);
        // 類型看內容，不看宣告的 (image/svg+xml)
        assert_eq!(
            (out[1][0].mime.as_str(), out[1][0].width, out[1][0].height),
            ("image/png", 1, 2)
        );
        assert_eq!(out[1].iter().map(|i| i.offset).collect::<Vec<_>>(), [0, a.len() as u64]);
        assert_eq!(read(&p, &out[1][1]).unwrap().unwrap(), b);
        assert_eq!(read(&p, &out[2][0]).unwrap().unwrap(), a);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // 位置或內容不同、檔案已清除：不回傳別的內容
        let moved = ChatImage {
            offset: 1,
            ..out[1][0].clone()
        };
        assert_eq!(read(&p, &moved).unwrap(), None);
        let past = ChatImage {
            offset: 1 << 40,
            ..out[1][0].clone()
        };
        assert_eq!(read(&p, &past).unwrap(), None);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(read(&p, &out[1][0]).unwrap(), None);
    }

    #[test]
    fn refused_images_say_why_and_store_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.images");
        let raw = |v: Value| vec![json!({"type": "image", "source": v})];
        for (blocks, want) in [
            (vec![block(b"<svg onload=alert(1)>")], "type"),
            (raw(json!({"type": "url", "url": "https://example.com/a.png"})), "type"),
            (raw(json!({"type": "file", "path": "/etc/passwd"})), "type"),
            (raw(json!({"type": "base64", "data": "!!"})), "type"),
            (raw(json!(null)), "type"),
            (vec![block(&png(1, 1, MAX_IMAGE))], "size"),
            (vec![block(&png(1, 1, MAX_IMAGE - 23))], "size"),
            (vec![block(&png(MAX_SIDE + 1, 1, 0))], "pixels"),
            (vec![block(&png(8000, 5001, 0))], "pixels"),
        ] {
            let out = run(&p, &[blocks], true);
            assert_eq!(why(&out[0][0]), want);
            assert_eq!(read(&p, &out[0][0]).unwrap(), None);
        }
        assert_eq!(why(&run(&p, &[vec![block(&png(1, 1, 0))]], false)[0][0]), "off");
        assert!(!p.exists());
        // 剛好在上限
        assert_eq!(
            why(&run(&p, &[vec![block(&png(8000, 5000, MAX_IMAGE - 24))]], true)[0][0]),
            "stored"
        );
        // 張數：保存 20 張，列出 50 張
        let many = run(&p, &[vec![block(&png(1, 1, 0)); 60]], true).remove(0);
        assert_eq!(many.len(), 50);
        assert_eq!(many.iter().filter(|i| i.skipped.is_none()).count(), 20);
        assert_eq!(why(&many[20]), "count");
    }

    #[test]
    fn a_full_file_is_replaced_and_symlinks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.images");
        home::write_new_private(&p, b"").unwrap();
        let (one, two, three) = (png(1, 1, 0), png(2, 1, 0), png(3, 1, 0));
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        let edge = MAX_FILE - one.len() as u64;
        f.set_len(edge).unwrap();
        // 剛好放得下；下一張換新的檔案，兩張都讀得到
        let out = run(&p, &[vec![block(&one), block(&two)]], true);
        assert_eq!(out[0].iter().map(|i| i.offset).collect::<Vec<_>>(), [edge, 0]);
        assert_eq!(read(&p, &out[0][0]).unwrap().unwrap(), one);
        assert_eq!(read(&p, &out[0][1]).unwrap().unwrap(), two);
        assert_eq!(std::fs::metadata(old_path(&p)).unwrap().len(), MAX_FILE);
        // 再滿一次：只留上一個，更早的顯示為已清除，不會讀到別張
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(MAX_FILE).unwrap();
        let next = run(&p, &[vec![block(&three)]], true);
        assert_eq!(read(&p, &out[0][0]).unwrap(), None);
        assert_eq!(read(&p, &out[0][1]).unwrap().unwrap(), two);
        assert_eq!(read(&p, &next[0][0]).unwrap().unwrap(), three);
        assert_eq!(file_chat("ab-1.images"), Some("ab-1"));
        assert_eq!(file_chat("ab-1.old.images"), Some("ab-1"));
        assert_eq!(file_chat("ab-1.jsonl"), None);
        let target = dir.path().join("target");
        std::fs::write(&target, b"keep").unwrap();
        let link = dir.path().join("l.images");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(why(&run(&link, &[vec![block(&one)]], true)[0][0]), "error");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        assert!(read(&link, &out[0][0]).is_err());
    }

    #[test]
    fn prune_removes_the_oldest_files_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        for (name, len, age) in [
            ("a.images", 10, 30),
            ("b.images", 10, 20),
            ("c.images", 10, 10),
            ("d.jsonl", 99, 40),
        ] {
            let p = dir.path().join(name);
            std::fs::write(&p, vec![0; len]).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_modified(now - std::time::Duration::from_secs(age)).unwrap();
        }
        let left = || {
            let mut v: Vec<String> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        prune(dir.path(), 30).unwrap();
        assert_eq!(left().len(), 4);
        prune(dir.path(), 20).unwrap();
        assert_eq!(left(), ["b.images", "c.images", "d.jsonl"]);
        prune(dir.path(), 0).unwrap();
        assert_eq!(left(), ["d.jsonl"]);
    }
}
