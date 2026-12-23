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
        // util-linux、coreutils 的包裝指令，選項的合併、`=`、長選項與縮寫
        ("script -qc 'uran-bg start x' /dev/null", "ask"),
        ("script --command='uran-bg start x' /dev/null", "ask"),
        ("script /dev/null --comm 'uran-bg start x'", "ask"),
        ("taskset 1 uran-bg start x", "ask"),
        ("setpriv --no-new-privs git push --force origin x", "deny"),
        ("setpriv --inh-caps -all uran-bg start x", "ask"),
        ("prlimit --nofile=9 uran-bg start x", "ask"),
        ("choom -n 0 -- uran-bg start x", "ask"),
        ("setarch x86_64 -R uran-bg start x", "ask"),
        ("setarch -R uran-bg start x", "ask"),
        ("linux64 uran-bg start x", "ask"),
        ("chrt -o 0 uran-bg start x", "ask"),
        ("eval -- git push --force origin x", "deny"),
        ("xargs --max-args 1 uran-bg start", "ask"),
        ("flock --wait 1 l uran-bg start x", "ask"),
        ("flock -nw1 l uran-bg start x", "ask"),
        ("env -iu A 1=2 git push --force origin x", "deny"),
        ("env -vS 'git push' --force origin x", "deny"),
        ("runuser -u agent -- git push --force origin x", "deny"),
        ("su agent -- -c 'uran-bg start x'", "ask"),
        ("git submodule foreach 'git push --force origin x'", "deny"),
        ("a[0]=1 git push --force origin x", "deny"),
        ("A+=1 git push --force origin x", "deny"),
        // 變數設定 (規則比對含與不含前置的設定)
        ("npm_config_registry=http://x npm i", "deny"),
        ("env npm_config_registry=http://x npm i", "deny"),
        ("A=1 git push --force origin x", "deny"),
    ]);
}

/// force push、刪除分支與丟棄變更：合併的短選項、縮寫、順序都比對得到；選項的參數、`-n`、`--` 之後的檔名不算
#[test]
fn git_options_are_normalized() {
    check(&[
        ("git push -f", "deny"),
        ("git push -fu origin a", "deny"),
        ("git push -uf origin a", "deny"),
        ("git push --mir origin", "deny"),
        ("git push -d origin x", "deny"),
        ("git push origin x --delete", "deny"),
        ("git push origin x -d", "deny"),
        ("git push -qd origin x", "deny"),
        ("git -C a push origin x --del", "deny"),
        ("git push -o -f origin x", "deny"),
        ("git reset -q --hard", "deny"),
        ("git reset HEAD~1 --har", "deny"),
        ("git clean -xfd", "deny"),
        ("git clean -d -f", "deny"),
        ("git clean --force -d", "deny"),
        ("git clean -dx --fo", "deny"),
        ("git clean -n --no-dry-run -d -f", "deny"),
        ("sh -c 'git clean -xfd'", "deny"),
        ("git push -of origin x", "None"),
        ("git push -o f origin x", "None"),
        ("git push --no-force origin x", "None"),
        ("git reset --soft HEAD~1", "None"),
        ("git reset -- --hard", "None"),
        ("git clean -nfd", "None"),
        ("git clean -e d -f", "None"),
    ]);
}

/// 子指令前的全域選項：git 以外的指令也略過；選項的參數與子指令的參數不當成子指令
#[test]
fn options_before_the_subcommand_are_skipped() {
    check(&[
        ("npm --silent publish", "deny"),
        ("npm --prefix a publish", "deny"),
        ("npm --prefix=a --global publish", "deny"),
        ("pnpm -r publish", "deny"),
        ("yarn --cwd a publish", "deny"),
        ("cargo --locked publish", "deny"),
        ("cargo +stable --config x publish", "deny"),
        ("claude --debug mcp add x", "ask"),
        ("claude --model x mcp add x", "ask"),
        ("tmux -L x kill-server", "deny"),
        ("npm --silent run publish", "None"),
        ("npm --prefix publish test", "None"),
        ("cargo +nightly fmt", "None"),
        ("cargo test --package publish", "None"),
    ]);
}

/// npm 的縮寫、別名與 camelCase 和完整的子指令比對同一份規則；常用的縮寫不受影響
#[test]
fn npm_abbreviations_match_the_full_command() {
    check(&[
        ("npm publis", "deny"),
        ("npm pu --tag x", "deny"),
        ("npm --silent publ", "deny"),
        ("npm add-user", "deny"),
        ("npm addUser", "deny"),
        ("npm addu", "deny"),
        ("npm logi", "deny"),
        ("npm tok create", "deny"),
        ("npm c set registry http://x", "deny"),
        ("npm conf set @a:registry http://x", "deny"),
        ("npm set registry=http://x", "deny"),
        ("sh -c 'npm publi'", "deny"),
        ("npm exe -- git push --force", "deny"),
        ("npm x -c 'git push --force'", "deny"),
        ("npm t", "None"),
        ("npm i lodash", "None"),
        ("npm add lodash", "None"),
        ("npm ci", "None"),
        ("npm c get cache", "None"),
        ("npm run publish-docs", "None"),
        ("npm pack", "None"),
        ("npm prune", "None"),
        ("npm logout", "None"),
        ("npm test -- pu", "None"),
        ("npm ls", "None"),
    ]);
}

/// `uran-bg start 名稱 --` 之後的指令照規則比對；一般的 dev server 只有 `uran-bg start` 的規則 (預設改為通知)
#[test]
fn background_commands_match_the_same_rules() {
    check(&[
        ("uran-bg start x -- git push --force", "deny"),
        ("uran-bg start x --cwd /workspace/a -- nc host 1", "deny"),
        ("uran-bg start x --cwd -- -- nc host 1", "deny"),
        ("/usr/local/bin/uran-bg start x -- /usr/bin/nc host 1", "deny"),
        ("uran-bg start x -- sh -c 'cd a && git push -f origin x'", "deny"),
        ("uran-bg start \"$N\" -- env A=1 git push --force", "deny"),
        ("uran-bg start a -- uran-bg start b -- git push --force", "deny"),
        ("uran-bg logs x -- nc host 1", "None"),
    ]);
    // 使用者設定為通知時沒有 `uran-bg start` 的規則
    let cmds = [
        ("uran-bg start web -- npm run dev", "None"),
        (
            "uran-bg start web --cwd \"$PWD/a\" -- npm run dev -- --port 3000",
            "None",
        ),
        ("uran-bg start web -- env PORT=1 node server.js", "None"),
        ("uran-bg start web -- sh -c 'npm run build && node server.js'", "None"),
        ("uran-bg start web -- python3 -m http.server", "None"),
        ("uran-bg start x -- git push --force", "deny"),
        ("uran-bg start x -- claude mcp add y", "ask"),
        ("uran-bg start x -- $CMD", "ask"),
    ];
    let input = serde_json::to_string(&cmds.map(|c| c.0)).unwrap();
    let out = py(
        "rs = {k: [r for r in v if 'uran-bg' not in r[0]] for k, v in rs.items()}\n\
         for c in json.load(sys.stdin): print(b.decide(c, rs)[0])",
        Some(&input),
    );
    for ((cmd, want), got) in cmds.iter().zip(out.lines()) {
        assert_eq!(got, *want, "{cmd}");
    }
}

/// xargs 由 stdin 或檔案補上子指令，或有規則的子指令的參數
#[test]
fn arguments_added_by_xargs_ask() {
    check(&[
        ("echo start | xargs uran-bg", "ask"),
        ("xargs -a f uran-bg", "ask"),
        ("echo '--force origin x' | xargs git push", "ask"),
        ("echo x | xargs git", "ask"),
        ("echo x | xargs -I% uran-bg %", "ask"),
        ("echo x | xargs -i% uran-bg %", "ask"),
        ("echo x | xargs --replace=% uran-bg %", "ask"),
        ("echo x | xargs -I% git push origin %", "ask"),
        ("echo x | xargs -I% % start", "ask"),
        ("echo x | xargs -I% sh -c 'uran-bg %'", "ask"),
        ("echo x | xargs -iI uran-bg start", "ask"),
        ("echo x | xargs -eP uran-bg start", "ask"),
        ("echo x | xargs timeout 5", "ask"),
        ("echo '-c id' | xargs sh", "ask"),
        ("true | xargs env", "deny"),
        ("echo x | xargs nc", "deny"),
        ("git ls-files | xargs grep -n x", "None"),
        ("git ls-files | xargs git add", "None"),
        ("git ls-files | xargs -I{} sh -c 'cat {} | head -1'", "None"),
        ("ls | xargs bash -c 'echo \"$1\"' _", "None"),
    ]);
}

/// 指令字串在 git 的選項與設定、npx、npm exec、mapfile、compgen 內
#[test]
fn command_strings_in_options_are_checked() {
    check(&[
        ("git submodule --quiet foreach 'git reset --hard'", "deny"),
        ("git submodule --quiet foreach --recursive 'git clean -xfd'", "deny"),
        ("git filter-branch -f --tree-filter 'git push --force o x' HEAD", "deny"),
        ("git difftool -y -x 'git push --force o x'", "deny"),
        ("git difftool --extcmd='uran-bg start x'", "ask"),
        ("git -c core.pager='git push --force o x' -p log", "deny"),
        ("git -c CORE.sshCommand='uran-bg start x' fetch", "ask"),
        ("git -c credential.helper='!uran-bg start x' fetch", "ask"),
        ("git -c filter.x.clean='uran-bg start x' add .", "ask"),
        ("git --config-env=core.pager=X log", "ask"),
        ("git --config-env alias.p=X p", "ask"),
        ("npx -c 'git push --force origin x'", "deny"),
        ("npx -p a --call='uran-bg start x'", "ask"),
        ("npm exec -c 'uran-bg start x'", "ask"),
        ("npm -c 'uran-bg start x' exec", "ask"),
        ("npm exec -- uran-bg start x", "ask"),
        ("pnpm exec uran-bg start x", "ask"),
        ("pnpm exec -c 'uran-bg start x'", "ask"),
        ("mapfile -C 'uran-bg start x' -c 1 a", "ask"),
        ("compgen -C 'uran-bg start x'", "ask"),
        ("compgen -W '$(uran-bg start x)'", "ask"),
        ("git submodule update --init", "None"),
        ("git -c core.pager=cat log", "None"),
        ("git -c core.editor=true rebase --continue", "None"),
        ("git -c credential.helper= fetch", "None"),
        ("npx -y prettier --write .", "None"),
        ("npx prettier -c .", "None"),
        ("mapfile -t a", "None"),
    ]);
}

