#!/usr/bin/env python3
"""Offline witnesses for ripgrep.search-workspace through the dekopon-brokerd of the pinned SDK release."""
import array
import json
import os
import pathlib
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
REFERENCE = json.loads((ROOT / "tests" / "fixtures" / "reference-tree.json").read_text())
GLOBS_AND_COUNTS = json.loads((ROOT / "tests" / "fixtures" / "globs-and-counts.json").read_text())
BROKER = os.environ.get("DEKOPON_BROKERD", "dekopon-brokerd")
COMPONENT = pathlib.Path(os.environ.get("DEKOPON_PROVIDER_COMPONENT", ROOT / "ripgrep-provider.wasm"))
VERSION = "dekopon-brokerd 0.128.0"
SUBJECT = "drn:slack:user:t0123abc:u9xyz"
TRACE_PARENT = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
PASSES = frozenset(b"abcdefghijklmnopqrstuvwxyz0123456789._-")
MIB = 1024 * 1024
LIMITS = {
    "maxRootBytes": 2048 * MIB,
    "maxNamespaces": 4096,
    "maxNamespaceBytes": 64 * MIB,
    "maxFilesPerNamespace": 64,
    "maxFileBytes": 16 * MIB,
    "maxOpenHandles": 256,
    "maxHandlesPerInvocation": 32,
    "maxHostCallsPerInvocation": 4096,
    "maxReadBytesPerCall": 256 * 1024,
    "maxReadBytesPerInvocation": 16 * MIB,
    "maxWriteBytesPerCall": 16 * MIB,
    "maxWriteBytesPerInvocation": 16 * MIB,
    "maxEntropyBytesPerCall": 256,
    "maxEntropyBytesPerInvocation": 4096,
    "lockTimeoutMs": 5000,
    "finalizationBudgetMs": 5000,
    "maxActiveInvocations": 64,
    "startupMaxEntries": 100000,
}


def encode(part):
    return "".join(chr(byte) if byte in PASSES else f"%{byte:02X}" for byte in part.encode())


def private(path, mode=0o600):
    os.chmod(path, mode)


