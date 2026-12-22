"""Shared parts of the negative / edge e2e groups (scripts/e2e_ne_*.py).

`H` is the running e2e.py module (run_app, field, read, fx…), set by
`e2e.py` before any group runs, so these files use the same helpers and the
same gRPC server as the rest of the checks.
"""

import gzip
import http.client
import http.server
import json
import os
import shutil
import socket
import ssl
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlsplit

H = None  # the e2e module

CLOSED = "127.0.0.1:9"  # nothing listens there


def field(state, key):
    return H.field(state, key)


def run_cases(tmp, tag, cases, env=None, workers=3):
    """Run (name, script, check[, opts]) cases in parallel. `script` may be a
    function of the case's home folder (it can write files there first);
    `check(home, state)` decides. Names come back as "<tag> <name>"."""
    root = os.path.join(tmp, "ne", tag)

    def one(case):
        name, script, check = case[:3]
        opts = case[3] if len(case) > 3 else {}
        home = os.path.join(root, name.split()[0])
        os.makedirs(home, exist_ok=True)
        try:
            steps = script(home) if callable(script) else script
        except Exception as e:  # noqa: BLE001 - a broken setup is a failed case
            return ("%s %s" % (tag, name), False, "setup broke: %r" % e, home)
        if "dump" not in steps:
            steps += ",dump"  # the state is read even when the check restarts the app
        state = H.run_app(home, steps, wait=opts.get("wait", 800), timeout=opts.get("timeout", 120),
                          env=dict(env or {}, **opts.get("env", {})))
        try:
            ok = bool(state) and bool(check(home, state))
        except Exception:  # noqa: BLE001 - a check that can't read what it needs fails
            ok = False
        return ("%s %s" % (tag, name), ok, state, home)

    with ThreadPoolExecutor(max_workers=workers) as pool:
        return list(pool.map(one, cases))


def write(path, text, mode="w", newline=""):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if "b" in mode:
        with open(path, mode) as f:
            f.write(text)
    else:
        with open(path, mode, encoding="utf-8", newline=newline) as f:
            f.write(text)
    return path


def read_all(paths):
    out = ""
    for p in paths:
        try:
            out += H.read(p)
        except (OSError, UnicodeDecodeError):
            pass
    return out


def json_list(text):
    """A dumped Rust list of strings as a Python list ([] when unreadable)."""
    try:
        return json.loads(text)
    except ValueError:
        return []


class Recorder:
    """What a test server got: (method, path, [(header, value)], body)."""

    def __init__(self):
        self.got = []
        self.lock = threading.Lock()

    def add(self, item):
        with self.lock:
            self.got.append(item)

    def hits(self, tag):
        with self.lock:
            return [g for g in self.got if tag in g[1]]

    def header(self, tag, name):
        """Every value of header `name` in the requests whose path holds `tag`."""
        return [v for g in self.hits(tag) for k, v in g[2] if k == name.lower()]


