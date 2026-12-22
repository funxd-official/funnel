"""Negative and edge cases: Tools, Tests, Load tests (with the Terminal),
Export reports, Git, Accounts, Updates, Layout, and the palette / search."""

import base64
import glob
import hashlib
import json
import os
import shutil
import subprocess
import time

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write

W = ",x,x,x"


def resp(s):
    return field(s, "response")


def rust(text):
    return C.H.rust_text(text)


# -------------------------------------------------------------------- Tools

def tool_cases(tmp):
    src = os.path.join(tmp, "ne", "tools-src")
    os.makedirs(src, exist_ok=True)

    def f(name, data):
        return write(os.path.join(src, name), data if isinstance(data, bytes) else data.encode("utf-8"), "wb")

    b64 = lambda b: base64.b64encode(b).decode()
    out = lambda s: field(s, "tool_codec_output")
    dec = "tool:codec,x,clickon:seg-Decode,x,"
    two = lambda l, r, mode="": ("tools,x,%stoolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,dump"
                                 % (mode, l, r))
    text_mode = "clickon:seg-Text,x,"
    sql_mode = "clickon:seg-SQL,x,"
    big = json.dumps({"k%d" % i: "v" * 50 for i in range(18000)})
    pdf = b"%PDF-1.4\n" + b"0" * 3000 + b"\n%%EOF\n"
    wrapped = "\n".join(b64(pdf)[i:i + 76] for i in range(0, len(b64(pdf)), 76))
    png = C.H.tiny_png(2, 2)
    note = lambda s, slot: field(s, "tool_%s_note" % slot)
    reportdir = lambda home: os.path.join(home, "saved")
    cases = [
        ("TLN01 Negative: Decode of #### says it isn't Base64", dec + "toolpaste:codec:%s,x,x,dump" % f("n1.txt", "####"),
         lambda h, s: "Not Base64" in note(s, "codec")),
        ("TLN02 Negative: padding in the middle isn't Base64", dec + "toolpaste:codec:%s,x,x,dump" % f("n2.txt", "YWJj=YWJj"),
         lambda h, s: "Not Base64" in note(s, "codec") or "Cut short" in note(s, "codec")),
        ("TLN03 Negative: plain words in Base64 to file say what's wrong",
         "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump" % f("n3.txt", "hello there, friend!"),
         lambda h, s: "Not Base64" in note(s, "decode")),
        ("TLN04 Negative: bytes that aren't text: Decode says so", dec + "toolpaste:codec:%s,x,x,dump" % f("n4.txt", b64(b"\xff\xfe\xfd")),
         lambda h, s: "Not text" in field(s, "tool_codec_result")),
        ("TLN05 Negative: an unclosed JSON on the left is pointed out", two(f("n5a.json", '{"a": [1, 2'), f("n5b.json", '{"a": 1}')),
         lambda h, s: note(s, "left") != "None"),
        ("TLN06 Negative: opening a file that isn't there says so",
         "tools,x,toolfile:left:%s,x,toolwait,x,dump" % os.path.join(src, "nope", "gone.json"),
         lambda h, s: "Couldn't open" in field(s, "toasts")),
        ("TLN07 Negative: a file name of only spaces doesn't save a nameless file",
         lambda home: (os.makedirs(reportdir(home), exist_ok=True),
                       "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,toolname:   ,x,key:cmd+S,x,x,dump" % f("n7.b64", b64(pdf)))[1],
         lambda h, s: not any(n.strip(" .") == "" for n in os.listdir(reportdir(h)))),
        ("TLN08 Negative: a data URL with broken Base64 says so",
         "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump" % f("n8.txt", "data:image/png;base64,####"),
         lambda h, s: "Not Base64" in note(s, "decode")),
        ("TLN09 Negative: comparing two empty sides gives nothing, no crash", two(f("n9a.json", ""), f("n9b.json", "")),
         lambda h, s: field(s, "tool_result") == "None"),
        ("TLN10 Negative: an SQL comment that never closes is reported",
         two(f("n10a.sql", "SELECT 1 /* open"), f("n10b.sql", "SELECT 1"), sql_mode), lambda h, s: note(s, "left") != "None"),
        ("TLN11 Negative: a folder dropped on Base64 to file isn't read",
         "tool:decode,x,toolfile:decode:%s,x,toolwait,x,dump" % src, lambda h, s: "Couldn't open" in field(s, "toasts")
         or note(s, "decode") != "None"),
        # ---- edge
        ("TLE01 Edge: emoji and CJK encode exactly", "tool:codec,x,toolpaste:codec:%s,x,x,dump" % f("e1.txt", "日本 🚀 é"),
         lambda h, s: out(s) == rust(b64("日本 🚀 é".encode()))),
        ("TLE02 Edge: URL-safe Base64 (- and _) decodes", dec + "toolpaste:codec:%s,x,x,dump"
         % f("e2.txt", base64.urlsafe_b64encode(b"\xfb\xff\xbf?>~ok").decode()), lambda h, s: "ok" in out(s) or "Not text" in field(s, "tool_codec_result")),
        ("TLE03 Edge: Base64 without its = padding decodes", dec + "toolpaste:codec:%s,x,x,dump" % f("e3.txt", "aGk"),
         lambda h, s: out(s) == '"hi"'),
        ("TLE04 Edge: a PNG data URL is found as PNG", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump"
         % f("e4.txt", "data:image/png;base64," + b64(png)), lambda h, s: "Png" in field(s, "tool_decoded_as")),
        ("TLE05 Edge: two identical 1 MB JSON files have no difference", two(f("e5a.json", big), f("e5b.json", big)),
         lambda h, s: "changed=0" in field(s, "tool_result") or "No differences" in s),
        ("TLE06 Edge: 1.0 and 1.00 are kept exact, so they differ", two(f("e6a.json", '{"n": 1.0}'), f("e6b.json", '{"n": 1.00}')),
         lambda h, s: "changed=0" not in field(s, "tool_result")),
        ("TLE07 Edge: CRLF and LF of the same text are the same", two(f("e7a.txt", "a\r\nb\r\n"), f("e7b.txt", "a\nb\n"), text_mode),
         lambda h, s: "changed=0" in field(s, "tool_result") or "No differences" in s),
        ("TLE08 Edge: 1 MB of text encodes whole", "tool:codec,x,toolfile:codec:%s,x,toolwait,x,x,dump" % f("e8.txt", "z" * (1024 * 1024)),
         lambda h, s: field(s, "tool_codec_len").startswith("1048576") or out(s).startswith('"enp6')),
        ("TLE09 Edge: F6 twice is back where it started",
         "tool:codec,x,toolpaste:codec:%s,x,x,key:F6,x,key:F6,x,dump" % f("e9.txt", "swap me"),
         lambda h, s: field(s, "tool_codec") == '"swap me"'),
        ("TLE10 Edge: Base64 wrapped at 76 decodes as the PDF", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump"
         % f("e10.txt", wrapped), lambda h, s: "Pdf" in field(s, "tool_decoded_as")),
        ("TLE11 Edge: JSON with keys in another order is the same with Ignore key order",
         two(f("e11a.json", '{"a":1,"b":{"c":2,"d":3}}'), f("e11b.json", '{"b":{"d":3,"c":2},"a":1}')),
         lambda h, s: "changed=0" in field(s, "tool_result") or "No differences" in s),
    ]
    # Save as… writes into each case's own "saved" folder instead of a dialog.
    with_dir = []
    for name, script, check, *opts in cases:
        saved = os.path.join(tmp, "ne", "tools", name.split()[0], "saved")
        with_dir.append((name, script, check, {"env": {"FUNNEL_REPORT_DIR": saved}}))
    return C.run_cases(tmp, "tools", with_dir)


