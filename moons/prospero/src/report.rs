//! 讀取稽核目錄、依時間區間彙總，輸出 Markdown 表格或 JSON。
//!
//! 稽核內容來自 agent (指令、prompt、網址)，輸出到主機終端機前一律清除控制字元，
//! 避免 ANSI escape 等終端機注入。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::source::{self, Data, WorkerEvent};
use crate::time::{self, Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Summary,
    Tools,
    Bash,
    Rejected,
    Prompts,
    Hosts,
    Denied,
    Packages,
    Worker,
    /// 每次 API 請求的金額與 token (不在預設)
    Requests,
}

impl Section {
    pub const DEFAULT: [Section; 8] = [
        Section::Summary,
        Section::Tools,
        Section::Bash,
        Section::Rejected,
        Section::Hosts,
        Section::Denied,
        Section::Packages,
        Section::Worker,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "summary" => Section::Summary,
            "tools" => Section::Tools,
            "bash" => Section::Bash,
            "rejected" => Section::Rejected,
            "prompts" => Section::Prompts,
            "hosts" => Section::Hosts,
            "denied" => Section::Denied,
            "packages" => Section::Packages,
            "worker" => Section::Worker,
            "requests" => Section::Requests,
            _ => return None,
        })
    }
}

pub struct Dirs {
    pub claude: PathBuf,
    pub egress: PathBuf,
    pub portia: PathBuf,
}

/// 目錄內符合前綴與 `.jsonl` 結尾的檔案 (含 collector 輪替後的備份)，依名稱排序。
/// 目錄不存在回傳 `None` (報表標示該來源不存在)；其他讀取錯誤 (例如權限) 一律報錯，不當作沒有資料。
/// 只讀一般檔案，不跟隨 symlink。
fn files(dir: &Path, prefix: &str) -> Result<Option<Vec<PathBuf>>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = entry.file_name();
        let matches = name
            .to_str()
            .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".jsonl"));
        if matches && entry.file_type().is_ok_and(|t| t.is_file()) {
            out.push(entry.path());
        }
    }
    out.sort();
    Ok(Some(out))
}

/// 最後修改時間早於區間開始的檔案不可能含區間內的紀錄 (append 寫入)，略過不讀。
/// 取不到 mtime 時照常讀取 (只影響效能，不影響正確性)。
fn modified_before(meta: &std::fs::Metadata, start_ms: i64) -> bool {
    if start_ms == i64::MIN {
        return false;
    }
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|d| (d.as_millis() as i64) < start_ms)
}

/// 讀取期間最多重新列出目錄的次數
const MAX_LISTINGS: usize = 5;

/// 逐行讀取目錄內的檔案 (見 [`files`])；`line` 收到 `None` 代表那一行不是 UTF-8。目錄不存在時回傳 `false`。
///
/// 讀取期間 collector 可能輪替檔案 (改名後另開新檔) 或刪除過期的檔案：讀完後重新列出，補讀還沒讀過的檔案
/// (以 inode 辨識；檔案保持開啟，inode 不會被重用)；開檔時已不存在的檔案視為過期。
fn each_file(dir: &Path, prefix: &str, start_ms: i64, mut line: impl FnMut(Option<&str>)) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;
    let mut seen = std::collections::HashMap::new();
    for pass in 0..MAX_LISTINGS {
        let Some(paths) = files(dir, prefix)? else {
            return Ok(pass > 0);
        };
        let before = seen.len();
        for path in paths {
            let fail = |e: std::io::Error| format!("{}: {e}", path.display());
            let file = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(fail(e)),
            };
            let meta = file.metadata().map_err(fail)?;
            let key = (meta.dev(), meta.ino());
            if seen.contains_key(&key) {
                continue;
            }
            if !modified_before(&meta, start_ms) {
                each_line(&file, &mut line).map_err(fail)?;
            }
            seen.insert(key, file);
        }
        if seen.len() == before {
            break;
        }
    }
    Ok(true)
}

/// 逐行讀取；不是 UTF-8 的行以 `None` 交給 `f` (不中止，也不吞掉後面的行)，讀取錯誤則報錯。
fn each_line(file: &std::fs::File, f: &mut impl FnMut(Option<&str>)) -> std::io::Result<()> {
    for line in BufReader::new(file).split(b'\n') {
        let line = line?;
        match std::str::from_utf8(&line) {
            Ok(l) if l.trim().is_empty() => {}
            Ok(l) => f(Some(l)),
            Err(_) => f(None),
        }
    }
    Ok(())
}

