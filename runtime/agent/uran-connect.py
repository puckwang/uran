#!/usr/bin/python3 -I
"""uran-connect：經 egress (HTTP CONNECT) 連到白名單的 host:port，給不支援 proxy 的程式使用。

  uran-connect <主機> <port>                   stdin、stdout 接到目的地 (ssh 的 ProxyCommand)
  uran-connect --listen <本機 port> <主機:port>  在容器的 127.0.0.1 開一個 port 轉接 (例如 psql、redis-cli)，持續到結束

能連到哪裡由 egress 的白名單決定 (`uran network allow host:port`)，這裡不是安全邊界。
"""

import os
import re
import socket
import sys
import threading

PROXY = ("egress", 3128)
HOST = re.compile(r"[A-Za-z0-9.-]{1,253}")


def fail(why):
    sys.exit(f"uran-connect: {why}")


def port_of(text):
    if not re.fullmatch(r"[0-9]{1,5}", text) or not 0 < int(text) < 65536:
        fail(f"invalid port {text!r}")
    return int(text)


def connect(host, port):
    """已建立的 tunnel；被拒絕時為 OSError"""
    s = socket.create_connection(PROXY, 20)
    try:
        s.sendall(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
        head = b""
        # 一次一個 byte：header 之後的資料屬於 tunnel
        while not head.endswith(b"\r\n\r\n"):
            b = s.recv(1)
            if not b or len(head) > 16384:
                raise OSError("egress closed the connection")
            head += b
        status = head.split(b"\r\n", 1)[0].split(b" ")
        if status[1:2] == [b"403"]:
            raise OSError(
                f"egress refused {host}:{port}. If it is not in the allowlist, ask the user to run: uran network allow"
                f" {host}:{port} --yes. If it already is, the name may resolve to an address uran never allows"
                " (loopback, link-local, multicast or uran's own network)"
            )
        if status[1:2] != [b"200"]:
            raise OSError(f"cannot reach {host}:{port} (egress answered {b' '.join(status[1:2]).decode('ascii', 'replace')})")
        s.settimeout(None)
        return s
    except BaseException:
        s.close()
        raise


def pump(read, write, done):
    try:
        while data := read(65536):
            write(data)
    except OSError:
        pass
    done()


def shut(s):
    try:
        s.shutdown(socket.SHUT_WR)
    except OSError:
        pass


def write_all(fd, data):
    while data:
        data = data[os.write(fd, data) :]


def serve(client, host, port):
    with client:
        try:
            remote = connect(host, port)
        except OSError as e:
            print(f"uran-connect: {e}", file=sys.stderr, flush=True)
            return
        with remote:
            t = threading.Thread(target=pump, args=(client.recv, remote.sendall, lambda: shut(remote)), daemon=True)
            t.start()
            pump(remote.recv, client.sendall, lambda: shut(client))
            t.join()


def main(args):
    if len(args) == 3 and args[0] == "--listen":
        local, (host, _, port) = port_of(args[1]), args[2].rpartition(":")
    elif len(args) == 2:
        local, (host, port) = None, args
    else:
        fail("usage: uran-connect <host> <port> | uran-connect --listen <local port> <host:port>")
    if not HOST.fullmatch(host):
        fail(f"invalid host {host!r}")
    port = port_of(port)
    if local is None:
        try:
            s = connect(host, port)
        except OSError as e:
            fail(e)
        threading.Thread(target=pump, args=(lambda n: os.read(0, n), s.sendall, lambda: shut(s)), daemon=True).start()
        pump(s.recv, lambda d: write_all(1, d), lambda: None)
        # stdin 的 thread 可能還在等輸入
        os._exit(0)
    server = socket.create_server(("127.0.0.1", local))
    print(f"127.0.0.1:{local} -> {host}:{port}", flush=True)
    while True:
        client, _ = server.accept()
        threading.Thread(target=serve, args=(client, host, port), daemon=True).start()


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except KeyboardInterrupt:
        sys.exit(130)
