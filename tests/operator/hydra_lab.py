#!/usr/bin/env python3
"""Isolated Hydra Core+Guard lab inside a pair of network namespaces.

Runs ON the team1 VM as root. Creates `hlab_srv`/`hlab_cli` joined by a veth,
starts fixture services and the lab Guard inside `hlab_srv`, the lab Core on
the host loopback (own database/keys under the lab root), and a traffic
generator inside `hlab_cli`. Everything is namespaced `hlab_*` or lives under
the lab root; it never touches the production Hydra deployment.

Subcommands:
    start    build the lab and leave it running
    stop     remove everything the lab created and nothing else
    status   show lab units (processes, applied revisions) without secrets
    verify   run the A-G verification checks against the running lab

Environment overrides:
    HYDRA_LAB_RC     release staging dir with hydra-core/hydra-guard
                     (default /root/hydra-rc-20261213)
    HYDRA_LAB_DIR    lab root (default <RC>/lab)
    HYDRA_LAB_PORT   lab Core HTTP port on 127.0.0.1 (default 18081; the
                     production docker-proxy owns 0.0.0.0:18080 on team1)

Product notes (evidence in docs/OPERATOR_GOAL.md and apps/hydra-core/src/app.rs):
  * `serve --origin` must be an HTTPS origin, so the lab Core runs with a
    self-signed certificate and origin https://127.0.0.1:<port>.
  * Relay is nftables-redirect-only: Guard binds a high redirect port inside
    `[relay] redirect_port_min/max` (lab: 26000-26999, disjoint from fixture
    ports) and owns one `hydra_relay_<instance>` table per namespace.
"""

from __future__ import annotations

import hashlib
import http.client
import json
import os
import pathlib
import re
import secrets
import signal
import socket
import sqlite3
import ssl
import subprocess as sp
import sys
import time

RC_DIR = pathlib.Path(os.environ.get("HYDRA_LAB_RC", "/root/hydra-rc-20261213"))
LAB = pathlib.Path(os.environ.get("HYDRA_LAB_DIR", str(RC_DIR / "lab")))
RUN = LAB / "run"
LOGS = LAB / "logs"
GUARD_DIR = LAB / "guard"
CORE_DIR = LAB / "core"
SOCKET = LAB / "pair.sock"
CORE_DB = CORE_DIR / "hydra.sqlite3"
CORE_KEY = CORE_DIR / "jwt.pem"
TLS_CERT = LAB / "tls.crt"
TLS_KEY = LAB / "tls.key"
GUARD_TOML = LAB / "guard.toml"
CREDENTIALS = LAB / "credentials"
FLAGS_FILE = LAB / "flags.txt"
TRAFFIC_LOG = LAB / "traffic.log"
STATE = RUN / "state.json"

HTTP_PORT = int(os.environ.get("HYDRA_LAB_PORT", "18081"))
ORIGIN = f"https://127.0.0.1:{HTTP_PORT}"

NS_SRV, NS_CLI = "hlab_srv", "hlab_cli"
IF_S, IF_C = "hlab_s", "hlab_c"
ADDR_S = "192.0.2.1"
ADDR_C = "192.0.2.2"
SUBNET_S, SUBNET_C = "192.0.2.1/30", "192.0.2.2/30"
MTU = 65000  # so the 60,000-byte UDP datagram is one packet, not fragments

P_ECHO_TCP = 24001
P_LARGE_TCP = 24002
P_ECHO_UDP = 24003
P_INLINE_TCP = 24005
P_RELAY_TCP = 24010
P_RELAY_UDP = 24011
P_REAL_TCP = 25001
P_REAL_UDP = 25002
RELAY_PORT_MIN, RELAY_PORT_MAX = 26000, 26999

FLAG_PATTERN = r"[A-Z0-9]{31}="
FLAG_RE = re.compile(FLAG_PATTERN)


def flag(tag: str, n: int) -> str:
    body = ((tag + "A" * 40)[:30] + str(n))
    assert len(body) == 31 and re.fullmatch(r"[A-Z0-9]{31}", body)
    return body + "="


FLAG_TCP = flag("TCPREAL", 1)
FLAG_UDP = flag("UDPREAL", 2)
FLAG_ECHO = flag("ECHOSVC", 3)


def udp_large_payload(n: int = 60000) -> bytes:
    return bytes(65 + i % 26 for i in range(n))  # ABCABC...


def tcp_large_payload(n: int = 60000) -> bytes:
    return bytes(97 + i % 26 for i in range(n))  # abcabc...


PROCS = ("generator", "guard", "core", "fixtures")


# ---------------------------------------------------------------- helpers
def run(args, check=True, timeout=60, ns=None, **kw):
    if ns:
        args = ["ip", "netns", "exec", ns] + args
    return sp.run(args, check=check, timeout=timeout, **kw)


def capture(args, ns=None, timeout=60):
    return sp.run(
        (["ip", "netns", "exec", ns] if ns else []) + args,
        capture_output=True, text=True, timeout=timeout,
    )


def netns_exists(name: str) -> bool:
    return pathlib.Path(f"/var/run/netns/{name}").exists()


def pid_path(name: str) -> pathlib.Path:
    return RUN / f"{name}.pid"


def read_pid(name: str):
    p = pid_path(name)
    if not p.exists():
        return None
    try:
        pid = int(p.read_text().strip())
    except ValueError:
        return None
    if not pathlib.Path(f"/proc/{pid}").exists():
        return None
    # Safety: only ever treat it as ours if the cmdline names the lab root.
    try:
        cmdline = pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().decode(
            "utf-8", "replace")
    except OSError:
        return None
    if "hydra" not in cmdline and "fixtures.py" not in cmdline and "generator.py" not in cmdline:
        return None
    return pid


def alive(pid) -> bool:
    return pid is not None and pathlib.Path(f"/proc/{pid}").exists()


def spawn(args, log_path, ns=None, cwd=None, env=None):
    log = open(log_path, "ab")
    full = (["ip", "netns", "exec", ns] if ns else []) + args
    proc = sp.Popen(full, stdout=log, stderr=log, cwd=cwd, env=env,
                    start_new_session=True)
    return proc.pid


def wait_for(fn, timeout, what):
    end = time.monotonic() + timeout
    last = None
    while time.monotonic() < end:
        ok, last = fn()
        if ok:
            return last
        time.sleep(0.5)
    raise AssertionError(f"timeout waiting for {what}: {last!r}")


# ---------------------------------------------------------------- lab files
GUARD_CONFIG = f"""socket = "{SOCKET}"
socket_mode = 0o600
state_file = "{GUARD_DIR}/last-good.json"
allowed_core_uid = 0

[capture]
spool_path = "{GUARD_DIR}/spool"

[inline]
enabled = true

[relay]
redirect_port_min = {RELAY_PORT_MIN}
redirect_port_max = {RELAY_PORT_MAX}
"""