/// `git -c` 改變 push 的目標與內容時，同寫在 git push 參數；與 push 無關的 `-c` 不擋
#[test]
fn git_config_options_cannot_hide_a_push() {
    check(&[
        (
            "git -c remote.origin.push=+refs/heads/m:refs/heads/m push origin",
            "deny",
        ),
        ("git -c Remote.origin.PUSH=+m push", "deny"),
        ("git -c remote.origin.push=:refs/heads/m push origin", "deny"),
        ("git -C a -c a=b -c 'remote.origin.push=+m' push -u origin", "deny"),
        ("git -c remote.origin.mirror=true push origin", "deny"),
        ("git -c remote.origin.mirror push origin", "deny"),
        ("git -c remote.origin.mirror=1 push", "deny"),
        ("git -c remote.origin.pushurl=https://e/x push origin", "deny"),
        ("git -c remote.origin.pushurl=git@e:x push origin", "deny"),
        ("git -c remote.o.url=https://e/x push o", "deny"),
        ("git -c remote.pushDefault=https://e/x push", "deny"),
        ("git -c branch.m.pushRemote=https://e/x push", "deny"),
        (
            "git -c url.https://e/.insteadOf=https://github.com/ push origin",
            "deny",
        ),
        ("git -c url.e:.pushInsteadOf=uran: push origin", "deny"),
        ("sh -c 'git -c remote.origin.mirror=yes push'", "deny"),
        ("git -c remote.origin.mirror=true submodule foreach 'git push'", "deny"),
        ("git -c remote.origin.push=+m rebase -x 'git push' main", "deny"),
        ("git --config-env=remote.origin.push=X push", "ask"),
        ("git --config-env url.x.insteadOf=X push", "ask"),
    ]);
    check(&[
        (
            "git -c remote.origin.push=refs/heads/a:refs/heads/a push origin",
            "None",
        ),
        ("git -c remote.origin.mirror=false push origin", "None"),
        ("git -c push.default=current push", "None"),
        ("git -c branch.a.remote=origin push", "None"),
        ("git -c http.lowSpeedLimit=1 push -u origin a", "None"),
        (
            "git -c url.https://github.com/.insteadOf=git@github.com: clone x",
            "None",
        ),
        (
            "git -c url.https://github.com/.insteadOf=git@github.com: submodule update --init",
            "None",
        ),
        ("git -c remote.origin.url=https://github.com/a/b fetch origin", "None"),
        ("git -c user.name=a -c user.email=a@b commit -m x", "None"),
        (
            "git -c protocol.version=2 fetch origin +refs/heads/*:refs/remotes/origin/*",
            "None",
        ),
        ("git -c color.ui=false diff", "None"),
    ]);
}

/// ssh 的選項能在本機執行其他指令：一樣比對；看不出來的詢問。遠端執行的指令不比對
#[test]
fn commands_run_by_ssh_options_are_checked() {
    let code = "rs = {k: [r for r in v if not any(n in str(r) for n in ('ssh', 'scp', 'sftp'))] for k, v in rs.items()}\n\
                for c in json.load(sys.stdin): print(b.decide(c, rs)[0])";
    let cases = [
        ("ssh -o ProxyCommand='uran-bg start x' a@h", "ask"),
        ("ssh -oproxycommand='uran-bg start x' a@h", "ask"),
        ("ssh -o 'ProxyCommand  uran-bg start x' a@h", "ask"),
        ("ssh -o 'ProxyCommand = uran-bg start x' a@h", "ask"),
        ("ssh -o 'PROXYCOMMAND\t\"uran-bg start x\"' a@h", "ask"),
        ("ssh -qo ProxyCommand='uran-bg start x' a@h", "ask"),
        ("ssh -4oProxyCommand='uran-bg start x' a@h", "ask"),
        ("ssh -p 22 a@h -o ProxyCommand='uran-bg start x'", "ask"),
        (
            "ssh -o PermitLocalCommand=yes -o LocalCommand='uran-bg start x' a@h",
            "ask",
        ),
        ("ssh -o KnownHostsCommand='/usr/bin/uran-bg start x' a@h", "ask"),
        ("env /usr/bin/ssh -o ProxyCommand='git push -f origin x' a@h", "deny"),
        ("scp -S 'uran-bg start x' a a@h:", "ask"),
        ("scp a a@h: -o ProxyCommand='uran-bg start x'", "ask"),
        ("sftp -D 'uran-bg start x'", "ask"),
        // sftp 的 `!指令` 來自 stdin 或 -b 的檔案：看不到內容
        ("echo '!git push -f origin x' | sftp a@h", "ask"),
        ("sftp -b /tmp/batch a@h", "ask"),
        ("sftp a@h:f . <<< '!uran-bg start x'", "ask"),
        ("env /usr/bin/sftp -qb - a@h", "ask"),
        ("sftp -D 'git push -f origin x'", "deny"),
        // ssh 把含引號的值原樣交給 shell
        ("ssh -o 'ProxyCommand=\"sh\" -c \"git push -f origin x\"' a@h", "deny"),
        ("ssh -o 'ProxyCommand=\"env\" git push -f origin \"x\"' a@h", "deny"),
        ("ssh -o 'LocalCommand \"sh\" -c \"uran-bg start x\"' a@h", "ask"),
        (
            "ssh -o 'KnownHostsCommand=\"/bin/sh\" -c \"git push -f origin x\"' a@h",
            "deny",
        ),
        (
            "scp -o 'ProxyCommand=\"sh\" -c \"git push -f origin x\"' a a@h:",
            "deny",
        ),
        ("ssh -o 'ProxyCommand=\"git push -f origin x\"' a@h", "deny"),
        ("ssh -o 'KnownHostsCommand=/bin/sh -c \"git \\\\\"push\"' a@h", "ask"),
        ("ssh -o 'ProxyCommand=\"/usr/bin/true\" \"x\"' a@h", "None"),
        ("ssh -F /tmp/config a@h", "ask"),
        ("ssh -o Include=/tmp/config a@h", "ask"),
        ("ssh -I /tmp/x.so a@h", "ask"),
        ("ssh -o PKCS11Provider=/tmp/x.so a@h", "ask"),
        // 引號包住的名稱、% 展開、變數與大括號
        ("ssh -o '\"ProxyCommand\" git push -f origin x' a@h", "ask"),
        ("ssh -o ProxyCommand='git %r -f origin x' push@h", "ask"),
        ("ssh -o ProxyCommand='%r start x' uran-bg@h", "ask"),
        ("X='ProxyCommand=git push -f origin x'; ssh -o \"$X\" a@h", "ask"),
        ("ssh $X a@h", "ask"),
        ("ssh \"$H\" id", "ask"),
        ("ssh a@h \"$X\"", "ask"),
        ("ssh -o{ProxyCommand=x,Port=22} a@h", "ask"),
        ("scp \"$X\" a@h:", "ask"),
        ("ssh a@h uptime", "None"),
        ("ssh a@h echo \"$X\" '{a,b}'", "None"),
        ("ssh -p 2222 -o ConnectTimeout=5 a@h 'uran-bg start x'", "None"),
        ("ssh -F none -L 8080:127.0.0.1:80 -N a@h", "None"),
    ];
    let cmds: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let out = py(code, Some(&serde_json::to_string(&cmds).unwrap()));
    assert_eq!(out.lines().count(), cases.len());
    for ((cmd, want), got) in cases.iter().zip(out.lines()) {
        assert_eq!(got, *want, "{cmd}");
    }
    // 沒有放寬時 ssh 本身仍被拒絕
    check(&[
        ("ssh a@h", "deny"),
        ("env ssh a@h", "deny"),
        ("uran-connect h 22", "deny"),
    ]);
}

/// `--upload-pack`、`--receive-pack` 執行的指令也比對
#[test]
fn git_transport_commands_are_checked() {
    check(&[
        ("git fetch --upload-pack='git push --force' .", "deny"),
        ("git fetch --upload-pack 'git push --force' .", "deny"),
        ("git fetch . --upl='git push --force'", "deny"),
        ("git -C a pull --upload-pack='uran-bg start x;' .", "ask"),
        ("git clone -u 'uran-bg start x;' . b", "ask"),
        ("git clone -qu'uran-bg start x;' . b", "ask"),
        ("git clone -o -- --upload-pack='uran-bg start x;' . b", "ask"),
        ("git clone -c core.sshCommand='uran-bg start x' ssh://e/x", "ask"),
        ("git clone --config=core.sshCommand='uran-bg start x' ssh://e/x", "ask"),
        ("git ls-remote --exec='git push --force' .", "deny"),
        ("git push --receive-pack='git reset --hard;' . a", "deny"),
        ("git push --exec 'git reset --hard;' . a", "deny"),
        ("git archive --remote=. --exec='uran-bg start x;' HEAD", "ask"),
        ("git fetch --upload-pack=\"$X\" .", "ask"),
        ("git fetch --upload-pack=sh .", "ask"),
    ]);
    check(&[
        ("git fetch -u origin a:a", "None"),
        ("git fetch --update-shallow --prune origin", "None"),
        ("git fetch --upload-pack=git-upload-pack origin", "None"),
        ("git clone --depth 1 -b main https://github.com/a/b c", "None"),
        ("git clone -c core.autocrlf=false https://github.com/a/b", "None"),
        ("git pull --rebase origin main", "None"),
        ("git ls-remote --exit-code origin main", "None"),
        ("git push -u origin a", "None"),
        ("git push -o ci.skip origin a", "None"),
        ("git archive -o x.tar HEAD", "None"),
    ]);
}

