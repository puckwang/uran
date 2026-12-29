//! 找出文字中已設定的秘密：WebUI 與存檔的遮蔽 ([`Finder`] 的 [`SHOWN`])、留言等的秘密比對與 push 的指紋 ([`BLOCKED`])。
//!
//! 整串的值、hex 與 base64 一律比對。像亂數的 token 另外比對片段；連線字串、一般密碼的片段是常見的字，會誤中，只比對整串。
//! `runtime/config/hooks/mask-secrets.py` (tool 的結果) 以相同的規則判斷哪些是 token (`tests/fixtures/secret_tokens.json`)。

use std::collections::HashMap;

use crate::secrets::MIN_SECRET_LEN;

/// 查表的長度 (bytes)
const SEED: usize = 8;
/// 顯示與存檔：token 連續這麼多個字元就遮蔽
pub const SHOWN: usize = 8;
/// 擋下留言與 push：token 連續這麼多個字元才算 (誤判會擋住工作，門檻較高)
pub const BLOCKED: usize = 20;
/// 不比對片段，只比對整串：對方能反覆送文字來問時，片段會讓它逐字猜出整個 token
pub const WHOLE: usize = usize::MAX / 8;
/// push 的指紋：片段的長度與間隔。任何連續 [`BLOCKED`] 個字元都含有其中一段
const PRINT: usize = 16;
const PRINT_STEP: usize = BLOCKED - PRINT + 1;

/// 公開的前綴：文件與別的 token 也有，不算片段 (長的在前)
const PUBLIC: [&str; 16] = [
    "github_pat_",
    "sk-ant-",
    "sk-proj-",
    "glpat-",
    "sntrys_",
    "sntryu_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "npm_",
    "AKIA",
    "sk-",
];

/// 去掉公開的前綴；JWT 的 header 與內容也是公開的，只留簽章
fn private_part(value: &str) -> &str {
    if value.starts_with("eyJ")
        && let Some((_, signature)) = value.rsplit_once('.')
        && value.matches('.').count() == 2
    {
        return signature;
    }
    let Some(rest) = PUBLIC.iter().find_map(|p| value.strip_prefix(p)) else {
        return value;
    };
    // `sk-ant-api03-`
    match rest.split_once('-') {
        Some((kind, key)) if value.starts_with("sk-ant-") && kind.len() <= 8 => key,
        _ => rest,
    }
}

/// 相鄰的英數字在大寫、小寫、數字之間換了幾次，與有沒有數字
fn switches(text: &[u8]) -> (usize, bool) {
    let kind = |b: u8| (b.is_ascii_digit(), b.is_ascii_uppercase());
    let kinds: Vec<_> = text
        .iter()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|b| kind(*b))
        .collect();
    (
        kinds.windows(2).filter(|w| w[0] != w[1]).count(),
        kinds.iter().any(|k| k.0),
    )
}

/// 像亂數產生的 token：沒有空白，字母與數字交錯。連線字串不算
pub fn is_token(value: &str) -> bool {
    let text = private_part(value).as_bytes();
    let len = text.iter().filter(|b| b.is_ascii_alphanumeric()).count();
    let (n, digit) = switches(text);
    !value.contains(|c: char| c.is_whitespace() || c == ';')
        && !value.contains("://")
        && len >= 16
        && digit
        && n * 5 >= len
}

/// 片段像亂數，不是一般的單字或數字
fn is_random(text: &[u8]) -> bool {
    let (n, digit) = switches(text);
    n >= if digit { 1 } else { 3 }
}

pub fn hex(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}

/// base64 的寫法與它前後有沒有混到鄰近文字的字元 (不在內)。值在一段文字的中間時 (例如 `user:token`)，依前面的長度有 3 種
fn base64_forms(value: &str) -> [(String, bool, bool); 3] {
    [(0, 0), (1, 2), (2, 3)].map(|(shift, skip)| {
        let raw = [&b"\0\0"[..shift], value.as_bytes()].concat();
        let text = crate::sanitize::base64(&raw);
        (
            text[skip..raw.len() * 8 / 6].to_string(),
            shift > 0,
            !raw.len().is_multiple_of(3),
        )
    })
}

/// push 比對的寫法：整串 (原文、hex、base64) 與片段
pub fn prints(value: &str) -> (Vec<String>, Vec<String>) {
    let mut whole = vec![value.to_string(), hex(value)];
    whole.extend(base64_forms(value).map(|(t, ..)| t));
    let text = private_part(value).as_bytes();
    let parts = if is_token(value) {
        text.windows(PRINT)
            .step_by(PRINT_STEP)
            .filter_map(|w| String::from_utf8(w.to_vec()).ok())
            .collect()
    } else {
        Vec::new()
    };
    (whole, parts)
}

