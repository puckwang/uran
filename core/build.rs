//! 產生衛星 (repo 的 `moons/`) 原始碼的內嵌清單 (`$OUT_DIR/satellites.rs`)，由 `src/assets.rs` 引用。
//!
//! 只收 image 建置需要的檔案 (白名單)：`Containerfile`、ignore 檔、`Cargo.toml`、`Cargo.lock`、`src/`、`config/`。
//! 有 `.git` 時只收 git 追蹤 (index 中) 的檔案：未追蹤的本機檔案 (秘密、測試資料) 不會進入 binary；
//! 有 `.git` 卻無法執行 git 時中止 (fail closed)。
//! 沒有 `.git` 時 (例如 dev 容器) 改為走訪目錄。兩種情況都略過 dotfile (`.containerignore` 除外)、`.env`、`secrets`。
//! symlink 一律拒絕 (fail closed)。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

const SATELLITES: [&str; 8] = [
    "ariel", "cressida", "miranda", "oberon", "portia", "prospero", "titania", "umbriel",
];
/// repo 內的衛星目錄 (也是寫到 `~/.uran/build` 時的目錄名)
const MOONS: &str = "moons";
const FILES: [&str; 5] = [
    "Containerfile",
    ".containerignore",
    "Containerfile.dockerignore",
    "Cargo.toml",
    "Cargo.lock",
];
const DIRS: [&str; 2] = ["src", "config"];
/// titania (WebUI) 另有共用驗證 crate 與前端原始碼 (image 內建置；`node_modules`、`dist`、測試不內嵌)
const TITANIA_FILES: [&str; 6] = [
    "proto/Cargo.toml",
    "web/package.json",
    "web/package-lock.json",
    "web/index.html",
    "web/vite.config.ts",
    "web/tsconfig.json",
];
const TITANIA_DIRS: [&str; 3] = ["proto/src", "web/src", "web/public"];

fn under(rel: &str, dirs: &[&str]) -> bool {
    dirs.iter()
        .any(|d| rel.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
}

/// 衛星目錄內的相對路徑是否在白名單內。
fn whitelisted(sat: &str, rel: &str) -> bool {
    FILES.contains(&rel)
        || under(rel, &DIRS)
        || (sat == "titania" && (TITANIA_FILES.contains(&rel) || under(rel, &TITANIA_DIRS)))
}

/// 一律排除：dotfile (`.containerignore` 除外)、`.env`、`secrets`、相依套件與建置產物。
fn excluded(rel: &str) -> bool {
    rel.split('/').any(|part| {
        (part.starts_with('.') && part != ".containerignore")
            || matches!(part, ".env" | "secrets" | "node_modules" | "dist" | "target")
    })
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        // 相依套件與建置產物 (含 node_modules/.bin 的 symlink) 不走訪
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if matches!(name, "node_modules" | "dist" | "target") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&p).unwrap();
        assert!(
            !meta.file_type().is_symlink(),
            "symlink is not allowed: {}",
            p.display()
        );
        let rel = p
            .strip_prefix(base)
            .unwrap()
            .to_str()
            .expect("non UTF-8 path")
            .to_string();
        if meta.is_dir() {
            walk(base, &p, out);
        } else {
            out.push(rel);
        }
    }
}

/// git 追蹤的檔案 (相對於衛星目錄)；沒有 `.git` 時為 `None`，有 `.git` 卻無法執行 git 時中止。
fn tracked(repo: &Path, sat: &str) -> Option<Vec<String>> {
    if !repo.join(".git").exists() {
        return None;
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["ls-files", "-z", "--cached", "--"])
        .arg(format!("{MOONS}/{sat}"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .expect("git ls-files failed; install git or build outside the repository checkout");
    let prefix = format!("{MOONS}/{sat}/");
    Some(
        String::from_utf8(out.stdout)
            .expect("non UTF-8 path")
            .split('\0')
            .filter_map(|p| p.strip_prefix(&prefix).map(str::to_string))
            .collect(),
    )
}

/// 只監看存在的路徑：監看不存在的檔案時 cargo 每次都重新建置。之後新增的檔案要 git add 才收，由 index 觸發
fn watch(p: &Path) {
    if p.exists() {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}

/// index 的位置 (worktree 的 `.git` 是檔案，index 在別處)
fn git_index(repo: &Path) -> Option<PathBuf> {
    if !repo.join(".git").exists() {
        return None;
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--git-path", "index"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(repo.join(String::from_utf8(out.stdout).ok()?.trim_end_matches('\n')))
}

fn main() {
    // crate 在 repo 的 core/，衛星在 repo 的 moons/
    let repo = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .expect("core/ has a parent")
        .to_path_buf();
    let mut files: Vec<PathBuf> = Vec::new();
    for sat in SATELLITES {
        let base = repo.join(MOONS).join(sat);
        let mut rels = tracked(&repo, sat).unwrap_or_else(|| {
            let mut rels = Vec::new();
            walk(&base, &base, &mut rels);
            rels
        });
        // git 追蹤的檔案也套用排除：不小心 commit 的 `.env` 不會進入 binary
        rels.retain(|r| whitelisted(sat, r) && !excluded(r));
        rels.sort();
        assert!(
            rels.iter().any(|r| r == "Containerfile"),
            "{sat}: missing Containerfile"
        );
        for rel in rels {
            let p = base.join(&rel);
            let meta = std::fs::symlink_metadata(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            assert!(meta.file_type().is_file(), "not a regular file: {}", p.display());
            files.push(p);
        }
        // 只監看白名單路徑：衛星的 target/ 等變動不觸發重建
        for f in FILES.iter().chain(DIRS.iter()) {
            watch(&base.join(f));
        }
        if sat == "titania" {
            for f in TITANIA_FILES.iter().chain(TITANIA_DIRS.iter()) {
                watch(&base.join(f));
            }
        }
    }
    // git add／rm 改變追蹤清單
    if let Some(index) = git_index(&repo) {
        watch(&index);
    }

    let mut code = String::new();
    writeln!(
        code,
        "pub const SATELLITES: [&str; {}] = {:?};\n",
        SATELLITES.len(),
        SATELLITES
    )
    .unwrap();
    code.push_str("pub const SATELLITE_FILES: &[Asset] = &[\n");
    for p in &files {
        let rel = p.strip_prefix(&repo).unwrap().to_str().expect("non UTF-8 path");
        let abs = p.to_str().expect("non UTF-8 path");
        assert!(!abs.contains(['"', '\\', '\n']), "unsupported path: {abs}");
        #[cfg(unix)]
        let exec = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p).unwrap().permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let exec = false;
        writeln!(code, "    (\"{rel}\", include_bytes!(\"{abs}\"), {exec}),").unwrap();
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("satellites.rs");
    std::fs::write(out, code).unwrap();
}