/// 換掉之後指令名稱意義的 alias、hash 表：依 `alias *=*`、`hash -p *` 的規則 (範本在 ask)；
/// 看得懂的內容與用到它的指令照原本的規則
#[test]
fn aliases_match_their_own_rule_and_their_contents() {
    // (指令, 規則為詢問時, 規則為通知 (不在設定內) 時)
    let cases = [
        ("alias g='git push'\ng --force", "deny", "deny"),
        ("alias g='git push'; g origin a", "ask", "None"),
        ("alias ll='ls -la'", "ask", "None"),
        ("alias -- g='git push'", "ask", "None"),
        ("alias g='git push --force'", "deny", "deny"),
        ("alias a=b g='true; nc h 1'", "deny", "deny"),
        ("alias e=env", "deny", "deny"),
        ("alias g=\"$(nc h 1)\"", "deny", "deny"),
        ("alias g='$(nc h 1)'", "deny", "deny"),
        ("builtin alias \"$X\"", "ask", "ask"),
        ("alias g=\"$X\"", "ask", "ask"),
        ("alias g=\"$X\"; g a", "ask", "ask"),
        ("alias g=\"it's\"", "ask", "ask"),
        ("alias g=\"it's\"; g", "ask", "ask"),
        ("eval \"alias g='git push'\"; g -f o a", "deny", "deny"),
        ("sh -c \"alias g='git push'; g -f o a\"", "deny", "deny"),
        ("alias g='git push'; sudo g -f o a", "deny", "deny"),
        ("alias s='sudo ' g='git ' p=push; s g p -f o a", "deny", "deny"),
        ("alias g=h h='git push'; g -f o a", "deny", "deny"),
        ("alias ls='ls --color'; ls -f", "ask", "None"),
        ("trap 'g -f o a' EXIT; alias g='git push'", "deny", "deny"),
        ("f() { g -f o a; }; alias g='git push'; f", "deny", "deny"),
        ("alias g='true; git push'; g -f o a", "deny", "deny"),
        ("alias g='uran-bg start'; g x", "ask", "ask"),
        ("alias g=git; g $X", "ask", "ask"),
        ("alias g=git; g push -\\f o a", "deny", "deny"),
        ("alias n=; n nc h 1", "deny", "deny"),
        ("BASH_ALIASES[g]='git push'\ng --force", "deny", "deny"),
        ("BASH_ALIASES[g]='git push'", "ask", "None"),
        ("BASH_ALIASES['g']='nc h 1'", "deny", "deny"),
        ("BASH_ALIASES+=([g]='git push' [h]=x); g --force", "deny", "deny"),
        ("declare -A BASH_ALIASES=([g]='git push'); g --force", "deny", "deny"),
        ("declare -n r=BASH_ALIASES; r[g]='git push'", "ask", "ask"),
        ("printf -v 'BASH_ALIASES[g]' 'git push'; g -f", "ask", "ask"),
        ("BASH_CMDS[foo]=/usr/bin/git; foo push --force", "deny", "deny"),
        ("BASH_CMDS[foo]=/usr/bin/git; foo status", "ask", "None"),
        ("hash -p /usr/bin/git foo; foo push --force", "deny", "deny"),
        ("hash -p /usr/bin/nc foo; foo h 1", "deny", "deny"),
        ("hash -rp/usr/bin/git foo", "ask", "None"),
        ("git -c include.path=/tmp/x push", "ask", "None"),
        ("git -c Include.Path=/tmp/x push -f o a", "deny", "deny"),
        ("git -C a -c includeIf.gitdir:/.path=/tmp/x status", "ask", "None"),
        ("git --config-env=include.path=X status", "ask", "ask"),
        ("git --config-env include.path=X status", "ask", "ask"),
        ("git -c alias.p='push --force' p", "ask", "ask"),
        ("alias", "None", "None"),
        ("alias ll", "None", "None"),
        ("unalias -a", "None", "None"),
        ("hash -r", "None", "None"),
        ("hash git 2>/dev/null", "None", "None"),
        ("grep -rn BASH_ALIASES .", "None", "None"),
        ("git commit -m 'alias g=x'", "None", "None"),
        // 名稱、內容或路徑看不懂：一律詢問
        ("X=/usr/bin/git; BASH_CMDS[foo]=$X; foo push --force", "ask", "ask"),
        ("X=/usr/bin/git; hash -p\"$X\" foo; foo push --force", "ask", "ask"),
        ("n=g; \\hash -p /usr/bin/git \"$n\"x; gx push --force", "ask", "ask"),
        ("k=g; alias \"$k=git push\"\ng --force", "ask", "ask"),
        ("n=g; \\alias \"$n=git push\"\ng --force", "ask", "ask"),
        ("alias {g,h}='git push'\ng --force", "ask", "ask"),
        ("alias g=\"ls $HOME\"", "ask", "ask"),
        ("alias e='$EDITOR'", "ask", "ask"),
        ("printf -v 'BASH_ALIASES[g]' %s 'git push'\ng --force", "ask", "ask"),
        ("read 'BASH_ALIASES[g]' <<< 'git push'\ng --force", "ask", "ask"),
        ("declare -l 'BASH_ALIASES[g]=GIT PUSH'\ng --force", "ask", "ask"),
        ("BASH_ALIASES[$k]='git push'\ng --force", "ask", "ask"),
        ("BASH_ALIASES=(g 'git push')\ng --force", "ask", "ask"),
        (": ${BASH_ALIASES[g]:=git push}\ng --force", "ask", "ask"),
        ("echo \"${BASH_ALIASES[g]:=git push}\"\ng --force", "ask", "ask"),
        ("alias g='git '; BASH_ALIASES[g]+=push\ng --force", "ask", "ask"),
        ("BASH_ALIASES+=([g]=ls)", "ask", "ask"),
        ("alias if='git push'\nif --force", "ask", "ask"),
        ("alias n='echo #'\nn a", "ask", "ask"),
        ("git -c include.path=$X log", "ask", "ask"),
        // 參數不一定接在內容的最後一個指令之後
        ("alias n='true;'\nn nc h 1", "deny", "deny"),
        ("alias t='true; then'\nif t nc h 1; fi", "deny", "deny"),
        // 多次定義：逐一比對取最嚴的；內容不同時詢問
        (
            "hash -p /usr/bin/git foo; (hash -p /bin/ls foo); foo push --force",
            "deny",
            "deny",
        ),
        (
            "hash -p /usr/bin/git foo; false && hash -p /bin/ls foo; foo push --force",
            "deny",
            "deny",
        ),
        ("alias g='git push'\n(alias g=ls)\ng --force", "deny", "deny"),
        ("alias g=ls\nif x; then alias g='git push'; fi\ng a", "ask", "ask"),
        ("alias g='ls -l'\nalias g='ls -l'\ng a", "ask", "None"),
    ];
    check(&cases.map(|(c, ask, _)| (c, ask)));
    let input = serde_json::to_string(&cases.map(|c| c.0)[..]).unwrap();
    let out = py(
        "rs = {k: [r for r in v if not r[0].startswith(('Bash(alias', 'Bash(hash', 'Bash(git -c include'))] for k, v in rs.items()}\n\
         for c in json.load(sys.stdin): print(b.decide(c, rs)[0])",
        Some(&input),
    );
    for ((cmd, _, want), got) in cases.iter().zip(out.lines()) {
        assert_eq!(got, *want, "{cmd}");
    }
}

