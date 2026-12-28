"""Derive comparable cold/warm programs without changing kernel source files.

Cold inputs are byte-for-byte copies. Warm inputs preserve module definitions,
then accept one count per request, emitting one checksum per request. -1 exits
and -2 emits zero without invoking the kernel, for measuring protocol overhead.
RustPython explicit-JIT variants add only top-level function.__jit__() calls;
unsupported compilation must fail rather than fall back to bytecode execution.
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import json
from pathlib import Path
import re
import textwrap


ROOT = Path(__file__).resolve().parent.parent
WORKLOADS = (
    ("loop", "reference.rs"),
    ("list", "list_reference.rs"),
    ("function", "function_reference.rs"),
    ("string", "string_reference.rs"),
    ("shared", "shared_reference.rs"),
    ("parallel", "parallel_reference.rs"),
    ("dict", "dict_reference.rs"),
    ("set", "set_reference.rs"),
    ("recursion", "recursion_reference.rs"),
    ("matrix", "matrix_reference.rs"),
)


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest().upper()


def count_input(node: ast.stmt) -> bool:
    """Recognize exactly the suite's top-level count: int = int(input())."""
    return (
        isinstance(node, ast.AnnAssign)
        and isinstance(node.target, ast.Name)
        and node.target.id == "count"
        and isinstance(node.annotation, ast.Name)
        and node.annotation.id == "int"
        and isinstance(node.value, ast.Call)
        and isinstance(node.value.func, ast.Name)
        and node.value.func.id == "int"
        and not node.value.keywords
        and len(node.value.args) == 1
        and isinstance(node.value.args[0], ast.Call)
        and isinstance(node.value.args[0].func, ast.Name)
        and node.value.args[0].func.id == "input"
        and not node.value.args[0].args
        and not node.value.args[0].keywords
    )


def python_parts(source: str, path: Path) -> tuple[str, str, str, list[str]]:
    module = ast.parse(source, filename=str(path))
    matches = [node for node in module.body if count_input(node)]
    if len(matches) != 1:
        raise ValueError(f"{path}: expected one top-level count: int = int(input())")
    count = matches[0]
    lines = source.splitlines(keepends=True)
    prefix = "".join(lines[: count.lineno - 1])
    declaration = "".join(lines[count.lineno - 1 : count.end_lineno])
    suffix = "".join(lines[count.end_lineno :])
    if not suffix.strip():
        raise ValueError(f"{path}: missing kernel invocation after count input")
    functions = [
        node.name
        for node in module.body
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
        and node.lineno < count.lineno
    ]
    # A main-loop transformation cannot preserve late definitions or early exits.
    trailing = module.body[module.body.index(count) + 1 :]
    if any(isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) for node in trailing):
        raise ValueError(f"{path}: late definitions need an explicit derivation rule")
    return prefix, declaration, suffix, functions


def python_warm(prefix: str, suffix: str, jit_calls: str = "") -> str:
    return (
        prefix.rstrip()
        + "\n\n"
        + jit_calls
        + 'print("READY")\n'
        + "count: int = int(input())\n"
        + "while count != -1:\n"
        + "    if count == -2:\n"
        + "        print(0)\n"
        + "    else:\n"
        + textwrap.indent(suffix.strip("\n") + "\n", "        ")
        + "    count = int(input())\n"
    )


