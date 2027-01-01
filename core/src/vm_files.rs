//! 檔案放在虛擬機的 Agent (`docs/architecture.md`「檔案放在虛擬機」)：實際的位置與掛載。
//!
//! `agents.<名稱>.files` 是使用者要的位置；實際的位置記在 `state/vm-files.toml`，掛載、檢查與主機端的讀取都以它為準。
//! 兩者不同時，下一次 `uran start` 搬移 (`commands/vm_files.rs`)。狀態檔讀不到時一律失敗：當成「都在 workspace」
//! 會讓 agent 在空的資料夾裡工作。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::agents::{self, Files};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::home::{self, Home};

const STATE_FILE: &str = "vm-files.toml";
/// Agent 的 volume：`uran-files-<Agent>-<8 位 hex>`，每次搬移都用新的
const VOLUME_PREFIX: &str = "uran-files-";
/// 套件快取的 volume 與掛載點
pub const CACHE_VOLUME: &str = "uran-agent-cache";
pub const CACHE: &str = "/cache";

/// 一個放在 volume 的 Agent
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub volume: String,
    /// 已刪除的 Agent：使用者要把檔案搬回來 (`uran agent <名稱> --files mac`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub back: bool,
}

/// 檔案在 volume 的 Agent
pub type Placement = BTreeMap<String, Placed>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    #[serde(default)]
    pub agents: Placement,
    /// 上一次沒搬成的原因
    #[serde(default)]
    pub problems: BTreeMap<String, String>,
}

