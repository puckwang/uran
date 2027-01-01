//! `runtime/agent/vm-files.py`：把 Agent 的資料夾搬進虛擬機、搬回，備份 push 救不回來的部分。在暫存目錄實際執行，
//! 只把固定的路徑 (`/workspace`、`/vm`、`/cache`) 換成暫存目錄。Agent 可以在自己的資料夾放任何東西 (symlink、奇怪的檔名、
//! 惡意的 git 設定)，不能讓複製或備份讀寫到別處
#![cfg(target_os = "linux")]

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Vm {
    dir: tempfile::TempDir,
}

impl Vm {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let v = Vm { dir };
        for d in ["workspace/dev", "workspace/.moved", "vm", "cache", "tmp", "outside"] {
            fs::create_dir_all(v.at(d)).unwrap();
        }
        fs::write(v.at("outside/secret"), "keep").unwrap();
        let mut src =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/agent/vm-files.py")).unwrap();
        for (from, to) in [
            (
                "WORKSPACE = \"/workspace\"",
                format!("WORKSPACE = {:?}", v.at("workspace")),
            ),
            ("VM = \"/vm\"", format!("VM = {:?}", v.at("vm"))),
            ("CACHE = \"/cache\"", format!("CACHE = {:?}", v.at("cache"))),
            ("TMP = \"/tmp\"", format!("TMP = {:?}", v.at("tmp"))),
            // ctime 不能指定，改成往後推時鐘
            (
                "before = time.time() -",
                "before = time.time() + 20 * 86400 -".to_string(),
            ),
            ("os.path.ismount(CACHE)", "os.path.isdir(CACHE)".to_string()),
        ] {
            assert_eq!(src.matches(from).count(), 1, "{from}");
            src = src.replace(from, &to);
        }
        fs::write(v.at("vm-files.py"), src).unwrap();
        v
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let mut c = Command::new("python3")
            .arg("-I")
            .arg(self.at("vm-files.py"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = c.stdin.take().unwrap().write_all(input);
        c.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> serde_json::Value {
        let o = self.run(args, b"");
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn refused(&self, args: &[&str]) -> String {
        let o = self.run(args, b"");
        assert!(!o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stdout));
        String::from_utf8(o.stderr).unwrap()
    }

    /// 備份後解開，回傳解開的資料夾
    fn backup(&self) -> PathBuf {
        let o = self.run(&["backup", "dev"], b"");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        fs::write(self.at("backup.tar.gz"), &o.stdout).unwrap();
        let to = self.at("restored");
        let _ = fs::remove_dir_all(&to);
        fs::create_dir(&to).unwrap();
        let c = Command::new("tar")
            .arg("-xzf")
            .arg(self.at("backup.tar.gz"))
            .arg("-C")
            .arg(&to)
            .status()
            .unwrap();
        assert!(c.success());
        to
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-qm", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// 有 origin、內容都已 push 的 repo
fn pushed(v: &Vm, name: &str) -> PathBuf {
    let origin = v.at(&format!("outside/{name}.git"));
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare"]);
    let repo = v.at("workspace/dev").join(name);
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    commit(&repo, "a.txt", "one\n");
    git(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&repo, &["push", "-q", "origin", "HEAD:main"]);
    git(&repo, &["fetch", "-q"]);
    repo
}

/// 資料夾內的檔案 (相對路徑)
fn files(top: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![top.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(d).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.insert(e.path().strip_prefix(top).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    out
}

/// 內容、執行權限、時間、symlink (含指到外面的) 都照原樣，來回兩趟相同；不跟隨 symlink
#[test]
fn a_folder_survives_both_moves() {
    let v = Vm::new();
    let dev = v.at("workspace/dev");
    fs::create_dir_all(dev.join("a/深/b c")).unwrap();
    fs::create_dir(dev.join("empty")).unwrap();
    fs::write(dev.join("a/深/b c/x"), "hello").unwrap();
    fs::write(dev.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(dev.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dev.join("ro"), "r").unwrap();
    fs::set_permissions(dev.join("ro"), fs::Permissions::from_mode(0o444)).unwrap();
    symlink(v.at("outside"), dev.join("out")).unwrap();
    symlink("nowhere", dev.join("dangling")).unwrap();
    fs::write(dev.join(OsStr::from_bytes(b"bad\xff\nname")), "z").unwrap();
    let old = Command::new("touch")
        .args(["-d", "2020-01-02T03:04:05Z"])
        .arg(dev.join("run.sh"))
        .status()
        .unwrap();
    assert!(old.success());
    Command::new("mkfifo").arg(dev.join("pipe")).status().unwrap();

    let r = v.ok(&["in", "dev"]);
    // x、run.sh、ro、bad、out、dangling；5 + 10 + 1 + 1 bytes
    assert_eq!(
        (r["files"].as_u64(), r["bytes"].as_u64(), r["skipped"].as_u64()),
        (Some(6), Some(17), Some(1))
    );
    let back = v.at("workspace/.moved/dev-20260101-000000-back");
    fs::create_dir(&back).unwrap();
    v.ok(&["out", "dev", "dev-20260101-000000-back"]);
    for at in [v.at("vm"), back] {
        assert_eq!(fs::read_to_string(at.join("a/深/b c/x")).unwrap(), "hello");
        assert!(at.join("empty").is_dir());
        let run = fs::metadata(at.join("run.sh")).unwrap();
        assert_eq!((run.mode() & 0o777, run.mtime()), (0o755, 1_577_934_245));
        assert_eq!(fs::read_link(at.join("out")).unwrap(), v.at("outside"));
        assert_eq!(fs::read_link(at.join("dangling")).unwrap(), Path::new("nowhere"));
        assert_eq!(fs::read(at.join(OsStr::from_bytes(b"bad\xff\nname"))).unwrap(), b"z");
        assert_eq!(files(&at).len(), 6);
    }
    // 原來的都還在
    assert_eq!(files(&dev).len(), 7);
}

/// 只收 Agent 名稱與 uran 自己取的資料夾名稱；資料夾是 symlink、目的地不是空的都拒絕，外面的檔案不動
#[test]
fn paths_outside_are_refused() {
    let v = Vm::new();
    for bad in [
        "",
        ".",
        "..",
        "../outside",
        "/etc",
        "dev/..",
        "Dev",
        "dev\n",
        "-x",
        "a/b",
    ] {
        for op in ["in", "alternates", "status", "backup"] {
            v.refused(&[op, bad]);
        }
        v.refused(&["out", "dev", bad]);
    }
    for args in [
        &["help"][..],
        &[],
        &["in"],
        &["in", "dev", "x"],
        &["clear-cache", "/"],
        &["clear-cache", "0"],
        &["clear-cache", "-1"],
        &["clear-cache", "1", "2"],
        &["clean-tmp"],
        &["clean-tmp", "0"],
        &["clean-tmp", "1e3"],
        &["clean-tmp", "٣"],
        &["clean-tmp", "7", "/workspace"],
    ] {
        v.refused(args);
    }
    symlink(v.at("outside"), v.at("workspace/link")).unwrap();
    for op in ["in", "alternates", "backup"] {
        assert!(v.refused(&[op, "link"]).contains("not a folder"));
    }
    symlink(v.at("outside"), v.at("workspace/.moved/to")).unwrap();
    assert!(v.refused(&["out", "dev", "to"]).contains("not a folder"));
    fs::write(v.at("vm/here"), "x").unwrap();
    assert!(v.refused(&["in", "dev"]).contains("not empty"));
    fs::remove_dir_all(v.at("workspace/.moved")).unwrap();
    symlink(v.at("outside"), v.at("workspace/.moved")).unwrap();
    v.refused(&["out", "dev", "sub"]);
    assert_eq!(files(&v.at("outside")), ["secret".to_string()].into());
}

/// Mac 分不出來的檔名：大小寫、Unicode 的組合方式。列出來並拒絕，不會蓋掉其中一個
#[test]
fn names_the_mac_cannot_keep_apart_are_listed() {
    let v = Vm::new();
    fs::create_dir(v.at("workspace/.moved/dev-back")).unwrap();
    for (a, b) in [
        ("Read.md", "read.md"),
        ("caf\u{e9}", "cafe\u{301}"),
        ("stra\u{df}e", "STRASSE"),
    ] {
        fs::write(v.at("vm").join(a), "1").unwrap();
        fs::write(v.at("vm").join(b), "2").unwrap();
        let e = v.refused(&["out", "dev", "dev-back"]);
        assert!(e.contains(a) && e.contains(b), "{e}");
        assert!(files(&v.at("workspace/.moved")).is_empty());
        fs::remove_file(v.at("vm").join(b)).unwrap();
    }
    v.ok(&["out", "dev", "dev-back"]);
}

/// 備份：沒 push 的 commit、stash、改過與未追蹤的檔案，與不在 repo 裡的檔案；已 push 的、被忽略的 (.env)、可重建的不放
#[test]
fn the_backup_keeps_what_a_push_cannot_bring_back() {
    let v = Vm::new();
    let dev = v.at("workspace/dev");
    let clean = pushed(&v, "clean");
    let repo = pushed(&v, "app");
    fs::write(repo.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "ignore"]);
    git(&repo, &["push", "-q", "origin", "HEAD:main"]);
    let mine = commit(&repo, "b.txt", "mine\n");
    git(&repo, &["checkout", "-qb", "topic"]);
    let topic = commit(&repo, "c.txt", "topic\n");
    fs::write(repo.join("a.txt"), "stash 1\n").unwrap();
    git(&repo, &["stash", "-q"]);
    fs::write(repo.join("a.txt"), "stash 2\n").unwrap();
    git(&repo, &["stash", "-q"]);
    fs::write(repo.join("a.txt"), "changed\n").unwrap();
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    git(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("new.txt"), "new\n").unwrap();
    fs::write(repo.join(".env"), "TOKEN=x\n").unwrap();
    fs::create_dir(repo.join("node_modules")).unwrap();
    fs::write(repo.join("node_modules/m.js"), "m").unwrap();
    // repo 裡還有 repo (未追蹤)，與不在 repo 裡的
    let inner = repo.join("inner");
    fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    commit(&inner, "i.txt", "i\n");
    fs::write(dev.join("CLAUDE.md"), "notes").unwrap();
    fs::create_dir_all(dev.join("scratch/node_modules")).unwrap();
    fs::write(dev.join("scratch/s.txt"), "s").unwrap();
    fs::write(dev.join("scratch/node_modules/x"), "x").unwrap();
    symlink(v.at("outside/secret"), dev.join("scratch/link")).unwrap();

    let got = v.backup();
    let want = [
        "CLAUDE.md",
        "app/.uran-stash-1.patch",
        "app/.uran-unpushed.bundle",
        "app/a.txt",
        "app/inner/.uran-unpushed.bundle",
        "app/new.txt",
        "app/staged.txt",
        "scratch/link",
        "scratch/s.txt",
    ];
    assert_eq!(files(&got), want.iter().map(|s| s.to_string()).collect());
    assert_eq!(fs::read_to_string(got.join("app/a.txt")).unwrap(), "changed\n");
    // symlink 只存指到哪裡，沒有帶出外面的內容
    let list = Command::new("tar")
        .arg("-tvzf")
        .arg(v.at("backup.tar.gz"))
        .output()
        .unwrap();
    let to = format!("scratch/link -> {}", v.at("outside/secret").display());
    assert!(String::from_utf8_lossy(&list.stdout).contains(&to), "{list:?}");
    // 由 origin 重新 clone，加上 bundle，兩個分支與最新的 stash 都回來
    let again = v.at("again");
    git(
        &v.at("outside"),
        &[
            "clone",
            "-q",
            v.at("outside/app.git").to_str().unwrap(),
            again.to_str().unwrap(),
        ],
    );
    git(
        &again,
        &[
            "fetch",
            "-q",
            got.join("app/.uran-unpushed.bundle").to_str().unwrap(),
            "+refs/*:refs/saved/*",
        ],
    );
    assert_eq!(git(&again, &["rev-parse", "refs/saved/heads/main"]), mine);
    assert_eq!(git(&again, &["rev-parse", "refs/saved/heads/topic"]), topic);
    assert_eq!(git(&again, &["show", "refs/saved/stash:a.txt"]), "stash 2");
    assert!(
        fs::read_to_string(got.join("app/.uran-stash-1.patch"))
            .unwrap()
            .contains("+stash 1")
    );
    // 備份不改 repo
    assert_eq!(git(&repo, &["stash", "list"]).lines().count(), 2);
    assert!(clean.join("a.txt").exists());
}

/// repo 的 git 設定由 Agent 寫：fsmonitor、hook、外部 diff 都不能讓備份或狀態執行別的程式；壞掉的 repo 列在清單，其他的照備份
#[test]
fn a_hostile_repo_cannot_run_programs_or_stop_the_backup() {
    let v = Vm::new();
    let repo = pushed(&v, "app");
    let evil = v.at("evil.sh");
    fs::write(&evil, format!("#!/bin/sh\ntouch {}\n", v.at("ran").display())).unwrap();
    fs::set_permissions(&evil, fs::Permissions::from_mode(0o755)).unwrap();
    let e = evil.to_str().unwrap();
    for (k, val) in [
        ("core.fsmonitor", e),
        ("core.hooksPath", v.at("outside").to_str().unwrap()),
        ("diff.external", e),
        ("diff.x.textconv", e),
        ("diff.x.command", e),
        ("pack.packObjectsHook", e),
        ("core.pager", e),
        ("filter.x.clean", e),
        ("filter.x.required", "true"),
        ("filter.a=b.c.process", e),
        ("filter.a=b.c.required", "true"),
    ] {
        git(&repo, &["config", k, val]);
    }
    commit(&repo, ".gitattributes", "*.txt diff=x\n");
    fs::write(
        repo.join(".gitattributes"),
        "*.txt diff=x filter=x\n*.md filter=a=b.c\n",
    )
    .unwrap();
    fs::write(repo.join("b.md"), "b\n").unwrap();
    for n in ["1\n", "2\n"] {
        fs::write(repo.join("a.txt"), n).unwrap();
        git(&repo, &["-c", "core.fsmonitor=false", "stash", "-q"]);
    }
    fs::write(repo.join("a.txt"), "changed\n").unwrap();
    let _ = fs::remove_file(v.at("ran"));
    let broken = v.at("workspace/dev/broken");
    fs::create_dir(&broken).unwrap();
    fs::write(broken.join(".git"), "gitdir: /nonexistent\n").unwrap();
    let got = v.backup();
    assert!(files(&got).contains("app/a.txt") && files(&got).contains("app/.uran-stash-1.patch"));
    let missed = fs::read_to_string(got.join(".uran-not-backed-up.txt")).unwrap();
    assert!(
        missed.starts_with("broken: ") && missed.lines().count() == 1,
        "{missed}"
    );
    let o = v.run(
        &["status", "dev"],
        br#"["app", "broken", "../outside", "/etc", "app/../../outside"]"#,
    );
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(
        (s["app"]["push"].as_str(), s["app"]["dirty"].as_bool()),
        (Some("diverged"), Some(true))
    );
    for bad in ["broken", "../outside", "/etc", "app/../../outside"] {
        assert_eq!(s[bad], serde_json::json!({"push": "unknown"}), "{bad}");
    }
    assert!(!v.at("ran").exists(), "a program of the repo was run");
}

/// repo 的一部分壞了：說明是哪一步，其他的照備份
#[test]
fn a_damaged_repo_still_keeps_its_working_files() {
    let v = Vm::new();
    let refs = pushed(&v, "refs");
    fs::write(refs.join(".git/refs/heads/bad"), format!("{}\n", "1".repeat(40))).unwrap();
    fs::write(refs.join("a.txt"), "changed\n").unwrap();
    let index = pushed(&v, "index");
    commit(&index, "b.txt", "mine\n");
    fs::write(index.join(".git/index"), "broken").unwrap();
    let got = v.backup();
    let has = files(&got);
    assert!(
        has.contains("refs/a.txt") && has.contains("index/.uran-unpushed.bundle"),
        "{has:?}"
    );
    let missed = fs::read_to_string(got.join(".uran-not-backed-up.txt")).unwrap();
    assert!(missed.contains("refs: commits: "), "{missed}");
    assert!(missed.contains("index: changed files: "), "{missed}");
}

/// 讀到一半變短的檔案補滿標頭寫的大小 (否則整份 tar 都壞)，並記下來
#[test]
fn a_file_that_shrinks_does_not_break_the_archive() {
    let v = Vm::new();
    let o = Command::new("python3")
        .args(["-I", "-c"])
        .arg(
            "import io, runpy, sys\n\
             w = runpy.run_path(sys.argv[1])['Whole'](io.BytesIO(b'abc'))\n\
             assert (w.read(2), w.short) == (b'ab', False)\n\
             assert (w.read(3), w.short) == (b'c\\0\\0', True)\n",
        )
        .arg(v.at("vm-files.py"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// 太大的不放，列在清單 (sparse 檔案，不真的佔空間)；其他的照備份
#[test]
fn huge_files_are_listed_instead_of_filling_the_disk() {
    let v = Vm::new();
    let dev = v.at("workspace/dev");
    fs::write(dev.join("small"), "s").unwrap();
    fs::File::create(dev.join("huge"))
        .unwrap()
        .set_len((1 << 30) + 1)
        .unwrap();
    let got = v.backup();
    assert_eq!(
        files(&got),
        [".uran-not-backed-up.txt".to_string(), "small".into()].into()
    );
    let missed = fs::read_to_string(got.join(".uran-not-backed-up.txt")).unwrap();
    assert_eq!(missed, "huge: too large (1073741825 bytes)\n");
}

/// 狀態與 alternates 同主機上的檢查
#[test]
fn status_and_alternates_of_repos() {
    let v = Vm::new();
    let repo = pushed(&v, "app");
    git(&repo, &["branch", "-q", "-M", "main"]);
    let of = |input: &str| -> serde_json::Value {
        let o = v.run(&["status", "dev"], input.as_bytes());
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let s = of(r#"["app"]"#);
    assert_eq!(
        (
            s["app"]["push"].as_str(),
            s["app"]["ahead"].as_u64(),
            s["app"]["dirty"].as_bool()
        ),
        (Some("synced"), Some(0), Some(false))
    );
    commit(&repo, "b", "b");
    commit(&repo, "c", "c");
    let s = of(r#"["app"]"#);
    assert_eq!(
        (s["app"]["push"].as_str(), s["app"]["ahead"].as_u64()),
        (Some("diverged"), Some(2))
    );
    assert!(s["app"]["bytes"].as_u64().unwrap() > 0 && s["app"]["updated_ms"].as_u64().unwrap() > 0);
    git(&repo, &["checkout", "-q", "--detach"]);
    assert_eq!(of(r#"["app"]"#)["app"]["push"], "detached");

    assert_eq!(v.ok(&["alternates", "dev"]), serde_json::json!([]));
    fs::write(repo.join(".git/objects/info/alternates"), "/mirrors/7.git/objects\n").unwrap();
    let deep = v.at("workspace/dev/x/y/bare");
    fs::create_dir_all(deep.join("objects/info")).unwrap();
    fs::write(deep.join("objects/info/alternates"), "/mirrors/8.git/objects\n").unwrap();
    assert_eq!(
        v.ok(&["alternates", "dev"]),
        serde_json::json!(["/mirrors/7.git/objects", "/mirrors/8.git/objects"])
    );
}

/// 清除快取：不跟隨 symlink，留下 Cargo registry 的資料夾，上次沒刪完的也刪
#[test]
fn clearing_the_cache_stays_inside_it() {
    let v = Vm::new();
    let c = v.at("cache");
    fs::create_dir_all(c.join("npm/_cacache")).unwrap();
    fs::write(c.join("npm/_cacache/x"), vec![1u8; 10_000]).unwrap();
    fs::create_dir_all(c.join(".deleting-old/pip")).unwrap();
    fs::write(c.join(".deleting-old/pip/y"), "y").unwrap();
    symlink(v.at("outside"), c.join("npm/link")).unwrap();
    symlink(v.at("outside"), c.join("link")).unwrap();
    assert!(v.ok(&["clear-cache"])["bytes"].as_u64().unwrap() >= 10_000);
    let left: Vec<_> = fs::read_dir(&c).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["cargo"]);
    assert!(c.join("cargo/registry").is_dir());
    assert_eq!(files(&v.at("outside")), ["secret".to_string()].into());
}

/// 沒有超過設定的大小時不刪，只回報大小
#[test]
fn a_small_cache_is_kept() {
    let v = Vm::new();
    fs::create_dir(v.at("cache/npm")).unwrap();
    fs::write(v.at("cache/npm/a"), vec![1; 100_000]).unwrap();
    symlink(v.at("outside"), v.at("cache/npm/link")).unwrap();
    fs::hard_link(v.at("cache/npm/a"), v.at("cache/npm/same")).unwrap();
    assert_eq!(v.ok(&["cache-busy"])["busy"], false);
    let mut busy = Command::new("sleep")
        .arg("60")
        .current_dir(v.at("cache/npm"))
        .spawn()
        .unwrap();
    assert_eq!(v.ok(&["cache-busy"])["busy"], true);
    busy.kill().unwrap();
    busy.wait().unwrap();
    let said = v.ok(&["clear-cache", "10000000"]);
    assert_eq!(said["bytes"], 0);
    assert!((100_000..200_000).contains(&said["left"].as_u64().unwrap()), "{said}");
    assert!(v.at("cache/npm/a").exists());
    assert!(v.ok(&["clear-cache", "50000"])["bytes"].as_u64().unwrap() >= 100_000);
    assert!(!v.at("cache/npm").exists() && v.at("outside/secret").exists());
}

/// 只刪整個都很久沒用的；使用中的、剛用過的留著，symlink 指到的外面不動 (測試的時鐘往後推了 20 天)
#[test]
fn only_unused_temporary_files_are_removed() {
    let v = Vm::new();
    let soon = std::time::SystemTime::now() + std::time::Duration::from_secs(19 * 86400);
    let put = |p: &str, recent: bool| {
        let at = v.at("tmp").join(p);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, vec![1; 5000]).unwrap();
        if recent {
            fs::File::options()
                .write(true)
                .open(&at)
                .unwrap()
                .set_modified(soon)
                .unwrap();
        }
    };
    for p in [
        "old.log",
        "old/deep/a",
        "ro/a",
        "used/a",
        "mixed/old",
        "srv/dev.py",
        "claude-1000/-w/s1/out",
        "claude-1000x/a",
    ] {
        put(p, false);
    }
    for p in ["new.log", "mixed/new", "claude-1000/-w/s2/out"] {
        put(p, true);
    }
    fs::set_permissions(v.at("tmp/ro"), fs::Permissions::from_mode(0o500)).unwrap();
    symlink(v.at("outside"), v.at("tmp/link")).unwrap();
    symlink(v.at("outside"), v.at("tmp/old/link")).unwrap();
    symlink(v.at("outside"), v.at("tmp/claude-1")).unwrap();
    symlink(v.at("outside"), v.at("tmp/claude-1000/link")).unwrap();
    // 程式的工作目錄在裡面
    let mut busy = Command::new("sleep")
        .arg("60")
        .current_dir(v.at("tmp/used"))
        .spawn()
        .unwrap();
    // Python 載入後就關檔，只剩命令列提到它
    fs::write(v.at("tmp/srv/dev.py"), "import time\ntime.sleep(60)\n").unwrap();
    let mut server = Command::new("python3")
        .arg("srv/dev.py")
        .current_dir(v.at("tmp"))
        .spawn()
        .unwrap();
    assert_eq!(v.ok(&["clean-tmp", "20"])["bytes"], 0);
    assert!(v.at("tmp/old.log").exists());
    let freed = v.ok(&["clean-tmp", "7"])["bytes"].as_u64().unwrap();
    for p in [&mut busy, &mut server] {
        p.kill().unwrap();
        p.wait().unwrap();
    }
    assert!(freed >= 5 * 5000, "{freed}");
    assert_eq!(
        files(&v.at("tmp")),
        [
            "claude-1000/-w/s2/out",
            "claude-1000/link",
            "mixed/new",
            "mixed/old",
            "new.log",
            "srv/dev.py",
            "used/a"
        ]
        .map(String::from)
        .into()
    );
    assert_eq!(files(&v.at("outside")), ["secret".to_string()].into());
}