def closing_brace(source: str, opening: int) -> int:
    """Find a Rust main body's end, ignoring braces in strings/comments.

    The suite has ordinary quoted strings and no char/raw-string literals in
    main. Reject those explicitly rather than silently mis-splitting a kernel.
    """
    depth = 0
    index = opening
    state = "code"
    block_depth = 0
    while index < len(source):
        char = source[index]
        pair = source[index : index + 2]
        if state == "string":
            if char == "\\":
                index += 2
                continue
            if char == '"':
                state = "code"
        elif state == "line_comment":
            if char == "\n":
                state = "code"
        elif state == "block_comment":
            if pair == "/*":
                block_depth += 1
                index += 2
                continue
            if pair == "*/":
                block_depth -= 1
                if block_depth == 0:
                    state = "code"
                index += 2
                continue
        elif pair == "//":
            state = "line_comment"
            index += 2
            continue
        elif pair == "/*":
            state = "block_comment"
            block_depth = 1
            index += 2
            continue
        elif char == '"':
            if index and source[index - 1] in "r#":
                raise ValueError("Rust raw strings in main need an explicit derivation rule")
            state = "string"
        elif char == "'":
            raise ValueError("Rust char/lifetime literals in main need an explicit derivation rule")
        elif char == "{":
            depth += 1
        elif char == "}":
            depth -= 1
            if depth == 0:
                return index
        index += 1
    raise ValueError("Rust main body has no matching closing brace")


def rust_parts(source: str, path: Path) -> tuple[str, str, str]:
    matches = list(re.finditer(r"\bfn\s+main\s*\(\s*\)\s*\{", source))
    if len(matches) != 1:
        raise ValueError(f"{path}: expected exactly one fn main()")
    main = matches[0]
    closing = closing_brace(source, main.end() - 1)
    body = source[main.end() : closing]
    declaration = re.search(
        r"\blet\s+count\s*:\s*i64\s*=\s*input\s*\.\s*trim\s*\(\s*\)"
        r"\s*\.\s*parse\s*\(\s*\)\s*\.\s*(?:unwrap\s*\(\s*\)|expect\s*\(\s*\"(?:[^\"\\]|\\.)*\"\s*\))\s*;",
        body,
    )
    if declaration is None:
        raise ValueError(f"{path}: unsupported count parsing declaration")
    prelude = body[: declaration.start()]
    allowed_prelude = (
        r"\s*let\s+mut\s+input\s*=\s*String\s*::\s*new\s*\(\s*\)\s*;"
        r"\s*(?:std\s*::\s*)?io\s*::\s*stdin\s*\(\s*\)\s*\.\s*"
        r"(?:read_line|read_to_string)\s*\(\s*&\s*mut\s+input\s*\)\s*\.\s*"
        r"(?:unwrap\s*\(\s*\)|expect\s*\(\s*\"(?:[^\"\\]|\\.)*\"\s*\))\s*;\s*"
    )
    if re.fullmatch(allowed_prelude, prelude) is None:
        raise ValueError(f"{path}: Rust main contains unexpected code before count parsing")
    kernel = body[declaration.end() :]
    if not kernel.strip():
        raise ValueError(f"{path}: missing Rust kernel after count parsing")
    return source[: main.start()], kernel, source[closing + 1 :]


def rust_warm(prefix: str, kernel: str, suffix: str) -> str:
    return (
        prefix.rstrip()
        + "\n\nuse std::io::Write as _;\n\n"
        + "fn main() {\n"
        + '    println!("READY");\n'
        + '    std::io::stdout().flush().expect("flush READY");\n'
        + "    loop {\n"
        + "        let mut benchmark_protocol_input = String::new();\n"
        + "        if std::io::stdin().read_line(&mut benchmark_protocol_input)"
        + '.expect("read benchmark request") == 0 { break; }\n'
        + "        let count: i64 = std::hint::black_box(benchmark_protocol_input.trim()"
        + '.parse().expect("signed 64-bit benchmark input"));\n'
        + "        if count == -1 { break; }\n"
        + "        if count == -2 {\n"
        + '            println!("0");\n'
        + "        } else {\n"
        + textwrap.indent(textwrap.dedent(kernel).strip("\n") + "\n", "            ")
        + "        }\n"
        + '        std::io::stdout().flush().expect("flush benchmark checksum");\n'
        + "    }\n"
        + "}\n"
        + suffix
    )


