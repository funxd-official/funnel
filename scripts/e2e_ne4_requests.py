"""A fourth round of negative and edge cases, part 1 of 3: sending requests
(REST, headers as JSON, gRPC, WebSocket, TLS and response states, Import).
On top of e2e_ne_*.py, e2e_ne2.py and e2e_ne3.py: at least ten negative and
ten edge cases per feature, and the parts merged since ({{$randomInt}})."""

import glob
import gzip
import http.server
import json
import os
import socket
import struct
import threading
import time
import uuid
import zlib
from urllib.parse import urlsplit

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write

W = ",x,x,x"


def resp(s):
    return field(s, "response")


def err(s):
    return field(s, "error")


def failed(s):
    return err(s) != "" and not resp(s)


def alive(s):
    """The app answered the dump: it didn't crash or hang."""
    return field(s, "section") != ""


def files(home, sub="collections", pattern="*.yaml"):
    return sorted(glob.glob(os.path.join(home, "workspace", sub, "**", pattern), recursive=True))


def seed(home, name, text, mode="w"):
    return write(os.path.join(home, "workspace", "collections", name), text, mode)


def collection_yaml(name, nodes_yaml, cid=None):
    return "id: %s\nname: %s\nnodes:\n%s" % (cid or uuid.uuid4(), name, nodes_yaml)


def request_yaml(name, url="http://127.0.0.1:9/x", indent=0, extra=""):
    pad = " " * indent
    return ("%s- node: request\n%s  id: %s\n%s  name: %s\n%s  protocol: http\n%s  method: GET\n%s  url: '%s'\n%s"
            % (pad, pad, uuid.uuid4(), pad, name, pad, pad, pad, url, extra))


def kept(name, text):
    def check(h, s):
        data = open(os.path.join(h, "workspace", "collections", name), "rb").read()
        return data == (text if isinstance(text, bytes) else text.encode("utf-8"))
    return check


def settings_file(text, steps):
    def setup(home):
        write(os.path.join(home, "settings.json"), text if isinstance(text, str) else json.dumps(text))
        return steps
    return setup


def tabs(s):
    return C.json_list(field(s, "tabs"))


def toasts(s):
    return field(s, "toasts")


TABS4 = ["SayHello", "Get user", "Create session", "Logout"]


def more_server(other=""):
    """A second local HTTP server, for what e2e_ne_common.neg_server has no
    answer for: redirects of every kind, encodings, odd content types.
    `other` is another server's base URL, for a redirect that leaves this one.
    Returns (base URL, Recorder)."""
    rec = C.Recorder()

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
            n = int(self.headers.get("Content-Length") or 0)
            data = self.rfile.read(n) if n else b""
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], data))
            parts = urlsplit(self.path).path.strip("/").split("/")
            head, rest = parts[0], "/".join(parts[1:])
            if head == "r":  # /r/CODE/TAG answers CODE with Location: /land/TAG
                self.reply(int(parts[1]), extra=(("Location", "/land/" + "/".join(parts[2:])),))
            elif head == "a" and parts[-1].startswith("rel-"):  # a Location relative to this path
                self.reply(302, extra=(("Location", parts[-1].replace("rel-", "land-")),))
            elif head == "noloc":
                self.reply(302)
            elif head == "ftploc":
                self.reply(302, extra=(("Location", "ftp://127.0.0.1/x"),))
            elif head == "closedloc":
                self.reply(302, extra=(("Location", "http://%s/gone" % CLOSED),))
            elif head == "xr":  # to the other server
                self.reply(302, extra=(("Location", "%s/xland/%s" % (other, rest)),))
            elif head == "dup":
                self.reply(200, b'{"dup":true}', extra=(("X-Dup", "one"), ("X-Dup", "two")))
            elif head == "bomjson":
                self.reply(200, b'\xef\xbb\xbf{"bom":true}')
            elif head == "badgzip":
                self.reply(200, b"this is not gzip at all", extra=(("Content-Encoding", "gzip"),))
            elif head == "deflate":
                self.reply(200, zlib.compress(b'{"df":true}'), extra=(("Content-Encoding", "deflate"),))
            elif head == "gzchunk":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Transfer-Encoding", "chunked")
                self.end_headers()
                body = gzip.compress(b'{"zc":true}')
                for i in range(0, len(body), 7):
                    piece = body[i:i + 7]
                    self.wfile.write(b"%x\r\n%s\r\n" % (len(piece), piece))
                self.wfile.write(b"0\r\n\r\n")
            elif head == "sse":
                self.reply(200, b"data: 1\n\ndata: 2\n\n", "text/event-stream")
            elif head == "png":
                self.reply(200, C.H.tiny_png(2, 2), "image/png")
            elif head == "html":
                self.reply(200, b"<html><body><h1>hi</h1></body></html>", "text/html; charset=utf-8")
            elif head == "jsontext":
                self.reply(200, b'{"j": 1}', "text/plain")
            elif head == "utf16":
                self.reply(200, '{"u16":"ok"}'.encode("utf-16-le"), "application/json; charset=utf-16le")
            elif head == "emptyjson":
                self.reply(200, b"")
            elif head == "basic":
                ok = self.headers.get("Authorization") == "Basic dXNlcjpwYXNz"
                self.reply(200 if ok else 401, b'{"in":true}' if ok else b'{"in":false}')
            elif head == "status":
                self.reply(int(parts[1]), b'{"status":%d}' % int(parts[1]))
            elif head == "nul":
                self.reply(200, b"a\x00b", "text/plain")
            elif head == "vals":  # one of every kind of JSON value, for capture rules
                self.reply(200, json.dumps({"f": False, "zero": 0, "neg": -1.5, "big": 12345678901234567890, "s": " spaced ",
                                            "nl": "a\nb", "a b": "spacekey", "obj": {"k": [1, {"z": None}]}}).encode())
            else:
                self.reply(200, json.dumps({"ok": True, "method": self.command, "len": len(data)}).encode())

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = handle_any

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], rec


