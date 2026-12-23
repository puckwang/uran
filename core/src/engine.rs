//! 容器引擎：自動偵測 `podman compose` 或 `docker compose`，可由設定 `engine` 指定。
//!
//! compose 一律在 `~/.uran/build` 執行 (內嵌的 compose 檔由 binary 寫出)，所有變數由 CLI 明確設定，
//! 不讀專案目錄的 `.env` 或 override 檔。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{COMPOSE_FILE, EnginePref};
use crate::error::{Error, Result};

/// compose 專案名稱，與 `compose.yml` 的 `name` 一致 (容器標籤 `com.docker.compose.project`)。
pub const PROJECT: &str = "uran";

/// 會改變 compose 專案內容的環境變數：執行 compose 時移除
const IGNORED_ENV: [&str; 4] = [
    "COMPOSE_PROJECT_NAME",
    "COMPOSE_PROFILES",
    "COMPOSE_FILE",
    "COMPOSE_ENV_FILES",
];

/// Podman 專用的覆寫檔 (userns keep-id)；Docker 不支援該設定，所以分開。
pub const PODMAN_OVERRIDE: &str = "compose.podman.yml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Podman,
    Docker,
}

impl Kind {
    pub fn program(self) -> &'static str {
        match self {
            Kind::Podman => "podman",
            Kind::Docker => "docker",
        }
    }
}

/// 引擎的狀態：沒有 compose、compose 不是 Docker Compose (例如 `podman compose` 交給 podman-compose)、
/// 有 compose 但服務沒在執行 (Podman machine 或 Docker daemon 未啟動)、可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Missing,
    UnsupportedCompose,
    NotRunning,
    Ready,
}

/// `<engine> compose version` 的輸出是 Docker Compose (v2 以後) 才支援：uran 的指令 (`ps --services --status`、
/// `up --no-deps`、`rm -s -f` 等) 與隔離設定只以 Docker Compose 驗證過。podman-compose 等其他實作一律拒絕
/// (fail closed)，不嘗試相容。
pub fn supported_compose(version_output: &str) -> bool {
    let lower = version_output.to_ascii_lowercase();
    !lower.contains("podman-compose")
        && lower
            .lines()
            .any(|l| l.trim_start().starts_with("docker compose version"))
}

impl Availability {
    fn describe(self, kind: Kind) -> String {
        let hint = match kind {
            Kind::Podman => "podman machine start, or systemctl --user start podman.socket on Linux",
            Kind::Docker => "start Docker Desktop or the docker daemon",
        };
        match self {
            Availability::Missing => format!("{} compose: not installed", kind.program()),
            Availability::UnsupportedCompose => match kind {
                Kind::Podman => {
                    "podman compose: uses podman-compose (or another provider), which uran does not support; \
                    install docker-compose (`brew install docker-compose`) and set \
                    `compose_providers = [\"/path/to/docker-compose\"]` under [engine] in \
                    ~/.config/containers/containers.conf (or export PODMAN_COMPOSE_PROVIDER=docker-compose), \
                    then check with `podman compose version`"
                        .to_string()
                }
                Kind::Docker => "docker compose: not Docker Compose; install the Docker Compose plugin".to_string(),
            },
            Availability::NotRunning => format!("{}: installed but not running ({hint})", kind.program()),
            Availability::Ready => format!("{}: ready", kind.program()),
        }
    }
}

/// 依偏好決定引擎；`probe` 回報該引擎的狀態。自動偵測時 Podman 優先，但只選真正可用的；
/// 指定了引擎時不改用另一個 (fail closed)，錯誤訊息說明原因。
pub fn detect(pref: EnginePref, probe: impl Fn(Kind) -> Availability) -> Result<Kind> {
    let candidates: &[Kind] = match pref {
        EnginePref::Auto => &[Kind::Podman, Kind::Docker],
        EnginePref::Podman => &[Kind::Podman],
        EnginePref::Docker => &[Kind::Docker],
    };
    let mut seen = Vec::new();
    for &k in candidates {
        match probe(k) {
            Availability::Ready => return Ok(k),
            a => seen.push(a.describe(k)),
        }
    }
    Err(Error::new(format!(
        "no usable container engine ({}); set one with `uran config set engine podman|docker`",
        seen.join("; ")
    )))
}

#[derive(Clone)]
pub struct Engine {
    pub kind: Kind,
    root: PathBuf,
    /// compose 檔中所有 `${...}` 的值 (見 `commands::compose_env`)
    env: Vec<(String, String)>,
}

