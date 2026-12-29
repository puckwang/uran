//! 給 agent 的機密檔案 (`env_secret_files.*`、`uran env secret-file`)：名稱、內容與遮蔽的選擇，與 WebUI 的參數。
//! 內容只從瀏覽器往 core 走，沒有讀出它的 op。

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::agents::Name;
use crate::env_secrets::check_about;

/// 每個 Environment 最多幾個檔案
pub const MAX_FILES: usize = 16;
/// 一個檔案的大小 (bytes)
pub const MAX_BYTES: usize = 64 * 1024;
/// 每個 Environment 要比對的值：個數與合計 (bytes)。遮蔽每次執行指令都要準備一次，太多會變慢
pub const MAX_VALUES: usize = 200;
pub const MAX_VALUE_BYTES: usize = 16 * 1024;
/// 所有 Environment 合計：oberon 一次最多收 6000 個指紋，每個值整串的寫法有 5 個，其餘留給別的秘密
pub const MAX_ALL_VALUES: usize = 800;
/// 檔案裡的 key 的長度 (字元)，與一次能選的個數
pub const MAX_KEY: usize = 128;
pub const MAX_KEYS: usize = 200;

/// 檔名：不含路徑；不以 `.` 開頭 (`.mask.json` 是 uran 的)
pub fn check_name(name: &str) -> Result<(), &'static str> {
    let ok = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err("file names start with a letter or digit and use only A-Z, a-z, 0-9, '.', '_' and '-' (at most 64)")
    }
}

/// 檔案裡的 key (`DB_PASSWORD`、`ConnectionStrings.Default`)
pub fn check_key(key: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.chars().count() > MAX_KEY || key.chars().any(crate::text::is_hidden) {
        return Err("keys are 1 to 128 visible characters");
    }
    Ok(())
}

/// `environments.<名稱>.secret_files.<檔名>`：內容不在這裡
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct SecretFile {
    /// 給 agent 看的說明 (用途、要放到哪裡)
    pub about: String,
    /// 預設不遮蔽，改為遮蔽的 key
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mask: Vec<String>,
    /// 預設遮蔽，改為不遮蔽的 key
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plain: Vec<String>,
    /// 暫停中：agent 看不到這個檔案
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

impl SecretFile {
    pub fn check(&self) -> Result<(), &'static str> {
        check_about(&self.about)?;
        check_keys(&self.mask)?;
        check_keys(&self.plain)?;
        if self.mask.iter().any(|k| self.plain.contains(k)) {
            return Err("a key is either masked or not");
        }
        Ok(())
    }
}

fn check_keys(keys: &[String]) -> Result<(), &'static str> {
    if keys.len() > MAX_KEYS {
        return Err("at most 200 keys");
    }
    keys.iter().try_for_each(|k| check_key(k))
}

/// 檔案內容 (base64)。Debug 與錯誤訊息都不含內容
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FileData(String);

impl FileData {
    pub fn parse(s: String) -> Result<Self, &'static str> {
        if s.is_empty() || s.len() > MAX_BYTES.div_ceil(3) * 4 {
            return Err("the file must have 1 byte to 64 KiB");
        }
        let body = s.trim_end_matches('=');
        let ok = s.len().is_multiple_of(4)
            && s.len() - body.len() <= 2
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'));
        if !ok {
            return Err("the data must be base64");
        }
        Ok(Self(s))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for FileData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileData(..)")
    }
}

impl<'de> Deserialize<'de> for FileData {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // serde 的型別錯誤會附上輸入的內容：換成固定的訊息
        let s = String::deserialize(d).map_err(|_| de::Error::custom("invalid data"))?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

fn name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    check_name(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn optional_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = Option::<String>::deserialize(d)?;
    s.iter().try_for_each(|n| check_name(n)).map_err(de::Error::custom)?;
    Ok(s)
}

fn about<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    check_about(&s).map_err(de::Error::custom)?;
    Ok(s)
}

fn keys<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let l = Vec::<String>::deserialize(d)?;
    check_keys(&l).map_err(de::Error::custom)?;
    Ok(l)
}

/// `env_secret_files.set`：新增、換內容，或改說明與遮蔽的選擇 (放寬)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecretFileSet {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
    #[serde(deserialize_with = "about")]
    pub about: String,
    /// `null`：內容不變
    pub data: Option<FileData>,
    /// 改為遮蔽、改為不遮蔽的 key (同 [`SecretFile`])；檔案裡沒有的略過
    #[serde(deserialize_with = "keys")]
    pub mask: Vec<String>,
    #[serde(deserialize_with = "keys")]
    pub plain: Vec<String>,
    /// 新增：已有同名的就拒絕，不覆寫
    pub create: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecretFileUnset {
    pub environment: Name,
    #[serde(deserialize_with = "name")]
    pub name: String,
}

