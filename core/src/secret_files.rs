//! 給 agent 的機密檔案 ([`crate::commands::env_secret_files`])：從內容找出要遮蔽與比對的值。
//!
//! - JSON 逐項讀；`.env`、YAML、INI 等逐行讀 `key = value`、`key: value`。看起來是秘密的預設遮蔽，使用者可以改
//!   (全部遮會誤中 `production` 這類常見的字)
//! - PEM 私鑰的每一行、沒有 key 的 token 一定遮蔽；公開的憑證不比對
//! - 不是文字的檔案取其中一段，只在 push 與交接時比對

use serde_json::Value;
use uran_web_proto::env_secret_files::{FileKey, FileKeys, MAX_KEY, MAX_KEYS, SecretFile, check_key};
use uran_web_proto::env_secrets::bypasses_connector;

use crate::mask::is_token;
use crate::secrets::MIN_SECRET_LEN;

/// 給 agent 的目錄中，列出要遮蔽的值的檔案。`.` 開頭，不會與使用者的檔名相同
pub const MASK: &str = ".mask.json";

/// key 的名稱 (最後一段) 含這些字時預設遮蔽
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "token",
    "key",
    "credential",
    "auth",
];
/// 連線字串中密碼的欄位 (去掉空白、小寫)
const PASSWORD_FIELDS: &[&str] = &["password", "pwd", "accountkey", "sharedaccesskey", "secret"];
/// binary 取的那一段最多幾個字元
const SAMPLE: usize = 256;

/// 檔案中的一個值
struct Item {
    /// 沒有 key 的 (私鑰、token) 為 `None`：一定遮蔽
    key: Option<String>,
    text: String,
    default: bool,
}

/// 檔案的內容
pub struct Content {
    items: Vec<Item>,
    /// 不是文字：push 與交接要比對的寫法
    sample: Option<Vec<String>>,
    ssh_key: bool,
}

impl Content {
    pub fn read(body: &[u8]) -> Self {
        let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
        let text = match std::str::from_utf8(body) {
            Ok(t) if !t.contains('\0') => t,
            _ => {
                return Self {
                    items: Vec::new(),
                    sample: Some(sample(body)),
                    ssh_key: false,
                };
            }
        };
        let mut items = Vec::new();
        match serde_json::from_str::<Value>(text) {
            Ok(v) if v.is_object() || v.is_array() => json_items(&v, String::new(), &mut items),
            _ => private_keys(text, &mut items)
                .lines()
                .for_each(|l| line_items(l, &mut items)),
        }
        Self {
            items,
            sample: None,
            ssh_key: text.contains("-----BEGIN OPENSSH PRIVATE KEY-----"),
        }
    }

    fn masked(item: &Item, file: &SecretFile) -> bool {
        match &item.key {
            None => true,
            Some(k) => file.mask.contains(k) || (item.default && !file.plain.contains(k)),
        }
    }

