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
import atexit
import glob
import http.server
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = ".exe" if os.name == "nt" else ""
# FUNNEL_BIN: a build somewhere else (a second target folder), to run beside another e2e.
BIN = os.environ.get("FUNNEL_BIN") or os.path.join(ROOT, "target", "debug", "funnel" + EXE)
GRPC_BIN = os.path.join(ROOT, "target", "debug", "examples", "grpc_server" + EXE)
FX = os.path.join(ROOT, "tests", "e2e", "fixtures")


class LocalServer(http.server.ThreadingHTTPServer):
    # On Windows this option lets two processes share a port, and requests
    # reach the server of whichever e2e run got there: not what it means here.
    allow_reuse_address = os.name != "nt"
    # The default, 5, drops connections of a load test that opens 10 at once.
    request_queue_size = 128

    def handle_error(self, request, client_address):
        # The app hanging up mid-answer (Stop, a cut-off call) is expected.
        if not isinstance(sys.exc_info()[1], (ConnectionResetError, BrokenPipeError)):
            super().handle_error(request, client_address)


def own_git_settings():
    """Git's file watcher stays off in everything this run starts, whatever
    the developer's own Git settings say. With `core.fsmonitor` on (Git 2.36
    and later) each repository a case makes kept a `git fsmonitor--daemon`
    running after the run - 142 of them after one full run on Windows - and
    one that stopped answering hung a case. A case that wants it on says so
    in its own environment (e2e_ne6.py)."""
    if "GIT_CONFIG_COUNT" in os.environ:
        return  # the caller's own settings for this run: left as they are
    try:
        version = subprocess.run(["git", "--version"], capture_output=True, text=True).stdout
        number = tuple(int(n) for n in re.findall(r"\d+", version)[:2])
    except OSError:
        return
    if number >= (2, 36):  # before that the setting names a hook, and "false" would be run
        os.environ.update(GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.fsmonitor", GIT_CONFIG_VALUE_0="false")


class Case:
    def __init__(self, name, script, check, online=False, wait=800):
        self.name, self.script, self.check, self.online, self.wait = name, script, check, online, wait


def grpc_server(tmp):
    """Start the gRPC server of these cases: HelloService over TLS, with
    reflection. Returns its address and its certificate."""
    cert, key = os.path.join(tmp, "cert.pem"), os.path.join(tmp, "key.pem")
    # Our own config: OpenSSL 1.1.1 (Git for Windows) would add CA:TRUE from its
    # openssl.cnf next to -addext's CA:FALSE, and rustls refuses the doubled extension.
    cnf = os.path.join(tmp, "cert.cnf")
    with open(cnf, "w") as f:
        f.write("[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=localhost\n"
                "[ext]\nsubjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\n")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-config", cnf,
                    "-keyout", key, "-out", cert],
                   check=True, stderr=subprocess.DEVNULL)
    server = subprocess.Popen([GRPC_BIN, cert, key], stdout=subprocess.PIPE, text=True)
    atexit.register(server.kill)
    return "localhost:" + server.stdout.readline().strip(), cert


# What `{grpc}` in a script stands for, and the certificate the app then trusts.
GRPC = ("", "")

# Sessions that panicked, exited badly or hung: (what, script, details, home).
CRASHES = []


def run_app(home, script, wait=800, timeout=120, env=None):
    """Run one scripted session in `home`; return the dumped state text. A
    panic anywhere, a bad exit or a hang is recorded even if the state looks right."""
    os.makedirs(home, exist_ok=True)
    # A session that dies early must not be judged on the previous one's state.
    try:
        os.remove(os.path.join(home, "state.txt"))
    except FileNotFoundError:
        pass
    extra = env or {}
    # FUNNEL_PRE: steps before every script ("winsize:1024:640," with FUNNEL_OVERLAPS
    # sweeps the screens at the smallest size; clicks by position then miss).
    script = os.environ.get("FUNNEL_PRE", "") + script
    if "{grpc}" in script:
        script = script.replace("{grpc}", GRPC[0])
        extra = dict(extra, SSL_CERT_FILE=GRPC[1])
    env = dict(
        os.environ,
        FUNNEL_HOME=home,
        FUNNEL_SECRETS="memory",
        FUNNEL_SCREENSHOT=os.path.join(home, "shot.png"),
        FUNNEL_SCRIPT=script,
        FUNNEL_WAIT=str(wait),
    )
    env.pop("FUNNEL_WORKSPACE", None)
    # The automatic update check goes nowhere unless a case serves updates.
    env["FUNNEL_UPDATE_URL"] = "http://127.0.0.1:9/"
    env["RUST_BACKTRACE"] = "1"
    env.update(extra)
    log = os.path.join(home, "stderr.txt")
    try:
        with open(log, "wb") as err:
            code = subprocess.run([BIN], env=env, stdout=subprocess.DEVNULL, stderr=err, timeout=timeout).returncode
    except subprocess.TimeoutExpired:
        CRASHES.append(("HANG", script, "still running after %d s" % timeout, home))
        return ""
    with open(log, encoding="utf-8", errors="replace") as f:
        stderr = f.read()
    if "panicked at" in stderr or code != 0:
        CRASHES.append(("CRASH exit=%s" % code, script, stderr, home))
    try:
        with open(os.path.join(home, "state.txt"), encoding="utf-8") as f:
            return f.read()
    except FileNotFoundError:
        return ""


def field(state, key):
    m = re.search(r"^%s=(.*)$" % re.escape(key), state, re.M)
    return m.group(1) if m else ""


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def toast_height(state):
    """Height in points of the toast area, from `toast_area=Some([[x y] - [x y]])`."""
    m = re.search(r"toast_area=Some\(\[\[[\d.]+ ([\d.]+)\] - \[[\d.]+ ([\d.]+)\]\]\)", state)
    return float(m.group(2)) - float(m.group(1)) if m else None


def toast_lift(state):
    """How far above its usual place (just over the status bar) the toast area ends, in
    points, when a view's bottom bar holds it up; None when it isn't drawn where it says."""
    area = re.search(r"toast_area=Some\(\[\[[\d.]+ [\d.]+\] - \[[\d.]+ ([\d.]+)\]\]\)", state)
    said = re.search(r"toast_bottom=Some\(([\d.]+)\) screen_bottom=([\d.]+)", state)
    if not area or not said or float(area.group(1)) > float(said.group(1)) + 1:
        return None
    return float(said.group(2)) - 38 - float(said.group(1))


def env_values(home):
    """Environment values: one file per workspace."""
    return "".join(read(p) for p in sorted(glob.glob(os.path.join(home, "environments", "*.json"))))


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
    Case("05 gRPC unary (proto)", "sample,tab:0,setaddr:{grpc},send,x,x,x,x,dump",
         lambda h, s: '"hello Funnel"' in field(s, "response")),
    Case("06 WebSocket connect, send, echo", "sample,tab:4,send,x,x,x,x,send,x,x,dump",
         lambda h, s: field(s, "ws_log").count("subscribe") >= 2, online=True),
    Case("07 Cancel with Esc", "pastefile:%s,x,send,key:Escape,x,dump" % fx("slow.txt"),
         lambda h, s: "cancelled" in field(s, "error"), online=True),
    Case("08 Production asks before POST", "sample,envname:Production,tab:2,send,x,dump",
         lambda h, s: field(s, "dialog").startswith("confirm-production POST")),
    # ---- import
    Case("09 Import .proto (bundled into workspace)", "importfile:%s,x,apply,x,dump" % fx("orders.proto"),
         lambda h, s: "CreateOrder" in s
         # Copied as it is, next to the files it imports (8b1776c).
         and os.path.exists(os.path.join(h, "workspace", "protos", "orders", "orders.proto"))
         and "protos/orders/orders.proto" in yaml_in(h)),
    Case("10 Import Postman", "importfile:%s,x,apply,x,dump" % fx("postman.json"),
         lambda h, s: "List pets" in s and "Add pet" in s),
    Case("11 Import .env (secret goes to keychain)", "sample,importfile:%s,x,apply,x,dump" % fx(".env.qa"),
         lambda h, s: "Qa" in env_values(h) and "secret123" not in env_values(h)),
    Case("12 Paste cURL and send", "pastefile:%s,x,send,x,x,dump" % fx("curl.txt"),
         lambda h, s: "POST /post" in s and field(s, "response").startswith("200"), online=True),
    Case("13 Import from server (reflection, TLS)", "import,servertls,server:{grpc},waitserver,x,apply,x,send,x,x,dump",
         lambda h, s: "SayHello" in s and field(s, "response").startswith("OK")),
    Case("14 Import from a server that is down", "import,server:localhost:1,x,x,apply,x,dump",
         lambda h, s: field(s, "dialog").startswith("import") and "collection Imported" not in s),
    Case("14b Race: closing Import before the server answers writes nothing",
         "import,servertls,server:grpcb.in:9001,close,x,x,x,x,x,x,dump",
         lambda h, s: field(s, "dialog") == "none"
         and not glob.glob(os.path.join(h, "workspace", "protos", "*.binpb")), online=True),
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
         "sample,tab:0,setaddr:{grpc},kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump" % fx("metadata.json"),
         lambda h, s: '"hello Funnel"' in field(s, "response")),
    Case("71 OS in Light Mode keeps Funnel's dark text fields",
         "sample,tab:0,systemlight,x,dump",
         lambda h, s: field(s, "text_field_bg") == "[35, 36, 39, 255]"),
    Case("72 Cmd+P searches the sidebar from any page",
         "sample,git,x,key:cmd+P,x,pastetext:%s,x,dump" % fx("search.txt"),
         lambda h, s: field(s, "section") == "Collections" and field(s, "search") == '"logout" tests_search=""'),
    Case("73 A {{variable}} in the Basic password with no value is named",
         "sample,tab:1,authpass:{{ data}},x,dump",
         lambda h, s: field(s, "auth_missing") == '["data"]'),
    Case("74 Once Env has it, the Basic password variable is found",
         "sample,tab:1,dotenvfile:%s,authpass:{{data}},x,dump" % fx("auth-data.env"),
         lambda h, s: field(s, "auth_missing") == "[]"),
    Case("65 Delete an environment from its sidebar row's menu",
         "sample,env,x,rclick:130:304,x,hover:208:443,click:208:443,x,confirm,x,dump",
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
    Case("29 Test run passes and is saved", "sample,tab:0,setaddr:{grpc},x,x,addtest:1,addtest:2,addtest:0,runtest,x,testwait,x,dump",
         lambda h, s: "all passed" in field(s, "runs") and yaml_in(h, "tests")
         and os.path.exists(os.path.join(h, "test_runs.jsonl")), online=True),
    Case("30 Test run reports a failed check", "sample,addtest:1,addtest:0,failcheck,runtest,x,testwait,x,dump",
         lambda h, s: "1 failed" in field(s, "runs"), online=True),
]


def git(cwd, *args):
    subprocess.run(["git", "-c", "user.email=e2e@funnel", "-c", "user.name=e2e", *args], cwd=cwd, check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


LEAKS = ("/Users/", "/private/", "/var/folders/", "/home/")
WIN_PATH = re.compile(r"\b[A-Za-z]:[\\/]")


def has_path(text, path):
    """`path` in `text`, also as JSON writes it (Windows backslashes doubled)."""
    return path in text or path.replace("\\", "\\\\") in text


def leaked_paths(home):
    """Lines in any workspace YAML that hold a path from this computer."""
    out = []
    for p in glob.glob(os.path.join(home, "workspace", "**", "*.yaml"), recursive=True):
        for line in read(p).splitlines():
            if any(m in line for m in LEAKS) or WIN_PATH.search(line) or line.strip().startswith("- /"):
                out.append("%s: %s" % (os.path.basename(p), line.strip()))
    return out


def privacy_cases(tmp):
    """The shared YAML never holds a path from this computer."""
    results = []
    h = os.path.join(tmp, "privacy")
    upload = fx("curl.txt")
    s = run_app(h, "sample,importfile:%s,x,apply,x,newin:http,multipart:%s,x,x,dump" % (fx("orders.proto"), upload))
    leaks = leaked_paths(h)
    local = read(os.path.join(h, "local-paths.json")) if os.path.exists(os.path.join(h, "local-paths.json")) else ""
    results.append(("46 YAML has no machine paths (outside .proto + upload)",
                     not leaks and os.path.exists(os.path.join(h, "workspace", "protos", "orders", "orders.proto"))
                     and has_path(local, upload), s + "\nleaks: %s\nlocal: %s" % (leaks, local[:300]), h))

    s = run_app(h, "x,dump")
    results.append(("47 Upload path still there after restart (this computer only)",
                     "New request" in s and os.path.exists(os.path.join(h, "local-paths.json"))
                     and has_path(read(os.path.join(h, "local-paths.json")), upload) and not leaked_paths(h), s, h))

    # Old data, like collections saved before this change: an absolute path in the YAML.
    old = os.path.join(tmp, "legacy")
    run_app(old, "sample,dump")
    for p in glob.glob(os.path.join(old, "workspace", "collections", "*.yaml")):
        text = read(p).replace("- protos/hello.proto", "- %s" % fx("orders.proto"))
        with open(p, "w", encoding="utf-8") as f:
            f.write(text)
    before = leaked_paths(old)
    s = run_app(old, "x,x,dump")
    results.append(("48 Old YAML with a machine path is cleaned on open",
                     bool(before) and not leaked_paths(old) and "Copied orders.proto" in field(s, "toasts"),
                     s + "\nbefore: %s\nafter: %s" % (before, leaked_paths(old)), old))
    return results


def workspace_cases(tmp):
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
                    and has_path(read(os.path.join(a, "settings.json")), repo), s, a))

    s = run_app(a, "tab:0,setaddr:{grpc},send,x,x,x,x,dump")
    results.append(("33 Restart keeps workspace, gRPC still works",
                    repo in field(s, "workspace") and '"hello Funnel"' in field(s, "response"), s, a))

    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "Funnel collections")
    subprocess.run(["git", "clone", "-q", repo, clone], check=True)
    template = read(os.path.join(repo, "environments.yaml"))
    results.append(("36 Environment names shared, values never",
                    "name: Staging" in template and "token: API token (secret)" in template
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
        with open(p, "w", encoding="utf-8") as f:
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


def discard_eol_cases(tmp):
    """Discard in a repository without .gitattributes, with core.autocrlf=true
    (what Git for Windows sets): the file comes back as committed, and the
    next save doesn't make it look changed again."""
    results = []
    h = os.path.join(tmp, "discard_eol")
    ws = os.path.join(h, "workspace")

    def git(*args):
        return subprocess.run(["git", "-C", ws, *args], capture_output=True,
                              encoding="utf-8", errors="replace").stdout

    def collection():
        return glob.glob(os.path.join(ws, "collections", "*.yaml"))[0]

    run_app(h, "sample,x")
    git("init", "-q")
    for k, v in (("user.name", "e2e"), ("user.email", "e2e@x"), ("core.autocrlf", "true")):
        git("config", k, v)
    git("add", "-A")
    git("commit", "-q", "-m", "one")
    f = collection()
    committed = git("show", "HEAD:" + os.path.relpath(f, ws).replace(os.sep, "/"))
    # Another tool rewrites the file: the same collection, only quoted
    # differently. That is listed as a file, and Discard hands it to Git.
    text = open(f, encoding="utf-8", newline="").read()
    open(f, "w", encoding="utf-8", newline="").write(text.replace("\nname: Shop Backend\n", '\nname: "Shop Backend"\n', 1))

    s = run_app(h, "git,gitwait,x,dump")
    results.append(("DE1 A file only written differently is listed as reformatted",
                    "Reformatted" in field(s, "git_changes") and '"Shop Backend"' in read(f)
                    and not os.path.exists(os.path.join(ws, ".gitattributes")), s, h))

    s = run_app(h, "git,gitwait,x,gitsel:0,gitdiscard,gitwait,x,dump")
    raw = open(f, "rb").read()
    results.append(("DE2 Discard puts the file back exactly as committed",
                    "git_changes=[]" in s and git("status", "--porcelain") == ""
                    and raw.decode("utf-8") == committed, s, h))

    # The app saves the collection again: edit a request, then discard that edit.
    s = run_app(h, "tab:1,seturl:{{api}}/get?user=EOL,x,x,git,gitwait,x,gitsel:0,gitdiscard,gitwait,x,dump")
    results.append(("DE3 Negative: after Discard, saving the collection again shows no phantom change",
                    "git_changes=[]" in s and git("status", "--porcelain") == ""
                    and b"\r\n" not in open(f, "rb").read(), s + "\nstatus=" + git("status", "--porcelain"), h))
    return results


def git_flow_cases(tmp, platform=None):
    """The whole Git flow (screens 21–28): accounts, push outcomes, branches,
    conflicts, restore and opening a collection from Git. With
    `platform="windows"` the same flows run with the Windows look."""
    results = []
    tag = "W" if platform else ""
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    base = edge_server()
    d = os.path.join(tmp, "flow" + tag)

    def app(home, script):
        return run_app(os.path.join(d, home), script, env=env)

    def name(n, text):
        return ("F%s%d " % (tag, n)) + text

    # 21.1–21.9 accounts, against a self-hosted GitLab on this computer.
    s = app("acc", "signin:gitlab:%s,x,signintoken:glpat-good,signinstart,x,x,x,x,dump" % base)
    results.append((name(1, "Sign in to a self-hosted GitLab with a token"),
                    "stage=done @imam.h" in field(s, "dialog") and "Connected Imam Hidayat" in field(s, "accounts"),
                    s, d))
    s = app("acc-bad", "signin:gitlab:%s,x,signintoken:glpat-bad,signinstart,x,x,x,x,dump" % base)
    results.append((name(2, "A refused token says why and adds no account"),
                    "failed REFUSED" in field(s, "dialog") and field(s, "accounts") == "[]", s, d))
    s = app("acc", "accounts,x,signout:0,x,acctok,x,dump")
    results.append((name(3, "Sign out keeps the account in the list"),
                    "SignedOut" in field(s, "accounts") and "Signed out of GitLab" in field(s, "toasts"), s, d))
    s = app("acc", "accounts,x,removeacct:0,x,acctok,x,dump")
    results.append((name(4, "Remove takes a signed-out account off the list"),
                    field(s, "accounts") == "[]" and "Removed @imam.h" in field(s, "toasts"), s, d))
    # Tokens live in memory during e2e, so these run in one session each.
    s = app("acc2", "signin:gitlab:%s,x,signintoken:glpat-good,signinstart,x,x,x,x,signindone,"
                    "signout:0,x,acctok,x,dump" % base)
    results.append((name(5, "Sign out asks first, then offers no Undo: the token is gone"),
                    "Signed out of GitLab" in field(s, "toasts") and "[Undo]" not in field(s, "toasts")
                    and "Connected" not in field(s, "accounts"), s, d))
    s = app("acc3", "signin:gitlab:%s,x,signintoken:glpat-good,signinstart,x,x,x,x,signindone,"
                    "git,x,gitconnect,x,gitclonefrom:gitlab,x,x,x,x,dump" % base)
    results.append((name(21, "Open from Git lists the account's repositories, Funnel ones first"),
                    "repos=[\"team/shop Some(true)\", \"team/plain Some(false)\"]" in s
                    and 'clone_pick=Some("team/shop")' in s, s, d))

    # 21.1b: Bitbucket Server / Data Center.
    s = app("dc", "signin:bitbucket:%s,x,x,x,dump" % base)
    results.append((name(25, "Bitbucket Server URL is checked as you type"),
                    'check=Ok("Bitbucket Data Center 8.19")' in field(s, "dialog")
                    and "method=Token" in field(s, "dialog"), s, d))
    s = app("dc-other", "signin:bitbucket:%s/other,x,x,x,dump" % base)
    results.append((name(26, "An address that isn't Bitbucket says so"),
                    "doesn't look like a Bitbucket server" in field(s, "dialog"), s, d))
    s = app("dc", "signin:bitbucket:%s,x,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base)
    results.append((name(27, "Sign in to Bitbucket Data Center with an HTTP access token"),
                    "stage=done @imam.hidayat" in field(s, "dialog")
                    and "bitbucket-dc:127.0.0.1:" in field(s, "accounts") and "Imam Hidayat" in field(s, "accounts"),
                    s, d))
    s = app("dc2", "signin:bitbucket:%s,x,x,signintoken:bb-good,signinstart,x,x,x,x,signindone,"
                   "git,x,gitconnect,x,gitclonefrom:bitbucket,x,x,x,x,dump" % base)
    results.append((name(28, "Open from Git lists Data Center repositories, Funnel ones first"),
                    "repos=[\"SHOP/api Some(true)\", \"OPS/notes Some(false)\"]" in s
                    and 'clone_pick=Some("SHOP/api")' in s, s, d))
    s = app("dc-bad", "signin:bitbucket:%s,x,x,signintoken:bb-bad,signinstart,x,x,x,x,dump" % base)
    results.append((name(29, "A refused Data Center token says why"),
                    "failed REFUSED" in field(s, "dialog") and field(s, "accounts") == "[]", s, d))

    # Two teammates, one remote on disk.
    remote = os.path.join(d, "remote.git")
    os.makedirs(d, exist_ok=True)
    subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
    app("a", "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x,gitmsg:Add Shop,gitcommitpush,gitwait,x" % remote)
    app("b", "git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x" % remote)
    app("b", "tab:2,seturl:{{api}}/v9/rina,x,x,git,gitwait,gitmsg:Rina URL,gitcommitpush,gitwait,x")
    s = app("a", "tab:2,seturl:{{api}}/v2/imam,x,x,git,gitwait,gitmsg:Imam URL,gitcommitpush,gitwait,x,gitwait,x,x,dump")
    results.append((name(6, "Push rejected: the commit stays, the banner offers Pull & push"),
                    "rejected=true" in s and "ahead=1 behind=1" in s and "Push rejected" in field(s, "toasts"), s, d))
    s = app("a", "git,gitwait,x,gitpullpush,gitwait,x,gitwait,x,dump")
    merge = field(s, "git_merge")
    results.append((name(7, "Pull & push stops on a conflict per field (not raw markers)"),
                    "Shop Backend" in merge and "Create session · url" in merge and ", 1, 1," in merge
                    and "Some files couldn't be read" not in field(s, "toasts"), s, d))
    s = app("a", "git,gitwait,x,gitabort,gitwait,x,dump")
    results.append((name(8, "Abort pull puts everything back"),
                    field(s, "git_merge") == "None" and "Pull undone" in field(s, "toasts")
                    and "git_changes=[]" in s, s, d))
    s = app("a", "git,gitwait,x,gitpullpush,gitwait,x,gitwait,x,gitchoose:0:0:theirs,x,"
                 "gitfinish,gitwait,x,gitwait,x,gitwait,x,dump")
    log = subprocess.run(["git", "--git-dir", remote, "log", "--format=%s", "-3", "main"],
                         capture_output=True, text=True).stdout
    results.append((name(9, "Choosing theirs finishes the merge and the waiting push goes out"),
                    "/v9/rina" in yaml_in(os.path.join(d, "a")) and "Merge" in log and "Imam URL" in log
                    and field(s, "git_merge") == "None", s + log, d))
    s = app("a", "tab:1,seturl:{{api}}/users/7,x,x,git,gitwait,x,gitnewbranch,x,gitbranchset:feature/retry+leave+publish,"
                 "gitbranchok,gitwait,x,gitwait,x,dump")
    remote_branches = subprocess.run(["git", "--git-dir", remote, "branch"], capture_output=True, text=True).stdout
    results.append((name(10, "New branch: leave changes on main, publish now"),
                    'branch=Some("feature/retry")' in s and "git_changes=[]" in s and "feature/retry" in remote_branches,
                    s + remote_branches, d))
    s = app("a", "git,gitwait,gitswitch:main,gitwait,x,gitwait,x,dump")
    results.append((name(11, "Back on main the changes left there return"),
                    'branch=Some("main")' in s and "M GET Get user | URL changed" in field(s, "git_changes"), s, d))
    s = app("a", "git,gitwait,x,gitswitch:feature/retry,x,dump")
    results.append((name(12, "Switching with changes asks what to do with them"),
                    "git-switch feature/retry mode=Bring" in field(s, "dialog"), s, d))
    s = app("a", "git,gitwait,x,gitswitch:feature/retry,x,gitswitchmode:stash,gitswitchok,gitwait,x,gitwait,x,dump")
    results.append((name(22, "Stash sets the changes aside on the branch you leave"),
                    'branch=Some("feature/retry")' in s and "git_changes=[]" in s, s, d))
    s = app("a", "git,gitwait,gitswitch:main,gitwait,x,gitwait,x,gitnewbranch,x,gitbranchset:local-only,gitbranchok,gitwait,x,gitwait,x,dump")
    results.append((name(13, "A branch that isn't published says so (Push becomes Publish)"),
                    "unpublished=true" in s and 'branch=Some("local-only")' in s, s, d))
    s = app("a", "git,gitwait,x,gitsel:0,gitaskdiscard,x,dump")
    results.append((name(14, "Discard asks first and shows what goes"), "dialog=git-discard" in s, s, d))
    s = app("a", "git,gitwait,x,gitsel:0,gitaskdiscard,x,gitdiscardok,gitwait,x,x,dump")
    results.append((name(23, "Confirmed discard puts the request back"),
                    "git_changes=[]" in s and "Discarded changes to Get user" in field(s, "toasts"), s, d))
    s = app("a", "git,gitwait,gitswitch:main,gitwait,x,gitcommits,x,gitselcommit:99,x,gitrestore,gitwait,x,"
                 "undo,x,gitrefresh,gitwait,x,dump")
    results.append((name(16, "Undo after restore puts the files back"),
                    "git_changes=[]" in s and "Restored 1 file" not in field(s, "toasts"), s, d))
    s = app("a", "git,gitwait,x,gitcommits,x,gitselcommit:99,x,gitrestore,gitwait,x,dump")
    results.append((name(15, "Restore this version brings a commit's items back as changes"),
                    "Restored" in field(s, "toasts") and field(s, "git_changes") != "[]", s, d))

    # 21.10–21.11: open the team's collection in a new folder, fill values.
    target = os.path.join(d, "opened", "shop")
    s = app("c", "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,gitclonefolder:%s,x,gitclone,gitwait,x,gitwait,x,dump"
            % (remote, target))
    results.append((name(17, "Open from Git: new folder becomes the workspace, values are asked for"),
                    target in field(s, "workspace") and "fill-env" in field(s, "dialog")
                    and "tree Shop Backend" in s, s, d))
    s = app("c", "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,gitclonefolder:%s,x,gitclone,gitwait,x,dump"
            % (remote, target))
    results.append((name(18, "Opening into a folder that has files is refused"),
                    "already has files" in field(s, "toasts"), s, d))

    # 41 / 22.2: offline, and a remote that wants a sign-in.
    ws_a = os.path.join(d, "a", "workspace")
    subprocess.run(["git", "-C", ws_a, "remote", "set-url", "origin", "http://127.0.0.1:9/team/shop.git"])
    s = app("a", "tab:2,seturl:{{api}}/offline,x,x,git,gitwait,gitmsg:Offline,gitcommitpush,gitwait,x,dump")
    results.append((name(19, "Offline: the commit is kept and the push is queued"),
                    "queued=true" in s and "Offline: the push is queued" in field(s, "toasts"), s, d))
    subprocess.run(["git", "-C", ws_a, "remote", "set-url", "origin", base + "/team/locked.git"])
    s = app("a", "git,x,gitidle,gitpush,gitwait,x,dump")
    results.append((name(20, "A remote that wants a sign-in asks for one"),
                    "dialog=push-sign-in" in s and "queued=true" in s, s, d))
    s = app("a", "git,x,gitidle,gitpush,gitwait,x,gitpushlater,x,dump")
    results.append((name(24, "Push later keeps the commits queued"),
                    "queued=true" in s and "dialog=none" in s and "The push waits" in field(s, "toasts"), s, d))
    s = app("a", "git,gitwait,gitpush,x,gitidle,gitwait,x,dump")
    results.append((name(26, "Race: Push during the background check runs right after it"),
                    "dialog=push-sign-in" in s and "Wait a moment" not in field(s, "toasts"), s, d))
    return results


def repo_menu_cases(tmp, platform=None):
    """Changing repository with real clicks on the repository menu: it's there
    with no remote, a folder as the remote, and a server address."""
    results = []
    tag = "W" if platform else ""
    d = os.path.join(tmp, "repomenu" + tag)
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    home = os.path.join(d, "home")
    ws = os.path.join(home, "workspace")

    def app(script):
        return run_app(home, script, env=env)

    def name(n, text):
        return ("M%s%d " % (tag, n)) + text

    def menu(item):
        return "git,gitwait,x,x,clickon:repo-menu,x,x,clickon:%s,x,x,dump" % item

    # No remote yet: a commit, so switching away has nothing to ask about.
    app("sample,git,x,gitconnect,x,gitconfirm,gitwait,x,gitwait,x,gitwho,gitwait,x,"
        "gitmsg:First,gitcommit,gitwait,x,dump")
    s = app(menu("Add a remote…"))
    results.append((name(1, "No remote yet: the menu offers Add a remote"),
                    field(s, "dialog").startswith("git-connect"), s, d))

    remote = os.path.join(d, "remote.git")
    subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
    git(ws, "remote", "add", "origin", remote)
    s = app(menu("Change remote URL…"))
    results.append((name(2, "A folder as the remote: the menu offers Change remote URL"),
                    field(s, "dialog").startswith("git-connect"), s, d))

    git(ws, "remote", "set-url", "origin", "http://127.0.0.1:9/team/shop.git")
    s = app(menu("Change remote URL…"))
    results.append((name(3, "A server remote: Change remote URL from the menu"),
                    field(s, "dialog").startswith("git-connect"), s, d))
    s = app(menu("Open from Git (clone)…"))
    results.append((name(4, "Open from Git from the menu"), field(s, "dialog").startswith("git-connect mode=Clone"),
                    s, d))

    # A second workspace, then back to the first from the menu's list.
    other = os.path.join(d, "projects", "other")
    app("workspace:%s,confirmws,x,x,dump" % other)
    # Committed: changes here would ask Commit · Stash · Cancel first.
    git(other, "init", "-q")
    git(other, "add", "-A")
    git(other, "commit", "-q", "--allow-empty", "-m", "Other")
    s = app(menu("repo-row:workspace"))
    results.append((name(5, "Clicking another repository in the menu switches to it"),
                    has_path(field(s, "workspace"), ws) and "projects" not in field(s, "workspace"), s, d))
    return results


def race_cases(tmp, platform=None):
    """Editing while Git works: a slow pull (a post-merge hook sleeps) must
    neither lose the teammate's change nor the user's edit."""
    results = []
    tag = "W" if platform else ""
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    d = os.path.join(tmp, "race" + tag)
    os.makedirs(d, exist_ok=True)

    def app(home, script):
        return run_app(os.path.join(d, home), script, env=env)

    def name(n, text):
        return ("R%s%d " % (tag, n)) + text

    remote = os.path.join(d, "remote.git")
    subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
    app("a", "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x,gitmsg:Add Shop,gitcommitpush,gitwait,x" % remote)
    app("b", "git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x" % remote)
    hook = os.path.join(d, "a", "workspace", ".git", "hooks", "post-merge")
    with open(hook, "w", encoding="utf-8") as f:
        f.write("#!/bin/sh\nsleep 4\n")
    os.chmod(hook, 0o755)

    # R1: an edit in a tab while the pull runs is kept on top of the pulled version.
    app("b", "tab:1,seturl:{{api}}/teammate-1,x,x,git,gitwait,gitmsg:Teammate 1,gitcommitpush,gitwait,x")
    s = app("a", "git,gitwait,x,gitpull,x,tab:2,seturl:{{api}}/during-pull,x,x,gitwait,x,x,x,x,dump")
    y = yaml_in(os.path.join(d, "a"))
    results.append((name(1, "An edit made during a pull is kept and the pull isn't undone"),
                    "/teammate-1" in y and "/during-pull" in y and "left out" not in field(s, "toasts"), s + y, d))

    # R2: a tree edit (rename) during the pull doesn't overwrite the pulled files.
    app("b", "git,gitwait,x,gitpull,gitwait,x,tab:1,seturl:{{api}}/teammate-2,x,x,git,gitwait,gitmsg:Teammate 2,"
             "gitcommitpush,gitwait,x")
    s = app("a", "git,gitwait,x,gitmsg:Mine,gitcommit,gitwait,x,gitpull,x,renamecol:Shop Backend:Shop Renamed,x,x,"
                 "gitwait,x,x,x,dump")
    y = yaml_in(os.path.join(d, "a"))
    results.append((name(2, "A rename during a pull is left out (with a word) instead of undoing the pull"),
                    "/teammate-2" in y and "left out" in field(s, "toasts"), s + y, d))

    # R3: Git work that runs right away waits for the running operation.
    app("b", "git,gitwait,x,gitpull,gitwait,x,tab:1,seturl:{{api}}/teammate-3,x,x,git,gitwait,gitmsg:Teammate 3,"
             "gitcommitpush,gitwait,x")
    s = app("a", "git,gitwait,x,gitcommits,x,gitselcommit:99,x,gitpull,x,gitrestore,x,dump")
    results.append((name(3, "Restore during a pull waits instead of fighting over the index"),
                    "Wait a moment" in field(s, "toasts"), s, d))
    app("a", "git,gitwait,x,x,x,x")

    # R4: quitting while a merge holds unsaved edits asks first.
    os.remove(hook)
    app("b", "git,gitwait,x,gitpull,gitwait,x,tab:2,seturl:{{api}}/theirs-4,x,x,git,gitwait,gitmsg:Theirs 4,"
             "gitcommitpush,gitwait,x")
    app("a", "git,gitwait,x,gitpull,gitwait,x,tab:2,seturl:{{api}}/mine-4,x,x,git,gitwait,gitmsg:Mine 4,gitcommit,gitwait,x")
    s = app("a", "git,gitwait,x,gitpull,gitwait,x,gitwait,x,tab:1,seturl:{{api}}/while-merging,x,x,key:cmd+q,x,dump")
    restart = app("a", "x,x,dump")
    on_disk = "".join(read(p) for p in glob.glob(os.path.join(d, "a", "workspace", "collections", "*.yaml")))
    results.append((name(4, "Edits during a merge wait (the conflicted file isn't overwritten); Quit asks first"),
                    "Unsaved edits wait for the merge" in field(s, "toasts") and "<<<<<<<" in on_disk
                    and field(s, "git_merge") != "None", s, d))
    results.append((name(6, "Opened again mid-merge: collections show your version, no read error"),
                    "tree Shop Backend" in restart and "couldn't be read" not in field(restart, "toasts"),
                    restart, d))
    s = app("a", "git,gitwait,x,gitchoose:0:0:theirs,x,gitfinish,gitwait,x,gitwait,x,dump")
    y = yaml_in(os.path.join(d, "a"))
    results.append((name(5, "After the merge the result is saved, conflict markers gone"),
                    "/theirs-4" in y and "<<<<<<<" not in y and field(s, "git_merge") == "None", s + y, d))
    return results


def journey_cases(tmp, platform=None):
    """One user from sign-in to sign-out, against a real Git server over HTTP
    that wants the GitLab token: connect, commit & push, sign out (push asks
    to sign in, even with a password saved on the computer), sign in again,
    point to another remote, open another project, Open Recent, disconnect."""
    results = []
    tag = "W" if platform else ""
    d = os.path.join(tmp, "journey" + tag)
    srv = os.path.join(d, "srv")
    for repo in ("team/shop.git", "team/other.git"):
        subprocess.run(["git", "init", "-q", "--bare", os.path.join(srv, repo)], check=True)
    base = edge_server(srv)
    host = base.split("//")[1]
    # A password saved on this computer (like Keychain / Credential Manager).
    gitconfig = os.path.join(d, "gitconfig")
    store = os.path.join(d, "saved-passwords")
    # LF as Git writes it: a CR would become part of the host name.
    with open(store, "w", newline="\n") as f:
        f.write("http://oauth2:glpat-good@%s\n" % host)
    with open(gitconfig, "w") as f:
        # Forward slashes: a backslash in a Git config file is an escape.
        f.write("[credential]\n\thelper = store --file=%s\n" % store.replace("\\", "/"))
    env = {"GIT_CONFIG_GLOBAL": gitconfig, "GIT_CONFIG_NOSYSTEM": "1"}
    if platform:
        env["FUNNEL_PLATFORM"] = platform
    home = os.path.join(d, "home")
    project2 = os.path.join(d, "projects", "shop-copy")

    def remote_log(repo):
        return subprocess.run(["git", "--git-dir", os.path.join(srv, repo), "log", "--format=%s", "--all"],
                              capture_output=True, text=True).stdout

    script = ",".join([
        # Sign in (21.1–21.3).
        "signin:gitlab:%s" % base, "x", "signintoken:glpat-good", "signinstart", "x", "x", "x", "signindone",
        "dump:login",
        # Connect with the GitLab card, commit & push (21, 22.3).
        "sample", "git", "x", "gitconnect", "x", "gitremote:gitlab:team/shop", "gitconfirm", "gitwait", "gitwho",
        "gitwait", "x", "gitmsg:First collection", "gitcommitpush", "gitwait", "x", "gitwait", "dump:pushed",
        # Sign out (21.6–21.7): the next push asks to sign in (22.2).
        "accounts", "x", "signout:0", "x", "acctok", "x", "git", "tab:2", "seturl:{{api}}/second", "x", "x", "git",
        "gitwait", "gitmsg:Second", "gitcommitpush", "gitwait", "x", "dump:signedout",
        # Sign in & push.
        "gitsigninpush", "x", "signintoken:glpat-good", "signinstart", "x", "x", "x", "gitwait", "x", "gitwait",
        "dump:again",
        # Change repository › another remote.
        "close", "changeremote", "x", "giturl:%s/team/other.git" % base,
        "gitconfirm", "gitwait", "x", "gitpush", "gitwait", "x", "gitwait", "dump:moved",
        # Change repository › another project (clone, Funnel repositories first).
        "openfromgit", "x", "gitclonefrom:gitlab", "x", "x", "x",
        "gitclonefolder:%s" % project2, "gitclone", "gitwait", "x", "gitwait", "x", "dump:opened",
        # Open Recent back to the first one.
        "close", "openrecent:0", "x", "confirmws", "x", "gitwait", "x", "dump:recent",
        # Disconnect, then sign out.
        "git", "x", "disconnect", "x", "dump:askdisconnect", "disconnectok", "gitwait", "x", "dump:disconnected",
        "gitconnect", "x", "dump:offer", "reconnect", "gitwait", "x", "gitwait", "dump:reconnected",
        "accounts", "x", "signout:0", "x", "acctok", "x", "dump:end",
    ])
    run_app(home, script, wait=800, timeout=420, env=env)

    def state(name):
        try:
            return read(os.path.join(home, "state-%s.txt" % name))
        except OSError:
            return ""

    def name(n, text):
        return ("J%s%d " % (tag, n)) + text

    s = state("login")
    results.append((name(1, "Sign in with a token: the account is connected"),
                    "Connected Imam Hidayat" in field(s, "accounts"), s, d))
    s = state("pushed")
    results.append((name(2, "Connect with the GitLab card, commit & push with the token"),
                    "First collection" in remote_log("team/shop.git") and '@imam.h Connected' in field(s, "git_card")
                    and 'Some("team/shop")' in field(s, "git_card"), s + remote_log("team/shop.git"), d))
    s = state("signedout")
    results.append((name(3, "After sign out, push asks to sign in — the saved password isn't used"),
                    "dialog=push-sign-in" in s and '("Second", false)' in s
                    and "auth=SignedOut can_sync=false" in s
                    and "SignedOut" in field(s, "git_card") and "queued=true" in s, s, d))
    s = state("again")
    results.append((name(4, "Sign in & push sends the waiting commit"),
                    "Second" in remote_log("team/shop.git") and "@imam.h Connected" in field(s, "git_card"),
                    s + remote_log("team/shop.git"), d))
    s = state("moved")
    results.append((name(5, "Change repository › another remote: history goes to the new one"),
                    "First collection" in remote_log("team/other.git") and "team/other" in field(s, "git_card"),
                    s + remote_log("team/other.git"), d))
    s = state("opened")
    results.append((name(6, "Change repository › another project: cloned into its own folder"),
                    project2 in field(s, "workspace") and "tree Shop Backend" in s, s, d))
    s = state("recent")
    results.append((name(7, "Open Recent goes back to the first workspace"),
                    os.path.join(home, "workspace") in field(s, "workspace") and "team/other" in field(s, "git_card")
                    and "shop-copy" in field(s, "recent"), s, d))
    s = state("askdisconnect")
    results.append((name(8, "Disconnect asks first"), "dialog=disconnect" in s, s, d))
    s = state("disconnected")
    config = read(os.path.join(home, "workspace", ".git", "config"))
    results.append((name(9, "Disconnect stops syncing; .git and the remote stay on disk"),
                    "git_repo=false" in s and "tree Shop Backend" in s and "team/other.git" in config
                    and "Disconnected from Git" in field(s, "toasts") and "team/other.git" in field(s, "git_message"),
                    s + config, d))
    s = state("offer")
    results.append((name(12, "Connect offers Reconnect to the last repository"),
                    'reconnect=Some("team/other")' in field(s, "dialog"), s, d))
    s = state("reconnected")
    results.append((name(13, "Reconnect: synced again with the same remote"),
                    "git_repo=true" in s and "team/other" in field(s, "git_card")
                    and "disconnected=[]" in s, s, d))
    s = state("end")
    results.append((name(10, "Sign out at the end keeps the account in the list"),
                    "SignedOut" in field(s, "accounts"), s, d))

    # Without an account in Funnel, the computer's saved sign-in still works.
    other = os.path.join(d, "no-account")
    s = run_app(other, "sample,git,x,gitconnect,giturl:%s/team/shop.git,x,gitconfirm,gitwait,gitwho,gitwait,x,"
                       "gitfetch,gitwait,x,dump" % base, env=env)
    results.append((name(11, "No account in Funnel: the computer's saved sign-in is used"),
                    "git_fetch_error=None" in s and "Checked the remote" in field(s, "toasts")
                    and "account=None" in s, s, d))
    return results


def design_cases(tmp, platform=None):
    """Screens 22.5–22.9: a new environment in readable form, the commit
    message Funnel suggests, the nested environments.yaml, and switching
    repository with uncommitted changes (Stash · Commit)."""
    results = []
    tag = "W" if platform else ""
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    d = os.path.join(tmp, "design" + tag)
    a, b = os.path.join(d, "a"), os.path.join(d, "b-ws")
    os.makedirs(b, exist_ok=True)

    def name(n, text):
        return ("D22%s.%d " % (tag, n)) + text

    s = run_app(a, "workspace:%s,confirmws,x,workspace:%s/workspace,confirmws,x,sample,git,x,gitconnect,x,gitconfirm,"
                   "gitwait,gitwho,gitwait,x,gitmsg:First,gitcommit,gitwait,x,env,newenv,envform:name:New environment,createenv,x,git,gitrefresh,"
                   "gitwait,x,gitsel:0,x,dump" % (b, a), env=env)
    results.append((name(5, "A new environment reads as one change with its variables (names only)"),
                    "A ENV New environment | New environment · 4 variables" in field(s, "git_changes"),
                    s, d))
    results.append((name(51, "The commit message is suggested"),
                    'git_message="Add New environment" suggested=Some("Add New environment")' in s, s, d))
    y = read(os.path.join(a, "workspace", "environments.yaml"))
    results.append((name(6, "environments.yaml lists the variables under each environment"),
                    "\n\n  - name: New environment\n    variables:\n      host: gRPC server\n" in y
                    and "      token: API token (secret)\n" in y
                    and y.startswith("# Funnel environments: names only.\n# Values and secrets stay on each computer.\n"),
                    y, d))
    s = run_app(a, "git,gitwait,x,gitmsg:,x,gitcommit,x,dump", env=env)
    results.append((name(7, "An empty message can't be committed"),
                    "commit message first" in field(s, "toasts") and '("First"' in field(s, "git_remote"), s, d))

    # 22.8 Switch repository with uncommitted changes.
    s = run_app(a, "git,gitwait,x,switchrepo:0,x,dump", env=env)
    results.append((name(8, "Switching repository with changes asks Commit · Stash · Cancel"),
                    "dialog=switch-repo " in s and b in field(s, "dialog"), s, d))
    s = run_app(a, "git,gitwait,x,switchrepo:0,x,switchstash,x,x,dump", env=env)
    results.append((name(81, "Stash sets the changes aside and switches"),
                    b in field(s, "workspace"), s, d))
    s = run_app(a, "git,x,switchrepo:0,x,gitwait,x,dump", env=env)
    results.append((name(82, "Back in the first workspace the changes come back"),
                    "A ENV New environment" in field(s, "git_changes") and "are back" in field(s, "toasts"), s, d))
    s = run_app(a, "git,gitwait,x,switchrepo:0,x,switchcommit,gitwait,x,x,dump", env=env)
    log = subprocess.run(["git", "-C", os.path.join(a, "workspace"), "log", "--format=%s", "-1"],
                         capture_output=True, text=True).stdout
    results.append((name(83, "Commit commits with the suggested message, then switches"),
                    "Add New environment" in log and b in field(s, "workspace"), s + log, d))
    return results


def slow_git_server(root, delay):
    """Serve `root` over Git's dumb HTTP; the first answer per path waits
    `delay` seconds (a slow network). Paths under /stuck/ never answer."""
    import http.server
    import threading
    import time
    import urllib.parse

    class Handler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=root, **kw)

        def do_GET(self):
            path = urllib.parse.urlparse(self.path).path
            if path.startswith("/stuck/"):
                time.sleep(120)
                return
            if path.endswith("/info/refs"):
                time.sleep(delay)
            self.path = path
            super().do_GET()

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1]


def hardening_cases(tmp, platform=None):
    """Long Git work and odd input: a clone shows that it's working, can be
    hidden, gives up on a server that never answers, and doesn't take over
    a dialog or a running test when it ends; a URL with `%` before a
    non-ASCII letter doesn't crash."""
    results = []
    tag = "W" if platform else ""
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    env["FUNNEL_GIT_STALL_SECS"] = "6"
    d = os.path.join(tmp, "hard" + tag)

    def app(home, script):
        return run_app(os.path.join(d, home), script, env=env)

    def name(n, text):
        return ("H%s%d " % (tag, n)) + text

    # A team repository with Funnel files, served slowly.
    app("team", "sample,git,x,gitconnect,x,gitconfirm,gitwait,gitwho,gitwait,x,gitmsg:First,gitcommit,gitwait,x")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    bare = os.path.join(served, "shop.git")
    if not os.path.isdir(bare):
        git(served, "clone", "-q", "--bare", os.path.join(d, "team", "workspace"), bare)
        git(bare, "update-server-info")
    base = slow_git_server(served, 4)
    clone = "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,gitclonefolder:%s,x,gitclone,x"

    s = app("c1", "sample," + clone % (base + "/shop.git", os.path.join(d, "c1", "shop")) + ",dump:loading,gitwait,x,dump")
    loading = read(os.path.join(d, "c1", "state-loading.txt"))
    results.append((name(1, "While a clone runs, its dialog says so (and only there, not in the status bar)"),
                    "dialog=git-connect" in loading and "busy=Some(Clone" in loading
                    and "status_shown=false" in loading, loading, d))
    results.append((name(2, "The clone then opens the new workspace"),
                    os.path.join(d, "c1", "shop") in field(s, "workspace") and "tree Shop Backend" in s, s, d))

    s = app("c2", "sample," + clone % (base + "/shop.git", os.path.join(d, "c2", "shop")) + ",close,x,dump:hidden,palette,gitwait,x,dump")
    hidden = read(os.path.join(d, "c2", "state-hidden.txt"))
    results.append((name(3, "Hide, open something else: the clone ends without closing it"),
                    "dialog=palette" in s and os.path.join(d, "c2", "shop") in field(s, "workspace"), s, d))
    results.append((name(8, "Hidden, the clone's progress moves to the status bar"),
                    "busy=Some(Clone" in hidden and "status_shown=true" in hidden, hidden, d))

    s = app("c3", "sample," + clone % (base + "/stuck/shop.git", os.path.join(d, "c3", "shop"))
            + ",gitwait,x,dump")
    results.append((name(4, "A server that never answers: Git gives up and says why"),
                    "sent nothing for 6 seconds" in field(s, "toasts") and "busy=None" in s
                    and os.path.join(d, "c3", "shop") not in field(s, "workspace"), s, d))

    load = load_server()
    loadtest = "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -z 60s -c 2,x," % load
    s = app("c4", loadtest + "runload,x," + clone % (base + "/shop.git", os.path.join(d, "c4", "shop"))
            + ",dump,stopload,loadwait,x")
    results.append((name(5, "Open from Git while a load test runs is refused"),
                    "Stop the running test" in field(s, "toasts") and "busy=None" in s, s, d))
    s = app("c5", loadtest + clone % (base + "/shop.git", os.path.join(d, "c5", "shop"))
            + ",close,x,tests,x,runload,gitwait,x,dump,stopload,loadwait,x")
    results.append((name(7, "A load test started during a clone keeps its workspace; Open is offered"),
                    "A test is running" in field(s, "toasts") and "running=true" in s
                    and os.path.join(d, "c5", "shop") not in field(s, "workspace"),
                    s, d))

    url = os.path.join(d, "pct-url.txt")
    with open(url, "w", encoding="utf-8") as f:
        f.write("https://example.com/search?q=%1é&r=50%")
    s = app("pct", "sample,tab:1,click:741:117,x,pastetext:%s,x,x,dump" % url)
    results.append((name(6, "A URL with % before a non-ASCII letter doesn't crash"),
                    "search?q=%1é&r=50%" in s and "toasts=[]" in s, s, d))
    return results


def instance_cases(tmp):
    """Two launches on one data folder. On Windows a second window kept its
    own copy and its autosave undid the first one's edits; it now shows the
    running Funnel and ends. Other data folders still run side by side."""
    import time
    d = os.path.join(tmp, "instance")
    home, other = os.path.join(d, "home"), os.path.join(d, "other")
    run_app(home, "sample,x,dump")
    run_app(other, "sample,x,dump")

    def start(where, script):
        env = dict(os.environ, FUNNEL_HOME=where, FUNNEL_SECRETS="memory", FUNNEL_SCRIPT=script, FUNNEL_WAIT="800",
                   FUNNEL_SCREENSHOT=os.path.join(where, "shot-%d.png" % time.time_ns()),
                   FUNNEL_UPDATE_URL="http://127.0.0.1:9/", RUST_BACKTRACE="1")
        env.pop("FUNNEL_WORKSPACE", None)
        env.pop("FUNNEL_PLATFORM", None)
        log = open(os.path.join(where, "stderr-%d.txt" % time.time_ns()), "wb")
        return subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=log)

    def wait(p, limit):
        try:
            return p.wait(timeout=limit)
        except subprocess.TimeoutExpired:
            p.kill()
            return None

    results = []
    first = start(home, "tab:1," + ",".join(["x"] * 10) + ",seturl:{{api}}/from-first,x,x,x,x,x,dump")
    time.sleep(4)
    began = time.time()
    second = start(home, "tab:2,seturl:{{api}}/from-second,x,x,x,dump")
    second_code = wait(second, 60)
    took = time.time() - began
    beside = start(other, "tab:2,seturl:{{api}}/beside,x,x,dump")
    beside_code = wait(beside, 60)
    first_code = wait(first, 90)
    y = yaml_in(home)
    if sys.platform == "win32":
        results.append(("N1 A second launch on the same data folder ends at once and changes nothing",
                        second_code == 0 and took < 10 and "/from-second" not in y,
                        "second exit %s after %.1f s\n%s" % (second_code, took, y), d))
    results.append(("N2 The first window's edit is saved, not undone", first_code == 0 and "/from-first" in y, y, d))
    results.append(("N3 Edge: Funnel on another data folder runs alongside",
                    beside_code == 0 and "/beside" in yaml_in(other), yaml_in(other), d))
    s = run_app(home, "tab:2,seturl:{{api}}/after,x,x,dump")
    results.append(("N4 Edge: after the first window closes, Funnel opens again (no stale lock)",
                    "/after" in yaml_in(home) and bool(s), s, d))
    return results