struct Form {
    text: Vec<u8>,
    /// 至少要連續幾個 bytes
    least: usize,
    /// base64 的前後另有一個混到鄰近文字的字元
    edges: (bool, bool),
}

/// 找出秘密的位置。`part` 是 token 的片段至少要幾個字元 ([`SHOWN`]、[`BLOCKED`]、[`WHOLE`])
pub struct Finder {
    part: usize,
    forms: Vec<Form>,
    seeds: HashMap<[u8; SEED], Vec<(usize, usize)>>,
}

impl Finder {
    pub fn new<S: AsRef<str>>(secrets: &[S], part: usize) -> Self {
        let mut f = Self {
            part,
            forms: Vec::new(),
            seeds: HashMap::new(),
        };
        for s in secrets {
            f.add(s.as_ref());
        }
        f
    }

    /// 短於 [`MIN_SECRET_LEN`] 的不比對
    pub fn add(&mut self, value: &str) {
        if value.len() < MIN_SECRET_LEN {
            return;
        }
        let token = is_token(value);
        let least = |part: usize, text: &str| if token { part } else { text.len() };
        self.form(value.to_string(), value.len(), (false, false));
        if token {
            self.form(private_part(value).to_string(), self.part, (false, false));
        }
        for text in [hex(value), hex(value).to_ascii_uppercase()] {
            let n = least(self.part * 2, &text);
            self.form(text, n, (false, false));
        }
        for (text, head, tail) in base64_forms(value) {
            let url = text.replace('+', "-").replace('/', "_");
            for text in if url == text { vec![text] } else { vec![text, url] } {
                let n = least((self.part * 4).div_ceil(3), &text);
                self.form(text, n, (head, tail));
            }
        }
    }

    fn form(&mut self, text: String, least: usize, edges: (bool, bool)) {
        let text = text.into_bytes();
        // 整串的比對照樣成立時不用片段：很短的 token
        let least = least.min(text.len());
        if least < SEED {
            return;
        }
        // 夠長的片段一定含有每隔這麼多個字元取的一段
        for at in (0..=text.len() - SEED).step_by(least - SEED + 1) {
            let seed: [u8; SEED] = text[at..at + SEED].try_into().expect("SEED bytes");
            if least > SEED || least == text.len() || is_random(&seed) {
                self.seeds.entry(seed).or_default().push((self.forms.len(), at));
            }
        }
        self.forms.push(Form { text, least, edges });
    }

