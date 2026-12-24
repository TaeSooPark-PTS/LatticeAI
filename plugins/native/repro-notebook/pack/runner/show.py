import base64
import io
import json
import linecache
import logging
import os
import pprint
import re
import sys
import tempfile
import traceback
import warnings

MOST_TEXT = 1024 * 1024
MOST_RICH = 32 * 1024 * 1024
RICH = (
    ("_repr_html_", "text/html"),
    ("_repr_markdown_", "text/markdown"),
    ("_repr_latex_", "text/latex"),
    ("_repr_svg_", "image/svg+xml"),
    ("_repr_png_", "image/png"),
    ("_repr_jpeg_", "image/jpeg"),
    ("_repr_json_", "application/json"),
)
FONTS = (
    "Apple SD Gothic Neo",
    "Malgun Gothic",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "NanumGothic",
    "Nanum Gothic",
    "NanumBarunGothic",
    "UnDotum",
    "AppleGothic",
    "Arial Unicode MS",
    "Hiragino Sans",
    "Yu Gothic",
    "Noto Sans CJK JP",
    "Noto Sans CJK SC",
    "Microsoft YaHei",
    "PingFang SC",
    "WenQuanYi Zen Hei",
    "Unifont",
)


def spool():
    return tempfile.TemporaryFile()


class Bytes(io.RawIOBase):
    def __init__(self, text):
        super().__init__()
        self.text = text

    def writable(self):
        return True

    def write(self, data):
        self.text.write(bytes(data).decode("utf-8", "replace"))
        return len(data)


class Stream(io.TextIOBase):
    encoding = "utf-8"
    errors = "replace"

    def __init__(self, screen, name, number):
        super().__init__()
        self.screen = screen
        self.stream = name
        self.number = number
        self.buffer = Bytes(self)

    def writable(self):
        return True

    def fileno(self):
        return self.number

    def write(self, text):
        if not isinstance(text, str):
            raise TypeError(f"write() argument must be str, not {type(text).__name__}")
        self.screen.stream(self.stream, text)
        return len(text)


class Screen:
    def __init__(self, places):
        self.places = places
        self.outputs = []
        self.written = 0
        self.rich = 0
        self.waiting = False
        self.files = {}
        for name, number in (("stdout", 1), ("stderr", 2)):
            sys.stdout.flush()
            file = spool()
            os.dup2(file.fileno(), number)
            self.files[name] = [file, 0]
            setattr(sys, name, Stream(self, name, number))

    def clean(self, text):
        return re.sub(r"\bat 0x[0-9a-fA-F]+", "at 0x0", self.places.hide(text))

    def begin(self):
        self.outputs = []
        self.written = 0
        self.rich = 0
        self.waiting = False
        for held in self.files.values():
            held[1] = os.fstat(held[0].fileno()).st_size

    def add(self, output):
        if self.waiting:
            self.outputs = []
            self.waiting = False
        self.outputs.append(output)

    def stream(self, name, text):
        if not text:
            return
        room = MOST_TEXT - self.written
        if room <= 0:
            return
        self.written += len(text)
        if len(text) > room:
            text = text[:room] + "\n[...]\n"
        last = self.outputs[-1] if self.outputs and not self.waiting else None
        if last and last["output_type"] == "stream" and last["name"] == name:
            last["parts"].append(text)
        else:
            self.add({"output_type": "stream", "name": name, "parts": [text]})

    def bundle(self, value):
        found = {}
        try:
            made = getattr(value, "_repr_mimebundle_", None)
            if callable(made) and not isinstance(value, type):
                made = made()
                made = made[0] if isinstance(made, tuple) else made
                found.update(made or {})
        except Exception:
            found = {}
        for method, kind in RICH:
            if kind in found or isinstance(value, type):
                continue
            try:
                made = getattr(value, method, None)
                made = made() if callable(made) else None
                made = made[0] if isinstance(made, tuple) else made
            except Exception:
                made = None
            if made is not None:
                found[kind] = made
        figure = sys.modules.get("matplotlib.figure")
        if figure and isinstance(value, figure.Figure):
            found["image/png"] = picture(value)
        if "text/plain" not in found:
            text = repr(value)
            if len(text) > 79 and isinstance(
                value, (list, tuple, dict, set, frozenset)
            ):
                text = pprint.pformat(value, width=80, sort_dicts=False)
            found["text/plain"] = text
        return found

    def settle(self, data):
        done = {}
        for kind, value in data.items():
            if isinstance(value, bytes):
                value = base64.b64encode(value).decode()
            elif not isinstance(value, str):
                value = json.loads(json.dumps(value, default=str))
            else:
                value = self.clean(value)
            self.rich += (
                len(value) if isinstance(value, str) else len(json.dumps(value))
            )
            if self.rich > MOST_RICH:
                value = "[...]"
            done[kind] = value
        return done

    def display(self, *values, raw=False, **more):
        del more
        for value in values:
            data = value if raw and isinstance(value, dict) else self.bundle(value)
            self.add(
                {
                    "output_type": "display_data",
                    "data": self.settle(data),
                    "metadata": {},
                }
            )

    def clear(self, wait=False):
        if wait:
            self.waiting = True
        else:
            self.outputs = []

    def result(self, value):
        self.add(
            {
                "output_type": "execute_result",
                "data": self.settle(self.bundle(value)),
                "metadata": {},
            }
        )

    def figures(self):
        plots = sys.modules.get("matplotlib.pyplot")
        if plots is None:
            return
        for number in plots.get_fignums():
            self.display(plots.figure(number))
        plots.close("all")

    def fail(self, name, message, lines):
        self.add(
            {
                "output_type": "error",
                "ename": name,
                "evalue": self.clean(message),
                "traceback": [self.clean(line) for line in lines],
            }
        )

    def end(self):
        for name, (file, start) in self.files.items():
            size = os.fstat(file.fileno()).st_size
            if size > start:
                self.stream(
                    name,
                    os.pread(file.fileno(), min(size - start, MOST_TEXT), start).decode(
                        "utf-8", "replace"
                    ),
                )
        done = []
        for output in self.outputs:
            if output["output_type"] == "stream":
                text = "".join(output["parts"])
                text = re.sub(r"[^\n]*\r(?!\n)", "", text)
                output = {
                    "output_type": "stream",
                    "name": output["name"],
                    "text": self.clean(text),
                }
                if not output["text"]:
                    continue
            done.append(output)
        self.outputs = []
        return done