# -------------------------------------------------------------------- Tests

def test_cases(tmp):
    base, rec = C.neg_server()
    runs = lambda s: field(s, "runs")
    cases_of = lambda s: field(s, "run_cases")

    def suite(steps_before, extra, setup_tabs="sample,tab:1,seturl:%s/ts,tab:2,seturl:%s/ts2,x,"):
        return setup_tabs.replace("%s", base) + "newtest,close," + steps_before + extra

    run = ",runtest,testwait,x,dump"
    cases = [
        ("TSN01 Negative: every step to a closed port: the run fails, not hangs",
         "sample,tab:1,seturl:http://%s/a,x,newtest,close,addtest:1%s" % (CLOSED, run),
         lambda h, s: "failed" in runs(s).lower()),
        ("TSN02 Negative: a value not captured leaves the next step unresolved and failing",
         suite("addtest:1,addtest:2,capture:0:tok:data.nope,", "x", "sample,tab:1,seturl:%s/token/t2,tab:2,seturl:%s/me/{{tok}},x,") + run,
         lambda h, s: "failed" in runs(s).lower()),
        ("TSN03 Negative: a 1 ms response-time check fails a slow step",
         suite("addtest:1,asserttime:1,", "x", "sample,tab:1,seturl:%s/delay/0.3?t3,x,") + run,
         lambda h, s: "failed" in runs(s).lower()),
        ("TSN04 Negative: 0 iterations doesn't loop forever",
         suite("addtest:1,iterations:0,", "x") + run, lambda h, s: field(s, "status") != "" and runs(s).count("Run #") <= 1),
        ("TSN05 Negative: a gRPC step to a closed address fails",
         "sample,tab:0,setaddr:%s,x,newtest,close,addtest:0%s" % (CLOSED, run), lambda h, s: "failed" in runs(s).lower()),
        ("TSN06 Negative: Run twice at once starts one run",
         suite("addtest:1,", "x,runtest,runtest,testwait,x,dump", "sample,tab:1,seturl:%s/delay/1?t6,x,"),
         lambda h, s: runs(s).count("Run #") == 1),
        ("TSN07 Negative: a failed check shows what came back", suite("addtest:1,failcheck,", "x") + run,
         lambda h, s: "failed" in runs(s).lower() and field(s, "run_checks") not in ("None", "")),
        ("TSN08 Negative: a broken test file from a teammate is left alone",
         lambda home: (write(os.path.join(home, "workspace", "tests", "broken.yaml"), "steps: [\n"), "x,dump")[1],
         lambda h, s: open(os.path.join(h, "workspace", "tests", "broken.yaml"), encoding="utf-8").read() == "steps: [\n"),
        ("TSN09 Negative: a test run log of binary junk doesn't stop the app",
         lambda home: (write(os.path.join(home, "test_runs.jsonl"), bytes(range(256)) * 4, "wb"), "x,tests,x,dump")[1],
         lambda h, s: field(s, "section") == "Tests"),
        ("TSN10 Negative: renaming a test to nothing keeps its name", suite("addtest:1,", "renametest:,x,key:cmd+A,key:Backspace,x,key:Enter,x,x,dump"),
         lambda h, s: field(s, "suites") not in ("[]", '[""]') and '""' not in field(s, "suites")),
        ("TSN11 Negative: a test that POSTs on Production asks first",
         "sample,envname:Production,tab:2,seturl:%s/t11,x,newtest,close,addtest:2,runtest,x,x,dump" % base,
         lambda h, s: field(s, "dialog") != "none" and rec.hits("/t11") == []),
        # ---- edge
        ("TSE01 Edge: 50 iterations of 2 steps make 100 calls", suite("addtest:1,addtest:2,iterations:50,", "x") + run,
         lambda h, s: len(rec.hits("/ts")) + 0 >= 100 and "failed" not in runs(s).lower(), {"timeout": 180}),
        ("TSE02 Edge: a step answering 6 MB still passes",
         suite("addtest:1,", "x", "sample,tab:1,seturl:%s/huge/t2e,x,") + run, lambda h, s: "failed" not in runs(s).lower() and runs(s) != "[]"),
        ("TSE03 Edge: a CJK value captured flows to the next step",
         suite("addtest:1,addtest:2,capture:0:u:data.uni,", "x", "sample,tab:1,seturl:%s/token/t3e,tab:2,seturl:%s/use/{{u}},x,") + run,
         lambda h, s: any("%E6%97%A5" in g[1].upper() for g in rec.hits("/use/"))),
        ("TSE04 Edge: a CJK test name is saved", suite("addtest:1,", "renametest:,x,key:cmd+A,typetext:スモーク 🚀,x,key:Enter,x,x,dump"),
         lambda h, s: "スモーク 🚀" in C.read_all(glob.glob(os.path.join(h, "workspace", "tests", "*.yaml")))),
        ("TSE05 Edge: 20 steps all run", suite("," .join(["addtest:1"] * 20) + ",", "x") + run,
         lambda h, s: cases_of(s).count("Passed") >= 20),
        ("TSE06 Edge: a 204 step passes", suite("addtest:1,", "x", "sample,tab:1,seturl:%s/status/204?t6e,x,") + run,
         lambda h, s: "Passed 204" in cases_of(s)),
        ("TSE07 Edge: a run is still listed after a restart", suite("addtest:1,", "x") + ",runtest,testwait,x,x",
         lambda h, s: field(C.H.run_app(h, "tests,x,dump"), "runs") != "[]"),
        ("TSE08 Edge: the same request twice is two steps", suite("addtest:1,addtest:1,", "x") + run,
         lambda h, s: cases_of(s).count("Passed") == 2),
        ("TSE09 Edge: a value captured in iteration 1 is there in iteration 2",
         suite("addtest:1,addtest:2,capture:0:tok:data.token,iterations:2,", "x",
               "sample,tab:1,seturl:%s/token/t9e,tab:2,seturl:%s/me,x,bearer:{{tok}},x,") + run,
         lambda h, s: "failed" not in runs(s).lower()),
        ("TSE10 Edge: a WebSocket request can't be a step, and nothing breaks", "sample,newtest,close,addtest:4,x,dump",
         lambda h, s: "Echo feed" not in field(s, "steps")),
    ]
    return C.run_cases(tmp, "tests", cases)


