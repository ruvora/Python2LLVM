"""Summarize compiler AST traces, textual IR, and a Linux ELF build."""

import argparse
import ast
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import struct


def mir_metrics(path):
    functions = {}
    counts = None
    for line in path.read_text(encoding="utf-8").splitlines():
        if function := re.match(r"^fn (.*?)\(", line):
            counts = Counter()
            functions[function[1]] = counts
        elif line == "}":
            counts = None
        elif counts is not None:
            if block := re.match(r"^    bb\d+( \(cleanup\))?: \{$", line):
                counts["blocks"] += 1
                counts["cleanup_blocks"] += bool(block[1])
            elif re.match(r"^        \S", line):
                counts["statements_and_terminators"] += 1
                for name in ("root_object", "get_attribute", "dict_set", "call_value", "source_load_local_slot"):
                    counts[name] += bool(re.search(rf"\b{name}\(", line))
                counts["result_try_branches"] += "::Try>::branch(" in line
                counts["result_error_returns"] += "::from_residual(" in line
                counts["drop_terminators"] += line.lstrip().startswith("drop(")
    return functions


def llvm_metrics(path):
    functions = {}
    counts = None
    label = None
    with path.open(encoding="utf-8", newline="") as source:
        for row in source:
            line = row.rstrip("\r\n")
            if line.startswith("; ") and not line.startswith("; Function Attrs:"):
                label = line[2:]
            elif line.startswith("define "):
                signature = line.split("(", 1)[0]
                key = label or signature
                if key in functions:
                    key = f"{key} [{signature}]"
                counts = Counter()
                assert key not in functions, key
                functions[key] = counts
            if counts is None:
                continue
            counts["bytes"] += len(row.encode("utf-8"))
            if line == "}":
                counts = None
                label = None
            elif re.match(r"^[\w.$-]+:", line):
                counts["blocks"] += 1
            elif operation := re.match(r"^  (?:%\S+ = )?(\w+)\b", line):
                if operation[1] not in ("to", "cleanup", "catch", "filter"):
                    counts["instructions"] += 1
                    if operation[1] in ("invoke", "landingpad", "resume"):
                        counts[operation[1]] += 1
    return functions


def total(functions):
    counts = Counter()
    for function in functions.values():
        counts.update(function)
    return {"functions": len(functions), **counts}


def codegen(source, trace, mir, llvm):
    nodes = list(ast.walk(ast.parse(source.read_text(encoding="utf-8-sig"))))
    prefix = "pyrustc-ast-metrics "
    rust = [json.loads(line[len(prefix):]) for line in trace.read_text(encoding="utf-8-sig").splitlines()
            if line.startswith(prefix)]
    assert rust, trace
    mir_functions = mir_metrics(mir)
    llvm_functions = llvm_metrics(llvm)
    return {
        "python_ast": {"nodes": len(nodes), "statements": sum(isinstance(node, ast.stmt) for node in nodes),
                       "expressions": sum(isinstance(node, ast.expr) for node in nodes)},
        "rust_ast": rust,
        "mir": {"file_bytes": mir.stat().st_size, "totals": total(mir_functions), "functions": mir_functions},
        "llvm": {"file_bytes": llvm.stat().st_size, "totals": total(llvm_functions), "functions": llvm_functions},
    }


def elf_category(name, kind, flags):
    if kind == 8:
        return "no_file_bytes"
    if name == ".text":
        return "text"
    if name.startswith((".eh_frame", ".gcc_except_table")):
        return "unwind_and_exception_tables"
    if name.startswith((".debug_", ".zdebug_")):
        return "debug"
    if kind in (4, 9):
        return "relocations"
    if name in (".symtab", ".strtab", ".shstrtab"):
        return "static_symbols_and_strings"
    return "other_allocated_sections" if flags & 2 else "other_sections"


def symbol_category(name):
    if name.startswith("pyrustc_native_modules_"):
        return "generated_module_symbols"
    if name.startswith("pyrustc_app::"):
        return "generated_entrypoint_symbols"
    if name.startswith(("pyrustc_web_compat_", "pyrustc_web_runtime::")):
        return "web_runtime_symbols"
    if "pyrustc_web_compat_" in name or "pyrustc_native_modules_" in name:
        return "other_symbols_referencing_compat_types"
    return "other_symbols"


def generated_module_family(name, category):
    if category != "generated_module_symbols":
        return None
    leaf = name.split("::", 2)[-1]
    if re.match(r"compat_(?:class_)?annotate_", leaf):
        return "annotations"
    if re.match(r"compat_(?:module|source_init|class_body)_", leaf):
        return "module_and_class_initializers"
    if re.match(r"compat_(?:async|resume|generator|gen)_", leaf):
        return "coroutine_and_generator_code"
    if leaf.startswith("compat_fn_"):
        return "function_bodies"
    return "other_generated_module_code"


def elf_metrics(path, symbols):
    sections = []
    with path.open("rb") as binary:
        header = binary.read(64)
        assert header[:6] == b"\x7fELF\x02\x01", "expected little-endian ELF64"
        fields = struct.unpack("<16sHHIQQQIHHHHHH", header)
        offset, entry_size, count, names_index = fields[6], *fields[11:14]
        binary.seek(offset)
        entries = [struct.unpack_from("<IIQQQQIIQQ", binary.read(entry_size)) for _ in range(count)]
        binary.seek(entries[names_index][4])
        names = binary.read(entries[names_index][5])
        for name_index, kind, flags, address, _, size, *_ in entries:
            name = names[name_index:names.index(b"\x00", name_index)].decode()
            sections.append({"name": name, "address": address, "size": size,
                             "category": elf_category(name, kind, flags)})
        binary.seek(0)
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    categories = Counter()
    for section in sections:
        if section["category"] != "no_file_bytes":
            categories[section["category"]] += section["size"]
    file_size = path.stat().st_size
    categories["headers_and_padding"] = file_size - sum(categories.values())
    text, = [section for section in sections if section["name"] == ".text"]
    start, stop = text["address"], text["address"] + text["size"]
    intervals = set()
    with symbols.open(encoding="utf-8-sig") as listing:
        for line in listing:
            fields = line.rstrip().rsplit(" ", 3)
            if len(fields) != 4 or fields[1] not in "tTwWiI":
                continue
            name, _, address, size = fields
            left = int(address, 16)
            right = min(left + int(size, 16), stop)
            if start <= left < right:
                category = symbol_category(name)
                family = generated_module_family(name, category) or ""
                intervals.add((left, right, category, family))
    grouped = Counter()
    generated = Counter()
    covered = start
    for left, right, category, family in sorted(intervals, key=lambda row: (row[0], -row[1], row[2], row[3])):
        remaining = max(0, right - max(covered, left))
        grouped[category] += remaining
        if family:
            generated[family] += remaining
        covered = max(covered, right)
    grouped["unattributed"] = text["size"] - sum(grouped.values())
    return {"sha256": digest, "file_bytes": file_size, "section_file_bytes": categories,
            "text_symbol_bytes": grouped, "generated_module_text_bytes": generated, "sections": sections}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", action="append", nargs=5, metavar=("NAME", "PY", "AST_LOG", "MIR", "LLVM"))
    parser.add_argument("--elf", nargs=2, type=Path, metavar=("ELF", "NM_LOG"))
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report = {name: codegen(*map(Path, files)) for name, *files in (args.case or [])}
    if args.elf:
        report["elf"] = elf_metrics(*args.elf)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
