#!/usr/bin/env python3
"""uran：把 tool 結果中的 secret 換成 `[secret:<名稱>]`，再交給模型 (以 `python3 -I` 執行)。

- 沒有參數：PostToolUse 的 hook。指令失敗 (PostToolUseFailure) 時 Claude Code 不接受替換，只能提醒 agent 不要引用
- 有參數 (指令、原本的 LC_CTYPE)：由 `mask-shell` 呼叫，執行這串 shell 指令，輸出換掉後才交給 Claude Code，失敗的指令也遮得到

比對這個 Environment 給 agent 的 secret (`URAN_SECRETS` 列出環境變數的名稱)、機密檔案中的值 (`/secrets/.mask.json`，由 core 寫入)
與容器內的登入 token。暫停中的 (`/secrets/.paused` 存在) 值不在容器內：把文字交給 core 比對 (`POST /hook/mask`)，
只認得原文、hex 與 base64；問不到時照其他的比對。比對的寫法：

- 整串的值：每個符號可以是 URL、JSON、HTML、shell 的寫法
- 編碼：hex、base64、base32、碼位清單等，忽略中間的空白、換行與標點
- 像亂數的 token 另外比對片段 (連續 8 個英數字)、大小寫、反轉與 ROT13；連線字串、一般密碼的片段是常見的字，只比對整串

防不小心外流：agent 可以把值加密後再印出，也可以直接送出去 (docs/security.md)。
hook 出錯時不輸出，模型會看到原來的結果。
"""

import base64
import codecs
import html
import json
import os
import re
import select
import signal
import subprocess
import sys
import time

