"""Count reference dictionary operations in opt-in instrumented application ELFs."""

import argparse
import json
from pathlib import Path
import re
import subprocess


def trace(folder, output, workload, n, copy_compaction):
    out = output / workload
    out.mkdir(parents=True, exist_ok=True)
    elf = folder / workload
    module = Path(f"{elf}.ll").read_text()
    module = re.sub(
        r"^([ \t]*%packed\.value\.shape[^=\n]*= load i64[^\n]*)",
        r"  call void @pyr_test_strdict_decode()\n\1", module, flags=re.MULTILINE,
    )
    module = re.sub(
        r"^(packed\.value\.replaced[^:\n]*:[^\n]*\n)",
        r"\1  call void @pyr_test_strdict_encode()\n", module, flags=re.MULTILINE,
    )
    module += "\ndeclare void @pyr_test_strdict_encode()\ndeclare void @pyr_test_strdict_decode()\n"
    ir = out / "counted.ll"
    ir.write_text(module)
    optimized = out / "counted.opt.ll"
    obj = out / "counted.o"
    subprocess.run(["opt-19", "-S", "-passes=default<O2>", ir, "-o", optimized], check=True)
    subprocess.run(["llc-19", "-relocation-model=pic", "-filetype=obj", optimized, "-o", obj], check=True)
    meta = json.loads(Path(f"{elf}.json").read_text())
    packed = meta["native_reference_dict_entry_stride"] == 48
    flags = ["-DPYR_STRDICT_PACKED_VALUES"] if packed else []
    if copy_compaction:
        flags.append("-DPYR_STRREFDICT_COPY_COMPACTION")
    table = out / "table.o"
    source = Path(__file__).with_name("reference_dict_cpu_counters.c")
    subprocess.run(["cc", "-std=c11", "-O2", "-fPIC", "-ffunction-sections", *flags,
                    "-c", source, "-o", table], check=True)
    others = [path for path in sorted(folder.glob(f"{workload}.*.o"))
              if not path.name.endswith(".strrefdict.o")]
    instrumented = out / "counted"
    subprocess.run(["cc", "-pie", "-Wl,--gc-sections", obj, *others, table, "-o", instrumented], check=True)
    inputs = {"input": f"{n}\n", "text": True, "capture_output": True, "check": True}
    original = subprocess.run([elf], **inputs)
    counted = subprocess.run([instrumented], **inputs)
    assert counted.stdout == original.stdout, workload
    return {"iterations": n, "entry_bytes": meta["native_reference_dict_entry_stride"],
            "counters": json.loads(counted.stderr)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--copy-compaction", action="store_true")
    args = parser.parse_args()
    report = {}
    for name in ("delete-iterate-update", "compaction", "function-return-duplicate"):
        report[name] = trace(args.folder.resolve(), args.output.resolve(), name, 16000, args.copy_compaction)
    (args.output / "results.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