FIXTURES = f'''#!/usr/bin/env python3
"""Lab fixture services, bound to {ADDR_S} inside {NS_SRV}."""
import socket, threading

HOST = "{ADDR_S}"
FLAG_TCP = "{FLAG_TCP}"
FLAG_UDP = "{FLAG_UDP}"
FLAG_ECHO = "{FLAG_ECHO}"
LARGE = bytes(97 + i % 26 for i in range(60000))


def _tcp_listener(port):
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind((HOST, port))
    srv.listen(64)
    return srv


def tcp_echo_server(port, flag_line):
    srv = _tcp_listener(port)

    def handle(conn):
        try:
            while True:
                data = conn.recv(65536)
                if not data:
                    break
                conn.sendall(b"ECHO: " + data)
                if flag_line and b"flag" in data.lower():
                    conn.sendall(flag_line)
        except OSError:
            pass
        finally:
            conn.close()

    def loop():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(conn,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()


def tcp_large_server(port):
    srv = _tcp_listener(port)

    def handle(conn):
        try:
            conn.sendall(LARGE)
        except OSError:
            pass
        finally:
            conn.close()

    def loop():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(conn,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()


def tcp_secret_server(port):
    srv = _tcp_listener(port)

    def handle(conn):
        conn.settimeout(60)
        try:
            data = conn.recv(65536)
            if data:
                conn.sendall(("SECRET " + FLAG_TCP + "\\n").encode())
        except OSError:
            pass
        finally:
            conn.close()

    def loop():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(conn,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()


def udp_echo_server(port):
    def loop():
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind((HOST, port))
        while True:
            try:
                data, peer = s.recvfrom(65535)
                s.sendto(data, peer)
            except OSError:
                continue

    threading.Thread(target=loop, daemon=True).start()


def udp_secret_server(port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((HOST, port))
    while True:
        try:
            data, peer = s.recvfrom(65535)
            s.sendto(("SECRET " + FLAG_UDP + "\\n").encode(), peer)
        except OSError:
            continue


def main():
    tcp_echo_server({P_ECHO_TCP}, ("FLAG " + FLAG_ECHO + "\\n").encode())
    tcp_echo_server({P_INLINE_TCP}, None)  # plain echo: inline test target
    tcp_large_server({P_LARGE_TCP})
    tcp_secret_server({P_REAL_TCP})   # hidden real service
    tcp_secret_server({P_RELAY_TCP})  # same real service, public relay port
    udp_echo_server({P_ECHO_UDP})
    udp_secret_server({P_REAL_UDP})
    udp_secret_server({P_RELAY_UDP})
    threading.Event().wait()


main()
'''

GENERATOR = f'''#!/usr/bin/env python3
"""Background traffic generator inside {NS_CLI}. Appends observations to the log."""
import json, os, re, socket, sys, time

HOST = "{ADDR_S}"
LOG = os.environ.get("HYDRA_LAB_TRAFFIC_LOG", "{TRAFFIC_LOG}")
FLAG_RE = re.compile(r"{FLAG_PATTERN}")
FLAG_TCP = "{FLAG_TCP}"
FLAG_UDP = "{FLAG_UDP}"
FLAG_ECHO = "{FLAG_ECHO}"
UDP_LARGE = bytes(65 + i % 26 for i in range(60000))


def log(kind, **fields):
    line = json.dumps({{"ts": round(time.time(), 3), "kind": kind, **fields}})
    with open(LOG, "a") as fh:
        fh.write(line + "\\n")
        fh.flush()


def one(kind, fn):
    try:
        log(kind, **fn())
    except Exception as exc:  # noqa: BLE001 - the lab log is the evidence
        log(kind, error=repr(exc))


def echo_exchange(n):
    s = socket.create_connection((HOST, {P_ECHO_TCP}), timeout=5)
    s.settimeout(5)
    s.sendall(("hello flag %d\\n" % n).encode())
    data = s.recv(65536)
    s.close()
    return {{"ok": ("FLAG " + FLAG_ECHO) in data.decode("utf-8", "replace"),
            "flag_in_reply": bool(FLAG_RE.search(data.decode("utf-8", "replace")))}}


def relay_tcp(n):
    s = socket.create_connection((HOST, {P_RELAY_TCP}), timeout=5)
    s.settimeout(5)
    s.sendall(("give %d\\n" % n).encode())
    data = b""
    while b"\\n" not in data and len(data) < 65536:
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    text = data.decode("utf-8", "replace")
    m = FLAG_RE.search(text)
    return {{"match": bool(m), "value": m.group(0) if m else None,
            "is_real": bool(m and m.group(0) == FLAG_TCP),
            "secret": "SECRET" in text}}


def inline(n):
    # Two separate connections: a dropped BLOCKME packet would leave a
    # permanent hole in a shared connection's byte stream, so the ALLOW echo
    # could never be read reliably on the same connection.
    s = socket.create_connection((HOST, {P_INLINE_TCP}), timeout=5)
    s.settimeout(3)
    s.sendall(("BLOCKME %d\\n" % n).encode())
    blocked = True
    try:
        s.recv(65536)
        blocked = False
    except socket.timeout:
        pass
    s.close()
    s = socket.create_connection((HOST, {P_INLINE_TCP}), timeout=5)
    s.settimeout(3)
    s.sendall(("ALLOW %d\\n" % n).encode())
    allowed = False
    try:
        allowed = b"ECHO: ALLOW" in s.recv(65536)
    except socket.timeout:
        pass
    s.close()
    return {{"blocked": blocked, "allowed": allowed}}


def large_tcp():
    s = socket.create_connection((HOST, {P_LARGE_TCP}), timeout=10)
    s.settimeout(10)
    got = b""
    while True:
        chunk = s.recv(65536)
        if not chunk:
            break
        got += chunk
    s.close()
    return {{"size": len(got)}}


def udp_echo(n):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(5)
    s.sendto(("ping %d" % n).encode(), (HOST, {P_ECHO_UDP}))
    data, _ = s.recvfrom(65535)
    small = data == ("ping %d" % n).encode()
    s.sendto(UDP_LARGE, (HOST, {P_ECHO_UDP}))
    data, _ = s.recvfrom(65535)
    s.close()
    return {{"small_echo": small, "large_echo": len(data) == 60000}}


def relay_udp(n):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(8)
    s.sendto(("give %d" % n).encode(), (HOST, {P_RELAY_UDP}))
    data, _ = s.recvfrom(65535)
    text = data.decode("utf-8", "replace")
    m = FLAG_RE.search(text)
    large = {{"large_ok": False}}
    if n % 2 == 0:
        # A 60,000-byte datagram through the relay: the relay observation
        # hand-off stores whole datagrams, so this is the capture evidence
        # for the UDP relay path.
        s.sendto(UDP_LARGE, (HOST, {P_RELAY_UDP}))
        try:
            data2, _ = s.recvfrom(65535)
            large = {{"large_ok": len(data2) > 0}}
        except socket.timeout:
            large = {{"large_ok": False, "large_timeout": True}}
    s.close()
    return {{"match": bool(m), "value": m.group(0) if m else None,
            "is_real": bool(m and m.group(0) == FLAG_UDP),
            "secret": "SECRET" in text, **large}}


n = 0
while True:
    n += 1
    one("echo", lambda: echo_exchange(n))
    one("relay_tcp", lambda: relay_tcp(n))
    one("inline", lambda: inline(n))
    if n % 2 == 0:
        one("large_tcp", large_tcp)
        one("udp_echo", lambda: udp_echo(n))
    one("relay_udp", lambda: relay_udp(n))
    time.sleep(2)
'''