def neg_server():
    """A local HTTP server with an answer for every negative and edge case.
    Returns (base URL, Recorder). Every request is kept, so a case can prove
    what was sent — or that nothing was."""
    rec = Recorder()
    # The server reads up to 100 header lines by default and answers 431 above
    # that; KE01 sends 200.
    http.client._MAXHEADERS = 1000

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def reply(self, code, body=b"", ctype="application/json", extra=(), length=True):
            self.send_response(code)
            if ctype:
                self.send_header("Content-Type", ctype)
            if length:
                self.send_header("Content-Length", str(len(body)))
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            if body:
                self.wfile.write(body)

        def body(self):
            if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
                out = b""
                while True:
                    size = int(self.rfile.readline().strip() or b"0", 16)
                    if size == 0:
                        self.rfile.readline()
                        return out
                    out += self.rfile.read(size)
                    self.rfile.readline()
            n = int(self.headers.get("Content-Length") or 0)
            return self.rfile.read(n) if n else b""

        def handle_any(self):
            data = self.body()
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], data))
            p = urlsplit(self.path).path
            parts = p.strip("/").split("/")
            head = parts[0] if parts else ""
            if head == "status":
                code = int(parts[1])
                self.reply(code, b"" if code in (204, 304) else json.dumps({"status": code}).encode())
            elif head == "delay":
                time.sleep(float(parts[1]))
                self.reply(200, b'{"slow":true}')
            elif head == "close":
                # Hang up without an answer.
                self.close_connection = True
                try:
                    self.connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            elif head == "loop":
                self.reply(302, b"", extra=(("Location", self.path),))
            elif head == "redir":
                n = int(parts[1])
                if n <= 0:
                    self.reply(200, b'{"arrived":true}')
                else:
                    self.reply(302, b"", extra=(("Location", "/redir/%d" % (n - 1)),))
            elif head == "badjson":
                self.reply(200, b'{"a": [1, 2,')
            elif head == "binary":
                self.reply(200, bytes(range(256)) * 4, "application/octet-stream")
            elif head == "gzip":
                self.reply(200, gzip.compress(b'{"zipped":true}'), extra=(("Content-Encoding", "gzip"),))
            elif head == "manyheaders":
                self.reply(200, b'{"many":true}', extra=[("X-H-%d" % i, "v%d" % i) for i in range(120)])
            elif head == "unicode":
                self.reply(200, json.dumps({"name": "Ünïcödé 日本語 🚀 مرحبا"}, ensure_ascii=False).encode(),
                           "application/json; charset=utf-8")
            elif head == "bigheader":
                self.reply(200, b'{"big":true}', extra=(("X-Big", "b" * 32000),))
            elif head == "empty200":
                self.reply(200, b"", "text/plain")
            elif head == "nolength":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(b'{"until":"close"}')
                self.close_connection = True
            elif head == "xml":
                self.reply(200, b"<a><b>1</b></a>", "application/xml")
            elif head == "token":
                body = json.dumps({"data": {"token": "t-1", "n": 5, "flag": True, "arr": [10, 20, 30],
                                            "nested": {"deep": {"x": "y"}}, "nil": None, "uni": "日本",
                                            "empty": "", "dotted.key": "dk"}}, ensure_ascii=False).encode()
                self.reply(200, body, "application/json; charset=utf-8", extra=(("X-Request-Id", "rid-9"),))
            elif head == "me":
                ok = self.headers.get("Authorization") == "Bearer t-1"
                self.reply(200 if ok else 401, b'{"me":true}' if ok else b'{"error":"no token"}')
            elif head == "wrongcl":
                # Promises more than it sends, then hangs up.
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", "5000")
                self.end_headers()
                self.wfile.write(b'{"cut":')
                self.wfile.flush()
                self.close_connection = True
                try:
                    self.connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            elif head == "slowbody":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", "12")
                self.end_headers()
                for ch in b'{"s":"slow"}':
                    self.wfile.write(bytes([ch]))
                    self.wfile.flush()
                    time.sleep(0.4)
            elif head == "huge":
                self.reply(200, b'{"d":"' + b"y" * (6 * 1024 * 1024) + b'"}')
            elif head == "cookie":
                self.reply(200, b'{"c":1}', extra=(("Set-Cookie", "a=1; Path=/"), ("Set-Cookie", "session=s3cr3t; HttpOnly")))
            elif head == "text":
                self.reply(200, ("line1\nline2\té\n").encode(), "text/plain; charset=utf-8")
            elif head == "latin1":
                self.reply(200, "café".encode("latin-1"), "text/plain; charset=iso-8859-1")
            elif head == "deepjson":
                self.reply(200, ("[" * 300 + "]" * 300).encode())
            elif head == "items":
                n = int(parts[1]) if len(parts) > 1 else 1000
                self.reply(200, json.dumps({"items": list(range(n))}).encode())
            else:
                self.reply(200, json.dumps({"ok": True, "method": self.command, "len": len(data)}).encode())

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = handle_any

        def log_message(self, *args):
            pass

    server = H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], rec


def days_ago(n):
    return time.strftime("%Y%m%d%H%M%SZ", time.gmtime(time.time() - n * 86400))


