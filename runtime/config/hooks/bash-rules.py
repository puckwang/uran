#!/usr/bin/env python3
"""uran：Bash 規則的指令解析 (PreToolUse，matcher Bash；以 `python3 -I` 執行，不載入 cwd 的模組)。

Claude Code 以字串比對 managed-settings 的 `Bash(...)` deny、ask 規則，`sh -c "uran-bg start"`、
`env X=1 git push --force`、`/usr/local/bin/uran-bg start`、`$(uran-bg start)` 這類寫法比對不到。
這裡把指令拆成各個簡單指令 (`;`、`&&`、`||`、`|`、`&`、換行、`$(...)`、反引號)，去掉引號、
路徑、包裝指令 (sh -c、env、timeout、xargs、eval ...) 與 git 的全域選項 (-C、-c ...) 後再比對同一份規則：
符合 deny 回 deny，符合 ask 回 ask，其餘不輸出 (照 Claude Code 原本的判斷)。

看不出要執行什麼時 (指令名稱是變數、`echo ... | sh` 由 stdin 讀指令、包裝過深) 回 ask (fail closed)。
解析失敗 (引號不成對等) 時，原文含任一規則的指令名稱就回 ask。
程式例外也回 ask。擋不住：先寫成腳本檔再執行、其他直譯器 (python -c 等) 內呼叫。
"""

import json
import re
import shlex
import signal
import sys

SETTINGS = "/etc/claude-code/managed-settings.json"
MAX_DEPTH = 8
MAX_INPUT = 1 << 20
# heredoc 以外的部分超過這個長度時詢問；檢查超過 BUDGET 秒也詢問 (Claude Code 的 hook 逾時會照原本的判斷放行)
MAX_COMMAND = 16384
BUDGET = 3

SHELLS = {"sh", "bash", "dash", "zsh", "ksh", "ash", "mksh", "busybox"}
RESERVED = {"!", "{", "}", "(", ")", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "in"}
ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# 重導向的字詞：(運算子, 同一個字詞裡的目標)；目標為空時下一個字詞是目標
REDIRECT = re.compile(r"^\d*(>>|>\||<>|<<<|<<-?|>|<)(.*)$", re.S)
SEPARATORS = set(";&|()`\n")
# git 子指令前另吃一個參數的全域選項
GIT_OPTS = ("-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source")
FIND_EXEC = ("-exec", "-execdir", "-ok", "-okdir")
# 單引號內的 `$`、反引號 (文字，不是命令替換) 在拆字詞時的替身
MASK = {"$": "\ue000", "`": "\ue001"}
# plain() 看不準的地方 (雙引號內、外都是；只在雙引號外)
UNSURE_QUOTED = re.compile(r"`|\$\[|\$\(\(|\$\{(?!\w+\})")
UNSURE = re.compile(r"\$'|\(\(|\[\[|(?<=[?*+@!=])\(|(?<=\w)\[")
UNMASK = str.maketrans({v: k for k, v in MASK.items()})


class Unclear(Exception):
    """看不出要執行什麼"""


def rules(settings):
    perms = settings.get("permissions") or {}
    out = {}
    for kind in ("deny", "ask"):
        pats = []
        for r in perms.get(kind) or []:
            m = re.fullmatch(r"Bash\((.*)\)", r, re.S) if isinstance(r, str) else None
            if m:
                pats.append((r, re.compile("".join(".*" if c == "*" else re.escape(c) for c in m.group(1)), re.S)))
        out[kind] = pats
    return out


def substitutions(text):
    """`$(...)` (括號成對，可巢狀) 與反引號的內文；不成對時看不出要執行什麼"""
    out, i = [], 0
    while True:
        j, k = text.find("$(", i), text.find("`", i)
        if j < 0 and k < 0:
            return out
        if k < 0 or 0 <= j < k:
            depth, e = 0, j + 1
            while e < len(text):
                depth += {"(": 1, ")": -1}.get(text[e], 0)
                if depth == 0:
                    break
                e += 1
            if depth:
                raise Unclear("a command substitution is not closed")
            out.append(text[j + 2 : e])
            i = e + 1
        else:
            e = text.find("`", k + 1)
            if e < 0:
                raise Unclear("a backquote is not closed")
            out.append(text[k + 1 : e])
            i = e + 1


