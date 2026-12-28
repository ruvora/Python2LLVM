"""Controlled ablations of the preserved r12 pop fixture, never product ELFs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess

from benchmark import run, save, summarize


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def replace_once(program, original, replacement):
    assert program.count(original) == 1, original
    return program.replace(original, replacement, 1)


NONFINAL = """
define internal void @diagnose_nonfinal_release(ptr %record) {
entry:
  %absent = icmp eq ptr %record, null
  br i1 %absent, label %done, label %decrement
decrement:
  %header = getelementptr i8, ptr %record, i64 -8
  %owners = load i64, ptr %header, align 8
  %remaining = sub i64 %owners, 1
  store i64 %remaining, ptr %header, align 8
  br label %done
done:
  ret void
}
"""


def variants(original):
    release = "  call void @pyr_native_release(ptr %old.record.owner)\n"
    nonfinal = replace_once(original, release,
                            "  call void @diagnose_nonfinal_release(ptr %old.record.owner)\n") + NONFINAL
    # For this fixture, every positive trip count leaves exactly one extra
    # independently owned copy of a across the list and saved result together.
    # Restore that obligation once at exit before ordinary cleanup.
    no_counts = replace_once(original, release, "")
    for value in ("%34", "%41"):
        no_counts = replace_once(no_counts, f"  call void @pyr_native_retain(ptr {value})\n", "")
    no_counts = replace_once(no_counts, "  %14 = load i64, ptr %local50, align 8\n",
                             "  %diagnose.a = load ptr, ptr %local46, align 8\n"
                             "  call void @diagnose_restore_owner(ptr %diagnose.a, i64 %12)\n"
                             "  %14 = load i64, ptr %local50, align 8\n") + """
define internal void @diagnose_restore_owner(ptr %record, i64 %n) {
entry:
  %has_item = icmp sgt i64 %n, 0
  br i1 %has_item, label %restore, label %done
restore:
  call void @pyr_native_retain(ptr %record)
  br label %done
done:
  ret void
}
"""
    fixed_slot = replace_once(original, "  %record.pop.after = sub i64 %22, 1\n",
                              "  %record.pop.after = add i64 15, 0\n")
    beginning = fixed_slot.index("define internal { ptr, i32, i32 } @pyr_fn_0_pop_value")
    end = fixed_slot.index("\n}\n", beginning)
    helper = fixed_slot[beginning:end]
    helper = replace_once(helper, "  %new.len = sub i64 %3, 1\n", "  %new.len = add i64 15, 0\n")
    fixed_slot = fixed_slot[:beginning] + helper + fixed_slot[end:]
    field_formula = replace_once(original, "  %50 = load i64, ptr %49, align 8\n",
                                 "  %diagnose.parity = and i64 %value34, 1\n"
                                 "  %diagnose.even = icmp eq i64 %diagnose.parity, 0\n"
                                 "  %50 = select i1 %diagnose.even, i64 19, i64 13\n")
    unchecked = replace_once(original, "  %51 = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 %47, i64 %50)\n",
                             "  %diagnose.sum = add i64 %47, %50\n"
                             "  %51 = insertvalue { i64, i1 } zeroinitializer, i64 %diagnose.sum, 0\n")
    return {"control": original, "nonfinal_release": nonfinal, "without_hot_rc": no_counts,
            "fixed_slot_and_length": fixed_slot, "field_formula": field_formula, "unchecked_sum": unchecked}


def reinsertion_variants(original):
    field = variants(original)["field_formula"]
    control = replace_once(field, "  %23 = call { ptr, i32, i32 } @pyr_fn_0_pop_value(ptr %20)\n",
                           "  %diagnose.a = load ptr, ptr %local46, align 8\n"
                           "  %diagnose.b = load ptr, ptr %local47, align 8\n"
                           "  %23 = call { ptr, i32, i32 } @diagnose_fixture_pop(ptr %20, i64 %value34, ptr %diagnose.a, ptr %diagnose.b)\n")
    # Both arms reconstruct the final slot before ordinary cleanup. For legal
    # fixture inputs the last append selects a on odd counts and b otherwise.
    control = replace_once(control, "mir8:                                             ; preds = %mir7\n",
                           "mir8:                                             ; preds = %mir7\n"
                           "  call void @diagnose_final_slot(ptr %local48, i64 %12, ptr %local46, ptr %local47)\n") + """
define internal { ptr, i32, i32 } @diagnose_fixture_pop(ptr %descriptor, i64 %i, ptr %a, ptr %b) {
entry:
  %parity = and i64 %i, 1
  %even = icmp eq i64 %parity, 0
  %record = select i1 %even, ptr %b, ptr %a
  %len.address = getelementptr inbounds { ptr, i64, i64 }, ptr %descriptor, i32 0, i32 1
  store i64 15, ptr %len.address, align 8
  %result = insertvalue { ptr, i32, i32 } zeroinitializer, ptr %record, 0
  ret { ptr, i32, i32 } %result
}

