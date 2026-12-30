//! `runtime/agent/chromium-view.sh`：什麼時候替 Chromium 多開 DevTools 連線 (瀏覽器畫面)
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[test]
fn opens_devtools_only_for_playwright_and_only_when_the_view_is_on() {
    let t = tempfile::tempdir().unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/agent/chromium-view.sh");
    let chrome = t.path().join("chrome");
    std::os::unix::fs::symlink(script, &chrome).unwrap();
    let real = t.path().join("chrome.real");
    std::fs::write(&real, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |view: Option<&str>, args: &[&str]| {
        let mut c = Command::new("sh");
        c.arg(&chrome).args(args).env_remove("URAN_BROWSER_VIEW");
        if let Some(v) = view {
            c.env("URAN_BROWSER_VIEW", v);
        }
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim_end().to_string()
    };
    let pipe = "--remote-debugging-pipe";
    let open = "--remote-debugging-port=0 --remote-debugging-pipe a b";
    assert_eq!(run(None, &[pipe, "a b"]), open);
    assert_eq!(run(Some("1"), &[pipe, "a b"]), open);
    assert_eq!(run(Some("0"), &[pipe, "a b"]), "--remote-debugging-pipe a b");
    assert_eq!(run(None, &["--screenshot"]), "--screenshot");
}
