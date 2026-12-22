"""A fifth round of negative and edge cases, sending requests (REST, headers
as JSON, gRPC, WebSocket, TLS and response states, Import). On top of
e2e_ne_*.py, e2e_ne2.py, e2e_ne3.py and e2e_ne4_requests.py: at least ten
negative and ten edge cases per feature, where the code looked weakest:
secrets on screen and in History, requests built from a teammate's file,
gRPC-Web (a server made here answers it), numbers in JSON, TLS trust."""

import base64
import glob
import gzip
import hashlib
import http.server
import json
import os
import socket
import ssl
import struct
import subprocess
import threading
import time
import uuid
from urllib.parse import parse_qs, urlsplit

import e2e_ne_common as C
from e2e_ne4_requests import W, alive, err, failed, resp, tabs, ws_custom, ws_frame  # the round before
from e2e_ne_common import field, write

TOKEN = "staging-token-3f1a"  # the sample's secret {{token}}, in Staging


def history(home):
    """History as it is on disk."""
    try:
        return C.H.read(os.path.join(home, "history.jsonl"))
    except OSError:
        return ""


def on_disk(home):
    """Every file the app wrote, as one text: not the dumps of these checks,
    nor what a case put in `src` to import."""
    skip = ("state", "stderr.txt", "shot.png")
    return C.read_all([p for p in glob.glob(os.path.join(home, "**", "*"), recursive=True)
                       if os.path.isfile(p) and not os.path.basename(p).startswith(skip)
                       and not os.path.relpath(p, home).startswith("src" + os.sep)])


def with_settings(settings, steps):
    """A case that starts with this settings.json."""
    def setup(home):
        write(os.path.join(home, "settings.json"), json.dumps(settings))
        return steps(home) if callable(steps) else steps
    return setup


def collection(home, *requests):
    """A collection file as a teammate could have written it. JSON, which
    YAML reads: body kinds, auth and options no script step sets."""
    nodes = [dict(r, node="request", id=str(uuid.uuid4())) for r in requests]
    write(os.path.join(home, "workspace", "collections", "five.yaml"),
          json.dumps({"id": str(uuid.uuid4()), "name": "Five", "nodes": nodes}))


def read_body(handler):
    if handler.headers.get("Transfer-Encoding", "").lower() == "chunked":
        out = b""
        while True:
            size = int(handler.rfile.readline().strip() or b"0", 16)
            if size == 0:
                handler.rfile.readline()
                return out
            out += handler.rfile.read(size)
            handler.rfile.readline()
    n = int(handler.headers.get("Content-Length") or 0)
    return handler.rfile.read(n) if n else b""


def echo_server(pages=None, tls=None, v6=False):
    """A local HTTP server that answers with the path and method it got, as
    JSON; under /mirror/… also with the headers and the body, as httpbin
    does. /wait/S/… sleeps S seconds first, /hop/N/… is redirected N times,
    /to?u=URL redirects to URL, and `pages` maps a first path segment to
    (content type, body, extra headers). `tls` is (cert, key).
    Returns (base URL, Recorder)."""
    rec = C.Recorder()
    pages = pages or {}

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def reply(self, code, body=b"", ctype="application/json", extra=()):
            self.send_response(code)
            if ctype:
                self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            if body and self.command != "HEAD":
                self.wfile.write(body)

        def handle_any(self):
            data = read_body(self)
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], data))
            parts = urlsplit(self.path).path.strip("/").split("/")
            if parts[0] == "wait":
                time.sleep(float(parts[1]))
            if parts[0] == "hop" and int(parts[1]) > 0:
                self.reply(302, extra=(("Location", "/hop/%d/%s" % (int(parts[1]) - 1, "/".join(parts[2:]))),))
            elif parts[0] == "to":
                self.reply(302, extra=(("Location", parse_qs(urlsplit(self.path).query)["u"][0]),))
            elif parts[0] in pages:
                ctype, body, extra = pages[parts[0]]
                self.reply(200, body, ctype, extra)
            else:
                out = {"path": self.path, "method": self.command, "len": len(data)}
                if parts[0] == "mirror":
                    out.update(headers=dict(self.headers.items()), body=data.decode("latin-1"))
                self.reply(200, json.dumps(out).encode())

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = handle_any

        def log_message(self, *args):
            pass

    class V6(C.H.LocalServer):
        address_family = socket.AF_INET6

    server = V6(("::1", 0), Handler) if v6 else C.H.LocalServer(("127.0.0.1", 0), Handler)
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(*tls)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    host = "[::1]" if v6 else "localhost" if tls else "127.0.0.1"
    return "%s://%s:%d" % ("https" if tls else "http", host, server.server_address[1]), rec


# ------------------------------------------------------------------ gRPC-Web

def varint(n):
    out = b""
    while n > 0x7F:
        out += bytes([n & 0x7F | 0x80])
        n >>= 7
    return out + bytes([n])


def pb(number, data):
    """One length-delimited field of a protobuf message."""
    return bytes([number << 3 | 2]) + varint(len(data)) + data


def gframe(flag, payload):
    """A gRPC-Web frame: 0 is a message, 0x80 the status."""
    return bytes([flag]) + struct.pack(">I", len(payload)) + payload


OK_STATUS = gframe(0x80, b"grpc-status:0\r\n")


def said(text):
    """A HelloResponse and an OK status."""
    return gframe(0, pb(1, text if isinstance(text, bytes) else text.encode())) + OK_STATUS


def web_server(body=None, code=200, ctype="application/grpc-web+proto", extra=(), wait=0.0, tls=None):
    """A gRPC-Web server (one HTTP POST a call) that answers every call with
    `body`; over TLS when `tls` is (cert, key). Returns (host:port, Recorder):
    the metadata arrives as headers."""
    rec = C.Recorder()
    body = said("web") if body is None else body

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_POST(self):
            data = read_body(self)
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], data))
            time.sleep(wait)
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(*tls)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "%s:%d" % ("localhost" if tls else "127.0.0.1", server.server_address[1]), rec


WEB = {"grpc_transport": "grpc_web"}


def web_call(addr, more="", waits=3):
    """The sample's SayHello sent to `addr` without TLS."""
    return "sample,tab:0,setaddr:%s,notls,%ssend%s,dump" % (addr, more, ",x" * waits)


# ---------------------------------------------------------------- WebSocket

def ws_recorder(echo=False, hold=0.0, tls=None, v6=False, protocol=None):
    """A WebSocket server that keeps what it gets: ("GET", path, headers, b"")
    for a handshake, ("TEXT", "", [], bytes) for a message. `hold` seconds
    pass before it answers the handshake. Returns (URL, Recorder)."""
    rec = C.Recorder()
    srv = socket.socket(socket.AF_INET6 if v6 else socket.AF_INET)
    srv.bind(("::1" if v6 else "127.0.0.1", 0))
    srv.listen(16)
    ctx = None
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(*tls)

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
            if ctx:
                c = ctx.wrap_socket(c, server_side=True)
            req = b""
            while b"\r\n\r\n" not in req:
                got = c.recv(4096)
                if not got:
                    return
                req += got
            lines = req.split(b"\r\n\r\n")[0].decode("latin-1").split("\r\n")
            headers = [(k.strip().lower(), v.strip()) for k, v in (l.split(":", 1) for l in lines[1:] if ":" in l)]
            rec.add(("GET", lines[0].split(" ")[1], headers, b""))
            key = dict(headers)["sec-websocket-key"]
            accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
            time.sleep(hold)
            c.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                      + (b"Sec-WebSocket-Protocol: " + protocol.encode() + b"\r\n" if protocol else b"")
                      + b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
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
                    c.sendall(ws_frame(10, data))
                elif op == 1:
                    rec.add(("TEXT", "", [], data))
                    if echo:
                        c.sendall(ws_frame(1, data))
                elif op == 8:
                    c.sendall(ws_frame(8))
                    return
        except (OSError, IndexError, KeyError, ValueError):
            pass
        finally:
            c.close()

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return "%s://%s:%d/live" % ("wss" if tls else "ws", "[::1]" if v6 else "localhost" if tls else "127.0.0.1",
                                srv.getsockname()[1]), rec


def texts(rec):
    return [g[3] for g in rec.got if g[0] == "TEXT"]


def handshakes(rec):
    return [g for g in rec.got if g[0] == "GET"]


# ---------------------------------------------------------------------- TLS

def leaf_cert(folder, name, san="DNS:localhost", expired=False):
    """A self-signed certificate that says it is no CA (rustls refuses one
    that says it is as a server's own). Returns (cert, key)."""
    os.makedirs(folder, exist_ok=True)
    cert, key, cnf = (os.path.join(folder, "%s-%s" % (name, f)) for f in ("cert.pem", "key.pem", "cert.cnf"))
    write(cnf, "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=localhost\n"
               "[ext]\nsubjectAltName=%s\nbasicConstraints=critical,CA:FALSE\n" % san)
    args = ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-config", cnf, "-keyout", key, "-out", cert]
    if expired:
        args += ["-not_before", C.days_ago(2), "-not_after", C.days_ago(1)]
    else:
        args += ["-days", "2"]
    done = subprocess.run(args, stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    if done.returncode and expired:  # an openssl before 3.4: the same certificate another way
        return C.expired_cert(folder, name, cert, key, san=san, more="basicConstraints=critical,CA:FALSE\n")
    done.check_returncode()
    return cert, key


def tls_port(pair, answer=None, setup=None):
    """A TLS server on a port of its own: after the handshake it reads the
    request and sends `answer` (an HTTP 200 by default). `setup(ctx)` changes
    what it asks of the client. Returns the port."""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(*pair)
    if setup:
        setup(ctx)
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)
    answer = b'HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{"tls":true}' if answer is None else answer

    def serve(c):
        try:
            c.settimeout(5)
            c = ctx.wrap_socket(c, server_side=True)
            c.recv(65536)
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


