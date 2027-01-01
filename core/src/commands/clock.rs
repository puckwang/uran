//! 建置 image 前比對主機與容器引擎的時鐘：虛擬機在主機休眠後可能沒有重新校時，差太多時 apt 與 TLS 會拒絕下載。
//! 只警告：查不到時間時略過，也不重新啟動虛擬機 (會停掉裡面所有容器)。

use std::time::Duration;

use super::Context;
use crate::engine::{Engine, Kind};
use crate::error::{Error, Result};
use crate::{process, time};

/// 相差超過這個時間才警告 (毫秒)
const MAX_SKEW_MS: u64 = 5 * 60_000;

/// 每個查詢的時限
const TIMEOUT: Duration = Duration::from_secs(10);

/// 執行建置 (`build`)；時鐘差太多時先警告，建置失敗時在錯誤後再說明一次 (前面的警告已被建置的輸出捲走)
pub(super) fn checked(ctx: &Context, build: impl FnOnce() -> Result<()>) -> Result<()> {
    let warning = ctx.engine().ok().and_then(warning);
    if let Some(w) = &warning {
        eprintln!("[uran] warning: {w}");
    }
    build().map_err(|e| match warning {
        Some(w) => Error::new(format!("{e}\n{w}")),
        None => e,
    })
}

/// 時鐘差太多時的說明；相差不多或查不到時為 `None`
fn warning(engine: &Engine) -> Option<String> {
    let machine = match engine.kind {
        Kind::Podman => Some(current_machine(engine)?),
        Kind::Docker => None,
    };
    let before = time::now_ms();
    let theirs = engine_now(engine, machine.as_deref())?;
    let skew = skew_ms(before, time::now_ms(), theirs);
    (skew.unsigned_abs() > MAX_SKEW_MS).then(|| describe(skew, machine.as_deref()))
}

