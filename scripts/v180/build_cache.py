import ast
from functools import cache
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

from product import digest


SCHEMA = 2
MAX_HEADER = 8 * 1024 * 1024
CALL = re.compile(r"^(\w+)\((.*)\)\s+=\s+(.*)$")
QUOTED = re.compile(r'"(?:[^"\\]|\\.)*"')
DESCRIPTOR = re.compile(r"^[^<,]*<(/[^>]+)>")
SYSCALLS = (
    "open,openat,openat2,execve,execveat,access,faccessat,faccessat2,"
    "newfstatat,stat,statx,lstat,readlink,readlinkat,chdir,fchdir,getcwd,getdents64"
)
VIRTUAL = (Path("/proc"), Path("/sys"), Path("/dev"))


def key(installation, manifest, profile, optimization):
    record = [SCHEMA, str(Path.cwd()), str(installation), str(manifest), digest(manifest), profile, optimization]
    return hashlib.sha256(json.dumps(record).encode()).hexdigest()


def normalize(path, cwd):
    return cwd / path


def traced_inputs(trace_dir, initial_cwd, scratch, seeds):
    paths = {path: (False, True) for path in seeds}

    @cache
    def temporary(path):
        return path.resolve().is_relative_to(scratch)

    def add(path, list_entries=False, present=None):
        if any(path.is_relative_to(root) for root in VIRTUAL) or temporary(path):
            return
        previous_list, previous_present = paths.get(path, (False, None))
        if present is not None and previous_present not in {None, present}:
            raise ValueError(f"build input appeared or disappeared: {path}")
        paths[path] = (previous_list or list_entries, previous_present if present is None else present)

    files = sorted(trace_dir.glob("trace.*"))
    if not files:
        raise ValueError("no build input trace")
    for trace in files:
        cwd = initial_cwd
        for line in trace.read_text(encoding="utf-8").splitlines():
            if line.startswith(("--- ", "+++ ")) or not line:
                continue
            call = CALL.fullmatch(line)
            if not call:
                raise ValueError("incomplete build input trace")
            name, args, result = call.groups()
            if name in {"getdents64", "fchdir"}:
                descriptor = DESCRIPTOR.match(args)
                if descriptor and not result.startswith("-1"):
                    path = Path(descriptor[1])
                    if name == "getdents64":
                        add(path, True, True)
                    else:
                        cwd = path
                continue
            written = name.startswith("open") and any(
                flag in args for flag in ("O_WRONLY", "O_RDWR", "O_CREAT", "O_TMPFILE")
            )
            candidate = QUOTED.search(args)
            if not candidate:
                raise ValueError("build input path could not be traced")
            name_bytes = ast.literal_eval("b" + candidate[0])
            if not name_bytes:
                continue  # AT_EMPTY_PATH on a descriptor for a previously opened file.
            if args[candidate.end():].startswith("..."):
                raise ValueError("truncated build input path")
            descriptor = DESCRIPTOR.match(args)
            parent = Path(descriptor[1]) if descriptor else cwd
            path = normalize(os.fsdecode(name_bytes), parent)
            if written:
                if not temporary(path) and not path.is_relative_to("/dev"):
                    raise ValueError("build wrote outside staging")
                continue
            if name in {"getcwd", "chdir"}:
                if not result.startswith("-1"):
                    cwd = path
                continue
            present = None
            if not name.startswith("readlink"):
                if not result.startswith("-1"):
                    present = True
                elif not name.startswith("execve") and result.startswith(("-1 ENOENT", "-1 ENOTDIR")):
                    present = False
            add(path, present=present)
            target = DESCRIPTOR.match(result)
            if name.startswith("open") and target and not result.startswith("-1"):
                add(Path(target[1]), present=True)
    return paths


