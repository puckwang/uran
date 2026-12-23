//! 失敗的 CI job 的 log：取最後一段，去掉終端機控制碼與 GitLab 的時間戳記，遮蔽憑證 ([`crate::redact`])。
//! 內容由 repo 的 CI 產生，不可信；core 標示後才交給 agent。

use crate::{clean, redact};

/// 保留 log 最後幾個位元組來處理 (遮蔽要看到私鑰的開頭，所以比顯示的多)
pub const WINDOW: usize = 256 * 1024;

/// 讀取中的 log：只留最後 [`WINDOW`]，並記下略過幾行
#[derive(Debug, Default)]
pub struct Tail {
    buf: Vec<u8>,
    dropped_lines: u64,
    clipped: bool,
}

impl Tail {
    pub fn push(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
        // 留到兩倍才丟，搬移的成本平均到每個位元組
        if self.buf.len() > 2 * WINDOW {
            self.trim();
        }
    }

    fn trim(&mut self) {
        if self.buf.len() > WINDOW {
            let cut = self.buf.len() - WINDOW;
            self.dropped_lines += self.buf[..cut].iter().filter(|b| **b == b'\n').count() as u64;
            self.buf.drain(..cut);
            self.clipped = true;
        }
    }

    /// 整理成行。開頭被切斷的那一行丟掉：憑證可能剛好被切開而認不出來
    pub fn finish(mut self) -> Log {
        self.trim();
        let raw = String::from_utf8_lossy(&self.buf);
        // 先把 Runner 切開的同一行接回來 (各個輸出串流分開)，再處理 `\r` 與控制碼
        let mut joined: Vec<(u64, String)> = Vec::new();
        let mut last: std::collections::HashMap<&str, usize> = Default::default();
        for (i, l) in raw.split('\n').enumerate().skip(usize::from(self.clipped)) {
            let (l, stream, continued) = timestamp(l);
            match last.get(stream).filter(|_| continued) {
                Some(&at) => joined[at].1.push_str(l),
                // 接續的是被切斷而丟掉的那一行
                None if continued && self.clipped => {}
                None => {
                    last.insert(stream, joined.len());
                    joined.push((self.dropped_lines + i as u64 + 1, l.to_string()));
                }
            }
        }
        let lines: Vec<(u64, String)> = joined
            .into_iter()
            .filter_map(|(n, l)| {
                // `\r` 之後覆寫同一行：同終端機只留最後寫的；GitLab 的 section 標記不顯示
                l.split('\r')
                    .map(plain)
                    .rfind(|s| !s.trim().is_empty())
                    .filter(|s| !s.starts_with("section_start:") && !s.starts_with("section_end:"))
                    .map(|s| (n, s))
            })
            .collect();
        let text = lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join("\n");
        let (text, marks) = redact::text(&text);
        let mut lines: Vec<Line> = lines
            .iter()
            .zip(text.split('\n'))
            .map(|((n, _), t)| Line {
                number: *n,
                text: t.to_string(),
                kinds: Vec::new(),
            })
            .collect();
        for m in marks {
            if let Some(l) = lines.get_mut(m.row) {
                l.kinds.push(m.kind);
            }
        }
        Log {
            lines,
            clipped: self.clipped,
        }
    }
}

/// 遮蔽後的一行
#[derive(Debug)]
pub struct Line {
    /// 在原始 log 的第幾行 (從 1 起算)
    pub number: u64,
    pub text: String,
    /// 這一行遮蔽的類別
    pub kinds: Vec<&'static str>,
}

#[derive(Debug)]
pub struct Log {
    lines: Vec<Line>,
    /// 前面有沒讀的內容
    clipped: bool,
}

