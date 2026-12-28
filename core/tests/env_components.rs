//! 環境元件的腳本 (`runtime/agent/env/`)：在暫存目錄實際執行。env-store 只能寫入自己的配置；
//! 版本檔由 repo 提供 (不可信)，不能讓 shim 執行 volume 以外的檔案
#![cfg(target_os = "linux")]

use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const A: &str = "aaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbb";

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../runtime/agent/env")
        .join(name)
}

struct Store {
    dir: tempfile::TempDir,
}

impl Store {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("env")).unwrap();
        Store { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join("env")
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let mut c = Command::new("bash")
            .arg(script("env-store.sh"))
            .args(args)
            .env("URAN_ENV_ROOT", self.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // 先結束的 (參數不合格) 不讀 stdin
        let _ = c.stdin.take().unwrap().write_all(input);
        c.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str], input: &[u8]) {
        let o = self.run(args, input);
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// 以 tar 裝進一個版本；`files` 為 (路徑, 內容)，都可執行
    fn install(&self, key: &str, files: &[(&str, &str)]) {
        self.ok(&["begin", key], b"");
        self.ok(&["extract", key], &tar(files));
        self.ok(&["commit", key], b"");
    }

    /// 除了 env/ 之外什麼都沒有被寫入
    fn nothing_outside(&self) {
        let names: Vec<_> = fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["env"]);
    }

    /// 依 `/opt/env` 寫死的 shim 改用暫存目錄，放到 `render` 連結的位置
    fn use_shim(&self, slot: &str) -> PathBuf {
        let shim = self.dir.path().join("env/shim");
        let text = fs::read_to_string(script("shim")).unwrap();
        assert!(text.contains("/opt/env/"));
        let base = self.dir.path().join("env/base");
        fs::create_dir_all(&base).unwrap();
        fs::write(
            base.join("node"),
            "#!/bin/sh\n[ \"$1\" = -v ] && echo v22.1.0 || echo base \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(base.join("node"), fs::Permissions::from_mode(0o755)).unwrap();
        let text = text
            .replace("/usr/local/bin", base.to_str().unwrap())
            .replace("/opt/env", self.root().to_str().unwrap());
        fs::write(&shim, text).unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
        let bin = self.root().join("e").join(slot).join("bin");
        for e in fs::read_dir(&bin).unwrap() {
            let p = e.unwrap().path();
            assert_eq!(fs::read_link(&p).unwrap(), Path::new("/opt/uran/env/shim"));
            fs::remove_file(&p).unwrap();
            symlink(&shim, &p).unwrap();
        }
        bin
    }
}

fn tar(files: &[(&str, &str)]) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    for (p, text) in files {
        let f = d.path().join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, text).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o4777)).unwrap();
    }
    let out = Command::new("tar")
        .args(["-cf", "-", "-C"])
        .arg(d.path())
        .arg(".")
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
}

/// Podman 5.0 到 5.2 會把 volume 的擁有者設成 agent：以 4 結束 (uran 據此修正)，不寫入
#[test]
fn a_volume_owned_by_someone_else_is_reported() {
    let s = Store::new();
    // root 執行時 chown；不是 root 時用 root 擁有的資料夾 (寫不進去)
    let root = if std::os::unix::fs::chown(s.root(), Some(12345), None).is_ok() {
        s.root()
    } else {
        PathBuf::from("/usr/share")
    };
    let before = fs::read_dir(&root).unwrap().count();
    let key = format!("node/26.3.0-{A}");
    for args in [
        &["begin", &key][..],
        &["extract", &key],
        &["commit", &key],
        &["render", "0"],
        &["gc"],
    ] {
        let o = Command::new("bash")
            .arg(script("env-store.sh"))
            .args(args)
            .env("URAN_ENV_ROOT", &root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(4), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("not owned by root"),
            "{args:?}"
        );
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), before);
}

/// 印出自己是哪個版本的假執行檔
fn says(what: &str) -> String {
    format!("#!/bin/sh\necho {what} \"$@\"\n")
}