TOKENS = ("ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "GITHUB_TOKEN")
# 機密檔案中的值：{"values": [["<檔名>:<key>", "<值>"], …]}
FILES = "/secrets/.mask.json"
# 有暫停中的 secret 或機密檔案時存在 (由 core 寫入，沒有內容)
PAUSED = "/secrets/.paused"
MIRANDA = "miranda:8080"
# 一次請求的字數 (一字最多 4 bytes，miranda 的 body 上限 256 KiB)、相鄰兩段重疊的字數 (最長的值 4095 字，base64 後 5460) 與一次最多幾段 (同 miranda 的 MASK_TEXTS)
CHUNK = 48 * 1024
OVERLAP = 8 * 1024
TEXTS = 1000
# 等 core 的秒數：hook 全部加起來、每個請求；問不到後多久再試
BUDGET = 3.0
WAIT = 2.0
RETRY = 10.0
# 同 core 的 MIN_SECRET_LEN：更短的會誤中一般文字
MIN_LEN = 8
# 片段的長度，也是查表的長度
SEED = 8
# 命中後，同一個值的下一段最多隔幾個英數字 (`xxd`、`od` 每行的位址)
NEAR = 40
# 公開的前綴與 JWT 的 header、內容：文件與別的 token 也有，不算片段
PUBLIC = re.compile(
    r"sk-ant-(?:[a-z]+\d\d-)?|github_pat_|gh[pousr]_|glpat-|xox[a-z]-|sntry[a-z]_|sk-(?:proj-)?|npm_|AKIA"
    r"|eyJ[\w-]+\.[\w-]+\."
)
SEPARATORS = re.compile(r"[^A-Za-z0-9]+")
EDGE = re.compile(r"[\r\n]*(?:[A-Za-z0-9+/_-]{1,2}={1,2}|[A-Za-z0-9+/_-])")


def compact(text):
    return SEPARATORS.sub("", text)


def switches(text):
    """相鄰字元在大寫、小寫、數字之間換了幾次"""
    kinds = ["d" if c.isdigit() else "u" if c.isupper() else "l" for c in text]
    return sum(a != b for a, b in zip(kinds, kinds[1:]))


def is_token(value):
    """像亂數產生的 token：沒有空白，字母與數字交錯。連線字串不算"""
    text = compact(PUBLIC.sub("", value, count=1))
    return (
        re.search(r"[\s;]|://", value) is None
        and len(text) >= 16
        and any(c.isdigit() for c in text)
        and switches(text) >= len(text) / 5
    )


def is_random(text):
    """片段像亂數，不是一般的單字或數字"""
    return switches(text) >= (1 if any(c.isdigit() for c in text) else 3)


def base64_forms(raw):
    """值在一段文字的中間時 (例如 `user:token`)，依前面的長度有 3 種寫法；去掉頭尾會受鄰近文字影響的字元"""
    for shift, skip in ((0, 0), (1, 2), (2, 3)):
        text = base64.b64encode(b"\0" * shift + raw).decode()
        yield text[skip : (shift + len(raw)) * 8 // 6], shift > 0, (shift + len(raw)) % 3 > 0


def forms(value):
    """(只留英數字的寫法, 至少要連續幾個字元, 是不是 base64 (頭, 尾) 另有一個混到鄰近文字的字元)"""
    raw = value.encode()
    token = is_token(value)
    no = (False, False)
    if token:
        text = compact(PUBLIC.sub("", value, count=1))
        for t in (text, text.upper(), text.lower(), text[::-1], codecs.encode(text, "rot13")):
            yield t, SEED, no
    out = []
    pairs = [f"{b:02x}" for b in raw]
    for hexes in (pairs, [p.upper() for p in pairs]):
        out += [("".join(hexes), 16, no), ("".join("x" + p for p in hexes), 24, no)]
        out += [("".join("0x" + p for p in hexes), 32, no), ("".join("u00" + p for p in hexes), 40, no)]
    # `od -x` 每兩個 byte 對調
    for start in (0, 1):
        swapped = [b + a for a, b in zip(pairs[start::2], pairs[start + 1 :: 2])]
        out.append(("".join(swapped), 16, no))
    out.append(("".join(map(str, raw)), 18, no))
    out.append(("".join(f"{b:03o}" for b in raw), 24, no))
    for text, head, tail in base64_forms(raw):
        out.append((compact(text), 11, (head, tail)))
        out += [(compact(t), 15, (h, e)) for t, h, e in base64_forms(text.encode())]
    if token:
        out += [(compact(t), 11, (h, e)) for t, h, e in base64_forms(raw[::-1])]
    for shift in range(5):
        text = base64.b32encode(b"\0" * shift + raw).decode()
        out.append((text[-(-shift * 8 // 5) : (shift + len(raw)) * 8 // 5], 13, no))
    for text, least, edges in out:
        yield text, least if token else len(text), edges


def whole(value):
    """整串的值：符號可以是 URL (各工具編碼的字元與大小寫不同)、JSON、HTML 或 shell 的寫法"""

    def symbol(c):
        ways = [r"\\*" + re.escape(c), re.escape(html.escape(c))]
        if (escaped := json.dumps(c)[1:-1]) != c:
            ways.append(r"\\+" + re.escape(escaped[1:]))
        ways.append("(?i:" + "".join(f"%{b:02x}" for b in c.encode()) + ")")
        ways.append(rf"(?i:\\+u{ord(c):04x}|&\#(?:0*{ord(c)}|x0*{ord(c):x});)")
        return "(?:" + "|".join(dict.fromkeys(ways)) + ")"

    return re.compile("".join(c if c.isalnum() and c.isascii() else symbol(c) for c in value))


class Paused:
    """暫停中的 secret 由 core 比對。任何錯誤都當成沒有命中：不能因此看不到 tool 的結果"""

    def __init__(self, deadline=float("inf")):
        self.known, self.names, self.deadline, self.retry = {}, set(), deadline, 0.0

    def spans(self, text):
        if text not in self.known:
            # 只留 ask 事先問過的：shell 的輸出每段都不同
            return self.request([text])[0]
        return self.known[text]

    def ask(self, texts):
        """一次問很多段，結果留給 spans"""
        texts = [t for t in dict.fromkeys(texts) if len(t) >= SEED]
        self.known.update(zip(texts, self.request(texts)))

    def request(self, texts):
        found = [[] for _ in texts]
        batch, size = [], 0
        for i, text in enumerate(texts):
            # 位置要對得上：JSON 放不下的 surrogate 與控制字元各換成一個字
            text = re.sub(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f\ud800-\udfff]", " ", text)
            for at in range(0, max(1, len(text) - OVERLAP), CHUNK - OVERLAP):
                piece = text[at : at + CHUNK]
                if len(piece) < SEED:
                    continue
                if batch and (size + len(piece) > CHUNK or len(batch) >= TEXTS):
                    self.send(batch, found)
                    batch, size = [], 0
                batch.append((i, at, piece))
                size += len(piece)
        if batch:
            self.send(batch, found)
        return found

    def send(self, batch, found):
        now = time.monotonic()
        wait = min(WAIT, self.deadline - now)
        if now < self.retry or wait <= 0:
            return
        try:
            import http.client

            headers = {"Content-Type": "application/json", "X-Uran-Agent": os.environ.get("URAN_AGENT", "")}
            body = json.dumps({"texts": [p for _, _, p in batch]}, ensure_ascii=False).encode()
            conn = http.client.HTTPConnection(MIRANDA, timeout=wait)
            try:
                conn.request("POST", "/hook/mask", body, headers)
                spans = json.loads(conn.getresponse().read())["spans"]
            finally:
                conn.close()
            for (i, at, _), hits in zip(batch, spans, strict=True):
                for start, end, name in hits:
                    found[i].append((at + int(start), at + int(end), str(name)))
                    self.names.add(str(name))
        except Exception:  # noqa: BLE001
            self.retry = time.monotonic() + RETRY


class Finder:
    def __init__(self, secrets, deadline=float("inf")):
        self.paused = Paused(deadline) if os.path.exists(PAUSED) else None
        self.whole = []
        self.seeds = {}
        for name, value in secrets:
            anchor = max(SEPARATORS.split(value), key=len)
            self.whole.append((anchor, whole(value), name))
            for text, least, edges in dict.fromkeys(forms(value)):
                if len(text) < SEED or least > len(text):
                    continue
                form = (text, least, edges, name)
                # 夠長的片段一定含有每隔這麼多個字元取的一段
                for at in range(0, len(text) - SEED + 1, least - SEED + 1):
                    seed = text[at : at + SEED]
                    if least > SEED or is_random(seed):
                        self.seeds.setdefault(seed, []).append((form, at))

    def spans(self, text):
        """`(頭, 尾, 名稱)`，依位置排列、不重疊"""
        found = []
        for anchor, pattern, name in self.whole:
            if anchor in text:
                found += [(*m.span(), name) for m in pattern.finditer(text)]
        flat = compact(text)
        # 先以集合比對有沒有命中：大部分的結果沒有，不必逐一找
        grams = {flat[i : i + SEED] for i in range(len(flat) - SEED + 1)}
        if not self.seeds.keys().isdisjoint(grams):
            found += self.fragments(text, flat)
        if self.paused and len(text) >= SEED:
            found += self.paused.spans(text)
        found.sort(key=lambda f: (f[0], -f[1]))
        out = []
        for start, end, name in found:
            if out and start < out[-1][1]:
                last = out[-1]
                if end - start > last[1] - last[0]:
                    last[2] = name
                last[1] = max(last[1], end)
            else:
                out.append([start, end, name])
        return out

    def fragments(self, text, flat):
        where = [m.start() for m in re.finditer(r"[A-Za-z0-9]", text)]
        done = {}
        i = 0
        while i <= len(flat) - SEED:
            for form, at in self.seeds.get(flat[i : i + SEED], ()):
                # 同一種寫法已涵蓋這裡
                if done.get(form, 0) >= i + SEED:
                    continue
                form_text, least, (head, tail), name = form
                a, b, x, y = i, at, i + SEED, at + SEED
                while a > 0 and b > 0 and flat[a - 1] == form_text[b - 1]:
                    a, b = a - 1, b - 1
                while x < len(flat) and y < len(form_text) and flat[x] == form_text[y]:
                    x, y = x + 1, y + 1
                if x - a < least:
                    continue
                # 不含下面跳過去找到的下一段：中間可能有另一份
                done[form] = x
                start, end = where[a], where[x - 1] + 1
                if head and b == 0 and start > 0 and text[start - 1].isalnum():
                    start -= 1
                if tail and y == len(form_text) and (m := EDGE.match(text, end)):
                    end = m.end()
                yield start, end, name
                # 值的下一段接在附近：`xxd` 的下一行、切成幾段印出
                while 3 <= len(form_text) - y:
                    rest = form_text[y:]
                    n = min(4, len(rest))
                    k = flat.find(rest[:n], x, x + NEAR + n)
                    if k < 0:
                        break
                    x, y = k + n, y + n
                    while x < len(flat) and y < len(form_text) and flat[x] == form_text[y]:
                        x, y = x + 1, y + 1
                    yield where[k], where[x - 1] + 1, name
            i += 1

    def mask(self, text, spans=None):
        out, at = [], 0
        for start, end, name in self.spans(text) if spans is None else spans:
            out += [text[at:start], f"[secret:{name}]"]
            at = end
        return "".join(out) + text[at:]


def secrets():
    for name in dict.fromkeys([*os.environ.get("URAN_SECRETS", "").split(","), *TOKENS]):
        value = os.environ.get(name, "")
        if len(value) >= MIN_LEN:
            yield name, value
    try:
        with open(FILES, encoding="utf-8") as f:
            values = [(str(name), str(value)) for name, value in json.load(f)["values"]]
    # 沒有機密檔案，或內容不對：只遮其他的
    except (OSError, ValueError, KeyError, TypeError):
        values = []
    yield from ((name, value) for name, value in values if len(value.encode()) >= MIN_LEN)


def strings(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        yield from (s for pair in value.items() for v in pair for s in strings(v))
    elif isinstance(value, list):
        yield from (s for v in value for s in strings(v))


def masked(value, finder, names):
    if isinstance(value, str):
        spans = finder.spans(value)
        names.update(dict.fromkeys(name for _, _, name in spans))
        return finder.mask(value, spans)
    if isinstance(value, dict):
        return {masked(k, finder, names): masked(v, finder, names) for k, v in value.items()}
    if isinstance(value, list):
        return [masked(v, finder, names) for v in value]
    return value


def hook():
    event = json.load(sys.stdin)
    failed = event["hook_event_name"] == "PostToolUseFailure"
    found = {}
    response = event.get("error" if failed else "tool_response")
    finder = Finder(secrets(), time.monotonic() + BUDGET)
    if finder.paused:
        finder.paused.ask(strings(response))
    result = masked(response, finder, found)
    if not found:
        return
    # 機密檔案的名稱是 `<檔名>:<key>`
    names = ", ".join(f"/secrets/{n}" if ":" in n else f"${n}" for n in found)
    out = {"hookEventName": event["hook_event_name"]}
    if failed:
        out["additionalContext"] = (
            f"uran: the output above contains the value of {names}. Do not repeat it in replies, files, commits or "
            f"comments; refer to the variable or the file instead."
        )
    else:
        out["updatedToolOutput"] = result
        out["additionalContext"] = (
            f"uran: this result contained the value of {names}; it was replaced with [secret:<name>]. Use the variable "
            f"or the file in commands. Do not write the [secret:<name>] marks back into files."
        )
    if finder.paused and (off := sorted(finder.paused.names.intersection(found))):
        out["additionalContext"] += f" The user paused {', '.join(off)}: do not use a copy of it."
    print(json.dumps({"hookSpecificOutput": out}))


# 沒有新的輸出多久就先交出去，一直有輸出時最多留多久；一次最多留多少、交出去時留多少給下一段比對
IDLE = 0.05
LATEST = 1.0
HOLD = 256 * 1024
KEEP = 8 * 1024


def write_all(fd, data):
    while data:
        data = data[os.write(fd, data) :]


class Stream:
    def __init__(self, source, target, finder):
        self.source, self.target, self.finder, self.held = source, target, finder, b""
        self.since = 0.0

    def read(self):
        # 一次讀完 pipe 裡的 (容量 64 KiB)
        data = os.read(self.source, 65536)
        if not self.held:
            self.since = time.monotonic()
        self.held += data
        if len(self.held) > HOLD:
            self.flush(KEEP)
        elif time.monotonic() - self.since > LATEST:
            self.flush()
        return bool(data)

    def flush(self, keep=0):
        if not self.held:
            return
        text = self.held.decode("utf-8", "surrogateescape")
        cut = len(text) - keep
        try:
            spans = self.finder.spans(text)
        except Exception:  # noqa: BLE001 — 只防不小心：不能因此看不到指令的輸出
            spans = []
        # 跨過切點的留到下一段
        cut = min([cut, *(s for s, e, _ in spans if s < cut < e)])
        out = self.finder.mask(text[:cut], [s for s in spans if s[1] <= cut])
        self.held = text[cut:].encode("utf-8", "surrogateescape")
        write_all(self.target, out.encode("utf-8", "surrogateescape"))


def pump(streams, ended, flushed):
    """轉送到所有持有輸出的程式都結束。`ended` 關閉表示指令結束：先交出目前的輸出，再關閉 `flushed` 通知可以離開；
    指令留在背景的程式 (`server &`) 之後的輸出繼續轉送"""
    open_streams = {s.source: s for s in streams}
    while open_streams:
        waiting = any(s.held for s in open_streams.values())
        ready = select.select([*open_streams, *([ended] if ended else [])], [], [], IDLE if waiting else None)[0]
        for fd in ready:
            if fd != ended and not open_streams[fd].read():
                open_streams.pop(fd).flush()
        if ended in ready:
            # 指令結束前寫的都在 pipe 裡，再讀一次就夠：背景的程式可能一直輸出，不能等到讀完
            for fd in select.select([*open_streams], [], [], 0)[0]:
                if not open_streams[fd].read():
                    open_streams.pop(fd).flush()
        if not ready or ended in ready:
            for s in open_streams.values():
                s.flush()
        if ended in ready:
            os.close(flushed)
            ended = None


def shell(command, locale):
    os.environ.pop("LC_CTYPE", None)
    if locale:
        os.environ["LC_CTYPE"] = locale
    finder = Finder(secrets())
    same = os.path.sameopenfile(1, 2)
    pipes = [os.pipe() for _ in range(1 if same else 2)]
    ended, end = os.pipe()
    flushed, done = os.pipe()
    if os.fork() == 0:
        # 由收到的 EOF 結束，不理會停止指令的 signal：才交得出停止前的輸出
        for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(s, signal.SIG_IGN)
        for fd in [w for _, w in pipes] + [end, flushed]:
            os.close(fd)
        os.close(0)
        try:
            pump([Stream(r, i + 1, finder) for i, (r, _) in enumerate(pipes)], ended, done)
        finally:
            os._exit(0)
    for fd in [r for r, _ in pipes] + [ended, done]:
        os.close(fd)
    child = subprocess.Popen(["/bin/bash", "-c", command], stdout=pipes[0][1], stderr=pipes[-1][1])
    for _, w in pipes:
        os.close(w)
    code = child.wait()
    os.close(end)
    os.read(flushed, 1)
    # 被 signal 停止時同 shell 的慣例
    os._exit(code if code >= 0 else 128 - code)


if __name__ == "__main__":
    if len(sys.argv) > 1:
        shell(*sys.argv[1:])
    try:
        hook()
    except Exception:  # noqa: BLE001 — 只防不小心：不能讓 hook 的錯誤蓋掉 tool 的結果
        pass
