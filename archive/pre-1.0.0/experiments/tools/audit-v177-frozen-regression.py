"""Replay the archived V174 baseline with a frozen successor compiler."""
from hashlib import file_digest
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys


stage = Path("/results")
receipt = os.environ.get("PYRUSTC_AUDIT_RECEIPT", "r177-s17")
archives = Path("/approved")
v174, v173, v172 = (archives / f"pyrustc-v{version}" for version in (174, 173, 172))
compiler = Path("/frozen/r177-s13-compiler")


def sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def load(path):
    return json.loads(path.read_bytes())


def call(*args):
    process = subprocess.run(args, capture_output=True, timeout=95)
    if process.returncode:
        raise RuntimeError((args, process.stdout.decode(errors="replace"), process.stderr.decode(errors="replace")))
    return process


def outcome(program, count):
    p = subprocess.run([program], input=f"{count}\n".encode(), capture_output=True, timeout=15)
    return p.returncode, p.stdout, p.stderr


distribution = Path("/distribution")
baseline = load(distribution / "pyrustc-native-baseline.json")
manifest = load(v174 / "RELEASE-BASELINE.json")
if baseline["release"] in {"V175", "V176", "V177", "V178"}:
    baseline = {"release": "V174", "candidate": "S03", "archive": "pyrustc-v174-linux-x86_64.tar.gz",
                "archive_sha256": "87ffda946fc10222947722bb349053a6593648eca7253b824f2e21b627f480b5",
                "release_manifest_sha256": "3af0ba4d5f1b3b99f4bceb0134c6732910baad9b5b5acd72643c30d371a23f18",
                "compiler_sha256": "013cd16f113a6ef37fba2ca4ed1572dce5d982633feae4373e1d9fe28fc8a446"}
assert baseline["release"] == "V174" and baseline["candidate"] == "S03"
assert sha(distribution / baseline["archive"]) == baseline["archive_sha256"]
assert sha(v174 / "RELEASE-BASELINE.json") == baseline["release_manifest_sha256"]
assert sha(v174 / "bin/pyrustc-native") == baseline["compiler_sha256"] == manifest["compiler_sha256"]
assert sha(compiler) == os.environ.get(
    "PYRUSTC_AUDIT_COMPILER", "1f9fe475ac8a5efcec4a873c6adcd08cfb236e6209ab0c6fe45fa9076f262dab")
assert sha(v174 / "parent" / manifest["parent_archive"]) == manifest["parent_archive_sha256"]
parent = load(v173 / "RELEASE-BASELINE.json")
assert sha(v173 / "parent" / parent["parent_archive"]) == parent["parent_archive_sha256"]
assert sha(v173 / "bin/pyrustc-native") == parent["compiler_sha256"]
assert sha(v172 / "bin/pyrustc-native") == load(v172 / "RELEASE-BASELINE.json")["compiler_sha256"]

evidence_file = v174 / "evidence/s06-verified-release-evidence.json"
assert sha(evidence_file) == manifest["evidence_sha256"]
evidence = load(evidence_file)
runtime = evidence["runtime"]
environment_equal = (
    os.environ["PYRUSTC_AUDIT_IMAGE"] == runtime["toolchain_image"]
    and Path("/proc/sys/kernel/osrelease").read_text().strip() == runtime["kernel"]
    and all(sha(Path(path)) == digest for path, digest in runtime["runtime"].items())
)

legacy = Path("/stage")
legacy.mkdir()
(legacy / "pyrustc-native-s01").symlink_to(compiler)
(legacy / "s01-d07").mkdir()
(legacy / "s01-d07/validation.json").write_text(json.dumps({"compiler_sha256": sha(compiler)}))
os.chdir(v172)
sys.argv = [str(v173 / "evidence/audit-official-v172.py"), "--s01", "--canonical"]
runpy.run_path(sys.argv[0], run_name="__main__")
inherited = load(legacy / "s01-official-v172-elf-audit.json")
assert inherited["compiler_sha256"] == sha(compiler) and len(inherited["cases"]) == 177

scratch = Path("/out")
scratch.mkdir(exist_ok=True)
preflight = scratch / "d-workload-preflight"
preflight.mkdir()
old_d = load(v173 / "evidence/s01-d-program-elf/results.json")
d_rows = {}
for case in sorted((v173 / "workloads").iterdir()):
    directory = preflight / case.name
    directory.mkdir()
    for source in case.glob("*.py"):
        shutil.copyfile(source, directory / source.name)
    for opt in ("O0", "O2"):
        key = f"{case.name}/{opt}"
        original = case / opt
        assert sha(original) == old_d[key]["candidate"]
        rebuilt = directory / opt
        call(compiler, "build", directory / "main.py", f"-{opt}", "-o", rebuilt)
        outcomes = [outcome(rebuilt, n) == outcome(original, n) for n in (0, 1, 8, 137, 4096)]
        assert all(outcomes), key
        d_rows[key] = dict(archived_sha256=sha(original), rebuilt_sha256=sha(rebuilt), outputs_equal=len(outcomes))
assert len(d_rows) == 24
for filename in ("build-common-execution.py", "common-execution-driver.c", "common-execution-rust.rs"):
    shutil.copyfile(v173 / "evidence" / filename, scratch / filename)
shutil.copyfile(v173 / "evidence/d-workload-preflight/sanitizer-results.json", preflight / "sanitizer-results.json")
for code in ("D09", "D11"):
    directory = preflight / code
    call(compiler, "build", directory / "main.py", "-O0", "-o", directory / "native-O0")