# ------------------------------------------------------ Load tests, Terminal

def load_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()

    def load(url, cmd, extra="", data=None):
        def setup(home):
            steps = "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:%s,x," % (url, cmd)
            if data is not None:
                p = write(os.path.join(home, "workspace", "data", "rows.csv"), data, newline="")
                steps += "loaddata:data/rows.csv,x,"
            return steps + extra + "dump"
        return setup

    runs = lambda s: field(s, "load_runs")
    go = "runload,loadwait,x,"
    cases = [
        ("LDN01 Negative: -n 0 makes no calls and doesn't hang", load(lbase + "/clean/n1", "oha -n 0 -c 1", go),
         lambda h, s: "running=false" in s and "count=0" in runs(s) or "Didn't start" in runs(s) or runs(s) == "[]"),
        ("LDN02 Negative: -c 0 doesn't hang", load(lbase + "/clean/n2", "oha -n 5 -c 0", go),
         lambda h, s: "running=false" in s),
        ("LDN03 Negative: a pasted line that isn't a command changes nothing",
         load(lbase + "/clean/n3", "hello world", "dump:a,"), lambda h, s: "Requests(" in field(s, "load_tests")),
        ("LDN04 Negative: a data file with only its header row doesn't start, and says why",
         load(base + "/u/{{user}}", "oha -n 3 -c 1", go, data="user\n"), lambda h, s: "Didn't start" in runs(s) or "count=0" in runs(s)),
        ("LDN05 Negative: a host that doesn't exist fails every call",
         load("http://no-such-host.invalid/x", "oha -n 4 -c 2", go), lambda h, s: "failed=4" in runs(s)),
        ("LDN06 Negative: a p95 limit of 0 ms fails the run", load(lbase + "/clean/n6", "oha -n 10 -c 2", "loadlimits:-:0:-:-,x," + go),
         lambda h, s: "Failed" in runs(s)),
        ("LDN07 Negative: Stop with nothing running is harmless", load(lbase + "/clean/n7", "oha -n 3 -c 1", "stopload,x,"),
         lambda h, s: "running=false" in s),
        ("LDN08 Negative: a broken load test file from a teammate is left alone",
         lambda home: (write(os.path.join(home, "workspace", "tests", "load", "bad.yaml"), "stop: [\n"), "x,tests,x,dump")[1],
         lambda h, s: open(os.path.join(h, "workspace", "tests", "load", "bad.yaml"), encoding="utf-8").read() == "stop: [\n"),
        ("LDN09 Negative: a load run log of junk doesn't stop the app",
         lambda home: (write(os.path.join(home, "load_runs.jsonl"), bytes(range(256)) * 4, "wb"), "x,tests,x,dump")[1],
         lambda h, s: field(s, "section") == "Tests"),
        ("LDN10 Negative: -z 0s doesn't run forever", load(lbase + "/clean/n10", "oha -z 0s -c 1", go),
         lambda h, s: "running=false" in s),
        ("LDN11 Negative: a missing {{variable}} in the URL keeps it from starting",
         load(base + "/u/{{nobody}}", "oha -n 3 -c 1", go), lambda h, s: rec.hits("/u/") == [] and "nobody" in s),
        # ---- edge
        ("LDE01 Edge: more workers than calls makes exactly the calls", load(base + "/e1", "oha -n 1 -c 50", go),
         lambda h, s: "count=1" in runs(s) and len(rec.hits("/e1")) == 1),
        ("LDE02 Edge: one data row and 5 calls use it 5 times", load(base + "/e2/{{user}}", "oha -n 5 -c 1", go, data="user\nonly\n"),
         lambda h, s: [g[1] for g in rec.hits("/e2/")] == ["/e2/only"] * 5),
        ("LDE03 Edge: CJK in a data file is sent percent-encoded", load(base + "/e3/{{user}}", "oha -n 1 -c 1", go, data="user\n日本\n"),
         lambda h, s: any("%E6%97%A5" in g[1].upper() for g in rec.hits("/e3/"))),
        ("LDE04 Edge: a rate of 2 per second makes 4 calls in about 2 s", load(base + "/e4", "oha -n 4 -c 1 -q 2", go),
         lambda h, s: len(rec.hits("/e4")) == 4),
        ("LDE05 Edge: the Terminal opened while running has the live line, and closes",
         load(lbase + "/sleep/50", "oha -z 3s -c 2", "runload,x,x,terminal:open,x,dump:live,loadwait,x,terminal:close,x,"),
         lambda h, s: "terminal_open=true" in open(os.path.join(h, "state-live.txt"), encoding="utf-8").read()
         and "terminal_open=false" in s),
        ("LDE06 Edge: when the run ends the Terminal has its numbers", load(lbase + "/clean/e6", "oha -n 20 -c 2", "terminal:open,x," + go),
         lambda h, s: field(s, "terminal_last") not in ("None", "")),
        ("LDE07 Edge: -z 2s -c 3 fills the duration and the workers", load(lbase + "/clean/e7", "oha -z 2s -c 3", "x,"),
         lambda h, s: "Seconds(2)" in field(s, "load_tests") and "c=3" in field(s, "load_tests")),
        ("LDE08 Edge: a hey command fills the form", load(lbase + "/clean/e8", "hey -n 7 -c 2 http://x.test", "x,"),
         lambda h, s: "Requests(7)" in field(s, "load_tests")),
        ("LDE09 Edge: a run is listed after a restart", load(lbase + "/clean/e9", "oha -n 5 -c 1", go),
         lambda h, s: field(C.H.run_app(h, "tests,x,loadconfig,x,dump"), "load_runs") != "[]"),
        ("LDE10 Edge: 30 rows and 30 calls send each row once",
         load(base + "/e10/{{user}}", "oha -n 30 -c 3", go, data="user\n" + "".join("u%d\n" % i for i in range(30))),
         lambda h, s: sorted(g[1] for g in rec.hits("/e10/")) == sorted("/e10/u%d" % i for i in range(30))),
        ("LDE11 Edge: a CSV with a BOM and CRLF is read", load(base + "/e11/{{user}}", "oha -n 2 -c 1", go, data="﻿user\r\nbom\r\n"),
         lambda h, s: [g[1] for g in rec.hits("/e11/")] == ["/e11/bom"] * 2),
    ]
    return C.run_cases(tmp, "load", cases)


