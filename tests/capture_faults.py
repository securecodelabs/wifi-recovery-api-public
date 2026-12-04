#!/usr/bin/env python3
"""Linux admission fault tests against the actual API guardian and HTTP server."""
import argparse
import json
import os
import sqlite3
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

WRAPPER = r'''#!/usr/bin/env python3
import json, os, signal, sys, time
from pathlib import Path
root = Path(os.environ["CAPTURE_FAULT_ROOT"])
if "--version" in sys.argv:
    print("wifi-cap2hashcat " + (root / "version").read_text())
    sys.exit(0)
mode = (root / "mode").read_text()
source = Path(sys.argv[1])
report = Path(sys.argv[sys.argv.index("--report") + 1])
(root / "child").write_text(json.dumps({"pid":os.getpid(),"source":str(source),"report":str(report)}))
if mode in ("wait", "timeout"):
    time.sleep(120)
if mode == "io-error":
    print("error: Publish /private/report.json: Permission denied", file=sys.stderr)
    sys.exit(1)
if mode == "argument-error":
    print("error: unexpected argument", file=sys.stderr)
    sys.exit(2)
if mode == "no-report":
    sys.stdout.buffer.write((root / "hashes").read_bytes())
    sys.exit(0)
data = json.loads((root / "report").read_text())
data["source"] = str(source)
data["input_bytes"] = source.stat().st_size
if mode == "bad-identity": data["input_bytes"] += 1
if mode == "bad-version": data["converter_version"] = "99.0.0"
if mode == "bad-options": data["selected_bssid"] = "021122334455"
if mode == "bad-count": data["exports"] *= 2
if mode == "empty": data["exports"] = []
report.write_text(json.dumps(data))
if mode == "report-overflow":
    with report.open("ab") as stream: stream.write(b" " * (32 * 1024 * 1024))
if mode == "malformed-report": report.write_text("{")
if mode == "malformed-hashes": sys.stdout.buffer.write(b"not-hashes\n")
elif mode == "hash-overflow": sys.stdout.buffer.write(b"X" * (8 * 1024 * 1024 + 1))
elif mode != "empty": sys.stdout.buffer.write((root / "hashes").read_bytes())
if mode in ("stderr-overflow", "both-overflow"):
    for _ in range(129):
        sys.stderr.buffer.write(b"X" * 1024)
        if mode == "both-overflow": sys.stdout.buffer.write(b"X" * 65536)
sys.exit(2 if mode == "empty" else 0)
'''


def request(url, path, body=None, headers=None, expected=200):
    req = urllib.request.Request(url + path, data=body, headers=headers or {})
    try:
        response = urllib.request.urlopen(req, timeout=90)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        value = json.loads(response.read())
        assert response.status == expected, (response.status, value)
        return value


def multipart(data):
    boundary = uuid.uuid4().hex
    metadata = json.dumps({"search": {"mode": "mask", "masks": [{"kind": "mask", "value": "ABCDEF12"}]}})
    body = (f'--{boundary}\r\nContent-Disposition: form-data; name="metadata"\r\n\r\n{metadata}\r\n'
            f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="input"\r\n\r\n').encode()
    return body + data + f'\r\n--{boundary}--\r\n'.encode(), {"Content-Type": f"multipart/form-data; boundary={boundary}"}


def wait_ready(process, url):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        assert process.poll() is None, "API exited during startup"
        try:
            request(url, "/readyz")
            return
        except (OSError, AssertionError):
            time.sleep(.1)
    raise TimeoutError("API did not start")


def spawn(args, root, extra=()):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    argv = [args.api, "--listen", f"127.0.0.1:{port}", "--data-dir", str(root / "data"),
            "--engine", args.engine, "--wordlists", args.wordlists, "--wordlists-config", args.catalog,
            "--converter", str(root / "converter"), "--backend", "cpu", "--cpu-threads", "1", *extra]
    with (root / "api.log").open("ab") as log:
        process = subprocess.Popen(argv, stdout=log, stderr=log,
                                   env={**os.environ, "CAPTURE_FAULT_ROOT": str(root)})
    wait_ready(process, url)
    return process, url


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=30)


def assert_clean(root, url):
    assert request(url, "/v2/jobs")["total"] == "0"
    assert not list((root / "data/staging").iterdir())
    assert not list((root / "data/jobs").iterdir())


def admission_failures(args, root, data):
    (root / "mode").write_text("normal")
    for flags, content, expected in [
        (["--max-capture-bytes", "1"], data, 400),
        (["--max-hash-bytes", "1"], (root / "hashes").read_bytes(), 400),
        (["--free-reserve-bytes", str(2**64 - 1)], data, 507),
    ]:
        process, url = spawn(args, root, flags)
        try:
            body, headers = multipart(content)
            request(url, "/v2/jobs", body, headers, expected)
            assert_clean(root, url)
        finally:
            stop(process)
    process, url = spawn(args, root)
    try:
        with sqlite3.connect(root / "data/jobs.sqlite3") as connection:
            connection.execute("CREATE TRIGGER reject_job BEFORE INSERT ON jobs BEGIN SELECT RAISE(FAIL, 'injected commit failure'); END")
        body, headers = multipart(data)
        request(url, "/v2/jobs", body, headers, 500)
        assert_clean(root, url)
        with sqlite3.connect(root / "data/jobs.sqlite3") as connection:
            connection.execute("DROP TRIGGER reject_job")
    finally:
        stop(process)


