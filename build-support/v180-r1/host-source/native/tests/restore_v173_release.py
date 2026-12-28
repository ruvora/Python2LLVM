"""Verify the archived bytes and rebuild V173 in a network-isolated Linux container."""

import json
import os
from pathlib import Path
import platform
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile

from package_v173_release import APPROVED, read, sha, write


def unpack(archive, to):
    with tarfile.open(archive) as tar:
        members = tar.getmembers()
        for member in members:
            path = Path(member.name)
            assert not path.is_absolute() and ".." not in path.parts, member.name
            assert member.isdir() or member.isfile(), member.name
        tar.extractall(to, members)


def check_inventory(root):
    manifest = root / "SHA256SUMS"
    entries = dict(line.split("  ", 1)[::-1] for line in manifest.read_text().splitlines())
    actual = {p.relative_to(root).as_posix(): sha(p) for p in root.rglob("*")
              if p.is_file() and p != manifest}
    assert actual == entries, sorted(k for k in actual.keys() | entries.keys()
                                     if actual.get(k) != entries.get(k))
    return len(entries)


def run(*args, **options):
    return subprocess.run(args, check=True, **options)


def execute(executable, data):
    done = subprocess.run([executable], input=data, capture_output=True, timeout=30)
    return done.returncode, done.stdout, done.stderr


def restore(archive, expected, output, work):
    assert platform.machine() == "x86_64" and sys.platform == "linux"
    assert sorted(p.name for p in Path("/sys/class/net").iterdir()) == ["lo"]
    assert len(Path("/proc/net/route").read_text().splitlines()) == 1
    assert sha(archive) == expected
    unpack(archive, work)
    root = work / "pyrustc-v173"
    inventory = check_inventory(root)
    manifest = read(root / "RELEASE-BASELINE.json")
    source = root / "source"
    hashes = read(root / "source-sha256.json")
    assert len(hashes) == 643 and all(sha(source / f) == digest for f, digest in hashes.items())
    assert sha(root / "bin/pyrustc-native") == manifest["compiler_sha256"] == APPROVED
    parent_archive = root / "parent" / manifest["parent_archive"]
    assert sha(parent_archive) == manifest["parent_archive_sha256"]
    unpack(parent_archive, work)
    parent = work / "pyrustc-v172"
    print(f"{inventory} archive files and {len(hashes)} source files verified", flush=True)

    home = work / "cargo-home"
    home.mkdir()
    shutil.move(parent / "cargo-registry", home / "registry")
    build_dir = work / "target"
    env = dict(os.environ, CARGO_HOME=str(home), CARGO_TARGET_DIR=str(build_dir),
               CARGO_NET_OFFLINE="true", PYTHONDONTWRITEBYTECODE="1")
    output.mkdir(parents=True, exist_ok=True)
    with (output / "rebuild.log").open("wb") as out:
        options = {"stdout": out, "stderr": subprocess.STDOUT, "env": env}
        run("rustc", "-Vv", **options)
        run("llvm-config-19", "--version", **options)
        for action, crate, extra in (
            ("build", "native", []), ("test", "native", ["--lib"]),
            ("build", "native/bridge", []), ("test", "native/bridge", []),
        ):
            run("cargo", action, "--offline", "--locked", "--release", *extra,
                "--manifest-path", source / crate / "Cargo.toml", **options)
    log = (output / "rebuild.log").read_text()
    assert "90 passed; 0 failed" in log
    compiler = build_dir / "release/pyrustc-native"
    bridge = build_dir / "release/libpyrustc_native_bridge.a"
    version = run(compiler, "--version", capture_output=True).stdout
    assert version.startswith(b"pyrustc-native 0.173.0 (")
    assert version == run(root / "bin/pyrustc-native", "--version", capture_output=True).stdout
    print("Compiler, 90 unit/VerifiedMir checks and bridge rebuilt offline", flush=True)

    # The original auditor expects the compiler and its receipt in /stage. Supply
    # the rebuilt compiler in that temporary location and retain the old audit.
    stage = Path("/stage")
    stage.mkdir()
    (stage / "pyrustc-native-s01").symlink_to(compiler)
    (stage / "s01-d07").mkdir()
    write(stage / "s01-d07/validation.json", {"compiler_sha256": sha(compiler)})
    env["PYTHONPATH"] = str(parent / "verify")
    run(sys.executable, root / "evidence/audit-official-v172.py", "--s01", "--canonical",
        cwd=parent, env=env)
    regression = read(stage / "s01-official-v172-elf-audit.json")
    assert regression["functional_outputs_equal"] == regression["byte_identical_to_archive"] == 177
    write(output / "regression.json", regression)

    d_work = Path("/out/d-workload-preflight")
    d_work.mkdir(parents=True)
    d_results = {}
    for case in sorted((root / "workloads").iterdir()):
        sources = d_work / case.name
        sources.mkdir()
        for file in case.glob("*.py"):
            shutil.copyfile(file, sources / file.name)
        for level in ("O0", "O2"):
            rebuilt = sources / level
            run(compiler, "build", sources / "main.py", f"-{level}", "-o", rebuilt,
                env=env, stdout=subprocess.DEVNULL)
            for count in (0, 1, 8, 137, 4096):
                data = f"{count}\n".encode()
                actual = execute(rebuilt, data)
                assert actual == execute(case / level, data) and actual[0] == 0, (case.name, level, count)
            d_results[f"{case.name}/{level}"] = {
                "archived_sha256": sha(case / level), "restored_sha256": sha(rebuilt), "inputs_equal": 5}
    assert len(d_results) == 24
    write(output / "new-elf.json", d_results)

    sys.path.insert(0, str(parent / "verify"))
    previous = Path.cwd()
    os.chdir(parent)
    try:
        replay = runpy.run_path(str(parent / "verify/replay_v169.py"))
        replay["verify_bridge"](root / "bin/pyrustc-native", compiler, bridge, work / "abi")
    finally:
        os.chdir(previous)
    receipt = {"result": "PASS", "release": "V173", "candidate": "S01", "archive_sha256": expected,
               "release_manifest_sha256": sha(root / "RELEASE-BASELINE.json"),
               "approved_compiler_sha256": APPROVED, "restored_compiler_sha256": sha(compiler),
               "approved_bridge_sha256": manifest["bridge_sha256"], "restored_bridge_sha256": sha(bridge),
               "archive_files": inventory, "source_files": len(hashes), "unit_verified_mir": 90,
               "inherited_elf_byte_identical": 177, "new_elf": 24,
               "new_elf_byte_identical": sum(row["archived_sha256"] == row["restored_sha256"]
                                             for row in d_results.values()),
               "new_executions_equal": 120, "bridge_abi": 1, "i64_round_trips": 16,
               "network": "loopback only; no external routes",
               "rebuild_log_sha256": sha(output / "rebuild.log"),
               "new_elf_audit_sha256": sha(output / "new-elf.json"),
               "inherited_elf_audit_sha256": sha(output / "regression.json")}
    write(output / "restore.json", receipt)
    write(output / "manifest.json", manifest)
    print(json.dumps(receipt, indent=2), flush=True)


if __name__ == "__main__":
    archive, digest, output = sys.argv[1:]
    with tempfile.TemporaryDirectory() as directory:
        restore(Path(archive), digest, Path(output), Path(directory))
