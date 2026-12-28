"""TCP differential streaming, background effects and transfer-failure checks."""

import argparse
import asyncio
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from hashlib import sha256
from http.client import HTTPConnection, IncompleteRead, RemoteDisconnected
from importlib.util import module_from_spec, spec_from_file_location
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import runpy
import socket
import struct
import sys
import time
from unittest.mock import patch


CONTEXT = runpy.run_path(str(Path(__file__).with_name("verify-v178-http-a3-context.py")))
SERVER = CONTEXT["SERVER"]


def serve(source, port):
    import uvicorn

    spec = spec_from_file_location("v178_stream_reference", source)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    app = module.create_app()
    observed = 0

    def events():
        nonlocal observed
        log = app.state.reference["events"]
        for label in log[observed:]:
            print(label, flush=True)
        observed = len(log)

    async def wrapper(scope, receive, send):
        stream_frames = 0

        async def tracked(message):
            nonlocal stream_frames
            events()
            if message["type"] == "http.response.body" and os.getenv("PYR_A4_REFERENCE_FAIL") == "1":
                raise OSError("injected transport failure")
            if message["type"] == "http.response.body" and scope.get("path") == "/stream":
                stream_frames += 1
                if str(stream_frames) == os.getenv("PYR_A4_REFERENCE_FAIL_STREAM_STEP"):
                    raise OSError("injected stream write failure")
                if (hold := os.getenv("PYR_A4_REFERENCE_HOLD_MS")) is not None:
                    await asyncio.sleep(int(hold) / 1000)
            if message["type"] == "http.response.body" and scope.get("path") == "/background":
                if (hold := os.getenv("PYR_A4_REFERENCE_HOLD_BACKGROUND_MS")) is not None:
                    print("wire:queued:1", flush=True)
                    await asyncio.sleep(int(hold) / 1000)
            await send(message)
            if message["type"] == "http.response.body" and not message.get("more_body", False):
                print("wire:final-accepted", flush=True)

        try:
            await app(scope, receive, tracked)
        finally:
            events()

    class ObservedServer(uvicorn.Server):
        def handle_exit(self, sig, frame):
            # Keep the Python harness alive through async-generator finalization.
            self.should_exit = True

    ObservedServer(uvicorn.Config(wrapper, host="127.0.0.1", port=port, http="h11", ws="none",
                                  access_log=False, log_level="error")).run()
    events()


def read_head(reader):
    status = reader.readline()
    if not status:
        raise RemoteDisconnected()
    headers = {}
    while (line := reader.readline()) not in (b"\r\n", b""):
        name, value = line.split(b":", 1)
        headers.setdefault(name.decode().lower(), []).append(value.strip().decode())
    return int(status.split()[1]), headers


def read_stream(reader):
    chunks = []
    while line := reader.readline():
        size = int(line.strip(), 16)
        if not size:
            assert reader.readline() == b"\r\n"
            return chunks
        data = reader.read(size)
        assert len(data) == size and reader.read(2) == b"\r\n"
        chunks.append(data)
    raise IncompleteRead(b"".join(chunks))


def get_stream(port):
    with socket.create_connection(("127.0.0.1", port), timeout=12) as conn:
        conn.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        with conn.makefile("rb") as reader:
            status, headers = read_head(reader)
            assert status == 200 and headers["transfer-encoding"] == ["chunked"], headers
            parts = read_stream(reader)
    return status, headers["content-type"], headers["x-reference-framework"], [
        (len(chunk), sha256(chunk).hexdigest()) for chunk in parts]


def post(port):
    with closing(HTTPConnection("127.0.0.1", port, timeout=10)) as conn:
        conn.request("POST", "/background", headers={"Connection": "close"})
        reply = conn.getresponse()
        body = reply.read()
        return reply.status, reply.getheader("content-type"), reply.getheader("content-length"), body.decode()


def traced(log):
    data = log.read_text()
    for marker in ("AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:"):
        assert marker not in data, data
    return data.splitlines()


def wait(log, match):
    until = time.monotonic() + 8
    while not any(line.startswith(match) for line in traced(log)):
        assert time.monotonic() < until, log.read_text()
        time.sleep(0.005)


def check_order(lines, event_count, background):
    relevant = [line for line in lines if line.startswith(("stream:", "background:", "wire:final-accepted"))]
    assert [line for line in relevant if line.startswith("stream:")] == ["stream:chunk"] * event_count + ["stream:closed"]
    calls = [line for line in relevant if line.startswith("background:")]
    assert calls == background, relevant
    position = next(index for index, line in enumerate(relevant) if line.startswith("background:"))
    assert relevant[position - 1].startswith("wire:final-accepted"), relevant


