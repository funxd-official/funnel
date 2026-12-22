"""A fourth round of negative and edge cases, part 3 of 3: everything around
the requests (Tools, Tests, load tests, reports, Git, accounts, updates,
layout, the palette). See e2e_ne4_requests.py."""

import base64
import collections
import glob
import hashlib
import http.server
import json
import os
import subprocess
import sys
import threading
import time
import zipfile

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write
from e2e_ne4_requests import W, alive, failed, files, more_server, resp, settings_file, tabs, toasts
from e2e_ne4_data import names, restart


# -------------------------------------------------------------------- Tools

def tool_cases(tmp):
    src = os.path.join(tmp, "ne", "tools4-src")
    os.makedirs(os.path.join(src, "afolder"), exist_ok=True)

    def f(name, data):
        return write(os.path.join(src, name), data if isinstance(data, bytes) else data.encode("utf-8"), "wb")

    b64 = lambda b: base64.b64encode(b).decode()
    pdf = b"%PDF-1.4\n" + b"1" * 300 + b"\n%%EOF\n"
    saved = lambda h: os.path.join(h, "saved")
    inside = lambda h: os.listdir(saved(h)) if os.path.isdir(saved(h)) else []

    def decode(path, extra=""):
        def setup(home):
            os.makedirs(saved(home), exist_ok=True)
            return "tool:decode,x,toolpaste:decode:%s,x,toolwait,x%s,dump" % (path, extra)
        return setup

    as_file = lambda name, data: decode(f(name, b64(data)))
    save = lambda name: ",toolname:%s,x,key:cmd+S,x,x" % name
    two = lambda l, r, mode="", pre="": ("%stools,x,%stoolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,dump"
                                         % (pre, mode, l, r))
    text_mode, sql_mode = "clickon:seg-Text,x,", "clickon:seg-SQL,x,"
    codec = lambda path, decode_it=False: "tool:codec,x,%stoolpaste:codec:%s,x,x,dump" % ("clickon:seg-Decode,x," if decode_it else "", path)
    encode = lambda path: "tool:encode,x,toolfile:encode:%s,x,toolwait,x,dump" % path
    result = lambda s: field(s, "tool_result")
    kind = lambda s: field(s, "tool_decoded_as")
    decoded = lambda s: field(s, "tool_decoded")
    out = lambda s: field(s, "tool_codec_output")
    refused = lambda s: "Couldn't open" in toasts(s) or field(s, "tool_encoded").startswith("None")
    long_a, long_b = "a" * 300000, "a" * 299999 + "b"
    lines_a = "".join("left line %d\n" % i for i in range(5000))
    lines_b = "".join("right row %d\n" % i for i in range(5000))
    wrapped = "\r\n".join(b64(b"hi there, this is a longer line of text to wrap")[i:i + 20] for i in range(0, 64, 20))
    not_sheet = os.path.join(src, "plain.zip")
    with zipfile.ZipFile(not_sheet, "w") as z:
        z.writestr("readme.txt", "just a zip")
    cases = [
        ("TLN51 Negative: Base64 with a NUL character in it decodes to no file", decode(f("n51.txt", b"aGk\x00=")),
         lambda h, s: alive(s) and decoded(s) == "None"),
        ("TLN52 Negative: one character alone isn't Base64", decode(f("n52.txt", "a")), lambda h, s: alive(s) and decoded(s) == "None"),
        ("TLN53 Negative: accented letters aren't Base64", decode(f("n53.txt", "aGkéé")),
         lambda h, s: alive(s) and decoded(s) == "None"),
        ("TLN54 Negative: a JSON with the same key twice compares without a crash",
         two(f("n54a.json", '{"a": 1, "a": 2}'), f("n54b.json", '{"a": 2}')), lambda h, s: alive(s)),
        ("TLN55 Negative: JSON nested 5000 deep on both sides doesn't crash", two(f("n55a.json", "[" * 5000 + "]" * 5000),
                                                                                f("n55b.json", "[" * 5000 + "1" + "]" * 5000)),
         lambda h, s: alive(s)),
        ("TLN56 Negative: two 300 KB lines that differ in the last letter don't hang", two(f("n56a.txt", long_a), f("n56b.txt", long_b), text_mode),
         lambda h, s: alive(s) and "busy=false" in field(s, "tool"), {"timeout": 180}),
        ("TLN57 Negative: two 5000-line texts with nothing in common don't hang", two(f("n57a.txt", lines_a), f("n57b.txt", lines_b), text_mode),
         lambda h, s: alive(s) and "busy=false" in field(s, "tool"), {"timeout": 180}),
        ("TLN58 Negative: an SQL text with a quote that never closes doesn't crash",
         two(f("n58a.sql", "SELECT 'abc FROM t"), f("n58b.sql", "SELECT 1"), sql_mode), lambda h, s: alive(s)),
        ("TLN59 Negative: File to Base64 of a file that isn't there says so", encode(os.path.join(src, "gone", "nope.bin")),
         lambda h, s: alive(s) and refused(s)),
        ("TLN60 Negative: File to Base64 of a folder isn't read", encode(os.path.join(src, "afolder")), lambda h, s: alive(s) and refused(s)),
        ("TLN61 Negative: File to Base64 of an empty file gives a data URL with nothing in it, no crash", encode(f("n61.bin", b"")),
         lambda h, s: alive(s) and field(s, "tool_output").startswith('"data:application/octet-stream;base64," len=37 ')),
        ("TLN62 Negative: a PNG opened as the left side of a compare doesn't crash",
         two(f("n62.png", C.H.tiny_png(2, 2)), f("n62.json", '{"a": 1}')), lambda h, s: alive(s)),
        ("TLN63 Negative: a tab in the file name saves one file, no crash", decode(f("n63.b64", b64(pdf)), save("a\tb.pdf")),
         lambda h, s: alive(s) and len(inside(h)) == 1),
        # ---- edge
        ("TLE51 Edge: three bytes encode exactly", encode(f("e51.bin", b"\x00\xff\x10")),
         lambda h, s: field(s, "tool_output").startswith('"data:application/octet-stream;base64,AP8Q" len=41 ')),
        ("TLE52 Edge: a 1 MB file encodes whole", encode(f("e52.bin", bytes(range(256)) * 4096)),
         lambda h, s: " len=%d " % (37 + 1398104) in field(s, "tool_output")),
        ("TLE53 Edge: a line break is encoded, not dropped", codec(f("e53.txt", "a\nb")), lambda h, s: out(s) == '"YQpi"'),
        ("TLE54 Edge: Base64 wrapped with Windows line ends decodes", codec(f("e54.txt", wrapped), True), lambda h, s: "hi there" in out(s)),
        ("TLE55 Edge: a JPEG is recognised", as_file("e55.b64", b"\xff\xd8\xff\xe0\x00\x10JFIF\x00" + b"\0" * 200), lambda h, s: "Jpg" in kind(s)),
        ("TLE56 Edge: a GIF is recognised", as_file("e56.b64", b"GIF89a" + b"\0" * 200), lambda h, s: "Gif" in kind(s)),
        ("TLE57 Edge: a WebP is recognised", as_file("e57.b64", b"RIFF\x24\x00\x00\x00WEBPVP8 " + b"\0" * 200), lambda h, s: "Webp" in kind(s)),
        ("TLE58 Edge: a zip that isn't a spreadsheet isn't called Excel", as_file("e58.b64", open(not_sheet, "rb").read()),
         lambda h, s: decoded(s) != "None" and "Xls" not in kind(s)),
        ("TLE59 Edge: plain text in Base64 decodes to a file of that text", as_file("e59.b64", b"just some words\n"),
         lambda h, s: "bytes=16" in decoded(s)),
        ("TLE60 Edge: the order of a JSON list matters", two(f("e60a.json", "[1, 2]"), f("e60b.json", "[2, 1]")),
         lambda h, s: result(s) != "None" and "changed=0 added=0 removed=0" not in result(s)),
        ("TLE61 Edge: JSON that differs only in its spacing is the same", two(f("e61a.json", '{"a":1,"b":[1,2]}'), f("e61b.json", '{ "a" : 1,\n "b" : [ 1, 2 ] }')),
         lambda h, s: "changed=0 added=0 removed=0" in result(s)),
        ("TLE62 Edge: texts that differ only in a last line break compare without a crash",
         two(f("e62a.txt", "a\nb"), f("e62b.txt", "a\nb\n"), text_mode), lambda h, s: alive(s)),
        ("TLE63 Edge: the same SQL twice has no changes", two(f("e63a.sql", "SELECT a FROM t WHERE x = 1"), f("e63b.sql", "SELECT a FROM t WHERE x = 1"), sql_mode),
         lambda h, s: "changed=0 added=0 removed=0" in result(s)),
        ("TLE64 Edge: two changed lines out of five", two(f("e64a.txt", "a\nb\nc\nd\ne\n"), f("e64b.txt", "a\nB\nc\nD\ne\n"), text_mode),
         lambda h, s: "changed=2 " in result(s)),
        ("TLE65 Edge: a 20-digit number that is the same on both sides is no change",
         two(f("e65a.json", '{"id": 12345678901234567890}'), f("e65b.json", '{"id": 12345678901234567890}')),
         lambda h, s: "changed=0 added=0 removed=0" in result(s)),
        ("TLE66 Edge: a compare in a 700x500 window", two(f("e66a.json", '{"a": 1}'), f("e66b.json", '{"a": 2}'), pre="winsize:700:500,"),
         lambda h, s: "changed=1 " in result(s)),
    ]
    with_dir = [(c[0], c[1], c[2], dict(c[3] if len(c) > 3 else {}, env={"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "tools4", c[0].split()[0], "saved")}))
                for c in cases]
    return C.run_cases(tmp, "tools4", with_dir)


# -------------------------------------------------------------------- Tests

def test_cases(tmp):
    base, rec = C.neg_server()
    mbase, _ = more_server()
    cert, key = C.make_cert(os.path.join(tmp, "ne", "tests4-certs"))
    tls_port = C.tls_server(cert, key)
    runs = lambda s: field(s, "runs")
    failed_run = lambda s: "failed" in runs(s).lower()
    ran = lambda s: runs(s) not in ("", "[]")

    def suite(before, tabs_setup):
        return tabs_setup.replace("%s", base) + "newtest,close," + before

    def scripted(tag, code):
        def setup(home):
            p = write(os.path.join(home, "after.js"), code)
            return "sample,tab:1,seturl:%s/%s,scriptfile:after:%s,x,newtest,close,addtest:1," % (base, tag, p) + run
        return setup

    run = "x,runtest,testwait,x,dump"
    one = lambda path, before="addtest:1,", pre="": suite(before, "sample,tab:1,%sseturl:%%s%s,x," % (pre, path)) + run
    paths = lambda tag: [g[1] for g in rec.hits(tag)]
    cases = [
        ("TSN51 Negative: a wrong {{$randomInt x}} in a step fails the run, nothing is sent", one("/t51n/{{$randomInt x}}"),
         lambda h, s: failed_run(s) and rec.hits("/t51n") == []),
        ("TSN52 Negative: a time limit of 0 ms fails the step", one("/t52n", "addtest:1,asserttime:0,"), lambda h, s: failed_run(s)),
        ("TSN53 Negative: a time limit that is a word fails the step, no crash", one("/t53n", "addtest:1,asserttime:fast,"),
         lambda h, s: failed_run(s)),
        ("TSN54 Negative: a time limit below zero fails the step", one("/t54n", "addtest:1,asserttime:-5,"), lambda h, s: failed_run(s)),
        ("TSN55 Negative: a step to a server with a self-signed certificate fails",
         "sample,tab:1,seturl:https://localhost:%d/t55n,x,newtest,close,addtest:1," % tls_port + run, lambda h, s: failed_run(s)),
        ("TSN56 Negative: a step with a missing {{variable}} fails and isn't sent", one("/t56n/{{nope56}}"),
         lambda h, s: failed_run(s) and rec.hits("/t56n") == []),
        ("TSN57 Negative: a step slower than its request's timeout fails", one("/delay/3?t57n", pre="timeout:1,"), lambda h, s: failed_run(s)),
        ("TSN58 Negative: a check that can't pass fails all three iterations", one("/t58n", "addtest:1,failcheck,iterations:3,"),
         lambda h, s: failed_run(s) and len(rec.hits("/t58n")) == 3),
        ("TSN59 Negative: a capture path of only dots doesn't crash the run",
         suite("addtest:1,addtest:2,capture:0:v59:...,", "sample,tab:1,seturl:%s/token/t59n,tab:2,seturl:%s/t59m,x,") + run,
         lambda h, s: alive(s) and ran(s)),
        ("TSN60 Negative: a capture into no name makes no nameless variable",
         suite("addtest:1,capture:0::data.token,", "sample,tab:1,seturl:%s/token/t60n,x,") + run,
         lambda h, s: alive(s) and ran(s) and '""' not in field(s, "variables")),
        ("TSN61 Negative: a capture on a step that isn't there adds nothing, no crash",
         suite("addtest:1,capture:99:v61:data.token,", "sample,tab:1,seturl:%s/token/t61n,x,") + run, lambda h, s: alive(s) and ran(s)),
        ("TSN62 Negative: a time limit and Run on a test with no steps is harmless", "sample,newtest,close,asserttime:5," + run,
         lambda h, s: alive(s)),
        ("TSN63 Negative: a body check on a 204 fails instead of crashing", one("/status/204?t63n", "addtest:1,failcheck,"),
         lambda h, s: failed_run(s)),
        ("TSN64 Negative: a body check on broken JSON fails instead of crashing", one("/badjson/t64n", "addtest:1,failcheck,"),
         lambda h, s: failed_run(s)),
        ("TSN65 Negative: a body check on a binary answer fails instead of crashing", one("/binary/t65n", "addtest:1,failcheck,"),
         lambda h, s: failed_run(s)),
        # ---- edge
        ("TSE51 Edge: every iteration draws its own {{$randomInt}}", one("/t51e/{{$randomInt 1 1000000000}}", "addtest:1,iterations:3,"),
         lambda h, s: len(paths("/t51e/")) == 3 and len(set(paths("/t51e/"))) == 3),
        ("TSE52 Edge: a one-hour time limit passes", one("/t52e", "addtest:1,asserttime:3600000,"), lambda h, s: ran(s) and not failed_run(s)),
        ("TSE53 Edge: a captured number is used in the next URL",
         suite("addtest:1,addtest:2,capture:0:n53:data.n,", "sample,tab:1,seturl:%s/token/t53,tab:2,seturl:%s/t53b/{{n53}},x,") + run,
         lambda h, s: paths("/t53b/") == ["/t53b/5"]),
        ("TSE54 Edge: a captured text with spaces still makes a URL that is sent",
         suite("addtest:1,addtest:2,capture:0:s54:s,", "sample,tab:1,seturl:" + mbase + "/vals/t54,tab:2,seturl:%s/t54b/{{s54}},x,") + run,
         lambda h, s: len(paths("/t54b/")) == 1 and "{{" not in paths("/t54b/")[0]),
        ("TSE55 Edge: a value captured in step 1 is still there in step 3",
         suite("addtest:1,addtest:2,addtest:3,capture:0:tok55:data.token,",
               "sample,tab:1,seturl:%s/token/t55,tab:2,seturl:%s/t55b,tab:3,seturl:%s/t55c/{{tok55}},x,") + run,
         lambda h, s: paths("/t55c/") == ["/t55c/t-1"]),
        ("TSE56 Edge: a POST step sends its body", suite("addtest:2,", "sample,tab:2,seturl:%s/t56e,x,") + run,
         lambda h, s: [(g[0], b"remember" in g[3]) for g in rec.hits("/t56e")] == [("POST", True)]),
        ("TSE57 Edge: a DELETE step is sent as a DELETE", suite("addtest:3,", "sample,tab:3,seturl:%s/t57e,x,") + run,
         lambda h, s: [g[0] for g in rec.hits("/t57e")] == ["DELETE"]),
        ("TSE58 Edge: a step whose After script test passes, passes", scripted("t58e", "funnel.test('ok58', () => funnel.expect(1).to.equal(1));"),
         lambda h, s: ran(s) and not failed_run(s)),
        ("TSE59 Edge: a step whose After script test fails, fails the run",
         scripted("t59e", "funnel.test('bad59', () => funnel.expect(1).to.equal(2));"), lambda h, s: failed_run(s)),
        ("TSE60 Edge: with two tests, Run runs the one that is open",
         "sample,tab:1,seturl:%s/t60a,tab:3,seturl:%s/t60b,x,newtest,close,addtest:1,newtest,close,addtest:3," % (base, base) + run,
         lambda h, s: len(rec.hits("/t60b")) == 1 and rec.hits("/t60a") == []),
        ("TSE61 Edge: two runs of a test are two runs in the list", one("/t61e").replace(run, "x,runtest,testwait,x,runtest,testwait,x,dump"),
         lambda h, s: len(C.json_list(runs(s))) == 2 and len(rec.hits("/t61e")) == 2),
        ("TSE62 Edge: a step answering 201 passes", one("/status/201?t62e"), lambda h, s: ran(s) and not failed_run(s)),
        ("TSE63 Edge: steps run in the order they were added, not the order of the collection",
         suite("addtest:3,addtest:1,", "sample,tab:1,seturl:%s/t63/get,tab:3,seturl:%s/t63/del,x,") + run,
         lambda h, s: paths("/t63/") == ["/t63/del", "/t63/get"]),
        ("TSE64 Edge: a value captured from a gRPC answer is used by a REST step",
         "sample,tab:0,setaddr:{grpc},tab:1,seturl:%s/t64/{{g64}},x,newtest,close,addtest:0,addtest:1,capture:0:g64:reply," % base + run,
         lambda h, s: len(paths("/t64/")) == 1 and "hello" in paths("/t64/")[0]),
    ]
    return C.run_cases(tmp, "tests4", cases)


# ------------------------------------------------------------- Load tests

def load_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()
    silent = C.silent_port()

    def load(url, cmd, extra="", data=None, tab=1, pre=None):
        def setup(home):
            seturl = "setaddr:{grpc}" if tab == 0 else "seturl:%s" % url
            steps = "sample,tab:%d,%s,%sx,newload:%d,close,loadcmd:%s,x," % (tab, seturl, pre(home) if pre else "", tab, cmd)
            if data is not None:
                rows = os.path.join(home, "workspace", "data", "rows.csv")
                if data == "folder":
                    os.makedirs(rows, exist_ok=True)
                elif isinstance(data, bytes):
                    write(rows, data, "wb")
                else:
                    write(rows, data, newline="")
                steps += "loaddata:data/rows.csv,x,"
            return steps + extra + "dump"
        return setup

    message = lambda home: "setmsgfile:%s," % write(os.path.join(home, "m.json"), '{"greeting": "n{{$randomInt 2 99}}"}')
    runs = lambda s: field(s, "load_runs")
    command = lambda s: field(s, "load_command")
    tests = lambda s: field(s, "load_tests")
    go = "runload,loadwait,x,"
    clean = lambda tag: lbase + "/clean/" + tag
    per_path = lambda tag: sorted(collections.Counter(g[1] for g in rec.hits(tag)).values())
    cases = [
        ("LDN51 Negative: a duration too long to count in a pasted command doesn't crash", load(clean("n51"), "oha -z 400000000000000000m -c 1"),
         lambda h, s: alive(s)),
        ("LDN52 Negative: a huge rate for a huge duration doesn't crash the estimate",
         load(clean("n52"), "oha -z 9999999999999s -q 4000000000 -c 1"), lambda h, s: alive(s)),
        ("LDN53 Negative: the longest duration a number can hold starts, stops and doesn't crash",
         load(clean("n53"), "oha -z 18446744073709551615s -c 1", "runload,x,x,stopload,x,x,x,"), lambda h, s: "running=false" in s,
         {"timeout": 90}),
        ("LDN54 Negative: a timeout too large for the form isn't read as no timeout", load(clean("n54"), "oha -n 2 -c 1 -t 4294967296s"),
         lambda h, s: " -t " in command(s)),
        ("LDN55 Negative: a rate far below one a second doesn't wait for hours", load(clean("n55"), "oha -n 2 -c 1 -q 0.0001", go),
         lambda h, s: "count=2" in runs(s)),
        ("LDN56 Negative: a data file that is a folder doesn't start, no crash", load(base + "/n56/{{u}}", "oha -n 2 -c 1", go, data="folder"),
         lambda h, s: alive(s) and rec.hits("/n56") == []),
        ("LDN57 Negative: a data file of binary junk doesn't crash", load(base + "/n57/{{u}}", "oha -n 2 -c 1", go, data=bytes(range(256)) * 8),
         lambda h, s: alive(s) and "running=false" in s),
        ("LDN58 Negative: a row with fewer cells than the header doesn't crash",
         load(base + "/n58/{{a}}/{{b}}", "oha -n 2 -c 1", go, data="a,b\n1\n2,3\n"), lambda h, s: alive(s) and "running=false" in s),
        ("LDN59 Negative: a column with no name doesn't crash", load(base + "/n59/{{x}}", "oha -n 2 -c 1", go, data=",x\n1,2\n3,4\n"),
         lambda h, s: alive(s) and "running=false" in s),
        ("LDN60 Negative: a run whose only call never got an answer fails its limits",
         load("http://127.0.0.1:%d/n60" % silent, "oha -z 2s -c 1", "loadlimits:1:1:1:0,x," + go),
         lambda h, s: "Failed" in runs(s) and "Passed" not in runs(s) and "running=false" in s, {"timeout": 90}),
        ("LDN61 Negative: a load test of a request with no URL doesn't start",
         "sample,tab:1,seturl:,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,x,x,x,dump", lambda h, s: alive(s) and "count=2" not in runs(s)),
        ("LDN62 Negative: deleting a load test while it runs doesn't crash",
         load(lbase + "/sleep/200", "oha -z 20s -c 2", "runload,x,x,deleteload,x,confirm,x,x,x,stopload,x,x,"), lambda h, s: alive(s),
         {"timeout": 90}),
        ("LDN63 Negative: a load test whose request was deleted doesn't start",
         "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,tab:1,delete,x,confirm,x,runload,x,x,x,dump" % clean("n63"),
         lambda h, s: alive(s) and "count=2" not in runs(s)),
        # ---- edge
        ("LDE51 Edge: -z 1h is an hour", load(clean("e51"), "oha -z 1h -c 1"), lambda h, s: "Seconds(3600)" in tests(s)),
        ("LDE52 Edge: -z 1m30s is 90 seconds", load(clean("e52"), "oha -z 1m30s -c 1"), lambda h, s: "Seconds(90)" in tests(s)),
        ("LDE53 Edge: {{$randomInt}} in the URL gives the calls different numbers",
         load(base + "/e53/{{$randomInt 1 1000000000}}", "oha -n 20 -c 2", go), lambda h, s: len(set(g[1] for g in rec.hits("/e53/"))) >= 15),
        ("LDE54 Edge: {{$randomInt}} in a gRPC message is written as ghz's own template",
         load(None, "ghz -n 4 -c 1", tab=0, pre=message), lambda h, s: "{{randomInt 2 100}}" in command(s)),
        ("LDE55 Edge: a gRPC load test with {{$randomInt}} runs clean", load(None, "ghz -n 4 -c 1", go, tab=0, pre=message),
         lambda h, s: "count=4 failed=0" in runs(s)),
        ("LDE56 Edge: -n=7 -c=2 written with equals signs", load(clean("e56"), "oha -n=7 -c=2"), lambda h, s: "Requests(7) c=2" in tests(s)),
        ("LDE57 Edge: a gRPC ramp from 1 to 4 workers makes every call",
         load(None, "ghz -n 20 -c 4 --concurrency-start 1 --concurrency-step-duration 2s", go, tab=0), lambda h, s: "count=20" in runs(s),
         {"timeout": 90}),
        ("LDE58 Edge: a note line above the pasted command is skipped", load(clean("e58"), "# a note\noha -n 5 -c 1"),
         lambda h, s: "Requests(5)" in tests(s)),
        ("LDE59 Edge: an average under 10 s passes", load(clean("e59"), "oha -n 5 -c 1", "loadlimits:10000:-:-:-,x," + go),
         lambda h, s: "Passed" in runs(s)),
        ("LDE60 Edge: an error limit of 100% doesn't fail a run on its errors",
         load("http://%s/e60" % CLOSED, "oha -n 3 -c 1", "loadlimits:-:-:-:100,x," + go),
         lambda h, s: "running=false" in s and "errors" not in runs(s), {"timeout": 90}),
        ("LDE61 Edge: a p99 limit shows in 'pass if'", load(clean("e61"), "oha -n 5 -c 1", "loadlimits:-:-:250:-,x,"),
         lambda h, s: "p99 < 250 ms" in field(s, "load_config")),
        ("LDE62 Edge: with two load tests, Run runs one",
         "sample,tab:1,seturl:%s,x,newload:1,close,newload:1,close,loadcmd:oha -n 3 -c 1,x,runload,loadwait,x,dump" % clean("e62"),
         lambda h, s: len(C.json_list(tests(s))) == 2 and len(C.json_list(runs(s))) == 1 and "count=3" in runs(s)),
        ("LDE63 Edge: three rows (a quoted comma, CJK, plain) are each sent twice in six calls",
         load(base + "/e63/{{u}}", "oha -n 6 -c 2", go, data='u\n"a,b"\n日本\nplain\n'), lambda h, s: per_path("/e63/") == [2, 2, 2]),
        ("LDE64 Edge: the Terminal opened for a run and closed after it", load(clean("e64"), "oha -n 5 -c 1", "terminal:open,x," + go + "terminal:close,x,"),
         lambda h, s: "terminal_open=false" in s and "count=5" in runs(s)),
        ("LDE65 Edge: the older of two runs opens as a report", load(clean("e65"), "oha -n 3 -c 1", go + go + "openrun:1,x,"),
         lambda h, s: "report=true" in s and len(C.json_list(runs(s))) == 2),
    ]
    return C.run_cases(tmp, "load4", cases)


# ---------------------------------------------------------- Export reports

def report_cases(tmp):
    lbase = C.H.load_server()
    base, _ = C.neg_server()
    silent = C.silent_port()
    shared = os.path.join(tmp, "ne", "reports4-src")

    def rep(steps):
        def setup(home):
            os.makedirs(os.path.join(home, "out"), exist_ok=True)
            return (steps(home) if callable(steps) else steps) + "dump"
        return setup

    def loaded(url, pre="", cmd="oha -n 10 -c 2", after=""):
        return "sample,tab:1,%sseturl:%s,x,newload:1,close,loadcmd:%s,x,%srunload,loadwait,x," % (pre, url, cmd, after)

    def header(name, value):
        return "kvjson:on,kvjsonfile:%s,x," % write(os.path.join(shared, name + ".json"), json.dumps({"Private-Token": value}))

    def with_rows(home):
        write(os.path.join(home, "workspace", "data", "rows.csv"), "u\nana\nbo\n", newline="")
        return ("sample,tab:1,seturl:%s/e60/{{u}},x,newload:1,close,loadcmd:oha -n 4 -c 1,x,loaddata:data/rows.csv,x,runload,loadwait,x,%s"
                % (base, html))

    html = "exportreport:html,x,x,"
    clean = lambda tag: lbase + "/clean/" + tag
    out = lambda h, pat="*": glob.glob(os.path.join(h, "out", pat))
    text = lambda h, pat: C.read_all(out(h, pat))
    page = lambda h: text(h, "*.html")
    envd = lambda name, **more: dict({"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports4", name, "out")}}, **more)
    as_json = lambda h: json.loads(text(h, "*.json") or "{}")
    functional = lambda url, before="": "sample,tab:1,seturl:%s,x,newtest,close,addtest:1,%sx,runtest,testwait,x,%s" % (url, before, html)
    cases = [
        ("RPN51 Negative: Export HTML with no run open writes nothing", rep("sample,tests,x," + html), lambda h, s: out(h) == [], envd("RPN51")),
        ("RPN52 Negative: a <script> in a request name is not a script in the HTML report",
         rep(loaded(clean("r52"), pre="renamereq:<script>alert(52)</script>,") + html),
         lambda h, s: page(h) != "" and "<script>alert(52)" not in page(h), envd("RPN52")),
        ("RPN53 Negative: markup in a URL is not markup in the HTML report",
         rep(loaded(clean("r53") + "?q=\"><svg/onload=alert(53)>") + html),
         lambda h, s: page(h) != "" and "<svg/onload" not in page(h), envd("RPN53")),
        ("RPN54 Negative: a Bearer token never reaches the HTML report", rep(loaded(clean("r54"), pre="bearer:tok-r54-secret,") + html),
         lambda h, s: page(h) != "" and "tok-r54-secret" not in page(h), envd("RPN54")),
        ("RPN55 Negative: an environment secret in the URL never reaches the HTML report", rep(loaded(clean("r55") + "?k={{token}}") + html),
         lambda h, s: page(h) != "" and "staging-token-3f1a" not in page(h), envd("RPN55")),
        ("RPN56 Negative: a Private-Token header never reaches the HTML report",
         rep(loaded(clean("r56"), pre=header("r56", "glpat-r56-secret")) + html),
         lambda h, s: page(h) != "" and "glpat-r56-secret" not in page(h), envd("RPN56")),
        ("RPN57 Negative: a Private-Token header never reaches the copied terminal output",
         rep(loaded(clean("r57"), pre=header("r57", "glpat-r57-secret")) + "exportreport:terminal,x,"),
         lambda h, s: "Summary:" in text(h, "terminal.txt") and "glpat-r57-secret" not in text(h, "terminal.txt"), envd("RPN57")),
        ("RPN58 Negative: a report folder that is a file says the HTML couldn't be saved",
         lambda home: (write(os.path.join(home, "blocked"), "a file"), loaded(clean("r58")) + html + "dump")[1],
         lambda h, s: alive(s) and "Report saved" not in toasts(s),
         {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports4", "RPN58", "blocked")}}),
        ("RPN59 Negative: a run where no call finished still exports a page",
         rep(loaded("http://127.0.0.1:%d/r59" % silent, cmd="oha -z 2s -c 1") + html),
         lambda h, s: page(h).lower().startswith("<!doctype html>"), envd("RPN59", timeout=90)),
        ("RPN60 Negative: a stopped run's HTML says it was stopped",
         rep("sample,tab:1,seturl:%s/sleep/200,x,newload:1,close,loadcmd:oha -z 30s -c 2,x,runload,x,x,stopload,x,x,%s" % (lbase, html)),
         lambda h, s: "Stopped" in page(h), envd("RPN60", timeout=90)),
        ("RPN61 Negative: Export HTML twice in a row keeps both files", rep(loaded(clean("r61")) + html + html),
         lambda h, s: len(out(h, "*.html")) == 2, envd("RPN61")),
        ("RPN62 Negative: a functional run that failed exports its failure as HTML", rep(functional("http://%s/r62" % CLOSED)),
         lambda h, s: "Scenario test report" in page(h) and "ailed" in page(h), envd("RPN62")),
        ("RPN63 Negative: markup in a test's name is not markup in the HTML report",
         rep(functional(clean("r63"), "renametest:x,renameto:<b>bold63</b>,")),
         lambda h, s: "bold63" in page(h) and "<b>bold63</b>" not in page(h), envd("RPN63")),
        # ---- edge
        ("RPE51 Edge: the HTML report loads nothing from the internet", rep(loaded(clean("e51")) + html),
         lambda h, s: page(h) != "" and 'src="http' not in page(h) and "<link" not in page(h) and "@import" not in page(h), envd("RPE51")),
        ("RPE52 Edge: the HTML report has the command to run it again", rep(loaded(clean("e52")) + html),
         lambda h, s: 'id="cmd"' in page(h) and "oha" in page(h), envd("RPE52")),
        ("RPE53 Edge: a CJK request name is readable in the HTML report", rep(loaded(clean("e53"), pre="renamereq:注文 五三,") + html),
         lambda h, s: "注文 五三" in page(h) and "utf-8" in page(h)[:600].lower(), envd("RPE53")),
        ("RPE54 Edge: the HTML file is named after the report", rep(loaded(clean("e54")) + html),
         lambda h, s: [os.path.basename(p).startswith("Funnel Report - Load Test") for p in out(h, "*.html")] == [True], envd("RPE54")),
        ("RPE55 Edge: 503 answers are in the HTML report's status codes", rep(loaded(lbase + "/e55", cmd="oha -n 50 -c 2") + html),
         lambda h, s: "503" in page(h), envd("RPE55")),
        ("RPE56 Edge: a functional run of three iterations exports as HTML", rep(functional(clean("e56"), "iterations:3,")),
         lambda h, s: "Scenario test report" in page(h) and "Second by second" not in page(h), envd("RPE56")),
        ("RPE57 Edge: the JSON and the HTML of one run are both written and count the same calls",
         rep(loaded(clean("e57")) + "exportreport:json,x,x," + html),
         lambda h, s: as_json(h).get("summary", {}).get("requests") == 10 and page(h) != "", envd("RPE57")),
        ("RPE58 Edge: the limits of a run are in its HTML report", rep(loaded(clean("e58"), after="loadlimits:1000:-:-:5,x,") + html),
         lambda h, s: "5%" in page(h) and "1000" in page(h), envd("RPE58")),
        ("RPE59 Edge: a gRPC load run exports as HTML with its ghz command",
         rep("sample,tab:0,setaddr:{grpc},x,newload:0,close,loadcmd:ghz -n 6 -c 1,x,runload,loadwait,x," + html),
         lambda h, s: "Load test report" in page(h) and "ghz" in page(h), envd("RPE59")),
        ("RPE60 Edge: a run fed from a data file exports as HTML", rep(with_rows),
         lambda h, s: "Load test report" in page(h) and "count=4" in field(s, "load_runs"), envd("RPE60")),
        ("RPE61 Edge: a run with {{$randomInt}} in its URL exports as HTML", rep(loaded(clean("e61") + "/{{$randomInt 1 9}}") + html),
         lambda h, s: "Load test report" in page(h), envd("RPE61")),
        ("RPE62 Edge: the HTML of 2000 calls stays under 5 MB", rep(loaded(clean("e62"), cmd="oha -n 2000 -c 20") + html),
         lambda h, s: [0 < os.path.getsize(p) < 5000000 for p in out(h, "*.html")] == [True], envd("RPE62", timeout=150)),
        ("RPE63 Edge: PDF, HTML, JSON and CSV of one run, one after the other",
         rep(loaded(clean("e63")) + "exportreport:pdf,x,x,x," + html + "exportreport:json,x,x,exportreport:csv,x,x,"),
         lambda h, s: [len(out(h, p)) for p in ("*.pdf", "*.html", "*.json", "*.csv")] == [1, 1, 1, 1], envd("RPE63")),
    ]
    return C.run_cases(tmp, "reports4", cases)


# ---------------------------------------------------------------------- Git

def git_cases(tmp):
    root = os.path.join(tmp, "ne", "git4-remotes")
    os.makedirs(root, exist_ok=True)

    def bare(name):
        p = os.path.join(root, name + ".git")
        if not os.path.exists(p):
            subprocess.run(["git", "init", "-q", "--bare", p], check=True)
        return p

    def ignoring(home):
        write(os.path.join(home, "workspace", ".gitignore"), "ignored.tmp\n")
        write(os.path.join(home, "workspace", "ignored.tmp"), "scratch")
        return connect % bare("e61") + "gitrefresh,gitwait,x,dump"

    connect = "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,"
    run = lambda *a: subprocess.run(list(a), capture_output=True, encoding="utf-8", errors="replace").stdout
    git = lambda h, *a: run("git", "-C", os.path.join(h, "workspace"), *a)
    branches = lambda h: [b for b in git(h, "branch", "--format=%(refname:short)").split("\n") if b]
    log = lambda h, *a: git(h, "log", "--format=%s", *a)
    one = "gitmsg:one,gitcommit,gitwait,"
    edit = "tab:1,seturl:http://x.test/%s,x,x,git,gitrefresh,gitwait,"
    branch = lambda tag, name: (lambda home: connect % bare(tag) + one + "gitbranch:%s,gitwait,x,dump" % name)
    message = lambda tag, text: (lambda home: connect % bare(tag) + "gitmsg:%s,gitcommit,gitwait,x,dump" % text)
    refused = lambda name: (lambda h, s: alive(s) and name not in branches(h) and len(branches(h)) == 1)
    made = lambda name: (lambda h, s: name in branches(h))
    with_two = lambda h: [b for b in branches(h) if "two" in log(h, b)]
    cases = [
        ("GTN51 Negative: a branch name with a colon is refused", branch("n51", "a:b"), refused("a:b")),
        ("GTN52 Negative: a branch name with ^ is refused", branch("n52", "a^b"), refused("a^b")),
        ("GTN53 Negative: a branch name with a backslash is refused", branch("n53", "a\\b"), refused("a\\b")),
        ("GTN54 Negative: a branch can't be named HEAD", branch("n54", "HEAD"), refused("HEAD")),
        ("GTN55 Negative: a branch name ending in a slash is refused", branch("n55", "feat/"), refused("feat/")),
        ("GTN56 Negative: a branch name with @{ is refused", branch("n56", "a@{b"), refused("a@{b")),
        ("GTN57 Negative: a branch with no name isn't made", branch("n57", ""), lambda h, s: alive(s) and len(branches(h)) == 1),
        ("GTN58 Negative: a branch that is already there isn't made twice",
         lambda home: connect % bare("n58") + one + "gitbranch:dup58,gitwait,x,gitbranch:dup58,gitwait,x,dump",
         lambda h, s: alive(s) and branches(h).count("dup58") == 1),
        ("GTN59 Negative: a message of only a line break doesn't commit", message("n59", "\n"), lambda h, s: log(h).strip() == ""),
        ("GTN60 Negative: 'not a url' as the remote doesn't crash", lambda home: connect % "not a url" + "x,dump", lambda h, s: alive(s)),
        ("GTN61 Negative: Pull from a remote with nothing in it keeps the commit",
         lambda home: connect % bare("n61") + one + "gitpull,gitwait,x,dump", lambda h, s: alive(s) and "one" in log(h)),
        ("GTN62 Negative: Discard with nothing picked is harmless", lambda home: connect % bare("n62") + one + "gitdiscard,gitwait,x,dump",
         lambda h, s: alive(s) and "Get user" in C.read_all(files(h))),
        ("GTN63 Negative: Restore of the only commit loses nothing",
         lambda home: connect % bare("n63") + one + "gitcommits,x,gitselcommit:99,x,gitrestore,gitwait,x,dump",
         lambda h, s: alive(s) and "Get user" in C.read_all(files(h))),
        ("GTN64 Negative: switching branches with an edit not committed never loses the edit",
         lambda home: connect % bare("n64") + one + "gitbranch:side64,gitwait," + edit % "kept64" + "gitswitch:main,gitwait,gitswitch:master,gitwait,x,dump",
         lambda h, s: alive(s) and ("kept64" in C.read_all(files(h)) or "kept64" in git(h, "stash", "show", "-p")
                                    or field(s, "dialog").startswith("git-switch"))),
        # ---- edge
        ("GTE51 Edge: a branch name with dots and dashes", branch("e51", "release-1.2.x"), made("release-1.2.x")),
        ("GTE52 Edge: a branch named like a year", branch("e52", "2026"), made("2026")),
        ("GTE53 Edge: a message that starts with # is kept, not read as a comment", message("e53", "#51 fix the login"),
         lambda h, s: "#51 fix the login" in log(h)),
        ("GTE54 Edge: a message that starts with a dash is a message, not an option", message("e54", "-m trick"),
         lambda h, s: "-m trick" in log(h)),
        ("GTE55 Edge: two spaces inside a message are kept", message("e55", "a  b"), lambda h, s: "a  b" in log(h)),
        ("GTE56 Edge: a commit made on a new branch is on one branch only",
         lambda home: connect % bare("e56") + one + "gitbranch:side56,gitwait," + edit % "e56" + "gitmsg:two,gitcommit,gitwait,x,dump",
         lambda h, s: len(branches(h)) == 2 and len(with_two(h)) == 1),
        ("GTE57 Edge: Discard of a request made after the commit removes the change",
         lambda home: connect % bare("e57") + one + "new,x,x,git,gitrefresh,gitwait,gitsel:0,x,gitdiscard,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") == "[]"),
        ("GTE58 Edge: Commit & Push puts the commit on the remote",
         lambda home: connect % bare("e58") + "gitmsg:pushed58,gitcommitpush,gitwait,x,x,dump",
         lambda h, s: "pushed58" in run("git", "--git-dir", bare("e58"), "log", "--all", "--format=%s")),
        ("GTE59 Edge: after a push there is nothing ahead or behind",
         lambda home: connect % bare("e59") + "gitmsg:pushed59,gitcommitpush,gitwait,x,gitfetch,gitwait,x,dump",
         lambda h, s: "ahead=0 behind=0" in s),
        ("GTE60 Edge: the newest commit lists what it changed",
         lambda home: connect % bare("e60") + one + "gitcommits,x,gitselcommit:0,x,x,dump", lambda h, s: field(s, "git_commit_items") not in ("", "[]")),
        ("GTE61 Edge: a file in .gitignore isn't listed as a change", ignoring,
         lambda h, s: "ignored.tmp" not in field(s, "git_changes") and field(s, "git_changes") != ""),
        ("GTE62 Edge: Disconnect keeps the collection files",
         lambda home: connect % bare("e62") + one + "disconnect,x,disconnectok,gitwait,x,dump", lambda h, s: "Get user" in C.read_all(files(h))),
        ("GTE63 Edge: two new branches are both there",
         lambda home: connect % bare("e63") + one + "gitbranch:first63,gitwait,x,gitbranch:second63,gitwait,x,dump",
         lambda h, s: "first63" in branches(h) and "second63" in branches(h)),
        ("GTE64 Edge: the second paragraph of a message is kept", message("e64", "subject64\n\nbody64 line"),
         lambda h, s: "body64 line" in git(h, "log", "--format=%B")),
    ]
    return C.run_cases(tmp, "git4", cases)


# ----------------------------------------------------------------- Accounts

def fake_gitlab(body, code=200, extra=(), delay=0.0, chunked=False):
    """A GitLab whose /api/v4/user answers `body` to any token."""
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            if delay:
                time.sleep(delay)
            user = self.path.split("?")[0].endswith("/user")
            data = body if user else b"[]"
            self.send_response(code if user else 200)
            self.send_header("Content-Type", "application/json")
            if chunked and user:
                self.send_header("Transfer-Encoding", "chunked")
            else:
                self.send_header("Content-Length", str(len(data)))
            for k, v in extra:
                self.send_header(k, v.replace("{path}", self.path))
            self.end_headers()
            if chunked and user:
                for i in range(0, len(data), 5):
                    self.wfile.write(b"%x\r\n%s\r\n" % (len(data[i:i + 5]), data[i:i + 5]))
                self.wfile.write(b"0\r\n\r\n")
            else:
                self.wfile.write(data)

        do_POST = do_GET

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1]


def account_cases(tmp):
    base, base2 = C.H.edge_server(), C.H.edge_server()
    nbase, nrec = C.neg_server()
    hangup = C.raw_server(b"")
    accounts = lambda s: field(s, "accounts")
    connected = lambda s: accounts(s).count("Connected")
    sign = "signin:gitlab:%s,x,signintoken:%s,signinstart,x,x,x,x,"
    bitbucket = "signin:bitbucket:%s,x,signintoken:bb-good,signinstart,x,x,x,x," % base
    lab = lambda body, **kw: sign % (fake_gitlab(body if isinstance(body, bytes) else json.dumps(body).encode(), **kw), "glpat-any") + "dump"
    none = lambda h, s: alive(s) and connected(s) == 0
    user = {"username": "u", "name": "N"}
    cases = [
        ("ACN51 Negative: a GitLab that answers 200 with nothing adds no account", lab(b""), none),
        ("ACN52 Negative: a GitLab that answers a list for the user adds no account", lab(b"[]"), none),
        ("ACN53 Negative: a user without a username adds no account", lab({"id": 1}), none),
        ("ACN54 Negative: a GitLab that redirects to itself for ever adds no account, no hang",
         lab(b"", code=302, extra=(("Location", "{path}"),)), none),
        ("ACN55 Negative: a 401 with an HTML page adds no account", lab(b"<html><body>Sign in</body></html>", code=401), none),
        ("ACN56 Negative: a GitLab that hangs up at once adds no account", sign % ("http://127.0.0.1:%d" % hangup, "glpat-any") + "dump", none),
        ("ACN57 Negative: a user answer cut off halfway adds no account", lab(b'{"username": "cu'), none),
        ("ACN58 Negative: a 2 MB username doesn't crash the Accounts page", lab({"username": "u" * 2000000, "name": "N"}).replace("dump", "accounts,x,dump"),
         lambda h, s: alive(s)),
        ("ACN59 Negative: a username that is null adds no account", lab({"username": None, "name": "N"}), none),
        ("ACN60 Negative: a line break in a token can't add a header", sign % (nbase, "glpat-good\r\nX-Evil: 1") + "dump",
         lambda h, s: alive(s) and nrec.header("", "x-evil") == []),
        ("ACN61 Negative: a token of emoji adds no account, no crash", sign % (base, "🚀🚀🚀") + "dump", none),
        ("ACN62 Negative: a username that is a number doesn't crash", lab({"username": 42, "name": "N"}), lambda h, s: alive(s)),
        ("ACN63 Negative: Sign out of an account number too large to count is harmless", "accounts,x,signout:18446744073709551615,x,acctok,x,dump",
         lambda h, s: alive(s) and accounts(s) == "[]"),
        # ---- edge
        ("ACE51 Edge: a CJK and emoji username is listed", lab({"username": "田中🚀", "name": "T"}), lambda h, s: connected(s) == 1 and "田中" in accounts(s)),
        ("ACE52 Edge: a user with no display name still signs in", lab({"username": "solo52"}), lambda h, s: connected(s) == 1 and "solo52" in accounts(s)),
        ("ACE53 Edge: fields from a newer GitLab are ignored", lab(dict(user, id=5, bot=False, extra={"a": [1, 2]}, username="u53")),
         lambda h, s: connected(s) == 1 and "u53" in accounts(s)),
        ("ACE54 Edge: a 300-character display name doesn't break the list",
         lab(dict(user, username="u54", name="N" * 300)).replace("dump", "accounts,x,dump"), lambda h, s: connected(s) == 1),
        ("ACE55 Edge: the user answer sent in chunks", lab(dict(user, username="u55"), chunked=True), lambda h, s: connected(s) == 1),
        ("ACE56 Edge: a GitLab that takes two seconds still signs in", lab(dict(user, username="u56"), delay=2.0).replace("dump", "x,x,x,dump"),
         lambda h, s: connected(s) == 1),
        ("ACE57 Edge: removing one of two accounts keeps the other",
         sign % (base, "glpat-good") + bitbucket + "accounts,x,removeacct:0,x,acctok,x,dump", lambda h, s: connected(s) == 1),
        ("ACE58 Edge: signing out of one of two accounts keeps the other connected",
         sign % (base, "glpat-good") + bitbucket + "accounts,x,signout:0,x,acctok,x,dump", lambda h, s: connected(s) == 1),
        ("ACE59 Edge: a token pasted with a line break after it", sign % (base, "glpat-good\n") + "dump", lambda h, s: connected(s) == 1),
        ("ACE60 Edge: two slashes after the server URL", sign % (base + "//", "glpat-good") + "dump", lambda h, s: connected(s) == 1),
        ("ACE61 Edge: a server URL pasted with /api/v4 on its end", sign % (base + "/api/v4", "glpat-good") + "dump", lambda h, s: connected(s) == 1),
        ("ACE62 Edge: two GitLab servers are two accounts", sign % (base, "glpat-good") + sign % (base2, "glpat-good") + "dump",
         lambda h, s: connected(s) == 2),
        ("ACE63 Edge: the user answer with a byte-order mark in front doesn't crash", lab(b"\xef\xbb\xbf" + json.dumps(user).encode()),
         lambda h, s: alive(s)),
    ]
    return C.run_cases(tmp, "accounts4", cases)


# ------------------------------------------------------------------ Updates

def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd4")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates4 U0 funnel-release is built", False, "", d)]
    key, key2 = os.path.join(d, "k.key"), os.path.join(d, "k2.key")
    public = subprocess.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
    subprocess.run([release, "keygen", key2], capture_output=True, text=True)
    base, _ = C.H.update_server(served)
    mbase, _ = more_server()
    zip_path = os.path.join(served, "f.zip")
    with zipfile.ZipFile(zip_path, "w") as z:
        # What the app looks for after unpacking: Funnel.app on macOS, the executable elsewhere.
        z.writestr("Funnel/Funnel.app/Contents/marker.txt" if sys.platform == "darwin" else "Funnel/funnel" + C.H.EXE, "new")
    data = open(zip_path, "rb").read()
    digest = hashlib.sha256(data).hexdigest()
    plat = "windows-x64" if os.name == "nt" else ("macos-arm64" if os.uname().machine == "arm64" else "linux-x64")

    def manifest(folder, raw=None, signer=key, **over):
        os.makedirs(os.path.join(served, folder), exist_ok=True)
        out = os.path.join(served, folder, "latest.json")
        if raw is not None:
            write(out, raw, newline="")
        else:
            entry = {"url": base + "/f.zip", "sha256": digest, "size": len(data)}
            entry.update(over.pop("entry", {}))
            m = {"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n", "platforms": {plat: entry}}
            m.update(over)
            with open(out, "w", encoding="utf-8") as f:
                json.dump(m, f, ensure_ascii=False)
        if signer:
            subprocess.run([release, "sign", out, signer], check=True)

    good = {"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n",
            "platforms": {plat: {"url": base + "/f.zip", "sha256": digest, "size": len(data)}}}
    manifest("otherkey", signer=key2)
    manifest("nourl", entry={"url": None})
    manifest("shortsha", entry={"sha256": "abc123"})
    manifest("zerosize", entry={"size": 0})
    manifest("baddate", date="soon")
    manifest("spaces", version=" 9.9.9 ")
    manifest("twoparts", version="9.9")
    manifest("huge", notes="n" * 5000000)
    manifest("err500", entry={"url": mbase + "/status/500"})
    manifest("htmlpage", entry={"url": mbase + "/html/u60"})
    manifest("listplat", platforms=[plat])
    manifest("nullver", version=None)
    manifest("ok")
    manifest("uppersha", entry={"sha256": digest.upper()})
    manifest("htmlnotes", notes="<script>alert(1)</script> **bold** <img src=x>")
    manifest("future", date="2099-01-01")
    manifest("bigver", version="99999.99999.99999")
    manifest("extraplat", platforms={plat: good["platforms"][plat], "plan9-mips": {"url": "http://x.test/f", "sha256": "0", "size": 1}})
    manifest("crlf", raw=json.dumps(good, indent=2).replace("\n", "\r\n"))
    manifest("longnotes", notes="\n".join("- line %d" % i for i in range(300)))

    env = lambda folder: {"env": {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public,
                                  "FUNNEL_UPDATE_NO_RELAUNCH": "1"}, "timeout": 90}
    st = lambda s: field(s, "update_state")
    check = "about,checkupdate,updatewait,x,dump"
    twice = "about,checkupdate,updatewait,x,updatewait,x,dump"
    not_ready = lambda s: alive(s) and "Ready" not in st(s)
    offered = lambda s, version="9.9.9": version in st(s) + field(s, "update_latest")
    cases = [
        ("UPN51 Negative: a manifest signed with someone else's key isn't offered", check, lambda h, s: alive(s) and not offered(s), env("otherkey")),
        ("UPN52 Negative: a build without a download address isn't installed", twice, lambda h, s: not_ready(s), env("nourl")),
        ("UPN53 Negative: a SHA-256 that is too short isn't installed", twice, lambda h, s: not_ready(s), env("shortsha")),
        ("UPN54 Negative: a size of 0 isn't installed", twice, lambda h, s: not_ready(s), env("zerosize")),
        ("UPN55 Negative: a date that isn't a date doesn't crash", check, lambda h, s: alive(s), env("baddate")),
        ("UPN56 Negative: spaces around the version don't crash", check, lambda h, s: alive(s), env("spaces")),
        ("UPN57 Negative: a version of two parts doesn't crash", check, lambda h, s: alive(s), env("twoparts")),
        ("UPN58 Negative: a 5 MB manifest doesn't hang", check, lambda h, s: alive(s), env("huge")),
        ("UPN59 Negative: a download that answers 500 isn't installed", twice, lambda h, s: not_ready(s), env("err500")),
        ("UPN60 Negative: an HTML page where the download should be isn't installed", twice, lambda h, s: not_ready(s), env("htmlpage")),
        ("UPN61 Negative: platforms given as a list offers nothing", check, lambda h, s: alive(s) and not offered(s), env("listplat")),
        ("UPN62 Negative: a version that is null offers nothing", check, lambda h, s: alive(s) and not offered(s), env("nullver")),
        # ---- edge
        ("UPE51 Edge: a good update is downloaded and ready", twice, lambda h, s: "Ready" in st(s), env("ok")),
        ("UPE52 Edge: a SHA-256 written in upper case is the same SHA-256", twice, lambda h, s: "Ready" in st(s), env("uppersha")),
        ("UPE53 Edge: markup in the release notes doesn't break About", check, lambda h, s: offered(s), env("htmlnotes")),
        ("UPE54 Edge: a release dated in the future is offered", check, lambda h, s: offered(s), env("future")),
        ("UPE55 Edge: a version of five-digit numbers is offered", check, lambda h, s: offered(s, "99999.99999.99999"), env("bigver")),
        ("UPE56 Edge: Skip this version is remembered", "about,checkupdate,updatewait,x,skipupdate,x,dump",
         lambda h, s: 'skipped:Some("9.9.9")' in field(s, "update_settings"), env("ok")),
        ("UPE57 Edge: with automatic checks off, Check now still works", "autocheck:off,x,about,checkupdate,updatewait,x,dump",
         lambda h, s: offered(s), env("ok")),
        ("UPE58 Edge: with automatic download off, the update is offered but not downloaded",
         "autodownload:off,x,about,checkupdate,updatewait,x,updatewait,x,dump", lambda h, s: offered(s) and "Ready" not in st(s), env("ok")),
        ("UPE59 Edge: Pause and Resume in a row don't break the download", "about,checkupdate,pauseupdate,x,resumeupdate,updatewait,x,dump",
         lambda h, s: alive(s), env("ok")),
        ("UPE60 Edge: Copy version info says it copied", "about,copyversion,x,dump", lambda h, s: "copied" in toasts(s).lower(), env("ok")),
        ("UPE61 Edge: a build for a computer Funnel doesn't know is ignored", check, lambda h, s: offered(s), env("extraplat")),
        ("UPE62 Edge: a manifest with Windows line ends", check, lambda h, s: offered(s), env("crlf")),
        ("UPE63 Edge: release notes of 300 lines", check, lambda h, s: offered(s), env("longnotes")),
    ]
    return C.run_cases(tmp, "updates4", cases)


