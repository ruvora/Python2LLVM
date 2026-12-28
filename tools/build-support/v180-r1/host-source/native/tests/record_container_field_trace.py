"""Run allocation failure at each native allocation in record container examples."""
import json
import os
from pathlib import Path
import subprocess
import sys

from dict_contracts import checked


def main():
    contracts, output = map(Path, sys.argv[1:3])
    fields = sys.argv[3:] == ["fields"]
    container_fields = sys.argv[3:] == ["container-fields"]
    reference_fields = sys.argv[3:] == ["reference-container-fields"]
    string_fields = sys.argv[3:] == ["string-fields"]
    nested = sys.argv[3:] == ["nested"]
    optional = sys.argv[3:] == ["optional"]
    stabilization = sys.argv[3:] == ["stabilization"]
    traced = reference_fields or string_fields or nested or optional or stabilization
    output.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[1]
    results = {}
    names = (("replace_for_allocation_probe", "distinct_child_initialization",
              "fresh_parent_return", "caller_allocation_after_child_return", "initialize_then_error")
             if fields else ("insertion_failure_probe", "slice_independent", "repeating_growth_and_compaction",
                             "repeating_string_compaction"))
    if container_fields:
        names = ("list_alias", "dict_return")
    if reference_fields:
        names = ("mixed_parent_allocation", "string_dict_return")
    if string_fields:
        names = ("mixed_preparations", "dynamic_replacement", "container_return_move")
    if nested:
        names = ("nested_faults",)
    if optional:
        names = ("optional_mixed_failures", "optional_text_replacement", "order_a1")
    if stabilization:
        names = ("field_key_hit", "string_snapshot", "optional_field_transfer")
    for name in names:
        for level in ("O0", "O2"):
            stem = f"{name}-{level}"
            elf = output / stem
            metadata = json.loads((contracts / f"{stem}.json").read_bytes())
            packed = metadata.get("native_reference_dict_entry_stride") == 48
            exclude = "sanitized-strrefdict.o" if packed else "sanitized-strpackeddict.o"
            supports = sorted(obj for obj in contracts.glob("sanitized-*.o") if obj.name != exclude)
            checked(["cc", "-no-pie", "-fsanitize=address,undefined", contracts / f"{stem}.asan.o",
                     *supports, root / "tests/record_container_field_probe.c",
                     *[f"-Wl,--wrap={symbol}" for symbol in ("malloc", "calloc", "realloc", "free")], "-o", elf])
            normal = execute(elf, 0)
            if name == "initialize_then_error":
                assert normal["returncode"] == 1 and "ZeroDivisionError" in normal["stderr"], normal
                late = execute(elf, normal["attempts"] + 1)
                assert late == normal, late
                results[f"{stem}-late"] = late
            else:
                assert normal["returncode"] == 0, normal
            results[f"{stem}-fault0"] = normal
            # The large cases check full teardown after compaction. Exhaustive
            # fault injection uses the short cases where each allocation is reachable.
            if fields or container_fields or traced or name in ("insertion_failure_probe", "slice_independent"):
                for nth in range(1, normal["attempts"] + 1):
                    case = execute(elf, nth, trace_site=traced)
                    assert case["failed"] == 1, case
                    assert case["allocations"] == case["frees"], case
                    if (reference_fields or nested or optional or stabilization) and case["returncode"] == 0:
                        assert case["stdout"] == normal["stdout"] and not case["stderr"], case
                        location = case["allocation_site"]
                        marker = "strdict_support.c:"
                        assert marker in location, case
                        line = int(location.rsplit(marker, 1)[1].split()[0])
                        source = (root / "src/backend/strdict_support.c").read_text().splitlines()
                        assert "want_cache ? malloc" in source[line - 1], case
                        case["optional_hash_cache_fallback"] = True
                    else:
                        assert case["returncode"] == 1 and "MemoryError" in case["stderr"], case
                    results[f"{stem}-fault{nth}"] = case
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"{len(results)} trials, {sum(row['failed'] for row in results.values())} injected allocations")


def execute(elf, nth, *, trace_site=False):
    env = {**os.environ, "PYR_FAIL_AT": str(nth), "ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1",
           "UBSAN_OPTIONS": "halt_on_error=1"}
    if trace_site:
        env["PYR_FIELD_FAIL_SITE"] = "1"
    result = subprocess.run([elf], env=env, capture_output=True, timeout=15)
    stderr = result.stderr.decode()
    assert "ERROR: AddressSanitizer" not in stderr and "runtime error:" not in stderr, stderr
    diagnostic, separator, probe = stderr.rpartition("probe ")
    assert separator, stderr
    site = ""
    if trace_site and "allocation site " in diagnostic:
        diagnostic, _, site = diagnostic.rpartition("allocation site ")
    case = dict(json.loads(probe), returncode=result.returncode, stdout=result.stdout.decode(), stderr=diagnostic)
    if site:
        case["allocation_site"] = checked(["addr2line", "-f", "-e", elf, f"0x{site.strip()}"]).stdout.decode().strip()
    return case


if __name__ == "__main__":
    main()
