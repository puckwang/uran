#!/usr/bin/python3 -I
"""Agent 的資料夾放在虛擬機 (docs/architecture.md「檔案放在虛擬機」)。

一次性容器 (runtime/compose.yml 的 vm-files) 執行：
  in <agent>            /workspace/<agent> 複製到 /vm (要是空的)，讀回來核對
  out <agent> <資料夾>  /vm 複製到 /workspace/.moved/<資料夾> (要是空的)，讀回來核對
執行中的 agent 容器內，以 agent 的身分執行 (結果只用來顯示與備份)：
  alternates <agent>    借用 mirror 的 repo 的 alternates 內容
  status <agent>        由 stdin 的 JSON 陣列讀 repo 的路徑，輸出每個 repo 的狀態
  backup <agent>        push 救不回來的部分，以 tar.gz 輸出
  cache-busy            有沒有程式正在使用 /cache
  clear-cache [bytes]   刪除 /cache 的內容；給了大小時，沒有超過就不刪
  clean-tmp <days>      刪除 /tmp 中超過幾天沒有使用的

結果為一行 JSON (backup 為 tar.gz)；失敗時結束碼不是 0，原因在 stderr。
"""

import hashlib
import io
import json
import os
import re
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import unicodedata

WORKSPACE = "/workspace"
VM = "/vm"
CACHE = "/cache"
TMP = "/tmp"
CHUNK = 1 << 20
# 備份的上限：單一檔案、一份的合計 (壓縮前)；超過的列在 .uran-not-backed-up.txt
MAX_FILE = 1 << 30
MAX_BACKUP = 8 << 30
# 不屬於任何 repo 的資料夾中，可以重建的
REBUILDABLE = {"node_modules", ".venv", "__pycache__", "target"}
GIT = ["git", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "core.quotePath=false"]


class Failed(Exception):
    pass


def shown(path):
    """錯誤訊息用：不讓檔名帶進控制字元"""
    text = os.fsencode(path).decode("utf-8", "replace")
    return "".join(c if c.isprintable() else "?" for c in text)[:300]


def valid(name):
    if not re.fullmatch(r"[a-z][a-z0-9-]{0,31}", name):
        raise Failed("invalid agent name")
    return name


def real_dir(path):
    try:
        ok = stat.S_ISDIR(os.lstat(path).st_mode)
    except OSError as e:
        raise Failed(f"{shown(path)}: {e.strerror}") from e
    if not ok:
        raise Failed(f"{shown(path)}: not a folder")
    return path


def entries(top):
    """(相對路徑, lstat)，上層先於下層，不跟隨 symlink"""
    stack = [""]
    while stack:
        rel = stack.pop()
        with os.scandir(os.path.join(top, rel)) as it:
            found = sorted(it, key=lambda e: e.name)
        for e in found:
            path = os.path.join(rel, e.name)
            st = e.stat(follow_symlinks=False)
            yield path, st
            if stat.S_ISDIR(st.st_mode):
                stack.append(path)


def opened(path, flags, mode=0o600):
    return os.open(path, flags | os.O_NOFOLLOW | os.O_CLOEXEC, mode)


def digest(path):
    h = hashlib.sha256()
    fd = opened(path, os.O_RDONLY)
    try:
        while data := os.read(fd, CHUNK):
            h.update(data)
    finally:
        os.close(fd)
    return h.digest()


def copy_file(src, dst, st):
    h = hashlib.sha256()
    size = 0
    r = opened(src, os.O_RDONLY)
    try:
        w = opened(dst, os.O_WRONLY | os.O_CREAT | os.O_EXCL)
        try:
            while data := os.read(r, CHUNK):
                h.update(data)
                size += len(data)
                view = memoryview(data)
                while view:
                    view = view[os.write(w, view) :]
            os.fchmod(w, stat.S_IMODE(st.st_mode) & 0o777 | 0o600)
            os.utime(w, ns=(st.st_mtime_ns, st.st_mtime_ns))
        finally:
            os.close(w)
    finally:
        os.close(r)
    return h.digest(), size