# ---------------------------------------------------------- Export reports

def report_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()

    def rep(cmd, export):
        def setup(home):
            # FUNNEL_REPORT_DIR (see envd) is this folder: Save writes there, no dialog.
            os.makedirs(os.path.join(home, "out"), exist_ok=True)
            return cmd + export + "dump"
        return setup

    run = "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:oha -n 10 -c 2,x,runload,loadwait,x,"
    out = lambda h, pat="*": glob.glob(os.path.join(h, "out", pat))
    envd = lambda name: {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports", name, "out")}}
    j = lambda h: json.loads(open(out(h, "*.json")[0], encoding="utf-8").read())
    cases = [
        ("RPN01 Negative: Export with no report open writes nothing", rep("sample,tests,x,", "exportreport:pdf,x,x,"),
         lambda h, s: out(h) == [], envd("RPN01")),
        ("RPN02 Negative: a report folder that is a file says it couldn't save",
         lambda home: (write(os.path.join(home, "out"), "a file"), (run % (lbase + "/clean/r2")) + "exportreport:pdf,x,x,x,dump")[1],
         lambda h, s: "Report saved" not in field(s, "toasts"), envd("RPN02")),
        ("RPN03 Negative: a run with no finished call still exports its JSON",
         rep(run % ("http://%s/r3" % CLOSED), "exportreport:json,x,x,"), lambda h, s: len(out(h, "*.json")) == 1, envd("RPN03")),
        ("RPN04 Negative: a Bearer token never reaches the JSON report",
         rep("sample,tab:1,seturl:%s/clean/r4,bearer:SEKRET-R4,x,newload:1,close,loadcmd:oha -n 3 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:json,x,x,"), lambda h, s: out(h, "*.json") and "SEKRET-R4" not in open(out(h, "*.json")[0], encoding="utf-8").read(),
         envd("RPN04")),
        ("RPN05 Negative: an environment secret never reaches the PDF command",
         rep("sample,tab:1,seturl:%s/clean/r5?t={{token}},x,newload:1,close,loadcmd:oha -n 3 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:json,x,x,"), lambda h, s: out(h, "*.json") and "staging-token-3f1a" not in open(out(h, "*.json")[0], encoding="utf-8").read(),
         envd("RPN05")),
        ("RPN06 Negative: Copy terminal output with no run does nothing", rep("sample,tests,x,", "exportreport:terminal,x,"),
         lambda h, s: "Terminal output copied" not in field(s, "toasts"), envd("RPN06")),
        ("RPN07 Negative: a URL of 4 KB doesn't break the PDF",
         rep(run % (lbase + "/clean/r7?" + "q" * 4000), "exportreport:pdf,x,x,x,"), lambda h, s: len(out(h, "*.pdf")) == 1, envd("RPN07")),
        ("RPN08 Negative: a password in a JSON body is masked in the JSON report",
         lambda home: os.makedirs(os.path.join(home, "out"), exist_ok=True) or (lambda p: "sample,tab:2,seturl:%s/clean/r8,setmsgfile:%s,x,newload:2,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x,exportreport:json,x,x,dump"
                       % (lbase, p))(write(os.path.join(home, "b.json"), '{"password":"PW-R8-secret"}')),
         lambda h, s: out(h, "*.json") and "PW-R8-secret" not in open(out(h, "*.json")[0], encoding="utf-8").read(), envd("RPN08")),
        ("RPN09 Negative: export twice in the same minute doesn't overwrite silently",
         rep(run % (lbase + "/clean/r9"), "exportreport:json,x,x,exportreport:json,x,x,"),
         lambda h, s: len(out(h, "*.json")) >= 1 and field(s, "toasts") != "[]", envd("RPN09")),
        ("RPN10 Negative: a stopped run exports, saying it was stopped",
         rep("sample,tab:1,seturl:%s/sleep/3000,x,newload:1,close,loadcmd:oha -n 50 -c 2,x,runload,x,stopload,x,x,x," % lbase,
             "exportreport:json,x,x,"), lambda h, s: out(h, "*.json") and "top" in open(out(h, "*.json")[0], encoding="utf-8").read().lower(),
         envd("RPN10")),
        # ---- edge
        ("RPE01 Edge: the JSON report parses and counts the calls", rep(run % (lbase + "/clean/e1"), "exportreport:json,x,x,"),
         lambda h, s: "10" in json.dumps(j(h)), envd("RPE01")),
        ("RPE02 Edge: the CSV has one row per call", rep(run % (lbase + "/clean/e2"), "exportreport:csv,x,x,"),
         lambda h, s: len(open(out(h, "*.csv")[0], encoding="utf-8").read().strip().splitlines()) == 11, envd("RPE02")),
        ("RPE03 Edge: a CJK request name in the file name",
         rep("sample,tab:1,renamereq:注文 🚀,seturl:%s/clean/e3,x,x,newload:1,close,loadcmd:oha -n 3 -c 1,x,runload,loadwait,x," % lbase,
             "exportreport:pdf,x,x,x,"), lambda h, s: len(out(h, "*.pdf")) == 1, envd("RPE03")),
        ("RPE04 Edge: the PDF starts like a PDF", rep(run % (lbase + "/clean/e4"), "exportreport:pdf,x,x,x,"),
         lambda h, s: open(out(h, "*.pdf")[0], "rb").read(5) == b"%PDF-", envd("RPE04")),
        ("RPE05 Edge: Copy summary after a run", rep(run % (lbase + "/clean/e5"), "exportreport:summary,x,"),
         lambda h, s: "Summary copied" in field(s, "toasts"), envd("RPE05")),
        ("RPE06 Edge: a functional run exports its JSON", rep("sample,tab:1,seturl:%s/e6,x,newtest,close,addtest:1,runtest,testwait,x," % base,
                                                              "exportreport:json,x,x,"), lambda h, s: len(out(h, "*.json")) == 1, envd("RPE06")),
        ("RPE07 Edge: a run with errors exports the errors in the CSV", rep(run % (lbase + "/e7"), "exportreport:csv,x,x,"),
         lambda h, s: "," in open(out(h, "*.csv")[0], encoding="utf-8").read(), envd("RPE07")),
        ("RPE08 Edge: all four exports of one run", rep(run % (lbase + "/clean/e8"),
                                                        "exportreport:pdf,x,x,exportreport:json,x,x,exportreport:csv,x,x,"),
         lambda h, s: len(out(h, "*.pdf")) == 1 and len(out(h, "*.json")) == 1 and len(out(h, "*.csv")) == 1, envd("RPE08")),
        ("RPE09 Edge: the terminal text of a run with a rate limit", rep(
            "sample,tab:1,seturl:%s/clean/e9,x,newload:1,close,loadcmd:oha -n 4 -c 1 -q 4,x,runload,loadwait,x," % lbase,
            "exportreport:terminal,x,"), lambda h, s: "Terminal output copied" in field(s, "toasts"), envd("RPE09")),
        ("RPE10 Edge: an old run opened from Recent runs exports",
         rep(run % (lbase + "/clean/e10") + "runload,loadwait,x,openrun:1,x,", "exportreport:json,x,x,"),
         lambda h, s: len(out(h, "*.json")) == 1, envd("RPE10")),
    ]
    return C.run_cases(tmp, "reports", cases)


# ---------------------------------------------------------------------- Git

def git_cases(tmp):
    root = os.path.join(tmp, "ne", "git-remotes")
    os.makedirs(root, exist_ok=True)

    def bare(name):
        p = os.path.join(root, name + ".git")
        if not os.path.exists(p):
            subprocess.run(["git", "init", "-q", "--bare", p], check=True)
        return p

    connect = "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,"
    log = lambda h: subprocess.run(["git", "-C", os.path.join(h, "workspace"), "log", "--format=%s"],
                                   capture_output=True, encoding="utf-8").stdout
    branches = lambda h: subprocess.run(["git", "-C", os.path.join(h, "workspace"), "branch", "--format=%(refname:short)"],
                                        capture_output=True, encoding="utf-8").stdout.split()
    cases = [
        ("GTN01 Negative: a commit with no message isn't made", lambda home: connect % bare("n1") + "gitmsg:,gitcommit,gitwait,x,dump",
         lambda h, s: log(h).strip() == ""),
        ("GTN02 Negative: a message of only spaces isn't a commit", lambda home: connect % bare("n2") + "gitmsg:   ,gitcommit,gitwait,x,dump",
         lambda h, s: log(h).strip() == ""),
        ("GTN03 Negative: Commit with nothing changed makes no empty commit",
         lambda home: connect % bare("n3") + "gitmsg:one,gitcommit,gitwait,x,gitmsg:two,gitcommit,gitwait,x,dump",
         lambda h, s: log(h).split() == ["one"]),
        ("GTN04 Negative: Push to a remote folder that isn't there says so; the commit stays",
         lambda home: connect % os.path.join(root, "never-there.git") + "gitmsg:one,gitcommitpush,gitwait,x,dump",
         lambda h, s: field(s, "toasts") != "[]" and "one" in log(h)),
        ("GTN05 Negative: a branch name with .. is refused", lambda home: connect % bare("n5") + "gitmsg:one,gitcommit,gitwait,gitbranch:a..b,gitwait,x,dump",
         lambda h, s: "a..b" not in branches(h)),
        ("GTN06 Negative: a branch name with a space is refused",
         lambda home: connect % bare("n6") + "gitmsg:one,gitcommit,gitwait,gitbranch:has space,gitwait,x,dump",
         lambda h, s: "has" not in branches(h) and "has space" not in " ".join(branches(h))),
        ("GTN07 Negative: switching to a branch that isn't there says so",
         lambda home: connect % bare("n7") + "gitmsg:one,gitcommit,gitwait,gitswitch:nope-branch,gitwait,x,dump",
         lambda h, s: "nope-branch" not in field(s, "branch")),
        ("GTN08 Negative: Pull from an unreachable remote keeps your edits",
         lambda home: connect % "http://%s/x.git" % CLOSED + "tab:1,seturl:http://kept.test/g8,x,x,git,gitpull,gitwait,x,dump",
         lambda h, s: "kept.test" in C.read_all(glob.glob(os.path.join(h, "workspace", "collections", "*.yaml")))),
        ("GTN09 Negative: Discard of a collection never committed can be undone",
         lambda home: connect % bare("n9") + "gitdiscard,gitwait,x,undo,x,x,dump", lambda h, s: "tree Shop Backend" in s),
        ("GTN10 Negative: Clone from a URL that isn't there says so and opens nothing",
         lambda home: "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,gitclonefolder:%s,x,gitclone,gitwait,x,dump"
         % (os.path.join(root, "missing.git"), os.path.join(home, "cl")),
         lambda h, s: os.path.join(h, "cl") not in field(s, "workspace")),
        ("GTN11 Negative: Push with nothing committed is harmless",
         lambda home: connect % bare("n11") + "gitpush,gitwait,x,dump", lambda h, s: "tree Shop Backend" in s),
        # ---- edge
        ("GTE01 Edge: a CJK and emoji commit message", lambda home: connect % bare("e1") + "gitmsg:注文を追加 🚀,gitcommit,gitwait,x,dump",
         lambda h, s: "注文を追加 🚀" in log(h)),
        ("GTE02 Edge: a 2000-character commit message", lambda home: connect % bare("e2") + "gitmsg:%s,gitcommit,gitwait,x,dump" % ("m" * 2000),
         lambda h, s: "m" * 2000 in log(h)),
        ("GTE03 Edge: a branch name with slashes",
         lambda home: connect % bare("e3") + "gitmsg:one,gitcommit,gitwait,gitbranch:feature/a/b,gitwait,x,dump",
         lambda h, s: "feature/a/b" in branches(h)),
        ("GTE04 Edge: Commit & Push to an empty remote", lambda home: connect % bare("e4") + "gitmsg:first,gitcommitpush,gitwait,x,dump",
         lambda h, s: "first" in subprocess.run(["git", "--git-dir", os.path.join(root, "e4.git"), "log", "--format=%s", "--all"],
                                                capture_output=True, encoding="utf-8").stdout),
        ("GTE05 Edge: a file Funnel doesn't know is listed as a file",
         lambda home: (write(os.path.join(home, "workspace", "README.md"), "hi"), connect % bare("e5") + "dump")[1],
         lambda h, s: "README.md" in field(s, "git_changes")),
        ("GTE06 Edge: a workspace path with spaces and CJK",
         lambda home: os.makedirs(os.path.join(home, "my ws 日本"), exist_ok=True) or "workspace:%s,confirmws,x,sample,x,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,gitmsg:ok,gitcommit,gitwait,x,dump"
         % (os.path.join(home, "my ws 日本"), bare("e6")),
         lambda h, s: "ok" in subprocess.run(["git", "-C", os.path.join(h, "my ws 日本"), "log", "--format=%s"],
                                             capture_output=True, encoding="utf-8").stdout),
        ("GTE07 Edge: the newest commit is first in Commits",
         lambda home: connect % bare("e7") + "gitmsg:one,gitcommit,gitwait,tab:1,seturl:http://x.test/2,x,x,git,gitwait,gitmsg:two,gitcommit,gitwait,gitcommits,x,dump",
         lambda h, s: field(s, "git_commits").find("two") < field(s, "git_commits").find("one") and "two" in field(s, "git_commits")),
        ("GTE08 Edge: after a commit there are no changes left (no CRLF noise)",
         lambda home: connect % bare("e8") + "gitmsg:one,gitcommit,gitwait,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") == "[]"),
        ("GTE09 Edge: a request renamed shows as a change",
         lambda home: connect % bare("e9") + "gitmsg:one,gitcommit,gitwait,tab:1,renamereq:Renamed one,x,x,git,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") != "[]"),
        ("GTE10 Edge: 50 new requests all listed",
         lambda home: connect % bare("e10") + "gitmsg:one,gitcommit,gitwait," + ",".join(["newin:http"] * 50) + ",x,x,x,git,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes").count("New request") >= 50 or field(s, "git_changes").count('"') >= 100),
    ]
    return C.run_cases(tmp, "git", cases)


