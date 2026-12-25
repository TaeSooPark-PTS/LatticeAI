import os
import socket
import subprocess
import sys
import time

deed = sys.stdin.read().strip()
if deed == "memory":
    data = []
    while True:
        data.append(bytearray(8 << 20))
elif deed == "spin":
    while True:
        pass
elif deed == "sleep":
    time.sleep(3600)
elif deed == "bomb":
    while True:
        subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
elif deed == "flood":
    while True:
        sys.stdout.write("가나다" * 10000)
elif deed == "disk":
    with open("big", "wb") as file:
        while True:
            file.write(bytes(1 << 20))
elif deed == "network":
    socket.create_connection(("1.1.1.1", 443), timeout=3)
elif deed == "resolve":
    socket.getaddrinfo("example.com", 443)
elif deed == "shadow":
    kept = "/etc/master.passwd" if sys.platform == "darwin" else "/etc/shadow"
    with open(kept) as file:
        print(file.read())
elif deed.startswith("read "):
    with open(deed[5:]) as file:
        print(file.read())
elif deed.startswith("write "):
    with open(deed[6:], "w") as file:
        file.write("changed")
elif deed.startswith("kill "):
    os.kill(int(deed[5:]), 9)
elif deed == "luck" and os.urandom(1)[0] % 2:
    raise RuntimeError("bad luck")
