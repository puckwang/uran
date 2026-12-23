#!/usr/bin/env python3
"""uran：Bash 規則的指令解析 (PreToolUse，matcher Bash；以 `python3 -I` 執行，不載入 cwd 的模組)。

Claude Code 以字串比對 managed-settings 的 `Bash(...)` deny、ask 規則，`sh -c "uran-bg start"`、
`env X=1 git push --force`、`/usr/local/bin/uran-bg start`、`$(uran-bg start)` 這類寫法比對不到。
這裡依 bash 的語法 (Parser：引號、`$'...'`、展開、算術、heredoc、case、`[[`、陣列) 把指令拆成各個簡單指令，
含命令替換與 process substitution 內的，去掉路徑、包裝指令 (sh -c、env、timeout、xargs、eval ...)
與子指令前的全域選項 (git -C、npm --silent ...)，git push、reset、clean 的選項另換成固定寫法，再比對同一份規則：
符合 deny 回 deny，符合 ask 回 ask，其餘不輸出 (照 Claude Code 原本的判斷)。

看不出要執行什麼時 (指令名稱是變數、shell 由 stdin 讀指令、xargs 補上有規則的指令的參數、包裝過深、語法看不懂)
回 ask (fail closed)。定義 alias、hash 表或 `git -c include.path` 時，看不懂的詢問，看得懂的另送 core 通知 (`report`)。
引號沒有結尾時，原文含任一規則的指令名稱就回 ask。程式例外也回 ask。
模式為「通知」的規則不在 managed-settings，另讀 NOTIFY，用同一份拆開的指令比對後在執行前送 core 通知 (不影響是否執行)。
擋不住：先寫成腳本檔再執行、其他直譯器 (python -c 等) 內呼叫、子指令以外的參數來自變數。
"""

import fnmatch
import json
import os
import posixpath
import re
import shlex
import signal
import sys

SETTINGS = "/etc/claude-code/managed-settings.json"
NOTIFY = "/opt/uran/hooks/notify-rules.json"
MAX_DEPTH = 8
MAX_INPUT = 1 << 20
# heredoc 以外的部分超過這個長度時詢問；檢查超過 BUDGET 秒也詢問 (Claude Code 的 hook 逾時會照原本的判斷放行)
MAX_COMMAND = 16384
BUDGET = 3
MIRANDA = "miranda:8080"
MAX_REPORTS = 5

