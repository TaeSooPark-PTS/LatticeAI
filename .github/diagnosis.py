import json
import os
import subprocess
import sys

p = subprocess.Popen(
    [
        next(
            x
            for x in (
                "/usr/bin/lldb-dap",
                "/usr/bin/lldb-dap-22",
                "/usr/bin/lldb-dap-21",
                "/usr/bin/lldb-dap-20",
            )
            if os.path.exists(x)
        )
    ],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
)
n = 0
ev = []


def send(c, a):
    global n
    n += 1
    b = json.dumps(dict(seq=n, type="request", command=c, arguments=a)).encode()
    p.stdin.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
    p.stdin.flush()
    return n


def read():
    size = 0
    while True:
        x = p.stdout.readline()
        if not x:
            raise SystemExit("ended %s" % p.poll())
        x = x.strip()
        if not x:
            break
        size = int(x.split(b":")[1])
    return json.loads(p.stdout.read(size))


def ans(s):
    while True:
        m = read()
        if m["type"] == "event":
            ev.append(m)
        elif m["request_seq"] == s:
            return m


def wait(e):
    while True:
        for m in ev:
            if m["event"] == e:
                ev.remove(m)
                return m
        m = read()
        if m["type"] == "event":
            ev.append(m)


def req(c, a):
    return ans(send(c, a))


req(
    "initialize",
    {
        "clientID": "l",
        "adapterID": "l",
        "pathFormat": "path",
        "linesStartAt1": True,
        "columnsStartAt1": True,
        "supportsVariableType": True,
        "supportsVariablePaging": True,
        "supportsMemoryReferences": True,
    },
)
s = send("launch", {"program": sys.argv[1], "args": sys.argv[2:]})
wait("initialized")
print(
    json.dumps(req("setFunctionBreakpoints", {"breakpoints": [{"name": "total"}]}))[
        :300
    ]
)
c = send("configurationDone", {})
st = wait("stopped")
print(st["body"])
t = st["body"]["threadId"]
f = req("stackTrace", {"threadId": t, "startFrame": 0, "levels": 20})["body"][
    "stackFrames"
]
print([(x["id"], x["name"]) for x in f])
sc = req("scopes", {"frameId": f[0]["id"]})
print(json.dumps(sc))
for x in sc["body"]["scopes"][:2]:
    for w in ({}, {"start": 0, "count": 64}):
        print(
            x["name"],
            w,
            json.dumps(
                req("variables", dict(variablesReference=x["variablesReference"], **w))
            )[:700],
        )
send("disconnect", {"terminateDebuggee": True})
