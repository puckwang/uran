//! 內嵌 managed-settings 改寫的規則：`[permissions.rules]` 的鍵是規則本身，改成新的寫法，模式不變。
//!
//! 不放寬權限 (同一個模式)，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026122201,
    name: "rule_names",
    run,
    fail_closed: super::no_fail_closed,
};

const TOOLS: [&str; 15] = [
    "nc", "ncat", "netcat", "socat", "telnet", "ssh", "scp", "sftp", "rsync", "ftp", "tftp", "dig", "nslookup", "host",
    "nmap",
];

/// 舊的規則 → 取代它的規則；沒有改寫的回傳空的
fn renamed(rule: &str) -> Vec<String> {
    if rule == "Bash(*PARSE*)" {
        return ["PARSECHECKOUT", "PARSE-CHECKOUT", "CORE.SPARSE"]
            .map(|w| format!("Bash(*{w}*)"))
            .into();
    }
    TOOLS
        .iter()
        .filter(|t| rule == format!("Bash(*/{t} *)"))
        .map(|t| format!("Bash(*/bin/{t} *)"))
        .collect()
}

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    let Some(rules) = table
        .get_mut("permissions")
        .and_then(toml::Value::as_table_mut)
        .and_then(|p| p.get_mut("rules"))
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(Outcome::Applied);
    };
    let old: Vec<String> = rules.keys().filter(|k| !renamed(k).is_empty()).cloned().collect();
    for k in old {
        let Some(mode) = rules.remove(&k) else { continue };
        for new in renamed(&k) {
            rules.entry(new).or_insert_with(|| mode.clone());
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 改寫後的鍵都是內嵌的規則 (不認得的鍵會讓設定無法載入)，模式與其他規則不變
    #[test]
    fn renamed_rules_keep_their_mode() {
        let mut t: Table = "[permissions]\nforward = \"notify\"\n\n[permissions.rules]\n\"Bash(*PARSE*)\" = \"ask\"\n\
                            \"Bash(*/ssh *)\" = \"notify\"\n\"Bash(ssh *)\" = \"silent\"\n"
            .parse()
            .unwrap();
        run(&mut t, &crate::migrations::Env::new(false)).unwrap();
        let cfg = crate::config::Config::parse(&t.to_string()).unwrap();
        crate::permits::check(&cfg).unwrap();
        let got: Vec<(&str, &str)> = cfg
            .permissions
            .rules
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("Bash(*/bin/ssh *)", "notify"),
                ("Bash(*CORE.SPARSE*)", "ask"),
                ("Bash(*PARSE-CHECKOUT*)", "ask"),
                ("Bash(*PARSECHECKOUT*)", "ask"),
                ("Bash(ssh *)", "silent"),
            ]
        );
        let known = crate::permits::embedded_rules().unwrap();
        for tool in TOOLS {
            let (old, new) = (format!("Bash(*/{tool} *)"), format!("Bash(*/bin/{tool} *)"));
            assert_eq!(renamed(&old), [new.as_str()]);
            assert!(known.iter().any(|(r, _)| *r == new), "{new}");
            assert!(!known.iter().any(|(r, _)| *r == old), "{old}");
        }
        // 沒有規則、不是 table：不改
        for odd in ["permissions = 1\n", "[permissions]\nrules = 1\n", "[gitlab]\n"] {
            let mut o: Table = odd.parse().unwrap();
            let before = o.clone();
            run(&mut o, &crate::migrations::Env::new(false)).unwrap();
            assert_eq!(o, before, "{odd}");
        }
    }
}
