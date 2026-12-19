"""A fifth round of negative and edge cases (data): what is kept
(collections, environments, capture, scripts, saved examples, tabs,
History). On top of e2e_ne_data.py, e2e_ne2.py, e2e_ne3.py and
e2e_ne4_data.py: at least ten negative and ten edge cases per feature, aimed
at where the code looked weakest (files changed by hand or by a teammate,
secrets on their way to disk, state that should not survive)."""

import datetime
import glob
import hashlib
import hmac
import http.server
import json
import os
import threading
import time
import uuid
from urllib.parse import urlsplit

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write
from e2e_ne4_data import everything, line, names, restart
from e2e_ne4_requests import (TABS4, W, alive, collection_yaml, failed, files, kept, more_server, request_yaml, resp, seed,
                              tabs, toasts)

SECRET = "staging-token-3f1a"  # the sample's {{token}} in Staging
SAMPLE5 = ["SayHello", "Get user", "Create session", "Logout", "Echo feed"]


def data_server():
    """A local HTTP server for what the other test servers have no answer
    for: an echo of the request, keys with dots, a login, odd bodies.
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
            head = parts[0]
            js = lambda v: json.dumps(v, ensure_ascii=False).encode()
            if head == "echo":  # what httpbin answers: the request, headers included
                self.reply(200, js({"method": self.command, "url": self.path, "headers": dict(self.headers.items()),
                                    "data": data.decode("utf-8", "replace")}))
            elif head == "dot":
                self.reply(200, b'{"a.b":"dotval","plain":1,"list[0]":"brk","nil":null}')
            elif head == "rootlist":
                self.reply(200, b'[{"id":7},{"id":8}]')
            elif head == "login":
                self.reply(200, js({"access_token": "at-ne5-SECRET", "token_type": "Bearer", "expires_in": 3600}),
                           extra=(("Set-Cookie", "sid=sid-ne5-SECRET; HttpOnly"),))
            elif head == "scalar":
                self.reply(200, b'"just text"')
            elif head == "dupkey":
                self.reply(200, b'{"k":1,"k":2}')
            elif head == "trailing":
                self.reply(200, b'{"a":"one"} trailing')
            elif head == "ndjson":
                self.reply(200, b'{"a":"one"}\n{"a":"two"}\n', "application/x-ndjson")
            elif head == "htmljson":
                self.reply(200, b'{"a":"asjson"}', "text/html")
            elif head == "unikey":
                self.reply(200, js({"ключ": "кир", "🚀": "rocket", "0": "zero", "items": [{"0": "inner"}]}))
            elif head == "deep":
                v = "bottom"
                for _ in range(100):
                    v = {"a": v}
                self.reply(200, js(v))
            elif head == "tail":  # a small value after 6 MB of another
                self.reply(200, b'{"d":"' + b"y" * (6 * 1024 * 1024) + b'","tail":"end"}')
            elif head == "code":
                self.reply(int(parts[1]), js({"v": "val-" + parts[1]}))
            elif head == "slow":
                time.sleep(float(parts[1]))
                self.reply(200, b'{"v":"late"}')
            elif head == "odd":  # line breaks YAML has opinions about
                self.reply(200, "a\u0085b c d﻿e\rf\tg  \n: |\n- x\n---\n...\n".encode(), "text/plain; charset=utf-8")
            else:
                self.reply(200, js({"ok": True, "method": self.command, "len": len(data)}))

        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = handle_any

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], rec


def strings(text):
    """A dumped list of texts as a Python list."""
    return C.json_list(text)


def collections_in(state):
    return [l for l in state.splitlines() if l.startswith("collection ")]


def when_open(home, mark, change):
    """Run `change()` once the app has reached the step `dump:<mark>`: a
    teammate's pull, an editor saving, while Funnel is open."""
    path = os.path.join(home, "state-%s.txt" % mark)

    def wait():
        for _ in range(900):
            if os.path.exists(path):
                time.sleep(0.3)
                change()
                return
            time.sleep(0.1)

    threading.Thread(target=wait, daemon=True).start()


def prime(home, steps="sample,x,dump"):
    """A first session, so the next one starts from files Funnel wrote itself."""
    return C.H.run_app(home, steps)


# -------------------------------------------------------------- Collections