call(sys.executable, scratch / "build-common-execution.py")
common = scratch / "common-execution-preflight/preflight.json"
common_equal = sha(common) == sha(v174 / "evidence/s06-v173-common-execution-audit.json")

e_dirs = {
    "E03": scratch / "e03-cross-module",
    "E04": scratch / "e04-relocation-preflight",
    "E07": scratch / "e07-mixed",
}
bridge = Path("/approved-bridge.a")
shutil.copyfile(v174 / "lib/libpyrustc_native_bridge.a", bridge)
assert sha(bridge) == manifest["bridge_sha256"]
approved_e = load(v174 / "evidence/s03-verified-evidence-audit/results.json")
e_programs = scratch / "compiled-e"
e_programs.mkdir()
e_rows = {}
for code, entry in sorted(manifest["workloads"].items()):
    source_dir = v174 / "workloads" / code
    destination = e_dirs.get(code, scratch)
    destination.mkdir(exist_ok=True)
    for source in source_dir.glob("*.py"):
        shutil.copyfile(source, destination / source.name)
    assert sha(destination / entry) == approved_e["cases"][code]["source_sha256"]
    original = source_dir / "approved"
    assert sha(original) == approved_e["cases"][code]["rebuilt_sha256"]
    rebuilt = e_programs / code
    bridge_args = ["--test-runtime-bridge", bridge] if code in ("E07", "E08") else []
    call(compiler, "build", destination / entry, "-O2", "-o", rebuilt, *bridge_args)
    outcomes = [outcome(rebuilt, n) == outcome(original, n) for n in (0, 1, 8, 137, 4096)]
    assert all(outcomes), code
    e_rows[code] = dict(archived_sha256=sha(original), rebuilt_sha256=sha(rebuilt), outputs_equal=len(outcomes))
    if code == "E06":
        shutil.copy2(rebuilt, stage / f"{receipt}-e06-rebuilt")
        shutil.copy2(original, stage / f"{receipt}-e06-approved")
    print(code, "identical" if sha(original) == sha(rebuilt) else "different ELF", flush=True)


def same(row):
    return row["archived_sha256"] == row["rebuilt_sha256"]


relative = {}
rebuilds = {
    "inherited": inherited["cases"],
    "v173": {name.removesuffix("/O2"): row for name, row in d_rows.items() if name.endswith("/O2")},
    "v174": e_rows,
}
for name, row in evidence["relative"].items():
    group, _, child = name.partition("/")
    rebuilt = rebuilds["v173"][child] if group == "v173" else rebuilds["inherited"][row["workload"]]
    assert rebuilt["archived_sha256"] == row["elf_sha256"]
    relative[name] = {metric: "EQUIVALENT" if environment_equal and same(rebuilt) and
                      (metric != "cpu" or name not in ("v173/D09", "v173/D11") or common_equal)
                      else "REQUIRES_REVIEW"
                      for metric in ("cpu", "rss") if metric in row}

e_measurements = ("e01-measure", "e02-s03-measure", "e03-measure", "e04-measure",
                  "e05-measure", "e06-s02-measure", "e07-mixed-measure", "e08-measure")
for code, folder in zip(sorted(e_rows), e_measurements, strict=True):
    folder = v174 / "evidence" / folder
    if code == "E05" and not (folder / "protocol.json").is_file():
        # S03 archived the carried-ELF receipt and the application. The
        # released checkout retains the corresponding original measure folder.
        folder = Path("/repo/target/native-v174/e05-measure")
    spec = load(folder / "protocol.json")
    results = load(folder / "results.json")
    assert results["protocol_sha256"] == sha(folder / "protocol.json")
    measured = spec.get("executables", spec.get("elfs", {})).get("native")
    if code == "E07":
        preflight = v174 / "evidence/e07-mixed/preflight.json"
        if not preflight.is_file():
            preflight = Path("/repo/target/native-v174/e07-mixed/preflight.json")
        assert sha(preflight) == spec["preflight_sha256"] and load(preflight) == spec["preflight"]
        measured = spec["preflight"]["executables"]["native"]
    exception = code == "E06"
    row = e_rows[code]
    evidence_ok = {
        metric: results.get(f"{metric}_sha256") == sha(folder / f"{metric}.json")
        for metric in ("cpu", "rss")
    }
    relative[f"v174/{code}"] = {
        metric: "PRIOR_EXCEPTION_REVIEW" if exception and metric == "cpu" else
        "EQUIVALENT" if (environment_equal and evidence_ok[metric] and same(row) and measured == row["archived_sha256"]
                         and all(arm["verdict"] == "PASS" for arm in results[metric].values()))
        else "REQUIRES_REVIEW"
        for metric in ("cpu", "rss")
    }

result = {
    "compiler_sha256": sha(compiler),
    "retained_baseline": baseline["archive_sha256"],
    "runtime_environment_match": environment_equal,
    "common_harness_match": common_equal,
    "legacy": inherited["cases"],
    "v173": d_rows,
    "v174": e_rows,
    "relative": relative,
    "primary_elfs_equal": sum(same(item) for group in rebuilds.values() for item in group.values()),
}
(stage / f"{receipt}-regression.json").write_text(json.dumps(result, indent=2) + "\n")
print(json.dumps({key: result[key] for key in ("runtime_environment_match", "common_harness_match", "primary_elfs_equal")}))
for metric in ("cpu", "rss"):
    from collections import Counter
    print(metric, dict(Counter(row[metric] for row in relative.values() if metric in row)))
