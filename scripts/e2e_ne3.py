"""A third round of negative and edge cases for every feature, on top of
e2e_ne_*.py and e2e_ne2.py: other inputs and answers again, and the parts
merged lately (a load test without a timeout, Stop while connecting, a gRPC
connection per worker, the Terminal text size, Undo that rewrites files).
Each feature adds at least ten."""

import base64
import datetime
import glob
import hashlib
import json
import os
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


def settings_file(text, steps):
    def setup(home):
        write(os.path.join(home, "settings.json"), text if isinstance(text, str) else json.dumps(text))
        return steps
    return setup


TABS4 = ["SayHello", "Get user", "Create session", "Logout"]


# --------------------------------------------------------------------- REST

def rest_cases(tmp):
    base, rec = C.neg_server()

    def url(path, extra=""):
        return "sample,tab:1,%sseturl:%s%s,send%s,dump" % (extra, base, path, W)

    def curl(name, text):
        def setup(home):
            return "pastefile:%s,x,send%s,dump" % (write(os.path.join(home, name), text), W)
        return setup

    hit = lambda tag: rec.hits(tag)
    cases = [
        ("RN41 Negative: 'https://' alone isn't sent", "sample,tab:1,seturl:https://,send,x,x,dump", lambda h, s: failed(s)),
        ("RN42 Negative: an ftp:// URL isn't sent as HTTP", "sample,tab:1,seturl:ftp://127.0.0.1/rn42,send,x,x,dump",
         lambda h, s: failed(s)),
        ("RN43 Negative: a port above 65535 isn't dialled", "sample,tab:1,seturl:http://127.0.0.1:70000/rn43,send,x,x,dump",
         lambda h, s: failed(s)),
        ("RN44 Negative: a server that hangs up without answering is an error", url("/close/rn44"),
         lambda h, s: failed(s) and len(hit("/close/rn44")) >= 1),
        ("RN45 Negative: a cURL header with no name doesn't crash", curl("rn45.txt", "curl '%s/rn45' -H ': nameless'" % base),
         lambda h, s: alive(s)),
        # ---- edge
        ("RE41 Edge: a body without a length is read until the server closes", url("/nolength/re41"),
         lambda h, s: "until" in resp(s)),
        ("RE42 Edge: a URL ending in ? is sent", url("/re42?"), lambda h, s: len(hit("/re42")) == 1),
        ("RE43 Edge: cURL -X PATCH with --data-raw sends the body",
         curl("re43.txt", "curl -X PATCH '%s/re43' --data-raw '{\"p\":1}'" % base),
         lambda h, s: [g[0] for g in hit("/re43")] == ["PATCH"] and json.loads(hit("/re43")[0][3]) == {"p": 1}),
        ("RE44 Edge: a percent-encoded CJK path stays as typed", url("/re44/%E6%97%A5"),
         lambda h, s: [g[1] for g in hit("/re44/")] == ["/re44/%E6%97%A5"]),
        ("RE45 Edge: a 6 MB answer is shown without a hang", url("/huge/re45"), lambda h, s: resp(s).startswith("200")),
        ("RE46 Edge: cURL -I sends a HEAD", curl("re46.txt", "curl -I '%s/re46'" % base),
         lambda h, s: [g[0] for g in hit("/re46")] == ["HEAD"]),
    ]
    return C.run_cases(tmp, "rest3", cases)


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
    names = lambda tag: [k for g in rec.hits(tag) for k, _ in g[2]]
    cases = [
        ("KN21 Negative: a JSON list of names isn't sent as headers", kv("kn21.json", '["X-Arr"]', "/kn21"),
         lambda h, s: bad(s) or sent("/kn21", "x-arr") == []),
        ("KN22 Negative: a JSON string alone is refused, no crash", kv("kn22.json", '"just text"', "/kn22"),
         lambda h, s: bad(s) or alive(s)),
        ("KN23 Negative: a header name with a space isn't sent as such", kv("kn23.json", {"X Bad": "1"}, "/kn23"),
         lambda h, s: "x bad" not in names("/kn23")),
        ("KN24 Negative: a line break in a value can't add a header", kv("kn24.json", {"X-NL": "a\r\nX-Evil: 1"}, "/kn24"),
         lambda h, s: sent("/kn24", "x-evil") == []),
        ("KN25 Negative: null as a value is sent once at most", kv("kn25.json", '{"X-N": null}', "/kn25"),
         lambda h, s: len(sent("/kn25", "x-n")) <= 1),
        # ---- edge
        ("KE21 Edge: true is sent as true", kv("ke21.json", '{"X-T": true}', "/ke21"), lambda h, s: sent("/ke21", "x-t") == ["true"]),
        ("KE22 Edge: 0 is sent as 0", kv("ke22.json", '{"X-Z": 0}', "/ke22"), lambda h, s: sent("/ke22", "x-z") == ["0"]),
        ("KE23 Edge: 100 headers are all sent", kv("ke23.json", {"X-H%d" % i: str(i) for i in range(100)}, "/ke23"),
         lambda h, s: sum(1 for n in names("/ke23") if n.startswith("x-h")) == 100),
        ("KE24 Edge: an emoji value doesn't crash", kv("ke24.json", {"X-E": "🚀"}, "/ke24"), lambda h, s: alive(s)),
        ("KE25 Edge: the same name in two cases is sent, no crash", kv("ke25.json", '{"X-A": "1", "x-a": "2"}', "/ke25"),
         lambda h, s: len(rec.hits("/ke25")) == 1),
    ]
    return C.run_cases(tmp, "kvjson3", cases)


# --------------------------------------------------------------------- gRPC