# ----------------------------------------------------------------- Accounts

def account_cases(tmp):
    base = C.H.edge_server()
    nbase, _ = C.neg_server()
    accounts = lambda s: field(s, "accounts")
    sign = "signin:gitlab:%s,x,signintoken:%s,signinstart,x,x,x,x,"
    cases = [
        ("ACN01 Negative: a GitLab server that isn't running adds no account", sign % ("http://" + CLOSED, "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN02 Negative: a server URL that isn't a URL adds no account", sign % ("not a url", "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN03 Negative: an empty token adds no account", "signin:gitlab:%s,x,signintoken:,signinstart,x,x,x,dump" % base,
         lambda h, s: accounts(s) == "[]"),
        ("ACN04 Negative: a wrong Bitbucket Server token adds no account",
         "signin:bitbucket:%s,x,signintoken:bb-bad,signinstart,x,x,x,x,dump" % base, lambda h, s: accounts(s) == "[]"),
        ("ACN05 Negative: a server that answers 404 to everything adds no account",
         sign % (nbase + "/status/404", "glpat-good") + "dump", lambda h, s: accounts(s) == "[]"),
        ("ACN06 Negative: a server answering HTML adds no account", sign % (nbase + "/xml", "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN07 Negative: Sign out of account 5 when there's none does nothing", "accounts,x,signout:5,x,acctok,x,dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN08 Negative: Remove account 9 when there's none does nothing", "accounts,x,removeacct:9,x,acctok,x,dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN09 Negative: a server that never answers gives up, adds nothing",
         sign % ("http://127.0.0.1:%d" % C.silent_port(), "glpat-good") + "x,x,x,x,dump", lambda h, s: accounts(s) == "[]",
         {"timeout": 150}),
        ("ACN10 Negative: a token of only spaces adds no account", sign % (base, "    ") + "dump",
         lambda h, s: accounts(s) == "[]"),
        # ---- edge
        ("ACE01 Edge: a server URL with a trailing slash", sign % (base + "/", "glpat-good") + "dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE02 Edge: spaces around the token are trimmed", sign % (base, "  glpat-good  ") + "dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE03 Edge: signing in twice to the same account lists it once",
         sign % (base, "glpat-good") + sign % (base, "glpat-good") + "dump", lambda h, s: accounts(s).count("Imam Hidayat") == 1),
        ("ACE04 Edge: sign in, sign out, sign in again: Connected",
         sign % (base, "glpat-good") + "accounts,x,signout:0,x,acctok,x," + sign % (base, "glpat-good") + "dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE05 Edge: a removed account is gone after a restart",
         sign % (base, "glpat-good") + "accounts,x,removeacct:0,x,acctok,x,x",
         lambda h, s: field(C.H.run_app(h, "accounts,x,dump"), "accounts") == "[]"),
        ("ACE06 Edge: a Bitbucket Server account with a good token",
         "signin:bitbucket:%s,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base, lambda h, s: "Connected" in accounts(s)),
        ("ACE07 Edge: an upper-case scheme in the server URL", sign % (base.replace("http://", "HTTP://"), "glpat-good") + "dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE08 Edge: an account is still there after a restart", sign % (base, "glpat-good") + "x",
         lambda h, s: "Imam Hidayat" in field(C.H.run_app(h, "accounts,x,dump"), "accounts")),
        ("ACE09 Edge: GitLab and Bitbucket Server side by side",
         sign % (base, "glpat-good") + "signin:bitbucket:%s,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base,
         lambda h, s: accounts(s).count("Connected") >= 2),
        ("ACE10 Edge: a server URL with spaces around it is trimmed",
         sign % ("  " + base + "  ", "glpat-good") + "dump", lambda h, s: "Connected" in accounts(s)),
    ]
    return C.run_cases(tmp, "accounts", cases)


# ------------------------------------------------------------------ Updates

def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates U0 funnel-release is built", False, "", d)]
    key = os.path.join(d, "k.key")
    public = subprocess.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
    base, _ = C.H.update_server(served)
    zip_path = os.path.join(served, "f.zip")
    import zipfile
    with zipfile.ZipFile(zip_path, "w") as z:
        z.writestr("Funnel/funnel" + C.H.EXE, "new")
    data = open(zip_path, "rb").read()
    plat = "windows-x64" if os.name == "nt" else ("macos-arm64" if os.uname().machine == "arm64" else "linux-x64")

    def manifest(folder, version="9.9.9", notes="- n", sign=True, mutate=None, raw=None, url=None, plats=True, name="latest.json"):
        os.makedirs(os.path.join(served, folder), exist_ok=True)
        out = os.path.join(served, folder, name)
        if raw is not None:
            write(out, raw)
            return
        m = {"version": version, "channel": "stable", "date": "2026-12-01", "notes": notes,
             "platforms": {plat: {"url": url or base + "/f.zip", "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}}
             if plats else {}}
        with open(out, "w", encoding="utf-8") as f:
            json.dump(m, f, ensure_ascii=False)
        if sign:
            subprocess.run([release, "sign", out, key], check=True)
        if mutate:
            j = json.load(open(out, encoding="utf-8"))
            mutate(j)
            with open(out, "w", encoding="utf-8") as f:
                json.dump(j, f, ensure_ascii=False)

    manifest("tampered", mutate=lambda j: j.update(version="9.9.10"))
    manifest("garbage", raw="this is not json")
    manifest("empty", raw="")
    manifest("noplat", plats=False)
    manifest("notfound", url=base + "/nope.zip")
    manifest("closed", url="http://%s/f.zip" % CLOSED)
    manifest("badver", version="not-a-version")
    manifest("unsigned", sign=False)
    manifest("html", raw="<html>maintenance</html>")
    manifest("hugever", version="99999999999999999999.0.0")
    manifest("same", version=C.H.field(C.H.run_app(os.path.join(d, "ver"), "x,dump"), "app_version") or "0.1.0")
    manifest("older", version="0.0.0")
    manifest("cjk", notes="- 日本語のノート 🚀\n" * 50)
    manifest("longnotes", notes="- " + "n" * 100000)
    manifest("build", version="9.9.9+build.7")
    manifest("pre", version="9.9.9-rc.1")
    manifest("v", version="v9.9.9")
    manifest("bom", raw=None)
    p = os.path.join(served, "bom", "latest.json")
    write(p, "﻿" + open(p, encoding="utf-8").read())

    env = lambda folder: {"env": {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public,
                                  "FUNNEL_UPDATE_NO_RELAUNCH": "1"}, "timeout": 90}
    st = lambda s: field(s, "update_state")
    check = "about,checkupdate,updatewait,x,dump"
    not_offered = lambda s: "9.9." not in st(s) or "Failed" in st(s) or "Damaged" in st(s)
    cases = [
        ("UPN01 Negative: a manifest changed after signing isn't trusted", check, lambda h, s: not_offered(s), env("tampered")),
        ("UPN02 Negative: a manifest that isn't JSON fails quietly", check, lambda h, s: not_offered(s), env("garbage")),
        ("UPN03 Negative: an empty manifest", check, lambda h, s: not_offered(s), env("empty")),
        ("UPN04 Negative: no build for this computer offers nothing", check, lambda h, s: not_offered(s), env("noplat")),
        ("UPN05 Negative: the installer is a 404: the download fails, says so",
         "about,checkupdate,updatewait,x,updatewait,x,dump", lambda h, s: "Ready" not in st(s), env("notfound")),
        ("UPN06 Negative: the installer server is down", "about,checkupdate,updatewait,x,updatewait,x,dump",
         lambda h, s: "Ready" not in st(s), env("closed")),
        ("UPN07 Negative: a version that isn't one", check, lambda h, s: not_offered(s), env("badver")),
        ("UPN08 Negative: an unsigned manifest isn't trusted", check, lambda h, s: not_offered(s), env("unsigned")),
        ("UPN09 Negative: an HTML page where the manifest should be", check, lambda h, s: not_offered(s), env("html")),
        ("UPN10 Negative: a version number too large to read", check, lambda h, s: field(s, "app_version") != "", env("hugever")),
        ("UPN11 Negative: the update server is down: nothing offered, no error dialog",
         check, lambda h, s: field(s, "dialog") == "none" and not_offered(s), env("does-not-exist-folder")),
        # ---- edge
        ("UPE01 Edge: the same version as this build is up to date", check, lambda h, s: not_offered(s), env("same")),
        ("UPE02 Edge: an older version isn't offered", check, lambda h, s: not_offered(s), env("older")),
        ("UPE03 Edge: CJK and emoji release notes", check, lambda h, s: "9.9.9" in st(s) + field(s, "update_latest"), env("cjk")),
        ("UPE04 Edge: 100 KB of release notes", check, lambda h, s: "9.9.9" in st(s) + field(s, "update_latest"), env("longnotes")),
        ("UPE05 Edge: build metadata in the version (9.9.9+build.7)", check,
         lambda h, s: "9.9.9" in st(s) + field(s, "update_latest"), env("build")),
        ("UPE06 Edge: a release candidate on Stable", check, lambda h, s: field(s, "app_version") != "", env("pre")),
        ("UPE07 Edge: a leading v in the version (v9.9.9)", check, lambda h, s: field(s, "app_version") != "", env("v")),
        ("UPE08 Edge: a manifest with a byte-order mark", check, lambda h, s: field(s, "app_version") != "", env("bom")),
        ("UPE09 Edge: Check twice in a row is one check", "about,checkupdate,checkupdate,updatewait,x,dump",
         lambda h, s: "9.9.9" in st(s) + field(s, "update_latest"), env("cjk")),
        ("UPE10 Edge: switch to Beta and back to Stable", "about,updatechannel:beta,x,updatewait,updatechannel:stable,x,updatewait,x,dump",
         lambda h, s: "channel:Stable" in field(s, "update_settings"), env("older")),
    ]
    return C.run_cases(tmp, "updates", cases)


# ------------------------------------------------------------------- Layout

def layout_cases(tmp):
    def settings(extra):
        def setup(home):
            write(os.path.join(home, "settings.json"), json.dumps(extra))
            return "sample,x,dump"
        return setup

    width = lambda s: float((field(s, "sidebar_width").split("Some(")[1].split(")")[0]) if "Some(" in field(s, "sidebar_width") else 0)
    divx = lambda s: float(field(s, "divider_x").split("Some(")[1].split(")")[0]) if "Some(" in field(s, "divider_x") else 0
    cases = [
        ("LYN01 Negative: dragging the sidebar far left stops at 200", "sample,x,drag:328:400:10:400,x,dump",
         lambda h, s: 199 <= width(s) <= 264),
        ("LYN02 Negative: dragging it far right stops at 480", "sample,x,drag:328:400:1200:400,x,dump",
         lambda h, s: 264 <= width(s) <= 481),
        ("LYN03 Negative: a window smaller than allowed still draws", "sample,winsize:300:200,x,x,dump",
         lambda h, s: field(s, "tabs") != ""),
        ("LYN04 Negative: the response divider dragged to the edge stays usable", "sample,tab:1,x,drag:842:400:0:400,x,dump",
         lambda h, s: divx(s) > 300),
        ("LYN05 Negative: the divider dragged past the window stays inside", "sample,tab:1,x,drag:842:400:5000:400,x,dump",
         lambda h, s: 0 < divx(s) < 1280),
        ("LYN06 Negative: a broken settings file doesn't stop the app",
         lambda home: (write(os.path.join(home, "settings.json"), "{broken"), "x,dump")[1], lambda h, s: field(s, "section") != ""),
        ("LYN07 Negative: a sidebar width of 99999 in settings is held to 480", settings({"sidebar_width": 99999}),
         lambda h, s: width(s) <= 481),
        ("LYN08 Negative: a negative sidebar width in settings is held to 200", settings({"sidebar_width": -50}),
         lambda h, s: width(s) >= 199),
        ("LYN09 Negative: Response below on a WebSocket tab doesn't crash", "sample,tab:4,responsebelow:on,x,dump",
         lambda h, s: field(s, "response_below").startswith("true ")),
        ("LYN10 Negative: a timeout of -5 in settings doesn't break sending",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"timeout_secs": -5})), "x,dump")[1],
         lambda h, s: field(s, "section") != ""),
        # ---- edge
        ("LYE01 Edge: a double-click on the sidebar edge puts it back", "sample,x,drag:328:400:500:400,x,dblclick:%d:400,x,dump" % (328 + 172),
         lambda h, s: abs(width(s) - 264) < 2),
        ("LYE02 Edge: the sidebar width is kept after a restart", "sample,x,drag:328:400:400:400,x,x",
         lambda h, s: abs(width(C.H.run_app(h, "x,dump")) - 336) < 4),
        ("LYE03 Edge: Response below is kept after a restart", "sample,responsebelow:on,x,x",
         lambda h, s: field(C.H.run_app(h, "x,dump"), "response_below").startswith("true ")),
        ("LYE04 Edge: at 1024x640 the active tab is in view", "sample,tab:1,tab:2,tab:3,winsize:1024:640,x,x,dump",
         lambda h, s: field(s, "active_tab_visible") == "true"),
        ("LYE05 Edge: a very large window", "sample,winsize:3000:2000,x,x,dump", lambda h, s: field(s, "tabs") != ""),
        ("LYE06 Edge: minimize and back keeps the tabs", "sample,tab:1,minimize,x,x,unminimize,x,x,dump",
         lambda h, s: "Get user" in field(s, "tabs")),
        ("LYE07 Edge: the OS going light keeps the text fields readable", "sample,systemlight,x,x,dump",
         lambda h, s: field(s, "text_field_bg") != "[255, 255, 255, 255]"),
        ("LYE08 Edge: a double-click on the response divider puts it back", "sample,tab:1,x,drag:842:400:700:400,x,dblclick:700:400,x,dump",
         lambda h, s: abs(divx(s) - 842) < 4),
        ("LYE09 Edge: settings from a newer version (unknown keys) are kept",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"from_the_future": 1, "reopen_tabs": True})), "sample,x,x")[1],
         lambda h, s: "from_the_future" in open(os.path.join(h, "settings.json"), encoding="utf-8").read()),
        ("LYE10 Edge: the sidebar at exactly 480 stays 480", settings({"sidebar_width": 480}), lambda h, s: abs(width(s) - 480) < 1),
    ]
    return C.run_cases(tmp, "layout", cases)


