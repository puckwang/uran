//! 建置 image：衛星原始碼內嵌在 binary (`build.rs`)，由 `write_build_dir` 寫到 `build/moons/`；
//! 建置前驗證 base image 以 digest 鎖定 (`uran start`、`uran agent` 自動執行)。

use super::Context;
use crate::assets::{self, SATELLITES};
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::process;

/// 每個 `FROM` 與 `--from=` (`COPY`、`ADD`、`RUN --mount`) 必須是 `scratch`、前面 stage 的名稱
/// (或編號)，或以 `@sha256:<64 hex>` 鎖定的 image；不接受變數 (`${...}`)，避免由 build arg 換掉 image。
/// parser directive (`# syntax=`、`# escape=`) 會改變解析方式或拉入 frontend image，一律拒絕 (fail closed)。
pub fn check_pinned_bases(containerfile: &str) -> std::result::Result<(), String> {
    let mut stages: Vec<String> = Vec::new();
    for line in logical_lines(containerfile)? {
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else { continue };
        let words: Vec<&str> = words.collect();
        // 指令開頭的旗標：BuildKit 會去掉引號與反斜線 (`--"from"=x`、`--fr\om=x` 都是 `--from=x`)，這裡一律拒絕
        if let Some(w) = words
            .iter()
            .skip(usize::from(first.eq_ignore_ascii_case("ONBUILD")))
            .take_while(|w| w.starts_with("--"))
            .find(|w| w.contains(['"', '\'', '\\']))
        {
            return Err(format!("quotes and backslashes are not allowed in flags: {first} {w}"));
        }
        // `--from=` 與 `--mount=...,from=...` 的來源 (第一個 token 也檢查：解析結果與引擎不同時仍 fail closed)
        for w in std::iter::once(&first)
            .chain(words.iter())
            .filter(|w| w.starts_with("--"))
        {
            for part in w.trim_start_matches('-').split(',') {
                let Some((key, value)) = part.split_once('=') else {
                    continue;
                };
                if key.eq_ignore_ascii_case("from") && !allowed_image(value, &stages, true) {
                    return Err(format!("image is not pinned by digest: {first} {w}"));
                }
            }
        }
        if !first.eq_ignore_ascii_case("FROM") {
            continue;
        }
        let rest: Vec<&str> = words.into_iter().filter(|w| !w.starts_with("--")).collect();
        let Some(image) = rest.first() else {
            return Err("FROM without image".into());
        };
        if !allowed_image(image, &stages, false) {
            return Err(format!("base image is not pinned by digest: FROM {image}"));
        }
        if let (Some(kw), Some(alias)) = (rest.get(1), rest.get(2))
            && kw.eq_ignore_ascii_case("AS")
        {
            stages.push(alias.to_string());
        }
    }
    Ok(())
}