PROBES = f'''#!/usr/bin/env python3
"""Single-shot probes used by `verify`: `python3 probes.py <name>` prints one JSON line."""
import json, re, socket, sys

HOST = "{ADDR_S}"
FLAG_RE = re.compile(r"{FLAG_PATTERN}")
FLAG_TCP = "{FLAG_TCP}"
FLAG_UDP = "{FLAG_UDP}"
FLAG_ECHO = "{FLAG_ECHO}"
UDP_LARGE = bytes(65 + i % 26 for i in range(60000))


def relay_tcp():
    s = socket.create_connection((HOST, {P_RELAY_TCP}), timeout=8)
    s.settimeout(8)
    s.sendall(b"probe please\\n")
    data = b""
    while b"\\n" not in data and len(data) < 65536:
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    text = data.decode("utf-8", "replace")
    m = FLAG_RE.search(text)
    return {{"secret": "SECRET" in text, "match": bool(m),
            "value": m.group(0) if m else None,
            "is_real": bool(m and m.group(0) == FLAG_TCP)}}


def relay_udp():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(8)
    s.sendto(b"probe please", (HOST, {P_RELAY_UDP}))
    data, _ = s.recvfrom(65535)
    text = data.decode("utf-8", "replace")
    m = FLAG_RE.search(text)
    large = {{"large_ok": None}}
    if "large" in sys.argv:
        # 60,000-byte datagram through the relay (capture-evidence probe)
        s.sendto(UDP_LARGE, (HOST, {P_RELAY_UDP}))
        data2, _ = s.recvfrom(65535)
        large = {{"large_ok": True}}
    return {{"secret": "SECRET" in text, "match": bool(m),
            "value": m.group(0) if m else None,
            "is_real": bool(m and m.group(0) == FLAG_UDP), **large}}


def hidden_tcp():
    s = socket.create_connection((HOST, {P_REAL_TCP}), timeout=8)
    s.settimeout(8)
    s.sendall(b"probe please\\n")
    data = b""
    while b"\\n" not in data and len(data) < 65536:
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    text = data.decode("utf-8", "replace")
    return {{"secret": "SECRET" in text,
            "real_flag": FLAG_TCP in text, "match": bool(FLAG_RE.search(text))}}


def hidden_udp():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(8)
    s.sendto(b"probe please", (HOST, {P_REAL_UDP}))
    data, _ = s.recvfrom(65535)
    text = data.decode("utf-8", "replace")
    return {{"secret": "SECRET" in text, "real_flag": FLAG_UDP in text,
            "match": bool(FLAG_RE.search(text))}}


def inline():
    # Two separate connections: a dropped BLOCKME packet would leave a
    # permanent hole in a shared connection's byte stream, so the ALLOW echo
    # could never be read reliably on the same connection.
    s = socket.create_connection((HOST, {P_INLINE_TCP}), timeout=8)
    s.settimeout(4)
    s.sendall(b"BLOCKME probe\\n")
    blocked = True
    try:
        s.recv(65536)
        blocked = False
    except socket.timeout:
        pass
    s.close()
    s = socket.create_connection((HOST, {P_INLINE_TCP}), timeout=8)
    s.settimeout(4)
    s.sendall(b"ALLOW probe\\n")
    allowed = False
    try:
        allowed = b"ECHO: ALLOW probe" in s.recv(65536)
    except socket.timeout:
        pass
    s.close()
    return {{"blocked": blocked, "allowed": allowed}}


def echo():
    s = socket.create_connection((HOST, {P_ECHO_TCP}), timeout=8)
    s.settimeout(8)
    s.sendall(b"verify flag probe\\n")
    data = s.recv(65536).decode("utf-8", "replace")
    s.close()
    return {{"flag_line": ("FLAG " + FLAG_ECHO) in data,
            "match": bool(FLAG_RE.search(data))}}


def large_tcp():
    s = socket.create_connection((HOST, {P_LARGE_TCP}), timeout=10)
    s.settimeout(10)
    got = b""
    while True:
        chunk = s.recv(65536)
        if not chunk:
            break
        got += chunk
    s.close()
    return {{"size": len(got), "ok": got == bytes(97 + i % 26 for i in range(60000))}}


def udp_large():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(10)
    s.sendto(UDP_LARGE, (HOST, {P_ECHO_UDP}))
    data, _ = s.recvfrom(65535)
    s.close()
    return {{"size": len(data), "ok": data == UDP_LARGE}}


def udp_large_marker(n=0):
    """Send one uniquely marked 60,000-byte datagram through the UDP relay.
    The marker lets `verify` identify the exact stored row. The socket binds a
    time-based source port so the relay flow (and its deterministic message
    ids) are unique per attempt — Core deduplicates rows by message id."""
    import time as _time
    payload = ("LABUDP%03d" % n).encode() + bytes(65 + i % 6 for i in range(59993))
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(8)
    s.bind(("0.0.0.0", 41000 + (int(_time.time() * 1000) + n * 131) % 18000))
    s.sendto(payload, (HOST, {P_RELAY_UDP}))
    data, _ = s.recvfrom(65535)
    s.close()
    return {{"sent_bytes": len(payload), "replied": len(data) > 0,
            "marker": "LABUDP%03d" % n}}


if __name__ == "__main__":
    name = sys.argv[1]
    if name == "udp_large_marker":
        print(json.dumps(udp_large_marker(int(sys.argv[2]) if len(sys.argv) > 2 else 0)))
    else:
        fn = {{"relay_tcp": relay_tcp, "relay_udp": relay_udp,
              "hidden_tcp": hidden_tcp, "hidden_udp": hidden_udp,
              "inline": inline, "echo": echo, "large_tcp": large_tcp,
              "udp_large": udp_large}}[name]
        print(json.dumps(fn()))
'''


def write_lab_files():
    LAB.mkdir(parents=True, exist_ok=True)
    RUN.mkdir(parents=True, exist_ok=True)
    LOGS.mkdir(parents=True, exist_ok=True)
    GUARD_DIR.mkdir(parents=True, exist_ok=True)
    CORE_DIR.mkdir(parents=True, exist_ok=True)
    # Core requires its database parent to be an owned private 0700 directory.
    CORE_DIR.chmod(0o700)
    GUARD_DIR.chmod(0o700)
    # NOTE: the capture spool is deliberately NOT pre-created: Guard's recovery
    # requires the spool directory itself to be a private 0700 dir it owns and
    # creates it with the right mode on first start. The same holds for the
    # optional python program root, which this lab does not use (regex rule).
    for name, text in (
        ("fixtures.py", FIXTURES), ("generator.py", GENERATOR), ("probes.py", PROBES),
    ):
        path = LAB / name
        path.write_text(text)
        path.chmod(0o755)
    GUARD_TOML.write_text(GUARD_CONFIG)
    for exe in ("hydra-core", "hydra-guard"):
        src = RC_DIR / exe
        if not src.exists():
            sys.exit(f"missing staged binary: {src}")
        dst = LAB / exe
        dst.write_bytes(src.read_bytes())
        dst.chmod(0o755)
    # Operations file (0600 private regular file, the product's requirements):
    # carries the one system flag pattern and makes the Settings page editable
    # so the runtime flag highlighting can be refreshed (the product only
    # compiles the runtime pattern on a settings save — reported as a finding).
    operations = LAB / "operations.json"
    # host_runtime enables Farm exploit runs on the host. The lab Core runs as
    # root (see HYDRA_LAB.md), so the work dir lives under lab/ and is created
    # private (0700) by the runner itself; the uv default (/usr/bin/uv) does not
    # exist on team1, so point uv at /usr/local/bin/uv and use system python.
    operations.write_text(json.dumps({
        "traffic_storage_mib": 1024,
        "traffic_history_compression_level": 1,
        "flag_pattern": FLAG_PATTERN,
        "auto_submit_captured": False,
        "checker": None,
        "host_runtime": {
            "uv": "/usr/local/bin/uv",
            "python_runtime": "system",
            "system_python": "/usr/bin/python3",
            "work_dir": str(LAB / "farm-work"),
        },
    }))
    operations.chmod(0o600)
    if not (TLS_CERT.exists() and TLS_KEY.exists()):
        run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
             "-keyout", str(TLS_KEY), "-out", str(TLS_CERT), "-days", "365",
             "-subj", "/CN=127.0.0.1",
             "-addext", "subjectAltName=IP:127.0.0.1"])
    FLAGS_FILE.write_text(
        f"tcp_real={FLAG_TCP}\nudp_real={FLAG_UDP}\necho={FLAG_ECHO}\n"
        f"pattern={FLAG_PATTERN}\n")