    /// 要遮蔽的 (標示, 值)，不重複；太短的不在內
    pub fn values(&self, file: &SecretFile) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for i in self.items.iter().filter(|i| Self::masked(i, file)) {
            let label = i.key.as_deref().unwrap_or("key");
            for v in written(&i.text) {
                if v.len() >= MIN_SECRET_LEN && !out.iter().any(|(_, o)| *o == v) {
                    out.push((label.to_string(), v));
                }
            }
        }
        out
    }

    /// 只在 push 與交接時比對的 (不是文字的檔案)
    pub fn sample(&self) -> &[String] {
        self.sample.as_deref().unwrap_or_default()
    }

    /// 給使用者看的 key；同名的合成一個
    pub fn keys(&self, file: &SecretFile) -> FileKeys {
        let mut keys: Vec<FileKey> = Vec::new();
        for i in &self.items {
            let Some(key) = &i.key else { continue };
            let short = i.text.lines().all(|l| l.trim().len() < MIN_SECRET_LEN);
            if short && !i.default {
                continue;
            }
            let (masked, warn) = (Self::masked(i, file) && !short, short && i.default);
            match keys.iter_mut().find(|k| k.key == *key) {
                Some(k) => {
                    k.default |= i.default && !short;
                    k.masked |= masked;
                    k.short |= warn;
                }
                None => keys.push(FileKey {
                    key: key.clone(),
                    default: i.default && !short,
                    masked,
                    short: warn,
                }),
            }
        }
        // 太多時先留下遮蔽的，再依檔案的順序
        if keys.len() > MAX_KEYS {
            keys.sort_by_key(|k| !(k.masked || k.default || k.short));
            keys.truncate(MAX_KEYS);
        }
        FileKeys {
            keys,
            always: self.items.iter().filter(|i| i.key.is_none()).count() as u32,
            binary: self.sample.is_some(),
            ssh_key: self.ssh_key,
            connector: self.items.iter().any(|i| {
                let name = i.key.as_deref().unwrap_or_default().to_ascii_uppercase();
                i.default && bypasses_connector(&name, Some(&i.text)) || bypasses_connector("", Some(&i.text))
            }),
        }
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.items.iter().any(|i| i.key.as_deref() == Some(key))
    }
}

/// 程式讀到的、印出的值可能的寫法：每一行、去掉跳脫的、其中的密碼，與 `Bearer <token>` 的 token
fn written(text: &str) -> Vec<String> {
    let mut forms = vec![text.to_string()];
    if text.contains('\\') {
        forms.push(unescape(text));
    }
    let mut out = Vec::new();
    for f in &forms {
        out.extend(f.lines().map(|l| l.trim().to_string()));
        out.extend(passwords_in(f));
        out.extend(f.split_whitespace().filter(|w| is_token(w)).map(str::to_string));
    }
    out
}

/// `\n`、`\t` 換成控制字元，其他的去掉反斜線 (`\$`、`\"`)
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') | None => {}
            Some(other) => out.push(other),
        }
    }
    out
}

/// 收集 PEM 私鑰的每一行，回傳去掉 PEM 段落的文字 (憑證與公鑰是公開的)。換行可以寫成 `\n`，也可以整段在同一行；
/// 沒有結尾的不當成 PEM，其中的行以一般的規則找
fn private_keys(text: &str, items: &mut Vec<Item>) -> String {
    let mut rest = String::new();
    let mut left = text;
    while let Some((before, block)) = left.split_once("-----BEGIN ") {
        rest.push_str(before);
        left = block;
        let Some((kind, block)) = block.split_once("-----") else {
            continue;
        };
        let Some((body, after)) = block.split_once("-----END ") else {
            continue;
        };
        // 名稱之後的 `-----`
        let Some((_, after)) = after.split_once("-----") else {
            continue;
        };
        left = after;
        if !kind.contains("PRIVATE KEY") {
            continue;
        }
        let body = body.replace("\\/", "/").replace("\\r", "").replace("\\n", "\n");
        for l in body
            .lines()
            .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\\'))
        {
            // `Proc-Type: 4,ENCRYPTED` 等檔頭不是私鑰的內容
            if l.len() >= MIN_SECRET_LEN && !l.contains(':') {
                items.push(Item {
                    key: None,
                    text: l.to_string(),
                    default: true,
                });
            }
        }
    }
    rest.push_str(left);
    rest
}

fn json_items(v: &Value, path: String, items: &mut Vec<Item>) {
    let join = |k: &str| {
        if path.is_empty() {
            k.to_string()
        } else {
            format!("{path}.{k}")
        }
    };
    let text = match v {
        Value::Object(m) => return m.iter().for_each(|(k, v)| json_items(v, join(k), items)),
        Value::Array(l) => {
            return l
                .iter()
                .enumerate()
                .for_each(|(i, v)| json_items(v, join(&i.to_string()), items));
        }
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return,
    };
    let rest = private_keys(&text, items);
    if !rest.trim().is_empty() {
        push(&path, &rest, items);
    }
}