define internal void @diagnose_final_slot(ptr %list.address, i64 %n, ptr %a.address, ptr %b.address) {
entry:
  %descriptor = load ptr, ptr %list.address, align 8
  %data = load ptr, ptr %descriptor, align 8
  %slot = getelementptr ptr, ptr %data, i64 15
  %parity = and i64 %n, 1
  %odd = icmp eq i64 %parity, 1
  %address = select i1 %odd, ptr %a.address, ptr %b.address
  %record = load ptr, ptr %address, align 8
  store ptr %record, ptr %slot, align 8
  ret void
}
"""
    reduced = replace_once(control, "  store ptr %34, ptr %37, align 8\n", "")
    reduced = replace_once(reduced, "  store ptr %41, ptr %44, align 8\n", "")
    return {"control": control, "without_reinsertion_store": reduced}


def build(args):
    args.output.mkdir(parents=True, exist_ok=False)
    raw = args.fixture / "native.ll"
    spec = {"fixture_ir_sha256": sha(raw), "fixture_elf_sha256": sha(args.fixture / "native"),
            "input": 8_000_000, "pairs": 12, "executions_per_pair": 12 if args.reinsertion else 6, "cpu": args.cpu,
            "study": "reinsertion" if args.reinsertion else "primary", "variants": {}}
    programs = reinsertion_variants(raw.read_text()) if args.reinsertion else variants(raw.read_text())
    for name, program in programs.items():
        folder = args.output / name
        folder.mkdir()
        source, optimized, obj = (folder / part for part in ("variant.ll", "variant.opt.ll", "variant.o"))
        binary = folder / "app"
        source.write_text(program)
        subprocess.run(["opt-19", "-passes=default<O2>", "-verify-each", "-S", source, "-o", optimized], check=True)
        subprocess.run(["llc-19", "-O2", "-relocation-model=pic", "-filetype=obj", optimized, "-o", obj], check=True)
        subprocess.run(["cc", "-pie", obj, args.fixture / "native.list.o", args.fixture.parent / "record_list.o", "-o", binary], check=True)
        with (folder / "assembly.txt").open("wb") as listing:
            subprocess.run(["llvm-objdump-19", "-d", binary], stdout=listing, check=True)
        for n in (0, 1, 2, 3, 16, 100, spec["input"]):
            control = run([args.fixture / "native"], n)
            row = run([binary], n)
            assert row["status"] == control["status"] == 0 and row["output"] == control["output"], (name, n, row)
        spec["variants"][name] = {"elf_sha256": sha(binary), "optimized_ir_sha256": sha(optimized)}
    save(args.output / "protocol.json", spec)


def measure(args):
    spec = json.loads((args.output / "protocol.json").read_bytes())
    os.sched_setaffinity(0, {spec["cpu"]})
    os.environ.update(LC_ALL="C", TZ="UTC", TMPDIR="/measure")
    names = list(spec["variants"])
    n = spec["input"]
    results = {}
    for name in names:
        assert sha(args.output / name / "app") == spec["variants"][name]["elf_sha256"]
    pairs = []
    for index in range(spec["pairs"]):
        pair = []
        for group in range(spec["executions_per_pair"]):
            start = (index + group) % len(names)
            order = names[start:] + names[:start]
            if (index + group) % 2:
                order.reverse()
            pair.append({name: {str(k): run([args.output / name / "app"], k) for k in (0, n)} for name in order})
            assert len({(runs[str(n)]["status"], runs[str(n)]["output"]) for runs in pair[-1].values()}) == 1
        pairs.append(pair)
    save(args.output / "samples.json", {"pairs": pairs})
    nets = [{name: sum(group[name][str(n)]["cpu_ns"] - group[name]["0"]["cpu_ns"] for group in pair)
             for name in names} for pair in pairs]
    assert min(min(group.values()) for group in nets) >= 20_000_000
    for name in names:
        results[name] = {"median_net_ns": median(row[name] for row in nets),
                         "cpu_ratio_to_control": summarize([row[name] / row["control"] for row in nets], 1, False)}
    save(args.output / "results.json", {"protocol_sha256": sha(args.output / "protocol.json"),
                                       "samples_sha256": sha(args.output / "samples.json"), "variants": results})
    print(results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("build", "measure"))
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=9)
    parser.add_argument("--reinsertion", action="store_true")
    args = parser.parse_args()
    (build if args.phase == "build" else measure)(args)
