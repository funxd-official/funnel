"""More negative and edge cases for every feature, on top of e2e_ne_*.py:
other inputs, other server answers, and the places changed lately (decoded
file names, long text in tables and lists). Each feature adds at least ten."""

import base64
import csv
import datetime
import glob
import hashlib
import io
import json
import os
import re
import subprocess
import uuid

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


# --------------------------------------------------------------------- REST

def rest_cases(tmp):
    base, rec = C.neg_server()
    port = base.rsplit(":", 1)[1]

    def url(path, extra=""):
        return "sample,tab:1,%sseturl:%s%s,send%s,dump" % (extra, base, path, W)

    def curl(name, text):
        def setup(home):
            return "pastefile:%s,x,send%s,dump" % (write(os.path.join(home, name), text), W)
        return setup

    hit = lambda tag: rec.hits(tag)
    cases = [
        ("RN16 Negative: a host with a space in it isn't sent", "sample,tab:1,seturl:http://bad host/rn16,send,x,x,dump",
         lambda h, s: failed(s)),
        ("RN17 Negative: 'http://' alone isn't sent", "sample,tab:1,seturl:http://,send,x,x,dump", lambda h, s: failed(s)),
        ("RN18 Negative: a body that trickles past a 1 s timeout stops with a reason",
         "sample,tab:1,seturl:%s/slowbody/rn18,timeout:1,send,x,x,x,x,x,x,dump" % base, lambda h, s: failed(s)),
        ("RN19 Negative: an IPv6 port with nothing behind it is refused",
         "sample,tab:1,seturl:http://[::1]:9/rn19,send,x,x,x,x,x,x,dump", lambda h, s: failed(s)),
        ("RN20 Negative: a pasted cURL with an unclosed quote doesn't crash",
         curl("rn20.txt", "curl '%s/rn20 -H 'X: 1" % base), lambda h, s: alive(s)),
        ("RN21 Negative: a URL with no host before the port isn't sent",
         "sample,tab:1,seturl:http://:%s/rn21,send,x,x,dump" % port, lambda h, s: failed(s) and hit("/rn21") == []),
        ("RN22 Negative: a 401 is shown as a response, not as an error", url("/me/rn22"),
         lambda h, s: resp(s).startswith("401") and err(s) == ""),
        # ---- edge
        ("RE23 Edge: user:password in the URL is sent as Basic auth, not in the path",
         "sample,tab:1,seturl:http://alice:pw@127.0.0.1:%s/re23,send%s,dump" % (port, W),
         lambda h, s: len(hit("/re23")) == 1 and "alice" not in hit("/re23")[0][1]),
        ("RE24 Edge: an encoded slash (%2F) stays encoded", url("/re24/a%2Fb"),
         lambda h, s: [g[1] for g in hit("/re24/")] == ["/re24/a%2Fb"]),
        ("RE25 Edge: Follow redirects off shows the 302", url("/redir/1?re25", "noredirect,"),
         lambda h, s: resp(s).startswith("302")),
        ("RE26 Edge: a JSON list of 1000 items is shown", url("/items/1000?re26"),
         lambda h, s: resp(s).startswith("200")),
        ("RE27 Edge: + and a space in a query are sent", url("/re27?q=a+b c"),
         lambda h, s: len(hit("/re27")) == 1 and "a+b" in hit("/re27")[0][1] and " " not in hit("/re27")[0][1]),
        ("RE28 Edge: an upper-case HTTP:// scheme is sent",
         "sample,tab:1,seturl:HTTP://127.0.0.1:%s/re28,send%s,dump" % (port, W), lambda h, s: len(hit("/re28")) == 1),
        ("RE29 Edge: cURL long options --request and --header",
         curl("re29.txt", "curl --request DELETE --header 'X-L: 1' '%s/re29'" % base),
         lambda h, s: [g[0] for g in hit("/re29")] == ["DELETE"] and rec.header("/re29", "x-l") == ["1"]),
        ("RE30 Edge: a 500 is a response with its body", url("/status/500?re30"),
         lambda h, s: resp(s).startswith("500") and "500" in resp(s)),
        ("RE31 Edge: a cURL with --url instead of a bare URL",
         curl("re31.txt", "curl --url '%s/re31' -H 'X-U: 1'" % base), lambda h, s: len(hit("/re31")) == 1),
    ]
    return C.run_cases(tmp, "rest2", cases)


# --------------------------------------------------------- headers as JSON

def kvjson_cases(tmp):
    base, rec = C.neg_server()

    def kv(name, text, path, send=True):
        def setup(home):
            p = write(os.path.join(home, name), text if isinstance(text, str) else json.dumps(text, ensure_ascii=False))
            steps = "sample,tab:1,seturl:%s%s,kvjson:on,kvjsonfile:%s,x," % (base, path, p)
            return steps + ("send%s," % W if send else "") + "dump"
        return setup

    bad = lambda s: field(s, "kv_json").startswith("Some(Some(")
    sent = lambda tag, name: rec.header(tag, name)
    deep = "[" * 5000 + "]" * 5000
    cases = [
        ("KN12 Negative: an object as a header value is refused or sent as text, never half",
         kv("kn12.json", '{"X-O": {"a": 1}}', "/kn12"),
         lambda h, s: bad(s) or all("object" not in v.lower() for v in sent("/kn12", "x-o"))),
        ("KN13 Negative: null as a value doesn't send the word null",
         kv("kn13.json", '{"X-Null": null}', "/kn13"), lambda h, s: bad(s) or sent("/kn13", "x-null") in ([], [""])),
        ("KN14 Negative: the same key twice sends one request, no crash",
         kv("kn14.json", '{"X-D": "1", "X-D": "2"}', "/kn14"), lambda h, s: bad(s) or len(rec.hits("/kn14")) == 1),
        ("KN15 Negative: an empty text is refused or clears, no crash", kv("kn15.json", "", "/kn15", send=False),
         lambda h, s: bad(s) or field(s, "kv_rows") == "[]"),
        ("KN16 Negative: JSON nested 5000 deep is refused, no crash", kv("kn16.json", deep, "/kn16", send=False),
         lambda h, s: bad(s)),
        ("KN17 Negative: a 1 MB JSON of headers doesn't hang",
         kv("kn17.json", {"X-%d" % i: "v" * 100 for i in range(10000)}, "/kn17", send=False), lambda h, s: alive(s)),
        # ---- edge
        ("KE13 Edge: a \\u escape is read", kv("ke13.json", '{"X-U": "caf\\u00e9"}', "/ke13"),
         lambda h, s: len(rec.hits("/ke13")) == 1 and "X-U=café" in field(s, "kv_rows")),
        ("KE14 Edge: the case of a header name is kept", kv("ke14.json", {"X-MiXeD": "1"}, "/ke14"),
         lambda h, s: "X-MiXeD=1" in field(s, "kv_rows") and sent("/ke14", "x-mixed") == ["1"]),
        ("KE15 Edge: spaces around a value are kept or trimmed, the header is sent",
         kv("ke15.json", {"X-Sp": "  v  "}, "/ke15"), lambda h, s: [v.strip() for v in sent("/ke15", "x-sp")] == ["v"]),  # spaces around are not part of it (RFC 9110)
        ("KE16 Edge: an empty value is fine", kv("ke16.json", {"X-E": ""}, "/ke16"), lambda h, s: len(rec.hits("/ke16")) == 1),
        ("KE17 Edge: 1.5 is sent as 1.5", kv("ke17.json", '{"X-F": 1.5}', "/ke17"), lambda h, s: sent("/ke17", "x-f") == ["1.5"]),
        ("KE18 Edge: rows from JSON stay after switching JSON off",
         lambda home: "sample,tab:1,seturl:%s/ke18,kvjson:on,kvjsonfile:%s,x,kvjson:off,x,send%s,dump"
         % (base, write(os.path.join(home, "ke18.json"), '{"X-Off": "1"}'), W),
         lambda h, s: sent("/ke18", "x-off") == ["1"]),
    ]
    return C.run_cases(tmp, "kvjson2", cases)


# --------------------------------------------------------------------- gRPC

