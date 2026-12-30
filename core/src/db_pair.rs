//! 兩台主機的 PostgreSQL：一台主庫、一台備庫 (`docs/hosts.md`「資料庫」)。兩邊各記一份自己的角色。

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::home::{self, Home};
use crate::lock::Lock;

/// `state/db-pair.toml`
const FILE: &str = "db-pair.toml";
const LOCK: &str = "state/db-pair.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 可以寫；另一台從這裡複製
    Primary,
    /// 從主庫複製；這台的 Agent 連到主庫
    Standby,
}

/// 備庫升為主庫的那一刻：之後兩台各自有沒有寫過，都和它比
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fork {
    /// 下一個交易的編號
    pub xid: u64,
    pub at_ms: i64,
}

/// 這台正在換成另一台的內容
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Copying {
    pub since_ms: i64,
    /// 已改成只接受這台自己的連線，之後沒有新的寫入
    pub closed: bool,
    /// 換掉之前的備份 (`uran db restore`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dumped: Option<i64>,
    /// 完成後要重建 agent 容器
    pub password_changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// 執行指令的這台
    Here,
    There,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Side::Here => Side::There,
            Side::There => Side::Here,
        }
    }
}

/// 使用者要的結果，由 daemon 做完後清除
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    /// 以這一台的內容為準，另一台重新複製 (`uran db standby`、`keep`)
    Keep(Side),
    /// 等備庫收完才交換，兩邊都不遺失 (`uran db switch`)
    Switch(Side),
    /// 斷線時把這台升為主庫 (`uran db promote`)
    Promote,
    /// 不再複製，兩台各用各的 (`uran db standby --stop`)
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    /// 另一台 ([`crate::hosts::peer_of`] 的代號)
    pub peer: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub want: Option<Want>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// 斷線時由備庫升上來的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Fork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copying: Option<Copying>,
    /// 上次換成另一台的內容之前的備份
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dumped: Option<i64>,
}

impl Pair {
    pub fn new(peer: &str, role: Role) -> Self {
        Self {
            peer: peer.into(),
            role,
            want: None,
            problem: None,
            fork: None,
            copying: None,
            dumped: None,
        }
    }
}

/// 沒有配對或讀不到 (壞掉的檔案) 時為 `None`：不讓另一台連
pub fn load(home: &Home) -> Option<Pair> {
    home::read_state(home, FILE)
}

/// 讀出、修改再寫回；CLI 與 daemon 都會改。`f` 把它設成 `None` 時刪除
pub fn update<T>(home: &Home, f: impl FnOnce(&mut Option<Pair>) -> Result<T>) -> Result<T> {
    let _lock = Lock::wait_at(&home.path(LOCK), "another uran is changing the database pair", 30)?;
    let mut pair: Option<Pair> = home::read_state_for_update(home, FILE)?;
    let before = pair.clone();
    let out = f(&mut pair)?;
    if pair != before {
        match &pair {
            Some(p) => home::write_state(home, FILE, p)?,
            None => home::remove_state(home, FILE)?,
        }
    }
    Ok(out)
}

/// 讓 `peer` 連到這台的資料庫
pub fn serves(home: &Home, peer: &str) -> bool {
    load(home).is_some_and(|p| p.role == Role::Primary && p.peer == peer)
}

/// 一台的 PostgreSQL 現在的狀況
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub role: Option<Role>,
    pub copying: bool,
    pub problem: Option<String>,
    pub fork: Option<Fork>,
    /// 換成另一台的內容之前的備份
    pub dumped: Option<i64>,
    /// 容器的 CPU 架構與 PostgreSQL 的大版本：不同時不能複製
    pub arch: String,
    pub major: u32,
    /// PostgreSQL 有回應；以下只在這時有意義
    pub up: bool,
    /// 唯讀，正在從主庫複製
    pub recovery: bool,
    pub size: u64,
    pub next_xid: u64,
    pub last_write_ms: Option<i64>,
    /// 主庫：備庫連著，與落後的位元組數
    pub streaming: bool,
    pub lag: Option<u64>,
    /// 主庫：保留給備庫的紀錄已經超過上限而清掉，備庫補不上了
    pub lost: bool,
    /// 備庫：收到哪裡
    pub received: Option<u64>,
}

/// 兩邊都是主庫 (斷線時升級過) 時，誰寫過
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 只有一邊寫過，或都沒有：以它為準
    Keep(Side),
    /// 都寫過：使用者選
    Ask,
}

