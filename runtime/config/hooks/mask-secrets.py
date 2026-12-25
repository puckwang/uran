#!/usr/bin/env python3
"""uran：把 tool 結果中的 secret 換成 `[secret:<名稱>]`，再交給模型 (PostToolUse；以 `python3 -I` 執行)。

比對這個 Environment 給 agent 的 secret (`URAN_SECRETS` 列出環境變數的名稱) 與容器內的登入 token：原文、base64、hex、
URL 與 JSON 的寫法。指令失敗 (PostToolUseFailure) 時 Claude Code 不接受替換，只能提醒 agent 不要引用。

防不小心外流：agent 可以把值拆開、反轉或加密後再印出，也可以直接送出去 (docs/security.md)。
出錯時不輸出，模型會看到原來的結果。
"""

import base64
import json
import os
import re
import sys

TOKENS = ("ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "GITHUB_TOKEN")
# 同 core 的 MIN_SECRET_LEN：更短的會誤中一般文字
MIN_LEN = 8
BREAKS = re.compile(r"[\r\n]+")


def needles(value):
    """(要找的文字, 是不是編碼)：編碼的可能被 `base64`、`xxd` 折成多行，hex 不分大小寫"""
    raw = value.encode()
    yield value, False
    yield json.dumps(value)[1:-1], False
    yield raw.hex(), True
    # 值在一段文字的中間 (例如 `user:token`)：依前面的長度有 3 種寫法，去掉頭尾會受鄰近文字影響的字元
    for shift, skip in ((0, 0), (1, 2), (2, 3)):
        text = base64.b64encode(b"\0" * shift + raw).decode()
        text = text[skip : (shift + len(raw)) * 8 // 6]
        yield text, True
        yield text.replace("+", "-").replace("/", "_"), True


def url_form(value):
    """URL 的寫法：各工具編碼的字元與大小寫不同 (`encodeURIComponent` 不編 `!`，`quote` 不編 `/`)，每個符號兩種都認"""
    return re.compile("".join(c if c.isalnum() else f"(?:{re.escape(c)}|(?i:%{ord(c):02x}))" for c in value))


def patterns(name, value, texts):
    """在 `texts` 中出現的寫法 → 比對用的 regex"""
    percent = [t for t in texts[False] if "%" in t]
    if percent and not value.isalnum():
        pattern = url_form(value)
        if any(pattern.search(t) for t in percent):
            yield len(value), pattern, name
    for needle, encoded in dict.fromkeys(needles(value)):
        is_hex = encoded and needle == value.encode().hex()
        hit = any(needle in (t.lower() if is_hex else t) for t in texts[encoded])
        if hit:
            gap = r"[\r\n]*" if encoded else ""
            yield len(needle), re.compile(gap.join(map(re.escape, needle)), re.I if is_hex else 0), name


def strings(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for k, v in value.items():
            yield k
            yield from strings(v)
    elif isinstance(value, list):
        for v in value:
            yield from strings(v)


def masked(value, found):
    if isinstance(value, str):
        for _, pattern, name in found:
            value = pattern.sub(f"[secret:{name}]", value)
        return value
    if isinstance(value, dict):
        return {masked(k, found): masked(v, found) for k, v in value.items()}
    if isinstance(value, list):
        return [masked(v, found) for v in value]
    return value


def main():
    event = json.load(sys.stdin)
    failed = event["hook_event_name"] == "PostToolUseFailure"
    result = event.get("error" if failed else "tool_response")
    plain = list(strings(result))
    texts = {False: plain, True: [BREAKS.sub("", t) for t in plain]}
    found = []
    for name in dict.fromkeys([*os.environ.get("URAN_SECRETS", "").split(","), *TOKENS]):
        value = os.environ.get(name, "")
        if len(value) >= MIN_LEN:
            found.extend(patterns(name, value, texts))
    if not found:
        return
    # 長的先換：一個值包含另一個時不會留下片段
    found.sort(key=lambda f: -f[0])
    names = ", ".join(f"${n}" for n in dict.fromkeys(name for _, _, name in found))
    out = {"hookEventName": event["hook_event_name"]}
    if failed:
        out["additionalContext"] = (
            f"uran: the output above contains the value of {names}. Do not repeat it in replies, files, commits or "
            f"comments; refer to the variable instead."
        )
    else:
        out["updatedToolOutput"] = masked(result, found)
        out["additionalContext"] = (
            f"uran: this result contained the value of {names}; it was replaced with [secret:<name>]. Use the variable "
            f"in commands. Do not write the [secret:<name>] marks back into files."
        )
    print(json.dumps({"hookSpecificOutput": out}))


if __name__ == "__main__":
    try:
        main()
    except Exception:  # noqa: BLE001 — 只防不小心：不能讓 hook 的錯誤蓋掉 tool 的結果
        pass
