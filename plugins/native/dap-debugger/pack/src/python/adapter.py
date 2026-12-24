import ast
import json
import os
import sys
import threading
import types

MAX_CHILDREN = 200
MAX_TEXT = 16384
OWN_FILE = os.path.abspath(__file__)


class Wire:
    def __init__(self):
        self.source = os.fdopen(os.dup(0), "rb")
        self.target = os.fdopen(os.dup(1), "wb")
        self.lock = threading.Lock()
        self.number = 0

    def read(self):
        length = None
        while True:
            line = self.source.readline()
            if not line:
                return None
            line = line.strip()
            if not line:
                break
            name, _, value = line.partition(b":")
            if name.lower() == b"content-length":
                length = int(value)
        body = self.source.read(length or 0)
        return json.loads(body) if body else None

    def send(self, message):
        with self.lock:
            self.number += 1
            message["seq"] = self.number
            body = json.dumps(message, ensure_ascii=False).encode("utf-8", "replace")
            self.target.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
            self.target.flush()

    def event(self, name, body=None):
        self.send({"type": "event", "event": name, "body": body or {}})


def plain(value, depth=0):
    kind = type(value)
    if kind in (int, float, bool, type(None), complex):
        return repr(value)
    if kind in (str, bytes, bytearray):
        text = repr(value[:MAX_TEXT])
        return text if len(value) <= MAX_TEXT else text + "..."
    if kind in (list, tuple, set, frozenset, dict):
        if depth >= 3:
            return "..."
        items = list(value.items()) if kind is dict else list(value)
        shown = items[:20]
        if kind is dict:
            parts = [plain(k, depth + 1) + ": " + plain(v, depth + 1) for k, v in shown]
        else:
            parts = [plain(item, depth + 1) for item in shown]
        if len(items) > len(shown):
            parts.append("...")
        start, end = {
            list: ("[", "]"),
            tuple: ("(", ",)" if len(items) == 1 else ")"),
            set: ("{", "}"),
            frozenset: ("frozenset({", "})"),
            dict: ("{", "}"),
        }[kind]
        if kind is set and not items:
            return "set()"
        return start + ", ".join(parts) + end
    if isinstance(value, BaseException):
        return (
            kind.__name__
            + "("
            + ", ".join(plain(a, depth + 1) for a in value.args)
            + ")"
        )
    if isinstance(value, type):
        return "<class " + value.__qualname__ + ">"
    if isinstance(
        value, (types.FunctionType, types.MethodType, types.BuiltinFunctionType)
    ):
        return "<function " + value.__qualname__ + ">"
    return "<" + kind.__qualname__ + " object>"


def children(value):
    if isinstance(value, dict) and type(value).__iter__ is dict.__iter__:
        return [(k if type(k) is str else plain(k), v) for k, v in dict.items(value)]
    if isinstance(value, (list, tuple)) and type(value).__iter__ in (
        list.__iter__,
        tuple.__iter__,
    ):
        names = getattr(type(value), "_fields", None)
        if isinstance(names, tuple) and len(names) == len(value):
            items = list(tuple.__iter__(value))
            return [(name, items[i]) for i, name in enumerate(names)]
        return [
            ("[%d]" % i, item) for i, item in enumerate(type(value).__iter__(value))
        ]
    if isinstance(
        value, (types.ModuleType, type, types.FunctionType, types.MethodType)
    ):
        return []
    found = []
    try:
        attributes = object.__getattribute__(value, "__dict__")
        if type(attributes) is dict:
            found.extend(attributes.items())
    except AttributeError:
        pass
    for owner in type(value).__mro__:
        slots = owner.__dict__.get("__slots__", ())
        for name in (slots,) if isinstance(slots, str) else tuple(slots):
            member = owner.__dict__.get(name)
            if isinstance(member, types.MemberDescriptorType):
                try:
                    found.append((name, member.__get__(value)))
                except AttributeError:
                    pass
    return [(name, item) for name, item in found if type(name) is str]


