"""uran：誘餌檔 (docs/architecture.md 的「誘餌檔」)。

core daemon 以 `<engine> exec -i -u 0 <agent 容器> python3 -I -S <本檔>` 執行，從 stdin 讀一行 JSON
`{"files": [{"path": "/opt/...", "content": "..."}]}`：以 root 建立這些檔案 (0644，agent 讀得到、改不了)，
再以 inotify 監看開啟、讀取、修改、屬性、刪除與搬移。每個事件寫一行 JSON 到 stdout：

    {"ready": <檔案數>}                        建立並開始監看
    {"skipped": "<路徑>"}                       agent home 的誘餌無法安全建立 (例如被換成 symlink)，略過

agent home (`/home/agent/`，與主機及其他 Environment 共用、agent 可寫) 的誘餌以 dirfd 逐層開啟 (不跟隨 symlink)，
只在不存在時建立 (O_EXCL)；已存在時只接受 root 擁有、單一連結的一般檔案，沿用內容、不重寫 (不打開它，避免觸發
其他 Environment 的監看)。不合格的只略過這一個，不影響其他誘餌。
    {"hit": "<路徑>", "events": ["open", ...]}  有程式碰了誘餌檔
    {"error": "<訊息>"}                         無法建立或監看 (之後結束)

stdin 關閉 (daemon 結束) 時結束。路徑只由 core 給，不出現在本檔或程序的參數中。
只用標準函式庫 (ctypes 呼叫 libc 的 inotify)。
"""

import ctypes
import ctypes.util
import json
import os
import select
import stat
import struct
import sys

IN_ACCESS = 0x001
IN_MODIFY = 0x002
IN_ATTRIB = 0x004
IN_OPEN = 0x020
IN_MOVE_SELF = 0x800
IN_DELETE_SELF = 0x400
IN_IGNORED = 0x8000
IN_CLOEXEC = 0o2000000
IN_DONT_FOLLOW = 0x02000000
HOME = "/home/agent"
NAMES = [
    (IN_OPEN, "open"),
    (IN_ACCESS, "read"),
    (IN_MODIFY, "modify"),
    (IN_ATTRIB, "attrib"),
    (IN_DELETE_SELF, "delete"),
    (IN_MOVE_SELF, "move"),
]
MASK = IN_OPEN | IN_ACCESS | IN_MODIFY | IN_ATTRIB | IN_DELETE_SELF | IN_MOVE_SELF
MAX_FILES = 64
MAX_CONTENT = 4096


def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def in_home(p):
    return p.startswith(HOME + "/")


def valid_path(p):
    # 絕對路徑，只有英數與 ._-/，不含 `..`、`//`，不在 agent 可寫的掛載點 (/workspace、/tmp)；
    # /home 底下只接受 agent home 內的檔案 (另以 plant_home 建立)
    return (
        isinstance(p, str)
        and 2 <= len(p) <= 200
        and p.startswith("/")
        and ".." not in p
        and "//" not in p
        and not p.endswith("/")
        and all(c.isascii() and (c.isalnum() or c in "._-/") for c in p)
        and not p.startswith(("/workspace", "/tmp", "/proc", "/sys", "/dev", "/run"))
        and (not p.startswith("/home") or (in_home(p) and len(p) > len(HOME) + 1))
    )


def safe_dirs(parent, base="/"):
    # 自 base 逐層確認 (不存在的以 root 建立 0755)：每一層都是 root 擁有、群組與其他人不可寫的真實目錄，
    # 不跟隨 symlink (agent 換不掉任何一層，之後的開檔不會被導到別處)
    cur = base
    for part in os.path.relpath(parent, base).split("/"):
        if part in ("", "."):
            continue
        cur = os.path.join(cur, part)
        try:
            st = os.lstat(cur)
        except FileNotFoundError:
            os.mkdir(cur, 0o755)
            st = os.lstat(cur)
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != 0 or st.st_mode & 0o022:
            raise OSError("unsafe directory: " + cur)


def plant(path, content, base="/"):
    safe_dirs(os.path.dirname(path), base)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o644)
    try:
        os.fchmod(fd, 0o644)
        os.write(fd, content.encode())
    finally:
        os.close(fd)