def lost_response(args, root, data):
    """Closing HTTP is not cancellation; completed admission remains replayable."""
    process, url = spawn(args, root, ["--max-jobs", "1"])
    try:
        (root / "mode").write_text("normal")
        body, headers = multipart(data)
        key = str(uuid.uuid4())
        headers["Idempotency-Key"] = key
        port = int(url.rsplit(":", 1)[1])
        with socket.create_connection(("127.0.0.1", port)) as connection:
            raw = f"POST /v2/jobs HTTP/1.1\r\nHost: localhost\r\nContent-Length: {len(body)}\r\n"
            raw += "".join(f"{name}: {value}\r\n" for name, value in headers.items())
            connection.sendall(raw.encode() + b"\r\n" + body)
            # Wait for the owned conversion to start before losing the response.
            deadline = time.monotonic() + 5
            while not (root / "child").exists():
                assert time.monotonic() < deadline
                time.sleep(.02)
        deadline = time.monotonic() + 10
        while request(url, "/v2/jobs")["total"] != "1":
            assert time.monotonic() < deadline
            time.sleep(.05)
        original = request(url, "/v2/jobs")["jobs"][0]
        replay = request(url, "/v2/jobs", body, headers)
        assert replay["id"] == original["id"]
        # A full store still replays accepted work, but rejects new admission.
        headers["Idempotency-Key"] = str(uuid.uuid4())
        request(url, "/v2/jobs", body, headers, 429)
    finally:
        stop(process)


def cancellation(args, root, data):
    (root / "mode").write_text("wait")
    (root / "child").unlink(missing_ok=True)
    process, url = spawn(args, root)
    body, headers = multipart(data)
    port = int(url.rsplit(":", 1)[1])
    with socket.create_connection(("127.0.0.1", port)) as connection:
        raw = f"POST /v2/previews HTTP/1.1\r\nHost: localhost\r\nContent-Length: {len(body)}\r\n"
        raw += "".join(f"{name}: {value}\r\n" for name, value in headers.items())
        connection.sendall(raw.encode() + b"\r\n" + body)
        deadline = time.monotonic() + 10
        while not (root / "child").exists():
            assert time.monotonic() < deadline
            time.sleep(.05)
        child = json.loads((root / "child").read_text())
        assert Path(child["source"]).is_file(), "Source removed while child was alive"
        assert len(list((root / "data/staging").iterdir())) == 2
        stop(process)
        assert not Path(child["source"]).exists()
        assert not Path(f"/proc/{child['pid']}").exists(), "Converter was not reaped"
    process, url = spawn(args, root)
    try:
        assert_clean(root, url)
    finally:
        stop(process)


def main():
    parser = argparse.ArgumentParser()
    for name in ("api", "engine", "wordlists", "converter", "catalog"):
        parser.add_argument("--" + name, required=True)
    args = parser.parse_args()
    fixture = Path(__file__).parent / "fixtures/pcapng-full.pcapng"
    data = fixture.read_bytes()
    with tempfile.TemporaryDirectory(prefix="capture-faults-") as temporary:
        root = Path(temporary)
        version = subprocess.check_output([args.converter, "--version"], text=True).strip().split()[-1]
        (root / "version").write_text(version)
        subprocess.run([args.converter, str(fixture), "--output", str(root / "hashes"), "--report", str(root / "report")], check=True, capture_output=True)
        wrapper = root / "converter"
        wrapper.write_text(WRAPPER)
        wrapper.chmod(0o700)
        (root / "mode").write_text("normal")
        process, url = spawn(args, root)
        try:
            for mode in ("no-report", "malformed-report", "malformed-hashes", "bad-identity", "bad-version", "bad-options", "bad-count", "argument-error", "io-error", "report-overflow", "hash-overflow", "stderr-overflow", "both-overflow", "empty", "timeout"):
                (root / "mode").write_text(mode)
                body, headers = multipart(data)
                value = request(url, "/v2/jobs", body, headers, 400 if mode == "empty" else 500)
                assert "/private" not in str(value) and "source.capture" not in str(value)
                assert str(root) not in str(value)
                assert_clean(root, url)
                print("passed:", mode, flush=True)
        finally:
            stop(process)
        cancellation(args, root, data)
        print("passed: shutdown reaping and restart", flush=True)
        admission_failures(args, root, data)
        print("passed: format limits, disk reserve and commit cleanup", flush=True)
        (root / "child").unlink(missing_ok=True)
        lost_response(args, root, data)
        print("passed: accepted response loss replay", flush=True)


if __name__ == "__main__":
    main()