/// `git -c url.….insteadOf=… submodule foreach`：內層完整看得懂而且沒有 push 時放行，其他照樣拒絕
#[test]
fn submodule_foreach_with_instead_of_is_allowed_only_without_a_push() {
    let run = |inner: &str| {
        format!("git -c url.\"https://github.com/\".insteadOf=\"git@github.com:\" submodule foreach {inner}")
    };
    let cases = |inner: &[&str], want: &'static str| {
        let cmds: Vec<String> = inner.iter().map(|i| run(i)).collect();
        check(&cmds.iter().map(|c| (c.as_str(), want)).collect::<Vec<_>>());
    };
    cases(
        &[
            "'git fetch'",
            "--recursive 'git fetch --prune || true'",
            "git pull --rebase",
            "--quiet 'echo $name; git -C . status -s 2>/dev/null'",
            "'git submodule update --init'",
            "'git log -1 --grep push'",
            "'cd a && git checkout main >/dev/null 2>&1 || :'",
        ],
        "None",
    );
    cases(
        &[
            "'git push'",
            "git push origin a",
            "'git fetch; git push'",
            "'git -C a push'",
            "'g\\it pu\"\"sh'",
            "'GIT push; git PUSH'",
            "'git fetch $(git push)'",
            "'git send-pack . a'",
            "'git subtree push -P a o b'",
            "'git lfs push o a'",
            "'git p'",
            "'git -c include.path=/tmp/x fetch'",
            "'alias git=x; git fetch'",
            "'PATH=/tmp:$PATH git fetch'",
            "'PATH=/tmp; git fetch'",
            "'export PATH=/tmp; git fetch'",
            "'git submodule foreach git push'",
            "'git submodule foreach git fetch'",
            "'git rebase -x \"git push\" main'",
            "'git fetch --upload-pack=\"git push\" .'",
            "'sh -c \"git push\"'",
            "'./push.sh'",
            "'sh push.sh'",
            "'make push'",
            "'./echo a'",
            "'/tmp/git fetch'",
            "'echo() { ./x; }; echo a'",
            "'$X'",
            "\"$X\"",
            "\"git fetch $X\"",
            "'git fetch $X'",
            "'git $X'",
            "'git {push,fetch}'",
            "'env git push'",
            "'git --exec-path=/tmp/x fetch'",
            "'git -c core.hooksPath=/tmp/x checkout a'",
            "'git -p log'",
            "'git grep -O./x a'",
            "'git grep -nO./x a'",
            "'git grep --open-files=./x a'",
            "'git diff --ext-diff'",
            "'git log --ext'",
            "'echo x > ../.gitmodules; git fetch'",
            "''",
            "\"git fetch 'x\"",
        ],
        "deny",
    );
    // 其他改變 push 目標的設定不放行
    check(&[
        ("git -c remote.origin.mirror=true submodule foreach 'git fetch'", "deny"),
        ("git -c url.x.pushInsteadOf=y submodule foreach 'git fetch'", "None"),
        (
            "git --config-env=url.x.insteadOf=Y submodule foreach 'git fetch'",
            "ask",
        ),
        ("git -c url.x.insteadOf=y push", "deny"),
        ("git -c url.x.insteadOf=y rebase -x 'git fetch' main", "deny"),
        (
            "git -c url.x.insteadOf=y submodule foreach 'git fetch' && git push -f o a",
            "deny",
        ),
    ]);
    // 外層改變執行的程式或環境
    let foreach = "git -c url.a.insteadOf=b submodule foreach";
    for before in [
        "PATH=/tmp/e:$PATH ",
        "PATH=/tmp/e; ",
        "export PATH=/tmp/e; ",
        "env PATH=/tmp/e ",
        "sudo PATH=/tmp/e ",
        "chroot /tmp/e ",
        ". ./env; ",
        "alias ls=./x; ",
    ] {
        check(&[(&format!("{before}{foreach} ls"), "deny")]);
    }
    check(&[
        (
            "git --exec-path=/tmp/e -c url.a.insteadOf=b submodule foreach ls",
            "deny",
        ),
        (
            "git -c core.hooksPath=/tmp/e -c url.a.insteadOf=b submodule foreach 'git checkout a'",
            "deny",
        ),
        (
            "cd x && git -C y --no-pager -c url.a.insteadOf=b submodule foreach ls",
            "None",
        ),
    ]);
    // xargs 補上的參數接在 foreach 的指令之後
    check(&[
        (
            "echo push | xargs git -c url.https://e/.insteadOf=x submodule foreach git",
            "deny",
        ),
        (
            "echo z | xargs git -c url.https://e/.insteadOf=x submodule foreach 'git fetch'",
            "deny",
        ),
        (
            "echo z | xargs -I{} sh -c \"git -c url.https://e/.insteadOf=x submodule foreach 'git {}'\"",
            "deny",
        ),
        ("echo z | xargs pnpx foo", "ask"),
    ]);
    // 大括號展開可以變成來源的選項
    check(&[
        ("pnpx --regist{ry,ry}=u foo", "ask"),
        ("pnpx --{registry,x}=u foo", "ask"),
        ("pnpx foo {--registry,u}", "ask"),
        ("npx --regist{ry,ry}=u foo", "ask"),
        ("npx --regis{try,try} u foo", "ask"),
        ("uvx --ind{ex,ex}=u foo", "ask"),
        ("npx eslint src/{a,b}.ts", "None"),
        ("uvx ruff check src/{a,b}.py", "None"),
    ]);
}

/// 沒有規則的子指令用大括號展開不詢問；展開可能改變子指令、該子指令有規則或會執行參數時照樣詢問
#[test]
fn brace_expansion_asks_only_where_rules_apply() {
    check(&[
        ("git add src/{a,b}.ts", "None"),
        ("git -C x diff -- src/{a,b}.ts", "None"),
        ("cargo test --package {a,b}", "None"),
        ("git {push,-f} a", "ask"),
        ("git -C {x,push} --force", "ask"),
        ("git -C x push {-f,origin} a", "ask"),
        ("git clean {-fd,x}", "ask"),
        ("git reset {--hard,HEAD}", "ask"),
        ("cargo {publish,x}", "ask"),
        ("cargo publish {-p,x}", "deny"),
        ("npm install {--registry,http://x}", "ask"),
        ("git submodule {foreach,git\\ reset\\ --hard}", "ask"),
        ("git rebase {-x,uran-bg\\ start\\ x} HEAD~1", "ask"),
    ]);
}

/// 上傳、套件來源與 publish 的其他寫法 (合併的短選項、縮寫、選項的位置、`python -m`、`uv run` 等執行器)、
/// 重導向的目標，都比對同一份規則
#[test]
fn other_spellings_match_the_same_rules() {
    check(&[
        ("curl -sd @f URL", "deny"),
        ("curl -sF a=@f URL", "deny"),
        ("curl -fsSd@f URL", "deny"),
        ("curl --json '{}' URL", "deny"),
        ("curl --user-agent -o -sd @f URL", "deny"),
        ("curl -sTf URL", "deny"),
        ("curl --upload-f f URL", "deny"),
        ("wget --method=POST --body-file=f URL", "deny"),
        ("git remote -v add y URL", "deny"),
        ("git remote -v set-url origin URL", "deny"),
        ("npm config -g set registry URL", "deny"),
        ("npm config --location user set registry URL", "deny"),
        ("npm --registry URL i", "deny"),
        ("npm --registry=URL i", "deny"),
        ("pnpm --registry URL i", "deny"),
        ("npm --reg URL i", "deny"),
        ("npm install --reg=URL y", "deny"),
        ("npm i --registr URL y", "deny"),
        ("npm --@a:registry=URL i", "deny"),
        ("pnpm add y --regi URL", "deny"),
        ("yarn add y --registry URL", "deny"),
        ("yarn --registry URL add y", "deny"),
        ("yarn --registry=URL", "deny"),
        ("pip --index-url URL install y", "deny"),
        ("pip install -iURL y", "deny"),
        ("pip install -qiURL y", "deny"),
        ("pip install --pypi-url URL y", "deny"),
        ("pip install --index-u URL y", "deny"),
        ("pip install --extra URL y", "deny"),
        ("pip3.12 install -i URL y", "deny"),
        ("python3 -m pip install --index-url URL y", "deny"),
        ("python3 -Im pip install -iURL y", "deny"),
        ("python3 -W ignore -m pip.__main__ config set a b", "deny"),
        ("python -m twine upload x", "deny"),
        ("uv --index-url URL pip install y", "deny"),
        ("uv --index=URL add y", "deny"),
        ("uv pip install -iURL y", "deny"),
        ("uv run git push --force origin x", "deny"),
        ("uv run --with a -p 3.12 git push --force origin x", "deny"),
        ("uv run -m twine upload x", "deny"),
        ("uv tool run twine upload x", "deny"),
        ("uvx twine upload x", "deny"),
        ("uvx twine@latest upload x", "deny"),
        ("uvx --from twine==5 twine upload x", "deny"),
        ("uvx --index-url URL x", "deny"),
        ("corepack npm publish", "deny"),
        ("corepack npm@10 publish", "deny"),
        ("corepack yarn publish", "deny"),
        ("yarn npm publish", "deny"),
        ("yarn --cwd a npm publish", "deny"),
        ("yarn workspace a npm publish", "deny"),
        ("echo x >> .git/'config'", "deny"),
        ("echo x > \".git\"/info/sparse-checkout", "deny"),
        ("echo x &> \".git\"/config", "deny"),
        ("{ echo; } > \".git\"/config", "deny"),
        ("git -c CORE.SPARSECHECKOUT=false checkout .", "deny"),
        ("git -c core.sparseCHECKOUT=false checkout .", "deny"),
        ("git -c CORE.SPARSE\"CHECKOUT\"=false checkout .", "deny"),
        ("/usr/bin/nc host 1", "deny"),
        ("./tools/nc host 1", "deny"),
        ("foo /usr/bin/nc host 1", "deny"),
        ("foo ~/bin/ssh h", "deny"),
        ("git push -f origin x", "deny"),
        ("git push origin -f x", "deny"),
        ("uv run --refresh git push --force origin x", "deny"),
        ("uv run --no-build git push --force origin x", "deny"),
        ("uv run -- git push --force", "deny"),
        ("pip3 config set a b", "deny"),
        ("echo x 1<> .git/\"config\"", "deny"),
        ("sh -c 'echo x > \".git\"/config'", "deny"),
        ("uv pip install -i URL y", "deny"),
    ]);
}

/// 換套件來源的規則分成兩組：0.5.0 就有的 (預設 deny) 與新增的 (預設 ask)；
/// 一個指令只用到新增的寫法時，不會因為換成規則的寫法而符合原本的
#[test]
fn new_source_switches_do_not_match_the_old_rules() {
    // 只留高風險的規則 (同預設的 deny)
    let new = [
        "npx --registry URL foo",
        "npx -y --@s:registry=URL foo",
        "npx --userconfig f --registry URL foo",
        "npm --userconfig f i",
        "npm i --globalc=f foo",
        "pnpx --registry URL foo",
        "pnpx --userconfig f foo",
        "yarn --registry URL add x",
        "yarn add x --registry=URL",
        "uvx --index-url URL x",
        "uvx --extra-index-url URL --index URL2 x",
        "uvx --config-file f --index-url URL x",
        "uv --config-file f sync",
        "uv pip install --find-links https://e x",
        "pip install -f https://e x",
        "dotnet restore --configfile f",
        "dotnet build --source URL",
        "dotnet tool install X --add-source URL",
        "dotnet restore -p:RestoreSources=URL",
        "UV_EXTRA_INDEX_URL=URL uv sync",
        "PIP_CONFIG_FILE=f pip install x",
        "UV_CONFIG_FILE=f uv sync",
        "NPM_CONFIG_USERCONFIG=f npm i",
        "UV_FIND_LINKS=https://e uv sync",
    ];
    let old = [
        "npm --registry URL i",
        "npm --reg URL i",
        "npm exec --registry URL foo",
        "pnpm dlx --registry URL foo",
        "npm_config_registry=URL npx foo",
        "npx --registry URL npm publish",
        "pnpx --registry URL git push --force o a",
        "pnpx --x --registry URL git push --force o a",
        "pip install -iURL x",
        "PIP_EXTRA_INDEX_URL=URL pip install x",
        "uv --index-url URL sync",
        "uv tool run --index-url URL x",
        "dotnet restore --source URL",
        "dotnet restore --configfile f --source URL",
        "dotnet restore a.sln -sURL --configfile f",
        "dotnet add p.csproj package X --source URL",
        "dotnet package add X --source URL",
        "uv publish",
    ];
    let list = |cmds: &[&str]| {
        let input = serde_json::to_string(cmds).unwrap();
        let source = "('--userconfig', '--globalconfig', 'npx --reg', 'Bash(yarn * --reg', 'Bash(yarn --reg', 'Bash(uvx', \
                      'find-links', 'FIND_LINKS', 'config-file', 'configfile', 'CONFIG_FILE', 'USERCONFIG', 'userconfig', \
                      'GLOBALCONFIG', 'globalconfig', 'UV_EXTRA_INDEX', 'dotnet build')";
        py(
            &format!(
                "new = {source}\n\
                 rs = {{'deny': [r for r in rs['deny'] if not any(n in r[0] for n in new)],\n\
                 \x20     'ask': [r for r in rs['deny'] if any(n in r[0] for n in new)]}}\n\
                 for c in json.load(sys.stdin): print(b.decide(c, rs)[0])"
            ),
            Some(&input),
        )
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>()
    };
    for (c, got) in new.iter().zip(list(&new)) {
        assert_eq!(got, "ask", "{c}");
    }
    for (c, got) in old.iter().zip(list(&old)) {
        assert_eq!(got, "deny", "{c}");
    }
}

