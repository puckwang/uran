#!/usr/bin/env python3
"""uran：呼叫工具前，把要送到外部的內容交給 core 比對使用者設定的字串與 Pattern (PreToolUse，以 `python3 -I` 執行)。

`/secrets/.scan` 存在時才執行，內容是要檢查的工具類別；規則的值不在容器內。core 只回動作、規則名稱與位置。

- Bash、Monitor：指令的原文，與展開環境變數、去掉引號後的；另讀它執行的 script、curl 等送出的檔案
- WebFetch、WebSearch、外部 MCP Server 的 tool：每一個參數
- Write、Edit、NotebookEdit：寫入的內容 (預設不查)
- 只在本機執行的指令 (git commit、grep 等) 不查；uran 自己的 tool 由 core 檢查
- 指令把 git 記錄的作者送到網路時詢問：這裡不讀取它的值

問不到 core、逾時或出錯時擋下 (fail closed)。只防不小心：script 執行時才取得的值、壓縮或加密的內容看不到。
"""

import importlib.machinery
import importlib.util
import json
import os
import re
import signal
import stat
import sys
import time

SCAN = "/secrets/.scan"
BASH_RULES = "/opt/uran/hooks/bash-rules.py"
MIRANDA = "miranda:8080"
ALL = {"commands", "scripts", "web", "mcp", "posts", "files"}
# 整個 hook 的秒數 (managed-settings 的逾時更長)；問 core 重試到幾秒，與開始後最晚到幾秒
BUDGET = 9
RETRY = 6.0
LAST = 8.0
START = time.monotonic()
# 位置名稱的 bytes (core 最多收 200)
MAX_NAME = 180
# 參數合計的字數，超過時詢問；每個檔案最多讀幾個 bytes、最多幾個檔案
MAX_TEXT = 256 * 1024
MAX_FILE = 256 * 1024
MAX_FILES = 20
# 一段的字數、相鄰兩段重疊的字數 (最長的字串 500 字以 %XX 編碼) 與一次請求的 bytes (miranda 的 body 上限 256 KiB)
PIECE = 24 * 1024
OVERLAP = 6 * 1024
BODY = 200 * 1024

# 不會連線的指令。整串都是這些時略過
LOCAL = frozenset(
    "[ basename cat cd cmp column comm cp cut date diff dirname du echo egrep false fgrep file fold grep head jq ls "
    "md5sum mkdir mv nl od paste popd printf pushd pwd readlink realpath rg rm rmdir seq sha256sum sort stat strings "
    "tac tail test touch tr tree true uniq wc xxd".split()
)
GIT_LOCAL = frozenset(
    "add blame branch cat-file check-ignore checkout cherry-pick commit config describe diff grep log ls-files "
    "merge merge-base mv rebase reflog reset restore rev-list rev-parse revert rm shortlog show stash status switch "
    "tag worktree".split()
)
# 執行檔案內容的程式：第一個不是選項的參數是 script
RUNNERS = re.compile(r"(?:python|pypy)[\d.]*|node|nodejs|deno|bun|tsx|ts-node|ruby|perl|php|lua|Rscript|source|\.")
SHELLS = frozenset("sh bash dash zsh ksh ash mksh".split())
# 後面接內容 (不是檔案) 的選項，單字母的可以和別的合寫 (`-Bc`、`-ne`)；與後面接一個值的選項
INLINE = {"python": "cm", "node": "ep", "nodejs": "ep", "ruby": "e", "perl": "eE", "php": "r", "lua": "e", "Rscript": "e"}
INLINE_LONG = ("--eval", "--print")
VALUED = {
    "python": ("-W", "-X"),
    "node": ("-r", "--require", "--import", "--loader", "--experimental-loader", "-C", "--conditions"),
    "ruby": ("-I", "-r", "-C"),
    "perl": ("-I",),
    "php": ("-c", "-d", "-z"),
    "lua": ("-l",),
}
# 送出檔案內容的程式，與後面接檔案的選項
SENDERS = frozenset("curl wget http https xh xhs curlie gh glab".split())
FILE_OPTIONS = frozenset("-K --config -T --upload-file --post-file --body-file --input".split())
NETWORK = SENDERS | frozenset("nc ncat netcat socat telnet ssh scp sftp rsync ftp mail sendmail openssl".split())
VARIABLE = re.compile(r"\$(?:([A-Za-z_]\w*)|\{([A-Za-z_]\w*)\})")
AUTHOR = re.compile(r"%[ac][eEnN]|%\((?:author|committer)")