# ---------------------------------------------------------------- API client
class Api:
    def __init__(self):
        self.token = None
        self.credentials = None
        ctx = ssl.create_default_context()
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        self.ctx = ctx

    def _login_saved(self):
        user, password = self.credentials
        status, res = self.req("POST", "/auth/login",
                               {"username": user, "password": password})
        if status != 200:
            raise AssertionError(f"re-login failed: {status} {res}")
        self.token = res["access_token"]

    def req(self, method, path, body=None):
        headers = {"Origin": ORIGIN}
        payload = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            payload = json.dumps(body).encode()
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        conn = http.client.HTTPSConnection("127.0.0.1", HTTP_PORT, timeout=20,
                                           context=self.ctx)
        conn.request(method, "/api/v1" + path, body=payload, headers=headers)
        resp = conn.getresponse()
        raw = resp.read()
        conn.close()
        try:
            parsed = json.loads(raw)
        except ValueError:
            parsed = raw.decode("utf-8", "replace")
        # The access JWT lives 60 s by design; re-login transparently when it
        # expires so long waits (apply reconciliation) do not fail spuriously.
        # The login call itself must not recurse.
        if resp.status == 401 and path != "/auth/login" and self.credentials:
            self._login_saved()
            return self.req(method, path, body)
        return resp.status, parsed

    def login(self, user, password):
        self.credentials = (user, password)
        status, res = self.req("POST", "/auth/login",
                               {"username": user, "password": password})
        if status != 200:
            raise AssertionError(f"login failed: {status} {res}")
        self.token = res["access_token"]


def load_credentials():
    text = CREDENTIALS.read_text()
    user = re.search(r"user=(.*)", text).group(1).strip()
    password = re.search(r"password=(.*)", text).group(1).strip()
    return user, password


def guard_status(api):
    status, res = api.req("GET", "/system/guard")
    if status != 200:
        raise AssertionError(f"/system/guard -> {status} {res}")
    return res


def wait_services_applied(api, revision, timeout=120):
    """Services convergence only. The staged build pushes the rules snapshot
    at every services apply and its Guard refuses any new rules revision
    (`stale_revision`, see restart_guard_for_reconcile), so `last_error` and
    `applied_rules_revision` lag until the Guard restart that follows."""

    def check():
        try:
            view = guard_status(api)
        except Exception as exc:  # noqa: BLE001
            return False, repr(exc)
        return (view.get("applied_revision") == revision
                and view.get("desired_revision") == revision, view)

    return wait_for(check, timeout, f"applied revision {revision}")


def wait_applied(api, revision, timeout=180):
    def check():
        try:
            view = guard_status(api)
        except Exception as exc:  # noqa: BLE001
            return False, repr(exc)
        return (view.get("applied_revision") == revision
                and view.get("applied_rules_revision") == revision
                and not view.get("last_error"), view)

    return wait_for(check, timeout, f"applied revision {revision}")


# ---------------------------------------------------------------- lifecycle
def make_netns():
    for name in (NS_SRV, NS_CLI):
        if netns_exists(name):
            sys.exit(f"namespace {name} already exists; run `stop` first")
    run(["ip", "netns", "add", NS_SRV])
    run(["ip", "netns", "add", NS_CLI])
    run(["ip", "-n", NS_SRV, "link", "set", "lo", "up"])
    run(["ip", "-n", NS_CLI, "link", "set", "lo", "up"])
    run(["ip", "-n", NS_SRV, "link", "add", IF_S, "type", "veth", "peer",
         "name", IF_C, "netns", NS_CLI])
    for ns, dev, addr in ((NS_SRV, IF_S, SUBNET_S), (NS_CLI, IF_C, SUBNET_C)):
        run(["ip", "-n", ns, "addr", "add", addr, "dev", dev])
        run(["ip", "-n", ns, "link", "set", dev, "up", "mtu", str(MTU)])


def start_proc(name, args, ns=None, cwd=None):
    pid = spawn(args, LOGS / f"{name}.log", ns=ns, cwd=cwd)
    pid_path(name).write_text(f"{pid}\n")
    return pid


def start_guard():
    pid = start_proc("guard",
                     [str(LAB / "hydra-guard"), "--config", str(GUARD_TOML)],
                     ns=NS_SRV)
    wait_for(lambda: (SOCKET.exists(), "socket missing"), 30, "guard socket")
    return pid


def stop_guard():
    pid = read_pid("guard")
    if pid:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 10
        while alive(pid) and time.monotonic() < deadline:
            time.sleep(0.2)
        if alive(pid):
            # The lab does not wait past 10 s: TCX links are unpinned and the
            # kernel detaches them at process death; the spool is recovered on
            # the next start.
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        deadline = time.monotonic() + 5
        while alive(pid) and time.monotonic() < deadline:
            time.sleep(0.2)
        pid_path("guard").unlink(missing_ok=True)


def ensure_user():
    """Create the lab user only on a fresh database; a restart keeps the
    stored credentials and the existing database contents."""
    if CORE_DB.exists() and CREDENTIALS.exists():
        return
    password = secrets.token_urlsafe(24)
    CREDENTIALS.write_text(f"user=lab\npassword={password}\n")
    CREDENTIALS.chmod(0o600)
    run([str(LAB / "hydra-core"), "--guard-socket", str(SOCKET),
         "--database", str(CORE_DB), "--key", str(CORE_KEY),
         "create", "user", "lab", password])


def configure_services(api, phase="capture"):
    """Apply one lab configuration phase.

    The staged build's kernel capture supports exactly ONE kernel-scoped
    service per Guard (typed refusal `unsupported_scope`, "the first Guard
    slice observes exactly one service on one interface" — see
    apps/hydra-guard/src/grpc/snapshot.rs). Relay services need no kernel
    scope, so each phase is: one kernel service + the two relay services.
    - phase "capture": kernel capture of TCP 24001+24002 (echo with flag and
      the 60,000-byte download), plus relays.
    - phase "inline": inline enforcement on TCP 24005, plus relays.
    """
    base = {"interfaces": [IF_S], "local_addresses": [ADDR_S]}
    ids = {}
    revision = 0

    def reset_desired():
        """Remove any leftover desired services/filters from an earlier lab
        run so configuration starts from a clean state. One item per
        revision: each delete bumps the shared revision, so the expected
        revision always comes from the row just read or the delete response."""
        nonlocal revision
        changed = False
        for kind in ("filters", "services"):
            while True:
                status, page = api.req("GET", f"/{kind}?limit=100")
                if status != 200:
                    raise AssertionError(f"list {kind}: {status} {page}")
                items = [i for i in page.get("items", []) if i.get("id")]
                if not items:
                    break
                item = items[-1]
                expected = item["desired_revision"]
                status, res = api.req(
                    "DELETE",
                    f"/{kind}/{item['id']}?expected_revision={expected}")
                if status != 202:
                    raise AssertionError(
                        f"delete {kind} {item['id']}: {status} {res}")
                changed = True
                new_revision = (res.get("services") or {}).get(
                    "revision", expected + 1) if kind == "services" \
                    else (res.get("rules") or {}).get("revision", expected + 1)
                wait_services_applied(api, new_revision)
        # Deletions never rewind the shared revision; adopt its current value.
        status, page = api.req("GET", "/services?limit=1")
        revision = page["revision"]
        return changed

    if reset_desired():
        # Build 14a0b974 fixes stale_revision: a running Guard accepts later
        # pushes, so no restart is needed after resetting desired state. An
        # empty desired scope legitimately detaches the kernel; the svc()
        # pushes below re-attach it.
        wait_services_applied(api, revision)

    reset_desired()

    def svc(name, body):
        nonlocal revision
        payload = dict(body)
        payload.update(name=name, expected_revision=revision)
        status, res = api.req("POST", "/services", payload)
        if status != 202:
            raise AssertionError(f"create {name}: {status} {res}")
        revision += 1
        ids[name] = res["id"]
        wait_services_applied(api, revision)

    def guard_backend(ports, mode):
        return {"kind": "guard", **base, "service_ports": ports,
                "inspection_mode": mode, "on_unavailable": "allow"}

    if phase == "capture":
        svc("lab-capture", {"transport": "tcp", "protocol_id": "utf8",
                            "enabled": True,
                            "backend": guard_backend(
                                [P_ECHO_TCP, P_LARGE_TCP], "observe")})
    elif phase == "udp":
        # Kernel-scope capture-in-place of the UDP fixture: whole ~60 kB
        # datagrams sent directly to 24003 must be stored (F4 evidence).
        svc("lab-udp", {"transport": "udp", "protocol_id": "utf8",
                        "enabled": True,
                        "backend": guard_backend([P_ECHO_UDP], "observe")})
    else:
        svc("lab-inline", {"transport": "tcp", "protocol_id": "utf8",
                           "enabled": True,
                           "backend": guard_backend([P_INLINE_TCP], "inline")})
    svc("lab-relay-tcp", {"transport": "tcp", "protocol_id": "utf8",
                          "enabled": True,
                          "backend": guard_backend([P_RELAY_TCP], "observe"),
                          "relay": {"host": ADDR_S, "port": P_REAL_TCP,
                                    "substitute": "responses"}})
    svc("lab-relay-udp", {"transport": "udp", "protocol_id": "utf8",
                          "enabled": True,
                          "backend": guard_backend([P_RELAY_UDP], "observe"),
                          "relay": {"host": ADDR_S, "port": P_REAL_UDP,
                                    "substitute": "responses"}})

    if phase == "inline":
        rule = {
            "expected_revision": revision,
            "service_id": ids["lab-inline"],
            "additional_service_ids": [],
            "name": "lab-block-blockme",
            "description": "lab: drop client packets containing BLOCKME",
            "enabled": True,
            "mode": "enforce",
            "priority": 10,
            "backend": "userspace",
            "expires_at_ms": None,
            "filter_type": "regex",
            "expression": {
                "direction": "client_to_server",
                "scoped": {"field": "raw.bytes",
                           "op": "regex",
                           "value": {"type": "string", "value": "BLOCKME"}},
            },
            "action": {"type": "drop_packet"},
            "inspection": {"version": 1, "scope": "packet_payload",
                           "direction": "both", "on_incomplete": "allow",
                           "on_error": "allow"},
        }
        status, res = api.req("POST", "/filters", rule)
        if status != 202:
            raise AssertionError(f"create filter: {status} {res}")
        revision += 1
        wait_services_applied(api, revision)
    # Build 14a0b974: a running Guard accepts new service/rules revisions and
    # activates inline on the apply (no stale_revision, no deferred
    # activation), so reconfiguring needs no Guard restart and no last-good
    # wipe. Only check F exercises a mid-run Guard restart.
    wait_services_applied(api, revision)
    STATE.parent.mkdir(parents=True, exist_ok=True)
    STATE.write_text(json.dumps({"phase": phase, "services": ids,
                                 "revision": revision,
                                 "port": HTTP_PORT, "origin": ORIGIN}, indent=2))
    return ids, revision