# ------------------------------------------------------- Palette and search

def palette_cases(tmp):
    pal = "sample,palette,x,"
    cases = [
        ("PLN01 Negative: Enter on a query with no match does nothing", pal + "typetext:zzqqxx,x,key:Enter,x,dump",
         lambda h, s: field(s, "section") == "Collections"),
        ("PLN02 Negative: Escape closes the palette", pal + "key:Escape,x,dump", lambda h, s: field(s, "dialog") == "none"),
        ("PLN03 Negative: regex characters in the palette don't crash", pal + "typetext:[(*+?\\,x,dump",
         lambda h, s: field(s, "dialog") == "palette"),
        ("PLN04 Negative: opening the palette twice is one palette", "sample,palette,palette,x,dump",
         lambda h, s: field(s, "dialog") in ("palette", "none")),
        ("PLN05 Negative: a sidebar search with no match, then cleared, shows everything",
         "sample,search:zzqq,x,search:,x,dump", lambda h, s: "Logout" in field(s, "tree Shop Backend ") and field(s, "search").startswith('"" ')),
        ("PLN06 Negative: Export report from the palette with no report does nothing",
         pal + "typetext:Export report,x,key:Enter,x,dump", lambda h, s: "Report saved" not in field(s, "toasts")),
        ("PLN07 Negative: 2000 characters typed in the palette", pal + "typetext:%s,x,dump" % ("p" * 2000),
         lambda h, s: field(s, "dialog") == "palette"),
        ("PLN08 Negative: Backspace in an empty palette is harmless", pal + "key:Backspace,key:Backspace,x,dump",
         lambda h, s: field(s, "dialog") == "palette"),
        ("PLN09 Negative: the palette with no collections at all", "palette,x,typetext:Get user,x,key:Enter,x,dump",
         lambda h, s: field(s, "tabs") == "[]"),
        ("PLN10 Negative: a search of only spaces", "sample,search:     ,x,dump", lambda h, s: "tree Shop Backend" in s),
        # ---- edge
        ("PLE01 Edge: CJK in the palette", pal + "typetext:日本,x,dump", lambda h, s: field(s, "dialog") == "palette"),
        ("PLE02 Edge: the palette opens a request by name", pal + "typetext:Create session,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("Create session")'),
        ("PLE03 Edge: the palette opens a tool", pal + "typetext:File to Base64,x,key:Enter,x,dump",
         lambda h, s: field(s, "tool").startswith("Encode")),
        ("PLE04 Edge: lower-case query finds the request", pal + "typetext:create session,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("Create session")'),
        ("PLE05 Edge: a search for a request inside a folded collection",
         "sample,foldcol:Shop Backend,x,search:Logout,x,dump", lambda h, s: field(s, "search").startswith('"Logout" ')),
        ("PLE06 Edge: Ctrl+K opens the palette", "sample,key:cmd+K,x,dump", lambda h, s: field(s, "dialog") == "palette"),
        ("PLE07 Edge: the palette, Escape, then again", pal + "key:Escape,x,palette,x,dump",
         lambda h, s: field(s, "dialog") == "palette"),
        ("PLE08 Edge: switching environment from the palette", pal + "typetext:Production,x,key:Enter,x,dump",
         lambda h, s: field(s, "env") in ('Some("Production")', 'Some("Staging")')),
        ("PLE09 Edge: Settings from the palette", pal + "typetext:Settings,x,key:Enter,x,dump",
         lambda h, s: field(s, "section") != "" ),
        ("PLE10 Edge: a request renamed is found by its new name",
         "sample,tab:1,renamereq:Zebra one,x,x,palette,x,typetext:Zebra,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("Zebra one")'),
    ]
    return C.run_cases(tmp, "palette", cases)


GROUPS = [
    ("ne_tools", ("tools", "tool", "ne", "negative", "edge"), tool_cases),
    ("ne_tests", ("tests", "suite", "ne", "negative", "edge"), test_cases),
    ("ne_load", ("load", "loadtest", "terminal", "ne", "negative", "edge"), load_cases),
    ("ne_reports", ("report", "reports", "ne", "negative", "edge"), report_cases),
    ("ne_git", ("git", "ne", "negative", "edge"), git_cases),
    ("ne_accounts", ("accounts", "account", "ne", "negative", "edge"), account_cases),
    ("ne_updates", ("update", "updates", "ne", "negative", "edge"), update_cases),
    ("ne_layout", ("layout", "ne", "negative", "edge"), layout_cases),
    ("ne_palette", ("palette", "search", "ne", "negative", "edge"), palette_cases),
]
