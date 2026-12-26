import os


class Places:
    def __init__(self, work):
        runner = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        found = {
            work: "work",
            os.path.dirname(work): "round",
            runner: "runner",
            os.path.dirname(runner): "round",
        }
        home = os.environ.get("HOME")
        if home and os.path.dirname(home) == os.path.dirname(work):
            found[home] = "home"
        self.known = sorted(found.items(), key=lambda item: -len(item[0]))
        self.bytes = [real.encode("utf-8", "surrogatepass") for real, _ in self.known]

    def hide(self, text, mark="/{}"):
        for real, name in self.known:
            if real in text:
                text = text.replace(real, mark.format(name))
        return text

    def mark(self, text):
        return self.hide(text, "\0{}\0")

    def real(self, text):
        for real, name in self.known:
            text = text.replace(f"\0{name}\0", real)
        return text

    def named_in(self, data):
        return any(real in data for real in self.bytes)