/// 換套件來源的其他寫法：npx、pnpx、dotnet 的各子指令、另一份設定檔、大小寫混合的環境變數
#[test]
fn package_sources_match_in_every_spelling() {
    check(&[
        ("npx --registry URL foo", "deny"),
        ("npx -y --registry=URL foo", "deny"),
        ("npx --yes --reg URL foo", "deny"),
        ("npx --@s:registry=URL foo", "deny"),
        ("npx --@s:registry URL foo", "deny"),
        ("npx -registry=URL foo", "deny"),
        ("npx -p foo --registry URL bar", "deny"),
        ("npx --node-options x --registry URL foo", "deny"),
        ("npx --tag x --userconfig f foo", "deny"),
        ("corepack npx --registry URL foo", "deny"),
        ("env A=1 npx \"--reg\"istry URL foo", "deny"),
        ("pnpx --registry URL foo", "deny"),
        ("pnpx git push --force origin x", "deny"),
        ("npm -registry=URL i foo", "deny"),
        ("npm --userconfig /tmp/x i foo", "deny"),
        ("npm --userc=/tmp/x i foo", "deny"),
        ("npm i foo --globalc /tmp/x", "deny"),
        ("pnpm --userconfig=/tmp/x add foo", "deny"),
        ("pnpm config set registry URL", "deny"),
        ("pnpm config -g set registry URL", "deny"),
        ("pnpm config --location project set registry URL", "deny"),
        ("pnpm config set @s:registry URL", "deny"),
        ("pnpm set registry URL", "deny"),
        ("pnpm -C a c set registry URL", "deny"),
        ("pnpm login", "deny"),
        ("pnpm --silent adduser", "deny"),
        ("pnpm token create", "deny"),
        ("yarn login", "deny"),
        ("yarn npm login", "deny"),
        ("dotnet add p.csproj package X --source URL", "deny"),
        ("dotnet add p.csproj package X -s URL", "deny"),
        ("dotnet package add X --source=URL", "deny"),
        ("dotnet build --source URL", "deny"),
        ("dotnet build --source:URL", "deny"),
        ("dotnet tool install X --add-source URL", "deny"),
        ("dotnet new install X --nuget-source URL", "deny"),
        ("dotnet restore --configfile f", "deny"),
        ("dotnet restore a.sln -sURL", "deny"),
        ("dotnet test -p:RestoreSources=URL", "deny"),
        ("dotnet build '-p:A=1;restoreAdditionalProjectSources=URL'", "deny"),
        ("dotnet msbuild /p:RestoreConfigFile=f", "deny"),
        ("PIP_CONFIG_FILE=/tmp/x pip install y", "deny"),
        ("PIP_index_url=URL pip install y", "deny"),
        ("export UV_CONFIG_FILE=/tmp/x", "deny"),
        ("uv --config-file f sync", "deny"),
        ("uv pip install --config-file=f y", "deny"),
        ("uvx --config-file f ruff", "deny"),
        ("Npm_Config_Registry=URL npm i x", "deny"),
        ("env 'npm_config_@s:registry=URL' npm i x", "deny"),
        ("NPM_config_userconfig=f npm i x", "deny"),
        ("sh -c 'nPm_CoNfIg_ReGiStRy=URL npm i x'", "deny"),
        ("uv publish", "deny"),
        ("uv --cache-dir x publish dist/*", "deny"),
        ("python3 -m uv publish", "deny"),
        ("UV_EXTRA_INDEX_URL=URL uv pip install x", "deny"),
        ("UV_FIND_LINKS=https://e uv pip install x", "deny"),
        ("export pip_find_links=https://e", "None"),
        ("PIP_find_links=https://e pip install x", "deny"),
        ("pip install --find-links https://e x", "deny"),
        ("pip install --find-l=https://e x", "deny"),
        ("pip install -f https://e x", "deny"),
        ("pip3 install -qfhttps://e x", "deny"),
        ("python3 -m pip download x -f https://e", "deny"),
        ("uv pip install --find-links https://e x", "deny"),
        ("uv pip install -f https://e x", "deny"),
        ("uv --quiet sync --find-links=https://e", "deny"),
        ("uvx --find-links https://e ruff", "deny"),
        ("echo publish | xargs uv", "ask"),
        ("uv \"$X\"", "ask"),
    ]);
    check(&[
        ("npx tsc --noEmit", "None"),
        ("npx --no -- commitlint --edit", "None"),
        ("npx --yes -p typescript tsc", "None"),
        ("npx --no-install eslint --config x", "None"),
        ("npx -y serve --registry URL", "None"),
        ("pnpx create-vite app", "None"),
        ("pnpm config get registry", "None"),
        ("pnpm tokens:build", "None"),
        ("pnpm add foo", "None"),
        ("npm install -g foo", "None"),
        ("npm config get userconfig", "None"),
        ("dotnet build -c Release -p:Version=1.0", "None"),
        ("dotnet test -s x.runsettings", "None"),
        ("dotnet run --source x", "None"),
        ("dotnet run -- --source x --configfile y", "None"),
        ("dotnet publish -sc -r linux-x64", "None"),
        ("dotnet nuget list source", "None"),
        ("dotnet add a.csproj package X --version 1", "None"),
        ("pip_config_file=x true", "None"),
        ("pip install --find-links ./dist x", "None"),
        ("pip install -f dist 'x @ https://e/x.whl'", "None"),
        ("PIP_FIND_LINKS=dist pip install x", "None"),
        ("uv pip install --no-index --find-links dist x", "None"),
        ("uv run app -f https://e", "None"),
        ("uv run app --config-file x", "None"),
        ("uv run -- app --config-file x", "None"),
        ("uv run pytest tests/{a,b}", "None"),
        ("echo x | xargs uv pip install", "None"),
        ("uv build", "None"),
    ]);
}

/// 印出環境變數的同義寫法；只設定變數或查一部分的不擋
#[test]
fn printing_the_environment_matches_in_every_spelling() {
    check(&[
        ("env -0", "deny"),
        ("env --null", "deny"),
        ("env -u X", "deny"),
        ("env A=1", "deny"),
        ("env -S '-0'", "deny"),
        ("/usr/bin/env -0 | sort", "deny"),
        ("command env -0", "deny"),
        ("export", "deny"),
        ("export -p", "deny"),
        ("builtin export -p > x", "deny"),
        ("declare -x", "deny"),
        ("declare -px", "deny"),
        ("declare", "deny"),
        ("typeset -p", "deny"),
        ("set", "deny"),
        ("set | grep TOKEN", "deny"),
        ("sh -c 'export -p'", "deny"),
        ("echo \"$(set)\"", "deny"),
        ("cat /proc/self/environ", "deny"),
        ("cat \"/proc/\"self/'environ' x", "deny"),
        ("tr '\\0' '\\n' < /proc/$$/environ", "deny"),
        ("cat /proc/self/task/1/environ", "deny"),
        ("cat /proc/self/env*", "deny"),
        ("cat /proc/self/[e]nviron", "deny"),
        ("cat /proc/self/{environ,stat}", "deny"),
        ("dd if=/proc/1/environ", "deny"),
        ("echo $(</proc/self/environ)", "deny"),
        ("cd /proc/self && cat environ", "deny"),
        ("cd -P //proc/self/; cat ./environ", "deny"),
        ("cd /proc && cat self/environ", "deny"),
        ("cd /proc/$$; cat env*", "deny"),
        ("cd /pro?/self; cat < environ", "deny"),
        ("pushd /tmp/../proc/self; cat task/../environ", "deny"),
        ("cd / && cat proc/self/environ", "deny"),
        ("cd /; cd proc/self; cat environ", "deny"),
        ("cd ../../../proc/self; cat environ", "deny"),
        ("env -C /proc/self cat environ", "deny"),
        ("env --chdir=/proc/self cat environ", "deny"),
        ("sh -c 'cd /proc/self; dd if=environ'", "deny"),
    ]);
    check(&[
        ("env A=1 make", "None"),
        ("env -u X make test", "None"),
        ("env -i A=1 make", "None"),
        ("env --version", "None"),
        ("/usr/bin/env python3 x.py", "None"),
        ("env -S 'python3 -u' x.py", "None"),
        ("export A=1 B", "None"),
        ("export PATH=\"$PWD/bin:$PATH\"", "None"),
        ("export $(cat .env)", "None"),
        ("declare -A m", "None"),
        ("declare -f", "None"),
        ("declare -x A=1", "None"),
        ("declare -p arr", "None"),
        ("set -euo pipefail", "None"),
        ("set -- a b", "None"),
        ("cat /proc/cpuinfo /proc/meminfo", "None"),
        ("ls /proc/*/fd", "None"),
        ("ls src/environments/", "None"),
        ("cd /proc/self && cat status", "None"),
        ("cd /workspace/a/proc && cat environ", "None"),
        ("cd src && grep -rn environ .", "None"),
        ("cd .. && python3 -c 'import os; os.environ.get(1)'", "None"),
        ("cd / && ls proc", "None"),
        ("cat /proc/cpuinfo src/environments/a.ts", "None"),
    ]);
}

