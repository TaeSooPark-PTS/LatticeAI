import asyncio
import importlib.util
import inspect
import json
import os
import sys
import unittest

path, report = sys.argv[1:3]
root = os.getcwd()
sys.path[:0] = [os.path.dirname(os.path.abspath(path)), root, os.path.join(root, "src")]
lines = open(report, "a", encoding="utf-8")


def tell(name, ok):
    lines.write(json.dumps({"name": name, "ok": ok}) + "\n")
    lines.flush()


class Told(unittest.TestResult):
    def startTest(self, test):
        super().startTest(test)
        self.good = True
        self.ran = True

    def addError(self, test, err):
        super().addError(test, err)
        self.good = False

    def addFailure(self, test, err):
        super().addFailure(test, err)
        self.good = False

    def addSubTest(self, test, subtest, err):
        super().addSubTest(test, subtest, err)
        self.good = self.good and err is None

    def addUnexpectedSuccess(self, test):
        super().addUnexpectedSuccess(test)
        self.good = False

    def addSkip(self, test, reason):
        super().addSkip(test, reason)
        self.ran = False

    def stopTest(self, test):
        super().stopTest(test)
        if self.ran:
            tell(test.id().split(".", 1)[-1], self.good)


spec = importlib.util.spec_from_file_location("candidate", path)
module = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = module
spec.loader.exec_module(module)
unittest.defaultTestLoader.loadTestsFromModule(module).run(Told())
for name, check in list(vars(module).items()):
    if not name.startswith("test") or not inspect.isfunction(check):
        continue
    if inspect.signature(check).parameters:
        tell(name, None)
        continue
    try:
        done = check()
        if inspect.iscoroutine(done):
            asyncio.run(done)
        tell(name, True)
    except BaseException:
        tell(name, False)