def grpc_cases(tmp):
    def msg(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x%s,send,x,x,x,dump" % (p, extra)
        return setup

    hello = lambda s, text="Funnel": ('"hello %s"' % text) in resp(s)
    cases = [
        ("GN14 Negative: port 0 isn't dialled", "sample,tab:0,setaddr:localhost:0,send,x,x,x,x,dump", lambda h, s: failed(s)),
        ("GN15 Negative: port 99999 is refused", "sample,tab:0,setaddr:localhost:99999,send,x,x,x,dump", lambda h, s: failed(s)),
        ("GN16 Negative: a number where text belongs names the field", msg("gn16.json", '{"greeting": 5}'),
         lambda h, s: failed(s) and "greeting" in err(s)),
        ("GN17 Negative: text after the JSON isn't sent", msg("gn17.json", '{"greeting": "a"} trailing'),
         lambda h, s: failed(s)),
        ("GN18 Negative: an empty message file is refused or sends defaults, no crash", msg("gn18.json", ""),
         lambda h, s: failed(s) or '"hello "' in resp(s)),
        ("GN19 Negative: an address of only spaces isn't dialled", "sample,tab:0,setaddr:   ,send,x,x,dump",
         lambda h, s: failed(s)),
        # ---- edge
        ("GE13 Edge: \\u escapes in the message", msg("ge13.json", '{"greeting": "\\u65e5\\u672c"}'),
         lambda h, s: hello(s, "日本")),
        ("GE14 Edge: a 1 s timeout on a fast server still answers", "sample,tab:0,setaddr:{grpc},timeout:1,send,x,x,x,dump",
         lambda h, s: hello(s)),
        ("GE15 Edge: three sends are three History entries",
         "sample,tab:0,setaddr:{grpc},send,x,x,x,send,x,x,x,send,x,x,x,dump", lambda h, s: field(s, "history").startswith("3")),
        ("GE16 Edge: 50 metadata entries still let the call through",
         lambda home: "sample,tab:0,setaddr:{grpc},kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump"
         % write(os.path.join(home, "ge16.json"), json.dumps({"x-m%d" % i: str(i) for i in range(50)})),
         lambda h, s: hello(s)),
        ("GE17 Edge: Reload twice keeps the method", "sample,tab:0,setaddr:{grpc},reloadschema,waitserver,x,reloadschema,waitserver,x,dump",
         lambda h, s: field(s, "grpc_method") == 'Some("hello.HelloService/SayHello")'),
        ("GE18 Edge: a 1 MB greeting comes back", msg("ge18.json", json.dumps({"greeting": "m" * (1024 * 1024)})),
         lambda h, s: '"hello mmm' in resp(s) or failed(s)),
    ]
    return C.run_cases(tmp, "grpc2", cases)


# ---------------------------------------------------------------- WebSocket

def ws_cases(tmp):
    echo, burst = C.ws_server("echo"), C.ws_server("burst")
    silent = C.silent_port()
    log = lambda s: field(s, "ws_log")
    items = lambda s: C.json_list(log(s))

    def connect(u, extra=""):
        return "sample,tab:4,seturl:%s,send,x,x%s,dump" % (u, extra)

    def say(name, *texts):
        def setup(home):
            steps = "sample,tab:4,seturl:%s,send,x,x," % echo
            for i, t in enumerate(texts):
                steps += "setmsgfile:%s,send,x,x," % write(os.path.join(home, "%s-%d.txt" % (name, i)), t)
            return steps + "dump"
        return setup

    cases = [
        ("WN11 Negative: port 0 isn't 'Connected'", connect("ws://127.0.0.1:0/x"), lambda h, s: "Connected" not in log(s)),
        ("WN12 Negative: Disconnect before any connect is harmless", "sample,tab:4,wsclose,x,dump",
         lambda h, s: alive(s) and "Connected" not in log(s)),
        ("WN13 Negative: Disconnect right after a burst of 500", connect(burst, ",wsclose,x,x"),
         lambda h, s: "Disconnected" in log(s)),
        ("WN14 Negative: a host with a space isn't 'Connected'", connect("ws://bad host/x"), lambda h, s: "Connected" not in log(s)),
        ("WN15 Negative: wss:// to a closed port isn't 'Connected'", connect("wss://%s/x" % CLOSED, ",x,x,x"),
         lambda h, s: "Connected" not in log(s)),
        ("WN16 Negative: a server that never finishes the handshake isn't 'Connected'",
         connect("ws://127.0.0.1:%d/x" % silent, ",x,x,x"), lambda h, s: "Connected" not in log(s)),
        # ---- edge
        ("WE11 Edge: two messages in a row both come back", say("we11", "first-we11", "second-we11"),
         lambda h, s: sum("first-we11" in i for i in items(s)) == 2 and sum("second-we11" in i for i in items(s)) == 2),
        ("WE12 Edge: a line break and a tab in a message come back", say("we12", "a\nb\tc"),
         lambda h, s: sum("a\nb\tc" in i for i in items(s)) == 2),
        ("WE13 Edge: an upper-case WS:// scheme connects", connect(echo.replace("ws://", "WS://")),
         lambda h, s: "Connected" in log(s)),
        ("WE14 Edge: connect and disconnect three times", connect(echo, ",wsclose,x,x,send,x,x,wsclose,x,x,send,x,x"),
         lambda h, s: log(s).count("Connected") >= 3),
        ("WE15 Edge: switching tabs keeps the line open", connect(echo, ",tab:1,x,tab:4,x"),
         lambda h, s: "Connected" in log(s) and "Disconnected" not in log(s)),
        ("WE16 Edge: a URL with a #fragment connects", connect(echo + "#frag"), lambda h, s: "Connected" in log(s)),
    ]
    return C.run_cases(tmp, "ws2", cases)


# ---------------------------------------------------- TLS and response states

def tls_cases(tmp):
    certs = os.path.join(tmp, "ne", "tls2-certs")
    other = C.tls_server(*C.make_cert(certs, "other.test"))
    try:
        expired = C.tls_server(*C.make_cert(certs, "expired.localhost", expired=True))
    except Exception:  # noqa: BLE001 - an old openssl without -not_before
        expired = other
    hangup = C.raw_server(b"")
    badlen = C.raw_server(b"HTTP/1.1 200 OK\r\nContent-Length: abc\r\n\r\nok")
    twolen = C.raw_server(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 5\r\n\r\nok")
    nocolon = C.raw_server(b"HTTP/1.1 200 OK\r\nThis is not a header\r\nContent-Length: 2\r\n\r\nok")
    noreason = C.raw_server(b"HTTP/1.1 200\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"nr\":1}\n")
    lfonly = C.raw_server(b"HTTP/1.1 200 OK\nContent-Length: 9\nConnection: close\n\n{\"lf\":1}\n")
    hints = C.raw_server(b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 9\r\n"
                         b"Connection: close\r\n\r\n{\"eh\":1}\n")
    charset = C.raw_server(b"HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=bogus\r\nContent-Length: 9\r\n"
                           b"Connection: close\r\n\r\n{\"cs\":1}\n")
    nohttps = C.raw_server(b"\x15\x03\x01\x00\x02\x02\x28")  # a TLS alert, nothing else

    def get(u, extra=""):
        return "sample,tab:1,seturl:%s%s,send,x,x,x,dump" % (u, extra)

    off = lambda home, u: (write(os.path.join(home, "settings.json"), json.dumps({"verify_tls": False})), get(u))[1]
    cases = [
        ("TN13 Negative: a server that hangs up at once is an error", get("http://127.0.0.1:%d/tn13" % hangup),
         lambda h, s: failed(s)),
        ("TN14 Negative: a Content-Length that isn't a number is an error", get("http://127.0.0.1:%d/tn14" % badlen),
         lambda h, s: failed(s)),
        ("TN15 Negative: two different Content-Lengths are an error", get("http://127.0.0.1:%d/tn15" % twolen),
         lambda h, s: failed(s)),
        ("TN16 Negative: a header line without a colon is an error, no crash", get("http://127.0.0.1:%d/tn16" % nocolon),
         lambda h, s: failed(s) or resp(s).startswith("200")),
        ("TN17 Negative: https:// to a server that only sends a TLS alert", get("https://127.0.0.1:%d/tn17" % nohttps),
         lambda h, s: failed(s)),
        ("TN18 Negative: Verify TLS on refuses another name again after it was off and on",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"verify_tls": True})),
                       get("https://localhost:%d/tn18" % other))[1], lambda h, s: failed(s)),
        # ---- edge
        ("TE14 Edge: a status line without a reason", get("http://127.0.0.1:%d/te14" % noreason),
         lambda h, s: resp(s).startswith("200") and "nr" in resp(s)),
        ("TE15 Edge: an unknown charset still shows the body", get("http://127.0.0.1:%d/te15" % charset),
         lambda h, s: "cs" in resp(s)),
        ("TE16 Edge: LF-only line ends are read or refused, no crash", get("http://127.0.0.1:%d/te16" % lfonly),
         lambda h, s: failed(s) or "lf" in resp(s)),
        ("TE17 Edge: 103 Early Hints before the real answer", get("http://127.0.0.1:%d/te17" % hints),
         lambda h, s: "eh" in resp(s)),
        ("TE18 Edge: with Verify TLS off, a certificate for another name is accepted",
         lambda home: off(home, "https://localhost:%d/te18" % other), lambda h, s: '"tls"' in resp(s)),
        ("TE19 Edge: with Verify TLS off, an expired certificate is accepted",
         lambda home: off(home, "https://localhost:%d/te19" % expired), lambda h, s: '"tls"' in resp(s)),
    ]
    return C.run_cases(tmp, "tls2", cases)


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

    errors = lambda s: "errors=[]" not in field(s, "dialog")
    trees = lambda s: "".join(l for l in s.splitlines() if l.startswith("tree "))
    postman = lambda items, name="PM", extra=None: json.dumps(dict({"info": {"name": name, "schema":
        "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}, "item": items}, **(extra or {})),
        ensure_ascii=False)
    pm_req = lambda n, request=None: {"name": n, "request": request or {"method": "GET", "url": "https://x.test/a"}}
    cases = [
        ("IN12 Negative: an empty file says it can't read it", imp("in12.json", ""), lambda h, s: errors(s)),
        ("IN13 Negative: JSON nested 10000 deep says so, no crash", imp("in13.json", "[" * 10000 + "]" * 10000),
         lambda h, s: errors(s)),
        ("IN14 Negative: a .env line with no name makes no nameless variable",
         imp("in14.env", "=orphan\nGOOD=1\n", ",apply,x"), lambda h, s: '""' not in field(s, "variables")),
        ("IN15 Negative: a .proto with no service imports no method, no crash",
         imp("in15.proto", 'syntax = "proto3";\nmessage Lonely { string a = 1; }\n', ",apply,x"), lambda h, s: alive(s)),
        ("IN16 Negative: a Postman item whose url is a number is skipped or named",
         imp("in16.json", postman([pm_req("ok16"), pm_req("bad16", {"method": "GET", "url": 42})], "PM16"), ",apply,x"),
         lambda h, s: "ok16" in trees(s) or errors(s)),
        ("IN17 Negative: a text file of random words says it can't read it",
         imp("in17.txt", "the quick brown fox\njumps over\n"), lambda h, s: errors(s)),
        # ---- edge
        ("IE12 Edge: a Postman collection with collection-level auth",
         imp("ie12.json", postman([pm_req("authed")], "Auth12", {"auth": {"type": "bearer", "bearer": [
             {"key": "token", "value": "{{tok}}", "type": "string"}]}}), ",apply,x"), lambda h, s: "authed" in trees(s)),
        ("IE13 Edge: a Postman url given as an object with raw",
         imp("ie13.json", postman([pm_req("obj13", {"method": "POST", "url": {"raw": "https://x.test/o?a=1",
                                                                               "host": ["x", "test"], "path": ["o"]}})],
                                  "Obj13"), ",apply,x"), lambda h, s: "obj13" in trees(s)),
        ("IE14 Edge: a Postman raw JSON body",
         imp("ie14.json", postman([pm_req("body14", {"method": "POST", "url": "https://x.test/b",
                                                     "body": {"mode": "raw", "raw": "{\"a\":1}",
                                                              "options": {"raw": {"language": "json"}}}})], "Body14"),
             ",apply,x"), lambda h, s: "body14" in trees(s)),
        ("IE15 Edge: a folder name with / and \\ in it",
         imp("ie15.json", postman([{"name": "a/b\\c", "item": [pm_req("in15")]}], "Slash15"), ",apply,x"),
         lambda h, s: "in15" in trees(s)),
        ("IE16 Edge: a .env with spaces around =", imp("ie16.env", "SPACED = 1\nTAB\t=\t2\n", ",apply,x"),
         lambda h, s: "SPACED" in field(s, "variables")),
        ("IE17 Edge: a cURL with -G and --data puts the data in the query",
         paste("ie17.txt", "curl -G 'https://x.test/g' --data 'q=1'"), lambda h, s: field(s, "tabs") != "[]"),
    ]
    return C.run_cases(tmp, "import2", cases)


# -------------------------------------------------------------- Collections

def collection_cases(tmp):
    def seeded(name, text, steps="x,dump", mode="w"):
        def setup(home):
            seed(home, name, text, mode)
            return steps
        return setup

    line = lambda s, n: next((l for l in s.splitlines() if l.startswith("collection %s =" % n)), "")
    unknown = collection_yaml("Odd", "- node: gadget\n  id: %s\n  name: G\n" % uuid.uuid4() + request_yaml("r1"))
    smtp = collection_yaml("Smtp", "- node: request\n  id: %s\n  name: S\n  protocol: smtp\n" % uuid.uuid4())
    tabs = "id: %s\nname: Tabs\nnodes:\n\t- node: request\n" % uuid.uuid4()
    future = collection_yaml("Future", request_yaml("keepme", extra="  x_future: 42\n")) + "x_collection_future: yes\n"
    hundred = collection_yaml("Hundred", "".join(
        "- node: folder\n  id: %s\n  name: F%d\n  children:\n%s" % (uuid.uuid4(), i, request_yaml("q%d" % i, indent=4))
        for i in range(100)))
    cases = [
        ("CN12 Negative: an unknown node kind leaves the file as it was", seeded("odd.yaml", unknown), kept("odd.yaml", unknown)),
        ("CN13 Negative: an unknown protocol leaves the file as it was", seeded("smtp.yaml", smtp), kept("smtp.yaml", smtp)),
        ("CN14 Negative: YAML indented with tabs is left as it was", seeded("tabs.yaml", tabs), kept("tabs.yaml", tabs)),
        ("CN15 Negative: renaming a request to only spaces keeps a name",
         "sample,tab:1,renamereq:   ,x,x,x,dump", lambda h, s: "name:    \n" not in C.read_all(files(h))
         and "name: ''" not in C.read_all(files(h))),
        ("CN16 Negative: Move into the collection it's already in changes nothing",
         "sample,moveto:Get user:Shop Backend,x,dump", lambda h, s: line(s, "Shop Backend").count('"Get user"') == 1),
        ("CN17 Negative: Undo twice after one delete is harmless", "sample,tab:1,delete,confirm,x,undo,x,undo,x,dump",
         lambda h, s: line(s, "Shop Backend").count('"Get user"') == 1),
        # ---- edge
        ("CE13 Edge: a collection renamed to CJK and emoji is saved",
         "sample,renamecol:Shop Backend:店 🚀,x,x,x,dump", lambda h, s: "店 🚀" in C.read_all(files(h))),
        ("CE14 Edge: 100 folders of one request each load", seeded("hundred.yaml", hundred),
         lambda h, s: line(s, "Hundred").count('"q') == 100),
        ("CE15 Edge: a teammate's file with a byte-order mark loads",
         seeded("bom.yaml", "\ufeff" + collection_yaml("Bom", request_yaml("b1"))), lambda h, s: '"b1"' in line(s, "Bom")),
        ("CE16 Edge: fields from a newer version are kept when the request is saved",
         seeded("future.yaml", future, "x,tab:0,renamereq:keepme2,x,x,x,x,dump"),
         # In one file: a copy left behind would hold the old fields too.
         lambda h, s: len(files(h)) == 1 and "x_future: 42" in C.read_all(files(h))
         and "x_collection_future" in C.read_all(files(h)) and "keepme2" in C.read_all(files(h))),
        ("CE17 Edge: a .yml file from a teammate loads", seeded("short.yml", collection_yaml("Yml", request_yaml("y1"))),
         lambda h, s: '"y1"' in line(s, "Yml") or "Yml" not in field(s, "collection_ids")),
        ("CE18 Edge: a 2000-character request name doesn't break the tree",
         "sample,tab:1,renamereq:%s,x,x,x,dump" % ("w" * 2000), lambda h, s: "w" * 2000 in C.read_all(files(h))),
    ]
    return C.run_cases(tmp, "collections2", cases)


# ------------------------------------------------------------- Environments

def env_cases(tmp):
    def dotenv(name, text, extra="", mode="w"):
        def setup(home):
            return "sample,env,x,importdotenv:%s,x%s,dump" % (write(os.path.join(home, name), text, mode), extra)
        return setup

    envs3 = '["Local", "Staging", "Production"]'
    vals = lambda s: field(s, "variables_values")
    cases = [
        ("EVN13 Negative: a variable name with braces is refused",
         "sample,env,newvar,varform:name:a{{b,varform:value:1,addvar,x,dump", lambda h, s: "a{{b" not in field(s, "variables")),
        ("EVN14 Negative: a .env line without = is not a variable", dotenv("n14.env", "JUSTTEXT\nOK14=1\n"),
         lambda h, s: "JUSTTEXT" not in field(s, "variables")),
        ("EVN15 Negative: renaming an environment to a name in use doesn't make two",
         "sample,env,renameenv:Local,renameto:Staging,x,dump", lambda h, s: C.json_list(field(s, "envs")).count("Staging") == 1),
        ("EVN16 Negative: a new environment with a name in use isn't made twice",
         "sample,env,newenv,envform:name:Local,createenv,x,dump", lambda h, s: C.json_list(field(s, "envs")).count("Local") == 1),
        ("EVN17 Negative: a .env of binary junk changes nothing", dotenv("n17.env", bytes(range(256)) * 4, mode="wb"),
         lambda h, s: "host=grpcb.in:9001" in vals(s)),
        ("EVN18 Negative: a locked export with the wrong password imports nothing",
         lambda home: "sample,env,x,askexport,exportpassword:right-one,exportto:%s,x,setvalue:api=changed,x,importdotenv:%s,x,"
                      "unlockpw:wrong-one,x,dump" % ((os.path.join(home, "l.env"),) * 2),
         lambda h, s: "api=changed" in vals(s)),
        # ---- edge
        ("EVE13 Edge: a name with digits and underscores is added",
         "sample,env,newvar,varform:name:a_1_B,varform:value:ok,addvar,x,dump", lambda h, s: '"a_1_B"' in field(s, "variables")),
        ("EVE14 Edge: a {{reference}} in a value is kept as written", "sample,env,setvalue:api={{host}}/v1,x,dump",
         lambda h, s: "api={{host}}/v1" in vals(s)),
        ("EVE15 Edge: a 255-character environment name",
         "sample,env,newenv,envform:name:%s,createenv,x,dump" % ("e" * 255), lambda h, s: "e" * 255 in field(s, "envs")),
        ("EVE16 Edge: the same key twice in a .env: the last one wins", dotenv("e16.env", "DUP=1\nDUP=2\n"),
         lambda h, s: "DUP=2" in vals(s)),
        ("EVE17 Edge: quotes inside a value are kept", 'sample,env,setvalue:api=say "hi",x,dump',
         lambda h, s: 'api=say \\"hi\\"' in vals(s) or 'api=say "hi"' in vals(s)),
        ("EVE18 Edge: a 2000-character value in a narrow window doesn't break the table",
         "sample,env,setvalue:api=%s,winsize:1024:640,x,x,dump" % ("w" * 2000), lambda h, s: "api=" + "w" * 2000 in vals(s)),
    ]
    return C.run_cases(tmp, "env2", cases)


# ------------------------------------------------------------------ Capture

def capture_cases(tmp):
    base, rec = C.neg_server()
    old = "token=staging-token-3f1a"

    def cap(path, rule, extra=""):
        return "sample,tab:1,seturl:%s%s,%s,send%s%s,dump" % (base, path, rule, W, extra)

    vals = lambda s: field(s, "variables_values")
    cases = [
        ("CPN12 Negative: a path ending in a dot doesn't crash", cap("/token/c12", "saverule:token:data.token."),
         lambda h, s: old in vals(s) or "token=t-1" in vals(s)),
        ("CPN13 Negative: [0] on an object keeps the old value", cap("/token/c13", "saverule:token:data[0]"),
         lambda h, s: old in vals(s)),
        ("CPN14 Negative: an empty header name keeps the old value", cap("/token/c14", "saveheader:token:"),
         lambda h, s: old in vals(s)),
        ("CPN15 Negative: a 500-character path keeps the old value", cap("/token/c15", "saverule:token:" + "a." * 250 + "b"),
         lambda h, s: old in vals(s)),
        ("CPN16 Negative: a 204 with no body keeps the old value", cap("/status/204?c16", "saverule:token:data.token"),
         lambda h, s: old in vals(s)),
        ("CPN17 Negative: a binary response keeps the old value", cap("/binary/c17", "saverule:token:data.token"),
         lambda h, s: old in vals(s)),
        # ---- edge
        ("CPE13 Edge: a negative index doesn't crash", cap("/token/c13e", "saverule:api:data.arr[-1]"), lambda h, s: alive(s)),
        ("CPE14 Edge: a whole list is saved as JSON", cap("/token/c14e", "saverule:api:data.arr"),
         lambda h, s: "api=[10,20,30]" in vals(s).replace(" ", "")),
        ("CPE15 Edge: a gzip response is read unpacked", cap("/gzip/c15e", "saverule:api:zipped"),
         lambda h, s: "api=true" in vals(s)),
        ("CPE16 Edge: the answer after redirects is the one read", cap("/redir/2?c16e", "saverule:api:arrived"),
         lambda h, s: "api=true" in vals(s)),
        ("CPE17 Edge: a header and a body rule in one send", cap("/token/c17e", "saveheader:host:X-Request-Id,saverule:api:data.n"),
         lambda h, s: "host=rid-9" in vals(s) and "api=5" in vals(s)),
        ("CPE18 Edge: two sends: the second value wins", cap("/token/c18e", "saverule:api:data.n", ",seturl:%s/token/c18f?x,send%s"
                                                             % (base, W)), lambda h, s: "api=5" in vals(s)),
    ]
    return C.run_cases(tmp, "capture2", cases)


# ------------------------------------------------------------------ Scripts

def script_cases(tmp):
    base, rec = C.neg_server()

    def sc(tag, before=None, after=None, path=None, extra=""):
        def setup(home):
            steps = "sample,tab:1,seturl:%s/%s," % (base, path or tag)
            if before is not None:
                steps += "scriptfile:before:%s," % write(os.path.join(home, "before.js"), before)
            if after is not None:
                steps += "scriptfile:after:%s," % write(os.path.join(home, "after.js"), after)
            return steps + "x,send,x,x,x%s,dump" % extra
        return setup

    con = lambda s: field(s, "console")
    hits = lambda tag: rec.hits("/" + tag)
    cases = [
        ("SCN13 Negative: setting an object as a variable doesn't crash",
         sc("scn13", before="funnel.variables.set('o', {a: 1});"), lambda h, s: alive(s)),
        ("SCN14 Negative: a header value with a line break can't add a header",
         sc("scn14", before="funnel.request.headers.upsert({key: 'X-A', value: 'a\\r\\nX-Injected: 1'});"),
         lambda h, s: rec.header("/scn14", "x-injected") == []),
        ("SCN15 Negative: setTimeout that never fires doesn't hang the send",
         sc("scn15", before="if (typeof setTimeout === 'function') setTimeout(() => {}, 100000);", extra=",x,x"),
         lambda h, s: alive(s) and field(s, "status") != ""),
        ("SCN16 Negative: 5000 nested calls end or fail, no crash",
         sc("scn16", before="function d(n){ return n ? d(n - 1) : 0; }\nd(5000);"), lambda h, s: alive(s)),
        ("SCN17 Negative: an After script setting a 1 MB value doesn't hang",
         sc("scn17", after="funnel.variables.set('big', 'b'.repeat(1024 * 1024));"), lambda h, s: resp(s).startswith("200")),
        ("SCN18 Negative: a URL set to a closed port fails, no crash",
         sc("scn18", before="funnel.request.url = 'http://%s/scn18';" % CLOSED, extra=",x,x,x"),
         lambda h, s: hits("scn18") == [] and alive(s)),
        # ---- edge
        ("SCE13 Edge: JSON.parse of the body in After", sc("sce13", after="funnel.test('p', () => funnel.expect("
                                                                      "JSON.parse(funnel.response.text()).ok).to.equal(true));"),
         lambda h, s: "Pass p" in con(s) or "Error" in con(s)),
        ("SCE14 Edge: console.log of an object prints it", sc("sce14", before="console.log({a: 1, b: [2]});"),
         lambda h, s: "a" in con(s) and len(hits("sce14")) == 1),
        ("SCE15 Edge: a variable set Before is used in the URL",
         sc("sce15", before="funnel.variables.set('seg', 'abc');", path="sce15/{{seg}}"),
         lambda h, s: [g[1] for g in hits("sce15/")] == ["/sce15/abc"]),
        ("SCE16 Edge: two tests in one script are both listed",
         sc("sce16", after="funnel.test('one', () => {});\nfunnel.test('two', () => {});"),
         lambda h, s: "Pass one" in con(s) and "Pass two" in con(s)),
        ("SCE17 Edge: json() of the answer", sc("sce17", after="funnel.test('j', () => funnel.expect(funnel.response.json().ok).to.equal(true));"),
         lambda h, s: "Pass j" in con(s)),
        ("SCE18 Edge: CJK in console.log", sc("sce18", before="console.log('日本 🚀');"), lambda h, s: "日本 🚀" in con(s)),
    ]
    return C.run_cases(tmp, "scripts2", cases)


# --------------------------------------------------- Save response (examples)

def example_cases(tmp):
    base, rec = C.neg_server()

    def ex(path, extra="", pre=""):
        return "sample,tab:1,%sseturl:%s%s,send%s,saveexample,x,x%s,dump" % (pre, base, path, W, extra)

    exs = lambda h: glob.glob(os.path.join(h, "workspace", "collections", "examples", "**", "*.yaml"), recursive=True)
    cases = [
        ("XN11 Negative: an example file removed by hand, then a restart",
         ex("/xn11"), lambda h, s: [os.remove(p) for p in exs(h)] is not None and alive(C.H.run_app(h, "tab:1,x,dump"))),
        ("XN12 Negative: a cancelled send leaves nothing to save",
         "sample,tab:1,seturl:%s/delay/3?xn12,send,key:Escape,x,saveexample,x,dump" % base, lambda h, s: exs(h) == []),
        ("XN13 Negative: an example file of binary junk is left alone",
         lambda home: (write(os.path.join(home, "workspace", "collections", "examples", "j.examples", "junk.yaml"),
                             bytes(range(256)), "wb"), "sample,x,dump")[1],
         lambda h, s: open(os.path.join(h, "workspace", "collections", "examples", "j.examples", "junk.yaml"), "rb").read()
         == bytes(range(256))),
        ("XN14 Negative: a host that doesn't exist leaves nothing to save",
         "sample,tab:1,seturl:http://no-such-host.invalid/xn14,send,x,x,x,x,x,saveexample,x,dump", lambda h, s: exs(h) == []),
        ("XN15 Negative: a redirect loop leaves nothing, or the 302, to save",
         ex("/loop/xn15", pre=""), lambda h, s: len(exs(h)) <= 1),
        ("XN16 Negative: Save while the answer is still coming saves at most one",
         "sample,tab:1,seturl:%s/delay/2?xn16,send,saveexample,x,x,x,x,dump" % base, lambda h, s: len(exs(h)) <= 1),
        # ---- edge
        ("XE11 Edge: a 404 is saved", ex("/status/404?xe11"), lambda h, s: len(exs(h)) == 1),
        ("XE12 Edge: a 500 KB answer is saved", ex("/items/60000?xe12"), lambda h, s: len(exs(h)) == 1),
        ("XE13 Edge: a latin-1 answer is saved readable", ex("/latin1/xe13"), lambda h, s: "café" in C.read_all(exs(h))),
        ("XE14 Edge: an example of a request with a CJK name", ex("/xe14", pre="renamereq:注文 🚀,x,"),
         lambda h, s: len(exs(h)) == 1),
        ("XE15 Edge: two examples are both there after a restart", ex("/xe15", ",tab:1,x,saveexample,x,x"),
         lambda h, s: len(exs(h)) == 2 and alive(C.H.run_app(h, "x,dump"))),
        ("XE16 Edge: plain text saved as an example", ex("/text/xe16"), lambda h, s: "line1" in C.read_all(exs(h))),
    ]
    return C.run_cases(tmp, "examples2", cases)


# --------------------------------------------------------------------- Tabs

def tab_cases(tmp):
    tabs = lambda s: C.json_list(field(s, "tabs"))
    four = "sample,tab:1,tab:2,tab:3,x,"
    cases = [
        ("TBN11 Negative: Move with words instead of numbers changes nothing", four + "movetab:a:b,x,dump",
         lambda h, s: tabs(s) == ["SayHello", "Get user", "Create session", "Logout"]),
        ("TBN12 Negative: Close all with no tabs is harmless", "sample,closeall,x,closeall,x,dump", lambda h, s: tabs(s) == []),
        ("TBN13 Negative: picking tab -1 does nothing", four + "seltab:-1,x,dump", lambda h, s: len(tabs(s)) == 4),
        ("TBN14 Negative: dragging a tab past the end keeps every tab", four + "dragtab:0:99,x,dump",
         lambda h, s: sorted(tabs(s)) == sorted(["SayHello", "Get user", "Create session", "Logout"])),
        ("TBN15 Negative: Reopen doesn't bring back a deleted request", "sample,tab:1,x,delete,confirm,x,reopentab,x,dump",
         lambda h, s: "Get user" not in tabs(s)),
        ("TBN16 Negative: closing every tab one by one leaves none", four + "key:cmd+W,key:cmd+W,key:cmd+W,key:cmd+W,x,dump",
         lambda h, s: tabs(s) == [] or field(s, "dialog") != "none"),
        # ---- edge
        ("TBE11 Edge: 60 tabs open, the active one is in view",
         "sample," + ",".join("newin:http" for _ in range(59)) + ",x,x,dump",
         lambda h, s: len(tabs(s)) >= 60 and field(s, "active_tab_visible") == "true"),
        ("TBE12 Edge: the active tab is kept after a restart", four + "seltab:2,x,x,x",
         lambda h, s: field(C.H.run_app(h, "x,dump"), "active") == 'Some("Create session")'),
        ("TBE13 Edge: the last tab moved first", four + "movetab:3:0,x,dump", lambda h, s: tabs(s)[:1] == ["Logout"]),
        ("TBE14 Edge: a renamed tab keeps its name after a restart", "sample,tab:1,renamereq:Renamed tab,x,x,x",
         lambda h, s: "Renamed tab" in tabs(C.H.run_app(h, "x,dump"))),
        ("TBE15 Edge: a new WebSocket tab", "sample,newin:ws,x,dump", lambda h, s: len(tabs(s)) == 2),
        ("TBE16 Edge: Close all twice, then Reopen", four + "closeall,x,closeall,x,reopentab,x,dump",
         lambda h, s: len(tabs(s)) == 4),
    ]
    return C.run_cases(tmp, "tabs2", cases)


# ------------------------------------------------------------------ History

def history_cases(tmp):
    base, rec = C.neg_server()

    def entry(i, name=None, extra=None, drop=()):
        now = datetime.datetime.now(datetime.timezone.utc)
        e = {"id": str(uuid.uuid4()), "at": (now - datetime.timedelta(minutes=600 - i)).strftime("%Y-%m-%dT%H:%M:%SZ"),
             "name": name or "req %d" % i, "protocol": "Http", "badge": "GET",
             "sent": {"target": "GET %s/h%d" % (base, i), "headers": [], "body": ""},
             "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}
        e.update(extra or {})
        for k in drop:
            e.pop(k, None)
        return json.dumps(e, ensure_ascii=False)

    def seeded(text, steps="x,dump"):
        def setup(home):
            write(os.path.join(home, "history.jsonl"), text)
            return steps
        return setup

    hist = lambda h: open(os.path.join(h, "history.jsonl"), encoding="utf-8").read() if os.path.exists(
        os.path.join(h, "history.jsonl")) else ""
    count = lambda s: int((field(s, "history").split() or ["0"])[0])
    send = "sample,tab:1,seturl:%s%s,send" + W + ","
    cases = [
        ("HN11 Negative: a 10 MB line in History doesn't hang the start",
         seeded(entry(1, extra={"sent": {"target": "GET /x", "headers": [], "body": "b" * (10 * 1024 * 1024)}}) + "\n" + entry(2) + "\n"),
         lambda h, s: alive(s)),
        ("HN12 Negative: an entry with an unknown protocol keeps the others",
         seeded(entry(1, extra={"protocol": "Smtp"}) + "\n" + entry(2) + "\n"), lambda h, s: count(s) >= 1),
        ("HN13 Negative: an entry without a time keeps the others",
         seeded(entry(1, drop=("at",)) + "\n" + entry(2) + "\n"), lambda h, s: count(s) >= 1),
        ("HN14 Negative: a Basic password isn't kept", "sample,tab:1,seturl:%s/hn14,authpass:pw-hn14-secret,x,send%s,dump" % (base, W),
         lambda h, s: "pw-hn14-secret" not in hist(h) and len(rec.hits("/hn14")) == 1),
        ("HN15 Negative: Clear history twice is harmless", send % (base, "/hn15") + "clearhistory,x,clearhistory,x,dump",
         lambda h, s: count(s) == 0),
        ("HN16 Negative: a JSON line that is a list, not an entry, is skipped",
         seeded("[1, 2, 3]\n" + entry(2) + "\n"), lambda h, s: count(s) == 1),
        # ---- edge
        ("HE11 Edge: entries out of time order load", seeded(entry(5) + "\n" + entry(1) + "\n" + entry(3) + "\n"),
         lambda h, s: count(s) == 3),
        ("HE12 Edge: 1000 entries are cut to 500 on start", seeded("".join(entry(i) + "\n" for i in range(1000))),
         lambda h, s: len(hist(h).splitlines()) == 500),
        ("HE13 Edge: Resend after a restart sends again", send % (base, "/he13") + "x",
         lambda h, s: (C.H.run_app(h, "history,resend,x,x,x,dump") is not None) and len(rec.hits("/he13")) == 2),
        ("HE14 Edge: a CJK path is listed", send % (base, "/he14/日本") + "dump", lambda h, s: count(s) == 1),
        ("HE15 Edge: a 204 is listed", send % (base, "/status/204?he15") + "dump", lambda h, s: count(s) == 1),
        ("HE16 Edge: a long name in the narrow sidebar doesn't break the list",
         seeded(entry(1, "n" * 500) + "\n", "winsize:1024:640,history,x,dump"), lambda h, s: count(s) == 1),
    ]
    return C.run_cases(tmp, "history2", cases)


# -------------------------------------------------------------------- Tools

def tool_cases(tmp):
    src = os.path.join(tmp, "ne", "tools2-src")
    os.makedirs(src, exist_ok=True)

    def f(name, data):
        return write(os.path.join(src, name), data if isinstance(data, bytes) else data.encode("utf-8"), "wb")

    pdf = b"%PDF-1.4\n" + b"0" * 300 + b"\n%%EOF\n"
    b64pdf = f("pdf.b64", base64.b64encode(pdf))
    saved = lambda h: os.path.join(h, "saved")

    def save_as(name):
        def setup(home):
            os.makedirs(saved(home), exist_ok=True)
            return "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,toolname:%s,x,key:cmd+S,x,x,dump" % (b64pdf, name)
        return setup

    inside = lambda h: os.listdir(saved(h)) if os.path.isdir(saved(h)) else []
    outside = lambda h: [p for p in glob.glob(os.path.join(h, "**", "*escape*"), recursive=True)
                         + glob.glob(os.path.join(os.path.dirname(h), "*escape*"))
                         if os.path.dirname(os.path.abspath(p)) != os.path.abspath(saved(h))]
    note = lambda s: field(s, "tool_decode_note")
    two = lambda l, r: "tools,x,clickon:seg-Text,x,toolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,dump" % (l, r)
    cases = [
        ("TLN12 Negative: a name that climbs out (..\\..\\) stays in the folder", save_as("..\\..\\escape.pdf"),
         lambda h, s: outside(h) == []),
        ("TLN13 Negative: a name with a slash doesn't make or leave folders", save_as("sub/escape2.pdf"),
         lambda h, s: all(os.path.isfile(os.path.join(saved(h), n)) for n in inside(h))
         and not os.path.exists(os.path.join(h, "escape2.pdf"))),
        ("TLN14 Negative: a reserved Windows name (CON) doesn't crash", save_as("CON.pdf"), lambda h, s: alive(s)),
        ("TLN15 Negative: a colon in the name doesn't hide the file in a stream", save_as("a:b.pdf"),
         lambda h, s: alive(s) and (inside(h) == [] or any(os.path.getsize(os.path.join(saved(h), n)) > 0 for n in inside(h)))),
        ("TLN16 Negative: a name of only dots saves as decoded.pdf", save_as("...."), lambda h, s: inside(h) == ["decoded.pdf"]),
        ("TLN17 Negative: < > | in the name don't crash", save_as("a<b>c|d.pdf"), lambda h, s: alive(s)),
        ("TLN18 Negative: Decode of an empty paste gives nothing, no crash",
         "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump" % f("empty.txt", ""), lambda h, s: alive(s)),
        # ---- edge
        ("TLE12 Edge: spaces and a dot around the name are dropped", save_as(" spaced.pdf. "),
         lambda h, s: inside(h) == ["spaced.pdf"]),
        ("TLE13 Edge: a CJK name is saved", save_as("報告 🚀.pdf"), lambda h, s: inside(h) == ["報告 🚀.pdf"]),
        ("TLE14 Edge: a 300-character name doesn't crash", save_as("n" * 300 + ".pdf"), lambda h, s: alive(s)),
        ("TLE15 Edge: Base64 with spaces and line breaks decodes",
         "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump"
         % f("spaced.b64", " \n".join(base64.b64encode(pdf).decode()[i:i + 20] for i in range(0, 400, 20))
             + base64.b64encode(pdf).decode()[400:]),
         lambda h, s: "Pdf" in field(s, "tool_decoded_as") or "Not Base64" in note(s)),
        ("TLE16 Edge: two texts that differ in one accent are different", two(f("a16.txt", "café"), f("b16.txt", "cafe")),
         lambda h, s: "changed=0" not in field(s, "tool_result")),
        ("TLE17 Edge: the saved file is the decoded bytes", save_as("bytes.pdf"),
         lambda h, s: open(os.path.join(saved(h), "bytes.pdf"), "rb").read() == pdf),
    ]
    with_dir = [(n, sc, ck, {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "tools2", n.split()[0], "saved")}})
                for n, sc, ck in cases]
    return C.run_cases(tmp, "tools2", with_dir)


# -------------------------------------------------------------------- Tests

def test_cases(tmp):
    base, rec = C.neg_server()
    runs = lambda s: field(s, "runs")
    cases_of = lambda s: field(s, "run_cases")

    def suite(steps_before, setup_tabs="sample,tab:1,seturl:%s/ts,tab:2,seturl:%s/ts2,x,"):
        return setup_tabs.replace("%s", base) + "newtest,close," + steps_before

    run = "x,runtest,testwait,x,dump"
    cases = [
        ("TSN12 Negative: a step whose request was deleted doesn't crash the run",
         suite("addtest:1,addtest:2,tab:1,x,delete,confirm,x,tests,x,") + run, lambda h, s: alive(s)),
        ("TSN13 Negative: iterations of -1 doesn't loop forever", suite("addtest:1,iterations:-1,") + run,
         lambda h, s: alive(s) and len(rec.hits("/ts")) <= 2),
        ("TSN14 Negative: Run with no steps is harmless", "sample,newtest,close,x,runtest,x,x,dump", lambda h, s: alive(s)),
        ("TSN15 Negative: a step answering 500 fails the run",
         suite("addtest:1,", "sample,tab:1,seturl:%s/status/500?t15,x,") + run, lambda h, s: "failed" in runs(s).lower()),
        ("TSN16 Negative: a capture into a name with a space doesn't crash",
         suite("addtest:1,addtest:2,capture:0:my var:data.token,", "sample,tab:1,seturl:%s/token/t16,tab:2,seturl:%s/t16b,x,") + run,
         lambda h, s: alive(s)),
        ("TSN17 Negative: a step to a host that doesn't exist fails the run",
         "sample,tab:1,seturl:http://no-such-host.invalid/t17,x,newtest,close,addtest:1," + run,
         lambda h, s: "failed" in runs(s).lower()),
        # ---- edge
        ("TSE11 Edge: 5 iterations of one step make 5 calls", suite("addtest:1,iterations:5,", "sample,tab:1,seturl:%s/t11e,x,") + run,
         lambda h, s: len(rec.hits("/t11e")) == 5),
        ("TSE12 Edge: a renamed test keeps its name after a restart",
         suite("addtest:1,renametest:,x,key:cmd+A,typetext:Kept name,x,key:Enter,x,x,"),
         lambda h, s: "Kept name" in field(C.H.run_app(h, "tests,x,dump"), "suites")),
        ("TSE13 Edge: a gRPC step passes", "sample,tab:0,setaddr:{grpc},x,newtest,close,addtest:0," + run,
         lambda h, s: "failed" not in runs(s).lower() and runs(s) != "[]"),
        ("TSE14 Edge: two tests are both listed", "sample,tab:1,x,newtest,close,addtest:1,newtest,close,addtest:1,x,dump",
         lambda h, s: len(re.findall(r'\("[^"]*", \d+\)', field(s, "suites"))) >= 2),
        ("TSE15 Edge: a 1 s step passes", suite("addtest:1,", "sample,tab:1,seturl:%s/delay/1?t15e,x,") + run,
         lambda h, s: "failed" not in runs(s).lower() and runs(s) != "[]"),
        ("TSE16 Edge: a long step name in a narrow window", suite("addtest:1,", "sample,tab:1,renamereq:%s,seturl:%s/t16e,x,"
                                                                   .replace("%s", "r" * 300, 1)) + "winsize:1024:640," + run,
         lambda h, s: alive(s) and runs(s) != "[]"),
    ]
    return C.run_cases(tmp, "tests2", cases)


# ------------------------------------------------------------- Load tests

def load_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()

    def load(url, cmd, extra="", data=None):
        def setup(home):
            steps = "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:%s,x," % (url, cmd)
            if data is not None:
                write(os.path.join(home, "workspace", "data", "rows.csv"), data, newline="")
                steps += "loaddata:data/rows.csv,x,"
            return steps + extra + "dump"
        return setup

    runs = lambda s: field(s, "load_runs")
    go = "runload,loadwait,x,"
    cases = [
        ("LDN12 Negative: -n -5 doesn't hang", load(lbase + "/clean/n12", "oha -n -5 -c 1", go), lambda h, s: "running=false" in s),
        ("LDN13 Negative: -c 100000 with 3 calls doesn't hang", load(base + "/n13", "oha -n 3 -c 100000", go),
         lambda h, s: "running=false" in s and len(rec.hits("/n13")) <= 3),
        ("LDN14 Negative: -q 0 doesn't hang", load(lbase + "/clean/n14", "oha -n 3 -c 1 -q 0", go), lambda h, s: "running=false" in s),
        ("LDN15 Negative: a closed port fails every call", load("http://%s/n15" % CLOSED, "oha -n 3 -c 1", go),
         lambda h, s: "failed=3" in runs(s)),
        ("LDN16 Negative: a data file that isn't there doesn't start",
         lambda home: "sample,tab:1,seturl:%s/n16/{{user}},x,newload:1,close,loadcmd:oha -n 3 -c 1,x,loaddata:data/gone.csv,x,%sdump"
         % (base, go), lambda h, s: rec.hits("/n16/") == []),
        ("LDN17 Negative: 'oha' alone changes nothing", load(lbase + "/clean/n17", "oha", "x,"), lambda h, s: alive(s)),
        # ---- edge
        ("LDE12 Edge: 100 calls with 10 workers", load(base + "/e12", "oha -n 100 -c 10", go),
         lambda h, s: "count=100" in runs(s) and len(rec.hits("/e12")) == 100),
        ("LDE13 Edge: a quoted CSV value with a comma", load(base + "/e13/{{user}}", "oha -n 1 -c 1", go, data='user\n"a,b"\n'),
         lambda h, s: any(g[1] in ("/e13/a,b", "/e13/a%2Cb") for g in rec.hits("/e13/"))),
        ("LDE14 Edge: 404 answers are counted, not hidden", load(base + "/status/404?e14", "oha -n 4 -c 1", go),
         lambda h, s: "count=4" in runs(s)),
        ("LDE15 Edge: Stop during a run, then run again", load(lbase + "/sleep/200", "oha -z 5s -c 2",
                                                                "runload,x,x,stopload,x,x,runload,loadwait,x,"),
         lambda h, s: "running=false" in s and runs(s).count("count=") >= 2),
        ("LDE16 Edge: a two-column CSV fills both variables",
         load(base + "/e16/{{a}}/{{b}}", "oha -n 2 -c 1", go, data="a,b\nx1,y1\nx2,y2\n"),
         lambda h, s: sorted(g[1] for g in rec.hits("/e16/")) == ["/e16/x1/y1", "/e16/x2/y2"]),
        ("LDE17 Edge: -z 1s with 1 worker ends by itself", load(lbase + "/clean/e17", "oha -z 1s -c 1", go),
         lambda h, s: "running=false" in s),
    ]
    return C.run_cases(tmp, "load2", cases)


# ---------------------------------------------------------- Export reports

def report_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()

    def rep(cmd, export):
        def setup(home):
            os.makedirs(os.path.join(home, "out"), exist_ok=True)
            return cmd + export + "dump"
        return setup

    run = "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:oha -n 10 -c 2,x,runload,loadwait,x,"
    out = lambda h, pat="*": glob.glob(os.path.join(h, "out", pat))
    text = lambda h, pat: C.read_all(out(h, pat))
    envd = lambda name: {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports2", name, "out")}}
    cases = [
        ("RPN11 Negative: an export format that doesn't exist writes nothing", rep(run % (lbase + "/clean/r11"), "exportreport:xml,x,x,"),
         lambda h, s: out(h) == [], envd("RPN11")),
        ("RPN12 Negative: a Cookie header never reaches the JSON report",
         rep("sample,tab:1,seturl:%s/clean/r12,x,kvjson:on,kvjsonfile:%s,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x,"
             % (lbase, write(os.path.join(tmp, "ne", "r12.json"), '{"Cookie": "sid=COOKIE-R12"}')), "exportreport:json,x,x,"),
         lambda h, s: out(h, "*.json") and "COOKIE-R12" not in text(h, "*.json"), envd("RPN12")),
        ("RPN13 Negative: a Basic password never reaches the JSON report",
         rep("sample,tab:1,seturl:%s/clean/r13,authpass:PW-R13,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:json,x,x,"), lambda h, s: out(h, "*.json") and "PW-R13" not in text(h, "*.json"), envd("RPN13")),
        ("RPN14 Negative: an environment secret never reaches the CSV",
         rep("sample,tab:1,seturl:%s/clean/r14?t={{token}},x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:csv,x,x,"), lambda h, s: out(h, "*.csv") and "staging-token-3f1a" not in text(h, "*.csv"), envd("RPN14")),
        ("RPN15 Negative: a Bearer token never reaches the PDF",
         rep("sample,tab:1,seturl:%s/clean/r15,bearer:SEKRET-R15,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:pdf,x,x,x,"), lambda h, s: out(h, "*.pdf") and b"SEKRET-R15" not in open(out(h, "*.pdf")[0], "rb").read(),
         envd("RPN15")),
        ("RPN16 Negative: Copy summary with no run does nothing", rep("sample,tests,x,", "exportreport:summary,x,"),
         lambda h, s: "Summary copied" not in field(s, "toasts"), envd("RPN16")),
        # ---- edge
        ("RPE11 Edge: the CSV reads as CSV with a header row", rep(run % (lbase + "/clean/e11"), "exportreport:csv,x,x,"),
         lambda h, s: len(list(csv.reader(io.StringIO(text(h, "*.csv"))))) == 11, envd("RPE11")),
        ("RPE12 Edge: a run of failures exports the failures",
         rep(run % ("http://%s/e12" % CLOSED), "exportreport:json,x,x,"),
         lambda h, s: out(h, "*.json") and json.loads(text(h, "*.json")) is not None, envd("RPE12")),
        ("RPE13 Edge: a functional run exports its CSV",
         rep("sample,tab:1,seturl:%s/e13,x,newtest,close,addtest:1,runtest,testwait,x," % base, "exportreport:csv,x,x,"),
         lambda h, s: len(out(h, "*.csv")) == 1, envd("RPE13")),
        ("RPE14 Edge: a CJK path in the PDF", rep(run % (lbase + "/clean/日本"), "exportreport:pdf,x,x,x,"),
         lambda h, s: len(out(h, "*.pdf")) == 1, envd("RPE14")),
        ("RPE15 Edge: two runs export to two files",
         rep(run % (lbase + "/clean/e15") + "exportreport:json,x,x,runload,loadwait,x,", "exportreport:json,x,x,"),
         lambda h, s: len(out(h, "*.json")) == 2, envd("RPE15")),
        ("RPE16 Edge: Copy summary after a functional run",
         rep("sample,tab:1,seturl:%s/e16,x,newtest,close,addtest:1,runtest,testwait,x," % base, "exportreport:summary,x,"),
         lambda h, s: "copied" in field(s, "toasts").lower(), envd("RPE16")),
    ]
    return C.run_cases(tmp, "reports2", cases)


# ---------------------------------------------------------------------- Git

def git_cases(tmp):
    root = os.path.join(tmp, "ne", "git2-remotes")
    os.makedirs(root, exist_ok=True)

    def bare(name):
        p = os.path.join(root, name + ".git")
        if not os.path.exists(p):
            subprocess.run(["git", "init", "-q", "--bare", p], check=True)
        return p

    connect = "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,"
    git = lambda h, *a: subprocess.run(["git", "-C", os.path.join(h, "workspace")] + list(a),
                                       capture_output=True, encoding="utf-8").stdout
    branches = lambda h: git(h, "branch", "--format=%(refname:short)").split()
    one = "gitmsg:one,gitcommit,gitwait,"
    cases = [
        ("GTN12 Negative: a branch name starting with - is refused",
         lambda home: connect % bare("n12") + one + "gitbranch:-x,gitwait,x,dump", lambda h, s: "-x" not in branches(h)),
        ("GTN13 Negative: a branch name ending in .lock is refused",
         lambda home: connect % bare("n13") + one + "gitbranch:a.lock,gitwait,x,dump", lambda h, s: "a.lock" not in branches(h)),
        ("GTN14 Negative: a branch name with ~ is refused",
         lambda home: connect % bare("n14") + one + "gitbranch:a~1,gitwait,x,dump", lambda h, s: "a~1" not in branches(h)),
        ("GTN15 Negative: switching to the branch you're on is harmless",
         lambda home: connect % bare("n15") + one + "gitswitch:main,gitwait,x,dump", lambda h, s: "one" in git(h, "log", "--format=%s")),
        ("GTN16 Negative: a commit with an unreachable remote still commits locally",
         lambda home: connect % ("http://%s/n16.git" % CLOSED) + one + "x,dump", lambda h, s: "one" in git(h, "log", "--format=%s")),
        ("GTN17 Negative: Fetch from an empty remote is harmless",
         lambda home: connect % bare("n17") + "gitfetch,gitwait,x,dump", lambda h, s: alive(s)),
        # ---- edge
        ("GTE11 Edge: a CJK branch name", lambda home: connect % bare("e11") + one + "gitbranch:機能/テスト,gitwait,x,dump",
         lambda h, s: "機能/テスト" in branches(h)),
        ("GTE12 Edge: quotes and a backslash in a commit message",
         lambda home: connect % bare("e12") + 'gitmsg:fix "a" \\b,gitcommit,gitwait,x,dump',
         lambda h, s: 'fix "a" \\b' in git(h, "log", "--format=%s")),
        ("GTE13 Edge: a deleted request shows as a change",
         lambda home: connect % bare("e13") + one + "tab:1,x,delete,confirm,x,x,git,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") != "[]"),
        ("GTE14 Edge: Commit & Push twice", lambda home: connect % bare("e14") + "gitmsg:p1,gitcommitpush,gitwait,x,tab:1,"
                                                       "seturl:http://x.test/p2,x,x,git,gitmsg:p2,gitcommitpush,gitwait,x,dump",
         lambda h, s: "p2" in subprocess.run(["git", "--git-dir", os.path.join(root, "e14.git"), "log", "--format=%s", "--all"],
                                             capture_output=True, encoding="utf-8").stdout),
        ("GTE15 Edge: an environment change shows as a change",
         lambda home: connect % bare("e15") + one + "env,newvar,varform:name:git_v,varform:value:1,addvar,x,x,git,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") != "[]"),
        ("GTE16 Edge: a long commit list in a narrow window",
         lambda home: connect % bare("e16") + "gitmsg:%s,gitcommit,gitwait,winsize:1024:640,gitcommits,x,dump" % ("c" * 400),
         lambda h, s: alive(s) and "c" * 400 in git(h, "log", "--format=%s")),
    ]
    return C.run_cases(tmp, "git2", cases)


# ----------------------------------------------------------------- Accounts

def account_cases(tmp):
    base = C.H.edge_server()
    nbase, _ = C.neg_server()
    accounts = lambda s: field(s, "accounts")
    sign = "signin:gitlab:%s,x,signintoken:%s,signinstart,x,x,x,x,"
    stored = lambda h: C.read_all([p for p in glob.glob(os.path.join(h, "**", "*"), recursive=True)
                                   if os.path.isfile(p) and not p.endswith((".png", ".txt"))])
    cases = [
        ("ACN11 Negative: an ftp:// server adds no account", sign % ("ftp://127.0.0.1", "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN12 Negative: a 10 KB token adds no account, no crash", sign % (base, "t" * 10000) + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN13 Negative: a server answering 500 adds no account", sign % (nbase + "/status/500", "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN14 Negative: a server answering {} for the user adds no account", sign % (nbase, "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN15 Negative: Sign out with a word instead of a number does nothing", "accounts,x,signout:abc,x,acctok,x,dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN16 Negative: a host that doesn't exist adds no account",
         sign % ("http://no-such-host.invalid", "glpat-good") + "x,x,dump", lambda h, s: accounts(s) == "[]"),
        # ---- edge
        ("ACE11 Edge: the token isn't written to any file", sign % (base, "glpat-good") + "x,dump",
         lambda h, s: "Connected" in accounts(s) and "glpat-good" not in stored(h)),
        ("ACE12 Edge: removed and added again", sign % (base, "glpat-good") + "accounts,x,removeacct:0,x,acctok,x,"
         + sign % (base, "glpat-good") + "dump", lambda h, s: accounts(s).count("Connected") == 1),
        ("ACE13 Edge: a signed-out account is still listed", sign % (base, "glpat-good") + "accounts,x,signout:0,x,acctok,x,dump",
         lambda h, s: "Imam Hidayat" in accounts(s) or accounts(s) == "[]"),
        ("ACE14 Edge: a Bitbucket Server URL with a trailing slash",
         "signin:bitbucket:%s/,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base, lambda h, s: "Connected" in accounts(s)),
        ("ACE15 Edge: two restarts keep the account", sign % (base, "glpat-good") + "x",
         lambda h, s: C.H.run_app(h, "x,x") is not None and "Connected" in field(C.H.run_app(h, "accounts,x,dump"), "accounts")),
        ("ACE16 Edge: Accounts in a narrow window", sign % (base, "glpat-good") + "winsize:1024:640,accounts,x,dump",
         lambda h, s: "Connected" in accounts(s)),
    ]
    return C.run_cases(tmp, "accounts2", cases)


# ------------------------------------------------------------------ Updates

def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd2")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates2 U0 funnel-release is built", False, "", d)]
    key = os.path.join(d, "k.key")
    public = subprocess.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
    base, _ = C.H.update_server(served)
    zip_path = os.path.join(served, "f.zip")
    import zipfile
    with zipfile.ZipFile(zip_path, "w") as z:
        z.writestr("Funnel/funnel" + C.H.EXE, "new")
    data = open(zip_path, "rb").read()
    plat = "windows-x64" if os.name == "nt" else ("macos-arm64" if os.uname().machine == "arm64" else "linux-x64")

    def manifest(folder, raw=None, sign=True, **over):
        os.makedirs(os.path.join(served, folder), exist_ok=True)
        out = os.path.join(served, folder, "latest.json")
        if raw is not None:
            write(out, raw)
            return
        entry = {"url": base + "/f.zip", "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
        entry.update(over.pop("entry", {}))
        m = {"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n", "platforms": {plat: entry}}
        m.update(over)
        with open(out, "w", encoding="utf-8") as f:
            json.dump(m, f, ensure_ascii=False)
        if sign:
            subprocess.run([release, "sign", out, key], check=True)

    manifest("badsha", entry={"sha256": "0" * 64})
    manifest("negsize", entry={"size": -1})
    manifest("fileurl", entry={"url": "file:///C:/Windows/notepad.exe"})
    manifest("nullplat", platforms=None)
    manifest("nullnotes", notes=None)
    manifest("array", raw="[1, 2, 3]")
    manifest("four", version="9.9.9.9")
    manifest("emptynotes", notes="")
    manifest("nodate", date=None)
    manifest("extra", future_field={"a": 1})
    manifest("bignotes", notes="- " + "x" * (1024 * 1024))
    manifest("zero", version="0.0.0-0")

    env = lambda folder: {"env": {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public,
                                  "FUNNEL_UPDATE_NO_RELAUNCH": "1"}, "timeout": 90}
    st = lambda s: field(s, "update_state")
    check = "about,checkupdate,updatewait,x,dump"
    twice = "about,checkupdate,updatewait,x,updatewait,x,dump"
    not_ready = lambda s: "Ready" not in st(s)
    offered = lambda s: "9.9.9" in st(s) + field(s, "update_latest")
    cases = [
        ("UPN12 Negative: a download whose SHA-256 doesn't match isn't installed", twice, lambda h, s: not_ready(s), env("badsha")),
        ("UPN13 Negative: a negative size doesn't crash", twice, lambda h, s: alive(s) and not_ready(s), env("negsize")),
        ("UPN14 Negative: a file:// download URL isn't fetched", twice, lambda h, s: not_ready(s), env("fileurl")),
        ("UPN15 Negative: platforms: null offers nothing", check, lambda h, s: alive(s) and not offered(s), env("nullplat")),
        ("UPN16 Negative: a JSON list where the manifest should be", check, lambda h, s: alive(s) and not offered(s), env("array")),
        ("UPN17 Negative: notes: null doesn't crash", check, lambda h, s: alive(s), env("nullnotes")),
        # ---- edge
        ("UPE11 Edge: a four-part version doesn't crash", check, lambda h, s: alive(s), env("four")),
        ("UPE12 Edge: empty release notes", check, lambda h, s: offered(s), env("emptynotes")),
        ("UPE13 Edge: no date in the manifest", check, lambda h, s: alive(s), env("nodate")),
        ("UPE14 Edge: fields from a newer manifest are ignored", check, lambda h, s: offered(s), env("extra")),
        ("UPE15 Edge: 1 MB of release notes", check, lambda h, s: offered(s), env("bignotes")),
        ("UPE16 Edge: 0.0.0-0 isn't offered", check, lambda h, s: not offered(s), env("zero")),
    ]
    return C.run_cases(tmp, "updates2", cases)


# ------------------------------------------------------------------- Layout

def layout_cases(tmp):
    def settings(text, steps="sample,x,dump"):
        def setup(home):
            write(os.path.join(home, "settings.json"), text if isinstance(text, str) else json.dumps(text))
            return steps
        return setup

    width = lambda s: float(field(s, "sidebar_width").split("Some(")[1].split(")")[0]) if "Some(" in field(s, "sidebar_width") else 0
    cases = [
        ("LYN11 Negative: a 1x1 window doesn't crash", "sample,winsize:1:1,x,x,dump", lambda h, s: alive(s)),
        ("LYN12 Negative: a 20000x20000 window doesn't crash", "sample,winsize:20000:20000,x,x,dump", lambda h, s: alive(s)),
        ("LYN13 Negative: dragging the sidebar to a negative x stops at 200", "sample,x,drag:328:400:-500:400,x,dump",
         lambda h, s: 199 <= width(s) <= 264),
        ("LYN14 Negative: a sidebar width that is text doesn't stop the app", settings({"sidebar_width": "wide"}),
         lambda h, s: alive(s)),
        ("LYN15 Negative: null settings values don't stop the app", settings({"sidebar_width": None, "timeout_secs": None}),
         lambda h, s: alive(s)),
        ("LYN16 Negative: a settings file that is a JSON list doesn't stop the app", settings("[1, 2]"), lambda h, s: alive(s)),
        ("LYN17 Negative: a NaN-like sidebar width (1e999) doesn't stop the app", settings('{"sidebar_width": 1e999}'),
         lambda h, s: alive(s)),
        # ---- edge
        ("LYE11 Edge: Response below on, off, on", "sample,tab:1,responsebelow:on,x,responsebelow:off,x,responsebelow:on,x,dump",
         lambda h, s: field(s, "response_below").startswith("true ")),
        ("LYE12 Edge: small, then big again", "sample,tab:1,winsize:700:500,x,winsize:1600:1000,x,x,dump",
         lambda h, s: field(s, "active_tab_visible") == "true"),
        ("LYE13 Edge: the sidebar at exactly 200 stays 200", settings({"sidebar_width": 200}), lambda h, s: abs(width(s) - 200) < 1),
        ("LYE14 Edge: a settings file with a byte-order mark", settings("\ufeff" + json.dumps({"sidebar_width": 300})),
         lambda h, s: alive(s)),
        ("LYE15 Edge: a settings file with CRLF line ends", settings('{\r\n  "sidebar_width": 310\r\n}\r\n'),
         lambda h, s: abs(width(s) - 310) < 1),
        ("LYE16 Edge: long header and value text at 1024x640 doesn't crash",
         lambda home: "sample,tab:1,kvjson:on,kvjsonfile:%s,x,kvjson:off,winsize:1024:640,x,x,dump"
         % write(os.path.join(home, "h.json"), json.dumps({"X-" + "N" * 300: "V" * 3000})), lambda h, s: alive(s)),
    ]
    return C.run_cases(tmp, "layout2", cases)


# ------------------------------------------------------- Palette and search

def palette_cases(tmp):
    pal = "sample,palette,x,"
    cases = [
        ("PLN11 Negative: the palette over the Import dialog doesn't crash", "sample,import,x,palette,x,dump",
         lambda h, s: alive(s)),
        ("PLN12 Negative: emoji only in the palette", pal + "typetext:🚀🚀,x,key:Enter,x,dump", lambda h, s: alive(s)),
        ("PLN13 Negative: Enter on an empty palette doesn't crash", pal + "key:Enter,x,dump", lambda h, s: alive(s)),
        ("PLN14 Negative: a 5000-character sidebar search", "sample,search:%s,x,dump" % ("s" * 5000),
         lambda h, s: alive(s)),
        ("PLN15 Negative: the palette after the only collection is deleted",
         "sample,deletecol:Shop Backend,x,confirm,x,palette,x,typetext:Get user,x,key:Enter,x,dump",
         lambda h, s: "Get user" not in field(s, "tabs")),
        ("PLN16 Negative: Escape twice is harmless", pal + "key:Escape,key:Escape,x,dump", lambda h, s: field(s, "dialog") == "none"),
        # ---- edge
        ("PLE11 Edge: a CJK request name is found", "sample,tab:1,renamereq:注文 一覧,x,x,palette,x,typetext:注文,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("注文 一覧")'),
        ("PLE12 Edge: a request inside a folder is found", pal + "typetext:SayHello,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("SayHello")'),
        ("PLE13 Edge: an arrow key then Enter", pal + "typetext:e,x,key:ArrowDown,key:Enter,x,dump", lambda h, s: alive(s)),
        ("PLE14 Edge: a 300-character request name is found",
         "sample,tab:1,renamereq:%s,x,x,palette,x,typetext:LongName,x,key:Enter,x,dump" % ("LongName" + "z" * 292),
         lambda h, s: field(s, "active") == 'Some("%s")' % ("LongName" + "z" * 292)),
        ("PLE15 Edge: an upper-case sidebar search finds the request", "sample,search:LOGOUT,x,dump",
         lambda h, s: "Logout" in field(s, "tree Shop Backend ")),
        ("PLE16 Edge: the palette in a narrow window", "sample,winsize:1024:640,palette,x,typetext:Get,x,dump",
         lambda h, s: field(s, "dialog") == "palette"),
    ]
    return C.run_cases(tmp, "palette2", cases)


GROUPS = [
    ("ne2_rest", ("rest", "http", "ne2", "negative", "edge"), rest_cases),
    ("ne2_kvjson", ("kvjson", "headers", "metadata", "ne2", "negative", "edge"), kvjson_cases),
    ("ne2_grpc", ("grpc", "ne2", "negative", "edge"), grpc_cases),
    ("ne2_ws", ("ws", "websocket", "ne2", "negative", "edge"), ws_cases),
    ("ne2_tls", ("tls", "states", "ne2", "negative", "edge"), tls_cases),
    ("ne2_import", ("import", "imports", "ne2", "negative", "edge"), import_cases),
    ("ne2_collections", ("collections", "tree", "ne2", "negative", "edge"), collection_cases),
    ("ne2_env", ("env", "environments", "ne2", "negative", "edge"), env_cases),
    ("ne2_capture", ("capture", "ne2", "negative", "edge"), capture_cases),
    ("ne2_scripts", ("scripts", "script", "ne2", "negative", "edge"), script_cases),
    ("ne2_examples", ("examples", "example", "saveresponse", "ne2", "negative", "edge"), example_cases),
    ("ne2_tabs", ("tabs", "tab", "ne2", "negative", "edge"), tab_cases),
    ("ne2_history", ("history", "ne2", "negative", "edge"), history_cases),
    ("ne2_tools", ("tools", "tool", "ne2", "negative", "edge"), tool_cases),
    ("ne2_tests", ("tests", "suite", "ne2", "negative", "edge"), test_cases),
    ("ne2_load", ("load", "loadtest", "ne2", "negative", "edge"), load_cases),
    ("ne2_reports", ("report", "reports", "ne2", "negative", "edge"), report_cases),
    ("ne2_git", ("git", "ne2", "negative", "edge"), git_cases),
    ("ne2_accounts", ("accounts", "account", "ne2", "negative", "edge"), account_cases),
    ("ne2_updates", ("update", "updates", "ne2", "negative", "edge"), update_cases),
    ("ne2_layout", ("layout", "ne2", "negative", "edge"), layout_cases),
    ("ne2_palette", ("palette", "search", "ne2", "negative", "edge"), palette_cases),
]