def identity(path, list_entries, digests, started=None):
    link = os.readlink(path) if path.is_symlink() else None
    try:
        info = path.stat()
    except (FileNotFoundError, NotADirectoryError):
        return None
    resolved = str(path.resolve())
    mode = stat.S_IMODE(info.st_mode)
    if stat.S_ISREG(info.st_mode):
        if started is not None:
            if info.st_ctime_ns > started or any(
                ancestor.is_symlink() and ancestor.lstat().st_ctime_ns > started
                for ancestor in [path, *path.parents]
            ):
                raise ValueError(f"build input changed: {path}")
        signature = (info.st_dev, info.st_ino, info.st_ctime_ns, info.st_size)
        if signature not in digests:
            digests[signature] = digest(path)
        after = path.stat()
        if signature != (after.st_dev, after.st_ino, after.st_ctime_ns, after.st_size):
            raise ValueError(f"build input changed: {path}")
        return ["file", resolved, mode, link, digests[signature]]
    if stat.S_ISDIR(info.st_mode):
        if list_entries and started is not None and info.st_ctime_ns > started:
            raise ValueError(f"build directory changed: {path}")
        entries = sorted(os.listdir(path)) if list_entries else None
        return ["directory", resolved, mode, link, entries]
    raise ValueError("nonregular build input")


def restore(slot, output):
    try:
        descriptor = os.open(slot, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(descriptor, "rb") as stream:
            if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                return False
            line = stream.readline(MAX_HEADER + 1)
            if len(line) > MAX_HEADER or not line.endswith(b"\n"):
                return False
            envelope = json.loads(line)
            record = envelope["record"]
            if envelope["integrity"] != hashlib.sha256(encode(record)).hexdigest():
                return False
            if record["schema"] != SCHEMA or record["key"] != slot.name or not record["inputs"]:
                return False
            digests = {}
            for name, listing, expected in record["inputs"]:
                path = Path(name)
                if not path.is_absolute() or identity(path, listing, digests) != expected:
                    return False
            with output.open("wb") as target:
                shutil.copyfileobj(stream, target)
        if digest(output) == record["artifact"]:
            output.chmod(0o755)
            return True
    except (OSError, ValueError, KeyError, TypeError, RecursionError):
        pass
    output.unlink(missing_ok=True)
    return False


def encode(record):
    return json.dumps(record, separators=(",", ":"), sort_keys=True).encode()


def save(slot, artifact, paths, started):
    staged = None
    try:
        inputs = []
        digests = {}
        for path, (listing, present) in sorted(paths.items()):
            current = identity(path, listing, digests, started)
            if present is not None and (current is not None) != present:
                raise ValueError(f"build input appeared or disappeared: {path}")
            inputs.append([str(path), listing, current])
        record = {"schema": SCHEMA, "key": slot.name, "artifact": digest(artifact), "inputs": inputs}
        header = encode({"integrity": hashlib.sha256(encode(record)).hexdigest(), "record": record}) + b"\n"
        if len(header) > MAX_HEADER:
            return
        with tempfile.NamedTemporaryFile(prefix=".cache-", dir=slot.parent, delete=False) as stream:
            staged = Path(stream.name)
            stream.write(header)
            with artifact.open("rb") as src:
                shutil.copyfileobj(src, stream)
        os.replace(staged, slot)
    finally:
        if staged is not None:
            staged.unlink(missing_ok=True)


def traced_build(installation, manifest, cache_dir, scratch, executable, profile, optimization, inputs):
    """Return (status, child result). A missing result leaves the normal build path available."""
    cache_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    slot = cache_dir / key(installation, manifest, profile, optimization)
    if restore(slot, executable):
        return "hit", None
    tracer = Path("/usr/bin/strace")
    if not tracer.is_file():
        return "unavailable", None
    trace_dir = scratch / "witness"
    trace_dir.mkdir()
    temp = scratch / "tmp"
    temp.mkdir()
    cwd = Path.cwd()
    started = time.time_ns()
    result = subprocess.run(
        [tracer, "-ff", "-qq", "--seccomp-bpf", "-yy", "-s", "4096", "-e", f"trace={SYSCALLS}",
         "-o", trace_dir / "trace", "/usr/bin/python3", "-E", "-B", installation / "cli.py",
         "build", "--project", manifest, "-o", executable],
        env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TMPDIR": str(temp)},
        capture_output=True, encoding="utf-8", errors="replace", check=False,
    )
    if result.returncode:
        if result.stderr.startswith("strace:"):
            return "unavailable", None
        return "miss", result
    seeds = {*inputs, Path("/bin/sh"), Path("/lib64/ld-linux-x86-64.so.2"), Path("/etc/os-release")}
    try:
        paths = traced_inputs(trace_dir, cwd, scratch, seeds)
        save(slot, executable, paths, started)
    except (OSError, ValueError, SyntaxError, RuntimeError):
        return "uncached", result
    return "miss", result