def plain(text):
    """去掉沒加引號的註解，單引號內的 `$`、反引號換成替身 (MASK)。回傳 (結果, 是否看完全部)。
    看不準的地方就停下，其後照原樣保留：引號內的命令替換、`${...}` 運算式、反引號、`$'`、`((`、`[[`、陣列、extglob
    (那裡的 `#` 不一定是註解，誤刪會漏掉後面的指令)"""
    out, i, quoted = [], 0, False
    start = True  # 在字詞的開頭 (`#` 是註解)
    while i < len(text):
        c = text[i]
        if UNSURE_QUOTED.match(text, i) or (text.startswith("$(", i) if quoted else UNSURE.match(text, i)):
            return "".join(out) + text[i:], False
        if c == "\\":
            out.append(text[i : i + 2])
            # 接續下一行的 `\` 不算字元，字詞的狀態不變
            start = start and text[i + 1 : i + 2] == "\n"
            i += 2
            continue
        if quoted:
            quoted = c != '"'
        elif c == '"':
            quoted, start = True, False
        elif c == "'":
            e = text.find("'", i + 1)
            if e < 0:
                return "".join(out) + text[i:], False
            out.append("".join(MASK.get(x, x) for x in text[i : e + 1]))
            i, start = e + 1, False
            continue
        elif c == "#" and start:
            e = text.find("\n", i)
            i = len(text) if e < 0 else e
            continue
        else:
            start = c in " \t\n;&|()"
        out.append(c)
        i += 1
    return "".join(out), True


def strip_heredocs(cmd):
    """heredoc 的內文是資料：去掉 (到結束標記那一行為止)，只留其中的命令替換 (沒加引號的標記時 shell 會執行)。
    `<<` 要是沒加引號的運算子 (逐行累積到引號成對再拆字詞；`<<<` 與引號內的 `<<` 不算)；找不到結束標記時看不出來"""
    lines = cmd.split("\n")
    out, buf, i = [], [], 0
    sure = not any(m in cmd for m in MASK.values())
    while i < len(lines):
        buf.append(lines[i])
        i += 1
        text = "\n".join(buf)
        # 一旦看不準，之後的行也不去註解 (`${x:-`、陣列可以跨行)
        text, seen_all = plain(text) if sure else (text, False)
        try:
            lex = shlex.shlex(text, posix=True, punctuation_chars=";&|()`<>")
            lex.whitespace_split = True
            lex.commenters = ""
            toks = list(lex)
        except ValueError:
            continue
        out.append(text)
        buf, sure = [], seen_all
        for n, t in enumerate(toks[:-1]):
            if t not in ("<<", "<<-"):
                continue
            end = toks[n + 1].translate(UNMASK)
            if t == "<<" and end.startswith("-"):
                end = end[1:]
            body = []
            while i < len(lines) and lines[i].strip() != end:
                body.append(lines[i])
                i += 1
            if i >= len(lines):
                raise Unclear("a heredoc is not terminated")
            i += 1
            out.extend(substitutions("\n".join(body)))
    if buf:
        out.append(text)
    return "\n".join(out)


def tokens(cmd):
    # `2>&1`、`<&3`、`&>x`、`&>>x` 的 `&` 不是分隔符號
    cmd = re.sub(r"([<>])&", r"\1", cmd).replace("&>", ">")
    lex = shlex.shlex(cmd, posix=True, punctuation_chars=";&|()`\n")
    lex.whitespace = " \t\r"
    lex.whitespace_split = True
    lex.commenters = ""
    return list(lex)


def segments(cmd):
    """簡單指令的字詞清單；分隔符號 (含 `$(`、反引號) 切開"""
    seg, out = [], []
    # `(` 的堆疊：True 表示 `$(` 出現在指令名稱的位置 (`$(...) args`：指令名稱是命令替換的結果)
    opened, dollar, named = [], False, False
    # 行尾的 `\` 接續下一行 (shell 先去掉 `\` 與換行)；`\\` 是跳脫的反斜線，不接續
    text = re.sub(r"\\(.)", lambda m: "" if m[1] == "\n" else m[0], strip_heredocs(cmd), flags=re.S)
    for t in tokens(text):
        if t and set(t) <= SEPARATORS:
            if seg:
                out.append(seg)
            seg = []
            for c in t:
                if c == "(":
                    opened.append(dollar)
                elif c == ")":
                    named = opened.pop() if opened else False
                    continue
                named = False
            dollar = False
            continue
        if named:
            raise Unclear("the command name is not literal")
        if t == "$":
            dollar = not seg
        else:
            # `a$(b)` 拆成 `a$`、`(`、`b`：`$(` 的 `$` 不屬於字詞
            seg.append(t.removesuffix("$") if len(t) > 1 else t)
    if seg:
        out.append(seg)
    # 雙引號內的 `$(...)`、反引號 (shlex 留在字詞裡)：內文也是指令
    plain_out = [[w.translate(UNMASK) for w in words] for words in out]
    for words in out:
        for w in words:
            for inner in substitutions(w):
                plain_out.extend(segments(inner.translate(UNMASK)))
    return plain_out


