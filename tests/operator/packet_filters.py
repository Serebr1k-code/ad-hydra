"""Isolated team1-only verification. Run next to hydra_lab.py and staged
Core/Guard in a fresh packet-check.* directory. Never use the operator lab DB.
"""
import os
from pathlib import Path
import subprocess
import sys
import urllib.parse

root = Path(__file__).resolve().parent
if not root.name.startswith("packet-check.") or root.parent != Path("/root/hydra-rc-20261213"):
    sys.exit("Stage in a fresh team1 packet-check.* lab directory first")
os.environ.update(HYDRA_LAB_RC=str(root), HYDRA_LAB_DIR=str(root / "lab"), HYDRA_LAB_PORT="18085")
import hydra_lab as h

h.NS_SRV, h.NS_CLI = "hpkt_srv", "hpkt_cli"
api = h.Api()

# Prefix each connection only once. TCP may split the large request across
# several recv calls, but the reply must always contain exactly six extra bytes.
ECHO = f"""
import socket
with socket.socket() as server:
    server.bind(({h.ADDR_S!r}, {h.P_INLINE_TCP}))
    server.listen(8)
    while True:
        conn, _ = server.accept()
        with conn:
            conn.settimeout(3)
            prefix = b'ECHO: '
            try:
                while data := conn.recv(65536):
                    conn.sendall(prefix + data)
                    prefix = b''
            except OSError:
                pass
"""


def start():
    if h.LAB.exists():
        sys.exit("Lab directory already exists")
    if h.netns_exists(h.NS_SRV) or h.netns_exists(h.NS_CLI):
        sys.exit("Another packet check is running")
    import socket
    with socket.socket() as test:
        test.bind(("127.0.0.1", h.HTTP_PORT))
    h.FIXTURES = ECHO
    h.write_lab_files()
    h.make_netns()
    (h.RUN / "namespaces").write_text(namespace_ids())
    with h.GUARD_TOML.open("a") as f:
        f.write(f'\n[capture.python]\nprogram_root = "{h.GUARD_DIR}/programs"\n')
    h.start_proc("fixtures", ["python3", str(h.LAB / "fixtures.py")], ns=h.NS_SRV)
    h.start_guard()
    h.ensure_user()
    h.start_proc("core", [str(h.LAB / "hydra-core"), "--guard-socket", str(h.SOCKET),
                         "--database", str(h.CORE_DB), "--key", str(h.CORE_KEY),
                         "serve", "--listen", f"127.0.0.1:{h.HTTP_PORT}", "--origin", h.ORIGIN,
                         "--operations", str(h.LAB / "operations.json"),
                         "--tls-cert", str(h.TLS_CERT), "--tls-key", str(h.TLS_KEY)], cwd=h.CORE_DIR)
    h.wait_for(lambda: h._try_login(api, *h.load_credentials()), 30, "lab API")
    req("POST", "/services", dict(expected_revision=0, name="packet-check", transport="tcp",
        protocol_id="http", enabled=True, retain_history=True, backend=dict(kind="guard",
        interfaces=[h.IF_S], local_addresses=[h.ADDR_S], service_ports=[h.P_INLINE_TCP],
        inspection_mode="inline", on_unavailable="allow")))
    h.wait_applied(api, 1, 25)


def req(method, path, body=None):
    status, res = api.req(method, path, body)
    assert 200 <= status < 300, (method, path, status, str(res)[:400])
    return res


def namespace_ids():
    return ",".join(str(Path("/run/netns", ns).stat().st_ino) for ns in (h.NS_SRV, h.NS_CLI))


def stats():
    g = h.guard_status(api)
    assert g["capture"]["counters_available"] and not g["last_error"], g["last_error"]
    c = g["inline_counters"]
    return g["capture"]["kernel_literal_drops"], c["dropped"], c["incomplete_allow"], c["checker_fail_allow"]


def exchange(data, outcome):
    before = stats()
    # A timeout counts only together with a positive verdict counter delta.
    code = """
import socket, sys, struct
data = sys.stdin.buffer.read()
with socket.create_connection(('192.0.2.1',24005), timeout=2) as s:
    s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
    s.sendall(data)
    s.settimeout(.65)
    try:
        result = b''
        while len(result) < len(data)+6:
            part = s.recv(len(data)+6-len(result))
            if not part:
                break
            result += part
    except TimeoutError:
        assert not result, "partial reply cannot prove a drop"
        result = None
    if result is not None:
        assert result == b'ECHO: '+data
    print('blocked' if result is None else 'passed')
"""
    seen = subprocess.check_output(["ip", "netns", "exec", h.NS_CLI, "python3", "-c", code],
                                   input=data, timeout=5).decode().strip()
    # Core serves the latest periodic Guard snapshot. Wait for this flow's
    # verdict rather than interpreting a cached zero as an inspection miss.
    if outcome != "pass" and seen == "blocked":
        idx = 0 if outcome == "kernel" else 1
        h.wait_for(lambda: (stats()[idx] > before[idx], stats()), 12, outcome + " counter")
    delta = tuple(b-a for a, b in zip(before, stats()))
    print(outcome, len(data), seen, "TCX, NFQUEUE, incomplete, checker errors:", delta, flush=True)
    assert seen == ("passed" if outcome == "pass" else "blocked")
    assert tuple(n > 0 for n in delta) == (outcome == "kernel", outcome == "inline", False, False)


def mutate(method, suffix, body=None):
    rev = req("GET", "/services")["revision"]
    if body is None:
        suffix += f"?expected_revision={rev}"
    else:
        body = dict(body, expected_revision=rev)
    result = req(method, "/filters" + suffix, body)
    h.wait_applied(api, rev + 1, 25)
    return result.get("filter_id")


