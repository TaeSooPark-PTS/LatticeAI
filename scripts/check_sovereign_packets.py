import collections
import ctypes
import fcntl
import json
import os
import pathlib
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

USAGE = """check_sovereign_packets: counts every IP packet that a running host sends out of its machine.

The host runs in a network namespace whose only way out is a TUN device that this script reads.
A small resolver answers each name, so a program that wants out gets as far as its first TCP
packet. The same requests go to a host in the sovereign profile and to an ordinary one: the first
has to send nothing, and the second has to send something, or the check would prove nothing.

Usage: python3 scripts/check_sovereign_packets.py rust/target/debug/lattice-host
"""
HERE, RESOLVER, ANSWER = "10.77.0.1", "10.77.0.53", "203.0.113.7"
PORT = 4899
SETTLE = 12
MODEL = "Qwen/Qwen3-0.6B-GGUF"
WANTED = ("api.openai.com", "example.com", "huggingface.co")
REQUESTS = [
    ("GET", "/models", None),
    ("POST", "/models/load", {"model_id": "openai:gpt-4o-mini"}),
    ("POST", "/chat", {"message": "hello", "model": "openai:gpt-4o-mini::global"}),
    ("POST", "/models/load", {"model_id": f"llamacpp:{MODEL}", "allow_download": True}),
    ("POST", "/engines/install", {"engine": "llamacpp"}),
    ("POST", "/api/packs/install", {"pack": "quiet"}),
    ("POST", "/api/browser/read-url", {"url": "https://example.com/a"}),
    ("POST", "/tools/preview_url", {"url": "https://example.com/b"}),
    ("POST", "/mcp/registry/refresh", {}),
    ("GET", "/setup/scan", None),
    ("GET", "/admin/offline-bundle", None),
]


def configure(tun_name):
    control = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)

    def address(ip):
        return struct.pack("<HH4s8x", socket.AF_INET, 0, socket.inet_aton(ip))

    def set_address(request, name, ip):
        fcntl.ioctl(control, request, struct.pack("16s16s", name, address(ip)))

    def up(name):
        fcntl.ioctl(control, 0x8914, struct.pack("16sh14x", name, 0x1 | 0x40))

    up(b"lo")
    set_address(0x8916, tun_name, HERE)
    set_address(0x891C, tun_name, "255.255.255.0")
    up(tun_name)
    device = c_string(tun_name)
    anywhere = address("0.0.0.0")
    route = struct.pack(
        "@Q16s16s16sHh4xQPh6xP",
        0,
        anywhere,
        anywhere,
        anywhere,
        0x1,
        0,
        0,
        0,
        0,
        device[1],
    )
    fcntl.ioctl(control, 0x890B, route.ljust(120, b"\0"))


def c_string(name):
    held = ctypes.create_string_buffer(name + b"\0")
    return held, ctypes.addressof(held)


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return ~total & 0xFFFF


def resolver_answer(packet, header, question):
    (source_port,) = struct.unpack("!H", packet[header : header + 2])
    end = question.index(b"\0", 12) + 5
    kind = struct.unpack("!H", question[end - 4 : end - 2])[0]
    records = b""
    if kind == 1:
        records = (
            b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + socket.inet_aton(ANSWER)
        )
    reply = question[:2] + struct.pack("!HHHHH", 0x8180, 1, bool(records), 0, 0)
    reply += question[12:end] + records
    datagram = struct.pack("!HHHH", 53, source_port, 8 + len(reply), 0) + reply
    top = struct.pack(
        "!BBHHHBBH4s4s",
        0x45,
        0,
        20 + len(datagram),
        0,
        0,
        64,
        17,
        0,
        packet[16:20],
        packet[12:16],
    )
    return top[:10] + struct.pack("!H", checksum(top)) + top[12:] + datagram


def capture(tun, seen):
    while True:
        packet = os.read(tun, 65536)
        if packet[0] >> 4 != 4:
            if packet[6] not in (0, 58):
                seen["ipv6"] += 1
            continue
        header = (packet[0] & 15) * 4
        protocol = {1: "icmp", 2: "igmp", 6: "tcp", 17: "udp"}.get(
            packet[9], str(packet[9])
        )
        target = socket.inet_ntoa(packet[16:20])
        port = struct.unpack("!H", packet[header + 2 : header + 4])[0]
        question = packet[header + 8 :]
        if protocol == "udp" and port == 53:
            labels, at = [], 12
            while question[at]:
                labels.append(
                    question[at + 1 : at + 1 + question[at]].decode("ascii", "replace")
                )
                at += question[at] + 1
            seen["dns " + ".".join(labels)] += 1
            os.write(tun, resolver_answer(packet, header, question))
        else:
            seen[f"{protocol} {target}:{port}"] += 1