def plant_home(path, content, home=HOME):
    # agent 可寫的目錄：自 home 以 dirfd 逐層開啟，每層 O_NOFOLLOW (symlink 一律拒絕)。缺少的目錄建立為 0700、
    # 交給 home 的擁有者 (agent 之後仍可使用，例如 ~/.ssh；主機上的 agent home 也不留下 root 的目錄)。
    # 回傳 (目錄的 fd, 檔名)，由呼叫者以 /proc/self/fd 監看後關閉
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    parts = os.path.relpath(path, home).split("/")
    d = os.open(home, flags)
    try:
        owner = os.fstat(d)
        for part in parts[:-1]:
            created = True
            try:
                os.mkdir(part, 0o700, dir_fd=d)
            except FileExistsError:
                created = False
            nd = os.open(part, flags, dir_fd=d)
            os.close(d)
            d = nd
            if created:
                os.fchown(d, owner.st_uid, owner.st_gid)
        name = parts[-1]
        try:
            fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o644, dir_fd=d)
            try:
                os.fchmod(fd, 0o644)
                os.write(fd, content.encode())
            finally:
                os.close(fd)
        except FileExistsError:
            st = os.stat(name, dir_fd=d, follow_symlinks=False)
            if not stat.S_ISREG(st.st_mode) or st.st_uid != 0 or st.st_nlink != 1 or st.st_mode & 0o022:
                raise OSError("not a decoy: " + path)
        return d, name
    except BaseException:
        os.close(d)
        raise


def main():
    if os.geteuid() != 0:
        emit({"error": "must run as root"})
        return 1
    try:
        req = json.loads(sys.stdin.readline())
        files = req["files"]
        if not isinstance(files, list) or not 1 <= len(files) <= MAX_FILES:
            raise ValueError("files")
        for f in files:
            if not valid_path(f.get("path")) or not isinstance(f.get("content"), str) or len(f["content"]) > MAX_CONTENT:
                raise ValueError("file")
    except (ValueError, KeyError, TypeError, AttributeError):
        emit({"error": "invalid request"})
        return 1
    libc = ctypes.CDLL(ctypes.util.find_library("c") or "libc.so.6", use_errno=True)
    ifd = libc.inotify_init1(IN_CLOEXEC)
    if ifd < 0:
        emit({"error": "inotify_init1 failed: errno %d" % ctypes.get_errno()})
        return 1
    watches = {}
    try:
        for f in files:
            if in_home(f["path"]):
                try:
                    d, name = plant_home(f["path"], f["content"])
                except OSError:
                    emit({"skipped": f["path"]})
                    continue
                try:
                    target = "/proc/self/fd/%d/%s" % (d, name)
                    wd = libc.inotify_add_watch(ifd, target.encode(), MASK | IN_DONT_FOLLOW)
                finally:
                    os.close(d)
            else:
                plant(f["path"], f["content"])
                wd = libc.inotify_add_watch(ifd, f["path"].encode(), MASK)
            if wd < 0:
                raise OSError("inotify_add_watch failed: errno %d" % ctypes.get_errno())
            watches[wd] = f["path"]
    except OSError as e:
        emit({"error": str(e)})
        return 1
    emit({"ready": len(watches)})
    stdin = sys.stdin.fileno()
    while True:
        ready, _, _ = select.select([ifd, stdin], [], [])
        if stdin in ready and not os.read(stdin, 4096):
            return 0
        if ifd not in ready:
            continue
        buf = os.read(ifd, 65536)
        hits = {}
        off = 0
        while off + 16 <= len(buf):
            wd, mask, _cookie, length = struct.unpack_from("iIII", buf, off)
            off += 16 + length
            if mask & IN_IGNORED or wd not in watches:
                continue
            names = hits.setdefault(watches[wd], [])
            for bit, name in NAMES:
                if mask & bit and name not in names:
                    names.append(name)
        for path, names in hits.items():
            emit({"hit": path, "events": names})


if __name__ == "__main__":
    sys.exit(main())