def check():
    assert not req("GET", "/filters")["items"]
    service, = req("GET", "/services")["items"]
    assert service["name"] == "packet-check"
    payload = b"capture:" + b"A" * 59992
    exchange(payload, "pass")

    def captured():
        flows = req("GET", "/traffic/flows?limit=5&newest_first=true")["items"]
        for flow in flows:
            fid = urllib.parse.quote(flow["flow_id"], safe="")
            rows = req("GET", f"/traffic/flows/{fid}/messages?limit=100")["items"]
            assert all(r["reason"] != "stream_window" for r in rows), "duplicate inspection copy"
            def content(side):
                return b"".join(bytes.fromhex(r["preview_hex"]) for r in rows
                                if r["direction"] == side and not r["preview_truncated"])
            if content(1) == payload and content(2) == b"ECHO: " + payload:
                return True, "complete"
        return False, "missing complete bidirectional 60 KB capture"

    h.wait_for(captured, 10, "retained bytes")
    print("60,000 request and 60,006 response retained byte for byte")
    rule = dict(name="literal", service_id=service["id"], additional_service_ids=[],
                description="", enabled=True, mode="enforce", priority=10, backend="userspace",
                filter_type="regex", action=dict(type="drop_packet"),
                inspection=dict(version=1, scope="packet_payload", direction="client_to_server",
                                on_incomplete="allow", on_error="allow"))
    marker = b"byte\x00\xff"
    rule["expression"] = {"all": [dict(field="raw.bytes", op="contains",
                                      value=dict(type="bytes", value=list(marker)))]}
    fid = mutate("POST", "", rule)
    exchange(b"ok byte\x00\xfe", "pass")
    exchange(b"before" + marker, "kernel")
    exchange(b"x" * 6000 + marker, "inline")
    rule["expression"]["all"][0]["value"]["value"] = list(b"replacement")
    mutate("PATCH", "/" + fid, rule)
    exchange(marker, "pass")
    exchange(b"replacement", "kernel")
    rule["expression"] = dict(field="stream.text", op="regex",
                              value=dict(type="string", value="deny[0-9]{3}"))
    mutate("PATCH", "/" + fid, rule)
    exchange(b"replacement", "pass")
    exchange(b"deny12x", "pass")
    exchange(b"x" * 249 + b"deny123", "kernel")
    exchange(b"x" * 250 + b"deny123", "inline")
    # A Unicode dot consumes one scalar, not an arbitrary (possibly invalid)
    # byte. Only explicit byte mode can put this dot into a byte mask.
    rule["expression"]["value"]["value"] = "deny."
    mutate("PATCH", "/" + fid, rule)
    exchange(b"deny\xff", "pass")
    exchange(b"denyA", "inline")
    rule["expression"]["value"]["value"] = "deny(?-u:.)"
    mutate("PATCH", "/" + fid, rule)
    exchange(b"deny\xff", "kernel")
    rule["expression"] = dict(field="stream.text", op="regex", value=dict(type="string", value="deny[0-9]+"))
    mutate("PATCH", "/" + fid, rule)
    exchange(b"replacement", "pass")
    exchange(b"deny123", "inline")
    mutate("DELETE", "/" + fid)
    exchange(b"deny123", "pass")
    # Each write waits for its own reply, so only a rolling TCP window can
    # match both parts. Shadow diagnostics should report the match exactly once.
    window = dict(rule, name="window", mode="shadow", action=dict(type="alert"),
                  inspection=dict(rule["inspection"], scope="stream_window"))
    fid = mutate("POST", "", window)
    subprocess.run(["ip", "netns", "exec", h.NS_CLI, "python3", "-c", """
import socket
with socket.create_connection(('192.0.2.1',24005), timeout=2) as s:
    reply = s.makefile('rb')
    s.sendall(b'deny')
    assert reply.read(10) == b'ECHO: deny'
    s.sendall(b'123')
    assert reply.read(3) == b'123'
"""], check=True, timeout=6)
    def window_hit():
        hits = h.guard_status(api)["rule_hits"].get(fid, 0)
        return hits == 1, hits

    h.wait_for(window_hit, 12, "one cross-segment diagnostic")
    print("split regex: both packets passed, one Shadow hit")
    mutate("DELETE", "/" + fid)
    rule.update(name="python", filter_type="python", enabled=False,
                expression=dict(field="direction", op="eq", value=dict(type="string", value="client_to_server")))
    fid = mutate("POST", "", rule)
    src = ('from hydra_filters import ACCEPT, DROP, RawPacket\n'
           'def raw_filter(packet: RawPacket):\n'
           '    return DROP if packet.is_input and b"test-marker" in packet.data else ACCEPT\n')
    receipt = req("PUT", "/filters/" + fid + "/program", dict(source=src, expected_sha256=""))
    assert receipt["applied"]
    mutate("PATCH", "/" + fid, dict(rule, enabled=True))
    exchange(b"test-marker", "inline")
    exchange(b"ok", "pass")
    mutate("DELETE", "/" + fid)
    exchange(b"test-marker", "pass")
    print("packet filters passed")


if __name__ == "__main__":
    command, = sys.argv[1:]
    if command in ("check", "stop") and (h.RUN / "namespaces").read_text() != namespace_ids():
        sys.exit("Lab namespace identity changed")
    if command == "start":
        start()
    elif command == "stop":
        for name in h.PROCS:
            pid = h.read_pid(name)
            if pid:
                assert str(h.LAB).encode() in Path(f"/proc/{pid}/cmdline").read_bytes()
        h.cmd_stop()
    elif command == "check":
        api.login(*h.load_credentials())
        check()
    else:
        sys.exit("start | check | stop")
