import ast
import asyncio
import gc
import hashlib
import importlib
import importlib.metadata
import inspect
import json
import os
import platform
import re
import sys
import time
import traceback

from . import show
from .cells import Cell, study
from .digest import sha
from .files import FOLDER, Files, children
from .world import ABSENT, ALWAYS, Held, Unavailable, World

VERSION = "1"
DYNAMIC = frozenset(["globals", "eval", "exec", "vars", "locals", "dir"])
UNKNOWN = "?"
CELL_NAME = re.compile(r"<cell ([0-9a-f]{16})>")


def environment():
    packages = {}
    for found in importlib.metadata.distributions():
        try:
            name = found.metadata["Name"]
            if name:
                packages.setdefault(name.lower().replace("_", "-"), found.version or "")
        except Exception:
            continue
    about = {
        "python": platform.python_version(),
        "implementation": platform.python_implementation(),
        "system": sys.platform,
        "processor": platform.machine(),
        "packages": sorted(packages.items()),
        "runner": VERSION,
    }
    about["hash"] = hashlib.sha256(json.dumps(about).encode()).hexdigest()
    return about


class Notebook:
    def __init__(self, job):
        self.job = job
        self.out = job["out"]
        self.environment = environment()
        self.cells = [Cell(at, source) for at, source in enumerate(job["cells"])]
        study(self.cells)
        self.traces = job["traces"]
        self.world = World(
            job["work"], job["blobs"], os.path.join(self.out, "blobs"), job["seed"]
        )
        self.world.files = self.files = Files(job["work"])
        self.later = []
        later = set()
        for cell in reversed(self.cells):
            self.later.append(set(later))
            later |= cell.uses
        self.later.reverse()
        self.whole = bool(later & DYNAMIC)
        self.world.state["<environment>"] = Held(
            self.environment["hash"], "environment"
        )
        self.world.note_hidden({}, {})
        for name, path in self.files.walk().items():
            if path is None:
                self.world.state["file:" + name] = Held(FOLDER, "folder")
                continue
            with open(path, "rb") as file:
                found = (
                    hashlib.file_digest(file, "sha256").hexdigest()
                    if hasattr(hashlib, "file_digest")
                    else hashlib.sha256(file.read()).hexdigest()
                )
            self.files.known[name] = (self.files.mark(path), found)
            self.world.state["file:" + name] = Held(found, "file")

    def seen(self, name):
        state = self.world.state
        if name.startswith("folder:"):
            return children(state, name[7:])
        if name == "*":
            return self.world.all_names()
        held = state.get(name)
        return held.seen() if held else ABSENT

    def differs(self, trace):
        return [
            name for name, wanted in trace["reads"].items() if self.seen(name) != wanted
        ]

    def find(self, cell):
        best = None
        if cell.problem:
            return None, [{"kind": "code", "name": None}]
        for trace in self.traces.get(cell.key, ()):
            missing = self.differs(trace)
            if not missing:
                return trace, []
            if best is None or len(missing) < len(best):
                best = missing
        if best is None:
            return None, [{"kind": "code", "name": None}]
        return None, [self.reason(name) for name in sorted(best)]

    def reason(self, name):
        if name.startswith("file:"):
            return {"kind": "file", "name": name[5:]}
        if name.startswith("folder:"):
            return {"kind": "file", "name": (name[7:] or ".")}
        if name == "<environment>":
            return {"kind": "environment", "name": None}
        if name in ("<random>", "<numpy.random>", "<urandom>"):
            return {"kind": "chance", "name": None}
        if name.startswith("<") or name == "*":
            return {"kind": "setting", "name": None}
        return {"kind": "value", "name": name}

    @staticmethod
    def writes(trace):
        return {
            name: None
            if held is None
            else Held(
                held["hash"], held["kind"], held["blob"], held["mates"], held["module"]
            )
            for name, held in trace["writes"].items()
        }

    def plan(self):
        found = []
        unknown = set()
        state = self.world.state
        for cell in self.cells:
            trace, reasons = self.find(cell)
            if trace:
                self.world.apply(self.writes(trace))
                self.note_files(self.writes(trace))
                unknown -= set(trace["writes"])
                found.append({"status": "cached", "reasons": []})
                names = sorted(name for name in trace["reads"] if name in cell.uses)
            else:
                waiting = [reason for reason in reasons if reason["name"] in unknown]
                named = [name for name in cell.uses if name in unknown]
                only = waiting and len(waiting) == len(reasons)
                if not only and named and reasons == [{"kind": "code", "name": None}]:
                    only = False
                found.append(
                    {"status": "waits" if only else "stale", "reasons": reasons}
                )
                last = self.traces.get(cell.key, ())
                sets = set(cell.sets)
                for trace in last:
                    sets |= set(trace["writes"])
                for name in sets:
                    unknown.add(name[5:] if name.startswith("file:") else name)
                    state[name] = Held(UNKNOWN)
                names = sorted(name for name in cell.uses if name in state)
            found[-1].update({"uses": names, "sets": sorted(cell.sets)})
        return found

    def note_files(self, writes):
        for name, held in writes.items():
            if name.startswith("file:"):
                if held is None:
                    self.world.state.pop(name, None)
                else:
                    self.world.state[name] = held

    def put_files(self, writes):
        for name, held in sorted(
            writes.items(),
            key=lambda item: (item[1] is None, item[0] if item[1] else item[0][::-1]),
        ):
            if name.startswith("file:"):
                data = (
                    None
                    if held is None
                    else b""
                    if held.kind == "folder"
                    else self.world.load(held.blob)
                )
                self.files.put(name[5:], data)

    def compiled(self, cell, statements, show_last):
        flags = ast.PyCF_ALLOW_TOP_LEVEL_AWAIT
        last = None
        if (
            show_last
            and statements
            and isinstance(statements[-1], ast.Expr)
            and not cell.quiet
        ):
            last = compile(
                ast.Expression(statements[-1].value), cell.name, "eval", flags, True
            )
            statements = statements[:-1]
        return compile(ast.Module(statements, []), cell.name, "exec", flags, True), last

    def call(self, code):
        value = eval(code, self.world.space)
        if code.co_flags & inspect.CO_COROUTINE:
            value = asyncio.new_event_loop().run_until_complete(value)
        return value

    def run_statements(self, cell, statements, show_last):
        show.remember(cell)
        body, last = self.compiled(cell, statements, show_last)
        with self.files.watching(True):
            self.call(body)
            if last is not None:
                value = self.call(last)
                if value is not None:
                    with self.files.watching(False):
                        self.world.space["_"] = value
                        self.screen.result(value)

    def execute(self, cell):
        world, files = self.world, self.files
        world.restore_hidden()
        world.begin()
        files.begin()
        always = {name: self.seen(name) for name in (*ALWAYS, "<environment>")}
        modules = set(sys.modules)
        self.screen.begin()
        started = time.monotonic()
        error = None
        try:
            self.run_statements(cell, cell.tree.body, True)
        except Unavailable:
            raise
        except BaseException as problem:
            name, message, lines, line = show.failure(problem)
            error = {"name": name, "message": self.screen.clean(message), "line": line}
            self.screen.fail(name, message, lines)
            del problem
        spent = int((time.monotonic() - started) * 1000)
        self.screen.figures()
        outputs = self.screen.end()
        dict.pop(world.space, "_", None)
        if error:
            return error, outputs, spent, {}
        reads, writes, inputs = world.finish(cell.key)
        if cell.setup:
            world.state["<modules>"] = writes["<modules>"] = Held(
                sha(always["<modules>"], inputs).hexdigest(), "modules"
            )
        foreign = any(
            getattr(module, "__file__", None)
            for name, module in list(sys.modules.items())
            if name not in modules
        )
        read, listed, changes = files.end(world.state, foreign)
        for name in read:
            reads["file:" + name] = self.seen("file:" + name)
        for name in listed:
            reads["folder:" + name] = self.seen("folder:" + name)
        for name, change in changes.items():
            key = "file:" + name
            if change is None:
                world.state.pop(key, None)
                writes[key] = None
            else:
                found, data = change
                held = (
                    Held(found, "file", world.keep(data))
                    if data is not None
                    else Held(FOLDER, "folder")
                )
                world.state[key] = writes[key] = held
        world.note_hidden(reads, writes)
        for name, seen in always.items():
            reads.setdefault(name, seen)
        news = sorted(
            name for name in set(sys.modules) - modules if self.importable(name)
        )
        trace = {
            "reads": dict(sorted(reads.items())),
            "writes": {
                name: held.told() if held else None
                for name, held in sorted(writes.items())
            },
            "outputs": outputs,
            "modules": news,
            "ms": spent,
        }
        return None, outputs, spent, trace

    @staticmethod
    def importable(name):
        module = sys.modules.get(name)
        return (
            getattr(module, "__spec__", None) is not None
            and "." not in name
            and not name.startswith("_")
        )

    def bring_modules(self, trace):
        with self.world.watching(False), self.world.quiet():
            for name in trace["modules"]:
                if name not in sys.modules:
                    try:
                        importlib.import_module(name)
                    except Exception:
                        continue

    def needed(self, cell, writes):
        return {
            name
            for name, held in writes.items()
            if held is not None
            and not name.startswith("<")
            and ":" not in name
            and held.blob is None
            and held.module is None
            and (self.whole or name in self.later[cell.index])
        }

    def echo(self, cell, needed, writes):
        known = {name for statement in cell.echo for name in self.names_of(statement)}
        if not cell.echo_is_whole or not needed <= known:
            return False
        world = self.world
        world.restore_hidden()
        world.begin()
        self.files.begin()
        self.screen.begin()
        try:
            self.run_statements(cell, cell.echo, False)
        except Unavailable:
            raise
        except BaseException:
            return False
        finally:
            self.screen.figures()
            self.screen.end()
        for name in needed:
            if not dict.__contains__(world.space, name):
                return False
            value = dict.__getitem__(world.space, name)
            if world.digest.of(value)[0] != writes[name].hash:
                return False
        world.apply(writes, needed)
        for name in needed:
            world.values[name] = dict.__getitem__(world.space, name)
            world.measure(name)
        return True

    @staticmethod
    def names_of(statement):
        if isinstance(statement, (ast.Import, ast.ImportFrom)):
            return [
                alias.asname or alias.name.split(".")[0] for alias in statement.names
            ]
        if isinstance(statement, ast.Assign):
            return [
                target.id
                for target in statement.targets
                if isinstance(target, ast.Name)
            ]
        return [statement.name] if hasattr(statement, "name") else []

    def told(self, cell, status, reasons, trace, outputs, spent, error=None):
        def short(name):
            return name[5:] if name.startswith("file:") else name

        reads = trace.get("reads", {})
        writes = trace.get("writes", {})
        kinds = {}
        for name in reads:
            held = self.before.get(name)
            kinds[name] = (
                held.kind if held else "file" if name.startswith("file:") else "absent"
            )
        return {
            "index": cell.index,
            "key": cell.key,
            "status": status,
            "reasons": reasons,
            "reads": [
                {"name": short(name), "hash": seen, "kind": kinds[name]}
                for name, seen in reads.items()
                if seen != ABSENT
                and not name.startswith(("<", "folder:"))
                and name != "*"
            ],
            "chance": any(
                name in ("<random>", "<numpy.random>", "<urandom>") for name in reads
            ),
            "writes": [
                {
                    "name": short(name),
                    "hash": held["hash"] if held else ABSENT,
                    "kind": held["kind"] if held else "gone",
                    "blob": held["blob"] if held else None,
                }
                for name, held in writes.items()
                if self.is_news(name, held)
            ],
            "outputs": outputs,
            "ms": spent,
            "hints": cell.hints,
            "notes": sorted(set(cell.notes)),
            "error": error,
            "trace": trace or None,
        }

    def is_news(self, name, held):
        if name.startswith("<") or (held and held["kind"] == "folder"):
            return False
        before = self.before.get(name)
        return (before and before.hash) != (held and held["hash"])

    def numbered(self, found):
        places = [
            cell.index + 1 for cell in self.cells if cell.key.startswith(found[1])
        ]
        return f"<cell {places[0]}>" if places else "<cell>"

    def emit(self, record):
        for part in ("outputs", "error"):
            record[part] = json.loads(
                CELL_NAME.sub(self.numbered, json.dumps(record[part]))
            )
        with open(
            os.path.join(self.out, "cells.jsonl"),
            "a",
            encoding="utf-8",
            errors="surrogatepass",
        ) as file:
            file.write(json.dumps(record) + "\n")

    def run(self):
        first = next(
            (
                at
                for at, item in enumerate(self.plan_only())
                if item["status"] != "cached"
            ),
            None,
        )
        self.screen = show.Screen(self.world.places)
        self.world.permanent = {
            "__name__": "__main__",
            "__builtins__": __builtins__,
            "__doc__": None,
            "display": self.screen.display,
        }
        stopped = False
        for cell in self.cells:
            self.before = dict(self.world.state)
            if stopped:
                self.emit(self.told(cell, "not_run", [], {}, [], 0))
                continue
            trace, reasons = self.find(cell)
            if trace is not None:
                writes = self.writes(trace)
                if first is None:
                    self.world.apply(writes)
                    self.note_files(writes)
                    self.emit(
                        self.told(
                            cell, "cached", [], trace, trace["outputs"], trace["ms"]
                        )
                    )
                    continue
                self.bring_modules(trace)
                needed = self.needed(cell, writes)
                if not (needed or cell.setup) or self.echo(cell, needed, writes):
                    if not (needed or cell.setup):
                        self.world.apply(writes)
                    self.note_files(writes)
                    self.put_files(writes)
                    self.emit(
                        self.told(
                            cell, "cached", [], trace, trace["outputs"], trace["ms"]
                        )
                    )
                    continue
                reasons = [{"kind": "unsteady", "name": None}]
            self.starting(cell)
            if cell.problem:
                name, message = cell.problem
                error = {"name": name, "message": message, "line": None}
                self.screen.begin()
                self.screen.fail(name, message, [f"{name}: {message}"])
                self.emit(
                    self.told(cell, "failed", reasons, {}, self.screen.end(), 0, error)
                )
                stopped = True
                continue
            error, outputs, spent, fresh = self.execute(cell)
            if error:
                self.emit(self.told(cell, "failed", reasons, {}, outputs, spent, error))
                stopped = True
                continue
            if trace is not None and self.hashes(trace) == self.hashes(fresh):
                self.emit(
                    self.told(cell, "cached", [], fresh, trace["outputs"], trace["ms"])
                )
            else:
                self.emit(self.told(cell, "ran", reasons, fresh, outputs, spent))
            gc.collect(0)

    @staticmethod
    def hashes(trace):
        return {
            name: held["hash"] if held else None
            for name, held in trace["writes"].items()
        }

    def starting(self, cell):
        with open(os.path.join(self.out, "now"), "w", encoding="utf-8") as file:
            file.write(str(cell.index))

    def plan_only(self):
        state = dict(self.world.state)
        values = dict(self.world.values)
        plan = self.plan()
        self.world.state.clear()
        self.world.state.update(state)
        self.world.values = values
        return plan


def main():
    with open(sys.argv[1], encoding="utf-8") as file:
        job = json.load(file)
    os.chdir(job["work"])
    sys.path[0] = job["work"]
    sys.dont_write_bytecode = True
    notebook = Notebook(job)
    head = {
        "environment": notebook.environment,
        "times_tell": notebook.files.times_tell,
    }
    if job["mode"] == "plan":
        plan = notebook.plan()
        head["cells"] = [
            {
                **plan[at],
                "index": cell.index,
                "key": cell.key,
                "problem": cell.problem and list(cell.problem),
                "hints": cell.hints,
            }
            for at, cell in enumerate(notebook.cells)
        ]
    with open(os.path.join(notebook.out, "head.json"), "w", encoding="utf-8") as file:
        json.dump(head, file)
    if job["mode"] == "run":
        try:
            notebook.run()
        except Unavailable:
            open(os.path.join(notebook.out, "again"), "w").close()
        except BaseException:
            with open(
                os.path.join(notebook.out, "broken"),
                "w",
                encoding="utf-8",
                errors="replace",
            ) as file:
                file.write(traceback.format_exc())
    os._exit(0)
