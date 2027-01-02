"""Rebuild C12 and compare its intended nullable retain against the approved ELF."""
from argparse import ArgumentParser
from hashlib import file_digest
import json
from pathlib import Path
import os
import re
import shutil
from statistics import median
import subprocess
from tempfile import TemporaryFile

from catalogs import interval

SOURCE = Path("/history/target/native-v172/r1/p09/bench-build/C12")
RELEASE = Path("/build/v140-r1/candidate/native/payload/bin/pyrustc-native")
APPROVED = Path("/build/v130-r1/candidate/native/payload/bin/pyrustc-native")
DIGESTS = {"approved": "75d0883cd6c5b8d06abde555cc189fd0b8406110ff3610a06a6466d4e5f14262",
           "candidate": "30c0074c473d4581bebaba9cc3e05f2363d2531af013c9b37693186a7817512f",
           "practical": "77c7aa72ecbac190371126c8e01bc2847a2fc5fcf4ac76987f906cb56980cf79",
           "same_c_storage": "4cc1eeb67fa092b1b5f1d16ec8103cd618c31934f2701f157ff9ee8f5650d434"}


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


PROBE = Path("/history/target/native-v160/stabilized-bench/peak-rss")
PROBE_HASH = "1fa52dc567c9d2e2e0d57c4e98f1e83bc3a3f121e1491ac8a241ab5b4a0608ca"


def run(path, count):
    with TemporaryFile() as source, TemporaryFile() as output:
        source.write(f"{count}\n".encode())
        source.seek(0)
        action = [(os.POSIX_SPAWN_DUP2, source.fileno(), 0), (os.POSIX_SPAWN_DUP2, output.fileno(), 1),
                  (os.POSIX_SPAWN_DUP2, output.fileno(), 2)]
        pid = os.posix_spawn(str(path), [str(path)], os.environ, file_actions=action)
        _, status, usage = os.wait4(pid, 0)
        output.seek(0)
        data = output.read().decode().strip()
        assert os.waitstatus_to_exitcode(status) == 0, data
        return round((usage.ru_utime + usage.ru_stime) * 1e9), int(data)


def measure(path, count, groups):
    expected = (count // 17) * sum(range(17)) + sum(range(count % 17))
    cpu = 0
    for _ in range(groups):
        idle, empty = run(path, 0)
        work, actual = run(path, count)
        assert (empty, actual) == (0, expected), path
        cpu += work - idle
    probe = subprocess.run([PROBE, path], input=f"{count}\n", capture_output=True, text=True, check=True)
    hwm, rss, pss = map(int, probe.stderr.split())
    assert int(probe.stdout.strip()) == expected
    return {"cpu_ns": cpu, "rss_kib": max(hwm, rss), "pss_kib": pss}


def compare(rows, arm, denominator, field):
    values = [row[arm][field] / row[denominator][field] for row in rows]
    return {"median": median(values), "interval": interval(values)}


def main(output):
    assert os.sched_getaffinity(0) == {4}, os.sched_getaffinity(0)
    output.mkdir(parents=True)
    source = Path("/out/bench-build/C12/source.py")
    source.parent.mkdir(parents=True)
    shutil.copyfile(SOURCE / "source.py", source)
    for arm, compiler in (("approved", APPROVED), ("candidate", RELEASE)):
        subprocess.run([compiler, "build", source, "-O2", "-o", output / arm], check=True)
    binaries = {arm: output / arm for arm in ("approved", "candidate")}
    binaries.update({arm: SOURCE / arm for arm in ("practical", "same_c_storage")})
    hashes = {role: digest(exe) for role, exe in binaries.items()}
    assert hashes == DIGESTS, hashes
    for arm in ("approved", "candidate"):
        llvm = (output / f"{arm}.ll").read_text()
        print(arm, "nullable retain branches", len(re.findall(r"br i1 [^\n]+%optional\.retain", llvm)), flush=True)

    assert digest(PROBE) == PROBE_HASH
    order = [list(binaries), list(reversed(binaries))]
    protocol = {"classification": "C12 only", "pairs": 30, "input": 300000, "groups": 120, "peak_probe_sha256": PROBE_HASH,
                "cpu": 4, "floor_ns_per_arm": 10000000, "order": order, "elfs": hashes}
    (output / "protocol.json").write_text(json.dumps(protocol, indent=2)+"\n")
    rows = []
    for index in range(protocol["pairs"]):
        rows.append({role: measure(binaries[role], protocol["input"], protocol["groups"]) for role in order[index % 2]})
    eligible = all(row[arm]["cpu_ns"] >= protocol["floor_ns_per_arm"] for row in rows for arm in binaries)
    result = {"classification": "C12 independent replay", "eligible": eligible, "samples": rows,
              "protocol_sha256": digest(output / "protocol.json"),
              "version_relative": {field: compare(rows, "candidate", "approved", field)
                                   for field in ("cpu_ns","rss_kib")},
              "historical_controls": {arm: {"cpu_efficiency": compare(rows, arm, "candidate", "cpu_ns"),
                                           "rss": compare(rows, "candidate", arm, "rss_kib")}
                                      for arm in ("practical", "same_c_storage")}}
    (output / "results.json").write_text(json.dumps(result, indent=2)+"\n")
    print({key: value for key,value in result.items() if key != "samples"}, flush=True)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    main(parser.parse_args().output)