def skip_opts(words, with_arg=()):
    """略過 `-x` 選項 (with_arg 的選項另吃一個參數)，回傳剩下的字詞"""
    i = 0
    while i < len(words) and words[i].startswith("-") and words[i] != "-":
        if words[i] == "--":
            return words[i + 1 :]
        if words[i] in with_arg:
            i += 1
        i += 1
    return words[i:]


def strip_redirections(words):
    """去掉重導向 (`>x`、`2>x`、`< x`、`>>x`、`<>x`，可在指令名稱之前或參數之間)：
    `>/dev/null uran-bg start`、`uran-bg >x start` 照樣比對。沒有空白的字詞中間的 `<`、`>` 之後也當成重導向 (`uran-bg>x`)"""
    out, skip = [], False
    for w in words:
        if skip:
            skip = False
            continue
        m = REDIRECT.match(w)
        if m:
            skip = not m.group(2)
            continue
        # 有空白的字詞是引號內的字串 (例如 sh -c 的指令)，不拆
        mid = None if re.search(r"\s", w) else re.match(r"(.+?)\d*[<>]", w)
        out.append(mid.group(1) if mid else w)
    return out


def unwrap(words, depth):
    """一個簡單指令 → 實際執行的指令 (去包裝)；回傳 (前置的變數設定, argv) 的清單。
    去掉重導向與保留原樣的字詞都比對 (shlex 去掉了引號：`">"` 這種參數分不出是不是重導向)"""
    stripped = strip_redirections(words)
    out = unwrap_one(stripped, depth)
    if stripped != words:
        out += unwrap_one(words, depth)
    return out


