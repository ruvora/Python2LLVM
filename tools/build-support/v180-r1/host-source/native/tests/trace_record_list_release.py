"""Count ownership events, slot movement and real allocations in separate ELFs."""
import argparse
import json
from pathlib import Path
import re
import subprocess

from benchmark import save
from benchmark_record_list_pilot import sha
from record_list_contracts import RECORD

CASES = {
    "borrowed_read": """
a = Record(13)
b = Record(19)
xs: list[Record] = [a, b]
print(0)
total = 0
for i in range(256):
    total += xs[i % 2].value
print(total)
""",
    "owned_moves": """
xs: list[Record] = [Record(1), Record(2), Record(3), Record(4)]
print(0)
for i in range(64):
    xs[0] = Record(i)
print(xs[0].value)
for i in range(256):
    xs.append(Record(i))
print(len(xs))
print(xs.pop(0).value)
""",
    "shared_growth_and_pop": """
def push(xs: list[Record], item: Record) -> None:
    xs.append(item)
def pop(xs: list[Record]) -> Record:
    return xs.pop(0)
item = Record(17)
xs: list[Record] = [item]
print(0)
for i in range(256):
    push(xs, item)
print(len(xs))
print(pop(xs).value)
copied = xs[:]
print(len(copied))
""",
}


def instrument(ir):
    hooks = {"pyr_native_retain": "record_trace_retain", "pyr_native_release": "record_trace_release"}
    output = []
    current = None
    for line in ir.splitlines():
        name = re.match(r"define .*?@(\w+)\(", line)
        if name:
            current = name[1]
        if line == "}":
            current = None
        if current in hooks and line.startswith("  store i64 "):
            output.append(f"  call void @{hooks[current]}()")
        if " call void @llvm.mem" in line:
            size = re.search(r", i64 ([^,]+), i1 (?:false|true)\)", line)
            assert size, line
            output.append(f"  call void @record_trace_slots(i64 {size[1]})")
        if re.search(r"\bcall i32 \(ptr, \.\.\.\) @printf\(", line):
            output.append("  call void @record_trace_marker()")
        output.append(line)
    output.extend(["declare void @record_trace_retain()", "declare void @record_trace_release()",
                   "declare void @record_trace_slots(i64)", "declare void @record_trace_marker()"])
    return "\n".join(output) + "\n"


def delta(left, right):
    return {key: right[key] - left[key] for key in (
        "record_retains", "record_releases", "explicit_slot_bytes", "malloc", "realloc", "free")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    support = Path(__file__).resolve().parents[1] / "src/backend"
    traced_c = args.output / "record_list-traced.c"
    text = (support / "record_list_support.c").read_text()
    for needle, before, after, occurrences in (
        ("if (--*count == 0)", "record_trace_release();", "", 1),
        ("++*references;", "record_trace_retain();", "", 2),
        ("uint64_t count = prepared->len;", "", "record_trace_slots(count * sizeof(void *));", 1),
        ("items[index] = item;", "", "record_trace_slots(sizeof(void *));", 1),
    ):
        assert text.count(needle) == occurrences
        text = text.replace(needle, "\n    ".join(part for part in (before, needle, after) if part))
    traced_c.write_text("#include <stdint.h>\nvoid record_trace_retain(void);\nvoid record_trace_release(void);\n"
                        "void record_trace_slots(uint64_t);\n" + text)
    trace_c = Path(__file__).with_name("record_list_trace.c")
    common = args.output / "trace.o"
    subprocess.run(["cc", "-O2", "-c", trace_c, "-o", common], check=True)
    c_obj = args.output / "record_list-traced.o"
    subprocess.run(["cc", "-O2", "-I", support, "-c", traced_c, "-o", c_obj], check=True)
    results = {"compiler_sha256": sha(args.compiler), "cases": {}}
    for name, body in CASES.items():
        dest = args.output / name
        dest.mkdir()
        source, binary = dest / "source.py", dest / "ordinary"
        source.write_text(RECORD + body)
        subprocess.run([args.compiler, "build", source, "-O2", "-o", binary], check=True)
        ir = dest / "trace.ll"
        ir.write_text(instrument(Path(f"{binary}.ll").read_text()))
        opt = dest / "trace.opt.ll"
        obj = dest / "trace.o"
        trace = dest / "trace"
        subprocess.run(["opt-19", "-passes=default<O2>", "-S", ir, "-o", opt], check=True)
        subprocess.run(["llc-19", "-relocation-model=pic", "-filetype=obj", opt, "-o", obj], check=True)
        objects = list(dest.glob("ordinary.*.o"))
        subprocess.run(["cc", "-pie", "-Wl,--gc-sections", "-Wl,--wrap=malloc", "-Wl,--wrap=realloc",
                        "-Wl,--wrap=free", obj, common, c_obj, *objects, "-o", trace], check=True)
        ordinary = subprocess.check_output([binary])
        executed = subprocess.run([trace], capture_output=True, check=True)
        assert executed.stdout == ordinary
        (dest / "stdout").write_bytes(executed.stdout)
        (dest / "trace.jsonl").write_bytes(executed.stderr)
        rows = [json.loads(line) for line in executed.stderr.splitlines()]
        markers = [row for row in rows if "marker" in row]
        counts = next(row for row in rows if "peak_allocator_usable_bytes" in row)
        steps = [delta(a, b) for a, b in zip(markers, markers[1:])]
        assert counts["live_at_exit"] == 0
        results["cases"][name] = {"ordinary_sha256": sha(binary), "trace_sha256": sha(trace),
                                  "markers": markers, "deltas": steps, "allocation": counts}
        save(args.output / "results.json", results)
        print(name, steps, flush=True)
    borrow, owned, shared = (results["cases"][case]["deltas"] for case in CASES)
    assert all(borrow[0][event] == 0 for event in ("malloc", "realloc", "record_retains", "record_releases", "explicit_slot_bytes"))
    assert (owned[0]["malloc"], owned[1]["malloc"]) == (64, 256)
    assert all(step["record_retains"] == step["record_releases"] == 0 for step in owned)
    assert owned[2]["malloc"] == owned[2]["realloc"] == 0 and owned[2]["explicit_slot_bytes"] == 259 * 8
    assert shared[0]["record_retains"] == 256 and shared[0]["realloc"] > 0
    assert shared[1]["malloc"] == shared[1]["realloc"] == shared[1]["record_retains"] == 0
    assert shared[1]["explicit_slot_bytes"] == 256 * 8
    assert shared[2]["record_retains"] == 256 and shared[2]["explicit_slot_bytes"] == 256 * 8


if __name__ == "__main__":
    main()
