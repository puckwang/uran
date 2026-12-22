//! Bash 規則的指令解析 hook (`runtime/config/hooks/bash-rules.py`，agent 容器內的 PreToolUse) 的繞過測試：
//! 包裝指令 (sh -c、env、timeout、xargs、eval、find -exec ...)、路徑、引號、命令替換、stdin 餵給 shell、
//! 變數當指令名稱、解析失敗與例外時 fail closed。規則取自內嵌的 managed-settings 範本。

use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime/config")
}

/// 以 `python3 -I` 載入腳本 (`b`) 與範本的規則 (`rs`) 後執行 `code`，回傳 stdout
fn py(code: &str, stdin: Option<&str>) -> String {
    use std::io::Write;
    let driver = format!(
        "import importlib.util, json, sys\n\
         sys.dont_write_bytecode = True\n\
         spec = importlib.util.spec_from_file_location('b', sys.argv[1])\n\
         b = importlib.util.module_from_spec(spec)\n\
         spec.loader.exec_module(b)\n\
         rs = b.rules(json.load(open(sys.argv[2], encoding='utf-8')))\n\
         {code}\n"
    );
    let mut child = Command::new("python3")
        .args(["-I", "-c", &driver])
        .arg(root().join("hooks/bash-rules.py"))
        .arg(root().join("managed-settings.json"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("python3 is required to test the Bash rule hook");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.unwrap_or("").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// 每個指令的判斷 (deny、ask 或 None)
fn decide(cmds: &[&str]) -> Vec<String> {
    let input = serde_json::to_string(cmds).unwrap();
    py("for c in json.load(sys.stdin): print(b.decide(c, rs)[0])", Some(&input))
        .lines()
        .map(str::to_string)
        .collect()
}

fn check(cases: &[(&str, &str)]) {
    let cmds: Vec<&str> = cases.iter().map(|c| c.0).collect();
    for ((cmd, want), got) in cases.iter().zip(decide(&cmds)) {
        assert_eq!(&got, want, "{cmd}");
    }
}

#[test]
fn wrapped_commands_match_the_same_rules() {
    check(&[
        // 原本字串比對就符合的
        ("uran-bg start web", "ask"),
        ("git push --force origin x", "deny"),
        ("claude mcp add x", "ask"),
        // shell 包裝 (選項合併、多層)
        ("sh -c 'uran-bg start web'", "ask"),
        ("bash -lc 'cd /workspace/a && uran-bg start web'", "ask"),
        ("bash -e -c \"sh -c 'uran-bg start web'\"", "ask"),
        ("busybox sh -c 'uran-bg start web'", "ask"),
        ("bash --rcfile x -c 'uran-bg start web'", "ask"),
        ("sh -o posix -c 'uran-bg start web'", "ask"),
        ("uran-bg \\\n start web", "ask"),
        ("cat <(uran-bg start web)", "ask"),
        // 指令包裝
        ("env A=1 uran-bg start web", "ask"),
        ("env -i -u X uran-bg start web", "ask"),
        ("env -S 'uran-bg start web'", "ask"),
        ("timeout -s KILL 5 nice -n 3 uran-bg start web", "ask"),
        ("nohup uran-bg start web &", "ask"),
        ("command claude mcp add x", "ask"),
        ("exec -a x uran-bg start web", "ask"),
        ("sudo -u agent git push -f origin x", "deny"),
        ("echo a | xargs -I{} uran-bg start {}", "ask"),
        ("eval 'uran-bg start web'", "ask"),
        ("find . -name x -exec uran-bg start web \\;", "ask"),
        ("flock /tmp/l -c 'uran-bg start web'", "ask"),
        ("watch -n 1 uran-bg start web", "ask"),
        ("su agent -c 'uran-bg start web'", "ask"),
        // 路徑、引號
        ("/usr/local/bin/uran-bg start web", "ask"),
        ("./uran-bg start web", "ask"),
        ("\"uran-bg\" 'start' web", "ask"),
        ("ur''an-bg st\"\"art web", "ask"),
        ("git push origin \"+main\"", "deny"),
        ("git push origin ':main'", "deny"),
        // git 子指令前的全域選項
        ("git -C /workspace/a push --force origin x", "deny"),
        ("git -c a=b -c c=d push -f origin x", "deny"),
        ("git --git-dir /x/.git --work-tree=/x push --mirror origin", "deny"),
        ("git --no-pager reset --hard", "deny"),
        ("env A=1 /usr/bin/git -C a -P reset --hard HEAD~1", "deny"),
        ("git -C push push --force origin x", "deny"),
        // coproc、函式、trap、time
        ("coproc uran-bg start x", "ask"),
        ("coproc { uran-bg start x; }", "ask"),
        ("coproc N { uran-bg start x; }", "ask"),
        ("function f { uran-bg start x; }; f", "ask"),
        ("f() { uran-bg start x; }; f", "ask"),
        ("trap 'uran-bg start x' EXIT", "ask"),
        ("trap -- 'true; uran-bg start x' EXIT", "ask"),
        ("time -p uran-bg start x", "ask"),
        // find 的每個 -exec
        ("find . -exec true \\; -exec uran-bg start x \\;", "ask"),
        ("find . -exec true {} + -execdir uran-bg start x \\;", "ask"),
        ("find . \\( -name x -ok uran-bg start x \\; \\)", "ask"),
        // env -S 之後的參數接在後面，`#` 不是註解
        ("env -S 'git push' '#' --force origin", "deny"),
        ("env '-Sgit push' --force origin", "deny"),
        // 重導向 (指令名稱之前、參數之間、`&` 的寫法)
        (">/dev/null git push --force origin x", "deny"),
        ("</dev/null git push --force origin x", "deny"),
        ("2>&1 uran-bg start web", "ask"),
        ("3>&1 uran-bg start web", "ask"),
        ("&>x uran-bg start web", "ask"),
        ("> x uran-bg start web", "ask"),
        (">x A=1 uran-bg start web", "ask"),
        ("uran-bg >x start web", "ask"),
        ("uran-bg>x start web", "ask"),
        ("uran-bg 2>/dev/null start web", "ask"),
        ("true; >x uran-bg start web", "ask"),
        ("sh -c '>/dev/null uran-bg start web'", "ask"),
        ("sh -c 'git push \">\" --force origin'", "deny"),
        // 串接與命令替換
        ("true; uran-bg start web", "ask"),
        ("true && uran-bg start web || true", "ask"),
        ("true\nuran-bg start web", "ask"),
        ("echo $(uran-bg start web)", "ask"),
        ("echo \"x $(uran-bg start web)\"", "ask"),
        ("echo `uran-bg start web`", "ask"),
        ("(uran-bg start web)", "ask"),
        ("{ uran-bg start web; }", "ask"),
        ("if true; then uran-bg start web; fi", "ask"),
        // 變數設定 (規則比對含與不含前置的設定)
        ("npm_config_registry=http://x npm i", "deny"),
        ("env npm_config_registry=http://x npm i", "deny"),
        ("A=1 git push --force origin x", "deny"),
    ]);
}

#[test]
fn unclear_commands_ask() {
    check(&[
        // 指令名稱是變數或命令替換
        ("$X start web", "ask"),
        ("${A}-bg start web", "ask"),
        ("$(echo uran-bg) start web", "ask"),
        ("$'\\x75ran-bg' start web", "ask"),
        // 萬用字元、大括號展開
        ("{uran-bg,start} web", "ask"),
        ("/usr/local/bin/uran-b? start web", "ask"),
        ("/usr/local/bin/uran-b[g] start web", "ask"),
        // shell 由 stdin 讀指令
        ("echo 'uran-bg start web' | sh", "ask"),
        ("echo x | bash -s", "ask"),
        ("bash - < /tmp/x", "ask"),
        ("bash <<EOF\ngit push --force origin a\nEOF", "ask"),
        ("bash << EOF\ngit push --force origin a\nEOF", "ask"),
        ("sh << 'EOF'\nuran-bg start web\nEOF", "ask"),
        ("sh <<- 'EOF'\n\turan-bg start web\n\tEOF", "ask"),
        ("sh -c", "ask"),
        // 包裝過深
        (
            "sh -c \"sh -c 'sh -c \\\"sh -c \\\\\\\"sh -c sh -c sh -c sh -c sh -c x\\\\\\\"\\\"'\"",
            "ask",
        ),
        // 太長 (heredoc 的內文不算)
        (&format!("true {}; uran-bg start web", "x".repeat(20000)), "ask"),
        (&format!("ls {}", "x ".repeat(9000)), "ask"),
        // 解析失敗而含規則的指令名稱
        ("uran-bg start \"web", "ask"),
        ("git push 'x", "ask"),
    ]);
}

#[test]
fn ordinary_commands_are_left_alone() {
    check(&[
        ("ls -la && git status", "None"),
        ("uran-bg status", "None"),
        ("git push origin feature/x", "None"),
        ("cargo test --locked 2>&1 | tail -3", "None"),
        ("bash script.sh", "None"),
        ("bash -x script.sh", "None"),
        ("[ -f x ] && echo y", "None"),
        ("cargo test 2>&1 | tail -3 > out.txt", "None"),
        ("ls >/dev/null 2>&1 &", "None"),
        ("python3 -c 'print(1)'", "None"),
        ("echo \"it's", "None"),
        (&format!("cat > f <<'EOF'\n{}\nEOF", "x\n".repeat(20000)), "None"),
        // heredoc 的內文是資料
        ("cat > f <<'EOF'\nit's uran-bg start web\nEOF\nls", "None"),
        ("git commit -m \"$(cat <<'EOF'\nmessage it's here\nEOF\n)\"", "None"),
        ("cat << EOF\nuran-bg start web\nEOF", "None"),
        // 註解與單引號內的文字
        ("git push origin main  # don't force", "None"),
        ("# it's fine; uran-bg start x\nls", "None"),
        ("ls \"a # b\" # uran-bg start x", "None"),
        ("echo '$('", "None"),
        ("echo 'a ` b' '$(uran-bg start x)'", "None"),
        ("git -C a status", "None"),
        ("git --no-pager log", "None"),
        ("find . -name x -exec ls {} +", "None"),
        ("trap - EXIT", "None"),
        ("trap 'rm -f x' EXIT", "None"),
        // 命令替換在參數的位置
        ("echo $(date) x", "None"),
    ]);
}

#[test]
fn heredoc_does_not_hide_the_commands_after_it() {
    check(&[
        ("cat <<EOF\nx\nEOF\nuran-bg start web", "ask"),
        // here-string、引號內的 `<<` 不是 heredoc
        ("cat <<<x\nuran-bg start web\nx", "ask"),
        ("echo \"<<EOF\"\nuran-bg start web\nEOF", "ask"),
        ("echo '<<EOF'\nuran-bg start web\nEOF", "ask"),
        // 沒加引號的標記：內文的命令替換會執行
        ("cat <<EOF\n$(uran-bg start web)\nEOF", "ask"),
        ("cat <<EOF\n`uran-bg start web`\nEOF", "ask"),
        // 找不到結束標記
        ("cat <<EOF\nx\nuran-bg start web", "ask"),
        ("cat <<-EOF\n\tx\n\tEOF\nuran-bg start web", "ask"),
    ]);
}

/// 去註解與略過單引號不能藏住指令：`#` 不在字詞開頭、在引號或 `${...}`、陣列、extglob 內時不是註解
#[test]
fn comments_and_quotes_cannot_hide_commands() {
    check(&[
        ("echo a#b; uran-bg start x", "ask"),
        ("echo $#; uran-bg start x", "ask"),
        ("echo \\# ; uran-bg start x", "ask"),
        ("echo a\\\n#b; uran-bg start x", "ask"),
        ("echo '#' ; uran-bg start x", "ask"),
        ("echo \" # \"; uran-bg start x", "ask"),
        ("echo $'\\' # '; uran-bg start x", "ask"),
        ("echo \"$(echo \"a # b\")\"; uran-bg start x", "ask"),
        ("echo ${x:- # $(uran-bg start x)}", "ask"),
        ("echo ${x:-\n# $(uran-bg start x)}", "ask"),
        ("echo ${x# #}; uran-bg start x", "ask"),
        ("a[ #]=1; uran-bg start x", "ask"),
        ("a=(\n[ #]=$(uran-bg start x))", "ask"),
        ("[[ x == @( #) ]]; uran-bg start x", "ask"),
        ("echo $(( 1 #\n)); uran-bg start x", "ask"),
        // 註解到行尾為止 (行尾的 `\\` 不接續)、註解內的引號與 `<<` 不作用
        ("ls # x\nuran-bg start x", "ask"),
        ("ls # x \\\nuran-bg start x", "ask"),
        ("echo x\\\\\nuran-bg start x", "ask"),
        ("ls # '\nuran-bg start x\n#'", "ask"),
        ("ls # <<EOF\nuran-bg start x\nEOF", "ask"),
        // 單引號內的文字交給 shell 執行時照樣拆開
        ("sh -c 'echo $(uran-bg start x)'", "ask"),
        ("eval 'echo `uran-bg start x`'", "ask"),
        ("trap 'echo $(uran-bg start x)' EXIT", "ask"),
        ("echo 'a'$(uran-bg start x)", "ask"),
        ("echo 'a'\"$(uran-bg start x)\"", "ask"),
        ("echo \"'$(uran-bg start x)'\"", "ask"),
        ("cat <<'$E'\nx\n$E\nuran-bg start x", "ask"),
        ("echo '\u{e000}' $(uran-bg start x)", "ask"),
    ]);
}

#[test]
fn nested_substitutions_are_checked() {
    check(&[
        ("echo \"$(uran-bg start web $(true))\"", "ask"),
        ("echo \"$(echo \"(\"; uran-bg start web)\"", "ask"),
        ("echo \"$(true\"", "ask"),
        ("echo \"x `uran-bg start web\"", "ask"),
        ("echo \"$(date)\"", "None"),
    ]);
}

#[test]
fn the_hook_answers_in_the_pretooluse_format_and_fails_closed() {
    let run = |settings: &str, input: &str| -> String {
        let code = format!("b.SETTINGS = {settings:?}\nb.main()");
        py(&code, Some(input))
    };
    let settings = root().join("managed-settings.json");
    let settings = settings.to_str().unwrap();
    let ev = |cmd: &str| serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}}).to_string();
    let out: serde_json::Value = serde_json::from_str(&run(settings, &ev("sh -c 'uran-bg start web'"))).unwrap();
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "ask");
    let out: serde_json::Value = serde_json::from_str(&run(settings, &ev("env git push -f origin x"))).unwrap();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    // 不符合任何規則、不是 Bash：不輸出 (照 Claude Code 原本的判斷)
    assert_eq!(run(settings, &ev("ls")), "");
    let edit = serde_json::json!({"tool_name": "Edit", "tool_input": {"file_path": "/x"}}).to_string();
    assert_eq!(run(settings, &edit), "");
    // 讀不到規則、輸入不是 JSON：詢問
    for (s, input) in [
        ("/nonexistent/managed-settings.json", ev("ls")),
        (settings, "{not json".to_string()),
    ] {
        let out: serde_json::Value = serde_json::from_str(&run(s, &input)).unwrap();
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "ask", "{s} {input}");
    }
}

#[test]
fn the_hook_is_registered_for_bash_with_isolated_python() {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root().join("managed-settings.json")).unwrap()).unwrap();
    let groups = v["hooks"]["PreToolUse"].as_array().unwrap();
    assert!(
        groups
            .iter()
            .any(|g| g["matcher"] == "Bash" && g["hooks"][0]["command"] == "python3 -I /opt/uran/hooks/bash-rules.py")
    );
}