class Debugger:
    def __init__(self, wire):
        self.wire = wire
        self.ready = threading.Event()
        self.settings = {}
        self.breakpoints = {}
        self.functions = {}
        self.raised = False
        self.uncaught = True
        self.stopped = threading.Condition()
        self.current = None
        self.references = {}
        self.command = None
        self.step = None
        self.pausing = False
        self.names = {}
        self.stop_on_entry = False
        self.entry_file = None
        self.last_error = None
        self.threads = {threading.main_thread().ident: 1}

    def path(self, name):
        if name not in self.names:
            self.names[name] = (
                os.path.realpath(name) if not name.startswith("<") else name
            )
        return self.names[name]

    def number(self, ident):
        return self.threads.setdefault(ident, len(self.threads) + 1)

    def trace(self, frame, event, _argument):
        code = frame.f_code
        name = self.path(code.co_filename)
        if name == OWN_FILE or name.startswith("<frozen"):
            return None
        if code.co_name in self.functions:
            rule = self.functions[code.co_name]
            if event == "call" and self.holds(rule, frame):
                self.stop(frame, "function breakpoint")
                return self.trace_line
        if (
            self.step
            or self.pausing
            or self.raised
            or self.stop_on_entry
            or name in self.breakpoints
        ):
            return self.trace_line
        return None

    def trace_line(self, frame, event, argument):
        if event == "exception" and self.raised:
            error = argument[1]
            if error is not self.last_error and not isinstance(
                error, (StopIteration, GeneratorExit)
            ):
                self.last_error = error
                self.stop(
                    frame,
                    "exception",
                    argument[0].__name__ + ": " + self.message(error),
                )
            return self.trace_line
        if event != "line":
            if (
                event == "return"
                and self.step
                and self.step[0] == "next"
                and self.step[1] is frame
            ):
                self.step = ("next", frame.f_back)
            return self.trace_line
        name = self.path(frame.f_code.co_filename)
        rule = self.breakpoints.get(name, {}).get(frame.f_lineno)
        if rule is not None and self.holds(rule, frame):
            self.stop(frame, "breakpoint")
        elif self.stop_on_entry and name == self.entry_file:
            self.stop_on_entry = False
            self.stop(frame, "entry")
        elif self.pausing:
            self.pausing = False
            self.stop(frame, "pause")
        elif self.step:
            kind, wanted = self.step
            if kind == "in" or (kind in ("next", "out") and frame is wanted):
                self.stop(frame, "step")
        return self.trace_line

    @staticmethod
    def message(error):
        return ", ".join(plain(argument) for argument in error.args)

    def holds(self, rule, frame):
        condition = rule.get("condition")
        if condition:
            try:
                if not eval(condition, frame.f_globals, dict(frame.f_locals)):
                    return False
            except Exception:
                return False
        rule["hits"] = rule.get("hits", 0) + 1
        wanted = rule.get("hitCondition")
        return not wanted or rule["hits"] == int(wanted)

    def stop(self, frame, reason, text=None, frames=None):
        with self.stopped:
            self.step = None
            self.references = {}
            if frames is None:
                frames = []
                walk = frame
                while walk is not None:
                    if self.path(walk.f_code.co_filename) != OWN_FILE:
                        frames.append((walk, walk.f_lineno))
                    elif frames:
                        break
                    walk = walk.f_back
            self.current = frames
            self.command = None
            body = {
                "reason": reason,
                "threadId": self.number(threading.get_ident()),
                "allThreadsStopped": False,
            }
            if text:
                body["text"] = text
            self.wire.event("stopped", body)
            while self.command is None:
                self.stopped.wait()
            command, self.current = self.command, None
        if command == "stepIn":
            self.step = ("in", None)
        elif command == "next":
            self.step = ("next", frame)
        elif command == "stepOut":
            self.step = ("out", frame.f_back)
        if self.step and frame is not None:
            walk = frame
            while walk is not None and self.path(walk.f_code.co_filename) != OWN_FILE:
                walk.f_trace = self.trace_line
                walk = walk.f_back

    def refer(self, value):
        self.references[len(self.references) + 1] = value
        return len(self.references)

    def describe(self, name, value):
        parts = children(value) if type(value) not in (str, bytes, bytearray) else []
        return {
            "name": name,
            "value": plain(value),
            "type": type(value).__qualname__,
            "variablesReference": self.refer(parts) if parts else 0,
        }

    def pause(self):
        self.pausing = True
        for frame in list(sys._current_frames().values()):
            while frame is not None:
                if self.path(frame.f_code.co_filename) != OWN_FILE:
                    frame.f_trace = self.trace_line
                frame = frame.f_back

    def answer(self, command, arguments):
        if command == "initialize":
            return {
                "supportsConfigurationDoneRequest": True,
                "supportsFunctionBreakpoints": True,
                "supportsConditionalBreakpoints": True,
                "supportsHitConditionalBreakpoints": True,
                "supportsSetVariable": True,
                "exceptionBreakpointFilters": [
                    {"filter": "raised", "label": "Raised", "default": False},
                    {"filter": "uncaught", "label": "Uncaught", "default": True},
                ],
            }
        if command == "launch":
            self.settings = arguments
            return {}
        if command == "setBreakpoints":
            name = os.path.realpath(arguments["source"]["path"])
            lines = executable_lines(name)
            rules, answers = {}, []
            for wanted in arguments.get("breakpoints", []):
                line = min((n for n in lines if n >= wanted["line"]), default=None)
                if line is None:
                    answers.append(
                        {"verified": False, "message": "no code at or after this line"}
                    )
                    continue
                rules[line] = dict(wanted)
                answers.append({"verified": True, "line": line})
            self.breakpoints[name] = rules
            return {"breakpoints": answers}
        if command == "setFunctionBreakpoints":
            self.functions = {
                rule["name"]: dict(rule) for rule in arguments["breakpoints"]
            }
            return {"breakpoints": [{"verified": True} for _ in self.functions]}
        if command == "setExceptionBreakpoints":
            self.raised = "raised" in arguments.get("filters", [])
            self.uncaught = "uncaught" in arguments.get("filters", [])
            return {}
        if command == "threads":
            return {
                "threads": [
                    {"id": self.number(t.ident), "name": t.name}
                    for t in threading.enumerate()
                    if t.ident and not getattr(t, "own", False)
                ]
            }
        if command == "pause":
            self.pause()
            return {}
        frames = self.current
        if frames is None:
            raise RuntimeError("the program is running")
        if command in ("continue", "next", "stepIn", "stepOut"):
            with self.stopped:
                self.command = command
                self.stopped.notify_all()
            return {"allThreadsContinued": True}
        if command == "stackTrace":
            return {
                "totalFrames": len(frames),
                "stackFrames": [
                    {
                        "id": i + 1,
                        "name": getattr(f.f_code, "co_qualname", f.f_code.co_name),
                        "line": line,
                        "column": 0,
                        "source": {"path": self.path(f.f_code.co_filename)},
                    }
                    for i, (f, line) in enumerate(frames)
                ],
            }
        if command == "scopes":
            frame = frames[arguments["frameId"] - 1][0]
            scopes = [
                {
                    "name": "Locals",
                    "presentationHint": "locals",
                    "expensive": False,
                    "variablesReference": self.refer(Names(frame, frame.f_locals)),
                }
            ]
            if frame.f_locals is not frame.f_globals:
                scopes.append(
                    {
                        "name": "Globals",
                        "expensive": True,
                        "variablesReference": self.refer(Names(None, frame.f_globals)),
                    }
                )
            return {"scopes": scopes}
        if command == "variables":
            found = self.references[arguments["variablesReference"]]
            items = found.items() if isinstance(found, Names) else found
            start = arguments.get("start", 0)
            count = arguments.get("count") or MAX_CHILDREN
            return {
                "variables": [
                    self.describe(n, v) for n, v in items[start : start + count]
                ]
            }
        if command == "setVariable":
            found = self.references[arguments["variablesReference"]]
            if not isinstance(found, Names):
                raise RuntimeError("only variables of a frame can be changed")
            value = ast.literal_eval(arguments["value"])
            found.change(arguments["name"], value)
            return {"value": plain(value), "type": type(value).__qualname__}
        raise RuntimeError("unknown request " + command)

    def serve(self):
        while True:
            request = self.wire.read()
            if request is None:
                os._exit(0)
            command = request.get("command", "")
            reply = {
                "type": "response",
                "request_seq": request["seq"],
                "command": command,
            }
            if command in ("disconnect", "terminate"):
                self.wire.send(dict(reply, success=True))
                os._exit(0)
            if command == "configurationDone":
                self.wire.send(dict(reply, success=True))
                self.ready.set()
                continue
            try:
                body = self.answer(command, request.get("arguments") or {})
                self.wire.send(dict(reply, success=True, body=body))
                if command == "launch":
                    self.wire.event("initialized")
            except Exception as error:
                self.wire.send(dict(reply, success=False, message=str(error)))