class Broker:
    def __init__(self, home, limits=None, host_limits=None):
        self.home = home
        self.socket = home / "broker.sock"
        self.log = home / "broker.log"
        self.sequence = 0
        config = {
            "apiVersion": "dekopon.dev/brokerd/v1alpha1",
            "socketPath": str(self.socket),
            "policiesPath": "policies.cedar",
            "providers": ["ripgrep-provider.wasm"],
            "strict": True,
            "identities": [{
                "uid": os.getuid(),
                "principal": "gateway",
                "actor": {"type": "service", "principal": "gateway"},
                "attestor": {"namespaces": ["drn:slack:*:t0123abc:*"]},
            }],
            "principals": {"tester": {"subjects": [SUBJECT]}},
            "capabilities": {"ripgrep": {"constraints": {"timeoutMs": 30000}, "capabilities": {
                "ripgrep.search": {},
                "ripgrep.search-workspace": {"constraints": {"storage": {
                    "interface": "workspace", "access": "read-only", "scope": "shared-conversation",
                }}},
            }}},
            "storage": {"rootPath": "storage", **LIMITS, **(limits or {})},
        }
        if host_limits:
            config["hostLimits"] = host_limits
        (home / "broker.yaml").write_text(json.dumps(config))
        private(home / "broker.yaml")
        log = open(self.log, "ab")
        self.process = subprocess.Popen(
            [BROKER, "--config", str(home / "broker.yaml")],
            stdout=log, stderr=subprocess.STDOUT, env={**os.environ, "RUST_LOG": "info"},
        )
        log.close()
        deadline = time.monotonic() + 60
        while not self.socket.exists():
            if self.process.poll() is not None or time.monotonic() > deadline:
                self.stop()
                raise AssertionError(f"brokerd did not start: {self.log.read_text()[-2000:]}")
            time.sleep(0.1)

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=20)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
        if self.socket.exists():
            self.socket.unlink()

    def run(self, argv, stdin=None, early=0):
        """With `early`, the writer stays open until that many bytes of output have arrived."""
        self.sequence += 1
        invocation = f"rg-verify-{os.getpid()}-{self.sequence}"
        attestation = {
            "subjects": [SUBJECT],
            "agent": "reviewer",
            "invocation": invocation,
            "scope": {
                "transport": "scientist-slack",
                "kind": "slack",
                "trigger": "message",
                "conversation": {
                    "kind": "channel", "container": "t0123abc", "id": "c0123abc", "thread": "1712345678.000100",
                },
                "level": "channel",
            },
        }
        frame = json.dumps({
            "apiVersion": "dekopon.dev/broker/v1alpha2",
            "request": {
                "operation": "run",
                "attestation": attestation,
                "traceParent": TRACE_PARENT,
                "invocation": invocation,
                "word": "rg",
                "argv": [{"text": word} for word in argv],
                "assets": [],
                "sendsRemaining": 0,
                "streams": {"stdin": stdin is not None},
            },
        }).encode()
        out_read, out_write = socket.socketpair()
        passed = [out_write]
        if stdin is not None:
            in_read, in_write = socket.socketpair()
            passed.insert(0, in_read)
            printed = threading.Event()
            waited = []

            def feed():
                with in_write:
                    try:
                        in_write.sendall(stdin)
                    except BrokenPipeError:
                        pass  # The search stopped before the end of its input.
                    if early:
                        waited.append(not printed.wait(5))

            feeder = threading.Thread(target=feed, daemon=True)
            feeder.start()
        captured = bytearray()

        def drain():
            while chunk := out_read.recv(65536):
                captured.extend(chunk)
                if early and len(captured) >= early:
                    printed.set()

        reader = threading.Thread(target=drain)
        reader.start()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
            connection.connect(str(self.socket))
            descriptors = array.array("i", [end.fileno() for end in passed])
            connection.sendmsg(
                [struct.pack(">I", len(frame)) + frame],
                [(socket.SOL_SOCKET, socket.SCM_RIGHTS, descriptors)],
            )
            response = read_frame(connection)
            # Closed only now: macOS can drop the input of a socket whose one reference is in flight.
            for end in passed:
                end.close()
        reader.join(timeout=30)
        out_read.close()
        if early:
            feeder.join(timeout=30)
            assert waited == [False], (argv, "printed nothing until its writer closed", bytes(captured))
        return bytes(captured), response


def read_frame(connection):
    def exactly(count):
        data = bytearray()
        while len(data) < count:
            chunk = connection.recv(count - len(data))
            if not chunk:
                raise AssertionError("broker closed the connection mid-frame")
            data.extend(chunk)
        return bytes(data)

    (length,) = struct.unpack(">I", exactly(4))
    return json.loads(exactly(length))


def invoked(response):
    outcome = response["response"]["outcome"]
    assert outcome["type"] == "invoked", response
    return outcome


def status_of(result):
    if result["outcome"] == "Succeeded":
        return 0
    return result.get("exitStatus")


def fixture():
    temporary = tempfile.TemporaryDirectory(prefix="rg-broker-")
    home = pathlib.Path(temporary.name).resolve()
    private(home, 0o700)
    shutil.copyfile(COMPONENT, home / "ripgrep-provider.wasm")
    private(home / "ripgrep-provider.wasm")
    (home / "policies.cedar").write_text('@id("ripgrep") permit(principal, action, resource);\n')
    private(home / "policies.cedar")
    return temporary, home


def pool_tree(home):
    trees = list((home / "storage" / "workspace" / "pools").glob("**/tree"))
    assert len(trees) == 1, trees
    return trees[0]


def fill(tree, files):
    for path, data in files.items():
        target = tree.joinpath(*map(encode, path.split("/")))
        target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        target.write_bytes(data)