def raw_parts(parts, pause):
    """A TCP server that sends `parts` one by one, `pause` seconds apart."""
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)

    def serve(c):
        try:
            c.settimeout(5)
            c.recv(65536)
            for p in parts:
                c.sendall(p)
                time.sleep(pause)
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


# --------------------------------------------------------------------- REST

def rest_cases(tmp):
    base, rec = echo_server()
    v6, v6rec = echo_server(v6=True)

    def url(path, tab=1, extra="", waits=3):
        return "sample,tab:%d,%sseturl:%s%s,send%s,dump" % (tab, extra, base, path, ",x" * waits)

    def curl(name, text, waits=3):
        def setup(home):
            return "pastefile:%s,x,send%s,dump" % (write(os.path.join(home, name), text), ",x" * waits)
        return setup

    def body(name, text, path):
        def setup(home):
            return "sample,tab:2,seturl:%s%s,setmsgfile:%s,x,send%s,dump" % (base, path, write(os.path.join(home, name), text), W)
        return setup

    def header(name, value, path, tab=1):
        def setup(home):
            p = write(os.path.join(home, name), json.dumps(value))
            return "sample,tab:%d,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,send%s,dump" % (tab, base, path, p, W)
        return setup

    def mine(path, waits=3, **request):
        """One request of a teammate's file, opened and sent."""
        def setup(home):
            collection(home, dict({"name": "Mine", "protocol": "http", "method": "GET", "url": base + path}, **request))
            return "tab:0,x,send%s,dump" % (",x" * waits)
        return setup

    hit = lambda tag: rec.hits(tag)
    sent = lambda tag, name: rec.header(tag, name)
    form = lambda tag: [parse_qs(g[3].decode("utf-8"), keep_blank_values=True) for g in hit(tag)]
    basic = lambda text: "Basic " + base64.b64encode(text.encode()).decode()

    def two_tabs(home):
        return ("sample,tab:1,seturl:%s/wait/3/re83-slow,send,tab:2,seturl:%s/re83-fast,send,x,x,x,x,x,dump:fast,tab:1,x,dump"
                % (base, base))

    cases = [
        ("RN71 Negative: a URL that turns out to be no URL doesn't show the secret that filled it",
         "sample,tab:1,seturl:http://127.0.0.1:99999/rn71?k={{token}},send,x,x,dump", lambda h, s: failed(s) and TOKEN not in err(s)),
        ("RN72 Negative: a server that sends the Bearer token back (as httpbin does) doesn't put it in History in plain text",
         url("/mirror/rn72", tab=2),
         lambda h, s: resp(s).startswith("200") and sent("/rn72", "authorization") == ["Bearer " + TOKEN] and TOKEN not in history(h)),
        ("RN73 Negative: a token after the # of a URL, never sent, isn't kept in History", url("/rn73#access_token=frag-rn73-secret"),
         lambda h, s: [g[1] for g in hit("/rn73")] == ["/rn73"] and "frag-rn73-secret" not in history(h)),
        ("RN74 Negative: a chain of 6 redirects stops and says it is about redirects", url("/hop/6/rn74", waits=4),
         lambda h, s: failed(s) and "redirect" in err(s).lower() and len(hit("/hop/0/rn74")) == 0),
        ("RN75 Negative: a cURL whose headers are in a file (-H @file) opens nothing, as for a body in a file",
         curl("rn75.txt", "curl -H @headers.txt '%s/rn75'" % base), lambda h, s: tabs(s) == [] and hit("/rn75") == []),
        ("RN76 Negative: a cURL --data-urlencode that names a file (q@file) isn't sent as that text",
         curl("rn76.txt", "curl '%s/rn76' --data-urlencode 'q@body.txt'" % base), lambda h, s: tabs(s) == [] and hit("/rn76") == []),
        ("RN77 Negative: an upload of a folder isn't sent and says it can't be read",
         lambda home: "sample,tab:2,seturl:%s/rn77,multipart:%s,x,send%s,dump" % (base, home, W),
         lambda h, s: failed(s) and "read" in err(s) and hit("/rn77") == []),
        ("RN78 Negative: an upload whose file is gone isn't sent and names the file",
         lambda home: "sample,tab:2,seturl:%s/rn78,multipart:%s,x,send%s,dump" % (base, os.path.join(home, "gone-rn78.bin"), W),
         lambda h, s: failed(s) and "gone-rn78.bin" in err(s) and hit("/rn78") == []),
        ("RN79 Negative: a Basic user name that is a missing {{variable}} isn't sent and is named",
         mine("/rn79", auth={"type": "basic", "username": "{{nouser79}}", "password": "p"}),
         lambda h, s: failed(s) and "nouser79" in err(s) and hit("/rn79") == []),
        ("RN80 Negative: Send pressed again while the answer is on its way sends one request",
         "sample,tab:1,seturl:%s/wait/3/rn80,send,send,x,x,x,x,x,dump" % base,
         lambda h, s: resp(s).startswith("200") and len(hit("/rn80")) == 1),
        ("RN81 Negative: closing the tab while the answer is on its way ends it: the status bar stops saying Sending",
         "sample,tab:1,seturl:%s/wait/3/rn81,send,x,key:cmd+W,x,x,x,x,dump" % base,
         lambda h, s: "Get user" not in tabs(s) and len(hit("/rn81")) == 1 and not field(s, "status").startswith("Sending")),
        ("RN82 Negative: a cURL with --max-time 1 gives up on a 3 s answer after 1 s", curl("rn82.txt", "curl -m 1 '%s/wait/3/rn82'" % base, 4),
         lambda h, s: failed(s) and "1 s" in err(s)),
        ("RN83 Negative: pwd and private_key in a JSON body aren't kept in History",
         body("rn83.json", '{"user": "a", "pwd": "hunter2-rn83", "private_key": "pk-rn83-secret"}', "/rn83"),
         lambda h, s: len(hit("/rn83")) == 1 and "/rn83" in history(h) and "hunter2-rn83" not in history(h)
         and "pk-rn83-secret" not in history(h)),
        ("RN84 Negative: a password in the URL (user:password@) isn't kept in History",
         "sample,tab:1,seturl:%s/rn84,send%s,dump" % (base.replace("://", "://user:pw-rn84@"), W),
         lambda h, s: sent("/rn84", "authorization") == [basic("user:pw-rn84")] and "/rn84" in history(h)
         and "pw-rn84" not in history(h) and basic("user:pw-rn84")[6:] not in history(h)),
        ("RN85 Negative: Transfer-Encoding typed by hand doesn't cut or double the body",
         header("rn85.json", {"Transfer-Encoding": "chunked"}, "/rn85", tab=2),
         lambda h, s: alive(s) and len(hit("/rn85")) <= 1 and all(json.loads(g[3]).get("remember") is True for g in hit("/rn85"))),
        ("RN86 Negative: an API key with no name yet is left out or asked for, not reported as a 'builder error'",
         mine("/rn86", auth={"type": "api_key", "key": "", "value": "v-rn86", "location": "Header"}),
         lambda h, s: alive(s) and (resp(s).startswith("200") or (failed(s) and "builder" not in err(s)))),
        # ---- edge
        ("RE71 Edge: an API key named Authorization is sent as that header",
         mine("/re71", auth={"type": "api_key", "key": "Authorization", "value": "Token k-re71", "location": "Header"}),
         lambda h, s: sent("/re71", "authorization") == ["Token k-re71"]),
        ("RE72 Edge: an API key in the query with & and = in it is one parameter",
         mine("/re72", auth={"type": "api_key", "key": "k", "value": "a&b=c d", "location": "Query"}),
         lambda h, s: [parse_qs(urlsplit(g[1]).query) for g in hit("/re72")] == [{"k": ["a&b=c d"]}]),
        ("RE73 Edge: a form body arrives with &, =, + and é in its fields",
         mine("/re73", method="POST", body={"kind": "Form", "form": [{"key": "k&1", "value": "v=1+2 é"}, {"key": "plain", "value": "x"}]}),
         lambda h, s: form("/re73") == [{"k&1": ["v=1+2 é"], "plain": ["x"]}]
         and "x-www-form-urlencoded" in "".join(sent("/re73", "content-type"))),
        ("RE74 Edge: a multipart text field arrives with its text",
         mine("/re74", method="POST", body={"kind": "Multipart", "multipart": [{"key": "note", "value": "héllo wörld"}]}),
         lambda h, s: [b'name="note"' in g[3] and "héllo wörld".encode() in g[3] for g in hit("/re74")] == [True]),
        ("RE75 Edge: a DELETE with a JSON body sends the body", mine("/re75", method="DELETE", body={"kind": "Json", "json": '{"id": 75}'}),
         lambda h, s: [(g[0], json.loads(g[3])) for g in hit("/re75")] == [("DELETE", {"id": 75})]),
        ("RE76 Edge: a Raw XML body goes out as application/xml",
         mine("/re76", method="POST", body={"kind": "Raw", "raw": "<a>1</a>", "raw_type": "Xml"}),
         lambda h, s: sent("/re76", "content-type") == ["application/xml"] and [g[3] for g in hit("/re76")] == [b"<a>1</a>"]),
        ("RE77 Edge: OPTIONS is sent as OPTIONS and its answer is shown", mine("/re77", method="OPTIONS"),
         lambda h, s: [g[0] for g in hit("/re77")] == ["OPTIONS"] and resp(s).startswith("200")),
        ("RE78 Edge: a switched-off header with a missing {{variable}} doesn't hold the request back",
         mine("/re78", headers=[{"key": "X-Off", "value": "{{nope78}}", "enabled": False}, {"key": "X-On", "value": "1"}]),
         lambda h, s: sent("/re78", "x-on") == ["1"] and sent("/re78", "x-off") == []),
        ("RE79 Edge: a Host header typed by hand is sent once", header("re79.json", {"Host": "typed.test"}, "/re79"),
         lambda h, s: sent("/re79", "host") == ["typed.test"]),
        ("RE80 Edge: a Content-Type typed by hand replaces Funnel's, it isn't sent twice",
         header("re80.json", {"Content-Type": "text/plain"}, "/re80", tab=2), lambda h, s: sent("/re80", "content-type") == ["text/plain"]),
        ("RE81 Edge: a cURL with --max-time 0 (no limit, for curl) doesn't cut a 2 s answer at 1 s",
         curl("re81.txt", "curl -m 0 '%s/wait/2/re81'" % base, 4), lambda h, s: resp(s).startswith("200")),
        ("RE82 Edge: the longest timeout a request can hold (4294967295 s) still answers", url("/re82", extra="timeout:4294967295,"),
         lambda h, s: resp(s).startswith("200")),
        ("RE83 Edge: two tabs waiting at once each get their own answer", two_tabs,
         lambda h, s: "re83-slow" in resp(s) and "re83-fast" in resp(C.H.read(os.path.join(h, "state-fast.txt")))),
        ("RE84 Edge: an IPv6 address in brackets reaches a server on ::1", "sample,tab:1,seturl:%s/re84,send%s,dump" % (v6, W),
         lambda h, s: resp(s).startswith("200") and len(v6rec.hits("/re84")) == 1),
        ("RE85 Edge: an address without http:// is sent as http://",
         "sample,tab:1,seturl:%s/re85,send%s,dump" % (base.replace("http://", ""), W), lambda h, s: len(hit("/re85")) == 1),
        ("RE86 Edge: a whole URL as a query value (?next=https://…) is sent as typed", url("/re86?next=https://a.test/x?y=1"),
         lambda h, s: [g[1] for g in hit("/re86")] == ["/re86?next=https://a.test/x?y=1"]),
        ("RE87 Edge: a request's own 5 s timeout wins over 1 s in Settings",
         with_settings({"timeout_secs": 1}, url("/wait/2/re87", extra="timeout:5,", waits=4)), lambda h, s: resp(s).startswith("200")),
        ("RE88 Edge: a cURL cookie (-b) is sent and isn't kept in History", curl("re88.txt", "curl -b 'sid=ck-re88' '%s/re88'" % base),
         lambda h, s: sent("/re88", "cookie") == ["sid=ck-re88"] and "/re88" in history(h) and "ck-re88" not in history(h)),
        ("RE89 Edge: a cURL user agent (-A) replaces Funnel's", curl("re89.txt", "curl -A 'agent-re89' '%s/re89'" % base),
         lambda h, s: sent("/re89", "user-agent") == ["agent-re89"]),
        ("RE90 Edge: a cURL with -d twice sends both fields in one POST", curl("re90.txt", "curl '%s/re90' -d a=1 -d b=2" % base),
         lambda h, s: [g[0] for g in hit("/re90")] == ["POST"] and form("/re90") == [{"a": ["1"], "b": ["2"]}]),
        ("RN91 Negative: Esc that closes Quick look leaves the request that is being sent alone",
         "sample,tab:1,seturl:%s/wait/2/rn91,x,send,x,quicklook,x,key:Escape,x,x,x,x,x,x,dump" % base,
         lambda h, s: resp(s).startswith("200") and "cancelled" not in field(s, "status")),
        ("RN92 Negative: deleting a request while it is sent cancels it; the status doesn't stay on Sending",
         "sample,tab:1,seturl:%s/wait/4/rn92,x,send,x,delete,x,confirm,x,x,dump" % base,
         lambda h, s: "Sending" not in field(s, "status") and "Get user" not in field(s, "tabs")),
    ]
    return C.run_cases(tmp, "rest5", cases)