/// 最後幾行：文字、每處遮蔽的 (行號, 類別)、前面是否還有內容或有行被截斷
#[derive(Debug)]
pub struct Shown {
    pub text: String,
    pub marks: Vec<(u64, &'static str)>,
    pub truncated: bool,
}

impl Log {
    /// 最後 `max_lines` 行、合計約 `max_bytes` (JSON 長度) 以內，每行 `max_line` 位元組
    pub fn last(&self, max_lines: usize, max_bytes: usize, max_line: usize) -> Shown {
        let (mut size, mut cut) = (0, false);
        let mut out: Vec<&str> = Vec::new();
        let mut marks = Vec::new();
        for l in self.lines.iter().rev().take(max_lines) {
            let (t, c) = crate::control::clip_bytes(&l.text, max_line);
            let n = crate::control::json_len(t) + 2;
            if size + n > max_bytes && !out.is_empty() {
                break;
            }
            cut |= c;
            size += n;
            out.push(t);
            marks.extend(l.kinds.iter().rev().map(|k| (l.number, *k)));
        }
        out.reverse();
        marks.reverse();
        Shown {
            truncated: cut || self.clipped || out.len() < self.lines.len(),
            text: out.join("\n"),
            marks,
        }
    }
}

/// GitLab Runner 的行首 `2026-01-02T03:04:05.123456Z 01O ` (`+` 表示接續這個串流的上一行)：(其餘, 串流, 是否接續)
fn timestamp(l: &str) -> (&str, &str, bool) {
    let b = l.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if b.len() < 31
        || !digits(0..4)
        || b[4] != b'-'
        || b[10] != b'T'
        || &b[26..28] != b"Z "
        || !b[28..30].iter().all(u8::is_ascii_hexdigit)
        || !matches!(b[30], b'O' | b'E')
    {
        return (l, "", false);
    }
    match b.get(31) {
        Some(b'+') => (&l[32..], &l[28..31], true),
        Some(b' ') => (&l[32..], &l[28..31], false),
        None => ("", &l[28..31], false),
        Some(_) => (l, "", false),
    }
}

/// 去掉 ANSI 跳脫序列 (顏色、清除、OSC) 與其他控制字元：否則憑證可被它們切開而認不出來
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                // 參數與中間字元之後的結尾字元；不合格式時停在那裡，不吃掉後面的文字
                while it.next_if(|c| matches!(c, '\u{20}'..='\u{3f}')).is_some() {}
                it.next_if(|c| matches!(c, '\u{40}'..='\u{7e}'));
            }
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\u{7}' || c == '\u{1b}' && it.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            // `ESC ( B` (tput sgr0)：中間字元之後還有一個結尾字元
            Some('\u{20}'..='\u{2f}') => {
                while it.next_if(|c| matches!(c, '\u{20}'..='\u{2f}')).is_some() {}
                it.next_if(|c| matches!(c, '\u{30}'..='\u{7e}'));
            }
            _ => {}
        }
    }
    clean(&out, usize::MAX, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(chunks: &[&[u8]]) -> Log {
        let mut t = Tail::default();
        for c in chunks {
            t.push(c);
        }
        t.finish()
    }

    #[test]
    fn terminal_noise_is_removed() {
        let raw = "section_start:1700000000:build\r\u{1b}[0K\u{1b}[36;1mBuilding\u{1b}[0;m\n10%\r50%\r100%\n\nsection_end:1700000001:build\r\u{1b}[0K\n\u{1b}]0;title\u{7}done\r\n";
        let s = log(&[raw.as_bytes()]).last(10, 1000, 100);
        assert_eq!((s.text.as_str(), s.truncated), ("Building\n100%\ndone", false));
    }

    #[test]
    fn runner_timestamps_are_removed_and_continued_lines_joined() {
        let raw = "2026-01-02T03:04:05.123456Z 01O key glpat-abcdefghij\n2026-01-02T03:04:05.123457Z 01O+klmnopqrst end\n2026-01-02T03:04:05.123458Z 01E failed\n2026-01-02T03:04:05.123458Z 01E";
        let s = log(&[raw.as_bytes()]).last(10, 1000, 100);
        assert_eq!(s.text, "key [redacted: glpat-] end\nfailed");
        assert_eq!(s.marks, [(1, "glpat-")]);
    }

    /// 接續的片段接到它的那一行，不是上一個看得到的行；`\r` 跨片段仍是覆寫；兩個串流交錯時各接各的
    #[test]
    fn continued_lines_follow_their_own_stream() {
        let t = "2026-01-02T03:04:05.123456Z 01";
        let raw = format!(
            "{t}O compile ok\n{t}O section_end:1:a\r\u{1b}[0K\n{t}O+section_start:1:b\r\u{1b}[0K\n{t}O+Uploading\n{t}O 10%\r\n{t}O+50%\r\n{t}E warn-\n{t}O+100%\n{t}E+ing"
        );
        assert_eq!(
            log(&[raw.as_bytes()]).last(10, 1000, 100).text,
            "compile ok\nUploading\n100%\nwarn-ing"
        );
    }

    /// 繞過：以顏色、零寬字元或分批讀取切開的 token 仍遮蔽
    #[test]
    fn split_tokens_are_still_redacted() {
        let token = "glpat-abcdefghijklmnopqrst";
        for raw in [
            "glpat-abcde\u{1b}[31mfghijklmnopqrst",
            "glpat-abcde\u{1b}(Bfghijklmnopqrst",
            "glpat-abcde\u{200b}fghijklmnopqrst",
            "glpat-abcde\u{1b}]0;x\u{1b}\\fghijklmnopqrst",
            token,
        ] {
            for at in 0..raw.len() {
                let s = log(&[&raw.as_bytes()[..at], &raw.as_bytes()[at..]]).last(10, 1000, 100);
                assert_eq!(s.text, "[redacted: glpat-]", "{raw:?} {at}");
            }
        }
    }

    #[test]
    fn long_logs_keep_the_end_with_real_line_numbers() {
        let raw: String = (1..=100_000).map(|i| format!("line {i}\n")).collect();
        let chunks: Vec<&[u8]> = raw.as_bytes().chunks(7919).collect();
        let l = log(&chunks);
        let s = l.last(3, 1000, 100);
        assert_eq!(
            (s.text.as_str(), s.truncated),
            ("line 99998\nline 99999\nline 100000", true)
        );
        assert_eq!(l.lines.last().unwrap().number, 100_000);
        assert!(l.lines.iter().all(|x| x.text == format!("line {}", x.number)));
        // 位元組上限：至少一行；太長的行截斷
        assert_eq!(l.last(10, 1, 100).text, "line 100000");
        assert_eq!(l.last(1, 1000, 4).text, "line");
    }

    /// 視窗的開頭切在 token 中間：那一行不顯示
    #[test]
    fn a_token_cut_by_the_window_is_not_shown() {
        let mut raw = b"x glpat-abcdefghijklmnopqrst\n".to_vec();
        let tail = "y".repeat(99) + "\n";
        while raw.len() + tail.len() <= WINDOW {
            raw.extend_from_slice(tail.as_bytes());
        }
        raw.extend(std::iter::repeat_n(b'z', WINDOW + 12 - raw.len()));
        let s = log(&[&raw]);
        assert!(s.clipped && !s.lines.iter().any(|l| l.text.contains("klmnop")));
        assert_eq!(s.lines[0].number, 2);
        // 下一行是它的接續時也不顯示
        let t = "2026-01-02T03:04:05.123456Z 01O";
        let mut raw = format!("{t} key glpat-abcdefghij\n{t}+klmnopqrst end\n{t} ok\n").into_bytes();
        raw.extend(std::iter::repeat_n(b'z', WINDOW + 40 - raw.len()));
        let s = log(&[&raw]);
        assert!(s.clipped && s.lines[0].text == "ok", "{:?}", s.lines[0].number);
    }
}
