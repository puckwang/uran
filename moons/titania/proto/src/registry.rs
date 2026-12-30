//! 私有套件 registry (`docs/web/validation.md`「私有 registry」)：參數的型別與長度。
//! 名稱以外的完整規則 (網址的正規化、禁止的位址、CA 的內容) 由 core 以 `uran package upstream` 的規則再檢查。

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::settings::SecretValue;

/// 每個生態系最多的上游數 (同 core 的 `MAX_UPSTREAMS`，含 `public`)
pub const MAX_UPSTREAMS: usize = 8;
const MAX_URL: usize = 256;
const MAX_CA: usize = 64 * 1024;

/// 支援私有 registry 的生態系 (PyPI 不支援)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpstreamEcosystem {
    Npm,
    Nuget,
}

impl UpstreamEcosystem {
    pub const ALL: [UpstreamEcosystem; 2] = [UpstreamEcosystem::Npm, UpstreamEcosystem::Nuget];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpstreamAuth {
    None,
    Basic,
    Bearer,
    Apikey,
}

/// 上游把套件 redirect 到公有 registry 時的處理：拒絕，或視為沒有這個套件而改查下一個上游 (放寬)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PublicRedirect {
    #[default]
    Deny,
    Next,
}

impl PublicRedirect {
    pub fn is_deny(&self) -> bool {
        *self == PublicRedirect::Deny
    }
}

/// 上游名稱 (秘密與掛載檔案的檔名)：小寫英數字開頭，只含小寫英數字與 `-`，最長 32 字元。
/// `public` 只能出現在順序中 (新增時由 core 拒絕)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UpstreamName(String);

impl UpstreamName {
    pub fn parse(s: &str) -> Result<Self, &'static str> {
        let ok = (1..=32).contains(&s.len())
            && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if ok {
            Ok(Self(s.to_string()))
        } else {
            Err("invalid upstream name")
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for UpstreamName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        UpstreamName::parse(&String::deserialize(d)?).map_err(de::Error::custom)
    }
}

fn url<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.len() > MAX_URL || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(de::Error::custom("invalid url"));
    }
    Ok(s)
}