/// 一行 `key = value`、`key: value` (有引號的值後面可以再接一組)；都不是時找其中的 token。註解掉的也算
fn line_items(line: &str, items: &mut Vec<Item>) {
    let mut left = line.trim().trim_start_matches(['#', ';']);
    loop {
        left = left.trim_start_matches(|c: char| c.is_whitespace() || ",{[".contains(c));
        let Some((key, value, after)) = key_value(left) else {
            break;
        };
        push(key, value, items);
        left = after;
    }
    for word in left.split(|c: char| c.is_whitespace() || "\"'`<>,;()[]{}".contains(c)) {
        if is_token(word) {
            items.push(Item {
                key: None,
                text: word.to_string(),
                default: true,
            });
        }
    }
}

/// (key, 值, 值之後的文字)
fn key_value(line: &str) -> Option<(&str, &str, &str)> {
    let at = line
        .char_indices()
        .find(|&(i, c)| c == '=' || (c == ':' && line[i + 1..].chars().next().is_none_or(char::is_whitespace)))?
        .0;
    let key = line[..at].trim();
    let key = key.strip_prefix("export ").unwrap_or(key);
    let key = key.strip_prefix("- ").unwrap_or(key).trim().trim_matches(['"', '\'']);
    // token 後面的 `=` (base64) 不是 key：不能把它當成名稱顯示
    if key.contains(|c: char| c.is_whitespace() || "\"'<>".contains(c)) || check_key(key).is_err() || is_token(key) {
        return None;
    }
    let value = line[at + 1..].trim();
    if let Some(q @ ('"' | '\'')) = value.chars().next() {
        let (value, after) = quoted(&value[1..], q);
        return Some((key, value, after));
    }
    let value = value.split(" #").next().unwrap_or(value);
    let value = value.trim_end().trim_end_matches(',').trim();
    // 只有 `=`：這是 base64 的結尾
    (!value.trim_matches('=').is_empty()).then_some((key, value, ""))
}

/// 引號內的文字與結尾的引號之後；`"` 中的 `\"` 不是結尾。沒有結尾時到行尾
fn quoted(text: &str, quote: char) -> (&str, &str) {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote == '"' {
            escaped = true;
        } else if c == quote {
            return (&text[..i], &text[i + 1..]);
        }
    }
    (text, "")
}

fn push(key: &str, text: &str, items: &mut Vec<Item>) {
    if text.is_empty() {
        return;
    }
    // 太長的 key 只留最後面
    let skip = key.chars().count().saturating_sub(MAX_KEY);
    let key: String = key.chars().skip(skip).collect();
    // 使用者選不了這種 key，也不能顯示：像秘密的一律遮蔽
    let shown = check_key(&key).is_ok() && !is_token(&key);
    let default = is_secret(&key, text);
    if shown || default {
        items.push(Item {
            key: shown.then_some(key),
            text: text.to_string(),
            default,
        });
    }
}

fn is_secret(key: &str, text: &str) -> bool {
    let name = key.rsplit(['.', ':']).next().unwrap_or(key).to_lowercase();
    if public_certificate(text) {
        return false;
    }
    SECRET_WORDS.iter().any(|w| name.contains(w)) || is_token(text) || !passwords_in(text).is_empty()
}

/// kubeconfig 的 `certificate-authority-data` 等：base64 的公開憑證
fn public_certificate(text: &str) -> bool {
    text.starts_with("LS0t")
        && crate::tls::base64_decode(text)
            .is_some_and(|d| d.starts_with(b"-----BEGIN CERTIFICATE") && !d.windows(11).any(|w| w == b"PRIVATE KEY"))
}

