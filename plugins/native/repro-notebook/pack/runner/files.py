import hashlib
import os
import shutil
import sys
from contextlib import contextmanager

ABSENT = "-"
FOLDER = "folder"
IGNORED = ("__pycache__", ".ipynb_checkpoints")


class Files:
    def __init__(self, work):
        self.work = work
        self.on = False
        self.touched = set()
        self.listed = set()
        self.native = False
        self.known = {}
        self.stat = os.stat
        self.take()
        self.times_tell = self.probe()
        self.patch("stat")
        self.patch("lstat")
        self.patch("access")
        sys.addaudithook(self.hear)

    def patch(self, name):
        plain = getattr(os, name)

        def told(path, *rest, **more):
            if self.on:
                self.note(path)
            return plain(path, *rest, **more)

        setattr(os, name, told)

    @contextmanager
    def watching(self, on):
        before, self.on = self.on, on
        try:
            yield
        finally:
            self.on = before

    def inside(self, path):
        try:
            path = os.fsdecode(path)
        except TypeError:
            return None
        on, self.on = self.on, False
        try:
            full = os.path.normpath(os.path.join(os.getcwd(), path))
        finally:
            self.on = on
        if full == self.work:
            return ""
        if full.startswith(self.work + os.sep):
            return full[len(self.work) + 1 :].replace(os.sep, "/")
        return None

    def note(self, path):
        if isinstance(path, int):
            return
        name = self.inside(path)
        if name:
            self.touched.add(name)

    def hear(self, event, given):
        if not self.on:
            return
        if event == "open":
            self.note(given[0])
        elif event in ("os.listdir", "os.scandir"):
            name = self.inside(given[0] if given[0] is not None else ".")
            if name is not None:
                self.listed.add(name)
        elif event in (
            "subprocess.Popen",
            "ctypes.dlopen",
            "os.posix_spawn",
            "os.fork",
        ):
            self.native = True

    def take(self):
        if not hasattr(os, "getuid"):
            return
        for path in self.walk().values():
            if path is None or self.stat(path).st_uid == os.getuid():
                continue
            shutil.copyfile(path, path + ".lattice-copy")
            os.replace(path + ".lattice-copy", path)

    def probe(self):
        path = os.path.join(self.work, ".lattice-probe")
        try:
            with open(path, "wb") as file:
                file.write(b"probe")
            os.utime(path, ns=(0, self.stat(path).st_mtime_ns))
            with open(path, "rb") as file:
                file.read()
            return self.stat(path).st_atime_ns != 0
        except OSError:
            return False
        finally:
            os.unlink(path)

    def walk(self):
        found = {}
        for folder, folders, names in os.walk(self.work):
            folders[:] = sorted(name for name in folders if name not in IGNORED)
            base = os.path.relpath(folder, self.work).replace(os.sep, "/")
            base = "" if base == "." else base + "/"
            for name in folders:
                found[f"{base}{name}/"] = None
            for name in names:
                path = os.path.join(folder, name)
                if os.path.isfile(path) and not os.path.islink(path):
                    found[base + name] = path
        return found

    def mark(self, path):
        about = self.stat(path)
        return about.st_size, about.st_mtime_ns, about.st_ino

    def begin(self):
        self.touched = set()
        self.listed = set()
        self.native = False
        for name, path in self.walk().items():
            if path is None:
                continue
            about = self.stat(path)
            try:
                os.utime(path, ns=(0, about.st_mtime_ns))
            except OSError:
                self.times_tell = False
            self.known.setdefault(name, (self.mark(path), None))

    def end(self, state, foreign):
        now = self.walk()
        reads = set(self.touched)
        before = {name[5:] for name in state if name.startswith("file:")}
        for name, path in now.items():
            if (
                path is not None
                and self.stat(path).st_atime_ns != 0
                and self.times_tell
            ):
                reads.add(name)
        if (self.native or foreign) and not self.times_tell:
            reads |= before
        changes = {}
        for name, path in now.items():
            if path is None:
                if name not in before:
                    changes[name] = (FOLDER, None)
                continue
            mark = self.mark(path)
            if name in before and self.known.get(name, (None, None))[0] == mark:
                continue
            with open(path, "rb") as file:
                data = file.read()
            found = hashlib.sha256(data).hexdigest()
            self.known[name] = (mark, found)
            if name not in before or state["file:" + name].hash != found:
                changes[name] = (found, data)
        for name in before - set(now):
            changes[name] = None
        reads |= set(changes)
        reads = {
            name
            for name in reads
            if not any(part in IGNORED for part in name.split("/"))
        }
        return reads, {name for name in self.listed}, changes

    def put(self, name, data):
        path = os.path.join(self.work, *name.rstrip("/").split("/"))
        if data is None:
            if name.endswith("/"):
                if os.path.isdir(path):
                    try:
                        os.rmdir(path)
                    except OSError:
                        return
            elif os.path.exists(path):
                os.unlink(path)
            self.known.pop(name, None)
            return
        if name.endswith("/"):
            os.makedirs(path, exist_ok=True)
            return
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as file:
            file.write(data)
        self.known[name] = (self.mark(path), hashlib.sha256(data).hexdigest())


def children(state, folder):
    base = "" if folder in ("", ".") else folder.rstrip("/") + "/"
    names = set()
    for name in state:
        if name.startswith("file:" + base):
            rest = name[5 + len(base) :]
            if rest:
                names.add(rest.split("/")[0])
    return hashlib.sha256(
        "\n".join(sorted(names)).encode("utf-8", "surrogatepass")
    ).hexdigest()
