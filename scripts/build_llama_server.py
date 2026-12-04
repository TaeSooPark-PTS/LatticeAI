import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PIN_FILE = (
    Path(__file__).resolve().parent.parent
    / "rust"
    / "lattice-backends"
    / "data"
    / "llama_server_pin.json"
)
PIN = json.loads(PIN_FILE.read_text(encoding="utf-8"))
REPOSITORY = PIN["repository"]
REVISION = PIN["revision"]
MANIFEST_SCHEMA = PIN["manifest_schema"]


def output(*command):
    return subprocess.check_output(command, stderr=subprocess.STDOUT, text=True).strip()


def help_entries(help_text):
    pattern = re.compile(r"^-{1,2}[a-zA-Z0-9][a-zA-Z0-9-]*")
    entries = []
    for line in help_text.splitlines():
        if line[:1].isspace():
            if entries:
                entries[-1][1].append(line.strip())
            continue
        flags = []
        while match := pattern.match(line):
            flags.append(match.group())
            line = line[match.end() :]
            if not line.startswith(","):
                break
            line = line[1:].lstrip()
        if flags:
            entries.append((flags, [line.strip()]))
    return entries


def help_options(help_text):
    options = set()
    for flags, description in help_entries(help_text):
        if "argument has been removed" not in " ".join(description):
            options.update(flags)
    return sorted(options)


def build(work, destination, jobs):
    system = platform.system()
    arch = platform.machine().lower()
    targets = {
        ("Darwin", "arm64"): ("macos-arm64", "GGML_METAL"),
        ("Windows", "amd64"): ("windows-x64", "GGML_VULKAN"),
        ("Linux", "x86_64"): ("linux-x64", "GGML_VULKAN"),
    }
    target, accelerator = targets[(system, arch)]
    source = work / "source"
    build_dir = work / "build"
    subprocess.run(["git", "init", "--quiet", source], check=True)
    subprocess.run(
        ["git", "-C", source, "fetch", "--depth=1", REPOSITORY, REVISION], check=True
    )
    subprocess.run(
        ["git", "-C", source, "checkout", "--detach", "FETCH_HEAD"], check=True
    )
    if output("git", "-C", source, "rev-parse", "HEAD") != REVISION:
        raise ValueError("llama.cpp revision mismatch")
    flags = [
        "-DCMAKE_BUILD_TYPE=Release",
        "-DBUILD_SHARED_LIBS=OFF",
        "-DGGML_NATIVE=OFF",
        "-DGGML_OPENMP=OFF",
        "-DLLAMA_OPENSSL=OFF",
        "-DLLAMA_BUILD_TESTS=OFF",
        "-DLLAMA_BUILD_EXAMPLES=OFF",
        "-DLLAMA_BUILD_UI=OFF",
        "-DLLAMA_BUILD_SERVER=ON",
        "-DLLAMA_LLGUIDANCE=ON",
        f"-D{accelerator}=ON",
    ]
    subprocess.run(["cmake", "-S", source, "-B", build_dir, *flags], check=True)
    step = [
        "cmake",
        "--build",
        build_dir,
        "--config",
        "Release",
        "--parallel",
        str(jobs),
        "--target",
    ]
    subprocess.run([*step, "llguidance_ext"], check=True)
    guidance = build_dir / "llguidance" / "source"
    header = guidance / "target" / "release" / "llguidance.h"
    header_source = "cargo build script"
    if not header.exists():
        shutil.copy2(guidance / "parser" / "llguidance.h", header)
        header_source = "copied from parser/llguidance.h"
    subprocess.run([*step, "llama-server"], check=True)
    name = "llama-server.exe" if system == "Windows" else "llama-server"
    binaries = list((build_dir / "bin").rglob(name))
    if len(binaries) != 1:
        raise ValueError(f"expected one built {name}, found {len(binaries)}")
    binary = binaries[0]
    options = help_options(output(binary, "--help"))
    required = {"--host", "--port", "--api-key", "--ctx-size", "--model", "--offline"}
    if missing := required.difference(options):
        raise ValueError(f"built server lacks required options: {sorted(missing)}")
    with binary.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    metadata = {
        "schema": MANIFEST_SCHEMA,
        "repository": REPOSITORY,
        "revision": REVISION,
        "llguidance_revision": output(
            "git", "-C", build_dir / "llguidance/source", "rev-parse", "HEAD"
        ),
        "llguidance_header": header_source,
        "cargo_version": output("cargo", "--version"),
        "target": target,
        "cmake_flags": flags,
        "cmake_version": output("cmake", "--version").splitlines()[0],
        "rustc_version": output("rustc", "--version"),
        "version": output(binary, "--version"),
        "options": options,
        "binary": name,
        "bytes": binary.stat().st_size,
        "sha256": digest,
    }
    directory = destination / target / REVISION
    directory.mkdir(parents=True, exist_ok=True)
    final = directory / digest
    if final.exists():
        with (final / name).open("rb") as stream:
            existing = hashlib.file_digest(stream, "sha256").hexdigest()
        if (
            existing != digest
            or json.loads((final / "manifest.json").read_text()) != metadata
        ):
            raise ValueError(f"existing build does not match its manifest: {final}")
    else:
        with tempfile.TemporaryDirectory(dir=directory) as stage:
            bundle = Path(stage) / "bundle"
            bundle.mkdir()
            shutil.copy2(binary, bundle / name)
            (bundle / "manifest.json").write_text(
                json.dumps(metadata, indent=2) + "\n", encoding="utf-8"
            )
            bundle.rename(final)
    return final


def main():
    parser = argparse.ArgumentParser(
        description="Build the pinned llama.cpp server and record its executable digest and supported options."
    )
    parser.add_argument("--out", type=Path, default=Path("output/engines/llama-server"))
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    args = parser.parse_args()
    if args.jobs <= 0:
        parser.error("--jobs must be positive")
    with tempfile.TemporaryDirectory(prefix="lattice-llama-") as work:
        print(build(Path(work), args.out.resolve(), args.jobs))


if __name__ == "__main__":
    try:
        main()
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
