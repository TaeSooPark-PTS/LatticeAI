import ast
import hashlib
import re
import symtable

HARMLESS = frozenset(
    [
        "IPython",
        "collections",
        "copy",
        "csv",
        "functools",
        "gc",
        "glob",
        "gzip",
        "io",
        "itertools",
        "json",
        "math",
        "os",
        "pathlib",
        "pickle",
        "pprint",
        "random",
        "re",
        "shutil",
        "sqlite3",
        "statistics",
        "tarfile",
        "tempfile",
        "textwrap",
        "time",
        "tqdm",
        "zipfile",
    ]
)
LASTING = {
    "matplotlib.pyplot": frozenset(
        [
            "rc",
            "rcdefaults",
            "rc_context",
            "style",
            "set_cmap",
            "ion",
            "ioff",
            "switch_backend",
            "rcParams",
            "xkcd",
        ]
    ),
    "numpy": frozenset(["seterr", "seterrcall", "set_printoptions", "setbufsize"]),
}
SKIPPED = frozenset(
    [
        "matplotlib",
        "config",
        "load_ext",
        "reload_ext",
        "autoreload",
        "precision",
        "pylab_import_all",
        "xmode",
        "colors",
        "who",
        "whos",
    ]
)
SHOWN = {
    "html": "text/html",
    "markdown": "text/markdown",
    "latex": "text/latex",
    "svg": "image/svg+xml",
}
CLOCK = frozenset(
    [
        "now",
        "today",
        "utcnow",
        "time",
        "time_ns",
        "perf_counter",
        "perf_counter_ns",
        "monotonic",
        "monotonic_ns",
        "uuid1",
        "localtime",
        "gmtime",
        "ctime",
        "process_time",
    ]
)
NETWORK = frozenset(
    [
        "requests",
        "urllib",
        "urllib3",
        "httpx",
        "aiohttp",
        "socket",
        "http",
        "ftplib",
        "smtplib",
        "boto3",
        "yfinance",
    ]
)
PARALLEL = frozenset(
    ["threading", "multiprocessing", "concurrent", "joblib", "dask", "ray"]
)
GRAPHICS = frozenset(["cupy", "tensorflow", "jax"])
COMPUTER = frozenset(["platform", "psutil", "getpass"])
SCOPES = (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda)
DEFINITIONS = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)


class Refused(Exception):
    pass


def translated(source, notes):
    lines = source.split("\n")
    first = next((at for at, line in enumerate(lines) if line.strip()), None)
    if first is not None and lines[first].startswith("%%"):
        word, _, rest = lines[first][2:].partition(" ")
        body = "\n".join(lines[first + 1 :])
        if word in ("time", "timeit", "capture", "prun"):
            lines[first] = ""
        elif word in SHOWN:
            return f"display({{{SHOWN[word]!r}: {body!r}}}, raw=True)\n"
        elif word == "writefile":
            name = rest.replace("-a", " ").strip()
            mode = "a" if "-a" in rest.split() else "w"
            return (
                f"with open({name!r}, {mode!r}, encoding='utf-8') as _file:\n"
                f"    _file.write({body!r})\ndel _file\n"
            )
        else:
            raise Refused(word)
    done = []
    for line in lines:
        text = line.lstrip()
        indent = line[: len(line) - len(text)]
        if text.startswith("!"):
            command = text.lstrip("!").split()
            if not command or command[0] not in ("pip", "pip3", "conda", "mamba", "uv"):
                raise Refused("!" + (command[0] if command else ""))
            notes.append("packages")
            line = indent + "pass"
        elif text.startswith("%"):
            word, _, rest = text[1:].partition(" ")
            if word in SKIPPED:
                line = indent + "pass"
            elif word in ("pip", "conda", "mamba", "uv"):
                notes.append("packages")
                line = indent + "pass"
            elif word in ("time", "timeit"):
                line = indent + (rest.strip() or "pass")
            elif word == "cd":
                line = f"{indent}__import__('os').chdir({rest.strip()!r})"
            elif word in ("env", "set_env") and re.search(r"[= ]", rest.strip()):
                name, value = re.split(r"\s*=\s*|\s+", rest.strip(), maxsplit=1)
                line = f"{indent}__import__('os').environ[{name!r}] = {value!r}"
            else:
                raise Refused("%" + word)
        elif re.fullmatch(r"\?{1,2}[\w.]+|[\w.]+\?{1,2}", text.strip()):
            line = indent + "pass"
        done.append(line)
    return "\n".join(done)


