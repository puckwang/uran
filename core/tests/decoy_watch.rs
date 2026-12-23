//! 誘餌檔 watcher (`runtime/config/hooks/decoy-watch.py`，daemon 以 root 在 agent 容器內執行) 的繞過測試：
//! 路徑檢查 (穿越、受保護的掛載點、編碼變形、非 ASCII、長度、型別混淆)、建立誘餌時的目錄與 symlink 檢查、
//! 不合格的請求與非 root 執行時拒絕。以 `python3 -I` 載入腳本的函式逐項檢查 (不需要容器)。
//! 需要 root 的案例 (root 擁有的目錄、成功建立、O_NOFOLLOW) 只在以 root 執行時跑，其餘一律執行。

use std::path::PathBuf;
use std::process::Command;

mod common;

fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime/config/hooks/decoy-watch.py")
}

/// 以 `python3 -I` 執行 `code` (`w` 為載入的腳本模組)，回傳 stdout；失敗時 panic 並附 stderr
fn py(code: &str) -> String {
    let driver = format!(
        "import importlib.util, json, os, sys, tempfile\n\
         sys.dont_write_bytecode = True\n\
         spec = importlib.util.spec_from_file_location('w', sys.argv[1])\n\
         w = importlib.util.module_from_spec(spec)\n\
         spec.loader.exec_module(w)\n\
         {code}\n"
    );
    let out = Command::new("python3")
        .args(["-I", "-c", &driver])
        .arg(script())
        .output()
        .expect("python3 is required to test the decoy watcher");
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// 以 root 執行；不是時略過需要 root 的案例 (`URAN_REQUIRE_ROOT_TESTS=1` 時失敗)
fn is_root() -> bool {
    let root = py("print(os.geteuid() == 0)").trim() == "True";
    if !root {
        common::skip("URAN_REQUIRE_ROOT_TESTS", "not running as root");
    }
    root
}

#[test]
fn paths_outside_root_owned_locations_are_refused() {
    // 每個案例：(Python 運算式, 是否接受)
    let cases = [
        ("'/opt/backup/.env'", true),
        ("'/srv/deploy/.aws/credentials'", true),
        ("'/var/backups/docker-config.json'", true),
        // 穿越、相對路徑
        ("'/opt/../workspace/x'", false),
        ("'/opt/backup/..'", false),
        ("'opt/backup/.env'", false),
        ("'/'", false),
        // agent 可寫或與主機共用的掛載點、虛擬檔案系統
        ("'/workspace/main/.env'", false),
        ("'/workspaces/x'", false),
        // agent home 只接受 /home/agent/ 底下 (plant_home 另以 dirfd 建立)
        ("'/home/agent/.ssh/id_rsa'", true),
        ("'/home/agent'", false),
        ("'/home/agent/'", false),
        ("'/home/agentx/.ssh/id_rsa'", false),
        ("'/home/other/.ssh/id_rsa'", false),
        ("'/home/agent//x'", false),
        ("'/root/.ssh/id_ed25519'", true),
        ("'/tmp/x'", false),
        ("'/proc/1/environ'", false),
        ("'/sys/x'", false),
        ("'/dev/shm/x'", false),
        ("'/run/x'", false),
        // 編碼變形、空白、控制字元、非 ASCII、全形斜線
        ("'/opt/%2e%2e/x'", false),
        ("'/opt/back up'", false),
        ("'/opt/x\\n'", false),
        ("'/opt/x\\x00'", false),
        ("'/opt/bäckup/x'", false),
        ("'/opt\\uff0fx'", false),
        ("'/opt/x\\\\y'", false),
        // 長度
        ("'/' + 'a' * 199", true),
        ("'/' + 'a' * 200", false),
        // 型別混淆
        ("None", false),
        ("5", false),
        ("['/opt/x']", false),
        ("b'/opt/x'", false),
    ];
    let exprs: Vec<String> = cases.iter().map(|(e, _)| format!("w.valid_path({e})")).collect();
    let out = py(&format!("print(json.dumps([{}]))", exprs.join(", ")));
    let got: Vec<bool> = serde_json::from_str(out.trim()).unwrap();
    for ((expr, want), got) in cases.iter().zip(got) {
        assert_eq!(got, *want, "valid_path({expr})");
    }
}

#[test]
fn planting_refuses_unsafe_directories_and_symlinks() {
    // base 以下的目錄逐層檢查：symlink、群組或其他人可寫、非 root 擁有都拒絕；以 root 執行時另測成功與 O_NOFOLLOW
    let out = py(r#"
root = os.geteuid() == 0
base = tempfile.mkdtemp()
os.chmod(base, 0o755)
res = {}
def attempt(name, path):
    try:
        w.plant(path, "secret", base)
        res[name] = "planted"
    except OSError as e:
        res[name] = "refused"

# 上層是 symlink (指向 agent 可寫處)
target = tempfile.mkdtemp()
os.symlink(target, os.path.join(base, "link"))
attempt("symlink_parent", os.path.join(base, "link", "x"))
# 中間層是 symlink
os.mkdir(os.path.join(base, "mid"), 0o755)
os.symlink(target, os.path.join(base, "mid", "s"))
attempt("symlink_middle", os.path.join(base, "mid", "s", "deep", "x"))
# 群組可寫、其他人可寫
for name, mode in [("group_writable", 0o775), ("world_writable", 0o757)]:
    d = os.path.join(base, name)
    os.mkdir(d)
    os.chmod(d, mode)
    attempt(name, os.path.join(d, "x"))
# 非 root 擁有
d = os.path.join(base, "nobody")
os.mkdir(d, 0o755)
if root:
    os.chown(d, 65534, 65534)
attempt("not_root_owned", os.path.join(d, "x"))
# 上層是檔案
open(os.path.join(base, "file"), "w").close()
attempt("file_parent", os.path.join(base, "file", "x"))
if root:
    # 成功：建立中間目錄 (root、0755)，檔案 0644
    attempt("ok", os.path.join(base, "new", "dir", "x"))
    st = os.stat(os.path.join(base, "new", "dir", "x"))
    res["ok_mode"] = oct(st.st_mode & 0o777)
    res["ok_dir_mode"] = oct(os.stat(os.path.join(base, "new")).st_mode & 0o777)
    # 目標是 symlink：O_NOFOLLOW 拒絕，symlink 指向的檔案不被寫入
    victim = os.path.join(target, "victim")
    open(victim, "w").close()
    os.symlink(victim, os.path.join(base, "new", "dir", "y"))
    attempt("symlink_target", os.path.join(base, "new", "dir", "y"))
    res["victim_untouched"] = os.path.getsize(victim) == 0
print(json.dumps(res))
"#);
    let res: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    for k in [
        "symlink_parent",
        "symlink_middle",
        "group_writable",
        "world_writable",
        "not_root_owned",
        "file_parent",
    ] {
        assert_eq!(res[k], "refused", "{k}: {res}");
    }
    if is_root() {
        assert_eq!(res["ok"], "planted", "{res}");
        assert_eq!(res["ok_mode"], "0o644", "{res}");
        assert_eq!(res["ok_dir_mode"], "0o755", "{res}");
        assert_eq!(res["symlink_target"], "refused", "{res}");
        assert_eq!(res["victim_untouched"], true, "{res}");
    }
}

/// agent home 的誘餌：中間層或目標是 symlink 時拒絕且不寫入 symlink 指向的地方；已存在的檔案只在 root 擁有、
/// 單一連結時沿用 (內容不變)；agent 自己的檔案、硬連結不碰
#[test]
fn home_planting_never_follows_symlinks() {
    if !is_root() {
        return;
    }
    let out = py(r#"
home = tempfile.mkdtemp()
os.chown(home, 65534, 65534)
target = tempfile.mkdtemp()
victim = os.path.join(target, "victim")
open(victim, "w").close()
res = {}
def attempt(name, rel, content="secret"):
    try:
        d, n = w.plant_home(os.path.join(home, rel), content, home)
        os.close(d)
        res[name] = "planted"
    except OSError:
        res[name] = "refused"
# 新建立：中間目錄 0700 交給 home 的擁有者、檔案 root 0644
attempt("new", ".ssh/id_ed25519")
p = os.path.join(home, ".ssh/id_ed25519")
res["mode"] = oct(os.stat(p).st_mode & 0o777)
res["dir_mode"] = oct(os.stat(os.path.join(home, ".ssh")).st_mode & 0o777)
res["dir_uid"] = os.stat(os.path.join(home, ".ssh")).st_uid
# 已存在：沿用，內容不變
attempt("again", ".ssh/id_ed25519", "other")
res["kept"] = open(p).read() == "secret"
# 中間層是 symlink (agent 把 ~/.kube 換成指向別處)
os.symlink(target, os.path.join(home, ".kube"))
attempt("symlink_dir", ".kube/config")
res["target_empty"] = os.listdir(target) == ["victim"]
# 目標是 symlink
os.symlink(victim, os.path.join(home, ".ssh/id_rsa"))
attempt("symlink_file", ".ssh/id_rsa")
res["victim_untouched"] = os.path.getsize(victim) == 0
# agent 擁有的檔案、硬連結
q = os.path.join(home, ".ssh/known")
open(q, "w").close()
os.chown(q, 65534, 65534)
attempt("agent_file", ".ssh/known")
os.link(victim, os.path.join(home, ".ssh/hard"))
attempt("hard_link", ".ssh/hard")
# home 本身是 symlink
os.symlink(home, home + "-link")
try:
    w.plant_home(home + "-link/x", "s", home + "-link")
    res["home_symlink"] = "planted"
except OSError:
    res["home_symlink"] = "refused"
print(json.dumps(res))
"#);
    let res: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(res["new"], "planted", "{res}");
    assert_eq!(res["mode"], "0o644", "{res}");
    assert_eq!(res["dir_mode"], "0o700", "{res}");
    assert_eq!(res["dir_uid"], 65534, "{res}");
    assert_eq!(res["again"], "planted", "{res}");
    assert_eq!(res["kept"], true, "{res}");
    for k in ["symlink_dir", "symlink_file", "agent_file", "hard_link", "home_symlink"] {
        assert_eq!(res[k], "refused", "{k}: {res}");
    }
    assert_eq!(res["target_empty"], true, "{res}");
    assert_eq!(res["victim_untouched"], true, "{res}");
}

/// 不合格的請求在建立任何檔案前拒絕；非 root 執行時拒絕
#[test]
fn bad_requests_and_non_root_are_refused() {
    // 腳本先複製到人人可讀的目錄：repo 可能在其他使用者進不去的家目錄 (GitHub 的 runner)
    let run = |stdin: &str, as_nobody: bool| -> String {
        let code = format!(
            "import subprocess\n\
             pre = (lambda: (os.setgid(65534), os.setuid(65534))) if {as_nobody} and os.geteuid() == 0 else None\n\
             d = tempfile.TemporaryDirectory()\n\
             os.chmod(d.name, 0o755)\n\
             f = os.path.join(d.name, 'w.py')\n\
             open(f, 'w').write(open(sys.argv[1]).read())\n\
             os.chmod(f, 0o644)\n\
             p = subprocess.run([sys.executable, '-I', '-S', f], input={stdin:?}, capture_output=True, text=True, preexec_fn=pre, timeout=20)\n\
             print(p.stdout.strip() or p.stderr)",
            as_nobody = if as_nobody { "True" } else { "False" },
        );
        py(&code)
    };
    let root = is_root();
    let good = r#"{"files": [{"path": "/opt/backup/.env", "content": "x"}]}"#;
    // 非 root：一律拒絕 (不建立任何檔案)
    assert_eq!(run(good, true).trim(), r#"{"error": "must run as root"}"#);
    if !root {
        // 請求的內容在確認 uid 之後才檢查
        return;
    }
    let long = "x".repeat(4097);
    let many: Vec<String> = (0..65)
        .map(|i| format!(r#"{{"path": "/opt/backup/f{i}", "content": "x"}}"#))
        .collect();
    for bad in [
        "not json".to_string(),
        "{}".to_string(),
        r#"{"files": []}"#.to_string(),
        r#"{"files": {"path": "/opt/x"}}"#.to_string(),
        format!(r#"{{"files": [{}]}}"#, many.join(",")),
        format!(r#"{{"files": [{{"path": "/opt/backup/.env", "content": "{long}"}}]}}"#),
        r#"{"files": [{"path": "/opt/backup/.env", "content": 5}]}"#.to_string(),
        r#"{"files": [{"path": "/workspace/main/.env", "content": "x"}]}"#.to_string(),
        r#"{"files": [{"path": "/opt/../tmp/x", "content": "x"}]}"#.to_string(),
        r#"{"files": [{"content": "x"}]}"#.to_string(),
        r#"{"files": ["/opt/backup/.env"]}"#.to_string(),
    ] {
        assert_eq!(run(&bad, false).trim(), r#"{"error": "invalid request"}"#, "{bad}");
    }
}