/// 網址與連線字串裡的密碼 (原文與去掉 percent-encoding 的)
fn passwords_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (i, mark) in text.match_indices("://") {
        let rest = &text[i + mark.len()..];
        let authority = rest.split(['/', '?', '#', ';']).next().unwrap_or_default();
        let user = authority.rsplit_once('@').map(|(user, _)| user);
        found.extend(user.and_then(|u| u.split_once(':')).map(|(_, p)| p));
    }
    let fields: Vec<&str> = if text.contains(';') {
        text.split(';').collect()
    } else {
        text.split([' ', '?', '&']).collect()
    };
    for (name, value) in fields.iter().filter_map(|f| f.split_once('=')) {
        // `DB=Server=…;Password=…` 的第一個 `=` 之前可能還有別的
        let name: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        if PASSWORD_FIELDS.contains(&name.to_lowercase().as_str()) {
            found.push(value.trim());
        }
    }
    let decoded = found.iter().filter_map(|p| percent_decode(p));
    let mut out: Vec<String> = found.iter().map(|p| p.to_string()).chain(decoded).collect();
    out.retain(|p| !p.is_empty());
    out
}

/// 沒有 `%XX` 或解開後不是文字時為 `None`
fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut left = text.as_bytes();
    let mut any = false;
    while let Some((&b, rest)) = left.split_first() {
        let pair = rest.get(..2).filter(|_| b == b'%');
        let value = pair
            .and_then(|p| std::str::from_utf8(p).ok())
            .and_then(|p| u8::from_str_radix(p, 16).ok());
        out.push(value.unwrap_or(b));
        left = if value.is_some() { &rest[2..] } else { rest };
        any |= value.is_some();
    }
    any.then(|| String::from_utf8(out).ok()).flatten()
}