def collection_cases(tmp):
    def seeded(name, text, steps="x,dump", mode="w"):
        def setup(home):
            seed(home, name, text, mode)
            return steps
        return setup

    def twins(home):
        # Written by a generator: the same name, ids that start alike.
        seed(home, "a74.yaml", collection_yaml("Twin74", request_yaml("t74a"), "aaaaaaaa-0000-4000-8000-000000000001"))
        seed(home, "b74.yaml", collection_yaml("Twin74", request_yaml("t74b"), "aaaaaaaa-0000-4000-8000-000000000002"))
        return "x,tab:0,renamereq:t74a2,x,palette,x,typetext:t74b,x,key:Enter,x,renamereq:t74b2,x,x,x"

    def pulled(steps, name):
        """The sample, and a request a teammate's pull adds to its file while Funnel is open."""
        def setup(home):
            prime(home)
            path = files(home)[0]
            theirs = "\n- node: request\n  id: %s\n  name: %s\n  protocol: http\n  method: GET\n  url: 'http://x.test/'\n" % (
                uuid.uuid4(), name)
            when_open(home, "open", lambda: write(path, C.H.read(path) + theirs))
            return steps
        return setup

    def locked(home):
        seed(home, "good77.yaml", collection_yaml("Good77", request_yaml("g77")))
        os.chmod(seed(home, "locked77.yaml", collection_yaml("Locked77", request_yaml("l77"))), 0)
        return "x,x,dump"

    def unlock(h):
        os.chmod(os.path.join(h, "workspace", "collections", "locked77.yaml"), 0o644)
        return True

    def readonly_folder(home):
        prime(home)
        os.chmod(os.path.join(home, "workspace", "collections"), 0o555)
        return "x,tab:1,renamereq:Renamed84,x,x,x,x,dump"

    def writable(h):
        os.chmod(os.path.join(h, "workspace", "collections"), 0o755)
        return True

    def body(name, text):
        def setup(home):
            return "sample,tab:2,setmsgfile:%s,x,x,x,dump" % write(os.path.join(home, name), text)
        return setup

    def two(steps):
        def setup(home):
            seed(home, "a85.yaml", collection_yaml("A85", request_yaml("a85req")))
            seed(home, "b85.yaml", collection_yaml("B85", request_yaml("b85req")))
            return steps
        return setup

    quoted = collection_yaml("Quoted71", request_yaml("q71"), '"%s"' % uuid.uuid4())
    upper = collection_yaml("Upper72", request_yaml("u72"), str(uuid.uuid4()).upper())
    commented = collection_yaml("Commented73", request_yaml("c73"), "%s  # the shop's" % uuid.uuid4())
    deep = "- node: request\n  id: %s\n  name: bottom78\n  protocol: http\n  method: GET\n  url: 'http://x.test/'\n" % uuid.uuid4()
    for i in range(300):
        deep = "- node: folder\n  id: %s\n  name: f%d\n  children:\n" % (uuid.uuid4(), i) + "".join(
            "  " + l + "\n" for l in deep.splitlines())
    deep = collection_yaml("Deep78", deep)
    header_note = collection_yaml("Newer80", request_yaml(
        "n80", extra="  headers:\n  - key: X-A\n    value: '1'\n    x_note: keepme80\n"))
    body_note = collection_yaml("Newer81", request_yaml(
        "n81", extra="  body:\n    kind: Json\n    json: '{}'\n    x_schema: keepme81\n"))
    newer82 = collection_yaml("Newer82", request_yaml("n82a", extra="  x_retry: 3\n") + request_yaml("n82b"))
    injected = "a79\n- node: request\n  name: injected79"
    rename3 = lambda a, b, c: "sample,tab:1,renamereq:%s,x,tab:2,renamereq:%s,x,tab:3,renamereq:%s,x,x,x" % (a, b, c)
    back = lambda *wanted: (lambda h, s: all(w in names(restart(h), "Shop Backend") for w in wanted))
    same_after_restart = lambda h, s: field(s, "req") != "" and field(restart(h), "req") == field(s, "req")

    def moved(home):
        seed(home, "newer83.yaml", collection_yaml("Newer83", request_yaml("n83a", extra="  x_retry: 3\n") + request_yaml("n83b")))
        seed(home, "other83.yaml", collection_yaml("Other83", request_yaml("o83")))
        return "x,moveto:n83a:Other83,x,x,x"

    cases = [
        ("CN71 Negative: a file named by hand whose id is in quotes, changed in Funnel, is still one collection after a restart",
         seeded("mine71.yaml", quoted, "x,tab:0,renamereq:q71b,x,x,x"),
         lambda h, s: (lambda again: len(collections_in(again)) == 1 and names(again, "Quoted71") == ["q71b"]
                       and len(files(h, pattern="*.y*ml")) == 1)(restart(h))),
        ("CN72 Negative: a file named by hand whose id is in capitals, deleted in Funnel, doesn't come back",
         seeded("mine72.yaml", upper, "x,deletecol:Upper72,x,confirm,x,x,x"),
         lambda h, s: (lambda again: "u72" not in again and files(h, pattern="*.y*ml") == [])(restart(h))),
        ("CN73 Negative: a file named by hand with a comment after its id, renamed in Funnel, is still one file",
         seeded("mine73.yaml", commented, "x,askrenamecol:Commented73,x,renameto:Renamed73,x,x,x"),
         lambda h, s: (lambda again: len(collections_in(again)) == 1 and '"c73"' in line(again, "Renamed73")
                       and len(files(h, pattern="*.y*ml")) == 1)(restart(h))),
        ("CN74 Negative: two collections with one name and ids that start alike: an edit in each loses neither", twins,
         lambda h, s: (lambda again: len(collections_in(again)) == 2 and "t74a2" in again and "t74b2" in again)(restart(h))),
        # known limit: autosave writes the collection as Funnel has it in memory, so what a pull changed on disk meanwhile is overwritten (Reload first, see CE83).
        ("CN75 Negative: a request a teammate's pull added while Funnel was open is written over when Funnel saves an edit",
         pulled("x,dump:open,x,x,x,tab:1,renamereq:mine75,x,x,x,dump", "theirs75"),
         lambda h, s: "mine75" in C.read_all(files(h)) and "theirs75" not in C.read_all(files(h))),
        ("CN77 Negative: a collection file that can't be read is named, the others load", locked,
         lambda h, s: unlock(h) and '"g77"' in line(s, "Good77") and "locked77" in toasts(s)),
        ("CN78 Negative: folders 300 deep: no crash, the file is left as it was", seeded("deep78.yaml", deep),
         lambda h, s: alive(s) and kept("deep78.yaml", deep)(h, s)),
        ("CN79 Negative: a request name with a line break and YAML in it makes no extra request",
         "sample,tab:1,renamereq:%s,x,x,x" % injected,
         lambda h, s: (lambda got: len(got) == 5 and injected in got)(names(restart(h), "Shop Backend"))),
        # known limit: a header row has no id to find it by after an edit, so a newer version's field inside one isn't written back.
        ("CN80 Negative: a newer version's field in a header row is dropped by an edit",
         seeded("newer80.yaml", header_note, "x,tab:0,renamereq:n80b,x,x,x"),
         lambda h, s: "name: n80b" in C.read_all(files(h)) and "x_note: keepme80" not in C.read_all(files(h))),
        ("CN81 Negative: a newer version's field inside the body is still there after an edit",
         seeded("newer81.yaml", body_note, "x,tab:0,renamereq:n81b,x,x,x"),
         lambda h, s: "name: n81b" in C.read_all(files(h)) and "x_schema: keepme81" in C.read_all(files(h))),
        ("CN82 Negative: a request with a newer version's field, deleted and brought back with Undo, still has it",
         seeded("newer82.yaml", newer82, "x,tab:0,delete,x,confirm,x,undo,x,x,x"),
         lambda h, s: names(restart(h), "Newer82") == ["n82a", "n82b"] and "x_retry: 3" in C.read_all(files(h))),
        ("CN83 Negative: a request moved to another collection keeps its newer version's field", moved,
         lambda h, s: "n83a" in names(restart(h), "Other83") and "x_retry: 3" in C.read_all(files(h))),
        ("CN84 Negative: a collections folder that can't be written: the rename says so, the file is as it was", readonly_folder,
         lambda h, s: writable(h) and alive(s) and "Can't" in toasts(s) and "Get user" in C.read_all(files(h))
         and len(files(h)) == 1),
        # ---- edge
        ("CE71 Edge: a body with lines that look like YAML entries and blank lines comes back unchanged",
         body("b71.json", "  indented first\n- node: request\n  id: x\n\n- id: y\nplain: |\n  block\n\n\nend"), same_after_restart),
        ("CE72 Edge: a body with spaces and tabs at line ends and lines of only | and > comes back unchanged",
         body("b72.json", "line1 \nline2\t\nkey: |\n- >\n|+\n  x \n"), same_after_restart),
        ("CE73 Edge: a body that ends in blank lines and holds a lone carriage return comes back unchanged",
         body("b73.json", "{\n  \"a\": 1\n}\n\n\n\rtail\n\n"), same_after_restart),
        ("CE74 Edge: requests named ~, << and !tag keep those names", rename3("~", "<<", "!tag"), back("~", "<<", "!tag")),
        ("CE75 Edge: requests named 0x10, 1e3 and .inf keep those names", rename3("0x10", "1e3", ".inf"), back("0x10", "1e3", ".inf")),
        ("CE76 Edge: a request name with spaces around it isn't lost", "sample,tab:1,renamereq:  pad76  ,x,x,x",
         lambda h, s: "pad76" in [n.strip() for n in names(restart(h), "Shop Backend")]),
        ("CE77 Edge: a collection renamed to 100 CJK characters is there after a restart",
         "sample,askrenamecol:Shop Backend,x,renameto:%s,x,x,x" % ("日本" * 50),
         lambda h, s: '"Get user"' in line(restart(h), "日本" * 50) and len(files(h)) == 1),
        ("CE78 Edge: a collection renamed to 300 characters gets a short file name",
         "sample,askrenamecol:Shop Backend,x,renameto:%s,x,x,x" % ("n" * 300),
         lambda h, s: '"Get user"' in line(restart(h), "n" * 300) and len(os.path.basename(files(h)[0])) < 80),
        ("CE79 Edge: Duplicate with its shortcut makes a second request with an id of its own", "sample,tab:1,x,key:cmd+D,x,x,x,dump",
         lambda h, s: sum("Get user" in n for n in names(s, "Shop Backend")) == 2
         and (lambda ids: len(ids) == len(set(ids)))([l.strip() for l in C.read_all(files(h)).splitlines() if l.strip().startswith("id: ")])),
        ("CE80 Edge: two deletes and two Undos put both requests back where they were",
         "sample,tab:1,delete,x,confirm,x,tab:3,delete,x,confirm,x,undo,x,undo,x,x,dump", lambda h, s: names(s, "Shop Backend") == SAMPLE5),
        ("CE81 Edge: Undo of a delete after a new request was added keeps both", "sample,tab:1,delete,x,confirm,x,new,x,undo,x,x,dump",
         lambda h, s: "Get user" in names(s, "Shop Backend") and sum(len(names(s, l.split(" = ")[0][11:])) for l in collections_in(s)) == 6),
        ("CE82 Edge: a folded collection that is renamed is still folded after a restart",
         "sample,foldcol:Shop Backend,x,askrenamecol:Shop Backend,x,renameto:Shop82,x,x,x",
         lambda h, s: "[Shop82]" in field(restart(h), "collapsed")),
        ("CE83 Edge: Reload shows a request a teammate's pull added while Funnel was open",
         pulled("x,dump:open,x,x,x,reload,x,x,dump", "theirs83"), lambda h, s: "theirs83" in names(s, "Shop Backend")),
        ("CE84 Edge: a collection named 2024 by hand, without quotes, loads",
         seeded("year.yaml", collection_yaml("2024", request_yaml("y84"))), lambda h, s: '"y84"' in line(s, "2024")),
        ("CE85 Edge: two collections deleted one after the other both come back with Undo, files too",
         two("x,deletecol:A85,x,confirm,x,deletecol:B85,x,confirm,x,undo,x,undo,x,x,x"),
         lambda h, s: (lambda again: "a85req" in again and "b85req" in again and len(files(h, pattern="*.y*ml")) == 2)(restart(h))),
    ]
    return C.run_cases(tmp, "collections5", cases)


# ------------------------------------------------------------- Environments

def vals_list(state):
    """The active environment's `name=value` texts."""
    text = field(state, "variables_values")
    return strings(text[5:-1]) if text.startswith("Some(") else []


def on_disk(home):
    """Everything Funnel keeps on disk for this home (not what the test wrote, nor the dumped state)."""
    kept_files = everything(os.path.join(home, "workspace")) + everything(os.path.join(home, "environments"))
    return C.read_all(kept_files + glob.glob(os.path.join(home, "*.json")) + glob.glob(os.path.join(home, "*.jsonl")))


def values_file(home):
    return glob.glob(os.path.join(home, "environments", "*.json"))[0]