/// volume 的名稱屬於這個 Agent (會寫進 compose 檔，也用來核對掛載的來源)
fn valid_volume(agent: &str, volume: &str) -> bool {
    volume
        .strip_prefix(VOLUME_PREFIX)
        .and_then(|r| r.strip_prefix(agent))
        .and_then(|r| r.strip_prefix('-'))
        .is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

pub fn new_volume(agent: &str) -> Result<String> {
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(format!("{VOLUME_PREFIX}{agent}-{:08x}", u32::from_be_bytes(b)))
}

pub fn load(home: &Home) -> Result<State> {
    let s: State = home::read_state_for_update(home, STATE_FILE)?.unwrap_or_default();
    match s
        .agents
        .iter()
        .find(|(a, p)| !agents::valid_name(a) || !valid_volume(a, &p.volume))
    {
        Some((a, _)) => Err(Error::new(format!("{STATE_FILE}: the entry of {a:?} is not valid"))),
        None => Ok(s),
    }
}

pub fn save(home: &Home, s: &State) -> Result<()> {
    home::write_state(home, STATE_FILE, s)
}

/// [`load`] 的位置，以資料目錄的根計算 (`write_build_dir` 只有 `build/` 的路徑)
pub fn placement_at(root: &Path) -> Result<Placement> {
    let home = Home {
        root: root.to_path_buf(),
    };
    load(&home).map(|s| s.agents)
}

pub fn placement(home: &Home) -> Result<Placement> {
    load(home).map(|s| s.agents)
}

/// 要搬的 Agent 與目的地：設定與實際的位置不同，或已刪除而使用者要搬回來
pub fn pending(cfg: &Config, placed: &Placement) -> Vec<(String, Files)> {
    let into = cfg
        .agents
        .iter()
        .filter(|(n, a)| a.files == Files::Vm && !placed.contains_key(*n))
        .map(|(n, _)| (n.clone(), Files::Vm));
    let back = placed
        .iter()
        .filter(|(n, p)| cfg.agents.get(*n).map_or(p.back, |a| a.files == Files::Mac))
        .map(|(n, _)| (n.clone(), Files::Mac));
    into.chain(back).collect()
}

/// 納入 hash 的文字；沒有放在 volume 的 Agent 時為空 (升級時不必重建)
pub fn fingerprint(placed: &Placement) -> String {
    placed.iter().map(|(a, p)| format!("{a}={}\0", p.volume)).collect()
}

fn key(agent: &str) -> String {
    format!("files-{agent}")
}

/// compose 的 `volumes` 清單：每個放在 volume 的 Agent 蓋住 workspace 裡它自己的資料夾
pub fn compose_mounts(placed: &Placement) -> String {
    placed
        .keys()
        .map(|a| format!("      - {}:/workspace/{a}\n", key(a)))
        .collect()
}

/// compose 最上層的 `volumes`。`external`：由 uran 建立與刪除，不見時失敗，不會自動建立一個空的
pub fn compose_volumes(placed: &Placement) -> String {
    placed
        .iter()
        .map(|(a, p)| format!("  {}:\n    external: true\n    name: {}\n", key(a), p.volume))
        .collect()
}

/// 快取的環境變數 (`agent.vm_cache`)
pub const CACHE_ENV: [(&str, &str); 7] = [
    ("NPM_CONFIG_CACHE", "/cache/npm"),
    ("NUGET_PACKAGES", "/cache/nuget/packages"),
    ("NUGET_HTTP_CACHE_PATH", "/cache/nuget/http"),
    ("PIP_CACHE_DIR", "/cache/pip"),
    ("UV_CACHE_DIR", "/cache/uv"),
    // 快取與 venv 在不同的檔案系統，不能用 hard link
    ("UV_LINK_MODE", "copy"),
    // 只搬中間檔 (Cargo 1.91 起)：`target` 仍在 repo，裡面只剩最後的成品
    ("CARGO_BUILD_BUILD_DIR", "/cache/cargo/build/{workspace-path-hash}"),
];

/// 掛載的來源 (mountinfo 的 root) 是這個 volume：引擎把內容放在 `…/<volume>/_data`
pub fn is_volume_root(root: &str, volume: &str) -> bool {
    root.strip_suffix("/_data")
        .and_then(|r| r.rsplit('/').next())
        .is_some_and(|v| v == volume)
}

/// 掛載的來源是某個 Agent 的 volume
pub fn is_agent_volume(root: &str) -> bool {
    root.split('/').any(|p| p.starts_with(VOLUME_PREFIX))
}

#[cfg(test)]
pub(crate) fn placed(agents: &[&str]) -> Placement {
    agents
        .iter()
        .map(|a| {
            let p = Placed {
                volume: format!("{VOLUME_PREFIX}{a}-0123abcd"),
                back: false,
            };
            (a.to_string(), p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (tempfile::TempDir, Home) {
        let t = tempfile::tempdir().unwrap();
        let h = Home::open_at(&t.path().join("uran")).unwrap();
        (t, h)
    }

    fn cfg(agents: &[(&str, Files)]) -> Config {
        let mut c = Config::default();
        for (n, f) in agents {
            c.agents.entry(n.to_string()).or_default().files = *f;
        }
        c
    }

    #[test]
    fn pending_compares_the_setting_with_the_real_place() {
        let vm = placed(&["a", "gone", "back"]);
        let mut vm2 = vm.clone();
        vm2.get_mut("back").unwrap().back = true;
        let c = cfg(&[("a", Files::Vm), ("b", Files::Vm), ("c", Files::Mac)]);
        assert_eq!(pending(&c, &vm), [("b".to_string(), Files::Vm)]);
        // 已刪除的 Agent 留在原處，使用者要求時才搬回
        assert_eq!(
            pending(&c, &vm2),
            [("b".to_string(), Files::Vm), ("back".to_string(), Files::Mac)]
        );
        let c = cfg(&[("a", Files::Mac)]);
        assert_eq!(pending(&c, &vm), [("a".to_string(), Files::Mac)]);
        assert_eq!(pending(&Config::default(), &Placement::new()), []);
    }

    #[test]
    fn the_state_is_read_back_and_refused_when_it_was_changed() {
        let (_t, h) = home();
        assert_eq!(load(&h).unwrap(), State::default());
        let mut s = State {
            agents: placed(&["main"]),
            ..State::default()
        };
        save(&h, &s).unwrap();
        assert_eq!(load(&h).unwrap(), s);
        // 名稱會寫進 compose 檔：其他 volume、換行、別的 Agent 的都拒絕
        for bad in [
            "uran_db-data",
            "uran-files-dev-0123abcd",
            "uran-files-main-0123ABCD",
            "uran-files-main-0123abcd\n    driver: local",
            "uran-files-main-../0123ab",
            "uran-files-main-",
        ] {
            s.agents.get_mut("main").unwrap().volume = bad.into();
            save(&h, &s).unwrap();
            assert!(load(&h).is_err(), "{bad:?}");
        }
        // 壞掉的檔案不當成「都在 workspace」
        std::fs::write(h.path("state/vm-files.toml"), "agents = 3").unwrap();
        assert!(load(&h).is_err());
    }

    #[test]
    fn new_volumes_belong_to_their_agent_and_differ() {
        let (a, b) = (new_volume("main").unwrap(), new_volume("main").unwrap());
        assert!(valid_volume("main", &a) && valid_volume("main", &b));
        assert_ne!(a, b);
        assert!(!valid_volume("mai", &a) && !valid_volume("main-x", &a));
    }

    #[test]
    fn the_mount_source_is_the_volume() {
        let v = "uran-files-main-0123abcd";
        for ok in [
            "/var/lib/docker/volumes/uran-files-main-0123abcd/_data",
            "/ostree/deploy/x/var/home/core/.local/share/containers/storage/volumes/uran-files-main-0123abcd/_data",
        ] {
            assert!(is_volume_root(ok, v), "{ok}");
        }
        for bad in [
            "/Users/me/uran-workspace/main",
            "/volumes/uran-files-dev-0123abcd/_data",
            "/volumes/x-uran-files-main-0123abcd/_data",
            "/volumes/uran-files-main-0123abcd/_data/sub",
            "/volumes/uran-files-main-0123abcd",
            "/volumes/uran-files-main-0123abcd/_data//deleted",
        ] {
            assert!(!is_volume_root(bad, v), "{bad}");
        }
    }
}