def saved(figure):
    target = io.BytesIO()
    with warnings.catch_warnings(record=True) as told:
        warnings.simplefilter("always")
        figure.savefig(
            target, format="png", bbox_inches="tight", metadata={"Software": None}
        )
    return target.getvalue(), told


def letters_font(missing):
    manager = sys.modules["matplotlib.font_manager"]
    known = {font.name: font.fname for font in manager.fontManager.ttflist}
    for name in FONTS:
        if name in known and missing <= set(
            manager.get_font(known[name]).get_charmap()
        ):
            return name
    return None


def picture(figure):
    data, told = saved(figure)
    missing = {
        int(found[1])
        for item in told
        for found in re.finditer(r"Glyph (\d+)", str(item.message))
    }
    font = letters_font(missing) if missing else None
    if font:
        texts = [
            (text, text.get_fontfamily())
            for text in figure.findobj(sys.modules["matplotlib.text"].Text)
        ]
        for text, family in texts:
            text.set_fontfamily([*family, font])
        log = logging.getLogger("matplotlib.font_manager")
        level = log.level
        log.setLevel(logging.ERROR)
        data, told = saved(figure)
        log.setLevel(level)
        for text, family in texts:
            text.set_fontfamily(family)
    lines = []
    for item in told:
        found = re.match(r"Glyph (\d+)", str(item.message))
        line = f"{item.category.__name__}: {item.message}"
        if found:
            line = "UserWarning: no font has these letters: " + "".join(
                map(chr, sorted(missing))
            )
        if line not in lines:
            lines.append(line)
    if lines:
        sys.stderr.write("\n".join(lines) + "\n")
    return data


def remember(cell):
    linecache.cache[cell.name] = (
        len(cell.source),
        None,
        [line + "\n" for line in cell.source.split("\n")],
        cell.name,
    )


def failure(error):
    trail = error.__traceback__
    while trail is not None and not trail.tb_frame.f_code.co_filename.startswith(
        "<cell "
    ):
        trail = trail.tb_next
    kind = type(error)
    lines = traceback.format_exception(
        kind, error, trail if trail is not None else error.__traceback__
    )
    line = None
    while trail is not None:
        if trail.tb_frame.f_code.co_filename.startswith("<cell "):
            line = trail.tb_lineno
        trail = trail.tb_next
    if isinstance(error, SyntaxError):
        line = error.lineno
    return kind.__name__, str(error), "".join(lines).rstrip("\n").split("\n"), line