class Names:
    def __init__(self, frame, values):
        self.frame = frame
        self.values = values

    def items(self):
        hidden = (types.ModuleType, types.FunctionType, type)
        return [
            (name, value)
            for name, value in list(self.values.items())
            if not name.startswith("__") and not isinstance(value, hidden)
        ]

    def change(self, name, value):
        if name not in self.values:
            raise RuntimeError("there is no variable " + name)
        self.values[name] = value
        if self.frame is not None and sys.version_info < (3, 13):
            import ctypes

            ctypes.pythonapi.PyFrame_LocalsToFast(
                ctypes.py_object(self.frame), ctypes.c_int(0)
            )


def executable_lines(name):
    lines = set()
    try:
        with open(name, "rb") as source:
            waiting = [compile(source.read(), name, "exec")]
    except (OSError, SyntaxError, ValueError):
        return lines
    while waiting:
        code = waiting.pop()
        lines.update(line for _, line in __import__("dis").findlinestarts(code) if line)
        waiting.extend(
            item for item in code.co_consts if isinstance(item, types.CodeType)
        )
    return lines


def pump(wire, source, category):
    decoder = __import__("codecs").getincrementaldecoder("utf-8")("replace")
    while True:
        chunk = os.read(source, 65536)
        text = decoder.decode(chunk, not chunk)
        if text:
            wire.event("output", {"category": category, "output": text})
        if not chunk:
            return