/// CA：PEM 憑證 (可多張)，不含私鑰，64 KiB 以內 (同 core 的 `check_ca`)
fn ca<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    let ok = s.len() <= MAX_CA
        && s.contains("-----BEGIN CERTIFICATE-----")
        && s.contains("-----END CERTIFICATE-----")
        && !s.contains("PRIVATE KEY")
        && s.bytes()
            .all(|b| b.is_ascii_graphic() || b == b' ' || b == b'\n' || b == b'\r');
    if ok {
        Ok(Some(s))
    } else {
        Err(de::Error::custom("invalid ca"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamAdd {
    pub ecosystem: UpstreamEcosystem,
    pub name: UpstreamName,
    #[serde(deserialize_with = "url")]
    pub url: String,
    pub auth: UpstreamAuth,
    /// `auth` 不是 `none` 時必填，`none` 時不可有 (core 檢查)；存成秘密 `registry-<名稱>`，不回傳
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<SecretValue>,
    #[serde(default, deserialize_with = "ca", skip_serializing_if = "Option::is_none")]
    pub ca: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_http: bool,
    #[serde(default, skip_serializing_if = "PublicRedirect::is_deny")]
    pub public_redirect: PublicRedirect,
}

/// `upstreams.redirect`：改一個私有上游的 `public_redirect`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamRedirect {
    pub ecosystem: UpstreamEcosystem,
    pub name: UpstreamName,
    pub public_redirect: PublicRedirect,
}

/// `upstreams.credential`：換一個私有上游的憑證 (名稱在各生態系間不重複)；不回傳
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamCredential {
    pub name: UpstreamName,
    /// 填憑證時看到的網址：與那一台目前的不同時拒絕，不把憑證交給另一個網址
    #[serde(deserialize_with = "url")]
    pub url: String,
    pub credential: SecretValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamRemove {
    pub ecosystem: UpstreamEcosystem,
    /// 私有上游的名稱或 `public`
    pub name: UpstreamName,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamOrder {
    pub ecosystem: UpstreamEcosystem,
    /// 該生態系所有名稱 (含 `public`)，不重複
    #[serde(deserialize_with = "names")]
    pub names: Vec<UpstreamName>,
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<UpstreamName>, D::Error> {
    let v = Vec::<UpstreamName>::deserialize(d)?;
    let dup = v.iter().enumerate().any(|(i, n)| v[..i].contains(n));
    if v.is_empty() || v.len() > MAX_UPSTREAMS || dup {
        return Err(de::Error::custom("list each upstream once"));
    }
    Ok(v)
}

// ---- 結果 ----

/// 一個上游 (不含憑證與 CA 的內容)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamView {
    pub ecosystem: UpstreamEcosystem,
    /// 1 起算的順序
    pub position: u32,
    pub name: String,
    pub url: String,
    pub auth: UpstreamAuth,
    /// 憑證的秘密名稱 (`auth` 不是 `none` 時)
    #[serde(default)]
    pub secret: Option<String>,
    /// 憑證的秘密已存在
    pub credential_set: bool,
    pub ca: bool,
    pub allow_http: bool,
    #[serde(default)]
    pub public_redirect: PublicRedirect,
    /// 沒有設定時的預設 (只有公有 registry)
    pub default: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const CA: &str = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";

    fn add(json: &str) -> Result<UpstreamAdd, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn add_checks_types_and_lengths() {
        let a = add(
            r#"{"ecosystem":"npm","name":"corp","url":"https://npm.corp.example/","auth":"bearer","credential":"tok"}"#,
        )
        .unwrap();
        assert_eq!(a.name.as_str(), "corp");
        assert_eq!(a.credential.unwrap().expose(), "tok");
        assert!(!a.allow_http);
        assert_eq!(a.public_redirect, PublicRedirect::Deny, "the default refuses");
        let ca = serde_json::to_string(CA).unwrap();
        let ok = format!(r#"{{"ecosystem":"nuget","name":"n1","url":"https://x/index.json","auth":"none","ca":{ca}}}"#);
        assert_eq!(add(&ok).unwrap().ca.as_deref(), Some(CA));
        for bad in [
            // 生態系：pypi、大小寫
            r#"{"ecosystem":"pypi","name":"a","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"NPM","name":"a","url":"https://x/","auth":"none"}"#,
            // 名稱：大寫、底線、`-` 開頭、空、超過 32、路徑穿越
            r#"{"ecosystem":"npm","name":"Corp","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"a_b","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"-a","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","url":"https://x/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"../a","url":"https://x/","auth":"none"}"#,
            // 網址：空白、控制字元、非 ASCII
            r#"{"ecosystem":"npm","name":"a","url":"https://x/ y","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/\n","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://é/","auth":"none"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"","auth":"none"}"#,
            // auth：未知值
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"digest"}"#,
            // 憑證：空、含空白
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"basic","credential":""}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"basic","credential":"u p"}"#,
            // CA：不是 PEM、含私鑰
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","ca":"hello"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","ca":"-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----"}"#,
            // 型別混淆、未知欄位
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","allow_http":"true"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","token":"x"}"#,
            // public_redirect：未知值、大小寫、型別
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","public_redirect":"follow"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","public_redirect":"Next"}"#,
            r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"none","public_redirect":true}"#,
        ] {
            assert!(add(bad).is_err(), "{bad}");
        }
        let long = format!(
            r#"{{"ecosystem":"npm","name":"a","url":"https://x/{}","auth":"none"}}"#,
            "a".repeat(MAX_URL)
        );
        assert!(add(&long).is_err());
    }

    #[test]
    fn credentials_are_not_printed() {
        let a =
            add(r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"basic","credential":"u:pw-123"}"#).unwrap();
        assert!(!format!("{a:?}").contains("pw-123"));
        let e = add(r#"{"ecosystem":"npm","name":"a","url":"https://x/","auth":"basic","credential":"u: pw-123"}"#)
            .unwrap_err()
            .to_string();
        assert!(!e.contains("pw-123"), "{e}");
    }

    #[test]
    fn order_lists_each_name_once() {
        let o: UpstreamOrder = serde_json::from_str(r#"{"ecosystem":"npm","names":["corp","public"]}"#).unwrap();
        assert_eq!(o.names.len(), 2);
        for bad in [
            r#"{"ecosystem":"npm","names":[]}"#,
            r#"{"ecosystem":"npm","names":["a","a"]}"#,
            r#"{"ecosystem":"npm","names":["a","b","c","d","e","f","g","h","i"]}"#,
            r#"{"ecosystem":"npm","names":"a"}"#,
        ] {
            assert!(serde_json::from_str::<UpstreamOrder>(bad).is_err(), "{bad}");
        }
        let r: UpstreamRedirect =
            serde_json::from_str(r#"{"ecosystem":"npm","name":"corp","public_redirect":"next"}"#).unwrap();
        assert_eq!(r.public_redirect, PublicRedirect::Next);
        for bad in [
            r#"{"ecosystem":"npm","name":"corp"}"#,
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"NEXT"}"#,
            r#"{"ecosystem":"npm","name":"Corp","public_redirect":"next"}"#,
            r#"{"ecosystem":"npm","name":"corp","public_redirect":"next","public_redirect":"deny"}"#,
        ] {
            assert!(serde_json::from_str::<UpstreamRedirect>(bad).is_err(), "{bad}");
        }
        let r: UpstreamRemove = serde_json::from_str(r#"{"ecosystem":"nuget","name":"public"}"#).unwrap();
        assert_eq!(r.name.as_str(), "public");
    }
}