# ------------------------------------------------------------------- Layout

def layout_cases(tmp):
    base, _ = C.neg_server()
    burst = C.ws_server("burst")
    opened = "sample,tab:1,x,dump"
    open_ok = lambda h, s: alive(s) and "Get user" in tabs(s)

    def with_home(make, steps):
        def setup(home):
            write(os.path.join(home, "settings.json"), json.dumps(make(home)))
            return steps
        return setup

    def a_file(home):
        return {"workspace_dir": write(os.path.join(home, "afile.txt"), "a file")}

    unknown = {"zz%d" % i: "v" * 400 for i in range(2000)}
    cases = [
        ("LYN51 Negative: a zoom of 0 in settings doesn't stop the app", settings_file({"ui_scale": 0}, opened), open_ok),
        ("LYN52 Negative: a zoom below zero in settings", settings_file({"ui_scale": -1}, opened), open_ok),
        ("LYN53 Negative: a zoom of 1000 in settings", settings_file({"ui_scale": 1000}, opened), open_ok),
        ("LYN54 Negative: a zoom that is a word in settings", settings_file({"ui_scale": "big"}, opened), open_ok),
        ("LYN55 Negative: a zoom of a billionth in settings", settings_file({"ui_scale": 1e-9}, opened), open_ok),
        ("LYN56 Negative: a response divider at 500% in settings", settings_file({"pane_split": 5}, opened), open_ok),
        ("LYN57 Negative: a response divider below zero in settings", settings_file({"pane_split": -1}, opened), open_ok),
        ("LYN58 Negative: a divider at 9900% with the response below", settings_file({"response_below": True, "pane_split_below": 99}, opened),
         open_ok),
        ("LYN59 Negative: keeping 0 WebSocket messages doesn't crash on a burst of 500",
         settings_file({"ws_keep_messages": 0}, "sample,tab:4,seturl:%s,send,x,x,x,dump" % burst), lambda h, s: alive(s)),
        ("LYN60 Negative: a gRPC message limit of 0 MB doesn't crash a call",
         settings_file({"grpc_max_message_mb": 0}, "sample,tab:0,setaddr:{grpc},send,x,x,x,dump"), lambda h, s: alive(s)),
        ("LYN61 Negative: a workspace folder that is a file doesn't stop the app", with_home(a_file, "x,sample,x,dump"), lambda h, s: alive(s)),
        ("LYN62 Negative: a workspace folder on a drive that isn't there doesn't stop the app",
         settings_file({"workspace_dir": "Q:\\nope\\workspace" if os.name == "nt" else "/nonexistent-volume/nope/workspace"}, "x,sample,x,dump"),
         lambda h, s: alive(s)),
        ("LYN63 Negative: .proto folders that are gone or are files don't stop the app",
         with_home(lambda home: {"proto_folders": [os.path.join(home, "gone"), write(os.path.join(home, "f.txt"), "x")]}, opened), open_ok),
        ("LYN64 Negative: 500 recent workspaces that are gone don't stop the app",
         with_home(lambda home: {"recent_workspaces": [os.path.join(home, "gone%d" % i) for i in range(500)]}, opened), open_ok),
        ("LYN65 Negative: the longest timeout a number can hold still sends",
         settings_file({"timeout_secs": 4294967295}, "sample,tab:1,seturl:%s/lyn65,send%s,dump" % (base, W)), lambda h, s: resp(s).startswith("200")),
        ("LYN66 Negative: a Terminal a billion points high doesn't crash", settings_file({"terminal_height": 1e9}, "sample,tests,x,terminal:open,x,dump"),
         lambda h, s: alive(s)),
        # ---- edge
        ("LYE51 Edge: a zoom of 50%", settings_file({"ui_scale": 0.5}, opened), open_ok),
        ("LYE52 Edge: a zoom of 300% in a small window", settings_file({"ui_scale": 3}, "sample,winsize:1024:640,tab:1,x,x,dump"), open_ok),
        ("LYE53 Edge: a divider at half is kept as half", settings_file({"pane_split": 0.5}, opened), lambda h, s: field(s, "pane_split") == "Some(0.5)"),
        ("LYE54 Edge: five window sizes one after the other",
         "sample,tab:1,winsize:700:500,winsize:1600:1000,winsize:800:600,winsize:1280:800,winsize:1024:640,x,dump", open_ok),
        ("LYE55 Edge: the response below at half is kept as it was", settings_file({"response_below": True, "pane_split_below": 0.5}, opened),
         lambda h, s: field(s, "response_below") == "true pane_split_below=Some(0.5)"),
        ("LYE56 Edge: a sidebar width with half a point", settings_file({"sidebar_width": 300.5}, "sample,x,dump"),
         lambda h, s: "saved=Some(300.5)" in field(s, "sidebar_width")),
        ("LYE57 Edge: the system going light, then a send", "sample,systemlight,tab:1,seturl:%s/lye57,send%s,dump" % (base, W),
         lambda h, s: resp(s).startswith("200")),
        ("LYE58 Edge: every Settings page in a 700x500 window", "sample,winsize:700:500,settings,x,general,x,about,x,accounts,x,dump",
         lambda h, s: alive(s)),
        ("LYE59 Edge: Donate in a 700x500 window", "sample,winsize:700:500,donate,x,dump", lambda h, s: field(s, "dialog") == "donate"),
        ("LYE60 Edge: Keyboard shortcuts from the palette", "sample,palette,x,typetext:Keyboard shortcuts,x,key:Enter,x,dump",
         lambda h, s: field(s, "dialog") == "shortcuts"),
        ("LYE61 Edge: an answer that arrives while the window is minimised is there afterwards",
         "sample,tab:1,seturl:%s/delay/2,send,minimize,x,x,x,unminimize,x,dump" % base, lambda h, s: resp(s).startswith("200")),
        ("LYE62 Edge: a settings file with the same key twice doesn't stop the app",
         settings_file('{"sidebar_width": 300, "sidebar_width": 320}', opened), open_ok),
        ("LYE63 Edge: 2000 settings from a newer version are still there after a change", settings_file(unknown, "sample,reopentabs:off,x,x,dump"),
         lambda h, s: alive(s) and '"zz1999"' in C.H.read(os.path.join(h, "settings.json"))),
    ]
    return C.run_cases(tmp, "layout4", cases)