def stale_server():
    """Answers each connection once, says nothing about closing it, then
    closes it: the next send finds a dead connection in the pool.
    Returns (port, list of connections seen)."""
    seen = []
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)

    def serve(c):
        try:
            c.settimeout(5)
            got = b""
            while b"\r\n\r\n" not in got:
                more = c.recv(65536)
                if not more:
                    return
                got += more
            seen.append(got.split(b"\r\n", 1)[0])
            c.sendall(b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 8\r\n\r\n{"st":1}')
            time.sleep(0.3)
        except OSError:
            pass
        finally:
            c.close()

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return srv.getsockname()[1], seen


def ws_frame(op, data=b"", fin=True, rsv=0, mask=False):
    n = len(data)
    first = (0x80 if fin else 0) | (rsv << 4) | op
    m = 0x80 if mask else 0
    if n < 126:
        head = bytes([first, m | n])
    elif n < 65536:
        head = bytes([first, m | 126]) + struct.pack(">H", n)
    else:
        head = bytes([first, m | 127]) + struct.pack(">Q", n)
    if mask:
        key = b"\x01\x02\x03\x04"
        return head + key + bytes(x ^ key[i % 4] for i, x in enumerate(data))
    return head + data


def ws_custom(after=None, handshake=None):
    """A WebSocket server for one odd thing at a time. `handshake(accept)`
    returns the raw reply to the upgrade (default: a correct 101). `after(conn)`
    runs once it is sent; then the server echoes. Returns its ws:// URL."""
    import base64
    import hashlib
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)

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
            ok = (b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                  b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
            c.sendall(handshake(accept) if handshake else ok)
            if after and after(c) == "stop":
                return
            while True:
                b1, b2 = recv_exact(c, 2)
                op, n = b1 & 0x0F, b2 & 0x7F
                if n == 126:
                    n = struct.unpack(">H", recv_exact(c, 2))[0]
                elif n == 127:
                    n = struct.unpack(">Q", recv_exact(c, 8))[0]
                key = recv_exact(c, 4) if b2 & 0x80 else b"\0\0\0\0"
                data = bytes(x ^ key[i % 4] for i, x in enumerate(recv_exact(c, n)))
                if op == 9:
                    c.sendall(ws_frame(10, data))
                elif op in (1, 2):
                    c.sendall(ws_frame(op, data))
                elif op == 8:
                    c.sendall(ws_frame(8))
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


# --------------------------------------------------------------------- REST

def rest_cases(tmp):
    base, rec = more_server()
    stale, seen = stale_server()

    def url(path, extra="", tab=1, sends=1):
        return "sample,tab:%d,%sseturl:%s%s,%sdump" % (tab, extra, base, path, ("send%s," % W) * sends)

    def curl(name, text, send=True):
        def setup(home):
            return "pastefile:%s,x,%sdump" % (write(os.path.join(home, name), text), "send%s," % W if send else "")
        return setup

    def body(name, text, path):
        def setup(home):
            return "sample,tab:2,seturl:%s%s,setmsgfile:%s,x,send%s,dump" % (base, path, write(os.path.join(home, name), text), W)
        return setup

    def header(name, text, path):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:1,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,send%s,dump" % (base, path, p, W)
        return setup

    hit = lambda tag: rec.hits(tag)
    last = lambda tag: [g[1].rsplit("/", 1)[-1] for g in hit(tag)]
    number = lambda text: int(text) if text.lstrip("-").isdigit() else None
    within = lambda tag, lo, hi: len(last(tag)) == 1 and number(last(tag)[0]) is not None and lo <= number(last(tag)[0]) <= hi
    landed = lambda tag: [(g[0], len(g[3]) > 0) for g in hit("/land/" + tag)]
    cases = [
        ("RN51 Negative: {{$randomInt}} without a range isn't sent", url("/rn51/{{$randomInt}}"), lambda h, s: alive(s) and hit("/rn51") == []),
        ("RN52 Negative: {{$randomInt a 9}} isn't sent", url("/rn52/{{$randomInt a 9}}"), lambda h, s: alive(s) and hit("/rn52") == []),
        ("RN53 Negative: {{$randomInt 1 2 3}} isn't sent", url("/rn53/{{$randomInt 1 2 3}}"), lambda h, s: alive(s) and hit("/rn53") == []),
        ("RN54 Negative: {{$randomint 1 2}} in lower case isn't sent", url("/rn54/{{$randomint 1 2}}"),
         lambda h, s: alive(s) and hit("/rn54") == []),
        ("RN55 Negative: {{$randomInt 1.5 9}} isn't sent", url("/rn55/{{$randomInt 1.5 9}}"), lambda h, s: alive(s) and hit("/rn55") == []),
        ("RN56 Negative: htp:// isn't sent", "sample,tab:1,seturl:htp://127.0.0.1/rn56,send,x,x,dump", lambda h, s: failed(s)),
        ("RN57 Negative: 'http//' without its colon doesn't reach the server",
         "sample,tab:1,seturl:%s/rn57,send,x,x,x,x,dump" % base.replace("http://", "http//"), lambda h, s: alive(s) and hit("/rn57") == []),
        ("RN58 Negative: a pasted 'curl -X' with nothing after opens nothing", curl("rn58.txt", "curl -X", send=False),
         lambda h, s: alive(s) and tabs(s) == []),
        ("RN59 Negative: a cURL whose body is in a file opens nothing and sends nothing",
         curl("rn59.txt", "curl '%s/rn59' -d @body.json" % base), lambda h, s: tabs(s) == [] and hit("/rn59") == []),
        ("RN60 Negative: a cURL flag Funnel doesn't know opens nothing", curl("rn60.txt", "curl --digest -u a:b '%s/rn60'" % base),
         lambda h, s: tabs(s) == [] and hit("/rn60") == []),
        ("RN61 Negative: a method Funnel doesn't know isn't sent as a GET", curl("rn61.txt", "curl -X PURGE '%s/rn61'" % base),
         lambda h, s: alive(s) and hit("/rn61") == []),
        ("RN62 Negative: a redirect to a closed port is an error", url("/closedloc/rn62", sends=1) .replace(W, ",x,x,x,x,x,x"),
         lambda h, s: failed(s)),
        ("RN63 Negative: a missing {{variable}} in a JSON body isn't sent", body("rn63.json", '{"a": "{{nope63}}"}', "/rn63"),
         lambda h, s: alive(s) and hit("/rn63") == []),
        # ---- edge
        ("RE51 Edge: {{$randomInt 5 5}} is sent as 5", url("/re51/{{$randomInt 5 5}}"), lambda h, s: last("/re51/") == ["5"]),
        ("RE52 Edge: two sends make two numbers", url("/re52/{{$randomInt 1 1000000000}}", sends=2),
         lambda h, s: len(last("/re52/")) == 2 and len(set(last("/re52/"))) == 2),
        ("RE53 Edge: a range below zero", url("/re53/{{$randomInt -9 -1}}"), lambda h, s: within("/re53/", -9, -1)),
        ("RE54 Edge: the ends the other way round, with spaces", url("/re54/{{ $randomInt 9 3 }}"), lambda h, s: within("/re54/", 3, 9)),
        ("RE55 Edge: {{$randomInt}} in a header", header("re55.json", '{"X-Batch": "{{$randomInt 10 99}}"}', "/re55"),
         lambda h, s: [len(v) == 2 and v.isdigit() for v in rec.header("/re55", "x-batch")] == [True]),
        ("RE56 Edge: {{$randomInt}} as a number in a JSON body", body("re56.json", '{"batch": {{$randomInt 100 999}}}', "/re56"),
         lambda h, s: [100 <= json.loads(g[3])["batch"] <= 999 for g in hit("/re56")] == [True]),
        ("RE57 Edge: the widest range a number can have", url("/re57/{{$randomInt -9223372036854775808 9223372036854775807}}"),
         lambda h, s: len(last("/re57/")) == 1 and number(last("/re57/")[0]) is not None),
        ("RE58 Edge: two {{$randomInt}} in one URL are both filled", url("/re58/{{$randomInt 1 9}}/{{$randomInt 1 9}}"),
         lambda h, s: [len(g[1].split("/")) == 4 and "{" not in g[1] for g in hit("/re58/")] == [True]),
        ("RE59 Edge: a 307 keeps the POST and its body", url("/r/307/re59", tab=2), lambda h, s: landed("re59") == [("POST", True)]),
        ("RE60 Edge: a 303 after a POST lands as a GET", url("/r/303/re60", tab=2), lambda h, s: landed("re60") == [("GET", False)]),
        ("RE61 Edge: a 308 keeps the DELETE", url("/r/308/re61", tab=3), lambda h, s: [m for m, _ in landed("re61")] == ["DELETE"]),
        ("RE62 Edge: a Location without a slash is read from where the request was", url("/a/b/rel-re62"),
         lambda h, s: len(hit("/a/b/land-re62")) == 1),
        ("RE63 Edge: a second send after the server dropped the connection still answers",
         "sample,tab:1,seturl:http://127.0.0.1:%d/re63,send%s,send%s,dump" % (stale, W, W),
         lambda h, s: resp(s).startswith("200") and len(seen) == 2),
        ("RE64 Edge: Chrome's $'…' quoting of a body",
         curl("re64.txt", "curl '%s/re64' -H 'content-type: application/json' --data-raw $'{\"q\":\"it\\'s\"}'" % base),
         lambda h, s: [json.loads(g[3]) for g in hit("/re64")] == [{"q": "it's"}]),
        ("RE65 Edge: cURL -u sends Basic auth", curl("re65.txt", "curl -u user:pass '%s/basic/re65'" % base),
         lambda h, s: rec.header("/basic/re65", "authorization") == ["Basic dXNlcjpwYXNz"] and resp(s).startswith("200")),
        ("RE66 Edge: cURL --json is a POST of JSON", curl("re66.txt", "curl --json '{\"a\":1}' '%s/re66'" % base),
         lambda h, s: [g[0] for g in hit("/re66")] == ["POST"] and "json" in "".join(rec.header("/re66", "content-type")).lower()),
        ("RE67 Edge: short cURL flags written together (-sSLk -XPUT)", curl("re67.txt", "curl -sSLk -XPUT '%s/re67' -d 'x=1'" % base),
         lambda h, s: [(g[0], g[3]) for g in hit("/re67")] == [("PUT", b"x=1")]),
        ("RE68 Edge: Chrome's cURL for cmd, with ^\" quotes", curl("re68.txt", "curl ^\"%s/re68^\" ^\n  -H ^\"x-a: 1^\"" % base),
         lambda h, s: rec.header("/re68", "x-a") == ["1"]),
        ("RE69 Edge: a % alone in a query is sent", url("/re69?x=100%"), lambda h, s: len(hit("/re69")) == 1),
        ("RE70 Edge: a 401 from cURL -u with the wrong password is a response",
         curl("re70.txt", "curl -u user:wrong '%s/basic/re70'" % base), lambda h, s: resp(s).startswith("401")),
    ]
    return C.run_cases(tmp, "rest4", cases)


# --------------------------------------------------------- headers as JSON

def kvjson_cases(tmp):
    base, rec = more_server()

    def kv(name, text, path, send=True, tab=1, more=""):
        def setup(home):
            p = write(os.path.join(home, name), text if isinstance(text, str) else json.dumps(text, ensure_ascii=False))
            steps = "sample,tab:%d,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,%s" % (tab, base, path, p, more)
            return steps + ("send%s," % W if send else "") + "dump"
        return setup

    def two(name, first, second, path):
        def setup(home):
            a = write(os.path.join(home, name + "-a.json"), json.dumps(first))
            b = write(os.path.join(home, name + "-b.json"), json.dumps(second))
            return "sample,tab:1,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,kvjsonfile:%s,x,send%s,dump" % (base, path, a, b, W)
        return setup

    bad = lambda s: field(s, "kv_json").startswith("Some(Some(")
    sent = lambda tag, name: rec.header(tag, name)
    names = lambda tag: [k for g in rec.hits(tag) for k, _ in g[2]]
    rows = lambda s: field(s, "kv_rows")
    ws = base.replace("http://", "ws://")
    cases = [
        ("KN51 Negative: NaN isn't JSON, the rows stay", kv("kn51.json", '{"X-N": NaN}', "/kn51", send=False),
         lambda h, s: bad(s) and "X-Client" in rows(s)),
        ("KN52 Negative: text after the object is refused", kv("kn52.json", '{"X-A": "1"} extra', "/kn52", send=False), lambda h, s: bad(s)),
        ("KN53 Negative: two objects in a row are refused", kv("kn53.json", '{"X-A": "1"}{"X-B": "2"}', "/kn53", send=False),
         lambda h, s: bad(s)),
        ("KN54 Negative: a name of only spaces isn't sent as a header", kv("kn54.json", {"   ": "v"}, "/kn54"),
         lambda h, s: alive(s) and all(n.strip() for n in names("/kn54"))),
        ("KN55 Negative: a NUL character in a value never reaches the wire", kv("kn55.json", '{"X-Nul": "a\\u0000b"}', "/kn55"),
         lambda h, s: alive(s) and all("\x00" not in v for v in sent("/kn55", "x-nul"))),
        ("KN56 Negative: a wrong Content-Length typed by hand doesn't cut the body", kv("kn56.json", {"Content-Length": "5"}, "/kn56", tab=2),
         lambda h, s: alive(s) and all(b"remember" in g[3] for g in rec.hits("/kn56"))),
        ("KN57 Negative: a name ending in a colon isn't sent as such", kv("kn57.json", {"X-A:": "1"}, "/kn57"),
         lambda h, s: "x-a:" not in names("/kn57")),
        ("KN58 Negative: a list holding an object is refused or sent as text, no crash", kv("kn58.json", '{"X-L": ["1", {"b": 2}]}', "/kn58"),
         lambda h, s: alive(s) and len(rec.hits("/kn58")) <= 1),
        ("KN59 Negative: half of a surrogate pair is refused", kv("kn59.json", '{"X-U": "\\ud83d"}', "/kn59", send=False), lambda h, s: bad(s)),
        ("KN60 Negative: a missing {{variable}} in a value isn't sent", kv("kn60.json", {"X-V": "{{nope60}}"}, "/kn60"),
         lambda h, s: alive(s) and rec.hits("/kn60") == []),
        ("KN61 Negative: a 70 KB value is answered or refused, no hang", kv("kn61.json", {"X-Long": "v" * 70000}, "/kn61"),
         lambda h, s: alive(s) and (failed(s) or resp(s) != "")),
        # ---- edge
        ("KE51 Edge: a value of only spaces still sends the request", kv("ke51.json", {"X-Sp": "   "}, "/ke51"),
         lambda h, s: len(rec.hits("/ke51")) == 1),
        ("KE52 Edge: a negative number with an exponent", kv("ke52.json", '{"X-N": -1.5e3}', "/ke52"),
         lambda h, s: [v.startswith("-1") for v in sent("/ke52", "x-n")] == [True]),
        ("KE53 Edge: false is sent as false", kv("ke53.json", '{"X-F": false}', "/ke53"), lambda h, s: sent("/ke53", "x-f") == ["false"]),
        ("KE54 Edge: a name already in the rows is replaced, not doubled", kv("ke54.json", {"X-Client": "new"}, "/ke54"),
         lambda h, s: sent("/ke54", "x-client") == ["new"]),
        ("KE55 Edge: a secret {{variable}} in a value is filled in", kv("ke55.json", {"X-Tok": "{{token}}"}, "/ke55"),
         lambda h, s: sent("/ke55", "x-tok") == ["staging-token-3f1a"]),
        ("KE56 Edge: a name with an underscore, a dash and a digit", kv("ke56.json", {"x_under-1": "v"}, "/ke56"),
         lambda h, s: sent("/ke56", "x_under-1") == ["v"]),
        ("KE57 Edge: percent signs in a value stay as typed", kv("ke57.json", {"X-P": "a%20b%"}, "/ke57"),
         lambda h, s: sent("/ke57", "x-p") == ["a%20b%"]),
        ("KE58 Edge: a second JSON replaces the first", two("ke58", {"X-One": "1"}, {"X-Two": "2"}, "/ke58"),
         lambda h, s: sent("/ke58", "x-one") == [] and sent("/ke58", "x-two") == ["2"]),
        ("KE59 Edge: JSON switched off after a mistake keeps the old rows", kv("ke59.json", '{"X-Bad": ', "/ke59", more="kvjson:off,x,"),
         lambda h, s: sent("/ke59", "x-client") == ["funnel/0.1"]),
        ("KE60 Edge: headers from JSON go out with a WebSocket handshake",
         lambda home: "sample,tab:4,seturl:%s/ke60,kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump"
         % (ws, write(os.path.join(home, "ke60.json"), '{"X-Ws": "1"}')), lambda h, s: sent("/ke60", "x-ws") == ["1"]),
        ("KE61 Edge: an emoji written as a surrogate pair doesn't crash", kv("ke61.json", '{"X-U": "\\ud83d\\ude80"}', "/ke61"),
         lambda h, s: alive(s) and len(rec.hits("/ke61")) <= 1),
        ("KE62 Edge: a tab in a value is sent or refused, no crash", kv("ke62.json", '{"X-Tab": "a\\tb"}', "/ke62"),
         lambda h, s: alive(s) and len(rec.hits("/ke62")) <= 1),
    ]
    return C.run_cases(tmp, "kvjson4", cases)


# --------------------------------------------------------------------- gRPC

def grpc_cases(tmp):
    silent = C.silent_port()
    port = C.H.GRPC[0].rsplit(":", 1)[-1]
    cert = {"env": {"SSL_CERT_FILE": C.H.GRPC[1]}}
    src = os.path.join(tmp, "ne", "grpc4-src")
    os.makedirs(os.path.join(src, "afolder"), exist_ok=True)
    junk = write(os.path.join(src, "junk.proto"), bytes(range(256)) * 4, "wb")
    other = write(os.path.join(src, "other.proto"),
                  'syntax = "proto3";\npackage other;\nservice Other { rpc Do (In) returns (In); }\nmessage In { string a = 1; }\n')

    def msg(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x%s,send,x,x,x,dump" % (p, extra)
        return setup

    def meta(name, text):
        def setup(home):
            p = write(os.path.join(home, name), text if isinstance(text, str) else json.dumps(text))
            return "sample,tab:0,setaddr:{grpc},kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % p
        return setup

    proto = lambda path: "sample,tab:0,setaddr:{grpc},protofile:%s,x,send,x,x,x,dump" % path
    addr = lambda a, waits=4: "sample,tab:0,setaddr:%s,send%s,dump" % (a, ",x" * waits)
    hello = lambda s, text="Funnel": ('"hello %s"' % text) in resp(s)
    answered = lambda s: '"hello ' in resp(s)

    def twice(home):
        p = write(os.path.join(home, "ge54.json"), '{"greeting": "n{{$randomInt 1 1000000000}}"}')
        return "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x,send,x,x,x,dump:a,send,x,x,x,dump" % p

    def differ(h, s):
        first = resp(C.H.read(os.path.join(h, "state-a.txt")))
        return '"hello n' in first and '"hello n' in resp(s) and first != resp(s)

    cases = [
        ("GN51 Negative: a wrong {{$randomInt x}} in the message isn't sent as it is", msg("gn51.json", '{"greeting": "{{$randomInt x}}"}'),
         lambda h, s: alive(s) and not answered(s)),
        ("GN52 Negative: a trailing comma in the message isn't sent", msg("gn52.json", '{"greeting": "a",}'), lambda h, s: failed(s)),
        ("GN53 Negative: a message nested 5000 deep is refused, no crash", msg("gn53.json", "[" * 5000 + "]" * 5000), lambda h, s: failed(s)),
        ("GN54 Negative: a number too large to read is refused", msg("gn54.json", '{"greeting": 1e999}'), lambda h, s: failed(s)),
        ("GN55 Negative: a metadata name in upper case is sent lower-case or refused, no crash", meta("gn55.json", {"X-Upper": "1"}),
         lambda h, s: alive(s) and (failed(s) or answered(s))),
        ("GN56 Negative: -bin metadata that isn't Base64 is refused or sent, no crash", meta("gn56.json", {"x-data-bin": "!!!"}),
         lambda h, s: alive(s) and (failed(s) or answered(s))),
        ("GN57 Negative: a folder where the .proto should be fails with a reason", proto(os.path.join(src, "afolder")), lambda h, s: failed(s)),
        ("GN58 Negative: binary junk named .proto fails with a reason", proto(junk), lambda h, s: failed(s)),
        ("GN59 Negative: a .proto without the method fails, the call isn't made", proto(other), lambda h, s: failed(s)),
        ("GN60 Negative: a space inside the address isn't dialled", addr("local host:50051"), lambda h, s: failed(s)),
        ("GN61 Negative: an IPv6 address without its brackets fails, no crash", addr("::1:50051", 8), lambda h, s: failed(s)),
        ("GN62 Negative: letters in the port aren't dialled", addr("localhost:12ab"), lambda h, s: failed(s)),
        ("GN63 Negative: closing the tab while a call waits on a silent server is harmless",
         "sample,tab:0,setaddr:127.0.0.1:%d,notls,send,x,key:cmd+W,x,x,dump" % silent, lambda h, s: alive(s) and tabs(s) == []),
        # ---- edge
        ("GE51 Edge: an address typed with https:// in front still connects", addr("https://{grpc}"), lambda h, s: hello(s)),
        ("GE52 Edge: the host in upper case connects", addr("LOCALHOST:" + port), lambda h, s: hello(s), cert),
        ("GE53 Edge: {{$randomInt 7 7}} in the message is filled in", msg("ge53.json", '{"greeting": "n{{$randomInt 7 7}}"}'),
         lambda h, s: hello(s, "n7")),
        ("GE54 Edge: two sends make two numbers", twice, differ),
        ("GE55 Edge: -bin metadata in Base64 lets the call through", meta("ge55.json", {"x-data-bin": "aGk="}), lambda h, s: hello(s)),
        ("GE56 Edge: a greeting of only spaces comes back", msg("ge56.json", '{"greeting": "   "}'), lambda h, s: '"hello    "' in resp(s)),
        ("GE57 Edge: null for a field uses its default", msg("ge57.json", '{"greeting": null}'), lambda h, s: '"hello "' in resp(s)),
        ("GE58 Edge: right-to-left text comes back", msg("ge58.json", '{"greeting": "مرحبا"}'), lambda h, s: hello(s, "مرحبا")),
        ("GE59 Edge: a field name written with a \\u escape", msg("ge59.json", '{"\\u0067reeting": "k"}'), lambda h, s: hello(s, "k")),
        ("GE60 Edge: a one-hour timeout on a fast server answers", "sample,tab:0,setaddr:{grpc},timeout:3600,send,x,x,x,dump",
         lambda h, s: hello(s)),
        ("GE61 Edge: {{host}} filled on the Environments page is used", "sample,env,setvalue:host={grpc},x,tab:0,x,send,x,x,x,dump",
         lambda h, s: hello(s)),
        ("GE62 Edge: '{ }' sends the defaults", msg("ge62.json", "{ }"), lambda h, s: '"hello "' in resp(s)),
        ("GE63 Edge: an 8 KB metadata value lets the call through", meta("ge63.json", {"x-long": "v" * 8000}), lambda h, s: hello(s)),
        ("GE64 Edge: a slash after the port still connects", addr("{grpc}/"), lambda h, s: hello(s)),
    ]
    return C.run_cases(tmp, "grpc4", cases)


# ---------------------------------------------------------------- WebSocket

def ws_cases(tmp):
    nbase, _ = C.neg_server()

    def then(*frames, pause=0.0, stop=False):
        def after(c):
            for f in frames:
                c.sendall(f)
                if pause:
                    time.sleep(pause)
            if stop:
                time.sleep(0.3)
                return "stop"
            return None
        return ws_custom(after)

    def reply(text):
        return ws_custom(handshake=lambda accept: text if isinstance(text, bytes) else text(accept))

    echo = ws_custom()
    no_upgrade = reply(lambda a: b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " + a + b"\r\n\r\n")
    subproto = reply(lambda a: b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                     b"Sec-WebSocket-Protocol: chat\r\nSec-WebSocket-Accept: " + a + b"\r\n\r\n")
    moved = reply(b"HTTP/1.1 302 Found\r\nLocation: %s/elsewhere\r\nContent-Length: 0\r\n\r\n" % nbase.encode())
    denied = reply(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
    log = lambda s: field(s, "ws_log")
    items = lambda s: C.json_list(log(s))
    connected = lambda s: "Connected" in log(s)
    shown = lambda s, text: any(text in i for i in items(s))

    def connect(u, extra=",x"):
        return "sample,tab:4,seturl:%s,send,x,x%s,dump" % (u, extra)

    def say(name, *texts):
        def setup(home):
            steps = "sample,tab:4,seturl:%s,send,x,x," % echo
            for i, t in enumerate(texts):
                steps += "setmsgfile:%s,send,x,x," % write(os.path.join(home, "%s-%d.txt" % (name, i)), t, newline="")
            return steps + "dump"
        return setup

    huge = bytes([0x81, 127]) + struct.pack(">Q", 1 << 62)
    order = lambda s: [i.split("t-")[1][:1] for i in items(s) if "t-" in i]
    cases = [
        ("WN51 Negative: a masked frame from the server doesn't crash", connect(then(ws_frame(1, b"masked", mask=True)), ",x,x"),
         lambda h, s: alive(s)),
        ("WN52 Negative: a text frame that isn't UTF-8 doesn't crash", connect(then(ws_frame(1, b"\xff\xfe\xfd")), ",x,x"),
         lambda h, s: alive(s)),
        ("WN53 Negative: a frame with a reserved bit set doesn't crash", connect(then(ws_frame(1, b"rsv", rsv=4)), ",x,x"),
         lambda h, s: alive(s)),
        ("WN54 Negative: a continuation of nothing doesn't crash", connect(then(ws_frame(0, b"orphan")), ",x,x"), lambda h, s: alive(s)),
        ("WN55 Negative: a close frame with half a code doesn't crash", connect(then(ws_frame(8, b"\x03")), ",x,x"), lambda h, s: alive(s)),
        ("WN56 Negative: a ping longer than the protocol allows doesn't crash", connect(then(ws_frame(9, b"p" * 200)), ",x,x"),
         lambda h, s: alive(s)),
        ("WN57 Negative: a frame that claims 4 exabytes isn't waited for or allocated", connect(then(huge, pause=2.0), ",x,x,x"),
         lambda h, s: alive(s)),
        ("WN58 Negative: a 101 without Upgrade isn't 'Connected'", connect(no_upgrade, ",x,x"), lambda h, s: alive(s) and not connected(s)),
        ("WN59 Negative: a subprotocol nobody asked for isn't 'Connected'", connect(subproto, ",x,x"),
         lambda h, s: alive(s) and not connected(s)),
        ("WN60 Negative: a 302 instead of the upgrade isn't 'Connected'", connect(moved, ",x,x"), lambda h, s: alive(s) and not connected(s)),
        ("WN61 Negative: a 401 instead of the upgrade isn't 'Connected'", connect(denied, ",x,x"), lambda h, s: alive(s) and not connected(s)),
        ("WN62 Negative: the line cut without a close frame is shown as ended", connect(then(stop=True), ",x,x,x"),
         lambda h, s: connected(s) and len(items(s)) >= 2),
        ("WN63 Negative: a missing {{variable}} in a message isn't sent as it is", say("wn63", "{{nope63}}"),
         lambda h, s: alive(s) and sum("{{nope63}}" in i for i in items(s)) < 2),
        # ---- edge
        ("WE51 Edge: a text sent in two pieces is shown as one", connect(then(ws_frame(1, b"hello", fin=False), ws_frame(0, b"world"))),
         lambda h, s: shown(s, "helloworld")),
        ("WE52 Edge: a ping, then a text", connect(then(ws_frame(9, b"p"), ws_frame(1, b"after-ping"))), lambda h, s: shown(s, "after-ping")),
        ("WE53 Edge: an empty text frame keeps the line open", connect(then(ws_frame(1, b""), ws_frame(1, b"after-empty"))),
         lambda h, s: connected(s) and shown(s, "after-empty")),
        ("WE54 Edge: an empty binary frame keeps the line open", connect(then(ws_frame(2, b""), ws_frame(1, b"after-binary"))),
         lambda h, s: connected(s) and shown(s, "after-binary")),
        ("WE55 Edge: a close with a code and a reason shows them", connect(then(ws_frame(8, struct.pack(">H", 1008) + b"policy"), stop=True), ",x,x"),
         lambda h, s: "policy" in log(s) or "1008" in log(s)),
        ("WE56 Edge: five messages 200 ms apart arrive in order",
         connect(then(*[ws_frame(1, b"t-%d" % i) for i in range(5)], pause=0.2), ",x,x"), lambda h, s: order(s) == list("01234")),
        ("WE57 Edge: a pong nobody asked for, then a text", connect(then(ws_frame(10, b"unasked"), ws_frame(1, b"after-pong"))),
         lambda h, s: connected(s) and shown(s, "after-pong")),
        ("WE58 Edge: a 100 KB binary frame", connect(then(ws_frame(2, bytes(range(256)) * 400), ws_frame(1, b"after-100k")), ",x,x"),
         lambda h, s: shown(s, "after-100k")),
        ("WE59 Edge: a {{variable}} in a message is filled in", say("we59", "api={{api}}"), lambda h, s: shown(s, "api=https://httpbin.org")),
        ("WE60 Edge: {{$randomInt 4 4}} in a message is filled in", say("we60", "rand=n{{$randomInt 4 4}}"), lambda h, s: shown(s, "rand=n4")),
        ("WE61 Edge: a message with Windows line ends comes back", say("we61", "one\r\ntwo"), lambda h, s: connected(s) and len(items(s)) >= 3),
        ("WE62 Edge: a text of only line breaks doesn't break the list", connect(then(ws_frame(1, b"\n\n\n"), ws_frame(1, b"after-breaks"))),
         lambda h, s: shown(s, "after-breaks")),
        ("WE63 Edge: the longest ping the protocol allows, then a text", connect(then(ws_frame(9, b"p" * 125), ws_frame(1, b"after-125"))),
         lambda h, s: shown(s, "after-125")),
    ]
    return C.run_cases(tmp, "ws4", cases)


# ---------------------------------------------------- TLS and response states

def tls_cases(tmp):
    nbase, nrec = C.neg_server()
    base, rec = more_server(other=nbase)
    cert, key = C.make_cert(os.path.join(tmp, "ne", "tls4-certs"))
    tls_port = C.tls_server(cert, key)
    raw = C.raw_server
    close = b"Connection: close\r\n\r\n"
    neg_len = raw(b"HTTP/1.1 200 OK\r\nContent-Length: -5\r\n" + close + b"hello")
    word_status = raw(b"HTTP/1.1 abc OK\r\nContent-Length: 2\r\n" + close + b"ok")
    short_chunk = raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n" + close + b"ff\r\nonly a few bytes")
    nothing = raw(b"")
    only_100 = raw(b"HTTP/1.1 100 Continue\r\n\r\n")
    folded = raw(b"HTTP/1.1 200 OK\r\nX-Fold: one\r\n two\r\nContent-Length: 8\r\n" + close + b'{"of":1}')
    version9 = raw(b"HTTP/9.9 200 OK\r\nContent-Length: 8\r\n" + close + b'{"v9":1}')
    storm = raw(b"HTTP/1.1 102 Processing\r\n\r\n" * 50 + b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n" + close + b'{"pr":1}')
    two_answers = raw(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n" + b'{"first":1}'
                      + b"HTTP/1.1 500 Oops\r\nContent-Length: 12\r\n\r\n" + b'{"second":1}')
    reason = raw("HTTP/1.1 200 Très bien\r\nContent-Length: 8\r\n".encode("latin-1") + close + b'{"rp":1}')
    odd_case = raw(b"HTTP/1.1 200 OK\r\ncOnTeNt-LeNgTh: 8\r\ncOnTeNt-TyPe: application/json\r\n" + close + b'{"oc":1}')
    chunk_ext = raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n" + close + b"8;ext=1\r\n" + b'{"ce":1}' + b"\r\n0\r\n\r\n")
    trailers = raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: X-Sum\r\n" + close + b"8\r\n" + b'{"tr":1}'
                   + b"\r\n0\r\nX-Sum: abc\r\n\r\n")
    reset205 = raw(b"HTTP/1.1 205 Reset Content\r\nContent-Length: 0\r\n" + close)
    partial = raw(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-7/100\r\nContent-Length: 8\r\n" + close + b'{"pc":1}')
    legal = raw(b"HTTP/1.1 451 Unavailable For Legal Reasons\r\nContent-Length: 8\r\n" + close + b'{"lg":1}')
    chunks = b"".join(b"2\r\n%s\r\n" % (b'{"c":"' + b"ab" * 1000 + b'"}')[i:i + 2] for i in range(0, 2008, 2))
    many_chunks = raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n" + close + chunks + b"0\r\n\r\n")

    def get(u, waits=3, tab=1):
        return "sample,tab:%d,seturl:%s,send%s,dump" % (tab, u, ",x" * waits)

    local = lambda port, tag: get("http://127.0.0.1:%d/%s" % (port, tag))
    mine = lambda path, **kw: get(base + path, **kw)
    okay = lambda s: failed(s) or resp(s).startswith("200")

    def insecure_then_not(home):
        p = write(os.path.join(home, "k.txt"), "curl -k 'https://localhost:%d/k'" % tls_port)
        return "pastefile:%s,x,send,x,x,x,dump:k,new,x,seturl:https://localhost:%d/again,send,x,x,x,dump" % (p, tls_port)

    cases = [
        ("TN51 Negative: a Content-Length below zero is an error", local(neg_len, "tn51"), lambda h, s: failed(s)),
        ("TN52 Negative: a status that isn't a number is an error", local(word_status, "tn52"), lambda h, s: failed(s)),
        ("TN53 Negative: a chunk that promises more than it sends is an error", local(short_chunk, "tn53"), lambda h, s: failed(s)),
        ("TN54 Negative: https:// to a server that says nothing and hangs up is an error", get("https://127.0.0.1:%d/tn54" % nothing),
         lambda h, s: failed(s)),
        ("TN55 Negative: 100 Continue and then nothing is an error", local(only_100, "tn55"), lambda h, s: failed(s)),
        ("TN56 Negative: a redirect to another server doesn't take the Bearer token along", mine("/xr/tn56", tab=2),
         lambda h, s: len(nrec.hits("/xland/tn56")) == 1 and nrec.header("/xland/tn56", "authorization") == []),
        ("TN57 Negative: Content-Encoding: gzip on a body that isn't gzip doesn't crash", mine("/badgzip/tn57"),
         lambda h, s: alive(s) and okay(s)),
        ("TN58 Negative: after a cURL with -k, the next request still refuses the certificate", insecure_then_not,
         lambda h, s: "tls" in resp(C.H.read(os.path.join(h, "state-k.txt"))) and failed(s)),
        ("TN59 Negative: a header folded over two lines is read or refused, no crash", local(folded, "tn59"), lambda h, s: alive(s) and okay(s)),
        ("TN60 Negative: HTTP/9.9 is read or refused, no crash", local(version9, "tn60"), lambda h, s: alive(s) and okay(s)),
        ("TN61 Negative: fifty 102 answers before the real one don't hang", local(storm, "tn61"), lambda h, s: alive(s) and okay(s)),
        ("TN62 Negative: a 302 with no Location is shown as the 302", mine("/noloc/tn62"), lambda h, s: resp(s).startswith("302")),
        ("TN63 Negative: a redirect to ftp:// isn't followed", mine("/ftploc/tn63"),
         lambda h, s: alive(s) and (failed(s) or resp(s).startswith("302"))),
        ("TN64 Negative: a second answer nobody asked for isn't shown", local(two_answers, "tn64"), lambda h, s: "first" in resp(s)),
        # ---- edge
        ("TE51 Edge: a reason phrase with an accent", local(reason, "te51"), lambda h, s: resp(s).startswith("200")),
        ("TE52 Edge: header names in mixed case", local(odd_case, "te52"), lambda h, s: "oc" in resp(s)),
        ("TE53 Edge: a chunk with an extension", local(chunk_ext, "te53"), lambda h, s: "ce" in resp(s)),
        ("TE54 Edge: a chunked answer with a trailer", local(trailers, "te54"), lambda h, s: "tr" in resp(s)),
        ("TE55 Edge: a 205 with no body", local(reset205, "te55"), lambda h, s: resp(s).startswith("205")),
        ("TE56 Edge: a 206 with a Content-Range", local(partial, "te56"), lambda h, s: resp(s).startswith("206")),
        ("TE57 Edge: a 451 with a JSON body", local(legal, "te57"), lambda h, s: resp(s).startswith("451") and "lg" in resp(s)),
        ("TE58 Edge: gzip inside chunks is put together and unpacked", mine("/gzchunk/te58"), lambda h, s: "zc" in resp(s)),
        ("TE59 Edge: a deflate body is unpacked", mine("/deflate/te59"), lambda h, s: "df" in resp(s)),
        ("TE60 Edge: an answer in 1000 chunks of two bytes", local(many_chunks, "te60"), lambda h, s: resp(s).startswith("200") and "abab" in resp(s)),
        ("TE61 Edge: HTML is shown as text", mine("/html/te61"), lambda h, s: "<h1>" in resp(s)),
        ("TE62 Edge: JSON served as text/plain is still shown", mine("/jsontext/te62"), lambda h, s: '"j"' in resp(s)),
        ("TE63 Edge: a JSON answer with a byte-order mark", mine("/bomjson/te63"), lambda h, s: "bom" in resp(s)),
        ("TE64 Edge: an event stream that ends is shown", mine("/sse/te64"), lambda h, s: "data: 1" in resp(s)),
        ("TE65 Edge: the same header twice in an answer", mine("/dup/te65"), lambda h, s: "dup" in resp(s)),
        ("TE66 Edge: a PNG answer doesn't break the view", mine("/png/te66"), lambda h, s: resp(s).startswith("200")),
        ("TE67 Edge: a UTF-16 answer doesn't break the view", mine("/utf16/te67"), lambda h, s: resp(s).startswith("200")),
        ("TE68 Edge: a text answer with a NUL character", mine("/nul/te68"), lambda h, s: resp(s).startswith("200")),
    ]
    return C.run_cases(tmp, "tls4", cases)


# ------------------------------------------------------------------- Import

def import_cases(tmp):
    def imp(name, text, extra="", mode="w"):
        def setup(home):
            return "importfile:%s,x%s,dump" % (write(os.path.join(home, name), text, mode), extra)
        return setup

    def paste(name, text):
        def setup(home):
            return "pastefile:%s,x,dump" % write(os.path.join(home, name), text)
        return setup

    def both(home):
        a = write(os.path.join(home, "a62.json"), postman([pm_req("first62")], "A62"))
        b = write(os.path.join(home, "b62.json"), postman([pm_req("second62")], "B62"))
        return "importfiles:%s;%s,x,apply,x,dump" % (a, b)

    errors = lambda s: "errors=[]" not in field(s, "dialog")
    trees = lambda s: "".join(l for l in s.splitlines() if l.startswith("tree "))
    req = lambda s: field(s, "req")
    schema = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
    postman = lambda items, name="PM", **more: json.dumps(dict({"info": {"name": name, "schema": schema}, "item": items}, **more),
                                                         ensure_ascii=False)
    pm_req = lambda n, request=None: {"name": n, "request": request or {"method": "GET", "url": "https://x.test/a"}}
    pm_env = lambda values, name="PMEnv": json.dumps({"name": name, "values": values, "_postman_variable_scope": "environment"})
    opened = ",apply,x,tab:0,x"
    everything = lambda h: glob.glob(os.path.join(h, "**", "*"), recursive=True)
    outside = lambda h, word: [p for p in everything(h) if word in os.path.basename(p)
                               and not os.path.abspath(p).startswith(os.path.abspath(os.path.join(h, "workspace", "collections")))]
    two_services = ('syntax = "proto3";\npackage a.b.c;\nservice One { rpc Ping (M) returns (M); }\n'
                    'service Two { rpc Pong (M) returns (stream M); }\nmessage M { string t = 1; }\n')
    cases = [
        ("IN51 Negative: a Postman environment with no values adds no variable", imp("in51.json", pm_env([]), ",apply,x"),
         lambda h, s: alive(s) and field(s, "variables") in ("[]", "")),
        ("IN52 Negative: a Postman environment whose values are text doesn't crash",
         imp("in52.json", json.dumps({"name": "E52", "values": "oops", "_postman_variable_scope": "environment"}), ",apply,x"),
         lambda h, s: alive(s)),
        ("IN53 Negative: a Postman collection whose item is not a list imports no request",
         imp("in53.json", json.dumps({"info": {"name": "PM53", "schema": schema}, "item": {"name": "solo53"}}), ",apply,x"),
         lambda h, s: alive(s) and "solo53" not in trees(s)),
        ("IN54 Negative: a Postman method that isn't one doesn't crash",
         imp("in54.json", postman([pm_req("odd54", {"method": "FETCH", "url": "https://x.test/f"})], "PM54"), ",apply,x"),
         lambda h, s: alive(s)),
        ("IN55 Negative: a Postman body that is a file doesn't crash",
         imp("in55.json", postman([pm_req("file55", {"method": "POST", "url": "https://x.test/f",
                                                     "body": {"mode": "file", "file": {"src": "/tmp/a.bin"}}})], "PM55"), ",apply,x"),
         lambda h, s: alive(s)),
        ("IN56 Negative: an OpenAPI file says it can't be read", imp("in56.json", json.dumps({"openapi": "3.0.0", "info": {"title": "T"}, "paths": {}})),
         lambda h, s: errors(s)),
        ("IN57 Negative: a HAR file says it can't be read", imp("in57.har", json.dumps({"log": {"version": "1.2", "entries": []}})),
         lambda h, s: errors(s)),
        ("IN58 Negative: a JSON number alone says it can't be read", imp("in58.json", "42"), lambda h, s: errors(s)),
        ("IN59 Negative: a .proto that imports itself fails, no hang",
         imp("self59.proto", 'syntax = "proto3";\nimport "self59.proto";\nservice S { rpc A (M) returns (M); }\nmessage M {}\n'),
         lambda h, s: alive(s)),
        ("IN60 Negative: a .proto with a syntax that doesn't exist names the file", imp("in60.proto", 'syntax = "proto9";\nmessage M {}\n'),
         lambda h, s: errors(s)),
        ("IN61 Negative: prose that starts with 'curl' opens nothing", paste("in61.txt", "curl is a tool to transfer data"),
         lambda h, s: alive(s) and tabs(s) == []),
        ("IN62 Negative: a collection named ../../escape62 stays inside the collections folder",
         imp("in62.json", postman([pm_req("r62")], "../../escape62"), ",apply,x,x"), lambda h, s: alive(s) and outside(h, "escape62") == []),
        ("IN63 Negative: a Postman name that is a number doesn't crash",
         imp("in63.json", json.dumps({"info": {"name": 63, "schema": schema}, "item": [pm_req("r63")]}), ",apply,x"), lambda h, s: alive(s)),
        # ---- edge
        ("IE51 Edge: a Postman environment brings its variables",
         imp("ie51.json", pm_env([{"key": "pmvar51", "value": "v51", "enabled": True}], "PMEnv51"), ",apply,x"),
         lambda h, s: "pmvar51" in field(s, "variables")),
        ("IE52 Edge: a Postman secret isn't written to the workspace in plain text",
         imp("ie52.json", pm_env([{"key": "sec52", "value": "s3cr3t-52-value", "type": "secret", "enabled": True}], "PMEnv52"), ",apply,x,x"),
         lambda h, s: "sec52" in field(s, "variables")
         and "s3cr3t-52-value" not in C.read_all([p for p in everything(os.path.join(h, "workspace")) if os.path.isfile(p)])),
        ("IE53 Edge: a Postman urlencoded body becomes a form",
         imp("ie53.json", postman([pm_req("form53", {"method": "POST", "url": "https://x.test/f", "body": {
             "mode": "urlencoded", "urlencoded": [{"key": "a", "value": "1"}, {"key": "b", "value": "2"}]}})], "PM53e"), opened),
         lambda h, s: "a=1; b=2" in req(s)),
        ("IE54 Edge: a Postman formdata file field is kept as a file",
         imp("ie54.json", postman([pm_req("up54", {"method": "POST", "url": "https://x.test/u", "body": {
             "mode": "formdata", "formdata": [{"key": "f", "type": "file", "src": "a.bin"}, {"key": "t", "value": "x", "type": "text"}]}})],
             "PM54e"), opened), lambda h, s: "f=@" in req(s) and "t=x" in req(s)),
        ("IE55 Edge: a Postman GraphQL body becomes JSON with its query",
         imp("ie55.json", postman([pm_req("gql55", {"method": "POST", "url": "https://x.test/g", "body": {
             "mode": "graphql", "graphql": {"query": "{ me { id } }", "variables": "{}"}}})], "PM55e"), opened),
         lambda h, s: "query" in req(s) and "me { id }" in req(s)),
        ("IE56 Edge: collection variables become variables",
         imp("ie56.json", postman([pm_req("r56")], "PM56", variable=[{"key": "baseUrl56", "value": "https://a.dev"}]), ",apply,x"),
         lambda h, s: "baseUrl56" in field(s, "variables")),
        ("IE57 Edge: a Postman :id in the path is filled from its variable",
         imp("ie57.json", postman([pm_req("path57", {"method": "GET", "url": {
             "raw": "https://x.test/u/:id", "variable": [{"key": "id", "value": "7"}]}})], "PM57"), opened),
         lambda h, s: "https://x.test/u/7" in req(s)),
        ("IE58 Edge: Postman Basic auth comes through",
         imp("ie58.json", postman([pm_req("auth58", {"method": "GET", "url": "https://x.test/a", "auth": {
             "type": "basic", "basic": [{"key": "username", "value": "u58"}, {"key": "password", "value": "p58"}]}})], "PM58"), opened),
         lambda h, s: "Basic" in req(s) and "u58" in req(s)),
        ("IE59 Edge: a Postman collection in the 2.0 format, its URL as text",
         imp("ie59.json", json.dumps({"info": {"name": "PM59", "schema":
             "https://schema.getpostman.com/json/collection/v2.0.0/collection.json"}, "item": [pm_req("old59")]}), ",apply,x"),
         lambda h, s: "old59" in trees(s)),
        ("IE60 Edge: a 300-character collection name is imported", imp("ie60.json", postman([pm_req("long60")], "N" * 300), ",apply,x,x"),
         lambda h, s: "long60" in trees(s) and "long60" in C.read_all(files(h))),
        ("IE61 Edge: a Postman request with scripts still imports",
         imp("ie61.json", postman([dict(pm_req("scr61"), event=[{"listen": "prerequest", "script": {"exec": ["console.log(1)"]}}])], "PM61"),
             ",apply,x"), lambda h, s: "scr61" in trees(s)),
        ("IE62 Edge: two Postman files at once make two collections", both, lambda h, s: "first62" in trees(s) and "second62" in trees(s)),
        ("IE63 Edge: a file named .env.local is read as a .env", imp(".env.local", "LOCAL63=1\n", ",apply,x"),
         lambda h, s: "LOCAL63" in field(s, "variables")),
        ("IE64 Edge: a .proto with two services and a stream lists both methods", imp("ie64.proto", two_services, ",apply,x"),
         lambda h, s: "Ping" in trees(s) and "Pong" in trees(s)),
        ("IE65 Edge: a pasted cURL with a shell prompt ($ ) in front is read", paste("ie65.txt", "$ curl 'https://x.test/p65'"),
         lambda h, s: tabs(s) != []),
        ("IE66 Edge: a pasted cURL piped into jq keeps only the request", paste("ie66.txt", "curl -s 'https://x.test/p66' | jq ."),
         lambda h, s: tabs(s) != [] and "jq" not in req(s) and "https://x.test/p66" in req(s)),
        ("IE67 Edge: a pasted cURL on several lines without backslashes", paste("ie67.txt", "curl\n  -X POST\n  'https://x.test/p67'\n"),
         lambda h, s: "POST https://x.test/p67" in req(s)),
    ]
    return C.run_cases(tmp, "import4", cases)


GROUPS = [
    ("ne4_rest", ("rest", "http", "ne4", "negative", "edge"), rest_cases),
    ("ne4_kvjson", ("kvjson", "headers", "metadata", "ne4", "negative", "edge"), kvjson_cases),
    ("ne4_grpc", ("grpc", "ne4", "negative", "edge"), grpc_cases),
    ("ne4_ws", ("ws", "websocket", "ne4", "negative", "edge"), ws_cases),
    ("ne4_tls", ("tls", "states", "ne4", "negative", "edge"), tls_cases),
    ("ne4_import", ("import", "imports", "ne4", "negative", "edge"), import_cases),
]