def reopen_cases(tmp):
    """Tabs from last time come back without undoing what changed on disk
    while Funnel was closed (a pull, a teammate, an editor)."""
    d = os.path.join(tmp, "reopen")
    home = os.path.join(d, "home")
    results = []
    s = run_app(home, "sample,tab:2,x,x,dump")
    path = glob.glob(os.path.join(home, "workspace", "collections", "*.yaml"))[0]
    text = read(path)
    old = "{{api}}/post?remember=true"
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text.replace(old, "{{api}}/from-teammate"))
    s = run_app(home, "x,x,x,dump")
    after = read(path)
    results.append(("N10 Race: a reopened tab doesn't put back what changed while Funnel was closed",
                    "/from-teammate" in after and old not in after and "Create session" in field(s, "tabs"),
                    s + after[:400], d))
    s = run_app(home, "tab:2,seturl:{{api}}/mine,x,x,dump")
    s = run_app(home, "x,x,dump")
    results.append(("N11 Edge: with no outside change, the reopened tab and its saved edit are as left",
                    "/mine" in read(path) and "Create session" in field(s, "tabs")
                    and "left out" not in field(s, "toasts"), s, d))

    # Closed by force (a crash, End task, Windows restarting for an update).
    def killed(where, script, after=8):
        env = dict(os.environ, FUNNEL_HOME=where, FUNNEL_SECRETS="memory", FUNNEL_SCRIPT=script, FUNNEL_WAIT="800",
                   FUNNEL_SCREENSHOT=os.path.join(where, "killed.png"), FUNNEL_UPDATE_URL="http://127.0.0.1:9/")
        env.pop("FUNNEL_WORKSPACE", None)
        env.pop("FUNNEL_PLATFORM", None)
        p = subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(after)
        p.kill()
        p.wait()

    import time
    home = os.path.join(d, "killed")
    run_app(home, "sample,x,dump")
    killed(home, "tab:1,tab:2,x,x,tab:1,seturl:{{api}}/before-the-crash," + ",".join(["x"] * 40))
    s = run_app(home, "x,x,dump")
    results.append(("N12 After a forced close the tabs come back, with the edit made before it",
                    # (SayHello is open from the first session too.)
                    '"Get user", "Create session"' in field(s, "tabs") and "/before-the-crash" in yaml_in(home)
                    and "left out" not in field(s, "toasts"), s, d))
    home = os.path.join(d, "killed-off")
    run_app(home, "sample,reopentabs:off,x,dump")
    killed(home, "tab:1,x,x," + ",".join(["x"] * 40))
    s = run_app(home, "x,x,dump")
    results.append(("N13 Edge: with reopen tabs off, a forced close brings no tabs back either",
                    field(s, "tabs") == "[]" and not os.path.exists(os.path.join(home, "session.json")), s, d))
    return results


def example_cases(tmp):
    """Save Response as an example: saved next to the collection, named after
    the status, a second one numbered, nothing without a response, and still
    there after a restart."""
    d = os.path.join(tmp, "examples")
    base = edge_server()
    results = []

    def files(home):
        # Relative to collections/: this case's own folder is named "examples" too.
        col = os.path.join(home, "workspace", "collections")
        return sorted(os.path.basename(p) for p in glob.glob(os.path.join(col, "**", "*.yaml"), recursive=True)
                      if os.path.relpath(p, col).split(os.sep)[0] == "examples")

    home = os.path.join(d, "e1")
    s = run_app(home, "sample,tab:1,seturl:%s/token,send,x,x,saveexample,x,x,dump" % base)
    results.append(("N5 Save as example after a 200: listed as \"200 OK\" and written as a file",
                    '"200 OK"' in field(s, "examples") and len(files(home)) == 1, s + str(files(home)), home))
    s = run_app(home, "tab:1,send,x,x,saveexample,x,x,dump")
    results.append(("N6 Edge: a second example of the same status is numbered, in its own file",
                    '"200 OK (2)"' in field(s, "examples") and len(files(home)) == 2, s + str(files(home)), home))
    s = run_app(home, "tab:1,x,x,dump")
    results.append(("N7 Both examples are still there after a restart",
                    '"200 OK"' in field(s, "examples") and '"200 OK (2)"' in field(s, "examples"), s, home))

    home = os.path.join(d, "e2")
    s = run_app(home, "sample,tab:1,saveexample,x,x,dump")
    results.append(("N8 Negative: no response yet, nothing is saved",
                    field(s, "examples").startswith("[]") and "Send the request first" in field(s, "toasts")
                    and not files(home), s + str(files(home)), home))
    home = os.path.join(d, "e3")
    s = run_app(home, "sample,tab:1,seturl:%s/status/500,send,x,x,saveexample,x,x,dump" % base)
    results.append(("N9 Edge: a 500 is kept as an example too, named after it",
                    '"500 Internal Server Error"' in field(s, "examples") and len(files(home)) == 1, s, home))
    return results


def audit_cases(tmp):
    """Collections that fold, Reload schema from server, History's limits and
    masking, and a collection from a newer Funnel after a reload: positive,
    negative and edge cases."""
    d = os.path.join(tmp, "audit")
    os.makedirs(d, exist_ok=True)
    base = edge_server()
    results = []

    # --- Collections fold (sidebar header, Collapse / Expand all)
    home = os.path.join(d, "f1")
    s = run_app(home, "sample,newcol,x,foldcol:Shop Backend,x,dump")
    results.append(("A01 A collection folds from its header",
                    "[Shop Backend]" in field(s, "collapsed") and "[New collection]" not in field(s, "collapsed"), s, home))
    s = run_app(home, "x,x,dump")
    results.append(("A02 A folded collection stays folded after a restart",
                    "[Shop Backend]" in field(s, "collapsed"), s, home))
    s = run_app(home, "foldcol:Shop Backend,x,dump")
    results.append(("A03 A second click opens it again", "[Shop Backend]" not in field(s, "collapsed"), s, home))
    s = run_app(home, "foldall,x,dump")
    results.append(("A04 Collapse all collections folds every one",
                    "[Shop Backend]" in field(s, "collapsed") and "[New collection]" in field(s, "collapsed"), s, home))
    s = run_app(home, "unfoldall,x,dump")
    results.append(("A05 Expand all collections opens every one", "[" not in field(s, "collapsed")[1:], s, home))
    s = run_app(home, "foldcol:No such collection,x,dump")
    results.append(("A06 Edge: an unknown collection changes nothing", field(s, "collapsed") == "[]", s, home))

    # --- Reload schema from server
    home = os.path.join(d, "s1")
    s = run_app(home, "sample,tab:0,reloadschema,x,x,dump")
    results.append(("A07 Edge: a .proto source is read again from disk, not from a server",
                    "Read the .proto files again" in field(s, "toasts"), s, home))
    s = run_app(home, "reloadfolder:hello.proto,x,x,dump")
    results.append(("A08 Negative: a folder with no server schema says how to update it",
                    "Only a schema loaded from a server can be reloaded" in field(s, "toasts"), s, home))
    schema = os.path.join(home, "workspace", "protos", "hello.binpb")
    shutil.copy(fx("hello.binpb"), schema)
    def raw(path):
        with open(path, "rb") as f:
            return f.read()

    before = raw(schema)
    s = run_app(home, "tab:0,protofile:%s,setaddr:127.0.0.1:9,reloadschema,x,x,x,x,dump" % schema)
    results.append(("A09 Negative: a server that is down leaves the schema as it was and says so",
                    "Couldn't reload from 127.0.0.1:9" in field(s, "toasts") and raw(schema) == before
                    and not field(s, "status").startswith("Reloading"), s, home))
    s = run_app(home, "tab:0,protofile:%s,setaddr:,reloadschema,x,x,dump" % schema)
    results.append(("A10 Edge: a server's schema with no address asks for the address",
                    "Type the server's address first" in field(s, "toasts") and raw(schema) == before,
                    s, home))
    home = os.path.join(d, "s2")
    # A success toast leaves after 3 s: look once a second for a while.
    s = run_app(home, "import,servertls,server:{grpc},waitserver,x,apply,x,x,reloadschema,"
                + ",".join("dump:r%d" % i for i in range(10)) + ",dump")
    seen = "".join(read(p) for p in glob.glob(os.path.join(home, "state-r*.txt")))
    results.append(("A11 Reload from a running server (reflection, TLS)",
                    ("already up to date" in seen or "Schema reloaded from" in seen) and "Couldn't" not in seen,
                    s, home))

    # --- History: masked headers, shorter bodies, a write that fails
    curl = os.path.join(d, "auth-curl.txt")
    with open(curl, "w") as f:
        f.write("curl -H 'Authorization: Bearer t-1' %s/me" % base)
    home = os.path.join(d, "h1")
    s = run_app(home, "pastefile:%s,x,send,x,x,dump" % curl)
    hist = read(os.path.join(home, "history.jsonl"))
    results.append(("A12 History hides a typed-in Authorization header (the token still went out)",
                    field(s, "response").startswith("200") and "t-1" not in hist and "Authorization" in hist,
                    s + hist[:400], home))
    home = os.path.join(d, "h2")
    s = run_app(home, "sample,tab:1,seturl:%s/big,send,x,x,x,dump" % base)
    path = os.path.join(home, "history.jsonl")
    size = os.path.getsize(path) if os.path.exists(path) else -1
    results.append(("A13 Edge: History keeps a shorter copy of a 3 MB body",
                    field(s, "response").startswith("200") and 0 < size < 400 * 1024 and '"truncated":true' in read(path),
                    s + " size=%d" % size, home))
    home = os.path.join(d, "h3")
    os.makedirs(os.path.join(home, "history.jsonl"))  # a folder where the file goes: every write fails
    s = run_app(home, "sample,tab:1,seturl:%s/token,send,x,x,x,dump" % base)
    results.append(("A14 Negative: History that can't be saved says so",
                    field(s, "response").startswith("200") and "History couldn't be saved" in field(s, "toasts"), s, home))

    # --- A collection from a newer Funnel after a reload (workspace switch)
    home = os.path.join(d, "n1")
    run_app(home, "sample,newcol,x,dump")
    other = os.path.join(d, "newer-ws")
    os.makedirs(os.path.join(other, "collections"))
    for f in glob.glob(os.path.join(home, "workspace", "collections", "*.yaml")):
        text = read(f)
        if "Shop Backend" in text:
            text = text.replace("protocol: http", "protocol: graphql", 1)
        with open(os.path.join(other, "collections", os.path.basename(f)), "w") as out:
            out.write(text)
    s = run_app(home, "workspace:%s,nocopy,confirmws,x,x,dump" % other)
    results.append(("A15 Edge: a collection a newer Funnel wrote is left out, the others still open",
                    other in field(s, "workspace") and "tree New collection" in s and "tree Shop Backend" not in s
                    and "couldn't be read" in field(s, "toasts"), s, home))
    return results


def method_search_cases(tmp):
    """gRPC method picker, type-ahead: typing while it's open narrows the list
    and marks the first match, Enter picks it, Backspace takes a letter back."""
    d = os.path.join(tmp, "method_search")
    os.makedirs(d, exist_ok=True)

    def pick(name, tab=0, typed="", middle=""):
        home = os.path.join(d, name)
        # Real key presses: one Text event per step, as a keyboard sends them.
        keys = "".join("typetext:%s,x," % t for t in typed.split("|") if t) if typed else ""
        s = run_app(home, "importfile:%s,x,apply,x,tab:%d,x,clickon:grpc-method,x,x,%s%skey:Enter,x,x,dump"
                    % (fx("shop.proto"), tab, keys, middle))
        return home, s

    method = lambda s: field(s, "grpc_method")
    cart, users = "shop.v1.CartService", "shop.v1.UserService"
    results = []
    add = lambda name, ok, s, home: results.append((name, ok, s, home))

    home, s = pick("g1", typed="remove")
    add("G1 Typing a method name, Enter picks it", method(s) == 'Some("%s/RemoveItem")' % cart, s, home)
    h, s = pick("g2", typed="userservice")
    add("G2 Typing a service name: Enter picks that service's first method",
        method(s) == 'Some("%s/GetUser")' % users, s, h)
    h, s = pick("g3", typed=" GET|CART ")
    add("G3 Edge: typing ignores case and spaces around it, over several key presses",
        method(s) == 'Some("%s/GetCart")' % cart, s, h)
    h, s = pick("g4", tab=3, typed="nothing-like-this")
    add("G4 Negative: with no match, Enter changes nothing", method(s) == 'Some("%s/GetUser")' % users, s, h)
    h, s = pick("g5", tab=3)
    add("G5 Edge: Enter with nothing typed keeps the method", method(s) == 'Some("%s/GetUser")' % users, s, h)
    h, s = pick("g6", typed="getu", middle="key:Backspace,x,")
    add("G6 Edge: Backspace takes a letter back (getu -> get picks GetCart, not GetUser)",
        method(s) == 'Some("%s/GetCart")' % cart, s, h)
    h = os.path.join(d, "g7")
    s = run_app(h, "importfile:%s,x,apply,x,tab:3,x,clickon:grpc-method,x,x,typetext:remove,x,click:1000:600,x,x,"
                "clickon:grpc-method,x,x,key:Enter,x,x,dump" % fx("shop.proto"))
    add("G7 Edge: closing the picker forgets what was typed; opened again, Enter keeps the method",
        method(s) == 'Some("%s/GetUser")' % users, s, h)
    s = run_app(home, "closeall,x,tab:0,x,dump")
    add("G8 The picked method is saved: after a restart the request still uses it",
        method(s) == 'Some("%s/RemoveItem")' % cart, s, home)
    return results


