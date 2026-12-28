"""Instrument the generated retain and release helpers and inject allocator failures."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
from typing import NamedTuple


COUNTER_STORE = re.compile(r"(?P<pad> +)store i64 (?P<next>%[-\w.]+), ptr (?P<slot>%[-\w.]+)(?:,.*)?$")
HELPER = re.compile(r"define internal void @pyr_native_(retain|release|record_fields_release_\d+)\(")
class Trial(NamedTuple):
    case: str
    fault: int
    allocations: int
    retains: int
    depth: int
    memory_site: str | None = None


TESTS = (
    Trial("field_identity", 0, 2, 3, 1),
    Trial("field_self_assignment", 0, 2, 5, 1),
    Trial("two_fields_one_child", 0, 3, 8, 1),
    Trial("replace_for_allocation_probe", 0, 3, 3, 1),
    Trial("replace_for_allocation_probe", 2, 1, 0, 1, "parent = Parent(Child(10))"),
    Trial("replace_for_allocation_probe", 3, 2, 1, 2, "parent.child = Child(30)"),
    Trial("distinct_child_initialization", 0, 3, 4, 1),
    Trial("distinct_child_initialization", 1, 0, 0, 0, "    Child(10),"),
    Trial("distinct_child_initialization", 2, 1, 0, 1, "    Child(20),"),
    Trial("distinct_child_initialization", 3, 2, 0, 1, "pair = Pair("),
    Trial("wide_shared_fields", 0, 2, 24, 2),
    Trial("wide_shared_fields", 2, 1, 0, 1, "wide = Wide(Child(5))"),
    Trial("shared_dag_cleanup", 0, 4, 4, 3),
    Trial("intermediate_replacement_cascade", 0, 7, 6, 3),
    Trial("deep_cleanup_chain", 0, 33, 32, 33),
    Trial("deep_cleanup_chain", 17, 16, 15, 16, "level16 = Level16(level15)"),
    Trial("deep_cleanup_chain", 33, 32, 31, 32, "level32 = Level32(level31)"),
    Trial("initialize_then_error", 3, 2, 3, 2),
    Trial("fresh_parent_return", 0, 2, 3, 1),
    Trial("fresh_parent_return", 1, 0, 0, 0, "    child = Child(value)"),
    Trial("fresh_parent_return", 2, 1, 0, 1, "    return Parent(child)"),
    Trial("borrowed_parent_return", 0, 2, 3, 1),
    Trial("input_parent_child_return", 0, 3, 3, 1),
    Trial("local_parent_child_return", 0, 2, 2, 1),
    Trial("temporary_parent_child_return", 0, 2, 2, 1),
    Trial("forwarded_child_return", 0, 3, 4, 1),
    Trial("shared_return_chooses_fresh_or_argument", 0, 4, 4, 2),
    Trial("error_before_parent_return", 0, 2, 2, 1),
    Trial("caller_error_after_child_return", 3, 2, 2, 1),
    Trial("caller_allocation_after_child_return", 3, 2, 2, 1, "another = Child(90)"),
)


def instrument(ir):
    helper = None
    count = {}
    headers = {}
    entered = set()
    left = set()
    lines = []
    for line in ir.splitlines():
        if match := HELPER.match(line):
            helper = match[1]
        elif line == "}":
            helper = None
        elif helper and (match := COUNTER_STORE.fullmatch(line)):
            count[helper] = count.get(helper, 0) + 1
            headers[helper] = match["slot"]
            lines.append(f"{match['pad']}call void @pyr_test_record_field_rc("
                         f"i32 {int(helper == 'retain')}, ptr {match['slot']}, i64 {match['next']})")
        elif helper and helper != "retain" and line.startswith("last:"):
            entered.add(helper)
            lines.extend((line, f"  call void @pyr_test_record_field_cleanup_enter(ptr {headers[helper]})"))
            continue
        elif helper and helper != "retain" and line.startswith("  call void @free("):
            left.add(helper)
            lines.extend((line, "  call void @pyr_test_record_field_cleanup_leave()"))
            continue
        lines.append(line)
    assert "retain" in count and "release" in count
    assert any(name.startswith("record_fields_release_") for name in count)
    assert all(total == 1 for total in count.values()), count
    assert entered == left == count.keys() - {"retain"}
    lines.extend(("declare void @pyr_test_record_field_rc(i32, ptr, i64)",
                  "declare void @pyr_test_record_field_cleanup_enter(ptr)",
                  "declare void @pyr_test_record_field_cleanup_leave()"))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("contracts", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    probe = Path(__file__).with_name("record_field_probe.c")
    results = {}
    env = {**os.environ, "ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1", "UBSAN_OPTIONS": "halt_on_error=1"}
    for level in ("O0", "O2"):
        for case, failure, allocated, retained, depth, memory_site in TESTS:
            name = f"{case}-{level}"
            app = args.output / name
            if not app.exists():
                tagged = app.with_suffix(".ll")
                raw = (args.contracts / f"{name}.ll").read_text()
                tagged.write_text(re.sub(r"^(define .*) \{$", r"\1 sanitize_address {",
                                         instrument(raw), flags=re.MULTILINE))
                obj = app.with_suffix(".o")
                subprocess.run(["opt-19", f"-passes=default<{level}>,asan", "-S",
                                tagged, "-o", app.with_suffix(".opt.ll")], check=True)
                subprocess.run(["llc-19", "-filetype=obj", "-relocation-model=pic",
                                app.with_suffix(".opt.ll"), "-o", obj], check=True)
                subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-no-pie",
                                "-fsanitize=address,undefined", obj, probe,
                                "-Wl,--wrap=malloc,--wrap=free", "-o", app], check=True)
            run = subprocess.run([app.resolve()], env={**env, "PYR_FIELD_FAIL_AT": str(failure)},
                                 capture_output=True, timeout=15)
            row = f"{name}-fault{failure}"
            (args.output / f"{row}.stdout").write_bytes(run.stdout)
            (args.output / f"{row}.stderr").write_bytes(run.stderr)
            lines = run.stderr.decode().splitlines()
            stats = json.loads(lines[-1].removeprefix("probe "))
            assert stats == {"attempts": allocated + bool(memory_site), "allocations": allocated,
                             "frees": allocated, "retains": retained, "releases": allocated + retained,
                             "failed": int(bool(memory_site)), "peak_rc": stats["peak_rc"],
                             "peak_cleanup_depth": depth, "free_order": stats["free_order"]}, (row, stats)
            assert sorted(stats["free_order"]) == list(range(1, allocated + 1)), (row, stats)
            if case == "intermediate_replacement_cascade":
                assert stats["free_order"] == [4, 5, 1, 2, 6, 7, 3], (row, stats)
            if case == "wide_shared_fields" and not failure:
                assert stats["peak_rc"] == 25, (row, stats)
            if case in {"local_parent_child_return", "caller_allocation_after_child_return"}:
                assert stats["free_order"] == [2, 1], (row, stats)
            if case == "forwarded_child_return":
                assert stats["free_order"] == [3, 2, 1], (row, stats)
            if memory_site:
                assert run.returncode == 1 and not run.stdout and len(lines) == 2, (row, run)
                source = (args.contracts / f"{case}.py").read_text().splitlines()
                assert lines[0].endswith(f":{source.index(memory_site) + 1}: MemoryError"), (row, lines)
            else:
                expected = subprocess.run([(args.contracts / name).resolve()],
                                          capture_output=True, check=False, timeout=15)
                assert (run.returncode, run.stdout) == (expected.returncode, expected.stdout), (row, run)
                assert run.stderr.splitlines(keepends=True)[:-1] == expected.stderr.splitlines(keepends=True), (row, run)
            results[row] = stats
            print(row, stats, flush=True)
    (args.output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