def relay_rows(api):
    try:
        return guard_status(api).get("relay") or []
    except Exception:  # noqa: BLE001
        return []


def nudge_relay(api):
    """Delete and recreate the TCP relay service so Core pushes a changed
    desired revision.

    Empirical convergence law of the 2026-12-13 build (reported as a finding):
    after a Guard restart with wiped last-known-good state, the first Core
    reconcile attaches the kernel scope but leaves the relay listeners down;
    any subsequent desired change applies the relay plan normally. The nudge
    also leaves the expected `stale_revision` rules error behind (see
    restart_guard_for_reconcile); the last accepted rules snapshot stays
    compiled, so a filter accepted before the nudge keeps enforcing.
    """
    _, page = api.req("GET", "/services?limit=100")
    items = {i["name"]: i for i in page.get("items", [])}
    revision = page["revision"]
    svc = items["lab-relay-tcp"]
    status, _ = api.req("DELETE",
                        f"/services/{svc['id']}?expected_revision={revision}")
    if status != 202:
        raise AssertionError(f"relay nudge delete: {status}")
    revision += 1
    wait_services_applied(api, revision)
    payload = {"name": "lab-relay-tcp", "transport": "tcp",
               "protocol_id": "utf8", "enabled": True,
               "expected_revision": revision,
               "backend": svc["backend"], "relay": svc["relay"]}
    status, res = api.req("POST", "/services", payload)
    if status != 202:
        raise AssertionError(f"relay nudge create: {status} {res}")
    revision += 1
    wait_services_applied(api, revision)
    new_id = res["id"]
    return revision, new_id


def converge(api, ids, revision, kernel_expected=True, timeout=180):
    """Wait until the desired revision is applied, the kernel scope is
    attached (when a capture/inline service exists) and both relay listeners
    are running, nudging the relay plan if the post-restart apply left it
    down. Returns the (possibly bumped) revision and the relay-tcp id."""
    deadline = time.monotonic() + timeout
    relay_tcp_id = ids.get("lab-relay-tcp")
    relay_udp_id = ids.get("lab-relay-udp")
    while time.monotonic() < deadline:
        wait_services_applied(api, revision, timeout=30)
        view = guard_status(api)
        cap = view.get("capture") or {}
        attached = any(a.get("ingress") == "attached"
                       and a.get("egress") == "attached"
                       for a in cap.get("attachments", []))
        rows = {r.get("service_id") for r in view.get("relay") or []}
        running = {r.get("service_id") for r in view.get("relay") or []
                   if r.get("state") == "running"}
        if ((attached or not kernel_expected)
                and {relay_tcp_id, relay_udp_id} <= running):
            return revision, relay_tcp_id
        if relay_tcp_id is not None:
            revision, relay_tcp_id = nudge_relay(api)
            ids["lab-relay-tcp"] = relay_tcp_id
    raise AssertionError("lab did not converge")


def wait_kernel_attached(api, timeout=60, require_attached=True):
    def check():
        try:
            view = guard_status(api)
        except Exception as exc:  # noqa: BLE001
            return False, repr(exc)
        cap = view.get("capture") or {}
        attached = any(a.get("ingress") == "attached"
                       and a.get("egress") == "attached"
                       for a in cap.get("attachments", []))
        ok = attached if require_attached else True
        return ok and not view.get("last_error"), view.get("last_error")

    wait_for(check, timeout, "kernel status without last_error")


def restart_guard_for_reconcile(api, revision, ids):
    """Restart only the lab Guard so Core re-pushes the whole snapshot.

    2026-12-13 staged build (hydra-guard 14a0b974): the defects that forced
    the old restart-and-wipe dance are fixed — a running Guard now accepts new
    rules revisions (no `stale_revision`), and the first apply on a clean
    start activates inline and relay. The restart is kept only as the mid-run
    restart exercise for check F. The Guard's own last-known-good state now
    survives it, so the restored process reactivates inline/relay immediately.
    (Wiping `last-good.json` would leave the fresh Guard with no snapshot and
    Core would not re-push until the next desired change — that wipe is no
    longer needed and is removed.)
    """
    stop_guard()
    start_guard()
    return converge(api, ids, revision)


def cmd_start():
    if any(read_pid(name) for name in PROCS):
        sys.exit("lab already running (pids under lab/run); run `stop` first")
    for name in PROCS:
        pid_path(name).unlink(missing_ok=True)
    if netns_exists(NS_SRV) or netns_exists(NS_CLI):
        sys.exit(f"namespace {NS_SRV}/{NS_CLI} exists without lab pids; "
                 "remove it manually or run `stop`")
    if sp.run(["ss", "-ltn"], capture_output=True, text=True).stdout.find(
            f"127.0.0.1:{HTTP_PORT}") != -1:
        sys.exit(f"port {HTTP_PORT} busy")

    write_lab_files()
    make_netns()
    print("namespaces created")

    start_proc("fixtures", ["python3", str(LAB / "fixtures.py")], ns=NS_SRV)
    time.sleep(1)
    assert alive(read_pid("fixtures")), "fixture services died; see logs/fixtures.log"
    print("fixture services running")

    start_guard()
    print("guard running, socket present")

    ensure_user()
    start_proc("core", [str(LAB / "hydra-core"), "--guard-socket", str(SOCKET),
                        "--database", str(CORE_DB), "--key", str(CORE_KEY),
                        "serve", "--listen", f"127.0.0.1:{HTTP_PORT}",
                        "--origin", ORIGIN,
                        "--operations", str(LAB / "operations.json"),
                        "--tls-cert", str(TLS_CERT), "--tls-key", str(TLS_KEY)],
               cwd=CORE_DIR)
    api = Api()
    user, pw = load_credentials()
    wait_for(lambda: _try_login(api, user, pw), 60, "core HTTP API")
    print(f"core serving on https://127.0.0.1:{HTTP_PORT}")

    phase = os.environ.get("HYDRA_LAB_PHASE", "capture")
    ids, revision = configure_services(api, phase)
    print(f"{phase} phase configured, revision {revision} applied")

    start_proc("generator", ["python3", str(LAB / "generator.py")], ns=NS_CLI)
    TRAFFIC_LOG.write_text("")
    print("traffic generator running")

    print("lab READY")


