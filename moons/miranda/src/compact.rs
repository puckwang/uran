//! tool 結果給 agent 的精簡文字 (省 token)：JSON 改成 `key: value` 與表格行。
//!
//! - 拿掉 `null`、空字串、空陣列、空物件 (`false` 保留：沒有它時 agent 無法分辨)
//! - 例外：結果本身是「沒有」([`RESULTS`] 的空清單、`pipeline: null`) 時寫成 `none`，不與讀不到混淆
//! - 物件：每個欄位一行 `key: value` (依 key 排序，結果穩定)；巢狀物件以 `key.sub` 展開
//! - 每筆都是只有純量的物件陣列：表頭一行 (`key|key|…`)，之後一筆一行；欄位值的 `|`、`\` 與換行跳脫
//! - 其他 (多行文字、混合的陣列)：值本身 (多行文字縮排兩格接在 `key:` 下一行)，或一行 JSON
//!
//! 只給 Claude Code：remote helper 與測試以 `X-Uran-Format: json` 取得原本的 JSON。

use serde_json::{Map, Value};

/// 結果文字：是 JSON 物件或陣列時改成精簡格式，其他照舊
pub fn render_text(text: &str) -> Option<String> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    if !(v.is_object() || v.is_array()) {
        return None;
    }
    mark_none(&mut v, true);
    let v = prune(v)?;
    let mut out = String::new();
    match &v {
        Value::Object(m) => object(&mut out, "", m),
        Value::Array(a) => array(&mut out, "", a),
        other => out.push_str(&other.to_string()),
    }
    Some(out.trim_end().to_string())
}

/// 清單 tool 的結果欄位
const RESULTS: [&str; 3] = ["items", "results", "threads"];

/// 最上層與下一層 (`untrusted` 的包裝之內) 的空結果 → `none`
fn mark_none(v: &mut Value, wrapped: bool) {
    let Value::Object(m) = v else { return };
    for (k, v) in m {
        let empty = v.as_array().is_some_and(Vec::is_empty);
        if empty && RESULTS.contains(&k.as_str()) || v.is_null() && k == "pipeline" {
            *v = "none".into();
        } else if wrapped {
            mark_none(v, false);
        }
    }
}

/// 拿掉空的值；整個都空時為 None
fn prune(v: Value) -> Option<Value> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::Array(a) => {
            let a: Vec<Value> = a.into_iter().filter_map(prune).collect();
            (!a.is_empty()).then_some(Value::Array(a))
        }
        Value::Object(m) => {
            let m: Map<String, Value> = m.into_iter().filter_map(|(k, v)| prune(v).map(|v| (k, v))).collect();
            (!m.is_empty()).then_some(Value::Object(m))
        }
        other => Some(other),
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(_) | Value::Number(_) => Some(v.to_string()),
        _ => None,
    }
}

fn object(out: &mut String, prefix: &str, m: &Map<String, Value>) {
    for (k, v) in m {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::Object(m) => object(out, &key, m),
            Value::Array(a) => array(out, &key, a),
            v => {
                let s = scalar(v).unwrap_or_default();
                if s.contains('\n') {
                    out.push_str(&format!("{key}:\n"));
                    for l in s.lines() {
                        out.push_str("  ");
                        out.push_str(l);
                        out.push('\n');
                    }
                } else {
                    out.push_str(&format!("{key}: {s}\n"));
                }
            }
        }
    }
}

