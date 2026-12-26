import builtins
import hashlib
import importlib
import importlib.util
import io
import json
import os
import pickle
import random
import sys
import types
from contextlib import contextmanager

from .digest import PLAIN, Digest, Opaque, sha
from .places import Places

ABSENT = "-"
LARGEST_VALUE = 256 * 1024 * 1024
ALWAYS = ("<environ>", "<folder>", "<path>", "<modules>")
CHANCE = ("<random>", "<numpy.random>", "<urandom>")


class Unavailable(BaseException):
    pass


class Held:
    __slots__ = ("hash", "kind", "blob", "mates", "module")

    def __init__(self, hash, kind="value", blob=None, mates=(), module=None):
        self.hash = hash
        self.kind = kind
        self.blob = blob
        self.mates = tuple(mates)
        self.module = module

    def seen(self):
        return sha(self.hash, *self.mates).hexdigest() if self.mates else self.hash

    def told(self):
        return {
            "hash": self.hash,
            "kind": self.kind,
            "blob": self.blob,
            "mates": list(self.mates),
            "module": self.module,
        }


class Lazy:
    pass


LAZY = Lazy()


class Space(dict):
    def __missing__(self, name):
        return self.world.first_use(name)

    def __delitem__(self, name):
        world = self.world
        if not dict.__contains__(self, name) or name in world.planted:
            if name not in world.values:
                raise KeyError(name)
            world.dropped.add(name)
            dict.pop(self, name, None)
            return
        dict.__delitem__(self, name)
        world.dropped.add(name)

    def _all(self):
        self.world.use_all()

    def __contains__(self, name):
        if dict.__contains__(self, name):
            return name not in self.world.planted
        return self.world.use(name)

    def get(self, name, default=None):
        return dict.__getitem__(self, name) if name in self else default

    def __iter__(self):
        self._all()
        return dict.__iter__(self)

    def __len__(self):
        self._all()
        return dict.__len__(self)

    def keys(self):
        self._all()
        return dict.keys(self)

    def values(self):
        self._all()
        return dict.values(self)

    def items(self):
        self._all()
        return dict.items(self)

    def copy(self):
        self._all()
        return dict(dict.items(self))

    def pop(self, name, *default):
        if name in self:
            value = dict.__getitem__(self, name)
            del self[name]
            return value
        if default:
            return default[0]
        raise KeyError(name)

    def setdefault(self, name, default=None):
        if name not in self:
            dict.__setitem__(self, name, default)
        return dict.__getitem__(self, name)


def from_notebook(name):
    space = World.current.space
    if name not in space:
        raise Unavailable
    return space[name]


class Saver(pickle.Pickler):
    def __init__(self, file, world):
        super().__init__(file, 4)
        self.world = world

    def reducer_override(self, value):
        if (
            isinstance(value, (types.FunctionType, type))
            and getattr(value, "__module__", None) == "__main__"
        ):
            name = value.__qualname__
            if self.world.current_value(name) is not value:
                raise pickle.PicklingError(name)
            return from_notebook, (name,)
        if isinstance(value, types.ModuleType):
            return importlib.import_module, (value.__name__,)
        return NotImplemented