# ------------------------------------------------------- Palette and search

def palette_cases(tmp):
    base, rec = C.neg_server()
    pick = lambda text, before="sample,", after="": "%spalette,x,typetext:%s,x,key:Enter,x,%sdump" % (before, text, after)
    empty = "sample,closeall,x,"
    history = lambda s: field(s, "history")
    section = lambda s: field(s, "section")
    shop = lambda s: names(s, "Shop Backend")
    tree = lambda s: field(s, "tree Shop Backend ")
    cases = [
        ("PLN51 Negative: Send request with no tab open sends nothing", pick("Send request", empty, "x,"), lambda h, s: alive(s) and history(s) == "0"),
        ("PLN52 Negative: Copy as cURL with no tab open copies nothing", pick("Copy as cURL", empty), lambda h, s: alive(s) and "opied" not in toasts(s)),
        ("PLN53 Negative: Duplicate request with no tab open adds nothing", pick("Duplicate request", empty), lambda h, s: len(shop(s)) == 5),
        ("PLN54 Negative: Export report as HTML with no report writes nothing", pick("Export report as HTML"),
         lambda h, s: alive(s) and "Report saved" not in toasts(s)),
        ("PLN55 Negative: Git: Push with no repository doesn't crash", pick("Git: Push"), lambda h, s: alive(s)),
        ("PLN56 Negative: Git: Pull with no repository doesn't crash", pick("Git: Pull"), lambda h, s: alive(s)),
        ("PLN57 Negative: Git: Commit changes with no repository doesn't crash", pick("Git: Commit changes"), lambda h, s: alive(s)),
        ("PLN58 Negative: Reopen closed tab with nothing closed opens nothing", pick("Reopen closed tab"), lambda h, s: tabs(s) == ["SayHello"]),
        ("PLN59 Negative: Clear history with nothing in it is harmless", pick("Clear history"), lambda h, s: alive(s) and history(s) == "0"),
        ("PLN60 Negative: control characters typed in the palette don't crash", "sample,palette,x,typetext:\x01\x02\x1b,x,key:Enter,x,dump",
         lambda h, s: alive(s)),
        ("PLN61 Negative: New variable with every environment deleted doesn't crash", pick("New variable", "sample,env,deleteallenvs,x,"),
         lambda h, s: alive(s)),
        ("PLN62 Negative: Run test with no test doesn't crash", pick("Run test"), lambda h, s: alive(s) and field(s, "runs") in ("", "[]")),
        ("PLN63 Negative: Save now with nothing to save doesn't crash", pick("Save now"), lambda h, s: alive(s) and len(shop(s)) == 5),
        ("PLN64 Negative: Close all tabs twice from the palette", pick("Close all tabs", after="palette,x,typetext:Close all tabs,x,key:Enter,x,"),
         lambda h, s: alive(s) and tabs(s) == []),
        # ---- edge
        ("PLE51 Edge: Close all tabs from the palette", pick("Close all tabs", "sample,tab:1,tab:2,x,"), lambda h, s: tabs(s) == []),
        ("PLE52 Edge: New HTTP request from the palette opens a tab", pick("New HTTP request"), lambda h, s: len(tabs(s)) == 2),
        ("PLE53 Edge: New WebSocket connection from the palette opens a tab", pick("New WebSocket connection"), lambda h, s: len(tabs(s)) == 2),
        ("PLE54 Edge: New collection from the palette", pick("New collection", after="x,"),
         lambda h, s: sum(1 for l in s.splitlines() if l.startswith("collection ")) == 2),
        ("PLE55 Edge: New folder from the palette", pick("New folder", after="x,"), lambda h, s: tree(s).count("{") == 5),
        ("PLE56 Edge: Go to History from the palette", pick("Go to History"), lambda h, s: section(s) == "History"),
        ("PLE57 Edge: Go to Tests from the palette", pick("Go to Tests"), lambda h, s: section(s) == "Tests"),
        ("PLE58 Edge: Go to Environments from the palette", pick("Go to Environments"), lambda h, s: section(s) == "Env"),
        ("PLE59 Edge: Show the response below from the palette", pick("Show the response below", "sample,tab:1,x,"),
         lambda h, s: field(s, "response_below").startswith("true")),
        ("PLE60 Edge: below, then back on the right", pick("Show the response on the right", "sample,tab:1,responsebelow:on,x,"),
         lambda h, s: field(s, "response_below").startswith("false")),
        ("PLE61 Edge: New environment from the palette opens its dialog", pick("New environment"), lambda h, s: field(s, "dialog").startswith("new-env")),
        ("PLE62 Edge: Clear history from the palette after a send",
         pick("Clear history", "sample,tab:1,seturl:%s/ple62,send%s," % (base, W)), lambda h, s: history(s) == "0" and len(rec.hits("/ple62")) == 1),
        ("PLE63 Edge: Add request to a new test from the palette", pick("Add request to a new test", "sample,tab:1,x,", "x,"),
         lambda h, s: field(s, "suites") not in ("", "[]")),
        ("PLE64 Edge: Try a sample collection from the palette of an empty app", pick("Try a sample collection", "", "x,"),
         lambda h, s: "Get user" in s),
        ("PLE65 Edge: Send request from the palette sends once", pick("Send request", "sample,tab:1,seturl:%s/ple65,x," % base, "x,x,"),
         lambda h, s: len(rec.hits("/ple65")) == 1),
        ("PLE66 Edge: Copy as cURL from the palette says it copied", pick("Copy as cURL", "sample,tab:1,seturl:%s/ple66,x," % base),
         lambda h, s: "opied" in toasts(s)),
    ]
    return C.run_cases(tmp, "palette4", cases)


GROUPS = [
    ("ne4_tools", ("tools", "tool", "ne4", "negative", "edge"), tool_cases),
    ("ne4_tests", ("tests", "suite", "ne4", "negative", "edge"), test_cases),
    ("ne4_load", ("load", "loadtest", "ne4", "negative", "edge"), load_cases),
    ("ne4_reports", ("report", "reports", "ne4", "negative", "edge"), report_cases),
    ("ne4_git", ("git", "ne4", "negative", "edge"), git_cases),
    ("ne4_accounts", ("accounts", "account", "ne4", "negative", "edge"), account_cases),
    ("ne4_updates", ("update", "updates", "ne4", "negative", "edge"), update_cases),
    ("ne4_layout", ("layout", "ne4", "negative", "edge"), layout_cases),
    ("ne4_palette", ("palette", "search", "ne4", "negative", "edge"), palette_cases),
]
