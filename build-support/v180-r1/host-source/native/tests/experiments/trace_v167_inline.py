"""Count V167 element operations by instrumenting the candidate's generated LLVM IR."""

import argparse
import json
from pathlib import Path
import re

from compare_reference_list_layouts import checked, save, sha, trace_product


LABEL = re.compile(r"^([\w.]+):")
RELEASE = re.compile(r" +call void @pyr_native_ref_owner_drop\(ptr ([^ ]+)\)$")
SLOT_MOVE = re.compile(r" +call void @llvm.memmove[^\(]*\(.+i64 (%tail\.bytes\d*), i1 false\)$")
EVENTS = ("inline_retain", "inline_move", "inline_pop", "generated_release", "inline_slot_bytes")


def instrument(ir):
    # A probe follows each successful LLVM update. The generated-release probe
    # observes tagged arguments at the call site, before C drops the token.
    lines = []
    sites = dict.fromkeys(EVENTS, 0)
    block = ""
    for line in ir.splitlines():
        name = LABEL.match(line)
        if name:
            block = name[1]
        release = RELEASE.fullmatch(line)
        if release:
            lines.append(f"  call void @pyr_test_ref_generated_release(ptr {release[1]})")
            sites["generated_release"] += 1
        lines.append(line)
        event, argument = None, "1"
        if block.startswith("ref.list.increment") and re.match(r" +store i64 .*ptr %shared\.root", line):
            event = "inline_retain"
        elif block.startswith("ref.list.publish") and re.match(r" +store ptr null, ptr %owner\.slot", line):
            event = "inline_move"
        elif block.startswith(("list.in.bounds", "list.pop.last")) and re.match(r" +store i64 %new\.len", line):
            event = "inline_pop"
        elif move := SLOT_MOVE.fullmatch(line):
            event, argument = "inline_slot_bytes", move[1]
        if event:
            lines.append(f"  call void @pyr_test_ref_{event}(i64 {argument})")
            sites[event] += 1
    for event in EVENTS:
        ty = "ptr" if event == "generated_release" else "i64"
        lines.append(f"declare void @pyr_test_ref_{event}({ty})")
    return "\n".join(lines) + "\n", sites


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("benchmark", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    benchmark, output = args.benchmark.resolve(), args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    measurements = json.loads((benchmark / "results.json").read_text())
    evidence = {"compiler_sha256": measurements["compiler_sha256"], "cases": {}}
    for name in ("static", "owned", "shared", "element-return"):
        app = benchmark / name
        app_sha = sha(app)
        assert app_sha == measurements["cases"][name]["elf_sha256"]
        source_ir = Path(f"{app}.ll")
        text, sites = instrument(source_ir.read_text())
        annotated = output / f"{name}.ll"
        native = output / f"{name}.o"
        optimized = output / f"{name}.opt.ll"
        annotated.write_text(text)
        checked(["opt-19", "-S", "-passes=default<O2>", annotated, "-o", optimized])
        checked(["llc-19", "-filetype=obj", "-relocation-model=pic", optimized, "-o", native])
        count = 512
        expected = checked([app], input=f"{count}\n", capture_output=True, text=True).stdout
        row = trace_product(app, count, output, object_path=native, expected=expected)
        assert row["live_at_exit"] == 0, row
        if name == "static":
            assert row["inline_retains"] == row["element_releases"] == 0, row
        elif name == "owned":
            assert row["inline_moves"] == count and row["element_copied_bytes"] == 0, row
        elif name == "shared":
            assert row["inline_retains"] == count and row["element_releases"] == count + 2, row
        else:
            assert row["inline_pops"] == count and row["inline_slot_move_bytes"] == count // 2 * 8, row
        evidence["cases"][name] = {"input": count, "elf_sha256": app_sha, "llvm_ir_sha256": sha(source_ir),
                                   "instrumented_elf_sha256": sha(output / f"{name}-traced"),
                                   "sites": sites, "trace": row}
    save(output / "results.json", evidence)


if __name__ == "__main__":
    main()
