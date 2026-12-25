#!/usr/bin/env python3
import http.server, json, os, sys

args = sys.argv[1:]
if "--help" in args:
    print(open(HELP).read())
    sys.exit(0)
if "--version" in args:
    print("version: 1.1.1 (build 12977, commit 1579b0254)")
    sys.exit(0)
value = lambda flag: args[args.index(flag) + 1]
KEY = "Bearer " + os.environ.get("LLAMA_API_KEY", "")


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *said):
        pass

    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/health":
            return self.reply(200, {"status": "ok"})
        if self.headers.get("Authorization") != KEY:
            return self.reply(401, {})
        self.reply(200, {"data": [{"id": value("--alias")}]})

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0"))).decode()
        with open(SENT, "a") as log:
            log.write(body + "\n")
        self.reply(200, {"choices": [{"message": {"content": ANSWER}}]})


http.server.HTTPServer(("127.0.0.1", int(value("--port"))), Handler).serve_forever()
