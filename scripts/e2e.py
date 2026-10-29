#!/usr/bin/env python3
"""End-to-end check of every Funnel feature in the real app.

Each case starts the app (built with `--features screenshot`) with its own
temporary data folder, plays a script of steps — real clicks and key
presses, see `crates/funnel-desktop/src/debug.rs` — and then checks the state
the app wrote (`state.txt`) and the files it saved.

    make e2e                       # everything (needs internet)
    python3 scripts/e2e.py --offline   # only cases without network
    python3 scripts/e2e.py -k delete   # cases whose name contains "delete"
    python3 scripts/e2e.py -k git      # only the workspace / Git sharing cases
    python3 scripts/e2e.py -k privacy  # only the "no machine paths in YAML" cases

Opens real windows for a few seconds each; leave the machine alone while it runs.
"""

import argparse
import glob
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "debug", "funnel")
FX = os.path.join(ROOT, "tests", "e2e", "fixtures")


class Case:
    def __init__(self, name, script, check, online=False, wait=800):
        self.name, self.script, self.check, self.online, self.wait = name, script, check, online, wait


def run_app(home, script, wait=800, timeout=120):
    """Run one scripted session in `home`; return the dumped state text."""
    os.makedirs(home, exist_ok=True)
    env = dict(
        os.environ,
        FUNNEL_HOME=home,
        FUNNEL_SECRETS="memory",
        FUNNEL_SCREENSHOT=os.path.join(home, "shot.png"),
        FUNNEL_SCRIPT=script,
        FUNNEL_WAIT=str(wait),
    )
    env.pop("FUNNEL_WORKSPACE", None)
    try:
        subprocess.run([BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout)
    except subprocess.TimeoutExpired:
        return ""
    try:
        with open(os.path.join(home, "state.txt")) as f:
            return f.read()
    except FileNotFoundError:
        return ""


def field(state, key):
    m = re.search(r"^%s=(.*)$" % re.escape(key), state, re.M)
    return m.group(1) if m else ""


def read(path):
    with open(path) as f:
        return f.read()


def toast_height(state):
    """Height in points of the toast area, from `toast_area=Some([[x y] - [x y]])`."""
    m = re.search(r"toast_area=Some\(\[\[[\d.]+ ([\d.]+)\] - \[[\d.]+ ([\d.]+)\]\]\)", state)
    return float(m.group(2)) - float(m.group(1)) if m else None


def yaml_in(home, kind="collections"):
    return "".join(read(p) for p in glob.glob(os.path.join(home, "workspace", kind, "*.yaml")))


def fx(name):
    return os.path.join(FX, name)


SAMPLE = "Shop Backend = [\"SayHello\", \"Get user\", \"Create session\", \"Logout\", \"Echo feed\"]"

CASES = [
    # ---- requests
    Case("01 sample collection", "sample,dump", lambda h, s: SAMPLE in s),
    Case("02 REST GET", "sample,tab:1,send,x,x,x,dump", lambda h, s: field(s, "response").startswith("200"), online=True),
    Case("03 REST POST", "sample,tab:2,send,x,x,x,dump", lambda h, s: field(s, "response").startswith("200"), online=True),
    Case("04 REST DELETE", "sample,tab:3,send,x,x,x,dump", lambda h, s: field(s, "response").startswith("200"), online=True),
    Case("05 gRPC unary (proto)", "sample,tab:0,send,x,x,x,x,dump",
         lambda h, s: '"hello Funnel"' in field(s, "response"), online=True),
    Case("06 WebSocket connect, send, echo", "sample,tab:4,send,x,x,x,x,send,x,x,dump",
         lambda h, s: field(s, "ws_log").count("subscribe") >= 2, online=True),
    Case("07 Cancel with Esc", "pastefile:%s,x,send,key:Escape,x,dump" % fx("slow.txt"),
         lambda h, s: "cancelled" in field(s, "error"), online=True),
    Case("08 Production asks before POST", "sample,envname:Production,tab:2,send,x,dump",
         lambda h, s: field(s, "dialog").startswith("confirm-production POST")),
    # ---- import
    Case("09 Import .proto (bundled into workspace)", "importfile:%s,x,apply,x,dump" % fx("orders.proto"),
         lambda h, s: "CreateOrder" in s
         and os.path.exists(os.path.join(h, "workspace", "protos", "orders.binpb"))
         and "protos/orders.binpb" in yaml_in(h)),
    Case("10 Import Postman", "importfile:%s,x,apply,x,dump" % fx("postman.json"),
         lambda h, s: "List pets" in s and "Add pet" in s),
    Case("11 Import .env (secret goes to keychain)", "sample,importfile:%s,x,apply,x,dump" % fx(".env.qa"),
         lambda h, s: "Qa" in read(os.path.join(h, "environments.json"))
         and "secret123" not in read(os.path.join(h, "environments.json"))),
    Case("12 Paste cURL and send", "pastefile:%s,x,send,x,x,dump" % fx("curl.txt"),
         lambda h, s: "POST /post" in s and field(s, "response").startswith("200"), online=True),
    Case("13 Import from server (reflection, TLS)", "import,servertls,server:grpcb.in:9001,waitserver,x,apply,x,send,x,x,dump",
         lambda h, s: "Sum" in s and field(s, "response").startswith("OK"), online=True),
    Case("14 Import from a server that is down", "import,server:localhost:1,x,x,apply,x,dump",
         lambda h, s: field(s, "dialog").startswith("import") and "collection Imported" not in s),
    # ---- collections
    Case("15 New request in a folder", "sample,newin:http,x,dump", lambda h, s: field(s, "active") == 'Some("New request")'),
    Case("16 New folder asks for a name", "sample,newin:folder,x,dump", lambda h, s: field(s, "dialog") == 'rename "New folder"'),
    Case("17 Duplicate (cmd+D)", "sample,tab:1,key:cmd+D,x,dump", lambda h, s: field(s, "active") == 'Some("Get user copy")'),
    Case("18 Rename (F2)", "sample,tab:1,key:F2,x,dump", lambda h, s: field(s, "dialog") == 'rename "Get user"'),
    Case("19 Delete asks first", "sample,tab:1,key:Backspace,x,dump",
         lambda h, s: field(s, "dialog").startswith('delete "Delete "Get user"?"')),
    Case("20 Delete then Undo", "sample,tab:1,key:Backspace,confirm,x,undo,x,dump",
         lambda h, s: "Restored" in field(s, "toasts") and SAMPLE in s),
    Case("21 Delete warns about tests using it", "sample,addtest:1,tab:1,key:Delete,x,dump",
         lambda h, s: "Used by the test" in field(s, "dialog")),
    # ---- drag & drop (real pointer drags over several frames)
    Case("39 Drag a request into a folder", "sample,drag:170:339:150:209,x,dump",
         lambda h, s: "Public API{Get user, Create session, Logout, Echo feed}, Realtime{}" in s),
    Case("40 Drag to reorder (drop above)", "sample,drag:170:287:170:228,x,dump",
         lambda h, s: "Public API{Logout, Get user, Create session}" in s),
    Case("41 A folder can't go into itself", "sample,drag:150:131:170:157,x,dump",
         lambda h, s: "can't be moved into itself" in field(s, "toasts") and "hello.proto{HelloService{SayHello}}" in s),
    Case("42 Undo a move", "sample,drag:170:339:150:209,x,undo,x,dump",
         lambda h, s: "Realtime{Echo feed}" in s and "Restored" in field(s, "toasts")),
    Case("45 Undo toasts stay compact", "sample,tab:1,key:Backspace,confirm,x,dump",
         lambda h, s: toast_height(s) is not None and toast_height(s) < 200),
    Case("43 Move across collections keeps tests pointing right", "sample,addtest:1,newcol,close,moveto:Get user:New collection,x,dump",
         lambda h, s: "tree New collection = Get user" in s
         and re.search(r'"New collection", "(\w+)"', field(s, "collection_ids")).group(1) in field(s, "steps")),
    Case("44 Click still opens a request", "sample,click:170:235,x,dump", lambda h, s: field(s, "active") == 'Some("Get user")'),
    Case("66 gRPC metadata from JSON, saved like typed rows",
         "sample,tab:0,kvjson:on,kvjsonfile:%s,x,x,dump" % fx("metadata.json"),
         lambda h, s: field(s, "kv_rows") == '["authorization=Bearer {{token}}", "x-tenant=shop-a", "x-tenant=shop-b", "x-retries=3"]'
         and "key: x-tenant" in yaml_in(h)),
    Case("67 Broken metadata JSON says where and keeps the rows",
         "sample,tab:0,kvjson:on,kvjsonfile:%s,kvjsonfile:%s,x,dump" % (fx("metadata.json"), fx("metadata-broken.json")),
         lambda h, s: "Line 4" in field(s, "kv_json") and field(s, "kv_rows").count("=") == 4),
    Case("68 REST headers from JSON",
         "sample,tab:1,kvjson:on,kvjsonfile:%s,x,dump" % fx("metadata.json"),
         lambda h, s: "x-retries=3" in field(s, "kv_rows") and field(s, "kv_rows").count("x-tenant") == 2),
    Case("69 gRPC with JSON metadata still sends",
         "sample,tab:0,kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % fx("metadata.json"),
         lambda h, s: '"hello Funnel"' in field(s, "response"), online=True),
    Case("71 OS in Light Mode keeps Funnel's dark text fields",
         "sample,tab:0,systemlight,x,dump",
         lambda h, s: field(s, "text_field_bg") == "[35, 36, 39, 255]"),
    Case("72 Cmd+P searches the sidebar from any page",
         "sample,git,x,key:cmd+P,x,pastetext:%s,x,dump" % fx("search.txt"),
         lambda h, s: field(s, "section") == "Collections" and field(s, "search") == '"logout" tests_search=""'),
    Case("65 Delete an environment from its column header",
         "sample,env,x,rclick:1062:225,x,hover:1107:337,click:1107:337,x,confirm,x,dump",
         lambda h, s: field(s, "envs") == '["Local", "Staging"]' and 'Deleted \\"Production\\"' in field(s, "toasts")),
    # ---- shortcuts & navigation
    Case("22 cmd+K palette", "sample,key:cmd+K,x,dump", lambda h, s: field(s, "dialog") == "palette"),
    Case("23 cmd+N new request", "sample,key:cmd+N,x,dump", lambda h, s: field(s, "active") == 'Some("New request")'),
    Case("24 cmd+W closes, tree follows the active tab", "sample,tab:1,key:cmd+W,x,dump",
         lambda h, s: field(s, "active") == field(s, "selected")),
    Case("25 cmd+E switches environment", "sample,key:cmd+E,x,dump", lambda h, s: field(s, "env") == 'Some("Production")'),
    Case("26 cmd+I opens Import", "key:cmd+I,x,dump", lambda h, s: field(s, "dialog").startswith("import")),
    Case("27 cmd+, opens Settings", "sample,key:cmd+Comma,x,dump", lambda h, s: field(s, "section") == "Settings"),
    # ---- history & tests
    Case("28 History resend", "sample,tab:1,send,x,x,history,resend,x,x,dump",
         lambda h, s: field(s, "history") == "2", online=True),
    Case("29 Test run passes and is saved", "sample,addtest:1,addtest:2,addtest:0,runtest,x,x,x,x,x,x,dump",
         lambda h, s: "all passed" in field(s, "runs") and yaml_in(h, "tests")
         and os.path.exists(os.path.join(h, "test_runs.jsonl")), online=True),
    Case("30 Test run reports a failed check", "sample,addtest:1,addtest:0,failcheck,runtest,x,x,x,x,x,dump",
         lambda h, s: "1 failed" in field(s, "runs"), online=True),
]


def git(cwd, *args):
    subprocess.run(["git", "-c", "user.email=e2e@funnel", "-c", "user.name=e2e", *args], cwd=cwd, check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


LEAKS = ("/Users/", "/private/", "/var/folders/", "/home/", "C:\\")


def leaked_paths(home):
    """Lines in any workspace YAML that hold a path from this computer."""
    out = []
    for p in glob.glob(os.path.join(home, "workspace", "**", "*.yaml"), recursive=True):
        for line in read(p).splitlines():
            if any(m in line for m in LEAKS) or line.strip().startswith("- /"):
                out.append("%s: %s" % (os.path.basename(p), line.strip()))
    return out


def privacy_cases(tmp, online):
    """The shared YAML never holds a path from this computer."""
    results = []
    h = os.path.join(tmp, "privacy")
    upload = fx("curl.txt")
    s = run_app(h, "sample,importfile:%s,x,apply,x,newin:http,multipart:%s,x,x,dump" % (fx("orders.proto"), upload))
    leaks = leaked_paths(h)
    local = read(os.path.join(h, "local-paths.json")) if os.path.exists(os.path.join(h, "local-paths.json")) else ""
    results.append(("46 YAML has no machine paths (outside .proto + upload)",
                     not leaks and os.path.exists(os.path.join(h, "workspace", "protos", "orders.binpb"))
                     and upload in local, s + "\nleaks: %s\nlocal: %s" % (leaks, local[:300]), h))

    s = run_app(h, "x,dump")
    results.append(("47 Upload path still there after restart (this computer only)",
                     "New request" in s and os.path.exists(os.path.join(h, "local-paths.json"))
                     and upload in read(os.path.join(h, "local-paths.json")) and not leaked_paths(h), s, h))

    # Old data, like collections saved before this change: an absolute path in the YAML.
    old = os.path.join(tmp, "legacy")
    run_app(old, "sample,dump")
    for p in glob.glob(os.path.join(old, "workspace", "collections", "*.yaml")):
        text = read(p).replace("- protos/hello.proto", "- %s" % fx("orders.proto"))
        with open(p, "w") as f:
            f.write(text)
    before = leaked_paths(old)
    s = run_app(old, "x,x,dump")
    results.append(("48 Old YAML with a machine path is cleaned on open",
                     bool(before) and not leaked_paths(old) and "Copied orders.proto" in field(s, "toasts"),
                     s + "\nbefore: %s\nafter: %s" % (before, leaked_paths(old)), old))
    return results


def workspace_cases(tmp, online):
    """Sharing through Git, in order: each step builds on the previous one."""
    results = []
    repo = os.path.join(tmp, "git", "repo")
    clone = os.path.join(tmp, "git", "clone")
    os.makedirs(repo)
    git(repo, "init", "-q", "-b", "main")
    git(repo, "commit", "-q", "--allow-empty", "-m", "init")
    a, b = os.path.join(tmp, "machine-a"), os.path.join(tmp, "machine-b")

    s = run_app(a, "sample,addtest:1,workspace:%s,dump" % repo)
    results.append(("31 Switch dialog sees Git and an empty folder",
                    "existing=(0, 0)" in s and "copy=true" in s and 'git=Some("main")' in s, s, a))

    s = run_app(a, "workspace:%s,confirmws,x,dump" % repo)
    yaml = "".join(read(p) for p in glob.glob(os.path.join(repo, "collections", "*.yaml")))
    results.append(("32 Switch copies work, paths relative, choice saved",
                    "protos/hello.proto" in yaml and tmp not in yaml
                    and bool(glob.glob(os.path.join(repo, "tests", "*.yaml")))
                    and repo in read(os.path.join(a, "settings.json")), s, a))

    if online:
        s = run_app(a, "tab:0,send,x,x,x,x,dump")
        results.append(("33 Restart keeps workspace, gRPC still works",
                        repo in field(s, "workspace") and '"hello Funnel"' in field(s, "response"), s, a))

    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "Funnel collections")
    subprocess.run(["git", "clone", "-q", repo, clone], check=True)
    template = read(os.path.join(repo, "environments.yaml"))
    results.append(("36 Environment names shared, values never",
                    "name: Staging" in template and "name: token" in template and "secret: true" in template
                    and "grpcb.in" not in template and "httpbin" not in template and "token-3f1a" not in template,
                    template, a))

    s = run_app(b, "workspace:%s,confirmws,x,dump" % clone)
    results.append(("34 Second machine (git clone) loads everything",
                    "Get user test" in s and "SayHello" in s and "main" in field(s, "workspace"), s, b))
    results.append(("37 Teammate gets the names to fill in",
                    "Staging" in field(s, "envs") and "token" in field(s, "unfilled")
                    and "from your team" in field(s, "toasts"), s, b))
    s = run_app(b, "tab:0,send,x,x,dump")
    results.append(("38 Sending with an empty variable says which one",
                    "host" in field(s, "error"), s, b))

    for p in glob.glob(os.path.join(repo, "collections", "*.yaml")):
        text = read(p).replace("name: Logout\n", "name: Logout (pulled)\n")
        with open(p, "w") as f:
            f.write(text)
    s = run_app(a, "x,reload,x,dump")
    results.append(("35 Reload picks up outside changes (git pull)", "Logout (pulled)" in s, s, a))
    return results


def git_cases(tmp):
    """The Git panel (screens 21–24): two computers share one remote on disk."""
    results = []
    remote = os.path.join(tmp, "gitpanel", "remote.git")
    os.makedirs(remote)
    subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
    a, b = os.path.join(tmp, "git-a"), os.path.join(tmp, "git-b")

    s = run_app(a, "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,dump,gitwho,gitwait,x" % remote)
    results.append(("51 Git connect: git init + remote, changes in plain words",
                    "git_repo=true" in s and 'git_remote=Some("origin")' in s
                    and "New collection · 5 requests" in field(s, "git_changes")
                    and "Connected to Git" in field(s, "toasts"), s, a))

    s = run_app(a, "git,x,gitmsg:Add Shop collection,gitcommitpush,gitwait,x,dump")
    pushed = subprocess.run(["git", "--git-dir", remote, "log", "--format=%s", "main"],
                            capture_output=True, text=True).stdout
    results.append(("52 Git commit & push from the app",
                    "Add Shop collection" in pushed and "git_changes=[]" in s
                    and '("Add Shop collection", true)' in field(s, "git_remote"), s + pushed, a))

    s = run_app(a, "tab:2,seturl:{{api}}/v2/sessions,x,x,git,gitwait,x,gitsel:0,gitraw,x,dump")
    results.append(("53 Git edit shows per request (and the raw file diff)",
                    "M POST Create session | URL changed" in field(s, "git_changes")
                    and int(field(s, "git_raw") or 0) > 3, s, a))

    s = run_app(a, "git,gitwait,x,gitsel:0,gitdiscard,gitwait,x,dump,undo,x,gitwait,x,x")
    results.append(("54 Git discard puts one request back; undo brings the edit back",
                    "git_changes=[]" in s and "Discarded changes to Create session" in field(s, "toasts")
                    and "/v2/sessions" in "".join(read(p) for p in glob.glob(
                        os.path.join(a, "workspace", "collections", "*.yaml"))), s, a))

    s = run_app(b, "git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x,dump" % remote)
    results.append(("55 Git teammate connects an empty workspace: gets the team's collections",
                    "tree Shop Backend" in s and "git_changes=[]" in s
                    and 'upstream=Some("origin/main")' in s, s, b))

    s = run_app(b, "tab:1,seturl:{{api}}/users/42,x,x,git,gitwait,gitmsg:Get user 42,gitcommitpush,gitwait,x,dump")
    s2 = run_app(a, "git,gitwait,x,gitpull,gitwait,x,dump")
    results.append(("56 Git pull over uncommitted edits of the same file stops and keeps them",
                    "Pull didn't finish" in field(s2, "toasts")
                    and "M POST Create session" in field(s2, "git_changes"), s + s2, a))
    s3 = run_app(a, "git,gitwait,x,gitmsg:New sessions URL,gitcommit,gitwait,gitpull,gitwait,x,dump")
    yaml = "".join(read(p) for p in glob.glob(os.path.join(a, "workspace", "collections", "*.yaml")))
    results.append(("57 Git pull merges a teammate's commit with yours",
                    "Pulled 1 commit" in field(s3, "toasts") and "/users/42" in yaml and "/v2/sessions" in yaml
                    and "git_changes=[]" in s3, s3, a))

    s = run_app(a, "git,gitwait,x,gitbranch:feature/refresh-token,gitwait,x,gitbranches,x,dump")
    results.append(("58 Git new branch and the branch list",
                    'branch=Some("feature/refresh-token")' in s
                    and "feature/refresh-token*" in field(s, "git_branches") and "main" in field(s, "git_branches"),
                    s, a))

    s = run_app(a, "git,gitwait,gitswitch:main,gitwait,x,gitcommits,x,dump")
    results.append(("59 Git switch back and read the commits",
                    'branch=Some("main")' in s and "Get user 42" in field(s, "git_commits")
                    and "M Get user | URL changed" in field(s, "git_commit_items"), s, a))
    return results


def pointer_cases(tmp):
    """Cases that need the pointer to rest on something for a few seconds:
    run one at a time, so no other app window takes the mouse meanwhile."""
    home = os.path.join(tmp, "64")
    # The row's ⋯ menu must stay open while the pointer moves into it.
    s = run_app(home, "sample,env,x,hover:1100:358,x,click:1240:360,x,hover:1180:390,hover:1095:416,x,"
                      "click:1095:416,x,confirm,x,dump")
    results = [("64 Delete a variable from its row menu",
                field(s, "variables") == '["host", "api", "token"]', s, home)]
    # A JSON object pasted into an empty key cell becomes rows.
    home = os.path.join(tmp, "70")
    s = run_app(home, "sample,tab:0,kvjson:off,x,click:394:243,x,click:448:243,x,pastetext:%s,x,x,dump"
                % fx("metadata.json"))
    results.append(("70 Paste a JSON object into the metadata table",
                    field(s, "kv_rows").count("=") == 4, s, home))
    return results


def load_server():
    """A local HTTP server for load tests: every 25th call is a 503."""
    import http.server
    import threading
    count = [0]
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            with lock:
                count[0] += 1
                i = count[0]
            code, body = (503, b"busy") if i % 25 == 0 else (200, b'{"ok":true}')
            self.send_response(code)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1]