/// 讀取三個來源，逐行只保留區間內的紀錄 (記憶體只與區間內的筆數相關)。
pub fn load(dirs: &Dirs, range: Range) -> Result<Data, String> {
    let mut data = Data::default();
    let keep = |mut part: Data, data: &mut Data| {
        part.tools.retain(|t| range.contains(t.ms));
        part.rejections.retain(|t| range.contains(t.ms));
        part.prompts.retain(|t| range.contains(t.ms));
        part.requests.retain(|t| range.contains(t.ms));
        part.egress.retain(|t| range.contains(t.ms));
        data.tools.append(&mut part.tools);
        data.rejections.append(&mut part.rejections);
        data.prompts.append(&mut part.prompts);
        data.requests.append(&mut part.requests);
        data.egress.append(&mut part.egress);
        data.unparsed += part.unparsed;
    };
    type Parser = fn(&str, &mut Data) -> bool;
    let sources: [(&Path, &str, &str, Parser); 2] = [
        (&dirs.claude, "", "claude", source::parse_otlp_line),
        (&dirs.egress, "", "egress", source::parse_egress_otlp_line),
    ];
    for (dir, prefix, label, parse) in sources {
        let found = each_file(dir, prefix, range.start_ms, |l| {
            let mut part = Data::default();
            if !l.is_some_and(|l| parse(l, &mut part)) {
                part.unparsed += 1;
            }
            keep(part, &mut data);
        })?;
        if !found {
            data.missing.push(label.to_string());
        }
    }
    let found = each_file(&dirs.portia, "audit-", range.start_ms, |l| {
        match l.and_then(source::parse_portia_line) {
            Some(p) if range.contains(p.ms) => data.packages.push(p),
            Some(_) => {}
            None => data.unparsed += 1,
        }
    })?;
    if !found {
        data.missing.push("portia".into());
    }
    // 「最新 N 筆」依事件時間：批次寫入順序可能與事件時間交錯
    data.tools.sort_by_key(|t| t.ms);
    data.rejections.sort_by_key(|r| r.ms);
    data.prompts.sort_by_key(|p| p.ms);
    data.requests.sort_by_key(|r| r.ms);
    data.egress.sort_by_key(|e| e.ms);
    data.packages.sort_by_key(|p| p.ms);
    Ok(data)
}

/// worker 稽核 (stdin) 的上限：總大小與單行長度。
pub const MAX_WORKER_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_WORKER_LINE: usize = 64 * 1024;
/// 資料上限 [`MAX_WORKER_BYTES`] 之外另留給結尾行的空間 (uran 的資料上限不含結尾行)。
const TRAILER_MAX: u64 = 256;

/// uran 在資料之後送出的結尾行：`{"source":"uran","event":"end","bytes":N}`，N 為之前的資料 bytes。
/// 沒有結尾行或 bytes 不符代表傳輸不完整 (stdin 沒接上、被截斷)，報表明示而不是顯示 0 筆。
fn worker_trailer(line: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    (obj.len() == 3 && obj.get("source")? == "uran" && obj.get("event")? == "end")
        .then(|| obj.get("bytes")?.as_u64())
        .flatten()
}

/// 從 stdin 讀 uran worker 的稽核 JSONL (uran 在主機讀取 `data/worker-audit/` 後傳入)。
/// 過長的行、不是 UTF-8 或格式不符的行計入 `unparsed`；超過總大小或傳輸不完整時在 `missing` 標示。
pub fn load_worker(reader: impl std::io::Read, range: Range, data: &mut Data) -> Result<(), String> {
    load_worker_with(reader, range, data, &WORKER_LIMITS)
}

/// worker 稽核的讀取上限 (正式值為 [`WORKER_LIMITS`]；測試可用小的值驗證邊界)。
pub struct WorkerLimits {
    pub bytes: u64,
    pub trailer: u64,
    pub line: usize,
}

pub const WORKER_LIMITS: WorkerLimits = WorkerLimits {
    bytes: MAX_WORKER_BYTES,
    trailer: TRAILER_MAX,
    line: MAX_WORKER_LINE,
};

fn load_worker_with(
    reader: impl std::io::Read,
    range: Range,
    data: &mut Data,
    lim: &WorkerLimits,
) -> Result<(), String> {
    use std::io::Read;
    data.worker_read = true;
    let mut buf = Vec::new();
    reader
        .take(lim.bytes + lim.trailer + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("worker audit stdin: {e}"))?;
    let over = buf.len() as u64 > lim.bytes + lim.trailer;
    if over {
        // 只處理上限內完整的行
        let cut = buf[..lim.bytes as usize]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1);
        buf.truncate(cut);
    }
    let mut offset: u64 = 0;
    let mut complete = false;
    for raw in buf.split_inclusive(|b| *b == b'\n') {
        let start = offset;
        offset += raw.len() as u64;
        let line = raw.strip_suffix(b"\n").unwrap_or(raw);
        if complete {
            // 結尾行之後不應再有資料
            complete = false;
        }
        if line.len() > lim.line {
            data.unparsed += 1;
            continue;
        }
        match std::str::from_utf8(line) {
            Ok(l) if l.trim().is_empty() => {}
            Ok(l) => {
                if let Some(n) = worker_trailer(l.trim_end()) {
                    complete = n == start;
                    continue;
                }
                match source::parse_worker_line(l.trim_end()) {
                    Some(ev) if range.contains(ev.ms) => data.worker.push(ev),
                    Some(_) => {}
                    None => data.unparsed += 1,
                }
            }
            Err(_) => data.unparsed += 1,
        }
    }
    if over {
        data.missing.push("worker (超過 64 MiB，其餘未讀取)".into());
    } else if !complete {
        data.missing.push("worker (傳輸不完整)".into());
    }
    data.worker.sort_by_key(|e| e.ms);
    Ok(())
}

/// 會改變顯示或隱藏內容的字元：控制字元 (C0、DEL、C1)、bidi 控制、零寬字元、行／段落分隔。
pub fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

/// `prev` 之後的 `c` 是 emoji (或 CJK 異體字) 的 variation selector：只有一個、接在會用到它的字元之後，可以顯示。
/// 接在英文字母後或連續多個 (可夾帶看不見的文字) 仍是 [`is_unsafe`]
fn is_emoji_variant(prev: Option<char>, c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}')
        && prev
            .is_some_and(|p| matches!(p, '0'..='9' | '#' | '*') || !p.is_ascii() && !p.is_whitespace() && !is_unsafe(p))
}

