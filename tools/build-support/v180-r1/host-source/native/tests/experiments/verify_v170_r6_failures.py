"""Inject failure into the frozen r6 contract object files."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from verify_v170_ownership_review import read, sha


CASES = {
    "singleton_record_return": (1, "    table: dict[str, Record] = {\"take\": Record(value)}", ": MemoryError", (1, 2)),
    "delete_missing_key_from_local_list": (2, "    del table[key]", ": KeyError: 'absenté'", (0,)),
    "deleted_and_reinserted_key_order": (3, "    table[key] = second", ": MemoryError", (0,)),
}
WRAPS = ("malloc", "calloc", "realloc", "free", "pyr_native_strrecord_dict_delete",
         "pyr_native_strrecord_dict_set", "pyr_native_ref_list_pop_layout", "pyr_native_strrecord_dict_key_error")
APPROVED_SHA256 = "7e6af1db10307c251c199faad833bfbe54d552e3a0039d086161a8c4a147a5d0"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    candidate, out = args.candidate.resolve(), args.output.resolve()
    contracts = candidate / "borrow-contracts"
    original = read(contracts / "contracts.json")
    assert original["compiler_sha256"] == sha(candidate / "pyrustc-native") == APPROVED_SHA256
    assert original["python"] == "Python 3.14.8" and original["sanitizer"]
    headers = candidate / "frozen-product-source/backend"
    probe = HERE / "v170_r6_failure_injection.c"
    out.mkdir()
    env = {**os.environ, "ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1", "UBSAN_OPTIONS": "halt_on_error=1"}
    result = {"compiler_sha256": APPROVED_SHA256, "probe_sha256": sha(probe), "cases": {}}
    for name, (mode, statement, error, faults) in CASES.items():
        source = contracts / f"{name}.py"
        expected_error = f":{source.read_text(encoding='utf-8').splitlines().index(statement) + 1}{error}"
        for level in ("O0", "O2"):
            base = f"{name}-{level}"
            support = [obj for obj in sorted(contracts.glob(f"{base}.*.o")) if not obj.name.endswith(".asan.o")]
            for sanitized in (False, True):
                variant = base + ("-asan" if sanitized else "")
                app = out / variant
                objects = [contracts / f"{base}.asan.o", *sorted(contracts.glob("sanitized-*.o"))] if sanitized \
                    else [contracts / f"{base}.o", *support]
                sanitizer = ["-fsanitize=address,undefined", "-fno-omit-frame-pointer"] if sanitized else []
                command = ["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-ffunction-sections",
                           "-no-pie", "-Wl,--gc-sections", f"-DPROBE_MODE={mode}", "-I", str(headers),
                           *sanitizer, *[f"-Wl,--wrap={name}" for name in WRAPS], str(probe),
                           *(str(obj) for obj in objects), "-o", str(app)]
                subprocess.run(command, check=True)
                rows = []
                for ordinal in faults:
                    trial = subprocess.run([app], capture_output=True, env={**env, "PYR_RECORD_FAIL_AT": str(ordinal)})
                    stdout, stderr = trial.stdout.decode("utf-8"), trial.stderr.decode("utf-8")
                    path = out / f"{variant}-{ordinal}.stderr"
                    path.write_text(stderr, encoding="utf-8")
                    assert trial.returncode == 1 and not stdout, (variant, ordinal, trial.returncode, stderr, stdout)
                    diag, line = stderr.splitlines()
                    assert diag.endswith(expected_error), (variant, ordinal, expected_error, diag)
                    stats = json.loads(line.removeprefix("probe "))
                    rows.append({"fault_ordinal": ordinal, "stderr_sha256": sha(path), "diagnostic": diag, "counts": stats})
                result["cases"][variant] = {
                    "source_sha256": sha(source),
                    "original_elf_sha256": sha(contracts / base),
                    "instrumented_elf_sha256": sha(app),
                    "objects": {obj.name: sha(obj) for obj in objects},
                    "sanitized": sanitized, "trials": rows,
                }
                print(variant, len(rows), "passed", flush=True)
    (out / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