def expired_cert(folder, name, cert, key, cn="localhost", san="DNS:localhost", more=""):
    """A self-signed certificate that was valid for one day, two days ago,
    for an openssl whose `req` has no -not_before (before 3.4, as Git for
    Windows brings): `ca -selfsign` takes the dates there. `more` are extra
    lines for its extensions."""
    slash = lambda p: p.replace("\\", "/")  # a backslash is an escape in openssl's config
    db = os.path.join(folder, name + "-ca")
    os.makedirs(db, exist_ok=True)
    write(os.path.join(db, "index.txt"), "")
    cnf, csr = os.path.join(folder, name + "-old.cnf"), os.path.join(folder, name + "-old.csr")
    write(cnf, "[req]\ndistinguished_name=dn\nprompt=no\n[dn]\nCN=%s\n[ext]\nsubjectAltName=%s\n%s"
               "[ca]\ndefault_ca=own\n[own]\ndatabase=%s\nnew_certs_dir=%s\nserial=%s\ndefault_md=sha256\n"
               "policy=any\nunique_subject=no\nx509_extensions=ext\n[any]\ncommonName=supplied\n"
          % (cn, san, more, slash(os.path.join(db, "index.txt")), slash(db), slash(os.path.join(db, "serial"))))
    quiet = {"check": True, "stderr": subprocess.DEVNULL, "stdout": subprocess.DEVNULL}
    subprocess.run(["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-config", cnf, "-keyout", key, "-out", csr], **quiet)
    subprocess.run(["openssl", "ca", "-batch", "-selfsign", "-config", cnf, "-keyfile", key, "-in", csr, "-out", cert,
                    "-notext", "-create_serial", "-startdate", days_ago(2), "-enddate", days_ago(1)], **quiet)
    return cert, key


