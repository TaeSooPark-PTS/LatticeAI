import array
import copyreg
import enum
import functools
import hashlib
import io
import marshal
import sys
import types
from itertools import chain

PLAIN = frozenset((int, float, bool, complex, type(None), str, bytes))
ROWS = PLAIN | {tuple}
CONTAINERS = frozenset((list, tuple, dict, set, frozenset))
MOST_NODES = 5_000_000
UNREADABLE = (
    "matplotlib",
    "_io",
    "sqlite3",
    "_sqlite3",
    "socket",
    "threading",
    "asyncio",
)

CACHES = (
    "__dict__",
    "__weakref__",
    "__module__",
    "__firstlineno__",
    "__static_attributes__",
    "__slotnames__",
    "__annotations_cache__",
)


class Opaque(Exception):
    pass


def released(keep):
    for me in list(keep):
        value = keep.pop(me)
        yield me, sys.getrefcount(value)


LONE = next(released({0: []}))[1]


def sha(*parts):
    state = hashlib.sha256()
    for part in parts:
        data = (
            part if isinstance(part, bytes) else part.encode("utf-8", "surrogatepass")
        )
        state.update(len(data).to_bytes(8, "little"))
        state.update(data)
    return state


class Digest:
    def __init__(self, space, places, modules):
        self.space = space
        self.places = places
        self.local_module = modules
        self.clear()

    def clear(self):
        self.done = {}
        self.active = {}
        self.keep = {}
        self.owned = set()
        self.bases = {}
        self.nodes = 0

    def of(self, value):
        self.clear()
        try:
            found = self.walk(value).hex()
            return found, self.owned, self.bases
        except Opaque:
            raise
        except Exception as error:
            raise Opaque from error
        finally:
            self.done, self.active = {}, {}
            for me, users in released(self.keep):
                if users <= LONE:
                    self.owned.discard(me)

    def plain(self, kind, value):
        data = marshal.dumps(value, 0)
        if self.places.named_in(data):
            return None
        return sha("plain", kind, data).digest()

    def text(self, value):
        return self.places.hide(value)

    def walk(self, value):
        kind = type(value)
        if kind in PLAIN:
            if kind is str:
                return sha("str", self.text(value)).digest()
            return sha("plain", kind.__name__, marshal.dumps(value, 0)).digest()
        me = id(value)
        if me in self.done:
            return self.done[me]
        if me in self.active:
            return sha("again", str(len(self.active) - self.active[me])).digest()
        self.nodes += 1
        if self.nodes > MOST_NODES:
            raise Opaque
        self.keep[me] = value
        self.active[me] = len(self.active)
        look = self.container if kind in CONTAINERS else self.inside
        found = look(value, kind, me)
        del self.active[me]
        self.done[me] = found
        return found

    def many(self, name, values):
        return sha(name, *map(self.walk, values)).digest()

    def container(self, value, kind, me):
        if kind is list or kind is tuple:
            if kind is list:
                self.owned.add(me)
            kinds = set(map(type, value))
            if kinds <= PLAIN or (
                kinds <= ROWS
                and set(
                    map(type, chain.from_iterable(v for v in value if type(v) is tuple))
                )
                <= PLAIN
            ):
                found = self.plain(kind.__name__, value)
                if found is not None:
                    return found
            return self.many(kind.__name__, value)
        if kind is dict:
            self.owned.add(me)
            if (
                set(map(type, value)) <= PLAIN
                and set(map(type, value.values())) <= PLAIN
            ):
                found = self.plain("dict", value)
                if found is not None:
                    return found
            return self.many("dict", chain.from_iterable(value.items()))
        if kind is set:
            self.owned.add(me)
        return sha(kind.__name__, *sorted(map(self.walk, value))).digest()

    def inside(self, value, kind, me):
        if kind is bytearray:
            self.owned.add(me)
            return sha("bytearray", bytes(value)).digest()
        if kind is array.array:
            self.owned.add(me)
            return sha("array", value.typecode, value.tobytes()).digest()
        if isinstance(value, enum.Enum):
            return sha("enum", self.walk(kind), str(value.name)).digest()
        if isinstance(value, type):
            return self.of_class(value)
        if kind is types.FunctionType:
            return self.of_function(value)
        if kind is types.ModuleType or isinstance(value, types.ModuleType):
            return sha("module", self.local_module(value)).digest()
        if kind is types.CodeType:
            return self.of_code(value)
        if kind is types.MethodType:
            return self.many("method", (value.__self__, value.__func__))
        if kind is types.BuiltinFunctionType:
            owner = value.__self__
            if owner is None or isinstance(owner, types.ModuleType):
                return sha(
                    "built-in", str(value.__module__), value.__qualname__
                ).digest()
            return sha("built-in", value.__name__, self.walk(owner)).digest()
        numpy = sys.modules.get("numpy")
        if numpy is not None and hasattr(numpy, "ndarray"):
            if kind is numpy.ndarray:
                return self.of_array(numpy, value)
            if isinstance(value, numpy.dtype):
                return sha(
                    "dtype", str(value.descr if value.names else value.str)
                ).digest()
        home = kind.__module__.split(".")[0]
        if home in UNREADABLE and not isinstance(value, (io.StringIO, io.BytesIO)):
            raise Opaque
        if home == "pandas" and self.pandas_copies():
            bases, self.bases = self.bases, {}
            owned, self.owned = self.owned, set()
            try:
                found = self.reduced(value, kind, me)
            finally:
                self.bases, self.owned = bases, owned
            self.owned.add(me)
            return found
        return self.reduced(value, kind, me)

    @staticmethod
    def pandas_copies():
        pandas = sys.modules.get("pandas")
        if int(pandas.__version__.split(".")[0]) >= 3:
            return True
        return getattr(pandas.options.mode, "copy_on_write", False) is True

    def of_array(self, numpy, value):
        base = value
        while isinstance(base.base, numpy.ndarray):
            base = base.base
        owner = base if base.base is None else base.base
        self.keep[id(owner)] = owner
        self.owned.add(id(owner))
        self.bases.setdefault(id(owner), set()).add(id(value))
        about = (
            str(value.dtype.descr if value.dtype.names else value.dtype.str),
            str(value.shape),
        )
        if value.dtype.hasobject:
            return sha("objects", *about, self.walk(value.ravel().tolist())).digest()
        return sha("numbers", *about, value.tobytes()).digest()

    def reduced(self, value, kind, me):
        try:
            special = copyreg.dispatch_table.get(kind)
            parts = special(value) if special else value.__reduce_ex__(4)
        except RecursionError:
            raise
        except Exception as error:
            raise Opaque from error
        if isinstance(parts, str) and self.is_from_notebook(value):
            if kind is not functools._lru_cache_wrapper:
                raise Opaque
            self.owned.add(me)
            return sha(
                "remembering", self.walk(value.__wrapped__), repr(value.cache_info())
            ).digest()
        if isinstance(parts, str):
            return sha("named", str(kind.__module__), parts).digest()
        parts = (*parts, None, None, None, None)[:5]
        make, given, state, items, pairs = parts
        if state is not None or items is not None or pairs is not None:
            self.owned.add(me)
        found = [self.walk(kind), self.walk(make), self.walk(given), self.walk(state)]
        if items is not None:
            found.append(self.walk(list(items)))
        if pairs is not None:
            found.append(self.walk([list(pair) for pair in pairs]))
        return sha("object", *found).digest()

    def of_code(self, code):
        return sha(
            "code",
            code.co_code,
            repr((code.co_names, code.co_varnames, code.co_freevars, code.co_cellvars)),
            repr(
                (
                    code.co_argcount,
                    code.co_kwonlyargcount,
                    code.co_posonlyargcount,
                    code.co_flags,
                )
            ),
            *map(self.walk, code.co_consts),
        ).digest()

    def is_from_notebook(self, value):
        return getattr(value, "__module__", None) == "__main__"

    def of_function(self, value):
        if not self.is_from_notebook(value) and value.__globals__ is not self.space:
            holder = sys.modules.get(value.__module__)
            for name in value.__qualname__.split("."):
                holder = getattr(holder, name, None)
            if holder is value:
                return sha("function", value.__module__, value.__qualname__).digest()
        cells = []
        for cell in value.__closure__ or ():
            try:
                cells.append(cell.cell_contents)
            except ValueError:
                cells.append(None)
        return sha(
            "function",
            self.of_code(value.__code__),
            self.walk(value.__defaults__),
            self.walk(value.__kwdefaults__),
            self.many("closure", cells),
            self.walk(
                {
                    name: item
                    for name, item in value.__dict__.items()
                    if name != "__wrapped__"
                }
            ),
        ).digest()

    def of_class(self, value):
        if not self.is_from_notebook(value):
            return sha("class", str(value.__module__), value.__qualname__).digest()
        parts = [value.__qualname__.encode(), self.walk(value.__bases__)]
        for name, item in sorted(value.__dict__.items()):
            if name in CACHES:
                continue
            if isinstance(
                item, (types.GetSetDescriptorType, types.MemberDescriptorType)
            ):
                item = str(name)
            elif isinstance(item, (staticmethod, classmethod)):
                item = (type(item).__name__, item.__func__)
            elif isinstance(item, property):
                item = ("property", item.fget, item.fset, item.fdel)
            parts.append(name.encode())
            try:
                parts.append(self.walk(item))
            except Opaque:
                parts.append(b"unknown")
        return sha("own class", *parts).digest()