/// binary 中最長的一行，以 push (`U+FFFD`) 與交接 (`?`) 掃描時的寫法。像 token 的不用：片段會誤中別的 binary。
/// 找不到時為空 (不比對)
fn sample(body: &[u8]) -> Vec<String> {
    let texts = |line: &[u8], bad: &str| -> String {
        let mut s = String::new();
        for c in line.utf8_chunks() {
            s.push_str(c.valid());
            if !c.invalid().is_empty() {
                s.push_str(bad);
            }
        }
        s
    };
    body.split(|b| *b == b'\n')
        .map(|line| {
            let forms = ["\u{FFFD}", "?"].map(|bad| texts(line, bad).chars().take(SAMPLE).collect::<String>());
            let known = forms[0].bytes().filter(u8::is_ascii_graphic).count();
            (known, forms)
        })
        // 看得出是同一個檔案：夠多可見的字元
        .filter(|(known, forms)| *known >= 16 && !forms.iter().any(|f| is_token(f)))
        .max_by_key(|(known, _)| *known)
        .map(|(_, forms)| forms.into_iter().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "DOCj2ISaJiHkTj0rLGlkoMXGjtEkDnNfribxUdl7";

    fn values(text: &str) -> Vec<(String, String)> {
        Content::read(text.as_bytes()).values(&SecretFile::default())
    }

    fn pairs(l: &[(&str, &str)]) -> Vec<(String, String)> {
        l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn env_files_mask_what_looks_secret() {
        let env = format!(
            "\u{feff}# settings\nNODE_ENV=production\nPORT=3000\nexport DB_PASSWORD=\"hunter2 hunter2\"  # note\nSHORT_KEY=abc\n\
             DATABASE_URL=postgres://app:p%40ssw0rd-1@db:5432/x\nBUILD={TOKEN}\n#OLD_SECRET=commented-out\n"
        );
        let c = Content::read(env.as_bytes());
        assert_eq!(
            c.values(&SecretFile::default()),
            pairs(&[
                ("DB_PASSWORD", "hunter2 hunter2"),
                ("DATABASE_URL", "postgres://app:p%40ssw0rd-1@db:5432/x"),
                ("DATABASE_URL", "p%40ssw0rd-1"),
                ("DATABASE_URL", "p@ssw0rd-1"),
                ("BUILD", TOKEN),
                ("OLD_SECRET", "commented-out"),
            ])
        );
        let keys = |f: &SecretFile| -> Vec<(String, bool, bool)> {
            c.keys(f).keys.into_iter().map(|k| (k.key, k.masked, k.short)).collect()
        };
        let row = |k: &str, m, s| (k.to_string(), m, s);
        assert_eq!(
            keys(&SecretFile::default()),
            [
                row("NODE_ENV", false, false),
                row("DB_PASSWORD", true, false),
                row("SHORT_KEY", false, true),
                row("DATABASE_URL", true, false),
                row("BUILD", true, false),
                row("OLD_SECRET", true, false),
            ]
        );
        let chosen = SecretFile {
            mask: vec!["NODE_ENV".into()],
            plain: vec!["BUILD".into()],
            ..Default::default()
        };
        let v = c.values(&chosen);
        assert!(v.contains(&("NODE_ENV".into(), "production".into())) && !v.iter().any(|(_, v)| v == TOKEN));
    }

    /// 檔案裡的寫法與程式讀到的值不同時，兩種都比對
    #[test]
    fn values_are_found_as_programs_see_them() {
        for (line, want) in [
            (r#"DB_PASSWORD="hunter2-prod" # the "main" db"#, "hunter2-prod"),
            (r#"DB_PASSWORD='hunter2-prod' # it's fine"#, "hunter2-prod"),
            (r#"DB_PASSWORD="pa\$\$\"word12""#, "pa$$\"word12"),
            (
                r#"{ "User": "x", "Password": "hunter2-prod", "Z": "y" }, // c"#,
                "hunter2-prod",
            ),
            (&format!("API_AUTH=Bearer {TOKEN}"), TOKEN),
            (
                "BUS=Endpoint=sb://n.example.net/;SharedAccessKeyName=Root;SharedAccessKey=abc-def-ghi=",
                "abc-def-ghi=",
            ),
            ("DB=Server=tcp://db:1433;Password=Passw0rd!", "Passw0rd!"),
            ("DSN=host=db user=app password=hunter2-prod", "hunter2-prod"),
            ("DB_PASSWORD=密碼1234", "密碼1234"),
        ] {
            let found = values(line);
            assert!(found.iter().any(|(_, v)| v == want), "{line}: {found:?}");
        }
        assert!(values(r#"MODE="production" # "x" password"#).is_empty());
    }

    /// 私鑰與憑證寫在同一行、沒有結尾時，後面的 key 照樣讀
    #[test]
    fn keys_after_a_pem_block_are_still_read() {
        for before in [
            "CERT=\"-----BEGIN CERTIFICATE-----MIICPUBLIC-----END CERTIFICATE-----\"",
            "-----BEGIN CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\\nMIIC",
        ] {
            let v = values(&format!("{before}\nDB_PASSWORD=Secret12\\new-Pass99\n"));
            assert_eq!(
                v[0],
                ("DB_PASSWORD".into(), "Secret12\\new-Pass99".into()),
                "{before}: {v:?}"
            );
        }
        let pem = format!("-----BEGIN PRIVATE KEY-----{TOKEN}-----END PRIVATE KEY-----");
        assert_eq!(
            values(&format!("K=\"{pem}\"\nDB_PASSWORD=hunter2-prod")),
            pairs(&[("key", TOKEN), ("DB_PASSWORD", "hunter2-prod")])
        );
        assert_eq!(
            values(&format!(r#"{{"k": "{pem}", "password": "hunter2-prod"}}"#)),
            pairs(&[("key", TOKEN), ("password", "hunter2-prod")])
        );
        // 截斷的私鑰
        assert_eq!(
            values(&format!("-----BEGIN PRIVATE KEY-----\n{TOKEN}\n")),
            pairs(&[("key", TOKEN)])
        );
    }

    #[test]
    fn json_and_yaml_are_read_by_key() {
        let json = r#"{"Logging": {"Level": "Information"}, "ConnectionStrings": {"Default": "Server=db;User Id=sa;Password=Pass w0rd!;"},
            "Items": [{"ApiKey": "abcd-efgh-1"}], "Pin": 1234567890}"#;
        assert_eq!(
            values(json),
            pairs(&[
                ("ConnectionStrings.Default", "Server=db;User Id=sa;Password=Pass w0rd!;"),
                ("ConnectionStrings.Default", "Pass w0rd!"),
                ("Items.0.ApiKey", "abcd-efgh-1"),
            ])
        );
        // 有註解的 JSON 逐行讀
        assert_eq!(
            values("{\n  // local\n  \"ApiKey\": \"abcd-efgh-1\",\n}"),
            pairs(&[("ApiKey", "abcd-efgh-1")])
        );
        let public = crate::sanitize::base64(format!("-----BEGIN CERTIFICATE-----\n{TOKEN}\n").as_bytes());
        let private = crate::sanitize::base64(format!("-----BEGIN PRIVATE KEY-----\n{TOKEN}\n").as_bytes());
        let kube = format!(
            "users:\n- name: admin-user\n  user:\n    certificate-authority-data: {public}\n    client-key-data: {private}\n    - token: 'abc-def-123'\n"
        );
        assert_eq!(
            values(&kube),
            pairs(&[("client-key-data", &private), ("token", "abc-def-123")])
        );
    }

    /// 每一行都比對：只印出、只貼上其中一行也找得到。公開的憑證不比對
    #[test]
    fn private_keys_are_compared_line_by_line() {
        let line = |n: usize| format!("{TOKEN}{n:024}");
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\nPUBLICPUBLICPUBLIC123\n-----END CERTIFICATE-----\n\
             -----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n\n{}\n{}\nab==\n-----END RSA PRIVATE KEY-----\n",
            line(1),
            line(2)
        );
        let want = pairs(&[("key", &line(1)), ("key", &line(2))]);
        assert_eq!(values(&pem), want);
        assert_eq!(values(&pem.replace('\n', "\r\n")), want);
        // service account 的 JSON 與 `.env` 的一行
        let one = pem.replace('\n', "\\n");
        assert_eq!(
            values(&format!(
                "{{\"private_key\": \"{one}\", \"type\": \"service_account\"}}"
            )),
            want
        );
        assert_eq!(values(&format!("PRIVATE=\"{one}\"\nA=b")), want);
        let ssh = Content::read(b"-----BEGIN OPENSSH PRIVATE KEY-----\n");
        assert!(ssh.keys(&SecretFile::default()).ssh_key);
    }

    /// token 不會變成顯示的 key
    #[test]
    fn tokens_are_never_shown_as_keys() {
        for text in [
            format!("{TOKEN}=="),
            format!("{TOKEN}=x"),
            format!("{TOKEN}: value"),
            format!("Bearer {TOKEN}"),
            format!("{{\"{TOKEN}\": \"value-value\"}}"),
            format!("<add key=\"x\" value=\"{TOKEN}\" />"),
        ] {
            let k = Content::read(text.as_bytes()).keys(&SecretFile::default());
            assert!(!format!("{k:?}").contains(TOKEN), "{text}");
        }
        assert_eq!(values(&format!("Bearer {TOKEN}")), pairs(&[("key", TOKEN)]));
        let npmrc = "//npm.example.com/:_authToken=npm-token-1\n";
        assert_eq!(
            values(npmrc),
            pairs(&[("//npm.example.com/:_authToken", "npm-token-1")])
        );
        assert!(
            Content::read(b"GITLAB_TOKEN=glpat-abcdefgh")
                .keys(&SecretFile::default())
                .connector
        );
    }

    #[test]
    fn a_binary_file_leaves_a_sample() {
        let mut body: Vec<u8> = (0..3000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        body[0] = 0;
        let c = Content::read(&body);
        assert!(c.values(&SecretFile::default()).is_empty() && c.keys(&SecretFile::default()).binary);
        assert_eq!(c.sample().len(), 2);
        assert!(String::from_utf8_lossy(&body).contains(&c.sample()[0]));
        assert!(
            c.sample().iter().all(|s| crate::mask::prints(s).1.is_empty()),
            "no parts"
        );
        // 內容太少時不比對，不誤中別的檔案
        assert!(Content::read(&[0; 5000]).sample().is_empty());
    }
}