def unwrap_one(words, depth):
    if depth > MAX_DEPTH:
        raise Unclear("the command is wrapped too deeply")
    assigns = []
    while words and (words[0] in RESERVED or words[0] in ("coproc", "function") or ASSIGN.match(words[0])):
        # `function 名稱 {`、`coproc 名稱 {`：名稱不是指令
        if words[0] == "function" or words[0] == "coproc" and words[2:3] and words[2] in RESERVED:
            words = words[1:]
        elif ASSIGN.match(words[0]):
            assigns.append(words[0])
        words = words[1:]
    if not words:
        return [(assigns, [])] if assigns else []
    name = words[0]
    if "$" in name or "`" in name:
        raise Unclear("the command name is not literal")
    # 萬用字元、大括號展開 (`{uran-bg,start}`、`uran-b?`)：shell 展開後的名稱看不出來
    if name not in ("[", "[[") and any(c in name for c in "*?[{"):
        raise Unclear("the command name uses glob or brace expansion")
    base = name.rsplit("/", 1)[-1]
    rest = words[1:]
    found = [(assigns, [base] + rest)]

    def again(ws):
        return [(assigns + a, w) for a, w in unwrap(ws, depth + 1)]

    def script(text):
        return [(assigns + a, w) for s in segments(text) for a, w in unwrap(s, depth + 1)]

    if base in SHELLS:
        if base == "busybox" and rest:
            return found + again(rest)
        # `-c` 可能在任何位置 (`--rcfile x -c ...`、`-o posix -c ...`)：有就當成 sh -c，比對它之後的第一個非選項
        for j, w in enumerate(rest):
            if re.fullmatch(r"[-+][A-Za-z]*c[A-Za-z]*", w):
                ops = [x for x in rest[j + 1 :] if not x.startswith(("-", "+"))]
                if not ops:
                    raise Unclear("sh -c without a command")
                return found + script(ops[0])
        i = 0
        while i < len(rest) and rest[i].startswith(("-", "+")) and rest[i] not in ("-", "--"):
            if rest[i] in ("-o", "+o", "-O", "+O", "--rcfile", "--init-file"):
                i += 1
            i += 1
        ops = rest[i:]
        if ops[:1] == ["--"]:
            ops = ops[1:]
        if not ops or ops[0] == "-" or "s" in "".join(w[1:] for w in rest[:i] if w.startswith("-")):
            raise Unclear("the shell reads its commands from stdin")
        return found  # 執行腳本檔：看不到內容
    if base == "env":
        i = 0
        while i < len(rest):
            w = rest[i]
            if w in ("-u", "--unset", "-C", "--chdir"):
                i += 2
            elif w in ("-S", "--split-string"):
                # 只拆第一個參數，其餘原樣接在後面 (`#` 不是註解)
                return found + script(" ".join(rest[i + 1 : i + 2]) + " " + shlex.join(rest[i + 2 :]))
            elif w.startswith("--split-string=") or w.startswith("-S") and len(w) > 2:
                text = w.split("=", 1)[1] if w.startswith("--") else w[2:]
                return found + script(text + " " + shlex.join(rest[i + 1 :]))
            elif w == "--":
                i += 1
                break
            elif w.startswith("-"):
                i += 1
            elif ASSIGN.match(w):
                assigns.append(w)
                i += 1
            else:
                break
        return found + again(rest[i:])
    if base in ("command", "builtin", "nohup", "setsid", "chronic", "stdbuf", "time", "unbuffer"):
        return found + again(skip_opts(rest, ("-o", "-e", "-i")))
    if base == "exec":
        return found + again(skip_opts(rest, ("-a",)))
    if base == "timeout":
        r = skip_opts(rest, ("-s", "--signal", "-k", "--kill-after"))
        return found + again(r[1:])
    if base == "nice":
        return found + again(skip_opts(rest, ("-n", "--adjustment")))
    if base == "ionice":
        return found + again(skip_opts(rest, ("-c", "-n", "-p", "-t")))
    if base in ("sudo", "doas"):
        return found + again(skip_opts(rest, ("-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U")))
    if base == "xargs":
        return found + again(skip_opts(rest, ("-I", "-n", "-P", "-d", "-E", "-L", "-s", "-a", "--delimiter")))
    if base == "flock":
        r = skip_opts(rest, ("-w", "--timeout", "-E", "--conflict-exit-code"))
        r = r[1:]
        if r[:1] in (["-c"], ["--command"]):
            return found + script(" ".join(r[1:]))
        return found + again(r)
    if base == "eval":
        return found + script(" ".join(rest))
    if base == "watch":
        return found + script(" ".join(skip_opts(rest, ("-n", "--interval", "-d"))))
    if base in ("su", "script", "runuser"):
        for i, w in enumerate(rest):
            if w in ("-c", "--command") and i + 1 < len(rest):
                return found + script(rest[i + 1])
        return found
    if base == "git":
        sub = skip_opts(rest, GIT_OPTS)
        return found if sub == rest else found + [(assigns, [base] + sub)]
    if base == "trap":
        return found + script(" ".join(skip_opts(rest)[:1]))
    # `\\;`、`\\(` 會切開字詞：find 其餘的部分以 `-` 開頭
    if base == "find" or name.startswith("-"):
        for i, w in enumerate(words):
            if w in FIND_EXEC and i + 1 < len(words):
                found += again(words[i + 1 :])
        return found
    return found


def commands(cmd):
    """指令中實際會執行的各個指令，各以「變數設定 + argv」與「argv」兩種形式回傳"""
    out = []
    for seg in segments(cmd):
        for assigns, argv in unwrap(seg, 0):
            out.append(" ".join(assigns + argv))
            if assigns and argv:
                out.append(" ".join(argv))
    return out


def heads(rs):
    """規則開頭的字面指令名稱 (解析失敗時的後備比對)"""
    out = set()
    for kind in rs.values():
        for _, pat in kind:
            m = re.match(r"[A-Za-z0-9_.-]{2,}", pat.pattern.replace("\\", ""))
            if m:
                out.add(m.group(0))
    return out


def decide(cmd, rs):
    """回傳 (deny|ask|None, 理由)"""
    try:
        if len(strip_heredocs(cmd)) > MAX_COMMAND:
            return "ask", "uran: the command is too long to check its rules; split it"
        cands = commands(cmd)
    except Unclear as e:
        return "ask", f"uran: {e}; write the command literally so its rules can be checked"
    except ValueError:
        if any(re.search(r"(^|[^A-Za-z0-9_.-])" + re.escape(h) + r"($|[^A-Za-z0-9_.-])", cmd) for h in heads(rs)):
            return "ask", "uran: the command could not be parsed to check its rules"
        return None, ""
    for kind in ("deny", "ask"):
        for rule, pat in rs[kind]:
            for c in cands:
                if pat.fullmatch(c):
                    return kind, f"uran: `{c[:200]}` matches the {kind} rule {rule}"
    return None, ""


def timeout(*_):
    raise TimeoutError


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
        kind, why = decide(cmd, rs)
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