def compare(reference, native, out, background):
    results = []
    for profile, command in (("cpython", reference), ("native", native)):
        log = out / f"{profile}.log"
        with SERVER(command, log) as port:
            stream = get_stream(port)
            wait(log, "stream:closed")
            reply = post(port)
            wait(log, background[-1])
        results.append((stream, reply))
        lines = traced(log)
        check_order(lines, len(stream[3]), background)
        if profile == "native":
            assert lines.count("app:drop:stream") == 1 and lines.count("app:drop:background") == 1, lines
            assert lines.index("app:drop:background") < lines.index("app:shutdown"), lines
    assert results[0] == results[1], results
    return results[1]


def fault(reference, native, out):
    verdicts = []
    for profile, command, variable in (
        ("cpython", reference, "PYR_A4_REFERENCE_FAIL"), ("native", native, "PYR_HTTP_A4_FAIL_FRAME"),
    ):
        log = out / f"{profile}-failure.log"
        incomplete = False
        with patch.dict(os.environ, {variable: "1"}), SERVER(command, log) as port:
            with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
                client.request("POST", "/background", headers={"Connection": "close"})
                try:
                    response = client.getresponse()
                    assert response.status == 202
                    response.read()
                except (IncompleteRead, RemoteDisconnected, ConnectionResetError):
                    incomplete = True
            if profile == "native":
                wait(log, "app:drop:background")
        lines = traced(log)
        assert incomplete and not any(line.startswith("background:") for line in lines), lines
        if profile == "native":
            assert lines.count("app:cancel:background") == lines.count("app:drop:background") == 1, lines
        verdicts.append(incomplete)
    return verdicts


def stop_stream(command, out, profile):
    native = profile == "native"
    log = out / f"{profile}-disconnect.log"
    hold = "PYR_HTTP_A4_HOLD_MS" if native else "PYR_A4_REFERENCE_HOLD_MS"
    with patch.dict(os.environ, {hold: "300"}), SERVER(command, log) as port:
        with socket.create_connection(("127.0.0.1", port), timeout=5) as client:
            client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            client.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            with client.makefile("rb") as reader:
                assert read_head(reader)[0] == 200
                size = int(reader.readline(), 16)
                chunk = reader.read(size)
                assert len(chunk) == size and reader.read(2) == b"\r\n"
                if native:
                    wait(log, "wire:queued:2:")
        if native:
            wait(log, "app:drop:stream")
        assert post(port)[0] == 202
    lines = traced(log)
    assert lines.count("stream:closed") == 1, lines
    if native:
        assert lines.count("app:cancel:stream") == lines.count("app:drop:stream") == 1
        assert not any(line.startswith("wire:accepted:2") for line in lines), lines
        assert lines.index("app:drop:stream") < lines.index("app:shutdown")
    return len(chunk)