def write_text(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8", newline="\n")


def generate(output: Path, names: list[str]) -> Path:
    output.mkdir(parents=True, exist_ok=True)
    records = []
    for name, rust_name in WORKLOADS:
        if name not in names:
            continue
        original_python = ROOT / "benchmarks" / f"{name}.py"
        original_rust = ROOT / "benchmarks" / rust_name
        python_source = original_python.read_text(encoding="utf-8-sig")
        rust_source = original_rust.read_text(encoding="utf-8-sig")
        prefix, declaration, suffix, functions = python_parts(python_source, original_python)
        jit_calls = "".join(f"{function}.__jit__()\n" for function in functions)
        if not jit_calls:
            raise ValueError(f"{original_python}: no top-level function for explicit JIT")
        rust_prefix, kernel, rust_suffix = rust_parts(rust_source, original_rust)
        files = {
            "ColdPython": output / f"{name}-cold.py",
            "WarmPython": output / f"{name}-warm.py",
            "ColdRust": output / f"{name}_cold.rs",
            "WarmRust": output / f"{name}_warm.rs",
            "RustPythonJitColdPython": output / f"{name}-rustpython-jit-cold.py",
            "RustPythonJitWarmPython": output / f"{name}-rustpython-jit-warm.py",
        }
        files["ColdPython"].write_bytes(original_python.read_bytes())
        files["ColdRust"].write_bytes(original_rust.read_bytes())
        write_text(files["WarmPython"], python_warm(prefix, suffix))
        write_text(files["WarmRust"], rust_warm(rust_prefix, kernel, rust_suffix))
        write_text(
            files["RustPythonJitColdPython"],
            prefix.rstrip() + "\n\n" + jit_calls + declaration + suffix,
        )
        write_text(files["RustPythonJitWarmPython"], python_warm(prefix, suffix, jit_calls))
        for key in ("ColdPython", "WarmPython", "RustPythonJitColdPython", "RustPythonJitWarmPython"):
            ast.parse(files[key].read_text(encoding="utf-8-sig"), filename=str(files[key]))
        record = {
            "Name": name,
            "OriginalPython": str(original_python),
            "OriginalRust": str(original_rust),
            "OriginalPythonSha256": sha256(original_python),
            "OriginalRustSha256": sha256(original_rust),
            **{key: str(path) for key, path in files.items()},
            **{key + "Sha256": sha256(path) for key, path in files.items()},
            "RustPythonJitFunctions": functions,
            "Derivation": {
                "Cold": "Byte-for-byte copies of original Python and Rust source files.",
                "Python": "AST locates the top-level count: int = int(input()). Prefix definitions/imports run once; its original suffix is indented unchanged inside a count request loop.",
                "Rust": "A guarded count-parser pattern splits main after stdin count parsing. Helpers and kernel statements are retained; only main's stdin and loop/flush protocol change. Each parsed input passes through std::hint::black_box.",
                "RustPythonJit": "Only these Python variants call each top-level function.__jit__() in source order before count input or READY. Errors propagate; no bytecode fallback is added.",
            },
        }
        records.append(record)
    manifest = {
        "SchemaVersion": 1,
        "Generator": {"Path": str(Path(__file__).resolve()), "Sha256": sha256(Path(__file__))},
        "Protocol": {
            "ReadyLine": "READY",
            "QuitInput": -1,
            "NoOpInput": -2,
            "NoOpOutput": "0",
            "PerRequest": "One signed integer count line produces one integer checksum line.",
            "PythonFlush": "The following input() flushes the prior checksum before reading the next count.",
            "RustFlush": "READY and each checksum are explicitly flushed.",
        },
        "Workloads": records,
    }
    manifest_path = output / "manifest.json"
    write_text(manifest_path, json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")
    return manifest_path


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "target/benchmark-comparison/generated")
    parser.add_argument("--workload", action="append", choices=[name for name, _ in WORKLOADS])
    arguments = parser.parse_args()
    manifest = generate(arguments.output.resolve(), arguments.workload or [name for name, _ in WORKLOADS])
    print(manifest)


if __name__ == "__main__":
    main()
