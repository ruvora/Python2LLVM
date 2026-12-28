"""Compare the V172 candidate with the 164 approved V171 ELF files."""

import argparse
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import subprocess

from benchmark_record_dict_release import missing_elf
from measure_v166_relative import read, sha


def build(compiler, source, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([compiler, "build", source, "-O2", "-o", target],
                   check=True, stdout=subprocess.DEVNULL)
    return target


def checked_source(root, original, approved):
    resolved = (root / original).resolve()
    assert resolved.is_relative_to(root), resolved
    actual = resolved.read_bytes().replace(b"\r\n", b"\n")
    expected = approved.read_bytes().replace(b"\r\n", b"\n")
    assert actual == expected, (resolved, approved)
    return hashlib.sha256(actual).hexdigest()


def audit(root, archive, compiler, output):
    baseline = read(root / "dist/pyrustc-native-baseline.json")
    receipt = read(archive / "RELEASE-BASELINE.json")
    assert (receipt["release"], receipt["candidate"]) == ("V171", "r8")
    assert sha(archive / "bin/pyrustc-native") == baseline["compiler_sha256"] == receipt["compiler_sha256"]
    legacy = archive / "legacy/v168"
    recipes = read(legacy / "recipes.json")
    tooling = runpy.run_path(str(legacy / "verify/replay.py"))
    tooling["rebuild_error"].__globals__["ROOT"] = legacy
    v169 = read(root / "target/native-v169/resolution-s16s18/new-r15/protocol.json")["cases"]
    v170 = root / "target/native-v170/stabilization/r5/suite"
    v171 = root / "target/native-v171/stabilization/r8/bench"
    output.mkdir(parents=True)
    products = {}
    report = {"compiler_sha256": sha(compiler), "baseline_compiler_sha256": receipt["compiler_sha256"],
              "baseline_archive_sha256": baseline["archive_sha256"], "cases": {}}

    def bind(case, original, expected, binary, source):
        assert sha(original) == expected, (case, original)
        digest = sha(binary)
        report["cases"][case] = {"baseline": str(original), "candidate": str(binary),
                                 "approved_sha256": expected, "candidate_sha256": digest,
                                 "source_sha256": source, "identical": expected == digest}
        print(case, "same" if digest == expected else "different", flush=True)

    for case, row in receipt["regression"].items():
        if case == "approved/independent":
            continue
        original = archive / row["elf"]
        folder = output / case
        if case in recipes:
            recipe = recipes[case]
            source = Path(recipe["source_path_at_build"])
            digest = checked_source(root, source, legacy / recipe["source"])
            binary = build(compiler, source, folder / "app")
            if "allocator_barrier" in recipe:
                subprocess.run(["cc", "-no-pie", f"{binary}.o", legacy / recipe["allocator_barrier"],
                                "-Wl,--wrap=malloc", "-o", binary], check=True)
            if "rust_source" in recipe:
                (folder / "driver").mkdir()
                binary, _ = tooling["independent"](binary, legacy / recipe["rust_source"], folder / "driver")
            if "wrapper" in recipe:
                binary = tooling["rebuild_error"]({**recipe, "source": str(source.resolve())}, binary)
        elif case.startswith("v169/"):
            spec = v169[case.split("/", 1)[1]]
            source = Path(spec["source"])
            digest = checked_source(root, source, archive / row["sources"][original.name])
            assert digest == spec["source_sha256"]
            binary = build(compiler, source, folder / "native")
        else:
            assert case.startswith("v170/"), case
            source = v170 / case.split("/", 1)[1] / "source.py"
            digest = checked_source(root, source, archive / row["sources"][original.name])
            binary = folder / "native"
            if case.endswith("-missing"):
                diagnostic = build(compiler, source, folder / "diagnostic")
                missing_elf(folder, diagnostic, case.split("/")[1].split("-")[0])
            else:
                build(compiler, source, binary)
        products[case] = binary
        bind(case, original, row["sha256"], binary, digest)
    independent = output / "approved/independent"
    independent.mkdir(parents=True)
    recipe = recipes["approved/independent"]
    for recipe_name in ("driver.c", "main.c"):
        shutil.copyfile(legacy / recipe[recipe_name], independent / recipe_name)
    subprocess.run(["cc", "-O2", "-c", independent / "driver.c", "-o", independent / "driver.o"], check=True)
    binary = tooling["rebuild_independent"](independent, products["regression/independent-final/original"], independent)
    approved = receipt["regression"]["approved/independent"]
    bind("approved/independent", archive / approved["elf"], approved["sha256"], binary, None)
    for case, row in receipt["new"].items():
        source = v171 / case / "source.py"
        workload = archive / "workloads" / case
        digest = checked_source(root, source, workload / "source.py")
        assert digest == row["source_sha256"], case
        # V171's published ELF embeds the original build container path.
        canonical = Path("/out/bench") / case / "source.py"
        canonical.parent.mkdir(parents=True, exist_ok=True)
        if canonical.exists():
            assert canonical.read_bytes() == (workload / "source.py").read_bytes()
        else:
            shutil.copyfile(workload / "source.py", canonical)
        binary = build(compiler, canonical, output / "v171" / case / "native")
        bind(f"v171/{case}", workload / "native", row["elfs"]["native"], binary, digest)
    assert len(report["cases"]) == 164
    (output / "audit.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"{sum(row['identical'] for row in report['cases'].values())}/164 approved ELF files match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    audit(Path.cwd().resolve(), args.archive.resolve(), args.compiler.resolve(), args.output.resolve())