def stop_background(reference, native, out):
    observed = {}
    for label, command, variable in (("cpython", reference, "PYR_A4_REFERENCE_HOLD_BACKGROUND_MS"),
                                    ("native", native, "PYR_HTTP_A4_HOLD_MS")):
        log = out / f"{label}-background-disconnect.log"
        with patch.dict(os.environ, {variable: "500"}), SERVER(command, log) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as client:
                client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                client.sendall(b"POST /background HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
                with client.makefile("rb") as reader:
                    status, headers = read_head(reader)
                    assert status == 202 and headers["content-length"] == ["17"], headers
                    wait(log, "wire:queued:1")
            wait(log, "background:second")
        lines = traced(log)
        callbacks = [line for line in lines if line.startswith("background:")]
        assert callbacks == ["background:first", "background:second"], lines
        if label == "native":
            assert lines.count("wire:final-skipped") == lines.count("app:drop:background") == 1, lines
            assert not any(line.startswith(("wire:final-accepted", "app:cancel:background")) for line in lines), lines
            assert lines.index("wire:final-skipped") < lines.index("background:first")
            assert lines.index("background:second") < lines.index("app:drop:background") < lines.index("app:shutdown")
        observed[label] = callbacks
    return observed


def stream_fault(reference, native, out):
    results = {}
    for label, command, variable in (("cpython", reference, "PYR_A4_REFERENCE_FAIL_STREAM_STEP"),
                                    ("native", native, "PYR_HTTP_A4_FAIL_FRAME")):
        log = out / f"{label}-stream-failure.log"
        with patch.dict(os.environ, {variable: "2"}), SERVER(command, log) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as client:
                client.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                with client.makefile("rb") as reader:
                    status, headers = read_head(reader)
                    assert status == 200 and headers["transfer-encoding"] == ["chunked"], headers
                    try:
                        read_stream(reader)
                    except IncompleteRead as incomplete:
                        results[label] = incomplete.partial.hex()
                    else:
                        raise AssertionError("post-publication fault completed the response")
        lines = traced(log)
        assert lines.count("stream:closed") == 1, lines
        if label == "native":
            assert lines.count("app:cancel:stream") == lines.count("app:drop:stream") == 1, lines
            assert not any(line.startswith("wire:accepted:2") for line in lines), lines
    assert results["cpython"] == results["native"] == b"first\n".hex(), results
    return results


def shutdown(reference, native, out):
    selected = {}
    for label, command, variable in (("cpython", reference, "PYR_A4_REFERENCE_HOLD_BACKGROUND_MS"),
                                    ("native", native, "PYR_HTTP_A4_HOLD_MS")):
        log = out / f"{label}-shutdown.log"
        with patch.dict(os.environ, {variable: "300"}), ThreadPoolExecutor(max_workers=1) as pool:
            with SERVER(command, log) as port:
                pending = pool.submit(post, port)
                wait(log, "wire:queued:1")
                assert not pending.done()
            assert pending.result()[0] == 202
        lines = traced(log)
        actual = [line for line in lines if line.startswith(
            ("wire:final-accepted", "background:", "app:drop:background", "app:shutdown"))]
        expected = ["wire:final-accepted", "background:first", "background:second", "app:shutdown"]
        if label == "native":
            expected[0] += ":1"
            expected.insert(3, "app:drop:background")
        assert actual == expected, lines
        selected[label] = actual
    return selected


def backpressure(native, out, expected):
    log = out / "native-slow-reader.log"
    with patch.dict(os.environ, PYR_HTTP_A4_TEST_SNDBUF="4096"), SERVER(native, log) as port:
        with socket.socket() as client:
            client.settimeout(20)
            client.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
            client.connect(("127.0.0.1", port))
            client.sendall(b"GET /stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            wait(log, "wire:queued:2:")
            # Stop reading after the peer's window and the server send buffer
            # have filled. The pending chunk must keep its sole owner.
            time.sleep(0.15)
            before = traced(log)
            assert "wire:accepted:2" not in before, before
            assert not any(line.startswith("wire:queued:3:") for line in before), before
            with client.makefile("rb") as reader:
                assert read_head(reader)[0] == 200
                body = read_stream(reader)
    assert [(len(chunk), sha256(chunk).hexdigest()) for chunk in body] == expected
    lines = traced(log)
    assert lines.count("app:drop:stream") == lines.count("stream:closed") == 1
    return sum(map(len, body))


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve(Path(sys.argv[2]), int(sys.argv[3]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--failure", action="store_true")
    parser.add_argument("--backpressure", action="store_true")
    parser.add_argument("--callback-error", action="store_true")
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True)
    reference = [sys.executable, "-u", __file__, "--serve", str(args.source)]
    native = [str(args.native.resolve())]
    with patch.dict(os.environ, PYR_HTTP_A4_TRACE="1"):
        stream, reply = compare(reference, native, args.out,
                                ["background:first"] if args.callback_error else ["background:first", "background:second"])
        result = {"stream": stream, "reply": reply}
        if args.callback_error:
            assert "app:background-error" in traced(args.out / "native.log")
        if args.failure:
            result["transport_failure"] = fault(reference, native, args.out)
            first_chunks = [stop_stream(reference, args.out, "cpython"), stop_stream(native, args.out, "native")]
            assert first_chunks[0] == first_chunks[1]
            result["real_disconnect_first_chunk_bytes"] = first_chunks[1]
            result["background_disconnect"] = stop_background(reference, native, args.out)
            result["stream_post_publish_failure"] = stream_fault(reference, native, args.out)
            result["shutdown"] = shutdown(reference, native, args.out)
        if args.backpressure:
            result["slow_reader_bytes"] = backpressure(native, args.out, stream[3])
    (args.out / "tcp.json").write_text(json.dumps(result, indent=2) + "\n")
    print("TCP chunk boundaries, response metadata and background effect order passed")


if __name__ == "__main__":
    main()