/// 字串含有 [`is_unsafe`] 字元 (emoji 的 variation selector 不算，見 [`is_emoji_variant`])
pub fn has_unsafe(s: &str) -> bool {
    let mut prev = None;
    s.chars().any(|c| {
        let before = prev.replace(c);
        is_unsafe(c) && !is_emoji_variant(before, c)
    })
}

/// 清除 [`is_unsafe`] 字元 (保留 emoji 的 variation selector) 並截斷過長內容。
pub fn sanitize(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev = None;
    for (i, c) in s.chars().enumerate() {
        if i == max_chars {
            out.push('…');
            break;
        }
        let before = prev.replace(c);
        out.push(if is_unsafe(c) && !is_emoji_variant(before, c) {
            '�'
        } else {
            c
        });
    }
    out
}

/// JSON 輸出：serde_json 只跳脫 C0，其餘 [`is_unsafe`] 字元改寫為 `\uXXXX` (仍是合法 JSON，資料不失真)。
pub fn escape_json_output(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_unsafe(c) && c != '\n' {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Markdown 表格儲存格：清除危險字元並跳脫 `\` 與 `|`。
fn cell(s: &str, max_chars: usize) -> String {
    sanitize(s, max_chars).replace('\\', "\\\\").replace('|', "\\|")
}

/// 依 key 計數，回傳依次數遞減 (同次數依 key) 排序的前 `limit` 筆。
fn top<K: Ord + Clone>(items: impl Iterator<Item = (K, u64)>, limit: usize) -> Vec<(K, u64, u64)> {
    let mut map: BTreeMap<K, (u64, u64)> = BTreeMap::new();
    for (k, extra) in items {
        let e = map.entry(k).or_default();
        e.0 += 1;
        e.1 += extra;
    }
    let mut v: Vec<(K, u64, u64)> = map.into_iter().map(|(k, (n, x))| (k, n, x)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(limit);
    v
}

pub struct Report {
    pub range: Range,
    pub offset_s: i64,
    pub limit: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageList {
    /// 完整送達的下載
    Downloaded,
    /// 放行但失敗的下載 (上游沒有這個版本、連線失敗、傳送中斷)
    Failed,
    Denied,
}

impl PackageList {
    fn contains(self, p: &source::Package) -> bool {
        match self {
            PackageList::Downloaded => p.allowed && !p.failed && p.kind == "download",
            PackageList::Failed => p.allowed && p.failed && p.kind == "download",
            PackageList::Denied => !p.allowed,
        }
    }
}

/// (生態系, 套件, 版本) → (第一次, 最後一次, 來源)
type PackageSources = std::collections::HashMap<(String, String, String), (i64, i64, Vec<String>)>;

impl Report {
    fn when(&self, ms: i64) -> String {
        time::format_local(ms, self.offset_s)
    }

    fn tool_counts(d: &Data, limit: usize) -> Vec<(String, u64, u64)> {
        top(
            d.tools
                .iter()
                .map(|t| (t.tool.clone(), u64::from(t.success == Some(false)))),
            limit,
        )
    }

    fn bash(d: &Data, limit: usize) -> Vec<(String, u64, u64)> {
        top(
            d.tools
                .iter()
                .filter(|t| t.tool == "Bash")
                .filter_map(|t| Some((t.input.clone()?, 0))),
            limit,
        )
    }

    fn hosts(d: &Data, allowed: bool, limit: usize) -> Vec<(String, u64, u64)> {
        top(
            d.egress
                .iter()
                .filter(|e| e.allowed == allowed)
                .map(|e| (e.host.clone(), e.bytes)),
            limit,
        )
    }

    /// 次數最多的套件：(生態系, 套件, 版本；拒絕的為原因)
    fn packages(d: &Data, list: PackageList, limit: usize) -> Vec<((String, String, String), u64, u64)> {
        top(
            d.packages.iter().filter(|p| list.contains(p)).map(|p| {
                let third = if list == PackageList::Denied {
                    p.reason.clone()
                } else {
                    p.version.clone().unwrap_or_else(|| "-".into())
                };
                ((p.ecosystem.clone(), p.package.clone(), third), 0)
            }),
            limit,
        )
    }

    fn packages_failed(d: &Data) -> usize {
        d.packages.iter().filter(|p| p.allowed && p.failed).count()
    }

    /// 下載過的套件版本 → (第一次與最後一次的時間、請求的來源：Portia 的 `client_name`，最多 20 個，依名稱)
    fn package_sources(d: &Data) -> PackageSources {
        let mut out = PackageSources::new();
        for p in d.packages.iter().filter(|p| PackageList::Downloaded.contains(p)) {
            let key = (
                p.ecosystem.clone(),
                p.package.clone(),
                p.version.clone().unwrap_or_else(|| "-".into()),
            );
            let e = out.entry(key).or_insert((p.ms, p.ms, Vec::new()));
            e.0 = e.0.min(p.ms);
            e.1 = e.1.max(p.ms);
            if let Some(c) = &p.client
                && !e.2.contains(c)
                && e.2.len() < 20
            {
                e.2.push(c.clone());
            }
        }
        for v in out.values_mut() {
            v.2.sort();
        }
        out
    }

    /// 區間內全部 API 請求的合計 (不受 `limit` 影響)
    fn requests_total(d: &Data) -> Value {
        let sum = |f: fn(&source::ApiRequest) -> u64| d.requests.iter().map(f).fold(0, u64::saturating_add);
        json!({
            "count": d.requests.len(),
            "cost_usd": d.requests.iter().map(|r| r.cost_usd).sum::<f64>(),
            "input_tokens": sum(|r| r.input_tokens),
            "output_tokens": sum(|r| r.output_tokens),
            "cache_read_tokens": sum(|r| r.cache_read_tokens),
            "cache_creation_tokens": sum(|r| r.cache_creation_tokens),
        })
    }

    fn worker_jobs(d: &Data) -> usize {
        d.worker.iter().filter(|e| e.event == "job_start").count()
    }

    fn worker_failed(d: &Data) -> usize {
        d.worker
            .iter()
            .filter(|e| e.event == "job_end" && e.outcome == "failed")
            .count()
    }

    /// 報表列出的事件：略過成功的動作與一般啟動訊息，保留決策與錯誤。
    fn worker_shown(e: &WorkerEvent) -> bool {
        !(e.event == "action" && e.outcome == "accepted") && e.event != "worker_start" && e.event != "worker_stop"
    }

    pub fn markdown(&self, d: &Data, sections: &[Section]) -> String {
        let mut o = String::new();
        let start = if self.range.start_ms == i64::MIN {
            "最早".into()
        } else {
            self.when(self.range.start_ms)
        };
        let sign = if self.offset_s < 0 { '-' } else { '+' };
        let tz = format!(
            "{sign}{:02}{:02}",
            self.offset_s.abs() / 3600,
            (self.offset_s.abs() % 3600) / 60
        );
        o += &format!("# 稽核報表：{start} ～ {} ({tz})\n", self.when(self.range.end_ms - 1));
        let lim = self.limit;
        for s in sections {
            match s {
                Section::Summary => {
                    let failed = d.tools.iter().filter(|t| t.success == Some(false)).count();
                    let blocked = d.egress.iter().filter(|e| !e.allowed).count();
                    let denied = d.packages.iter().filter(|p| !p.allowed).count();
                    o += "\n## 摘要\n\n| 項目 | 數量 |\n|---|---|\n";
                    o += &format!("| tool 呼叫 | {} (失敗 {failed}) |\n", d.tools.len());
                    o += &format!("| 被拒絕的 tool | {} |\n", d.rejections.len());
                    o += &format!("| prompt | {} |\n", d.prompts.len());
                    o += &format!("| 對外連線 | {} (封鎖 {blocked}) |\n", d.egress.len());
                    o += &format!(
                        "| 套件請求 | {} (拒絕 {denied}，失敗 {}) |\n",
                        d.packages.len(),
                        Self::packages_failed(d)
                    );
                    if d.worker_read {
                        o += &format!(
                            "| worker job | {} (失敗 {}) |\n",
                            Self::worker_jobs(d),
                            Self::worker_failed(d)
                        );
                    }
                    o += &format!("| 無法解析的紀錄 | {} |\n", d.unparsed);
                    if !d.missing.is_empty() {
                        o += &format!("| ⚠ 來源不存在或不完整 | {} |\n", d.missing.join(", "));
                    }
                }
                Section::Tools => {
                    o += "\n## Tool 呼叫次數\n\n| tool | 次數 | 失敗 |\n|---|---|---|\n";
                    for (k, n, f) in Self::tool_counts(d, lim) {
                        o += &format!("| {} | {n} | {f} |\n", cell(&k, 80));
                    }
                }
                Section::Bash => {
                    o += &format!("\n## Bash 指令 (前 {lim})\n\n| 次數 | 指令 |\n|---|---|\n");
                    for (k, n, _) in Self::bash(d, lim) {
                        o += &format!("| {n} | `{}` |\n", cell(&k, 200).replace('`', "'"));
                    }
                }
                Section::Rejected => {
                    o += "\n## 被拒絕的 tool\n\n| 時間 | 專案 | tool | 來源 | 參數 |\n|---|---|---|---|---|\n";
                    for r in d.rejections.iter().rev().take(lim) {
                        o += &format!(
                            "| {} | {} | {} | {} | {} |\n",
                            self.when(r.ms),
                            cell(&r.project, 48),
                            cell(&r.tool, 80),
                            cell(&r.source, 40),
                            cell(r.input.as_deref().unwrap_or("-"), 200)
                        );
                    }
                }
                Section::Prompts => {
                    o += "\n## Prompt\n\n| 時間 | 專案 | 內容 |\n|---|---|---|\n";
                    for p in d.prompts.iter().rev().take(lim) {
                        o += &format!(
                            "| {} | {} | {} |\n",
                            self.when(p.ms),
                            cell(&p.project, 48),
                            cell(&p.text, 300)
                        );
                    }
                }
                Section::Hosts => {
                    o += "\n## 網站 (放行)\n\n| host | 次數 | bytes |\n|---|---|---|\n";
                    for (k, n, b) in Self::hosts(d, true, lim) {
                        o += &format!("| {} | {n} | {b} |\n", cell(&k, 120));
                    }
                }
                Section::Denied => {
                    o += "\n## 網站 (封鎖)\n\n| host | 次數 |\n|---|---|\n";
                    for (k, n, _) in Self::hosts(d, false, lim) {
                        o += &format!("| {} | {n} |\n", cell(&k, 120));
                    }
                }
                Section::Worker if !d.worker_read => {}
                Section::Worker => {
                    o += "\n## worker (GitLab 任務)\n\n| 時間 | 事件 | job | MR | 結果 | 原因 |\n|---|---|---|---|---|---|\n";
                    for e in d.worker.iter().rev().filter(|e| Self::worker_shown(e)).take(lim) {
                        let mr = match (e.project_id, e.iid) {
                            (Some(p), Some(i)) => format!("{p}!{i}"),
                            _ => "-".into(),
                        };
                        o += &format!(
                            "| {} | {} | {} | {mr} | {} | {} |\n",
                            self.when(e.ms),
                            cell(&e.event, 40),
                            cell(&e.job, 80),
                            cell(&e.outcome, 40),
                            cell(&e.reason, 200)
                        );
                    }
                }
                Section::Requests => {
                    o += "\n## API 請求\n\n| 時間 | 專案 | session | model | USD | input | output | cache read | cache write | ms |\n|---|---|---|---|---|---|---|---|---|---|\n";
                    for r in d.requests.iter().rev().take(lim) {
                        o += &format!(
                            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                            self.when(r.ms),
                            cell(&r.project, 48),
                            cell(&r.session, 64),
                            cell(&r.model, 64),
                            r.cost_usd,
                            r.input_tokens,
                            r.output_tokens,
                            r.cache_read_tokens,
                            r.cache_creation_tokens,
                            r.duration_ms
                        );
                    }
                }
                Section::Packages => {
                    o += "\n## 套件下載 (放行)\n\n| 生態系 | 套件 | 版本 | 次數 |\n|---|---|---|---|\n";
                    for ((e, p, v), n, _) in Self::packages(d, PackageList::Downloaded, lim) {
                        o += &format!("| {} | {} | {} | {n} |\n", cell(&e, 16), cell(&p, 120), cell(&v, 60));
                    }
                    o += "\n## 套件下載 (失敗)\n\n| 生態系 | 套件 | 版本 | 次數 |\n|---|---|---|---|\n";
                    for ((e, p, v), n, _) in Self::packages(d, PackageList::Failed, lim) {
                        o += &format!("| {} | {} | {} | {n} |\n", cell(&e, 16), cell(&p, 120), cell(&v, 60));
                    }
                    o += "\n## 套件 (拒絕)\n\n| 生態系 | 套件 | 原因 | 次數 |\n|---|---|---|---|\n";
                    for ((e, p, r), n, _) in Self::packages(d, PackageList::Denied, lim) {
                        o += &format!("| {} | {} | {} | {n} |\n", cell(&e, 16), cell(&p, 120), cell(&r, 60));
                    }
                }
            }
        }
        o
    }

    pub fn json(&self, d: &Data, sections: &[Section]) -> Value {
        let lim = self.limit;
        let counted = |v: Vec<(String, u64, u64)>, extra: &str| -> Value {
            v.into_iter()
                .map(|(k, n, x)| json!({"key": k, "count": n, extra: x}))
                .collect()
        };
        let mut out = serde_json::Map::new();
        out.insert(
            "range".into(),
            json!({"start_ms": (self.range.start_ms != i64::MIN).then_some(self.range.start_ms), "end_ms": self.range.end_ms}),
        );
        for s in sections {
            let (key, value) = match s {
                Section::Summary => (
                    "summary",
                    json!({
                        "tool_calls": d.tools.len(),
                        "tool_failures": d.tools.iter().filter(|t| t.success == Some(false)).count(),
                        "rejected_tools": d.rejections.len(),
                        "prompts": d.prompts.len(),
                        "egress": d.egress.len(),
                        "egress_blocked": d.egress.iter().filter(|e| !e.allowed).count(),
                        "package_requests": d.packages.len(),
                        "package_denied": d.packages.iter().filter(|p| !p.allowed).count(),
                        "package_failed": Self::packages_failed(d),
                        "worker_jobs": Self::worker_jobs(d),
                        "worker_failed": Self::worker_failed(d),
                        "unparsed": d.unparsed,
                        "missing_sources": d.missing,
                    }),
                ),
                Section::Tools => ("tools", counted(Self::tool_counts(d, lim), "failures")),
                Section::Bash => ("bash", counted(Self::bash(d, lim), "_")),
                Section::Rejected => (
                    "rejected",
                    d.rejections
                        .iter()
                        .rev()
                        .take(lim)
                        .map(|r| json!({"ms": r.ms, "project": r.project, "tool": r.tool, "source": r.source, "input": r.input}))
                        .collect(),
                ),
                Section::Prompts => (
                    "prompts",
                    d.prompts.iter().rev().take(lim).map(|p| json!({"ms": p.ms, "project": p.project, "text": p.text})).collect(),
                ),
                Section::Worker => (
                    "worker",
                    d.worker
                        .iter()
                        .rev()
                        .filter(|e| Self::worker_shown(e))
                        .take(lim)
                        .map(|e| json!({"ms": e.ms, "event": e.event, "job": e.job, "project_id": e.project_id, "iid": e.iid, "outcome": e.outcome, "reason": e.reason}))
                        .collect(),
                ),
                Section::Requests => (
                    "requests",
                    d.requests
                        .iter()
                        .rev()
                        .take(lim)
                        .map(|r| json!({"ms": r.ms, "project": r.project, "session": r.session, "model": r.model,
                            "cost_usd": r.cost_usd, "input_tokens": r.input_tokens, "output_tokens": r.output_tokens,
                            "cache_read_tokens": r.cache_read_tokens, "cache_creation_tokens": r.cache_creation_tokens,
                            "duration_ms": r.duration_ms}))
                        .collect(),
                ),
                Section::Hosts => ("hosts", counted(Self::hosts(d, true, lim), "bytes")),
                Section::Denied => ("denied", counted(Self::hosts(d, false, lim), "_")),
                Section::Packages => (
                    "packages",
                    json!({
                        "downloaded": ({
                            let sources = Self::package_sources(d);
                            Self::packages(d, PackageList::Downloaded, lim).into_iter().map(|((e, p, v), n, _)| {
                                let (first, last, clients) = sources
                                    .get(&(e.clone(), p.clone(), v.clone()))
                                    .map(|(f, l, c)| (Some(*f), Some(*l), c.clone()))
                                    .unwrap_or_default();
                                json!({"ecosystem": e, "package": p, "version": v, "count": n,
                                    "first_ms": first, "last_ms": last, "clients": clients})
                            }).collect::<Vec<_>>()
                        }),
                        "failed": Self::packages(d, PackageList::Failed, lim).into_iter().map(|((e, p, v), n, _)| json!({"ecosystem": e, "package": p, "version": v, "count": n})).collect::<Vec<_>>(),
                        "denied": Self::packages(d, PackageList::Denied, lim).into_iter().map(|((e, p, r), n, _)| json!({"ecosystem": e, "package": p, "reason": r, "count": n})).collect::<Vec<_>>(),
                    }),
                ),
            };
            out.insert(key.into(), value);
            if *s == Section::Requests {
                out.insert("requests_total".into(), Self::requests_total(d));
            }
        }
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_terminal_escapes() {
        assert_eq!(sanitize("ls\x1b[2J\x1b]0;pwned\x07", 100), "ls�[2J�]0;pwned�");
        assert_eq!(sanitize("a\nb\rc\td", 100), "a�b�c�d");
        assert_eq!(sanitize("\u{9b}31m", 100), "�31m"); // C1 CSI
        assert_eq!(sanitize("中文 ok", 100), "中文 ok");
        assert_eq!(sanitize("abcdef", 3), "abc…");
        assert_eq!(cell("a|b", 10), "a\\|b");
        // `\|` 不可讓儲存格提前結束
        assert_eq!(cell("a\\|b", 10), "a\\\\\\|b");
        // bidi、零寬、行分隔
        assert_eq!(sanitize("rm -rf / #\u{202E}gnp.tac", 100), "rm -rf / #�gnp.tac");
        // tag characters、variation selectors、soft hyphen (不可見，可藏指令)
        assert_eq!(sanitize("a\u{E0041}b\u{FE0F}c\u{E0100}d\u{AD}e", 100), "a�b�c�d�e");
        assert_eq!(
            sanitize("a\u{2066}b\u{200B}c\u{FEFF}d\u{2028}e\u{061C}f", 100),
            "a�b�c�d�e�f"
        );
        // emoji 的 variation selector 保留；開頭、字母後、連續多個 (夾帶看不見的文字)、接在不可見字元後的不留
        for ok in [
            "\u{2764}\u{FE0F}",
            "\u{26A0}\u{FE0F} x",
            "1\u{FE0F}\u{20E3}",
            "\u{845B}\u{FE00}",
        ] {
            assert_eq!(sanitize(ok, 100), ok);
            assert!(!has_unsafe(ok), "{ok}");
        }
        for (bad, want) in [
            ("\u{FE0F}", "�"),
            ("a\u{FE0F}", "a�"),
            (" \u{FE0F}", " �"),
            ("\u{3000}\u{FE0F}", "\u{3000}�"),
            ("\u{2764}\u{FE0F}\u{FE01}\u{FE02}", "\u{2764}\u{FE0F}��"),
            ("\u{200B}\u{FE0F}", "��"),
            ("\u{2764}\u{E0100}", "\u{2764}�"),
        ] {
            assert_eq!(sanitize(bad, 100), want);
            assert!(has_unsafe(bad), "{bad:?}");
        }
    }

    #[test]
    fn json_output_escapes_unsafe_characters() {
        let raw = serde_json::to_string(&serde_json::json!({"c": "x\u{9b}2J\u{7f}\u{202E}y\u{1F600}"})).unwrap();
        let out = escape_json_output(&raw);
        assert_eq!(out, r#"{"c":"x\u009b2J\u007f\u202ey😀"}"#);
        let back: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(back["c"], "x\u{9b}2J\u{7f}\u{202E}y\u{1F600}");
        assert!(!out.chars().any(|c| is_unsafe(c) && c != '\n'));
    }

    #[test]
    fn top_counts_and_orders() {
        let items = [("b", 1), ("a", 2), ("b", 3), ("c", 0), ("a", 0), ("b", 0)].map(|(k, x)| (k.to_string(), x));
        assert_eq!(
            top(items.into_iter(), 2),
            [("b".to_string(), 3, 4), ("a".to_string(), 2, 2)]
        );
    }

    #[test]
    fn only_jsonl_regular_files_with_prefix_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        for n in [
            "audit-2026-11-04.jsonl",
            "audit-2026-11-03.jsonl",
            "other.jsonl",
            "audit-x.txt",
        ] {
            std::fs::write(tmp.path().join(n), "").unwrap();
        }
        std::fs::create_dir(tmp.path().join("audit-dir.jsonl")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", tmp.path().join("audit-link.jsonl")).unwrap();
        let got: Vec<_> = files(tmp.path(), "audit-")
            .unwrap()
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(got, ["audit-2026-11-03.jsonl", "audit-2026-11-04.jsonl"]);
        assert_eq!(files(&tmp.path().join("missing"), ""), Ok(None));
    }

    #[test]
    fn files_modified_before_range_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.jsonl");
        std::fs::write(&p, "x").unwrap();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let meta = std::fs::metadata(&p).unwrap();
        assert!(modified_before(&meta, now_ms + 60_000));
        assert!(!modified_before(&meta, now_ms - 60_000));
        assert!(!modified_before(&meta, i64::MIN));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_directory_is_an_error_not_empty() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("locked");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&dir).is_ok(); // root 不受權限限制，此時無法驗證
        let got = files(&dir, "");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert!(got.is_err());
        }
    }

    fn worker_line(ts: &str, event: &str, extra: &str) -> String {
        format!(r#"{{"ts":"{ts}","source":"worker","event":"{event}"{extra}}}"#)
    }

    fn with_trailer(body: &[u8]) -> Vec<u8> {
        let mut v = body.to_vec();
        v.extend(format!("{{\"source\":\"uran\",\"event\":\"end\",\"bytes\":{}}}\n", body.len()).as_bytes());
        v
    }

    #[test]
    fn worker_stdin_is_filtered_and_limited() {
        let range = Range {
            start_ms: 1_793_671_200_000,
            end_ms: 1_793_757_600_000,
        };
        let mut body: Vec<u8> = b"\xff\xfe\n".to_vec();
        for l in [
            worker_line("2026-11-03T02:00:00Z", "job_start", r#","job":"j1""#),
            worker_line("2026-11-02T02:00:00Z", "job_start", ""), // 區間外
            "x".repeat(MAX_WORKER_LINE + 10),                     // 過長
            worker_line(
                "2026-11-03T03:00:00Z",
                "job_end",
                r#","result":"failed","reason":"逾時\u001b[2J""#,
            ),
        ] {
            body.extend(l.as_bytes());
            body.push(b'\n');
        }
        let mut d = Data::default();
        load_worker(&with_trailer(&body)[..], range, &mut d).unwrap();
        assert_eq!(d.worker.len(), 2);
        assert_eq!(d.worker[1].outcome, "failed");
        assert_eq!(d.unparsed, 2, "invalid UTF-8 and the overlong line");
        assert!(d.missing.is_empty(), "{:?}", d.missing);
        let r = Report {
            range,
            offset_s: 0,
            limit: 10,
        };
        let md = r.markdown(&d, &[Section::Summary, Section::Worker]);
        assert!(md.contains("| worker job | 1 (失敗 1) |"), "{md}");
        assert!(!md.contains('\u{1b}'));
    }

    #[test]
    fn worker_line_limit_is_exact() {
        let range = Range {
            start_ms: i64::MIN,
            end_ms: i64::MAX,
        };
        // 有效的事件，以 `job` 欄位補到剛好 n bytes
        let sized = |n: usize| {
            let base = worker_line("2026-11-03T02:00:00Z", "job_start", r#","job":"""#);
            let pad = n - base.len();
            worker_line(
                "2026-11-03T02:00:00Z",
                "job_start",
                &format!(r#","job":"{}""#, "j".repeat(pad)),
            )
        };
        assert_eq!(sized(MAX_WORKER_LINE).len(), 65_536);
        for (n, parsed) in [(MAX_WORKER_LINE, 1), (MAX_WORKER_LINE + 1, 0)] {
            let body = format!("{}\n", sized(n)).into_bytes();
            let mut d = Data::default();
            load_worker(&with_trailer(&body)[..], range, &mut d).unwrap();
            assert_eq!((d.worker.len(), d.unparsed), (parsed, 1 - parsed), "line of {n} bytes");
            assert!(d.missing.is_empty(), "{:?}", d.missing);
        }
        // 空輸入：沒有結尾行，標示傳輸不完整
        let mut d = Data::default();
        load_worker(&b""[..], range, &mut d).unwrap();
        assert_eq!(d.missing, ["worker (傳輸不完整)"]);
        // 沒有資料、只有結尾行：完整
        let mut d = Data::default();
        load_worker(&with_trailer(b"")[..], range, &mut d).unwrap();
        assert!(d.missing.is_empty());
    }

    #[test]
    fn trailer_allowance_is_exact() {
        // 讀取上限 = 資料上限 + 結尾行預留；以小的上限驗證 (正式值 64 MiB + 256 bytes)
        assert_eq!(MAX_WORKER_BYTES + TRAILER_MAX, 67_109_120);
        let lim = WorkerLimits {
            bytes: 100,
            trailer: 60,
            line: 100,
        };
        let range = Range {
            start_ms: i64::MIN,
            end_ms: i64::MAX,
        };
        let run = |input: &[u8]| {
            let mut d = Data::default();
            load_worker_with(input, range, &mut d, &lim).unwrap();
            d
        };
        // 剛好 160 bytes：不算超過 (沒有有效結尾行，只標示不完整)
        let mut exact = vec![b' '; 159];
        exact.push(b'\n');
        assert_eq!(run(&exact).missing, ["worker (傳輸不完整)"]);
        // 161 bytes：超過
        let mut over = vec![b' '; 160];
        over.push(b'\n');
        let missing = run(&over).missing;
        assert_eq!(missing.len(), 1);
        assert!(missing[0].contains("其餘未讀取"), "{missing:?}");
        // 剛好 100 bytes 的資料加上結尾行：完整
        let data = [vec![b' '; 99], vec![b'\n']].concat();
        let d = run(&with_trailer(&data));
        assert!(d.missing.is_empty(), "{:?}", d.missing);
    }

    #[test]
    fn data_at_the_limit_plus_trailer_is_complete() {
        // uran 的資料上限不含結尾行：剛好 64 MiB 的資料加上結尾行不可被判為超過
        let range = Range {
            start_ms: i64::MIN,
            end_ms: i64::MAX,
        };
        let line = format!("{}\n", worker_line("2026-11-03T02:00:00Z", "job_start", ""));
        let mut body = line.repeat(MAX_WORKER_BYTES as usize / line.len()).into_bytes();
        let pad = MAX_WORKER_BYTES as usize - body.len();
        body.extend(std::iter::repeat_n(b' ', pad.saturating_sub(1)));
        body.push(b'\n');
        assert_eq!(body.len() as u64, MAX_WORKER_BYTES);
        let mut d = Data::default();
        load_worker(&with_trailer(&body)[..], range, &mut d).unwrap();
        assert!(d.missing.is_empty(), "{:?}", d.missing);
    }

    #[test]
    fn worker_stdin_without_valid_trailer_is_flagged() {
        let range = Range {
            start_ms: i64::MIN,
            end_ms: i64::MAX,
        };
        let line = format!("{}\n", worker_line("2026-11-03T02:00:00Z", "job_start", ""));
        for input in [
            Vec::new(),                                                                            // stdin 沒接上
            line.clone().into_bytes(),                                                             // 沒有結尾行
            format!("{line}{{\"source\":\"uran\",\"event\":\"end\",\"bytes\":1}}\n").into_bytes(), // bytes 不符
            {
                let mut v = with_trailer(line.as_bytes());
                v.extend(line.as_bytes()); // 結尾行之後還有資料
                v
            },
        ] {
            let mut d = Data::default();
            load_worker(&input[..], range, &mut d).unwrap();
            assert_eq!(d.missing, ["worker (傳輸不完整)"]);
        }
        let mut d = Data::default();
        load_worker(&with_trailer(b"")[..], range, &mut d).unwrap();
        assert!(d.missing.is_empty(), "empty but complete");
    }

    #[test]
    fn worker_stdin_over_total_limit_is_reported_even_with_overlong_line() {
        let range = Range {
            start_ms: i64::MIN,
            end_ms: i64::MAX,
        };
        let good = format!("{}\n", worker_line("2026-11-03T02:00:00Z", "job_start", ""));
        // 審查重現的案例：有效行 + 64 MiB 不含換行的資料 + 有效行
        let mut big = good.clone().into_bytes();
        big.extend(std::iter::repeat_n(b'x', MAX_WORKER_BYTES as usize + 1024));
        big.push(b'\n');
        big.extend(good.as_bytes());
        let mut d = Data::default();
        load_worker(&big[..], range, &mut d).unwrap();
        assert_eq!(d.worker.len(), 1);
        assert!(d.missing.iter().any(|m| m.contains("64 MiB")), "{:?}", d.missing);
    }

    #[test]
    fn invalid_utf8_line_does_not_hide_later_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("x.jsonl");
        std::fs::write(&path, b"one\n\xff\xfe bad\n\nthree\n").unwrap();
        let (mut seen, mut bad) = (Vec::new(), 0);
        let found = each_file(tmp.path(), "", i64::MIN, |l| match l {
            Some(l) => seen.push(l.to_string()),
            None => bad += 1,
        });
        assert_eq!(found, Ok(true));
        assert_eq!(seen, ["one", "three"]);
        assert_eq!(bad, 1);
        assert_eq!(each_file(&tmp.path().join("nope"), "", i64::MIN, |_| {}), Ok(false));
    }

    /// 讀取期間輪替：改名後的檔案與新開的檔案都讀到、各讀一次；剛被刪除的過期檔案不讓整份失敗
    #[test]
    fn rotation_while_reading_neither_loses_nor_repeats_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |n: &str| tmp.path().join(n);
        std::fs::write(at("claude-1.jsonl"), "oldest\n").unwrap();
        std::fs::write(at("claude-2.jsonl"), "expired\n").unwrap();
        std::fs::write(at("claude.jsonl"), "latest\n").unwrap();
        let mut seen = Vec::new();
        let found = each_file(tmp.path(), "", i64::MIN, |l| {
            if seen.is_empty() {
                std::fs::rename(at("claude.jsonl"), at("claude-3.jsonl")).unwrap();
                std::fs::write(at("claude.jsonl"), "new\n").unwrap();
                std::fs::remove_file(at("claude-2.jsonl")).unwrap();
            }
            seen.push(l.unwrap().to_string());
        });
        assert_eq!(found, Ok(true));
        seen.sort();
        assert_eq!(seen, ["latest", "new", "oldest"]);
    }
}