/// 只比升級之後的交易。斷線前主庫寫了而備庫還沒收到的，也算主庫寫過
pub fn verdict(here: &Node, there: &Node) -> Verdict {
    let (fork, promoted, other, side) = match (&here.fork, &there.fork) {
        (Some(f), None) => (f, here, there, Side::Here),
        (None, Some(f)) => (f, there, here, Side::There),
        _ => return Verdict::Ask,
    };
    match (promoted.next_xid > fork.xid, other.next_xid > fork.xid) {
        (true, true) => Verdict::Ask,
        (true, false) => Verdict::Keep(side),
        (false, _) => Verdict::Keep(side.other()),
    }
}

/// `b` 能不能當 `a` 的備庫；不能時說明原因
pub fn compatible(a: (&str, &Node), b: (&str, &Node)) -> std::result::Result<(), String> {
    if a.1.arch != b.1.arch {
        return Err(format!(
            "{} is {} and {} is {}; both computers need the same CPU architecture",
            a.0, a.1.arch, b.0, b.1.arch
        ));
    }
    if a.1.major != b.1.major {
        return Err(format!(
            "{} has PostgreSQL {} and {} has {}; update uran on both first",
            a.0, a.1.major, b.0, b.1.major
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_standby_reaches_the_primary() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        assert!(!serves(&home, "host:vm1"), "no pair");
        for (role, ok) in [(Role::Primary, true), (Role::Standby, false)] {
            let p = Pair::new("host:vm1", role);
            home::write_state(&home, FILE, &p).unwrap();
            assert_eq!(serves(&home, "host:vm1"), ok);
            for other in ["host:vm2", "key:vm1", "HOST:vm1", "host:vm1 ", ""] {
                assert!(!serves(&home, other), "{other}");
            }
        }
    }

    #[test]
    fn a_damaged_file_serves_nobody_and_is_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        for text in [
            "peer = \"host:vm1\"\nrole = \"primary\"\nextra = 1\n",
            "peer = \"host:vm1\"\nrole = \"PRIMARY\"\n",
            "peer = \"host:vm1\"\n",
        ] {
            std::fs::write(home.path("state/db-pair.toml"), text).unwrap();
            assert!(!serves(&home, "host:vm1"), "{text}");
            assert!(
                update(&home, |p| {
                    *p = None;
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(home.path("state/db-pair.toml")).unwrap(), text);
        }
    }

    #[test]
    fn only_writes_after_the_promotion_count() {
        let node = |xid, fork: Option<u64>| Node {
            next_xid: xid,
            fork: fork.map(|xid| Fork { xid, at_ms: 1 }),
            ..Node::default()
        };
        use Side::{Here, There};
        for (here, there, want) in [
            // vm 升級過 (100)：只有它寫
            (node(100, None), node(120, Some(100)), Verdict::Keep(There)),
            // 只有這台寫，或都沒寫：升級的那台重新跟上
            (node(101, None), node(100, Some(100)), Verdict::Keep(Here)),
            (node(100, None), node(100, Some(100)), Verdict::Keep(Here)),
            (node(90, None), node(100, Some(100)), Verdict::Keep(Here)),
            (node(101, None), node(101, Some(100)), Verdict::Ask),
            // 反過來：這台升級過
            (node(120, Some(100)), node(100, None), Verdict::Keep(Here)),
            (node(100, Some(100)), node(130, None), Verdict::Keep(There)),
            // 分不出來就問
            (node(5, None), node(5, None), Verdict::Ask),
            (node(5, Some(5)), node(5, Some(5)), Verdict::Ask),
        ] {
            assert_eq!(verdict(&here, &there), want, "{here:?} {there:?}");
        }
    }

    #[test]
    fn a_copy_needs_the_same_cpu_and_version() {
        let node = |arch: &str, major| Node {
            arch: arch.into(),
            major,
            ..Node::default()
        };
        let a = node("aarch64", 17);
        assert!(compatible(("mac", &a), ("vm", &node("aarch64", 17))).is_ok());
        let e = compatible(("mac", &a), ("vm", &node("x86_64", 17))).unwrap_err();
        assert!(e.contains("mac is aarch64 and vm is x86_64"), "{e}");
        assert!(compatible(("mac", &a), ("vm", &node("aarch64", 16))).is_err());
    }
}
