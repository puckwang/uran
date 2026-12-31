//! GitHub fetch 的繞過測試 (本機 file 協定的上游)：只寫出一般檔案、symlink 與 submodule 整個拒絕、
//! 其他協定拒絕、子目錄以外的檔案不寫出、輸出目錄不是空的就不寫。

use std::path::Path;
use std::process::Command;

use oberon::git::Git;
use oberon::github::{Spec, fetch};

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "protocol.file.allow=always",
        ])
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

fn write(dir: &Path, rel: &str, data: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// 上游：skills/pdf (正常)、skills/evil (含 symlink)、secrets.txt (子目錄外)
fn upstream(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    sh(dir, &["init", "-q", "-b", "main"]);
    // 同 github.com：支援 partial clone、可以用物件 id 取得
    sh(dir, &["config", "uploadpack.allowFilter", "true"]);
    sh(dir, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    write(dir, "skills/pdf/SKILL.md", "---\nname: pdf\n---\n");
    write(dir, "skills/pdf/scripts/run.sh", "#!/bin/sh\n");
    write(dir, "secrets.txt", "outside");
    write(dir, ".claude-plugin/marketplace.json", "{}");
    std::fs::create_dir_all(dir.join("skills/evil")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.join("skills/evil/passwd")).unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["update-index", "--chmod=+x", "skills/pdf/scripts/run.sh"]);
    sh(dir, &["commit", "-q", "-m", "init"]);
    sh(dir, &["rev-parse", "HEAD"])
}

fn spec(head: &str, path: &str) -> Spec {
    let s = if path.is_empty() {
        format!("o/r@{head}")
    } else {
        format!("o/r@{head}/{path}")
    };
    Spec::parse(&s).unwrap()
}

fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in walk(dir) {
        out.push(e.strip_prefix(dir).unwrap().to_string_lossy().into_owned());
    }
    out.sort();
    out
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let ft = e.file_type().unwrap();
        assert!(!ft.is_symlink(), "symlink written: {}", e.path().display());
        if ft.is_dir() {
            v.extend(walk(&e.path()));
        } else {
            v.push(e.path());
        }
    }
    v
}

#[tokio::test]
async fn fetches_only_the_subdirectory_as_regular_files() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    let head = upstream(&up);
    let url = format!("file://{}", up.display());
    let (work, out) = (tmp.path().join("work"), tmp.path().join("out"));
    std::fs::create_dir(&out).unwrap();
    let sum = fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, "skills/pdf"), &work, &out)
        .await
        .unwrap();
    assert_eq!(sum.files, 2);
    assert!(!sum.single_file);
    assert_eq!(files(&out), ["SKILL.md", "scripts/run.sh"]);
    // 其他資料夾的內容沒有下載到暫存區
    let id = |path: &str| sh(&up, &["rev-parse", &format!("{head}:{path}")]);
    let have = sh(
        &work,
        &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"],
    );
    assert!(have.contains(&id("skills/pdf/SKILL.md")) && !have.contains(&id("secrets.txt")));
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(out.join("scripts/run.sh"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
    // 路徑是單一檔案：single_file；只有一個檔案的資料夾不是
    let one = tmp.path().join("one");
    std::fs::create_dir(&one).unwrap();
    let s = fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, "secrets.txt"), &work, &one)
        .await
        .unwrap();
    assert!(s.single_file && s.files == 1);
    let dir1 = tmp.path().join("dir1");
    std::fs::create_dir(&dir1).unwrap();
    let s = fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, ".claude-plugin"), &work, &dir1)
        .await
        .unwrap();
    assert!(!s.single_file && s.files == 1);
    // 輸出目錄不是空的：拒絕
    let e = fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, "skills/pdf"), &work, &out)
        .await
        .unwrap_err();
    assert!(e.contains("empty"), "{e}");
}

