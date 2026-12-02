//! JSON 輸入的共同檢查：在交給 serde 之前，先拒絕過深的巢狀、BOM 與非 UTF-8。
//! 欄位、型別與重複的 key 由各型別的 `#[serde(deny_unknown_fields)]` 與 serde 的 derive 拒絕。

use serde::de::DeserializeOwned;

use crate::text::Invalid;

/// 巢狀深度上限 (所有訊息都比這淺)
pub const MAX_DEPTH: usize = 8;

/// 計算 JSON 的巢狀深度 (字串內的括號不算)；超過上限時提早回傳。
pub fn depth_exceeds(bytes: &[u8], max: usize) -> bool {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for &b in bytes {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

/// 嚴格解析：UTF-8、無 BOM、深度不超過 [`MAX_DEPTH`]，再交給型別本身的規則。
pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Invalid> {
    // 請求一律是物件：serde 的 struct 也接受陣列 (依序填入)，這裡先排除
    if bytes.first() != Some(&b'{') {
        return Err(Invalid {
            field: "body",
            reason: "must be a JSON object",
        });
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(Invalid {
            field: "body",
            reason: "byte order mark is not allowed",
        });
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err(Invalid {
            field: "body",
            reason: "must be UTF-8",
        });
    }
    if depth_exceeds(bytes, MAX_DEPTH) {
        return Err(Invalid {
            field: "body",
            reason: "nested too deeply",
        });
    }
    serde_json::from_slice(bytes).map_err(|_| Invalid {
        field: "body",
        reason: "fields or types do not match",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize, Debug)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct T {
        a: u32,
        b: bool,
    }

    #[test]
    fn strict_parsing() {
        assert!(parse::<T>(br#"{"a":1,"b":true}"#).is_ok());
        for bad in [
            &br#"{"a":1,"b":true,"c":0}"#[..],
            br#"{"a":1}"#,
            br#"{"a":"1","b":true}"#,
            br#"{"a":1,"b":"true"}"#,
            br#"{"a":1,"b":1}"#,
            br#"{"a":1.0,"b":true}"#,
            br#"{"a":-1,"b":true}"#,
            br#"{"a":1,"a":2,"b":true}"#,
            br#"{"a":4294967296,"b":true}"#,
            b"\xEF\xBB\xBF{\"a\":1,\"b\":true}",
            b"{\"a\":1,\"b\":true,\"x\":\"\xff\"}",
            br#"[{"a":1,"b":true}]"#,
            br#"[1,true]"#,
            b"",
        ] {
            assert!(parse::<T>(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn depth_is_limited_and_strings_do_not_count() {
        assert!(!depth_exceeds(br#"{"a":"[[[[[[[[[[[[[["}"#, 2));
        assert!(!depth_exceeds(br#"{"a":"\"[[[[[[[[["}"#, 2));
        assert!(depth_exceeds(b"[[[[[[[[[]]]]]]]]]", 8));
        assert!(!depth_exceeds(b"[[[[[[[[]]]]]]]]", 8));
    }
}