def env_cases(tmp):
    base, rec = data_server()

    def dotenv(name, text, extra="", mode="w"):
        def setup(home):
            return "sample,env,x,importdotenv:%s,x%s,dump" % (write(os.path.join(home, "src", name), text, mode), extra)
        return setup

    def export(steps, name="out.env"):
        def setup(home):
            os.makedirs(os.path.join(home, "src"), exist_ok=True)
            return steps.replace("{out}", os.path.join(home, "src", name))
        return setup

    def template(text, steps="x,env,x,dump"):
        def setup(home):
            write(os.path.join(home, "workspace", "environments.yaml"), text)
            return steps
        return setup

    def values(change, steps):
        """The sample's values file, changed by hand before the next start."""
        def setup(home):
            prime(home)
            path = values_file(home)
            data = json.loads(C.H.read(path))
            change(data, home)
            write(path, json.dumps(data, indent=2))
            return steps
        return setup

    def staging(data):
        return next(e["id"] for e in data["environments"] if e["name"] == "Staging")

    def described(data, home):
        data["variables"].append({"name": "note77", "description": "ask ops (secret)", "secret": False,
                                  "values": {staging(data): "plain77"}})
        # The first start of a workspace writes the names file from what is here.
        os.remove(os.path.join(home, "workspace", "environments.yaml"))
        write(values_file(home), json.dumps(data, indent=2))
        C.H.run_app(home, "x,dump")
        data.clear()
        data.update(json.loads(C.H.read(values_file(home))))

    def twice(data, home):
        data["variables"].append({"name": "api", "secret": False, "values": {staging(data): base + "/stale80"}})

    def stale_ids(data, home):
        for v in data["variables"]:
            v["values"][str(uuid.uuid4())] = "left behind"

    out = lambda h, name="out.env": os.path.join(h, "src", name)
    written = lambda h, name="out.env": C.H.read(out(h, name)) if os.path.exists(out(h, name)) else None
    variables = lambda s: strings(field(s, "variables"))
    envs = lambda s: strings(field(s, "envs"))
    page = lambda s: field(s, "env_view")
    names_yaml = lambda h: C.H.read(os.path.join(h, "workspace", "environments.yaml"))
    odd = "l1\nl2\t end  é $x `y`"
    nameless = "environments:\n  - name: Dev73\n    variables:\n      \"\": nameless\n      good73: fine\n      \"my var\": spaced\n"
    cases = [
        ("EVN71 Negative: an empty .env value with a comment after it stays empty", dotenv("n71.env", "EMPTY71= # fill me in\nOK71=1\n"),
         lambda h, s: "EMPTY71=" in vals_list(s) and "OK71=1" in vals_list(s)),
        ("EVN72 Negative: the Send shortcut on the Environments page doesn't send the DELETE of a tab that isn't on screen",
         "sample,tab:3,seturl:%s/evn72,x,env,x,key:cmd+Enter,x,x,x,dump" % base,
         lambda h, s: field(s, "section") == "Env" and rec.hits("/evn72") == []),
        ("EVN73 Negative: a variable with no name in environments.yaml isn't added", template(nameless),
         lambda h, s: "good73" in variables(s) and "" not in variables(s)),
        ("EVN74 Negative: a variable name with a space in environments.yaml isn't added as such", template(nameless),
         lambda h, s: "good73" in variables(s) and "my var" not in variables(s)),
        ("EVN75 Negative: environments with no name in environments.yaml aren't made",
         template("environments:\n  - name: \"\"\n  - name: \"   \"\n  - name: Real75\n"), lambda h, s: envs(s) == ["Real75"]),
        ("EVN77 Negative: a description that ends in (secret) doesn't turn the variable into a secret at the next start",
         values(described, "x,env,x,dump"), lambda h, s: "note77=plain77" in page(s)),
        ("EVN78 Negative: a .env name of 100 000 characters doesn't hang, the next line is read",
         dotenv("n78.env", "A" * 100000 + "=1\nOK78=2\n"), lambda h, s: alive(s) and "OK78=2" in vals_list(s)),
        ("EVN79 Negative: an active environment that isn't in the file any more: no crash, another can be chosen",
         values(lambda data, home: data.update(active=str(uuid.uuid4())), "x,useenv:Local,x,dump"),
         lambda h, s: field(s, "env") == 'Some("Local")' and "api=http://localhost:8080" in vals_list(s)),
        ("EVN80 Negative: a variable listed twice in the values file: the value typed is the value sent",
         values(twice, "x,env,x,setvalue:api=%s/typed80,x,tab:1,seturl:{{api}}/go,send%s,dump" % (base, W)),
         lambda h, s: len(rec.hits("/typed80/go")) == 1 and rec.hits("/stale80") == []),
        ("EVN81 Negative: values of environments that are gone don't break the start or a save",
         values(stale_ids, "x,env,x,setvalue:api=%s/evn81,x,x,x" % base),
         lambda h, s: "api=%s/evn81" % base in vals_list(restart(h))),
        ("EVN85 Negative: a value that only mentions ENC[v1: doesn't put the import behind a password",
         export("sample,env,setvalue:api=see ENC[v1:abc] in the docs,x,askexport,exportsecrets:off,exportto:{out},x,setvalue:api=gone,x,"
                "importdotenv:{out},x,x,dump"),
         lambda h, s: field(s, "dialog") == "none" and "api=see ENC[v1:abc] in the docs" in vals_list(s)),
        ("EVN87 Negative: importing an export made without secrets doesn't empty the secret that is here",
         export("sample,env,x,askexport,exportsecrets:off,exportto:{out},x,importdotenv:{out},x,x,dump"),
         lambda h, s: written(h) is not None and SECRET not in written(h) and "token=" + SECRET in vals_list(s)),
        ("EVN89 Negative: renaming an environment to another's name in capitals is refused",
         "sample,env,renameenv:Local,renameto:STAGING,x,dump", lambda h, s: envs(s) == ["Local", "Staging", "Production"]),
        ("EVN91 Negative: a wrong password and then Cancel imports nothing",
         export("sample,env,x,askexport,exportpassword:right-pw-91,exportto:{out},x,setvalue:api=changed,x,importdotenv:{out},x,"
                "unlockpw:wrong-pw-91,x,close,x,dump"), lambda h, s: field(s, "dialog") == "none" and "api=changed" in vals_list(s)),
        ("EVN93 Negative: a .env with one locked value that is damaged imports none of its lines",
         dotenv("n93.env", "A93=ENC[v1:zzzz]\nB93=2\n", ",unlockpw:whatever-93,x"), lambda h, s: "B93" not in variables(s)),
        # ---- edge
        ("EVE71 Edge: spaces around the = of a .env line", dotenv("e71.env", "KEY71 = spaced\n"), lambda h, s: "KEY71=spaced" in vals_list(s)),
        ("EVE72 Edge: a comment after a .env value isn't part of it", dotenv("e72.env", "A72=1 # note\n"), lambda h, s: "A72=1" in vals_list(s)),
        ("EVE73 Edge: escapes in a double-quoted .env value are read", dotenv("e73.env", 'A73="l1\\nl2\\ttab \\"q\\" \\\\ back"\n'),
         lambda h, s: 'A73=l1\nl2\ttab "q" \\ back' in vals_list(s)),
        ("EVE74 Edge: a single-quoted .env value keeps its backslashes", dotenv("e74.env", "A74='C:\\new\\table'\n"),
         lambda h, s: "A74=C:\\new\\table" in vals_list(s)),
        ("EVE75 Edge: a Windows path in double quotes keeps its backslashes", dotenv("e75.env", 'A75="C:\\Users\\me"\n'),
         lambda h, s: "A75=C:\\Users\\me" in vals_list(s)),
        ("EVE76 Edge: the same environment twice in environments.yaml, in small and in capital letters, is one",
         template("environments:\n  - name: Dev76\n  - name: DEV76\n"), lambda h, s: len(envs(s)) == 1),
        ("EVE77 Edge: a password with accents and CJK locks and unlocks",
         export("sample,env,x,askexport,exportpassword:pässwörd-日本語,exportto:{out},x,setvalue:api=changed,x,importdotenv:{out},x,"
                "unlockpw:pässwörd-日本語,x,dump"),
         lambda h, s: "https://httpbin.org" not in written(h) and "api=https://httpbin.org" in vals_list(s)),
        ("EVE78 Edge: a line break, a tab, spaces at the end, $ and a backtick survive an export and an import",
         export("sample,env,setvalue:api=%s,x,askexport,exportsecrets:off,exportto:{out},x,setvalue:api=gone,x,importdotenv:{out},x,x,dump" % odd),
         lambda h, s: "api=" + odd in vals_list(s)),
        ("EVE79 Edge: a JSON export without secrets is JSON, with the secret's value left out",
         export("sample,env,x,askexport,exportformat:json,exportsecrets:off,exportto:{out},x,x,dump", "out.json"),
         lambda h, s: (lambda v: {"api": "https://httpbin.org", "token": ""}.items() <= {x["key"]: x["value"] for x in v["values"]}.items())(
             json.loads(written(h, "out.json")))),
        ("EVE80 Edge: Undo on the toast after switching goes back to the environment before", "sample,useenv:Local,x,toastlink:Undo,x,dump",
         lambda h, s: field(s, "env") == 'Some("Staging")'),
        ("EVE81 Edge: two environments that swap names keep their own values after a restart",
         "sample,env,renameenv:Local,renameto:Tmp81,x,renameenv:Staging,renameto:Local,x,renameenv:Tmp81,renameto:Staging,x,x,x",
         lambda h, s: (lambda again: field(again, "env") == 'Some("Local")' and "api=https://httpbin.org" in vals_list(again)
                       and sorted(envs(again)) == ["Local", "Production", "Staging"])(restart(h))),
        ("EVE82 Edge: a renamed environment is in environments.yaml once, under its new name",
         "sample,env,renameenv:Local,renameto:Dev82,x,x,x",
         lambda h, s: names_yaml(h).count("name: Dev82") == 1 and "name: Local" not in names_yaml(h)),
        ("EVE83 Edge: a secret made in Globals isn't written to disk",
         "sample,env,viewenv:Globals,x,newvar,varform:name:gsec83,varform:value:GSECRET-83-xyz,varform:secret:on,addvar,x,x,x,dump",
         lambda h, s: "gsec83" in variables(s) and "GSECRET-83-xyz" not in on_disk(h)),
        ("EVE84 Edge: a .env name that says password is kept as a secret, off the disk", dotenv("e84.env", "DB_PASSWORD=pw-eve84-secret\n", ",x,x"),
         lambda h, s: "DB_PASSWORD=pw-eve84-secret" in vals_list(s) and "pw-eve84-secret" not in on_disk(h)),
        ("EVE85 Edge: 300 environments in environments.yaml are all there",
         template("environments:\n" + "".join("  - name: E%d\n" % i for i in range(300))), lambda h, s: len(envs(s)) == 300),
        ("EVE86 Edge: the older form of environments.yaml, one list of variables, is read",
         template("environments:\n  - name: Old86\nvariables:\n  - name: host86\n    description: the host\n  - name: key86\n    secret: true\n"),
         lambda h, s: {"host86", "key86"} <= set(variables(s)) and "key86= (secret)" in page(s)),
        ("EVE87 Edge: a .env of 5000 lines imports them all", dotenv("e87.env", "".join("V%d=%d\n" % (i, i) for i in range(5000))),
         lambda h, s: len(variables(s)) == 5004 and "V4999=4999" in vals_list(s)),
        ("EVE88 Edge: a secret of two characters is still shown as dots", "sample,env,setvalue:token=ab,x,dump",
         lambda h, s: "token=•••• (secret)" in page(s)),
    ]
    return C.run_cases(tmp, "env5", cases)


# ------------------------------------------------------------------ Capture

def dumped(home, mark):
    """The state kept by a `dump:<mark>` step."""
    try:
        return C.H.read(os.path.join(home, "state-%s.txt" % mark))
    except OSError:
        return ""