def imports_of(tree):
    names = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.asname:
                    names[alias.asname] = alias.name
                else:
                    names[alias.name.split(".")[0]] = alias.name.split(".")[0]
        elif isinstance(node, ast.ImportFrom) and node.module and not node.level:
            for alias in node.names:
                names[alias.asname or alias.name] = f"{node.module}.{alias.name}"
    return names


def outer(node):
    waiting = [node]
    while waiting:
        node = waiting.pop()
        yield node
        for child in ast.iter_child_nodes(node):
            if not isinstance(child, SCOPES):
                waiting.append(child)


def chain(node):
    names = []
    while True:
        if isinstance(node, ast.Attribute):
            names.append(node.attr)
            node = node.value
        elif isinstance(node, (ast.Subscript, ast.Starred)):
            node = node.value
        elif isinstance(node, ast.Name):
            return node.id, names[::-1]
        else:
            return None, names[::-1]


def lasting(node, modules):
    root, names = chain(node)
    if root is None or root not in modules:
        return False
    module = modules[root]
    for known, kept in LASTING.items():
        if module == known:
            return bool(names) and names[0] in kept
        if module.startswith(known + "."):
            return module.rsplit(".", 1)[-1] in kept
    return module.split(".")[0] not in HARMLESS


def assigned(node, modules):
    root, names = chain(node)
    return (
        bool(names or isinstance(node, ast.Subscript))
        and root in modules
        and root != "os"
    )


def changes_modules(nodes, modules, changers):
    for node in nodes:
        if isinstance(node, ast.Expr):
            value = (
                node.value.value if isinstance(node.value, ast.Await) else node.value
            )
            if isinstance(value, ast.Call) and lasting(value.func, modules):
                return True
        if (
            isinstance(node, ast.Call)
            and isinstance(node.func, ast.Name)
            and node.func.id in changers
        ):
            return True
        targets = getattr(node, "targets", None) or [getattr(node, "target", None)]
        if isinstance(
            node, (ast.Assign, ast.AugAssign, ast.AnnAssign, ast.Delete)
        ) and any(
            target is not None and assigned(target, modules) for target in targets
        ):
            return True
    return False


def bound(statement):
    names = set()
    for node in outer(statement):
        if isinstance(node, ast.Name) and isinstance(node.ctx, (ast.Store, ast.Del)):
            names.add(node.id)
        elif (
            isinstance(node, DEFINITIONS)
            or isinstance(node, ast.ExceptHandler)
            and node.name
        ):
            names.add(node.name)
    names.update(imports_of(statement))
    return names


def used_now(statement):
    if isinstance(statement, (ast.FunctionDef, ast.AsyncFunctionDef)):
        parts = [*statement.decorator_list, statement.args]
        if statement.returns is not None:
            parts.append(statement.returns)
    elif isinstance(statement, ast.Assign) and isinstance(statement.value, ast.Lambda):
        parts = [statement.value.args]
    else:
        parts = [statement]
    return {
        node.id
        for part in parts
        for node in ast.walk(part)
        if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load)
    }