def recorded_rows(broker, home, table):
    """Every row ripgrep printed over the table's tree, through the broker."""
    stdout, response = broker.run(["needle", "."])
    assert status_of(invoked(response)["result"]) == 1, response
    fill(pool_tree(home), {path: text.encode() for path, text in table["files"].items()})
    for row in table["rows"]:
        piped = row.get("stdin")
        stdout, response = broker.run(row["argv"], stdin=piped and piped.encode())
        outcome = invoked(response)
        assert outcome["capability"] == f"ripgrep.search{'' if piped else '-workspace'}", response
        result = outcome["result"]
        assert (stdout.decode(), status_of(result)) == (row["stdout"], row["status"]), (row, stdout, response)
        if "stderr" in row:
            assert result["detail"]["message"] == row["stderr"], response
        print(f"rg {' '.join(row['argv'])}{' < pipe' if piped else ''}: status {row['status']}, {len(stdout)} bytes")


def globs_and_counts():
    temporary, home = fixture()
    try:
        broker = Broker(home)
        try:
            recorded_rows(broker, home, GLOBS_AND_COUNTS)
            _, response = broker.run(["-g", "[", "needle"], stdin=b"needle\n")
            said = json.dumps(response)
            assert "error parsing glob '['" in said and '"invoked"' not in said, response
            print("a bad glob with piped text is refused")
            # The most and longest globs the provider takes fit in the guest's memory and fuel.
            for unit in ("*a", "?", "[!a]", "**/a?/", "{a,{b,c*}}"):
                globs = ["-g", "!" + unit * (1023 // len(unit))] * 64
                stdout, response = broker.run([*globs, "-c", "needle", "src/a.rs", "src"])
                assert stdout.startswith(b"src/a.rs:2\nsrc/B.rs:1\n"), (unit, stdout, response)
                print(f"64 globs of {unit}: status {status_of(invoked(response)['result'])}")
        finally:
            broker.stop()
    finally:
        temporary.cleanup()


SEARCH_LIMIT = 15 * MIB
LIMITED = "the lines kept for -B or -C, or"


def long_lines(home):
    """A long line is searched; one past the search limit is a refusal that costs no other file."""
    broker = Broker(home, {
        "maxFileBytes": 32 * MIB, "maxNamespaceBytes": 256 * MIB, "maxReadBytesPerInvocation": 64 * MIB,
    })

    def check(argv, status, expected, message="", stdin=None):
        stdout, response = broker.run(argv, stdin=stdin)
        result = invoked(response)["result"]
        said = (result.get("detail") or {}).get("message", "").strip()
        where = f"rg {' '.join(argv)}{' < pipe' if stdin else ''}"
        assert status_of(result) == status, (where, len(stdout), response)
        assert stdout == expected, (where, len(stdout), stdout[:80], response)
        assert (message in said and "was not searched" in said) if message else not said, (where, response)
        print(f"{where}: status {status}, {len(stdout)} bytes")

    try:
        long = b"y needle " + b"y" * 1_400_000
        recorded = b"needle 1\n" + long + b"\nneedle 3\n"
        near = b"x" * (SEARCH_LIMIT - 200_000) + b" needle\n"
        over = b"x" * (SEARCH_LIMIT + 10) + b"\nneedle\n"
        kept = (b"x" * 99_999 + b"\n") * 160 + b"needle\n"
        fill(pool_tree(home), {
            "long/a.rb": b"needle a\n", "long/m.yml": recorded,
            "near/a.txt": near, "near/z.txt": b"needle z\n",
            "over/a.txt": over, "over/z.txt": b"needle z\n",
            "kept/a.txt": kept, "kept/z.txt": b"needle z\n",
        })
        check(["-n", "needle", "long"], 0, b"long/a.rb:1:needle a\nlong/m.yml:1:needle 1\nlong/m.yml:2:"
              + long + b"\nlong/m.yml:3:needle 3\n")
        check(["absent", "long"], 1, b"")
        check(["needle"], 0, recorded, stdin=recorded)
        check(["absent"], 1, b"", stdin=recorded)
        for flags in ([], ["-B", "200"], ["-C", "200"], ["-U"]):
            pattern = "needle( z)?\\n" if flags == ["-U"] else "needle"
            gap = b"--\n" if flags and flags != ["-U"] else b""
            check([*flags, pattern, "near"], 0, b"near/a.txt:" + near + gap + b"near/z.txt:needle z\n")
            check([*flags, pattern], 0, near, stdin=near)
            check([*flags, pattern, "over"], 2, b"over/z.txt:needle z\n", f"over/a.txt: a line, {LIMITED}")
            check([*flags, pattern], 2, b"", LIMITED, stdin=over)
        for flag in ("-B", "-C"):
            check([flag, "200", "needle", "kept"], 2, b"kept/z.txt:needle z\n", LIMITED)
        # A pattern this large leaves the least memory for the line buffer.
        check(["-i", r"\w{120} needle|needle z", "over"], 2, b"over/z.txt:needle z\n", LIMITED)
    finally:
        broker.stop()


def main():
    version = subprocess.run([BROKER, "--version"], capture_output=True, text=True, timeout=25)
    assert version.stdout.strip() == VERSION, version.stdout
    temporary, home = fixture()
    try:
        broker = Broker(home)
        try:
            recorded_rows(broker, home, REFERENCE)
            listing = next(row for row in REFERENCE["rows"] if row["argv"] == ["--files"])
            stdout, response = broker.run(listing["argv"], stdin="é\r\nignored".encode(), early=1)
            outcome = invoked(response)
            assert outcome["capability"] == "ripgrep.search-workspace", response
            assert (stdout, status_of(outcome["result"])) == (listing["stdout"].encode(), listing["status"]), response
            print("rg --files lists the workspace while the pipe stays open")
            stdout, response = broker.run(["needle", "src/a.rs"], stdin=b"needle from stdin\n")
            assert invoked(response)["capability"] == "ripgrep.search-workspace", response
            assert stdout == b"needle one\n", (stdout, response)
            stdout, response = broker.run(["needle", "-"], stdin=b"needle from stdin\n")
            assert invoked(response)["capability"] == "ripgrep.search", response
            assert stdout == b"needle from stdin\n", (stdout, response)
            print("a PATH with piped stdin searches the PATH; - searches stdin")
            for flags, expected in (
                ([], b"needle\n"), (["-m", "1"], b"needle\n"), (["-l"], b"<stdin>\n"),
                (["-C", "2"], b"one\nneedle\nother\n"),
            ):
                stdout, response = broker.run([*flags, "needle"], stdin=b"one\nneedle\nother\n", early=len(expected))
                assert (stdout, status_of(invoked(response)["result"])) == (expected, 0), (flags, stdout, response)
                print(f"rg {' '.join([*flags, 'needle'])}: printed while its writer was still open")
        finally:
            broker.stop()
        budget = sum(len(text.encode()) for text in REFERENCE["files"].values()) // 2
        broker = Broker(home, {"maxReadBytesPerCall": budget, "maxReadBytesPerInvocation": budget})
        try:
            stdout, response = broker.run(["needle", "."])
            result = invoked(response)["result"]
            assert result["outcome"] != "Succeeded" and result.get("exitStatus") is None, response
            print(f"a {budget}-byte read budget refuses `rg needle .`: {result['outcome']}, {result.get('error')}")
        finally:
            broker.stop()
        long_lines(home)
    finally:
        temporary.cleanup()
    globs_and_counts()


if __name__ == "__main__":
    try:
        main()
    except (AssertionError, OSError, subprocess.TimeoutExpired) as error:
        print(f"broker verification failed: {error}", file=sys.stderr)
        raise SystemExit(1)