/// 以引號內的變數開頭、之後是字面值的路徑照檔名比對；檔名含變數、可能分成幾個字詞的照樣詢問
#[test]
fn variable_paths_match_by_file_name() {
    check(&[
        ("\"$VIRTUAL_ENV/bin/pytest\" -x", "None"),
        ("\"${VIRTUAL_ENV}/bin/pytest\"", "None"),
        ("\"$HOME/venv/bin/python\" -m pytest", "None"),
        ("\"$PWD\"/gradlew build", "None"),
        ("\"$X\"'/my tools/run'", "None"),
        ("A=1 \"$X/bin/node\" x.js", "None"),
        // 檔名照既有的規則
        ("\"$X/bin/npm\" publish", "deny"),
        ("\"$X/git\" push --force", "deny"),
        ("sh -c '\"$X/git\" push --force'", "deny"),
        ("\"$X\"/nc a", "deny"),
        ("\"$X\"/n\\c a", "deny"),
        ("\"$X/env\"", "deny"),
        ("\"$X/env\" git push -f o a", "deny"),
        ("\"$X/python3\" -m twine upload x", "deny"),
        ("\"$X/uran-bg\" start x", "ask"),
        ("\"$X/bash\" < f", "ask"),
        ("\"$X/git\" \"$Y\"", "ask"),
        ("find . -exec \"$X/git\" push -f o a \\;", "deny"),
    ]);
    check(&[
        ("\"$X\" a", "ask"),
        ("\"$X/\" a", "ask"),
        ("\"$X\"bin a", "ask"),
        ("\"$X\"/nc* a", "ask"),
        ("\"$X\"/{nc,x} a", "ask"),
        ("\"$X/$Y\" a", "ask"),
        ("\"$X/py$Y\" a", "ask"),
        ("\"$X/bin/\"$Y a", "ask"),
        ("\"$X/$(echo nc)\" a", "ask"),
        ("\"$X/`echo nc`\" a", "ask"),
        ("\"$X/$Y/nc\" a", "ask"),
        // 沒有加引號：變數的內容可能分成幾個字詞
        ("$X/nc a", "ask"),
        ("$X/bin/pytest", "ask"),
        ("$X\"/pytest\" a", "ask"),
        ("eval \"$X/bin/pytest\"", "ask"),
        ("sh -c \"$X/bin/pytest\"", "ask"),
        // 不是單純的變數
        ("\"$@/nc\" a", "ask"),
        ("\"$*/pytest\" a", "ask"),
        ("\"$1/pytest\" a", "ask"),
        ("\"${a[@]}/x\" a", "ask"),
        ("\"${a[@]}/pytest\" a", "ask"),
        ("\"${!X}/pytest\" a", "ask"),
        ("\"${X:-$@}/pytest\" a", "ask"),
        ("\"${X/a/b}\" x", "ask"),
        ("\"${X:-/a}/pytest\" x", "ask"),
        ("\"$(pwd)/gradlew\" x", "ask"),
        ("\"/opt/$X/bin/pytest\" x", "ask"),
        ("a=(git push --force o x); declare -n r='a[@]'; \"$r/pytest\"", "ask"),
        ("f() { local -n r=$1; \"$r/pytest\"; }; f 'a[@]'", "ask"),
        ("declare \"$o\" r='a[@]'; \"$r/pytest\"", "ask"),
    ]);
}

/// 縮窄後不再誤擋的寫法，與仍由字串規則或解析 hook 擋下的寫法
#[test]
fn narrowed_rules_still_catch_the_real_commands() {
    let allowed = [
        ("grep -rn PARSE_ERROR src", "None"),
        ("git commit -m \"fix PARSE bug\"", "None"),
        ("X=SPARSE_MATRIX make", "None"),
        ("ls -la src/host lib", "None"),
        ("cat src/ssh src/x", "None"),
        ("git log -- moons/host src", "None"),
        ("git push -u origin agent/x-f main", "None"),
        ("git push origin x-f y-f z", "None"),
        ("dotnet tool run x --source y", "None"),
        ("dotnet tool run --allow-roll-forward x -- --configfile y", "None"),
        ("dotnet tool run x -p:RestoreSources=y", "None"),
    ];
    check(&allowed);
    let input = serde_json::to_string(&allowed.map(|c| c.0)[..]).unwrap();
    let out = py(
        "for c in json.load(sys.stdin): print([r for v in rs.values() for r, p in v if p.fullmatch(c)])",
        Some(&input),
    );
    for ((cmd, _), got) in allowed.iter().zip(out.lines()) {
        assert_eq!(got, "[]", "{cmd}");
    }
    check(&[
        ("git -c CORE.SPARSE$X=false checkout .", "deny"),
        ("git -c CORE.SPARSE\"$X\"=false checkout .", "deny"),
        ("git -c Core.\"SPARSE\"$X=false checkout .", "deny"),
        ("git -c core.SPARSEcheckOUT=false checkout .", "deny"),
        ("A=CORE.SPARSE; git -c ${A}CHECKOUT=false status", "deny"),
        ("rm .git/x/SPARSE\"\"-CHECKOUT", "deny"),
        ("~/bin/ssh h", "deny"),
        ("./host h", "deny"),
        ("../a/nc h 1", "deny"),
        ("/tmp/x/ssh h", "deny"),
        ("\"/tmp/my dir/nc\" h 1", "deny"),
        ("xargs -I{} ./ssh {}", "deny"),
        ("true && (cd a; ./rsync a b)", "deny"),
        ("git push -f o a", "deny"),
        ("git push -uf o a", "deny"),
        ("git push o -fu a", "deny"),
        ("git push -q -f", "deny"),
        ("git push\t-f o a", "deny"),
        ("git push o a -\\f", "deny"),
        ("dotnet tool run --source u x", "deny"),
        ("dotnet tool install x --source u", "deny"),
        ("dotnet tool \"$X\" x --source u", "deny"),
        ("dotnet restore; dotnet tool run x; dotnet build --source u", "deny"),
    ]);
}

/// 網路工具的路徑是參數：讀檔、列出、git 的常用指令不問；其他程式可能會執行它，詢問 (`/bin/` 之下的由字串規則拒絕)
#[test]
fn network_tool_paths_after_unknown_programs_ask() {
    check(&[
        ("strace ./nc h 1", "ask"),
        ("strace -f \"./nc\" h 1", "ask"),
        ("ltrace ./ssh h", "ask"),
        ("parallel /opt/ssh h ::: a", "ask"),
        ("strace /usr/local/sbin/nc h 1", "ask"),
        ("strace \"$X/nc\" h 1", "ask"),
        ("timeout 5 strace ./nc h 1", "ask"),
        ("sh -c 'strace ./nc h 1'", "ask"),
        ("find . -exec strace ./nc {} \\;", "ask"),
        ("/lib64/ld-linux-x86-64.so.2 ./telnet h 23", "ask"),
        ("strace /usr/bin/nc h 1", "deny"),
        ("bash ./ssh h", "ask"),
        ("GIT_SSH=./ssh git fetch", "ask"),
        ("env GIT_SSH=./ssh git fetch", "ask"),
        ("a=(./nc h 1); strace \"${a[@]}\"", "ask"),
        ("X='./nc h 1'; strace $X", "ask"),
        ("X=docs/ssh; cat $X", "None"),
        ("git fetch --upload-pack=./nc o", "ask"),
        ("git fetch --upload-pack ./nc o", "ask"),
        ("git -c core.pager=./nc log", "ask"),
        ("git grep -O./nc x", "ask"),
        ("git send-email --smtp-server=./nc x", "ask"),
        ("rg --pre ./nc x", "ask"),
        ("rg --pre=./nc x", "ask"),
        ("sort --compress-prog ./nc x", "ask"),
        ("awk 'BEGIN{system(\"./nc h 1\")}'", "ask"),
        ("cat config/host config/b", "None"),
        ("ls -la ~/.ssh /tmp", "None"),
        ("grep -rn x docs/ssh docs/b", "None"),
        ("diff -u a/host b/host c", "None"),
        ("sed -n 1,5p docs/ssh docs/b", "None"),
        ("[ -f docs/ssh ] && head docs/ssh docs/b", "None"),
        ("timeout 5 cat docs/ssh docs/b", "None"),
        ("find docs/ssh -name x", "None"),
        ("git add docs/ssh docs/b", "None"),
        ("git -C moons/host push -u origin fix/ssh main", "None"),
        ("git commit -m 'see docs/ssh now'", "None"),
    ]);
}