impl Engine {
    pub fn new(kind: Kind, root: &Path) -> Self {
        Self {
            kind,
            root: root.to_path_buf(),
            env: Vec::new(),
        }
    }

    /// compose 變數的指紋 (值的 hash，不含值本身)：值改變時 agent 容器需要重建。
    pub fn env_fingerprint(&self) -> String {
        let mut buf = Vec::new();
        for (k, v) in &self.env {
            buf.extend_from_slice(k.as_bytes());
            buf.push(b'=');
            buf.extend_from_slice(v.as_bytes());
            buf.push(0);
        }
        crate::assets::sha256_hex(&buf)
    }

    pub fn with_env(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }

    /// 引擎本身的指令 (`podman`／`docker`)，工作目錄為 `~/.uran/build`。
    pub fn cli(&self) -> Command {
        let mut cmd = Command::new(self.kind.program());
        cmd.current_dir(&self.root);
        // 測試的假引擎以 PATH 指定：引擎本身的指令也用它，不會動到真的引擎
        #[cfg(test)]
        cmd.envs(self.env.iter().filter(|(k, _)| k == "PATH").map(|(k, v)| (k, v)));
        cmd
    }

    /// `<engine> compose -p uran -f compose.yml [-f compose.podman.yml]`。專案名稱、profile、compose 檔與 env 檔只由 uran 決定：
    /// 使用者 shell 的 `COMPOSE_*` 不能讓容器與 volume 建在別的專案 (以 [`PROJECT`] 標籤找不到) 或多啟動服務
    pub fn compose(&self) -> Command {
        let mut cmd = self.cli();
        for k in IGNORED_ENV {
            cmd.env_remove(k);
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd.args(["compose", "-p", PROJECT, "-f", COMPOSE_FILE]);
        cmd.args(["-f", crate::assets::COMPOSE_ENVIRONMENTS]);
        if self.kind == Kind::Podman {
            cmd.args(["-f", PODMAN_OVERRIDE, "-f", crate::assets::COMPOSE_ENVIRONMENTS_PODMAN]);
            // 不顯示「Executing external compose provider」提示 (每個 compose 指令都會印一次)
            cmd.env("PODMAN_COMPOSE_WARNING_LOGS", "false");
        }
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use Availability::*;

    fn probe(podman: Availability, docker: Availability) -> impl Fn(Kind) -> Availability {
        move |k| match k {
            Kind::Podman => podman,
            Kind::Docker => docker,
        }
    }

    #[test]
    fn auto_prefers_a_ready_podman_then_docker() {
        assert_eq!(detect(EnginePref::Auto, probe(Ready, Ready)), Ok(Kind::Podman));
        assert_eq!(detect(EnginePref::Auto, probe(Missing, Ready)), Ok(Kind::Docker));
        // podman 裝了但沒啟動 (例如 podman machine 停著)：改用可用的 docker
        assert_eq!(detect(EnginePref::Auto, probe(NotRunning, Ready)), Ok(Kind::Docker));
        assert_eq!(detect(EnginePref::Auto, probe(Ready, NotRunning)), Ok(Kind::Podman));
    }

    /// 只接受 Docker Compose (v2 以後)；podman-compose (含 `podman compose` 轉交時的提示行) 與其他輸出一律拒絕
    #[test]
    fn only_docker_compose_is_supported() {
        for ok in [
            "Docker Compose version v2.29.7\n",
            "Docker Compose version 2.40.3",
            "Docker Compose version v5.6.1\n",
            // Docker Desktop 附的版本 (有後綴)
            "Docker Compose version v2.29.7-desktop.1\n",
        ] {
            assert!(supported_compose(ok), "{ok:?}");
        }
        for bad in [
            // 使用者回報的輸出 (podman-compose 1.4.0，podman 5.5.2)
            "podman-compose version 1.4.0\npodman version 5.5.2\n",
            "podman-compose version: 1.0.6\n['podman', '--version', '']\nusing podman version: 4.9.3\npodman-compose version 1.0.6\npodman --version \npodman version 4.9.3\nexit code: 0\n",
            // 名稱混在同一行或大小寫變形
            "Docker Compose version v2.29.7 (podman-compose shim)",
            "PODMAN-COMPOSE version 1.4.0\nDocker Compose version v2.29.7",
            // 舊的 docker-compose v1 與其他輸出
            "docker-compose version 1.29.2, build 5becea4c",
            "",
            "compose version unknown",
            "x Docker Compose version v2",
        ] {
            assert!(!supported_compose(bad), "{bad:?}");
        }
    }

    #[test]
    fn unsupported_compose_is_explained_and_not_chosen() {
        // 自動偵測：Podman 的 compose 不支援時改用可用的 Docker；兩者都不行時說明原因與解法
        assert_eq!(
            detect(EnginePref::Auto, probe(UnsupportedCompose, Ready)),
            Ok(Kind::Docker)
        );
        let err = detect(EnginePref::Auto, probe(UnsupportedCompose, Missing))
            .unwrap_err()
            .0;
        assert!(err.contains("podman-compose"), "{err}");
        assert!(err.contains("brew install docker-compose"), "{err}");
        assert!(err.contains("compose_providers"), "{err}");
        // 指定 Podman 時不改用 Docker (fail closed)
        assert!(detect(EnginePref::Podman, probe(UnsupportedCompose, Ready)).is_err());
    }

    #[test]
    fn auto_error_explains_each_engine() {
        let err = detect(EnginePref::Auto, probe(NotRunning, Missing)).unwrap_err().0;
        assert!(
            err.contains("podman: installed but not running (podman machine start, or systemctl --user start podman.socket on Linux)"),
            "{err}"
        );
        assert!(err.contains("docker compose: not installed"), "{err}");
        assert!(err.contains("uran config set engine"), "{err}");
        let err = detect(EnginePref::Auto, probe(Missing, NotRunning)).unwrap_err().0;
        assert!(err.contains("docker: installed but not running"), "{err}");
    }

    #[test]
    fn explicit_preference_does_not_fall_back() {
        assert_eq!(detect(EnginePref::Docker, probe(Ready, Ready)), Ok(Kind::Docker));
        assert_eq!(detect(EnginePref::Podman, probe(Ready, Missing)), Ok(Kind::Podman));
        for (pref, p, d) in [
            (EnginePref::Podman, Missing, Ready),
            (EnginePref::Podman, NotRunning, Ready),
            (EnginePref::Docker, Ready, Missing),
            (EnginePref::Docker, Ready, NotRunning),
        ] {
            assert!(detect(pref, probe(p, d)).is_err(), "{pref:?} {p:?} {d:?}");
        }
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn compose_args_per_engine() {
        let root = Path::new("/r");
        let docker = Engine::new(Kind::Docker, root).compose();
        assert_eq!(docker.get_program(), "docker");
        assert_eq!(
            args(&docker),
            [
                "compose",
                "-p",
                "uran",
                "-f",
                "compose.yml",
                "-f",
                "compose.environments.yml"
            ]
        );
        assert_eq!(docker.get_current_dir(), Some(root));
        let podman = Engine::new(Kind::Podman, root).compose();
        assert_eq!(podman.get_program(), "podman");
        assert_eq!(
            args(&podman),
            [
                "compose",
                "-p",
                "uran",
                "-f",
                "compose.yml",
                "-f",
                "compose.environments.yml",
                "-f",
                "compose.podman.yml",
                "-f",
                "compose.environments.podman.yml"
            ]
        );
    }

    /// 專案名稱同 compose.yml 的 `name`；使用者 shell 的 COMPOSE_* 不傳給 compose
    #[test]
    fn the_shell_cannot_change_the_compose_project() {
        let yml = include_str!("../../runtime/compose.yml");
        assert!(yml.lines().any(|l| l == format!("name: {PROJECT}")));
        for kind in [Kind::Docker, Kind::Podman] {
            let cmd = Engine::new(kind, Path::new("/r")).compose();
            for k in [
                "COMPOSE_PROJECT_NAME",
                "COMPOSE_PROFILES",
                "COMPOSE_FILE",
                "COMPOSE_ENV_FILES",
            ] {
                assert!(cmd.get_envs().any(|(n, v)| n == k && v.is_none()), "{k}");
            }
        }
    }

    #[test]
    fn podman_compose_hides_the_provider_notice() {
        let tmp = std::path::Path::new("/tmp");
        let env = |k: Kind| {
            let cmd = Engine::new(k, tmp).compose();
            cmd.get_envs()
                .find(|(n, _)| *n == "PODMAN_COMPOSE_WARNING_LOGS")
                .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(env(Kind::Podman).as_deref(), Some("false"));
        assert_eq!(env(Kind::Docker), None);
    }
}