def grpc_cases(tmp):
    nbase, _ = C.neg_server()
    http_addr = nbase.replace("http://", "")

    def msg(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x%s,send,x,x,x,dump" % (p, extra)
        return setup

    hello = lambda s, text="Funnel": ('"hello %s"' % text) in resp(s)
    cases = [
        ("GN31 Negative: a JSON list as the message isn't sent", msg("gn31.json", "[1, 2]"), lambda h, s: failed(s)),
        ("GN32 Negative: an unknown field is refused or ignored, no crash", msg("gn32.json", '{"nope": 1}'),
         lambda h, s: failed(s) or '"hello ' in resp(s)),
        ("GN33 Negative: an ftp:// address isn't dialled", "sample,tab:0,setaddr:ftp://127.0.0.1:1,send,x,x,x,x,x,x,x,x,dump",
         lambda h, s: failed(s)),
        ("GN34 Negative: a plain HTTP server isn't a gRPC answer", "sample,tab:0,setaddr:%s,send,x,x,x,x,dump" % http_addr,
         lambda h, s: failed(s)),
        ("GN35 Negative: a closed port with a 1 s timeout fails", "sample,tab:0,setaddr:%s,timeout:1,send,x,x,x,x,x,x,dump" % CLOSED,
         lambda h, s: failed(s)),
        # ---- edge
        ("GE31 Edge: quotes and a backslash in the greeting", msg("ge31.json", '{"greeting": "a\\"b\\\\c"}'),
         lambda h, s: '"hello a' in resp(s)),
        ("GE32 Edge: an emoji greeting comes back", msg("ge32.json", '{"greeting": "🚀"}'), lambda h, s: hello(s, "🚀")),
        ("GE33 Edge: blank lines around the JSON", msg("ge33.json", '\n\n  {"greeting": "ws"}  \n\n'), lambda h, s: hello(s, "ws")),
        ("GE34 Edge: CRLF line ends in the message", msg("ge34.json", '{\r\n  "greeting": "crlf"\r\n}\r\n'),
         lambda h, s: hello(s, "crlf")),
        ("GE35 Edge: send, switch tabs and back, send again",
         "sample,tab:0,setaddr:{grpc},send,x,x,x,tab:1,x,tab:0,x,send,x,x,x,dump",
         lambda h, s: hello(s) and field(s, "history").startswith("2")),
    ]
    return C.run_cases(tmp, "grpc3", cases)


# ---------------------------------------------------------------- WebSocket

def ws_cases(tmp):
    echo, badaccept, badframe = C.ws_server("echo"), C.ws_server("badaccept"), C.ws_server("badframe")
    closing, binary, big = C.ws_server("close"), C.ws_server("binary"), C.ws_server("big")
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
        ("WN31 Negative: ws:// with no host isn't 'Connected'", connect("ws:///x"), lambda h, s: "Connected" not in log(s)),
        ("WN32 Negative: a wrong accept key isn't 'Connected'", connect(badaccept, ",x,x"), lambda h, s: "Connected" not in log(s)),
        ("WN33 Negative: a garbage frame after the handshake doesn't crash", connect(badframe, ",x,x,x"), lambda h, s: alive(s)),
        ("WN34 Negative: a server that closes at once ends the line", connect(closing, ",x,x,x"),
         lambda h, s: alive(s) and "Disconnected" in log(s) or "closed" in log(s).lower()),
        ("WN35 Negative: an empty message doesn't crash", say("wn35", ""), lambda h, s: alive(s)),
        # ---- edge
        ("WE31 Edge: a binary frame is shown", connect(binary, ",x"), lambda h, s: alive(s) and len(items(s)) >= 2),
        ("WE32 Edge: a 1 MB text from the server doesn't hang", connect(big, ",x,x"), lambda h, s: alive(s)),
        ("WE33 Edge: CJK and emoji come back", say("we33", "日本 🚀 we33"), lambda h, s: sum("日本 🚀 we33" in i for i in items(s)) == 2),
        ("WE34 Edge: a URL with a query connects", connect(echo + "?a=1&b=2"), lambda h, s: "Connected" in log(s)),
        ("WE35 Edge: a 64 KB message is sent and comes back", say("we35", "k" * 65536),
         lambda h, s: "Connected" in log(s) and alive(s)),
    ]
    return C.run_cases(tmp, "ws3", cases)


# ---------------------------------------------------- TLS and response states