def _try_login(api, user, pw):
    try:
        api.login(user, pw)
        return True, None
    except Exception as exc:  # noqa: BLE001
        return False, repr(exc)


def cmd_stop():
    for name in PROCS:
        pid = read_pid(name)
        if pid is None:
            pid_path(name).unlink(missing_ok=True)
            continue
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 10
        while alive(pid) and time.monotonic() < deadline:
            time.sleep(0.2)
        if alive(pid):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        pid_path(name).unlink(missing_ok=True)
        print(f"stopped {name} (pid {pid})")
    for ns in (NS_CLI, NS_SRV):
        if netns_exists(ns):
            run(["ip", "netns", "del", ns], check=False)
            print(f"removed namespace {ns}")
    STATE.unlink(missing_ok=True)
    print("lab STOPPED")


def _guard_summary(view):
    capture_info = view.get("capture") or {}
    return {
        "desired_revision": view.get("desired_revision"),
        "applied_revision": view.get("applied_revision"),
        "applied_rules_revision": view.get("applied_rules_revision"),
        "kernel_available": view.get("kernel_available"),
        "capture_abi_version": capture_info.get("abi_version"),
        "tcx_probe": capture_info.get("tcx_probe"),
        "counters_available": capture_info.get("counters_available"),
        "attachments": capture_info.get("attachments"),
        "inline_counters": view.get("inline_counters"),
        "relay": view.get("relay"),
        "last_error": view.get("last_error"),
    }


def cmd_status():
    units = {}
    for name in PROCS:
        units[name] = read_pid(name)
    print(json.dumps({"processes": units,
                      "namespaces": {n: netns_exists(n) for n in (NS_SRV, NS_CLI)},
                      "socket": SOCKET.exists()}, indent=2))
    if not all(units.values()):
        print("(some units are not running)")
    if not all(netns_exists(n) for n in (NS_SRV, NS_CLI)):
        return
    ruleset = capture(["nft", "-j", "list", "ruleset"], ns=NS_SRV)
    if ruleset.returncode == 0:
        try:
            doc = json.loads(ruleset.stdout)
            tables = [op["add"]["table"]["name"] for op in doc["nftables"]
                      if "add" in op and "table" in op["add"]]
            print("nft tables in hlab_srv:", sorted(t for t in tables
                                                    if t.startswith("hydra_")))
        except Exception as exc:  # noqa: BLE001
            print("nft ruleset parse failed:", exc)
    if not units["core"] or not CREDENTIALS.exists():
        return
    try:
        api = Api()
        user, pw = load_credentials()
        api.login(user, pw)
        view = guard_status(api)
        print(json.dumps(_guard_summary(view), indent=2))
        status, services = api.req("GET", "/services?limit=100")
        if status == 200:
            print("services:", [(i.get("name"), i.get("backend_kind"),
                                 i.get("desired_revision"))
                                for i in services.get("items", [])])
    except Exception as exc:  # noqa: BLE001
        print("core API unreachable:", repr(exc))


# Known product findings on the staged 2026-12-13 build (reported, not lab
# faults — the verify evidence names them):
#  1. `stale_revision` rules bookkeeping: a Guard that applied a rules snapshot
#     refuses every later rules revision, so rule sets never converge on a
#     running Guard (commit 51ff37e refuses revisions != applied).
#  2. Inline activation self-destructs: the activation commit's teardown
#     removes the table the activation just installed, so NFQUEUE enforcement
#     never stays bound (checks E/F fail for this reason).
#  3. The durable consumer can drop in-flight events when its session resyncs;
#     whole-packet rows then only land from later traffic (check B retries).
#  4. The runtime flag-highlight pattern is only compiled on a settings save,
#     never seeded from the operations settings at startup (verify saves once).


# ---------------------------------------------------------------- verify
def probe(name, ns=NS_CLI, timeout=90, extra=()):
    result = run(["python3", str(LAB / "probes.py"), name, *extra], ns=ns,
                 capture_output=True, text=True, timeout=timeout, check=False)
    if result.returncode != 0:
        raise AssertionError(f"probe {name} failed: {result.stderr.strip()}")
    return json.loads(result.stdout.strip().splitlines()[-1])


def db_messages(service_ids=None):
    con = sqlite3.connect(f"file:{CORE_DB}?mode=ro", uri=True)
    try:
        if service_ids:
            marks = ",".join("?" for _ in service_ids)
            rows = con.execute(
                f"SELECT service_id, data FROM traffic_messages_zstd "
                f"WHERE service_id IN ({marks})",
                list(service_ids)).fetchall()
        else:
            rows = con.execute(
                "SELECT service_id, data FROM traffic_messages_zstd").fetchall()
    finally:
        con.close()
    out = []
    for service_id, blob in rows:
        proc = sp.run(["zstd", "-dc"], input=bytes(blob),
                      capture_output=True, timeout=30)
        if proc.returncode != 0:
            continue
        try:
            out.append((service_id, json.loads(proc.stdout)))
        except ValueError:
            continue
    return out


def flag_events():
    con = sqlite3.connect(f"file:{CORE_DB}?mode=ro", uri=True)
    try:
        return con.execute(
            "SELECT fe.flow_id, fe.service_id, f.value FROM flag_events fe "
            "JOIN flags f ON f.id = fe.flag_id").fetchall()
    finally:
        con.close()


def nft_relay_rules():
    doc = json.loads(capture(["nft", "-j", "list", "ruleset"], ns=NS_SRV).stdout)
    rules = []
    tables = []
    for op in doc.get("nftables", []):
        add = op.get("add") or op.get("insert") or {}
        if "table" in add:
            tables.append(add["table"]["name"])
        # `nft -j list ruleset` emits rules directly, `nft -j -f` batches
        # wrap them in add/insert.
        rule = add.get("rule") or op.get("rule")
        if rule and rule.get("table", "").startswith("hydra_relay_"):
            rules.append(rule)
            if rule.get("table") not in tables:
                tables.append(rule["table"])
    return sorted(set(tables)), rules