def minimize_cases(tmp):
    """Minimized, the window has no size on Windows: the app must not draw
    into that. A panic fails the run by itself (see CRASHES)."""
    d = os.path.join(tmp, "minimize")
    os.makedirs(d, exist_ok=True)
    remote = os.path.join(d, "remote.git")
    subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
    home = os.path.join(d, "home")
    run_app(home, "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,gitwho,gitwait,x,gitmsg:First,"
                  "gitcommitpush,gitwait,x,gitwait,x" % remote)
    cycle = "minimize,x,x,x,unminimize,x,x,dump"
    results = []
    s = run_app(home, "git,gitwait,x," + cycle)
    results.append(("W1 Minimized on Everything is pushed, and back", "Everything" in s or "git_changes=[]" in s, s, home))
    s = run_app(home, "tab:0,x," + cycle)
    results.append(("W2 Minimized on a gRPC request, and back", 'tabs=["SayHello"' in s, s, home))
    s = run_app(home, "tab:1,x,minimize,x,x,seturl:{{api}}/while-minimized,x,x,x,unminimize,x,dump")
    results.append(("W3 Work goes on while minimized: an edit is saved", "/while-minimized" in yaml_in(home), s, home))
    return results


def banner_cases(tmp):
    """The response's status banner folds away by itself: 3 s after a
    success, 8 s after an error; a short label stays in the header."""
    results = []
    d = os.path.join(tmp, "banner")
    base = edge_server()

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    wait = ",x" * 6  # about 5 s
    s = app("b1", "sample,tab:1,seturl:%s/ok,send,x,dump:early%s,dump" % (base, wait))
    early = read(os.path.join(d, "b1", "state-early.txt"))
    add("B1 A success banner shows, then folds away after 3 s",
        field(early, "banner_folded") == "Some(false)" and field(s, "banner_folded") == "Some(true)", s, "b1")
    s = app("b2", "sample,tab:1,seturl:%s/status/500,send,x%s,dump:five%s,dump" % (base, wait, wait))
    five = read(os.path.join(d, "b2", "state-five.txt"))
    add("B2 An error banner stays longer (still there at 5 s, folded by 10 s)",
        field(five, "banner_folded") == "Some(false)" and field(s, "banner_folded") == "Some(true)"
        and field(s, "response").startswith("500"), s, "b2")
    s = app("b3", "sample,tab:1,seturl:%s/ok,send,x%s,send,x,dump" % (base, wait))
    add("B3 Sending again shows the banner again", field(s, "banner_folded") == "Some(false)", s, "b3")
    # A drag begun under the banner (2 s) and still held at 7 s: the banner
    # waits, so the line being selected doesn't move away under the pointer.
    s = app("b4", "sample,tab:1,seturl:%s/token,send,x,draghold:888:295:1200:295,x,x,x,x,dump" % base)
    add("B4 The banner doesn't fold while text is being selected under it",
        field(s, "banner_folded") == "Some(false)" and field(s, "view_selected") == '"\\"token\\": \\"t-1\\""', s, "b4")
    s = app("b5", "sample,tab:1,seturl:%s/token,send,x,drag:888:295:1200:295,x,x,x,x,dump" % base)
    add("B5 Once the mouse is let go it folds, and the selection stays",
        field(s, "banner_folded") == "Some(true)" and field(s, "view_selected") == '"\\"token\\": \\"t-1\\""', s, "b5")
    return results


def tab_cases(tmp):
    """Closed tabs come back with Shift+Cmd+T or the toast's Reopen, and the
    tabs open at quit come back at launch unless Settings turns it off."""
    results = []
    d = os.path.join(tmp, "tabs")

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    s = app("t1", "sample,tab:1,x,key:cmd+W,x,dump")
    add("T1 Closing a tab offers Reopen", "Tab closed" in field(s, "toasts")
        and "closed_tabs=1" in s and "Get user" not in field(s, "tabs"), s, "t1")
    s = app("t2", "sample,tab:1,x,key:cmd+W,x,reopentab,x,dump")
    add("T2 Reopen brings the closed tab back", field(s, "active") == 'Some("Get user")', s, "t2")
    s = app("t3", "sample,tab:1,x,tab:2,x,tab:0,x,closeall,x,dump:closed,reopentab,x,dump")
    closed = read(os.path.join(d, "t3", "state-closed.txt"))
    add("T3 Close all, then one Reopen brings all three back",
        field(closed, "tabs") == "[]" and "3 tabs closed" in field(closed, "toasts")
        and field(s, "tabs").count('"') == 6, s, "t3")
    s = app("t4", "sample,x,dump:before,reopentab,x,dump")
    before = read(os.path.join(d, "t4", "state-before.txt"))
    add("T4 Edge: Reopen with nothing closed changes nothing",
        "closed_tabs=0" in s and field(s, "tabs") == field(before, "tabs"), s, "t4")
    app("t5", "sample,tab:1,x,tab:2,x,dump")
    s = app("t5", "x,dump")
    add("T5 The tabs open at quit come back at launch (on by default)",
        "reopen_tabs=true" in s and "Get user" in field(s, "tabs") and "Create session" in field(s, "tabs"), s, "t5")
    app("t6", "sample,tab:1,x,reopentabs:off,x,dump")
    s = app("t6", "x,dump")
    add("T6 Turned off in Settings, Funnel starts with no tabs",
        "reopen_tabs=false" in s and field(s, "tabs") == "[]", s, "t6")

    s = app("t7", "sample,tab:1,x,x,dbltab,x,x,dump:dialog,key:cmd+A,typetext:Profile,key:Enter,x,x,dump")
    dialog = read(os.path.join(d, "t7", "state-dialog.txt"))
    add("T7 Double-click a tab to rename its request",
        field(dialog, "dialog") == 'rename "Get user"' and "Profile" in field(s, "tabs")
        and "Get user" not in field(s, "tabs") and field(s, "dialog") == "none", s + dialog, "t7")

    many = "sample," + "new,x," * 14
    s = app("t8", many + "x,dump")
    add("T8 With many tabs the newest, active one is scrolled into sight",
        field(s, "tabs").count('"') >= 28 and field(s, "active_tab_visible") == "true", s, "t8")
    s = app("t9", many + "seltab:0,x,x,dump")
    add("T9 Picking a tab out of sight (the ⋯ list) scrolls back to it",
        field(s, "active_tab_visible") == "true" and field(s, "tabs").count('"') >= 28, s, "t9")
    s = app("t10", "sample,closeall,x,dump:before,dbltab,x,x,dump")
    add("T10 Edge: double-click with no tab open does nothing",
        field(s, "dialog") == "none" and field(s, "tabs") == "[]"
        and field(read(os.path.join(d, "t10", "state-before.txt")), "tabs") == "[]",
        s, "t10")
    return results


def layout_cases(tmp):
    """The window opens the way it was left: closed folders in the tree stay
    closed, and the request/response divider stays where it was dragged."""
    results = []
    d = os.path.join(tmp, "layout")

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def divider(s):
        m = re.search(r"^divider_x=Some\(([\d.]+)\)", s, re.M)
        return float(m.group(1)) if m else None

    # Tree: close a folder, quit, open again.
    s = app("tree", "sample,x,click:150:131,x,dump")
    closed = field(s, "collapsed")
    add("L1 Closing a folder hides its rows", closed not in ("", "[]"), s, "tree")
    s = app("tree", "x,dump")
    add("L2 After a restart the folder is still closed", field(s, "collapsed") == closed, s, "tree")
    s = app("tree", "x,click:150:131,x,dump")
    s2 = app("tree", "x,dump")
    add("L3 Opened again, it stays open after a restart",
        field(s, "collapsed") == "[]" and field(s2, "collapsed") == "[]", s + s2, "tree")
    s = app("tree2", "sample,x,dump")
    add("L4 Another data folder starts with everything open", field(s, "collapsed") == "[]", s, "tree2")

    # Preview tabs: one click shows a request in a tab the next click replaces,
    # unless Settings › Requests turns that off.
    s = app("pv-on", "sample,click:170:235,x,click:170:261,x,dump")
    add("L4b One click replaces the preview tab",
        field(s, "tabs") == '["SayHello", "Create session"]', s, "pv-on")
    run_app(os.path.join(d, "pv-off"), "x,dump")
    cfg_path = os.path.join(d, "pv-off", "settings.json")
    cfg = json.load(open(cfg_path))
    cfg["preview_tabs"] = False
    json.dump(cfg, open(cfg_path, "w"))
    s = app("pv-off", "sample,click:170:235,x,click:170:261,x,dump")
    add("L4c Preview tabs off: every click keeps its own tab",
        field(s, "tabs") == '["SayHello", "Get user", "Create session"]', s, "pv-off")

    # Number fields in Settings: clicking selects the number, the box can be
    # emptied while typing, and the new number is kept.
    s = app("timeout", "settings,x,click:682:175,x,key:Backspace,x,pastetext:%s,x,dump" % fx("thirty.txt"))
    cfg = json.load(open(os.path.join(d, "timeout", "settings.json")))
    add("L4d Timeout can be cleared and typed again (30)", cfg["timeout_secs"] == 30, s, "timeout")

    # Divider: where it starts, dragged, kept, clamped, reset.
    s = app("split", "sample,new,x,dump")
    x0 = divider(s)
    add("L5 The divider starts at the default split", x0 is not None and field(s, "pane_split") == "None", s, "split")
    if x0 is None:
        return results
    s = app("split", "new,x,drag:%d:500:%d:500,x,dump" % (x0, x0 - 150))
    x1 = divider(s)
    add("L6 Dragging the divider moves it",
        x1 is not None and abs(x1 - (x0 - 150)) <= 2 and field(s, "pane_split").startswith("Some("), s, "split")
    if x1 is None:
        return results
    s = app("split", "new,x,dump")
    add("L7 After a restart the divider is where it was left",
        divider(s) is not None and abs(divider(s) - x1) <= 2, s, "split")
    s = app("split", "new,x,drag:%d:500:1275:500,x,dump" % x1)
    add("L8 Edge: the response pane keeps at least 320 px",
        divider(s) is not None and 1280 - divider(s) >= 319, s, "split")
    x2 = divider(s) or x1
    s = app("split", "new,x,dblclick:%d:500,x,dump" % x2)
    add("L9 Double-click puts the divider back",
        field(s, "pane_split") == "None" and divider(s) is not None and abs(divider(s) - x0) <= 2, s, "split")

    # The response below the request: its own divider, dragged up and down, kept.
    def divider_y(s):
        m = re.search(r"^divider_y=Some\(([\d.]+)\)", s, re.M)
        return float(m.group(1)) if m else None

    s = app("below", "new,x,drag:%d:500:%d:500,x,responsebelow:on,x,dump" % (x0, x0 - 120))
    y0 = divider_y(s)
    add("L10 View > Response below puts the response under the request",
        "response_below=true" in s and y0 is not None, s, "below")
    if y0 is None:
        return results
    s = app("below", "new,x,drag:700:%d:700:%d,x,dump" % (y0, y0 - 100))
    y1 = divider_y(s)
    add("L11 Its divider drags up and down and is kept on its own",
        y1 is not None and abs(y1 - (y0 - 100)) <= 3 and "pane_split_below=Some(" in s
        and field(s, "pane_split") != "None", s, "below")
    s = app("below", "new,x,dump")
    add("L12 After a restart it is still below, where it was left",
        "response_below=true" in s and divider_y(s) is not None and abs(divider_y(s) - (y1 or 0)) <= 2, s, "below")
    s = app("below", "new,x,drag:700:%d:700:795,x,dump" % (y1 or y0))
    add("L13 Edge: the response keeps at least 160 px of height",
        divider_y(s) is not None and divider_y(s) <= 800 - 160, s, "below")
    # The two buttons in the response header's corner do the same.
    def button(s, which):
        m = re.search(which + r':Some\("(\d+):(\d+)"\)', field(s, "layout_buttons"))
        return "%s:%s" % m.groups() if m else None

    s = app("icons", "new,x,dump")
    below_at = button(s, "below")
    s = app("icons", "new,x,click:%s,x,x,dump" % below_at) if below_at else s
    right_at = button(s, "right")
    after = app("icons", "new,x,click:%s,x,x,dump" % right_at) if right_at else s
    add("L15 The response header's corner buttons put the response below and back on the right",
        below_at and "response_below=true" in s and right_at and "response_below=false" in after, after, "icons")

    # The sidebar's edge drags left and right, is kept, stays within 200-480 px, resets.
    def sidebar(s):
        m = re.search(r"^sidebar_width=Some\(([\d.]+)\) saved=(\S+) sidebar_right=Some\(([\d.]+)\)", s, re.M)
        return (float(m.group(1)), m.group(2), float(m.group(3))) if m else (None, None, None)

    s = app("sidebar", "sample,x,dump")
    w0, saved0, right0 = sidebar(s)
    add("L16 The sidebar starts at the default width", w0 is not None and abs(w0 - 264) <= 2 and saved0 == "None",
        s, "sidebar")
    if right0 is not None:
        s = app("sidebar", "sample,x,drag:%d:500:%d:500,x,dump" % (right0, right0 + 100))
        w1, saved1, _ = sidebar(s)
        add("L17 Dragging its edge widens it, and the width is saved",
            w1 is not None and abs(w1 - 364) <= 3 and saved1.startswith("Some("), s, "sidebar")
        s = app("sidebar", "x,dump")
        add("L18 After a restart the sidebar is as wide as it was left",
            sidebar(s)[0] is not None and abs(sidebar(s)[0] - (w1 or 0)) <= 2, s, "sidebar")
        right1 = sidebar(s)[2] or right0
        s = app("sidebar", "x,drag:%d:500:1200:500,x,dump" % right1)
        add("L19 Edge: it stops at 480 px", sidebar(s)[0] is not None and sidebar(s)[0] <= 481, s, "sidebar")
        right2 = sidebar(s)[2] or right1
        s = app("sidebar", "x,drag:%d:500:70:500,x,dump" % right2)
        add("L20 Edge: it stops at 200 px", sidebar(s)[0] is not None and sidebar(s)[0] >= 199, s, "sidebar")
        right3 = sidebar(s)[2] or right2
        s = app("sidebar", "x,dblclick:%d:500,x,x,dump" % right3)
        add("L21 Double-click on the edge puts the default width back",
            sidebar(s)[1] == "None" and sidebar(s)[0] is not None and abs(sidebar(s)[0] - 264) <= 2, s, "sidebar")

    s = app("below", "new,x,responsebelow:off,x,dump")
    add("L14 Back on the right, the side-by-side divider is where it was",
        "response_below=false" in s and divider(s) is not None and abs(divider(s) - (x0 - 120)) <= 3, s, "below")
    return results


def branch_cases(tmp):
    """Open from Git lists the repository's branches: the default one is
    marked and chosen, another can be picked, a local folder works too, an
    unreachable address falls back to typing, and a newer address wins."""
    results = []
    d = os.path.join(tmp, "branches")

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        # "Failed" must be the server's answer, not a Git command Funnel got wrong.
        results.append((name, bool(ok) and "unknown option" not in s, s, os.path.join(d, home)))

    app("team", "sample,git,x,gitconnect,x,gitconfirm,gitwait,gitwho,gitwait,x,gitmsg:First,gitcommit,gitwait,x")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    bare = os.path.join(served, "shop.git")
    if not os.path.isdir(bare):
        git(served, "clone", "-q", "--bare", os.path.join(d, "team", "workspace"), bare)
        for b in ("stagging", "feature/login"):
            git(bare, "branch", b, "HEAD")
        git(bare, "update-server-info")
    base = slow_git_server(served, 0)
    url = base + "/shop.git"
    dialog = lambda s: field(s, "dialog")
    open_clone = "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,x,branchwait,x,"

    s = app("b1", open_clone % url + "dump")
    add("B1 A pasted address lists its branches, the default first and chosen",
        'Loaded' in dialog(s) and '"feature/login"' in dialog(s) and '"stagging"' in dialog(s)
        and ('branch="main"' in dialog(s) or 'branch="master"' in dialog(s)), s, "b1")

    folder = os.path.join(d, "b2", "shop")
    s = app("b2", open_clone % url + "gitclonebranch:stagging,gitclonefolder:%s,x,gitclone,gitwait,x,dump" % folder)
    add("B2 Picking another branch opens that branch, and the toast says so",
        '"stagging")' in field(s, "workspace") and "branch stagging" in field(s, "toasts"), s, "b2")

    folder = os.path.join(d, "b3", "shop")
    s = app("b3", open_clone % url + "gitclonefolder:%s,x,gitclone,gitwait,x,dump" % folder)
    add("B3 Leaving the default opens it, and the toast names it",
        "branch main" in field(s, "toasts") or "branch master" in field(s, "toasts"), s, "b3")

    s = app("b4", open_clone % bare + "dump")
    add("B4 A repository folder on this computer lists its branches too",
        "Loaded" in dialog(s) and '"stagging"' in dialog(s), s, "b4")

    s = app("b5", open_clone % "http://127.0.0.1:9/nothing.git" + "dump")
    add("B5 Negative: an address that can't be reached falls back to typing a branch",
        "Failed" in dialog(s) and "Loaded" not in dialog(s), s, "b5")

    s = app("b6", "git,x,gitconnect,x,gitclonetab,gitcloneurl:%s,gitcloneurl:http://127.0.0.1:9/other.git,x,branchwait,x,dump" % url)
    add("B6 Race: changing the address while branches load keeps the newer answer",
        "Failed" in dialog(s) and "other.git" in dialog(s) and "stagging" not in dialog(s), s, "b6")

    # A private repository: the server wants the GitLab token.
    srv = os.path.join(d, "srv")
    private = os.path.join(srv, "team", "shop.git")
    if not os.path.isdir(private):
        os.makedirs(os.path.dirname(private), exist_ok=True)
        git(served, "clone", "-q", "--bare", bare, private)
    pbase = edge_server(srv)
    empty_config = os.path.join(d, "gitconfig")
    open(empty_config, "w").close()
    penv = {"GIT_CONFIG_GLOBAL": empty_config, "GIT_CONFIG_NOSYSTEM": "1"}
    signin = "signin:gitlab:%s,x,signintoken:glpat-good,signinstart,x,x,x,signindone," % pbase
    s = run_app(os.path.join(d, "p1"), signin + open_clone % (pbase + "/team/shop.git") + "dump", env=penv)
    add("P1 A private repository lists its branches with the signed-in account",
        "Loaded" in dialog(s) and '"stagging"' in dialog(s), s, "p1")
    s = run_app(os.path.join(d, "p2"), open_clone % (pbase + "/team/shop.git") + "dump", env=penv)
    add("P2 Negative: signed out, the private repository falls back to typing a branch",
        "Failed" in dialog(s) and "Loaded" not in dialog(s), s, "p2")
    return results


def env_file_cases(tmp):
    """Export an environment (.env or JSON, secrets in or out, locked with
    a password) and import it back, also a locked file that asks for its
    password: wrong (nothing imported) and right (values back)."""
    results = []
    d = os.path.join(tmp, "envfiles")
    os.makedirs(d, exist_ok=True)

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def text(path):
        try:
            return read(path)
        except FileNotFoundError:
            return ""

    plain = os.path.join(d, "staging.env")
    s = app("x1", "sample,env,x,askexport,exportto:%s,x,dump" % plain)
    t = text(plain)
    values = field(s, "variables_values")
    add("X1 Export .env keeps the values, secrets included",
        "host=grpcb.in:9001" in t and re.search(r"^token=.+$", t, re.M) and "Exported Staging" in field(s, "toasts"),
        s + t, "x1")

    nosec = os.path.join(d, "nosecrets.env")
    s = app("x2", "sample,env,x,askexport,exportsecrets:off,exportto:%s,x,dump" % nosec)
    t = text(nosec)
    add("X2 Without secrets: they are left empty with a note",
        re.search(r"^token=$", t, re.M) and "Secrets are left empty" in t and "host=grpcb.in:9001" in t, s + t, "x2")

    pm = os.path.join(d, "staging.json")
    s = app("x3", "sample,env,x,askexport,exportformat:json,exportto:%s,x,dump" % pm)
    try:
        j = json.loads(text(pm))
        kinds = {v["key"]: v["type"] for v in j["values"]}
        ok = j["name"] == "Staging" and kinds.get("token") == "secret" and kinds.get("host") == "default"
    except (ValueError, KeyError):
        ok = False
    add("X3 JSON export: named, secrets typed as secret, no Postman keys", ok and "_postman" not in text(pm), s + text(pm), "x3")

    # Local (host=localhost:50051) exported locked, imported into Staging
    # (host=grpcb.in:9001): the host shows whether anything came in.
    locked = os.path.join(d, "locked.env")
    to_local = "sample,env,x,key:cmd+E,x,key:cmd+E,x,"
    s = app("x4", to_local + "askexport,exportpassword:correct-horse,exportto:%s,x,dump" % locked)
    t = text(locked)
    add("X4 Protected export: every value is locked, none readable",
        "ENC[v1:" in t and "localhost" not in t and "locked with a password" in t and 'env=Some("Local")' in s,
        s + t, "x4")

    s = app("x5", "sample,env,x,importdotenv:%s,x,dump:asked,unlockpw:wrong-pass,x,dump" % locked)
    asked = read(os.path.join(d, "x5", "state-asked.txt"))
    add("X5 Importing a protected file asks for its password", field(asked, "dialog").startswith("unlock"),
        asked, "x5")
    add("X6 Negative: a wrong password says so and imports nothing",
        "Wrong password" in field(s, "dialog") and "host=grpcb.in:9001" in field(s, "variables_values"), s, "x5")

    s = app("x7", "sample,env,x,importdotenv:%s,x,unlockpw:correct-horse,x,dump" % locked)
    add("X7 The right password brings every value back",
        "host=localhost:50051" in field(s, "variables_values") and field(s, "dialog") == "none", s, "x7")

    s = app("x8", "sample,env,x,askexport,exportpassword:longenough1,exportrepeat:different1,x,dump")
    add("X8 Negative: passwords that don't match keep Export off",
        "match" in field(s, "dialog") and "export-env" in field(s, "dialog"), s, "x8")
    s = app("x9", "sample,env,x,askexport,exportpassword:short,x,dump")
    add("X9 Edge: a password under 8 characters keeps Export off", "8 characters" in field(s, "dialog"), s, "x9")

    pm2 = os.path.join(d, "json-no-lock.json")
    s = app("x10", "sample,env,x,askexport,exportformat:json,exportpassword:correct-horse,exportto:%s,x,dump" % pm2)
    add("X10 Edge: JSON can't be locked, so it exports plain", "ENC[" not in text(pm2) and "grpcb.in" in text(pm2),
        s + text(pm2), "x10")

    s = app("x11", "importfile:%s,x,apply,x,dump:asked,unlockpw:correct-horse,x,dump" % locked)
    asked = read(os.path.join(d, "x11", "state-asked.txt"))
    add("X11 Import…: a protected .env asks for the password, then imports it as an environment",
        field(asked, "dialog").startswith("unlock") and "Locked" not in field(asked, "envs")
        and field(s, "dialog") == "none" and "Locked" in field(s, "envs"), s, "x11")
    return results


def capture_cases(tmp):
    """Capture: values from a response land in the active environment
    (a login's token), a failed or incomplete response keeps the old value,
    right-click on a JSON line saves it, and only the rules reach the file."""
    results = []
    d = os.path.join(tmp, "capture")
    os.makedirs(d, exist_ok=True)
    base = edge_server()

    def app(home, script):
        return run_app(os.path.join(d, home), script)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def values(s):
        return field(s, "variables_values")

    login = "sample,tab:1,seturl:%s/token,saverule:token:data.token,send,x,x," % base
    s = app("s1", login + "tab:2,seturl:%s/me,bearer:{{token}},send,x,x,dump" % base)
    add("S1 A login saves its token and the next request uses it",
        "token=t-1" in values(s) and field(s, "response").startswith("200"), s, "s1")

    s = app("s2", "sample,x,dump:before,tab:1,seturl:%s/status/500,saverule:token:data.token,send,x,x,dump" % base)
    before = read(os.path.join(d, "s2", "state-before.txt"))
    add("S2 Negative: a failed response keeps the old value",
        field(s, "response").startswith("500") and values(s) == field(before, "variables_values")
        and "Saved" not in field(s, "toasts"), s, "s2")

    s = app("s3", "sample,x,dump:before,tab:1,seturl:%s/token,saverule:token:data.missing,send,x,x,dump" % base)
    before = read(os.path.join(d, "s3", "state-before.txt"))
    add("S3 Negative: a path the response doesn't have says so, value kept",
        "Not saved" in field(s, "toasts") and "data.missing" in field(s, "toasts")
        and values(s) == field(before, "variables_values"), s, "s3")

    s = app("s4", "sample,tab:1,seturl:%s/token,saveheader:ctype:content-type,send,x,dump" % base)
    add("S4 A header is saved, a new variable is made for it, and the toast says where",
        "ctype=application/json" in values(s) and "Saved ctype to Staging" in field(s, "toasts"), s, "s4")

    s = app("s5", "sample,tab:1,seturl:%s/token,send,x,x,saveline:2,x,dump:asked,savevarname:access,savevar,x,dump" % base)
    asked = read(os.path.join(d, "s5", "state-asked.txt"))
    add("S5 Right-click > Capture to variable... saves once, no rule added",
        field(asked, "dialog").startswith("save-variable path=data.token name=token")
        and "access=t-1" in values(s) and field(s, "save_rules") == "Some([])", s, "s5")

    s = app("s6", "sample,tab:1,seturl:%s/token,send,x,x,saveline:2,x,savevarname:access,saveeverycheck,savevar,x,dump" % base)
    add("S6 Update it on every send adds the rule too",
        "access=t-1" in values(s) and "access<-body data.token" in field(s, "save_rules"), s, "s6")

    s = app("s7", "sample,tab:1,seturl:%s/token,send,x,x,saveevery:2,x,saveevery:2,x,dump" % base)
    add("S7 Capture on every send: rule named after the key, saved now, not twice",
        "token=t-1" in values(s) and field(s, "save_rules") == "Some([\"token<-body data.token\"])"
        and "Already captured as token" in field(s, "toasts"), s, "s7")

    s = app("s8", "sample,saveline:0,x,saveline:1,x,dump")
    add("S8 Edge: no response or the root line opens nothing", field(s, "dialog") == "none", s, "s8")

    # Dragging over the "token" line of the response body selects it, read-only.
    # Past the end of the line: ending on its last character is a pixel away
    # from leaving the closing quote out, depending on how the system draws text.
    # Five seconds after the response: its banner folds at three and moves the
    # text up a line, and a drag begun right then starts on one line and ends
    # on the next (B4 is about a drag that is under way when it would fold).
    select = "sample,tab:1,seturl:%s/token,send,x,x,x,x,drag:888:277:1200:277,x,x," % base
    s = app("s12", select + "dump:picked,rclick:940:277,x,dump")
    picked = read(os.path.join(d, "s12", "state-picked.txt"))
    add("S12 Text in the response can be selected, and stays selected on a right-click",
        field(picked, "view_selected") == '"\\"token\\": \\"t-1\\""'
        and field(s, "view_selected") == field(picked, "view_selected"), s, "s12")

    s = app("s13", "sample,tab:1,seturl:%s/token,send,x,x,click:940:295,x,key:cmd+A,x,x,dump" % base)
    add("S13 Cmd+A selects the whole response, which stays unchanged",
        "t-1" in field(s, "view_selected") and "data" in field(s, "view_selected")
        and "t-1" in field(s, "response"), s, "s13")

    s = app("s9", login + "key:cmd+S,x,x,dump")
    ws = os.path.join(d, "s9", "workspace")
    text = ""
    for root, _, files in os.walk(os.path.join(ws, "collections")):
        for f in files:
            text += read(os.path.join(root, f))
    env_file = read(os.path.join(ws, "environments.yaml"))
    add("S9 Only the rule is saved with the request; the token never reaches the workspace",
        "captures" in text and "data.token" in text and "t-1" not in text and "t-1" not in env_file, s, "s9")

    # The answer comes after another environment was chosen.
    s = app("s10", "sample,envname:Staging,tab:1,seturl:%s/slowtoken,saverule:token:data.token,send,x,envname:Local,"
                   "x,x,x,x,dump:local,envname:Staging,x,dump" % base)
    local = read(os.path.join(d, "s10", "state-local.txt"))
    add("S10 Race: the value goes to the environment the request was sent with",
        "Saved token to Staging" in field(local, "toasts") and "token=t-1" not in values(local)
        and "token=t-1" in values(s), s + local, "s10")

    # Made within the same minute: their ids start alike.
    s = app("s11", "sample,newcol,x,newcol,x,x,x,dump")
    files = glob.glob(os.path.join(d, "s11", "workspace", "collections", "*.yaml"))
    add("S11 Collections made one after another each keep their own file", len(files) == 3,
        s + "\n".join(files), "s11")
    return results