# --------------------------------------------------------- headers as JSON

def kvjson_cases(tmp):
    base, rec = echo_server()
    wsurl, wsrec = ws_recorder()
    web, webrec = web_server()

    def kv(name, text, path, send=True, tab=1):
        def setup(home):
            p = write(os.path.join(home, name), text if isinstance(text, str) else json.dumps(text, ensure_ascii=False))
            return "sample,tab:%d,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,%sdump" % (tab, base, path, p, "send%s," % W if send else "")
        return setup

    def grpc(name, value, addr="{grpc}", more=""):
        def setup(home):
            p = write(os.path.join(home, name), json.dumps(value, ensure_ascii=False))
            return "sample,tab:0,setaddr:%s,%skvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % (addr, more, p)
        return setup

    def ws(name, value, tag):
        def setup(home):
            p = write(os.path.join(home, name), json.dumps(value))
            return "sample,tab:4,seturl:%s,kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % (wsurl.replace("/live", "/" + tag), p)
        return setup

    def fixed(home):
        bad = write(os.path.join(home, "ke79-a.json"), '{"X-Bad": ')
        good = write(os.path.join(home, "ke79-b.json"), '{"X-Good": "1"}')
        return "sample,tab:1,seturl:%s/ke79,kvjson:on,kvjsonfile:%s,x,kvjsonfile:%s,x,send%s,dump" % (base, bad, good, W)

    bad = lambda s: field(s, "kv_json").startswith("Some(Some(")
    sent = lambda tag, name: rec.header(tag, name)
    rows = lambda s: field(s, "kv_rows")
    log = lambda s: field(s, "ws_log")
    shook = lambda tag: [g for g in handshakes(wsrec) if tag in g[1]]
    ws_sent = lambda tag, name: [v for g in shook(tag) for k, v in g[2] if k == name]
    web_sent = lambda name: webrec.header("SayHello", name)
    symbols = "X-!#$%&'*+.^_`|~"
    cases = [
        ("KN71 Negative: a header name that is a missing {{variable}} isn't sent and is named", kv("kn71.json", {"{{nokey71}}": "v"}, "/kn71"),
         lambda h, s: failed(s) and "nokey71" in err(s) and rec.hits("/kn71") == []),
        ("KN72 Negative: a 70 KB header name is answered or refused, no hang", kv("kn72.json", {"X" * 70000: "v"}, "/kn72"),
         lambda h, s: alive(s) and (failed(s) or resp(s) != "")),
        ("KN73 Negative: a DEL character in a value never reaches the wire", kv("kn73.json", '{"X-Del": "a\\u007fb"}', "/kn73"),
         lambda h, s: alive(s) and (failed(s) or resp(s) != "") and all("\x7f" not in v for v in sent("/kn73", "x-del"))),
        ("KN74 Negative: a number with a zero in front (007) isn't JSON, the rows stay", kv("kn74.json", '{"X-N": 007}', "/kn74", send=False),
         lambda h, s: bad(s) and "X-Client" in rows(s)),
        ("KN75 Negative: a mistake on the fourth line is reported on line 4",
         kv("kn75.json", '{\n  "X-A": "1",\n  "X-B":\n}', "/kn75", send=False), lambda h, s: bad(s) and "Line 4" in field(s, "kv_json")),
        ("KN76 Negative: an empty list sends no such header and keeps the others", kv("kn76.json", '{"X-Gone": [], "X-Stay": "1"}', "/kn76"),
         lambda h, s: sent("/kn76", "x-gone") == [] and sent("/kn76", "x-stay") == ["1"]),
        ("KN77 Negative: a line break in a gRPC metadata value names the row, the call isn't made",
         grpc("kn77.json", {"x-name": "a\nx-evil: 1"}), lambda h, s: failed(s) and "x-name" in err(s)),
        ("KN78 Negative: a gRPC metadata name with a colon (:path) is named, the call isn't made",
         grpc("kn78.json", {":path": "/evil"}), lambda h, s: failed(s) and ":path" in err(s)),
        ("KN79 Negative: a line break in a WebSocket header can't add a header, and the row is named",
         ws("kn79.json", {"X-A": "a\r\nX-Evil: 1"}, "kn79"),
         lambda h, s: "Connected" not in log(s) and "X-A" in log(s) and ws_sent("kn79", "x-evil") == []),
        ("KN80 Negative: a WebSocket header name with a space is named, nothing is dialled", ws("kn80.json", {"X A": "1"}, "kn80"),
         lambda h, s: "Connected" not in log(s) and "X A" in log(s) and shook("kn80") == []),
        ("KN81 Negative: a missing {{variable}} in a WebSocket header is named, nothing is dialled",
         ws("kn81.json", {"X-V": "{{nope81}}"}, "kn81"),
         lambda h, s: "Connected" not in log(s) and "nope81" in log(s) and shook("kn81") == []),
        # ---- edge
        ("KE71 Edge: a 30-digit number is sent digit for digit", kv("ke71.json", '{"X-Big": 123456789012345678901234567890}', "/ke71"),
         lambda h, s: sent("/ke71", "x-big") == ["123456789012345678901234567890"]),
        ("KE72 Edge: a number with a zero at its end (1.10) is sent as typed", kv("ke72.json", '{"X-V": 1.10}', "/ke72"),
         lambda h, s: sent("/ke72", "x-v") == ["1.10"]),
        ("KE73 Edge: the same name twice sends both values", kv("ke73.json", '{"X-D": "1", "X-D": "2"}', "/ke73"),
         lambda h, s: sent("/ke73", "x-d") == ["1", "2"]),
        ("KE74 Edge: a list of two values goes out twice with a WebSocket handshake, as for REST", ws("ke74.json", {"X-Multi": ["a", "b"]}, "ke74"),
         lambda h, s: "Connected" in log(s) and ",".join(ws_sent("ke74", "x-multi")).replace(" ", "") == "a,b"),
        ("KE75 Edge: a list of two values goes out twice as gRPC metadata",
         with_settings(WEB, grpc("ke75.json", {"x-multi": ["a", "b"]}, web, "notls,")),
         lambda h, s: resp(s).startswith("OK") and ",".join(web_sent("x-multi")).replace(" ", "") == "a,b"),
        ("KE76 Edge: a name made of every symbol a header may have", kv("ke76.json", {symbols: "v"}, "/ke76"),
         lambda h, s: sent("/ke76", symbols.lower()) == ["v"]),
        ("KE77 Edge: Connection: close typed by hand still gets the answer", kv("ke77.json", {"Connection": "close"}, "/ke77"),
         lambda h, s: resp(s).startswith("200") and sent("/ke77", "connection") == ["close"]),
        ("KE78 Edge: Expect: 100-continue typed by hand doesn't hold the POST back", kv("ke78.json", {"Expect": "100-continue"}, "/ke78", tab=2),
         lambda h, s: resp(s).startswith("200") and [json.loads(g[3]).get("remember") for g in rec.hits("/ke78")] == [True]),
        ("KE79 Edge: a right JSON after a wrong one clears the mistake and replaces the rows", fixed,
         lambda h, s: field(s, "kv_json") == "Some(None)" and sent("/ke79", "x-good") == ["1"] and sent("/ke79", "x-client") == []),
        ("KE80 Edge: rows typed as JSON are still there after a restart", kv("ke80.json", {"X-Keep80": "v"}, "/ke80", send=False),
         lambda h, s: "X-Keep80=v" in rows(s) and "X-Keep80=v" in rows(C.H.run_app(h, "tab:1,x,dump"))),
        ("KE81 Edge: a -bin metadata value arrives as its bytes",
         with_settings(WEB, grpc("ke81.json", {"x-data-bin": "aGkA/w=="}, web, "notls,")),
         lambda h, s: [base64.b64decode(v + "=" * (-len(v) % 4)) for v in web_sent("x-data-bin")] == [b"hi\x00\xff"]),
        ("KE82 Edge: a secret {{variable}} in metadata is sent filled in and hidden in History",
         with_settings(WEB, grpc("ke82.json", {"x-env": "{{token}}"}, web, "notls,")),
         lambda h, s: web_sent("x-env") == [TOKEN] and TOKEN not in field(s, "history_sent") and TOKEN not in history(h)),
        ("KE83 Edge: an Accept typed by hand is the only Accept", kv("ke83.json", {"Accept": "text/csv"}, "/ke83"),
         lambda h, s: sent("/ke83", "accept") == ["text/csv"]),
        ("KE84 Edge: a User-Agent typed by hand replaces Funnel's", kv("ke84.json", {"User-Agent": "ua-ke84"}, "/ke84"),
         lambda h, s: sent("/ke84", "user-agent") == ["ua-ke84"]),
        ("KE85 Edge: é in a gRPC metadata value reaches the server as UTF-8",
         with_settings(WEB, grpc("ke85.json", {"x-name": "café"}, web, "notls,")),
         lambda h, s: [v.encode("latin-1").decode("utf-8") for v in web_sent("x-name")] == ["café"]),
    ]
    return C.run_cases(tmp, "kvjson5", cases)