def capture_cases(tmp):
    base, _ = C.neg_server()
    mbase, _ = more_server()
    dbase, rec = data_server()
    old = "token=" + SECRET

    def cap(path, rule, host=None, pre="", post=""):
        return "sample,tab:1,%sseturl:%s%s,%s,send%s%s,dump" % (pre, host or base, path, rule, W, post)

    variables = lambda s: strings(field(s, "variables"))
    page = lambda s: field(s, "env_view")
    slow = "sample,tab:1,seturl:%s/slow/3,saverule:api:v,send," % dbase
    cases = [
        ("CPN71 Negative: one rule saved the variable, a second one found nothing: the message doesn't say the old value was kept",
         cap("/token/c71", "saverule:api:data.token,saverule:api:data.nope"),
         lambda h, s: "api=t-1" in vals_list(s) and "kept the old value" not in toasts(s)),
        ("CPN72 Negative: a rule into a variable made in Globals doesn't put the value where no page shows it",
         "sample,env,viewenv:Globals,x,newvar,varform:name:g72,varform:value:old72,addvar,x,tab:1,seturl:%s/token/c72,saverule:g72:data.token,"
         "send%s,env,viewenv:Staging,x,dump:staging,viewenv:Globals,x,dump" % (base, W),
         lambda h, s: "g72=t-1" in page(s) or "g72=t-1" in page(dumped(h, "staging"))),
        ("CPN74 Negative: every environment deleted before the answer came: nothing is saved, and it says so",
         slow + "deleteallenvs,x,x,x,x,x,dump", lambda h, s: alive(s) and "late" not in field(s, "variables_values")
         and "nothing was saved" in toasts(s)),
        ("CPN75 Negative: a tab closed before the answer came saves nothing", slow + "key:cmd+W,x,x,x,x,x,dump",
         lambda h, s: "api=https://httpbin.org" in vals_list(s)),
        ("CPN76 Negative: Save to variable with a name that can't be one, and 'on every send' ticked, adds no rule",
         cap("/token/c76", "x", post=",saveline:2,x,savevarname:my var,saveeverycheck,savevar,x"),
         lambda h, s: "my var" not in field(s, "save_rules") and "my var" not in variables(s)),
        ("CPN77 Negative: Save to variable on the first line of the answer opens nothing", cap("/token/c77", "x", post=",saveline:0,x"),
         lambda h, s: alive(s) and field(s, "dialog") == "none"),
        ("CPN78 Negative: Save to variable on a line past the end opens nothing", cap("/token/c78", "x", post=",saveline:99999,x"),
         lambda h, s: alive(s) and field(s, "dialog") == "none"),
        ("CPN79 Negative: an index with text behind it keeps the old value", cap("/token/c79", "saverule:token:data.arr[1]x"),
         lambda h, s: old in vals_list(s)),
        ("CPN80 Negative: a path in capitals isn't the key in small letters", cap("/token/c80", "saverule:token:DATA.TOKEN"),
         lambda h, s: old in vals_list(s)),
        ("CPN81 Negative: JSON with text after it keeps the old value", cap("/trailing/c81", "saverule:token:a", dbase),
         lambda h, s: old in vals_list(s)),
        ("CPN82 Negative: two JSON objects on two lines keep the old value", cap("/ndjson/c82", "saverule:token:a", dbase),
         lambda h, s: old in vals_list(s)),
        ("CPN83 Negative: a key in an answer that is only a text keeps the old value", cap("/scalar/c83", "saverule:token:a", dbase),
         lambda h, s: old in vals_list(s)),
        ("CPN84 Negative: a 300 with the right JSON keeps the old value", cap("/code/300/c84", "saverule:token:v", dbase),
         lambda h, s: old in vals_list(s)),
        ("CPN85 Negative: Save to variable on a line that says null doesn't save the word null",
         cap("/dot/c85", "x", dbase, post=",saveline:4,x,savevarname:nil85,savevar,x"), lambda h, s: "nil85=null" not in vals_list(s)),
        # ---- edge
        ("CPE71 Edge: Save to variable from the line of a key with a dot in it saves that value",
         cap("/dot/e71", "x", dbase, post=",saveline:1,x,savevarname:dk71,savevar,x"), lambda h, s: "dk71=dotval" in vals_list(s)),
        ("CPE72 Edge: Capture on every send from the line of a key with a dot in it gets the value on the next send",
         cap("/dot/e72", "x", dbase, post=",saveevery:1,x,send" + W), lambda h, s: any(v.endswith("=dotval") for v in vals_list(s))),
        ("CPE73 Edge: Save to variable from the line of a key with brackets in it saves that value",
         cap("/dot/e73", "x", dbase, post=",saveline:3,x,savevarname:bk73,savevar,x"), lambda h, s: "bk73=brk" in vals_list(s)),
        ("CPE74 Edge: an item of an answer that is a list", cap("/rootlist/e74", "saverule:api:[0].id", dbase), lambda h, s: "api=7" in vals_list(s)),
        ("CPE75 Edge: $ on an answer that is only a text saves the text", cap("/scalar/e75", "saverule:api:$", dbase),
         lambda h, s: "api=just text" in vals_list(s)),
        ("CPE76 Edge: the same key twice in the answer: the last one is saved", cap("/dupkey/e76", "saverule:api:k", dbase),
         lambda h, s: "api=2" in vals_list(s)),
        ("CPE77 Edge: JSON sent as text/html is still read", cap("/htmljson/e77", "saverule:api:a", dbase), lambda h, s: "api=asjson" in vals_list(s)),
        ("CPE78 Edge: a Cyrillic key and an emoji key", cap("/unikey/e78", "saverule:api:ключ,saverule:host:🚀", dbase),
         lambda h, s: "api=кир" in vals_list(s) and "host=rocket" in vals_list(s)),
        ("CPE79 Edge: a key that is a number, in an object and in an item of a list",
         cap("/unikey/e79", "saverule:api:0,saverule:host:items[0].0", dbase),
         lambda h, s: "api=zero" in vals_list(s) and "host=inner" in vals_list(s)),
        ("CPE80 Edge: a value 100 levels down", cap("/deep/e80", "saverule:api:" + ".".join(["a"] * 100), dbase),
         lambda h, s: "api=bottom" in vals_list(s)),
        ("CPE81 Edge: a value that comes after 6 MB of another is saved", cap("/tail/e81", "saverule:api:tail", dbase, post=",x,x"),
         lambda h, s: "api=end" in vals_list(s), {"timeout": 180}),
        ("CPE82 Edge: a 201 saves like a 200", cap("/code/201/e82", "saverule:api:v", dbase), lambda h, s: "api=val-201" in vals_list(s)),
        ("CPE84 Edge: a variable with accents in its name is made and fills the next request",
         "sample,tab:1,seturl:%s/token/e84,saverule:tökén:data.token,send%s,tab:3,seturl:%s/e84/{{tökén}},send%s,dump" % (base, W, dbase, W),
         lambda h, s: "tökén" in variables(s) and len(rec.hits("/e84/t-1")) == 1),
        ("CPE85 Edge: spaces around the variable of a rule aren't part of its name", cap("/token/e85", "saverule: tk85 :data.token"),
         lambda h, s: "tk85" in variables(s) and "tk85=t-1" in vals_list(s)),
        ("CPE86 Edge: a header rule on Set-Cookie saves the first cookie", cap("/cookie/e86", "saveheader:api:set-cookie"),
         lambda h, s: "api=a=1; Path=/" in vals_list(s)),
        ("CPE87 Edge: a header sent twice: the first one is saved, or both", cap("/dup/e87", "saveheader:api:X-Dup", mbase),
         lambda h, s: "api=one" in vals_list(s) or "api=one, two" in vals_list(s)),
        ("CPE88 Edge: another environment chosen before the answer came: the value goes where the request was sent from",
         slow + "useenv:Local,x,x,x,x,x,dump:local,useenv:Staging,x,dump",
         lambda h, s: "api=http://localhost:8080" in vals_list(dumped(h, "local")) and "api=late" in vals_list(s)),
    ]
    return C.run_cases(tmp, "capture5", cases)


# ------------------------------------------------------------------ Scripts