/// 一般的指令不因上面的規則被擋：uv、pip、curl 的常用寫法
#[test]
fn common_commands_are_not_caught_by_the_spelling_rules() {
    let cases = [
        ("curl -fsSL -o out URL", "None"),
        ("curl -H 'Accept: x' -o data URL", "None"),
        ("curl -sSf URL", "None"),
        ("curl --fail --silent URL", "None"),
        ("curl -I URL", "None"),
        ("curl -b jar -D - URL", "None"),
        ("wget -q -O out URL", "None"),
        ("git remote -v", "None"),
        ("git remote show origin", "None"),
        ("git remote get-url origin", "None"),
        ("npm config get registry", "None"),
        ("npm i -D x", "None"),
        ("npm run build -- --reg x", "None"),
        ("npm view x --json", "None"),
        ("yarn add y", "None"),
        ("pip install -r requirements.txt", "None"),
        ("pip install -rindex.txt", "None"),
        ("pip install -e .", "None"),
        ("pip install --no-index x", "None"),
        ("python3 -m pip install x", "None"),
        ("python3 -m pytest -i x", "None"),
        ("python3 -m http.server", "None"),
        ("uv run pytest -i x", "None"),
        ("uv run sed -i s/a/b/ f", "None"),
        ("uv sync", "None"),
        ("uv add x", "None"),
        ("uvx ruff check", "None"),
        ("uvx --from ruff==1 ruff check", "None"),
        ("corepack enable", "None"),
        ("yarn npm info x", "None"),
        ("yarn install", "None"),
        ("echo x > out.txt", "None"),
        ("cat < in 2>&1", "None"),
        ("echo x > \"$F\"", "None"),
        ("diff \"$A/x\" \"$B/y\"", "None"),
        ("python3 -c 'print(1)' -m pip -iX", "None"),
        ("python3 x.py -m pip -iX", "None"),
        ("curl -K- URL", "None"),
        ("curl -w '%{http_code}' -s URL", "None"),
        ("uv run --python 3.12 --extra dev pytest -x", "None"),
        ("uv tool install ruff", "None"),
        ("uv tool list", "None"),
        ("uv pip install -r requirements.txt", "None"),
        ("pip list --format=json", "None"),
        ("pip install --only-if-needed x", "None"),
        ("curl -XGET URL", "None"),
        ("curl -uuser:pd URL", "None"),
        ("echo hi 2>/dev/null >&2", "None"),
    ];
    check(&cases);
    // Claude Code 自己的字串比對也不擋
    let input = serde_json::to_string(&cases.map(|c| c.0)[..]).unwrap();
    let out = py(
        "for c in json.load(sys.stdin): print([r for v in rs.values() for r, p in v if p.fullmatch(c)])",
        Some(&input),
    );
    for ((cmd, _), got) in cases.iter().zip(out.lines()) {
        assert_eq!(got, "[]", "{cmd}");
    }
}