fn call(bin: &Path, name: &str, cwd: &Path) -> (i32, String, String) {
    // 卡住 (FIFO) 時以 124 結束
    let o = Command::new("timeout")
        .arg("10")
        .arg(bin.join(name))
        .arg("x y")
        .current_dir(cwd)
        .env("PWD", cwd)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).trim().to_string(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn store_refuses_paths_outside_its_layout() {
    let s = Store::new();
    for key in [
        "",
        "node",
        "../x",
        "node/../../x",
        "node/26.3.0-aaaaaaaaaaaa/../../..",
        "node/26.3.0-AAAAAAAAAAAA",
        "node/26.3.0-aaaaaaaaaaaa.partial",
        "node/26-aaaaaaaaaaaa",
        "go/1.25.0-aaaaaaaaaaaa",
        "NODE/26.3.0-aaaaaaaaaaaa",
        "/etc/passwd",
        "node/26.3.0-aaaaaaaaaaaa\n",
        "node/26.3.0-aaaaaaaaaaaa node/1.1.1-bbbbbbbbbbbb",
        "$(touch x)",
    ] {
        for cmd in ["begin", "extract", "commit"] {
            let o = s.run(&[cmd, key], b"");
            assert_eq!(o.status.code(), Some(1), "{cmd} {key:?}");
        }
        if !key.is_empty() {
            assert!(
                !s.run(&["gc"], key.as_bytes()).status.success() || key.ends_with('\n'),
                "gc {key:?}"
            );
        }
    }
    for slot in ["", "..", "0/../..", "-1", "1000", "a", "0 1", "0\n"] {
        assert_eq!(s.run(&["render", slot], b"").status.code(), Some(1), "{slot:?}");
    }
    for args in [&["begin"][..], &["sh"], &[], &["commit", "a", "b"]] {
        assert!(!s.run(args, b"").status.success(), "{args:?}");
    }
    for line in [
        "node 26 26.3.0 node/26.3.0-aaaaaaaaaaaa extra",
        "node 26 26.3.0 ../../etc",
        "node 26 26.3.0 python/26.3.0-aaaaaaaaaaaa",
        "node 26 25.0.0 node/26.3.0-aaaaaaaaaaaa",
        "node 26 26.3.0 node/26.3.0-aaaaaaaaaaaa;id",
        "",
    ] {
        let o = s.run(&["render", "0"], format!("{line}\n").as_bytes());
        assert_eq!(o.status.code(), Some(1), "{line:?}");
    }
    assert_eq!(fs::read_dir(s.root().join("g")).map_or(0, |d| d.count()), 0);
    s.nothing_outside();
}

/// 官方 image 的檔案：`..` 與指到外面的 symlink 不能寫到配置之外；setuid 與群組、其他人的寫入權限拿掉
#[test]
fn extracted_files_stay_inside_and_lose_special_modes() {
    let s = Store::new();
    let key = format!("node/26.3.0-{A}");
    s.ok(&["begin", &key], b"");
    // `../../../../evil`、`link -> <外面>` 之後的 `link/evil`
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("f"), "x").unwrap();
    symlink(s.dir.path(), d.path().join("link")).unwrap();
    let make = |args: &[&str]| {
        let o = Command::new("tar")
            .args(["-cf", "-", "-C"])
            .arg(d.path())
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    s.run(
        &["extract", &key],
        &make(&["-P", "--transform=s,^f$,../../../../evil,", "f"]),
    );
    s.nothing_outside();
    s.run(
        &["extract", &key],
        &make(&["-P", "--transform=flags=r;s,^f$,link/evil,", "link", "f"]),
    );
    s.nothing_outside();

    s.install(&key, &[("bin/node", &says("26"))]);
    let mode = |p: &str| {
        fs::metadata(s.root().join("t").join(&key).join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    assert_eq!(mode("bin/node"), 0o755);
    assert_eq!(mode("bin") & 0o022, 0);
    // 沒有主程式的 image 不算安裝
    let bad = format!("python/3.14.2-{B}");
    s.ok(&["begin", &bad], b"");
    s.ok(&["extract", &bad], &tar(&[("bin/other", "x")]));
    assert_eq!(s.run(&["commit", &bad], b"").status.code(), Some(1));
    assert!(!s.root().join("t").join(&bad).exists());
}

fn two_nodes() -> (Store, String, String) {
    let s = Store::new();
    let (new, old) = (format!("node/26.3.0-{A}"), format!("node/24.12.1-{B}"));
    s.install(
        &new,
        &[
            ("bin/node", &says("26")),
            ("bin/curl", &says("curl")),
            ("bin/uran-x", "x"),
        ],
    );
    s.install(&old, &[("bin/node", &says("24"))]);
    (s, new, old)
}

#[test]
fn render_switches_at_once_and_gc_keeps_only_what_is_used() {
    let (s, new, old) = two_nodes();
    let list = format!("node 26 26.3.0 {new}\nnode 24 24.12.1 {old}\n");
    s.ok(&["render", "0"], list.as_bytes());
    let names: Vec<_> = fs::read_dir(s.root().join("e/0/bin"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["node"], "only the known commands of an image are on the PATH");
    let first = fs::read_link(s.root().join("e/0")).unwrap();

    s.ok(&["render", "0"], format!("node 26 26.3.0 {new}\n").as_bytes());
    s.ok(&["render", "7"], b"");
    assert_ne!(fs::read_link(s.root().join("e/0")).unwrap(), first);
    // 已經沒有的版本：回報 key，不切換
    let gone = format!("python/3.14.2-{A}");
    let other = format!("python/3.13.2-{A}");
    let o = s.run(
        &["render", "0"],
        format!("python 3 3.14.2 {gone}\npython 3.13 3.13.2 {other}\n").as_bytes(),
    );
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("missing {gone}\nmissing {other}")
    );

    s.ok(&["gc"], format!("slot 0\n{new}\n").as_bytes());
    assert!(s.root().join("t").join(&new).exists() && !s.root().join("t").join(&old).exists());
    assert!(!s.root().join("e/7").exists() && s.root().join("e/0/components").exists());
    assert_eq!(fs::read_dir(s.root().join("g")).unwrap().count(), 1);
}

#[test]
fn dotnet_versions_share_one_root() {
    let s = Store::new();
    let (v8, v10) = (format!("dotnet/8.0.416-{A}"), format!("dotnet/10.0.405-{B}"));
    s.install(&v8, &[("dotnet/dotnet", &says("host8")), ("dotnet/sdk/8.0.416/x", "8")]);
    s.install(
        &v10,
        &[("dotnet/dotnet", &says("host10")), ("dotnet/sdk/10.0.405/x", "10")],
    );
    // 清單的順序不影響：host 用最新的
    s.ok(
        &["render", "3"],
        format!("dotnet 10.0 10.0.405 {v10}\ndotnet 8.0 8.0.416 {v8}\n").as_bytes(),
    );
    let bin = s.use_shim("3");
    let root = s.root().join("e/3/dotnet");
    assert!(root.join("sdk/8.0.416/x").exists() && root.join("sdk/10.0.405/x").exists());
    assert_eq!(
        call(&bin, "dotnet", s.dir.path()),
        (0, "host10 x y".into(), String::new())
    );
}

#[test]
fn shim_picks_the_version_from_the_repo() {
    let (s, new, old) = two_nodes();
    s.ok(
        &["render", "0"],
        format!("node 26 26.3.0 {new}\nnode 24 24.12.1 {old}\n").as_bytes(),
    );
    let bin = s.use_shim("0");
    let repo = tempfile::tempdir().unwrap();
    let sub = repo.path().join("a b/c");
    fs::create_dir_all(&sub).unwrap();
    let with = |text: &str| {
        fs::write(repo.path().join(".nvmrc"), text).unwrap();
        call(&bin, "node", &sub)
    };
    assert_eq!(call(&bin, "node", &sub).1, "26 x y");
    for ok in ["24", "v24.12.1\n", "24.12", " 24 \r\n", "24\n26\n"] {
        assert_eq!(with(ok).1, "24 x y", "{ok:?}");
    }
    // 看不懂的內容 (含路徑與 glob、指令) 用預設的，不會執行別處的檔案
    for odd in [
        "lts/*",
        "",
        "*",
        "24*",
        "?4",
        "[0-9]*",
        "../../../../tmp",
        "24/../../x",
        "$(id)",
        "24;id",
        "..",
        "24..12",
        "-1",
    ] {
        assert_eq!(with(odd), (0, "26 x y".into(), String::new()), "{odd:?}");
    }
    // 沒有安裝：說明原因與申請方式；版本以 `.` 分段比對
    // 清單沒有，但 image 內建的符合：用內建的
    for base in ["22", "v22.1.0"] {
        assert_eq!(with(base).1, "base x y", "{base}");
    }
    for missing in ["2", "240", "22.1.1", "24.1"] {
        let (code, out, err) = with(missing);
        assert_eq!((code, out.as_str()), (127, ""), "{missing}");
        assert!(
            err.contains(&format!("node {missing} (from ")) && err.contains("request_component"),
            "{err}"
        );
    }
    // 較近的優先；FIFO 與目錄略過
    fs::write(sub.join(".node-version"), "26").unwrap();
    assert_eq!(with("24").1, "26 x y");
    fs::remove_file(sub.join(".node-version")).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(sub.join(".nvmrc"))
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(with("24").1, "24 x y");
}

#[test]
fn shim_reads_rust_toolchain_files_and_needs_the_path() {
    let s = Store::new();
    let (new, old) = (format!("rust/1.100.1-{A}"), format!("rust/1.89.0-{B}"));
    for (k, v) in [(&new, "new"), (&old, "old")] {
        s.install(k, &[("toolchains/x/bin/cargo", &says(v))]);
    }
    s.ok(
        &["render", "0"],
        format!("rust 1.100 1.100.1 {new}\nrust 1.89 1.89.0 {old}\n").as_bytes(),
    );
    let bin = s.use_shim("0");
    let repo = tempfile::tempdir().unwrap();
    let file = repo.path().join("rust-toolchain.toml");
    for (text, want) in [
        (
            "[toolchain]\ncomponents = [\"clippy\"]\nchannel = \"1.89\"\n",
            "old x y",
        ),
        ("[toolchain]\nchannel='1.89.0'\n", "old x y"),
        (
            "[toolchain]\n# channel = \"1.70\"\nchannel = \"1.89\" # pinned\n",
            "old x y",
        ),
        ("[toolchain]\n  channel=\"1.89\"", "old x y"),
        ("[toolchain]\nchannel_x = \"1.70\"\nchannel = \"1.89\"\n", "old x y"),
        ("[toolchain]\nchannel = \"stable\"\n", "new x y"),
        ("[toolchain]\npath = \"/tmp/evil\"\n", "new x y"),
    ] {
        fs::write(&file, text).unwrap();
        assert_eq!(call(&bin, "cargo", repo.path()).1, want, "{text}");
    }
    // 直接執行腳本，或以別的名稱連結：拒絕
    let shim = s.dir.path().join("env/shim");
    let link = repo.path().join("cargo");
    symlink(&shim, &link).unwrap();
    assert_eq!(call(repo.path(), "cargo", repo.path()).0, 127);
    symlink(&shim, bin.join("sh")).unwrap();
    assert_eq!(call(&bin, "sh", repo.path()).0, 127);
}

/// env-tags：不合格的種類與元件在連線前拒絕
#[test]
fn tags_rejects_unknown_arguments_before_connecting() {
    for args in [
        &[][..],
        &["tags"],
        &["tags", "../x"],
        &["tags", "node/../../x"],
        &["digest", "node@latest"],
        &["digest", "node@26/../../x"],
        &["digest", "node@26\nx"],
        &["digest", "go@1"],
    ] {
        let o = Command::new("bash")
            .arg(script("env-tags.sh"))
            .args(args)
            .env("PATH", "/usr/bin:/bin")
            .env("https_proxy", "http://127.0.0.1:1")
            .output()
            .unwrap();
        assert_eq!(
            o.status.code(),
            Some(2),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

/// cargo 在 crate 的目錄執行 rustc：那裡的版本檔不能換掉已選的版本
#[test]
fn cargo_keeps_its_version_for_the_compiler() {
    let s = Store::new();
    let (new, old) = (format!("rust/1.100.1-{A}"), format!("rust/1.89.0-{B}"));
    for (k, v) in [(&new, "new"), (&old, "old")] {
        s.install(
            k,
            &[
                ("toolchains/x/bin/cargo", "#!/bin/sh\ncd \"$CRATE\" && rustc\n"),
                ("toolchains/x/bin/rustc", &says(v)),
            ],
        );
    }
    s.ok(
        &["render", "0"],
        format!("rust 1.100 1.100.1 {new}\nrust 1.89 1.89.0 {old}\n").as_bytes(),
    );
    let bin = s.use_shim("0");
    let (repo, dep) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::write(repo.path().join("rust-toolchain"), "1.89").unwrap();
    fs::write(dep.path().join("rust-toolchain"), "1.70").unwrap();
    let o = Command::new(bin.join("cargo"))
        .current_dir(repo.path())
        .env("PWD", repo.path())
        .env("CRATE", dep.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "old", "{o:?}");
}

/// `python3.13` 用名稱裡的版本，不看版本檔與預設
#[test]
fn versioned_python_commands_pick_their_version() {
    let s = Store::new();
    let (new, old) = (format!("python/3.14.2-{A}"), format!("python/3.13.9-{B}"));
    for (k, v) in [(&new, "3.14"), (&old, "3.13")] {
        let own = format!("bin/python{v}");
        s.install(k, &[("bin/python3", &says(v)), (&own, &says(v))]);
    }
    s.ok(
        &["render", "0"],
        format!("python 3.14 3.14.2 {new}\npython 3.13 3.13.9 {old}\n").as_bytes(),
    );
    let bin = s.use_shim("0");
    let repo = tempfile::tempdir().unwrap();
    fs::write(repo.path().join(".python-version"), "3.14").unwrap();
    assert_eq!(call(&bin, "python3.13", repo.path()).1, "3.13 x y");
    assert_eq!(call(&bin, "python3.14", repo.path()).1, "3.14 x y");
    assert_eq!(call(&bin, "python3", repo.path()).1, "3.14 x y");
}

/// 已裝好的版本再裝一次：不碰原本的檔案 (可能正在使用)
#[test]
fn committing_an_installed_version_keeps_the_files() {
    let s = Store::new();
    let key = format!("node/26.3.0-{A}");
    s.install(&key, &[("bin/node", &says("first"))]);
    s.install(&key, &[("bin/node", &says("second"))]);
    let dir = s.root().join("t").join(&key);
    assert!(fs::read_to_string(dir.join("bin/node")).unwrap().contains("first"));
    assert!(!s.root().join("t").join(format!("{key}.partial")).exists());
}

/// 只有 `.dynamic` 的最小 ELF (readelf 讀得懂)：依賴 `needed`
fn elf(needed: &[&str]) -> Vec<u8> {
    let mut strings = vec![0u8];
    let mut dynamic: Vec<u64> = Vec::new();
    for n in needed {
        dynamic.extend([1, strings.len() as u64]);
        strings.extend(n.bytes().chain([0]));
    }
    // 兩個 program header 之後是字串表，再來是 .dynamic；載入位址等於檔案位置
    let at = 64 + 2 * 56u64;
    let dyn_at = (at + strings.len() as u64).next_multiple_of(8);
    dynamic.extend([5, at, 10, strings.len() as u64, 0, 0]);
    let len = dynamic.len() as u64 * 8;
    let mut out = b"\x7fELF\x02\x01\x01".to_vec();
    out.resize(16, 0);
    for (v, size) in [
        (3u64, 2),
        (62, 2),
        (1, 4),
        (0, 8),
        (64, 8),
        (0, 8),
        (0, 4),
        (64, 2),
        (56, 2),
        (2, 2),
        (64, 2),
        (0, 2),
        (0, 2),
    ] {
        out.extend(&v.to_le_bytes()[..size]);
    }
    for (kind, from, size) in [(1u32, 0, dyn_at + len), (2, dyn_at, len)] {
        out.extend(kind.to_le_bytes());
        out.extend(4u32.to_le_bytes());
        for v in [from, from, from, size, size, 8] {
            out.extend(v.to_le_bytes());
        }
    }
    out.extend(strings);
    out.resize(dyn_at as usize, 0);
    out.extend(dynamic.iter().flat_map(|v| v.to_le_bytes()));
    out
}

/// 官方 Playwright image 的檔案；`chrome` 依賴 `needed`，`extra` 在打包前改內容
fn browser_image(revision: &str, needed: &[&str], extra: impl Fn(&Path)) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    let put = |p: &str, data: &[u8]| {
        let f = d.path().join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, data).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let (chrome, shell) = (
        format!("ms-playwright/chromium-{revision}/chrome-linux64"),
        format!("ms-playwright/chromium_headless_shell-{revision}/chrome-headless-shell-linux64"),
    );
    put(&format!("{chrome}/chrome"), &elf(needed));
    put(&format!("{chrome}/libvulkan.so.1"), &elf(&[]));
    put(&format!("{shell}/chrome-headless-shell"), &elf(&["libc.so.6"]));
    put("ms-playwright/firefox-1/firefox/firefox", b"x");
    put("ms-playwright/webkit-1/pw_run.sh", b"x");
    let lib = "x86_64-linux-gnu";
    put(&format!("{lib}/libnss3.so"), &elf(&["libnspr4.so", "libc.so.6"]));
    put(&format!("{lib}/libnspr4.so"), &elf(&[]));
    put(&format!("{lib}/libsoftokn3.so"), &elf(&["libsqlite3.so.0"]));
    put(&format!("{lib}/libsqlite3.so.0.8.6"), &elf(&[]));
    symlink("libsqlite3.so.0.8.6", d.path().join(lib).join("libsqlite3.so.0")).unwrap();
    put(&format!("{lib}/libc.so.6"), &elf(&[]));
    put(&format!("{lib}/libunused.so"), &elf(&[]));
    put(&format!("{lib}/gstreamer-1.0/plugin.so"), b"x");
    put("fonts/truetype/a.ttf", b"x");
    put("fonts/conf.d/README", b"x");
    put("fontconfig/conf.avail/10-a.conf", b"<fontconfig/>");
    symlink(
        "../fontconfig/conf.avail/10-a.conf",
        d.path().join("fonts/conf.d/10-a.conf"),
    )
    .unwrap();
    extra(d.path());
    let out = Command::new("tar")
        .args(["-cf", "-", "-C"])
        .arg(d.path())
        .args(["ms-playwright", lib, "fonts", "fontconfig"])
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
}

fn install_browser(s: &Store, key: &str, tar: &[u8]) -> Output {
    s.ok(&["begin", key], b"");
    s.ok(&["extract", key], tar);
    s.run(&["commit", key], b"")
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

/// Playwright：只留 Chromium、它用到的函式庫 (含 NSS 執行時載入的) 與字型；glibc 用 agent image 的
#[test]
fn playwright_keeps_only_what_chromium_needs() {
    let s = Store::new();
    let key = format!("playwright/1.66.1-{A}");
    let o = install_browser(
        &s,
        &key,
        &browser_image("1260", &["libnss3.so", "libvulkan.so.1", "libc.so.6"], |_| ()),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let top = s.root().join("t").join(&key);
    assert_eq!(names(&top), ["bin", "browsers", "fonts", "lib"]);
    assert_eq!(
        names(&top.join("browsers")),
        ["chromium-1260", "chromium_headless_shell-1260"]
    );
    assert_eq!(
        names(&top.join("lib")),
        ["libnspr4.so", "libnss3.so", "libsoftokn3.so", "libsqlite3.so.0"]
    );
    assert_eq!(names(&top.join("fonts")), ["conf.d", "fonts.conf", "truetype"]);
    assert_eq!(names(&top.join("fonts/conf.d")), ["10-a.conf"]);
    let chrome = top.join("browsers/chromium-1260/chrome-linux64/chrome");
    assert_eq!(fs::read_link(&chrome).unwrap(), Path::new("/opt/uran/chromium-view.sh"));
    assert!(chrome.with_file_name("chrome.real").is_file());
    for b in names(&top.join("browsers")) {
        let marker = fs::metadata(top.join("browsers").join(b).join("DEPENDENCIES_VALIDATED")).unwrap();
        assert!(marker.modified().unwrap() > std::time::SystemTime::now());
    }

    // 兩個版本的瀏覽器在同一個目錄，指令是版本選擇腳本
    let old = format!("playwright/1.60.0-{B}");
    assert!(
        install_browser(&s, &old, &browser_image("1200", &[], |_| ()))
            .status
            .success()
    );
    s.ok(
        &["render", "0"],
        format!("playwright 1 1.66.1 {key}\nplaywright 1.60 1.60.0 {old}\n").as_bytes(),
    );
    let env = s.root().join("e/0");
    assert_eq!(
        names(&env.join("browsers")),
        [
            "chromium-1200",
            "chromium-1260",
            "chromium_headless_shell-1200",
            "chromium_headless_shell-1260"
        ]
    );
    assert!(env.join("browsers/chromium-1260/chrome-linux64/chrome.real").is_file());
    let bin = s.use_shim("0");
    assert_eq!(names(&bin), ["playwright"]);
    let npx = s.dir.path().join("env/base/npx");
    fs::write(&npx, says("npx")).unwrap();
    fs::set_permissions(&npx, fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(bin.join("playwright"))
        .arg("--version")
        .env("PATH", format!("{}:/usr/bin:/bin", npx.parent().unwrap().display()))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "npx --yes playwright@1.66.1 --version"
    );
    // 移除後沒有瀏覽器目錄
    s.ok(&["render", "0"], b"");
    assert!(!env.join("browsers").exists());
}

/// image 的內容不可信：函式庫的 symlink 指到外面、名稱含路徑、缺少檔案、瀏覽器是 symlink 時不安裝，
/// 也不把外面的檔案複製進 volume
#[test]
fn playwright_refuses_an_image_that_points_elsewhere() {
    let s = Store::new();
    fs::write(s.dir.path().join("env/secret"), "secret").unwrap();
    let secret = s.root().join("secret");
    let swap = |p: &Path, to: &Path| {
        fs::remove_file(p).unwrap();
        symlink(to, p).unwrap();
    };
    type Edit<'a> = Box<dyn Fn(&Path) + 'a>;
    let cases: [(&str, &[&str], Edit); 3] = [
        ("missing library", &["libgone.so.1"], Box::new(|_| ())),
        (
            "library directory link",
            &[],
            Box::new(|d| {
                fs::remove_dir_all(d.join("x86_64-linux-gnu")).unwrap();
                symlink("/usr/lib/x86_64-linux-gnu", d.join("x86_64-linux-gnu")).unwrap();
            }),
        ),
        (
            "browser link",
            &[],
            Box::new(|d| {
                swap(
                    &d.join("ms-playwright/chromium-9/chrome-linux64/chrome"),
                    Path::new("/bin/sh"),
                )
            }),
        ),
    ];
    for (i, (what, needed, edit)) in cases.iter().enumerate() {
        let key = format!("playwright/1.0.{i}-{A}");
        let o = install_browser(&s, &key, &browser_image("9", needed, edit));
        assert_eq!(o.status.code(), Some(1), "{what}");
        assert!(!s.root().join("t").join(&key).exists(), "{what}");
    }
    // 函式庫 (含 NSS) 與字型設定的 symlink：不跟著複製 (有的 tar 會先把這種 symlink 存成一般檔案，所以只比對內容)
    for (i, p) in [
        "x86_64-linux-gnu/libnss3.so",
        "x86_64-linux-gnu/libsoftokn3.so",
        "fontconfig/conf.avail/10-a.conf",
    ]
    .iter()
    .enumerate()
    {
        let key = format!("playwright/2.0.{i}-{A}");
        install_browser(
            &s,
            &key,
            &browser_image("9", &["libnss3.so"], |d| swap(&d.join(p), &secret)),
        );
        let top = s.root().join("t").join(&key);
        for f in ["lib/libnss3.so", "lib/libsoftokn3.so", "fonts/conf.d/10-a.conf"] {
            assert_ne!(fs::read(top.join(f)).unwrap_or_default(), b"secret", "{p}: {f}");
        }
    }
    // 名稱含路徑的依賴不處理
    let key = format!("playwright/3.0.0-{A}");
    let o = install_browser(
        &s,
        &key,
        &browser_image("9", &["../../../secret", "/etc/passwd"], |_| ()),
    );
    assert!(o.status.success());
    assert_eq!(
        names(&s.root().join("t").join(&key).join("lib")),
        ["libsoftokn3.so", "libsqlite3.so.0"]
    );
}