def helper(target, *arguments):
    thread = threading.Thread(target=target, args=arguments, daemon=True)
    thread.own = True
    thread.start()
    return thread


def main():
    wire = Wire()
    debugger = Debugger(wire)
    pumps = []
    for descriptor, category in ((1, "stdout"), (2, "stderr")):
        source, target = os.pipe()
        os.dup2(target, descriptor)
        os.close(target)
        pumps.append(helper(pump, wire, source, category))
    helper(debugger.serve)
    debugger.ready.wait()
    settings = debugger.settings
    program = os.path.realpath(settings["program"])
    os.environ.clear()
    os.environ.update(settings.get("env") or {})
    if settings.get("cwd"):
        os.chdir(settings["cwd"])
    given = settings.get("stdinPath") or os.devnull
    descriptor = os.open(given, os.O_RDONLY)
    os.dup2(descriptor, 0)
    os.close(descriptor)
    sys.argv = [program] + list(settings.get("args", []))
    sys.path[0] = os.path.dirname(program)
    debugger.stop_on_entry = bool(settings.get("stopOnEntry"))
    debugger.entry_file = program
    module = types.ModuleType("__main__")
    module.__file__ = program
    module.__builtins__ = __builtins__
    sys.modules["__main__"] = module
    code = 0
    try:
        with open(program, "rb") as source:
            compiled = compile(source.read(), program, "exec")
        threading.settrace(debugger.trace)
        sys.settrace(debugger.trace)
        try:
            exec(compiled, module.__dict__)
        finally:
            sys.settrace(None)
    except SystemExit as leaving:
        code = (
            leaving.code
            if isinstance(leaving.code, int)
            else int(leaving.code is not None)
        )
    except BaseException as error:
        code = 1
        frames, trace = [], error.__traceback__
        while trace is not None:
            if debugger.path(trace.tb_frame.f_code.co_filename) != OWN_FILE:
                frames.insert(0, (trace.tb_frame, trace.tb_lineno))
            trace = trace.tb_next
        if debugger.uncaught and error is not debugger.last_error:
            text = type(error).__name__ + ": " + Debugger.message(error)
            debugger.stop(None, "exception", text, frames)
        error.__traceback__ = error.__traceback__ and error.__traceback__.tb_next
        sys.excepthook(type(error), error, error.__traceback__)
    for thread in threading.enumerate():
        if thread is not threading.current_thread() and not thread.daemon:
            thread.join()
    sys.stdout.flush()
    sys.stderr.flush()
    empty = os.open(os.devnull, os.O_WRONLY)
    os.dup2(empty, 1)
    os.dup2(empty, 2)
    for thread in pumps:
        thread.join(5)
    wire.event("exited", {"exitCode": code})
    wire.event("terminated")
    os._exit(code)


main()