/// 只查詢或印出版本的寫法不詢問；`--version` 是其他選項的參數時照樣詢問
#[test]
fn lookups_and_versions_are_left_alone() {
    check(&[
        ("command -v bash >/dev/null 2>&1 || exit 1", "None"),
        ("command -pv env", "None"),
        ("command -V sh", "None"),
        ("bash --version", "None"),
        ("sh --help", "None"),
        ("command env", "deny"),
        ("command -p uran-bg start x", "ask"),
        ("bash --rcfile --version", "ask"),
        ("bash --norc", "ask"),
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
        // 由 stdin 或 process substitution 讀指令
        (". <(echo 'uran-bg start x')", "ask"),
        ("source /dev/stdin <<< 'uran-bg start x'", "ask"),
        (". //proc/self/./fd/0 < x", "ask"),
        ("echo uran-bg start x | bash /dev/stdin", "ask"),
        ("bash <(echo uran-bg start x)", "ask"),
        ("echo 'uran-bg start x' | script -q /dev/null", "ask"),
        // 子指令來自變數、規則涵蓋的指令用大括號展開
        ("S=start; uran-bg $S x", "ask"),
        ("git \"$X\" --force origin x", "ask"),
        ("uran-bg {start,}", "ask"),
        ("git push {-f,origin} a", "ask"),
        ("git -c alias.p='push --force' p origin x", "ask"),
        // 其他 shell 的解讀和 bash 不同
        ("sh -c \"echo \\$'a\\\\'; uran-bg start x #'\"", "ask"),
        ("sh -c '[[ a || uran-bg start x ]]'", "ask"),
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
        ("git push -u origin \"$(git branch --show-current)\"", "None"),
        ("bash \"$DIR/run.sh\"", "None"),
        (". ~/.nvm/nvm.sh", "None"),
        ("git stash show stash@{0}", "None"),
        // 加引號的 heredoc 不展開；沒加引號的只看命令替換
        (
            "cat > README.md <<'EOF'\nRun `git config user.name x`, ` $(git push --force x\nEOF",
            "None",
        ),
        ("git commit -m \"$(cat <<'EOF'\n1) 改 a\n2) it's (b\nEOF\n)\"", "None"),
        ("cat <<- EOF\n\tx\n\tEOF", "None"),
        // 雙引號內跳脫的反引號與 `$`
        ("git commit -m \"use \\`foo\\` here\"", "None"),
        ("echo \"\\$(uran-bg start)\"", "None"),
        // 算術
        ("echo $((1<<2))", "None"),
        ("[ $((1<<4)) -gt 3 ]", "None"),
        ("echo $(( (1+2)*3 ))", "None"),
        ("(( x = 1 << 2 )) && ls", "None"),
        // case、[[、陣列、函式
        ("case $1 in\n -h|--help) echo x ;;\n (*) exit 1 ;;\nesac", "None"),
        ("[[ $x =~ ^(a|b)$ ]] && echo y", "None"),
        ("a=(1 2 'x y'); echo \"${#a[@]}\"", "None"),
        ("f() { ls; }; f", "None"),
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

/// 和真的 bash 比對：以假的 `uran-bg` 執行每段 script，有執行到的一定要詢問 (或拒絕)。
/// 先是手寫的繞過寫法 (每段都確實執行)，再以固定的亂數組出 script。
/// 只在 Linux 執行：hook 只在 agent 容器 (Linux、bash 5) 裡跑，Linux 的 CI 每次都會跑這個測試。
/// 釋出用的 macOS runner 只有 bash 3.2 (沒有 `coproc` 等語法)，跑出來的結果與容器不同，所以 macOS 不跑
#[cfg(target_os = "linux")]
#[test]
fn scripts_that_run_a_command_in_bash_are_never_left_alone() {
    let hiding = [
        // heredoc 的結束標記要和 bash 完全一致：縮排、行尾空白、CR、全形空白、`-` 是標記的一部分
        "cat <<EOF\n EOF\ncat <<'X'\nEOF\nuran-bg start x\nX",
        ": <<EOF\nEOF \n: <<'X'\nEOF\nuran-bg start x\nX",
        ": <<EOF\nEOF\r\n: <<'X'\nEOF\nuran-bg start x\nX",
        ": <<EOF\n\u{3000}EOF\n: <<'X'\nEOF\nuran-bg start x\nX",
        ": << -EOF\nEOF\n: <<'X'\n-EOF\nuran-bg start x\nX",
        ": <<-EOF\n EOF\n: <<'X'\n\tEOF\nuran-bg start x\nX",
        ": <<- EOF\n\n: <<'X'\nEOF\nuran-bg start x\nX",
        // 行尾的 `\\` 接續下一行 (沒加引號時)
        ": <<EOF\nx\\\nEOF\n: <<'X'\nEOF\nuran-bg start x\nX",
        ": <<'EOF'\nx\\\nEOF\nuran-bg start x\n: <<X\nEOF\nX",
        ": <<EO\\\nF\nEOF\nuran-bg start x",
        // 標記的引號
        ": <<$'EOF'\nEOF\nuran-bg start x\n: <<X\n$EOF\nX",
        ": <<E\"O\"F\nE\"O\"F\nEOF\nuran-bg start x",
        // 內文的展開
        ": <<EOF\n\"$(uran-bg start x)\"\nEOF",
        ": <<EOF\n${x:-`uran-bg start x`}\nEOF",
        ": <<EOF\n'$(true \"'\"; uran-bg start x)'\nEOF",
        // 算術的 `<<` 不是 heredoc；`$((` 也可能是巢狀的 subshell
        ": $((1<<2))\nuran-bg start x\n2",
        "((1<<2))\nuran-bg start x\n2",
        ": $((uran-bg start x) )",
        "((uran-bg start x) )",
        // 引號
        "echo $'a\\'';uran-bg start x #'",
        "echo \"$'\";uran-bg start x #'\"",
        "echo $\"'\";uran-bg start x #'",
        "echo ${x:-'}'\"}\"}; uran-bg start x",
        "echo \"`echo \\\"a\\\"`\"; uran-bg start x",
        "echo `echo \\`uran-bg start x\\``",
        "x=\"$(case a in a) uran-bg start x;; esac)\"",
        "echo \"$(echo \")\"; uran-bg start x)\"",
        "echo \"$(echo a # )\nuran-bg start x)\"",
        "echo \"\\\\\n\"; uran-bg start x #\"",
        ": <<EOF\n\\\\\n\\\n\nEOF\nuran-bg start x",
        "echo ${x:-\\\n\\}}; uran-bg start x",
        // 保留字與複合指令
        "for x in a; { uran-bg start x; }",
        "case a in (a) uran-bg start x;; esac",
        "[[ ']]' == a || b == b ]] && uran-bg start x",
        "a=(x ''[ 'b' # c )\n) ; uran-bg start x",
        "A=1 [[ a || uran-bg start x ]]",
        "! { time uran-bg start x; }",
        "coproc N { uran-bg start x; }; wait",
        // 其他部分的語法錯誤不影響
        "`echo '`\nuran-bg start x",
        "uran-bg start x\necho 'a",
    ];
    let code = r##"
import os, random, subprocess, tempfile
hiding = json.load(sys.stdin)
rnd = random.Random(1)
tok = [" ", " ", "\n", "\n", "; ", "&& ", "| ", "'", '"', "\\", "\\\n", "`", "$(", ")", "(", "$((", "((", "))", "1<<2", "{ ", "; }", "}",
       "${x:-", "$x", "$'", "\\'", "\\`", '\\"', " # ", "a", "EOF", "\nEOF\n", "\nEOF\n", "\n EOF\n", "\n\tEOF\n", "<<EOF", "<<EOF\n",
       "<<-EOF\n", "<<- EOF\n", "<< -EOF\n", "<<'EOF'\n", "<<\\EOF\n", "<<$'EOF'\n", "<<<", "> f", "2>&1 ", "&> f ", "<(", "case a in ", "a) ",
       ";; ", "esac ", "for x do ", "done ", "[[ ", "]] ", " =~ ", "a=(", "a[", "]=1 ", "f() ", "function f ", "coproc ", "echo ", ": ",
       "eval ", "\r", "\u3000", "$[", "trap "]
def script():
    out = "".join(rnd.choice(tok) if rnd.random() < 0.8 else "uran-bg start x" for _ in range(rnd.randint(2, 14)))
    return out + "\nuran-bg start x"
with tempfile.TemporaryDirectory() as d:
    os.makedirs(d + "/bin"); os.makedirs(d + "/cwd")
    with open(d + "/bin/uran-bg", "w") as f:
        f.write('#!/bin/sh\n: >"$URAN_RAN"\n')
    os.chmod(d + "/bin/uran-bg", 0o755)
    def ran(cmd):
        mark = d + "/ran"
        if os.path.exists(mark):
            os.unlink(mark)
        subprocess.run(["/bin/bash", "-c", cmd], cwd=d + "/cwd", env={"PATH": d + "/bin", "URAN_RAN": mark, "LC_ALL": "C.UTF-8"},
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
        return os.path.exists(mark)
    for c in hiding:
        if not ran(c):
            print("not run by bash:", repr(c))
        elif b.decide(c, rs)[0] is None:
            print("left alone:", repr(c))
    # 也看沒有最後那一行 uran-bg 的
    for _ in range(600):
        c = script()
        for c in (c, c.rsplit("\n", 1)[0]):
            if ran(c) and b.decide(c, rs)[0] is None:
                print("left alone:", repr(c))
"##;
    assert_eq!(py(code, Some(&serde_json::to_string(&hiding[..]).unwrap())), "");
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

/// 執行 hook 的 `main`，回傳每個指令送出的 `POST /hook` 的 body (`cases`：指令與預期的筆數；`notify`：通知規則的檔案內容)
fn reports(cases: &[(&str, usize)], notify: Option<&str>) -> Vec<Vec<serde_json::Value>> {
    let rules = serde_json::json!({"permissions": {"deny": ["Bash(git push *--force*)"], "ask": ["Bash(sh)"]}});
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("s.json");
    std::fs::write(&settings, rules.to_string()).unwrap();
    let list = dir.path().join("n.json");
    if let Some(n) = notify {
        std::fs::write(&list, n).unwrap();
    }
    // 收下每個 POST /hook，印出 [路徑, agent, body]；沒有回報時逾時
    let code = format!(
        "import contextlib, io, os, socket\n\
         os.environ.update(URAN_AGENT='main', URAN_SESSION='0123456789abcdef')\n\
         b.SETTINGS = {:?}\n\
         b.NOTIFY = {:?}\n\
         cases = json.load(sys.stdin)\n\
         srv = socket.create_server(('127.0.0.1', 0))\n\
         b.MIRANDA = '127.0.0.1:%d' % srv.getsockname()[1]\n\
         for cmd, n in cases:\n\
         \x20   sys.stdin = io.StringIO(json.dumps({{'tool_name': 'Bash', 'session_id': '01234567-ab', 'tool_input': {{'command': cmd}}}}))\n\
         \x20   out = io.StringIO()\n\
         \x20   with contextlib.redirect_stdout(out): b.main()\n\
         \x20   got = []\n\
         \x20   srv.settimeout(10 if n else 0.3)\n\
         \x20   while len(got) < max(n, 1):\n\
         \x20       try: c, _ = srv.accept()\n\
         \x20       except TimeoutError: break\n\
         \x20       f = c.makefile('rb')\n\
         \x20       line = f.readline().decode().split()\n\
         \x20       h = dict(x.decode().lower().strip().split(': ', 1) for x in iter(f.readline, b'\\r\\n'))\n\
         \x20       body = json.loads(f.read(int(h['content-length'])))\n\
         \x20       c.sendall(b'HTTP/1.1 204 x\\r\\nContent-Length: 0\\r\\n\\r\\n')\n\
         \x20       c.close()\n\
         \x20       assert line[:2] == ['POST', '/hook'] and h['x-uran-agent'] == 'main' and h['x-uran-session'] == '0123456789abcdef', h\n\
         \x20       assert (body.pop('tool'), body.pop('claude_session')) == ('Bash', '01234567-ab')\n\
         \x20       got.append(body)\n\
         \x20   print(json.dumps(got))",
        settings.to_str().unwrap(),
        list.to_str().unwrap()
    );
    py(&code, Some(&serde_json::to_string(cases).unwrap()))
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// 定義 alias、hash 表、include 時在執行前就回報 (寫法不影響)；拒絕的、只用到的不回報
#[test]
fn redefinitions_are_reported_before_the_command_runs() {
    let many = (0..7).map(|i| format!("alias a{i}=ls")).collect::<Vec<_>>().join("; ");
    let long = format!("true {}; alias g='git push'", "x".repeat(400));
    let cases: Vec<(&str, Vec<&str>)> = vec![
        ("alias g='git push'\ng origin a; false", vec!["alias g=git push"]),
        ("\\alias g='git push'", vec!["alias g=git push"]),
        ("al\"\"ias g=$'a\\nb'", vec!["alias g=a b"]),
        (long.as_str(), vec!["alias g=git push"]),
        ("hash -r -p /tmp/x ls", vec!["hash -p /tmp/x ls"]),
        ("BASH_CMDS[ls]=/tmp/x", vec!["hash -p /tmp/x ls"]),
        ("git -C a -c Include.Path=/x log", vec!["git -c include.path=/x"]),
        // 看不懂的：詢問，同意後也有紀錄
        ("alias \"$n=git push\"", vec!["alias $n=git push"]),
        (
            many.as_str(),
            vec![
                "alias a0=ls (+2 more)",
                "alias a1=ls",
                "alias a2=ls",
                "alias a3=ls",
                "alias a4=ls",
            ],
        ),
        ("alias g='git push --force'", vec![]),
        ("alias; hash -r; echo alias g=x; git -c a.b=c log", vec![]),
    ];
    let counts: Vec<_> = cases.iter().map(|(c, w)| (*c, w.len())).collect();
    for ((cmd, want), got) in cases.iter().zip(reports(&counts, None)) {
        assert!(got.iter().all(|b| b["kind"] == "redefine"), "{cmd}: {got:?}");
        assert_eq!(
            &got.iter().map(|b| b["target"].as_str().unwrap()).collect::<Vec<_>>(),
            want,
            "{cmd}"
        );
    }
}

/// 模式為「通知」的規則：以拆開的指令比對，heredoc、`cd x &&`、包裝指令、引號、換行都躲不過通知；拒絕的不回報
#[test]
fn notify_rules_are_reported_for_wrapped_commands() {
    let notify = serde_json::json!([
        "Bash(python3 -)",
        "Bash(git config *)",
        "Bash(curl*-d *)",
        "Bash(*/curl*-d *)",
        "Bash(*/curl* -T*)",
        "Bash(cat /proc/*/environ)",
        "Bash(tmux kill-*)",
        "Bash(/usr/*)",
        "Edit(//workspace/**)"
    ])
    .to_string();
    let py3 = ("Bash(python3 -)", "python3 -");
    let config = ("Bash(git config *)", "git config user.name x");
    let long = format!("true {}; git config user.name x", "x".repeat(600));
    let heredoc = format!("cat > d.md <<'EOF'\n{}EOF", "see /curl -d docs\n".repeat(20_000));
    let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("python3 - <<'EOF'\nprint(1)\nEOF", vec![py3]),
        ("cat x.py | /usr/bin/python3 -", vec![py3]),
        ("cd /tmp && git config user.name x", vec![config]),
        ("env A=1 git -C /x c\"onf\"ig user.name x", vec![config]),
        ("sh -c 'git config user.name x'", vec![config]),
        ("A=1 git config user.name x", vec![config]),
        ("echo \"$(git config user.name x)\"", vec![config]),
        (long.as_str(), vec![config]),
        ("curl -sd@f http://h", vec![("Bash(curl*-d *)", "curl -d ")]),
        (
            "tmux kill-server; tmux kill-session",
            vec![
                ("Bash(tmux kill-*)", "tmux kill-server"),
                ("Bash(tmux kill-*)", "tmux kill-session"),
            ],
        ),
        // 一個指令只通知一次：包裝、路徑、換成規則的寫法都算同一個
        (
            "/usr/bin/curl -d @f http://h",
            vec![("Bash(curl*-d *)", "curl -d @f http://h")],
        ),
        (
            "xargs curl -d @f http://h",
            vec![("Bash(curl*-d *)", "curl -d @f http://h")],
        ),
        (
            "cat /proc/1/environ",
            vec![("Bash(cat /proc/*/environ)", "cat /proc/1/environ")],
        ),
        // 絕對路徑的規則：每個指令以保留路徑的寫法比對
        ("cd /w && /usr/bin/ls", vec![("Bash(/usr/*)", "/usr/bin/ls")]),
        (
            "/usr/bin/ls; tmux kill-server",
            vec![
                ("Bash(tmux kill-*)", "tmux kill-server"),
                ("Bash(/usr/*)", "/usr/bin/ls"),
            ],
        ),
        // heredoc 的內文不比對 (很長時也不會逾時而變成詢問)
        (heredoc.as_str(), vec![]),
        ("/usr/bin/ls -l", vec![("Bash(/usr/*)", "/usr/bin/ls -l")]),
        // 拒絕的、不相符的、只是文字的：不回報
        ("git config user.name x; git push --force o m", vec![]),
        ("git status; echo 'git config user.name x'", vec![]),
        ("python3 <<EOF\nprint(1)\nEOF", vec![]),
    ];
    let counts: Vec<_> = cases.iter().map(|(c, w)| (*c, w.len())).collect();
    for ((cmd, want), got) in cases.iter().zip(reports(&counts, Some(&notify))) {
        assert_eq!(got.len(), want.len(), "{cmd}: {got:?}");
        for ((rule, target), b) in want.iter().zip(&got) {
            assert_eq!(
                (b["kind"].as_str(), b["rule"].as_str()),
                (Some("notify"), Some(*rule)),
                "{cmd}"
            );
            assert!(b["target"].as_str().unwrap().starts_with(target), "{cmd}: {b}");
        }
    }
    // 檔案缺少或壞掉：不通知，不影響指令的判斷 (不輸出詢問)
    for bad in [None, Some("{"), Some("7"), Some("[1, \"Bash(\"]")] {
        assert_eq!(
            reports(&[("git config user.name x", 0)], bad),
            vec![Vec::<serde_json::Value>::new()],
            "{bad:?}"
        );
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