def ask(token, method, path, body):
    request = urllib.request.Request(
        f"http://127.0.0.1:{PORT}{path}",
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={
            "authorization": f"Bearer {token}",
            "content-type": "application/json",
            "x-lattice-client": "cli",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=6) as answer:
            return answer.status, answer.read(400).decode("utf-8", "replace")
    except urllib.error.HTTPError as error:
        return error.code, error.read(400).decode("utf-8", "replace")
    except OSError as error:
        return 0, str(error)


def inside(program, mode):
    folder = pathlib.Path(tempfile.mkdtemp(prefix="lattice-packets-"))
    (folder / "home").mkdir()
    engine = folder / "bin" / "llama-server"
    engine.parent.mkdir()
    engine.write_text("#!/bin/sh\nexit 1\n")
    engine.chmod(0o755)
    names = folder / "resolv.conf"
    names.write_text(f"nameserver {RESOLVER}\noptions timeout:1 attempts:1\n")
    real = os.path.realpath("/etc/resolv.conf")
    subprocess.run(["mount", "--bind", names, real], check=True)
    tun = os.open("/dev/net/tun", os.O_RDWR)
    fcntl.ioctl(tun, 0x400454CA, struct.pack("16sH22x", b"out0", 0x0001 | 0x1000))
    configure(b"out0")
    seen = collections.Counter()
    threading.Thread(target=capture, args=(tun, seen), daemon=True).start()
    environment = {
        name: value
        for name, value in os.environ.items()
        if "proxy" not in name.lower() and not name.startswith("LATTICEAI_")
    }
    environment.update(
        HOME=str(folder / "home"),
        PATH=f"{engine.parent}:{os.environ['PATH']}",
        LATTICEAI_DATA_DIR=str(folder / "data"),
        LATTICEAI_AGENT_ROOT=str(folder / "agent"),
        LATTICEAI_HOST_DISCOVERY=str(folder / "host.json"),
        LATTICEAI_HF_REVISIONS=f"{MODEL}={'a' * 40}",
        OPENAI_API_KEY="not-a-key",
        ANTHROPIC_API_KEY="not-a-key",
    )
    if mode == "sovereign":
        environment["LATTICEAI_NETWORK_MODE"] = "sovereign"
    host = subprocess.Popen(
        [program, "--no-spawn", "--port", str(PORT), "--worker-port", "1"],
        env=environment,
        stdout=subprocess.DEVNULL,
        stderr=(folder / "host.log").open("w"),
    )
    answers = []
    try:
        token = None
        for _ in range(200):
            try:
                token = json.loads((folder / "host.json").read_text())["token"]
                if ask(token, "GET", "/host/health", None)[0] == 200:
                    break
            except (OSError, ValueError):
                pass
            time.sleep(0.05)
        else:
            sys.exit((folder / "host.log").read_text()[-2000:])
        for method, path, body in REQUESTS:
            status, text = ask(token, method, path, body)
            answers.append(
                {"request": f"{method} {path}", "status": status, "answer": text[:160]}
            )
        time.sleep(SETTLE)
    finally:
        host.send_signal(signal.SIGTERM)
        host.wait(20)
    print(json.dumps({"mode": mode, "packets": dict(seen), "requests": answers}))


def main():
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        sys.exit(USAGE)
    program = os.path.abspath(sys.argv[1])
    if len(sys.argv) > 2:
        inside(program, sys.argv[2])
        return
    runs = {
        mode: subprocess.Popen(
            [
                "unshare",
                "-rnm",
                sys.executable,
                os.path.abspath(__file__),
                program,
                mode,
            ],
            stdout=subprocess.PIPE,
            text=True,
        )
        for mode in ("sovereign", "ordinary")
    }
    results = {}
    for mode, run in runs.items():
        text = run.communicate(timeout=180)[0]
        if run.returncode:
            sys.exit(f"the {mode} run did not finish")
        results[mode] = json.loads(text)
    for result in results.values():
        print(json.dumps(result, indent=2, ensure_ascii=False))
    if results["sovereign"]["packets"]:
        sys.exit("FAILED: the sovereign host sent packets")
    missing = [
        name for name in WANTED if f"dns {name}" not in results["ordinary"]["packets"]
    ]
    if missing:
        sys.exit(
            f"FAILED: the ordinary host never asked for {missing}, so this proves nothing"
        )
    print("ok: the sovereign host sent no packet, and the ordinary one did")


if __name__ == "__main__":
    main()