def update_server(root):
    """Serve `root` for app updates. Installers support Range requests.
    /slow/… sends slowly (a download to watch or pause), /drop/… stops
    halfway on its first request only. Requests with Range are recorded."""
    import http.server
    import threading
    import time
    import urllib.parse
    seen = {"ranges": [], "first": set()}
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            path = urllib.parse.urlparse(self.path).path
            mode = ""
            for m in ("/slow/", "/drop/"):
                if path.startswith(m):
                    mode, path = m.strip("/"), path[len(m) - 1:]
            full = os.path.join(root, path.lstrip("/"))
            if not os.path.isfile(full):
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            data = open(full, "rb").read()
            start = 0
            rng = self.headers.get("Range")
            if rng and rng.startswith("bytes="):
                with lock:
                    seen["ranges"].append(rng)
                start = int(rng[6:].split("-")[0] or 0)
                if start >= len(data):
                    self.send_response(416)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.send_response(206)
                self.send_header("Content-Range", "bytes %d-%d/%d" % (start, len(data) - 1, len(data)))
            else:
                self.send_response(200)
            body = data[start:]
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            with lock:
                first = mode == "drop" and path not in seen["first"]
                if mode == "drop":
                    seen["first"].add(path)
            try:
                if first:
                    self.wfile.write(body[: len(body) // 2])
                    self.wfile.flush()
                    self.close_connection = True
                    return
                step = 64 * 1024
                for i in range(0, len(body), step):
                    self.wfile.write(body[i:i + step])
                    if mode == "slow":
                        time.sleep(0.25)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], seen


def update_cases(tmp):
    """App updates (37.x) against a local update server: up to date, offline,
    a manifest signed with another key, download (pause, resume, a dropped
    connection resumed with Range, damaged), skip, channels, the automatic
    check at launch, restarting into the update (the app is swapped, tabs
    come back, "Updated to …" once) and waiting for a load test."""
    import hashlib
    import random
    import subprocess as sp
    import time
    import zipfile
    results = []
    d = os.path.join(tmp, "updates")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(ROOT, "target", "debug", "funnel-release" + (".exe" if os.name == "nt" else ""))
    if not os.path.exists(release):
        return [("U0 funnel-release is built (cargo build -p funnel-infrastructure --bin funnel-release)",
                 False, "", d)]
    key = os.path.join(d, "test.key")
    other_key = os.path.join(d, "other.key")
    if not os.path.exists(key):
        public = sp.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
        sp.run([release, "keygen", other_key], capture_output=True, text=True)
        open(os.path.join(d, "test.pub"), "w").write(public)
    public = open(os.path.join(d, "test.pub")).read().strip()
    base, seen = update_server(served)

    # The installer: a zip like the release one, with a marker to find later.
    def installer(name, version):
        path = os.path.join(served, name)
        rnd = random.Random(7)
        filler = bytes(rnd.getrandbits(8) for _ in range(1536 * 1024))  # doesn't compress
        with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as z:
            if sys.platform == "darwin":
                z.writestr("Funnel/Funnel.app/Contents/marker.txt", "new-" + version)
                z.writestr("Funnel/Funnel.app/Contents/filler.bin", filler)
            else:
                exe = "funnel.exe" if os.name == "nt" else "funnel"
                z.writestr("Funnel/" + exe, "new-" + version + filler.hex()[:64])
                z.writestr("Funnel/filler.bin", filler)
            z.writestr("Funnel/Read me first.txt", "hello")
        return path

    def manifest(file, version, asset_url, channel="stable", signer=key, sha=None, notes="- Faster import\n- Fixed a freeze"):
        zip_path = os.path.join(served, asset_url.rsplit("/", 1)[-1])
        data = open(zip_path, "rb").read()
        if sys.platform == "darwin":
            platform_key = "macos-arm64" if os.uname().machine == "arm64" else "macos-x64"
        else:
            platform_key = "windows-x64" if os.name == "nt" else "linux-x64"
        m = {"version": version, "channel": channel, "date": time.strftime("%Y-%m-%d"), "notes": notes,
             "platforms": {platform_key: {"url": asset_url, "sha256": sha or hashlib.sha256(data).hexdigest(),
                                          "size": len(data)}}}
        folder = os.path.join(served, os.path.dirname(file))
        os.makedirs(folder, exist_ok=True)
        out = os.path.join(served, file)
        with open(out, "w") as f:
            json.dump(m, f)
        sp.run([release, "sign", out, signer], check=True)

    installer("funnel-9.9.9.zip", "9.9.9")
    installer("funnel-9.9.9-beta.1.zip", "9.9.9-beta.1")
    manifest("old/latest.json", "0.0.1", base + "/funnel-9.9.9.zip")
    manifest("new/latest.json", "9.9.9", base + "/funnel-9.9.9.zip")
    manifest("m-slow/latest.json", "9.9.9", base + "/slow/funnel-9.9.9.zip")
    manifest("m-drop/latest.json", "9.9.9", base + "/drop/funnel-9.9.9.zip")
    manifest("damaged/latest.json", "9.9.9", base + "/funnel-9.9.9.zip", sha="00" * 32)
    manifest("forged/latest.json", "9.9.9", base + "/funnel-9.9.9.zip", signer=other_key)
    manifest("beta/latest.json", "0.0.1", base + "/funnel-9.9.9.zip")
    manifest("beta/latest-beta.json", "9.9.9-beta.1", base + "/funnel-9.9.9-beta.1.zip", channel="beta")
    # Beta reads Stable too: a stable release newer than the last beta wins.
    manifest("beta-old/latest.json", "9.9.9", base + "/funnel-9.9.9.zip")
    manifest("beta-old/latest-beta.json", "9.9.8-beta.1", base + "/funnel-9.9.9-beta.1.zip", channel="beta")
    # Only a beta manifest is there.
    manifest("beta-only/latest-beta.json", "9.9.9-beta.1", base + "/funnel-9.9.9-beta.1.zip", channel="beta")
    # Both older than this build.
    manifest("beta-none/latest.json", "0.0.1", base + "/funnel-9.9.9.zip")
    manifest("beta-none/latest-beta.json", "0.0.1-beta.1", base + "/funnel-9.9.9-beta.1.zip", channel="beta")

    def env(folder, **extra):
        e = {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public,
             "FUNNEL_UPDATE_NO_RELAUNCH": "1"}
        e.update(extra)
        return e

    def app(home, script, folder="new", **extra):
        return run_app(os.path.join(d, home), script, env=env(folder, **extra), timeout=90)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def state(s):
        return field(s, "update_state")

    s = app("u1", "about,checkupdate,updatewait,x,dump", folder="old")
    add("U1 Up to date: the card says so and the check time is kept",
        state(s).startswith("UpToDate") and "checked:true" in field(s, "update_settings"), s, "u1")

    s = run_app(os.path.join(d, "u2"), "about,checkupdate,updatewait,x,dump",
                env={"FUNNEL_UPDATE_URL": "http://127.0.0.1:9/", "FUNNEL_UPDATE_PUBKEY": public})
    add("U2 Offline is silent: no error toast, the card offers Try again",
        state(s).startswith("Offline") and field(s, "toasts") in ("", "[]"), s, "u2")

    s = app("u3", "about,checkupdate,updatewait,x,dump", folder="forged")
    add("U3 A manifest signed with another key is ignored",
        not state(s).startswith(("Ready", "Downloading", "Available")) and field(s, "update_release") == "None",
        s, "u3")

    s = app("u4", "about,checkupdate,updatewait,x,dump")
    staged = os.path.join(d, "u4", "updates", "staged.json")
    add("U4 A newer version downloads in the background, is checked and staged",
        state(s) == 'Ready { version: "9.9.9" }' and os.path.exists(staged), s, "u4")
    s = run_app(os.path.join(d, "u4"), "x,dump", env={"FUNNEL_UPDATE_URL": "http://127.0.0.1:9/",
                                                       "FUNNEL_UPDATE_PUBKEY": public})
    add("U5 Edge: started offline, a staged update is still ready", state(s) == 'Ready { version: "9.9.9" }',
        s, "u4")

    seen["ranges"].clear()
    s = app("u6", "about,checkupdate,x,x,dump:dl,pauseupdate,x,dump:paused,resumeupdate,updatewait,x,dump", folder="m-slow")
    dl = read(os.path.join(d, "u6", "state-dl.txt"))
    paused = read(os.path.join(d, "u6", "state-paused.txt"))
    add("U6 While downloading, the card shows progress", state(dl).startswith("Downloading"), dl, "u6")
    add("U7 Pause stops the download where it is", state(paused).startswith("Paused") and "done: 0," not in paused,
        paused, "u6")
    add("U8 Resume continues with a Range request and finishes",
        state(s) == 'Ready { version: "9.9.9" }' and any(r != "bytes=0-" for r in seen["ranges"]), s, "u6")

    s = app("u23", "about,checkupdate,x,x,pauseupdate,resumeupdate,updatewait,x,dump", folder="m-slow")
    add("U23 Race: Pause then Resume at once still gives a whole, checked download",
        state(s) == 'Ready { version: "9.9.9" }', s, "u23")

    seen["ranges"].clear()
    s = app("u9", "about,checkupdate,updatewait,x,dump:failed,resumeupdate,updatewait,x,dump", folder="m-drop")
    failed = read(os.path.join(d, "u9", "state-failed.txt"))
    add("U9 Negative: a dropped connection fails with what was downloaded kept",
        "Failed" in state(failed) and "Network" in state(failed) and "done: 0," not in state(failed), failed, "u9")
    add("U10 Try again resumes from there and finishes",
        state(s) == 'Ready { version: "9.9.9" }' and len(seen["ranges"]) >= 1, s, "u9")

    s = app("u11", "about,checkupdate,updatewait,x,dump", folder="damaged")
    leftovers = [f for f in os.listdir(os.path.join(d, "u11", "updates")) if f.endswith(".part")] \
        if os.path.isdir(os.path.join(d, "u11", "updates")) else []
    add("U11 Negative: a damaged download is removed and says so",
        "Damaged" in state(s) and not leftovers, s, "u11")

    s = app("u12", "about,autodownload:off,x,checkupdate,updatewait,x,dump")
    add("U12 With background download off, the version is offered but not downloaded",
        state(s) == 'Available { version: "9.9.9" }' and "auto_download:false" in field(s, "update_settings"), s, "u12")
    s = app("u12", "about,checkupdate,updatewait,x,skipupdate,x,dump:skipped,checkupdate,updatewait,x,dump")
    skipped = read(os.path.join(d, "u12", "state-skipped.txt"))
    add("U13 Skip this version: it isn't offered again",
        'skipped:Some("9.9.9")' in field(skipped, "update_settings") and state(s).startswith("UpToDate"), s, "u12")

    s = app("u14", "about,updatechannel:beta,x,updatewait,x,dump", folder="beta")
    add("U14 Beta reads latest-beta.json and gets the beta",
        state(s) == 'Ready { version: "9.9.9-beta.1" }' and "channel:Beta" in field(s, "update_settings"), s, "u14")

    s = app("u14b", "about,updatechannel:beta,x,updatewait,x,dump", folder="beta-old")
    add("U14b Beta also gets a Stable release newer than the last beta, and About lists both",
        state(s) == 'Ready { version: "9.9.9" }'
        and field(s, "update_latest") == 'stable:Some("9.9.9") beta:Some("9.9.8-beta.1")', s, "u14b")
    s = app("u14c", "about,updatechannel:beta,x,updatewait,x,dump", folder="beta-only")
    add("U14c Edge: with no Stable manifest, Beta still gets the beta (and only Beta is listed)",
        state(s) == 'Ready { version: "9.9.9-beta.1" }'
        and field(s, "update_latest") == 'stable:None beta:Some("9.9.9-beta.1")', s, "u14c")
    s = app("u14e", "about,checkupdate,updatewait,x,dump", folder="beta")
    add("U14e On Stable, the newest beta is listed but not offered",
        state(s).startswith("UpToDate") and "channel:Stable" in field(s, "update_settings")
        and field(s, "update_latest") == 'stable:Some("0.0.1") beta:Some("9.9.9-beta.1")', s, "u14e")
    s = app("u14d", "about,updatechannel:beta,x,updatewait,x,dump", folder="beta-none")
    add("U14d Negative: nothing newer on either channel is up to date",
        state(s).startswith("UpToDate"), s, "u14d")

    # A beta build on the Stable channel: the older Stable is offered, never
    # downloaded by itself, and only with Download; Beta again drops it.
    beta_build = {"FUNNEL_VERSION": "9.9.10-beta.1"}
    s = app("u14f", "about,checkupdate,updatewait,x,dump", **beta_build)
    add("U14f A beta on Stable is offered Stable 9.9.9 to go back, without downloading it",
        state(s) == 'Available { version: "9.9.9" }', s, "u14f")
    s = app("u14g", "about,checkupdate,updatewait,x,resumeupdate,updatewait,x,dump", **beta_build)
    add("U14g Download stages the Stable version to go back to",
        state(s) == 'Ready { version: "9.9.9" }', s, "u14g")
    s = app("u14h", "about,checkupdate,updatewait,x,resumeupdate,updatewait,x,updatechannel:beta,x,updatewait,x,dump",
            **beta_build)
    add("U14h Back on Beta, the staged Stable is dropped",
        state(s).startswith("UpToDate") and not os.path.exists(os.path.join(d, "u14h", "updates", "staged.json")),
        s, "u14h")
    s = app("u14i", "about,updatechannel:beta,x,updatewait,x,dump", folder="beta-old", **beta_build)
    add("U14i Negative: on Beta, an older Stable is never offered", state(s).startswith("UpToDate"), s, "u14i")

    s = app("u15", "x,x,x,x,x,updatewait,x,dump")
    add("U15 Checks by itself shortly after launch", state(s) == 'Ready { version: "9.9.9" }', s, "u15")

    s = app("u16", "about,copyversion,x,dump")
    add("U16 Copy version info", "Version info copied" in field(s, "toasts") and field(s, "section") == "Settings",
        s, "u16")

    # Restart into the update: a stand-in for the installed app is swapped.
    target_dir = os.path.join(d, "installed")
    os.makedirs(target_dir, exist_ok=True)
    if sys.platform == "darwin":
        target = os.path.join(target_dir, "Funnel.app")
        os.makedirs(os.path.join(target, "Contents"), exist_ok=True)
        open(os.path.join(target, "Contents", "marker.txt"), "w").write("old")
        marker = os.path.join(target, "Contents", "marker.txt")
    else:
        target = os.path.join(target_dir, "funnel.exe" if os.name == "nt" else "funnel")
        open(target, "w").write("old")
        marker = target
    app("u17", "sample,tab:1,checkupdate,updatewait,x,dump:before,restartupdate,x,x,x,dump", FUNNEL_UPDATE_TARGET=target)
    before = read(os.path.join(d, "u17", "state-before.txt"))
    for _ in range(50):
        if open(marker).read().startswith("new-"):
            break
        time.sleep(0.2)
    settings = json.load(open(os.path.join(d, "u17", "settings.json")))
    add("U17 Restart now: Funnel quits and the installer swaps in the new app",
        open(marker).read().startswith("new-9.9.9") and settings.get("update_installing") == "9.9.9"
        and os.path.exists(os.path.join(d, "u17", "session.json")), before, "u17")
    s = app("u17", "x,dump", folder="old", FUNNEL_VERSION="9.9.9")
    add("U18 After the restart: \"Updated to\" once, tabs come back",
        "Updated to Funnel 9.9.9" in field(s, "toasts") and field(s, "tabs") == field(before, "tabs")
        # session.json stays: with "reopen tabs" on, quitting writes it again.
        and "installing:None" in field(s, "update_settings"), s, "u17")
    s = app("u17", "x,dump", folder="old", FUNNEL_VERSION="9.9.9")
    add("U19 Edge: the toast shows only once", "Updated to" not in field(s, "toasts"), s, "u17")

    # The swap failed (still the old version): say so instead of "Updated".
    home = os.path.join(d, "u20")
    run_app(home, "x,dump", env=env("old"))
    cfg = json.load(open(os.path.join(home, "settings.json")))
    cfg["update_installing"] = "9.9.9"
    json.dump(cfg, open(os.path.join(home, "settings.json"), "w"))
    s = app("u20", "x,dump", folder="old")
    add("U20 Negative: if the update didn't finish, Funnel says the old version still works",
        "didn't finish" in field(s, "toasts") and "Updated to" not in field(s, "toasts"), s, "u20")

    if sys.platform == "darwin":
        # An unmoved download runs from a read-only copy: asks to move it, doesn't quit.
        copy = os.path.join(d, "AppTranslocation", "x", "d", "Funnel.app")
        os.makedirs(os.path.join(copy, "Contents"), exist_ok=True)
        s = app("u24", "about,checkupdate,updatewait,x,restartupdate,x,dump", FUNNEL_UPDATE_TARGET=copy)
        add("U24 Negative: a read-only copy asks to move Funnel instead of restarting",
            "update_blocked=true" in s and "Move it to Applications" in field(s, "toasts")
            and "Ready" in field(s, "update_state") and "installing:None" in field(s, "update_settings"), s, "u24")

    if sys.platform != "darwin":
        # Windows opens a program inside a zip from a temporary folder named after it.
        folder = os.path.join(d, "Temp1_Funnel.zip", "Funnel")
        os.makedirs(folder, exist_ok=True)
        inside = os.path.join(folder, "funnel.exe" if os.name == "nt" else "funnel")
        open(inside, "w").write("old")
        s = app("u25", "about,checkupdate,updatewait,x,restartupdate,x,dump", FUNNEL_UPDATE_TARGET=inside)
        add("U25 Negative: opened inside a zip, it asks to extract Funnel instead of restarting",
            "update_blocked=true" in s and "Extract it to a folder" in field(s, "toasts")
            and "Ready" in field(s, "update_state") and "installing:None" in field(s, "update_settings"), s, "u25")

    # A load test is running: Restart when the test finishes waits for it.
    load = load_server()
    loadtest = "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -z 8s -c 1,x," % load
    target2 = target + "-2"
    if sys.platform == "darwin":
        os.makedirs(os.path.join(target2, "Contents"), exist_ok=True)
        open(os.path.join(target2, "Contents", "marker.txt"), "w").write("old")
        marker2 = os.path.join(target2, "Contents", "marker.txt")
    else:
        open(target2, "w").write("old")
        marker2 = target2
    s = app("u21", loadtest + "checkupdate,updatewait,runload,x,about,restartidle,x,dump:waiting,loadwait,x,x,x,x,dump",
            FUNNEL_UPDATE_TARGET=target2)
    waiting = read(os.path.join(d, "u21", "state-waiting.txt"))
    for _ in range(50):
        if open(marker2).read().startswith("new-"):
            break
        time.sleep(0.2)
    add("U21 With a load test running, the restart waits for it",
        "update_waiting=true" in waiting and "Ready" in state(waiting), waiting, "u21")
    add("U22 When the test finishes, Funnel restarts into the update",
        open(marker2).read().startswith("new-9.9.9"), s, "u21")
    return results


def pointer_cases(tmp):
    """Cases that need the pointer to rest on something for a few seconds:
    run one at a time, so no other app window takes the mouse meanwhile."""
    home = os.path.join(tmp, "64")
    # The row's ⋯ menu must stay open while the pointer moves into it.
    s = run_app(home, "sample,env,x,hover:1100:308,x,click:1238:308,x,hover:1180:340,hover:1096:365,x,"
                      "click:1096:365,x,confirm,x,dump")
    results = [("64 Delete a variable from its row menu",
                field(s, "variables") == '["host", "api", "token"]', s, home)]
    # The pointer on a request inside an open folder lines that folder up.
    home = os.path.join(tmp, "72")
    s = run_app(home, "sample,x,hover:200:236,x,dump")
    results.append(("72 Hovering inside an open folder draws its indent guide",
                    field(s, "tree_guide") == 'Some("Public API")', s, home))
    # A JSON object pasted into an empty key cell becomes rows.
    home = os.path.join(tmp, "70")
    s = run_app(home, "sample,tab:0,kvjson:off,x,click:394:243,x,click:448:243,x,pastetext:%s,x,x,dump"
                % fx("metadata.json"))
    results.append(("70 Paste a JSON object into the metadata table",
                    field(s, "kv_rows").count("=") == 4, s, home))
    # A cURL command (Postman's code snippet) pasted into the URL fills the request.
    home = os.path.join(tmp, "71")
    s = run_app(home, "sample,tab:1,click:741:117,x,pastetext:%s,x,x,dump" % fx("postman-curl.txt"))
    results.append(("71 Paste a cURL command into the URL: method, headers, body",
                    "req=POST https://api.example.com:5556/gateway/apiBRIFAST/1.0/report/transactions | "
                    "H: Authorization=; Cookie=session=abc; X-Teller-Id=0000001; X-Channel-Id=TEST | body: Json" in s
                    and "Filled in from the cURL command" in field(s, "toasts"), s, home))
    return results


def git_edge_cases(tmp):
    """Git when things go wrong: one repository, one step after another."""
    results = []
    home = os.path.join(tmp, "G")
    s = run_app(home, "sample,git,x,gitconnect,x,gitconfirm,gitwait,dump,gitwho,gitwait,x")
    results.append(("G1 Git connect without a remote: local repository, push hidden",
                    "git_repo=true" in s and "git_remote=None" in s, s, home))
    s = run_app(home, "git,gitwait,x,gitmsg:,gitcommit,x,dump")
    results.append(("G2 Commit without a message is refused, nothing committed",
                    "commit message first" in field(s, "toasts") and "head=None" in s, s, home))
    s = run_app(home, "git,gitwait,x,gitmsg:First,gitcommit,gitwait,x,gitcommit,x,dump")
    results.append(("G3 Commit with nothing changed says so",
                    "Nothing to commit" in field(s, "toasts") and '("First", false)' in s, s, home))
    s = run_app(home, "git,gitwait,x,gitpush,gitwait,x,dump")
    results.append(("G4 Push without a remote explains it",
                    "no remote yet" in field(s, "toasts") and "busy=None" in s, s, home))
    s = run_app(home, "git,gitwait,x,gitbranch:has space,gitwait,x,dump")
    results.append(("G5 Invalid branch name is refused",
                    "can't be a branch name" in field(s, "toasts") and 'branch=Some("main")' in s, s, home))
    s = run_app(home, "git,gitwait,x,renamecol:Shop Backend:Shop API,x,x,x,gitrefresh,gitwait,x,dump")
    results.append(("G8 Renaming a collection is one change, not a delete and an add",
                    field(s, "git_changes").count("COL") == 1 and "Renamed from" in field(s, "git_changes")
                    and "D COL" not in field(s, "git_changes"), s, home))
    s = run_app(home, "tab:3,delete,confirm,x,x,x,gitrefresh,gitwait,x,dump")
    results.append(("G9 A deleted request shows as D with its method",
                    "D DEL Logout | Deleted" in field(s, "git_changes"), s, home))
    other = os.path.join(tmp, "G-clone")
    s = run_app(other, "git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,dump" % os.path.join(tmp, "no-such-repo.git"))
    results.append(("G6 Connecting to a repository that doesn't exist fails clearly",
                    "didn't finish" in field(s, "toasts") and "dialog=git-connect" in s, s, other))
    nogit = os.path.join(tmp, "G-nogit")
    s = run_app(nogit, "sample,git,x,dump", env={"PATH": "/nonexistent"})
    results.append(("G7 Without Git installed the Git page says so and nothing breaks",
                    "git_installed=false" in s and "tree Shop Backend" in s, s, nogit))
    ws = os.path.join(tmp, "K", "brand", "new", "folder")
    kh = os.path.join(tmp, "K-home")
    s = run_app(kh, "sample,workspace:%s,confirmws,x,dump" % ws)
    results.append(("K1 Workspace in a folder that doesn't exist yet is created",
                    ws in field(s, "workspace") and bool(glob.glob(os.path.join(ws, "collections", "*.yaml"))), s, kh))
    mac = run_app(os.path.join(tmp, "P-mac"), "x,dump", env={"FUNNEL_PLATFORM": "macos"})
    win = run_app(os.path.join(tmp, "P-win"), "x,dump", env={"FUNNEL_PLATFORM": "windows"})
    results.append(("P1 Labels follow the platform (Mac: ⌘, Windows: Ctrl, Exit, Credential Manager)",
                    field(mac, "labels").startswith("⌘K ⌫") and
                    field(win, "labels") == 'Ctrl+K Del ("Exit", "Alt+F4") Windows Credential Manager',
                    mac + win, tmp))
    return results


def proto_import_cases(tmp):
    """.proto files that import others: roots above the file, option-only
    protos that aren't around, and a folder chosen by the user."""
    base = os.path.join(tmp, "protos-src")

    def write(rel, text):
        p = os.path.join(base, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8") as f:
            f.write(text)
        return p

    write("repo/proto/common/v1/money.proto",
          'syntax = "proto3";\npackage common.v1;\nmessage Money { int64 units = 1; }\n')
    orders = write("repo/proto/orders/v1/orders.proto",
                   'syntax = "proto3";\npackage orders.v1;\nimport "common/v1/money.proto";\n'
                   'import "google/api/annotations.proto";\nimport "validate/validate.proto";\n'
                   'service Orders {\n  rpc Create (Req) returns (common.v1.Money) {\n'
                   '    option (google.api.http) = { post: "/v1/orders" body: "*" };\n  }\n}\n'
                   'message Req { string id = 1 [(validate.rules).string.min_len = 1]; common.v1.Money total = 2; }\n')
    lost = write("elsewhere/svc.proto",
                 'syntax = "proto3";\nimport "shared/types.proto";\nservice S { rpc A (shared.T) returns (shared.T); }\n')
    write("libs/shared/types.proto", 'syntax = "proto3";\npackage shared;\nmessage T { string v = 1; }\n')

    results = []
    home = os.path.join(tmp, "73")
    s = run_app(home, "importfile:%s,x,apply,x,dump" % orders)
    results.append(("73 Import a .proto whose imports start above it (google.api / validate options too)",
                    # The imported files come along, in their folders.
                    "Create" in s and {"orders.proto", "money.proto"} <= {os.path.basename(p) for p in glob.glob(
                        os.path.join(home, "workspace", "protos", "**", "*.proto"), recursive=True)},
                    s, home))
    home = os.path.join(tmp, "74")
    s = run_app(home, "importfile:%s,x,dump" % lost)
    results.append(("74 A missing import says which file and what to choose",
                    "Can't find shared/types.proto" in field(s, "dialog"),
                    s, home))
    s = run_app(home, "importfile:%s,x,protofolder:%s,x,dump" % (lost, os.path.join(base, "libs")))
    results.append(("75 Choosing the folder fixes it and is remembered on this computer",
                    "errors=[]" in field(s, "dialog") and "libs" in read(os.path.join(home, "settings.json")),
                    s, home))
    return results


def import_remove_cases(tmp):
    """Remove in the Import dialog: one source taken out (a real click on
    its Remove, from files, the pasted text or a server) before Import all."""
    results = []
    d = os.path.join(tmp, "import-remove")
    lost_dir = os.path.join(d, "src", "elsewhere")
    os.makedirs(lost_dir, exist_ok=True)
    lost = os.path.join(lost_dir, "svc.proto")
    with open(lost, "w", encoding="utf-8") as f:
        f.write('syntax = "proto3";\nimport "shared/types.proto";\nservice S { rpc A (shared.T) returns (shared.T); }\n')
    libs = os.path.join(d, "src", "libs", "shared")
    os.makedirs(libs, exist_ok=True)
    with open(os.path.join(libs, "types.proto"), "w", encoding="utf-8") as f:
        f.write('syntax = "proto3";\npackage shared;\nmessage T { string v = 1; }\n')
    three = "importfiles:%s;%s;%s,x," % (fx("broken.proto"), fx("postman.json"), fx("curl.txt"))
    first_remove = "click:905:404"  # Remove on the first of three rows
    paste_box = "click:635:266"

    def add(name, home, script, check):
        h = os.path.join(d, home)
        s = run_app(h, script)
        results.append((name, bool(check(h, s)), s, h))

    def dialog(s):
        return field(s, "dialog")

    add("I1 Remove (a real click) takes a broken .proto out, the rest imports",
        "i1", three + "dump:before," + first_remove + ",x,dump:after,apply,x,dump",
        lambda h, s: 'titles=["postman.json", "curl.txt"]' in read(os.path.join(h, "state-after.txt"))
        and "files=2" in read(os.path.join(h, "state-after.txt"))
        and "errors=[]" in read(os.path.join(h, "state-after.txt"))
        and dialog(s) == "none" and "List pets" in yaml_in(h) and "broken" not in yaml_in(h))
    add("I2 Removing a middle source takes out that one only",
        "i2", three + "removesource:1,x,dump",
        lambda h, s: 'titles=["broken.proto", "curl.txt"]' in dialog(s) and "files=2" in dialog(s))
    add("I3 Removing pasted cURL clears the paste box, the files stay",
        "i3", three + paste_box + ",pastetext:%s,x,dump:pasted,removesource:3,x,dump" % fx("curl.txt"),
        lambda h, s: "sources=4" in read(os.path.join(h, "state-pasted.txt"))
        and 'paste=""' in dialog(s) and "sources=3" in dialog(s))
    add("I4 Negative: a server that can't be reached is removed, its address stays to try again",
        "i4", "import,server:127.0.0.1:9,waitserver,x,dump:failed,removesource:0,x,dump",
        lambda h, s: "server=1" in read(os.path.join(h, "state-failed.txt"))
        and "errors=[]" not in read(os.path.join(h, "state-failed.txt"))
        and "server=0" in dialog(s) and 'address="127.0.0.1:9"' in dialog(s) and "errors=[]" in dialog(s))
    add("I5 Edge: everything removed: Import all does nothing and the dialog stays",
        "i5", "importfile:%s,x,removesource:0,x,apply,x,dump" % fx("postman.json"),
        lambda h, s: dialog(s).startswith("import sources=0 server=0 files=0") and "List pets" not in yaml_in(h))
    add("I6 Edge: a removed .proto doesn't come back when a proto folder is chosen",
        "i6", "importfiles:%s;%s,x,removesource:0,x,protofolder:%s,x,dump"
        % (lost, fx("postman.json"), os.path.join(d, "src", "libs")),
        lambda h, s: 'titles=["postman.json"]' in dialog(s) and "files=1" in dialog(s))
    add("I7 Edge: all .proto files are one row, Remove takes every one of them",
        "i7", "importfiles:%s;%s;%s,x,removesource:0,x,dump" % (fx("broken.proto"), fx("orders.proto"), fx("postman.json")),
        lambda h, s: 'titles=["postman.json"]' in dialog(s) and "files=1" in dialog(s))
    add("I8 Edge: a Remove for a row that isn't there changes nothing",
        "i8", three + "removesource:9,x,dump",
        lambda h, s: "sources=3" in dialog(s) and "files=3" in dialog(s))
    add("I9 Remove the only good file: Import all then has nothing to import",
        "i9", three + "removesource:1,removesource:1,x,apply,x,dump",
        lambda h, s: 'titles=["broken.proto"]' in dialog(s) and "List pets" not in yaml_in(h))
    add("I10 After a Remove, a file dropped in again shows up again",
        "i10", three + "removesource:1,x,importfile:%s,x,dump" % fx("postman.json"),
        lambda h, s: "postman.json" in dialog(s))
    return results


def capture_server():
    """A local server that answers 200 and keeps every request it got:
    (method, path, body) — to prove what was (or wasn't) sent."""
    import threading
    got = []

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            n = int(self.headers.get("Content-Length") or 0)
            got.append((self.command, self.path, self.rfile.read(n) if n else b""))
            body = b'{"ok":true}'
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_POST = do_GET
        do_PUT = do_GET

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], got


def safety_cases(tmp):
    """Audit fixes: a shared collection or load test can't send a file from
    outside the workspace, History hides typed-in passwords and stays short,
    run logs keep lines a newer version wrote, and error limits read as typed."""
    results = []
    d = os.path.join(tmp, "safety")
    base, got = capture_server()
    load_base = load_server()
    secret_dir = os.path.join(d, "secrets")
    os.makedirs(secret_dir, exist_ok=True)
    secret = os.path.join(secret_dir, "id_rsa")
    with open(secret, "w") as f:
        f.write("TOP-SECRET-KEY")
    rows = os.path.join(secret_dir, "rows.csv")
    with open(rows, "w") as f:
        f.write("user\nSECRETROW\n")

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def sent(text):
        return any(text.encode() in b or text in p for _, p, b in got)

    def yaml_files(home, sub="collections"):
        return glob.glob(os.path.join(d, home, "workspace", sub, "**", "*.yaml"), recursive=True)

    def rewrite(files, old, new):
        n = 0
        for f in files:
            t = read(f)
            if old in t:
                open(f, "w", encoding="utf-8", newline="").write(t.replace(old, new))
                n += 1
        return n

    def upload_home(home):
        """A request uploading workspace/files/note.txt to the capture server."""
        ws_file = os.path.join(d, home, "workspace", "files", "note.txt")
        os.makedirs(os.path.dirname(ws_file), exist_ok=True)
        with open(ws_file, "w") as f:
            f.write("INSIDE-OK-%s" % home)
        return run_app(os.path.join(d, home), "sample,tab:1,seturl:%s/up/%s,multipart:%s,x,send,x,dump"
                       % (base, home, ws_file))

    # S1 positive control: a file inside the workspace uploads, saved relative.
    s = upload_home("s1")
    add("S1 An upload inside the workspace is sent and saved as a relative path",
        sent("INSIDE-OK-s1") and rewrite(yaml_files("s1"), "files/note.txt", "files/note.txt") == 1, s, "s1")
    # S2 a teammate's commit points the upload at /…/secrets/id_rsa.
    upload_home("s2")
    n = rewrite(yaml_files("s2"), "files/note.txt", secret)
    s = run_app(os.path.join(d, "s2"), "tab:1,x,send,x,dump")
    no_file = 'Choose a file for "file" in Body › Multipart'
    add("S2 Negative: an absolute upload path from the YAML is not read or sent; the request says to choose a file",
        n == 1 and sum(1 for _, p, _ in got if p == "/up/s2") == 1 and not sent("TOP-SECRET-KEY")
        and no_file in field(s, "error"), s, "s2")
    # S3 …or climbs out of the workspace with ../
    upload_home("s3")
    rel = os.path.relpath(secret, os.path.join(d, "s3", "workspace"))
    n = rewrite(yaml_files("s3"), "files/note.txt", rel)
    s = run_app(os.path.join(d, "s3"), "tab:1,x,send,x,dump")
    add("S3 Negative: an upload path with ../ from the YAML is not read or sent",
        n == 1 and ".." in rel and sum(1 for _, p, _ in got if p == "/up/s3") == 1 and not sent("TOP-SECRET-KEY")
        and no_file in field(s, "error"), s, "s3")
    # S4 this computer's own pick outside the workspace still works after a restart.
    h = os.path.join(d, "s4")
    run_app(h, "sample,tab:1,seturl:%s/up/s4,multipart:%s,x,x,dump" % (base, secret))
    s = run_app(h, "tab:1,x,send,x,dump")
    yaml = "".join(read(f) for f in yaml_files("s4"))
    add("S4 Edge: a file picked on this computer outside the workspace still uploads after restart",
        sent("TOP-SECRET-KEY") and secret not in yaml and "secrets" in read(os.path.join(h, "local-paths.json")),
        s, "s4")
    got.clear()

    # Load test data files.
    def data_home(home, data_path):
        return run_app(os.path.join(d, home), "sample,tab:1,seturl:%s/user/{{user}},x,newload:1,close,"
                       "loadcmd:oha -n 4 -c 1 --data-file %s,x,dump" % (base, data_path))

    ws_rows = lambda home: os.path.join(d, home, "workspace", "data", "users.csv")

    def make_rows(home, name):
        os.makedirs(os.path.dirname(ws_rows(home)), exist_ok=True)
        with open(ws_rows(home), "w") as f:
            f.write("user\n%s\n" % name)

    # S5 positive control: a data file inside the workspace is read and saved relative.
    make_rows("s5", "INSIDEROW")
    data_home("s5", ws_rows("s5"))
    s = run_app(os.path.join(d, "s5"), "tests,x,runload,loadwait,x,dump")
    yaml = "".join(read(f) for f in yaml_files("s5", "tests"))
    add("S5 A data file inside the workspace is used and saved relative",
        sent("/user/INSIDEROW") and "data_file: data/users.csv" in yaml, s, "s5")
    # S6 a teammate's commit points data_file at an absolute path.
    make_rows("s6", "OKROW")
    data_home("s6", ws_rows("s6"))
    n = rewrite(yaml_files("s6", "tests"), "data/users.csv", rows)
    s = run_app(os.path.join(d, "s6"), "tests,x,runload,loadwait,x,dump")
    add("S6 Negative: an absolute data_file from the YAML is never read",
        n == 1 and not sent("SECRETROW") and "data_file=None" in field(s, "load_config"), s, "s6")
    # S7 …or with ../
    make_rows("s7", "OKROW")
    data_home("s7", ws_rows("s7"))
    n = rewrite(yaml_files("s7", "tests"), "data/users.csv",
                os.path.relpath(rows, os.path.join(d, "s7", "workspace")))
    s = run_app(os.path.join(d, "s7"), "tests,x,runload,loadwait,x,dump")
    add("S7 Negative: a data_file with ../ from the YAML is never read",
        n == 1 and not sent("SECRETROW") and "data_file=None" in field(s, "load_config"), s, "s7")
    # S8 this computer's own outside data file: kept locally, works after a restart.
    data_home("s8", rows)
    s = run_app(os.path.join(d, "s8"), "tests,x,runload,loadwait,x,dump")
    yaml = "".join(read(f) for f in yaml_files("s8", "tests"))
    add("S8 Edge: a data file picked on this computer outside the workspace works after restart, not in the YAML",
        sent("/user/SECRETROW") and rows not in yaml and "rows.csv" in read(os.path.join(d, "s8", "load-local-paths.json")),
        s, "s8")

    # A pasted command names the data file as a shell would: in quotes, or
    # with its space escaped. Windows backslashes stay what they are.
    def spaced_rows(home, name):
        p = os.path.join(d, home, "workspace", "my data", "users.csv")
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write("user\n%s\n" % name)
        return p
    # S8b a quoted path with a space
    p = spaced_rows("s8b", "QUOTEDROW")
    data_home("s8b", '"%s"' % p)
    s = run_app(os.path.join(d, "s8b"), "tests,x,runload,loadwait,x,dump")
    yaml = "".join(read(f) for f in yaml_files("s8b", "tests"))
    add("S8b Edge: a pasted data file in quotes with a space (Windows backslashes) is read and saved relative",
        sent("/user/QUOTEDROW") and "my data/users.csv" in yaml and p not in yaml, s, "s8b")
    # S8c the same path with its space escaped (\ ), not quoted
    p = spaced_rows("s8c", "ESCAPEDROW")
    data_home("s8c", p.replace(" ", "\\ "))
    s = run_app(os.path.join(d, "s8c"), "tests,x,runload,loadwait,x,dump")
    yaml = "".join(read(f) for f in yaml_files("s8c", "tests"))
    add("S8c Edge: a pasted data file with an escaped space is read and saved relative",
        sent("/user/ESCAPEDROW") and "my data/users.csv" in yaml, s, "s8c")
    got.clear()

    # S9 History hides a typed-in password (the server still gets it).
    curl = os.path.join(d, "login.txt")
    with open(curl, "w") as f:
        f.write("curl -X POST %s/login -H 'Content-Type: application/json' "
                "-d '{\"user\":\"ana\",\"password\":\"hunter2\",\"client_secret\":\"s3cr3t\"}'" % base)
    h = os.path.join(d, "s9")
    s = run_app(h, "sample,pastefile:%s,x,send,x,dump" % curl)
    hist = read(os.path.join(h, "history.jsonl"))
    add("S9 History hides a password typed into the body; the server still gets it",
        sent("hunter2") and "ana" in hist and "hunter2" not in hist and "s3cr3t" not in hist, s + "\n" + hist[-400:], "s9")
    # S10 a big History file is cut to what the list shows, newest kept.
    h = os.path.join(d, "s10")
    os.makedirs(h, exist_ok=True)
    import datetime
    import uuid
    now = datetime.datetime.now(datetime.timezone.utc)
    with open(os.path.join(h, "history.jsonl"), "w") as f:
        for i in range(620):
            at = (now - datetime.timedelta(minutes=620 - i)).strftime("%Y-%m-%dT%H:%M:%SZ")
            f.write(json.dumps({"id": str(uuid.uuid4()), "at": at, "name": "req %d" % i, "protocol": "Http",
                                "badge": "GET", "sent": {"target": "GET https://x", "headers": [], "body": ""},
                                "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}) + "\n")
    s = run_app(h, "x,dump")
    lines = read(os.path.join(h, "history.jsonl")).splitlines()
    add("S10 Edge: a History file with 620 recent entries is cut to the newest 500 on start",
        len(lines) == 500 and '"req 619"' in lines[-1] and '"req 119"' not in "".join(lines)
        and field(s, "history").startswith("500"), s, "s10")

    # S11 a load run log line from a newer version survives the next run.
    h = os.path.join(d, "s11")
    os.makedirs(h, exist_ok=True)
    newer = '{"id":"0190a000-0000-7000-8000-000000000001","from":"a newer beta","stop":{"iterations":3}}'
    with open(os.path.join(h, "load_runs.jsonl"), "w") as f:
        f.write(newer + "\n")
    s = run_app(h, "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -n 20 -c 2,x,runload,loadwait,x,dump"
                % load_base)
    log = read(os.path.join(h, "load_runs.jsonl"))
    add("S11 Edge: a load run line this version can't read is kept after a new run",
        "a newer beta" in log and len(log.splitlines()) == 2 and "count=20" in field(s, "load_runs"), s + "\n" + log[:300],
        "s11")
    # S12 the same for functional test runs.
    h = os.path.join(d, "s12")
    os.makedirs(h, exist_ok=True)
    with open(os.path.join(h, "test_runs.jsonl"), "w") as f:
        f.write(newer + "\n")
    s = run_app(h, "sample,tab:1,seturl:%s/users/1,x,addtest:1,runtest,x,x,x,dump" % base)
    log = read(os.path.join(h, "test_runs.jsonl"))
    add("S12 Edge: a test run line this version can't read is kept after a new run",
        "a newer beta" in log and len(log.splitlines()) == 2, s + "\n" + log[:300], "s12")

    # Error limits read as typed.
    def limits_home(home, limits, tail="x,dump"):
        out = os.path.join(d, home + "-out")
        os.makedirs(out, exist_ok=True)
        return run_app(os.path.join(d, home), "sample,tab:1,seturl:%s/users/1,x,newload:1,close,"
                       "loadcmd:oha -n 100 -c 4,x,loadlimits:%s,x,%s" % (load_base, limits, tail),
                       env={"FUNNEL_REPORT_DIR": out})

    s = limits_home("s13", "3000:-:2000:3.96")
    add("S13 Pass if shows an error limit of 3.96% as 3.96%, not 4%",
        'pass_if="avg < 3000 ms · p99 < 2000 ms · errors ≤ 3.96%"' in field(s, "load_config"), s, "s13")
    s = limits_home("s14", "-:-:-:0.5")
    add("S14 Edge: 0.5% reads 0.5%",
        'pass_if="errors ≤ 0.5%"' in field(s, "load_config"), s, "s14")
    s = limits_home("s15", "-:-:-:0")
    add("S15 Edge: 0% reads 0%", 'pass_if="errors ≤ 0%"' in field(s, "load_config"), s, "s15")
    s = limits_home("s16", "-:-:-:-")
    add("S16 Edge: no limits: Pass if is empty", 'pass_if=""' in field(s, "load_config"), s, "s16")
    s = limits_home("s17", "-:-:-:4", "runload,loadwait,x,dump")
    add("S17 Edge: 4% errors against exactly 4% passes",
        "Passed" in field(s, "load_runs"), s, "s17")
    s = limits_home("s18", "-:-:-:3.96", "runload,loadwait,x,exportreport:json,x,x,dump")
    reports = sorted(glob.glob(os.path.join(d, "s18-out", "*.json")))
    reason = json.loads(read(reports[-1])).get("reason", "") if reports else ""
    add("S18 Negative: 4% errors against 3.96% fails, reads 4.00% > 3.96%, and the report's reason says the 3.96% limit",
        "Failed · errors 4.00% > 3.96%" in field(s, "load_runs")
        and reason.startswith("Errors were 4.00%, above the 3.96% limit."), s + "\nreason: " + reason, "s18")
    s = limits_home("s19", "-:-:-:3.999", "runload,loadwait,x,dump")
    add("S19 Edge: a limit typed with 3 decimals reads 3.999% and 4% errors fail as 4.000% > 3.999%",
        "Failed · errors 4.000% > 3.999%" in field(s, "load_runs")
        and 'pass_if="errors ≤ 3.999%"' in field(s, "load_config"), s, "s19")
    s = limits_home("s20", "-:-:-:1", "runload,loadwait,x,dump")
    add("S20 Negative: 4% against 1% stays short: errors 4% > 1%",
        "Failed · errors 4% > 1%" in field(s, "load_runs"), s, "s20")
    return results


def deep_cases(tmp, platform=None):
    """Second round: flows across features, messy input, names and paths."""
    base = edge_server()
    tag = "D" if not platform else "V"
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    fixtures = os.path.join(tmp, "deep-fixtures-" + tag)
    os.makedirs(fixtures, exist_ok=True)

    def fixture(name, text, newline="\n"):
        p = os.path.join(fixtures, name)
        with open(p, "w", newline=newline, encoding="utf-8") as f:
            f.write(text)
        return p

    curl_rich = fixture("curl-rich.txt",
                        "curl -X PUT '%s/put' -u alice:s3cret -H 'X-A: 1' -H 'X-B: 2' --data-raw '{\"a\":1}' --compressed -k\n" % base)
    curl_form = fixture("curl-form.txt", "curl -F 'name=bo' -F 'avatar=@/tmp/me.png' %s/upload\n" % base)
    dotenv = fixture("messy.env", "# team values\r\nexport API_URL=%s\r\nQUOTED=\"a b\"\r\nINLINE=val # note\r\n=orphan\r\nDB_PASSWORD=p\r\n" % base,
                     newline="")
    users = fixture("users.csv", "user\nana\nbo\n")
    ws = os.path.join(tmp, "Mi Workspace Ü " + tag, "api")
    long_name = "Very long collection name " * 8
    cases = [
        ("01 Test: a value captured in step 1 is used by step 2",
         "sample,tab:1,seturl:%s/token,tab:2,seturl:%s/me,x,newtest,close,addtest:1,addtest:2,capture:0:token:data.token,x,runtest,x,x,x,dump" % (base, base),
         lambda h, s: "all passed" in field(s, "runs") and "1#1 Passed 200" in field(s, "run_cases")),
        ("02 Test: without the capture step 2 fails with what came back",
         "sample,tab:1,seturl:%s/token,tab:2,seturl:%s/me,x,newtest,close,addtest:1,addtest:2,x,runtest,x,x,x,dump" % (base, base),
         lambda h, s: "1#1 Failed 401" in field(s, "run_cases")),
        ("03 Test: 3 iterations run every step 3 times",
         "sample,tab:1,seturl:%s/ok,x,newtest,close,addtest:1,iterations:3,x,runtest,x,x,x,dump" % base,
         lambda h, s: field(s, "run_cases").count("Passed") == 3),
        ("04 Test: an impossible response-time check fails",
         "sample,tab:1,seturl:%s/slow,timeout:10,x,newtest,close,addtest:1,asserttime:1,x,runtest,x,x,x,x,x,x,x,dump" % base,
         lambda h, s: "Failed" in field(s, "run_cases")),
        ("05 cURL: -X, -u, several -H, --data-raw; flags that change nothing are ignored",
         "pastefile:%s,x,dump" % curl_rich,
         lambda h, s: field(s, "req").startswith("PUT %s/put" % base) and "X-A=1; X-B=2" in field(s, "req")
         and '"a": 1' in field(s, "req") and 'username: "alice"' in field(s, "req")),
        ("06 cURL: -F fields and files become multipart",
         "pastefile:%s,x,dump" % curl_form,
         lambda h, s: "Multipart" in field(s, "req") and "name=bo" in field(s, "req") and "avatar=@" in field(s, "req")),
        ("07 .env from Windows (CRLF), quotes, inline comments, bad lines",
         "sample,dotenvfile:%s,x,dump" % dotenv,
         lambda h, s: "QUOTED=a b" in field(s, "variables_values") and "INLINE=val'" not in field(s, "variables_values")
         and "INLINE=val\"" in field(s, "variables_values") + '"' and '"="' not in field(s, "variables_values")
         and "API_URL=%s" % base in field(s, "variables_values")),
        ("08 History never shows a secret",
         "sample,tab:2,seturl:%s/ok,x,send,x,x,dump" % base,
         # The whole Authorization value is hidden, like in reports (d9c0ce9).
         lambda h, s: "staging-token-3f1a" not in field(s, "history_sent")
         and '("Authorization", "••••")' in field(s, "history_sent")),
        ("09 Load test keeps to the rate limit",
         "sample,tab:1,seturl:%s/ok,x,newload:1,close,loadcmd:oha -z 3s -c 8 -q 40,x,runload,loadwait,x,dump" % base,
         lambda h, s: 100 <= int((re.search(r"count=(\d+)", field(s, "load_runs")) or [0, 0])[1]) <= 140),
        ("10 Load test with ramp-up finishes",
         "sample,tab:1,seturl:%s/ok,x,newload:1,close,loadcmd:oha -z 3s -c 6 --concurrency-start 1 --concurrency-step-duration 2s,x,runload,loadwait,x,dump" % base,
         lambda h, s: "Passed" in field(s, "load_runs")),
        ("11 Load test sends one data-file row per call",
         "sample,tab:1,seturl:%s/user/{{user}},x,newload:1,close,loadcmd:oha -n 40 -c 4 --data-file %s,x,runload,loadwait,x,dump" % (base, users),
         lambda h, s: "count=40 failed=0" in field(s, "load_runs")),
        ("12 Unicode and emoji names survive a restart",
         "sample,tab:1,renamereq:Bayar 💳 tagihan,renamecol:Shop Backend:日本 API,x,x,x,dump",
         lambda h, s: "Bayar 💳 tagihan" in s and "日本 API" in s and yaml_in(h).count("Bayar") == 1),
        ("13 A very long collection name makes a short file name",
         "sample,renamecol:Shop Backend:%s,x,x,x,dump" % long_name.strip(),
         lambda h, s: all(len(os.path.basename(p)) <= 60 for p in glob.glob(os.path.join(h, "workspace", "collections", "*.yaml")))
         and bool(glob.glob(os.path.join(h, "workspace", "collections", "*.yaml")))),
        ("14 Workspace path with spaces and Ü", "sample,workspace:%s,confirmws,x,dump" % ws,
         lambda h, s: ws in field(s, "workspace") and bool(glob.glob(os.path.join(ws, "collections", "*.yaml")))),
        ("15 Delete a folder with requests, then Undo brings them all back",
         "sample,deletefolder,confirm,x,undo,x,dump",
         lambda h, s: collection_line(s).count('"') == 10),
        ("16 Switching environment with none left", "sample,deleteallenvs,x,key:cmd+E,x,dump",
         lambda h, s: "No environments yet" in field(s, "toasts")),
    ]
    results = []

    def run(case):
        name, script, check = case
        home = os.path.join(tmp, "%s%s" % (tag, name.split()[0]))
        state = run_app(home, script, env=env)
        try:
            ok = bool(state) and bool(check(home, state))
        except (OSError, ValueError, TypeError, IndexError):
            ok = False
        return ("%s%s" % (tag, name), ok, state, home)

    with ThreadPoolExecutor(max_workers=3) as pool:
        results += list(pool.map(run, cases))
    if platform == "windows":
        # Alt+F4 quits (Funnel draws its own title bar there): no screenshot is taken.
        home = os.path.join(tmp, "V17")
        s = run_app(home, "sample,x,dump,key:alt+F4,x,x", env=env)
        results.append(("V17 Alt+F4 quits on Windows",
                        bool(s) and not os.path.exists(os.path.join(home, "shot.png")), s, home))
    return results


GOOD_TOKEN_BASIC = "Basic " + __import__("base64").b64encode(b"oauth2:glpat-good").decode()


def edge_server(git_root=None):
    """Local HTTP server for negative and edge cases (no network needed)."""
    import http.server
    import threading
    import time

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def reply(self, code, body, ctype="application/json", extra=()):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def git_backend(self):
            """Git over HTTP (`git http-backend`), signed in with the GitLab token."""
            if self.headers.get("Authorization") != GOOD_TOKEN_BASIC:
                self.reply(401, b"sign in", "text/plain", (("WWW-Authenticate", 'Basic realm="git"'),))
                return
            path, _, query = self.path.partition("?")
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            env = dict(os.environ, GIT_PROJECT_ROOT=git_root, GIT_HTTP_EXPORT_ALL="1", PATH_INFO=path,
                       QUERY_STRING=query, REQUEST_METHOD=self.command, REMOTE_USER="oauth2",
                       REMOTE_ADDR="127.0.0.1", CONTENT_TYPE=self.headers.get("Content-Type") or "",
                       CONTENT_LENGTH=str(len(body)))
            if self.headers.get("Content-Encoding"):
                env["HTTP_CONTENT_ENCODING"] = self.headers.get("Content-Encoding")
            if self.headers.get("Git-Protocol"):
                env["GIT_PROTOCOL"] = self.headers.get("Git-Protocol")
            out = subprocess.run(["git", "http-backend"], input=body, env=env, capture_output=True).stdout
            sep = b"\r\n\r\n" if b"\r\n\r\n" in out else b"\n\n"
            head, _, payload = out.partition(sep)
            code, headers = 200, []
            for line in head.decode("latin-1").splitlines():
                k, _, v = line.partition(":")
                if k.lower() == "status":
                    code = int(v.strip().split()[0])
                elif k:
                    headers.append((k, v.strip()))
            ctype = dict((k.lower(), v) for k, v in headers).get("content-type", "application/octet-stream")
            self.reply(code, payload, ctype, [h for h in headers if h[0].lower() != "content-type"])

        def do_GET(self):
            path = self.path.split("?")[0]
            if git_root and path.startswith("/team/") and ".git/" in path and "locked" not in path:
                self.git_backend()
                return
            if path == "/status/500":
                self.reply(500, b'{"error":"boom"}')
            elif path == "/html":
                self.reply(200, b"<html><body>hi</body></html>", "text/html")
            elif path == "/slow":
                time.sleep(4)
                self.reply(200, b'{"slow":true}')
            elif path == "/redirect":
                self.reply(302, b"", extra=(("Location", "/ok"),))
            elif path == "/big":
                self.reply(200, b'{"data":"' + b"x" * (3 * 1024 * 1024) + b'"}')
            elif path == "/empty":
                self.reply(204, b"")
            elif path == "/token":
                self.reply(200, b'{"data":{"token":"t-1"}}')
            elif path == "/slowtoken":
                time.sleep(3)
                self.reply(200, b'{"data":{"token":"t-1"}}')
            elif path == "/me":
                ok = self.headers.get("Authorization") == "Bearer t-1"
                self.reply(200 if ok else 401, b'{"me":true}' if ok else b'{"error":"no token"}')
            elif path.startswith("/user/"):
                name = path[6:]
                self.reply(200 if name in ("ana", "bo") else 404, b'{"user":"%s"}' % name.encode())
            # A self-hosted GitLab for Settings › Accounts (21.1–21.9).
            elif path == "/api/v4/user":
                ok = self.headers.get("Authorization") == "Bearer glpat-good"
                body = b'{"username":"imam.h","name":"Imam Hidayat"}' if ok else b'{"message":"401 Unauthorized"}'
                self.reply(200 if ok else 401, body)
            elif path == "/api/v4/projects":
                ok = self.headers.get("Authorization") == "Bearer glpat-good"
                host = self.headers.get("Host")
                body = ('[{"path_with_namespace":"team/plain","http_url_to_repo":"http://%s/team/plain.git",'
                        '"default_branch":"main","last_activity_at":"2026-10-28T08:00:00Z"},'
                        '{"path_with_namespace":"team/shop","http_url_to_repo":"http://%s/team/shop.git",'
                        '"default_branch":"main","last_activity_at":"2026-10-20T08:00:00Z"}]' % (host, host))
                self.reply(200 if ok else 401, body.encode() if ok else b'{"message":"401"}')
            elif path.startswith("/api/v4/projects/team%2Fshop/repository/files/environments.yaml"):
                self.reply(200, b'{"file_name":"environments.yaml"}')
            elif path.startswith("/api/v4/projects/"):
                self.reply(404, b'{"message":"404 Not Found"}')
            # A Bitbucket Server / Data Center (21.1b).
            elif path == "/rest/api/1.0/application-properties":
                auth = self.headers.get("Authorization")
                if auth and auth != "Bearer bb-good":
                    self.reply(401, b'{"errors":[{"message":"Authentication failed"}]}')
                else:
                    extra = (("X-AUSERNAME", "imam.hidayat"),) if auth else ()
                    self.reply(200, b'{"version":"8.19.0","buildNumber":"8019000","displayName":"Bitbucket"}',
                               extra=extra)
            elif path == "/rest/api/1.0/users/imam.hidayat":
                self.reply(200, b'{"slug":"imam.hidayat","displayName":"Imam Hidayat"}')
            elif path == "/rest/api/1.0/repos":
                host = self.headers.get("Host")
                body = ('{"values":[{"slug":"notes","project":{"key":"OPS"},"links":{"clone":'
                        '[{"href":"http://%s/scm/ops/notes.git","name":"http"}]}},'
                        '{"slug":"api","project":{"key":"SHOP"},"links":{"clone":'
                        '[{"href":"http://%s/scm/shop/api.git","name":"http"}]}}]}' % (host, host))
                self.reply(200, body.encode())
            elif path == "/rest/api/1.0/projects/SHOP/repos/api/browse/environments.yaml":
                self.reply(200, b'{"lines":[]}')
            elif path.startswith("/rest/api/1.0/projects/"):
                self.reply(404, b'{"errors":[]}')
            # A Git remote over HTTP that wants a sign-in (22.2).
            elif path.startswith("/team/locked.git/"):
                self.reply(401, b"", "text/plain", (("WWW-Authenticate", 'Basic realm="git"'),))
            else:
                self.reply(200, b'{"ok":true}')

        do_POST = do_GET
        do_DELETE = do_GET

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1]


def edge_cases(tmp, platform=None):
    """Negative and edge cases for every feature. With `platform="windows"`
    the same flows run with the Windows look (labels, title bar)."""
    base = edge_server()
    closed = "127.0.0.1:9"  # nothing listens there
    tag = "W" if platform else "E"
    env = {"FUNNEL_PLATFORM": platform} if platform else {}
    cases = [
        # --- REST
        ("01 REST invalid URL says why", "sample,tab:1,seturl:not a url,send,x,dump",
         lambda h, s: "not a valid URL" in field(s, "error") or "valid" in field(s, "error")),
        ("02 REST closed port: refused", "sample,tab:1,seturl:http://%s/x,send,x,x,dump" % closed,
         lambda h, s: "refused" in field(s, "error")),
        ("03 REST 500 is a response, not a failure", "sample,tab:1,seturl:%s/status/500,send,x,x,dump" % base,
         lambda h, s: field(s, "response").startswith("500")),
        ("04 REST HTML body", "sample,tab:1,seturl:%s/html,send,x,x,dump" % base,
         lambda h, s: "<html>" in field(s, "response")),
        ("05 REST timeout after the request's limit", "sample,tab:1,seturl:%s/slow,timeout:1,send,x,x,x,dump" % base,
         lambda h, s: "No response after 1 s" in field(s, "error")),
        ("06 REST redirect followed", "sample,tab:1,seturl:%s/redirect,send,x,x,dump" % base,
         lambda h, s: field(s, "response").startswith("200")),
        ("07 REST redirect not followed when off", "sample,tab:1,seturl:%s/redirect,noredirect,send,x,x,dump" % base,
         lambda h, s: field(s, "response").startswith("302")),
        ("08 REST 3 MB response doesn't hang", "sample,tab:1,seturl:%s/big,send,x,x,x,dump" % base,
         lambda h, s: field(s, "response").startswith("200")),
        ("09 REST 204 empty body", "sample,tab:1,seturl:%s/empty,send,x,x,dump" % base,
         lambda h, s: field(s, "response").startswith("204")),
        ("10 REST empty URL", "sample,tab:1,seturl:,send,x,dump",
         lambda h, s: field(s, "error") != ""),
        # --- gRPC
        ("11 gRPC closed port: refused", "sample,tab:0,setaddr:%s,send,x,x,x,x,x,x,dump" % closed,
         lambda h, s: "refused" in field(s, "error") or "connect" in field(s, "error").lower()),
        ("12 gRPC message of the wrong type names the field, before sending",
         "sample,tab:0,setaddr:%s,setmsgfile:%s,send,x,dump" % (closed, fx("grpc-bad-message.json")),
         lambda h, s: field(s, "error") == "greeting must be text (string), not a number."),
        ("13 gRPC empty address", "sample,tab:0,setaddr:,send,x,dump",
         lambda h, s: field(s, "error") != ""),
        # --- WebSocket
        ("14 WebSocket closed port", "sample,tab:4,seturl:ws://%s/x,send,x,x,dump" % closed,
         lambda h, s: "Connected" not in field(s, "ws_log") and field(s, "ws_log") != "[]"),
        # --- Import
        ("15 Import a broken .proto says where", "importfile:%s,x,dump" % fx("broken.proto"),
         lambda h, s: "broken.proto" in field(s, "dialog") and "errors=[]" not in field(s, "dialog")),
        ("16 Import a broken Postman file", "importfile:%s,x,dump" % fx("postman-broken.json"),
         lambda h, s: "errors=[]" not in field(s, "dialog")),
        ("17 Import an empty file", "importfile:%s,x,dump" % fx("empty.json"),
         lambda h, s: "errors=[]" not in field(s, "dialog")),
        ("18 Paste text that isn't cURL", "pastefile:%s,x,dump" % fx("garbage.txt"),
         lambda h, s: field(s, "tabs") == "[]"),
        ("19 Import the same .proto twice: no duplicates",
         "importfile:%s,x,apply,x,importfile:%s,x,apply,x,dump" % (fx("orders.proto"), fx("orders.proto")),
         lambda h, s: len([l for l in s.splitlines() if l.startswith("tree ")]) == 1
         and field(s, "collection_ids").count("(") == 1),
        # --- Collections
        ("20 Rename to an empty name keeps the dialog and the old name", "sample,tab:1,key:F2,x,renameto:,x,dump",
         lambda h, s: '"Get user"' in collection_line(s) and field(s, "dialog").startswith("rename")),
        ("21 Rename to spaces keeps the dialog and the old name", "sample,tab:1,key:F2,x,renameto:   ,x,dump",
         lambda h, s: '"Get user"' in collection_line(s) and field(s, "dialog").startswith("rename")),
        ("22 Delete a collection then Undo", "sample,deletecol:Shop Backend,x,confirm,x,undo,x,dump",
         lambda h, s: "tree Shop Backend" in s),
        ("23 Deleted collection leaves no file", "sample,deletecol:Shop Backend,x,confirm,x,x,x,x,x,x,x,x,x,x,x,dump",
         lambda h, s: "tree Shop Backend" not in s and yaml_in(h) == ""),
        # --- Environments
        ("24 New environment refuses a taken name (any case) and stays open", "sample,env,newenv,envform:name:staging,createenv,x,dump",
         lambda h, s: field(s, "envs") == '["Local", "Staging", "Production"]'
         and "There's already an environment called Staging." in field(s, "dialog")),
        ("25 Rename an environment to a taken name is refused",
         "sample,env,newenv,envform:name:QA,createenv,x,renameenv:QA,renameto:staging,x,dump",
         lambda h, s: field(s, "envs") == '["Local", "Staging", "Production", "QA"]'
         and "already called" in field(s, "toasts")),
        ("26 Production: cancel doesn't send", "sample,tab:2,envname:Production,send,x,close,x,dump",
         lambda h, s: field(s, "history") == "0" and field(s, "dialog") == "none"),
        # --- History
        ("27 Clear history", "sample,tab:1,seturl:%s/ok,send,x,x,clearhistory,x,dump" % base,
         lambda h, s: field(s, "history") == "0"),
        ("28 Resend after the request was deleted",
         "sample,tab:1,seturl:%s/ok,send,x,x,delete,confirm,x,resend,x,x,dump" % base,
         lambda h, s: int(field(s, "history") or 0) >= 1),
        # --- Tests
        ("29 Run an empty test", "sample,newtest,close,x,runtest,x,x,dump",
         lambda h, s: "running=" not in field(s, "status") and field(s, "dialog") == "none"),
        ("30 Test whose request was deleted", "sample,addtest:1,tab:1,delete,confirm,x,runtest,x,x,x,dump",
         lambda h, s: field(s, "runs") != "[]"),
        # --- Load tests
        ("31 Load test with a missing variable can't start", "sample,tab:1,seturl:{{nope}}/x,x,newload:1,close,x,dump",
         lambda h, s: "nope" in field(s, "load_preview")),
        ("32 Load test to a closed port reports the errors",
         "sample,tab:1,seturl:http://%s/x,x,newload:1,close,loadcmd:oha -n 20 -c 2,x,runload,loadwait,x,dump" % closed,
         lambda h, s: "count=20 failed=20" in field(s, "load_runs") and "Failed" in field(s, "load_runs")),
        ("33 Load test data file missing", "sample,tab:1,seturl:%s/ok,x,newload:1,close,loaddata:nope.csv,x,runload,loadwait,x,dump" % base,
         lambda h, s: "Data file nope.csv isn't in the workspace" in field(s, "load_runs") and "/" not in field(s, "load_runs")),
        ("34 Load test isn't offered for WebSocket", "sample,newload:4,x,dump",
         lambda h, s: field(s, "load_tests") == "[]"),
        ("35 Delete a load test while it runs is refused",
         "sample,tab:1,seturl:%s/slow,x,newload:1,close,loadcmd:oha -n 4 -c 1,x,runload,x,deleteload,confirm,x,dump" % base,
         lambda h, s: "Get user · load" in field(s, "load_tests")),
    ]
    results = []

    def run(case):
        name, script, check = case
        home = os.path.join(tmp, "%s%s" % (tag, name.split()[0]))
        state = run_app(home, script, env=env)
        try:
            ok = bool(state) and bool(check(home, state))
        except (OSError, ValueError):
            ok = False
        return ("%s%s" % (tag, name), ok, state, home)

    with ThreadPoolExecutor(max_workers=3) as pool:
        results += list(pool.map(run, cases))
    return results


def collection_line(state):
    """`collection <name> = [...]` of the first collection."""
    return next((l for l in state.splitlines() if l.startswith("collection ")), "")


def json_list(text):
    import json
    try:
        return json.loads(text)
    except ValueError:
        return []


def load_server():
    """A local HTTP server for load tests: every 25th call is a 503;
    /sleep/MS answers after MS milliseconds, /clean never fails, /spike
    makes every 50th call take 150 ms (a rare spike)."""
    import http.server
    import threading
    import time
    count = [0]
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            if self.path.startswith("/sleep/"):
                time.sleep(int(self.path.split("/")[2]) / 1000)
            with lock:
                count[0] += 1
                i = count[0]
            if self.path.startswith("/spike") and i % 50 == 0:
                time.sleep(0.15)
            fail = i % 25 == 0 and not self.path.startswith("/clean")
            code, body = (503, b"busy") if fail else (200, b'{"ok":true}')
            self.send_response(code)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1]


def ws_server(mode):
    """A local WebSocket server. "silent" finishes the handshake and then
    never reads again (a dead line); "echo" answers pings and echoes text."""
    import base64
    import hashlib
    import socket
    import struct
    import threading
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)

    def frame(op, data):
        n = len(data)
        head = bytes([0x80 | op]) + (bytes([n]) if n < 126 else bytes([126]) + struct.pack(">H", n))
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
        req = b""
        while b"\r\n\r\n" not in req:
            req += c.recv(4096)
        key = [l.split(b":", 1)[1].strip() for l in req.split(b"\r\n") if l.lower().startswith(b"sec-websocket-key")][0]
        accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
        c.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                  b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
        if mode == "silent":
            threading.Event().wait()
        try:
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
                elif op == 1:
                    c.sendall(frame(1, data))
                elif op == 8:
                    c.sendall(frame(8, b""))
                    return
        except OSError:
            pass

    def accept():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    return "ws://127.0.0.1:%d/live" % srv.getsockname()[1]


def stability_cases(tmp):
    """Hangs: a dead WebSocket line, Disconnect from it, and Stop on a load
    test whose calls take longer than the run."""
    results = []
    wait = ",".join(["x"] * 34)
    silent, echo = ws_server("silent"), ws_server("echo")

    h = os.path.join(tmp, "stab-ws-dead")
    s = run_app(h, "sample,tab:4,seturl:%s,send,%s,dump" % (silent, wait), timeout=90)
    log = field(s, "ws_log")
    results.append(("ST1 Negative: a WebSocket server that goes silent is closed after a missed ping",
                    "Connected" in log and "No answer from the server for 15 s" in log, s, h))

    h = os.path.join(tmp, "stab-ws-alive")
    s = run_app(h, "sample,tab:4,seturl:%s,send,x,%s,send,x,x,dump" % (echo, wait), timeout=90)
    log = field(s, "ws_log")
    results.append(("ST2 Edge: a healthy WebSocket that answers pings stays open past 30 s",
                    "No answer" not in log and log.count("subscribe") >= 2, s, h))

    h = os.path.join(tmp, "stab-ws-close")
    s = run_app(h, "sample,tab:4,seturl:%s,send,x,x,wsclose,x,x,x,x,dump" % silent)
    log = field(s, "ws_log")
    results.append(("ST3 Negative: Disconnect from a server that stopped reading ends within seconds",
                    "Disconnected" in log, s, h))

    base = load_server()
    h = os.path.join(tmp, "stab-load-stop")
    s = run_app(h, "sample,tab:1,seturl:%s/sleep/30000,x,newload:1,close,loadcmd:oha -n 100 -c 4 -t 40s,x,"
                   "runload,x,x,stopload,x,x,x,dump" % base)
    results.append(("ST4 Negative: Stop ends a load test whose calls hang, without waiting for the timeout",
                    "running=false" in s and "#1 Stopped" in field(s, "load_runs"), s, h))

    h = os.path.join(tmp, "stab-load-timed")
    s = run_app(h, "sample,tab:1,seturl:%s/sleep/30000,x,newload:1,close,loadcmd:oha -z 2s -c 4 -t 40s,x,"
                   "runload,x,x,x,x,x,dump" % base)
    results.append(("ST5 Edge: a 2 s load test ends on time when every call takes 30 s, and fails with no finished call",
                    "running=false" in s and "#1 Failed · no call finished count=0" in field(s, "load_runs"), s, h))

    h = os.path.join(tmp, "stab-load-again")
    s = run_app(h, "sample,tab:1,seturl:%s/sleep/30000,x,newload:1,close,loadcmd:oha -n 100 -c 4 -t 40s,x,"
                   "runload,x,stopload,x,x,runload,x,stopload,x,x,dump" % base)
    results.append(("ST6 Edge: run, Stop, run again, Stop: both runs are kept, nothing still running",
                    "running=false" in s and "#1 Stopped" in field(s, "load_runs")
                    and "#2 Stopped" in field(s, "load_runs"), s, h))
    return results


def env_page_cases(tmp):
    """Environments, one per view (E1–E4, B1–B3): viewing vs using, Globals
    (the environment wins a clash), To fill, the switch toast, the New
    environment dialog, + Variable with its name rules, Quick look, Used in,
    Capture's auto mark, where values and names are stored, and dragging tabs."""
    results = []
    d = os.path.join(tmp, "envpage")
    base, got = capture_server()

    def app(home, script, env=None):
        return run_app(os.path.join(d, home), script, env=env)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def ev(s):
        return field(s, "env_view")

    def env_json(home):
        return env_values(os.path.join(d, home))

    def env_yaml(home):
        p = os.path.join(d, home, "workspace", "environments.yaml")
        return read(p) if os.path.exists(p) else ""

    # --- Viewing vs using (E1, E2)
    s = app("v1", "sample,env,viewenv:Production,x,dump")
    add("EN1 Clicking an environment views it; the active one stays (one value column)",
        ev(s).startswith('Production active=Some("Staging")') and field(s, "env") == 'Some("Staging")'
        and "Now using" not in field(s, "toasts"), s, "v1")
    s = app("v2", "sample,env,viewenv:Production,x,dump")
    add("EN2 Edge: viewing a protected environment that isn't active shows its own To fill",
        "banner_shown=true" in ev(s) and "Production:1" in ev(s), s, "v2")
    s = app("v3", "sample,env,viewenv:Production,x,useenv:Production,x,dump")
    add("EN3 Use this environment makes it active and says what to fill",
        field(s, "env") == 'Some("Production")'
        and "Now using Production — 1 to fill · Requests that use them will fail." in field(s, "toasts")
        and field(s, "toast_links").endswith('["Fill in", "Undo"]]'), s, "v3")
    s = app("v4", "sample,env,useenv:Production,x,toastlink:Undo,x,dump")
    add("EN4 The toast's Undo goes back, without another toast",
        field(s, "env") == 'Some("Staging")' and "Now using" not in field(s, "toasts"), s, "v4")
    s = app("v5", "sample,tab:1,useenv:Production,x,toastlink:Fill in,x,dump")
    add("EN5 The toast's Fill in opens that environment with the empty value focused",
        field(s, "section") == "Env" and ev(s).startswith("Production") and "Now using" not in field(s, "toasts"),
        s, "v5")
    s = app("v6", "sample,tab:1,x,key:cmd+E,x,dump")
    add("EN6 ⌘E switches with the same toast",
        field(s, "env") == 'Some("Production")' and "Now using Production" in field(s, "toasts"), s, "v6")
    s = app("v7", "sample,env,useenv:Local,x,dump")
    add("EN7 Edge: switching to an environment with nothing to fill offers only Undo",
        "Now using Local" in field(s, "toasts") and "to fill" not in field(s, "toasts")
        and field(s, "toast_links").endswith('["Undo"]]'), s, "v7")
    s = app("v8", "sample,env,useenv:Staging,x,dump")
    add("EN8 Negative: choosing the environment already active says nothing",
        "Now using" not in field(s, "toasts"), s, "v8")

    # --- Globals
    s = app("g1", "sample,env,viewenv:Globals,newvar,varform:name:timeout,varform:value:30s,addvar,x,"
                  "tab:1,seturl:%s/{{timeout}},send,x,x,dump" % base)
    add("EN9 A Globals variable is used by requests in any environment",
        "timeout" in field(s, "variables")
        and any(p == "/30s" for _, p, _ in got), s, "g1")
    s = app("g2", "sample,env,setvalue:api=%s/env,viewenv:Globals,newvar,varform:name:api,varform:value:%s/glob,"
                  "addvar,x,tab:1,seturl:{{api}}/clash,send,x,x,dump" % (base, base))
    add("EN10 Name clash: the active environment's value wins over Globals",
        any(p == "/env/clash" for _, p, _ in got) and not any(p == "/glob/clash" for _, p, _ in got), s, "g2")
    s = app("g3", "sample,envname:Local,env,setvalue:api=,viewenv:Globals,newvar,varform:name:api,"
                  "varform:value:%s/fallback,addvar,x,tab:1,seturl:{{api}}/x,send,x,x,dump" % base)
    add("EN11 Edge: an environment with no value of its own falls back to Globals",
        any(p == "/fallback/x" for _, p, _ in got), s, "g3")
    s = app("g4", "sample,env,viewenv:Globals,newvar,varform:name:channel,addvar,x,dump")
    add("EN12 A Globals variable with no value is counted in Globals only",
        "Globals:1" in ev(s) and "Staging:0" in ev(s) and "banner_shown=true" in ev(s), s, "g4")
    s = app("g5", "sample,env,viewenv:Globals,newvar,varform:name:gkey,varform:value:s3cr3t-g,"
                  "varform:secret:on,addvar,x,x,x,x,dump")
    add("EN13 A secret Globals value stays out of the files",
        "gkey=•••• (secret)" in ev(s) and "s3cr3t-g" not in env_json("g5") and "s3cr3t-g" not in env_yaml("g5"),
        s, "g5")

    # --- To fill
    s = app("f1", "sample,env,viewenv:Production,setvalue:token=p-1,x,dump")
    add("EN14 Filling the last empty value: badge and banner go away at 0",
        "Production:0" in ev(s) and "banner_shown=false" in ev(s), s, "f1")
    s = app("f2", "sample,env,viewenv:Production,bannerclose,x,dump:closed,newvar,varform:name:extra,addvar,x,dump")
    closed = read(os.path.join(d, "f2", "state-closed.txt"))
    add("EN15 × hides the banner until the count changes",
        "banner_shown=false" in ev(closed) and "banner_shown=true" in ev(s) and "Production:2" in ev(s), s, "f2")
    s = app("f3", "sample,env,newvar,varform:name:only_here,varform:value:v,addvar,x,dump")
    add("EN16 A new variable is to fill in every other environment",
        "Local:1" in ev(s) and "Production:2" in ev(s) and "Staging:0" in ev(s), s, "f3")

    # --- New environment (B2)
    s = app("b1", "sample,env,newenv,envform:name:UAT,envform:color:cyan,envform:protected:on,createenv,x,dump")
    add("EN17 New environment: name, colour, protected, used right away; existing variables come along empty",
        field(s, "env") == 'Some("UAT")' and "UAT:cyan" in ev(s) and '"UAT"' in ev(s).split("protected=")[-1]
        and ev(s).startswith("UAT") and '"host="' in ev(s) and "Now using UAT" in field(s, "toasts"),
        s, "b1")
    s = app("b2", "sample,env,newenv,envform:name:SIT,envform:usenow:off,createenv,x,dump")
    add("EN18 Without Use right away it's viewed, not active",
        field(s, "env") == 'Some("Staging")' and ev(s).startswith("SIT") and "Created SIT" in field(s, "toasts")
        and "SIT:4" in ev(s), s, "b2")
    s = app("b3", "sample,env,newenv,envform:name:   ,createenv,x,dump")
    add("EN19 Negative: an empty name is refused with a message",
        "Give the environment a name." in field(s, "dialog") and field(s, "envs").count('"') == 6, s, "b3")
    s = app("b4", "deleteallenvs,env,x,dump:empty,newenv,envform:name:Dev,createenv,x,dump")
    empty = read(os.path.join(d, "b4", "state-empty.txt"))
    add("EN20 Edge: with no environments the page shows the empty state and Globals; creating one works",
        ev(empty).startswith("Globals") and field(empty, "envs") == "[]" and field(s, "env") == 'Some("Dev")', s, "b4")

    # Real clicks on the dialog's option cards (the whole card switches it, once).
    card, switch, use_now = "click:641:486", "click:831:486", "click:641:552"
    s = app("c1", "sample,env,newenv,x,%s,x,dump" % card)
    add("EN41 Clicking the Protected card turns protection on", "protected=true" in field(s, "dialog"), s, "c1")
    s = app("c2", "sample,env,newenv,x,%s,x,dump" % switch)
    add("EN42 Edge: clicking the switch inside the card flips it once, not twice",
        "protected=true" in field(s, "dialog"), s, "c2")
    s = app("c3", "sample,env,newenv,x,%s,x,%s,x,dump" % (card, card))
    add("EN43 Edge: a second click on the card turns it off again", "protected=false" in field(s, "dialog"), s, "c3")
    s = app("c4", "sample,env,newenv,x,%s,x,envform:name:QA,createenv,x,dump" % use_now)
    add("EN44 Turning Use it right away off by clicking its card: created but not active",
        field(s, "env") == 'Some("Staging")' and "QA" in field(s, "envs") and "Created QA" in field(s, "toasts"), s, "c4")

    # --- + Variable (B3)
    s = app("n1", "sample,env,newvar,varform:name:user_token,varform:value:abc,addvar,x,x,x,x,dump")
    add("EN21 + Variable saves name and value; the name goes to the shared file, the value doesn't",
        "user_token=abc" in ev(s) and "user_token" in env_yaml("n1") and "abc" not in env_yaml("n1")
        and "abc" in env_json("n1"), s, "n1")
    s = app("n2", "sample,env,newvar,varform:name:api_password,varform:value:x,addvar,x,dump")
    add("EN22 Secret is never guessed from the name",
        "api_password=x" in ev(s) and "api_password=x (secret)" not in ev(s), s, "n2")
    s = app("n3", "sample,env,newvar,varform:name:pin,varform:value:4321,varform:secret:on,addvar,x,x,x,x,dump")
    add("EN23 A ticked Secret is •••• and stays out of the files",
        "pin=•••• (secret)" in ev(s) and "4321" not in env_json("n3") and "4321" not in env_yaml("n3"), s, "n3")
    for i, (name, msg) in enumerate([
        ("user token", "Use _ instead of a space: user_token"),
        ("user-token", "Use letters, digits and _ only."),
        ("host", "host already exists."),
        ("", "Give the variable a name."),
    ]):
        h = "n4%d" % i
        s = app(h, "sample,env,newvar,varform:name:%s,addvar,x,dump" % name)
        add("EN24.%d Negative: %r is refused: %s" % (i + 1, name, msg),
            msg in ev(s) and field(s, "variables").count('"') == 8, s, h)
    s = app("n5", "sample,env,newvar,varform:name:tmp,cancelvar,x,dump")
    add("EN25 Cancel leaves no variable", "tmp" not in field(s, "variables") and "new_var=None" in ev(s), s, "n5")

    # --- Search, Used in, Capture
    s = app("u1", "sample,env,envsearch:zzz,x,dump")
    add("EN26 Edge: a search with no result matches nothing (the page offers + Variable)",
        "matches=0" in ev(s), s, "u1")
    s = app("u2", "sample,env,selectvar:api,x,dump")
    add("EN27 Used in follows the selected row",
        "selected=api" in ev(s) and "Get user" in ev(s).split("used_in=")[1], s, "u2")
    s = app("u3", "sample,tab:1,seturl:{{ ws_host }}/x,x,env,selectvar:ws_host,x,dump")
    add("EN28 Used in reads {{ name }} with spaces and an unsaved edit in a tab",
        "Get user" in ev(s).split("used_in=")[1], s, "u3")
    eb = edge_server()
    s = app("u4", "sample,tab:1,seturl:%s/token,saverule:token:data.token,send,x,x,env,x,dump" % eb)
    add("EN29 A value Capture wrote is marked auto, with the request it came from",
        "token=•••• (secret) (auto from Get user)" in ev(s), s, "u4")
    s = app("u5", "sample,tab:1,seturl:%s/token,saverule:token:data.token,send,x,x,env,setvalue:token=typed,x,dump" % eb)
    add("EN30 Typing over it clears the auto mark", "(auto" not in ev(s), s, "u5")

    # --- Quick look
    s = app("q1", "sample,tab:1,x,quicklook,x,x,dump:open,key:Escape,x,dump")
    opened = read(os.path.join(d, "q1", "state-open.txt"))
    add("EN31 Quick look opens from a request and closes with Esc",
        "quick_look=true" in opened and "quick_look=false" in s, s, "q1")
    s = app("q2", "sample,history,x,quicklook,x,x,click:300:700,x,dump")
    add("EN32 Quick look opens from History and closes on a click outside", "quick_look=false" in s, s, "q2")
    s = app("q3", "sample,envname:Production,tab:1,x,quicklook,x,click:1055:231,x,typetext:p-tok,x,dump")
    add("EN33 Quick look fills an empty value in place (it stays open)",
        "Production:0" in ev(s) and "quick_look=true" in s, s, "q3")
    # A real click on a value cell of the Environments page, then typing: the
    # box opens focused (a focus on a box not drawn yet crashed AccessKit).
    s = app("q4", "sample,env,x,x,click:800:259,x,x,typetext:/v2,x,x,dump")
    vals = env_values(os.path.join(d, "q4"))
    add("EN33b A click on a value opens it for typing; the typed text is kept",
        "httpbin.org/v2" in vals or "/v2https://httpbin.org" in vals, s, "q4")

    # --- Shared file
    s = app("y1", "sample,env,newenv,envform:name:UAT,envform:color:green,createenv,x,viewenv:Globals,newvar,"
                  "varform:name:timeout,varform:value:30s,addvar,x,x,x,x,dump")
    y = env_yaml("y1")
    add("EN34 environments.yaml keeps Globals and the colour, never values",
        "globals:" in y and "timeout" in y and "color: green" in y and "30s" not in y, s + "\n" + y, "y1")

    # --- Tabs left and right
    s = app("t1", "sample,tab:0,tab:1,tab:2,x,dragtab:0:2,x,x,dump")
    add("EN35 Drag a tab to the right with the mouse",
        field(s, "tabs") == '["Get user", "Create session", "SayHello"]', s, "t1")
    s = app("t1", "x,dump")
    add("EN36 The new order is kept after a restart",
        field(s, "tabs") == '["Get user", "Create session", "SayHello"]', s, "t1")
    s = app("t2", "sample,tab:0,tab:1,tab:2,x,dragtab:2:0,x,x,dump")
    add("EN37 Drag the last tab to the front",
        field(s, "tabs") == '["Create session", "SayHello", "Get user"]', s, "t2")
    s = app("t3", "sample,tab:0,tab:1,x,dragtab:1:1,x,x,dump")
    add("EN38 Edge: a drag that ends on itself changes nothing", field(s, "tabs") == '["SayHello", "Get user"]', s, "t3")
    s = app("t4", "sample,tab:0,tab:1,tab:2,x,movetab:0:1,movetab:2:5,x,dump")
    add("EN39 Move right from the menu; a move past the end puts it last",
        field(s, "tabs") == '["Get user", "SayHello", "Create session"]', s, "t4")
    s = app("t5", "sample,tab:0,tab:1,x,movetab:9:0,x,dump")
    add("EN40 Negative: moving a tab that isn't there does nothing", field(s, "tabs") == '["SayHello", "Get user"]', s, "t5")
    return results


def header_server():
    """A local server that answers JSON and keeps what it got, headers
    included: (method, path, headers, body). /status/N answers with N."""
    import threading
    got = []

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            n = int(self.headers.get("Content-Length") or 0)
            got.append((self.command, self.path, {k.lower(): v for k, v in self.headers.items()},
                        self.rfile.read(n) if n else b""))
            code = int(self.path.split("/status/")[1].split("?")[0]) if "/status/" in self.path else 200
            body = b'{"ok":true,"data":{"token":"t-77","items":[1,2,3]}}'
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_POST = do_GET

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], got


