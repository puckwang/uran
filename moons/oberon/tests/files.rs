//! 以 git 讀出 GitLab repo 的 skill 檔案 (本機 file 協定的上游)：只下載需要的內容、層數與檔案數、
//! symlink 與 submodule 整個拒絕、暫存目錄用完即刪。

use std::path::Path;
use std::process::Command;

use oberon::files::fetch;
use oberon::git::Git;

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(dir: &Path, rel: &str, data: &[u8]) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

fn commit(up: &Path) -> String {
    sh(up, &["add", "-A"]);
    sh(up, &["commit", "-q", "-m", "x"]);
    sh(up, &["rev-parse", "HEAD"])
}

/// GitLab (Gitaly) 的 upload-pack 設定：filter 與以物件 id 取得
fn upstream(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    sh(dir, &["init", "-q", "-b", "main"]);
    sh(dir, &["config", "uploadpack.allowFilter", "true"]);
    sh(dir, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
}

const DEEP: &str = "dist/codex/skills/cai-diag/references/offline/cmm/basic/cai-deployment-architecture.md";

#[tokio::test]
async fn reads_only_the_folder_at_the_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    upstream(&up);
    write(&up, DEEP, b"deep");
    write(&up, "dist/codex/skills/cai-diag/SKILL.md", b"skill");
    write(&up, "dist/codex/skills/cai-diag/\u{5716} 1.png", b"\x89PNG\xff\x00");
    write(&up, "dist/codex/skills/cai-diag/empty.txt", b"");
    write(&up, "dist/codex/skills/cai-diag/.gitattributes", b"*.md filter=evil\n");
    // 遠多於 GitLab API 一頁 (100) 與舊上限 (499)
    for i in 0..1200 {
        write(&up, &format!("many/d{}/f{i}.md", i % 7), format!("{i}").as_bytes());
    }
    let head = commit(&up);
    // 之後的 commit 不影響指定的 commit
    write(&up, DEEP, b"changed");
    commit(&up);
    let url = format!("file://{}", up.display());
    let stage = tmp.path().join("stage");
    let get = async |path: &str| fetch(&Git::FILE_FOR_TESTS, &url, None, &head, path, &stage).await;

    let got = get("dist/codex/skills").await.unwrap();
    assert!(!got.single);
    let mut files = got.files;
    files.sort();
    let want: Vec<(String, Vec<u8>)> = [
        ("cai-diag/.gitattributes", &b"*.md filter=evil\n"[..]),
        ("cai-diag/SKILL.md", b"skill"),
        ("cai-diag/empty.txt", b""),
        (
            "cai-diag/references/offline/cmm/basic/cai-deployment-architecture.md",
            b"deep",
        ),
        ("cai-diag/\u{5716} 1.png", b"\x89PNG\xff\x00"),
    ]
    .map(|(p, d)| (p.to_string(), d.to_vec()))
    .into();
    assert_eq!(files, want);
    let got = get("many").await.unwrap();
    assert_eq!(got.files.len(), 1200);
    assert!(
        got.files
            .iter()
            .all(|(p, d)| p.ends_with(&format!("/f{}.md", String::from_utf8_lossy(d))))
    );
    assert_eq!(get("").await.unwrap().files.len(), 1205);
    let got = get(DEEP).await.unwrap();
    assert!(got.single);
    assert_eq!(
        got.files,
        [("cai-deployment-architecture.md".to_string(), b"deep".to_vec())]
    );
    assert!(get("missing").await.unwrap_err().contains("no files"));
    assert_eq!(std::fs::read_dir(&stage).unwrap().count(), 0, "the stage is cleaned up");
    // 不支援 filter、不接受以物件 id 取得的伺服器：仍然取得到 (整個 commit)
    sh(&up, &["config", "uploadpack.allowFilter", "false"]);
    assert_eq!(get("many").await.unwrap().files.len(), 1200);
}

/// 只下載路徑底下的內容：其他檔案 (大) 的物件不在本機
#[tokio::test]
async fn other_contents_are_not_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    upstream(&up);
    write(&up, "s/SKILL.md", b"skill");
    write(&up, "other/big.bin", b"other");
    let head = commit(&up);
    let big = sh(&up, &["rev-parse", "HEAD:other/big.bin"]);
    let small = sh(&up, &["rev-parse", "HEAD:s/SKILL.md"]);
    let dir = tmp.path().join("p");
    std::fs::create_dir(&dir).unwrap();
    let git = Git::FILE_FOR_TESTS;
    git.init_partial(&dir, &format!("file://{}", up.display()))
        .await
        .unwrap();
    git.fetch_tree(&dir, None, &head).await.unwrap();
    git.fetch_blobs(&dir, None, &[small.clone(), small.clone()])
        .await
        .unwrap();
    let have = sh(
        &dir,
        &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"],
    );
    assert!(have.contains(&small) && !have.contains(&big), "{have}");
    for bad in [vec![], vec!["--upload-pack=x".to_string()], vec![small, "main".into()]] {
        assert!(git.fetch_blobs(&dir, None, &bad).await.is_err(), "{bad:?}");
    }
    assert!(git.fetch_tree(&dir, None, "main").await.is_err());
}

#[tokio::test]
async fn unsafe_trees_are_refused_and_leave_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    upstream(&up);
    write(&up, "ok/SKILL.md", b"x");
    write(&up, "case/A.md", b"x");
    write(&up, "case/a.md", b"y");
    write(&up, "big/x.bin", &vec![0u8; 8 * 1024 * 1024 + 1]);
    write(&up, &format!("deep/{}/x.md", vec!["d"; 32].join("/")), b"x");
    for i in 0..4097 {
        write(&up, &format!("toomany/f{i}"), b"x");
    }
    std::fs::create_dir_all(up.join("link")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", up.join("link/passwd")).unwrap();
    commit(&up);
    let id = "a".repeat(40);
    sh(
        &up,
        &["update-index", "--add", "--cacheinfo", &format!("160000,{id},sub/m")],
    );
    sh(&up, &["commit", "-q", "-m", "sub"]);
    let head = sh(&up, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", up.display());
    let stage = tmp.path().join("stage");
    for (path, why) in [
        ("link", "symlinks are not supported"),
        ("sub", "submodules are not supported"),
        ("case", "differ only in case"),
        ("big", "is larger than"),
        ("deep", "nested deeper than 32 levels"),
        ("toomany", "more than 4096 files"),
    ] {
        let e = fetch(&Git::FILE_FOR_TESTS, &url, None, &head, path, &stage)
            .await
            .unwrap_err();
        assert!(e.contains(why), "{path}: {e}");
    }
    for (git, url, sha) in [
        (&Git::HTTPS, url.as_str(), head.as_str()),
        (&Git::FILE_FOR_TESTS, "ext::sh -c id", &head),
        (&Git::FILE_FOR_TESTS, &url, &"f".repeat(40)),
        (&Git::FILE_FOR_TESTS, &url, "HEAD"),
    ] {
        assert!(fetch(git, url, None, sha, "ok", &stage).await.is_err(), "{url} {sha}");
    }
    assert_eq!(std::fs::read_dir(&stage).unwrap().count(), 0);
}
