"""A fifth round of negative and edge cases (more): Tools, Tests, load tests
and their reports. On top of e2e_ne_more.py, e2e_ne2.py, e2e_ne3.py and
e2e_ne4_more.py: new scenarios, aimed at hand-written and half-written
files, numbers at their limits, and secrets on their way into a report."""

import base64
import collections
import glob
import http.server
import json
import os
import re
import struct
import threading
import uuid
import zlib
from urllib.parse import urlsplit

import e2e_ne_common as C
from e2e_ne_common import field, write
from e2e_ne4_requests import alive, files, toasts

PIPES = []  # named pipes of the Windows cases, open until the run ends

SECRET = "staging-token-3f1a"  # the sample's {{token}}, a secret


def unrust(text):
    """A dumped `Some("…")` or `"…"` as the text it holds ('' when unreadable)."""
    m = re.match(r'^(?:Some\()?(".*")\)?$', text, re.S)
    try:
        return json.loads(m.group(1)) if m else ""
    except ValueError:
        return ""


VALS = (b'{"json":{"user":"<img src=x onerror=alert(5)>"},"big":123456789012345678901234567890,'
        b'"n":5,"arr":[10,20,30],"tok":"srv-tok-77"}')


def own_server():
    """Answers VALS to anything; /nth/K/TAG makes every K-th call of TAG a
    503 (counted per tag, so cases don't share a counter). Returns (base, Recorder)."""
    rec = C.Recorder()
    counts = collections.Counter()
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def handle_any(self):
            n = int(self.headers.get("Content-Length") or 0)
            data = self.rfile.read(n) if n else b""
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], data))
            parts = urlsplit(self.path).path.strip("/").split("/")
            code, body = 200, VALS
            if parts[0] == "nth" and len(parts) > 2:
                with lock:
                    counts[parts[2]] += 1
                    i = counts[parts[2]]
                if i % int(parts[1]) == 0:
                    code, body = 503, b'{"busy":true}'
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = handle_any

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], rec


# A workspace written by hand (YAML reads JSON): one collection of GET
# requests, a test and a load test that point at them by id.
CID, CID2, SID, LID = (str(uuid.uuid4()) for _ in range(4))
RIDS = [str(uuid.uuid4()) for _ in range(8)]
OK = {"target": "status", "op": "succeeds"}
SUITE_RUN = "tests,x,x,runtest,testwait,x,dump"
LOAD_RUN = "tests,x,x,runload,loadwait,x,dump"


def check(target, op, expected="", key=None, **more):
    out = dict({"target": target, "op": op, "expected": expected}, **more)
    if key is not None:
        out["key"] = key
    return out


def seed_requests(home, urls, cid=CID, first=0, name="seeded"):
    nodes = [{"node": "request", "id": RIDS[first + i], "name": "R%d" % (first + i), "protocol": "http", "method": "GET", "url": u}
             for i, u in enumerate(urls)]
    write(os.path.join(home, "workspace", "collections", name + ".yaml"), json.dumps({"id": cid, "name": name, "nodes": nodes}))


def seed_suite(home, steps, iterations=1, name="Seeded test", file="seeded.yaml", cids=None):
    """`steps`: (request number, checks, captures) each."""
    doc = {"id": SID, "name": name, "iterations": iterations,
           "steps": [{"id": str(uuid.uuid4()), "collection": (cids or {}).get(i, CID), "request": RIDS[i], "assertions": checks,
                      "captures": [{"variable": v, "path": p} for v, p in caps]} for i, checks, caps in steps]}
    write(os.path.join(home, "workspace", "tests", file), json.dumps(doc))


def seed_load(home, **over):
    doc = {"id": LID, "name": "Seeded load", "collection": CID, "request": RIDS[0], "stop": {"requests": 2}, "concurrency": 1,
           "timeout_secs": 5}
    doc.update(over)
    write(os.path.join(home, "workspace", "tests", "load", "seeded.yaml"), json.dumps(doc))


def edit(path, change):
    """Rewrite a file through `change` (text → text)."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    write(path, change(text))


# -------------------------------------------------------------------- Tools

def png(width, height, body=b"junk"):
    """A PNG header that says `width` x `height`, whatever follows it."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", body) + chunk(b"IEND", b""))