/// `env_secret_files.inspect`：檔案裡有哪些 key、會遮蔽哪些 (不儲存)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecretFileInspect {
    pub environment: Name,
    /// 既有的檔案：依它存著的選擇判斷 `masked`；`null` 為新增
    #[serde(deserialize_with = "optional_name")]
    pub name: Option<String>,
    /// `null`：看既有的檔案目前的內容
    pub data: Option<FileData>,
}

/// 檔案裡的一個 key；不含值
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileKey {
    pub key: String,
    /// 沒有另外選擇時遮不遮蔽
    pub default: bool,
    /// 現在遮不遮蔽
    pub masked: bool,
    /// 看起來是秘密，但太短而不能遮蔽
    pub short: bool,
}

/// `env_secret_files.inspect` 的結果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileKeys {
    pub keys: Vec<FileKey>,
    /// 一定遮蔽的：私鑰的每一行、沒有 key 的 token
    pub always: u32,
    /// 不是文字：只在 push 與交接時比對
    pub binary: bool,
    /// SSH 私鑰：用 SSH 登入的功能時，agent 拿不到私鑰
    pub ssh_key: bool,
    /// 有 GitLab、GitHub 的 token
    pub connector: bool,
}

/// `env_secret_files.pause`：暫停或恢復。1..=[`MAX_FILES`] 個、不重複，有一個不能改就整批不改
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecretFilesPause {
    pub environment: Name,
    #[serde(deserialize_with = "names")]
    pub names: Vec<String>,
    pub paused: bool,
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    crate::wire::batch(Vec::deserialize(d)?, MAX_FILES, |s| check_name(s).is_ok())
}

/// `environments.list` 中的一個檔案；不含內容
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretFileView {
    pub name: String,
    pub about: String,
    pub bytes: u32,
    /// 讀得到；`false` 時這個 Environment 的回合不會開始 (暫停中的不影響)
    pub ready: bool,
    /// 暫停中：agent 看不到這個檔案
    #[serde(default)]
    pub paused: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn names_have_no_path() {
        for ok in ["app.env", "a", "appsettings.Production.json", "id_ed25519", "A-1.p12"] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        let long = "a".repeat(65);
        for bad in [
            "",
            ".",
            "..",
            ".env",
            ".mask.json",
            "a/b",
            "../a",
            "a\\b",
            "a b",
            "a\n",
            "a\0",
            "-a",
            "_a",
            "ａ",
            "a:b",
            "a$b",
            "a%2fb",
            &long,
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_content_is_never_in_debug_or_errors() {
        let ok = json!({"environment": "web", "name": "app.env", "about": "", "data": "c2VjcmV0", "mask": [], "plain": [], "create": true});
        let set: SecretFileSet = serde_json::from_value(ok.clone()).unwrap();
        assert!(!format!("{set:?}").contains("c2VjcmV0"));
        for (k, v) in [
            ("data", json!("c2VjcmV0!")),
            ("data", json!("c2VjcmV")),
            ("data", json!("c2VjcmV0\n")),
            ("data", json!("====")),
            ("data", json!("")),
            ("data", json!(["c2VjcmV0"])),
            ("data", json!("A".repeat(87_384 + 4))),
            ("name", json!(".mask.json")),
            ("mask", json!(["a\u{202e}b"])),
            ("mask", json!([""])),
            ("plain", json!(vec!["k"; 201])),
            ("about", json!("a\nb")),
            ("extra", json!(1)),
        ] {
            let mut a = ok.clone();
            a[k] = v;
            let e = serde_json::from_value::<SecretFileSet>(a).unwrap_err().to_string();
            assert!(!e.contains("c2VjcmV"), "{k}: {e}");
        }
        let look = |name: Value, data: Value| {
            serde_json::from_value::<SecretFileInspect>(json!({"environment": "dev", "name": name, "data": data}))
        };
        assert!(look(Value::Null, json!("A".repeat(87_384))).is_ok());
        assert!(look(json!("app.env"), Value::Null).is_ok());
        assert!(look(json!("../github"), Value::Null).is_err());
        // 省略名稱不當成新增
        for part in [
            json!({"environment": "dev", "data": "QQ=="}),
            json!({"name": "app.env", "data": "QQ=="}),
        ] {
            let r = serde_json::from_value::<SecretFileInspect>(part.clone());
            assert!(r.is_err(), "{part}");
        }
    }
}