def globals_used(source):
    used, set_here = set(), set()

    def look(table, top):
        for symbol in table.get_symbols():
            if (top or symbol.is_global()) and symbol.is_referenced():
                used.add(symbol.get_name())
            if (
                top
                and (
                    symbol.is_assigned()
                    or symbol.is_imported()
                    or symbol.is_namespace()
                )
            ) or (not top and symbol.is_declared_global() and symbol.is_assigned()):
                set_here.add(symbol.get_name())
        for child in table.get_children():
            look(child, False)

    look(symtable.symtable(source, "<cell>", "exec"), True)
    return used, set_here


def hints(tree, modules):
    found = set()
    for name, module in modules.items():
        del name
        top = module.split(".")[0]
        for words, hint in (
            (NETWORK, "network"),
            (PARALLEL, "parallel"),
            (GRAPHICS, "graphics"),
            (COMPUTER, "computer"),
        ):
            if top in words:
                found.add(hint)
    for node in ast.walk(tree):
        if isinstance(node, ast.Call):
            if isinstance(node.func, ast.Attribute):
                name = node.func.attr
                if name in CLOCK:
                    found.add("clock")
                elif name in ("getpid", "uname", "node", "cpu_count"):
                    found.add("computer")
                elif name == "cuda":
                    found.add("graphics")
            elif isinstance(node.func, ast.Name):
                if node.func.id in ("id", "hash"):
                    found.add("address")
                elif (
                    modules.get(node.func.id, "").split(".")[0]
                    in ("time", "datetime", "uuid")
                    and modules[node.func.id].rsplit(".", 1)[-1] in CLOCK
                ):
                    found.add("clock")
        elif isinstance(node, ast.keyword) and node.arg == "n_jobs":
            found.add("parallel")
    return sorted(found)


class Cell:
    def __init__(self, index, source):
        self.index = index
        self.notes = []
        self.problem = None
        self.tree = ast.Module([], [])
        self.source = source
        self.uses, self.sets = set(), set()
        try:
            self.tree = ast.parse(source)
        except (SyntaxError, ValueError) as error:
            try:
                self.source = translated(source, self.notes)
                self.tree = ast.parse(self.source)
            except Refused as refused:
                self.problem = ("Unsupported", str(refused))
            except (SyntaxError, ValueError):
                self.problem = (type(error).__name__, str(error))
        self.quiet = source.rstrip().endswith(";")
        text = ast.dump(self.tree) if self.problem is None else source
        self.key = hashlib.sha256(
            f"{self.quiet}|{text}".encode("utf-8", "surrogatepass")
        ).hexdigest()
        self.modules = imports_of(self.tree)
        self.hints = []
        self.setup = False
        self.echo = []
        self.echo_is_whole = False
        if self.problem is None:
            self.uses, self.sets = globals_used(self.source)

    @property
    def name(self):
        return f"<cell {self.key[:16]}>"

    def study(self, modules, changers):
        self.hints = hints(
            self.tree,
            {
                name: modules[name]
                for name in self.uses | set(self.modules)
                if name in modules
            },
        )
        others = set()
        for statement in self.tree.body:
            lambda_only = (
                isinstance(statement, ast.Assign)
                and isinstance(statement.value, ast.Lambda)
                and all(isinstance(target, ast.Name) for target in statement.targets)
            )
            if changes_modules(outer(statement), modules, changers):
                self.setup = True
                self.echo.append(statement)
            elif lambda_only or isinstance(
                statement, (ast.Import, ast.ImportFrom, *DEFINITIONS)
            ):
                self.echo.append(statement)
            else:
                others |= bound(statement)
        now = set()
        for statement in self.echo:
            now |= used_now(statement)
        self.echo_is_whole = not (now & others)


def study(cells):
    modules = {}
    functions = {}
    for cell in cells:
        modules.update(cell.modules)
        for node in ast.walk(cell.tree):
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                functions[node.name] = [
                    part for child in node.body for part in ast.walk(child)
                ]
    changers = set()
    while True:
        more = {
            name
            for name, nodes in functions.items()
            if name not in changers and changes_modules(nodes, modules, changers)
        }
        if not more:
            break
        changers |= more
    for cell in cells:
        cell.study(modules, changers)
