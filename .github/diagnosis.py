import json
import os
import subprocess
import sys

SUMMARY = "settings set target.max-string-summary-length 4096"
SCRIPTS = "settings set target.load-script-from-symbol-file false"
SMALL = {
    "PATH": "/usr/bin:/bin:/usr/local/bin",
    "LANG": "C.UTF-8",
    "HOME": "/tmp",
    "TERM": "dumb",
}


class Adapter:
    def __init__(self, env):
        self.process = subprocess.Popen(
            ["/usr/bin/lldb-dap-21"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=env,
        )
        self.sent = 0
        self.events = []

    def send(self, command, arguments):
        self.sent += 1
        body = json.dumps(
            {
                "seq": self.sent,
                "type": "request",
                "command": command,
                "arguments": arguments,
            }
        ).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.process.stdin.flush()
        return self.sent

    def read(self):
        size = 0
        while True:
            line = self.process.stdout.readline()
            if not line:
                raise EOFError(self.process.wait())
            line = line.strip()
            if not line:
                break
            size = int(line.split(b":")[1])
        return json.loads(self.process.stdout.read(size))

    def request(self, command, arguments):
        number = self.send(command, arguments)
        while True:
            message = self.read()
            if message["type"] == "event":
                self.events.append(message)
            elif message["request_seq"] == number:
                return message.get("body") or {}

    def wait(self, name):
        while True:
            for event in self.events:
                if event["event"] == name:
                    self.events.remove(event)
                    return event.get("body") or {}
            message = self.read()
            if message["type"] == "event":
                self.events.append(message)


def expand(adapter, reference, depth):
    found = adapter.request("variables", {"variablesReference": reference})
    count = 0
    for item in found.get("variables", []):
        count += 1
        if depth and item["variablesReference"]:
            count += expand(adapter, item["variablesReference"], depth - 1)
    return count


def look(env, extra):
    adapter = Adapter(env)
    last = "start"
    try:
        adapter.request(
            "initialize",
            {"clientID": "l", "adapterID": "l", "supportsVariableType": True},
        )
        adapter.send("launch", {"program": sys.argv[1], "args": [], **extra})
        adapter.wait("initialized")
        adapter.request("setFunctionBreakpoints", {"breakpoints": [{"name": "total"}]})
        adapter.send("configurationDone", {})
        thread = adapter.wait("stopped")["threadId"]
        frames = adapter.request(
            "stackTrace", {"threadId": thread, "startFrame": 0, "levels": 20}
        )
        counts = []
        for frame in frames["stackFrames"][:2]:
            last = "scopes of " + frame["name"]
            scopes = adapter.request("scopes", {"frameId": frame["id"]})
            last = "variables of " + frame["name"]
            counts.append(expand(adapter, scopes["scopes"][0]["variablesReference"], 3))
        return "ok %s" % counts
    except EOFError as ended:
        return "ended with %s after %s" % (ended, last)
    finally:
        adapter.process.kill()


whole = dict(os.environ)
for name, env, extra in [
    ("plain", whole, {}),
    ("small environment", SMALL, {}),
    ("program environment", whole, {"env": ["PATH=/usr/bin", "LANG=C.UTF-8"]}),
    ("folder", whole, {"cwd": "/tmp"}),
    ("scripts off", whole, {"initCommands": [SCRIPTS]}),
    ("long summaries", whole, {"initCommands": [SUMMARY]}),
    (
        "everything",
        SMALL,
        {"env": ["A=b"], "cwd": "/tmp", "initCommands": [SCRIPTS, SUMMARY]},
    ),
]:
    print(name, "->", look(env, extra), flush=True)