class World:
    current = None

    def __init__(self, work, blobs, saved, seed):
        World.current = self
        self.work = work
        self.places = Places(work)
        self.blobs = blobs
        self.saved = saved
        self.space = Space()
        self.space.world = self
        self.state = {}
        self.values = {}
        self.base = {}
        self.owned = {}
        self.arrays = {}
        self.loading = []
        self.planted = set()
        self.dropped = set()
        self.read = {}
        self.start = {}
        self.permanent = {}
        self.digest = Digest(self.space, self.places, self.local_module)
        self.seed = seed
        self.position = 0
        self.real_urandom = os.urandom
        os.urandom = self.urandom
        random.SystemRandom.random.__globals__["_urandom"] = self.urandom
        plain_seed = random.Random.seed

        def reproducible(chooser, a=None, version=2):
            plain_seed(
                chooser,
                int.from_bytes(self.urandom(32), "big") if a is None else a,
                version,
            )

        random.Random.seed = reproducible
        random.seed(seed)
        main = Main("__main__")
        main.__dict__["_space"] = self.space
        sys.modules["__main__"] = main
        self.first_numbers = None
        sys.meta_path.insert(0, NumbersFinder(self))

    def urandom(self, count):
        made = bytearray()
        while len(made) < count:
            made += hashlib.sha256(f"{self.seed}/{self.position}".encode()).digest()
            self.position += 1
        return bytes(made[:count])

    def local_module(self, module):
        file = getattr(module, "__file__", None) or ""
        if file.startswith(self.work + os.sep):
            found = []
            for folder, _, names in os.walk(self.work):
                for name in sorted(names):
                    if name.endswith(".py"):
                        with open(os.path.join(folder, name), "rb") as source:
                            found.append(hashlib.sha256(source.read()).hexdigest())
            return f"{module.__name__} {sorted(found)}"
        return module.__name__

    def keep(self, data):
        name = hashlib.sha256(data).hexdigest()
        path = os.path.join(self.saved, name)
        if not os.path.exists(path) and not os.path.exists(
            os.path.join(self.blobs, name)
        ):
            with open(path, "wb") as file:
                file.write(data)
        return name

    def load(self, name):
        for folder in (self.saved, self.blobs):
            path = os.path.join(folder, name)
            if os.path.exists(path):
                with open(path, "rb") as file:
                    return file.read()
        raise Unavailable

    def current_value(self, name):
        if dict.__contains__(self.space, name):
            return dict.__getitem__(self.space, name)
        value = self.values.get(name)
        return None if value is LAZY else value

    def hidden(self):
        try:
            folder = os.path.relpath(os.getcwd(), self.work)
        except OSError:
            os.chdir(self.work)
            folder = "."
        random_state = random.getstate()
        found = {
            "<random>": json.dumps(
                [random_state[0], list(random_state[1]), random_state[2]]
            ).encode(),
            "<urandom>": str(self.position).encode(),
            "<environ>": json.dumps(
                [
                    [name, self.places.mark(text)]
                    for name, text in sorted(os.environ.items())
                ]
            ).encode(),
            "<folder>": folder.encode(),
            "<path>": json.dumps(list(map(self.places.mark, sys.path))).encode(),
        }
        numbers = sys.modules.get("numpy.random")
        if numbers is not None and hasattr(numbers, "get_state"):
            kind, keys, position, has, gauss = numbers.get_state()
            found["<numpy.random>"] = json.dumps(
                [kind, [int(key) for key in keys], position, has, gauss]
            ).encode()
        return found

    def restore_hidden(self, names=None):
        now = self.hidden()
        if (
            "<numpy.random>" in now
            and "<numpy.random>" not in self.state
            and now["<numpy.random>"] != self.first_numbers
        ):
            self.set_numbers(self.first_numbers)
        for name, held in list(self.state.items()):
            if not name.startswith("<") or (names is not None and name not in names):
                continue
            if held.kind != "hidden":
                continue
            data = self.load(held.blob)
            if now.get(name) == data:
                continue
            text = data.decode()
            if name == "<random>":
                version, keys, gauss = json.loads(text)
                random.setstate((version, tuple(keys), gauss))
            elif name == "<urandom>":
                self.position = int(text)
            elif name == "<numpy.random>":
                if "numpy" in sys.modules:
                    self.set_numbers(data)
            elif name == "<environ>":
                wanted = {
                    key: self.places.real(value) for key, value in json.loads(text)
                }
                for key in set(os.environ) - set(wanted):
                    del os.environ[key]
                os.environ.update(wanted)
            elif name == "<folder>":
                os.chdir(os.path.join(self.work, text))
            elif name == "<path>":
                sys.path[:] = map(self.places.real, json.loads(text))

    @staticmethod
    def set_numbers(data):
        importlib.import_module("numpy.random").set_state(tuple(json.loads(data)))

    def note_hidden(self, reads, writes):
        for name, data in self.hidden().items():
            if (
                name == "<numpy.random>"
                and name not in self.state
                and data == self.first_numbers
            ):
                continue
            found = hashlib.sha256(data).hexdigest()
            old = self.state.get(name)
            if old is None or old.hash != found:
                reads[name] = old.seen() if old else ABSENT
                self.state[name] = Held(found, "hidden", self.keep(data))
                writes[name] = self.state[name]

    @contextmanager
    def quiet(self):
        before = {name: data for name, data in self.hidden().items() if name in CHANCE}
        yield
        self.position = int(before["<urandom>"])
        version, keys, gauss = json.loads(before["<random>"])
        random.setstate((version, tuple(keys), gauss))
        if "<numpy.random>" in before:
            self.set_numbers(before["<numpy.random>"])
        elif "numpy.random" in sys.modules:
            self.restore_hidden(("<numpy.random>",))

    def fetch(self, name):
        held = self.state[name]
        with self.watching(False), self.quiet():
            if held.module:
                value = importlib.import_module(held.module)
                self.values[name] = value
                self.measure(name)
                return
            if held.blob is None:
                raise Unavailable
            if held.blob in self.loading:
                raise Unavailable
            self.loading.append(held.blob)
            reads, known = dict(self.read), set(dict.keys(self.space))
            group = pickle.loads(self.load(held.blob))
            self.read = reads
            for other in set(dict.keys(self.space)) - known:
                dict.pop(self.space, other)
                self.planted.discard(other)
            self.loading.pop()
            for other, value in group.items():
                if (
                    self.values.get(other) is LAZY
                    and self.state[other].blob == held.blob
                ):
                    self.values[other] = value
                    self.measure(other)

    def watching(self, on):
        return self.files.watching(on)

    def measure(self, name):
        try:
            found, owned, arrays = self.digest.of(self.values[name])
        except Opaque:
            found, owned, arrays = None, {id(self.values[name])}, {}
        self.base[name] = found
        self.owned[name] = owned
        self.arrays[name] = arrays
        return found

    def first_use(self, name):
        if name in self.dropped:
            raise KeyError(name)
        if name in self.values:
            self.read.setdefault(name, self.state[name].seen())
            if self.values[name] is LAZY:
                self.fetch(name)
            value = self.values[name]
            dict.__setitem__(self.space, name, value)
            return value
        if isinstance(name, str):
            self.read.setdefault(name, ABSENT)
            if hasattr(builtins, name):
                value = getattr(builtins, name)
                self.planted.add(name)
                dict.__setitem__(self.space, name, value)
                return value
        raise KeyError(name)

    def use(self, name):
        if name in self.dropped:
            return False
        if name in self.values:
            self.first_use(name)
            return True
        if isinstance(name, str):
            self.read.setdefault(name, ABSENT)
        return False

    def use_all(self):
        for name in list(self.planted):
            if dict.get(self.space, name) is getattr(builtins, name, None):
                dict.pop(self.space, name, None)
        self.planted.clear()
        for name in list(self.values):
            if not dict.__contains__(self.space, name):
                self.use(name)
        self.read["*"] = self.all_names()

    def all_names(self):
        return sha(
            *sorted(
                name for name in self.state if name[0] not in "<" and ":" not in name
            )
        ).hexdigest()

    def begin(self):
        dict.clear(self.space)
        dict.update(self.space, self.permanent)
        dict.__setitem__(self.space, "__warningregistry__", {})
        self.planted.clear()
        self.dropped.clear()
        self.read = {}

    def finish(self, key):
        reads = self.read
        self.read = {}
        writes = {}
        space = self.space
        present = {
            name: value
            for name, value in dict.items(space)
            if name not in self.permanent
            and name != "__warningregistry__"
            and not (name in self.planted and value is getattr(builtins, name, None))
        }
        gone = {
            name for name in self.dropped if name not in present and name in self.values
        }
        for name in gone:
            for table in (self.state, self.values, self.base, self.owned, self.arrays):
                table.pop(name, None)
            writes[name] = None
        changed = {
            name
            for name, value in present.items()
            if name not in reads or self.values.get(name, LAZY) is not value
        }
        self.values.update(present)
        used = set(present) - changed
        touched = set()
        for name in present:
            if name in reads:
                touched |= self.owned.get(name, set())
        for name, owned in self.owned.items():
            if (
                name not in present
                and self.values.get(name) is not LAZY
                and not touched.isdisjoint(owned)
            ):
                used.add(name)
                reads.setdefault(name, self.state[name].seen())
        again = {}
        for name in used:
            value = self.values[name]
            kind = self.state[name].kind
            if type(value) in PLAIN or kind == "module":
                continue
            old = self.base.get(name)
            found = self.measure(name)
            if found is None or found != old:
                changed.add(name)
            again[name] = found
        inputs = sha(
            key, *(part for item in sorted(reads.items()) for part in item)
        ).hexdigest()
        for name in changed:
            found = again[name] if name in again else self.measure(name)
            value = self.values[name]
            kind, module = "value", None
            if isinstance(value, types.ModuleType):
                kind, module = "module", value.__name__
            elif getattr(value, "__module__", None) == "__main__" and isinstance(
                value, types.FunctionType
            ):
                kind = "function"
            elif getattr(value, "__module__", None) == "__main__" and isinstance(
                value, type
            ):
                kind = "class"
            elif found is None:
                kind = "opaque"
                found = sha("opaque", inputs, name).hexdigest()
            self.state[name] = Held(found, kind, module=module)
            writes[name] = self.state[name]
        for group in self.groups(changed):
            self.save(group, writes)
        self.part(writes)
        return reads, writes, inputs

    def part(self, writes):
        for name, held in list(self.state.items()):
            if not held.mates or name in writes:
                continue
            mates = [
                mate
                for mate in held.mates
                if mate not in writes or (writes[mate] and name in writes[mate].mates)
            ]
            if len(mates) < len(held.mates):
                self.state[name] = Held(
                    held.hash, held.kind, held.blob, mates, held.module
                )

    def groups(self, changed):
        owner = {}
        parent = {}

        def root(name):
            while parent[name] != name:
                name = parent[name]
            return name

        for name, owned in self.owned.items():
            if name not in self.values or self.values[name] is LAZY:
                continue
            parent[name] = name
            for item in owned:
                if item in owner:
                    parent[root(name)] = root(owner[item])
                else:
                    owner[item] = name
        found = {}
        for name in parent:
            found.setdefault(root(name), []).append(name)
        return [
            sorted(group) for group in found.values() if not changed.isdisjoint(group)
        ]

    def save(self, group, writes):
        kinds = {self.state[name].kind for name in group}
        blob = None
        if kinds <= {"value"} and not self.has_views(group):
            target = io.BytesIO()
            try:
                Saver(target, self).dump({name: self.values[name] for name in group})
                data = target.getvalue()
                if (
                    len(data) <= LARGEST_VALUE
                    and b"__main__" not in data
                    and not self.places.named_in(data)
                ):
                    blob = self.keep(data)
            except RecursionError:
                blob = None
            except Exception:
                blob = None
        for name in group:
            old = self.state[name]
            mates = [other for other in group if other != name]
            held = Held(old.hash, old.kind, blob, mates, old.module)
            if held.told() != old.told() or name in writes:
                self.state[name] = held
                writes[name] = held

    def has_views(self, group):
        users = {}
        for name in group:
            for base, arrays in self.arrays.get(name, {}).items():
                users.setdefault(base, set()).update(arrays)
        return any(len(arrays) > 1 for arrays in users.values())

    def apply(self, writes, skip=()):
        for name, held in writes.items():
            if name.startswith("<") or ":" in name:
                if name.startswith("<"):
                    self.state[name] = held
                continue
            if name in skip:
                self.state[name] = held
                continue
            for table in (self.values, self.base, self.owned, self.arrays):
                table.pop(name, None)
            if held is None:
                self.state.pop(name, None)
            else:
                self.state[name] = held
                self.values[name] = LAZY
        self.part(writes)


class Main(types.ModuleType):
    def __getattr__(self, name):
        space = self.__dict__["_space"]
        if name in space:
            return dict.__getitem__(space, name)
        raise AttributeError(name)


class NumbersFinder:
    def __init__(self, world):
        self.world = world

    def find_spec(self, name, path=None, target=None):
        if name != "numpy.random":
            return None
        sys.meta_path.remove(self)
        spec = importlib.util.find_spec(name)
        if spec is None or spec.loader is None:
            return None
        plain = spec.loader.exec_module
        world = self.world

        def execute(module):
            position = world.position
            plain(module)
            world.position = position
            module.seed(world.seed % 2**32)
            world.first_numbers = world.hidden().get("<numpy.random>")

        spec.loader.exec_module = execute
        return spec