#[tokio::test]
async fn symlinks_unknown_paths_and_other_protocols_are_refused_without_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    let head = upstream(&up);
    let url = format!("file://{}", up.display());
    let work = tmp.path().join("work");
    for (path, why) in [
        ("skills/evil", "symlinks"),
        ("", "symlinks"),
        ("nope", "no files"),
        ("skills/pd", "no files"),
    ] {
        let out = tmp.path().join(format!("out-{}", path.replace('/', "-")));
        std::fs::create_dir(&out).unwrap();
        let e = fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, path), &work, &out)
            .await
            .unwrap_err();
        assert!(e.contains(why), "{path}: {e}");
        assert!(files(&out).is_empty(), "{path}: nothing is written");
    }
    // 正式設定 (只允許 https) 不接受 file:// 或 http://
    for url in [url.clone(), "http://127.0.0.1:9/o/r.git".into(), "ext::sh -c id".into()] {
        let out = tmp.path().join("out-proto");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir(&out).unwrap();
        assert!(
            fetch(&Git::HTTPS, &url, &spec(&head, "skills/pdf"), &work, &out)
                .await
                .is_err(),
            "{url}"
        );
        assert!(files(&out).is_empty());
    }
    // 不存在的 commit
    let out = tmp.path().join("out-missing");
    std::fs::create_dir(&out).unwrap();
    let other = "0123456789abcdef0123456789abcdef01234567";
    assert!(
        fetch(&Git::FILE_FOR_TESTS, &url, &spec(other, "skills/pdf"), &work, &out)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn submodules_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    let head = upstream(&up);
    let sub_head = head.clone();
    sh(
        &up,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sub_head},plugins/sub"),
        ],
    );
    sh(&up, &["commit", "-q", "-m", "sub"]);
    let head = sh(&up, &["rev-parse", "HEAD"]);
    let out = tmp.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let e = fetch(
        &Git::FILE_FOR_TESTS,
        &format!("file://{}", up.display()),
        &spec(&head, "plugins"),
        &tmp.path().join("w"),
        &out,
    )
    .await
    .unwrap_err();
    assert!(e.contains("submodules"), "{e}");
    assert!(files(&out).is_empty());
}

/// 過大、只差大小寫的內容一樣整個拒絕，不寫出任何檔案；伺服器不支援 filter 時仍取得到
#[tokio::test]
async fn limits_hold_and_servers_without_filters_work() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    upstream(&up);
    write(&up, "big/ok.md", "ok");
    write(&up, "big/x.bin", &"x".repeat(8 * 1024 * 1024 + 1));
    write(&up, "case/A.md", "a");
    write(&up, "case/a.md", "b");
    sh(&up, &["add", "-A"]);
    sh(&up, &["commit", "-q", "-m", "more"]);
    let head = sh(&up, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", up.display());
    let work = tmp.path().join("work");
    for filter in ["true", "false"] {
        sh(&up, &["config", "uploadpack.allowFilter", filter]);
        for (path, why) in [("big", "larger than"), ("case", "only in case"), ("skills/pdf", "")] {
            let out = tmp.path().join(format!("{filter}-{}", path.replace('/', "-")));
            std::fs::create_dir(&out).unwrap();
            match fetch(&Git::FILE_FOR_TESTS, &url, &spec(&head, path), &work, &out).await {
                Ok(s) => assert!(why.is_empty() && s.files == 2, "{path}"),
                Err(e) => {
                    assert!(!why.is_empty() && e.contains(why), "{path}: {e}");
                    assert!(files(&out).is_empty(), "{path}");
                }
            }
        }
    }
}

/// 分支與 tag：`ls-remote` 列出 HEAD、分支、tag (annotated tag 另有 `^{}`)，解析成 commit；其他協定拒絕
#[tokio::test]
async fn ls_remote_resolves_branches_and_tags() {
    let tmp = tempfile::tempdir().unwrap();
    let up = tmp.path().join("up");
    let first = upstream(&up);
    sh(&up, &["tag", "-a", "v1", "-m", "v1"]);
    sh(&up, &["checkout", "-q", "-b", "feature/x"]);
    write(&up, "skills/pdf/SKILL.md", "changed");
    sh(&up, &["commit", "-q", "-am", "x"]);
    let second = sh(&up, &["rev-parse", "HEAD"]);
    sh(&up, &["checkout", "-q", "main"]);
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let git = Git::FILE_FOR_TESTS;
    git.init(&work).await.unwrap();
    let url = format!("file://{}", up.display());
    let refs = git.ls_remote(&work, &url).await.unwrap();
    assert!(refs.iter().any(|(_, r)| r == "refs/tags/v1^{}"), "{refs:?}");
    for (rest, sha, path) in [
        ("", &first, ""),
        ("main/skills/pdf", &first, "skills/pdf"),
        ("v1/skills", &first, "skills"),
        ("feature/x/skills/pdf", &second, "skills/pdf"),
    ] {
        assert_eq!(
            oberon::github::resolve_ref(&refs, rest).unwrap(),
            (sha.clone(), path.to_string()),
            "{rest}"
        );
    }
    // https 限定的 Git 不能讀本機 (file) 的上游
    assert!(Git::HTTPS.ls_remote(&work, &url).await.is_err());
    // 不存在的上游：錯誤 (不 panic、不等到逾時)
    assert!(git.ls_remote(&work, "file:///nonexistent/repo").await.is_err());
}