def folded(path):
    """APFS 不分大小寫與 Unicode 的組合方式"""
    return unicodedata.normalize("NFD", unicodedata.normalize("NFD", path).casefold())


def collisions(top):
    seen, out = {}, []
    for path, _ in entries(top):
        other = seen.setdefault(folded(path), path)
        if other != path:
            out.append((other, path))
    return out


def transfer(src, dst):
    """複製後讀回來比對內容、類型、執行權限與連結"""
    real_dir(src)
    real_dir(dst)
    if os.listdir(dst):
        raise Failed(f"{shown(dst)}: not empty")
    want, dirs, size, skipped = {}, [], 0, 0
    for path, st in entries(src):
        a, b = os.path.join(src, path), os.path.join(dst, path)
        try:
            if stat.S_ISDIR(st.st_mode):
                os.mkdir(b, 0o700)
                dirs.append((b, st))
                want[path] = ("d",)
            elif stat.S_ISLNK(st.st_mode):
                link = os.readlink(a)
                os.symlink(link, b)
                want[path] = ("l", link)
            elif stat.S_ISREG(st.st_mode):
                sha, n = copy_file(a, b, st)
                size += n
                want[path] = ("f", sha, bool(st.st_mode & 0o100))
            else:
                # socket、FIFO：執行中的程式建立的，內容不在檔案裡
                skipped += 1
        except OSError as e:
            raise Failed(f"{shown(path)}: {e.strerror}") from e
    for b, st in reversed(dirs):
        os.chmod(b, stat.S_IMODE(st.st_mode) & 0o777 | 0o700)
        os.utime(b, ns=(st.st_mtime_ns, st.st_mtime_ns))
    os.sync()
    for path, st in entries(dst):
        b = os.path.join(dst, path)
        if stat.S_ISDIR(st.st_mode):
            got = ("d",)
        elif stat.S_ISLNK(st.st_mode):
            got = ("l", os.readlink(b))
        elif stat.S_ISREG(st.st_mode):
            got = ("f", digest(b), bool(st.st_mode & 0o100))
        else:
            got = None
        if want.pop(path, None) != got:
            raise Failed(f"{shown(path)}: the copy is different")
    if want:
        raise Failed(f"{shown(next(iter(want)))}: missing from the copy")
    return {"files": sum(1 for _, st in entries(dst) if not stat.S_ISDIR(st.st_mode)), "bytes": size, "skipped": skipped}


def move_in(agent):
    return transfer(os.path.join(WORKSPACE, valid(agent)), VM)


def move_out(agent, folder):
    valid(agent)
    if not re.fullmatch(r"[a-z][a-z0-9-]{0,80}", folder):
        raise Failed("invalid folder name")
    same = collisions(VM)
    if same:
        names = "; ".join(f"{shown(a)} and {shown(b)}" for a, b in same[:20])
        more = f" (and {len(same) - 20} more)" if len(same) > 20 else ""
        raise Failed(f"these names differ only by case, which the Mac cannot keep apart; rename one of each: {names}{more}")
    real_dir(os.path.join(WORKSPACE, ".moved"))
    return transfer(VM, os.path.join(WORKSPACE, ".moved", folder))


# ---------------------------------------------------------------- 執行中的容器內


def alternates(agent):
    """每個 objects/info/alternates 的內容；有讀不到的地方就失敗 (不刪任何 mirror)"""
    top = real_dir(os.path.join(WORKSPACE, valid(agent)))
    out, stack, seen = [], [top], 0
    while stack:
        here = stack.pop()
        try:
            with open(os.path.join(here, "objects/info/alternates"), "rb") as f:
                out += f.read(CHUNK).decode("utf-8", "replace").splitlines()
        except (FileNotFoundError, NotADirectoryError):
            pass
        with os.scandir(here) as it:
            for e in it:
                seen += 1
                if seen > 2_000_000:
                    raise Failed("too many files")
                if e.is_dir(follow_symlinks=False) and e.name != "node_modules":
                    if not os.path.isfile(os.path.join(e.path, "CACHEDIR.TAG")):
                        stack.append(e.path)
    return sorted(set(out))


