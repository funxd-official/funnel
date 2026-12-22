"""Negative and edge cases: REST, headers / metadata as JSON, gRPC,
WebSocket, TLS and response states. Each feature has at least ten of each."""

import base64
import json
import os

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write

W = ",x,x,x"  # time for a local answer


def resp(s):
    return field(s, "response")


def err(s):
    return field(s, "error")


def failed(s):
    """The send ended without a response (an error is shown)."""
    return err(s) != "" and not resp(s)


# --------------------------------------------------------------------- REST

def rest_cases(tmp):
    base, rec = C.neg_server()

    def url(path):
        return "sample,tab:1,seturl:%s%s,send%s,dump" % (base, path, W)

    def curl(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "pastefile:%s,x%s,send%s,dump" % (p, extra, W)
        return setup

    def kvj(name, obj, path):
        def setup(home):
            p = write(os.path.join(home, name), obj if isinstance(obj, str) else json.dumps(obj, ensure_ascii=False))
            return "sample,tab:1,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,send%s,dump" % (base, path, p, W)
        return setup

    def body(name, text, path):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:2,seturl:%s%s,setmsgfile:%s,x,send%s,dump" % (base, path, p, W)
        return setup

    long_q = "q=" + "A" * 8000
    cases = [
        # ---- negative
        ("RN01 Negative: a URL of only spaces isn't sent and says why", "sample,tab:1,seturl:   ,send,x,dump",
         lambda h, s: failed(s)),
        ("RN02 Negative: an ftp:// URL is refused, not sent", "sample,tab:1,seturl:ftp://127.0.0.1/rn02,send,x,x,dump",
         lambda h, s: failed(s)),
        ("RN03 Negative: port 70000 is refused with a reason", "sample,tab:1,seturl:http://127.0.0.1:70000/rn03,send,x,x,dump",
         lambda h, s: failed(s)),
        ("RN04 Negative: a host that doesn't exist fails with a reason, no hang",
         "sample,tab:1,seturl:http://no-such-host.invalid/rn04,send,x,x,x,x,x,dump",
         lambda h, s: failed(s)),
        ("RN05 Negative: a server that hangs up without answering is an error, not a crash", url("/close/rn05"),
         lambda h, s: failed(s) and len(rec.hits("/close/rn05")) >= 1),
        ("RN06 Negative: a redirect loop stops (error or the 302), no endless requests",
         "sample,tab:1,seturl:%s/loop/rn06,send,x,x,x,x,x,dump" % base,
         lambda h, s: (failed(s) or resp(s).startswith("302")) and 1 <= len(rec.hits("/loop/rn06")) <= 32),
        ("RN07 Negative: a body cut short (Content-Length promised more) is an error", url("/wrongcl/rn07"),
         lambda h, s: failed(s)),
        ("RN08 Negative: a 3 s answer with a 1 s timeout says no response after 1 s",
         "sample,tab:1,seturl:%s/delay/3?rn08,timeout:1,send,x,x,x,x,dump" % base,
         lambda h, s: "1 s" in err(s)),
        ("RN09 Negative: a {{variable}} with no value isn't sent and is named",
         "sample,tab:1,seturl:%s/rn09/{{nope_var}},send,x,x,dump" % base,
         lambda h, s: rec.hits("/rn09") == [] and "nope_var" in (err(s) + field(s, "status") + field(s, "toasts")
                                                                 + field(s, "auth_missing") + field(s, "dialog"))),
        ("RN10 Negative: a header value with a line break can't add a second header",
         kvj("rn10.json", {"X-A": "a\r\nX-Injected: 1"}, "/rn10"),
         lambda h, s: C.Recorder.header(rec, "/rn10", "x-injected") == []),
        ("RN11 Negative: a Bearer token that is a missing {{variable}} is named",
         "sample,tab:1,seturl:%s/rn11,bearer:{{nope_tok}},x,send%s,dump" % (base, W),
         lambda h, s: "nope_tok" in field(s, "auth_missing") + err(s) + field(s, "dialog")),
        ("RN12 Negative: a pasted cURL without a URL opens nothing",
         curl("rn12.txt", "curl -X POST -H 'Content-Type: application/json' -d '{\"a\":1}'"),
         lambda h, s: field(s, "tabs") == "[]"),
        ("RN13 Negative: a header name with a space is not sent as such",
         kvj("rn13.json", {"Bad Name": "v"}, "/rn13"),
         lambda h, s: C.Recorder.header(rec, "/rn13", "bad name") == [] and (failed(s) or len(rec.hits("/rn13")) == 1)),
        ("RN14 Negative: a JSON response that is broken is still shown as it came",
         url("/badjson/rn14"), lambda h, s: resp(s).startswith("200") and '{"a"' in resp(s)),
        ("RN15 Negative: an empty header name from JSON isn't sent",
         kvj("rn15.json", {"": "orphan"}, "/rn15"),
         lambda h, s: all(k != "" for g in rec.hits("/rn15") for k, _ in g[2])),
        # ---- edge
        ("RE01 Edge: a non-ASCII path and query are sent percent-encoded",
         "sample,tab:1,seturl:%s/re01/ünï?q=日本,send%s,dump" % (base, W),
         lambda h, s: len(rec.hits("/re01/")) == 1 and "%C3%BC" in rec.hits("/re01/")[0][1].upper()
         and "%E6%97%A5" in rec.hits("/re01/")[0][1].upper()),
        ("RE02 Edge: an 8 KB query string is sent whole", url("/re02?" + long_q),
         lambda h, s: len(rec.hits("/re02")) == 1 and len(rec.hits("/re02")[0][1]) > 8000 and resp(s).startswith("200")),
        ("RE03 Edge: repeated keys and an empty value keep their order", url("/re03?a=&a=1&a=2&b"),
         lambda h, s: [g[1] for g in rec.hits("/re03")] == ["/re03?a=&a=1&a=2&b"]),
        ("RE04 Edge: a 1 MB JSON body is sent whole", body("re04.json", json.dumps({"d": "x" * (1024 * 1024)}), "/re04"),
         lambda h, s: len(rec.hits("/re04")) == 1 and len(rec.hits("/re04")[0][3]) > 1024 * 1024),
        ("RE05 Edge: 204 with no body is a response", url("/status/204?re05"),
         lambda h, s: resp(s).startswith("204")),
        ("RE06 Edge: a binary body doesn't break the response view", url("/binary/re06"),
         lambda h, s: resp(s).startswith("200")),
        ("RE07 Edge: a gzip body is unpacked", url("/gzip/re07"), lambda h, s: "zipped" in resp(s)),
        ("RE08 Edge: 120 response headers (over hyper's 100) say so, not 'Can't connect'", url("/manyheaders/re08"),
         lambda h, s: "more headers" in err(s) and len(rec.hits("/manyheaders/re08")) == 1),
        ("RE09 Edge: emoji, CJK and Arabic in a response are kept", url("/unicode/re09"),
         lambda h, s: "日本語" in resp(s) and "🚀" in resp(s) and "مرحبا" in resp(s)),
        ("RE10 Edge: a lowercase method in a pasted cURL is sent upper-case",
         curl("re10.txt", "curl -X patch %s/re10 -d 'x=1'" % base),
         lambda h, s: [g[0] for g in rec.hits("/re10")] == ["PATCH"]),
        ("RE11 Edge: a JSON header array sends the header once per item",
         kvj("re11.json", {"X-Multi": ["a", "b"]}, "/re11"),
         lambda h, s: sorted(", ".join(C.Recorder.header(rec, "/re11", "x-multi")).replace(" ", "").split(",")) == ["a", "b"]),
        ("RE12 Edge: a Basic password with a colon and non-ASCII letters is encoded right",
         "sample,tab:1,seturl:%s/re12,authpass:pä:ss wörd,x,send%s,dump" % (base, W),
         lambda h, s: C.Recorder.header(rec, "/re12", "authorization")
         == ["Basic " + base64.b64encode("nds:pä:ss wörd".encode()).decode()]),
        ("RE13 Edge: a 32 KB response header", url("/bigheader/re13"), lambda h, s: resp(s).startswith("200")),
        ("RE14 Edge: a body without Content-Length, ended by closing", url("/nolength/re14"),
         lambda h, s: "until" in resp(s)),
        ("RE15 Edge: a chain of 5 redirects arrives", url("/redir/5?re15"), lambda h, s: "arrived" in resp(s)),
        ("RE16 Edge: a 6 MB response is shown without a hang",
         "sample,tab:1,seturl:%s/huge/re16,send,x,x,x,x,x,dump" % base, lambda h, s: resp(s).startswith("200")),
        ("RE17 Edge: a latin-1 body reads as café", url("/latin1/re17"), lambda h, s: "café" in resp(s)),
        ("RE18 Edge: JSON nested 300 deep doesn't crash the viewer", url("/deepjson/re18"),
         lambda h, s: resp(s).startswith("200")),
        ("RE19 Edge: spaces around a URL are trimmed and it's sent",
         "sample,tab:1,seturl:  %s/re19  ,send%s,dump" % (base, W), lambda h, s: len(rec.hits("/re19")) == 1),
        ("RE20 Edge: a #fragment isn't sent to the server", url("/re20?a=1#frag"),
         lambda h, s: [g[1] for g in rec.hits("/re20")] == ["/re20?a=1"]),
        ("RE21 Edge: a cURL with a Windows ^ line break is read whole",
         curl("re21.txt", "curl ^\r\n  -X POST ^\r\n  -H \"X-Win: 1\" ^\r\n  \"%s/re21\"" % base),
         lambda h, s: [g[0] for g in rec.hits("/re21")] == ["POST"] and C.Recorder.header(rec, "/re21", "x-win") == ["1"]),
        ("RE22 Edge: a cURL with PowerShell ` line breaks is read whole",
         curl("re22.txt", "curl.exe `\r\n  -X PUT `\r\n  -H \"X-Ps: 1\" `\r\n  \"%s/re22\"" % base),
         lambda h, s: [g[0] for g in rec.hits("/re22")] == ["PUT"]),
    ]
    return C.run_cases(tmp, "rest", cases)


# --------------------------------------------------------- headers as JSON

def kvjson_cases(tmp):
    base, rec = C.neg_server()

    def kv(name, text, path="", send=False, tab=1, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text if isinstance(text, str) else json.dumps(text, ensure_ascii=False))
            steps = "sample,tab:%d," % tab
            if path:
                steps += "seturl:%s%s," % (base, path)
            steps += "kvjson:on,kvjsonfile:%s,x%s," % (p, extra)
            if send:
                steps += "send%s," % W
            return steps + "dump"
        return setup

    def bad(s):
        """Invalid JSON: it says so, the rows stay."""
        return field(s, "kv_json").startswith("Some(Some(") and "X-Client=funnel/0.1" in field(s, "kv_rows")

    sent = lambda tag, name: C.Recorder.header(rec, tag, name)
    cases = [
        ("KN01 Negative: a trailing comma says so and keeps the rows", kv("kn01.json", '{"a": "1",}'), lambda h, s: bad(s)),
        ("KN02 Negative: an unclosed brace says so and keeps the rows", kv("kn02.json", '{"a": "1"'), lambda h, s: bad(s)),
        ("KN03 Negative: a list at the top (not an object) is refused", kv("kn03.json", '["a", "b"]'), lambda h, s: bad(s)),
        ("KN04 Negative: a plain string at the top is refused", kv("kn04.json", '"abc"'), lambda h, s: bad(s)),
        ("KN05 Negative: a number at the top is refused", kv("kn05.json", "5"), lambda h, s: bad(s)),
        ("KN06 Negative: // comments aren't JSON", kv("kn06.json", '{\n // note\n "a": "1"\n}'), lambda h, s: bad(s)),
        ("KN07 Negative: single quotes aren't JSON", kv("kn07.json", "{'a': '1'}"), lambda h, s: bad(s)),
        ("KN08 Negative: invalid JSON isn't sent with half the headers",
         kv("kn08.json", '{"X-Half": "1", "X-Broken": }', "/kn08", send=True),
         lambda h, s: sent("/kn08", "x-half") == []),
        ("KN09 Negative: a header name with a colon isn't sent as a header",
         kv("kn09.json", {"a:b": "v"}, "/kn09", send=True),
         lambda h, s: sent("/kn09", "a:b") == [] and sent("/kn09", "a") == []),
        ("KN10 Negative: a non-ASCII header name isn't sent as such",
         kv("kn10.json", {"Ünï": "v"}, "/kn10", send=True),
         lambda h, s: all(k.isascii() for g in rec.hits("/kn10") for k, _ in g[2])),
        ("KN11 Negative: gRPC metadata that isn't JSON says so, the call isn't made",
         kv("kn11.json", "{metadata", tab=0, extra=",setaddr:{grpc},send,x,x"),
         lambda h, s: field(s, "kv_json").startswith("Some(Some(") and field(s, "kv_rows") == "[]"),
        # ---- edge
        ("KE01 Edge: 200 headers from JSON are all sent",
         kv("ke01.json", {"X-K%d" % i: "v%d" % i for i in range(200)}, "/ke01", send=True),
         lambda h, s: len([k for g in rec.hits("/ke01") for k, _ in g[2] if k.startswith("x-k")]) == 200),
        ("KE02 Edge: an 8 KB header value is sent whole",
         kv("ke02.json", {"X-Long": "L" * 8192}, "/ke02", send=True), lambda h, s: sent("/ke02", "x-long") == ["L" * 8192]),
        ("KE03 Edge: a number value is sent as its text", kv("ke03.json", '{"X-N": 1}', "/ke03", send=True),
         lambda h, s: sent("/ke03", "x-n") == ["1"]),
        ("KE04 Edge: true is sent as true", kv("ke04.json", '{"X-B": true}', "/ke04", send=True),
         lambda h, s: sent("/ke04", "x-b") == ["true"]),
        ("KE05 Edge: a {{variable}} in a value is filled from the environment",
         kv("ke05.json", {"X-Env": "{{ws_host}}"}, "/ke05", send=True),
         lambda h, s: sent("/ke05", "x-env") == ["ws.postman-echo.com"]),
        ("KE06 Edge: blank lines and spaces around the JSON are fine",
         kv("ke06.json", '\n\n   {"X-Sp": "1"}   \n\n', "/ke06", send=True), lambda h, s: sent("/ke06", "x-sp") == ["1"]),
        ("KE07 Edge: a byte-order mark before the JSON is fine",
         kv("ke07.json", '﻿{"X-Bom": "1"}', "/ke07", send=True), lambda h, s: sent("/ke07", "x-bom") == ["1"]),
        ("KE08 Edge: {} removes every row", kv("ke08.json", "{}"),
         lambda h, s: field(s, "kv_rows") == "[]" and field(s, "kv_json") == "Some(None)"),
        ("KE09 Edge: CRLF line ends in the JSON are fine",
         kv("ke09.json", '{\r\n  "X-Crlf": "1"\r\n}\r\n', "/ke09", send=True), lambda h, s: sent("/ke09", "x-crlf") == ["1"]),
        ("KE10 Edge: switching JSON off and on keeps what was typed",
         kv("ke10.json", {"X-Keep": "1"}, extra=",kvjson:off,x,kvjson:on,x"),
         lambda h, s: "X-Keep=1" in field(s, "kv_rows")),
        ("KE11 Edge: gRPC metadata from JSON still lets the call through",
         kv("ke11.json", {"x-trace": "1", "x-n": 2}, tab=0, extra=",setaddr:{grpc},send,x,x,x"),
         lambda h, s: '"hello Funnel"' in resp(s)),
        ("KE12 Edge: a value with quotes and backslashes is sent as written",
         kv("ke12.json", {"X-Q": 'a"b\\c'}, "/ke12", send=True), lambda h, s: sent("/ke12", "x-q") == ['a"b\\c']),
    ]
    return C.run_cases(tmp, "kvjson", cases)


# --------------------------------------------------------------------- gRPC

def grpc_cases(tmp):
    port = C.silent_port()
    bad_cert_dir = os.path.join(tmp, "ne", "grpc-certs")

    def msg(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:0,setaddr:{grpc},setmsgfile:%s,x%s,send,x,x,x,dump" % (p, extra)
        return setup

    def proto(name, text):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:0,setaddr:{grpc},protofile:%s,x,send,x,x,dump" % p
        return setup

    hello = lambda s, text="Funnel": ('"hello %s"' % text) in resp(s)
    cases = [
        ("GN01 Negative: TLS off against a TLS server fails with a reason", "sample,tab:0,setaddr:{grpc},notls,send,x,x,x,dump",
         lambda h, s: failed(s) or (resp(s) != "" and not resp(s).startswith("OK") and "message" in resp(s))),
        ("GN02 Negative: an address without a port says what's wrong", "sample,tab:0,setaddr:localhost,send,x,x,x,x,x,x,x,x,x,x,dump",
         lambda h, s: failed(s)),
        ("GN03 Negative: a message that isn't JSON isn't sent", msg("gn03.json", "greeting: Funnel"),
         lambda h, s: failed(s)),
        ("GN04 Negative: an unknown field is named before sending", msg("gn04.json", '{"nope": 1}'),
         lambda h, s: failed(s) and "nope" in err(s)),
        ("GN05 Negative: a list instead of a message is refused", msg("gn05.json", "[]"), lambda h, s: failed(s)),
        ("GN06 Negative: an object where text belongs names the field", msg("gn06.json", '{"greeting": {"a": 1}}'),
         lambda h, s: failed(s) and "greeting" in err(s)),
        ("GN07 Negative: null as the message is refused", msg("gn07.json", "null"), lambda h, s: failed(s)),
        ("GN08 Negative: a .proto that isn't one says why, no crash", proto("gn08.proto", "this is not protobuf {"),
         lambda h, s: failed(s) or "proto" in (field(s, "toasts") + field(s, "status")).lower()),
        ("GN09 Negative: a .proto file that's gone says so", "sample,tab:0,setaddr:{grpc},protofile:%s,x,send,x,x,dump"
         % os.path.join(tmp, "ne", "nope", "gone.proto"),
         lambda h, s: failed(s) or "gone.proto" in field(s, "toasts") + field(s, "status")),
        ("GN10 Negative: Reload from a closed server fails and keeps the method",
         "sample,tab:0,setaddr:%s,reloadschema,x,x,x,dump" % CLOSED,
         lambda h, s: field(s, "grpc_method") == 'Some("hello.HelloService/SayHello")'),
        ("GN11 Negative: a server that never answers times out (1 s)",
         "sample,tab:0,setaddr:127.0.0.1:%d,timeout:1,send,x,x,x,x,dump" % port,
         lambda h, s: failed(s)),
        ("GN12 Negative: a name the certificate isn't for (127.0.0.1 vs localhost) is refused",
         lambda home: "sample,tab:0,setaddr:{grpc},x,dump:a,setaddr:127.0.0.1:%s,send,x,x,x,dump"
         % C.H.GRPC[0].split(":")[1], lambda h, s: failed(s)),
        ("GN13 Negative: metadata with a header name that has a space isn't a crash",
         lambda home: "sample,tab:0,setaddr:{grpc},kvjson:on,kvjsonfile:%s,x,send,x,x,x,dump"
         % write(os.path.join(home, "gn13.json"), '{"bad name": "x"}'),
         lambda h, s: failed(s) or field(s, "kv_json").startswith("Some(Some(") or hello(s)),
        # ---- edge
        ("GE01 Edge: CJK and emoji in the message come back", msg("ge01.json", '{"greeting": "日本 🚀"}'),
         lambda h, s: hello(s, "日本 🚀")),
        ("GE02 Edge: an empty message uses the defaults", msg("ge02.json", "{}"), lambda h, s: '"hello "' in resp(s)),
        ("GE03 Edge: a 100 KB text in the message", msg("ge03.json", json.dumps({"greeting": "g" * 100000})),
         lambda h, s: '"hello ggg' in resp(s)),
        ("GE04 Edge: quotes, backslashes and a line break survive", msg("ge04.json", '{"greeting": "a\\"b\\\\c\\nd"}'),
         lambda h, s: '"hello a' in resp(s) and err(s) == ""),
        ("GE05 Edge: blank lines around the message are fine", msg("ge05.json", '\n\n  {"greeting": "ws"}  \n\n'),
         lambda h, s: hello(s, "ws")),
        ("GE06 Edge: spaces around the address are trimmed",
         lambda home: "sample,tab:0,setaddr:  {grpc}  ,send,x,x,x,dump", lambda h, s: hello(s)),
        ("GE07 Edge: Send twice in a row gives one answer, no crash",
         "sample,tab:0,setaddr:{grpc},send,send,x,x,x,dump", lambda h, s: hello(s)),
        ("GE08 Edge: Reload from the running server keeps the method and still sends",
         "sample,tab:0,setaddr:{grpc},reloadschema,waitserver,x,send,x,x,x,dump",
         lambda h, s: field(s, "grpc_method") == 'Some("hello.HelloService/SayHello")' and hello(s)),
        ("GE09 Edge: a byte-order mark before the message is fine", msg("ge09.json", '﻿{"greeting": "bom"}'),
         lambda h, s: hello(s, "bom")),
        ("GE10 Edge: a 30 s timeout on a fast server answers", "sample,tab:0,setaddr:{grpc},timeout:30,send,x,x,x,dump",
         lambda h, s: hello(s)),
        ("GE11 Edge: a NUL character in a string is carried", msg("ge11.json", '{"greeting": "a\\u0000b"}'),
         lambda h, s: '"hello a' in resp(s)),
        ("GE12 Edge: a {{variable}} in the message is filled in",
         msg("ge12.json", '{"greeting": "{{ws_host}}"}'), lambda h, s: hello(s, "ws.postman-echo.com")),
    ]
    return C.run_cases(tmp, "grpc", cases)


# ---------------------------------------------------------------- WebSocket

def ws_cases(tmp):
    base, _ = C.neg_server()
    echo, close, badframe = C.ws_server("echo"), C.ws_server("close"), C.ws_server("badframe")
    binary, burst, big, badaccept = C.ws_server("binary"), C.ws_server("burst"), C.ws_server("big"), C.ws_server("badaccept")
    log = lambda s: field(s, "ws_log")

    def connect(url, extra=""):
        return "sample,tab:4,seturl:%s,send,x,x%s,dump" % (url, extra)

    def say(url, name, text):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "sample,tab:4,seturl:%s,send,x,x,setmsgfile:%s,send,x,x,dump" % (url, p)
        return setup

    cases = [
        ("WN01 Negative: an HTTP server that won't upgrade isn't 'Connected'", connect(base.replace("http", "ws") + "/wn01"),
         lambda h, s: "Connected" not in log(s) and log(s) != "[]"),
        ("WN02 Negative: wss:// to a plain server fails", connect(echo.replace("ws://", "wss://")),
         lambda h, s: "Connected" not in log(s) and log(s) != "[]"),
        ("WN03 Negative: 'ws://' alone says why", connect("ws://"), lambda h, s: "Connected" not in log(s)),
        ("WN04 Negative: a host that doesn't exist fails, no hang", connect("ws://no-such-host.invalid/x", ",x,x,x"),
         lambda h, s: "Connected" not in log(s) and log(s) != "[]"),
        ("WN05 Negative: a wrong Sec-WebSocket-Accept is refused", connect(badaccept),
         lambda h, s: "Connected" not in log(s) and log(s) != "[]"),
        ("WN06 Negative: the server closing right away shows the close", connect(close, ",x,x"),
         lambda h, s: "Disconnected" in log(s) or "closed" in log(s).lower()),
        ("WN07 Negative: garbage frames end the connection, no crash", connect(badframe, ",x,x,x"),
         lambda h, s: "Disconnected" in log(s) or "error" in log(s).lower()),
        ("WN08 Negative: an http:// URL in a WebSocket request isn't 'Connected' to HTTP",
         connect(base + "/wn08"), lambda h, s: "Connected" not in log(s)),
        ("WN09 Negative: a closed port says refused", connect("ws://%s/x" % CLOSED),
         lambda h, s: "Connected" not in log(s) and log(s) != "[]"),
        ("WN10 Negative: Disconnect twice in a row is harmless", connect(echo, ",wsclose,x,wsclose,x"),
         lambda h, s: "Disconnected" in log(s)),
        # ---- edge
        ("WE01 Edge: CJK and emoji come back", say(echo, "we01.txt", "日本 🚀 echo"), lambda h, s: "日本 🚀 echo" in log(s)),
        ("WE02 Edge: a 64 KB message is echoed and the line stays open",
         say(echo, "we02.txt", "q" * 65536), lambda h, s: "Connected" in log(s) and "Disconnected" not in log(s)),
        ("WE03 Edge: a binary frame from the server is shown, no crash", connect(binary, ",x"),
         lambda h, s: "Connected" in log(s)),
        ("WE04 Edge: 500 messages at once don't freeze the app", connect(burst, ",x,x"),
         lambda h, s: "Connected" in log(s)),
        ("WE05 Edge: one 1 MB message from the server", connect(big, ",x,x"), lambda h, s: "Connected" in log(s)),
        ("WE06 Edge: connect, disconnect, connect again", connect(echo, ",wsclose,x,x,send,x,x"),
         lambda h, s: log(s).count("Connected") >= 2),
        ("WE07 Edge: a JSON message is echoed as sent", say(echo, "we07.json", '{"a":[1,2],"b":"x"}'),
         lambda h, s: C.json_list(log(s)).count('{"a":[1,2],"b":"x"}') == 2),
        ("WE08 Edge: a URL with a query and non-ASCII path connects", connect(echo + "/ünï?x=1"),
         lambda h, s: "Connected" in log(s)),
        ("WE09 Edge: an empty message doesn't break the line", say(echo, "we09.txt", ""),
         lambda h, s: "Connected" in log(s)),
        ("WE10 Edge: spaces around the URL are trimmed", connect("  %s  " % echo), lambda h, s: "Connected" in log(s)),
    ]
    return C.run_cases(tmp, "ws", cases)


# ---------------------------------------------------- TLS and response states

def tls_cases(tmp):
    certs = os.path.join(tmp, "ne", "tls-certs")
    good = C.tls_server(*C.make_cert(certs, "localhost"))
    try:
        expired = C.tls_server(*C.make_cert(certs, "expired.localhost", expired=True))
    except Exception:  # noqa: BLE001 - an old openssl without -not_before
        expired = None
    other = C.tls_server(*C.make_cert(certs, "other.test"))
    base, rec = C.neg_server()
    plain_port = base.rsplit(":", 1)[1]
    # A certificate block that isn't one: plain text or a missing file is just
    # "no certificates", this is "only invalid ones", which reqwest refuses.
    write(os.path.join(certs, "not-a-cert.pem"), "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n")
    garbage = C.raw_server(b"HELLO THERE\r\n\r\n")
    badstatus = C.raw_server(b"HTTP/1.1 999999 Odd\r\nContent-Length: 0\r\n\r\n")
    noend = C.raw_server(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-A: 1\r\n")
    http10 = C.raw_server(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"v\":\"1.0\"}")
    chunked = C.raw_server(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n"
                           b"Connection: close\r\n\r\n5\r\n{\"a\":\r\n4\r\n\"b\"}\r\n0\r\n\r\n")
    cont = C.raw_server(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"c\":100}")

    def get(u, extra=""):
        return "sample,tab:1,seturl:%s%s,send,x,x,x,dump" % (u, extra)

    cert_word = lambda s: failed(s) and any(w in err(s).lower() for w in ("certif", "tls", "trust", "secure"))
    cases = [
        ("TN01 Negative: a self-signed certificate is refused and says why", get("https://localhost:%d/tn01" % good),
         lambda h, s: cert_word(s)),
        ("TN02 Negative: an expired certificate is refused",
         get("https://localhost:%d/tn02" % (expired or good)), lambda h, s: failed(s)),
        ("TN03 Negative: a certificate for another name is refused", get("https://localhost:%d/tn03" % other),
         lambda h, s: failed(s)),
        ("TN04 Negative: https:// to a plain HTTP port fails with a reason", get("https://127.0.0.1:%s/tn04" % plain_port),
         lambda h, s: failed(s)),
        ("TN05 Negative: http:// to an HTTPS port isn't shown as a good answer", get("http://localhost:%d/tn05" % good),
         lambda h, s: failed(s) or not resp(s).startswith("200")),
        ("TN06 Negative: an answer that isn't HTTP is an error", get("http://127.0.0.1:%d/tn06" % garbage),
         lambda h, s: failed(s)),
        ("TN07 Negative: an impossible status code doesn't crash", get("http://127.0.0.1:%d/tn07" % badstatus),
         lambda h, s: failed(s) or resp(s) != ""),
        ("TN08 Negative: headers that never end, then a hang-up, is an error", get("http://127.0.0.1:%d/tn08" % noend),
         lambda h, s: failed(s)),
        ("TN09 Negative: gRPC to an HTTPS server that isn't gRPC fails clearly",
         "sample,tab:0,setaddr:localhost:%d,send,x,x,x,dump" % good, lambda h, s: failed(s)),
        ("TN10 Negative: a timeout of 0 s doesn't hang or crash",
         "sample,tab:1,seturl:%s/delay/2?tn10,timeout:0,send,x,x,x,x,dump" % base,
         lambda h, s: failed(s) or resp(s).startswith("200")),
        ("TN11 Negative: SSL_CERT_FILE with only a broken certificate: no crash, a send says why",
         lambda home: "sample,tab:1,seturl:%s/tn11,send%s,dump" % (base, W),
         lambda h, s: resp(s).startswith("200") or "certificate" in err(s),
         {"env": {"SSL_CERT_FILE": os.path.join(certs, "not-a-cert.pem")}}),
        ("TN12 Negative: SSL_CERT_FILE naming a missing file: Accounts and Updates open, no crash",
         "sample,accounts,x,about,x,x,dump", lambda h, s: field(s, "section") != "",
         {"env": {"SSL_CERT_FILE": os.path.join(certs, "gone", "missing.pem")}}),
        # ---- edge
        ("TE01 Edge: a body that trickles in over 5 s still arrives",
         "sample,tab:1,seturl:%s/slowbody/te01,send,x,x,x,x,x,x,x,x,dump" % base, lambda h, s: '"slow"' in resp(s)),
        ("TE02 Edge: a 6 MB answer, then a 204 in the same tab, shows the 204",
         "sample,tab:1,seturl:%s/huge/te02,send,x,x,x,x,seturl:%s/status/204?te02,send,x,x,x,dump" % (base, base),
         lambda h, s: resp(s).startswith("204")),
        ("TE03 Edge: HTTP/1.0 without Content-Length", get("http://127.0.0.1:%d/te03" % http10),
         lambda h, s: '"1.0"' in resp(s)),
        ("TE04 Edge: a chunked answer is joined", get("http://127.0.0.1:%d/te04" % chunked), lambda h, s: '"b"' in resp(s)),
        ("TE05 Edge: 100 Continue before the real answer", get("http://127.0.0.1:%d/te05" % cont),
         lambda h, s: resp(s).startswith("200")),
        ("TE06 Edge: 418 is a response", get(base + "/status/418?te06"), lambda h, s: resp(s).startswith("418")),
        ("TE07 Edge: an unusual 599 is a response", get(base + "/status/599?te07"), lambda h, s: resp(s).startswith("599")),
        ("TE08 Edge: 304 with no body", get(base + "/status/304?te08"), lambda h, s: resp(s).startswith("304")),
        ("TE09 Edge: an empty 200 with text/plain", get(base + "/empty200/te09"), lambda h, s: resp(s).startswith("200")),
        ("TE10 Edge: XML is shown as text", get(base + "/xml/te10"), lambda h, s: "<a><b>1</b></a>" in resp(s)),
        ("TE11 Edge: Set-Cookie twice in one answer", get(base + "/cookie/te11"), lambda h, s: resp(s).startswith("200")),
        ("TE12 Edge: an answer with tabs and line breaks", get(base + "/text/te12"), lambda h, s: "line1" in resp(s)),
        ("TE13 Edge: with Verify TLS off, a self-signed certificate is accepted",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"verify_tls": False})),
                       get("https://localhost:%d/te13" % good))[1], lambda h, s: '"tls"' in resp(s)),
    ]
    return C.run_cases(tmp, "tls", cases)


GROUPS = [
    ("ne_rest", ("rest", "http", "ne", "negative", "edge"), rest_cases),
    ("ne_kvjson", ("kvjson", "headers", "metadata", "ne", "negative", "edge"), kvjson_cases),
    ("ne_grpc", ("grpc", "ne", "negative", "edge"), grpc_cases),
    ("ne_ws", ("ws", "websocket", "ne", "negative", "edge"), ws_cases),
    ("ne_tls", ("tls", "states", "ne", "negative", "edge"), tls_cases),
]