class Ask(Exception):
    pass


class Late(BaseException):
    """整個 hook 用完時間：不是 Exception，途中的 except 不會吞掉"""


def load_rules():
    """`bash-rules.py` 的 bash Parser"""
    sys.dont_write_bytecode = True
    loader = importlib.machinery.SourceFileLoader("bash_rules", BASH_RULES)
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader("bash_rules", loader))
    loader.exec_module(module)
    return module


def filled(text):
    """展開環境變數。使用者給 Agent 的 secret 與登入的 token 不展開：它們的值不送出容器"""
    hidden = {*os.environ.get("URAN_SECRETS", "").split(","), "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "GITHUB_TOKEN"}

    def value(m):
        name = m[1] or m[2]
        v = os.environ.get(name)
        return m[0] if v is None or name in hidden or len(v) > 4096 else v

    return VARIABLE.sub(value, text)


def subcommand(rest):
    """git 的子指令與它的參數；前面只能有 `-C <目錄>` 與 `--no-pager` (`-c` 可以設定成執行別的程式)"""
    while rest:
        if rest[0] == "-C":
            rest = rest[2:]
        elif rest[0] == "--no-pager":
            rest = rest[1:]
        else:
            return rest[0], rest[1:]
    return "", []


class Command:
    """一串 shell 指令要檢查的內容"""

    def __init__(self, text, cwd):
        self.text, self.cwd = text, cwd if isinstance(cwd, str) else "/"
        self.check = load_rules().Check({"deny": [], "ask": []})
        self.check.script(text)
        # (名稱, 參數, 原本的寫法)，依執行的順序
        self.calls = [(w[0].rsplit("/", 1)[-1], list(w[1:]), str(w[0])) for _, w, *_ in self.check.calls if w]

    def local(self):
        """每個指令都只在本機執行。看不出來的都不算"""
        c = self.check
        if c.unclear or c.broken or c.aliases or c.redefined or c.rewrites or c.var_path:
            return False
        # `PATH=… cat x`、`GIT_PAGER=… git log`：不一定是原本的指令
        if re.search(r"/dev/(tcp|udp)", self.text) or any(assigns for assigns, *_ in c.calls):
            return False
        return bool(self.calls) and all(
            "/" not in full and (name in LOCAL or name == "git" and subcommand(rest)[0] in GIT_LOCAL)
            for name, rest, full in self.calls
        )

    def derived(self):
        """展開變數、去掉引號後的寫法；和原文一樣時為空"""
        words = "\n".join(" ".join(map(str, [*assigns, *words])) for assigns, words, *_ in self.check.calls)
        out = [t for t in dict.fromkeys((filled(self.text), filled(words))) if t != self.text]
        return "\n".join(out)[:MAX_TEXT]

    def author(self):
        """指令取出 git 記錄的作者，又有連線的程式：看不到它的值，請使用者決定"""
        if not any(name in NETWORK for name, *_ in self.calls):
            return
        for name, rest, _ in self.calls:
            sub, args = subcommand(rest) if name == "git" else ("", [])
            reads = sub == "config" and any(a.lower().startswith("user.") for a in args)
            shows = sub in ("log", "show", "for-each-ref", "shortlog") and any(AUTHOR.search(a) for a in args)
            if reads or shows:
                raise Ask("the command sends the author recorded in git over the network; uran does not read its value")

    def files(self):
        """指令執行的 script 與送出的檔案 (寫法, 路徑)"""
        cwd, out = self.cwd, []

        def add(path):
            path = os.path.expanduser(filled(str(path)))
            if path and path != "-":
                out.append((path, os.path.join(cwd, path)))

        for name, rest, full in self.calls:
            if name == "cd" and rest:
                cwd = os.path.join(cwd, os.path.expanduser(filled(rest[-1])))
            elif name in SENDERS:
                for i, w in enumerate(rest):
                    option, _, value = w.partition("=")
                    if w in FILE_OPTIONS and i + 1 < len(rest):
                        add(rest[i + 1])
                    elif option in FILE_OPTIONS and value:
                        add(value)
                    # gh 的 `-F 檔案` 是 `--body-file`；`-F key=value` 由下面的寫法處理
                    elif w == "-F" and name in ("gh", "glab") and i + 1 < len(rest) and "=" not in rest[i + 1]:
                        add(rest[i + 1])
                    # `-Kfile`、`-sT file`
                    elif m := re.match(r"-[A-Za-z]*?[KT](.*)", w):
                        if value := m[1] or (rest[i + 1] if i + 1 < len(rest) else ""):
                            add(value)
                    # `--data-urlencode name@檔案`
                    elif option == "--data-urlencode":
                        given = value if "=" in w else rest[i + 1] if i + 1 < len(rest) else ""
                        if "@" in given and "=" not in given.partition("@")[0]:
                            add(given.partition("@")[2])
                    # `@檔案`、`f=@檔案`、`f=<檔案`、`-d@檔案`
                    elif m := re.match(r"(?:-[A-Za-z]+|[^@<=]*=)?[@<]([^;]+)", w):
                        add(m[1])
            else:
                if RUNNERS.fullmatch(name) or name in SHELLS:
                    self.script_of(name, rest, add)
                if "/" in full:
                    add(full)
        return list(dict.fromkeys(out))

    @staticmethod
    def script_of(name, rest, add):
        kind = "python" if re.match("python|pypy", name) else name
        shell, inline = name in SHELLS, INLINE.get(kind, "")
        words = iter(map(str, rest))
        for w in words:
            letters = w[1:] if re.fullmatch(r"[-+][A-Za-z]+", w) else ""
            # 內容就在指令中，或是模組的名稱
            if shell and w[0:1] == "-" and "c" in letters or letters and letters[-1] in inline or w in INLINE_LONG:
                return
            if shell and (letters[-1:] in ("o", "O") and letters or w in ("--rcfile", "--init-file")) or w in VALUED.get(kind, ()):
                # 會先載入的檔案 (`--rcfile`、`--require`) 也查；其他的值不是檔案，讀不到就略過
                add(next(words, ""))
            elif not (w.startswith(("-", "+")) or name in ("deno", "bun") and w == "run"):
                return add(w)


def read(path):
    """一般的文字檔的開頭；不是時為 None"""
    real = os.path.realpath(path)
    # 使用者給的機密檔案：值不送出容器
    if real.startswith(("/secrets/", "/proc/", "/sys/", "/dev/")):
        return None
    try:
        fd = os.open(real, os.O_RDONLY | os.O_NONBLOCK | os.O_NOCTTY)
    except OSError:
        return None
    with os.fdopen(fd, "rb") as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return None
        body = f.read(MAX_FILE)
    return None if b"\0" in body[:1024] else body.decode(errors="replace")


def strings(value, at=""):
    """參數中的每個字串與 key：(位置, 文字)"""
    if isinstance(value, str):
        yield at or "input", value
    elif isinstance(value, dict):
        for k, v in value.items():
            inner = f"{at}.{k}" if at else str(k)
            yield f"{inner} (name)", str(k)
            yield from strings(v, inner)
    elif isinstance(value, list):
        for i, v in enumerate(value):
            yield from strings(v, f"{at}.{i}" if at else str(i))


def command_parts(tool, text, cwd, on):
    c = Command(text, cwd)
    if c.local():
        return
    if "commands" in on:
        c.author()
        yield "commands", f"{tool} command", text, False
        if derived := c.derived():
            yield "commands", f"{tool} command after its variables and quotes are expanded", derived, True
    if "scripts" in on:
        files = c.files()
        if len(files) > MAX_FILES:
            raise Ask(f"the command uses more than {MAX_FILES} files")
        for name, path in files:
            if body := read(path):
                yield "scripts", name, body, False


def parts(event, on):
    """要檢查的 (類別, 名稱, 文字, 是不是換一種寫法)"""
    tool, given = event["tool_name"], event.get("tool_input")
    if tool in ("Bash", "Monitor"):
        if not on & {"commands", "scripts"}:
            return
        command = given.get("command")
        if isinstance(command, str):
            yield from command_parts(tool, command, event.get("cwd"), on)
        if "commands" in on:
            # Monitor 的其他來源 (例如 WebSocket 的網址)
            rest = {k: v for k, v in given.items() if k not in ("command", "description")}
            yield from (("commands", f"{tool} {n}", t, False) for n, t in strings(rest) if not n.endswith(" (name)"))
    elif tool in ("Write", "Edit", "MultiEdit", "NotebookEdit"):
        if "files" in on:
            wanted = re.compile(r"(?:^|\.)(?:content|new_string|new_source)$")
            yield from (("files", f"{tool} {n}", t, False) for n, t in strings(given) if wanted.search(n))
    else:
        kind = "web" if tool in ("WebFetch", "WebSearch") else "mcp" if tool.startswith("mcp__") else None
        # uran 自己的 tool 寫到 GitLab、GitHub 的內容由 core 檢查
        if kind in on and not tool.startswith("mcp__uran__"):
            yield from ((kind, f"{tool} {n}", t, False) for n, t in strings(given))


def clip(name):
    """留結尾 (檔名、最內層的欄位)"""
    raw = name.encode(errors="replace")
    return name if len(raw) <= MAX_NAME else "…" + raw[-MAX_NAME + 3 :].decode(errors="ignore")


def pieces(found):
    """分成一次請求放得下的段落，帶著第一個字的行與字"""
    for kind, name, text, derived in found:
        # JSON 放不下的 surrogate 換成一個字，位置不變
        text = re.sub(r"[\ud800-\udfff]", "?", text)
        name = clip(name)
        for at in range(0, max(1, len(text) - OVERLAP), PIECE - OVERLAP):
            line = text.count("\n", 0, at) + 1
            column = at - text.rfind("\n", 0, at)
            if piece := text[at : at + PIECE]:
                yield {"tool": kind, "name": name, "text": piece, "line": line, "column": column, "derived": derived}


def batches(call, found):
    batch, size = [], 0
    for p in pieces(found):
        n = len(json.dumps(p, ensure_ascii=False).encode()) + 2
        if batch and (size + n > BODY or len(batch) >= 100):
            yield {**call, "parts": batch}
            batch, size = [], 0
        batch.append(p)
        size += n
    if batch:
        yield {**call, "parts": batch}


def ask_core(body, deadline):
    """core 重啟時會有幾秒連不上：重試到 deadline"""
    import http.client

    headers = {"Content-Type": "application/json", "X-Uran-Agent": os.environ.get("URAN_AGENT", ""), "X-Uran-Session": os.environ.get("URAN_SESSION", "")}
    data = json.dumps(body, ensure_ascii=False).encode()
    while (wait := deadline - time.monotonic()) > 0:
        status, out = 503, b""
        try:
            conn = http.client.HTTPConnection(MIRANDA, timeout=min(4, wait))
            try:
                conn.request("POST", "/hook/scan", data, headers)
                answer = conn.getresponse()
                status, out = answer.status, answer.read()
            finally:
                conn.close()
        except (OSError, http.client.HTTPException):
            status = 503
        if status == 200:
            answer = json.loads(out)
            if answer["action"] not in (None, "notify", "ask", "block"):
                raise ValueError("unexpected answer")
            return answer["action"], str(answer.get("message") or "")
        if status != 503:
            raise OSError(f"uran refused the check ({status})")
        time.sleep(0.5)
    raise OSError("uran core did not answer")


def decide(event, on):
    # core 以呼叫的 id 對到權限詢問：在上面寫出原因，而且只由使用者回答
    call, deadline = {"tool": event["tool_name"], "tool_use_id": str(event.get("tool_use_id") or "")}, START + LAST
    try:
        found = list(parts(event, on))
        if sum(len(t) for kind, _, t, derived in found if kind != "scripts" and not derived) > MAX_TEXT:
            raise Ask("the input is too long to check against the user's scan rules")
    except Ask as e:
        ask_core({**call, "parts": [], "why": str(e)}, deadline)
        return "ask", f"uran: {e}"
    deadline, ask = min(time.monotonic() + RETRY, deadline), None
    for body in batches(call, found):
        action, message = ask_core(body, deadline)
        if action == "block":
            return "deny", message
        if action == "ask":
            ask = ask or message
    return ("ask", ask) if ask else (None, "")


def timeout(*_):
    raise Late("the check took too long")


def main():
    try:
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(BUDGET)
        event = json.load(sys.stdin)
        try:
            with open(SCAN, encoding="utf-8") as f:
                on = set(f.read().split())
        except FileNotFoundError:
            # 剛剛移除規則或關閉
            return
        # 不認得的內容：全部都查
        kind, why = decide(event, on if on and on <= ALL else ALL)
    except (Exception, Late) as e:  # noqa: BLE001 — 任何錯誤都擋下 (fail closed)
        why = f"uran: the content could not be checked against the user's scan rules ({type(e).__name__}: {str(e)[:120]}). "
        kind, why = "deny", why + "Nothing was run. Try again; if it keeps failing, tell the user that uran's scan is not working (`uran status`)."
    if kind:
        out = {"hookEventName": "PreToolUse", "permissionDecision": kind, "permissionDecisionReason": why}
        print(json.dumps({"hookSpecificOutput": out}))


if __name__ == "__main__":
    main()