fn allowed_image(image: &str, stages: &[String], index_ok: bool) -> bool {
    let pinned = image.split_once("@sha256:").is_some_and(|(name, digest)| {
        !name.is_empty() && digest.len() == 64 && digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    let index = index_ok && !image.is_empty() && image.bytes().all(|b| b.is_ascii_digit());
    !image.contains('$')
        && (image.eq_ignore_ascii_case("scratch")
            || stages.iter().any(|s| s.eq_ignore_ascii_case(image))
            || index
            || pinned)
}

/// 與 BuildKit 相同的順序：先丟掉註解行 (不算續行)，再合併行尾 `\` 的續行；續行中的空行 (只有空白) 也略過，
/// 不會結束指令 (BuildKit、Buildah 都把下一行接到同一個指令)。續行直接相接 (不補空白，下一行的縮排保留)：
/// 關鍵字與旗標可以被拆成兩行。`\` 之後只容許空白與 tab；`\\` 結尾在兩種引擎的解讀不同，拒絕。
fn logical_lines(text: &str) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut leading = true;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            if leading && is_directive(trimmed) {
                return Err(format!("parser directive is not allowed: {trimmed}"));
            }
            continue;
        }
        leading = false;
        if trimmed.is_empty() && !cur.is_empty() {
            continue;
        }
        match line.trim_end_matches([' ', '\t']).strip_suffix('\\') {
            Some(head) if head.ends_with('\\') => {
                return Err(format!("a line may not end with two backslashes: {trimmed}"));
            }
            Some(head) => cur.push_str(head),
            None => {
                cur.push_str(line);
                out.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// `# key=value` 形式 (`syntax`、`escape`、`check` 等)。
fn is_directive(comment: &str) -> bool {
    comment[1..].split_once('=').is_some_and(|(k, _)| {
        let k = k.trim();
        !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphabetic())
    })
}

/// 驗證每個衛星 (與 agent) 的 Containerfile。檢查的是實際交給容器引擎的檔案 (`build/` 內)，不是內嵌的版本。
fn check_containerfiles(ctx: &Context) -> Result<()> {
    let build = ctx.home.build_dir();
    for name in SATELLITES
        .iter()
        .map(|s| format!("{}/{s}/Containerfile", assets::SATELLITE_DIR))
        .chain(["agent/Containerfile".into()])
    {
        let path = build.join(&name);
        let text = std::fs::read_to_string(&path).map_err(|e| Error::io(path.display(), e))?;
        check_pinned_bases(&text).map_err(|e| Error::new(format!("{name}: {e}")))?;
    }
    Ok(())
}

/// `compose build` 的參數：一般建置所有 image；`agent_no_cache` 只建置 agent 且不用快取
/// (重新執行 npm install，取得最新的 Claude Code)。`--no-cache` 是 `build` 的選項，Docker 與 Podman compose 相同。
pub fn build_args(agent_no_cache: bool) -> &'static [&'static str] {
    if agent_no_cache {
        &["build", "--no-cache", "agent"]
    } else {
        &["build"]
    }
}

/// 指定 Claude Code 版本的 `--build-arg` (只接受 x.y.z；Containerfile 再檢查一次)；`None` 為 Containerfile 的 latest
fn claude_arg(version: Option<&str>) -> Result<Option<String>> {
    match version {
        None => Ok(None),
        Some(v) if super::update::parse(v).is_some() => Ok(Some(format!("--build-arg=URAN_CLAUDE_CODE_VERSION={v}"))),
        Some(v) => Err(Error::new(format!("invalid Claude Code version {v:?}"))),
    }
}

/// 驗證 Containerfile 後建置所有 image。`claude_code`：`uran update claude` 裝過的版本 (沿用它的快取，不退回舊的 latest)
pub fn run(ctx: &Context, claude_code: Option<&str>) -> Result<()> {
    check_containerfiles(ctx)?;
    process::run(
        ctx.compose_build()?
            .args(build_args(false))
            .args(claude_arg(claude_code)?),
    )?;
    prune_old_images(ctx);
    Ok(())
}

/// 驗證 Containerfile 後只建置一個選用的衛星 (用到時才建置)
pub fn run_satellite(ctx: &Context, service: &str) -> Result<()> {
    check_containerfiles(ctx)?;
    process::run(&mut satellite_build(ctx.engine()?, service))?;
    prune_old_images(ctx);
    Ok(())
}

/// 帶全部的 profile：服務引用 (`network_mode`、`depends_on`) 的服務不在啟用的 profile 時，compose 拒絕整份設定
fn satellite_build(engine: &Engine, service: &str) -> std::process::Command {
    let mut c = super::compose_all_of(engine);
    c.args(["build", service]);
    c
}

/// uran 建置的 image 的標籤 (`runtime/compose.yml` 的 `build.labels`)
pub const IMAGE_LABEL: &str = "io.uran.image=uran";

/// 每個會執行指令的建置階段開頭的記號 (Containerfile)：定期清理只刪有它的 ([`super::cleanup`])。
/// Podman 的快取是 image，看 label；BuildKit 的快取沒有 label，看第一個指令
pub const STAGE_LABEL: &str = "io.uran.build=uran";
pub const STAGE_MARK: &str = ": uran-build";

/// 清除指令：只有 uran 的、被新版取代而沒有 tag 的 image (dangling)；不帶 `-a`，所以 base image、
/// 使用者的其他 image、仍有 tag 或被容器使用的 image 都不動。
pub fn prune_args() -> [String; 5] {
    ["image", "prune", "-f", "--filter", &format!("label={IMAGE_LABEL}")].map(String::from)
}

/// 建置成功後清除舊版 image；失敗只警告 (不影響啟動)。
fn prune_old_images(ctx: &Context) {
    let ok = ctx
        .engine()
        .map(|e| process::succeeds(e.cli().args(prune_args())))
        .unwrap_or(false);
    if !ok {
        eprintln!("[uran] warning: could not remove old uran images (they only use disk space)");
    }
}

/// 驗證 Containerfile 後不用快取重建 agent image (`uran start --rebuild`)。
pub fn rebuild_agent(ctx: &Context) -> Result<()> {
    check_containerfiles(ctx)?;
    process::run(ctx.compose_all()?.args(build_args(true)))?;
    prune_old_images(ctx);
    Ok(())
}

/// 驗證 Containerfile 後以指定的 Claude Code 版本建置 agent image，其他步驟沿用快取 (`uran update claude`)
pub fn update_claude(ctx: &Context, version: &str) -> Result<()> {
    check_containerfiles(ctx)?;
    process::run(
        ctx.compose_all()?
            .arg("build")
            .args(claude_arg(Some(version))?)
            .arg("agent"),
    )?;
    prune_old_images(ctx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// db-relay 借用 `db` 的 network：只帶它自己的 profile 時，compose 回報 `depends on undefined service "db"`
    #[test]
    fn a_satellite_is_built_with_the_services_it_refers_to() {
        let engine = Engine::new(crate::engine::Kind::Docker, std::path::Path::new("/nonexistent"));
        let c = satellite_build(&engine, "db-relay");
        let args: Vec<_> = c.get_args().map(|a| a.to_str().unwrap()).collect();
        for profile in [super::super::DB_PROFILE, super::super::DB_RELAY_PROFILE] {
            assert!(args.windows(2).any(|w| w == ["--profile", profile]), "{args:?}");
        }
        assert!(args.ends_with(&["build", "db-relay"]), "{args:?}");
    }

    /// 只接受 x.y.z：選項、其他套件、tag 都不會進到 build arg
    #[test]
    fn claude_arg_accepts_only_plain_versions() {
        assert_eq!(claude_arg(None).unwrap(), None);
        assert_eq!(
            claude_arg(Some("2.1.353")).unwrap().unwrap(),
            "--build-arg=URAN_CLAUDE_CODE_VERSION=2.1.353"
        );
        for bad in [
            "",
            "latest",
            "2.1",
            "2.1.3-beta",
            "2.1.3\n",
            " 2.1.3",
            "2.1.3 --no-cache",
            "npm:evil@1.0.0",
            "../x",
        ] {
            assert!(claude_arg(Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// 清除只針對 uran 的標籤、只清 dangling (不帶 -a、--all)，標籤與 compose 的 build.labels 一致
    #[test]
    fn prune_only_touches_dangling_uran_images() {
        let a = prune_args();
        assert_eq!(a, ["image", "prune", "-f", "--filter", "label=io.uran.image=uran"]);
        assert!(!a.iter().any(|x| x == "-a" || x == "--all" || x.contains("until")));
        assert_eq!(a[4], format!("label={IMAGE_LABEL}"));
        let compose = include_str!("../../../runtime/compose.yml");
        let built = compose.matches("      dockerfile: Containerfile\n").count();
        let labeled = compose
            .matches("      dockerfile: Containerfile\n      labels: { io.uran.image: \"uran\" }")
            .count();
        assert!(built > 0);
        assert_eq!(built, labeled, "every built image carries the label");
    }

    /// 漏了記號的階段，快取永遠不會清
    #[test]
    fn every_stage_that_runs_something_is_marked() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mark = [format!("LABEL {STAGE_LABEL}"), format!("RUN {STAGE_MARK}")];
        let files = SATELLITES
            .iter()
            .map(|s| format!("moons/{s}/Containerfile"))
            .chain(["runtime/agent/Containerfile".into()]);
        for file in files {
            let lines = logical_lines(&std::fs::read_to_string(root.join(&file)).unwrap()).unwrap();
            let lines: Vec<_> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
            let stages = lines.split(|l| l.starts_with("FROM ")).skip(1);
            let running: Vec<_> = stages.filter(|s| s.iter().any(|l| l.starts_with("RUN "))).collect();
            assert!(!running.is_empty(), "{file}");
            for s in running {
                assert!(s.len() > 2 && *s[0] == mark[0] && *s[1] == mark[1], "{file}: {s:?}");
            }
        }
    }

    const D: &str = "469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2";

    #[test]
    fn pinned_images_scratch_and_stage_names_pass() {
        let ok = format!(
            "FROM docker.io/library/rust:1-alpine@sha256:{D} AS build\nRUN x\nFROM scratch\nCOPY --from=build /a /a\n\
             FROM --platform=linux/amd64 alpine@sha256:{D}\nfrom build as final\n\
             COPY --from=0 /b /b\nRUN --mount=type=cache,target=/c --mount=type=bind,from=build,target=/s true\n\
             COPY --from=alpine@sha256:{D} /c /c\n# 一般註解 a=b c\nRUN echo \\\n  ok\nCOPY \\\n\n  --from=build /x /x\n"
        );
        assert_eq!(check_pinned_bases(&ok), Ok(()));
    }

    #[test]
    fn unpinned_or_variable_bases_are_rejected() {
        for bad in [
            "FROM docker.io/library/alpine:3.20".to_string(),
            "FROM alpine".into(),
            "FROM alpine:3.23@sha256:abc".into(),
            format!("FROM alpine@sha256:{}", D.to_uppercase()),
            format!("FROM ${{BASE}}@sha256:{D}"),
            "ARG BASE=alpine\nFROM $BASE".into(),
            format!("FROM @sha256:{D}"),
            "FROM".into(),
            // stage 名稱必須先宣告
            format!("FROM build\nFROM alpine@sha256:{D} AS build"),
            // 續行也要檢查
            "FROM \\\n  alpine:3.20".into(),
            "FROM \\\r\n  alpine:3.20".into(),
            // BuildKit 先丟掉註解行再合併續行：註解結尾的 `\` 不會吃掉下一行
            "# note \\\nFROM alpine:3.20".into(),
            format!("FROM alpine@sha256:{D} AS a\n  # c \\\nFROM alpine:3.20"),
            // parser directive 會改變續行字元或拉入 frontend image
            format!("# escape=`\nFROM alpine@sha256:{D}"),
            format!("#syntax=docker/dockerfile:1\nFROM alpine@sha256:{D}"),
            format!("# Syntax = docker/dockerfile:1\nFROM alpine@sha256:{D}"),
            // `--from=` 拉入的外部 image
            "FROM scratch\nCOPY --from=docker.io/x/tools:latest /bin /bin".into(),
            "FROM scratch\nCOPY --FROM=alpine /a /a".into(),
            format!("FROM alpine@sha256:{D}\nRUN --mount=type=bind,from=alpine:3.20,target=/x true"),
            format!("FROM alpine@sha256:{D}\nADD --from=${{IMG}} /a /a"),
            // 續行中的空行：BuildKit 略過空行、把下一行接到同一個指令 (不可藉此讓 `--from=` 變成另一行的開頭)
            format!("FROM alpine@sha256:{D}\nCOPY \\\n\n--from=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D}\nCOPY \\\n   \t \n  --from=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D}\nCOPY \\\r\n\r\n--from=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D}\nRUN \\\n\n--mount=type=bind,from=evil,target=/x true"),
            "FROM \\\n\nalpine:3.20".into(),
            // 續行直接相接：關鍵字與旗標拆成兩行也認得
            "FRO\\\nM alpine:3.20".into(),
            format!("FROM alpine@sha256:{D}\nCOPY --fr\\\nom=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D}\nCOPY --fr\\ \t\n# c\n\nom=evil:latest /a /a"),
            // 旗標中的引號、反斜線：BuildKit 去掉後就是 from
            format!("FROM alpine@sha256:{D}\nRUN --mount=type=bind,\"from=evil:latest\",target=/x true"),
            format!("FROM alpine@sha256:{D}\nRUN --mount=\"type=bind, from=evil\",target=/x true"),
            format!("FROM alpine@sha256:{D}\nCOPY --'from'=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D}\nCOPY --chown=0 --fr\\om=evil:latest /a /a"),
            format!("FROM alpine@sha256:{D} AS a\nONBUILD COPY --\"from\"=evil:latest /a /a\nFROM a"),
            // `\\\\` 結尾、`\\` 後接其他空白：在 BuildKit 不是續行，下一行是新的指令
            format!("FROM alpine@sha256:{D}\nRUN echo \\\\\nFROM evil:latest"),
            format!("FROM alpine@sha256:{D}\nRUN echo \\\u{a0}\nFROM evil:latest"),
            // 第一個 token 就是旗標 (解析結果與引擎不同時也拒絕)
            format!("FROM alpine@sha256:{D}\n--from=evil:latest /a /a"),
        ] {
            assert!(check_pinned_bases(&bad).is_err(), "{bad:?}");
        }
    }

    fn args(cmd: &std::process::Command) -> Vec<String> {
        cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    /// `--no-cache` 只給 agent，且在 `build` 之後 (compose 全域選項之後)；兩種引擎都一樣
    #[test]
    fn rebuild_passes_no_cache_for_the_agent_only() {
        use crate::cli::Service;
        use crate::engine::{Engine, Kind};
        assert_eq!(build_args(false), ["build"]);
        assert_eq!(build_args(true), ["build", "--no-cache", Service::Agent.name()]);
        let root = std::path::Path::new("/r");
        for (kind, prefix) in [
            (
                Kind::Docker,
                &[
                    "compose",
                    "-p",
                    "uran",
                    "-f",
                    "compose.yml",
                    "-f",
                    "compose.environments.yml",
                ][..],
            ),
            (
                Kind::Podman,
                &[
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
                    "compose.environments.podman.yml",
                ],
            ),
        ] {
            let mut cmd = Engine::new(kind, root).compose();
            cmd.args(build_args(true));
            let got = args(&cmd);
            assert_eq!(&got[..prefix.len()], prefix, "{kind:?}");
            assert_eq!(&got[prefix.len()..], ["build", "--no-cache", "agent"], "{kind:?}");
            let mut cmd = Engine::new(kind, root).compose();
            cmd.args(build_args(false));
            assert!(!args(&cmd).iter().any(|a| a == "--no-cache"), "{kind:?}");
        }
    }

    #[test]
    fn embedded_containerfiles_are_pinned() {
        let mut n = 0;
        for (path, data, _) in assets::SATELLITE_FILES.iter().chain(assets::ASSETS) {
            if path.ends_with("/Containerfile") {
                assert_eq!(check_pinned_bases(std::str::from_utf8(data).unwrap()), Ok(()), "{path}");
                n += 1;
            }
        }
        assert_eq!(n, SATELLITES.len() + 1, "every satellite and the agent");
    }
}