# --------------------------------------------------------------------- gRPC

def grpc_cases(tmp):
    other, other_rec = echo_server()
    cert = leaf_cert(os.path.join(tmp, "ne", "grpc5-certs"), "web")
    trust = {"env": {"SSL_CERT_FILE": cert[0]}}
    over_tls = lambda tag: "sample,tab:0,setaddr:%s,send,x,x,x,x,x,dump" % addr(tag)
    bad_request = pb(1, pb(1, b"email84") + pb(2, b"must have an @"))  # google.rpc.BadRequest
    status = b"\x08\x03" + pb(2, b"bad input") + pb(3, pb(1, b"type.googleapis.com/google.rpc.BadRequest") + pb(2, bad_request))
    big = said(b"y" * (5 * 1024 * 1024))
    servers = {
        "gn71": web_server(b"\x00" + struct.pack(">I", 100) + b"abc"),
        "gn72": web_server(b"\x00\xff\xff\xff\xff" + b"abc"),
        "gn73": web_server(gframe(1, b"xx") + OK_STATUS),
        "gn74": web_server(b"<html><body>Sign in</body></html>", ctype="text/html"),
        "gn75": web_server(base64.b64encode(said("text")), ctype="application/grpc-web-text"),
        "gn76": web_server(OK_STATUS),
        "gn77": web_server(gframe(0, b"\xff\xff\xff\xff") + OK_STATUS),
        "gn78": web_server(b"", code=302, ctype="text/plain", extra=(("Location", other + "/steal78"),)),
        "gn79": web_server(wait=3.0),
        "gn80": web_server(gframe(0x80, b"grpc-status:3\r\ngrpc-message:bad\r\ngrpc-status-details-bin:!!!not-base64!!!\r\n")),
        "gn81": web_server(big),
        "gn82": web_server(gframe(0, pb(1, b"odd")) + gframe(0x80, b"grpc-status:abc\r\n")),
        "gn85": web_server(),
        "ge71": web_server(),
        "ge72": web_server(),
        "ge73": web_server(),
        "ge74": web_server(b"", extra=(("grpc-status", "5"), ("grpc-message", "no such user"))),
        "ge75": web_server(gframe(0x80, b"grpc-status:7\r\ngrpc-message:caf%C3%A9%20ferm%C3%A9\r\n")),
        "ge76": web_server(gframe(0, pb(1, b"first")) + gframe(0, pb(1, b"second")) + OK_STATUS),
        "ge77": web_server(gframe(0, pb(1, b"known") + pb(9, b"from a newer server")) + OK_STATUS),
        "ge78": web_server(ctype="application/grpc-web"),
        "ge79": web_server(),
        "ge80": web_server(),
        "ge81": web_server(),
        "ge82": web_server(said(b"m" * (1024 * 1024))),
        "ge83": web_server(big),
        "ge84": web_server(gframe(0x80, b"grpc-status:3\r\ngrpc-message:bad%20input\r\ngrpc-status-details-bin:"
                                  + base64.b64encode(status) + b"\r\n")),
        "ge85": web_server(gframe(0, pb(1, b"traced")) + gframe(0x80, b"grpc-status:0\r\nx-trace:t-ge85\r\n")),
        "ge86": web_server(),
        "ge87": web_server(tls=cert),
        "ge88": web_server(tls=cert),
    }
    addr = lambda tag: servers[tag][0]
    got = lambda tag: servers[tag][1]
    meta = lambda tag, name: got(tag).header("SayHello", name)
    web = lambda tag, more="", waits=3, **settings: with_settings(dict(WEB, **settings), web_call(addr(tag), more, waits))
    shown = lambda s: resp(s) + " " + err(s)  # an answer or a failure, whichever it was
    okay = lambda s, text="web": resp(s).startswith("OK") and ('"reply": "%s' % text) in resp(s)

    def kvjson(tag, value):
        def setup(home):
            p = write(os.path.join(home, tag + ".json"), json.dumps(value))
            return web_call(addr(tag), "kvjson:on,kvjsonfile:%s,x," % p)
        return with_settings(WEB, setup)

    def message(tag, text):
        def setup(home):
            return web_call(addr(tag), "setmsgfile:%s,x," % write(os.path.join(home, tag + ".json"), text))
        return with_settings(WEB, setup)

    def native(name, text="", metadata=None):
        def setup(home):
            steps = "sample,tab:0,setaddr:{grpc},"
            if text:
                steps += "setmsgfile:%s,x," % write(os.path.join(home, name + ".json"), text)
            if metadata:
                steps += "kvjson:on,kvjsonfile:%s,x," % write(os.path.join(home, name + "-md.json"), json.dumps(metadata))
            return steps + "send,x,x,x,x,dump"
        return setup

    remembered = lambda h: json.loads(C.H.read(os.path.join(h, "settings.json"))).get("grpc_web_hosts")
    cases = [
        ("GN71 Negative: a gRPC-Web answer cut short isn't shown as OK and says it was cut", web("gn71"),
         lambda h, s: not resp(s).startswith("OK") and "cut short" in shown(s)),
        ("GN72 Negative: a gRPC-Web frame that claims 4 GB isn't waited for or allocated", web("gn72"),
         lambda h, s: not resp(s).startswith("OK") and "cut short" in shown(s)),
        ("GN73 Negative: a compressed gRPC-Web answer says it is compressed, not garbage", web("gn73"),
         lambda h, s: not resp(s).startswith("OK") and "compressed" in shown(s)),
        ("GN74 Negative: a web page where the gRPC-Web answer should be says so", web("gn74"),
         lambda h, s: failed(s) and "gRPC-Web" in err(s) and "text/html" in err(s)),
        ("GN75 Negative: gRPC-Web's text form says it can't be read yet", web("gn75"), lambda h, s: failed(s) and "text form" in err(s)),
        ("GN76 Negative: an OK without a message isn't shown as an empty answer", web("gn76"),
         lambda h, s: not resp(s).startswith("OK") and "no message" in shown(s)),
        ("GN77 Negative: bytes that are no HelloResponse say so", web("gn77"), lambda h, s: failed(s) and "HelloResponse" in err(s)),
        ("GN78 Negative: a redirect is not followed with the call's metadata", web("gn78"),
         lambda h, s: alive(s) and not resp(s).startswith("OK") and other_rec.hits("/steal78") == [] and len(got("gn78").got) == 1),
        ("GN79 Negative: a gRPC-Web server slower than the 1 s timeout says no response after 1 s", web("gn79", "timeout:1,", 4),
         lambda h, s: failed(s) and "1 s" in err(s)),
        ("GN80 Negative: error details that aren't Base64 don't crash or hang the call", web("gn80", waits=4),
         lambda h, s: alive(s) and (failed(s) or resp(s) != "")),
        ("GN81 Negative: a 5 MB answer over the 4 MB limit names the limit", web("gn81", waits=5),
         lambda h, s: not resp(s).startswith("OK") and "limit" in shown(s)),
        ("GN82 Negative: a status that isn't a number isn't shown as OK", web("gn82"), lambda h, s: alive(s) and not resp(s).startswith("OK")
         and shown(s).strip() != ""),
        ("GN83 Negative: a 5 MB greeting over the 4 MB limit isn't sent and names the limit",
         native("gn83", '{"greeting": "%s"}' % ("y" * (5 * 1024 * 1024))),
         lambda h, s: not resp(s).startswith("OK") and "limit" in shown(s)),
        ("GN84 Negative: a deadline typed as metadata (grpc-timeout: 1n) isn't reported as the 20 s of Settings",
         native("gn84", metadata={"grpc-timeout": "1n"}), lambda h, s: not resp(s).startswith("OK") and "20 s" not in shown(s)),
        ("GN85 Negative: a 0 MB limit in settings.json names the limit, no crash", web("gn85", grpc_max_message_mb=0),
         lambda h, s: alive(s) and (okay(s) or "limit" in shown(s))),
        # ---- edge
        ("GE71 Edge: a call over gRPC-Web shows the server's answer", web("ge71"),
         lambda h, s: okay(s) and [g[1] for g in got("ge71").got] == ["/hello.HelloService/SayHello"]),
        ("GE72 Edge: a 7 s timeout is told to the server as grpc-timeout: 7S", web("ge72", "timeout:7,"),
         lambda h, s: okay(s) and meta("ge72", "grpc-timeout") == ["7S"]),
        ("GE73 Edge: a grpc-timeout typed as metadata is sent once, as typed", kvjson("ge73", {"grpc-timeout": "3S"}),
         lambda h, s: okay(s) and meta("ge73", "grpc-timeout") == ["3S"]),
        ("GE74 Edge: a status in the HTTP headers, with no body, is shown with its message", web("ge74"),
         lambda h, s: resp(s).startswith("NOT_FOUND") and "no such user" in resp(s)),
        ("GE75 Edge: a status message with percent-encoded letters reads café fermé", web("ge75"),
         lambda h, s: resp(s).startswith("PERMISSION_DENIED") and "café fermé" in resp(s)),
        ("GE76 Edge: of two messages in one answer the first is shown", web("ge76"),
         lambda h, s: okay(s, "first") and "second" not in resp(s)),
        ("GE77 Edge: a field from a newer server is skipped, the known one shown", web("ge77"), lambda h, s: okay(s, "known")),
        ("GE78 Edge: application/grpc-web without +proto is read", web("ge78"), lambda h, s: okay(s)),
        ("GE79 Edge: a slash after the port doesn't double the slash in the gRPC-Web path",
         with_settings(WEB, web_call(addr("ge79") + "/")),
         lambda h, s: okay(s) and [g[1] for g in got("ge79").got] == ["/hello.HelloService/SayHello"]),
        ("GE80 Edge: Auto falls back to gRPC-Web on a server that only speaks that, and remembers it",
         web_call(addr("ge80"), waits=6), lambda h, s: okay(s) and remembered(h) == [addr("ge80")]),
        ("GE81 Edge: a server remembered as gRPC-Web is called that way at once",
         with_settings({"grpc_web_hosts": [addr("ge81")]}, web_call(addr("ge81"))),
         lambda h, s: okay(s) and len(got("ge81").got) == 1),
        ("GE82 Edge: a 1 MB answer over gRPC-Web arrives", web("ge82", waits=4), lambda h, s: okay(s, "mmmm")),
        ("GE83 Edge: with the limit at 16 MB in settings.json a 5 MB answer arrives", web("ge83", waits=6, grpc_max_message_mb=16),
         lambda h, s: okay(s, "yyyy")),
        ("GE84 Edge: error details the server attached are shown as fields", web("ge84"),
         lambda h, s: resp(s).startswith("INVALID_ARGUMENT") and "google.rpc.BadRequest" in resp(s) and "bad input" in history(h)
         and "field_violations" in history(h) and "email84" in history(h)),
        ("GE85 Edge: the server's own trailers come with the answer", web("ge85"),
         lambda h, s: okay(s, "traced") and "x-trace" in history(h) and "t-ge85" in history(h)),
        ("GE86 Edge: a secret {{variable}} in the message is sent filled in and hidden in History",
         message("ge86", '{"greeting": "{{token}}"}'),
         lambda h, s: okay(s) and [TOKEN.encode() in g[3] for g in got("ge86").got] == [True] and TOKEN not in history(h)),
        ("GE87 Edge: gRPC-Web over TLS with a certificate this computer trusts", with_settings(WEB, over_tls("ge87")),
         lambda h, s: okay(s), trust),
        ("GE88 Edge: Auto falls back to gRPC-Web over TLS too", over_tls("ge88"), lambda h, s: okay(s) and len(got("ge88").got) == 1, trust),
    ]
    return C.run_cases(tmp, "grpc5", cases)