def no_filters(repo):
    """repo 設定的 clean、process filter 會在比對檔案時執行：清空 (名稱可以有 `=`，所以用環境變數，不用 -c)"""
    if repo not in FILTERS:
        FILTERS[repo] = {}
        said = git(repo, "config", "-z", "--name-only", "--get-regexp", r"^filter\..*\.(clean|process|required)$", ok=(0, 1))
        keys = sorted({os.fsdecode(k) for k in said.split(b"\0") if k})
        env = {"GIT_CONFIG_COUNT": str(len(keys))}
        for i, k in enumerate(keys):
            env |= {f"GIT_CONFIG_KEY_{i}": k, f"GIT_CONFIG_VALUE_{i}": "false" if k.endswith(".required") else ""}
        FILTERS[repo] = env
    return FILTERS[repo]


FILTERS = {}


def git(repo, *args, timeout=60, ok=(0,)):
    env = {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": "/nonexistent", "GIT_OPTIONAL_LOCKS": "0", "LC_ALL": "C.UTF-8"}
    env |= {"GIT_NO_LAZY_FETCH": "1", **no_filters(repo)}
    done = subprocess.run([*GIT, "-C", repo, *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
    if done.returncode not in ok:
        raise Failed(f"git {args[0]}: {done.stderr.decode('utf-8', 'replace').strip()[:300]}")
    return done.stdout if done.returncode == 0 else b""


def one_status(repo):
    real_dir(repo)
    out = {"push": "unknown"}
    head = git(repo, "rev-parse", "--verify", "-q", "HEAD", ok=(0, 1)).decode().strip()
    branch = git(repo, "symbolic-ref", "-q", "HEAD", ok=(0, 1)).decode().strip()
    if head and not branch:
        out["push"] = "detached"
    elif head and branch.startswith("refs/heads/"):
        remote = "refs/remotes/origin/" + branch[len("refs/heads/") :]
        there = git(repo, "rev-parse", "--verify", "-q", remote, ok=(0, 1)).decode().strip()
        if not there:
            out["push"] = "no_remote"
        else:
            out["push"] = "synced" if there == head else "diverged"
            out["ahead"] = int(git(repo, "rev-list", "--count", f"{there}..{head}"))
    if head:
        out["dirty"] = bool(git(repo, "status", "--porcelain", "--untracked-files=no"))
    where = os.path.join(repo, os.fsdecode(git(repo, "rev-parse", "--git-dir").strip()))
    times = [os.lstat(p).st_mtime_ns for f in ("index", "HEAD", "logs/HEAD") if os.path.isfile(p := os.path.join(where, f))]
    if times:
        out["updated_ms"] = max(times) // 1_000_000
    # 執行中的程式會刪檔案：消失的不算
    size = 0
    for here, _, names in os.walk(repo):
        for name in names:
            try:
                st = os.lstat(os.path.join(here, name))
            except OSError:
                continue
            if stat.S_ISREG(st.st_mode):
                size += st.st_size
    out["bytes"] = size
    return out


def status(agent):
    top = os.path.join(WORKSPACE, valid(agent))
    out = {}
    for rel in json.load(sys.stdin):
        try:
            if os.path.isabs(rel) or ".." in rel.split("/"):
                raise Failed("invalid path")
            out[rel] = one_status(os.path.join(top, rel))
        except (Failed, OSError, ValueError, subprocess.SubprocessError):
            out[rel] = {"push": "unknown"}
    return out


# push 救不回來的檔案：改過的、沒有追蹤的 (不含 .gitignore 排除的)、已經 add 的
CHANGED = (
    ("ls-files", "-z", "-m", "-o", "--exclude-standard"),
    ("diff", "--cached", "--name-only", "-z", "--no-ext-diff", "--no-textconv"),
)


def nested_repos(repo):
    """submodule 等已經追蹤的 repo"""
    said = git(repo, "ls-files", "-z", "-s", timeout=600)
    return {os.fsdecode(n.split(b"\t", 1)[1]) for n in said.split(b"\0") if n.startswith(b"160000 ")}


class Whole:
    """讀滿指定的大小：標頭已經寫了大小，檔案中途變短或讀不到時補 0，並記下來"""

    def __init__(self, f):
        self.f = f
        self.short = False

    def read(self, n):
        try:
            data = self.f.read(n)
        except OSError:
            data = b""
        if len(data) < n:
            self.short = True
            data += bytes(n - len(data))
        return data


def backup(agent, out):
    top = real_dir(os.path.join(WORKSPACE, valid(agent)))
    problems = []
    used = 0

    def fits(rel, size):
        nonlocal used
        if size > MAX_FILE or used + size > MAX_BACKUP:
            problems.append(f"{shown(rel)}: too large ({size} bytes)")
            return False
        used += size
        return True

    with tarfile.open(fileobj=out, mode="w|gz", compresslevel=3, format=tarfile.PAX_FORMAT) as tar:

        def add(path):
            rel = os.path.relpath(path, top)
            try:
                st = os.lstat(path)
                if stat.S_ISREG(st.st_mode):
                    if not fits(rel, st.st_size):
                        return
                    # O_NONBLOCK：剛換成 FIFO 時不會停在這裡
                    with os.fdopen(opened(path, os.O_RDONLY | os.O_NONBLOCK), "rb") as f:
                        info = tar.gettarinfo(arcname=rel, fileobj=f)
                        if not info.isreg():
                            raise OSError(None, "changed while it was read")
                        # 還在寫的 log 只取開始時的長度 (大小已算進上限)
                        info.size = min(info.size, st.st_size)
                        info.uname = info.gname = ""
                        whole = Whole(f)
                        tar.addfile(info, whole)
                    if whole.short:
                        problems.append(f"{shown(rel)}: changed while it was read; the copy is incomplete")
                elif stat.S_ISLNK(st.st_mode):
                    info = tar.gettarinfo(path, arcname=rel)
                    info.uname = info.gname = ""
                    tar.addfile(info)
            except FileNotFoundError:
                pass  # 刪掉的檔案也列在改過的清單
            except OSError as e:
                problems.append(f"{shown(rel)}: {e.strerror}")

        def add_bytes(name, data):
            info = tarfile.TarInfo(os.path.normpath(name))
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))

        def commits(repo, rel, refs):
            has_head = git(repo, "rev-parse", "--verify", "-q", "HEAD", ok=(0, 1))
            if not refs and not has_head:
                return
            what = ["--branches", "--tags"] + (["refs/stash"] if "refs/stash" in refs else [])
            what += ["HEAD"] if has_head else []
            if not git(repo, "rev-list", "-1", *what, "--not", "--remotes", timeout=600).strip():
                return
            name = os.path.normpath(os.path.join(rel, ".uran-unpushed.bundle"))
            with tempfile.NamedTemporaryFile(suffix=".bundle") as t:
                git(repo, "bundle", "create", "-q", t.name, *what, "--not", "--remotes", timeout=1800)
                if fits(name, os.path.getsize(t.name)):
                    info = tar.gettarinfo(t.name, arcname=name)
                    info.uname = info.gname = ""
                    with open(t.name, "rb") as f:
                        tar.addfile(info, f)

        def older_stashes(repo, rel, refs):
            """bundle 只帶得走最新的 stash，較舊的存成 patch"""
            if "refs/stash" not in refs:
                return
            for i, c in enumerate(git(repo, "log", "-g", "--format=%H", "-21", "refs/stash").decode().split()[1:], 1):
                patch = git(repo, "diff", "--binary", "--no-ext-diff", "--no-textconv", f"{c}^1", c)
                name = os.path.join(rel, f".uran-stash-{i}.patch")
                if fits(name, len(patch)):
                    add_bytes(name, patch)

        def add_repo(repo):
            rel = os.path.relpath(repo, top)

            def attempt(what, step, default):
                """一步失敗時記下來，其他的照備份"""
                try:
                    return step()
                except (Failed, OSError, ValueError, subprocess.SubprocessError) as e:
                    problems.append(f"{shown(rel)}: {what}: {shown(str(e))}")
                    return default

            read = ("for-each-ref", "--format=%(refname)", "refs/heads", "refs/tags", "refs/stash")
            refs = attempt("not a usable repo", lambda: git(repo, *read).decode("utf-8", "replace").split(), None)
            if refs is None:
                return
            attempt("commits", lambda: commits(repo, rel, refs), None)
            attempt("older stashes", lambda: older_stashes(repo, rel, refs), None)
            names = attempt("repos inside it", lambda: nested_repos(repo), set())
            for args in CHANGED:
                said = attempt("changed files", lambda: git(repo, *args, timeout=600), b"")
                names |= {os.fsdecode(n) for n in said.split(b"\0") if n}
            for n in sorted(names):
                path = os.path.join(repo, n)
                if os.path.isdir(path) and not os.path.islink(path):
                    walk(path.rstrip("/"))
                else:
                    add(path)

        def walk(here):
            if os.path.lexists(os.path.join(here, ".git")):
                add_repo(here)
                return
            try:
                with os.scandir(here) as it:
                    found = sorted(it, key=lambda e: e.name)
            except OSError as e:
                problems.append(f"{shown(os.path.relpath(here, top))}: {e.strerror}")
                return
            for e in found:
                if e.is_dir(follow_symlinks=False):
                    if e.name not in REBUILDABLE:
                        walk(e.path)
                else:
                    add(e.path)

        walk(top)
        if problems:
            add_bytes(".uran-not-backed-up.txt", "".join(p + "\n" for p in problems).encode())


def delete_tree(top):
    """刪除一個資料夾或檔案，不跟隨 symlink；回傳釋放的大小。刪不掉的留著"""
    # os.walk 會走進 top 本身指到的資料夾
    if os.path.islink(top) or not os.path.isdir(top):
        return delete_file(top)
    freed = 0
    folders = []
    for here, dirs, files in os.walk(top):
        try:
            os.chmod(here, 0o700)  # 唯讀的資料夾 (例如 Go 的 module cache) 裡的檔案也刪得掉
        except OSError:
            pass
        folders += [os.path.join(here, d) for d in dirs]
        for name in files:
            freed += delete_file(os.path.join(here, name))
    for path in reversed(folders):
        remove_folder(path)
    remove_folder(top)
    return freed


def delete_file(path):
    try:
        st = os.lstat(path)
        os.unlink(path)
    except OSError:
        return 0
    # 還有別的 hard link 時空間沒有釋放
    return st.st_blocks * 512 if st.st_nlink == 1 else 0


def remove_folder(path):
    try:
        os.unlink(path) if os.path.islink(path) else os.rmdir(path)
    except OSError:
        pass


def clear_cache(limit=0):
    if not os.path.ismount(CACHE):
        raise Failed("the cache is not in the VM")
    if limit:
        # 同一個檔案的多個 hard link (Cargo 的編譯結果) 只算一次
        size = sum({(st.st_dev, st.st_ino): st.st_blocks * 512 for st in stats(CACHE)}.values())
        if size < limit:
            return {"bytes": 0, "left": size}
    # 先整個移開再刪：刪到一半時開始的安裝不會用到殘缺的快取。之前沒刪完的 (.deleting-*) 一起刪
    away = tempfile.mkdtemp(prefix=".deleting-", dir=CACHE)
    for name in os.listdir(CACHE):
        if not name.startswith(".deleting-"):
            os.rename(os.path.join(CACHE, name), os.path.join(away, name))
    # ~/.cargo/registry 是指到這裡的 symlink：資料夾不在時 cargo 會失敗
    os.makedirs(os.path.join(CACHE, "cargo/registry"), exist_ok=True)
    return {"bytes": sum(delete_tree(os.path.join(CACHE, n)) for n in os.listdir(CACHE) if n.startswith(".deleting-"))}


def stats(top):
    """top 與底下每一項的 lstat，不跟隨 symlink；中途消失的略過"""
    for here, dirs, files in os.walk(top):
        for path in [here] + [os.path.join(here, n) for n in files] + [p for d in dirs if os.path.islink(p := os.path.join(here, d))]:
            try:
                yield os.lstat(path)
            except OSError:
                pass


def last_used(path):
    """整個資料夾最後一次使用的時間。資料夾的 atime 不算：這裡的走訪就會改變它"""
    newest = 0.0
    seen = False
    for st in stats(path) if os.path.isdir(path) and not os.path.islink(path) else [os.lstat(path)]:
        seen = True
        newest = max(newest, st.st_mtime, st.st_ctime, 0 if stat.S_ISDIR(st.st_mode) else st.st_atime)
    return newest if seen else time.time()


def paths_in_use():
    """執行中的程式正在使用的路徑：開著的檔案、工作目錄、執行檔、載入的函式庫、unix socket，與命令列提到的。看不到的程序 (root 的) 略過"""
    used = set()
    for pid in filter(str.isdigit, os.listdir("/proc")):
        proc = f"/proc/{pid}"
        links = [f"{proc}/cwd", f"{proc}/root", f"{proc}/exe"]
        try:
            links += [f"{proc}/fd/{n}" for n in os.listdir(f"{proc}/fd")]
        except OSError:
            pass
        for link in links:
            try:
                used.add(os.readlink(link))
            except OSError:
                pass
        for table in (f"{proc}/maps", f"{proc}/net/unix"):
            try:
                with open(table, errors="surrogateescape") as f:
                    used |= {line[line.index("/") :].rstrip("\n") for line in f if "/" in line}
            except OSError:
                pass
        # Python、Node 載入腳本後就關檔，只有命令列看得出來
        try:
            with open(f"{proc}/cmdline", errors="surrogateescape") as f:
                words = f.read().split("\0")
            cwd = os.readlink(f"{proc}/cwd")
        except OSError:
            continue
        for word in words:
            used |= {os.path.normpath(p) for p in re.findall(r"/[^\s'\"=:;|&<>()]+", word)}
            used.add(os.path.normpath(os.path.join(cwd, word)))
    return used


def in_use(path, used):
    return any(u == path or u.startswith(path + "/") for u in used)


def listed(folder):
    try:
        with os.scandir(folder) as found:
            return list(found)
    except OSError:
        return []


def tmp_units():
    """一起刪或一起留的單位：/tmp 的每一項；Claude Code 的 /tmp/claude-<uid>/<資料夾>/<session> 各自算"""
    for e in listed(TMP):
        if re.fullmatch(r"claude-[0-9]+", e.name) and e.is_dir(follow_symlinks=False):
            for project in listed(e.path):
                if project.is_dir(follow_symlinks=False):
                    yield from (s.path for s in listed(project.path))
        else:
            yield e.path


def clean_tmp(days):
    # relatime 的 atime 最多晚一天才更新，所以多等一天
    before = time.time() - (days + 1) * 86400
    device = os.lstat(TMP).st_dev
    used = paths_in_use()
    freed = 0
    for path in tmp_units():
        try:
            st = os.lstat(path)
            if in_use(path, used) or st.st_uid != os.getuid() or st.st_dev != device or last_used(path) >= before:
                continue
        except OSError:
            continue
        freed += delete_tree(path)
    return {"bytes": freed}


def number(text, most):
    if not re.fullmatch(r"[0-9]{1,15}", text) or not 1 <= int(text) <= most:
        raise Failed("invalid number")
    return int(text)


def main(args):
    match args:
        case ["in", agent]:
            print(json.dumps(move_in(agent)))
        case ["out", agent, folder]:
            print(json.dumps(move_out(agent, folder)))
        case ["alternates", agent]:
            print(json.dumps(alternates(agent)))
        case ["status", agent]:
            print(json.dumps(status(agent)))
        case ["backup", agent]:
            backup(agent, sys.stdout.buffer)
        case ["cache-busy"]:
            print(json.dumps({"busy": in_use(CACHE, paths_in_use())}))
        case ["clear-cache"]:
            print(json.dumps(clear_cache()))
        case ["clear-cache", size]:
            print(json.dumps(clear_cache(number(size, 10**15))))
        case ["clean-tmp", days]:
            print(json.dumps(clean_tmp(number(days, 3650))))
        case _:
            raise Failed("usage: vm-files in|out|alternates|status|backup|cache-busy|clear-cache|clean-tmp")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (Failed, OSError) as e:
        print(f"vm-files: {e}", file=sys.stderr)
        sys.exit(1)