/// uran 使用的 Podman machine；不是連到 machine 時為 `None`：Linux 上直接執行的 Podman 與主機共用時鐘，
/// 連到其他主機時，執行中的 machine 與建置無關
pub(super) fn current_machine(engine: &Engine) -> Option<String> {
    let ask = |args: &[&str]| process::output_within(engine.cli().args(args), TIMEOUT);
    // 環境變數蓋過預設的連線
    if ["CONTAINER_HOST", "CONTAINER_CONNECTION"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
        || ask(&["info", "--format", "{{.Host.ServiceIsRemote}}"])?.trim() != "true"
    {
        return None;
    }
    let out = ask(&["machine", "info", "--format", "{{.Host.CurrentMachine}}"])?;
    let name = out.trim();
    // 名稱會放進指令與說明：只接受 Podman 允許的字元，不會被當成選項
    let valid = name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if !valid {
        return None;
    }
    // machine 的連線名稱：rootless 與 machine 同名，rootful 加 `-root`
    let connections = ask(&["system", "connection", "list", "--format", "{{.Name}} {{.Default}}"])?;
    let used = connections
        .lines()
        .filter_map(|l| l.trim().strip_suffix(" true"))
        .any(|c| c.strip_suffix("-root").unwrap_or(c) == name || c == name);
    used.then(|| name.to_string())
}

/// 容器引擎那一邊的現在時間 (epoch 毫秒)
fn engine_now(engine: &Engine, machine: Option<&str>) -> Option<i64> {
    let mut cmd = engine.cli();
    match machine {
        Some(name) => {
            cmd.args(["machine", "ssh", name, "date", "+%s"]);
            let secs: i64 = process::output_within(&mut cmd, TIMEOUT)?.trim().parse().ok()?;
            secs.checked_mul(1000)
        }
        None => {
            cmd.args(["info", "--format", "{{.SystemTime}}"]);
            time::parse_rfc3339(process::output_within(&mut cmd, TIMEOUT)?.trim())
        }
    }
}

/// 引擎的時間與主機相差多少 (負數為慢)；查詢花的時間 (`before` 到 `after`) 不算誤差
fn skew_ms(before: i64, after: i64, theirs: i64) -> i64 {
    if theirs < before {
        theirs.saturating_sub(before)
    } else {
        theirs.saturating_sub(after).max(0)
    }
}

/// 取最大的兩個單位：`3d 2h`、`9h 4m`、`12m`
fn length(ms: i64) -> String {
    let minutes = ms.unsigned_abs() / 60_000;
    let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (d, h) {
        (0, 0) => format!("{m}m"),
        (0, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h"),
    }
}

fn describe(skew: i64, machine: Option<&str>) -> String {
    let (whose, fix) = match machine {
        Some(name) => (
            format!("the clock of the Podman machine {name}"),
            format!("restart the machine:\n  podman machine stop {name}\n  podman machine start {name}"),
        ),
        None => (
            "the clock of the Docker engine".to_string(),
            "restart Docker Desktop, or the machine the Docker daemon runs on".to_string(),
        ),
    };
    format!(
        "{whose} is {} {} this computer; downloads during the build may be rejected \
         (for example apt: \"Release file ... is not valid yet\"). \
         A virtual machine can lose time while the computer sleeps.\n\
         To fix it, {fix}\n\
         This stops every container in it. If the clocks still differ, check the date and time of this computer.",
        length(skew),
        if skew < 0 { "behind" } else { "ahead of" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;

    #[test]
    fn the_time_spent_asking_is_not_skew() {
        // 查詢花了 8 秒：落在區間內都是 0，區間外只算超出的部分
        for (theirs, want) in [
            (100_000, 0),
            (104_000, 0),
            (108_000, 0),
            (99_000, -1000),
            (109_500, 1500),
        ] {
            assert_eq!(skew_ms(100_000, 108_000, theirs), want, "{theirs}");
        }
        assert_eq!(skew_ms(1, 2, i64::MIN), i64::MIN);
    }

    #[test]
    fn length_shows_the_two_largest_units() {
        for (ms, want) in [
            (5 * MIN + 59_999, "5m"),
            (59 * MIN, "59m"),
            (HOUR, "1h 0m"),
            (-(9 * HOUR + 4 * MIN + 16_000), "9h 4m"),
            (24 * HOUR, "1d 0h"),
            (74 * HOUR + 59 * MIN, "3d 2h"),
        ] {
            assert_eq!(length(ms), want, "{ms}");
        }
    }

    /// 假的引擎：所有指令執行 `script` (參數記在 `log`)
    fn fake(kind: Kind, script: &str) -> (tempfile::TempDir, Context) {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = bin.join(kind.program());
        let body = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\necho \"$*\" >>'{}'\n{script}\n",
            t.path().join("log").display()
        );
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let home = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Config::default());
        let engine = Engine::new(kind, t.path()).with_env(vec![("PATH".into(), bin.display().to_string())]);
        let _ = ctx.engine.set(engine);
        (t, ctx)
    }

    fn podman(machine: &str, secs: &str) -> String {
        podman_with("true", machine, &format!("{machine} true"), secs)
    }

    fn podman_with(remote: &str, machine: &str, connections: &str, secs: &str) -> String {
        format!(
            "case \"$*\" in 'info '*) echo {remote} ;; 'machine info '*) echo '{machine}' ;; \
             'system connection '*) echo '{connections}' ;; 'machine ssh '*) echo \"{secs}\" ;; esac"
        )
    }

    fn docker(offset_ms: i64) -> String {
        format!("echo '{}'", time::rfc3339(time::now_ms() + offset_ms))
    }

    fn warn(kind: Kind, script: &str) -> Option<String> {
        let (_t, ctx) = fake(kind, script);
        warning(ctx.engine().unwrap())
    }

    #[test]
    fn a_podman_machine_with_a_wrong_clock_is_explained() {
        let slow = podman("dev", "$(($(date +%s) - 32660))");
        let (t, ctx) = fake(Kind::Podman, &slow);
        let w = warning(ctx.engine().unwrap()).unwrap();
        assert!(w.contains("Podman machine dev is 9h 4m behind this computer"), "{w}");
        assert!(
            w.contains("\n  podman machine stop dev\n  podman machine start dev\n"),
            "{w}"
        );
        assert!(w.contains("stops every container"), "{w}");
        // 只查詢，不重新啟動
        assert_eq!(
            std::fs::read_to_string(t.path().join("log")).unwrap(),
            "info --format {{.Host.ServiceIsRemote}}\nmachine info --format {{.Host.CurrentMachine}}\n\
             system connection list --format {{.Name}} {{.Default}}\nmachine ssh dev date +%s\n"
        );
        let w = warn(Kind::Podman, &podman("dev", "$(($(date +%s) + 7230))")).unwrap();
        assert!(w.contains("2h 0m ahead of this computer"), "{w}");
        // 離譜的時間也只是警告，不會溢位
        assert!(warn(Kind::Podman, &podman("dev", "-9223372036854775")).is_some());
    }

    /// 執行中的 machine 不是 uran 使用的引擎時，它的時鐘與建置無關
    #[test]
    fn only_the_machine_in_use_is_checked() {
        for (remote, connections, checked) in [
            ("true", "dev true", true),
            ("true", "dev false\ndev-root true", true),
            // Linux 上直接執行的 Podman，另有執行中的 machine
            ("false", "dev true", false),
            // 預設連線是其他主機或其他 machine
            ("true", "dev false\nserver true", false),
            ("true", "dev false\ndev2 true", false),
            ("true", "", false),
        ] {
            let w = warn(Kind::Podman, &podman_with(remote, "dev", connections, "0"));
            assert_eq!(w.is_some(), checked, "{remote} {connections:?}");
        }
    }

    #[test]
    fn a_docker_engine_with_a_wrong_clock_is_explained() {
        let w = warn(Kind::Docker, &docker(-(3 * HOUR + 30_000))).unwrap();
        assert!(w.contains("Docker engine is 3h 0m behind this computer"), "{w}");
        assert!(w.contains("restart Docker Desktop"), "{w}");
        assert!(!w.contains("podman"), "{w}");
    }

    #[test]
    fn small_differences_and_unknown_times_are_ignored() {
        assert_eq!(warn(Kind::Docker, &docker(-4 * MIN)), None);
        assert_eq!(warn(Kind::Docker, &docker(4 * MIN)), None);
        for (kind, script) in [
            (Kind::Docker, "exit 1".to_string()),
            (Kind::Docker, "echo '<no value>'".into()),
            (Kind::Podman, "exit 125".into()),
            (Kind::Podman, podman("", "0")),
            // machine 停著
            (Kind::Podman, podman("dev", "0") + "\n[ \"$2\" != ssh ]"),
            (Kind::Podman, podman("dev", "")),
            (Kind::Podman, podman("dev", "Thu Dec 24")),
            // 不像名稱的輸出不放進指令
            (Kind::Podman, podman("--help", "0")),
            (Kind::Podman, podman("a b", "0")),
        ] {
            assert_eq!(warn(kind, &script), None, "{kind:?} {script}");
        }
    }

    #[test]
    fn a_wrong_clock_does_not_stop_the_build_but_explains_its_failure() {
        let (_t, slow) = fake(Kind::Docker, &docker(-9 * HOUR));
        let mut built = false;
        checked(&slow, || {
            built = true;
            Ok(())
        })
        .unwrap();
        assert!(built);
        let err = checked(&slow, || Err(Error::new("build failed"))).unwrap_err().0;
        assert!(
            err.starts_with("build failed\nthe clock of the Docker engine is "),
            "{err}"
        );
        let (_t, right) = fake(Kind::Docker, &docker(0));
        assert_eq!(
            checked(&right, || Err(Error::new("build failed"))),
            Err(Error::new("build failed"))
        );
    }
}