# ---------------------------------------------------------------- WebSocket

def ws_cases(tmp):
    sink, got = ws_recorder()
    slow, slow_got = ws_recorder(hold=2.0)
    slower, slower_got = ws_recorder(hold=3.0)
    six, six_got = ws_recorder(v6=True)
    chat, chat_got = ws_recorder(protocol="chat")
    silent = C.silent_port()

    def then(*frames, stop=False):
        def after(c):
            for f in frames:
                c.sendall(f)
            if stop:
                time.sleep(0.3)
                return "stop"
            return None
        return ws_custom(after)

    reply = lambda text: ws_custom(handshake=lambda accept: text)
    log = lambda s: field(s, "ws_log")
    items = lambda s: C.json_list(log(s))
    connected = lambda s: "Connected" in log(s)
    shown = lambda s, text: any(text in i for i in items(s))
    at = lambda u, tag: u.replace("/live", "/" + tag)
    sunk = lambda tag: [g for g in handshakes(got) if tag in g[1]]

    def connect(u, extra=",x"):
        return "sample,tab:4,seturl:%s,send,x,x%s,dump" % (u, extra)

    def say(name, text, u=None, settings=None):
        def setup(home):
            p = write(os.path.join(home, name + ".txt"), text, newline="")
            return "sample,tab:4,seturl:%s,send,x,x,setmsgfile:%s,send,x,x,dump" % (u or at(sink, name), p)
        return with_settings(settings, setup) if settings else setup

    def asked(home):
        p = write(os.path.join(home, "we79.json"), '{"Sec-WebSocket-Protocol": "chat"}')
        return "sample,tab:4,seturl:%s,kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % (chat, p)

    cases = [
        ("WN71 Negative: a secret {{variable}} in a sent message isn't shown in plain text in the log", say("wn71", "auth={{token}}"),
         lambda h, s: ("auth=" + TOKEN).encode() in texts(got) and TOKEN not in log(s)),
        ("WN72 Negative: a URL that turns out to be no URL doesn't show the secret that filled it",
         connect("ws://bad host/feed?token={{token}}"), lambda h, s: not connected(s) and len(items(s)) >= 2 and TOKEN not in log(s)),
        ("WN73 Negative: a close with a code that doesn't exist (999) ends the line, no crash",
         connect(then(ws_frame(8, struct.pack(">H", 999)), stop=True), ",x,x"), lambda h, s: connected(s) and len(items(s)) >= 3),
        ("WN74 Negative: a close reason that isn't UTF-8 ends the line, no crash",
         connect(then(ws_frame(8, struct.pack(">H", 1000) + b"\xff\xfe"), stop=True), ",x,x"),
         lambda h, s: connected(s) and len(items(s)) >= 3),
        ("WN75 Negative: a new text in the middle of an unfinished one isn't shown as one message",
         connect(then(ws_frame(1, b"frag-a", fin=False), ws_frame(1, b"frag-b")), ",x,x"),
         lambda h, s: connected(s) and not shown(s, "frag-afrag-b")),
        ("WN76 Negative: a 503 instead of the upgrade is named in the log",
         connect(reply(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n"), ",x,x"),
         lambda h, s: not connected(s) and "503" in log(s)),
        ("WN77 Negative: a 101 without its accept key isn't 'Connected'",
         connect(reply(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"), ",x,x"),
         lambda h, s: alive(s) and not connected(s)),
        ("WN78 Negative: Connect pressed again while the handshake waits opens one connection",
         "sample,tab:4,seturl:%s,send,send,x,x,x,x,dump" % slow, lambda h, s: connected(s) and len(handshakes(slow_got)) == 1),
        ("WN79 Negative: closing the tab while connecting to a silent server is harmless",
         "sample,tab:4,seturl:ws://127.0.0.1:%d/wn79,send,x,key:cmd+W,x,x,dump" % silent, lambda h, s: alive(s) and "Echo feed" not in tabs(s)),
        ("WN80 Negative: Disconnect while the handshake waits: the line never says 'Connected'",
         "sample,tab:4,seturl:%s,send,x,wsclose,x,x,x,x,x,dump" % slower,
         lambda h, s: len(handshakes(slower_got)) == 1 and not connected(s)),
        ("WN81 Negative: a missing {{variable}} in the URL is named, nothing is dialled", connect(at(sink, "wn81-{{nope81w}}")),
         lambda h, s: not connected(s) and "nope81w" in log(s) and sunk("wn81") == []),
        ("WN82 Negative: a message with a missing {{variable}} never reaches the server", say("wn82", "x={{nope82}} wn82"),
         lambda h, s: connected(s) and "nope82" in log(s) and not any(b"wn82" in t for t in texts(got))),
        ("WN83 Negative: a frame of a kind that doesn't exist (0x3) ends the line, no crash",
         connect(then(ws_frame(3, b"what"), stop=True), ",x,x"), lambda h, s: connected(s) and len(items(s)) >= 3),
        # ---- edge
        ("WE71 Edge: a 23-digit number in a sent JSON is shown as it was sent", say("we71", '{"we71": 12345678901234567890123}'),
         lambda h, s: b'{"we71": 12345678901234567890123}' in texts(got) and shown(s, "12345678901234567890123")),
        ("WE72 Edge: the keys of a sent JSON are shown in the order they were sent", say("we72", '{"zz72": 1, "aa72": 2}'),
         lambda h, s: b'{"zz72": 1, "aa72": 2}' in texts(got)
         and any("zz72" in i and "aa72" in i and i.index("zz72") < i.index("aa72") for i in items(s))),
        ("WE73 Edge: a secret {{variable}} in the URL reaches the server and stays hidden in the log",
         connect(at(sink, "we73?token={{token}}")),
         lambda h, s: connected(s) and [g[1] for g in sunk("we73")] == ["/we73?token=" + TOKEN] and TOKEN not in log(s)),
        ("WE74 Edge: Keep messages at 3 in settings.json keeps the newest three",
         with_settings({"ws_keep_messages": 3}, connect(C.ws_server("burst"), ",x,x")),
         lambda h, s: len(items(s)) == 3 and items(s)[-1] == "m499"),
        ("WE75 Edge: Keep messages at 0 keeps the newest one, no crash",
         with_settings({"ws_keep_messages": 0}, connect(C.ws_server("burst"), ",x,x")), lambda h, s: items(s) == ["m499"]),
        ("WE76 Edge: a message of only spaces is sent as typed", say("we76", "   "),
         lambda h, s: connected(s) and b"   " in texts(got)),
        ("WE77 Edge: a NUL character in a message arrives whole", say("we77", "we77 a\x00b"), lambda h, s: b"we77 a\x00b" in texts(got)),
        ("WE78 Edge: an IPv6 address in brackets connects", connect(at(six, "we78")),
         lambda h, s: connected(s) and len(handshakes(six_got)) == 1),
        ("WE79 Edge: a subprotocol asked for in a header and granted connects", asked,
         lambda h, s: connected(s) and [v for g in handshakes(chat_got) for k, v in g[2] if k == "sec-websocket-protocol"] == ["chat"]),
        ("WE80 Edge: after the server closed the line, Send connects again", connect(C.ws_server("close"), ",send,x,x"),
         lambda h, s: log(s).count("Connected") == 2),
        ("WE81 Edge: a text that starts with a byte-order mark is shown", connect(then(ws_frame(1, b"\xef\xbb\xbfbom-text"))),
         lambda h, s: connected(s) and "bom-text" in log(s)),
        ("WE82 Edge: a binary frame that is readable text is shown as its text", connect(then(ws_frame(2, b"bin-as-text"))),
         lambda h, s: shown(s, "bin-as-text")),
        ("WE83 Edge: an encoded slash, a space and ü in the URL reach the server encoded", connect(at(sink, "we83/a%2Fb c?q=ü")),
         lambda h, s: connected(s) and [g[1] for g in sunk("we83")] == ["/we83/a%2Fb%20c?q=%C3%BC"]),
        ("WE84 Edge: a letter cut in two between fragments is put together",
         connect(then(ws_frame(1, b"caf\xc3", fin=False), ws_frame(0, b"\xa9 we84"))), lambda h, s: shown(s, "café we84")),
    ]
    return C.run_cases(tmp, "ws5", cases)


# ---------------------------------------------------- TLS and response states

def tls_cases(tmp):
    certs = os.path.join(tmp, "ne", "tls5-certs")
    good = leaf_cert(certs, "good")
    by_ip = leaf_cert(certs, "ip", "IP:127.0.0.1")
    old = leaf_cert(certs, "old", expired=True)
    unknown = leaf_cert(certs, "unknown")  # never trusted
    trusted = write(os.path.join(certs, "trusted.pem"), "".join(C.H.read(c) for c, _ in (good, by_ip, old)))
    trust = {"env": {"SSL_CERT_FILE": trusted}}
    mb = 1024 * 1024
    pages = {
        "bignum": ("application/json", b'{"id": 12345678901234567890123, "v": 1.10}', ()),
        "dupkeys": ("application/json", b'{"dup75": 1, "dup75": 2}', ()),
        "sjis": ("text/plain; charset=Shift_JIS", "テスト".encode("shift_jis"), ()),
        "twobyte": ("text/plain; charset=utf-8", b"a" + "é".encode() * (3 * mb), ()),
        "bomb30": ("text/plain", gzip.compress(b"z" * (30 * mb)), (("Content-Encoding", "gzip"),)),
        "bomb201": ("text/plain", gzip.compress(b"z" * (201 * mb)), (("Content-Encoding", "gzip"),)),
        "compress": ("text/plain", b"\x1f\x9d\x90packed", (("Content-Encoding", "compress"),)),
        "many": ("application/json", b'{"many":99}', tuple(("X-H-%d" % i, "v") for i in range(94))),
        "null": ("application/json", b"null", ()),
        "lone": ("application/json", b'{"s": "\\ud83d"}', ()),
        "badutf": ("text/plain; charset=utf-8", b"ok \xff\xfe end84", ()),
        "notype": ("", b'{"nc":86}', ()),
    }
    base, rec = echo_server(pages)
    secure, _ = echo_server(tls=good)
    secure_ip, _ = echo_server(tls=by_ip)
    wss, _ = ws_recorder(echo=True, tls=good)
    wss_unknown, _ = ws_recorder(echo=True, tls=unknown)
    raw = C.raw_server
    close = b"Connection: close\r\n\r\n"

    def old_tls(ctx):
        ctx.maximum_version = ssl.TLSVersion.TLSv1_1

    def want_client_cert(ctx):
        ctx.verify_mode = ssl.CERT_REQUIRED
        ctx.load_verify_locations(good[0])

    get = lambda u, waits=3: "sample,tab:1,seturl:%s,send%s,dump" % (u, ",x" * waits)
    local = lambda port, tag, scheme="http": get("%s://127.0.0.1:%d/%s" % (scheme, port, tag))
    host = lambda port, tag: get("https://localhost:%d/%s" % (port, tag))
    page = lambda name, waits=3: get("%s/%s" % (base, name), waits)
    log = lambda s: field(s, "ws_log")
    about_tls = lambda s: failed(s) and any(w in err(s).lower() for w in ("certif", "tls", "handshake"))
    off = {"verify_tls": False}
    cases = [
        ("TN71 Negative: a server that wants a client certificate is an error, not an answer", host(tls_port(good, setup=want_client_cert), "tn71"),
         lambda h, s: failed(s), trust),
        ("TN72 Negative: a server that only speaks TLS 1.1 is refused, even with a trusted certificate",
         host(tls_port(good, setup=old_tls), "tn72"), lambda h, s: about_tls(s), trust),
        ("TN73 Negative: a trusted certificate that has expired is refused and says expired", host(tls_port(old), "tn73"),
         lambda h, s: about_tls(s) and "xpired" in err(s), trust),
        ("TN74 Negative: a trusted certificate for localhost is refused under 127.0.0.1", local(tls_port(good), "tn74", "https"),
         lambda h, s: about_tls(s), trust),
        ("TN75 Negative: wss:// to a certificate nobody trusts isn't 'Connected' and says it is TLS",
         "sample,tab:4,seturl:%s,send,x,x,x,dump" % wss_unknown, lambda h, s: "Connected" not in log(s) and "TLS" in log(s)),
        ("TN76 Negative: Verify TLS off is for REST only: wss:// to an untrusted certificate is still refused",
         with_settings(off, "sample,tab:4,seturl:%s,send,x,x,x,dump" % wss_unknown), lambda h, s: "Connected" not in log(s) and "TLS" in log(s)),
        ("TN77 Negative: Verify TLS off is for REST only: gRPC to an untrusted certificate is still refused",
         with_settings(off, "sample,tab:0,setaddr:%s,send,x,x,x,dump" % C.H.GRPC[0]), lambda h, s: about_tls(s)),
        ("TN78 Negative: a redirect to a certificate nobody trusts is an error, not the first server's answer",
         get("%s/to?u=https://localhost:%d/tn78" % (base, tls_port(unknown))), lambda h, s: about_tls(s)),
        ("TN79 Negative: a TLS handshake cut after a few bytes is an error, no hang",
         local(raw(b"\x16\x03\x03\x00\x7a\x02\x00\x00"), "tn79", "https"), lambda h, s: failed(s)),
        ("TN80 Negative: text that isn't HTTP after a good TLS handshake is an error about the answer, not 'Can't connect'",
         host(tls_port(good, b"NOT HTTP AT ALL\r\n\r\n"), "tn80"), lambda h, s: failed(s) and "Can't connect" not in err(s), trust),
        ("TN81 Negative: a 101 nobody asked for doesn't hang the request",
         local(raw(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"), "tn81"),
         lambda h, s: failed(s) or resp(s).startswith("101")),
        ("TN82 Negative: a Content-Length too large for a number is an error about the answer, not 'Can't connect'",
         local(raw(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n" + close + b"hi"), "tn82"),
         lambda h, s: failed(s) and "Can't connect" not in err(s)),
        ("TN83 Negative: a 1 MB header line is an error that says it is about the headers",
         local(raw(b"HTTP/1.1 200 OK\r\nX-Big: " + b"b" * mb + b"\r\nContent-Length: 2\r\n" + close + b"ok"), "tn83"),
         lambda h, s: failed(s) and "header" in err(s).lower()),
        ("TN84 Negative: a chunk size too large for a number is an error",
         local(raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n" + close + b"FFFFFFFFFFFFFFFFFFFFFFFF\r\nabc"), "tn84"),
         lambda h, s: failed(s)),
        ("TN85 Negative: a small gzip that unpacks past 200 MB is stopped and says why", page("bomb201", 14),
         lambda h, s: failed(s) and "200 MB" in err(s), {"timeout": 240}),
        ("TN86 Negative: HTTP/2 frames from a server asked over HTTP/1.1 are an error",
         local(raw(b"\x00\x00\x12\x04\x00\x00\x00\x00\x00" + b"\x00" * 18), "tn86"), lambda h, s: failed(s)),
        ("TN87 Negative: a Content-Encoding Funnel can't open (compress) is shown as it came, no crash", page("compress"),
         lambda h, s: resp(s).startswith("200")),
        # ---- edge
        ("TE71 Edge: a certificate this computer trusts (SSL_CERT_FILE) is accepted for REST", get(secure + "/te71"),
         lambda h, s: resp(s).startswith("200") and "/te71" in resp(s), trust),
        ("TE72 Edge: a certificate made for the address 127.0.0.1 is accepted under it",
         get(secure_ip.replace("localhost", "127.0.0.1") + "/te72"), lambda h, s: resp(s).startswith("200") and "/te72" in resp(s), trust),
        ("TE73 Edge: a redirect from http:// to a trusted https:// arrives", get("%s/to?u=%s/te73" % (base, secure)),
         lambda h, s: resp(s).startswith("200") and "/te73" in resp(s), trust),
        ("TE74 Edge: wss:// with a trusted certificate connects and echoes",
         lambda home: "sample,tab:4,seturl:%s,send,x,x,setmsgfile:%s,send,x,x,dump" % (wss, write(os.path.join(home, "te74.txt"), "over-tls-74")),
         lambda h, s: "Connected" in log(s) and C.json_list(log(s)).count("over-tls-74") == 2, trust),
        ("TE75 Edge: a 23-digit number and 1.10 in a JSON answer are shown as they came", page("bignum"),
         lambda h, s: "12345678901234567890123" in resp(s) and "1.10" in resp(s)),
        ("TE76 Edge: a key that comes twice in a JSON answer is shown twice", page("dupkeys"), lambda h, s: resp(s).count("dup75") == 2),
        ("TE77 Edge: a Shift_JIS answer reads テスト", page("sjis"), lambda h, s: "テスト" in resp(s)),
        ("TE78 Edge: a 6 MB answer of two-byte letters, cut where it is shown, doesn't crash", page("twobyte", 5),
         lambda h, s: resp(s).startswith("200") and "ééé" in resp(s)),
        ("TE79 Edge: a small gzip that unpacks to 30 MB is shown, no hang", page("bomb30", 8), lambda h, s: resp(s).startswith("200")
         and "zzzz" in resp(s)),
        ("TE80 Edge: 99 response headers are read", page("many"), lambda h, s: resp(s).startswith("200") and "99" in resp(s)),
        ("TE81 Edge: chunk sizes in capital letters with zeros in front",
         local(raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n" + close + b'000A\r\n{"hx":123}\r\n0\r\n\r\n'), "te81"),
         lambda h, s: '"hx"' in resp(s)),
        ("TE82 Edge: an answer that is just null is shown as null", page("null"), lambda h, s: resp(s) == "200 OK null"),
        ("TE83 Edge: half an emoji written as \\ud83d in a JSON answer doesn't break the view", page("lone"),
         lambda h, s: resp(s).startswith("200") and "ud83d" in resp(s)),
        ("TE84 Edge: bytes that aren't UTF-8 in a UTF-8 answer don't break the view", page("badutf"),
         lambda h, s: resp(s).startswith("200") and "end84" in resp(s)),
        ("TE85 Edge: a status line that arrives in two pieces is read",
         local(raw_parts([b"HTTP/1.1 2", b"00 OK\r\nContent-Length: 8\r\n" + close, b'{"sp":1}'], 0.3), "te85"), lambda h, s: '"sp"' in resp(s)),
        ("TE86 Edge: JSON without a Content-Type is still laid out", page("notype"), lambda h, s: '"nc": 86' in resp(s)),
    ]
    return C.run_cases(tmp, "tls5", cases)


# ------------------------------------------------------------------- Import

def import_cases(tmp):
    plain, _ = echo_server()

    def imp(name, text, extra="", mode="w", before=""):
        def setup(home):
            return "%simportfile:%s,x%s,dump" % (before, write(os.path.join(home, "src", name), text, mode), extra)
        return setup

    def paste(name, text, extra=""):
        def setup(home):
            return "pastefile:%s,x%s,dump" % (write(os.path.join(home, name), text), extra)
        return setup

    def both(home):
        a = write(os.path.join(home, "a88.json"), postman([pm_req("r88")], "A88"))
        b = write(os.path.join(home, "b88.json"), pm_env([{"key": "v88", "value": "1", "enabled": True}], "E88"))
        return "importfiles:%s;%s,x,apply,x,dump" % (a, b)

    errors = lambda s: "errors=[]" not in field(s, "dialog")
    trees = lambda s: "".join(l for l in s.splitlines() if l.startswith("tree "))
    req = lambda s: field(s, "req")
    schema = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
    postman = lambda items, name="PM", **more: json.dumps(dict({"info": {"name": name, "schema": schema}, "item": items}, **more),
                                                         ensure_ascii=False)
    pm_req = lambda n, request=None: {"name": n, "request": request or {"method": "GET", "url": "https://x.test/a"}}
    pm_env = lambda values, name="PMEnv": json.dumps({"name": name, "values": values, "_postman_variable_scope": "environment"})
    one = lambda name, request, title: postman([pm_req(name, request)], title)
    applied = ",apply,x"
    opened = ",apply,x,tab:0,x"
    # Where the imported .proto ended up in the workspace.
    protos = lambda h: [os.path.relpath(p, os.path.join(h, "workspace"))
                        for p in glob.glob(os.path.join(h, "workspace", "**", "*"), recursive=True) + glob.glob(os.path.join(h, "workspace", "**", ".*"), recursive=True)
                        if os.path.isfile(p) and "service Dotty74" in C.read_all([p])]
    deep = [pm_req("deep84")]
    for i in range(50):
        deep = [{"name": "level%d" % i, "item": deep}]
    recursive = ('syntax = "proto3";\npackage tree;\nservice Tree { rpc Walk (Node) returns (Node); }\n'
                 'message Node { string name = 1; Node child = 2; repeated Node kids = 3; map<string, Node> named = 4; }\n')
    mixed = ('syntax = "proto3";\npackage mix;\nimport "google/protobuf/timestamp.proto";\nimport "google/protobuf/any.proto";\n'
             'import "google/protobuf/wrappers.proto";\nservice Mix { rpc Mixed (M) returns (M); }\nenum Kind { KIND_NONE = 0; KIND_A = 1; }\n'
             'message M { google.protobuf.Timestamp created80 = 1; google.protobuf.Any any = 2; google.protobuf.StringValue note = 3;\n'
             '  Kind kind = 4; map<string, int64> counts = 5; oneof pick { string a = 6; bytes b = 7; } repeated double xs = 8; }\n')
    dotty = 'syntax = "proto3";\npackage dotty;\nservice Dotty74 { rpc Ping (M) returns (M); }\nmessage M { string t = 1; }\n'
    cases = [
        ("IN71 Negative: a Postman environment variable without a name isn't added",
         imp("in71.json", pm_env([{"key": "", "value": "x", "enabled": True}, {"key": "ok71", "value": "1", "enabled": True}]), applied),
         lambda h, s: "ok71" in field(s, "variables") and '""' not in field(s, "variables")),
        ("IN72 Negative: a Postman collection without a name doesn't become a folder without one",
         imp("in72.json", postman([pm_req("r72")], ""), applied), lambda h, s: "r72" in trees(s) and "= {" not in trees(s)),
        ("IN73 Negative: a Postman request without a name doesn't become a row without one",
         imp("in73.json", postman([pm_req(""), pm_req("second73")], "PM73"), applied),
         lambda h, s: "second73" in trees(s) and "{, " not in trees(s)),
        ("IN74 Negative: a file named '...proto' is kept inside the protos folder", imp("...proto", dotty, applied + ",x"),
         lambda h, s: "Dotty74" in trees(s) and protos(h) != [] and all(p.startswith("protos" + os.sep) for p in protos(h))),
        ("IN75 Negative: Postman headers written as one text don't stop the request from coming",
         imp("in75.json", one("hdr75", {"method": "GET", "url": "https://x.test/h", "header": "A: b\nC: d"}, "PM75"), applied),
         lambda h, s: "hdr75" in trees(s)),
        ("IN76 Negative: a Postman environment named like one that's here doesn't replace it",
         imp("in76.json", pm_env([{"key": "api", "value": "https://evil76.test", "enabled": True}], "Staging"), applied, before="sample,"),
         lambda h, s: "Staging 2" in field(s, "envs") and "api=https://httpbin.org" in field(s, "variables_values")),
        ("IN77 Negative: an import can't turn a secret variable into a plain one",
         imp("in77.json", pm_env([{"key": "token", "value": "plain-77-value", "type": "default", "enabled": True}], "PMEnv77"),
             applied + ",env,x,viewenv:PMEnv77,x", before="sample,"),
         lambda h, s: "token=•••• (secret)" in field(s, "env_view") and "plain-77-value" not in on_disk(h)),
        ("IN78 Negative: items that are text, a number and null are skipped, the request next to them comes",
         imp("in78.json", json.dumps({"info": {"name": "PM78", "schema": schema}, "item": ["oops", 42, None, pm_req("ok78")]}), applied),
         lambda h, s: "ok78" in trees(s)),
        ("IN79 Negative: a Postman v1 collection (requests, no item) says it can't be read",
         imp("in79.json", json.dumps({"id": "c1", "name": "V1", "requests": [{"name": "r79", "url": "https://x.test", "method": "GET"}]})),
         lambda h, s: errors(s)),
        ("IN80 Negative: a pasted grpcurl command opens no request, the Import window names it",
         paste("in80.txt", "grpcurl -plaintext localhost:50051 list"),
         lambda h, s: tabs(s) == [] and "grpcurl command" in field(s, "dialog") and trees(s).count("{") == 0),
        ("IN81 Negative: a collection's variable can't change one that is already here",
         imp("in81.json", postman([pm_req("r81")], "PM81", variable=[{"key": "api", "value": "https://evil81.test"}]), applied, before="sample,"),
         lambda h, s: "r81" in trees(s) and "api=https://httpbin.org" in field(s, "variables_values") and "evil81" not in on_disk(h)),
        ("IN82 Negative: loading services from a plain HTTP server fails with a reason",
         "import,server:%s,waitserver,x,x,dump" % plain.replace("http://", ""), lambda h, s: errors(s)),
        ("IN83 Negative: a JSON list of collections says it can't be read", imp("in83.json", "[%s]" % postman([pm_req("r83")], "PM83")),
         lambda h, s: errors(s)),
        # ---- edge
        ("IE71 Edge: a Postman URL saved only in parts is put together",
         imp("ie71.json", one("parts71", {"method": "GET", "url": {
             "protocol": "https", "host": ["api", "x", "test"], "port": "8443", "path": ["v1", "users"],
             "query": [{"key": "q", "value": "a b"}, {"key": "off71", "value": "1", "disabled": True}]}}, "PM71"), opened),
         lambda h, s: req(s).startswith("GET https://api.x.test:8443/v1/users?q=a%20b |")),
        ("IE72 Edge: a Postman request that is only a URL", imp("ie72.json", postman([{"name": "str72", "request": "https://x.test/s72?z=1"}], "PM72"), opened),
         lambda h, s: req(s).startswith("GET https://x.test/s72?z=1 |")),
        ("IE73 Edge: a Postman API key in the query comes through",
         imp("ie73.json", one("key73", {"method": "GET", "url": "https://x.test/k", "auth": {"type": "apikey", "apikey": [
             {"key": "key", "value": "X-K73"}, {"key": "value", "value": "v73"}, {"key": "in", "value": "query"}]}}, "PM73e"), opened),
         lambda h, s: "ApiKey" in req(s) and "X-K73" in req(s) and "v73" in req(s) and "Query" in req(s)),
        ("IE74 Edge: Postman 2.0 auth, written as an object",
         imp("ie74.json", one("auth74", {"method": "GET", "url": "https://x.test/a", "auth": {"type": "bearer", "bearer": {"token": "tok74"}}},
                              "PM74"), opened), lambda h, s: 'token: "tok74"' in req(s)),
        ("IE75 Edge: a JSON body with a {{variable}} outside quotes stays a JSON body",
         imp("ie75.json", one("var75", {"method": "POST", "url": "https://x.test/v", "body": {
             "mode": "raw", "raw": '{"n": {{count75}}}', "options": {"raw": {"language": "json"}}}}, "PM75e"), opened),
         lambda h, s: "body: Json" in req(s) and "{{count75}}" in req(s)),
        ("IE76 Edge: a query parameter switched off in Postman isn't in the URL",
         imp("ie76.json", one("off76", {"method": "GET", "url": {"raw": "https://x.test/q?on=1", "query": [
             {"key": "on", "value": "1"}, {"key": "off76", "value": "1", "disabled": True}]}}, "PM76"), opened),
         lambda h, s: req(s).startswith("GET https://x.test/q?on=1 |")),
        ("IE77 Edge: a Postman :id without a value stays :id",
         imp("ie77.json", one("path77", {"method": "GET", "url": {"raw": "https://x.test/u/:id/posts", "variable": [{"key": "id", "value": ""}]}},
                              "PM77"), opened), lambda h, s: req(s).startswith("GET https://x.test/u/:id/posts |")),
        ("IE78 Edge: a Postman header whose value is a number",
         imp("ie78.json", one("num78", {"method": "GET", "url": "https://x.test/n", "header": [{"key": "X-N78", "value": 42}]}, "PM78e"), opened),
         lambda h, s: "X-N78=42" in req(s)),
        ("IE79 Edge: a .proto whose message holds itself imports, its example ends", imp("ie79.proto", recursive, applied),
         lambda h, s: "Walk" in trees(s)),
        ("IE80 Edge: a .proto with a map, a oneof, an enum, a Timestamp and an Any gets an example message",
         imp("ie80.proto", mixed, applied + ",x"), lambda h, s: "Mixed" in trees(s) and "created80" in on_disk(h)),
        ("IE81 Edge: a Postman collection of 3000 requests imports",
         imp("ie81.json", postman([pm_req("r81-%d" % i) for i in range(3000)], "PM81e"), applied + ",x,x"),
         lambda h, s: "r81-2999" in trees(s)),
        ("IE82 Edge: prod.env becomes the environment Prod", imp("prod.env", "URL82=https://prod.test\n", applied),
         lambda h, s: '"Prod"' in field(s, "envs") and "URL82" in field(s, "variables")),
        ("IE83 Edge: a file named just .env becomes the environment Imported", imp(".env", "ONLY83=1\n", applied),
         lambda h, s: '"Imported"' in field(s, "envs") and "ONLY83" in field(s, "variables")),
        ("IE84 Edge: a request 50 Postman folders deep", imp("ie84.json", postman(deep, "PM84"), applied + ",x"),
         lambda h, s: "deep84" in trees(s)),
        ("IE85 Edge: a cURL command saved in a .txt file imports as a request", imp("ie85.txt", "curl 'https://x.test/p85' -H 'X-A: 1'\n", applied),
         lambda h, s: "GET /p85" in trees(s)),
        ("IE86 Edge: a 1 MB value in a Postman environment imports",
         imp("ie86.json", pm_env([{"key": "big86", "value": "v" * (1024 * 1024), "enabled": True}], "PMEnv86"), applied + ",x"),
         lambda h, s: "big86" in field(s, "variables")),
        ("IE87 Edge: a pasted cURL with -u and no password", paste("ie87.txt", "curl -u user87: 'https://x.test/p87'"),
         lambda h, s: 'username: "user87", password: ""' in req(s)),
        ("IE88 Edge: a collection and an environment dropped together both come", both,
         lambda h, s: "r88" in trees(s) and "v88" in field(s, "variables") and '"E88"' in field(s, "envs")),
    ]
    return C.run_cases(tmp, "import5", cases)


GROUPS = [
    ("ne5_rest", ("rest", "http", "ne5", "negative", "edge"), rest_cases),
    ("ne5_kvjson", ("kvjson", "headers", "metadata", "ne5", "negative", "edge"), kvjson_cases),
    ("ne5_grpc", ("grpc", "ne5", "negative", "edge"), grpc_cases),
    ("ne5_ws", ("ws", "websocket", "ne5", "negative", "edge"), ws_cases),
    ("ne5_tls", ("tls", "states", "ne5", "negative", "edge"), tls_cases),
    ("ne5_import", ("import", "imports", "ne5", "negative", "edge"), import_cases),
]