def make_cert(folder, name="localhost", days=2, expired=False):
    """A self-signed certificate for `name` (openssl). Returns (cert, key)."""
    os.makedirs(folder, exist_ok=True)
    cert, key = os.path.join(folder, "c-%s.pem" % name), os.path.join(folder, "k-%s.pem" % name)
    args = ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=%s" % name,
            "-addext", "subjectAltName=DNS:%s" % name, "-keyout", key, "-out", cert]
    if expired:
        # Valid for one day, starting two days ago (openssl 3.4 and later).
        args += ["-not_before", days_ago(2), "-not_after", days_ago(1)]
    else:
        args += ["-days", str(days)]
    done = subprocess.run(args, stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    if done.returncode and expired:
        return expired_cert(folder, name, cert, key, cn=name, san="DNS:%s" % name)
    done.check_returncode()
    return cert, key


# ---- files and folders Funnel may not read or write
#
# os.chmod takes nothing away on Windows (a folder stays writable, a file
# readable), so there the same is said with an access rule for everyone.

WINDOWS = os.name == "nt"


def _icacls(path, *args):
    subprocess.run(["icacls", path] + list(args), check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return path


def no_read(path):
    """Nobody may read this file's content (its name and size still show)."""
    if WINDOWS:
        return _icacls(path, "/deny", "*S-1-1-0:(RD)")
    os.chmod(path, 0)
    return path


def no_write(folder):
    """Nothing may be added to, renamed in or deleted from this folder."""
    if WINDOWS:
        return _icacls(folder, "/deny", "*S-1-1-0:(WD,AD,DC)")
    os.chmod(folder, 0o555)
    return folder


def allow(path):
    """Undo `no_read` / `no_write`, so the check can look and the folder can be removed."""
    if WINDOWS:
        return _icacls(path, "/remove:d", "*S-1-1-0")
    os.chmod(path, 0o755 if os.path.isdir(path) else 0o644)
    return path


def rmtree(path):
    """shutil.rmtree, also of what Git wrote: its object files are read-only,
    and Windows doesn't delete those."""
    def writable(func, p, _):
        os.chmod(p, 0o700)
        func(p)
    shutil.rmtree(path, onerror=writable)


def link_to(target, link):
    """`link` leads to the file `target`. Where a symbolic link needs a right
    this account doesn't have (Windows without developer mode), the folder of
    `link` becomes a junction to the folder of `target`, which needs none: the
    file is reached through a link out of the workspace either way."""
    try:
        os.makedirs(os.path.dirname(link), exist_ok=True)
        os.symlink(target, link)
    except OSError:
        if not WINDOWS or os.path.basename(target) != os.path.basename(link):
            raise
        os.rmdir(os.path.dirname(link))
        subprocess.run(["cmd", "/c", "mklink", "/J", os.path.dirname(link), os.path.dirname(target)], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return link


def tls_server(cert, key):
    """An HTTPS server that answers 200 {"tls":true}. Returns its port."""

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            body = b'{"tls":true}'
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = H.LocalServer(("127.0.0.1", 0), Handler)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_address[1]


def ws_server(mode):
    """A local WebSocket server. Modes: "echo" (text back), "close" (closes
    right after the handshake), "badframe" (garbage after the handshake),
    "binary" (one binary frame), "burst" (500 messages at once), "big" (one
    1 MB text), "badaccept" (a 101 with the wrong accept key)."""
    import base64
    import hashlib
    import struct
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)

    def frame(op, data):
        n = len(data)
        if n < 126:
            head = bytes([0x80 | op, n])
        elif n < 65536:
            head = bytes([0x80 | op, 126]) + struct.pack(">H", n)
        else:
            head = bytes([0x80 | op, 127]) + struct.pack(">Q", n)
        return head + data

    def recv_exact(c, n):
        out = b""
        while len(out) < n:
            got = c.recv(n - len(out))
            if not got:
                raise OSError("closed")
            out += got
        return out

    def serve(c):
        try:
            req = b""
            while b"\r\n\r\n" not in req:
                got = c.recv(4096)
                if not got:
                    return
                req += got
            key = [l.split(b":", 1)[1].strip() for l in req.split(b"\r\n")
                   if l.lower().startswith(b"sec-websocket-key")][0]
            accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
            if mode == "badaccept":
                accept = base64.b64encode(b"not-the-right-key-at-all")
            c.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                      b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
            if mode == "close":
                c.sendall(frame(8, struct.pack(">H", 1000) + b"bye"))
                time.sleep(0.5)
                return
            if mode == "badframe":
                c.sendall(b"\xff\xff\xff\xff\xff\xff\xff\xff\x00\x01garbage")
                time.sleep(2)
                return
            if mode == "binary":
                c.sendall(frame(2, bytes(range(256))))
            if mode == "burst":
                c.sendall(b"".join(frame(1, ("m%d" % i).encode()) for i in range(500)))
            if mode == "big":
                c.sendall(frame(1, b"z" * (1024 * 1024)))
            while True:
                b1, b2 = recv_exact(c, 2)
                op, n = b1 & 0x0F, b2 & 0x7F
                if n == 126:
                    n = struct.unpack(">H", recv_exact(c, 2))[0]
                elif n == 127:
                    n = struct.unpack(">Q", recv_exact(c, 8))[0]
                mask = recv_exact(c, 4) if b2 & 0x80 else b"\0\0\0\0"
                data = bytes(x ^ mask[i % 4] for i, x in enumerate(recv_exact(c, n)))
                if op == 9:
                    c.sendall(frame(10, data))
                elif op in (1, 2):
                    c.sendall(frame(op, data))
                elif op == 8:
                    c.sendall(frame(8, b""))
                    return
        except (OSError, IndexError):
            pass
        finally:
            c.close()

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return "ws://127.0.0.1:%d/live" % srv.getsockname()[1]


def silent_port():
    """A port that takes the connection and then says nothing, ever."""
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(64)
    silent_port.keep = getattr(silent_port, "keep", []) + [srv]
    return srv.getsockname()[1]


def raw_server(answer):
    """A TCP server that sends `answer` (bytes) to whoever connects, then
    closes. Returns its port. For answers no HTTP library would write."""
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)

    def serve(c):
        try:
            c.settimeout(5)
            try:
                c.recv(65536)
            except OSError:
                pass
            c.sendall(answer)
        except OSError:
            pass
        finally:
            c.close()

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return srv.getsockname()[1]