    /// 秘密的位置 (byte，在字元的邊界)，依序、不重疊
    pub fn spans(&self, text: &str) -> Vec<(usize, usize)> {
        let t = text.as_bytes();
        let mut found: Vec<(usize, usize)> = Vec::new();
        if self.seeds.is_empty() {
            return found;
        }
        // 每種寫法已涵蓋到哪裡：重複的內容不重算
        let mut done: HashMap<usize, usize> = HashMap::new();
        for (i, w) in t.windows(SEED).enumerate() {
            let Some(at) = self.seeds.get(w) else { continue };
            for &(id, at) in at {
                if done.get(&id).is_some_and(|end| *end >= i + SEED) {
                    continue;
                }
                let form = &self.forms[id];
                let before = t[..i]
                    .iter()
                    .rev()
                    .zip(form.text[..at].iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                let after = t[i..].iter().zip(&form.text[at..]).take_while(|(a, b)| a == b).count();
                let (mut start, mut end) = (i - before, i + after);
                if end - start < form.least {
                    continue;
                }
                done.insert(id, end);
                let base64 = |b: u8| b.is_ascii_alphanumeric() || b"+/-_".contains(&b);
                if form.edges.0 && before == at && start > 0 && base64(t[start - 1]) {
                    start -= 1;
                }
                if form.edges.1 && at + after == form.text.len() {
                    let mixed = t[end..].iter().take(2).take_while(|b| base64(**b)).count();
                    let pad = t[end + mixed..].iter().take(2).take_while(|b| **b == b'=').count();
                    end += if pad > 0 { mixed + pad } else { mixed.min(1) };
                }
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                found.push((start, end));
            }
        }
        found.sort_unstable();
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (start, end) in found {
            match out.last_mut() {
                Some(last) if start < last.1 => last.1 = last.1.max(end),
                _ => out.push((start, end)),
            }
        }
        out
    }

    pub fn replace(&self, text: &str, mark: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (start, end) in self.spans(text) {
            out.push_str(&text[at..start]);
            out.push_str(mark);
            at = end;
        }
        out + &text[at..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "glpat-DOCj2ISaJiHkTj0rLGlkoMXGjtEkDnNfribxUdl7";
    const KEY: &str = "DOCj2ISaJiHkTj0rLGlkoMXGjtEkDnNfribxUdl7";

    fn shown(secret: &str, text: &str) -> String {
        Finder::new(&[secret], SHOWN).replace(text, "[secret]")
    }

    fn blocked(secret: &str, text: &str) -> bool {
        !Finder::new(&[secret], BLOCKED).spans(text).is_empty()
    }

    #[test]
    fn tokens_are_told_from_words() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/secret_tokens.json")).unwrap();
        for (key, want) in [("tokens", true), ("others", false)] {
            let list = v[key].as_array().unwrap();
            assert!(list.len() >= 5);
            for s in list {
                assert_eq!(is_token(s.as_str().unwrap()), want, "{s}");
            }
        }
    }

    #[test]
    fn parts_and_encodings_are_masked() {
        let b64 = |s: &str| crate::sanitize::base64(s.as_bytes());
        assert_eq!(shown(TOKEN, &format!("a {TOKEN} b")), "a [secret] b");
        assert_eq!(shown(TOKEN, &format!("a {} b", &KEY[..10])), "a [secret] b");
        assert_eq!(shown(TOKEN, &KEY[20..29]), "[secret]");
        assert_eq!(shown(TOKEN, &KEY[..7]), KEY[..7], "too short to tell");
        assert_eq!(shown(TOKEN, &hex(TOKEN).to_uppercase()), "[secret]");
        // 頭尾混到鄰近文字的字元也換掉：不留下 `Q=` 這種殘餘。長度除以 3 的 3 種餘數
        for cut in 0..3 {
            let s = &KEY[cut..];
            assert_eq!(shown(s, &b64(s)), "[secret]", "{cut}");
            // 只含換行、不含值的字元 (`Cg==`、`K`) 可以留下
            let out = shown(s, &b64(&format!("{s}\n")));
            assert_eq!(out, ["[secret]", "[secret]Cg==", "[secret]K"][cut], "{cut}");
            for user in ["u:", "me:", "you:"] {
                let out = shown(s, &format!("Basic {}", b64(&format!("{user}{s}"))));
                assert!(
                    out.starts_with("Basic ") && out.ends_with("[secret]") && out.len() <= 19,
                    "{out}"
                );
            }
        }
        // 兩個秘密、重複出現、多 byte 的字元旁邊
        let f = Finder::new(&[TOKEN, "topsecretvalue"], SHOWN);
        assert_eq!(
            f.replace(&format!("秘{KEY}密topsecretvalue值{KEY}{KEY}"), "*"),
            "秘*密*值**"
        );
    }

    #[test]
    fn ordinary_words_are_not_masked() {
        // 公開的前綴、連線字串與一般密碼的片段是常見的字
        for (secret, text) in [
            (TOKEN, "tokens start with glpat- and gitlab"),
            (
                "postgres://app:Tr0ub4dor-example@db.internal:5432/production",
                "postgres://app:x@db.internal:5432/production",
            ),
            ("admin12345678", "a12345678 admin1234567"),
            ("correct-horse-battery-staple", "correct-horse-battery"),
        ] {
            assert_eq!(shown(secret, text), text);
            assert_eq!(shown(secret, &format!("({secret})")), "([secret])");
            assert!(blocked(secret, secret) && !blocked(secret, text));
        }
    }

    #[test]
    fn blocking_needs_a_longer_part() {
        for i in 0..=KEY.len() - BLOCKED {
            assert!(blocked(TOKEN, &KEY[i..i + BLOCKED]), "{i}");
        }
        assert!(!blocked(TOKEN, &KEY[3..3 + BLOCKED - 1]));
        assert!(blocked(
            TOKEN,
            &crate::sanitize::base64(format!("oauth2:{TOKEN}").as_bytes())
        ));
    }

    #[test]
    fn prints_cover_every_long_part() {
        let (whole, parts) = prints(TOKEN);
        assert_eq!(whole.len(), 5);
        // (40 - 16) / 5 + 1
        assert_eq!(parts.len(), 5);
        for i in 0..=KEY.len() - BLOCKED {
            let part = &KEY[i..i + BLOCKED];
            assert!(parts.iter().any(|p| part.contains(p.as_str())), "{i}");
        }
        for user in ["u:", "me:", "you:"] {
            let text = crate::sanitize::base64(format!("{user}{TOKEN}").as_bytes());
            assert!(whole[2..].iter().any(|w| text.contains(w.as_str())), "{user}");
        }
        assert!(prints("topsecretvalue").1.is_empty());
    }
}