def script_cases(tmp):
    """Request scripts (funnel.*, what Postman's pm offers): Before request
    changes, skips or stops a send; After response tests and saves; the
    Console, the S1 failure state, secrets, limits and where scripts are saved."""
    import hashlib
    import hmac as hmac_mod
    results = []
    d = os.path.join(tmp, "scripts")
    js = os.path.join(d, "js")
    os.makedirs(js, exist_ok=True)
    base, got = header_server()

    def script(name, code):
        path = os.path.join(js, name + ".js")
        with open(path, "w", encoding="utf-8") as f:
            f.write(code)
        return path

    def app(home, steps, wait=800):
        return run_app(os.path.join(d, home), steps, wait)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def hits(tag):
        return [g for g in got if tag in g[1]]

    def setup(tag, before=None, after=None, path=None):
        steps = "sample,tab:1,seturl:%s/%s," % (base, path or tag)
        if before:
            steps += "scriptfile:before:%s," % script(tag + "-before", before)
        if after:
            steps += "scriptfile:after:%s," % script(tag + "-after", after)
        return steps

    # --- Before request
    s = app("b1", setup("b1", before="funnel.env.set('ts', 'T-42');", path="b1/{{ts}}") + "x,send,x,x,dump")
    add("SC1 A Before request script sets a value the request then uses",
        [g[1] for g in hits("/b1/")] == ["/b1/T-42"] and "before Set {{ts}} = T-42 | → Staging" in field(s, "console"), s, "b1")

    secret = "const ts = Date.now();\nconst s = funnel.env.get('client_secret');\nif (!s) {\n  throw new Error('client_secret is empty');\n}\n"
    s = app("b2", setup("b2", before=secret) + "x,send,x,x,dump")
    add("SC2 Negative: a Before request script that throws stops the request (S1)",
        hits("/b2") == [] and "before Error Error: client_secret is empty | before.js:4" in field(s, "console")
        and "request NotSent Not sent" in field(s, "console")
        and field(s, "status") == "Last request not sent"
        and "Some((\"Error: client_secret is empty\", Some(4), Some(\"client_secret\")))" in s
        and "(Capture, Console)" in field(s, "panes"), s, "b2")

    s = app("b3", setup("b3", before=secret) + "x,send,x,x,sendraw,x,x,dump")
    add("SC3 Send without scripts sends it anyway",
        len(hits("/b3")) == 1 and "request Note Sent without scripts" in field(s, "console") and "script_failed=None" in s, s, "b3")

    s = app("b4", setup("b4", before=secret) + "x,send,x,x,fillscriptvar,x,dump")
    add("SC4 Fill client_secret opens Env with that value focused",
        field(s, "section") == "Env" and field(s, "env_view").startswith("Staging active=Some(\"Staging\")"), s, "b4")

    s = app("b5", setup("b5", before="funnel.execution.skipRequest();") + "x,send,x,x,dump")
    add("SC5 skipRequest: not sent, no error",
        hits("/b5") == [] and "request NotSent Skipped by the script" in field(s, "console") and "script_failed=None" in s
        and field(s, "status") == "Request skipped by its script", s, "b5")

    sign = ("const sig = funnel.crypto.hmacSha256('k', 'b6');\n"
            "funnel.request.headers.upsert({ key: 'X-Signature', value: sig });\n"
            "funnel.request.headers.add('X-Trace: 7');\n"
            "funnel.request.headers.remove('x-client');\n"
            "funnel.variables.set('nonce', 'n-1');\n"
            "funnel.request.url = funnel.request.url + '?nonce={{nonce}}';\n")
    s = app("b6", setup("b6", before=sign) + "x,send,x,x,dump")
    want = hmac_mod.new(b"k", b"b6", hashlib.sha256).hexdigest()
    h6 = hits("/b6")
    add("SC6 A Before request script changes this send: signature header, removed header, URL with a send-only variable",
        len(h6) == 1 and h6[0][1] == "/b6?nonce=n-1" and h6[0][2].get("x-signature") == want
        and h6[0][2].get("x-trace") == "7" and "x-client" not in h6[0][2], s, "b6")
    add("SC7 Edge: the request in the tab stays as written; the send-only variable isn't saved",
        "%s/b6 |" % base in field(s, "req") and "X-Client=funnel" in field(s, "req")
        and "nonce" not in field(s, "variables"), s, "b6")

    # --- After response
    tests = ("const b = funnel.response.json();\n"
             "funnel.env.set('token', b.data.token);\n"
             "funnel.test('status 200', () => funnel.response.to.have.status(200));\n"
             "funnel.test('three items', () => funnel.expect(b.data.items).to.have.lengthOf(3));\n"
             "funnel.test('wrong', () => {\n  funnel.expect(b.ok).to.equal(false);\n});\n"
             "funnel.test.skip('later', () => {});\n")
    s = app("a1", setup("a1", after=tests) + "x,send,x,x,x,env,x,dump")
    c = field(s, "console")
    add("SC8 After response: passing, failing (with its line) and skipped tests in the Console",
        "after Pass status 200" in c and "after Pass three items" in c
        and "after Fail wrong | expected true to equal false (line 6)" in c and "after Skip later | skipped" in c, s, "a1")
    add("SC9 The value it saved is marked auto, from the request",
        "token=•••• (secret) (auto from Get user)" in field(s, "env_view"), s, "a1")
    s = app("a2", setup("a2", after=tests) + "x,send,x,x,x,dump")
    add("SC10 A failing test opens the Console; the response is still there",
        "(Capture, Console)" in field(s, "panes") and field(s, "response").startswith("200"), s, "a2")
    s = app("a3", setup("a3", after="funnel.test('fine', () => funnel.response.to.be.ok);") + "x,send,x,x,x,dump")
    add("SC11 Edge: when every test passes the response body stays in front",
        "after Pass fine" in field(s, "console") and "Body)" in field(s, "panes"), s, "a3")
    s = app("a4", setup("a4", after="funnel.test('server error', () => funnel.response.to.have.status(500));",
                        path="status/500") + "x,send,x,x,x,dump")
    add("SC12 Edge: After response runs on an error status too",
        "after Pass server error" in field(s, "console") and field(s, "response").startswith("500"), s, "a4")
    s = app("a5", "sample,tab:1,seturl:http://127.0.0.1:9/x,scriptfile:after:%s,x,send,x,x,x,x,dump"
            % script("a5", "console.log('ran');"))
    add("SC13 Negative: no After response when nothing answered",
        "ran" not in field(s, "console") and field(s, "error") != "", s, "a5")
    s = app("a6", setup("a6", after="funnel.request.url = 'x';") + "x,send,x,x,x,dump")
    add("SC14 Negative: changing the request after the response is refused; the response stays",
        "TypeError: 'url' is read-only" in field(s, "console") and field(s, "response").startswith("200"), s, "a6")

    # --- Variables, secrets, limits
    s = app("v1", setup("v1", before="funnel.globals.set('region', 'id');\nconsole.log(funnel.env.get('missing'));") + "x,send,x,x,env,viewenv:Globals,x,dump")
    add("SC15 globals.set saves to Globals; a missing variable reads as undefined",
        "region=id" in field(s, "env_view") and "before Log undefined" in field(s, "console"), s, "v1")
    s = app("v2", setup("v2", before="console.log('token is', funnel.env.get('token'));") + "envname:Staging,env,setvalue:token=tok-SECRET-9,x,tab:1,x,send,x,x,dump")
    add("SC16 A secret logged by a script shows as •••• in the Console",
        "tok-SECRET-9" not in field(s, "console") and "token is" in field(s, "console"), s, "v2")
    s = app("v3", setup("v3", before="while (true) {}") + "x,send,x,x,x,x,dump")
    add("SC17 Negative: an endless loop is stopped and nothing is sent",
        hits("/v3") == [] and "Stopped: the script ran longer than 2 s." in field(s, "console"), s, "v3")
    s = app("v4", setup("v4", before="funnel.env.set('a', ;") + "x,send,x,x,dump")
    add("SC18 Negative: a syntax error stops the request and says so",
        hits("/v4") == [] and "SyntaxError" in field(s, "console"), s, "v4")
    s = app("v5", "sample,tab:1,seturl:%s/v5,x,send,x,x,dump" % base)
    add("SC19 Edge: without scripts the Console stays empty and the send is unchanged",
        len(hits("/v5")) == 1 and field(s, "console").startswith("[]"), s, "v5")
    s = app("v6", setup("v6", before="console.log(funnel.crypto.sha256('abc'), funnel.crypto.base64Decode(funnel.crypto.base64Encode('hé')), funnel.info.requestName, funnel.info.environment);") + "x,send,x,x,dump")
    add("SC20 crypto and info: sha256, base64 round trip with unicode, request and environment names",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad hé Get user Staging" in field(s, "console"), s, "v6")

    # --- Saved with the request
    s = app("y1", setup("y1", before="funnel.env.set('ts', 1);", after="funnel.test('t', () => {});") + "x,x,x,x,x,dump")
    y = yaml_in(os.path.join(d, "y1"))
    s2 = app("y1", "tab:1,x,send,x,x,dump")
    add("SC21 Scripts are saved in the collection file and still run after a restart",
        "scripts:" in y and "before: funnel.env.set('ts', 1);" in y and "after Pass t |" in field(s2, "console"), s2 + "\n" + y[:400], "y1")
    # --- Scripts run in Tests too, like from the editor
    sign = "funnel.env.set('sig', 'S-' + 'ok');"
    check = "funnel.test('status is 200', () => funnel.response.to.have.status(200));"
    s = app("t1", setup("t1", before=sign, after=check, path="t1/{{sig}}") + "x,addtest:1,runtest,x,testwait,x,dump")
    add("SC24 A test step runs its request's scripts: Before signs it, After tests become checks",
        [g[1] for g in hits("/t1/")] == ["/t1/S-ok"]
        and "0: Script: status is 200 true" in field(s, "run_checks")
        and "all passed" in field(s, "runs")
        and "sig=S-ok" in field(s, "variables_values"), s, "t1")

    wrong = "funnel.test('two is one', () => funnel.expect(2).to.equal(1));"
    s = app("t2", setup("t2", after=wrong) + "x,addtest:1,runtest,x,testwait,x,dump")
    add("SC25 Negative: a failing funnel.test fails the step, with its message",
        "0#1 Failed 200" in field(s, "run_cases") and "0: Script: two is one false" in field(s, "run_checks")
        and "1 failed" in field(s, "runs"), s, "t2")

    s = app("t3", setup("t3", before=secret) + "x,addtest:1,runtest,x,testwait,x,dump")
    add("SC26 Negative: a Before script that throws fails the step without sending it",
        hits("/t3") == [] and "0#1 Failed" in field(s, "run_cases")
        and "Before request script failed: Error: client_secret is empty (before.js:4)" in field(s, "run_errors"), s, "t3")

    # --- Production protection still holds with scripts in the way
    post = "funnel.request.method = 'POST';"
    s = app("p1", setup("p1", before=post) + "envname:Production,x,send,x,x,dump")
    asked_first = hits("/p1") == []
    s2 = app("p1b", setup("p1", before=post) + "envname:Production,x,send,x,x,sendanyway,x,x,dump")
    add("SC22 Negative: a script that turns GET into POST still asks before sending to Production",
        field(s, "dialog").startswith("confirm-production POST") and asked_first
        and [g[0] for g in hits("/p1")] == ["POST"], s + s2, "p1")

    # Create session needs {{token}}, empty in Production until filled here.
    steps = "sample,env,viewenv:Production,setvalue:token=t-1,tab:2,seturl:%s/p2,scriptfile:before:%s,envname:Production,x," % (
        base, script("p2-before", secret))
    s = app("p2", steps + "send,x,sendanyway,x,x,sendraw,x,x,dump")
    asked_first = hits("/p2") == []
    s2 = app("p2b", steps + "send,x,sendanyway,x,x,sendraw,x,sendanyway,x,x,dump")
    add("SC23 Negative: Send without scripts asks before a POST to Production too",
        field(s, "dialog").startswith("confirm-production POST") and asked_first
        and len(hits("/p2")) == 1 and "request Note Sent without scripts" in field(s2, "console"), s + s2, "p2")

    return results


def report_cases(tmp):
    """Export reports (screens 20–20.3): PDF, JSON and CSV files from a load
    test against a local server, the chat summary, a functional run's
    report, and secrets masked in the saved command and the panel."""
    results = []
    base = load_server()
    d = os.path.join(tmp, "reports")
    out = os.path.join(d, "out")
    os.makedirs(out, exist_ok=True)
    env = {"FUNNEL_REPORT_DIR": out}

    def app(home, script):
        return run_app(os.path.join(d, home), script, env=env)

    def add(name, ok, s, home):
        results.append((name, bool(ok), s, os.path.join(d, home)))

    def saved(ext):
        files = sorted(glob.glob(os.path.join(out, "*." + ext)), key=os.path.getmtime)
        return files[-1] if files else ""

    # A long URL stops before the header's buttons, with the whole report and a functional one.
    long_path = "/gateway/apiBRIFAST/1.0/report/transactions" + "/and/much/more" * 12
    s = app("r0", "sample,tab:1,seturl:%s%s,x,newload:1,close,loadcmd:oha -n 50 -c 5 -t 5s,x,runload,loadwait,x,x,dump"
            % (base, long_path))
    gap = re.search(r"header_gap=Some\((-?[\d.]+)\)", s)
    add("R0 Edge: a long URL is cut before the report's buttons", gap and float(gap.group(1)) > 0, s, "r0")

    # A load test of a request with Basic auth and a saved Authorization header.
    load = ("sample,tab:1,seturl:%s/users/1,authclash,x,newload:1,close,loadcmd:oha -n 300 -c 10 -t 5s,x,dump:panel,"
            "runload,loadwait,x," % base)
    s = app("r1", load + "exportreport:pdf,x,x,exportreport:html,x,x,exportreport:json,x,x,exportreport:csv,x,x,exportreport:summary,x,dump")
    panel = read(os.path.join(d, "r1", "state-panel.txt"))
    pdf, js, csv = saved("pdf"), saved("json"), saved("csv")
    stamp = re.compile(r"Funnel Report - Load Test - Get user · load - \d{4}-\d{2}-\d{2} \d{4}\.pdf$")
    add("R1 Export PDF writes an A4 report with the documented file name",
        pdf and stamp.search(os.path.basename(pdf)) and open(pdf, "rb").read(5) == b"%PDF-"
        and "Report saved" in field(s, "toasts"), s, "r1")
    try:
        j = json.loads(read(js)) if js else {}
    except ValueError:
        j = {}
    add("R2 JSON has the verdict, the numbers and the limits",
        j.get("kind") == "load_test" and j.get("verdict") == "failed" and j.get("summary", {}).get("requests") == 300
        and j.get("status_codes", {}).get("503 Service Unavailable") == 12 and len(j.get("limits", [])) == 2, s, "r1")
    cmd = j.get("command") or ""
    add("R3 The command to repeat the test is complete and its secrets are masked",
        cmd.startswith("oha") and "Authorization: ••••" in cmd and "b2xkOm9sZA" not in cmd and "nds" not in cmd
        and "/users/1" in cmd, s, "r1")
    rows = read(csv).splitlines() if csv else []
    add("R4 CSV has one row per request",
        rows[:1] == ["time_ms,step,status,latency_ms,bytes,error"] and len(rows) == 301
        and sum(",503 Service Unavailable," in r for r in rows) == 12, s, "r1")
    s5 = app("r5b", load + "exportreport:terminal,x,dump")
    copied = glob.glob(os.path.join(d, "**", "terminal.txt"), recursive=True)
    text = read(copied[0]) if copied else ""
    add("R5b Copy terminal output reads like oha, its secrets masked",
        "Terminal output copied" in field(s5, "toasts") and text.startswith("❯ oha") and "\nSummary:\n  Count:        300\n" in text
        and "Response time histogram:" in text and "[503 Service Unavailable]" in text and "b2xkOm9sZA" not in text, s5, "r5b")
    page = read(saved("html")) if saved("html") else ""
    add("R1h Export HTML writes one offline page with every section, its secrets masked",
        saved("html").endswith(".html") and page.startswith("<!doctype html>") and "Load test report" in page
        and all(t in page for t in ("Second by second", "Response time histogram", "Latency percentiles",
                                    "Status codes", "Test config", "503 Service Unavailable", 'id="cmd"'))
        and "Authorization: ••••" in page and "b2xkOm9sZA" not in page
        and page.count("<script>") == 1, s, "r1")
    add("R5 Copy summary puts a short text on the clipboard", "Summary copied" in field(s, "toasts"), s, "r1")
    add("R6 The command panel on the load test page masks the same way",
        "Authorization: ••••" in field(panel, "load_command") and "b2xkOm9sZA" not in field(panel, "load_command"),
        panel, "r1")

    # Only a p99 limit (p95 off): the report charts and checks p99. The
    # server fails 4% of calls, so errors ≤ 5% and a generous p99 pass.
    s = app("r8", "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -z 3s -c 4,x,"
            "loadlimits:3000:-:2000:5,x,runload,loadwait,x,exportreport:json,x,x,dump" % base)
    try:
        j = json.loads(read(saved("json")))
    except (ValueError, OSError):
        j = {}
    ticks = j.get("timeline") or []
    add("R8 Only a p99 limit: the run is judged and charted on p99",
        "load_chart=p99 limit=Some(2000.0)" in s and "Passed" in field(s, "load_runs")
        and [l.get("metric") for l in j.get("limits", [])] == ["avg_ms", "p99_ms", "error_pct"]
        and ticks and all("p99_ms" in t for t in ticks), s, "r8")
    s = app("r9", "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -n 100 -c 4,x,"
            "loadlimits:-:300:2000:5,x,runload,loadwait,x,dump" % base)
    add("R9 With both p95 and p99 limits there are two charts, each with its limit",
        "load_chart=p95 limit=Some(300.0) + p99 limit=Some(2000.0)\n" in s, s, "r9")

    def limits_run(home, path, cmd, limits, tail="runload,loadwait,x,dump"):
        return app(home, "sample,tab:1,seturl:%s%s,x,newload:1,close,loadcmd:%s,x,loadlimits:%s,x,%s"
                   % (base, path, cmd, limits, tail))

    def limit_json(metric):
        try:
            j = json.loads(read(saved("json")))
        except (ValueError, OSError):
            return {}, {}
        return j, next((l for l in j.get("limits", []) if l.get("metric") == metric), {})

    # Calls take ~40 ms: a 10 ms p99 limit fails, on p99 alone.
    s = limits_run("r10", "/sleep/40", "oha -n 40 -c 4", "-:-:10:-", "runload,loadwait,x,exportreport:json,x,x,dump")
    j, l = limit_json("p99_ms")
    add("R10 Negative: p99 over its limit fails the run, the reason names p99",
        re.search(r"Failed · p99 \d+ ms ≥ 10 ms", field(s, "load_runs")) and "load_chart=p99 limit=Some(10.0)" in s
        and j.get("verdict") == "failed" and l.get("pass") is False, s, "r10")
    s = limits_run("r11", "/sleep/40", "oha -n 40 -c 4", "10:-:-:-")
    add("R11 Negative: average over its limit fails the run (p99 off)",
        re.search(r"Failed · avg \d+ ms ≥ 10 ms", field(s, "load_runs")) and "load_chart=p95 limit=None" in s, s, "r11")
    s = limits_run("r12", "/users/1", "oha -n 100 -c 4", "-:-:2000:0")
    add("R12 Edge: errors limited to 0% fail when any call fails",
        "Failed · errors 4% > 0%" in field(s, "load_runs"), s, "r12")
    s = limits_run("r13", "/clean", "oha -n 100 -c 4", "-:-:2000:0")
    add("R13 Edge: errors limited to 0% pass when no call fails",
        "Passed" in field(s, "load_runs") and "failed=0" in field(s, "load_runs"), s, "r13")
    s = limits_run("r14", "/users/1", "oha -n 100 -c 4", "-:-:-:-", "runload,loadwait,x,exportreport:json,x,x,dump")
    j, _ = limit_json("p99_ms")
    add("R14 Edge: every limit off passes, charts p95 without a limit line",
        "Passed" in field(s, "load_runs") and "load_chart=p95 limit=None" in s and j.get("limits") == [], s, "r14")
    s = limits_run("r15", "/users/1", "oha -z 60s -c 2", "-:-:2000:-", "runload,x,x,stopload,loadwait,x,dump")
    add("R15 Edge: a run stopped early still charts p99",
        "Stopped" in field(s, "load_runs") and "load_chart=p99 limit=Some(2000.0)" in s, s, "r15")
    yaml = "".join(read(p) for p in glob.glob(os.path.join(d, "r8", "workspace", "tests", "load", "*.yaml")))
    add("R16 Edge: the saved load test keeps p99 and leaves p95 out",
        "p99_ms: 2000" in yaml and "avg_ms: 3000" in yaml and "p95_ms" not in yaml, yaml, "r8")

    def headline(s):
        return field(s, "load_runs")

    # Every 50th call is slow: the average stays low, p99 catches the spike.
    s = limits_run("r17", "/spike", "oha -n 200 -c 1", "50:-:50:-")
    add("R17 Negative: a rare spike fails p99 while the average passes",
        re.search(r"Failed · p99 \d+ ms ≥ 50 ms", headline(s)) and "avg " not in headline(s), s, "r17")
    s = limits_run("r18", "/sleep/40", "oha -n 40 -c 4", "-:10:2000:-", "runload,loadwait,x,exportreport:json,x,x,dump")
    j, l99 = limit_json("p99_ms")
    _, l95 = limit_json("p95_ms")
    add("R18 Negative: p95 over its limit fails even when p99 passes",
        re.search(r"Failed · p95 \d+ ms ≥ 10 ms", headline(s)) and l95.get("pass") is False and l99.get("pass") is True
        and "load_chart=p95 limit=Some(10.0) + p99 limit=Some(2000.0)" in s, s, "r18")
    s = limits_run("r19", "/sleep/40", "oha -n 40 -c 4", "-:10:10:-", "runload,loadwait,x,exportreport:json,x,x,dump")
    j, l99 = limit_json("p99_ms")
    _, l95 = limit_json("p95_ms")
    add("R19 Negative: p95 and p99 both over: failed, both limits marked failed",
        "Failed · p95 " in headline(s) and l95.get("pass") is False and l99.get("pass") is False
        and j.get("verdict") == "failed", s, "r19")
    s = limits_run("r20", "/users/1", "oha -n 100 -c 4", "-:-:2000:4")
    add("R20 Edge: errors exactly at the limit (4% ≤ 4%) pass",
        "Passed" in headline(s) and "failed=4" in headline(s), s, "r20")
    s = limits_run("r21", "/users/1", "oha -n 100 -c 4", "-:-:2000:3.9")
    add("R21 Negative: errors just over the limit fail, with the limit's decimals (4.0% > 3.9%)",
        "Failed · errors 4.0% > 3.9%" in headline(s), s, "r21")
    s = limits_run("r22", "/users/1", "oha -n 100 -c 4", "3000:-:2000:5",
                   "runload,loadwait,x,exportreport:summary,x,x,dump")
    summary = read(os.path.join(out, "summary.txt"))
    add("R22 Copy summary has average, p95 and p99",
        re.search(r"avg \d+ ms · p95 \d+ ms · p99 \d+ ms · errors 4%", summary), summary or s, "r22")
    s = limits_run("r23", "/users/1", "oha -z 20s -c 2", "-:-:2000:-",
                   "runload,x,x,x,dump:live,stopload,loadwait,x,dump")
    live = read(os.path.join(d, "r23", "state-live.txt"))
    add("R23 While running, the live chart already follows the p99 limit",
        "load_live_chart=p99 limit=Some(2000.0)" in live and "running=true" in live, live, "r23")
    # A report keeps the limits it ran with, even after the test changes.
    s = limits_run("r24", "/users/1", "oha -n 100 -c 4", "-:-:2000:-",
                   "runload,loadwait,x,loadconfig,loadlimits:-:300:-:-,x,openrun:0,x,dump")
    add("R24 Edge: an old report keeps its p99 chart after the limits change to p95",
        "load_chart=p99 limit=Some(2000.0)" in s, s, "r24")
    # A restart keeps the limits: the next run is judged on p99 again.
    s = app("r8", "tests,x,runload,loadwait,x,dump")
    add("R25 Edge: after a restart the p99-only limit still applies",
        "load_chart=p99 limit=Some(2000.0)" in s and field(s, "load_runs").count("Passed") == 2, s, "r8")
    # 4% errors against a 3.96% limit: both would round to "4%".
    s = limits_run("r27", "/users/1", "oha -n 100 -c 4", "-:-:-:3.96", "runload,loadwait,x,exportreport:json,x,x,dump")
    _, le = limit_json("error_pct")
    add("R27 Edge: a rate just over a limit that rounds the same reads 4.00% > 3.96%",
        "Failed · errors 4.00% > 3.96%" in headline(s) and le.get("max") == 3.96 and le.get("pass") is False,
        s, "r27")
    # A run saved before p99 was kept per second: its report falls back to p95.
    runs = glob.glob(os.path.join(d, "r24", "**", "load_runs.jsonl"), recursive=True)
    if runs:
        text = re.sub(r',"p99_ms":[-\d.e+]+\}', "}", read(runs[0]))
        open(runs[0], "w", encoding="utf-8", newline="").write(text)
    s = app("r24", "tests,x,openrun:0,x,dump")
    add("R26 Edge: an older run without p99 per second still opens, on p95",
        runs and "load_chart=p95 limit=None" in s and "Passed" in headline(s), s, "r24")

    # A functional run's report.
    s = app("r7", "sample,tab:1,seturl:%s/users/1,x,addtest:1,runtest,x,x,x,x,exportreport:json,x,x,exportreport:html,x,x,dump" % base)
    try:
        j = json.loads(read(saved("json")))
    except (ValueError, OSError):
        j = {}
    add("R7 A functional run exports as a Scenario Test report",
        j.get("kind") == "scenario_test" and j.get("title") == "Funnel Report - Scenario Test" and j.get("steps"),
        s, "r7")
    page = read(saved("html")) if saved("html") else ""
    add("R7h A functional run exports as an HTML Scenario test report",
        "Scenario test report" in page and "<h2>Steps</h2>" in page and "Second by second" not in page, s, "r7")
    return results


def load_cases(tmp):
    """Load tests (screens 19–20) against a server on this machine."""
    results = []
    base = load_server()
    home = os.path.join(tmp, "load")
    s = run_app(home, "sample,tab:1,seturl:%s/users/1,x,newload:1,close,loadcmd:oha -n 300 -c 10 -t 5s,x,dump" % base)
    yaml = "".join(read(p) for p in glob.glob(os.path.join(home, "workspace", "tests", "load", "*.yaml")))
    results.append(("60 Load test from a request, filled from an oha command",
                    "Get user · load stop=Requests(300) c=10" in field(s, "load_tests")
                    and "127.0.0.1" in field(s, "load_preview") and "stop:\n  requests: 300" in yaml, s, home))

    s = run_app(home, "tests,x,runload,loadwait,x,dump")
    runs = field(s, "load_runs")
    results.append(("61 Load test runs every call and reports statuses and pass/fail",
                    "count=300 failed=12" in runs and "503 Service Unavailable" in runs
                    and "Failed · errors 4% > 1%" in runs and "report=true" in s, s, home))

    s = run_app(home, "tests,x,loadconfig,loadcmd:oha -z 60s -c 4,x,runload,x,x,stopload,loadwait,x,dump")
    results.append(("62 Load test Stop ends the run and keeps a report",
                    "#2 Stopped" in field(s, "load_runs") and "running=false" in s, s, home))

    s = run_app(home, "tests,x,loadconfig,loadcmd:oha -z 60s -c 4,x,runload,x,x,x,x,terminal:open,x,dump:live,stopload,loadwait,x,dump")
    live = read(os.path.join(home, "state-live.txt"))
    results.append(("62b The Terminal has a line per second, then says how the test ended",
                    " requests" in field(live, "terminal_last") and "terminal_open=true" in live
                    and "Stopped after" in field(s, "terminal_last"), s, home))

    h = os.path.join(tmp, "load-grpc")
    s = run_app(h, "sample,tab:0,setaddr:{grpc},x,x,newload:0,close,loadcmd:ghz --insecure -n 40 -c 4 --connections 2,x,runload,loadwait,x,dump")
    results.append(("63 gRPC load test over shared connections",
                    "Passed count=40 failed=0" in field(s, "load_runs"), s, h))

    h = os.path.join(tmp, "load-grpc-refused")
    os.makedirs(h, exist_ok=True)
    message = os.path.join(h, "message.json")
    with open(message, "w") as f:
        f.write('{"greeting":"refuse:not allowed"}')
    s = run_app(h, "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x,x,newload:0,close,loadcmd:ghz --insecure -n 20 -c 2,x,runload,loadwait,x,dump" % message)
    saved = read(os.path.join(h, "load_runs.jsonl"))
    results.append(("63b gRPC load test keeps each status and the server's own error text with its count",
                    "INVALID_ARGUMENT" in field(s, "load_runs") and "count=20 failed=20" in field(s, "load_runs")
                    and '["rpc error: code = InvalidArgument desc = not allowed",20]' in saved, s + saved[-600:], h))

    for name in ("Concurrency", "Rate limit", "Ramp-up", "p95 latency", "p99 latency"):
        # A home each, and a step more than it needs: the form must be drawn before the pointer goes to it.
        h = os.path.join(tmp, "load-help-" + name.split()[0])
        s = run_app(h, "sample,newload:1,close,x,x,dump:before,hoveron:help:%s,x,x,dump:hover,clickon:help:%s,x,x,dump" % (name, name))
        seen = [field(read(os.path.join(h, "state-%s.txt" % k)), "tooltips") for k in ("before", "hover")]
        results.append(("64 The ? next to %s explains it on hover and still after a click" % name,
                        seen == ["0", "1"] and field(s, "tooltips") == "1", s, h))
    return results


def tool_server():
    """A local server for the ways from a response into Tools; keeps the paths it was asked for."""
    import base64
    import threading
    import time
    got = []
    png = base64.b64encode(tiny_png(2, 1)).decode()
    bodies = {
        # Pretty-printed: line 2 is text, line 3 a plain word, line 4 an image.
        "/values": ("application/json", '{"a":{"b_text":"%s","c_word":"test","d_file":"%s"}}'
                    % (base64.b64encode(b'{"user":"dina"}').decode(), png)),
        "/one": ("application/json", '{"a":{"status":"pending"}}'),
        "/two": ("application/json", '{"a":{"status":"paid"}}'),
        "/three": ("application/json", '{"a":{"status":"sent"}}'),
        "/html": ("text/html", "<html>\n<body>hi</body>\n</html>"),
        "/huge": ("text/plain", "".join("line %07d\n" % i for i in range(500_000))),  # 6.5 MB
        "/slow": ("application/json", '{"slow":true}'),
    }

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            got.append(self.path)
            if self.path == "/slow":
                time.sleep(4)
            ctype, body = bodies.get(self.path, ("application/json", '{"ok":true}'))
            body = body.encode()
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_POST = do_GET

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], got