def script_cases(tmp):
    base, rec = C.neg_server()

    def sc(tag, before=None, after=None, path=None, extra="", tab=1, pre="", send="send", url=None):
        def setup(home):
            steps = "sample,%stab:%d,seturl:%s," % (pre, tab, url or "%s/%s" % (base, path or tag))
            if before is not None:
                steps += "scriptfile:before:%s," % write(os.path.join(home, "before.js"), before)
            if after is not None:
                steps += "scriptfile:after:%s," % write(os.path.join(home, "after.js"), after)
            return steps + "x,%s,x,x,x%s,dump" % (send, extra)
        return setup

    con = lambda s: field(s, "console")
    variables = lambda s: strings(field(s, "variables"))
    methods = lambda tag: [g[0] for g in rec.hits(tag)]
    test = lambda name, body: "funnel.test('%s', () => { %s });" % (name, body)
    chains = "\n".join([
        "const t = funnel.test, e = funnel.expect;",
        "t('w78', () => e(2).to.be.within(1, 3));",
        "t('l78', () => e([1, 2, 3]).to.have.lengthOf(3));",
        "t('n78', () => e({a: {b: [5]}}).to.have.nested.property('a.b[0]', 5));",
        "t('c78', () => e(1.05).to.be.closeTo(1, 0.1));",
        "t('m78', () => e([3, 1, 2]).to.have.members([1, 2, 3]));",
        "t('o78', () => e('b').to.be.oneOf(['a', 'b']));",
        "t('x78', () => e(() => { throw new Error('boom'); }).to.throw('boom'));",
        "t('d78', () => e({a: [1, {b: 2}]}).to.deep.equal({a: [1, {b: 2}]}));"])
    counter = "funnel.env.set('n80', String(Number(funnel.env.get('n80') || 0) + 1)); funnel.request.method = 'DELETE';"
    mac512 = hmac.new(b"k", b"d", hashlib.sha512).hexdigest()
    cases = [
        ("SCN71 Negative: a Before script that throws with a secret in its message doesn't show the secret",
         sc("scn71", before="throw new Error('token was ' + funnel.env.get('token'));"),
         lambda h, s: "token was" in con(s) and SECRET not in con(s) and rec.hits("/scn71") == []),
        ("SCN72 Negative: a secret logged and then replaced in the same script is still hidden in the Console",
         sc("scn72", before="const old = funnel.env.get('token'); funnel.env.set('token', 'new-token-value-72'); console.log('old=' + old);"),
         lambda h, s: "old=" in con(s) and SECRET not in con(s) and "new-token-value-72" not in con(s)),
        ("SCN73 Negative: a method the script made up isn't shown as sent while the old one goes out",
         sc("scn73", before="funnel.request.method = 'PURGE';"),
         lambda h, s: alive(s) and not (methods("/scn73") == ["GET"] and "PURGE" in con(s))),
        ("SCN74 Negative: env.set with a function as the value is told in plain words",
         sc("scn74", before="funnel.env.set('f74', function () {}); console.log('after74');"),
         lambda h, s: con(s) not in ("", "[] script_failed=None") and "invalid type" not in con(s) and "column" not in con(s)),
        ("SCN75 Negative: a test that throws an object with a number as its message is a failed test, the others are kept",
         sc("scn75", after="funnel.test('t75', () => { throw {message: 404}; }); funnel.test('ok75', () => {});"),
         lambda h, s: "Fail t75" in con(s) and "Pass ok75" in con(s)),
        ("SCN76 Negative: console.log of an object that holds itself doesn't stop the send",
         sc("scn76", before="const o = {}; o.self = o; console.log(o); console.log('after76');"),
         lambda h, s: len(rec.hits("/scn76")) == 1 and "after76" in con(s)),
        ("SCN77 Negative: env.set with undefined doesn't save the word undefined", sc("scn77", before="funnel.env.set('u77', undefined);"),
         lambda h, s: alive(s) and "u77=undefined" not in vals_list(s)),
        ("SCN78 Negative: a name every JavaScript object has (constructor, toString) isn't a variable",
         sc("scn78", before="console.log('c=' + typeof funnel.env.get('constructor') + ' h=' + funnel.env.has('toString'));"),
         lambda h, s: "c=undefined h=false" in con(s)),
        ("SCN79 Negative: env.set with a space in the name makes no such variable", sc("scn79", before="funnel.env.set('a b', 'x');"),
         lambda h, s: alive(s) and "a b" not in variables(s)),
        # known limit: the Before script has to run to know the method the question is about, and runs again once it is confirmed.
        ("SCN80 Negative: a script that turns a GET into a DELETE on a protected environment is sent once, its Before script runs twice",
         sc("scn80", before=counter, pre="useenv:Production,x,", send="send,x,sendanyway"),
         lambda h, s: methods("/scn80") == ["DELETE"] and "n80=2" in vals_list(s)),
        ("SCN81 Negative: a Content-Length added by a script doesn't cut the body short",
         sc("scn81", before="funnel.request.headers.add({key: 'Content-Length', value: '1'});", tab=2),
         lambda h, s: [json.loads(g[3]).get("email") for g in rec.hits("/scn81")] == ["dev@funnel.local"]),
        ("SCN82 Negative: a URL set to a file on this computer isn't read", sc("scn82", before="funnel.request.url = 'file:///etc/passwd';"),
         lambda h, s: alive(s) and "root:" not in resp(s) and rec.hits("/scn82") == []),
        ("SCN83 Negative: After response doesn't run when there was no answer",
         sc("scn83", after="funnel.test('never83', () => {}); funnel.env.set('ran83', 'yes');", url="http://%s/scn83" % CLOSED, extra=",x,x"),
         lambda h, s: failed(s) and "never83" not in con(s) and "ran83" not in variables(s)),
        ("SCN84 Negative: a thrown message of a million characters doesn't hang, nothing is sent",
         sc("scn84", before="throw new Error('x'.repeat(1000000));"), lambda h, s: alive(s) and rec.hits("/scn84") == []),
        ("SCN85 Negative: a misspelled check (to.be.ture) fails instead of passing",
         sc("scn85", after=test("typo85", "funnel.expect(true).to.be.ture;")), lambda h, s: "Fail typo85" in con(s)),
        ("SCN86 Negative: a tab closed before the answer came: After response saves nothing, no crash",
         sc("scn86", after="funnel.env.set('late86', 'x');", path="delay/3?scn86", send="send,key:cmd+W", extra=",x,x"),
         lambda h, s: alive(s) and "late86" not in variables(s)),
        ("SCN87 Negative: a request skipped by Before doesn't run After",
         sc("scn87", before="funnel.execution.skipRequest();", after=test("after87", "")),
         lambda h, s: rec.hits("/scn87") == [] and "after87" not in con(s)),
        # ---- edge
        ("SCE71 Edge: json() of a 6 MB answer is the whole answer",
         sc("sce71", after=test("big71", "funnel.expect(funnel.response.json().d.length).to.equal(6291456);"), path="huge/sce71", extra=",x,x,x"),
         lambda h, s: "Pass big71" in con(s), {"timeout": 180}),
        ("SCE72 Edge: a script that sets 2000 variables doesn't hang, they are all there",
         sc("sce72", before="for (let i = 0; i < 2000; i++) funnel.env.set('v' + i, String(i));", extra=",x,x"),
         lambda h, s: len(rec.hits("/sce72")) == 1 and len(variables(s)) == 2004 and "v1999=1999" in vals_list(s), {"timeout": 180}),
        ("SCE73 Edge: a script saved with a byte-order mark and CRLF line ends runs",
         sc("sce73", before="﻿console.log('bom73');\r\nconsole.log('crlf73');\r\n"),
         lambda h, s: "bom73" in con(s) and "crlf73" in con(s) and len(rec.hits("/sce73")) == 1),
        ("SCE74 Edge: an object set as the body by a script is sent as JSON", sc("sce74", before="funnel.request.body = {scripted: 74};", tab=2),
         lambda h, s: [json.loads(g[3]) for g in rec.hits("/sce74")] == [{"scripted": 74}]),
        ("SCE75 Edge: replaceIn fills a variable written with spaces and leaves an unknown one",
         sc("sce75", before="console.log('r=' + funnel.variables.replaceIn('{{ host }}/x {{nope75}}'));"),
         lambda h, s: "r=grpcb.in:9001/x {{nope75}}" in con(s)),
        ("SCE76 Edge: what a script set is what it reads back, in the environment and in Globals",
         sc("sce76", before="funnel.env.set('a76', 'one'); funnel.globals.set('g76', 'two'); "
                            "console.log(funnel.env.get('a76') + '+' + funnel.globals.get('g76') + '+' + funnel.variables.get('g76'));"),
         lambda h, s: "one+two+two" in con(s)),
        ("SCE77 Edge: sha512 of abc and HMAC-SHA512",
         sc("sce77", before="console.log(funnel.crypto.sha512('abc')); console.log(funnel.crypto.hmacSha512('k', 'd'));"),
         lambda h, s: hashlib.sha512(b"abc").hexdigest() in con(s) and mac512 in con(s)),
        ("SCE78 Edge: within, lengthOf, nested property, closeTo, members, oneOf, throw and deep equal all pass", sc("sce78", after=chains),
         lambda h, s: con(s).count(" Pass ") == 8 and " Fail " not in con(s)),
        ("SCE79 Edge: half an emoji in a log doesn't lose the lines after it",
         sc("sce79", before="console.log('🚀'.slice(0, 1)); console.log('after79');"),
         lambda h, s: "after79" in con(s) and len(rec.hits("/sce79")) == 1),
        ("SCE80 Edge: Send without scripts skips a Before script that throws", sc("sce80", before="throw new Error('no80');", send="sendraw"),
         lambda h, s: len(rec.hits("/sce80")) == 1 and "Sent without scripts" in con(s)),
        ("SCE81 Edge: another environment chosen before the answer came: After response saves where the request was sent from",
         sc("sce81", after="funnel.env.set('late81', 'v81');", path="delay/3?sce81", send="send,useenv:Local",
            extra=",x,x,dump:local,useenv:Staging,x"),
         lambda h, s: "late81=v81" in vals_list(s) and "late81=v81" not in vals_list(dumped(h, "local"))),
        ("SCE82 Edge: a request header is read in any case in Before", sc("sce82", before="console.log('h=' + funnel.request.headers.get('x-CLIENT'));"),
         lambda h, s: "h=funnel/0.1" in con(s)),
        ("SCE83 Edge: a script can read the request's name and the phase",
         sc("sce83", before="console.log(funnel.info.requestName + '|' + funnel.info.phase);"), lambda h, s: "Get user|before" in con(s)),
        ("SCE84 Edge: two tests with one name are both listed", sc("sce84", after=test("dup84", "") + test("dup84", "")),
         lambda h, s: con(s).count("Pass dup84") == 2),
        ("SCE88 Edge: the status as a number and as its words, and a header, in one After script",
         sc("sce88", after=test("n88", "funnel.response.to.have.status(200);") + test("w88", "funnel.response.to.have.status('OK');")
            + test("h88", "funnel.expect(funnel.response.headers.get('CONTENT-TYPE')).to.include('json');")),
         lambda h, s: con(s).count(" Pass ") == 3),
        ("SCE89 Edge: CJK in the answer is read by json()", sc("sce89", after=test("u89", "funnel.expect(funnel.response.json().name).to.include('日本語');"),
                                                           path="unicode/sce89"), lambda h, s: "Pass u89" in con(s)),
    ]
    return C.run_cases(tmp, "scripts5", cases)


# --------------------------------------------------- Save response (examples)

def example_yaml(name, status=200, body="{}", extra=""):
    """An example file as Funnel writes it."""
    return ("id: %s\nname: %s\ncreated_at: 2026-01-02T03:04:05.000000Z\nrequest:\n  protocol: rest\n  method: GET\n"
            "  url: http://x.test/\n  headers:\n  - X-Client: funnel/0.1\n  body: null\nresponse:\n  protocol: rest\n  status: %s\n"
            "  headers:\n  - content-type: application/json\n  body: '%s'\n%s" % (name.lower().replace(" ", "-"), name, status, body, extra))