SHELLS = {"sh", "bash", "dash", "zsh", "ksh", "ash", "mksh", "busybox"}
# 之後仍是指令開頭的保留字
RESERVED = {"!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "esac"}
COMPOUND = {"{", "if", "while", "until", "for", "select", "case", "[["}
META = " \t\n;&|()<>"
ASSIGN = re.compile(r"[A-Za-z_][A-Za-z0-9_]*(\[.*\])?\+?=", re.S)
BRACE = re.compile(r"\{[^{}]*(,|\.\.)[^{}]*\}", re.S)
ANSI = {"a": "\a", "b": "\b", "e": "\x1b", "E": "\x1b", "f": "\f", "n": "\n", "r": "\r", "t": "\t", "v": "\v"}
# 檔名是 stdin 或其他開著的 fd (posixpath.normpath 之後)
STDIN = re.compile(r"(^|/)(dev/(stdin|tty|fd/\d+)|proc/[^/]+/(task/[^/]+/)?fd/\d+)$")
# 子指令前另吃一個參數的全域選項 (其他指令的選項當成不吃參數)
GLOBAL_OPTS = {
    "git": ("-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source"),
    "npm": ("-c", "--call", "-C", "--prefix", "-w", "--workspace", "--registry", "--userconfig", "--globalconfig")
    + ("--cache", "--loglevel", "--tag", "--otp", "--access", "--scope", "-L", "--location", "--omit", "--include")
    + ("--script-shell", "--node-options", "--proxy", "--https-proxy", "--cafile", "--ca"),
    "pnpm": ("-C", "--dir", "-F", "--filter", "--filter-prod", "--loglevel", "--reporter", "--workspace-concurrency"),
    "yarn": ("--cwd", "--registry", "--cache-folder", "--modules-folder", "--use-yarnrc", "--mutex"),
    "cargo": ("-C", "-Z", "--color", "--config"),
    "claude": ("--model", "--settings", "--setting-sources", "--add-dir", "--plugin-dir", "--mcp-config", "--agent")
    + ("--permission-mode", "--system-prompt", "--append-system-prompt", "--output-format", "--input-format"),
    "tmux": ("-c", "-f", "-L", "-S", "-T"),
    "uv": ("-p", "--python", "--directory", "--project", "--config-file", "--color", "--cache-dir", "--index-url", "-i")
    + ("--index", "--default-index", "--extra-index-url", "--allow-insecure-host"),
}
PYTHON = re.compile(r"python(\d+(\.\d+)*)?")
PIP = re.compile(r"pip(\d+(\.\d+)*)?")
SPARSE = re.compile(r"parse-?checkout", re.I)
# 設定名稱的後半可能來自變數 (`CORE.SPARSE$X`)
SPARSE_CONFIG = re.compile(r"(?i:core\.s)PARSE")
# 有規則的選項：(規則的短選項, 其他另吃一個參數的短選項, 規則的長選項)
UPLOAD = ("dFT", "AbcCDeEhHKmoPQrtuUwxXyYz", ("data", "form", "upload-file", "json"))
PIP_INDEX = ("i", "rcetfCdwb", ("index-url", "extra-index-url", "pypi-url"))
UV_INDEX = ("i", "prcefoCPwb", ("index", "index-url", "extra-index-url", "default-index"))
# `uv run`、`uvx` 的指令之前另吃一個參數的選項
UV_RUN = ("ipcefoCPwb", (*UV_INDEX[2], "config-file") + ("with", "with-editable", "with-requirements", "from", "python", "extra", "no-extra")
    + ("group", "no-group", "only-group", "package", "env-file", "constraints", "build-constraints", "overrides")
    + ("directory", "project", "color", "cache-dir", "allow-insecure-host", "find-links", "link-mode")
    + ("index-strategy", "keyring-provider", "resolution", "prerelease", "fork-strategy", "exclude-newer")
    + ("exclude-newer-package", "config-setting", "config-settings", "config-settings-package", "no-build-package")
    + ("no-build-isolation-package", "no-binary-package", "no-sources-package", "refresh-package", "reinstall-package")
    + ("upgrade-package", "python-platform", "torch-backend", "excludes", "max-recursion-depth", "preview-features"))
# 執行參數內的指令的 git 子指令
GIT_EXEC = {"submodule", "bisect", "rebase", "filter-branch", "difftool"}
# 值是指令的 git 設定 (`git -c 名稱=指令`)
GIT_EXEC_CONFIG = re.compile(
    r"core\.(pager|editor|sshcommand|fsmonitor|askpass|gitproxy|alternaterefscommand)|sequence\.editor|pager\..+"
    r"|interactive\.difffilter|diff\.external|diff\..+\.(command|textconv)|(difftool|mergetool|browser|man)\..+\.cmd"
    r"|merge\..+\.driver|filter\..+\.(clean|smudge|process)|trailer\..+\.(command|cmd)|credential\.(.+\.)?helper"
    r"|gpg\.(.+\.)?program|remote\..+\.(uploadpack|receivepack)",
    re.I | re.S,
)
# 改變 git push 推到哪裡、推什麼的 git 設定 (`git -c 名稱=值 push`)
GIT_PUSH_CONFIG = re.compile(
    r"remote\..+\.(push|mirror|pushurl|url)|remote\.pushdefault|branch\..+\.(remote|pushremote)|url\..+\.(push)?insteadof",
    re.I | re.S,
)
# 另讀一個檔案的設定 (可含 alias 與要執行的指令)
GIT_INCLUDE = re.compile(r"include(if\..+)?\.path", re.I | re.S)
# 值是遠端執行的指令的選項 (本機的 remote 就在本機執行)：git 子指令 → (短選項, 長選項)
GIT_PACK = {
    "clone": ("u", ("upload-pack",)),
    "fetch": ("", ("upload-pack",)),
    "pull": ("", ("upload-pack",)),
    "fetch-pack": ("", ("upload-pack", "exec")),
    "ls-remote": ("", ("upload-pack", "exec")),
    "push": ("", ("receive-pack", "exec")),
    "send-pack": ("", ("receive-pack", "exec")),
    "archive": ("", ("exec",)),
}
# 以 `git -c url.….insteadOf=…` 執行 `submodule foreach` 時，內層確定不會 push 的指令 (沒有路徑) 與 git 子指令。
# 內建的子指令不會被 alias 蓋掉
QUIET = {"echo", "true", "false", ":", "pwd", "cd", "test", "[", "exit", "ls", "cat", "wc", "head", "tail", "basename", "dirname"}
QUIET_GIT = {"add", "blame", "branch", "cat-file", "checkout", "clean", "commit", "describe", "diff", "fetch", "for-each-ref"}
QUIET_GIT |= {"gc", "grep", "log", "ls-files", "ls-remote", "ls-tree", "merge", "merge-base", "pull", "remote", "reset", "restore"}
QUIET_GIT |= {"rev-list", "rev-parse", "show", "show-ref", "stash", "status", "switch", "symbolic-ref", "tag"}
# 內層與外層的 git 可帶的全域選項 (`--exec-path`、`-c` 會改變執行的程式)
QUIET_GLOBAL = {"-P", "--no-pager", "--no-optional-locks"}
# 執行外部程式的選項 (可縮寫)：`git grep -O./x`、`git diff --ext-diff`
RUNS_PROGRAM = re.compile(r"-[A-Za-z]*O.*|--(o|op.*|ext.*|exe.*|textc.*)", re.S)
# 之後的指令名稱、環境或根目錄可能不同，`insteadOf` 的 `submodule foreach` 不放行
DISTURBS = {"export", "declare", "typeset", "local", "readonly", "read", "printf", "mapfile", "readarray", "source", "."}
DISTURBS |= {"alias", "hash", "enable", "set", "shopt", "chroot", "unshare", "nsenter", "sudo", "doas", "su", "runuser"}
# 能設定 bash 的 alias、hash 表 (之後的指令名稱代表別的指令) 的陣列與可寫入它們的 builtin
BASH_NAMES = re.compile(r"BASH_(ALIASES|CMDS)")
BASH_ITEM = re.compile(r"""(?:BASH_(?:ALIASES|CMDS))?\[(['"]?)([^]'"\\$`*?{}]+)\1\](\+?)=(.*)""", re.S)
BASH_ARRAY = re.compile(r"BASH_(?:ALIASES|CMDS)(\+?)=\((.*)\)", re.S)
# 展開時寫入它們 (`${BASH_ALIASES[g]:=...}`)
BASH_DEFAULT = re.compile(r"\$\{!?BASH_(?:ALIASES|CMDS)\[.*?\]:?=", re.S)
BASH_SETS = {"declare", "typeset", "local", "readonly", "export", "read", "printf", "mapfile", "readarray", ":"}
# 代表 alias 之後的參數 (看參數接在內容的哪個指令)
ARGS = "URAN_ARGS"
# 只讀檔、列出或刪除的指令：參數是網路工具的路徑 (`cat config/host x`) 時不詢問。SCRIPTED 的另有能執行指令的內容
READS = {"[", "test", "cd", "pushd", "pwd", "echo", "true", "false", ":", "cat", "bat", "ls", "eza", "tree", "stat", "file"}
READS |= {"grep", "egrep", "fgrep", "zgrep", "rg", "head", "tail", "wc", "nl", "tac", "diff", "cmp", "comm", "sort", "uniq", "cut"}
READS |= {"paste", "column", "strings", "od", "xxd", "hexdump", "md5sum", "sha1sum", "sha256sum", "du", "df", "realpath", "readlink"}
READS |= {"basename", "dirname", "mkdir", "rmdir", "touch", "rm", "jq", "less", "more", "sed", "awk", "find"}
SCRIPTED = {"less", "more", "sed", "awk"}
# 讀檔的指令中，值是程式的選項 (`rg --pre ./nc`、`sort --compress-program=./nc`)
READ_RUNS = {"rg": re.compile(r"--(pre|hostname-bin)(=.*)?", re.S), "sort": re.compile(r"--co.*", re.S)}
# 其中執行的指令都另外檢查的指令 (WRAPPERS、SHELLS 之外)
PARSED = {"env", "eval", "trap", "watch", "su", "runuser", "script", "sg", "uran-bg"}
# 參數都看得懂的 git 子指令 (QUIET_GIT、GIT_EXEC、GIT_PACK 之外)
GIT_PARSED = {"apply", "check-ignore", "cherry-pick", "config", "format-patch", "init", "mv", "reflog", "revert", "rm", "shortlog", "worktree"}
# 代表 xargs 由 stdin 或檔案補上的參數
FED = "${URAN_XARGS}"
# npm 接受子指令不會混淆的縮寫：有規則的 (與 exec) 最短的縮寫。`c`、`set`、`add-user` 是別名
NPM_ABBREV = {"publish": "pu", "adduser": "addu", "login": "logi", "token": "to", "config": "con", "exec": "exe"}
# npx 不另吃一個參數的選項 (其他沒有 `=` 的選項，後面的字詞當成它的值)
NPX_SWITCH = re.compile(r"--?(y|yes|no|no-.*|q|quiet|s|silent|d+|verbose|f|force|g|global|(prefer-)?offline|prefer-online|workspaces|ws)")
# dotnet 會還原或安裝套件的子指令 (`run`、`test` 等的 `--source` 是程式的參數)；短選項 `-s` 是來源的
DOTNET_SOURCE = {"restore", "build", "publish", "pack", "add", "package", "list", "tool", "workload", "new"}
DOTNET_SHORT = {"restore", "add", "package", "list", "workload"}
# 指定來源的 MSBuild 屬性 (`-p:RestoreSources=`)
MSBUILD_SOURCE = re.compile(r"(^|[^a-z])restore(additionalproject)?(sources|configfile)=", re.I)
# npm 的環境變數 (與 pip 的 `PIP_` 之後) 不分大小寫 (npm 的 `_` 同 `-`，另有只改一個 scope 的 `npm_config_@scope:registry`)
SOURCE_ENV = re.compile(r"(?i:npm_config_)([^\s=]*)|PIP_[A-Za-z_]+")
# ssh 的選項：另吃一個參數的短選項、值是本機指令的 -o、會讀取其他設定或載入程式的 -o
SSH_OPTS = {"ssh": "BbcDEeFIiJLlmOoPpQRSWw", "scp": "cDFiJloPSX", "sftp": "BbcDFiJloPRSsX"}
SSH_EXEC = {"proxycommand", "localcommand", "knownhostscommand"}
SSH_LOAD = {"include", "match", "pkcs11provider", "securitykeyprovider", "smartcarddevice", "xauthlocation"}
FIND_EXEC = ("-exec", "-execdir", "-ok", "-okdir")
# 包裝指令：(另吃一個參數的短選項, 另吃一個參數的長選項, 指令之前的參數個數)
WRAPPERS = {
    "command": ("", (), 0),
    "builtin": ("", (), 0),
    "nohup": ("", (), 0),
    "setsid": ("", (), 0),
    "chronic": ("", (), 0),
    "unbuffer": ("", (), 0),
    "exec": ("a", (), 0),
    "time": ("fo", ("format", "output"), 0),
    "stdbuf": ("ioe", ("input", "output", "error"), 0),
    "timeout": ("sk", ("signal", "kill-after"), 1),
    "nice": ("n", ("adjustment",), 0),
    "ionice": ("cnpPu", ("class", "classdata", "pid", "pgid", "uid"), 0),
    "sudo": (
        "ugCDhprtURT",
        ("user", "group", "close-from", "chdir", "host", "prompt", "role", "type", "other-user", "chroot")
        + ("command-timeout",),
        0,
    ),
    "doas": ("uCa", (), 0),
    "xargs": (
        "InPdELsa",
        ("max-args", "max-procs", "delimiter", "max-chars", "arg-file", "process-slot-var"),
        0,
    ),
    "flock": ("wE", ("timeout", "wait", "conflict-exit-code"), 1),
    "taskset": ("", (), 1),
    "setpriv": (
        "",
        ("ambient-caps", "apparmor-profile", "bounding-set", "egid", "euid", "groups", "inh-caps", "landlock-access")
        + ("landlock-rule", "pdeathsig", "ptracer", "regid", "reuid", "rgid", "ruid", "seccomp-filter")
        + ("securebits", "selinux-label"),
        0,
    ),
    "prlimit": ("po", ("pid", "output"), 0),
    "choom": ("np", ("adjust", "pid"), 0),
    "chrt": ("TPDp", ("sched-runtime", "sched-period", "sched-deadline", "pid"), 1),
    "uclampset": ("mMp", ("pid",), 0),
    "setarch": ("", (), 1),
    "chroot": ("", ("userspec", "groups"), 1),
    "unshare": (
        "SGRwl",
        ("setuid", "setgid", "root", "wd", "map-user", "map-group", "map-users", "map-groups", "propagation")
        + ("setgroups", "monotonic", "boottime", "load-interp"),
        0,
    ),
    "nsenter": ("tSGNW", ("target", "setuid", "setgid", "net-socket", "wdns"), 0),
}
WRAPPERS.update({a: ("", (), 0) for a in ("linux32", "linux64", "i386", "i486", "i586", "i686", "x86_64", "uname26")})


class Unclear(Exception):
    """看不出要執行什麼"""


class Unterminated(Exception):
    """引號沒有結尾：bash 不執行這個指令"""


class Word(str):
    """一個字詞去掉引號後的值；展開 (`$x`、`$(...)`) 保留原文"""

    plain = True  # 沒有引號、跳脫與展開 (才可能是保留字)
    quoted = False  # 有引號或跳脫
    dynamic = False  # 含變數或命令替換
    procsub = False  # 含 process substitution
    bare = ""  # 同 self，引號內與展開的部分換成 NUL
    base = ""  # 以引號內的變數開頭、其餘是字面值時，最後一個 `/` 之後的檔名 (`"$VIRTUAL_ENV/bin/pytest"`)


def patterns(listed):
    """`Bash(...)` 規則 → (規則, 正規表示式)；其他 tool 的略過"""
    pats = []
    for r in listed or []:
        m = re.fullmatch(r"Bash\((.*)\)", r, re.S) if isinstance(r, str) else None
        if m:
            pats.append((r, re.compile("".join(".*" if c == "*" else re.escape(c) for c in m.group(1)), re.S)))
    return pats


def rules(settings):
    perms = settings.get("permissions") or {}
    return {kind: patterns(perms.get(kind)) for kind in ("deny", "ask")}


def notify_rules():
    """模式為「通知」的規則；讀不到時不通知 (不影響是否執行)"""
    try:
        with open(NOTIFY, encoding="utf-8") as f:
            return patterns(json.load(f))
    except (OSError, ValueError, TypeError):
        return []


def noticed(texts, pats):
    """符合「通知」規則的 (規則, 指令)。`texts`：Check.texts() 的 (第幾個簡單指令, 比對的寫法)；同一個指令有好幾種寫法
    (去掉包裝與路徑、換成規則的寫法)，只回報第一個符合的；第 0 個是整個指令換的寫法，其他都沒有符合時才算"""
    done, seen = set(), set()
    for owner, text in texts:
        if owner in done or done and not owner or (owner, text) in seen:
            continue
        seen.add((owner, text))
        rule = next((r for r, pat in pats if pat.fullmatch(text)), None)
        if rule:
            done.add(owner)
            yield rule, text


class Parser:
    """bash 的語法。`emit(變數設定, 字詞)` 收到每個簡單指令，含命令替換內的 (`expand` 只看沒加引號的 heredoc 內文)。
    `posix`：由 dash 等其他 shell 執行，和 bash 解讀不同的寫法一律看不出來"""

    def __init__(self, text, emit, posix=False, inner=False):
        self.s, self.i, self.emit, self.posix = text, 0, emit, posix
        self.pending = []  # 這一行還沒讀內文的 heredoc：(結束標記, 有沒有引號, 去掉行首 tab)
        self.outer = False  # 在命令替換內，而外層還有沒讀內文的 heredoc
        self.inner = inner  # 反引號或 heredoc 的內文：語法錯誤時外層照樣執行
        self.nested = 0  # 命令替換的層數
        self.skipped = 0  # heredoc 內文的長度

    # ---- 字元 (`\` 接續下一行的先去掉)

    def peek(self, n=1):
        """接下來的 n 個字元"""
        i, out = self.i, ""
        while len(out) < n and i < len(self.s):
            if self.s.startswith("\\\n", i):
                i += 2
                continue
            out += self.s[i]
            i += 1
        return out

    def skip(self, n=1):
        while n:
            if self.s.startswith("\\\n", self.i):
                self.i += 2
                continue
            self.i += 1
            n -= 1

    def at(self, text):
        return self.peek(len(text)) == text

    def accept(self, text):
        ok = self.at(text)
        if ok:
            self.skip(len(text))
        return ok

    def blanks(self, newlines=False):
        """略過空白與註解 (newlines：也略過換行)"""
        while True:
            c = self.peek()
            if c and c in " \t":
                self.skip()
            elif c == "#":
                self.comment()
            elif c == "\n" and newlines:
                self.newline()
            else:
                return

    def comment(self):
        self.skip()
        e = self.s.find("\n", self.i)
        self.i = len(self.s) if e < 0 else e

    # ---- heredoc

    def newline(self):
        self.skip()
        if self.outer:
            raise Unclear("a heredoc body starts inside a command substitution")
        pending, self.pending = self.pending, []
        for end, quoted, tabs in pending:
            self.heredoc(end, quoted, tabs)

    def line(self, joined):
        """heredoc 的一行；joined：行尾的 `\\` 接續下一行 (`\\\\` 不接續)"""
        out = []
        while True:
            e = self.s.find("\n", self.i)
            e = len(self.s) if e < 0 else e
            part = self.s[self.i : e]
            self.i = e + 1
            tail = len(part) - len(part.rstrip("\\"))
            if joined and tail % 2 and e < len(self.s):
                out.append(part[:-1])
                continue
            return "".join(out) + part

    def heredoc(self, end, quoted, tabs):
        start, body = self.i, []
        while True:
            if self.i >= len(self.s):
                raise Unclear("a heredoc is not terminated")
            line = self.line(not quoted)
            if tabs:
                line = line.lstrip("\t")
            if line == end:
                break
            if self.nested and line.startswith(end) and ")" in line:
                raise Unclear("a heredoc ends together with a command substitution")
            body.append(line)
        self.i = min(self.i, len(self.s))
        self.skipped += self.i - start
        if not quoted:
            Parser("\n".join(body), self.emit, self.posix, inner=True).expand()

    def expand(self):
        """沒加引號的 heredoc 內文：同雙引號，但 `"` 是文字"""
        while self.peek():
            self.quoted_part(Out())

    # ---- 字詞

    def unterminated(self):
        return Unclear("a command substitution is not closed") if self.nested or self.inner else Unterminated()

    def quoted_part(self, out):
        """雙引號內的一段"""
        m = re.compile(r"[^\\$`\"]+").match(self.s, self.i)
        if m:
            out.add(m[0], True)
            self.i = m.end()
            return
        c = self.peek()
        if c == "\\":
            self.skip()
            n = self.s[self.i : self.i + 1]
            if n and n in '$`"\\':
                self.i += 1
                out.add(n, True)
            else:
                out.add(c, True)
        elif c == "$":
            self.dollar(out, True)
        elif c == "`":
            self.backquote(out, True)
        elif c:
            self.skip()
            out.add(c, True)

    def double(self, out):
        self.skip()
        out.quote()
        while not self.at('"'):
            if not self.peek():
                raise self.unterminated()
            self.quoted_part(out)
        self.skip()

    def single(self, out):
        self.skip()
        e = self.s.find("'", self.i)
        if e < 0:
            raise self.unterminated()
        out.quote()
        out.add(self.s[self.i : e], True)
        self.i = e + 1

    def ansi(self, out):
        """`$'...'`"""
        if self.posix:
            raise Unclear("$'...' differs between shells")
        self.skip(2)
        out.quote()
        text, cut = [], False
        while True:
            m = re.compile(r"[^\\']+").match(self.s, self.i)
            if m:
                got, self.i = m[0], m.end()
            elif self.s[self.i : self.i + 1] == "'":
                self.i += 1
                break
            else:
                m = re.compile(
                    r"\\(?:([0-7]{1,3})|x([0-9a-fA-F]{1,2})|u([0-9a-fA-F]{1,4})|U([0-9a-fA-F]{1,8})|([^0-7xuUc])|([xuUc]))",
                    re.S,
                ).match(self.s, self.i)
                if not m:
                    raise self.unterminated()
                if m[6]:
                    raise Unclear("an escape in $'...' is not supported")
                self.i = m.end()
                if m[5]:
                    got = ANSI.get(m[5], m[5] if m[5] in "\\'\"?" else "\\" + m[5])
                else:
                    n = int(m[1], 8) & 255 if m[1] else int(m[2] or m[3] or m[4], 16)
                    if n > 126:
                        raise Unclear("an escape in $'...' is not ASCII")
                    # NUL 之後的部分不算
                    cut = cut or n == 0
                    got = chr(n)
            if not cut:
                text.append(got)
        out.add("".join(text), True)

    def backquote(self, out, dquote):
        self.skip()
        text = []
        while True:
            c = self.s[self.i : self.i + 1]
            if not c:
                raise Unclear("a backquote is not closed")
            self.i += 1
            if c == "`":
                break
            if c == "\\":
                n = self.s[self.i : self.i + 1]
                self.i += 1
                if n == "\n":
                    continue
                c = n if n and (n in "$`\\" or dquote and n == '"') else c + n
            text.append(c)
        text = "".join(text)
        Parser(text, self.emit, self.posix, inner=True).run()
        out.expansion("`" + text + "`")

    def dollar(self, out, dquote):
        start, two = self.i, self.peek(2)
        n = two[1:]
        if n == "(":
            if self.at("$(("):
                self.skip(3)
                back = self.i
                if self.arithmetic():
                    out.expansion(self.s[start : self.i])
                    return
                if self.posix:
                    raise Unclear("$(( differs between shells")
                self.i = back - 1
            else:
                self.skip(2)
            self.substitution()
            out.expansion(self.s[start : self.i])
        elif n == "{":
            self.skip(2)
            self.parameter(dquote)
            text = self.s[start : self.i]
            out.expansion(text, dquote and re.fullmatch(r"\$\{[A-Za-z_][A-Za-z0-9_]*\}", text))
        elif n == "[":
            raise Unclear("$[...] is not supported")
        elif n == "'" and not dquote:
            self.ansi(out)
        elif n == '"' and not dquote:
            self.skip()
            self.double(out)
        else:
            self.skip()
            if n and (n.isalnum() or n in "_@*#?$!-"):
                self.skip()
                out.expansion("$" + n, dquote and (n.isalpha() or n == "_"))
            else:
                out.add("$", dquote)

    def substitution(self):
        """`$(`、`<(`、`>(` 之後到對應的 `)`"""
        saved = self.pending, self.outer
        self.outer, self.pending = self.outer or bool(self.pending), []
        self.nested += 1
        self.list(")")
        self.nested -= 1
        if self.pending:
            raise Unclear("a heredoc has no body before the command substitution ends")
        self.pending, self.outer = saved

    def parameter(self, dquote):
        """`${` 之後到 `}`"""
        start = self.i
        if self.peek() in ("", " ", "\t", "\n", "|", "("):
            raise Unclear("${ is not supported")
        while True:
            c = self.peek()
            if not c:
                raise Unclear("a parameter expansion is not closed")
            if c == "}":
                break
            if c == "\\":
                self.skip()
                self.i += 1
            elif c == '"':
                self.double(Out())
            elif c == "`":
                self.backquote(Out(), dquote)
            elif c == "$":
                if dquote and self.at("$'"):
                    raise Unclear("quotes inside ${...} are not clear")
                self.dollar(Out(), dquote)
            elif c == "'":
                if dquote:
                    raise Unclear("quotes inside ${...} are not clear")
                self.single(Out())
            elif c in "<>" and self.peek(2)[1:] == "(":
                raise Unclear("a process substitution inside ${...}")
            else:
                self.skip()
        # `${x@P}` 會再展開一次變數的內容
        if self.s[start : self.i].endswith("@P"):
            raise Unclear("${...@P} expands the value again")
        self.skip()

    def arithmetic(self, semicolons=False):
        """`((` 之後到 `))`；不是以 `))` 結尾時回傳 False (是巢狀的 subshell)"""
        depth = 0
        while True:
            c = self.peek()
            if not c:
                raise Unclear("an arithmetic expression is not closed")
            if c == "$":
                self.dollar(Out(), True)
            elif c == "`":
                self.backquote(Out(), True)
            elif c in "'\"\\" or c == ";" and not semicolons:
                raise Unclear("an arithmetic expression is not clear")
            else:
                self.skip()
                if c == "(":
                    depth += 1
                elif c == ")":
                    if depth == 0:
                        return self.accept(")")
                    depth -= 1

    def matched(self, out, close):
        """`(`、`[` 到對應的結尾 (`[[` 的 pattern、陣列的 subscript)；引號與展開照常"""
        start, op, depth = self.i, self.peek(), 0
        inner = Out()
        while True:
            c = self.peek()
            if not c:
                raise Unclear("a bracket is not closed")
            if self.quote_or_expansion(inner):
                continue
            self.skip()
            depth += {op: 1, close: -1}.get(c, 0)
            if depth == 0:
                break
        out.pattern(self.s[start : self.i])

    def quote_or_expansion(self, out):
        """沒加引號的地方的引號、跳脫、展開；不是時回傳 False"""
        c = self.peek()
        if c == "\\":
            self.skip()
            out.quote()
            out.add(self.s[self.i : self.i + 1], True)
            self.i += 1
        elif c == "'":
            self.single(out)
        elif c == '"':
            self.double(out)
        elif c == "$":
            self.dollar(out, False)
        elif c == "`":
            self.backquote(out, False)
        elif c and c in "<>" and self.peek(2)[1:] == "(":
            start = self.i
            self.skip(2)
            self.substitution()
            out.expansion(self.s[start : self.i])
            out.procsub = True
        else:
            return False
        return True

    def word(self, first=False, element=False, cond=False, regex=False):
        """一個字詞，沒有時 None。first：在指令開頭 (可以是 `a[...]=`)；element：陣列的元素；
        cond：`[[` 之內；regex：`=~` 的右邊"""
        out = Out()
        while True:
            c = self.peek()
            if self.quote_or_expansion(out):
                continue
            if not c:
                break
            bare = "".join(out.bare) if c in "([" else ""
            if c == "(":
                if regex or cond and bare[-1:] and bare[-1:] in "?*+@!":
                    self.matched(out, ")")
                    continue
                if bare[-1:] and bare[-1:] in "?*+@!":
                    raise Unclear("extended globs are not supported")
                if not cond and bare[-1:] == "=" and ASSIGN.fullmatch(bare):
                    self.array(out)
                    continue
                break
            if regex and c == "|":
                pass
            elif c in META:
                break
            elif c == "[" and (element and not bare and not out.quoted or first and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", bare)):
                self.matched(out, "]")
                continue
            self.skip()
            out.add(c, False)
        return out.word()

    def array(self, out):
        """`a=(` 到 `)`"""
        start = self.i
        self.skip()
        while True:
            self.blanks(newlines=True)
            if self.accept(")"):
                break
            if self.word(element=True) is None:
                raise Unclear("an array is not clear")
        out.expansion(self.s[start : self.i])

    # ---- 指令

    def run(self):
        self.list(None)

    def list(self, end):
        """到 end 為止的指令：None 為結尾、`)` 為對應的括號、`esac` 為 case 的一個分支 (回傳結束它的字詞)"""
        cur = Simple()

        def flush():
            nonlocal cur
            if cur.words or cur.assigns:
                self.emit(cur.assigns, cur.words)
            cur = Simple()

        while True:
            self.blanks()
            c = self.peek()
            if not c:
                flush()
                if self.pending:
                    raise Unclear("a heredoc is not terminated")
                if end:
                    raise Unclear("a command substitution or a compound command is not closed")
                return None
            if c == "\n":
                flush()
                self.newline()
            elif c == ";" or c == "&" and not self.at("&>"):
                flush()
                op = next(o for o in (";;&", ";;", ";&", ";", "&&", "&") if self.at(o))
                self.skip(len(op))
                if end == "esac" and op in (";;&", ";;", ";&"):
                    return op
            elif c == "|":
                flush()
                self.skip()
                self.accept("|") or self.accept("&")
            elif c == ")":
                flush()
                if end != ")":
                    raise Unclear("an unexpected )")
                self.skip()
                return c
            elif c == "(":
                if cur.compound() and cur.words:
                    cur = Simple()
                if cur.fresh():
                    self.skip()
                    if self.at("("):
                        if self.posix:
                            raise Unclear("(( differs between shells")
                        back = self.i
                        self.skip()
                        if self.arithmetic():
                            continue
                        self.i = back
                    self.list(")")
                    continue
                # `f()`：函式的定義
                self.skip()
                self.blanks()
                if len(cur.words) != 1 or cur.assigns or not self.accept(")"):
                    raise Unclear("an unexpected (")
                cur = Simple()
            elif c in "<>&" and self.peek(2) not in ("<(", ">("):
                self.redirection()
                cur.redirected = True
            else:
                w = self.word(first=not cur.words)
                if w is None:
                    raise Unclear("the command could not be parsed")
                if self.peek() in ("<", ">") and (w.plain and w.isdigit() or re.fullmatch(r"\{\w+\}", w.bare)):
                    continue  # `2>x`、`{fd}>x`
                if not (w.plain and self.reserved(w, cur)):
                    if not cur.words and ASSIGN.match(w.bare):
                        cur.assigns.append(w)
                    else:
                        cur.words.append(w)
                elif w == "esac" and end == "esac":
                    return w
                else:
                    cur = Simple()
                    cur.coproc = w == "coproc"

    def redirection(self):
        op = next(
            o for o in ("&>>", "&>", "<<<", "<<-", "<<", "<&", "<>", "<", ">>", ">&", ">|", ">") if self.at(o)
        )
        if op[0] == "&" and self.posix:
            raise Unclear("&> differs between shells")
        self.skip(len(op))
        while self.peek() in (" ", "\t"):
            self.skip()
        target = self.word()
        if target is None:
            raise Unclear("a redirection has no target")
        if op in ("<<", "<<-"):
            if target.dynamic or target.procsub or "\n" in target:
                raise Unclear("a heredoc delimiter is not literal")
            self.pending.append((str(target), target.quoted, op == "<<-"))
        elif op != "<<<":
            # 目標去掉引號後也比對規則 (`> .git/'config'`)
            self.emit([f"{op} {target}"], [])

    def reserved(self, w, cur):
        """處理指令開頭的保留字 (之後仍是指令開頭)；不是時回傳 False"""
        if not cur.fresh():
            if not (cur.compound() and w in COMPOUND):
                return False
        if w in RESERVED or w == "coproc":
            return True
        if w == "time":
            self.blanks()
            for opt in ("-p", "--"):
                if self.at(opt) and self.peek(3)[2:] in ("", *META):
                    self.skip(2)
                    self.blanks()
            return True
        if w == "function":
            self.blanks()
            self.word()
            self.blanks()
            if self.accept("("):
                self.blanks()
                if not self.accept(")"):
                    raise Unclear("a function definition is not clear")
            return True
        if w in ("for", "select"):
            self.blanks()
            if self.accept("(("):
                if not self.arithmetic(semicolons=True):
                    raise Unclear("a for loop is not clear")
                return True
            self.word()
            self.blanks()
            back, n = self.i, self.word()
            if n is not None and n.plain and n == "in":
                while True:
                    self.blanks()
                    if self.word() is None:
                        return True
            self.i = back
            return True
        if w == "case":
            self.case()
            return True
        if w == "[[":
            if self.posix:
                raise Unclear("[[ differs between shells")
            self.condition()
            return True
        return False

    def case(self):
        self.blanks()
        self.word()
        self.blanks(newlines=True)
        if self.word() != "in":
            raise Unclear("a case command is not clear")
        while True:
            self.blanks(newlines=True)
            paren = self.accept("(")
            self.blanks()
            w = self.word()
            if w is not None and w.plain and w == "esac" and not paren:
                return
            while True:
                if w is None:
                    raise Unclear("a case pattern is not clear")
                self.blanks()
                if self.accept(")"):
                    break
                if not self.accept("|"):
                    raise Unclear("a case pattern is not clear")
                self.blanks()
                w = self.word()
            if self.list("esac") == "esac":
                return

    def condition(self):
        """`[[` 到 `]]`"""
        last = None
        while True:
            self.blanks(newlines=True)
            c = self.peek()
            if not c:
                raise Unclear("[[ is not closed")
            w = self.word(cond=True, regex=last == "=~")
            if w is None:
                self.skip()
                last = c
            elif w.plain and w == "]]":
                return
            else:
                last = w if w.plain else None


class Out:
    """組字詞"""

    def __init__(self):
        self.value, self.bare = [], []
        self.quoted = self.dynamic = self.procsub = self.special = self.var = False

    def add(self, text, quoted):
        self.value.append(text)
        self.bare.append("\0" * len(text) if quoted else text)

    def quote(self):
        self.quoted = True

    def expansion(self, text, var=False):
        """var：引號內的 `$x`、`${x}` (一定留在同一個字詞)"""
        self.var = bool(var) and not self.value
        self.dynamic = True
        self.add(text, True)

    def pattern(self, text):
        self.special = True
        self.add(text, False)

    def word(self):
        if not self.value and not self.quoted:
            return None
        w = Word("".join(self.value))
        w.bare = "".join(self.bare)
        w.quoted, w.dynamic, w.procsub = self.quoted, self.dynamic, self.procsub
        w.plain = not (self.quoted or self.dynamic or self.special)
        # 之後另有展開時 var 已改回 False
        w.base = w.rpartition("/")[2] if self.var and "/" in w else ""
        return w


class Simple:
    """讀到一半的簡單指令"""

    def __init__(self):
        self.assigns, self.words = [], []
        self.redirected = self.coproc = False

    def fresh(self):
        return not (self.assigns or self.words or self.redirected)

    def compound(self):
        """`coproc 名稱` 之後可接複合指令"""
        return self.coproc and len(self.words) < 2 and not self.assigns and not self.redirected


def options(words, short="", long=(), permute=False, stop=(), attached="", abbrev=True):
    """getopt：回傳 ([(選項, 值)], 其餘的字詞)。short、long 的選項另吃一個參數 (可合併 `-qc x`、`-cx`、`--command=x`，
    長選項可縮寫，abbrev=False 時不可)；attached：值只能緊接在後的短選項 (`-i{}`)；permute：非選項之後的選項也算；
    stop：遇到這個選項就停，之後都是其餘的字詞"""
    opts, rest, i = [], [], 0
    while i < len(words) and not (opts and opts[-1][0] in stop):
        w = words[i]
        i += 1
        if w == "--":
            return opts, rest + words[i:]
        if not w.startswith("-") or w == "-":
            rest.append(w)
            if not permute:
                return opts, rest + words[i:]
            continue
        if w.startswith("--"):
            name, eq, value = w[2:].partition("=")
            if abbrev and name not in long:
                name = next((n for n in long if n.startswith(name)), name)
            if not eq and name in long:
                value = words[i] if i < len(words) else ""
                i += 1
            opts.append((name, value))
            continue
        for n, c in enumerate(w[1:], 2):
            if c in attached:
                opts.append((c, w[n:]))
                break
            if c in short:
                value = w[n:]
                if not value:
                    value = words[i] if i < len(words) else ""
                    i += 1
                opts.append((c, value))
                break
            opts.append((c, ""))
    return opts, rest + words[i:]


def reads_stdin(w):
    """腳本的檔名是 stdin、其他 fd 或 process substitution"""
    return getattr(w, "procsub", False) or bool(STDIN.search(posixpath.normpath(w)))


def leading(argv):
    """子指令的位置：略過它之前的全域選項 (cargo 另有 `+toolchain`)"""
    valued, i = GLOBAL_OPTS.get(argv[0], ()), 1
    while i < len(argv) and argv[i].startswith(("-", "+") if argv[0] == "cargo" else "-"):
        i += 2 if argv[i] in valued else 1
    return i


def ruled_options(words, spec, abbrev=True):
    """有規則的選項的其他寫法換成規則的寫法：合併的短選項 (`-sd`、`-iURL`)、長選項的縮寫 (`--upload-f`)。
    每個字詞都看，不分它是不是其他選項的值 (分錯會漏掉)"""
    short, valued, long = spec
    out = []
    for w in words:
        if w.startswith("--"):
            name = w[2:].partition("=")[0]
            out += ["--" + n for n in long if n == name or abbrev and len(name) > 1 and n.startswith(name)][:1]
        elif w.startswith("-"):
            c = next((c for c in w[1:] if c in short or c in valued), "")
            out += ["-" + c] if c and c in short else []
    return out


def find_links(words, abbrev=True):
    """pip、uv 的 `--find-links` 的值 (`-fURL`、`-qf URL`、`--find-l=URL`)；同 [`ruled_options`] 每個字詞都看"""
    out = []
    for w, after in zip(words, [*words[1:], ""]):
        if w.startswith("--"):
            name, eq, value = w[2:].partition("=")
            if name == "find-links" or abbrev and len(name) > 1 and "find-links".startswith(name):
                out.append(value if eq else after)
        elif w.startswith("-"):
            n = next((n for n, c in enumerate(w) if c in PIP_INDEX[0] + PIP_INDEX[1]), 0)
            if n and w[n] == "f":
                out.append(w[n + 1 :] or after)
    return out


def before_dashes(words):
    return words[: words.index("--")] if "--" in words else words


def npm_source(w):
    """改 npm 來源的選項 (規則的寫法)，不是時為 None：縮寫 (`--reg` 起唯一，更短的 npm 不接受)、單一個 `-`、
    只改一個 scope (`--@scope:registry=`)、另一份設定檔"""
    name = w.lstrip("-").partition("=")[0].lower() if w.startswith("-") else ""
    if len(name) > 2 and "registry".startswith(name) or name.endswith(":registry"):
        return "--registry"
    if len(name) > 4 and "userconfig".startswith(name):
        return "--userconfig"
    return "--globalconfig" if len(name) > 6 and "globalconfig".startswith(name) else None


def npx_options(words):
    """npx 的指令之前的選項與它們的值"""
    i = 0
    while i < len(words) and words[i].startswith("-") and words[i] != "--":
        i += 1 if "=" in words[i] or NPX_SWITCH.fullmatch(words[i]) or words[i + 1 : i + 2] == ["--"] else 2
    return words[:i]


def dotnet_sources(sub, args):
    """dotnet 指定套件來源的選項，換成規則的寫法 (`restore`、`add package` 以外的子指令是 `dotnet build --source`)"""
    if sub == "tool" and args[:1] == ["run"]:
        # `dotnet tool run <工具>` 之後是工具自己的參數
        args = args[: next((i for i, w in enumerate(args[1:], 2) if not w.startswith("-")), len(args))]
    source = "restore --source" if sub in ("restore", "add") or sub == "package" and args[:1] == ["add"] else "build --source"
    out = set()
    for w in before_dashes(args):
        name = re.split("[=:]", w)[0].lower()
        if MSBUILD_SOURCE.search(w):
            out.add("build --source")
        if sub not in DOTNET_SOURCE:
            continue
        if name in ("--source", "--add-source", "--nuget-source") or sub in DOTNET_SHORT and re.match("-s", w):
            out.add(source)
        elif name == "--configfile":
            out.add("restore --configfile")
    return sorted(out)


def prints_environment(name, args):
    """不帶名稱而印出所有變數的 `export -p`、`declare -x`、`set`"""
    if name == "set":
        return not args
    if name not in ("export", "declare", "typeset"):
        return False
    opts, names = options(args)
    flags = {o for o, _ in opts}
    return not names and not flags & {"f", "F"} and (name == "export" or "x" in flags or flags <= {"p", "g"})


def reads_environ(text):
    """/proc/<pid>/environ，含萬用字元 (`/proc/self/env*`) 與大括號展開"""
    for w in re.findall(r"/proc/\S+", text):
        last = w.rsplit("/", 1)[-1]
        if re.search(r"environ(?![A-Za-z0-9_])", w):
            return True
        if any(c in last for c in "*?[") and re.search("[a-z]", last) and fnmatch.fnmatchcase("environ", last):
            return True
    return False


def names_environ(word):
    """相對路徑的最後一段是 `environ`，含萬用字元與大括號展開"""
    last = word.rsplit("/", 1)[-1]
    if re.search(r"(^|[^A-Za-z0-9_.])environ(?![A-Za-z0-9_.])", last):
        return True
    return any(c in last for c in "*?[") and bool(re.search("[a-z]", last)) and fnmatch.fnmatchcase("environ", last)


def reads_environ_after_cd(cands):
    """先 `cd /proc/<pid>` (或 `env -C`、`cd /`) 再以相對路徑讀 environ"""
    proc = root = False
    relative = []
    for words in map(str.split, cands):
        for w in words[1:] if words and words[0] in ("cd", "pushd", "env") else []:
            if words[0] == "env":
                w = re.sub(r"^(-[^-]*C|--c[a-z]*=)", "", w)
            path = posixpath.normpath(w)
            # `../..` 可能到 `/`
            up = path.startswith(("/", ".."))
            first = next((c for c in path.split("/") if c not in ("", "..")), "")
            root |= up and not first
            if fnmatch.fnmatchcase("proc", first):
                proc |= up
                relative.append(w)
    proc |= root and bool(relative)
    words = [w for c in cands for w in c.split() if not w.startswith("/")]
    return proc and any(map(names_environ, words)) or root and any(reads_environ("/" + w) for w in words)


def source_env(m):
    """環境變數名稱換成規則的寫法"""
    if m[1] is None:
        return m[0].upper()
    name = m[1].lower().replace("-", "_")
    return "npm_config_" + ("registry" if name.endswith(":registry") else name)


def canonical(sub, args):
    """git push、reset、clean 的選項換成規則的寫法並移到前面：拆開合併的短選項、補全縮寫 (`-fu`、`--mir`、`-d -f`)。
    縮寫對應到幾個選項時 git 不執行，所以只看有規則的選項。沒有這些選項時回傳 None"""
    push = ("push-option", "repo", "receive-pack", "exec", "recurse-submodules")
    short, long, wanted = {
        "push": ("o", push, ("force", "delete", "mirror")),
        "reset": ("U", ("unified", "inter-hunk-context", "pathspec-from-file"), ("hard",)),
        "clean": ("e", ("exclude",), ("force", "dry-run")),
    }[sub]
    opts, rest = options(args, short, long, permute=True)
    names = {next((w for w in wanted if o and w.startswith(o)), o) if len(o) > 1 else o for o, _ in opts}
    if sub == "clean":
        # `-n` 只列出，不刪除 (`--no-dry-run` 會取消它)
        dry = names & {"n", "dry-run"} and not any(o.startswith("no-") for o in names)
        return ["-fd", *rest] if names & {"f", "force"} and "d" in names and not dry else None
    if sub == "push":
        names |= {w for w in ("force", "delete") if w[0] in names}
    found = ["--" + w for w in wanted if w in names]
    return [*found, *rest] if found else None


def pnpm_command(sub):
    """pnpm 的別名 (`set` → `config set`)"""
    return {"c": ["config"], "set": ["config", "set"]}.get(sub, [sub])


def npm_command(sub):
    """npm 的子指令還原成完整的 (`publis`、`addUser`、`set` → `config set`)；不是縮寫或別名時為 `[sub]`"""
    # camelCase 換成 `-` 分隔
    name = re.sub("[A-Z]", lambda m: "-" + m[0].lower(), sub)
    if len(name) > 3 and "add-user".startswith(name):
        return ["adduser"]
    if name in ("c", "set", "x"):
        return {"c": ["config"], "set": ["config", "set"], "x": ["exec"]}[name]
    return [next((full for full, short in NPM_ABBREV.items() if full.startswith(name) and name.startswith(short)), sub)]


class Check:
    """收集指令中實際會執行的各個指令 (cands)；看不出來的記在 unclear，不中斷其他部分"""

    def __init__(self, rs):
        self.rs, self.cands, self.unclear, self.broken = rs, [], None, False
        self.var_path = self.nameref = self.in_xargs = False
        # cands 屬於第幾個簡單指令：從 marks 的位置起算；包裝指令去掉包裝後仍是同一個，`sh -c` 內的各算一個
        self.owner, self.owners, self.marks = 0, 0, []
        self.paths = []  # 有路徑的指令名稱，保留路徑的寫法 (第幾個, 指令)：只給「通知」規則 (`/usr/*`) 比對
        self.calls = []  # 每個簡單指令 (含去掉包裝後的)：(變數設定, 字詞, 深度, posix)
        # alias 與 hash 表：名稱 → 每次定義的 (內容, 代表的各個指令, 之後的字詞也是 alias)
        self.aliases = {}
        self.redefined = []  # 每次定義 (規則的寫法)，供通知
        self.rewrites = []  # `insteadOf` 的 `submodule foreach`：整個指令沒有改變環境時才放行
        # 網路工具 (規則 `*/bin/nc *`)：hook 不認得的程式後面接它們的路徑時詢問
        tools = {m[1] for kind in rs.values() for r, _ in kind if (m := re.fullmatch(r"Bash\(\*/bin/([\w.-]+) \*\)", r))}
        self.tools = re.compile(r"/(%s) " % "|".join(map(re.escape, sorted(tools)))) if tools else None
        # 規則限定子指令的指令 (`git push`、`uran-bg start`)
        self.subcommands = {
            m[1]
            for kind in rs.values()
            for r, _ in kind
            if (m := re.match(r"Bash\((?:\*/)?([A-Za-z0-9_.-]+) [A-Za-z]", r))
        } - {"uv"}  # 由 uv() 處理：`uv run` 等之後是別的指令，參數不必是字面值
        # 各規則第一個 `*` 之前的文字 (不含以 `*` 開頭、對所有指令都適用的規則)
        self.prefixes = {
            m[1] for kind in rs.values() for r, _ in kind if (m := re.match(r"Bash\((?:\*/)?([^*]+)", r[:-1]))
        } - {"dotnet build"}  # 只管來源的選項 (dotnet_sources)

    def ruled(self, cmd, sub):
        """這個子指令加上某些參數後可能符合規則，或會執行參數內的指令"""
        text = f"{cmd} {sub} "
        return cmd == "git" and sub in GIT_EXEC or any(p.startswith(text) or text.startswith(p) for p in self.prefixes)

    def script(self, text, depth=0, posix=False, assigns=()):
        def emit(a, words):
            outer, self.owners = self.owner, self.owners + 1
            self.own(self.owners)
            self.attempt(self.unwrap, [*assigns, *a], words, depth, posix)
            self.own(outer)

        p = Parser(text, emit, posix)
        self.attempt(p.run)
        return p

    def own(self, owner):
        """之後的 cands 屬於這個簡單指令"""
        self.owner = owner
        while self.marks and self.marks[-1][0] > len(self.cands):
            self.marks.pop()
        self.marks.append((len(self.cands), owner))

    def texts(self):
        """「通知」規則要比對的 (第幾個簡單指令, 寫法)：先是 cands，再是保留路徑的寫法"""
        marks, owner, out = iter([*self.marks, (len(self.cands) + 1, 0)]), 0, []
        at, after = next(marks)
        for i, c in enumerate(self.cands):
            while at <= i:
                owner = after
                at, after = next(marks)
            out.append((owner, c))
        return out + self.paths

    def attempt(self, f, *args):
        try:
            f(*args)
        except Unclear as e:
            self.unclear = self.unclear or str(e)
        except Unterminated:
            self.broken = True
        except RecursionError:
            self.unclear = self.unclear or "the command is nested too deeply"

    def unwrap(self, assigns, words, depth, posix):
        """一個簡單指令 → 實際執行的指令 (去包裝)"""
        if depth > MAX_DEPTH:
            raise Unclear("the command is wrapped too deeply")
        self.calls.append((assigns, words, depth, posix))
        for a in assigns:
            if BASH_NAMES.match(a):
                self.bash_names(a, depth, posix)
        if any(BASH_DEFAULT.search(w) for w in [*assigns, *words] if getattr(w, "dynamic", False)):
            self.unsure("BASH_ALIASES or BASH_CMDS hides the command")
        if not words:
            if assigns:
                self.cands.append(" ".join(assigns))
                # `a=(./nc h 1)`：之後可能以 `"${a[@]}"` 交給別的程式
                if self.tools and any(ASSIGN.match(a) and self.tools.search(a) for a in assigns):
                    self.unsure("a variable holds a network tool command")
            return
        name, rest = words[0], words[1:]
        bare = getattr(name, "bare", "")
        if getattr(name, "dynamic", False):
            # `"$VIRTUAL_ENV/bin/pytest"`：照檔名比對
            if not getattr(name, "base", ""):
                raise Unclear("the command name is not literal")
            self.var_path = True
        # 萬用字元、大括號展開 (`{uran-bg,start}`、`uran-b?`)：shell 展開後的名稱看不出來
        if name != "[" and any(c in bare for c in "*?[{"):
            raise Unclear("the command name uses glob or brace expansion")
        base = name.rsplit("/", 1)[-1]
        if base != name:
            self.paths.append((self.owner, " ".join(words)))
        self.found(assigns, [base, *rest])
        self.tool_paths(assigns, base, rest)
        for entry in self.aliases.get(base, ()):
            self.attempt(self.expand, base, entry, assigns, rest, depth, posix)
        if base in ("declare", "typeset", "local") and any(re.match(r"-\w*n|[$`]", w) for w in rest):
            self.nameref = True

        def again(ws, more=()):
            self.attempt(self.unwrap, [*assigns, *more], ws, depth + 1, posix)

        def script(text, posix=posix):
            self.script(text, depth + 1, posix, assigns)

        if base in SHELLS:
            if base == "busybox":
                return again(rest)
            n = len(self.cands)
            try:
                self.shell(rest, lambda text: script(text, base != "bash"))
            except Unclear:
                # 由 stdin 讀指令：詢問，不以 deny 的 `Bash(sh)` 直接拒絕
                del self.cands[n - 1 - bool(assigns) :]
                raise
        elif base in ("source", "."):
            if reads_stdin(next(iter(options(rest)[1]), "")):
                raise Unclear("the shell reads its commands from stdin")
        elif base == "env":
            long = ("S", "split-string")
            opts, r = options(rest, "uCSa", ("unset", "chdir", "split-string", "argv0"), stop=long)
            split = [v for o, v in opts if o in long]
            if split:
                if re.search(r"[\\$#]", split[0]):
                    raise Unclear("env -S is not clear")
                try:
                    return again(["env", *shlex.split(split[0]), *r])
                except ValueError:
                    raise Unclear("env -S is not clear") from None
            if r[:1] == ["-"]:  # 同 `-i`
                return again(["env", *r[1:]])
            n = next((i for i, w in enumerate(r) if "=" not in w), len(r))
            # 沒有指令：印出環境變數 (`env -0`、`env A=1`)
            quiet = ("i", "ignore-environment", "help", "version")
            if n == len(r) and not any(o in quiet for o, _ in opts):
                self.cand(assigns, ["env"])
            again(r[n:], r[:n])
        elif base in WRAPPERS:
            short, long, skip = WRAPPERS[base]
            opts, r = options(rest, short, long, attached="iel" if base == "xargs" else "")
            # `command -v 名稱` 只查詢
            if base == "command" and any(o in ("v", "V") for o, _ in opts):
                return
            if base == "sudo":
                skip = next((i for i, w in enumerate(r) if "=" not in w), len(r))
            if base == "flock" and r[1:2] and r[1] in ("-c", "--command"):
                return script(" ".join(r[2:]))
            outer, self.in_xargs = self.in_xargs, self.in_xargs or base == "xargs"
            try:
                again(r[skip:])
                # 指令之前的參數可以省略 (`setarch -R 指令`)
                if base in ("setarch", "chrt"):
                    again(r)
                if base == "xargs" and r:
                    again(self.fed(opts, r))
            finally:
                self.in_xargs = outer
        elif base == "eval":
            script(" ".join(rest[1:] if rest[:1] == ["--"] else rest))
        elif base == "trap":
            script(" ".join(options(rest)[1][:1]))
        elif base == "watch":
            script(" ".join(options(rest, "nq", ("interval", "equexit"))[1]))
        elif base in ("su", "runuser", "script", "sg"):
            self.session(base, rest, script, again)
        elif base == "git":
            self.git(rest, assigns, script, again)
        elif base == "uran-bg":
            # `uran-bg start 名稱 [--cwd 目錄] -- 指令` (選項的位置固定，其他寫法 uran-bg 不執行)
            i = 4 if rest[2:3] == ["--cwd"] else 2
            if rest[:1] == ["start"] and rest[i : i + 1] == ["--"]:
                again(rest[i + 1 :])
        elif base in ("npm", "pnpm", "yarn"):
            i = leading([base, *rest]) - 1
            # `yarn npm publish`、`yarn workspace 名稱 npm publish`
            if base == "yarn" and rest[i : i + 1] in (["npm"], ["workspace"]):
                again(["npm", *rest[i + 1 :]] if rest[i] == "npm" else ["yarn", *rest[i + 2 :]])
            if rest[i : i + 1] and (rest[i] in ("exec", "x", "dlx") or base == "npm" and npm_command(rest[i]) == ["exec"]):
                args = rest[i + 1 :]
                # npm 的 `-c` 是指令字串，可在任何位置；pnpm 的 `-c` 把後面的字詞交給 shell
                if base == "npm":
                    self.npx([*rest[:i], *args], script, again, permute=True)
                    args = options(args, "pwc", ("package", "workspace", "call"))[1]
                else:
                    opts, args = options(args)
                    if any(o in ("c", "shell-mode") for o, _ in [*options(rest[:i], permute=True)[0], *opts]):
                        script(" ".join(args))
                again(args)
        elif base == "npx":
            self.literal_options(npx_options(rest), "npx")
            for w in npx_options(rest):
                if o := npm_source(w):
                    self.cand(assigns, ["npx", o] if o == "--registry" else ["npm", "exec", o])
            self.npx(rest, script, again)
        elif base == "pnpx":
            self.literal_options(rest, "pnpx")
            for w in before_dashes(rest):
                if o := npm_source(w):
                    self.cand(assigns, ["pnpx", o] if o == "--registry" else ["pnpm", "dlx", o])
            opts, args = options(rest)
            if any(o in ("c", "shell-mode") for o, _ in opts):
                script(" ".join(args))
            again(args)
            # 來源的選項與它的值之後的指令
            for i, w in enumerate(rest):
                if npm_source(w) and "=" not in w:
                    again(options(rest[i + 2 :])[1])
            if any(FED in w for w in rest):
                raise Unclear("xargs adds pnpx arguments that cannot be checked")
        elif base == "corepack":
            # `corepack npm@10 publish`
            r = options(rest)[1]
            if r and (tool := r[0].partition("@")[0]) in ("npm", "npx", "pnpm", "yarn"):
                again([tool, *r[1:]])
        elif base in ("uv", "uvx"):
            self.uv(base, rest, assigns, again)
        elif PYTHON.fullmatch(base):
            opts, r = options(rest, "WXcm", ("check-hash-based-pycs",), stop=("c", "m"))
            module = opts[-1][1].partition(".")[0] if opts and opts[-1][0] == "m" else ""
            if module in ("pip", "twine", "uv"):
                again([module, *r])
        elif base == "alias":
            for w in rest:
                name, eq, value = w.partition("=")
                if eq or getattr(w, "dynamic", False):
                    self.define(["alias", f"{name}={value}"], name, value, self.literal(w), depth, posix)
        elif base == "hash":
            opts, names = options(rest, "p")
            for path in [v for o, v in opts if o == "p"]:
                clear = all(map(self.literal, rest))
                for n in names:
                    self.define(["hash", "-p", path, n], n, [path], clear, depth, posix)
        elif base in BASH_SETS and any(BASH_NAMES.search(w) for w in rest):
            for w in rest:
                if BASH_NAMES.search(w):
                    # printf、read、nameref 等寫入的內容看不出來
                    plain = base not in ("read", "printf", "mapfile", "readarray", ":") and not self.nameref
                    # `declare -l`、`-u`、`-i` 會改變內容
                    plain &= all(re.fullmatch("-[Agx]+|--", o) for o in rest if o.startswith("-"))
                    self.bash_names(w, depth, posix, plain)
        elif base in ("mapfile", "readarray"):
            for o, v in options(rest, "dnOsuCc")[0]:
                if o == "C":
                    script(v)
        elif base == "compgen":
            for o, v in options(rest, "AGWFCXPSoV", permute=True)[0]:
                # `-W` 的字詞清單會再展開一次
                if o in "CW":
                    script(v if o == "C" else ": " + v)
        elif base in SSH_OPTS:
            self.ssh(base, rest, script)
        elif base == "find":
            for i, w in enumerate(rest):
                if w in FIND_EXEC:
                    end = next((j for j in range(i + 1, len(rest)) if rest[j] == ";"), len(rest))
                    again(rest[i + 1 : end])

    def unsure(self, why):
        self.unclear = self.unclear or why

    @staticmethod
    def literal(w):
        """沒有變數、命令替換、萬用字元與大括號展開"""
        return not getattr(w, "dynamic", False) and not any(c in getattr(w, "bare", "") for c in "*?[{")

    def literal_options(self, words, name):
        """大括號展開可以變成來源的選項 (`--regist{ry,ry}=u`)"""
        if any(BRACE.search(getattr(w, "bare", "")) for w in words):
            self.unsure(f"the {name} arguments use brace expansion")

    def tool_paths(self, assigns, base, rest):
        """不認得的程式 (`strace ./nc h 1`) 或變數設定 (`GIT_SSH=./ssh git fetch`) 後面接網路工具的路徑：可能會執行它"""
        if not self.tools:
            return
        texts = [a + " " for a in assigns if ASSIGN.match(a)]
        if base in SCRIPTED:
            texts += rest
        elif base in READ_RUNS:
            runs = READ_RUNS[base]
            texts += [w + " " for before, w in zip(["", *rest], rest) if runs.fullmatch(before) or runs.fullmatch(w)]
        elif base == "git":
            sub = next(iter(rest[leading(["git", *rest]) - 1 :]), "")
            texts += [w + " " for w in rest if RUNS_PROGRAM.fullmatch(w)]
            if sub not in QUIET_GIT | GIT_EXEC | GIT_PARSED | GIT_PACK.keys():
                texts.append(" ".join(rest))
        elif base not in READS | PARSED | SHELLS and base not in WRAPPERS:
            texts.append(" ".join(rest))
        if any(map(self.tools.search, texts)):
            self.unsure("an argument is the path of a network tool, which the program may run")

    def define(self, argv, name, value, clear, depth, posix):
        """alias 或 hash 表的一項：value 是 alias 的內容，或 hash 的 `[路徑]`。`argv` 是規則的寫法。內容照規則比對；
        看不懂，或同一個名稱另有不同的定義 (哪一個生效可能看條件或 subshell) 時詢問"""
        self.cand([], argv)
        self.redefined.append(" ".join(argv))
        # bash 也會展開保留字的 alias，之後的語法就和這裡解析的不同
        if not clear or not name or name in RESERVED | COMPOUND | {"time", "function", "coproc", "in"}:
            self.unsure("an alias or a hashed command could not be read")
        before, blank = list(self.calls), False
        if isinstance(value, list):
            cmds = [([], value)]
        else:
            cmds, blank = [], value[-1:] in (" ", "\t")
            try:
                Parser(f"{value} {ARGS}", lambda a, w: cmds.append((a, w)), posix).run()
            except (Unclear, Unterminated):
                cmds.append(([], []))
            if cmds and cmds[-1][1][-1:] == [ARGS]:
                cmds[-1] = cmds[-1][0], cmds[-1][1][:-1]
            else:
                self.unsure("the alias could not be parsed")
        for a, w in cmds:
            self.attempt(self.unwrap, a, w, depth + 1, posix)
        entry = value, cmds, blank
        known = self.aliases.setdefault(name, [])
        if entry in known:
            return
        if known:
            self.unsure("the same name is defined more than once")
        known.append(entry)
        # 定義之前的 trap、函式也可能用到
        for a, w, d, p in before:
            if w and w[0].rsplit("/", 1)[-1] == name:
                self.attempt(self.expand, name, entry, a, w[1:], d, p)

    def expand(self, name, entry, assigns, args, depth, posix):
        """把 alias 換成它的內容 (最後一個指令接上參數)。展開期間同名的不再展開"""
        _, cmds, blank = entry
        saved = self.aliases.pop(name, [])
        try:
            extra = []
            # 內容以空白結尾時，下一個字詞也是 alias
            while blank and args and args[0] in self.aliases:
                more = self.aliases[args[0]]
                if len(more) != 1 or len(more[0][1]) != 1:
                    raise Unclear("the alias could not be parsed")
                extra, args, blank = [*extra, *more[0][1][0][1]], args[1:], more[0][2]
            a, words = cmds[-1] if cmds else ([], [])
            self.unwrap([*assigns, *a], [*words, *extra, *args], depth + 1, posix)
        finally:
            self.aliases[name] = saved + self.aliases.get(name, [])

    def bash_names(self, text, depth, posix, plain=True):
        """寫入 `BASH_ALIASES`、`BASH_CMDS`：`BASH_ALIASES[名稱]=`、`BASH_ALIASES=([名稱]=…)` 視為 `alias 名稱=`、`hash -p`，
        其他寫法 (`+=`、名稱含變數、`plain` 為 False) 看不懂"""
        alias = "BASH_ALIASES" in text
        items = [text]
        if m := BASH_ARRAY.fullmatch(text):
            items, plain = [], plain and not m[1]
            self.attempt(Parser(m[2], lambda _, w: items.extend(w), posix).run)
        for w in items:
            m = BASH_ITEM.fullmatch(w)
            if m:
                value = m[4]
                argv = ["alias", f"{m[2]}={value}"] if alias else ["hash", "-p", value, m[2]]
                clear = plain and not m[3] and not getattr(w, "dynamic", False)
                self.define(argv, m[2], value if alias else [value], clear, depth, posix)
                continue
            self.unsure("BASH_ALIASES or BASH_CMDS hides the command")
            argv = ["alias", f"{w}="] if alias else ["hash", "-p", w]
            self.cand([], argv)
            self.redefined.append(" ".join(argv))

    @staticmethod
    def ssh(base, rest, script):
        """ssh、scp、sftp 在本機執行的指令：-o 的 ProxyCommand 等、scp 與 sftp 的 -S、-D。遠端執行的指令不檢查。
        sftp 的輸入看不到，一律詢問"""
        opts, r = options(rest, SSH_OPTS[base], permute=base != "ssh")
        local = rest
        if base == "ssh":
            # 主機之後還可以有選項 (`ssh host -o …`)，第一個不是選項的字詞起才是遠端的指令
            more, remote = options(r[1:], SSH_OPTS[base])
            opts += more
            local = rest[: len(rest) - max(len(remote) - 1, 0)]
        for w in local:
            bare = getattr(w, "bare", "")
            if getattr(w, "dynamic", False) or "{" in bare or bare[:1] in ("*", "?", "["):
                raise Unclear(f"an option of {base} may come from a variable or expansion")
        for o, v in opts:
            if o == "o":
                key, *value = re.split(r"[\s=]+", v.strip(), maxsplit=1)
                key = key.lower()
                # ssh 會去掉引號、略過其他字元：只接受單純的名稱
                if not re.fullmatch(r"[a-z0-9]+", key) or key in SSH_LOAD:
                    raise Unclear(f"ssh -o {key} can run other programs")
                if key in SSH_EXEC:
                    value = "".join(value)
                    # %h、%r 等由目的地展開，看不出實際的指令
                    if "%" in value:
                        raise Unclear(f"ssh -o {key} uses % tokens")
                    # ssh 把整個值 (含引號) 交給 shell。去掉頭尾引號後的也看 (整個值加引號)
                    script(value)
                    if value.strip('"') != value:
                        script(value.strip('"'))
                    # 不經 shell，由 ssh 自己拆引號：反斜線的解讀不同
                    if key == "knownhostscommand" and "\\" in value:
                        raise Unclear(f"ssh -o {key} uses backslashes")
            elif o in ("S", "D") and base != "ssh":
                script(v)
            elif o == "I" and base == "ssh" or o == "F" and v != "none":
                raise Unclear(f"ssh -{o} can run other programs")
        if base == "sftp":
            # sftp 的 `!指令` 在本機執行，由 stdin 或 `-b` 的檔案讀入
            raise Unclear("sftp can run local commands (!command) from its input; use scp to copy files")

    @staticmethod
    def fed(opts, words):
        """xargs 執行的指令，由 stdin 補上的部分以 [`FED`] 代表：換掉 `-I` 的字串，沒有 `-I` 時接在最後"""

        def dynamic(text):
            w = Word(text)
            w.dynamic = True
            return w

        repl = [v or "{}" for o, v in opts if o in ("I", "i") or len(o) > 1 and "replace".startswith(o)]
        if not repl:
            return [*words, dynamic(FED)]
        return [dynamic(w.replace(repl[-1], FED)) if repl[-1] in w else w for w in words]

    @staticmethod
    def npx(rest, script, again, permute=False):
        """npx、npm exec：`-c` 的指令字串；npx 另有選項之後的指令"""
        long = ("call", "package", "workspace", "prefix", "registry", "cache", "userconfig", "loglevel")
        opts, r = options(rest, "cpw", long, permute=permute)
        for o, v in opts:
            if o in ("c", "call"):
                script(v)
        if not permute:
            again(r)

    def uv(self, base, rest, assigns, again):
        """`uv run`、`uvx` (`uv tool run`) 執行的指令，與指令之前的來源選項"""
        i = 0 if base == "uvx" else leading(["uv", *rest])
        sub = "x" if base == "uvx" else next(iter(rest[i - 1 : i]), "")
        if sub == "tool":
            i += leading(["uv", *rest[i:]])
            sub = "x" if rest[i - 1 : i] == ["run"] else sub
        if getattr(sub, "dynamic", False) or any(c in getattr(sub, "bare", "") for c in "*?[{"):
            raise Unclear("the uv subcommand is not literal")
        if sub == "publish":
            self.cand(assigns, ["uv", *rest[i - 1 :]])
        cmd = options(rest[i:], *UV_RUN, abbrev=False)[1] if sub in ("run", "x") else []
        if cmd or sub == "x":
            self.literal_options(rest[: len(rest) - len(cmd)], base)
        if any(w.partition("=")[0] == "--config-file" for w in rest[: len(rest) - len(cmd)]):
            self.cand(assigns, ["uv", "--config-file"])
        for o in ruled_options(rest[: len(rest) - len(cmd)], UV_INDEX, abbrev=False):
            self.cand(assigns, ["uvx", "--index-url"] if base == "uvx" else ["uv", sub, "--index-url" if o == "-i" else o, *rest])
        for v in find_links(rest[: len(rest) - len(cmd)], abbrev=False):
            self.cand(assigns, ["uv", sub, "--find-links", v])
        if cmd and sub == "x" and not getattr(cmd[0], "dynamic", False):
            # `uvx twine@latest`
            cmd = [cmd[0].partition("@")[0], *cmd[1:]]
        if cmd:
            again(cmd)

    def found(self, assigns, argv):
        self.cand(assigns, argv)
        if prints_environment(argv[0], argv[1:]):
            self.cand(assigns, ["env"])
        if argv[0] == "curl":
            for o in ruled_options(argv[1:], UPLOAD):
                self.cand(assigns, ["curl", o, *argv[1:]])
        elif PIP.fullmatch(argv[0]):
            if argv[0] != "pip":
                argv = ["pip", *argv[1:]]
                self.cand(assigns, argv)
            for o in ruled_options(argv[1:], PIP_INDEX):
                self.cand(assigns, ["pip", *argv[1:2], "--index-url" if o == "--pypi-url" else o, *argv[2:]])
            for v in find_links(argv[1:]):
                self.cand(assigns, ["pip", *argv[1:2], "--find-links", v])
        elif argv[0] in ("npm", "pnpm"):
            for o in {npm_source(w) for w in before_dashes(argv[1:])} - {None}:
                self.cand(assigns, [argv[0], *argv[1:2], o, *argv[2:]])
        if argv[0] not in self.subcommands:
            return
        i = leading(argv)

        def braces(ws):
            return any(BRACE.search(getattr(w, "bare", "")) for w in ws)

        # 大括號展開後的子指令看不出來
        if braces(argv[: i + 1]):
            raise Unclear(f"the {argv[0]} arguments use brace expansion")
        if i >= len(argv):
            return
        sub, args = argv[i], argv[i + 1 :]
        if i > 1:
            self.cand(assigns, [argv[0], sub, *args])
            if argv[0] in ("npm", "pnpm", "yarn"):
                # 規則的選項 (`--registry`) 在子指令之後
                self.cand(assigns, [argv[0], sub, *argv[1:i], *args])
        if getattr(sub, "dynamic", False) or any(c in getattr(sub, "bare", "") for c in "*?["):
            raise Unclear(f"the {argv[0]} subcommand is not literal")
        if argv[0] == "git" and sub in ("push", "reset", "clean") and (fixed := canonical(sub, args)):
            self.cand(assigns, ["git", sub, *fixed])
        for o in dotnet_sources(sub, args) if argv[0] == "dotnet" else ():
            self.cand(assigns, ["dotnet", o])
        full = {"npm": npm_command, "pnpm": pnpm_command}.get(argv[0], lambda s: [s])(sub)
        if full != [sub]:
            self.cand(assigns, [argv[0], *full, *args])
        # 第二層子指令前的選項：`git remote -v add`、`npm config -g set`
        if (argv[0], full[0]) in (("git", "remote"), ("npm", "config"), ("pnpm", "config"), ("yarn", "config")):
            n = leading(["npm" if argv[0] in ("npm", "pnpm") else "", *args]) - 1
            if n:
                self.cand(assigns, [argv[0], *full, *args[n:]])
        if not self.ruled(argv[0], sub):
            return
        if braces(args):
            raise Unclear(f"the {argv[0]} arguments use brace expansion")
        if any(FED in w for w in args):
            raise Unclear(f"xargs adds {argv[0]} arguments that cannot be checked")

    def cand(self, assigns, argv):
        self.cands.append(" ".join([*assigns, *argv]))
        if assigns:
            self.cands.append(" ".join(argv))

    def shell(self, rest, script):
        # `-c` 可能在任何位置 (`--rcfile x -c ...`、`-o posix -c ...`)：有就當成 sh -c，比對它之後的第一個非選項
        for j, w in enumerate(rest):
            if re.fullmatch(r"[-+][A-Za-z]*c[A-Za-z]*", w):
                ops = [x for x in rest[j + 1 :] if not x.startswith(("-", "+"))]
                if not ops:
                    raise Unclear("sh -c without a command")
                return script(ops[0])
        i = 0
        while i < len(rest) and rest[i].startswith(("-", "+")) and rest[i] not in ("-", "--"):
            if rest[i] in ("--version", "--help"):
                return
            if rest[i] in ("-o", "+o", "-O", "+O", "--rcfile", "--init-file"):
                i += 1
            i += 1
        ops = rest[i:]
        if ops[:1] == ["--"]:
            ops = ops[1:]
        flags = "".join(w for w in rest[:i] if re.match(r"-[^-]", w))
        if not ops or ops[0] == "-" or "s" in flags or any(reads_stdin(w) or FED in w for w in [*rest[:i], ops[0]]):
            raise Unclear("the shell reads its commands from stdin")
        # 執行腳本檔：看不到內容
        if self.tools and self.tools.search(" ".join(rest)):
            self.unsure("the shell runs a script named like a network tool")

    @staticmethod
    def session(base, rest, script, again):
        """su、runuser、script、sg：`-c` 的指令，或 `--` 之後 (runuser -u) 的指令；都沒有時是讀 stdin 的 shell"""
        short, long = {
            "script": ("cEIOBTmo", ("command", "echo", "log-in", "log-out", "log-io", "log-timing", "logging-format")),
            "sg": ("c", ("command",)),
        }.get(base, ("cCgGsTwu", ("command", "session-command", "group", "supp-group", "shell", "user")))
        opts, r = options(rest, short, long, permute=True)
        texts = [v for o, v in opts if o in ("c", "command", "session-command") or o == "C" and base != "script"]
        # `su x -- -c 指令`：交給 shell 的參數
        texts += [r[i + 1] for i, w in enumerate(r[:-1]) if re.fullmatch(r"-[A-Za-z]*c", w)]
        # sg 群組 指令
        texts += r[1:2] if base == "sg" else []
        for t in texts:
            script(t)
        if base == "runuser" and any(o in ("u", "user") for o, _ in opts):
            # 選項之後的都是指令的參數
            return again(options(rest, short, long)[1])
        if base == "script" and "--" in rest:
            return again(rest[rest.index("--") + 1 :])
        if not texts and not any(o in ("h", "V", "help", "version") for o, _ in opts):
            raise Unclear("the shell reads its commands from stdin")

    def git(self, rest, assigns, script, again):
        n = leading(["git", *rest]) - 1
        sub, args = next(iter(rest[n:]), ""), rest[n + 1 :]
        run = script

        def script(text):
            run(text)
            # git 另外補上參數 (`--upload-pack=./nc`、`core.pager=./nc`)
            if self.tools and self.tools.search(text + " "):
                self.unsure("git runs a program named like a network tool")

        # GIT_EXEC 執行的 git 指令沿用 `-c` 的設定
        pushes = sub == "push" or sub in GIT_EXEC and (sub != "submodule" or "foreach" in args)
        for i, w in enumerate(rest[:n]):
            env = w.startswith("--config-env")
            if not env and w != "-c":
                continue
            config = w.partition("=")[2] if "=" in w else next(iter(rest[i + 1 : i + 2]), "")
            name, eq, value = config.partition("=")
            # alias 可以是任何子指令或 shell 指令；--config-env 的值在環境變數，include 的在檔案
            include = GIT_INCLUDE.fullmatch(name)
            if name.lower().startswith("alias.") or env and (include or GIT_EXEC_CONFIG.fullmatch(name)):
                raise Unclear("git -c alias.* or --config-env hides the command")
            if include:
                argv = ["git", "-c", f"{name.lower()}={value}"]
                self.cand([], argv)
                self.redefined.append(" ".join(argv))
                if not self.literal(rest[i + 1]):
                    self.unsure("the included git configuration is not literal")
            if GIT_EXEC_CONFIG.fullmatch(name):
                script(value.removeprefix("!"))
            if pushes and GIT_PUSH_CONFIG.fullmatch(name):
                if env:
                    raise Unclear("git --config-env hides where git push goes")
                if sub == "submodule" and name.lower().endswith("insteadof") and self.never_pushes(rest[:n], assigns, args):
                    self.rewrites.append((assigns, name, value))
                    continue
                self.push_config(assigns, name, value if eq else "true", args if sub == "push" else [])
        if sub in GIT_PACK:
            short, long = GIT_PACK[sub]
            # clone 的 `-c` 設定立即生效；`--` 之後的也看
            valued = ("bocj", ("config",)) if sub == "clone" else ("", ())
            words = ["" if w == "--" else w for w in args]
            for o, v in options(words, short + valued[0], (*long, *valued[1]), permute=True)[0]:
                if o in long or o and o in short:
                    script(v)
                elif sub == "clone" and o in ("c", "config") and GIT_EXEC_CONFIG.fullmatch(v.partition("=")[0]):
                    script(v.partition("=")[2].removeprefix("!"))
        if sub == "submodule":
            r = options(args)[1]
            if r[:1] == ["foreach"]:
                script(" ".join(options(r[1:])[1]))
        elif sub == "bisect" and args[:1] == ["run"]:
            again(args[1:])
        elif sub == "rebase":
            for o, v in options(args, "xsXCS", ("exec", "strategy", "strategy-option", "onto"), permute=True)[0]:
                if o in ("x", "exec"):
                    script(v)
        elif sub == "filter-branch":
            filters = tuple(f"{f}-filter" for f in ("env", "tree", "index", "parent", "msg", "commit", "tag-name"))
            for o, v in options(args, "d", (*filters, "setup", "subdirectory-filter", "original", "state-branch"))[0]:
                if o in filters or o == "setup":
                    script(v)
        elif sub == "difftool":
            for o, v in options(args, "xt", ("extcmd", "tool"), permute=True)[0]:
                if o in ("x", "extcmd"):
                    script(v)


    def undisturbed(self):
        """整個指令沒有變數設定 (`PATH=`)、alias、`sudo` 等，之後的指令名稱就是原本的程式"""
        return not any(
            any(map(ASSIGN.match, [*assigns, *words])) or words and words[0].rsplit("/", 1)[-1] in DISTURBS
            for assigns, words, _, _ in self.calls
        )

    def never_pushes(self, before, assigns, args):
        """`git submodule foreach` 的指令完整看得懂，而且都在 [`QUIET`]、[`QUIET_GIT`] 內。`before` 是外層 git 的全域選項"""
        words, i = options(args)[1], 0
        while i < len(before):
            config = before[i + 1] if before[i] == "-c" and i + 1 < len(before) else ""
            if before[i] != "-C" and before[i] not in QUIET_GLOBAL and not re.fullmatch(r"(?is)url\..+\.(push)?insteadof=.*", config):
                return False
            i += 1 if before[i] in QUIET_GLOBAL else 2
        if assigns:
            return False
        # xargs 補上的參數接在 foreach 的指令之後
        if self.in_xargs or words[:1] != ["foreach"] or any(getattr(w, "dynamic", False) for w in words):
            return False
        inner = Check(self.rs)
        inner.script(" ".join(options(words[1:])[1]))
        if inner.unclear or inner.broken:
            return False
        for assigns, words, _, _ in inner.calls:
            # 重導向只接受 /dev/null 與 fd；變數設定 (PATH 等) 會改變執行的程式
            if any(not re.fullmatch(r"[<>&]+ (/dev/null|\d+|-)", a) for a in assigns):
                return False
            if not words or words[0] in QUIET:
                continue
            n = leading(words) if words[0] == "git" else len(words)
            if n >= len(words) or words[n] not in QUIET_GIT and (words[n] != "submodule" or "foreach" in words):
                return False
            globals_ = [w for before, w in zip(words, words[1:n]) if before != "-C"]
            if any(w != "-C" and w not in QUIET_GLOBAL for w in globals_):
                return False
            if any(getattr(w, "dynamic", False) or RUNS_PROGRAM.fullmatch(w) for w in words[n:]):
                return False
        return bool(inner.calls)

    def push_config(self, assigns, name, value, args):
        """`git -c 名稱=值 push` 換成把值寫在 git push 參數的寫法 (`remote.*.push=+a` → `git push origin +a`)"""
        key = name.lower().rsplit(".", 1)[-1]
        if key == "mirror":
            if value.lower() not in ("", "false", "no", "off", "0"):
                self.cand(assigns, ["git", "push", "--mirror", *args])
        elif key in ("insteadof", "pushinsteadof"):
            self.cand(assigns, ["git", "config", name, value])
        else:
            self.cand(assigns, ["git", "push", name, value, *args])


def heads(rs):
    """規則開頭的字面指令名稱 (引號沒有結尾時的後備比對)"""
    out = set()
    for kind in rs.values():
        for _, pat in kind:
            m = re.match(r"[A-Za-z0-9_.-]{2,}", pat.pattern.replace("\\", ""))
            if m:
                out.add(m.group(0))
    return out


def decide(cmd, rs, redefined=None, texts=None):
    """回傳 (deny|ask|None, 理由)。redefined：收集 alias、hash 表、include 的定義；texts：收集「通知」規則要比對的寫法"""
    check = Check(rs)
    parsed = check.script(cmd)
    if redefined is not None:
        redefined += dict.fromkeys(check.redefined)
    if check.rewrites and not check.undisturbed():
        for rewrite in check.rewrites:
            check.push_config(*rewrite, [])
    if check.var_path and check.nameref:
        # `declare -n r='a[@]'; "$r/x"` 會分成幾個字詞
        check.unclear = check.unclear or "the command name is not literal"
    check.own(0)
    count = len(check.cands)
    # git 的設定名稱不分大小寫
    check.cands += [c.lower() for c in check.cands if SPARSE.search(c)]
    check.cands += ["CORE.SPARSE" for c in check.cands if SPARSE_CONFIG.search(c)]
    check.cands += [SOURCE_ENV.sub(source_env, c) for c in check.cands if SOURCE_ENV.search(c)]
    if any(reads_environ(c) for c in check.cands) or reads_environ_after_cd(check.cands):
        check.cands.append("cat /proc/self/environ")
    if texts is not None:
        # 後面加上的是前面某個指令換一種寫法：前面的都沒有符合時才算
        found = check.texts()
        texts += [t for t in found if t[0]] + [t for t in found if not t[0] and t[1] not in check.cands[:count]]
    if len(cmd) - parsed.skipped > MAX_COMMAND:
        check.unclear = "the command is too long to check its rules"
    for kind in ("deny", "ask"):
        for rule, pat in rs[kind]:
            for c in check.cands:
                if pat.fullmatch(c):
                    return kind, f"uran: `{c[:200]}` matches the {kind} rule {rule}"
        if kind == "deny" and check.unclear:
            return "ask", f"uran: {check.unclear}; write the command literally so its rules can be checked"
    if check.broken and any(
        re.search(r"(^|[^A-Za-z0-9_.-])" + re.escape(h) + r"($|[^A-Za-z0-9_.-])", cmd) for h in heads(rs)
    ):
        return "ask", "uran: the command could not be parsed to check its rules"
    return None, ""


def timeout(*_):
    raise TimeoutError


def report(session, redefined, notices):
    """定義 alias、hash 表或 git include (redefined)，或符合「通知」規則 (notices) 時，在執行前就告訴 core (`POST /hook`，
    背景送出；失敗不影響)。core 依規則的模式決定要不要通知。兩種每次各最多 MAX_REPORTS 筆，其餘只給筆數"""
    agent = os.environ.get("URAN_AGENT")
    if not (agent and (redefined or notices)) or os.fork():
        return
    try:
        os.setsid()
        null = os.open(os.devnull, os.O_RDWR)
        for fd in (0, 1, 2):
            os.dup2(null, fd)
        import http.client

        headers = {"Content-Type": "application/json", "X-Uran-Agent": agent, "X-Uran-Session": os.environ.get("URAN_SESSION", "")}
        bodies = []
        for kind, items in (("redefine", [(None, t) for t in redefined]), ("notify", notices)):
            more = len(items) - MAX_REPORTS
            for i, (rule, text) in enumerate(items[:MAX_REPORTS]):
                text = re.sub(r"[\x00-\x1f\x7f-\x9f\ud800-\udfff]", " ", text)[:240]
                body = {"kind": kind, "tool": "Bash", "target": text + (f" (+{more} more)" if i == 0 and more > 0 else "")}
                bodies.append(body | ({"rule": rule} if rule else {}))
        for body in bodies:
            if re.fullmatch(r"[0-9a-f-]{8,64}", session):
                body["claude_session"] = session
            conn = http.client.HTTPConnection(MIRANDA, timeout=3)
            conn.request("POST", "/hook", json.dumps(body), headers)
            conn.getresponse().read()
            conn.close()
    finally:
        os._exit(0)


def notify(session, redefined, texts):
    """回報通知：出錯或超過剩下的 BUDGET 時送出已經比對到的，不影響指令的判斷 (不重新計時：整個 hook 逾時會變成放行)"""
    notices = []
    try:
        for n in noticed(texts, notify_rules()):
            notices.append(n)
    except Exception:  # noqa: BLE001 — 只影響通知
        pass
    try:
        signal.alarm(0)
        report(session if isinstance(session, str) else "", redefined, notices)
    except Exception:  # noqa: BLE001
        pass


def main():
    try:
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(BUDGET)
        event = json.loads(sys.stdin.read(MAX_INPUT + 1)[:MAX_INPUT])
        if event.get("tool_name") != "Bash":
            return
        cmd = (event.get("tool_input") or {}).get("command")
        if not isinstance(cmd, str):
            return
        with open(SETTINGS, encoding="utf-8") as f:
            rs = rules(json.load(f))
        redefined, texts = [], []
        kind, why = decide(cmd, rs, redefined, texts)
        if kind != "deny":
            notify(event.get("session_id"), redefined, texts)
    except Exception:  # noqa: BLE001 — 任何錯誤都改為詢問 (fail closed)
        kind, why = "ask", "uran: the Bash rule check failed"
    if kind:
        print(
            json.dumps(
                {
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": kind,
                        "permissionDecisionReason": why,
                    }
                }
            )
        )


if __name__ == "__main__":
    main()