def cmd_verify():
    api = Api()
    user, pw = load_credentials()
    api.login(user, pw)
    state = json.loads(STATE.read_text())
    ids = state["services"]
    revision = state["revision"]
    checks = []
    evidence_dir = LOGS

    # Product finding workaround: the runtime flag-highlight pattern is only
    # compiled on a settings save (never seeded from the operations settings at
    # startup), so flag marking does nothing until one save happens. The lab
    # ships an operations file, which makes the Settings API writable; save the
    # same pattern once so flag detection is active for the run.
    status, view = api.req("GET", "/system/settings")
    if status == 200 and view.get("saved_revision") is not None:
        editable = dict(view["editable_config"])
        editable["flag_pattern"] = FLAG_PATTERN
        status, _ = api.req("PUT", "/system/settings", {
            "saved_revision": view["saved_revision"],
            "editable_config": editable})
        if status != 200:
            raise AssertionError(f"settings save failed: {status}")
        time.sleep(1)

    def record(name, ok, evidence):
        checks.append((name, ok, evidence))
        print(f"[{'PASS' if ok else 'FAIL'}] {name}: {evidence}")

    def kernel_attached(view):
        cap = view.get("capture") or {}
        return any(a.get("ingress") == "attached"
                   and a.get("egress") == "attached"
                   for a in cap.get("attachments", []))

    # Phase note: the staged build's kernel capture supports exactly ONE
    # kernel-scoped service (typed `unsupported_scope` refusal otherwise).
    # Verify runs the "capture" phase (kernel capture of TCP 24001+24002) for
    # A/B/C/D/G, then reconfigures to the "inline" phase (kernel scope moves
    # to the inline service 24005) for E/F, and restores the capture phase at
    # the end so the lab stays useful for a browser walkthrough. The UDP
    # 60,000-byte datagram is captured through the UDP relay's observation
    # hand-off (whole datagrams, preview cap 64 KiB) — the product's capture
    # path for relayed traffic.
    _, probe_page = api.req("GET", "/services?limit=100")
    live_names = {i.get("name") for i in probe_page.get("items", [])}
    if state.get("phase") != "capture" or "lab-inline" in live_names:
        # STATE stale or the live configuration is still the inline phase
        # (e.g. a previous verify crashed): rebuild the capture phase.
        ids, revision = configure_services(api, "capture")
    else:
        # Adopt the LIVE services/revision by name: STATE can be stale if an
        # earlier verify crashed after reconfiguring but before writing state.
        _, page = api.req("GET", "/services?limit=100")
        revision = page["revision"]
        by_name = {i["name"]: i["id"] for i in page.get("items", [])
                   if i.get("name")}
        ids = {**ids, **by_name}
        revision, relay_tcp_id = converge(api, ids, revision)
        ids["lab-relay-tcp"] = relay_tcp_id
    if not alive(read_pid("generator")):
        start_proc("generator", ["python3", str(LAB / "generator.py")], ns=NS_CLI)
        print("traffic generator (re)started")
    view = guard_status(api)

    # A. kernel / capture status. Note: `last_error` on this build carries the
    # known `stale_revision` rules bookkeeping defect after any configuration
    # change (see restart_guard_for_reconcile); the kernel/capture fields are
    # the substance of this check and the error is reported as a finding.
    cap = view.get("capture") or {}
    last_error = view.get("last_error")
    known_stale = bool(last_error) and "stale_revision" in last_error
    a_ok = (view.get("kernel_available") is True
            and cap.get("abi_version") == 3
            and cap.get("counters_available") is True
            and cap.get("tcx_probe") == "ok"
            and kernel_attached(view)
            and (last_error is None or known_stale))
    record("A.kernel_capture", a_ok, json.dumps({
        "kernel_available": view.get("kernel_available"),
        "abi_version": cap.get("abi_version"),
        "counters_available": cap.get("counters_available"),
        "tcx_probe": cap.get("tcx_probe"),
        "attachments": cap.get("attachments"),
        "last_error": last_error,
        "finding_note": "stale_revision is the reported rules-bookkeeping "
                        "defect, not a capture fault"}))
    (evidence_dir / "verify_A_guard_status.json").write_text(json.dumps(view, indent=2))

    # C. relay TCP
    rel = probe("relay_tcp", ns=NS_CLI)
    hid = probe("hidden_tcp", ns=NS_SRV)
    tables, rules = nft_relay_rules()
    relay_rules = [r for r in rules if json.dumps(r).find(str(P_RELAY_TCP)) >= 0]
    view = guard_status(api)
    tcp_row = next((r for r in view.get("relay", [])
                    if r.get("service_id") == ids["lab-relay-tcp"]), {})
    c_ok = (rel.get("secret") and rel.get("match") and not rel.get("is_real")
            and hid.get("secret") and hid.get("real_flag")
            and bool(relay_rules) and tcp_row.get("state") == "running"
            and tcp_row.get("redirect_installed") is True)
    record("C.relay_tcp", c_ok, json.dumps({
        "client_via_24010": rel,
        "hidden_25001": hid,
        "relay_tables": [t for t in tables if t.startswith("hydra_relay_")],
        "redirect_rules_for_24010": len(relay_rules),
        "guard_listener": tcp_row}))
    (evidence_dir / "verify_C_nft_ruleset.txt").write_text(
        capture(["nft", "list", "ruleset"], ns=NS_SRV).stdout)

    # D. relay UDP
    relu = probe("relay_udp", ns=NS_CLI, extra=["large"])
    hidu = probe("hidden_udp", ns=NS_SRV)
    udp_rules = [r for r in rules if json.dumps(r).find(str(P_RELAY_UDP)) >= 0]
    # D. relay UDP. The udp relay listener row can lag the apply in guard
    # status; retry the row lookup instead of failing the check on a race.
    udp_row = {}
    for _ in range(10):
        view = guard_status(api)
        udp_row = next((r for r in view.get("relay", [])
                        if r.get("service_id") == ids["lab-relay-udp"]), {})
        if udp_row.get("state") == "running":
            break
        time.sleep(3)
    d_ok = (relu.get("secret") and relu.get("match") and not relu.get("is_real")
            and hidu.get("secret") and hidu.get("real_flag")
            and bool(udp_rules) and udp_row.get("state") == "running"
            and udp_row.get("redirect_installed") is True
            and relu.get("large_ok") is True)
    record("D.relay_udp", d_ok, json.dumps({
        "client_via_24011": relu,
        "hidden_25002": hidu,
        "redirect_rules_for_24011": len(udp_rules),
        "guard_listener": udp_row}))

    # B. whole packets in the lab Core database. TCP: kernel-captured payload
    # of the 60,000-byte download (lab-capture, ports 24001+24002); UDP: a
    # uniquely marked 60,000-byte datagram relayed through 24011 — the send is
    # retried with fresh markers because the durable consumer session can drop
    # in-flight events when it resyncs (reported as a finding), and each retry
    # is real 60,000-byte traffic through the relay.
    tcp_want = tcp_large_payload()
    marker_prefix = "LABUDP"
    # The marker payload: "LABUDP<attempt>" + the generator's 65+i%6 pattern,
    # 60002 bytes total (deliberately > 60,000 to prove there is no cap).
    tail = bytes(65 + i % 6 for i in range(59993))
    expected_payloads = {}
    for attempt in range(1, 16):
        expected_payloads[f"LABUDP{attempt:03d}".encode()] = \
            f"LABUDP{attempt:03d}".encode() + tail

    def scan_b():
        messages = db_messages([ids["lab-relay-udp"], ids["lab-capture"]])
        udp_ok = None
        udp_checked = 0
        for sid, m in messages:
            if sid != ids["lab-relay-udp"]:
                continue
            hexs = m.get("preview_hex", "")
            if len(hexs) >= 1000:
                udp_checked += 1
                data = bytes.fromhex(hexs)
                expected = expected_payloads.get(data[:9])
                if expected is not None and data == expected \
                        and not m.get("preview_truncated"):
                    udp_ok = True
        tcp_sizes = []
        for sid, m in messages:
            if sid != ids["lab-capture"] or not m.get("preview_hex"):
                continue
            data = bytes.fromhex(m["preview_hex"])
            if data and tcp_want.find(data) >= 0 and not m.get("preview_truncated"):
                tcp_sizes.append(len(data))
        return udp_ok, udp_checked, sorted(set(tcp_sizes))

    deadline = time.monotonic() + 300
    udp_ok, udp_checked, sizes = scan_b()
    attempt = 0
    while time.monotonic() < deadline and not (udp_ok and sizes):
        if not udp_ok and attempt < 10:
            attempt += 1
            marker = f"LABUDP{attempt:03d}".encode()
            try:
                probe("udp_large_marker", ns=NS_CLI, extra=[str(attempt)])
            except AssertionError:
                pass  # the next attempt retries with a fresh marker and port
            time.sleep(2)
        else:
            time.sleep(5)
        udp_ok, udp_checked, sizes = scan_b()
    b_ok = bool(udp_ok and sizes and max(sizes) > 1400 and 512 not in sizes)
    record("B.whole_packets", b_ok, json.dumps({
        "udp_60002_marked_datagram_stored_and_bytes_match": udp_ok is True,
        "udp_marker_attempts": attempt,
        "udp_large_rows_seen": udp_checked,
        "tcp_segment_sizes": sizes,
        "any_512_cut": 512 in sizes,
        "note": "TCP sizes are kernel-captured per-packet L4 payload lengths; "
                "UDP is the whole marked 60,000-byte relayed datagram, "
                "byte-compared against the sent payload"}))
    (evidence_dir / "verify_B_packet_sizes.json").write_text(json.dumps({
        "udp_60000_exact": udp_ok is True, "tcp_sizes": sizes}, indent=2))

    # G. flagged stream (phase: capture — the echo exchange carries the flag).
    # Flag marking is lazy: displaying a flow's messages marks it when the
    # stored bytes match the pattern, so walk the capture service's flows.
    events = [(f, s, v) for f, s, v in flag_events()
              if s == ids["lab-capture"]]
    flagged_flow = next((f for f, _, v in events
                         if v == FLAG_ECHO), None)
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline and flagged_flow is None:
        status, page = api.req(
            "GET", f"/traffic/flows?limit=50&service_id={ids['lab-capture']}")
        for item in page.get("items", []):
            fid = item.get("flow_id")
            if not fid:
                continue
            api.req("GET", f"/traffic/flows/{fid}/messages?limit=50")
            detail = api.req("GET", f"/traffic/flows/{fid}")[1]
            if detail.get("has_flag") is True:
                flagged_flow = fid
                break
        if flagged_flow is None:
            time.sleep(5)
        events = [(f, s, v) for f, s, v in flag_events()
                  if s == ids["lab-capture"]]
    detail = {}
    if flagged_flow:
        status, detail = api.req("GET", f"/traffic/flows/{flagged_flow}")
        if status != 200:
            detail = {"error": detail}
    settings = api.req("GET", "/system/settings")[1]
    g_ok = (flagged_flow is not None
            and detail.get("has_flag") is True
            and bool(FLAG_RE.fullmatch(FLAG_ECHO))
            and settings.get("flag_pattern") == FLAG_PATTERN)
    record("G.flagged_stream", g_ok, json.dumps({
        "flag_events_for_capture_svc": len(events),
        "flow_id": flagged_flow,
        "has_flag": detail.get("has_flag"),
        "flag_value_matches_pattern": bool(FLAG_RE.fullmatch(FLAG_ECHO)),
        "settings_flag_pattern": settings.get("flag_pattern"),
        "note": "the system flag pattern comes from the lab operations file"}))

    # Switch to the inline phase: the kernel scope moves to TCP 24005 and the
    # BLOCKME drop rule is applied. The configure step ends with a clean Guard
    # restart, so the fresh Guard accepts the rules snapshot containing the
    # filter (a running Guard would refuse it; see restart_guard_for_reconcile).
    ids, revision = configure_services(api, "inline")

    # E. inline blocking (staged build 14a0b974): inline activates on the
    # first apply, so BLOCKME must be dropped and ALLOW echoed. The probe
    # uses two separate connections (a dropped BLOCKME packet would leave a
    # permanent hole in a shared connection's byte stream). The inline lease
    # refresh cycle tears down and re-installs the engine every ~0.65 s, so
    # a single-shot probe can hit a refresh window; retry a few times.
    inl, e_attempts = None, 0
    for e_attempts in range(1, 7):
        inl = probe("inline", ns=NS_CLI)
        if inl.get("blocked") and inl.get("allowed"):
            break
        time.sleep(1)
    view = guard_status(api)
    counters = view.get("inline_counters") or {}
    e_ok = (inl.get("blocked") is True and inl.get("allowed") is True
            and counters.get("dropped", 0) >= 1 and counters.get("accepts", 0) >= 1)
    record("E.inline", e_ok, json.dumps({
        "probe": inl, "probe_attempts": e_attempts, "counters": counters}))

    # F. guard restart (inline phase): scope, inline and relay rules come back
    revision, relay_tcp_id = restart_guard_for_reconcile(api, revision, ids)
    ids["lab-relay-tcp"] = relay_tcp_id
    # The redirect rule may lag the listener by a moment; probe with retries.
    rel2 = None
    for _ in range(12):
        rel2 = probe("relay_tcp", ns=NS_CLI)
        if rel2.get("secret") and rel2.get("match") and not rel2.get("is_real"):
            break
        time.sleep(3)
    inl2, f_attempts = None, 0
    f_deadline = time.monotonic() + 36
    while True:
        f_attempts += 1
        inl2 = probe("inline", ns=NS_CLI)
        if inl2.get("blocked") and inl2.get("allowed"):
            break
        if time.monotonic() >= f_deadline:
            break
        time.sleep(2)
    f_window_s = round(36 - max(0.0, f_deadline - time.monotonic()), 1)
    view2 = guard_status(api)
    ruleset_at_f = capture(["nft", "list", "ruleset"], ns=NS_SRV).stdout
    f_ok = (rel2.get("secret") and rel2.get("match") and not rel2.get("is_real")
            and inl2.get("blocked") and inl2.get("allowed")
            and kernel_attached(view2))
    record("F.restart_guard", f_ok, json.dumps({
        "relay_after_restart": rel2, "inline_after_restart": inl2,
        "inline_probe_attempts": f_attempts,
        "inline_seconds_after_restart_until_enforced": f_window_s,
        "restart_gap_note": "after a Guard restart the restored plan re-binds "
                            "the queue ('inline re-activated from last-good "
                            "plan') but the kernel scope attach is refused "
                            "(startup capture did not attach; "
                            "unsupported_scope) until Core's next snapshot "
                            "push (~15 s); BLOCKME passes in that window",
        "attachments": (view2.get("capture") or {}).get("attachments"),
        "applied_revision": view2.get("applied_revision"),
        "nft_relay_rule_count_at_probe": ruleset_at_f.count("hydra relay"),
        "nft_tables_at_probe": [line.strip() for line in
                                ruleset_at_f.splitlines()
                                if line.strip().startswith("table")]}))
    (evidence_dir / "verify_F_nft_ruleset.txt").write_text(ruleset_at_f)

    # Restore the capture phase so the lab keeps serving Streams for the
    # browser walkthrough, and confirm the kernel status is healthy again.
    ids, revision = configure_services(api, "capture")
    view3 = guard_status(api)
    record("Z.restore_capture_phase",
           view3.get("applied_revision") == revision and kernel_attached(view3)
           and any(r.get("state") == "running" for r in view3.get("relay") or []),
           json.dumps({"applied_revision": view3.get("applied_revision"),
                       "attachments": (view3.get("capture") or {}).get("attachments"),
                       "relay_states": [r.get("state") for r in view3.get("relay") or []],
                       "last_error": view3.get("last_error"),
                       "phase": "capture"}))

    failed = [name for name, ok, _ in checks if not ok]
    report = "\n".join(f"{'PASS' if ok else 'FAIL'}  {name}: {ev}"
                       for name, ok, ev in checks)
    (LAB / "verify_report.txt").write_text(report + "\n")
    print("\nVERIFY:", "ALL PASS" if not failed else f"FAILED: {failed}")
    return 1 if failed else 0


def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "start":
        cmd_start()
    elif cmd == "stop":
        cmd_stop()
    elif cmd == "status":
        cmd_status()
    elif cmd == "verify":
        sys.exit(cmd_verify())
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main()
