"""Linux isolation and evidence helpers for release service measurements."""

from contextlib import contextmanager
import ctypes
from hashlib import file_digest
import json
import os
from pathlib import Path
import resource
import socket
import subprocess
import time


def digest(path):
    with Path(path).open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def load(path):
    return json.loads(Path(path).read_bytes())


def dump(path, value):
    Path(path).write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def pin_pair(server_cpu, client_cpu):
    assert os.sched_getaffinity(0) == {server_cpu, client_cpu}
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    assert not os.environ.get("PYRUSTC_HTTP_LOG")
    siblings = Path(f"/sys/devices/system/cpu/cpu{server_cpu}/topology/thread_siblings_list").read_text().strip()
    for group in siblings.split(","):
        first, _, last = group.partition("-")
        assert not int(first) <= client_cpu <= int(last or first), siblings
    os.sched_setaffinity(0, {client_cpu})


@contextmanager
def server(command, log, cpu):
    def configure():
        os.sched_setaffinity(0, {cpu})
        resource.setrlimit(resource.RLIMIT_STACK, (8 * 1024 * 1024,) * 2)

    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    argv = [value.replace("{port}", str(port)) for value in map(str, command)]
    with Path(log).open("wb") as output, subprocess.Popen(
        argv, stdout=output, stderr=output, preexec_fn=configure,
    ) as process:
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=1):
                        break
                except ConnectionRefusedError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError(f"server failed to start: {log}") from None
                    time.sleep(0.02)
            yield port, process.pid
        finally:
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
        allowed = (0, -15) if Path(argv[0]).name.startswith("python") else (0,)
        assert process.returncode in allowed, (argv, log)


def process_clock(pid):
    clock = ctypes.c_int()
    result = ctypes.CDLL("libc.so.6").clock_getcpuclockid(pid, ctypes.byref(clock))
    if result:
        raise OSError(result, os.strerror(result))
    return clock.value


def peak_rss(pid):
    return int(next(line.split()[1] for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                    if line.startswith("VmHWM:")))
