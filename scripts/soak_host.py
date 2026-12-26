import json
import os
import pathlib
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

USAGE = """soak_host: uses a real host the way a person does for a long time and watches what it holds.

It starts from the backup that 16.0.0 wrote. Every round adds a note, finds it again and reads the
state of the graph. Every BACKUP_EVERY rounds it makes an encrypted backup and restores it, and
every RESTART_EVERY rounds it stops the host and starts it on the same data. At the end every note
must still be there, no request may have failed, and memory, open files and threads may not have
kept growing.

Usage: python3 scripts/soak_host.py rust/target/release/lattice-host MINUTES [FOLDER]
A release needs 60 minutes. With a FOLDER the run keeps its data and what it saw there, and a later
run with the same folder goes on from it, also on another computer. Every part checks all notes and
all samples so far.
"""
ROOT = pathlib.Path(__file__).resolve().parent.parent
RELEASED = ROOT / "rust/fixtures/compat/brain-16.0.0.latticebrain"
PASSPHRASE = "fixture password"
PORT = 4898
PAUSE, BACKUP_EVERY, RESTART_EVERY, KEPT_BACKUPS = 0.25, 100, 400, 2
MOST_MEMORY_GROWTH_MIB, MOST_HANDLE_GROWTH = 96, 24


class Host:
    def __init__(self, program, folder):
        self.program, self.folder, self.process, self.token = (
            program,
            folder,
            None,
            None,
        )
        self.environment = {
            name: value
            for name, value in os.environ.items()
            if not name.startswith("LATTICEAI_")
        }
        self.environment.update(
            HOME=str(folder / "home"),
            LATTICEAI_DATA_DIR=str(folder / "data"),
            LATTICEAI_AGENT_ROOT=str(folder / "agent"),
            LATTICEAI_HOST_DISCOVERY=str(folder / "host.json"),
        )

    def start(self):
        (self.folder / "host.json").unlink(missing_ok=True)
        self.process = subprocess.Popen(
            [self.program, "--no-spawn", "--port", str(PORT), "--worker-port", "1"],
            env=self.environment,
            stdout=subprocess.DEVNULL,
            stderr=(self.folder / "host.log").open("a"),
        )
        for _ in range(400):
            try:
                self.token = json.loads((self.folder / "host.json").read_text())[
                    "token"
                ]
                if self.ask("GET", "/host/health"):
                    return
            except (OSError, ValueError):
                time.sleep(0.05)
        sys.exit("the host did not start:\n" + self.log())

    def stop(self):
        self.process.send_signal(signal.SIGTERM)
        code = self.process.wait(30)
        if code:
            sys.exit(f"FAILED: the host ended with {code}:\n" + self.log())

    def log(self):
        return (self.folder / "host.log").read_text()[-3000:]

    def ask(self, method, path, body=None):
        request = urllib.request.Request(
            f"http://127.0.0.1:{PORT}{path}",
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={
                "authorization": f"Bearer {self.token}",
                "content-type": "application/json",
                "x-lattice-client": "cli",
            },
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as answer:
                return json.loads(answer.read())
        except urllib.error.HTTPError as error:
            sys.exit(f"FAILED: {method} {path} answered {error.code} {error.read(400)}")

    def finds(self, word):
        found = self.ask("POST", "/api/search/keyword", {"query": word, "limit": 5})
        return any(match.get("title") == word for match in found["matches"])

    def holds(self):
        home = pathlib.Path("/proc") / str(self.process.pid)
        status = dict(
            line.split(":", 1)
            for line in (home / "status").read_text().splitlines()
            if ":" in line
        )
        return {
            "memory_mib": int(status["VmRSS"].split()[0]) / 1024,
            "handles": len(list((home / "fd").iterdir())),
            "threads": int(status["Threads"]),
        }


def growth(samples, what):
    settled = samples[len(samples) // 4 :]
    half = len(settled) // 2
    early = statistics.median(sample[what] for sample in settled[:half])
    late = statistics.median(sample[what] for sample in settled[half:])
    return early, late


def restore(host, archive):
    body = {"path": str(archive), "passphrase": PASSPHRASE, "confirm": True}
    answer = host.ask("POST", "/api/knowledge-graph/archive/restore", body)
    if answer.get("status") != "restored":
        sys.exit(f"FAILED: the restore answered {answer}")


def soak(host, minutes, kept):
    end = time.monotonic() + minutes * 60
    before = json.loads(kept.read_text()) if kept.exists() else None
    if before is None:
        samples, notes, backups, restarts, done, parts = [], 0, 0, 0, 0.0, 1
        restore(host, RELEASED)
    else:
        samples, notes = before["samples"], before["notes"]
        backups, restarts, done = (
            before["backups"],
            before["restarts"],
            before["minutes"],
        )
        parts = before["parts"] + 1
    exports = host.folder / "data" / "workspace_exports"
    while time.monotonic() < end or notes < 8:
        notes += 1
        word = f"soaknote{notes}"
        content = f"{word} was written in round {notes} of the long run."
        host.ask(
            "POST",
            "/knowledge-graph/ingest",
            {"type": "note", "content": content, "title": word},
        )
        if not host.finds(word):
            sys.exit(f"FAILED: {word} is not found")
        if notes % BACKUP_EVERY == 0:
            made = host.ask(
                "POST", "/api/knowledge-graph/archive", {"passphrase": PASSPHRASE}
            )
            restore(host, made["path"])
            backups += 1
            for old in sorted(exports.glob("*.latticebrain"))[:-KEPT_BACKUPS]:
                old.unlink()
        if notes % RESTART_EVERY == 0:
            host.stop()
            host.start()
            restarts += 1
        samples.append(host.holds())
        time.sleep(PAUSE)
    for number in range(1, notes + 1):
        if not host.finds(f"soaknote{number}"):
            sys.exit(f"FAILED: soaknote{number} was lost")
    if host.finds(f"soaknote{notes + 1}"):
        sys.exit(
            "FAILED: a note that was never written is found, so this proves nothing"
        )
    kept.write_text(
        json.dumps(
            {
                "samples": samples,
                "notes": notes,
                "backups": backups,
                "restarts": restarts,
                "minutes": done + minutes,
                "parts": parts,
            }
        )
    )
    result = {
        "minutes": done + minutes,
        "parts": parts,
        "notes": notes,
        "backups_restored": backups,
        "restarts": restarts,
    }
    failed = []
    for what, most in (
        ("memory_mib", MOST_MEMORY_GROWTH_MIB),
        ("handles", MOST_HANDLE_GROWTH),
        ("threads", MOST_HANDLE_GROWTH),
    ):
        early, late = growth(samples, what)
        result[what] = {"early": round(early, 1), "late": round(late, 1)}
        if late - early > most:
            failed.append(what)
    print(json.dumps(result, indent=2))
    if failed:
        sys.exit(f"FAILED: {', '.join(failed)} kept growing")
    print(
        "ok: nothing was lost, nothing failed, and memory, open files and threads stayed within the limits"
    )


def main():
    if len(sys.argv) not in (3, 4):
        sys.exit(USAGE)
    given = len(sys.argv) == 4
    if given:
        folder = pathlib.Path(sys.argv[3]).resolve()
        folder.mkdir(parents=True, exist_ok=True)
    else:
        folder = pathlib.Path(tempfile.mkdtemp(prefix="lattice-soak-"))
    (folder / "home").mkdir(exist_ok=True)
    host = Host(os.path.abspath(sys.argv[1]), folder)
    try:
        host.start()
        soak(host, float(sys.argv[2]), folder / "soak.json")
        host.stop()
    finally:
        if host.process and host.process.poll() is None:
            host.process.kill()
            host.process.wait()
        if not given:
            shutil.rmtree(folder)


if __name__ == "__main__":
    main()