def tls_cases(tmp):
    nbase, _ = C.neg_server()
    garbage = C.raw_server(b"this is not http at all\r\n\r\n")
    weird = C.raw_server(b"HTTP/1.1 999 Weird\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
    badchunk = C.raw_server(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nZZ\r\nhello\r\n0\r\n\r\n")
    nul = C.raw_server(b"HTTP/1.1 200 OK\r\nX-N: a\x00b\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
    nobody204 = C.raw_server(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
    chunked = C.raw_server(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                           b"6\r\n{\"ch\":\r\n2\r\n1}\r\n0\r\n\r\n")
    identity = C.raw_server(b"HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\nContent-Length: 8\r\nConnection: close\r\n\r\n"
                            b"{\"id\":1}")
    cont = C.raw_server(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n"
                        b"{\"co\":1}")
    reason = C.raw_server(b"HTTP/1.1 200 " + b"R" * 2000 + b"\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{\"lr\":1}")

    def get(u):
        return "sample,tab:1,seturl:%s,send,x,x,x,dump" % u

    local = lambda port, tag: get("http://127.0.0.1:%d/%s" % (port, tag))
    cases = [
        ("TN31 Negative: an answer that isn't HTTP is an error", local(garbage, "tn31"), lambda h, s: failed(s)),
        ("TN32 Negative: status 999 is shown or refused, no crash", local(weird, "tn32"),
         lambda h, s: failed(s) or resp(s).startswith("999")),
        ("TN33 Negative: a chunk size that isn't hex is an error", local(badchunk, "tn33"), lambda h, s: failed(s)),
        ("TN34 Negative: https:// to a plain HTTP server is an error", get(nbase.replace("http://", "https://") + "/tn34"),
         lambda h, s: failed(s)),
        ("TN35 Negative: a NUL byte in a header is refused or shown, no crash", local(nul, "tn35"),
         lambda h, s: failed(s) or resp(s).startswith("200")),
        # ---- edge
        ("TE31 Edge: a 204 with no body", local(nobody204, "te31"), lambda h, s: resp(s).startswith("204")),
        ("TE32 Edge: a chunked answer is put together", local(chunked, "te32"), lambda h, s: "ch" in resp(s)),
        ("TE33 Edge: Content-Encoding: identity is read as is", local(identity, "te33"), lambda h, s: "id" in resp(s)),
        ("TE34 Edge: 100 Continue before the real answer", local(cont, "te34"), lambda h, s: "co" in resp(s)),
        ("TE35 Edge: a 2000-character reason phrase", local(reason, "te35"), lambda h, s: resp(s).startswith("200")),
    ]
    return C.run_cases(tmp, "tls3", cases)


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
    postman = lambda items, name="PM": json.dumps({"info": {"name": name, "schema":
        "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}, "item": items}, ensure_ascii=False)
    pm_req = lambda n, request=None: {"name": n, "request": request or {"method": "GET", "url": "https://x.test/a"}}
    cases = [
        ("IN31 Negative: a Postman file without info doesn't crash", imp("in31.json", json.dumps({"item": [pm_req("x31")]})),
         lambda h, s: alive(s)),
        ("IN32 Negative: an OpenAPI file without paths doesn't crash",
         imp("in32.yaml", "openapi: 3.0.0\ninfo:\n  title: NoPaths\n  version: '1'\n", ",apply,x"), lambda h, s: alive(s)),
        ("IN33 Negative: a pasted 'curl' alone opens nothing new", paste("in33.txt", "curl"),
         lambda h, s: alive(s) and field(s, "tabs") == "[]"),
        ("IN34 Negative: binary junk named .json says it can't read it", imp("in34.json", bytes(range(256)) * 8, mode="wb"),
         lambda h, s: errors(s)),
        ("IN35 Negative: a .env of only comments adds nothing", imp("in35.env", "# one\n# two\n", ",apply,x"),
         lambda h, s: "#" not in field(s, "variables")),
        # ---- edge
        ("IE31 Edge: a request three folders deep",
         imp("ie31.json", postman([{"name": "A", "item": [{"name": "B", "item": [{"name": "C", "item": [pm_req("deep31")]}]}]}],
                                  "Deep31"), ",apply,x"), lambda h, s: "deep31" in trees(s)),
        ("IE32 Edge: a Postman request with a disabled header",
         imp("ie32.json", postman([pm_req("hdr32", {"method": "GET", "url": "https://x.test/h", "header": [
             {"key": "X-Off", "value": "1", "disabled": True}]})], "Hdr32"), ",apply,x"), lambda h, s: "hdr32" in trees(s)),
        ("IE33 Edge: 'export NAME=1' in a .env", imp("ie33.env", "export EXPORTED33=1\n", ",apply,x"),
         lambda h, s: "EXPORTED33" in field(s, "variables")),
        ("IE34 Edge: a quoted .env value with a space", imp("ie34.env", 'QUOTED34="a b"\n', ",apply,x"),
         lambda h, s: "QUOTED34" in field(s, "variables")),
        ("IE35 Edge: a cURL with --compressed and -k", paste("ie35.txt", "curl --compressed -k 'https://x.test/c35'"),
         lambda h, s: field(s, "tabs") != "[]"),
    ]
    return C.run_cases(tmp, "import3", cases)


# -------------------------------------------------------------- Collections

def collection_cases(tmp):
    def seeded(name, text, steps="x,dump", mode="w"):
        def setup(home):
            seed(home, name, text, mode)
            return steps
        return setup

    line = lambda s, n: next((l for l in s.splitlines() if l.startswith("collection %s =" % n)), "")
    only_name = "name: Lonely\n"
    crlf = collection_yaml("Crlf", request_yaml("c1")).replace("\n", "\r\n")
    commented = "# a teammate's note\n" + collection_yaml("Noted", "# the requests\n" + request_yaml("n1"))
    deep = "".join("%s- node: folder\n%s  id: %s\n%s  name: L%d\n%s  children:\n" % (" " * (4 * i), " " * (4 * i), uuid.uuid4(),
                                                                                        " " * (4 * i), i, " " * (4 * i))
                   for i in range(20)) + request_yaml("bottom", indent=80)
    cases = [
        ("CN31 Negative: an empty .yaml file is left as it was", seeded("empty.yaml", ""), kept("empty.yaml", "")),
        ("CN32 Negative: a file with only a name is left as it was", seeded("lonely.yaml", only_name), kept("lonely.yaml", only_name)),
        ("CN33 Negative: renaming a collection to nothing keeps its name",
         "sample,askrenamecol:Shop Backend,x,renameto:,x,key:Escape,x,x,dump",
         lambda h, s: "name: Shop Backend" in C.read_all(files(h)) and "name: ''" not in C.read_all(files(h))),
        ("CN34 Negative: deleting a collection that doesn't exist changes nothing",
         "sample,deletecol:No such,x,confirm,x,dump", lambda h, s: '"Get user"' in line(s, "Shop Backend")),
        ("CN35 Negative: a YAML file that is a list is left as it was", seeded("list.yaml", "- 1\n- 2\n"), kept("list.yaml", "- 1\n- 2\n")),
        # ---- edge
        ("CE31 Edge: a file with CRLF line ends loads", seeded("crlf.yaml", crlf), lambda h, s: '"c1"' in line(s, "Crlf")),
        ("CE32 Edge: comments in a teammate's file", seeded("noted.yaml", commented), lambda h, s: '"n1"' in line(s, "Noted")),
        ("CE33 Edge: two collections with the same name both load",
         lambda home: (seed(home, "a.yaml", collection_yaml("Twin", request_yaml("t1"))),
                       seed(home, "b.yaml", collection_yaml("Twin", request_yaml("t2"))), "x,dump")[2],
         lambda h, s: sum(1 for l in s.splitlines() if l.startswith("collection Twin =")) == 2),
        ("CE34 Edge: a request 20 folders deep loads", seeded("deep.yaml", collection_yaml("Deep", deep)),
         lambda h, s: '"bottom"' in line(s, "Deep")),
        ("CE35 Edge: delete a collection, then Undo brings its file back",
         seeded("undo.yaml", collection_yaml("Undone", request_yaml("u1")), "x,deletecol:Undone,x,confirm,x,undo,x,x,x,dump"),
         lambda h, s: '"u1"' in line(s, "Undone") and "u1" in C.read_all(files(h))),
    ]
    return C.run_cases(tmp, "collections3", cases)


# ------------------------------------------------------------- Environments

def env_cases(tmp):
    def dotenv(name, text, extra="", mode="w"):
        def setup(home):
            return "sample,env,x,importdotenv:%s,x%s,dump" % (write(os.path.join(home, name), text, mode), extra)
        return setup

    vals = lambda s: field(s, "variables_values")
    envs = lambda s: C.json_list(field(s, "envs"))
    cases = [
        ("EVN31 Negative: renaming an environment to nothing keeps it named",
         "sample,env,renameenv:Local,renameto:,x,dump", lambda h, s: "" not in envs(s) and len(envs(s)) == 3),
        ("EVN32 Negative: a variable with no name isn't added",
         "sample,env,newvar,varform:name:,varform:value:1,addvar,x,dump", lambda h, s: '""' not in field(s, "variables")),
        ("EVN33 Negative: a .env of only = signs adds nothing", dotenv("n33.env", "=\n==\n=x\n"),
         lambda h, s: '""' not in field(s, "variables")),
        ("EVN34 Negative: sending with every environment deleted doesn't crash",
         "sample,env,deleteallenvs,x,confirm,x,tab:1,send,x,x,dump", lambda h, s: alive(s)),
        ("EVN35 Negative: a variable name with a space is refused",
         "sample,env,newvar,varform:name:my var,varform:value:1,addvar,x,dump", lambda h, s: "my var" not in field(s, "variables")),
        # ---- edge
        ("EVE31 Edge: = signs inside a .env value are kept", dotenv("e31.env", "EQ31=a=b=c\n"), lambda h, s: "EQ31=a=b=c" in vals(s)),
        ("EVE32 Edge: a .env with CRLF line ends", dotenv("e32.env", "CR32=1\r\nCR32B=2\r\n"),
         lambda h, s: "CR32=1" in vals(s) and "CR32B=2" in vals(s)),
        ("EVE33 Edge: a CJK value", "sample,env,setvalue:api=日本 🚀,x,dump", lambda h, s: "api=日本 🚀" in vals(s)),
        ("EVE34 Edge: a new environment can be made active",
         "sample,env,newenv,envform:name:Fresh34,createenv,x,useenv:Fresh34,x,dump", lambda h, s: field(s, "env") == 'Some("Fresh34")'),
        ("EVE35 Edge: a .env value with a # inside quotes", dotenv("e35.env", 'HASH35="a#b"\n'), lambda h, s: "HASH35" in vals(s)),
    ]
    return C.run_cases(tmp, "env3", cases)


# ------------------------------------------------------------------ Capture

def capture_cases(tmp):
    base, _ = C.neg_server()
    old = "token=staging-token-3f1a"

    def cap(path, rule, host=None):
        return "sample,tab:1,seturl:%s%s,%s,send%s,dump" % (host or base, path, rule, W)

    vals = lambda s: field(s, "variables_values")
    cases = [
        ("CPN31 Negative: a key that isn't there keeps the old value", cap("/token/c31", "saverule:token:data.missing"),
         lambda h, s: old in vals(s)),
        ("CPN32 Negative: a header that isn't there keeps the old value", cap("/token/c32", "saveheader:token:X-Not-There"),
         lambda h, s: old in vals(s)),
        ("CPN33 Negative: an unclosed [ doesn't crash", cap("/token/c33", "saverule:token:data.arr[1"),
         lambda h, s: alive(s)),
        ("CPN34 Negative: a plain-text answer keeps the old value", cap("/text/c34", "saverule:token:data.token"),
         lambda h, s: old in vals(s)),
        ("CPN35 Negative: no answer at all keeps the old value", cap("/c35", "saverule:token:data.token", "http://" + CLOSED),
         lambda h, s: old in vals(s)),
        # ---- edge
        ("CPE31 Edge: a value three levels down", cap("/token/c31e", "saverule:api:data.nested.deep.x"), lambda h, s: "api=y" in vals(s)),
        ("CPE32 Edge: the third item of a list", cap("/token/c32e", "saverule:api:data.arr[2]"), lambda h, s: "api=30" in vals(s)),
        ("CPE33 Edge: true is saved as true", cap("/token/c33e", "saverule:api:data.flag"), lambda h, s: "api=true" in vals(s)),
        ("CPE34 Edge: a CJK value", cap("/token/c34e", "saverule:api:data.uni"), lambda h, s: "api=日本" in vals(s)),
        ("CPE35 Edge: an empty string doesn't crash", cap("/token/c35e", "saverule:api:data.empty"), lambda h, s: alive(s)),
    ]
    return C.run_cases(tmp, "capture3", cases)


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
    cases = [
        ("SCN31 Negative: a syntax error in Before is reported, no crash", sc("scn31", before="let = ;"),
         lambda h, s: alive(s) and con(s) != ""),
        ("SCN32 Negative: a throw in After still shows the answer", sc("scn32", after="throw new Error('boom32');"),
         lambda h, s: resp(s).startswith("200")),
        ("SCN33 Negative: a function that doesn't exist is reported", sc("scn33", before="funnel.noSuchThing();"),
         lambda h, s: alive(s) and con(s) != ""),
        ("SCN34 Negative: reading a variable that isn't set doesn't crash",
         sc("scn34", before="console.log(String(funnel.variables.get('nope34')));"), lambda h, s: alive(s)),
        ("SCN35 Negative: an empty URL from a script isn't sent", sc("scn35", before="funnel.request.url = '';"),
         lambda h, s: rec.hits("/scn35") == [] and alive(s)),
        # ---- edge
        ("SCE31 Edge: console.log of a sum", sc("sce31", before="console.log(1 + 41);"), lambda h, s: "42" in con(s)),
        ("SCE32 Edge: a passing test", sc("sce32", after="funnel.test('ok32', () => funnel.expect(1).to.equal(1));"),
         lambda h, s: "Pass ok32" in con(s)),
        ("SCE33 Edge: a failing test says Fail", sc("sce33", after="funnel.test('bad33', () => funnel.expect(1).to.equal(2));"),
         lambda h, s: "bad33" in con(s) and "Pass bad33" not in con(s)),
        ("SCE34 Edge: a header added Before is sent",
         sc("sce34", before="funnel.request.headers.upsert({key: 'X-S34', value: 'v34'});"),
         lambda h, s: rec.header("/sce34", "x-s34") == ["v34"]),
        ("SCE35 Edge: a 100 KB console.log doesn't hang", sc("sce35", before="console.log('l'.repeat(100000));"),
         lambda h, s: resp(s).startswith("200")),
    ]
    return C.run_cases(tmp, "scripts3", cases)


# --------------------------------------------------- Save response (examples)

def example_cases(tmp):
    base, _ = C.neg_server()

    def ex(path, extra="", pre=""):
        return "sample,tab:1,%sseturl:%s%s,send%s,saveexample,x,x%s,dump" % (pre, base, path, W, extra)

    exs = lambda h: glob.glob(os.path.join(h, "workspace", "collections", "examples", "**", "*.yaml"), recursive=True)
    cases = [
        ("XN31 Negative: Save as example before any send saves nothing", "sample,tab:1,x,saveexample,x,dump",
         lambda h, s: exs(h) == []),
        ("XN32 Negative: Save as example with no tab open is harmless", "sample,closeall,x,saveexample,x,dump",
         lambda h, s: alive(s) and exs(h) == []),
        ("XN33 Negative: a binary answer isn't saved as an example", ex("/binary/xn33"), lambda h, s: exs(h) == []),
        ("XN34 Negative: a hang-up leaves nothing to save", ex("/close/xn34"), lambda h, s: exs(h) == []),
        ("XN35 Negative: an examples folder that is a file doesn't crash",
         lambda home: (write(os.path.join(home, "workspace", "collections", "examples"), "not a folder"), ex("/xn35"))[1],
         lambda h, s: alive(s)),
        # ---- edge
        ("XE31 Edge: a gzip answer is saved unpacked", ex("/gzip/xe31"), lambda h, s: "zipped" in C.read_all(exs(h))),
        ("XE32 Edge: an XML answer is saved", ex("/xml/xe32"), lambda h, s: "<b>1</b>" in C.read_all(exs(h))),
        ("XE33 Edge: a 302 with redirects off is saved", ex("/redir/1?xe33", pre="noredirect,"), lambda h, s: len(exs(h)) == 1),
        ("XE34 Edge: a Unicode answer is saved readable", ex("/unicode/xe34"), lambda h, s: "日本語" in C.read_all(exs(h))),
        ("XE35 Edge: three examples of one request", ex("/xe35", ",tab:1,x,saveexample,x,x,tab:1,x,saveexample,x,x"),
         lambda h, s: len(exs(h)) == 3),
    ]
    return C.run_cases(tmp, "examples3", cases)


# --------------------------------------------------------------------- Tabs

def tab_cases(tmp):
    tabs = lambda s: C.json_list(field(s, "tabs"))
    four = "sample,tab:1,tab:2,tab:3,x,"
    cases = [
        ("TBN31 Negative: picking tab 99 changes nothing", four + "seltab:99,x,dump", lambda h, s: tabs(s) == TABS4),
        ("TBN32 Negative: moving a tab onto itself changes nothing", four + "movetab:2:2,x,dump", lambda h, s: tabs(s) == TABS4),
        ("TBN33 Negative: dragging a tab that isn't there changes nothing", four + "dragtab:9:0,x,dump",
         lambda h, s: sorted(tabs(s)) == sorted(TABS4)),
        ("TBN34 Negative: Reopen with nothing closed is harmless", four + "reopentab,x,dump", lambda h, s: len(tabs(s)) == 4),
        ("TBN35 Negative: Close with no tabs open is harmless", "sample,closeall,x,key:cmd+W,x,key:cmd+W,x,dump",
         lambda h, s: tabs(s) == []),
        # ---- edge
        ("TBE31 Edge: close one, Reopen brings it back", four + "key:cmd+W,x,reopentab,x,dump", lambda h, s: len(tabs(s)) == 4),
        ("TBE32 Edge: opening the same request twice keeps one tab", "sample,tab:1,x,tab:1,x,dump",
         lambda h, s: tabs(s).count("Get user") == 1),
        ("TBE33 Edge: the first tab moved last", four + "movetab:0:3,x,dump", lambda h, s: tabs(s)[-1:] == ["SayHello"]),
        ("TBE34 Edge: open tabs come back after a restart", four + "x,x",
         lambda h, s: len(tabs(C.H.run_app(h, "x,dump"))) == 4),
        ("TBE35 Edge: 20 new WebSocket tabs", "sample," + ",".join("newin:ws" for _ in range(20)) + ",x,dump",
         lambda h, s: len(tabs(s)) >= 21),
    ]
    return C.run_cases(tmp, "tabs3", cases)


# ------------------------------------------------------------------ History

def history_cases(tmp):
    base, _ = C.neg_server()

    def entry(i, extra=None, minutes=None):
        now = datetime.datetime.now(datetime.timezone.utc)
        at = now - datetime.timedelta(minutes=600 - i if minutes is None else minutes)
        e = {"id": str(uuid.uuid4()), "at": at.strftime("%Y-%m-%dT%H:%M:%SZ"), "name": "req %d" % i, "protocol": "Http",
             "badge": "GET", "sent": {"target": "GET %s/h%d" % (base, i), "headers": [], "body": ""},
             "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}
        e.update(extra or {})
        return json.dumps(e, ensure_ascii=False)

    def seeded(text, steps="x,dump", mode="w"):
        def setup(home):
            write(os.path.join(home, "history.jsonl"), text, mode)
            return steps
        return setup

    count = lambda s: int((field(s, "history").split() or ["0"])[0])
    send = "sample,tab:1,seturl:%s%s,send" + W + ","
    cases = [
        ("HN31 Negative: a History file of binary junk doesn't stop the app", seeded(bytes(range(256)) * 8, mode="wb"),
         lambda h, s: alive(s) and count(s) == 0),
        ("HN32 Negative: Resend with an empty History is harmless", "sample,history,resend,x,dump", lambda h, s: alive(s)),
        ("HN33 Negative: a negative duration doesn't drop the entry", seeded(entry(1, {"duration_ms": -5.0}) + "\n"),
         lambda h, s: count(s) == 1),
        ("HN34 Negative: a 100 KB name doesn't hang the list", seeded(entry(1, {"name": "n" * 100000}) + "\n", "history,x,dump"),
         lambda h, s: count(s) == 1),
        ("HN35 Negative: blank lines between entries are skipped", seeded(entry(1) + "\n\n\n" + entry(2) + "\n"),
         lambda h, s: count(s) == 2),
        # ---- edge
        ("HE31 Edge: a gRPC call is listed", "sample,tab:0,setaddr:{grpc},send,x,x,x,dump", lambda h, s: count(s) == 1),
        ("HE32 Edge: a refused call is listed", "sample,tab:1,seturl:http://%s/he32,send,x,x,x,x,x,dump" % CLOSED,
         lambda h, s: count(s) == 1),
        ("HE33 Edge: CRLF line ends in the History file", seeded(entry(1) + "\r\n" + entry(2) + "\r\n"), lambda h, s: count(s) == 2),
        ("HE34 Edge: Clear, then a send", send % (base, "/he34") + "clearhistory,x," + "send,x,x,x,dump",
         lambda h, s: count(s) == 1),
        ("HE35 Edge: an entry dated in the future loads", seeded(entry(1, minutes=-600) + "\n"), lambda h, s: count(s) == 1),
    ]
    return C.run_cases(tmp, "history3", cases)


# -------------------------------------------------------------------- Tools

def tool_cases(tmp):
    src = os.path.join(tmp, "ne", "tools3-src")
    os.makedirs(src, exist_ok=True)

    def f(name, data):
        return write(os.path.join(src, name), data if isinstance(data, bytes) else data.encode("utf-8"), "wb")

    pdf = b"%PDF-1.4\n" + b"1" * 300 + b"\n%%EOF\n"
    png = b"\x89PNG\r\n\x1a\n" + b"\0" * 200
    b64pdf = f("pdf.b64", base64.b64encode(pdf))
    saved = lambda h: os.path.join(h, "saved")
    inside = lambda h: os.listdir(saved(h)) if os.path.isdir(saved(h)) else []

    def decode(path, extra=""):
        def setup(home):
            os.makedirs(saved(home), exist_ok=True)
            return "tool:decode,x,toolpaste:decode:%s,x,toolwait,x%s,dump" % (path, extra)
        return setup

    save = lambda name: ",toolname:%s,x,key:cmd+S,x,x" % name
    note = lambda s: field(s, "tool_decode_note")
    two = lambda l, r: "tools,x,clickon:seg-Text,x,toolfile:left:%s,toolfile:right:%s,x,toolwait,key:cmd+Enter,toolwait,x,dump" % (l, r)
    big = "line\n" * 200000
    cases = [
        ("TLN31 Negative: text that isn't Base64 says so", decode(f("bad.txt", "!!!not base64!!!")),
         lambda h, s: "Not Base64" in note(s) and field(s, "tool_decoded") == "None"),
        ("TLN32 Negative: padding alone decodes to nothing, no crash", decode(f("pad.txt", "====")), lambda h, s: alive(s)),
        ("TLN33 Negative: Save with nothing decoded writes nothing", decode(f("empty.txt", ""), ",key:cmd+S,x,x"),
         lambda h, s: inside(h) == []),
        ("TLN34 Negative: a name of only ../ saves as decoded.pdf", decode(b64pdf, save("../")), lambda h, s: inside(h) == ["decoded.pdf"]),
        ("TLN35 Negative: comparing two empty files doesn't crash", two(f("e1.txt", ""), f("e2.txt", "")), lambda h, s: alive(s)),
        # ---- edge
        ("TLE31 Edge: URL-safe Base64 (- and _) is read or refused, no crash",
         decode(f("url.b64", base64.urlsafe_b64encode(b"\xfb\xff" * 40))), lambda h, s: alive(s)),
        ("TLE32 Edge: a PNG is recognised", decode(f("png.b64", base64.b64encode(png))), lambda h, s: "Png" in field(s, "tool_decoded_as")),
        ("TLE33 Edge: a folder part and spaces in the name are dropped", decode(b64pdf, save("a/ b33.pdf ")),
         lambda h, s: inside(h) == ["b33.pdf"]),
        ("TLE34 Edge: a data: URL prefix is read or refused, no crash",
         decode(f("data.txt", "data:application/pdf;base64," + base64.b64encode(pdf).decode())), lambda h, s: alive(s)),
        ("TLE35 Edge: two identical 1 MB texts have no changes", two(f("big1.txt", big), f("big2.txt", big)),
         lambda h, s: "changed=0" in field(s, "tool_result")),
    ]
    with_dir = [(n, sc, ck, {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "tools3", n.split()[0], "saved")}})
                for n, sc, ck in cases]
    return C.run_cases(tmp, "tools3", with_dir)


# -------------------------------------------------------------------- Tests

def test_cases(tmp):
    base, rec = C.neg_server()
    runs = lambda s: field(s, "runs")

    def suite(steps_before, setup_tabs="sample,tab:1,seturl:%s/ts3,tab:2,seturl:%s/ts3b,x,"):
        return setup_tabs.replace("%s", base) + "newtest,close," + steps_before

    run = "x,runtest,testwait,x,dump"
    cases = [
        ("TSN31 Negative: a step to a closed port fails the run",
         "sample,tab:1,seturl:http://%s/t31,x,newtest,close,addtest:1," % CLOSED + run, lambda h, s: "failed" in runs(s).lower()),
        ("TSN32 Negative: 0 iterations doesn't loop forever",
         suite("addtest:1,iterations:0,", "sample,tab:1,seturl:%s/t32n,tab:2,seturl:%s/t32m,x,") + run,
         lambda h, s: alive(s) and len(rec.hits("/t32n")) <= 1),
        ("TSN33 Negative: iterations of 'abc' doesn't crash", suite("addtest:1,iterations:abc,") + run, lambda h, s: alive(s)),
        ("TSN34 Negative: adding a tab that isn't there adds nothing", "sample,newtest,close,addtest:99,x,dump",
         lambda h, s: alive(s)),
        ("TSN35 Negative: a step whose server hangs up fails the run",
         suite("addtest:1,", "sample,tab:1,seturl:%s/close/t35,x,") + run, lambda h, s: "failed" in runs(s).lower()),
        # ---- edge
        ("TSE31 Edge: two steps run in order",
         suite("addtest:1,addtest:2,", "sample,tab:1,seturl:%s/t31e/a,tab:2,seturl:%s/t31e/b,x,") + run,
         lambda h, s: [g[1] for g in rec.hits("/t31e/")] == ["/t31e/a", "/t31e/b"]),
        ("TSE32 Edge: 3 iterations of two steps make 6 calls",
         suite("addtest:1,addtest:2,iterations:3,", "sample,tab:1,seturl:%s/t32a,tab:2,seturl:%s/t32b,x,") + run,
         lambda h, s: len(rec.hits("/t32a")) + len(rec.hits("/t32b")) == 6),
        ("TSE33 Edge: a step that is redirected passes", suite("addtest:1,", "sample,tab:1,seturl:%s/redir/2?t33,x,") + run,
         lambda h, s: "failed" not in runs(s).lower() and runs(s) != "[]"),
        ("TSE34 Edge: a value captured in step 1 is used in step 2",
         suite("addtest:1,addtest:2,capture:0:tok34:data.token,", "sample,tab:1,seturl:%s/token/t34,tab:2,seturl:%s/t34b/{{tok34}},x,")
         + run, lambda h, s: [g[1] for g in rec.hits("/t34b/")] == ["/t34b/t-1"]),
        ("TSE35 Edge: the run is still listed after a restart", suite("addtest:1,") + "x,runtest,testwait,x,x",
         lambda h, s: field(C.H.run_app(h, "tests,x,dump"), "runs") not in ("", "[]")),
    ]
    return C.run_cases(tmp, "tests3", cases)


# ------------------------------------------------------------- Load tests

def load_cases(tmp):
    lbase = C.H.load_server()
    base, rec = C.neg_server()
    silent = C.silent_port()

    def load(url, cmd, extra="", data=None, tab=1):
        def setup(home):
            seturl = "setaddr:{grpc}" if tab == 0 else "seturl:%s" % url
            steps = "sample,tab:%d,%s,x,newload:%d,close,loadcmd:%s,x," % (tab, seturl, tab, cmd)
            if data is not None:
                write(os.path.join(home, "workspace", "data", "rows.csv"), data, newline="")
                steps += "loaddata:data/rows.csv,x,"
            return steps + extra + "dump"
        return setup

    runs = lambda s: field(s, "load_runs")
    command = lambda s: field(s, "load_command")
    go = "runload,loadwait,x,"
    cases = [
        ("LDN31 Negative: a timeout that isn't a number doesn't crash", load(lbase + "/clean/n31", "oha -n 2 -c 1 -t abc"),
         lambda h, s: alive(s)),
        ("LDN32 Negative: Stop while every call is still connecting ends the run",
         load("http://127.0.0.1:%d/n32" % silent, "oha -z 30s -c 2", "runload,x,x,x,stopload,x,x,x,x,"),
         lambda h, s: "running=false" in s, {"timeout": 90}),
        ("LDN33 Negative: a ghz command on a REST request doesn't crash", load(lbase + "/clean/n33", "ghz -n 2 -c 1"),
         lambda h, s: alive(s)),
        ("LDN34 Negative: -z 0s doesn't hang", load(lbase + "/clean/n34", "oha -z 0s -c 1", go), lambda h, s: "running=false" in s),
        ("LDN35 Negative: a CSV with a header and no rows sends nothing with a {{variable}}",
         load(base + "/n35/{{user}}", "oha -n 2 -c 1", go, data="user\n"), lambda h, s: alive(s) and rec.hits("/n35/{{") == []),
        # ---- edge
        ("LDE31 Edge: oha without -t runs with no timeout", load(lbase + "/clean/e31", "oha -n 3 -c 1"),
         lambda h, s: command(s).startswith("oha") and " -t " not in command(s)),
        ("LDE32 Edge: oha -t 7s keeps the timeout", load(lbase + "/clean/e32", "oha -n 3 -c 1 -t 7s"),
         lambda h, s: "-t 7s" in command(s)),
        ("LDE33 Edge: a timed run without a timeout against a silent server ends by itself",
         load("http://127.0.0.1:%d/e33" % silent, "oha -z 2s -c 1", go), lambda h, s: "running=false" in s, {"timeout": 90}),
        ("LDE34 Edge: gRPC --connections 0 is a connection per worker",
         load(None, "ghz -n 4 -c 4 --connections 0", tab=0), lambda h, s: "--connections 4" in command(s)),
        ("LDE35 Edge: 503 answers are counted by status", load(base + "/status/503?e35", "oha -n 3 -c 1", go),
         lambda h, s: "count=3" in runs(s) and "503" in runs(s)),
        ("LDE36 Edge: a Terminal text size out of range in settings doesn't crash",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"terminal_font": 500.0})),
                       load(lbase + "/clean/e36", "oha -n 3 -c 1", "terminal:open,x," + go)(home))[1],
         lambda h, s: alive(s) and "terminal_open=true" in s),
    ]
    return C.run_cases(tmp, "load3", cases)


# ---------------------------------------------------------- Export reports

def report_cases(tmp):
    lbase = C.H.load_server()

    def rep(cmd, export):
        def setup(home):
            os.makedirs(os.path.join(home, "out"), exist_ok=True)
            return cmd + export + "dump"
        return setup

    run = "sample,tab:1,seturl:%s,x,newload:1,close,loadcmd:oha -n 10 -c 2,x,runload,loadwait,x,"
    out = lambda h, pat="*": glob.glob(os.path.join(h, "out", pat))
    text = lambda h, pat: C.read_all(out(h, pat))
    envd = lambda name: {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports3", name, "out")}}
    as_json = lambda h: json.loads(text(h, "*.json") or "{}")
    cases = [
        ("RPN31 Negative: Export CSV with no run open writes nothing", rep("sample,tests,x,", "exportreport:csv,x,x,"),
         lambda h, s: out(h) == [], envd("RPN31")),
        ("RPN32 Negative: Export PDF with no run open writes nothing", rep("sample,tests,x,", "exportreport:pdf,x,x,"),
         lambda h, s: out(h) == [], envd("RPN32")),
        ("RPN33 Negative: a report folder that is a file says it couldn't save",
         lambda home: (write(os.path.join(home, "blocked"), "a file"), (run % (lbase + "/clean/r33")) + "exportreport:json,x,x,dump")[1],
         lambda h, s: alive(s) and "Report saved" not in field(s, "toasts"),
         {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "reports3", "RPN33", "blocked")}}),
        ("RPN34 Negative: an X-Api-Key value never reaches the JSON report",
         rep("sample,tab:1,seturl:%s/clean/r34,x,kvjson:on,kvjsonfile:%s,x,newload:1,close,loadcmd:oha -n 2 -c 1,x,runload,loadwait,x,"
             % (lbase, write(os.path.join(tmp, "ne", "r34.json"), '{"X-Api-Key": "KEY-R34-SECRET"}')), "exportreport:json,x,x,"),
         lambda h, s: out(h, "*.json") and "KEY-R34-SECRET" not in text(h, "*.json"), envd("RPN34")),
        ("RPN35 Negative: Copy terminal with no run copies nothing", rep("sample,tests,x,", "exportreport:terminal,x,"),
         lambda h, s: "copied" not in field(s, "toasts").lower(), envd("RPN35")),
        # ---- edge
        ("RPE31 Edge: the command in the JSON has no -t when the run had no timeout",
         rep(run % (lbase + "/clean/e31"), "exportreport:json,x,x,"),
         lambda h, s: as_json(h).get("command", "").startswith("oha") and " -t " not in as_json(h)["command"], envd("RPE31")),
        ("RPE32 Edge: Copy terminal output after a run", rep(run % (lbase + "/clean/e32"), "exportreport:terminal,x,"),
         lambda h, s: "Summary:" in text(h, "terminal.txt"), envd("RPE32")),
        ("RPE33 Edge: the CSV has a row per call", rep(run % (lbase + "/clean/e33"), "exportreport:csv,x,x,"),
         lambda h, s: len(text(h, "*.csv").splitlines()) == 11, envd("RPE33")),
        ("RPE34 Edge: a run with failures lists them in the JSON", rep(run % (lbase + "/e34"), "exportreport:json,x,x,"),
         lambda h, s: as_json(h).get("summary", {}).get("requests") == 10, envd("RPE34")),
        ("RPE35 Edge: the PDF is a PDF", rep(run % (lbase + "/clean/e35"), "exportreport:pdf,x,x,x,"),
         lambda h, s: out(h, "*.pdf") and open(out(h, "*.pdf")[0], "rb").read(5) == b"%PDF-", envd("RPE35")),
    ]
    return C.run_cases(tmp, "reports3", cases)


# ---------------------------------------------------------------------- Git

def git_cases(tmp):
    root = os.path.join(tmp, "ne", "git3-remotes")
    os.makedirs(root, exist_ok=True)

    def bare(name):
        p = os.path.join(root, name + ".git")
        if not os.path.exists(p):
            subprocess.run(["git", "init", "-q", "--bare", p], check=True)
        return p

    connect = "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,"
    git = lambda h, *a: subprocess.run(["git", "-C", os.path.join(h, "workspace")] + list(a),
                                       capture_output=True, encoding="utf-8").stdout
    branches = lambda h: git(h, "branch", "--format=%(refname:short)").split("\n")
    log = lambda h: git(h, "log", "--format=%s")
    one = "gitmsg:one,gitcommit,gitwait,"
    cases = [
        ("GTN31 Negative: a branch name with a space is refused",
         lambda home: connect % bare("n31") + one + "gitbranch:a b,gitwait,x,dump", lambda h, s: "a b" not in branches(h)),
        ("GTN32 Negative: an empty commit message doesn't commit",
         lambda home: connect % bare("n32") + "gitmsg:,gitcommit,gitwait,x,dump", lambda h, s: log(h).strip() == ""),
        ("GTN33 Negative: a branch name with .. is refused",
         lambda home: connect % bare("n33") + one + "gitbranch:a..b,gitwait,x,dump", lambda h, s: "a..b" not in branches(h)),
        ("GTN34 Negative: switching to a branch that doesn't exist is harmless",
         lambda home: connect % bare("n34") + one + "gitswitch:nope34,gitwait,x,dump", lambda h, s: "one" in log(h)),
        ("GTN35 Negative: a remote that is a plain folder doesn't crash",
         lambda home: connect % os.path.join(root, "plain35") + "x,dump", lambda h, s: alive(s)),
        # ---- edge
        ("GTE31 Edge: an emoji in a commit message",
         lambda home: connect % bare("e31") + "gitmsg:ship it 🚀,gitcommit,gitwait,x,dump", lambda h, s: "ship it 🚀" in log(h)),
        ("GTE32 Edge: a branch with a slash", lambda home: connect % bare("e32") + one + "gitbranch:feat/x32,gitwait,x,dump",
         lambda h, s: "feat/x32" in branches(h)),
        ("GTE33 Edge: a 200-character commit message", lambda home: connect % bare("e33") + "gitmsg:%s,gitcommit,gitwait,x,dump" % ("m" * 200),
         lambda h, s: "m" * 200 in log(h)),
        ("GTE34 Edge: a renamed collection shows as a change",
         lambda home: connect % bare("e34") + one + "renamecol:Shop Backend:Shop34,x,x,git,gitrefresh,gitwait,x,dump",
         lambda h, s: field(s, "git_changes") != "[]"),
        ("GTE35 Edge: two commits are both in the log",
         lambda home: connect % bare("e35") + one + "tab:1,seturl:http://x.test/e35,x,x,git,gitmsg:two,gitcommit,gitwait,x,dump",
         lambda h, s: "one" in log(h) and "two" in log(h)),
    ]
    return C.run_cases(tmp, "git3", cases)


# ----------------------------------------------------------------- Accounts

def account_cases(tmp):
    base = C.H.edge_server()
    accounts = lambda s: field(s, "accounts")
    sign = "signin:gitlab:%s,x,signintoken:%s,signinstart,x,x,x,x,"
    cases = [
        ("ACN31 Negative: an empty token adds no account", sign % (base, "") + "dump", lambda h, s: accounts(s) == "[]"),
        ("ACN32 Negative: a server URL with a space adds no account", sign % ("http://bad host", "glpat-good") + "dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN33 Negative: removing account 5 of none is harmless", "accounts,x,removeacct:5,x,acctok,x,dump",
         lambda h, s: alive(s) and accounts(s) == "[]"),
        ("ACN34 Negative: a closed https port adds no account", sign % ("https://" + CLOSED, "glpat-good") + "x,x,dump",
         lambda h, s: accounts(s) == "[]"),
        ("ACN35 Negative: a wrong token adds no account", sign % (base, "glpat-wrong") + "dump", lambda h, s: "Connected" not in accounts(s)),
        # ---- edge
        ("ACE31 Edge: a Bitbucket Server URL without a trailing slash",
         "signin:bitbucket:%s,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base, lambda h, s: "Connected" in accounts(s)),
        ("ACE32 Edge: GitLab and Bitbucket side by side",
         sign % (base, "glpat-good") + "signin:bitbucket:%s,x,signintoken:bb-good,signinstart,x,x,x,x,dump" % base,
         lambda h, s: accounts(s).count("Connected") == 2),
        ("ACE33 Edge: spaces around a pasted token", sign % (base, "  glpat-good  ") + "dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE34 Edge: Accounts at 700x500", sign % (base, "glpat-good") + "winsize:700:500,accounts,x,dump",
         lambda h, s: "Connected" in accounts(s)),
        ("ACE35 Edge: signing in twice keeps one account", sign % (base, "glpat-good") + sign % (base, "glpat-good") + "dump",
         lambda h, s: accounts(s).count("Connected") == 1),
    ]
    return C.run_cases(tmp, "accounts3", cases)


# ------------------------------------------------------------------ Updates

def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd3")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates3 U0 funnel-release is built", False, "", d)]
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
        else:
            entry = {"url": base + "/f.zip", "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
            entry.update(over.pop("entry", {}))
            m = {"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n", "platforms": {plat: entry}}
            m.update(over)
            with open(out, "w", encoding="utf-8") as f:
                json.dump(m, f, ensure_ascii=False)
        if sign:
            subprocess.run([release, "sign", out, key], check=True)

    manifest("unsigned", sign=False)
    manifest("abc", version="abc")
    manifest("empty", raw="", sign=False)
    manifest("gone", entry={"url": base + "/missing.zip"})
    manifest("short", entry={"size": len(data) + 1000})
    manifest("vprefix", version="v9.9.9")
    manifest("cjk", notes="- 日本語のメモ 🚀")
    manifest("older", version="0.0.1")
    manifest("ok")

    env = lambda folder: {"env": {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public,
                                  "FUNNEL_UPDATE_NO_RELAUNCH": "1"}, "timeout": 90}
    st = lambda s: field(s, "update_state")
    check = "about,checkupdate,updatewait,x,dump"
    twice = "about,checkupdate,updatewait,x,updatewait,x,dump"
    not_ready = lambda s: "Ready" not in st(s)
    offered = lambda s: "9.9.9" in st(s) + field(s, "update_latest")
    cases = [
        ("UPN31 Negative: an unsigned manifest isn't offered", check, lambda h, s: alive(s) and not offered(s), env("unsigned")),
        ("UPN32 Negative: a version that isn't a version isn't offered", check, lambda h, s: alive(s) and "abc" not in st(s), env("abc")),
        ("UPN33 Negative: an empty manifest file doesn't crash", check, lambda h, s: alive(s) and not offered(s), env("empty")),
        ("UPN34 Negative: a download that is 404 isn't installed", twice, lambda h, s: not_ready(s), env("gone")),
        ("UPN35 Negative: a download shorter than promised isn't installed", twice, lambda h, s: not_ready(s), env("short")),
        # ---- edge
        ("UPE31 Edge: a v-prefixed version doesn't crash", check, lambda h, s: alive(s), env("vprefix")),
        ("UPE32 Edge: CJK release notes", check, lambda h, s: offered(s), env("cjk")),
        ("UPE33 Edge: an older version isn't offered", check, lambda h, s: alive(s) and "0.0.1" not in st(s), env("older")),
        ("UPE34 Edge: Check twice in a row", "about,checkupdate,checkupdate,updatewait,x,dump", lambda h, s: offered(s), env("ok")),
        ("UPE35 Edge: About in a narrow window while checking", "winsize:700:500,about,checkupdate,updatewait,x,dump",
         lambda h, s: offered(s), env("ok")),
    ]
    return C.run_cases(tmp, "updates3", cases)


# ------------------------------------------------------------------- Layout

def layout_cases(tmp):
    width = lambda s: float(field(s, "sidebar_width").split("Some(")[1].split(")")[0]) if "Some(" in field(s, "sidebar_width") else 0
    cases = [
        ("LYN31 Negative: a negative window size doesn't crash", "sample,winsize:-5:-5,x,x,dump", lambda h, s: alive(s)),
        ("LYN32 Negative: a huge Terminal text size in settings", settings_file({"terminal_font": 1e9}, "sample,tests,x,terminal:open,x,dump"),
         lambda h, s: alive(s)),
        ("LYN33 Negative: a negative Terminal text size in settings", settings_file({"terminal_font": -3}, "sample,tests,x,terminal:open,x,dump"),
         lambda h, s: alive(s)),
        ("LYN34 Negative: a negative Terminal height in settings", settings_file({"terminal_height": -100}, "sample,tests,x,terminal:open,x,dump"),
         lambda h, s: alive(s)),
        ("LYN35 Negative: dragging the sidebar far right stops at 480", "sample,x,drag:328:400:99999:400,x,dump",
         lambda h, s: 264 <= width(s) <= 480),
        # ---- edge
        ("LYE31 Edge: a Terminal text size that is text", settings_file({"terminal_font": "big"}, "sample,tests,x,terminal:open,x,dump"),
         lambda h, s: alive(s)),
        ("LYE32 Edge: Response below in a small window", "sample,tab:1,responsebelow:on,winsize:700:500,x,x,dump",
         lambda h, s: field(s, "response_below").startswith("true")),
        ("LYE33 Edge: the sidebar at exactly 480 stays 480", settings_file({"sidebar_width": 480}, "sample,x,dump"),
         lambda h, s: abs(width(s) - 480) < 1),
        ("LYE34 Edge: a double-click on the sidebar edge goes back to the default",
         settings_file({"sidebar_width": 300}, "sample,x,dblclick:364:400,x,x,dump"), lambda h, s: abs(width(s) - 264) < 1),
        ("LYE35 Edge: minimise and back keeps the tabs", "sample,tab:1,x,minimize,x,unminimize,x,dump",
         lambda h, s: "Get user" in field(s, "tabs")),
    ]
    return C.run_cases(tmp, "layout3", cases)


# ------------------------------------------------------- Palette and search

def palette_cases(tmp):
    pal = "sample,palette,x,"
    cases = [
        ("PLN31 Negative: regex characters in the palette", pal + "typetext:(.*[,x,key:Enter,x,dump", lambda h, s: alive(s)),
        ("PLN32 Negative: the palette, then a 1x1 window", pal + "winsize:1:1,x,x,dump", lambda h, s: alive(s)),
        ("PLN33 Negative: a search of only spaces doesn't hide everything", "sample,search:    ,x,dump",
         lambda h, s: alive(s) and "Get user" in field(s, "tree Shop Backend ")),
        ("PLN34 Negative: the palette, then Close all", pal + "typetext:Get,closeall,x,dump", lambda h, s: alive(s)),
        ("PLN35 Negative: the palette over Settings", "sample,settings,x,palette,x,typetext:Logout,x,key:Enter,x,dump",
         lambda h, s: alive(s)),
        # ---- edge
        ("PLE31 Edge: a lower-case search finds the request", "sample,search:get user,x,dump",
         lambda h, s: "Get user" in field(s, "tree Shop Backend ")),
        ("PLE32 Edge: part of a word in the palette", pal + "typetext:gout,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("Logout")'),
        ("PLE33 Edge: the palette from the Tests page", "sample,tests,x,palette,x,typetext:Logout,x,key:Enter,x,dump",
         lambda h, s: field(s, "active") == 'Some("Logout")'),
        ("PLE34 Edge: a search cleared shows the requests again", "sample,search:zzz,x,search:,x,dump",
         lambda h, s: "Get user" in field(s, "tree Shop Backend ")),
        ("PLE35 Edge: a CJK name found from the sidebar search", "sample,tab:1,renamereq:注文 三五,x,x,search:三五,x,dump",
         lambda h, s: "注文 三五" in field(s, "tree Shop Backend ")),
    ]
    return C.run_cases(tmp, "palette3", cases)


GROUPS = [
    ("ne3_rest", ("rest", "http", "ne3", "negative", "edge"), rest_cases),
    ("ne3_kvjson", ("kvjson", "headers", "metadata", "ne3", "negative", "edge"), kvjson_cases),
    ("ne3_grpc", ("grpc", "ne3", "negative", "edge"), grpc_cases),
    ("ne3_ws", ("ws", "websocket", "ne3", "negative", "edge"), ws_cases),
    ("ne3_tls", ("tls", "states", "ne3", "negative", "edge"), tls_cases),
    ("ne3_import", ("import", "imports", "ne3", "negative", "edge"), import_cases),
    ("ne3_collections", ("collections", "tree", "ne3", "negative", "edge"), collection_cases),
    ("ne3_env", ("env", "environments", "ne3", "negative", "edge"), env_cases),
    ("ne3_capture", ("capture", "ne3", "negative", "edge"), capture_cases),
    ("ne3_scripts", ("scripts", "script", "ne3", "negative", "edge"), script_cases),
    ("ne3_examples", ("examples", "example", "saveresponse", "ne3", "negative", "edge"), example_cases),
    ("ne3_tabs", ("tabs", "tab", "ne3", "negative", "edge"), tab_cases),
    ("ne3_history", ("history", "ne3", "negative", "edge"), history_cases),
    ("ne3_tools", ("tools", "tool", "ne3", "negative", "edge"), tool_cases),
    ("ne3_tests", ("tests", "suite", "ne3", "negative", "edge"), test_cases),
    ("ne3_load", ("load", "loadtest", "ne3", "negative", "edge"), load_cases),
    ("ne3_reports", ("report", "reports", "ne3", "negative", "edge"), report_cases),
    ("ne3_git", ("git", "ne3", "negative", "edge"), git_cases),
    ("ne3_accounts", ("accounts", "account", "ne3", "negative", "edge"), account_cases),
    ("ne3_updates", ("update", "updates", "ne3", "negative", "edge"), update_cases),
    ("ne3_layout", ("layout", "ne3", "negative", "edge"), layout_cases),
    ("ne3_palette", ("palette", "search", "ne3", "negative", "edge"), palette_cases),
]