fn array(out: &mut String, key: &str, a: &[Value]) {
    let label = |out: &mut String| {
        if !key.is_empty() {
            out.push_str(&format!("{key}:\n"));
        }
    };
    // 純量的陣列：一行，以逗號分隔 (值內沒有逗號與換行時)
    if let Some(items) = a.iter().map(scalar).collect::<Option<Vec<_>>>()
        && items.iter().all(|s| !s.contains([',', '\n']))
    {
        if key.is_empty() {
            out.push_str(&items.join(", "));
            out.push('\n');
        } else {
            out.push_str(&format!("{key}: {}\n", items.join(", ")));
        }
        return;
    }
    // 只有純量欄位、單行值的物件：表格
    let rows: Option<Vec<&Map<String, Value>>> = a
        .iter()
        .map(|v| {
            v.as_object()
                .filter(|m| m.values().all(|v| scalar(v).is_some_and(|s| !s.contains('\n'))))
        })
        .collect();
    if let Some(rows) = rows {
        let mut cols: Vec<&String> = Vec::new();
        for m in &rows {
            for k in m.keys() {
                if !cols.contains(&k) {
                    cols.push(k);
                }
            }
        }
        label(out);
        out.push_str(&cols.iter().map(|c| c.as_str()).collect::<Vec<_>>().join("|"));
        out.push('\n');
        for m in rows {
            let cells: Vec<String> = cols
                .iter()
                .map(|c| m.get(*c).and_then(scalar).map(|s| cell(&s)).unwrap_or_default())
                .collect();
            out.push_str(&cells.join("|"));
            out.push('\n');
        }
        return;
    }
    // 其他：每個元素一段 (`- ` 開頭)，物件展開成 key: value
    label(out);
    for v in a {
        match v {
            Value::Object(m) => {
                let mut inner = String::new();
                object(&mut inner, "", m);
                let mut first = true;
                for l in inner.lines() {
                    out.push_str(if first { "- " } else { "  " });
                    out.push_str(l);
                    out.push('\n');
                    first = false;
                }
            }
            v => {
                out.push_str("- ");
                out.push_str(&scalar(v).unwrap_or_else(|| v.to_string()).replace('\n', "\n  "));
                out.push('\n');
            }
        }
    }
}

fn cell(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::render_text;

    #[test]
    fn lists_become_tables_and_empty_values_are_dropped() {
        let t = r#"{"tasks":[{"id":12,"status":"open","title":"Fix a|b","claimed_by":null},{"id":13,"status":"done","title":"x\\y","claimed_by":"main"}],"next_offset":null,"note":""}"#;
        assert_eq!(
            render_text(t).unwrap(),
            "tasks:\nid|status|title|claimed_by\n12|open|Fix a\\|b|\n13|done|x\\\\y|main"
        );
    }

    #[test]
    fn objects_multiline_text_and_mixed_arrays() {
        let t = r#"{"id":3,"untrusted":false,"mr":{"iid":4,"labels":["a","b"]},"body":"line 1\nline 2","notes":[{"author":"bot","body":"x\ny"}]}"#;
        assert_eq!(
            render_text(t).unwrap(),
            "body:\n  line 1\n  line 2\nid: 3\nmr.iid: 4\nmr.labels: a, b\nnotes:\n- author: bot\n  body:\n    x\n    y\nuntrusted: false"
        );
    }

    /// 結果本身是「沒有」時要看得出來，巢狀的空值照樣拿掉
    #[test]
    fn empty_results_are_reported_as_none() {
        for (t, want) in [
            (
                r#"{"untrusted":true,"note":"n","reports":{"pipeline":null}}"#,
                "note: n\nreports.pipeline: none\nuntrusted: true",
            ),
            (
                r#"{"untrusted":true,"list":{"items":[],"page":1,"next_page":null}}"#,
                "list.items: none\nlist.page: 1\nuntrusted: true",
            ),
            (r#"{"items":[]}"#, "items: none"),
            (
                r#"{"mr":{"labels":[],"x":{"pipeline":null},"iid":4},"next":null}"#,
                "mr.iid: 4",
            ),
        ] {
            assert_eq!(render_text(t).unwrap(), want);
        }
    }

    #[test]
    fn non_json_and_scalars_are_left_alone() {
        assert_eq!(render_text("plain text"), None);
        assert_eq!(render_text("42"), None);
        assert_eq!(render_text("\"s\""), None);
        assert_eq!(render_text("{}").as_deref(), None);
        assert_eq!(render_text("[]").as_deref(), None);
        assert_eq!(render_text("[1,2]").as_deref(), Some("1, 2"));
    }
}