def tool_cases(tmp):
    src = os.path.join(tmp, "ne", "tools5-src")
    os.makedirs(src, exist_ok=True)

    def f(name, data):
        return write(os.path.join(src, name), data if isinstance(data, bytes) else data.encode("utf-8"), "wb")

    def sparse(name, size):
        p = os.path.join(src, name)
        with open(p, "wb") as out:
            out.truncate(size)
        return p

    def locked(name):
        return C.no_read(f(name, "secret text"))

    b64 = lambda b: base64.b64encode(b).decode()
    pdf = b"%PDF-1.4\n" + b"1" * 300 + b"\n%%EOF\n"
    saved = lambda h: os.path.join(h, "saved")

    endless = "NUL" if C.WINDOWS else "/dev/zero"

    def decode(path, extra="", before=None):
        def setup(home):
            os.makedirs(saved(home), exist_ok=True)
            if before:
                before(home)
            return "tool:decode,x,toolpaste:decode:%s,x,toolwait,x%s,dump" % (path, extra)
        return setup

    def pipe(home):
        if C.WINDOWS:
            import _winapi
            p = r"\\.\pipe\funnel-e2e-%d-%s" % (os.getpid(), os.path.basename(home))
            # One instance for each time it is opened (to ask what it is, then to read); nobody ever writes.
            PIPES.extend(_winapi.CreateNamedPipe(p, _winapi.PIPE_ACCESS_DUPLEX, 0, _winapi.PIPE_UNLIMITED_INSTANCES,
                                                 4096, 4096, 0, _winapi.NULL) for _ in range(8))
        else:
            p = os.path.join(home, "pipe")
            if not os.path.exists(p):
                os.mkfifo(p)
        return "tools,x,toolfile:left:%s,x,x,key:Escape,x,x,dump" % p

    def unlock(h):
        C.allow(saved(h))
        return True

    as_file = lambda name, data, extra="": decode(f(name, b64(data)), extra)
    two = lambda l, r, mode="", after="": ("tools,x,%stoolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,%sdump"
                                          % (mode, l, r, after))
    pasted = lambda l, r: "tools,x,toolpaste:left:%s,x,toolpaste:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,dump" % (l, r)
    text_mode, sql_mode = "clickon:seg-Text,x,", "clickon:seg-SQL,x,"
    codec = lambda path, after="": "tool:codec,x,clickon:seg-Decode,x,toolpaste:codec:%s,x,x,%sdump" % (path, after)
    encode = lambda path, after="": "tool:encode,x,toolfile:encode:%s,x,toolwait,x,%sdump" % (path, after)
    result = lambda s: field(s, "tool_result")
    same = lambda s: "changed=0 added=0 removed=0" in result(s)
    no_change = lambda h, s: same(s)
    kind = lambda s: field(s, "tool_decoded_as")
    decoded = lambda s: field(s, "tool_decoded")
    idle = lambda s: "busy=false" in field(s, "tool")
    jpeg_cut = (b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00"
                b"\xff\xc0\x00\x11\x08\x10\x00\x10\x00\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01"
                b"\xff\xda\x00\x0c\x03\x01\x00\x02\x11\x03\x11\x00\x3f\x00\x12\x34")
    small = bytes(range(256)) + b"x" * 44
    twenty = 20 * 1024 * 1024

    def wrapped_back(s):
        text = unrust(field(s, "tool_copied"))
        lines = text.split("\n")
        return len(lines) == 7 and max(map(len, lines)) == 64 and base64.b64decode("".join(lines)) == small

    tricky_a = r'{"k":"a,b]}","q":"say \"hi\"","e":"back\\","n":[1,{"z":"]"}]}'
    tricky_b = '{\n "e" : "back\\\\",\n "n" : [ 1, { "z" : "]" } ],\n "q" : "say \\"hi\\"",\n "k" : "a,b]}"\n}'
    sql_q = "SELECT 'funnel_q0', 'x' FROM t WHERE a = 'y'"
    cases = [
        ("TLN71 Negative: a PNG that says it is 60000 x 60000 is opened without a preview, no crash", as_file("n71.b64", png(60000, 60000)),
         lambda h, s: alive(s) and "Png" in kind(s) and "preview=false" in decoded(s), {"timeout": 90}),
        ("TLN72 Negative: a JPEG cut off after its header still encodes whole", encode(f("n72.jpg", jpeg_cut)),
         lambda h, s: field(s, "tool_output").startswith('"data:image/jpeg;base64,/9j/') and " len=%d " % (23 + len(b64(jpeg_cut))) in field(s, "tool_output")),
        # Windows has no /dev/zero; its devices (NUL, COM1) are what a path can name there.
        ("TLN73 Negative: a file that never ends (%s) is refused as not a file, no hang" % endless,
         "tools,x,toolfile:left:%s,x,toolwait,x,dump" % endless,
         lambda h, s: idle(s) and "Couldn't open" in toasts(s) and "not a file" in toasts(s) and field(s, "tool_left_len") == "0", {"timeout": 60}),
        ("TLN74 Negative: a named pipe nobody writes to can be cancelled, and the app still quits", pipe,
         lambda h, s: alive(s) and idle(s), {"timeout": 60}),
        ("TLN75 Negative: a file Funnel may not read says it couldn't be opened", "tools,x,toolfile:left:%s,x,toolwait,x,dump" % locked("n75.txt"),
         lambda h, s: "Couldn't open" in toasts(s) and field(s, "tool_left_len") == "0"),
        ("TLN76 Negative: a UTF-16 file says it isn't UTF-8 text and there is nothing to compare",
         two(f("n76a.json", '{"a": 1}'.encode("utf-16")), f("n76b.json", '{"a": 2}')),
         lambda h, s: "isn't UTF-8 text" in field(s, "tool_left_note") and result(s) == "None"),
        ("TLN77 Negative: a text file one byte over 5 MB is refused with the limit named",
         "tools,x,toolfile:left:%s,x,toolwait,x,dump" % f("n77.txt", b"a\n" * (5 * 512 * 1024) + b"a"),
         lambda h, s: "Too large" in field(s, "tool_left_note") and "up to 5" in field(s, "tool_left_note") and field(s, "tool_left_len") == "0"),
        ("TLN78 Negative: Save where a folder already has that name says it couldn't save",
         decode(f("n78.b64", b64(pdf)), ",key:cmd+S,x,x", lambda home: os.makedirs(os.path.join(saved(home), "decoded.pdf"))),
         lambda h, s: "Couldn't save" in toasts(s) and os.path.isdir(os.path.join(saved(h), "decoded.pdf"))),
        ("TLN79 Negative: Save into a folder Funnel may not write to says it couldn't save",
         decode(f("n79.b64", b64(pdf)), ",key:cmd+S,x,x", lambda home: C.no_write(saved(home))),
         lambda h, s: unlock(h) and "Couldn't save" in toasts(s) and os.listdir(saved(h)) == []),
        ("TLN80 Negative: SQL with a bracket that never closes is pointed out, nothing is compared",
         two(f("n80a.sql", "SELECT (a FROM t"), f("n80b.sql", "SELECT 1"), sql_mode),
         lambda h, s: "Unclosed bracket" in field(s, "tool_left_note") and result(s) == "None"),
        ("TLN81 Negative: valid JSON nested 200 deep is not called invalid",
         two(f("n81a.json", "[" * 200 + "1" + "]" * 200), f("n81b.json", "[" * 200 + "2" + "]" * 200)),
         lambda h, s: "Invalid JSON" not in field(s, "tool_left_note") and "changed=1 " in result(s)),
        ("TLN82 Negative: F6 on Base64 that can't be decoded keeps what was typed", codec(f("n82.txt", "!!!bad82!!!"), "key:F6,x,"),
         lambda h, s: "!!!bad82!!!" in field(s, "tool_codec") and field(s, "tool_codec_decode") == "true"),
        ("TLN83 Negative: a file one byte over 20 MB is refused by File to Base64, nothing is encoded", encode(sparse("n83.bin", twenty + 1)),
         lambda h, s: "Too large" in field(s, "tool_encoded") and " len=0 " in field(s, "tool_output")),
        ("TLN84 Negative: a PNG whose header says 0 x 0 doesn't crash", as_file("n84.b64", png(0, 0)),
         lambda h, s: alive(s) and "Png" in kind(s) and "preview=false" in decoded(s)),
        # ---- edge
        ("TLE71 Edge: a file of exactly 20 MB encodes whole", encode(sparse("e71.bin", twenty)),
         lambda h, s: " len=%d " % (37 + 27962028) in field(s, "tool_output"), {"timeout": 240}),
        ("TLE72 Edge: wrapped at 64 without the data URL, the copy is 64 a line and decodes back to the file",
         encode(f("e72.bin", small), "clickon:Data URL,x,clickon:seg-64,x,x,key:cmd+shift+R,x,"), lambda h, s: wrapped_back(s)),
        ("TLE73 Edge: strings that hold , ] } and escaped quotes are the same JSON when only spacing and key order differ",
         two(f("e73a.json", tricky_a), f("e73b.json", tricky_b)), no_change),
        ("TLE74 Edge: keys in another order inside a list of objects are the same",
         two(f("e74a.json", '[{"b":1,"a":{"y":2,"x":1}},{"c":[{"q":1,"p":2}]}]'), f("e74b.json", '[{"a":{"x":1,"y":2},"b":1},{"c":[{"p":2,"q":1}]}]')),
         no_change),
        ("TLE75 Edge: a PNG pasted after a PDF doesn't keep the PDF's file name",
         decode(f("e75.b64", b64(pdf)), ",toolname:keep75.pdf,x,toolpaste:decode:%s,x,toolwait,x" % f("e75b.b64", b64(C.H.tiny_png(2, 2)))),
         lambda h, s: 'name="decoded.png"' in kind(s) and "Png" in kind(s)),
        ("TLE76 Edge: non-breaking spaces inside Base64 are skipped", codec(f("e76.txt", "aGkg dGhl cmU=")),
         lambda h, s: field(s, "tool_codec_output") == '"hi there"'),
        ("TLE77 Edge: a line that differs only in a space at its end is a change in Text mode",
         two(f("e77a.txt", "a\nb\n"), f("e77b.txt", "a \nb\n"), text_mode), lambda h, s: "changed=1 " in result(s)),
        ("TLE78 Edge: a 3000 x 1 PNG decodes with its size and a preview", as_file("e78.b64", C.H.tiny_png(3000, 1)),
         lambda h, s: "size=Some((3000, 1))" in decoded(s) and "preview=true" in decoded(s)),
        ("TLE79 Edge: JSON pasted with a byte-order mark is the same as without it",
         pasted(f("e79a.json", b"\xef\xbb\xbf" + b'{"a": 1}'), f("e79b.json", '{"a": 1}')), no_change),
        ("TLE80 Edge: SQL that holds Funnel's own placeholder text is kept as written", two(f("e80a.sql", sql_q), f("e80b.sql", sql_q), sql_mode),
         lambda h, s: same(s) and all(q in field(s, "tool_left") for q in ("'funnel_q0'", "'x'", "'y'"))),
        ("TLE81 Edge: SQL that differs only in keyword case and line breaks has no changes",
         two(f("e81a.sql", "select a from t where x = 1"), f("e81b.sql", "SELECT a\nFROM t\nWHERE x = 1"), sql_mode),
         no_change),
        ("TLE82 Edge: F6 after a compare turns two added lines into two removed",
         two(f("e82a.txt", "a\nb\nc\n"), f("e82b.txt", "a\nb\nc\nd\ne\n"), text_mode, "key:F6,x,toolwait,x,"),
         lambda h, s: "added=0 removed=2" in result(s)),
        ("TLE83 Edge: a quote inside PostgreSQL's $$ … $$ is not an unclosed quote",
         two(f("e83a.sql", "SELECT $$it's$$ AS q"), f("e83b.sql", "SELECT $$it's$$ AS q"), sql_mode),
         lambda h, s: same(s) and field(s, "tool_left_note") == "None"),
        ("TLE84 Edge: two bare numbers are JSON too: 1 and 2 are one change", two(f("e84a.json", "1"), f("e84b.json", "2")),
         lambda h, s: "changed=1 " in result(s)),
    ]
    with_dir = [(c[0], c[1], c[2], dict(c[3] if len(c) > 3 else {}, env={"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "tools5", c[0].split()[0], "saved")}))
                for c in cases]
    return C.run_cases(tmp, "tools5", with_dir)


# -------------------------------------------------------------------- Tests

def test_cases(tmp):
    base, rec = C.neg_server()
    vbase, _ = own_server()
    runs = lambda s: field(s, "runs")
    failed_run = lambda s: "failed" in runs(s).lower()
    passed_run = lambda s: "all passed" in runs(s)
    passes, fails = (lambda h, s: passed_run(s)), (lambda h, s: failed_run(s))
    checks = lambda s: field(s, "run_checks")
    paths = lambda tag: [g[1] for g in rec.hits(tag)]
    run = "x,runtest,testwait,x,dump"

    def seeded(urls, steps, before=None, **more):
        def setup(home):
            seed_requests(home, urls)
            seed_suite(home, steps, **more)
            return before(home) if before else SUITE_RUN
        return setup

    one = lambda path, *asserts: seeded([base + path], [(0, [OK] + list(asserts), [])])
    body = lambda key, op, expected="", **more: check("body", op, expected, key, **more)
    captured = lambda tag, path: seeded([base + "/token/" + tag, base + "/%sb/{{v}}" % tag], [(0, [OK], [("v", path)]), (1, [OK], [])])

    def scripted(tag, phase, code):
        def setup(home):
            p = write(os.path.join(home, phase + ".js"), code)
            return "sample,tab:1,seturl:%s/%s,scriptfile:%s:%s,x,newtest,close,addtest:1," % (base, tag, phase, p) + run
        return setup

    def log_after_a_run(change):
        """A first session runs the test once; `change` then rewrites the run log."""
        def before(home):
            C.H.run_app(home, "tests,x,x,runtest,testwait,x,x")
            change(os.path.join(home, "test_runs.jsonl"))
            return SUITE_RUN
        return before

    def junk(path):
        with open(path, "ab") as out:
            out.write(b"\xff\xfe half a line\n")

    def twins(home):
        seed_requests(home, [base + "/t80n"])
        seed_suite(home, [(0, [OK], [])], name="Twin A", file="a.yaml")
        seed_suite(home, [(0, [OK], [])], name="Twin B", file="b.yaml")
        return SUITE_RUN

    def two_collections(home):
        seed_requests(home, [base + "/t81e/a"])
        seed_requests(home, [base + "/t81e/b"], cid=CID2, first=1, name="other")
        seed_suite(home, [(0, [OK], []), (1, [OK], [])], cids={1: CID2})
        return SUITE_RUN

    after_restart = lambda h: C.H.run_app(h, "tests,x,dump")
    evil = lambda h: glob.glob(os.path.join(h, "**", "*evil81*"), recursive=True)
    cases = [
        ("TSN71 Negative: a run log whose run number is the largest there is doesn't crash the next run",
         seeded([base + "/t71n"], [(0, [OK], [])],
                log_after_a_run(lambda p: edit(p, lambda t: re.sub(r'"number":\d+', '"number":4294967295', t)))),
         lambda h, s: alive(s) and len(C.json_list(runs(s))) == 2),
        ("TSN72 Negative: after a byte that isn't text got into the run log, a new run is still there after a restart",
         seeded([base + "/t72n"], [(0, [OK], [])], log_after_a_run(junk)),
         lambda h, s: alive(s) and "couldn't be saved" not in toasts(s) and field(after_restart(h), "runs") not in ("", "[]")),
        ("TSN73 Negative: a check on a header that wasn't sent fails as 'not present'", one("/token/t73n", check("header", "equals", "1", "X-Nope")),
         lambda h, s: failed_run(s) and "header X-Nope equals 1 false not present" in checks(s)),
        ("TSN74 Negative: 'is below 10' on a text fails instead of passing", one("/token/t74n", body("data.token", "less_than", "10")),
         lambda h, s: failed_run(s) and "body.data.token is below 10 false t-1" in checks(s)),
        ("TSN75 Negative: 'is not x' on a field of an XML answer fails: the body says nothing about it",
         one("/xml/t75n", body("data.token", "not_equals", "x")), lambda h, s: failed_run(s) and "false not present" in checks(s)),
        ("TSN76 Negative: an After script that never ends fails its step and the run ends",
         scripted("t76n", "after", "while (true) {}"), lambda h, s: failed_run(s) and "ran longer" in checks(s), {"timeout": 90}),
        ("TSN77 Negative: a Before script that throws fails its step and nothing is sent",
         scripted("t77n", "before", "throw new Error('boom77');"),
         lambda h, s: failed_run(s) and "boom77" in field(s, "run_errors") and rec.hits("/t77n") == []),
        ("TSN78 Negative: 'is not {{nope78}}' fails when the variable has no value, it doesn't pass by accident",
         one("/token/t78n", body("data.token", "not_equals", "{{nope78}}")), lambda h, s: failed_run(s) and "{{nope78}} has no value" in checks(s)),
        ("TSN79 Negative: a capture index too large to count captures nothing, the next step isn't sent",
         captured("t79n", "data.arr[99999999999999999999]"), lambda h, s: failed_run(s) and rec.hits("/t79nb") == []),
        ("TSN80 Negative: two test files with the same id are both kept and both listed", twins,
         lambda h, s: "Twin A" in field(s, "suites") and "Twin B" in field(s, "suites")
         and all(n in C.read_all(files(h, "tests")) for n in ("Twin A", "Twin B"))),
        ("TSN81 Negative: a test named ../../evil81 is saved inside the tests folder and comes back after a restart",
         "sample,newtest,renameto:../../evil81,x,addtest:1,x,x,x,dump",
         lambda h, s: "evil81" in field(s, "suites") and len(evil(h)) == 1
         and os.path.dirname(evil(h)[0]) == os.path.join(h, "workspace", "tests") and "evil81" in field(after_restart(h), "suites")),
        ("TSN82 Negative: a failed step's 6 MB answer doesn't put 6 MB in the run log",
         "sample,tab:1,seturl:%s/huge/t82n,x,newtest,close,addtest:1,failcheck," % base + run,
         lambda h, s: failed_run(s) and 0 < os.path.getsize(os.path.join(h, "test_runs.jsonl")) < 100000),
        # ---- edge
        ("TSE71 Edge: 5 in the body equals 5.0", one("/token/t71e", body("data.n", "equals", "5.0")),
         lambda h, s: passed_run(s) and "body.data.n equals 5.0 true 5" in checks(s)),
        ("TSE72 Edge: a 30-digit number in the body equals itself",
         seeded([vbase + "/t72e"], [(0, [OK, body("big", "equals", "123456789012345678901234567890")], [])]), passes),
        ("TSE73 Edge: 'contains 2' doesn't pass on the list [10, 20, 30]", one("/token/t73e", body("data.arr", "contains", "2")), fails),
        ("TSE74 Edge: a header name typed in lower case with spaces around it is found",
         one("/token/t74e", check("header", "equals", "rid-9", " x-request-id ")), passes),
        ("TSE75 Edge: an empty text equals \"\"", one("/token/t75e", body("data.empty", "equals", '""')), passes),
        ("TSE76 Edge: a check that is switched off isn't run",
         one("/token/t76e", body("data.nope76", "equals", "x", enabled=False)), lambda h, s: passed_run(s) and "nope76" not in checks(s)),
        ("TSE77 Edge: a value captured in step 1 is what step 2 expects",
         seeded([base + "/token/t77a", base + "/token/t77b"],
                [(0, [OK], [("tok77", "data.token")]), (1, [OK, body("data.token", "equals", "{{tok77}}")], [])]),
         lambda h, s: passed_run(s) and "1: body.data.token equals {{tok77}} true t-1" in checks(s)),
        ("TSE78 Edge: the second item of a list is captured", captured("t78e", "data.arr[1]"), lambda h, s: paths("/t78eb/") == ["/t78eb/20"]),
        ("TSE79 Edge: a path that starts with $. is captured", captured("t79e", "$.data.nested.deep.x"),
         lambda h, s: paths("/t79eb/") == ["/t79eb/y"]),
        ("TSE80 Edge: a header sent twice is checked on both values",
         one("/cookie/t80e", check("header", "contains", "session=", "Set-Cookie")), passes),
        ("TSE81 Edge: steps from two collections run in one test", two_collections,
         lambda h, s: passed_run(s) and paths("/t81e/") == ["/t81e/a", "/t81e/b"]),
        ("TSE82 Edge: a CJK expected value matches", one("/token/t82e", body("data.uni", "equals", "日本")), passes),
        ("TSE83 Edge: a captured value named like an environment variable is used in the run, and the environment keeps its own",
         "sample,tab:1,seturl:%s/token/t83a,tab:3,seturl:%s/t83b/{{token}},x,newtest,close,addtest:1,addtest:3,capture:0:token:data.token,"
         % (base, base) + run,
         lambda h, s: paths("/t83b/") == ["/t83b/t-1"] and "token=" + SECRET in field(s, "variables_values")),
        ("TSE84 Edge: what a Before script sets with funnel.env.set is in the environment after the run",
         scripted("t84e", "before", "funnel.env.set('made84', 'v84');"),
         lambda h, s: passed_run(s) and "made84=v84" in field(s, "variables_values")),
    ]
    return C.run_cases(tmp, "tests5", cases)


# ------------------------------------------------------------- Load tests

def load_cases(tmp):
    base, rec = C.neg_server()
    vbase, vrec = own_server()

    def load(url, cmd, extra="", data=None, tab=1, pre=None):
        def setup(home):
            seturl = "setaddr:{grpc}" if tab == 0 else "seturl:%s" % url
            steps = "sample,tab:%d,%s,%sx,newload:%d,close,loadcmd:%s,x," % (tab, seturl, pre(home) if pre else "", tab, cmd)
            if data is not None:
                write(os.path.join(home, "workspace", "data", "rows.csv"), data, newline="")
                steps += "loaddata:data/rows.csv,x,"
            return steps + extra + "dump"
        return setup

    def header(home):
        return "kvjson:on,kvjsonfile:%s,x," % write(os.path.join(home, "h.json"), '{"X-User": "{{u}}"}')

    def body(home):
        return "setmsgfile:%s," % write(os.path.join(home, "m.json"), '{"who": "{{u}}"}')

    def shared(data_file, link=False):
        """A load test file as a teammate could push it, naming `data_file`."""
        def setup(home):
            outside = write(os.path.join(home, "outside.csv"), "u\nleaked\n")
            seed_requests(home, [base + "/%s/{{u}}" % os.path.basename(home)])
            if link:
                # Its own folder and the same name, so that a junction can stand in for the link (C.link_to).
                target = write(os.path.join(home, "elsewhere", "rows.csv"), "u\nleaked\n")
                C.link_to(target, os.path.join(home, "workspace", "data", "rows.csv"))
            seed_load(home, data_file=data_file.replace("{outside}", outside))
            return LOAD_RUN
        return setup

    def after_a_run(tag, change, again="tests,x,openrun:0,x,loadconfig,x,runload,loadwait,x,dump"):
        def setup(home):
            C.H.run_app(home, "sample,tab:1,seturl:%s/%s,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x,x" % (base, tag))
            change(os.path.join(home, "load_runs.jsonl"))
            return again
        return setup

    def junk(path):
        with open(path, "ab") as out:
            out.write(b"\xff\xfe half a line\n")

    def thirty(path):
        """29 more runs of the same test in the log, each with a call log."""
        line = C.H.read(path).splitlines()[0]
        first = json.loads(line)["id"]
        ids = [str(uuid.uuid4()) for _ in range(29)]
        for i in ids:
            write(os.path.join(os.path.dirname(path), "load_calls", i + ".csv"), "time_ms,step,status,latency_ms,bytes,error\n")
        write(path, "".join(line.replace(first, i) + "\n" for i in ids) + line + "\n")

    runs = lambda s: field(s, "load_runs")
    tests = lambda s: field(s, "load_tests")
    go = "runload,loadwait,x,"
    stopped = lambda s: "running=false" in s
    sent = lambda tag: [g[1] for g in rec.hits(tag)]
    log = lambda h: C.H.read(os.path.join(h, "load_runs.jsonl")).splitlines()
    call_logs = lambda h: os.listdir(os.path.join(h, "load_calls"))
    cases = [
        ("LDN71 Negative: a run log whose run number is the largest there is doesn't crash the next run",
         after_a_run("n71", lambda p: edit(p, lambda t: re.sub(r'"number":\d+', '"number":4294967295', t))),
         lambda h, s: alive(s) and len(C.json_list(runs(s))) == 2),
        ("LDN72 Negative: after a byte that isn't text got into the run log, a new run is still there after a restart",
         after_a_run("n72", junk, "tests,x,x,runload,loadwait,x,dump"),
         lambda h, s: alive(s) and "couldn't be saved" not in toasts(s) and field(C.H.run_app(h, "tests,x,dump"), "load_runs") not in ("", "[]")),
        ("LDN73 Negative: a line break in a data row can't add a header to the calls",
         load(base + "/n73", "oha -n 2 -c 1", go, data='u\n"a\r\nX-Evil: 1"\n', pre=header),
         lambda h, s: alive(s) and stopped(s) and rec.header("/n73", "x-evil") == []),
        ("LDN74 Negative: a data value that is its own {{variable}} doesn't loop", load(base + "/n74/{{u}}", "oha -n 2 -c 1", go, data="u\n{{u}}\n"),
         lambda h, s: stopped(s) and "count=2" in runs(s)),
        ("LDN75 Negative: a shared load test that names ../outside.csv doesn't read it", shared("../outside.csv"),
         lambda h, s: alive(s) and stopped(s) and sent("/LDN75/") == []),
        ("LDN76 Negative: a shared load test that names a file by its full path doesn't read it", shared("{outside}"),
         lambda h, s: alive(s) and stopped(s) and sent("/LDN76/") == []),
        ("LDN77 Negative: a data file that is a link to a file outside the workspace isn't read", shared("data/rows.csv", link=True),
         lambda h, s: alive(s) and stopped(s) and sent("/LDN77/") == []),
        ("LDN78 Negative: 3000 connections for 2 workers still makes the 4 calls, or says why not",
         load(None, "ghz -n 4 -c 2 --connections 3000", go, tab=0),
         lambda h, s: stopped(s) and ("count=4 failed=0" in runs(s) or "connection" in runs(s).lower()), {"timeout": 150}),
        ("LDN79 Negative: the largest number of calls there is starts and stops",
         load(vbase + "/n79", "oha -n 18446744073709551615 -c 1", "runload,x,x,stopload,x,x,x,"),
         lambda h, s: stopped(s) and "Stopped" in runs(s) and "count=0 " not in runs(s), {"timeout": 90}),
        ("LDN80 Negative: a pasted command with a quote that never closes still fills what it can", load(vbase + "/n80", "oha -n 3 -c 2 'http://x"),
         lambda h, s: "Requests(3) c=2" in tests(s)),
        ("LDN81 Negative: -n as the last word, with no number, leaves the calls alone", load(vbase + "/n81", "oha -c 2 -n"),
         lambda h, s: "Requests(1000) c=2" in tests(s)),
        ("LDN82 Negative: Run twice at once makes one run and says one is running",
         load(vbase + "/n82", "oha -z 2s -c 1 -q 5", "runload,runload,loadwait,"),
         lambda h, s: len(C.json_list(runs(s))) == 1 and "already running" in toasts(s)),
        ("LDN83 Negative: a load test on Production asks first and sends nothing",
         "sample,envname:Production,tab:1,seturl:%s/n83,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,x,x,dump" % base,
         lambda h, s: field(s, "dialog").startswith("confirm-run") and rec.hits("/n83") == []),
        # ---- edge
        ("LDE71 Edge: oha -z 2min is two minutes", load(vbase + "/e71", "oha -z 2min -c 1"), lambda h, s: "Seconds(120)" in tests(s)),
        ("LDE72 Edge: ghz -z 1.5m is 90 seconds", load(None, "ghz -z 1.5m -c 1", tab=0), lambda h, s: "Seconds(90)" in tests(s)),
        ("LDE73 Edge: hey -c 4 -q 5 is 20 calls a second: hey's -q is for each worker", load(vbase + "/e73", "hey -z 10s -c 4 -q 5"),
         lambda h, s: "c=4 rate=Some(20)" in tests(s)),
        ("LDE74 Edge: a data file with ; between its columns fills both", load(base + "/e74/{{a}}/{{b}}", "oha -n 2 -c 1", go, data="a;b\n1;2\n"),
         lambda h, s: sent("/e74/") == ["/e74/1/2"] * 2),
        ("LDE75 Edge: with more rows than calls, the first rows are used in order",
         load(base + "/e75/{{u}}", "oha -n 2 -c 1", go, data="u\nr1\nr2\nr3\nr4\nr5\n"), lambda h, s: sent("/e75/") == ["/e75/r1", "/e75/r2"]),
        # known limit: a data file holds up to 10,000 rows; a longer one used to be cut without a word.
        ("LDE76 Edge: a data file past 10,000 rows is refused in plain words, not cut short",
         load(vbase + "/e76/{{u}}", "oha -n 10002 -c 20", go, data="u\n" + "".join("r%d\n" % i for i in range(1, 10003))),
         lambda h, s: "Didn't start" in runs(s) and "10,002 rows" in s and vrec.hits("/e76/") == [], {"timeout": 240}),
        ("LDE77 Edge: a test started while a load test runs: both finish",
         "sample,tab:1,seturl:%s/e77,x,newtest,close,addtest:1,x,newload:1,close,loadcmd:oha -z 4s -c 1 -q 5,x,runload,x,runtest,testwait,"
         "loadwait,x,dump" % vbase,
         lambda h, s: "all passed" in field(s, "runs") and "failed=0" in runs(s) and "count=0 " not in runs(s) and stopped(s)),
        ("LDE78 Edge: one failure in 25 calls passes an error limit of 4%",
         load(vbase + "/nth/25/e78", "oha -n 25 -c 1", "loadlimits:-:-:-:4,x," + go), lambda h, s: "Passed count=25 failed=1" in runs(s)),
        ("LDE79 Edge: one failure in 25 calls fails a limit of 3.99%, and the two numbers don't read the same",
         load(vbase + "/nth/25/e79", "oha -n 25 -c 1", "loadlimits:-:-:-:3.99,x," + go), lambda h, s: "Failed · errors 4.00% > 3.99%" in runs(s)),
        ("LDE80 Edge: a run of one call opens as a report", load(vbase + "/e80", "oha -n 1 -c 1", go),
         lambda h, s: "Passed count=1 failed=0" in runs(s) and "report=true" in s),
        ("LDE81 Edge: the 31st run drops the oldest one and its call log", after_a_run("e81", thirty),
         lambda h, s: len(C.json_list(runs(s))) == 30 and len(log(h)) == 30 and len(call_logs(h)) == 30
         and all(json.loads(l)["id"] + ".csv" in call_logs(h) for l in log(h))),
        ("LDE82 Edge: a load test still runs after its request was renamed",
         "sample,tab:1,seturl:%s/e82,x,newload:1,close,loadcmd:oha -n 3 -c 1,x,tab:1,renamereq:Renamed 82,x,tests,x,runload,loadwait,x,dump" % vbase,
         lambda h, s: "count=3 failed=0" in runs(s)),
        ("LDE83 Edge: the URL typed in the open tab, not the saved one, is what gets the load",
         "sample,tab:1,seturl:%s/e83/saved,x,x,newload:1,close,loadcmd:oha -n 3 -c 1,x,tab:1,seturl:%s/e83/typed,tests,runload,loadwait,x,dump"
         % (vbase, vbase), lambda h, s: len(vrec.hits("/e83/typed")) == 3 and vrec.hits("/e83/saved") == []),
        ("LDE84 Edge: a data column used in a JSON body sends each row's body",
         load(vbase + "/e84", "oha -n 4 -c 1", go, data="u\nana\nbo\n", tab=2, pre=body),
         lambda h, s: sorted(g[3] for g in vrec.hits("/e84")) == [b'{"who": "ana"}'] * 2 + [b'{"who": "bo"}'] * 2),
    ]
    return C.run_cases(tmp, "load5", cases)


# ---------------------------------------------------------- Export reports

def report_cases(tmp):
    base, _ = C.neg_server()
    vbase, vrec = own_server()
    port = vbase.rsplit(":", 1)[1]

    def rep(steps):
        def setup(home):
            os.makedirs(os.path.join(home, "out"), exist_ok=True)
            return (steps(home) if callable(steps) else steps) + "dump"
        return setup

    def loaded(url, pre="", cmd="oha -n 10 -c 2", after="", tab=1, name="close"):
        return "sample,tab:%d,%sseturl:%s,x,newload:%d,%s,loadcmd:%s,x,%srunload,loadwait,x," % (tab, pre, url, tab, name, cmd, after)

    def functional(url, before="", pre=""):
        return "sample,tab:1,%sseturl:%s,x,newtest,close,addtest:1,%sx,runtest,testwait,x," % (pre, url, before)

    def with_file(name, text, steps):
        return lambda home: steps(write(os.path.join(home, name), text))

    def edited(tag, change, export):
        """A first session makes a run; `change` rewrites its line in the log."""
        def steps(home):
            C.H.run_app(home, loaded(vbase + "/" + tag) + "x")
            change(home)
            return "tests,x,openrun:0,x," + export
        return steps

    def line(change):
        def apply(home):
            p = os.path.join(home, "load_runs.jsonl")
            run = json.loads(C.H.read(p).splitlines()[0])
            change(run)
            write(p, json.dumps(run) + "\n")
        return apply

    def broken(run):
        run["summary"].update(count=3, failed=9, histogram=[], percentiles=[], timeline=[], statuses=[])

    def day_long(run):
        run["summary"]["timeline"] = [{"calls": 3, "failed": int(i % 7 == 0), "p95_ms": 5.0 + i % 9, "p99_ms": 9.0} for i in range(50000)]

    def far(run):
        run["started_at"] = "9999-06-01T10:00:00Z"

    def no_calls(home):
        for p in glob.glob(os.path.join(home, "load_calls", "*.csv")):
            os.remove(p)

    def rows(home):
        write(os.path.join(home, "workspace", "data", "rows.csv"), "user,password\nana,pw85-ana-secret\nbo,pw85-bo-secret\n", newline="")
        m = write(os.path.join(home, "m.json"), '{"user": "{{user}}", "password": "{{password}}"}')
        return loaded(vbase + "/r85", pre="setmsgfile:%s," % m, cmd="oha -n 4 -c 1", after="loaddata:data/rows.csv,x,", tab=2) + html

    def unlock(h):
        C.allow(os.path.join(h, "out"))
        return True

    # Anything named up76 that is neither the report nor the load test's own file.
    stray = lambda h: [p for p in glob.glob(os.path.join(os.path.dirname(h), "**", "*up76*"), recursive=True)
                       if os.path.dirname(p) not in (os.path.join(h, "out"), os.path.join(h, "workspace", "tests", "load"))]
    html, as_json_, csv, pdf = "exportreport:html,x,x,", "exportreport:json,x,x,", "exportreport:csv,x,x,", "exportreport:pdf,x,x,x,"
    out = lambda h, pat="*": glob.glob(os.path.join(h, "out", pat))
    text = lambda h, pat: C.read_all(out(h, pat))
    page = lambda h: text(h, "*.html")
    data = lambda h: json.loads(text(h, "*.json") or "{}")
    is_pdf = lambda h: [open(p, "rb").read(5) for p in out(h, "*.pdf")] == [b"%PDF-"]
    pages = lambda h: max(int(n) for p in out(h, "*.pdf") for n in re.findall(rb"/Count (\d+)", open(p, "rb").read()))
    kept = lambda h: C.read_all(glob.glob(os.path.join(h, "*.jsonl")) + glob.glob(os.path.join(h, "load_calls", "*.csv")))
    envd = lambda name, **more: dict({"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports5", name, "out")}}, **more)
    secret_check = "funnel.test('tok', () => funnel.expect(funnel.env.get('token')).to.equal('nope'));"
    scripted = lambda export: with_file("after.js", secret_check, lambda p: functional(base + "/r71", pre="scriptfile:after:%s," % p) + export)
    long_body = "{\n" + ",\n".join('  "line%03d": "value %d"' % (i, i) for i in range(300)) + "\n}"
    long_run = lambda export: with_file("big.json", long_body,
                                        lambda p: loaded(vbase + "/long", pre="setmsgfile:%s," % p, cmd="oha -n 3 -c 1", tab=2) + export)
    form = "grant_type=password&username=ana&password=hunter2-r84-secret"
    name300 = "n" * 300
    odd = "Order 🚀 مرحبا é 👨‍👩‍👧"
    failing = loaded(vbase + "/nth/2/%s", cmd="oha -n 10 -c 1")
    cases = [
        ("RPN71 Negative: a secret environment value in a failed script check never reaches the HTML report", rep(scripted(html)),
         lambda h, s: "Script: tok false" in field(s, "run_checks") and page(h) != "" and SECRET not in page(h), envd("RPN71")),
        ("RPN72 Negative: a secret environment value in a failed script check never reaches the JSON or the CSV",
         rep(scripted(as_json_ + csv)),
         lambda h, s: len(out(h)) == 2 and SECRET not in text(h, "*.json") + text(h, "*.csv"), envd("RPN72")),
        ("RPN73 Negative: markup the server put in a checked field is not markup in the HTML report",
         rep(functional(vbase + "/r73", "failcheck,") + html),
         lambda h, s: "&lt;img src=x onerror=alert(5)&gt;" in page(h) and "<img" not in page(h), envd("RPN73")),
        ("RPN74 Negative: markup in an environment's name is not markup in the HTML report",
         rep("sample,newenv,envform:name:<b>Env74</b>,envform:usenow:on,createenv,x," + loaded(vbase + "/r74")[7:] + html),
         lambda h, s: "Env74" in page(h) and "<b>Env74</b>" not in page(h), envd("RPN74")),
        ("RPN75 Negative: a load test with a 300-letter name still exports its report",
         rep(loaded(vbase + "/r75", name="renameto:" + name300) + html),
         lambda h, s: len(out(h, "*.html")) == 1 and "Report saved" in toasts(s), envd("RPN75")),
        ("RPN76 Negative: a load test named ../../up76/evil exports into the chosen folder, nowhere else",
         rep(loaded(vbase + "/r76", name="renameto:../../up76/evil") + html),
         lambda h, s: len(out(h, "*.html")) == 1 and stray(h) == [], envd("RPN76")),
        ("RPN77 Negative: a request named like a formula is text in a test's CSV, not a formula",
         rep(functional(vbase + "/r77", pre='renamereq:=HYPERLINK("http://x.test"),') + csv),
         lambda h, s: "\n0,\"'=HYPERLINK(" in text(h, "*.csv"), envd("RPN77")),
        ("RPN78 Negative: a load test named like a formula is text in the calls' CSV", rep(loaded(vbase + "/r78", name="renameto:=1+1") + csv),
         lambda h, s: len(text(h, "*.csv").splitlines()) == 11 and all(",'=1+1," in l for l in text(h, "*.csv").splitlines()[1:]),
         envd("RPN78")),
        ("RPN79 Negative: CSV of a run whose call log is gone says so and writes no file", rep(edited("r79", no_calls, csv)),
         lambda h, s: out(h) == [] and "Couldn't save the report" in toasts(s) and "Run the test again" in toasts(s), envd("RPN79")),
        ("RPN80 Negative: a run log line with more failures than calls and no charts still exports HTML and PDF",
         rep(edited("r80", line(broken), html + pdf)),
         lambda h, s: alive(s) and page(h).lower().startswith("<!doctype html>") and is_pdf(h), envd("RPN80")),
        ("RPN81 Negative: a run log line with 50,000 seconds in it exports without a hang", rep(edited("r81", line(day_long), html + pdf + "x,x,x,")),
         lambda h, s: alive(s) and 0 < len(page(h)) < 20000000 and is_pdf(h), envd("RPN81", timeout=300)),
        ("RPN82 Negative: a run that didn't start exports an HTML report that says so",
         rep(loaded(vbase + "/r82", after="loaddata:data/none.csv,x,") + html),
         lambda h, s: "Didn't start" in field(s, "load_runs") and "The test couldn&#39;t start" in page(h), envd("RPN82")),
        ("RPN83 Negative: a folder Funnel may not write to says so, and no report is called saved",
         lambda home: (os.makedirs(os.path.join(home, "out")), C.no_write(os.path.join(home, "out")), loaded(vbase + "/r83") + html + "dump")[2],
         lambda h, s: unlock(h) and "isn't allowed to write there" in toasts(s) and "Report saved" not in toasts(s) and out(h) == [],
         envd("RPN83")),
        ("RPN84 Negative: a password in a body that isn't JSON (grant_type=password&password=…) never reaches the HTML report",
         rep(with_file("form.txt", form, lambda p: loaded(vbase + "/r84", pre="setmsgfile:%s," % p, cmd="oha -n 2 -c 1", tab=2) + html)),
         lambda h, s: page(h) != "" and "hunter2-r84-secret" not in page(h), envd("RPN84")),
        ("RPN85 Negative: a password before the host in the URL never reaches the HTML report or the run log",
         rep(loaded("http://ana:pw86-url-secret@127.0.0.1:%s/r86" % port, cmd="oha -n 2 -c 1") + html),
         lambda h, s: "count=2 failed=0" in field(s, "load_runs") and page(h) != "" and "pw86-url-secret" not in page(h) + kept(h),
         envd("RPN85")),
        ("RPN86 Negative: a password column of the data file never reaches the HTML report, the run log or the call log", rep(rows),
         lambda h, s: "count=4 failed=0" in field(s, "load_runs") and page(h) != "" and "pw85-" not in page(h) + kept(h)
         and sum(b"pw85-" in g[3] for g in vrec.hits("/r85")) == 4, envd("RPN86")),
        # ---- edge
        ("RPE71 Edge: a PDF whose command needs a third page doesn't say '2 pages'", rep(long_run(pdf)),
         lambda h, s: is_pdf(h) and pages(h) >= 3 and "%d pages" % pages(h) in toasts(s), envd("RPE71")),
        ("RPE72 Edge: the second of three iterations failed: the JSON says failed, with 2 passed and 1 failed",
         rep(functional(vbase + "/nth/2/e72", "iterations:3,") + as_json_),
         lambda h, s: (data(h).get("verdict"), data(h)["summary"]["passed"], data(h)["summary"]["failed"], data(h)["steps"][0]["outcome"])
         == ("failed", 2, 1, "failed"), envd("RPE72")),
        ("RPE73 Edge: the JSON of a failed check has what was expected and what came", rep(functional(base + "/e73", "failcheck,") + as_json_),
         lambda h, s: data(h).get("failed_check") == {"step": "Get user", "expected": "body.json.user equals imam", "actual": "not present"},
         envd("RPE73")),
        ("RPE74 Edge: the CSV of three iterations numbers its rows #1 to #3", rep(functional(vbase + "/e74", "iterations:3,") + csv),
         lambda h, s: [l.split(",")[1] for l in text(h, "*.csv").splitlines()[1:]] == ["Get user #%d" % i for i in (1, 2, 3)], envd("RPE74")),
        ("RPE75 Edge: the summary of a run that failed its error limit names the status that failed it",
         rep(failing % "e75" + "exportreport:summary,x,"),
         lambda h, s: "FAILED: Errors were 50%" in text(h, "summary.txt") and "5 requests got 503 Service Unavailable" in text(h, "summary.txt"),
         envd("RPE75")),
        ("RPE76 Edge: the terminal text has ten histogram rows and both statuses", rep(failing % "e76" + "exportreport:terminal,x,"),
         lambda h, s: text(h, "terminal.txt").count("|") == 10 and "[200 OK]" in text(h, "terminal.txt")
         and "[503 Service Unavailable]   5 responses" in text(h, "terminal.txt"), envd("RPE76")),
        ("RPE77 Edge: the JSON's status codes add up to its requests, and the CSV has a row for each",
         rep(failing % "e77" + as_json_ + csv),
         lambda h, s: sum(data(h)["status_codes"].values()) == data(h)["summary"]["requests"] == len(text(h, "*.csv").splitlines()) - 1 == 10
         and data(h)["summary"]["failed"] == 5, envd("RPE77")),
        ("RPE78 Edge: the seconds of a timed run add up to its requests in the JSON",
         rep(loaded(vbase + "/e78", cmd="oha -z 3s -c 1 -q 5") + as_json_),
         lambda h, s: sum(t["requests"] for t in data(h)["timeline"]) == data(h)["summary"]["requests"] > 5, envd("RPE78")),
        ("RPE79 Edge: the JSON exported twice is the same file twice", rep(loaded(vbase + "/e79") + as_json_ + as_json_),
         lambda h, s: len(out(h, "*.json")) == 2 and len(set(open(p, "rb").read() for p in out(h, "*.json"))) == 1, envd("RPE79")),
        ("RPE80 Edge: the JSON of a run that didn't start has limits that measured nothing",
         rep(loaded(vbase + "/e80", after="loaddata:data/none.csv,x,") + as_json_),
         lambda h, s: data(h).get("limits") and all(l["actual"] is None and l["pass"] is False for l in data(h)["limits"])
         and data(h)["verdict"] != "passed", envd("RPE80")),
        ("RPE81 Edge: a test's JSON lists the variables it used by name, never by value",
         rep(functional(vbase + "/e81?k={{token}}") + as_json_),
         lambda h, s: data(h).get("variables") == ["token"] and SECRET not in text(h, "*.json"), envd("RPE81")),
        ("RPE82 Edge: emoji, Arabic and a combining accent in the names still make a PDF",
         rep(loaded(vbase + "/e82", pre="renamereq:%s," % odd, name="renameto:" + odd) + pdf),
         lambda h, s: is_pdf(h) and "Report saved" in toasts(s), envd("RPE82")),
        ("RPE83 Edge: the HTML of a run with a 300-line body has the command down to its last line", rep(long_run(html)),
         lambda h, s: "line000" in page(h) and "line299" in page(h), envd("RPE83")),
        ("RPE84 Edge: a run dated in the year 9999 opens and exports", rep(edited("e84", line(far), as_json_)),
         lambda h, s: "report=true" in s and len(out(h, "*.json")) == 1 and "9999" in data(h).get("started_at", ""), envd("RPE84")),
    ]
    return C.run_cases(tmp, "reports5", cases)


GROUPS = [
    ("ne5_tools", ("tools", "tool", "ne5", "negative", "edge"), tool_cases),
    ("ne5_tests", ("tests", "suite", "ne5", "negative", "edge"), test_cases),
    ("ne5_load", ("load", "loadtest", "ne5", "negative", "edge"), load_cases),
    ("ne5_reports", ("report", "reports", "ne5", "negative", "edge"), report_cases),
]
