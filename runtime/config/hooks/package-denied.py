#!/usr/bin/env python3
"""uran：pip、npm 裝不到套件時說明原因 (PostToolUse、PostToolUseFailure，matcher Bash；以 `python3 -I` 執行)。

套件被 Portia 拒絕 (403) 或 Portia 暫時失敗時，pip 只顯示 `No matching distribution found`，看起來像套件不存在。
這裡從 Bash 的輸出取出套件名稱，向 Portia 查同一個索引，把拒絕的原因與申請方式附給 agent (additionalContext)。

專案的 .npmrc 或 lockfile 指到沒有設定的 registry 時，npm 直接連線而被網路規則擋下 (403)：說明要由使用者加入。
設定過的主機在 NO_PROXY (`core/src/assets.rs`，都指到 Portia)，拒絕的原因已在 npm 的輸出中。

只讀 Portia 的索引 (pip 剛問過的同一個網址)，不改變、不重試指令。輸出由套件或網頁控制，所以名稱要完全符合 PEP 508
的格式才查，原因也只接受固定格式的代碼。任何錯誤都不輸出 (不影響指令的結果)。
"""

import json
import os
import re
import signal
import ssl
import sys
import urllib.error
import urllib.request

INDEX = "https://portia:8443/pypi/simple/"
CA = "/etc/uran/ca/portia-ca.crt"
MAX_INPUT = 1 << 20
MAX_NAMES = 3
BUDGET = 4
FOUND = re.compile(r"No matching distribution found for ([A-Za-z0-9._-]+)(?![A-Za-z0-9._/%:@\\-])")
NAME = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,98}[a-z0-9])?")
DIRECT = re.compile(r"npm (?:error|ERR!) 403 403 Forbidden - GET https?://([A-Za-z0-9.-]{1,253})(?::[0-9]{1,5})?/")
HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?")
IPV4 = re.compile(r"(?:[0-9]{1,3}\.){3}[0-9]{1,3}")
REASON = re.compile(r"[a-z][a-z-]{0,63}")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def texts(value):
    """輸出中的所有字串 (成功時為 {stdout, stderr}，失敗時為一段文字)"""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for v in value.values():
            yield from texts(v)
    elif isinstance(value, list):
        for v in value:
            yield from texts(v)


def names(event):
    out = []
    for text in texts([event.get("tool_response"), event.get("error")]):
        for raw in FOUND.findall(text):
            # PEP 503 的正規化：與 pip 查索引時相同
            name = re.sub(r"[-_.]+", "-", raw).lower()
            if NAME.fullmatch(name) and name not in out:
                out.append(name)
    return out[:MAX_NAMES]


def registries(event):
    """npm 沒有經過 Portia 就被拒絕的主機"""
    known = os.environ.get("NO_PROXY", "").lower().split(",")
    out = []
    for text in texts([event.get("tool_response"), event.get("error")]):
        for raw in DIRECT.findall(text):
            host = raw.lower()
            if (HOST.fullmatch(host) or IPV4.fullmatch(host)) and host not in known and host not in out:
                out.append(host)
    return out[:MAX_NAMES]


def explain_registry(host):
    if IPV4.fullmatch(host):
        return (
            f"uran: npm connected to `{host}` directly, not through the package proxy (Portia), and got 403. The project's "
            f".npmrc or package-lock.json points there. uran cannot route a registry given as an IP address: tell the user "
            f"that the project needs the registry's host name instead. Do not request network access to `{host}`."
        )
    return (
        f"uran: npm connected to `{host}` directly, not through the package proxy (Portia), and got 403. The project's "
        f".npmrc or package-lock.json points there. If it is the project's private registry, ask the user to add it on the "
        f"host with `uran package upstream add npm <name> <registry URL from .npmrc>` (or on the WebUI settings page) and "
        f"then restart this agent's container with `uran start`. Do not edit .npmrc or the lockfile, and do not request "
        f"network access to `{host}`."
    )


def refused(name):
    """Portia 拒絕或失敗時為 (HTTP 狀態, 原因)；有這個套件或真的不存在時為 None"""
    handlers = [urllib.request.ProxyHandler({}), NoRedirect()]
    if INDEX.startswith("https:"):
        handlers.append(urllib.request.HTTPSHandler(context=ssl.create_default_context(cafile=CA)))
    try:
        urllib.request.build_opener(*handlers).open(INDEX + name + "/", timeout=2).close()
        return None
    except urllib.error.HTTPError as e:
        if e.code not in (403, 502, 503):
            return None
        reason = json.loads(e.read(4096)).get("error")
        return e.code, reason if isinstance(reason, str) and REASON.fullmatch(reason) else "unknown"


def explain(name, code, reason):
    if code == 403:
        ask = json.dumps({"ecosystem": "pypi", "name": name, "reason": "<why you need it>"})
        return (
            f"uran: the package proxy (Portia) refused `{name}` (reason: {reason}); pip reports this as "
            f"\"No matching distribution found\". The package may well exist. To ask the user to allow it, call "
            f"request_package {ask}, then install again. Do not switch to another index."
        )
    return (
        f"uran: the package proxy (Portia) could not look up `{name}` (HTTP {code}, reason: {reason}); pip reports this "
        f"as \"No matching distribution found\". Try again in a minute; if it keeps failing, tell the user."
    )


def timeout(*_):
    raise TimeoutError


def main():
    lines = []
    event = {}
    try:
        signal.signal(signal.SIGALRM, timeout)
        signal.alarm(BUDGET)
        event = json.loads(sys.stdin.read(MAX_INPUT))
        if event.get("tool_name") != "Bash":
            return
        lines.extend(explain_registry(host) for host in registries(event))
        for name in names(event):
            why = refused(name)
            if why:
                lines.append(explain(name, *why))
    except Exception:  # noqa: BLE001 — 只是補充說明：查不到就不說
        pass
    signal.alarm(0)
    if lines:
        print(
            json.dumps(
                {
                    "hookSpecificOutput": {
                        "hookEventName": event.get("hook_event_name"),
                        "additionalContext": "\n".join(lines),
                    }
                }
            )
        )


if __name__ == "__main__":
    main()