def load_cases(tmp, online):
    """Load tests (screens 19–20) against a server on this machine."""
    results = []
    base = load_server()
    home = os.path.join(tmp, "load")
    s = run_app(home, "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -n 300 -c 10 -t 5s,x,dump" % base)
    yaml = "".join(read(p) for p in glob.glob(os.path.join(home, "workspace", "tests", "load", "*.yaml")))
    results.append(("60 Load test from a request, filled from an oha command",
                    "Get user · load stop=Requests(300) c=10" in field(s, "load_tests")
                    and "127.0.0.1" in field(s, "load_preview") and "stop: !requests 300" in yaml, s, home))

    s = run_app(home, "tests,x,runload,loadwait,x,dump")
    runs = field(s, "load_runs")
    results.append(("61 Load test runs every call and reports statuses and pass/fail",
                    "count=300 failed=12" in runs and "503 Service Unavailable" in runs
                    and "Failed · errors 4% ≥ 1%" in runs and "report=true" in s, s, home))

    s = run_app(home, "tests,x,loadconfig,loadcmd:oha -z 60s -c 4,x,runload,x,x,stopload,loadwait,x,dump")
    results.append(("62 Load test Stop ends the run and keeps a report",
                    "#2 Stopped" in field(s, "load_runs") and "running=false" in s, s, home))

    if online:
        h = os.path.join(tmp, "load-grpc")
        s = run_app(h, "sample,newload:0,close,loadcmd:ghz --insecure -n 40 -c 4 --connections 2,x,runload,loadwait,x,dump")
        results.append(("63 gRPC load test over shared connections",
                        "Passed count=40 failed=0" in field(s, "load_runs"), s, h))
    return results


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--offline", action="store_true", help="skip cases that need the internet")
    ap.add_argument("-k", default="", help="only cases whose name contains this text")
    ap.add_argument("-j", type=int, default=3, help="parallel app instances (default 3)")
    ap.add_argument("--keep", action="store_true", help="keep the temporary folders")
    args = ap.parse_args()

    if not os.path.exists(BIN):
        sys.exit("Build first: cargo build -p funnel-desktop --features screenshot")
    tmp = tempfile.mkdtemp(prefix="funnel-e2e-")
    cases = [c for c in CASES if (not args.offline or not c.online) and args.k.lower() in c.name.lower()]

    def check(case):
        home = os.path.join(tmp, case.name.split()[0])
        state = run_app(home, case.script, case.wait)
        try:
            ok = bool(state) and bool(case.check(home, state))
        except (OSError, ValueError):
            ok = False
        return case.name, ok, state, home

    with ThreadPoolExecutor(max_workers=args.j) as pool:
        results = list(pool.map(check, cases))
    if not args.k or args.k.lower() in ("workspace", "git"):
        results += workspace_cases(tmp, not args.offline)
    if not args.k or args.k.lower() in "64 delete a variable from its row menu" or args.k == "70":
        results += pointer_cases(tmp)
    if not args.k or args.k.lower() in ("load", "loadtest"):
        results += load_cases(tmp, not args.offline)
    if not args.k or args.k.lower() in ("git", "gitpanel"):
        results += git_cases(tmp)
    if not args.k or args.k.lower() in ("privacy", "path", "paths"):
        results += privacy_cases(tmp, not args.offline)

    failed = [r for r in results if not r[1]]
    for name, ok, state, home in sorted(results):
        print(("PASS  " if ok else "FAIL  ") + name)
        if not ok:
            print("      data: " + home)
            for line in state.splitlines()[:8]:
                print("      " + line[:140])
    print("\n%d/%d passed%s" % (len(results) - len(failed), len(results), " (offline)" if args.offline else ""))
    if failed or args.keep:
        print("Folders kept in " + tmp)
    else:
        shutil.rmtree(tmp, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
