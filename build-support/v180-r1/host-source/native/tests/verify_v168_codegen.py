"""Check the V168 fast-path contracts in a named candidate's generated code."""

import argparse
from pathlib import Path
import re
import subprocess

from benchmark import save
from benchmark_reference_dicts import digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("stabilization", type=Path)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    out = root / "refined/codegen"
    out.mkdir(parents=True, exist_ok=True)
    source = out / "membership.py"
    source.write_text(
        'd: dict[str, str] = {"one": "payload"}\n'
        'print("one" in d)\nprint("missing" in d)\n')
    subprocess.run([args.compiler, "build", source, "-O2", "-o", out / "membership"], check=True)
    membership = (out / "membership.opt.ll").read_text()
    assert "call i64 @pyr_native_strrefdict_find_static_parts" in membership
    assert "pyr_native_strrefdict_value(" not in membership and "borrowed.value.slot" not in membership

    source = root / "core-new/borrowed-lookup.py"
    subprocess.run([args.compiler, "build", source, "-O2", "-o", out / "borrowed"], check=True)
    borrowed = (out / "borrowed.opt.ll").read_text()
    assert "call i64 @pyr_native_strrefdict_find_static_parts" in borrowed
    assert "pyr_native_strrefdict_value(" not in borrowed
    assert "pyr_native_ref_acquire(" not in borrowed
    drops = re.findall(r"\bcall\b[^\n]*@pyr_native_ref_owner_drop\(([^)]+)\)", borrowed)
    assert all(args == "ptr null" for args in drops), drops

    self_assign = (root / "refined/new/self-assign.opt.ll").read_text()
    checks = re.findall(r"\bcall\b[^\n]*@pyr_native_strrefdict_set\(", self_assign)
    assert len(checks) == 2, checks  # The two literal entries are the only stores.
    current = (root / "refined/new/delete-iterate-update.opt.ll").read_text()
    assert "call i32 @pyr_native_strrefdict_replace" in current
    assert not re.search(r"\bcall\b[^\n]*@pyr_native_strrefdict_find", current)

    for name in ("membership", "borrowed"):
        with (out / f"{name}.objdump").open("w") as asm:
            subprocess.run(["objdump", "-d", out / name], check=True, stdout=asm)
    save(out / "results.json", {
        "compiler_sha256": digest(args.compiler),
        "membership_has_no_value_read": True,
        "borrowed_uses_static_hash_without_rc": True,
        "borrowed_empty_error_owner_drops": len(drops),
        "self_assignment_has_only_initial_literal_stores": len(checks),
        "current_row_reuses_slot_without_second_hash": True,
        "elfs": {name: digest(out / name) for name in ("membership", "borrowed")},
    })


if __name__ == "__main__":
    main()