def tiny_png(width, height):
    """A valid RGB image without any library."""
    import struct
    import zlib

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\0" + b"\xe4\xac\x59" * width for _ in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def rust_text(text):
    """How state.txt writes a string."""
    for a, b in (("\\", "\\\\"), ('"', '\\"'), ("\n", "\\n"), ("\r", "\\r"), ("\t", "\\t")):
        text = text.replace(a, b)
    return '"%s"' % text


def tool_cases(tmp, platform=None):
    """Tools: Text Diff (JSON, SQL, text), Base64 text, Base64 to file and
    File to Base64; every way in, limits, wrong input, and that nothing is saved."""
    import base64
    import io
    import zipfile
    results = []
    d = os.path.join(tmp, "tools" + (platform or ""))
    src, out_dir = os.path.join(d, "src"), os.path.join(d, "saved")
    os.makedirs(src, exist_ok=True)
    os.makedirs(out_dir, exist_ok=True)
    base, got = tool_server()
    tag = " (windows)" if platform else ""
    b64 = lambda data: base64.b64encode(data).decode()

    def file(name, data):
        path = os.path.join(src, name)
        with open(path, "wb") as f:
            f.write(data if isinstance(data, bytes) else data.encode("utf-8"))
        return path

    def app(home, script, wait=800):
        # "Save as…" writes here instead of opening a dialog.
        env = {"FUNNEL_REPORT_DIR": os.path.join(out_dir, home)}
        os.makedirs(env["FUNNEL_REPORT_DIR"], exist_ok=True)
        if platform:
            env["FUNNEL_PLATFORM"] = platform
        return run_app(os.path.join(d, home), script, wait, env=env)

    def add(name, ok, s, home):
        results.append((name + tag, bool(ok), s, os.path.join(d, home)))

    def kept(home, name):
        return read(os.path.join(d, home, "state-%s.txt" % name))

    def saved(home, name):
        try:
            with open(os.path.join(out_dir, home, name), "rb") as f:
                return f.read()
        except FileNotFoundError:
            return None

    def part(s, key, inside):
        """`inside=` within a line such as tool_result=Some("changed=1 …")."""
        m = re.search(r"\b%s=(\S+)" % inside, field(s, key))
        return m.group(1).rstrip('")') if m else ""

    def two(left, right, after="key:cmd+Enter,toolwait,x,", before=""):
        return ("tools,x,%stoolfile:left:%s,toolfile:right:%s,x,toolwait,%sdump" % (before, left, right, after))

    counts = lambda s: tuple(part(s, "tool_result", k) for k in ("changed", "added", "removed"))
    left_json = '{"id":"ord_8F2K","status":"pending","total":1.10,"items":[{"qty":2,"sku":"KG"}],"retry":30}'
    right_json = '{"status":"paid","id":"ord_8F2K","items":[{"sku":"KG","qty":3}],"total":1.10,"note":"x"}'
    A, B = file("a.json", left_json), file("b.json", right_json)

    # ---- ways in
    s = app("i1", "sample,click:32:378,x,x,dump")
    add("T1 The Tools icon opens Text Diff", field(s, "section") == "Tools" and field(s, "tool").startswith("TextDiff"), s, "i1")
    s = app("i2", "tools,x,clickon:Base64 text,x,dump:codec,clickon:Base64 to file,x,dump:decode,"
                  "clickon:File to Base64,x,dump:encode,clickon:Text Diff,x,dump")
    add("T2 The sidebar switches between the four tools",
        field(kept("i2", "codec"), "tool").startswith("Codec") and field(kept("i2", "decode"), "tool").startswith("Decode")
        and field(kept("i2", "encode"), "tool").startswith("Encode") and field(s, "tool").startswith("TextDiff"), s, "i2")
    s = app("i3", "sample,palette,x,typetext:File to Base64,x,key:Enter,x,dump")
    add("T3 Command palette: Tools: File to Base64",
        field(s, "section") == "Tools" and field(s, "tool").startswith("Encode") and field(s, "dialog") == "none", s, "i3")
    s = app("i4", "sample,tool:decode,x,tab:0,x,dump:away,tools,x,dump")
    add("T4 Tools opens on the tool used last", 
        field(kept("i4", "away"), "section") == "Collections" and field(s, "section") == "Tools"
        and field(s, "tool").startswith("Decode"), s, "i4")
    s = app("i5", "sample,tab:1,seturl:%s/never-sent,tools,x,key:cmd+Enter,x,x,tool:codec,x,key:cmd+Enter,x,x,dump" % base)
    add("T5 Cmd+Enter in Tools never sends the request behind it", "/never-sent" not in got, s, "i5")
    s = app("i6", "sample,tab:1,seturl:%s/slow,send,tools,key:Escape,x,x,x,x,x,x,dump" % base)
    add("T6 Esc in Tools doesn't cancel a request being sent", field(s, "response").startswith("200"), s, "i6")
    s = app("i7", "tools,x,drop:%s;%s,x,toolwait,x,dump:diff,tab:0,sample,x,tab:0,x,drop:%s,x,x,dump" % (A, B, fx("orders.proto")))
    diff = kept("i7", "diff")
    add("T7 Two files dropped on Text Diff fill both sides; elsewhere a drop still opens Import",
        field(diff, "tool_left_name") == '"a.json"' and field(diff, "tool_right_name") == '"b.json"'
        and field(diff, "dialog") == "none" and field(s, "dialog").startswith("import"), s + diff, "i7")

    # ---- Text Diff: JSON
    s = app("d1", two(A, B))
    add("T10 JSON: opened files are tidied, key order and exact numbers kept",
        '\\n  \\"total\\": 1.10' in field(s, "tool_left")
        and field(s, "tool_left").index("status") < field(s, "tool_left").index("total"), s, "d1")
    add("T11 JSON: the differences are counted, key order ignored",
        counts(s) == ("2", "1", "1") and part(s, "tool_result", "at") == "1/4", s, "d1")
    add("T12 JSON: the result has - and + lines",
        '\\n-   \\"status\\": \\"pending\\"' in field(s, "tool_found")
        and '\\n+   \\"status\\": \\"paid\\"' in field(s, "tool_found"), s, "d1")
    order_l, order_r = file("ol.json", '{"a":1,"b":2}'), file("or.json", '{ "b": 2, "a": 1 }')
    s = app("d2", two(order_l, order_r, "key:cmd+Enter,toolwait,x,dump:same,clickon:Ignore key order,x,toolwait,x,"))
    same = kept("d2", "same")
    add("T13 Only the order differs: says so; with Ignore key order off it compares again",
        "Only spacing and key order differ." in field(same, "tool_result")
        and "same=None" in field(s, "tool_result") and "ignore_order=false" in field(s, "tool_mode"), s + same, "d2")
    s = app("d3", two(order_l, order_r, "key:cmd+Enter,toolwait,x,toolastext,x,toolwait,x,"))
    add("T14 Compare as text shows what the formatting hid",
        field(s, "tool_mode").startswith("Text") and "same=None" in field(s, "tool_result"), s, "d3")
    s = app("d4", two(A, A))
    add("T15 The same file twice: no differences", "Both sides are the same." in field(s, "tool_result"), s, "d4")
    bad = file("bad.json", '{\n  "id": "é"\n  "tier": 1\n}')
    s = app("d5", two(bad, B, "x,dump:bad,key:cmd+Enter,x,x,"))
    note = field(kept("d5", "bad"), "tool_left_note")
    add("T16 Negative: broken JSON says the line and column, and the text stays as it was",
        "Invalid JSON: Line 3, column 3: expected" in note and field(s, "tool_left") == rust_text('{\n  "id": "é"\n  "tier": 1\n}'),
        s, "d5")
    add("T17 Negative: it can't be compared as JSON", field(s, "tool_result") == "None", s, "d5")
    s = app("d6", two(bad, B, "x,toolbanner:left,x,toolwait,x,"))
    add("T18 The banner's Compare as text compares it anyway",
        field(s, "tool_mode").startswith("Text") and field(s, "tool_result") != "None", s, "d6")
    s = app("d7", two(bad, B, "x,toolfocus:left,x,typetext:z,x,"))
    add("T19 Typing takes the banner away", field(s, "tool_left_note") == "None" and field(s, "tool_left").startswith('"z{'), s, "d7")
    s = app("d8", "tools,x,clickon:Auto format,x," + two(order_l, B, "")[len("tools,x,"):])
    add("T20 Auto format off: the text stays as it was opened",
        "auto=false" in field(s, "tool_mode") and field(s, "tool_left") == rust_text('{"a":1,"b":2}'), s, "d8")
    s = app("d9", "tools,x,clickon:Auto format,x,toolfile:left:%s,x,toolwait,key:cmd+shift+F,x,dump" % order_l)
    add("T21 Shift+Cmd+F formats on demand", field(s, "tool_left") == rust_text('{\n  "a": 1,\n  "b": 2\n}'), s, "d9")

    # ---- editing
    s = app("e1", "tools,x,x,typetext:[1],x,typetext: ,x,typetext:2,x,dump")
    add("T22 Opening Tools puts the cursor on the left; typing goes there", field(s, "tool_left") == '"[1] 2"', s, "e1")
    s = app("e2", "tools,x,x,pastetext:%s,x,x,dump" % order_l)
    add("T23 A paste in the editor is tidied and named",
        field(s, "tool_left") == rust_text('{\n  "a": 1,\n  "b": 2\n}') and field(s, "tool_left_name") == '"Pasted"', s, "e2")
    s = app("e3", "tools,x,x,typetext:[7],x,toolpaste:right:%s,x,x,dump" % order_l)
    add("T24 The right side's Paste link doesn't touch the left, which has the cursor",
        field(s, "tool_left") == '"[7]"' and '\\"a\\": 1' in field(s, "tool_right"), s, "e3")
    s = app("e4", two(A, B, "toolclear:left,x,dump:cleared,toastaction,x,"))
    cleared = kept("e4", "cleared")
    add("T25 Clear empties a side and Undo brings it back, name included",
        field(cleared, "tool_left") == '""' and "Left side cleared" in field(cleared, "toasts")
        and "ord_8F2K" in field(s, "tool_left") and field(s, "tool_left_name") == '"a.json"', s + cleared, "e4")
    s = app("e5", two(A, B, "toolfile:left:%s,x,toolwait,x,dump:new,toastaction,x," % order_l))
    add("T26 Opening another file over a side can be undone too",
        field(kept("e5", "new"), "tool_left_name") == '"ol.json"' and field(s, "tool_left_name") == '"a.json"', s, "e5")
    s = app("e6", two(A, B, "key:F6,x,dump:swapped,key:cmd+Enter,toolwait,x,dump:result,key:F6,x,toolwait,x,"))
    swapped, result = kept("e6", "swapped"), kept("e6", "result")
    add("T27 F6 swaps the sides, also in the result (which is compared again)",
        field(swapped, "tool_left_name") == '"b.json"' and counts(result) == ("2", "1", "1")
        and '\\n-   \\"note\\"' in field(result, "tool_found") and '\\n+   \\"note\\"' in field(s, "tool_found"), s, "e6")
    s = app("e7", two(A, B, "key:cmd+Enter,toolwait,x,dump:result,key:cmd+Enter,x,x,typetext:z,x,"))
    add("T28 Cmd+Enter goes back to editing, with the cursor on the left",
        field(kept("e7", "result"), "tool_result") != "None" and field(s, "tool_result") == "None"
        and field(s, "tool_left").startswith('"z{'), s, "e7")
    s = app("e8", "tools,x,toolfile:left:%s,x,toolwait,key:cmd+Enter,x,clickon:tool-compare,x,dump" % A)
    add("T29 Negative: one side empty compares nothing", field(s, "tool_result") == "None", s, "e8")
    s = app("e9", two(A, B, "clickon:tool-compare,x,toolwait,x,dump:result,clickon:tool-edit,x,"))
    add("T30 The Compare and Edit buttons do the same",
        counts(kept("e9", "result")) == ("2", "1", "1") and field(s, "tool_result") == "None", s, "e9")

    # ---- moving around the result
    s = app("n1", two(A, B, "key:cmd+Enter,toolwait,x,key:F7,x,dump:next,key:shift+F7,x,key:shift+F7,x,dump:wrapped,"
                            "clickon:tool-next,x,clickon:tool-next,x,dump:clicked,clickon:tool-previous,x,"))
    at = lambda name: part(kept("n1", name), "tool_result", "at")
    add("T31 F7, Shift+F7 and the arrows step through the differences and wrap around",
        (at("next"), at("wrapped"), at("clicked"), part(s, "tool_result", "at")) == ("2/4", "4/4", "2/4", "1/4"), s, "n1")
    s = app("n2", two(A, B, "key:cmd+Enter,toolwait,x,key:cmd+shift+R,x,"))
    add("T32 Shift+Cmd+R copies the result",
        field(s, "tool_copied").startswith('Some("  {') and "Copied to clipboard" in field(s, "toasts"), s, "n2")
    lines = ["line %d" % i for i in range(60)]
    other = list(lines)
    other[30] = "line 30 changed"
    L1, L2 = file("l1.txt", "\n".join(lines)), file("l2.txt", "\n".join(other))
    text_mode = "clickon:seg-Text,x,"
    s = app("n3", two(L1, L2, "key:cmd+Enter,toolwait,x,x,dump:folded,clickon:tool-fold,x,", text_mode))
    folded = kept("n3", "folded")
    add("T33 Unchanged lines fold, and a click opens them",
        part(folded, "tool_result", "folds") == "2" and part(s, "tool_result", "folds") == "1"
        and counts(s) == ("1", "0", "0"), s + folded, "n3")

    # ---- SQL and text
    q1 = file("q1.sql", "select o.id , c.email from orders o where o.status='pending' limit 50")
    q2 = file("q2.sql", "SELECT o.id, c.email\nFROM orders o\nWHERE o.status = 'paid' LIMIT 100")
    sql_mode = "clickon:seg-SQL,x,"
    s = app("q1", two(q1, q2, before=sql_mode))
    add("T40 SQL: both sides are tidied, so only real changes show",
        field(s, "tool_left").startswith(rust_text("SELECT\n  o.id,\n  c.email\nFROM")[:-1]) and counts(s) == ("2", "0", "0"), s, "q1")
    q3 = file("q3.sql", "SELECT O.ID from x")
    q4 = file("q4.sql", "select O.ID\nFROM x")
    s = app("q2", two(q3, q4, before=sql_mode))
    add("T41 SQL: keyword case and spacing alone are no difference", "Both sides are the same." in field(s, "tool_result"), s, "q2")
    open_quote = file("q5.sql", "SELECT id\nFROM o\nWHERE o.status = 'pending")
    s = app("q3", two(open_quote, q2, "x,", sql_mode))
    add("T42 Negative: a quote that never closes says where",
        "Unclosed quote: Line 3, column 18" in field(s, "tool_left_note"), s, "q3")
    dialects = file("q6.sql", "SELECT $$it's$$, 'it''s', 'C:\\', \"a'b\", `c\"d` -- it's\nFROM t WHERE a = {{id}} AND b = :b")
    s = app("q4", two(dialects, q2, before=sql_mode))
    add("T43 Edge: dialect quotes, comments and {{variables}} aren't errors and keep their text",
        field(s, "tool_left_note") == "None" and field(s, "tool_result") != "None" and "{{id}}" in field(s, "tool_left")
        and "$$it's$$" in field(s, "tool_left") and "'it''s'" in field(s, "tool_left"), s, "q4")
    s = app("q5", two(bad, B, "x,dump:json,clickon:seg-Text,x,"))
    add("T44 Switching the mode takes a JSON error away",
        "Invalid JSON" in field(kept("q5", "json"), "tool_left_note") and field(s, "tool_left_note") == "None", s, "q5")
    crlf, lf = file("crlf.txt", b"a\r\nb\r\n"), file("lf.txt", b"a\nb\n")
    s = app("x1", two(crlf, lf, before=text_mode))
    add("T45 Text: line endings alone are no difference", "Only line endings differ." in field(s, "tool_result"), s, "x1")
    odd = file("odd.txt", "Ünï ☕ 日本\n\ttab\n" + "x" * 5000)
    odd2 = file("odd2.txt", "Ünï ☕ 中国\n\ttab\n" + "x" * 4999 + "y")
    s = app("x2", two(odd, odd2, before=text_mode))
    add("T46 Edge: Unicode, tabs and a 5,000-character line compare without trouble", counts(s) == ("2", "0", "0"), s, "x2")
    bom = file("bom.json", b"\xef\xbb\xbf" + b'{"a":1}')
    s = app("x3", two(bom, order_l, ""))
    add("T47 Edge: a byte-order mark is dropped", field(s, "tool_left") == rust_text('{\n  "a": 1\n}'), s, "x3")

    # ---- limits
    many = ["{ \"id\": %d }" % i for i in range(60_000)]
    few = list(many)
    few[40_000] = "{ \"id\": -1 }"
    M1, M2 = file("m1.txt", "\n".join(many)), file("m2.txt", "\n".join(few))
    s = app("l1", two(M1, M2, "key:cmd+Enter,x,toolwait,x,x,", text_mode))
    add("T50 One change in 60,000 lines still lines up",
        "aligned=true" in field(s, "tool_result") and counts(s) == ("1", "0", "0"), s, "l1")
    W1 = file("w1.txt", "\n".join("a%d" % i for i in range(2100)))
    W2 = file("w2.txt", "\n".join("b%d" % i for i in range(2100)))
    s = app("l2", two(W1, W2, "key:cmd+Enter,x,toolwait,x,", text_mode))
    add("T51 Edge: too many different lines aren't aligned, but are shown",
        "aligned=false" in field(s, "tool_result") and counts(s) == ("0", "2100", "2100")
        and part(s, "tool_result", "at") == "1/1", s, "l2")
    big = file("big.txt", b"x" * (5 * 1024 * 1024 + 1))
    s = app("l3", two(big, B, "x,"))
    add("T52 Negative: a text file over 5 MB is refused, with its size",
        "Too large: big.txt is 5.0 MB. Text Diff opens files up to 5.0 MB. [Choose another" in field(s, "tool_left_note")
        and field(s, "tool_left") == '""', s, "l3")
    s = app("l3b", "tools,x,x,pastetext:%s,x,x,dump" % big)
    add("T52a Negative: pasting over 5 MB with the cursor in the editor is refused too",
        "Too large: The text is 5.0 MB. The limit is 5.0 MB." in field(s, "tool_left_note")
        and field(s, "tool_left") == '""', s, "l3b")
    picture = file("logo.png", tiny_png(3, 2))
    s = app("l4", two(picture, B, "x,"))
    add("T53 Negative: a file that isn't text says so", "Not text: logo.png isn't UTF-8 text." in field(s, "tool_left_note"), s, "l4")
    s = app("l5", two(os.path.join(src, "gone.json"), B, "x,"))
    add("T54 Negative: a file that isn't there says why", "Couldn't open" in field(s, "toasts"), s, "l5")
    empty = file("empty.txt", b"")
    s = app("l6", two(empty, B, "key:cmd+Enter,x,"))
    add("T55 Edge: an empty file opens and compares nothing", field(s, "tool_result") == "None" and field(s, "dialog") == "none", s, "l6")
    deep = file("deep.json", "[" * 5000 + "]" * 5000)
    s = app("l7", two(deep, B, "x,"))
    add("T56 Edge: JSON nested 5,000 deep is refused, not a crash", "nested too deeply" in field(s, "tool_left_note"), s, "l7")

    # ---- Base64 text
    words = '{"user":"dina"}\nKirim ☕'
    plain = file("plain.txt", words)
    out = lambda s: field(s, "tool_codec_output")
    to_decode = "tool:codec,x,clickon:seg-Decode,x,"
    s = app("c1", "tool:codec,x,toolpaste:codec:%s,x,x,key:cmd+shift+R,x,dump" % plain)
    add("T60 Encode: text on the left becomes Base64 on the right; Shift+Cmd+R copies it",
        out(s) == rust_text(b64(words.encode())) and field(s, "tool_codec_decode") == "false"
        and field(s, "tool_copied") == 'Some("%s")' % b64(words.encode()), s, "c1")
    coded = file("coded.txt", b64(words.encode()))
    s = app("c2", to_decode + "toolpaste:codec:%s,x,x,dump" % coded)
    add("T61 Decode: Base64 on the left becomes text on the right, Unicode included",
        out(s) == rust_text(words) and field(s, "tool_codec_decode") == "true", s, "c2")
    s = app("c3", "tool:codec,x,x,typetext:h,x,typetext:i,x,dump:hi,key:F6,x,dump:swapped,clickon:tool-swap,x,dump")
    hi, swapped = kept("c3", "hi"), kept("c3", "swapped")
    add("T62 Typing works at once; F6 and Swap turn the result into the input and back",
        out(hi) == '"aGk="' and field(swapped, "tool_codec") == '"aGk="' and out(swapped) == '"hi"'
        and field(swapped, "tool_codec_decode") == "true"
        and field(s, "tool_codec") == '"hi"' and out(s) == '"aGk="', s + hi + swapped, "c3")
    for i, (what, text, want) in enumerate([
            ("URL-safe", "Pj4_Pz8-", ">>???>"), ("a data URL", "data:text/plain;base64,aGk=", "hi"),
            ("wrapped lines", "aG\r\nVs\n bG8=", "hello"), ("no padding", "aGVsbG8", "hello")]):
        f = file("form%d.txt" % i, text)
        s = app("c4%d" % i, to_decode + "toolpaste:codec:%s,x,x,dump" % f)
        add("T63 Decode takes " + what, out(s) == rust_text(want), s, "c4%d" % i)
    wrong = file("wrong.txt", "YWJj\nYW%j")
    s = app("c5", to_decode + "toolpaste:codec:%s,x,x,toolbanner:codec,x,x,typetext:Z,x,dump:typed,"
                              "toolpaste:codec:%s,x,x,dump" % (wrong, wrong))
    add("T64 Negative: a wrong character is placed, and Go to it puts the cursor before it",
        "Not Base64: Character 8 (line 2, column 3): \\\"%\\\" isn't allowed. [Go to it]" in field(s, "tool_codec_note")
        and field(kept("c5", "typed"), "tool_codec") == rust_text("YWJj\nYWZ%j"), s, "c5")
    s = app("c6", to_decode + "toolpaste:codec:%s,x,x,dump:ok,toolfocus:codec,x,typetext:%%,x,key:F6,x,dump" % coded)
    add("T65 Negative: an error empties the old result, and there is nothing to swap",
        out(kept("c6", "ok")) == rust_text(words) and out(s) == '""'
        and field(s, "tool_codec_decode") == "true" and field(s, "tool_codec").startswith('"%'), s, "c6")
    cut = file("cut.txt", "YWJjY")
    s = app("c7", to_decode + "toolpaste:codec:%s,x,x,dump:cut,clickon:seg-Encode,x,x,dump" % cut)
    add("T66 Negative: Base64 that stops early says so; picking Encode keeps the text and works it out again",
        "Cut short" in field(kept("c7", "cut"), "tool_codec_note") and field(s, "tool_codec") == '"YWJjY"'
        and field(s, "tool_codec_note") == "None" and out(s) == rust_text(b64(b"YWJjY")), s, "c7")
    image = file("image.b64", b64(tiny_png(3, 2)))
    s = app("c8", to_decode + "toolpaste:codec:%s,x,x,dump:note,toolbanner:codec,x,toolwait,x,dump" % image)
    add("T67 Bytes that aren't text say what they are, and Open as file takes them along",
        "Not text: These bytes look like PNG. [Open as file]" in field(kept("c8", "note"), "tool_codec_result")
        and field(s, "tool").startswith("Decode") and "Png" in field(s, "tool_decoded"), s, "c8")
    s = app("c9", "tool:codec,x,toolfile:codec:%s,x,toolwait,x,dump:big,toolbanner:codec,x,toolwait,x,dump" % big)
    add("T68 Text over 5 MB is refused; its banner opens it in File to Base64",
        "[Use File to Base64]" in field(kept("c9", "big"), "tool_codec_note") and field(s, "tool").startswith("Encode")
        and "bytes=5242881" in field(s, "tool_encoded"), s, "c9")
    s = app("c10", "tool:codec,x,toolpaste:codec:%s,x,x,toolclear:codec,x,dump:cleared,toastaction,x,dump" % plain)
    add("T69 Clear empties both sides, and Undo works the result out again",
        field(kept("c10", "cleared"), "tool_codec") == '""' and out(kept("c10", "cleared")) == '""'
        and field(s, "tool_codec") == rust_text(words) and out(s) == rust_text(b64(words.encode())), s, "c10")

    # The divider is in the middle of the work area, 284 px from the left.
    s = app("c11", "tool:codec,x,toolpaste:codec:%s,x,x,drag:782:400:882:400,x,x,dump:moved,tool:left,x,dump:diff,"
                   "tool:codec,x,dblclick:882:400,x,x,dump" % plain)
    share = lambda st: float((re.search(r"split=Some\(([\d.]+)\)", field(st, "tool")) or [0, 0])[1])
    add("T69a The divider can be dragged, is the same in every tool, and a double-click puts it back",
        0.55 < share(kept("c11", "moved")) < 0.65 and share(kept("c11", "diff")) == share(kept("c11", "moved"))
        and "split=None" in field(s, "tool"), s, "c11")
    s = app("c12", "tool:codec,x,toolpaste:codec:%s,x,x,rclick:860:150,x,clickon:Copy all,x,dump:copied,"
                   "rclick:860:150,x,clickon:Use as input,x,x,dump" % plain)
    add("T69b Right-click on the result: Copy all, and Use as input swaps",
        field(kept("c12", "copied"), "tool_copied") == 'Some("%s")' % b64(words.encode())
        and field(s, "tool_codec") == rust_text(b64(words.encode())) and out(s) == rust_text(words), s, "c12")
    s = app("c12b", "tool:codec,x,toolpaste:codec:%s,x,x,rclick:900:600,x,clickon:Copy all,x,dump:result,"
                    "rclick:400:600,x,clickon:Copy all,x,dump" % plain)
    add("T69b2 Right-click works on the empty space too: under the result and in the input",
        field(kept("c12b", "result"), "tool_copied") == 'Some("%s")' % b64(words.encode())
        and field(s, "tool_copied") == "Some(%s)" % rust_text(words), s, "c12b")
    s = app("c13", two(A, B, "key:cmd+Enter,toolwait,x,x,drag:782:500:882:500,x,x,dump:moved,rclick:400:180,x,"
                             "clickon:Copy left line,x,"))
    add("T69c The result of Text Diff: the divider moves over it, and a right-click copies a line",
        0.55 < share(kept("c13", "moved")) < 0.65 and field(s, "tool_copied") == 'Some("{")', s, "c13")
    # Rows start at y 162 (22 px each); the right side's text at x 782 + 50.
    s = app("c15", two(A, B, "key:cmd+Enter,toolwait,x,x,drag:834:195:1000:195,x,copyevent,x,x,dump:right,"
                             "rclick:860:195,x,clickon:Copy selection,x,dump:menu,drag:336:173:450:195,x,copyevent,x,x,"
                             "dump:left,click:500:640,x,x,"))
    marked = lambda name: field(kept("c15", name), "tool_marked")
    add("T69e The result can be marked on the right and on the left, copied with Cmd+C or the menu, and let go",
        marked("right") == 'Some("  \\"id\\": \\"ord_8F2K\\",")' and field(kept("c15", "right"), "tool_copied") == marked("right")
        and marked("menu") == marked("right") and marked("left").startswith('Some("{\\n  ')
        and field(kept("c15", "left"), "tool_copied") == marked("left") and field(s, "tool_marked") == "None", s, "c15")
    s = app("c16", "tools,x,clickon:Auto format,x,toolfile:left:%s,x,toolwait,x,x,clickon:tool-format-0,x,x,dump:one,"
                   "clickon:seg-Text,x,x,dump" % order_l)
    add("T69f Format on one side tidies it without comparing",
        field(kept("c16", "one"), "tool_left") == rust_text('{\n  "a": 1,\n  "b": 2\n}')
        and field(s, "tool_result") == "None", s, "c16")
    s = app("c17", "tools,x,toolfile:left:%s,x,toolwait,x,x,rclick:500:600,x,clickon:Copy all,x,dump:copied,"
                   "rclick:500:600,x,clickon:Clear,x,x,dump" % M1)
    add("T69g Large text, which can't be edited, has the menu too",
        field(kept("c17", "copied"), "tool_copied").startswith('Some("{ \\"id\\": 0 }') and field(s, "tool_left") == '""', s, "c17")
    s = app("c18", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,rclick:1000:400,x,clickon:Save as…,x,x,dump"
            % file("menu.b64", b64(tiny_png(3, 2))))
    add("T69h Right-click on the file that was found saves it", saved("c18", "decoded.png") == tiny_png(3, 2), s, "c18")
    s = app("c14", "tool:codec,x,toolpaste:codec:%s,x,x,toolclear:codec,x,dump" % plain)
    add("T69d An emptied side is no longer called Pasted", field(s, "tool_codec_name") == '""', s, "c14")

    # ---- Base64 to file
    png = tiny_png(3, 2)
    book = io.BytesIO()
    with zipfile.ZipFile(book, "w") as z:
        z.writestr("[Content_Types].xml", "<x/>")
        z.writestr("xl/workbook.xml", "<workbook/>")
    letter = io.BytesIO()
    with zipfile.ZipFile(letter, "w") as z:
        z.writestr("word/document.xml", "<x/>")
    xls = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1" + b"\0" * 64 + "Workbook".encode("utf-16-le") + b"\0" * 64
    pdf = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n"
    for kind, ext, data, known in [
            ("Png", "png", png, True), ("Pdf", "pdf", pdf, True), ("Xlsx", "xlsx", book.getvalue(), True),
            ("Xls", "xls", xls, True), ("Gif", "gif", b"GIF89a" + b"\0" * 20, True),
            ("Webp", "webp", b"RIFF\0\0\0\0WEBPVP8 " + b"\0" * 8, True),
            ("Jpg", "jpg", b"\xff\xd8\xff\xe0" + b"\0" * 20, True),
            ("Other", "bin", letter.getvalue(), False)]:
        home = "f-" + ext
        f = file("as-%s.b64" % ext, b64(data))
        s = app(home, "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,key:cmd+S,x,x,dump" % f)
        add("T70 %s is found from its bytes and saved byte for byte" % ext.upper(),
            field(s, "tool_decoded_as") == '%s name="decoded.%s"' % (kind, ext)
            and ("None bytes" in field(s, "tool_decoded")) != known and saved(home, "decoded." + ext) == data, s, home)
    s = app("f-png", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump" % file("as-png.b64", b64(png)))
    add("T71 An image has its size and a preview", "size=Some((3, 2)) preview=true" in field(s, "tool_decoded"), s, "f-png")
    s = app("f-jpg", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump" % os.path.join(src, "as-jpg.b64"))
    add("T72 Edge: a broken image has no preview and still can be saved",
        "preview=false" in field(s, "tool_decoded") and saved("f-jpg", "decoded.jpg") is not None, s, "f-jpg")
    as_pdf = os.path.join(src, "as-pdf.b64")
    s = app("f1", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,tooltype:xlsx,x,dump:xlsx,key:cmd+S,x,tooltype:auto,x,dump" % as_pdf)
    add("T73 Choosing XLSX for a PDF renames it, doesn't convert it, and Auto goes back",
        field(kept("f1", "xlsx"), "tool_decoded_as") == 'Xlsx name="decoded.xlsx"' and saved("f1", "decoded.xlsx") == pdf
        and field(s, "tool_decoded_as") == 'Pdf name="decoded.pdf"', s, "f1")
    s = app("f2", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,toolname:Laporan Q3 ☕.pdf,x,key:cmd+S,x,x,dump" % as_pdf)
    add("T74 The file name can be typed",
        saved("f2", "Laporan Q3 ☕.pdf") == pdf and "File saved — Laporan Q3 ☕.pdf" in field(s, "toasts"), s, "f2")
    add("T74b The toast after saving is short (name, folder, size) and sits above the file name and Save as…, not on them",
        "/T/funnel-e2e" not in field(s, "toasts") and "Show in" in field(s, "toast_links")
        and (toast_height(s) or 999) < 130 and (toast_lift(s) or 0) > 140, s, "f2")
    # A folder already has the name: the write fails on every system. (A path
    # in the name no longer works: only its last part is used.)
    os.makedirs(os.path.join(out_dir, "f3", "taken.pdf"), exist_ok=True)
    s = app("f3", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,toolname:taken.pdf,x,key:cmd+S,x,x,dump" % as_pdf)
    add("T75 Negative: a save that fails says so", "Couldn't save" in field(s, "toasts"), s, "f3")
    s = app("f4", "tool:decode,x,toolpaste:decode:%s,x,toolwait,x,dump:ok,toolpaste:decode:%s,x,toolwait,x,key:cmd+S,x,dump" % (as_pdf, wrong))
    add("T76 Negative: bad Base64 takes the old file away, so nothing stale is saved",
        "Pdf" in field(kept("f4", "ok"), "tool_decoded") and field(s, "tool_decoded") == "None"
        and "Not Base64" in field(s, "tool_decode_note") and saved("f4", "decoded.pdf") is None, s, "f4")
    heavy = os.urandom(6 * 1024 * 1024)
    s = app("f5", "tool:decode,x,toolfile:decode:%s,x,toolwait,x,toolwait,key:cmd+S,x,x,dump" % file("heavy.b64", b64(heavy)), 2000)
    add("T77 8 MB of Base64 is decoded in the background and saved whole", saved("f5", "decoded.bin") == heavy, s, "f5")
    over = file("over.b64", b"QUJD" * (7 * 1024 * 1024))
    s = app("f6", "tool:decode,x,toolfile:decode:%s,x,toolwait,x,dump" % over)
    add("T78 Negative: Base64 of a file over 20 MB is refused", "Too large: over.b64 is 28.0 MB" in field(s, "tool_decode_note"), s, "f6")
    s = app("f7", "tool:decode,x,click:700:500,x,key:Escape,x,pastetext:%s,x,toolwait,x,dump" % as_pdf)
    add("T79 A paste with no cursor anywhere lands in the editor", "Pdf" in field(s, "tool_decoded"), s, "f7")

    # ---- File to Base64
    logo = file("logo-funnel.png", png)
    want = "data:image/png;base64," + b64(png)
    s = app("o1", "tool:encode,x,drop:%s,x,toolwait,x,key:cmd+shift+R,x,dump" % logo)
    add("T80 A dropped image becomes a data URL; Shift+Cmd+R copies it",
        field(s, "tool_output").startswith(rust_text(want)) and field(s, "tool_copied") == 'Some("%s")' % want, s, "o1")
    s = app("o2", "tool:encode,x,toolfile:encode:%s,x,toolwait,x,clickon:Data URL,x,dump:plain,clickon:seg-76,x,x,dump" % logo)
    wrapped = "\n".join(re.findall(".{1,76}", b64(png)))
    add("T81 Without Data URL it is plain Base64, and can be wrapped",
        field(kept("o2", "plain"), "tool_output").startswith(rust_text(b64(png)))
        and field(s, "tool_output").startswith(rust_text(wrapped)), s, "o2")
    s = app("o3", "tool:encode,x,toolfile:encode:%s,x,toolwait,x,dump" % big)
    add("T82 Edge: the copied text is all of it, not the part on screen",
        "len=%d" % (len("data:application/octet-stream;base64,") + 4 * ((5 * 1024 * 1024 + 1 + 2) // 3)) in field(s, "tool_output"), s, "o3")
    huge = file("huge.bin", b"\0" * (20 * 1024 * 1024 + 1))
    s = app("o4", "tool:encode,x,toolfile:encode:%s,x,toolwait,x,toolfile:encode:%s,x,toolwait,x,dump" % (logo, huge))
    add("T83 Negative: a file over 20 MB is refused, and the one before stays",
        "Too large: huge.bin is 20.0 MB. The limit is 20.0 MB." in field(s, "tool_encoded") and "Png" in field(s, "tool_encoded"), s, "o4")
    s = app("o5", "tool:encode,x,toolfile:encode:%s,x,toolwait,x,dump:empty,toolclear:encode,x,dump" % empty)
    add("T84 Edge: an empty file encodes without trouble, and Clear empties the page",
        "bytes=0" in field(kept("o5", "empty"), "tool_encoded") and field(s, "tool_encoded").startswith("None"), s, "o5")
    s = app("o6", "tool:encode,x,toolfile:encode:%s,x,toolwait,x,dump" % src)
    add("T85 Negative: a folder isn't opened", "Couldn't open" in field(s, "toasts") and field(s, "tool_encoded").startswith("None"), s, "o6")

    # ---- from a response (line 2 of the body is at y 295, as in the capture cases)
    ask = "sample,tab:1,seturl:%s%s,send,x,x,rclick:%d:%d,x,"
    s = app("r1", ask % (base, "/values", 940, 295) + "clickon:Decode Base64,x,x,dump")
    add("T90 Right-click a Base64 text value: Decode Base64 opens it as text, in the Decode direction",
        field(s, "section") == "Tools" and field(s, "tool").startswith("Codec")
        and field(s, "tool_codec_decode") == "true"
        and field(s, "tool_codec_output") == rust_text('{"user":"dina"}'), s, "r1")
    s = app("r2", ask % (base, "/values", 940, 339) + "clickon:Decode Base64,x,toolwait,x,dump")
    add("T91 Right-click a Base64 image: Decode Base64 opens it as a file",
        field(s, "tool").startswith("Decode") and "Png" in field(s, "tool_decoded"), s, "r2")
    s = app("r3", ask % (base, "/values", 940, 317) + "clickon:Decode Base64,x,x,dump")
    add("T92 Negative: a plain word has no Decode Base64", field(s, "section") == "Collections", s, "r3")
    again = "tab:1,seturl:%s%s,send,x,x,rclick:940:295,x,clickon:Open body in Text Diff,x,x,toolwait,x,"
    to_diff = "clickon:Open body in Text Diff,x,x,"
    s = app("r4", ask % (base, "/one", 940, 295) + to_diff + "dump:one," + again % (base, "/two") + "dump:two,"
            + again % (base, "/three") + "dump:three,toastaction,x,x,dump")
    one, second, third = kept("r4", "one"), kept("r4", "two"), kept("r4", "three")
    add("T93 Open body in Text Diff fills the left, then the right and compares",
        "pending" in field(one, "tool_left") and field(one, "tool_result") == "None"
        and "paid" in field(second, "tool_right") and counts(second) == ("1", "0", "0"), s + one + second, "r4")
    add("T94 With both sides filled the right is replaced, and Undo brings it back",
        "pending" in field(third, "tool_left") and "sent" in field(third, "tool_right")
        and "Right side replaced" in field(third, "toasts") and "paid" in field(s, "tool_right"), s + third, "r4")
    s = app("r5", ask % (base, "/html", 940, 273) + to_diff + "dump")
    add("T95 A body that isn't JSON can be compared too",
        field(s, "section") == "Tools" and "<body>hi</body>" in field(s, "tool_left"), s, "r5")
    s = app("r6", "sample,tab:1,seturl:%s/huge,send,x,x,x,rclick:940:420,x,%sx,dump" % (base, to_diff), 2000)
    add("T96 Edge: a response cut at 5 MB says only its start is here",
        "Large: Only the first 5.0 MB of this response is here." in field(s, "tool_left_note"), s, "r6")

    # ---- nothing is saved, nothing breaks
    secret = file("secret.json", '{"token":"tool-secret-9f2c"}')
    home = os.path.join(d, "p1")
    s = app("p1", "sample,tools,x,toolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,x,toolwait,x,"
                  "tool:codec,x,toolpaste:codec:%s,x,x,key:cmd+S,x,x,x,dump" % (secret, B, secret))
    found = []
    for root, _, files in os.walk(home):
        for name in files:
            if name.startswith("state") or name in ("shot.png", "stderr.txt"):
                continue
            with open(os.path.join(root, name), "rb") as f:
                data = f.read()
            if b"tool-secret" in data or b64(b'{"token":"tool-secret')[:20].encode() in data:
                found.append(name)
    add("T100 Nothing put into Tools is written to disk",
        "tool-secret" in field(s, "tool_codec") and not found, s + "\n".join(found), "p1")
    s = app("p1", "tools,x,dump")
    add("T101 After a restart Tools is empty", field(s, "tool_left") == '""' and field(s, "tool_codec") == '""', s, "p1")
    s = app("p2", "sample,winsize:1024:640,x,tools,x,toolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,x,toolwait,x,"
                  "key:cmd+Enter,x,tool:codec,x,toolpaste:codec:%s,x,clickon:seg-Decode,x,clickon:seg-Encode,x,key:F6,x,tool:decode,x,toolpaste:decode:%s,x,toolwait,x,"
                  "tool:encode,x,toolfile:encode:%s,x,toolwait,x,dump" % (bad, B, plain, image, logo))
    add("T102 Every tool draws at the minimum window size",
        field(s, "tool").startswith("Encode") and "Png" in field(s, "tool_decoded"), s, "p2")
    return results


def main():
    # A Windows console (cp1252) can't print the app's "≤" or "·": the
    # summary would stop at the first one, hiding the cases after it.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--offline", action="store_true", help="skip cases that need the internet")
    ap.add_argument("-k", default="", help="only cases whose name contains this text")
    ap.add_argument("-j", type=int, default=3, help="parallel app instances (default 3)")
    ap.add_argument("--keep", action="store_true", help="keep the temporary folders")
    ap.add_argument("--mac", action="store_true", help="skip the groups that repeat with the Windows look")
    ap.add_argument("--verbose", action="store_true", help="print all of a failed case's state")
    args = ap.parse_args()

    if not os.path.exists(BIN):
        sys.exit("Build first: cargo build -p funnel-desktop --features screenshot")
    if not os.path.exists(GRPC_BIN):
        sys.exit("Build first: cargo build -p funnel-infrastructure --example grpc_server")
    own_git_settings()
    tmp = tempfile.mkdtemp(prefix="funnel-e2e-")
    global GRPC
    GRPC = grpc_server(tmp)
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
    print("== cases: %d/%d passed" % (sum(r[1] for r in results), len(results)), flush=True)

    def group(name, run):
        # Each group reports as soon as it ends; one that breaks doesn't lose the others.
        if args.mac and name.endswith("(windows)"):
            return []
        try:
            got = run()
        except Exception as e:  # noqa: BLE001 - a broken group is a failed result, not a stopped run
            got = [("!! %s broke: %r" % (name, e), False, "", tmp)]
        print("== %s: %d/%d passed" % (name, sum(1 for r in got if r[1]), len(got)), flush=True)
        for r in got:
            if not r[1]:
                print("   FAIL " + r[0], flush=True)
        return got
    if not args.k or args.k.lower() in ("workspace", "git"):
        results += group("workspace", lambda: workspace_cases(tmp))
    if not args.k or args.k.lower() in ("envfile", "envfiles", "env", "export", "edge", "negative"):
        results += group("env_file", lambda: env_file_cases(tmp))
    if not args.k or args.k.lower() in ("banner", "response"):
        results += group("banner", lambda: banner_cases(tmp))
    if not args.k or args.k.lower() in ("tabs", "tab"):
        results += group("tab", lambda: tab_cases(tmp))
    if not args.k or args.k.lower() in ("capture", "saveenv", "env", "edge", "negative"):
        results += group("capture", lambda: capture_cases(tmp))
    if not args.k or args.k.lower() in ("branch", "branches", "git", "edge", "negative"):
        results += group("branch", lambda: branch_cases(tmp))
    if not args.k or args.k.lower() in ("update", "updates", "edge", "negative"):
        results += group("update", lambda: update_cases(tmp))
    if not args.k or args.k.lower() in ("audit", "fold", "schema", "history", "edge", "negative"):
        results += group("audit", lambda: audit_cases(tmp))
    if not args.k or args.k in ("layout", "tree", "divider", "edge"):
        results += group("layout", lambda: layout_cases(tmp))
        results += group("minimize", lambda: minimize_cases(tmp))
    if not args.k or args.k.lower() in ("grpc", "method", "picker", "edge", "negative"):
        results += group("method_search", lambda: method_search_cases(tmp))
    if not args.k or args.k.lower() in ("instance", "windows", "race"):
        results += group("instance", lambda: instance_cases(tmp))
    if not args.k or args.k.lower() in ("reopen", "tabs", "race"):
        results += group("reopen", lambda: reopen_cases(tmp))
    if not args.k or args.k.lower() in ("example", "examples", "saveresponse"):
        results += group("example", lambda: example_cases(tmp))
    if not args.k or args.k.lower() in "64 delete a variable from its row menu" or args.k in ("70", "71", "pointer"):
        results += group("pointer", lambda: pointer_cases(tmp))
    if not args.k or args.k.lower() in ("edge", "negative"):
        results += group("edge", lambda: edge_cases(tmp))
        results += group("git_edge", lambda: git_edge_cases(tmp))
    if not args.k or args.k.lower() in ("windows", "edge", "negative"):
        results += group("edge (windows)", lambda: edge_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("deep", "edge", "negative"):
        results += group("deep", lambda: deep_cases(tmp))
        results += group("deep (windows)", lambda: deep_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("proto", "imports"):
        results += group("proto_import", lambda: proto_import_cases(tmp))
    if not args.k or args.k.lower() in ("safety", "audit2", "edge", "negative"):
        results += group("safety", lambda: safety_cases(tmp))
    if not args.k or args.k.lower() in ("import", "imports", "remove", "edge", "negative"):
        results += group("import_remove", lambda: import_remove_cases(tmp))
    if not args.k or args.k.lower() in ("report", "reports", "load"):
        results += group("report", lambda: report_cases(tmp))
    if not args.k or args.k.lower() in ("load", "loadtest"):
        results += group("load", lambda: load_cases(tmp))
    if not args.k or args.k.lower() in ("git", "gitpanel"):
        results += group("git", lambda: git_cases(tmp))
    if not args.k or args.k.lower() in ("git", "discard", "eol", "crlf", "windows", "negative"):
        results += group("discard_eol", lambda: discard_eol_cases(tmp))
    if not args.k or args.k.lower() in ("git", "flow", "gitflow", "flowmac"):
        results += group("git_flow", lambda: git_flow_cases(tmp))
    if not args.k or args.k.lower() in ("git", "flow", "gitflow", "flowwin"):
        results += group("git_flow (windows)", lambda: git_flow_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("git", "repomenu"):
        results += group("repo_menu", lambda: repo_menu_cases(tmp))
        results += group("repo_menu (windows)", lambda: repo_menu_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("hardening", "edge", "negative"):
        results += group("hardening", lambda: hardening_cases(tmp))
        results += group("hardening (windows)", lambda: hardening_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("git", "design", "flow"):
        results += group("design", lambda: design_cases(tmp))
        results += group("design (windows)", lambda: design_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("git", "journey", "flow"):
        results += group("journey", lambda: journey_cases(tmp))
        results += group("journey (windows)", lambda: journey_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("git", "race"):
        results += group("race", lambda: race_cases(tmp))
        results += group("race (windows)", lambda: race_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("envpage", "env", "globals", "tabs", "edge", "negative"):
        results += group("env_page", lambda: env_page_cases(tmp))
    if not args.k or args.k.lower() in ("scripts", "script", "edge", "negative"):
        results += group("scripts", lambda: script_cases(tmp))
    if not args.k or args.k.lower() in ("stability", "hang", "race", "edge", "negative", "ws", "load"):
        results += group("stability", lambda: stability_cases(tmp))
    if not args.k or args.k.lower() in ("tools", "tool", "diff", "base64", "edge", "negative"):
        results += group("tools", lambda: tool_cases(tmp))
    if not args.k or args.k.lower() in ("tools", "toolswin"):
        results += group("tools (windows)", lambda: tool_cases(tmp, "windows"))
    if not args.k or args.k.lower() in ("privacy", "path", "paths"):
        results += group("privacy", lambda: privacy_cases(tmp))

    # Negative and edge cases of every feature (scripts/e2e_ne_*.py).
    import e2e_ne_common
    e2e_ne_common.H = sys.modules[__name__]
    import e2e_ne_data
    import e2e_ne_more
    import e2e_ne_requests
    import e2e_ne2
    import e2e_ne3
    import e2e_ne4_data
    import e2e_ne4_more
    import e2e_ne4_requests
    import e2e_ne5_app
    import e2e_ne5_data
    import e2e_ne5_more
    import e2e_ne5_requests
    import e2e_ne6
    for module in (e2e_ne_requests, e2e_ne_data, e2e_ne_more, e2e_ne2, e2e_ne3, e2e_ne4_requests, e2e_ne4_data, e2e_ne4_more,
                   e2e_ne5_requests, e2e_ne5_data, e2e_ne5_more, e2e_ne5_app, e2e_ne6):
        for name, keys, run in module.GROUPS:
            if not args.k or args.k.lower() in keys or args.k.lower() == name:
                results += group(name, lambda run=run: run(tmp))

    for what, script, details, home in CRASHES:
        results.append(("!! %s: %s" % (what, script[:90]), False, details, home))
    failed = [r for r in results if not r[1]]
    for name, ok, state, home in sorted(results):
        print(("PASS  " if ok else "FAIL  ") + name)
        if not ok:
            print("      data: " + home)
            for line in state.splitlines()[:None if args.verbose else 30 if name.startswith("!!") else 8]:
                print("      " + line[:140])
    print("\n%d/%d passed%s" % (len(results) - len(failed), len(results), " (offline)" if args.offline else ""))
    if failed or args.keep:
        print("Folders kept in " + tmp)
    else:
        shutil.rmtree(tmp, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