def example_cases(tmp):
    base, _ = C.neg_server()
    mbase, _ = more_server()
    dbase, rec = data_server()
    rid = str(uuid.uuid4())

    def ex(path, extra="", pre="", host=None, tab=1):
        return "sample,tab:%d,%sseturl:%s%s,send%s,saveexample,x,x%s,dump" % (tab, pre, host or base, path, W, extra)

    def folder(home):
        return os.path.join(home, "workspace", "collections", "examples")

    def by_hand(written, steps="x,x,dump"):
        """A request with example files a teammate wrote or changed by hand (name → text, or None for a folder)."""
        def setup(home):
            seed(home, "ex.yaml", collection_yaml("Ex5", "- node: request\n  id: %s\n  name: r5\n  protocol: http\n  method: GET\n"
                                                         "  url: 'http://x.test/'\n" % rid))
            for name, text in written.items():
                path = os.path.join(folder(home), rid + ".examples", name)
                if text is None:
                    os.makedirs(path, exist_ok=True)
                else:
                    write(path, text, "wb" if isinstance(text, bytes) else "w")
            return steps
        return setup

    def hand_file(home, name):
        return open(os.path.join(folder(home), rid + ".examples", name), "rb").read()

    def readonly(home):
        os.makedirs(folder(home), exist_ok=True)
        os.chmod(folder(home), 0o555)
        return ex("/xn82")

    def writable(h):
        os.chmod(folder(h), 0o755)
        return True

    def scripted(tag, code, steps):
        def setup(home):
            return steps % {"b": base, "f": write(os.path.join(home, "before.js"), code), "tag": tag}
        return setup

    def upload(home):
        return "sample,tab:2,multipart:%s,seturl:%s/xn92,send%s,saveexample,x,x,dump" % (
            write(os.path.join(home, "src", "secret-upload-92.txt"), "data"), base, W)

    def with_other(steps):
        def setup(home):
            seed(home, "other.yaml", collection_yaml("Other", request_yaml("o1")))
            return steps
        return setup

    exs = lambda h: glob.glob(os.path.join(folder(h), "**", "*.yaml"), recursive=True)
    saved = lambda h: C.read_all(exs(h))
    listed = lambda s: strings(field(s, "examples").split(" selected_example")[0])
    good = example_yaml("Good one")
    keeps = lambda name, text: (lambda h, s: alive(s) and listed(s) == ["Good one"] and hand_file(h, name) == text.encode()
                                and name in toasts(s))
    cases = [
        ("XN71 Negative: the Send shortcut in an example's tab sends nothing", ex("/xn71", ",key:cmd+Enter,x,x,x", host=dbase),
         lambda h, s: "example_tab=Some" in s and len(rec.hits("/xn71")) == 1),
        ("XN72 Negative: Save as example in an example's tab, after its shortcut was pressed, files nothing under an id no request has",
         ex("/xn72", ",key:cmd+Enter,x,x,x,saveexample,x,x", host=dbase),
         lambda h, s: len(glob.glob(os.path.join(folder(h), "*.examples"))) == 1),
        ("XN73 Negative: a session cookie the server set isn't written into the example file", ex("/cookie/xn73"),
         lambda h, s: len(exs(h)) == 1 and "s3cr3t" not in saved(h)),
        ("XN74 Negative: an environment secret the server echoes back isn't written into the example file",
         ex("/echo/xn74", host=dbase, tab=2), lambda h, s: len(exs(h)) == 1 and SECRET not in saved(h)),
        ("XN75 Negative: an example with a status of 99999 is left as it was and named, the good one is listed",
         by_hand({"good-one.yaml": good, "bad75.yaml": example_yaml("Bad", 99999)}), keeps("bad75.yaml", example_yaml("Bad", 99999))),
        ("XN76 Negative: an example of a protocol Funnel doesn't know is left as it was and named",
         by_hand({"good-one.yaml": good, "bad76.yaml": good.replace("protocol: rest", "protocol: soap")}),
         keeps("bad76.yaml", good.replace("protocol: rest", "protocol: soap"))),
        ("XN77 Negative: a folder named like an example file doesn't hide the good one", by_hand({"good-one.yaml": good, "dir77.yaml": None}),
         lambda h, s: alive(s) and listed(s) == ["Good one"]),
        ("XN78 Negative: an empty example file is left as it was and named", by_hand({"good-one.yaml": good, "bad78.yaml": ""}),
         keeps("bad78.yaml", "")),
        ("XN79 Negative: an example dated 'yesterday' is left as it was and named",
         by_hand({"good-one.yaml": good, "bad79.yaml": good.replace("2026-01-02T03:04:05.000000Z", "yesterday")}),
         keeps("bad79.yaml", good.replace("2026-01-02T03:04:05.000000Z", "yesterday"))),
        ("XN82 Negative: an examples folder that can't be written: it says so, nothing half-written is left", readonly,
         lambda h, s: writable(h) and alive(s) and "Couldn't save the example" in toasts(s) and os.listdir(folder(h)) == []),
        ("XN89 Negative: after a Before script stopped the send, the answer before it isn't saved as an example",
         scripted("xn89", "throw new Error('stop89');",
                  "sample,tab:1,seturl:%(b)s/%(tag)s,send,x,x,x,scriptfile:before:%(f)s,x,send,x,x,saveexample,x,x,dump"),
         lambda h, s: exs(h) == []),
        ("XN90 Negative: a secret a Before script put in the URL isn't written into the example file",
         scripted("xn90", "funnel.request.url = funnel.request.url + '?k=' + funnel.env.get('token');",
                  "sample,tab:1,seturl:%(b)s/%(tag)s,scriptfile:before:%(f)s,x,send,x,x,x,saveexample,x,x,dump"),
         lambda h, s: len(exs(h)) == 1 and SECRET not in saved(h)),
        ("XN91 Negative: the example holds the request that was sent, not an edit made after it",
         "sample,tab:1,seturl:%s/xn91a,send%s,seturl:%s/xn91b,x,saveexample,x,x,dump" % (base, W, base),
         lambda h, s: "xn91a" in saved(h) and "xn91b" not in saved(h)),
        ("XN92 Negative: the path of an uploaded file on this computer isn't written into the example file", upload,
         lambda h, s: len(exs(h)) == 1 and "secret-upload-92" not in saved(h)),
        # ---- edge
        ("XE71 Edge: an answer with NEL, U+2028, a byte-order mark and a lone carriage return is listed after a restart",
         ex("/odd/xe71", ",x", host=dbase), lambda h, s: len(exs(h)) == 1 and listed(restart(h)) == ["200 OK"]),
        ("XE72 Edge: a header the server sent twice is in the example twice", ex("/dup/xe72", host=mbase),
         lambda h, s: "x-dup: one" in saved(h).lower() and "x-dup: two" in saved(h).lower()),
        ("XE73 Edge: an example of a 201 is named 201 Created", ex("/status/201?xe73"), lambda h, s: listed(s) == ["201 Created"]),
        ("XE74 Edge: an example of a 418 is named by its number", ex("/status/418?xe74"), lambda h, s: listed(s) == ["418"]),
        ("XE75 Edge: the example of a request renamed afterwards is listed after a restart",
         ex("/xe75", ",seltab:1,renamereq:Renamed75,x,x"),
         lambda h, s: (lambda again: listed(again) == ["200 OK"] and "Renamed75" in names(again, "Shop Backend"))(restart(h))),
        ("XE76 Edge: the example of a request moved to another collection is listed after a restart",
         with_other("sample,palette,x,typetext:Get user,x,key:Enter,x,seturl:%s/xe76,send%s,saveexample,x,x,moveto:Get user:Other,x,x,dump"
                    % (base, W)),
         lambda h, s: (lambda again: listed(again) == ["200 OK"] and "Get user" in names(again, "Other"))(restart(h))),
        ("XE77 Edge: a request deleted and brought back with Undo still has its example", ex("/xe77", ",seltab:1,delete,x,confirm,x,undo,x,x"),
         lambda h, s: len(exs(h)) == 1 and listed(restart(h)) == ["200 OK"]),
        ("XE78 Edge: a duplicate of a request doesn't take its example along", ex("/xe78", ",seltab:1,x,key:cmd+D,x,x"),
         lambda h, s: len(exs(h)) == 1 and listed(s) == ["200 OK"] and sum("Get user" in n for n in names(s, "Shop Backend")) == 2),
        ("XE79 Edge: closing an example's tab goes back to its request", ex("/xe79", ",key:cmd+W,x"),
         lambda h, s: field(s, "active") == 'Some("Get user")' and "example_tab=None" in s),
        ("XE80 Edge: Reopen closed tab after an example's tab was closed opens no second tab of the request",
         ex("/xe80", ",key:cmd+W,x,reopentab,x"), lambda h, s: alive(s) and tabs(s).count("Get user") == 1),
        ("XE81 Edge: 300 examples of one request are all listed",
         by_hand({"e%d.yaml" % i: example_yaml("E%d" % i) for i in range(300)}), lambda h, s: len(listed(s)) == 300),
        ("XE82 Edge: an example with a newer version's field is listed", by_hand({"good-one.yaml": good + "x_tags:\n- smoke\n"}),
         lambda h, s: listed(s) == ["Good one"]),
        ("XE83 Edge: an example file with CRLF line ends from a teammate is listed",
         by_hand({"good-one.yaml": good.replace("\n", "\r\n").encode()}), lambda h, s: listed(s) == ["Good one"]),
        ("XE84 Edge: an example file with a byte-order mark from a teammate is listed",
         by_hand({"good-one.yaml": b"\xef\xbb\xbf" + good.encode()}), lambda h, s: listed(s) == ["Good one"]),
        ("XN93 Negative: Delete pressed after going to another tab asks about that tab's request, not the example left behind",
         ex("/xn93", ",tab:2,x,seltab:0,x,key:Delete,x"),
         lambda h, s: len(exs(h)) == 1 and listed(s) == ["200 OK"] and field(s, "dialog") != "none"),
    ]
    return C.run_cases(tmp, "examples5", cases)


# --------------------------------------------------------------------- Tabs

