//! 舊版的頂層設定 (`project_roots`、`[job]`、`[worker]`、`[oberon]`)：功能已移除，直接刪掉。

use super::{Migration, Outcome};
use crate::error::Result;

pub const MIGRATION: Migration = Migration {
    id: 2026110401,
    name: "legacy_settings",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(t: &mut toml::Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    for key in ["project_roots", "job", "worker", "oberon"] {
        t.remove(key);
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_features_are_dropped() {
        let mut t: toml::Table = toml::from_str(
            "project_roots = [\"/Volumes/x\"]\n[job]\nmemory = \"4g\"\n[worker]\ngitlab_url = \"https://gl.example\"\n[oberon]\nenabled = true\n[agent]\nmemory = \"4g\"\n",
        )
        .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        assert_eq!(t.keys().collect::<Vec<_>>(), ["agent"]);
    }
}