def tab_cases(tmp):
    base, rec = C.neg_server()
    four = "sample,tab:1,tab:2,tab:3,x,"
    three = "sample,tab:1,tab:2,x,x,dump"
    active = lambda s: field(s, "active")

    def session(home):
        return os.path.join(home, "session.json")

    def kept_tabs(first, change, steps="x,dump"):
        """Tabs kept by one session, session.json changed by hand, then the next start."""
        def setup(home):
            prime(home, first)
            data = json.loads(C.H.read(session(home)))
            out = change(data, home)
            write(session(home), out if isinstance(out, str) else json.dumps(data))
            return steps
        return setup

    def twice(data, home):
        data["tabs"].append(dict(data["tabs"][1]))

    def gone_on_disk(data, home):
        # A teammate took Get user out and put one of that name in again: another id.
        path = files(home)[0]
        write(path, C.H.read(path).replace(data["tabs"][1]["draft"]["id"], str(uuid.uuid4())))

    def stale_draft(data, home):
        data["tabs"][1]["draft"]["url"] = "http://stale79.test/"
        path = files(home)[0]
        write(path, C.H.read(path).replace("url: '{{api}}/get?user=usr_4410'", "url: 'http://teammate79.test/'"))

    def other_collection(data, home):
        data["tabs"][1]["collection"] = str(uuid.uuid4())

    def newer(data, home):
        data["x_new"] = {"a": 1}
        for t in data["tabs"]:
            t["x_pinned"] = True

    def older(data, home):
        for t in data["tabs"]:
            del t["saved"]

    def many(home):
        ids = [str(uuid.uuid4()) for _ in range(300)]
        cid = str(uuid.uuid4())
        seed(home, "many.yaml", collection_yaml("Many82", "".join(
            "- node: request\n  id: %s\n  name: m%d\n  protocol: http\n  method: GET\n  url: 'http://x.test/%d'\n" % (r, i, i)
            for i, r in enumerate(ids)), cid))
        request = lambda i, r: {"id": r, "name": "m%d" % i, "protocol": "http", "method": "GET", "url": "http://x.test/%d" % i}
        write(session(home), json.dumps({"active": 299, "tabs": [
            {"collection": cid, "draft": request(i, r), "saved": request(i, r), "preview": False} for i, r in enumerate(ids)]}))
        return "x,x,dump"

    def with_other(steps):
        def setup(home):
            seed(home, "other.yaml", collection_yaml("Other", request_yaml("o1")))
            return steps
        return setup

    def with_file(name, text, steps):
        def setup(home):
            return steps % write(os.path.join(home, "src", name), text)
        return setup

    example = "sample,tab:1,seturl:%s/%%s,send%s,saveexample,x,x," % (base, W)
    cases = [
        ("TBN71 Negative: a session file that isn't JSON: no tabs, no crash, the collection is there",
         kept_tabs(three, lambda data, home: "{not json"), lambda h, s: alive(s) and tabs(s) == [] and names(s, "Shop Backend") == SAMPLE5),
        ("TBN72 Negative: an active tab number past the end makes the last tab the active one",
         kept_tabs(three, lambda data, home: data.update(active=99)),
         lambda h, s: tabs(s) == TABS4[:3] and active(s) == 'Some("Create session")'),
        ("TBN73 Negative: a session file cut in half: no tabs, and the tabs opened next are kept again",
         kept_tabs(three, lambda data, home: json.dumps(data)[:len(json.dumps(data)) // 2], "x,tab:1,x,x,x"),
         lambda h, s: tabs(s) == ["Get user"] and tabs(restart(h)) == ["Get user"]),
        ("TBN74 Negative: the same tab twice in the session file opens one tab", kept_tabs(three, twice),
         lambda h, s: tabs(s).count("Get user") == 1),
        ("TBN78 Negative: a request a teammate replaced while Funnel was closed: its tab stays away, the others come back",
         kept_tabs(three, gone_on_disk), lambda h, s: tabs(s) == ["SayHello", "Create session"]),
        ("TBN79 Negative: an edit kept from last time doesn't overwrite what a teammate changed meanwhile, and it says so",
         kept_tabs(three, stale_draft, "x,x,x,dump"),
         lambda h, s: "teammate79.test" in C.read_all(files(h)) and "stale79" not in C.read_all(files(h)) and "left out" in toasts(s)),
        ("TBN80 Negative: Reopen closed tab after its request moved to another collection brings the tab back",
         with_other("sample,palette,x,typetext:Logout,x,key:Enter,x,key:cmd+W,x,moveto:Logout:Other,x,reopentab,x,dump"),
         lambda h, s: "Logout" in names(s, "Other") and "Logout" in tabs(s)),
        ("TBN81 Negative: the tab of a request moved to another collection comes back after a restart",
         with_other("sample,palette,x,typetext:Logout,x,key:Enter,x,moveto:Logout:Other,x,x,x"),
         lambda h, s: "Logout" in tabs(restart(h))),
        ("TBN84 Negative: the Close shortcut on the Environments page doesn't close a tab that isn't on screen",
         four + "env,x,key:cmd+W,x,dump", lambda h, s: tabs(s) == TABS4),
        ("TBN88 Negative: Close all with an example's tab open, then Reopen: the requests' tabs come back, no crash",
         example % "tbn88" + "closeall,x,reopentab,x,dump", lambda h, s: {"SayHello", "Get user"} <= set(tabs(s))),
        ("TBN89 Negative: deleting a request closes the tab of its example too",
         example % "tbn89" + "seltab:1,delete,x,confirm,x,x,dump", lambda h, s: tabs(s) == ["SayHello"]),
        ("TBN91 Negative: a kept tab that names a collection that isn't there doesn't stop the others",
         kept_tabs(three, other_collection), lambda h, s: alive(s) and {"SayHello", "Create session"} <= set(tabs(s))),
        ("TBN92 Negative: a session file whose tabs are a text, not a list: no tabs, no crash",
         kept_tabs(three, lambda data, home: data.update(tabs="x")), lambda h, s: alive(s) and tabs(s) == []),
        # ---- edge
        ("TBE71 Edge: the Reopen closed tab shortcut brings the tab back", four + "key:cmd+W,x,key:cmd+shift+T,x,dump",
         lambda h, s: sorted(tabs(s)) == sorted(TABS4)),
        ("TBE72 Edge: the New request shortcut opens a tab", "sample,x,key:cmd+N,x,dump", lambda h, s: len(tabs(s)) == 2),
        ("TBE73 Edge: closing the last tab makes the one on its left active", four + "key:cmd+W,x,dump",
         lambda h, s: tabs(s) == TABS4[:3] and active(s) == 'Some("Create session")'),
        ("TBE74 Edge: closing the first tab makes the one on its right active", four + "seltab:0,x,key:cmd+W,x,dump",
         lambda h, s: tabs(s) == TABS4[1:] and active(s) == 'Some("Get user")'),
        ("TBE75 Edge: the active tab stays the active one when it is moved", four + "seltab:0,x,movetab:0:3,x,dump",
         lambda h, s: tabs(s)[-1:] == ["SayHello"] and active(s) == 'Some("SayHello")'),
        ("TBE76 Edge: a gRPC message edited in a tab is there after the tab is closed and reopened",
         with_file("m76.json", '{"greeting": "edited76"}', "sample,setmsgfile:%s,x,x,key:cmd+W,x,reopentab,x,dump"),
         lambda h, s: tabs(s) == ["SayHello"] and "edited76" in C.read_all(files(h))),
        ("TBE77 Edge: a WebSocket message being written is there after a restart",
         with_file("m77.txt", "compose77", "sample,tab:4,setmsgfile:%s,x,x,x"),
         lambda h, s: "compose77" in C.read_all(files(h)) and active(restart(h)) == 'Some("Echo feed")'),
        ("TBE78 Edge: a capture rule and a script added in a tab are there after a restart",
         with_file("b78.js", "console.log('script78');", "sample,tab:1,saverule:tk78:data.token,scriptfile:before:%s,x,x,x"),
         lambda h, s: "tk78<-body data.token" in field(restart(h), "save_rules") and "script78" in C.read_all(files(h))),
        ("TBE79 Edge: tabs of two collections come back after a restart", with_other("sample,palette,x,typetext:o1,x,key:Enter,x,x,x"),
         lambda h, s: set(tabs(restart(h))) == {"SayHello", "o1"}),
        ("TBE80 Edge: a session file with a newer version's fields still brings the tabs back", kept_tabs(three, newer),
         lambda h, s: tabs(s) == TABS4[:3]),
        ("TBE81 Edge: a session file from an older version, without the saved copies, still brings the tabs back", kept_tabs(three, older),
         lambda h, s: tabs(s) == TABS4[:3]),
        ("TBE82 Edge: 300 kept tabs come back, the active one in view", many,
         lambda h, s: len(tabs(s)) == 300 and active(s) == 'Some("m299")' and "active_tab_visible=true" in s, {"timeout": 180}),
        ("TBE83 Edge: an answer that arrives while another tab is in front is on its own tab",
         "sample,tab:1,seturl:%s/delay/2?tbe83,send,tab:3,x,x,x,x,dump:other,seltab:1,x,dump" % base,
         lambda h, s: "slow" in resp(s) and field(dumped(h, "other"), "response") == ""),
        ("TBE84 Edge: of twelve tabs closed one by one, Reopen brings back the last ten",
         "sample," + "new," * 11 + "x," + "key:cmd+W," * 12 + "x," + "reopentab," * 12 + "x,dump", lambda h, s: len(tabs(s)) == 10),
        ("TBE85 Edge: deleting a folder leaves the tab of an example of a request outside it open",
         example % "tbe85" + "deletefolder,x,confirm,x,x,dump", lambda h, s: "Get user" in tabs(s) and "200 OK" in tabs(s)),
    ]
    return C.run_cases(tmp, "tabs5", cases)


# ------------------------------------------------------------------ History

def history_cases(tmp):
    base, _ = C.neg_server()
    dbase, rec = data_server()

    def entry(i, extra=None, minutes=None):
        now = datetime.datetime.now(datetime.timezone.utc)
        at = now - datetime.timedelta(minutes=600 - i if minutes is None else minutes)
        e = {"id": str(uuid.uuid4()), "at": at.strftime("%Y-%m-%dT%H:%M:%SZ"), "name": "req %d" % i, "protocol": "Http",
             "badge": "GET", "sent": {"target": "GET %s/h%d" % (base, i), "headers": [], "body": ""},
             "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}
        e.update(extra or {})
        return json.dumps(e, ensure_ascii=False)

    def seeded(text, steps="history,x,dump", settings=None, mode="w"):
        def setup(home):
            write(os.path.join(home, "history.jsonl"), text, mode)
            if settings:
                write(os.path.join(home, "settings.json"), json.dumps(settings))
            return steps
        return setup

    def typed(name, headers, path, tab=1, pre=""):
        def setup(home):
            p = write(os.path.join(home, "src", name), json.dumps(headers))
            return "sample,tab:%d,%sseturl:%s%s,kvjson:on,kvjsonfile:%s,x,send%s,dump" % (tab, pre, dbase, path, p, W)
        return setup

    def body(name, text, path):
        def setup(home):
            return "sample,tab:2,seturl:%s%s,setmsgfile:%s,x,send%s,dump" % (dbase, path, write(os.path.join(home, "src", name), text), W)
        return setup

    def scripted(code, url, send="send"):
        def setup(home):
            return "sample,tab:1,seturl:%s,scriptfile:before:%s,x,%s%s,dump" % (url, write(os.path.join(home, "src", "before.js"), code), send, W)
        return setup

    def readonly(home):
        os.chmod(write(os.path.join(home, "history.jsonl"), good), 0o444)
        return "sample,tab:1,seturl:%s/hn82,send%s,dump" % (dbase, W)

    def writable(h):
        os.chmod(os.path.join(h, "history.jsonl"), 0o644)
        return True

    def with_other(steps):
        def setup(home):
            seed(home, "other.yaml", collection_yaml("Other", request_yaml("o1")))
            return steps
        return setup

    def grpc(home):
        p = write(os.path.join(home, "src", "meta.json"), json.dumps({"authorization": "Bearer grpc-hn80-secret"}))
        return "sample,tab:0,setaddr:{grpc},kvjson:on,kvjsonfile:%s,x,send%s,dump" % (p, W)

    count = lambda s: int((field(s, "history").split() or ["0"])[0])
    log = lambda h: C.read_all([os.path.join(h, "history.jsonl")])
    lines = lambda h: [l for l in log(h).splitlines() if l.strip()]
    send = "sample,tab:1,seturl:%s%s,send" + W + ","
    good = entry(9) + "\n"
    three = "".join(entry(i) + "\n" for i in range(3))
    cases = [
        ("HN71 Negative: History kept for 4294967295 days in the settings doesn't stop the start",
         seeded(three, settings={"history_days": 4294967295}), lambda h, s: alive(s) and count(s) == 3),
        ("HN86 Negative: History kept for 100000000 days, a number the Settings field takes, doesn't stop the start",
         seeded(three, settings={"history_days": 100000000}), lambda h, s: alive(s) and count(s) == 3),
        ("HN72 Negative: a session cookie the server set isn't kept in History", send % (base, "/cookie/hn72") + "dump",
         lambda h, s: count(s) == 1 and "s3cr3t" not in log(h)),
        ("HN73 Negative: an environment secret the server echoes back isn't kept in History",
         "sample,tab:2,seturl:%s/echo/hn73,send%s,dump" % (dbase, W), lambda h, s: count(s) == 1 and SECRET not in log(h)),
        # known limit: a token in an answer's body is kept as received (no masking of body fields by their name); only its Set-Cookie is hidden.
        ("HN74 Negative: the access token a login answers with is kept in History as received, its session cookie isn't",
         send % (dbase, "/login/hn74") + "dump",
         lambda h, s: count(s) == 1 and "at-ne5-SECRET" in log(h) and "sid-ne5-SECRET" not in log(h)),
        ("HN75 Negative: a password in an XML body isn't kept in History",
         body("hn75.xml", "<login><user>a</user><password>hunter2-hn75</password></login>", "/hn75"),
         lambda h, s: count(s) == 1 and "hunter2-hn75" not in log(h)),
        ("HN76 Negative: a pwd field in a JSON body isn't kept in History", body("hn76.json", '{"pwd": "pw-hn76-secret", "n": 1}', "/hn76"),
         lambda h, s: count(s) == 1 and "pw-hn76-secret" not in log(h)),
        ("HN77 Negative: an X-Auth-Key header isn't kept in History", typed("hn77.json", {"X-Auth-Key": "cf-hn77-secret"}, "/hn77"),
         lambda h, s: count(s) == 1 and "cf-hn77-secret" not in log(h) and "cf-hn77-secret" not in field(s, "history_sent")),
        ("HN78 Negative: an access_token after the # of a URL isn't kept in History",
         send % (dbase, "/hn78#access_token=frag-hn78-secret") + "dump", lambda h, s: count(s) == 1 and "frag-hn78-secret" not in log(h)),
        ("HN79 Negative: an API key sent as ?key= isn't kept in History", send % (dbase, "/hn79?key=AIza-hn79-secret&page=2") + "dump",
         lambda h, s: count(s) == 1 and "AIza-hn79-secret" not in log(h) and "page=2" in log(h)),
        ("HN80 Negative: an authorization entry in gRPC metadata isn't kept in History", grpc,
         lambda h, s: count(s) == 1 and "grpc-hn80-secret" not in log(h)),
        ("HN81 Negative: a password before the host of a URL that can't be reached isn't kept in History or shown in the error",
         "sample,tab:1,seturl:http://user:pw-hn81-secret@%s/x,send%s,x,x,dump" % (CLOSED, W),
         lambda h, s: count(s) == 1 and "pw-hn81-secret" not in log(h) and "pw-hn81-secret" not in field(s, "error")),
        ("HN82 Negative: a History file that can't be written: the send works, it says so, the file is as it was", readonly,
         lambda h, s: writable(h) and resp(s).startswith("200") and "istory" in toasts(s) and log(h) == good),
        ("HN83 Negative: a request skipped by its script isn't listed", scripted("funnel.execution.skipRequest();", dbase + "/hn83"),
         lambda h, s: count(s) == 0 and rec.hits("/hn83") == [] and lines(h) == []),
        ("HN84 Negative: a request stopped by a variable with no value isn't listed", send % (dbase, "/hn84/{{nope84}}") + "dump",
         lambda h, s: count(s) == 0 and rec.hits("/hn84") == []),
        ("HN85 Negative: a value a script set as variables.set('password') and put in the URL isn't kept in History",
         scripted("funnel.variables.set('password', 'local-hn85-secret');", dbase + "/hn85/{{password}}"),
         lambda h, s: len(rec.hits("/hn85/local-hn85-secret")) == 1 and count(s) == 1 and "local-hn85-secret" not in log(h)),
        # ---- edge
        ("HE71 Edge: a History file that starts with a byte-order mark keeps its first entry",
         seeded("﻿" + entry(1) + "\n" + entry(2) + "\n"), lambda h, s: count(s) == 2),
        ("HE72 Edge: 600 entries written newest first: the 500 newest stay",
         seeded("".join(entry(i) + "\n" for i in reversed(range(600)))),
         lambda h, s: count(s) == 500 and '"req 599"' in log(h) and '"req 0"' not in log(h)),
        ("HE73 Edge: History kept for one day drops an entry of two days ago and keeps one of ten minutes ago",
         seeded(entry(1, minutes=3000) + "\n" + entry(2, minutes=10) + "\n", settings={"history_days": 1}),
         lambda h, s: count(s) == 1 and '"req 2"' in log(h) and '"req 1"' not in log(h)),
        ("HE74 Edge: of three sends the last one is the last line of the file",
         "sample,tab:1,seturl:%s/he74a,send%s,seturl:%s/he74b,send%s,seturl:%s/he74c,send%s,dump" % (dbase, W, dbase, W, dbase, W),
         lambda h, s: count(s) == 3 and [t for l in lines(h) for t in ("he74a", "he74b", "he74c") if t in l] == ["he74a", "he74b", "he74c"]),
        ("HE75 Edge: History has the URL a Before script changed the request to",
         scripted("funnel.request.url = funnel.request.url.replace('he75', 'moved75');", dbase + "/he75"),
         lambda h, s: len(rec.hits("/moved75")) == 1 and "/moved75" in log(h) and "/he75" not in log(h)),
        ("HE76 Edge: an entry with a binary answer is still there after a restart", send % (base, "/binary/he76") + "x",
         lambda h, s: count(restart(h)) == 1),
        ("HE77 Edge: Resend of an entry whose request moved to another collection sends it again",
         with_other("sample,palette,x,typetext:Get user,x,key:Enter,x,seturl:%s/he77,send%s,moveto:Get user:Other,x,closeall,x,history,x,"
                    "resend%s,dump" % (dbase, W, W)), lambda h, s: len(rec.hits("/he77")) == 2),
        ("HE78 Edge: spaces and a tab after an entry's line", seeded(entry(1) + " \t\n" + entry(2) + "\n"), lambda h, s: count(s) == 2),
        ("HE79 Edge: Clear while a request is on its way: the list and the file agree",
         "sample,tab:1,seturl:%s/delay/3?he79,send,clearhistory,x,x,x,x,x,dump" % base, lambda h, s: alive(s) and count(s) == len(lines(h))),
        ("HE80 Edge: a request sent without its scripts is listed once", scripted("throw new Error('no80');", dbase + "/he80", "sendraw"),
         lambda h, s: len(rec.hits("/he80")) == 1 and count(s) == 1),
        ("HE82 Edge: a cleared History brought back with Undo is still there after a restart",
         seeded(three, "history,x,clearhistory,x,undo,x,x"), lambda h, s: count(restart(h)) == 3),
        ("HE83 Edge: Resend of an entry whose request was renamed since sends it again",
         "sample,tab:1,seturl:%s/he83,send%s,renamereq:Renamed83,x,closeall,x,history,x,resend%s,dump" % (dbase, W, W),
         lambda h, s: len(rec.hits("/he83")) == 2),
        ("HE85 Edge: a send on top of 500 entries is kept, the list stays at 500",
         seeded("".join(entry(i) + "\n" for i in range(500)), "sample,tab:1,seturl:%s/he85,send%s,dump" % (dbase, W)),
         lambda h, s: count(s) == 500 and "/he85" in log(h)),
    ]
    return C.run_cases(tmp, "history5", cases)


GROUPS = [
    ("ne5_collections", ("collections", "tree", "ne5", "negative", "edge"), collection_cases),
    ("ne5_env", ("env", "environments", "ne5", "negative", "edge"), env_cases),
    ("ne5_capture", ("capture", "ne5", "negative", "edge"), capture_cases),
    ("ne5_scripts", ("scripts", "script", "ne5", "negative", "edge"), script_cases),
    ("ne5_examples", ("examples", "example", "saveresponse", "ne5", "negative", "edge"), example_cases),
    ("ne5_tabs", ("tabs", "tab", "ne5", "negative", "edge"), tab_cases),
    ("ne5_history", ("history", "ne5", "negative", "edge"), history_cases),
]
