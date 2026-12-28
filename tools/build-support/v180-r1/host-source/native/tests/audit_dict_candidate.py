"""Audit measured dictionary ELFs and keep independent storage counters."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess


def run(args, **kwargs):
    return subprocess.run(args, capture_output=True, check=True, **kwargs).stdout


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("bench", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--contracts", type=Path)
    args = parser.parse_args()
    compiler, bench, output = (item.resolve() for item in (args.compiler, args.bench, args.output))
    output.mkdir(parents=True, exist_ok=True)
    measurements = json.loads((bench / "results.json").read_text())
    assert measurements["compiler_sha256"] == sha(compiler)
    source_root = Path(__file__).resolve().parents[1]
    support = output / "counted-support.o"
    tracker = output / "counters.o"
    plain_support = output / "product-support.o"
    run(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC",
         "-ffunction-sections", "-c", "src/backend/dict_support.c", "-o", plain_support],
        cwd=source_root)
    run(["cc", "-O2", "-DPYR_DICT_MEASURE", "-c", source_root / "src/backend/dict_support.c", "-o", support])
    run(["cc", "-O2", "-c", source_root / "tests/dict_metrics.c", "-o", tracker])
    wrappers = ["malloc", "calloc", "free", "pyr_native_dict_retain", "pyr_native_dict_release",
                "pyr_native_dict_delete"]

    def counters(app, workload):
        counter_app = output / f"{app.name}-counted"
        run(["cc", "-pie", Path(f"{app}.o"), support, tracker,
             *[f"-Wl,--wrap={symbol}" for symbol in wrappers], "-o", counter_app])
        execution = subprocess.run([counter_app], input=workload, capture_output=True, check=True)
        assert execution.stdout == run([app], input=workload)
        result = json.loads(execution.stderr)
        assert result["allocations"] == result["frees"] and result["leaked_bytes"] == 0, result
        return result

    checked = {}
    env = dict(os.environ, PATH="/usr/bin:/bin")
    for name, row in measurements["cases"].items():
        app = bench / name
        recompiled = output / name
        trace = output / (name + ".strace")
        run(["strace", "-fqq", "-s", "4096", "-e", "trace=execve,execveat,%file", "-o", trace,
             compiler, "build", row.get("source", bench / f"{name}.py"), "-O2", "-o", recompiled], env=env)
        assert sha(app) == sha(recompiled) == row["elf_sha256"], name
        traced = trace.read_text()
        commands = re.findall(r'execve\("([^"]+)"[^\n]+ = 0', traced)
        assert commands and Path(commands[0]) == compiler, commands
        assert {Path(command).name for command in commands[1:]} <= {"cc", "collect2", "ld"}, commands
        assert not re.search(r'"[^"]+\.(?:rs|rlib|rmeta|rast)"', traced), name
        meta = json.loads(Path(f"{app}.json").read_text())
        assert not meta["runtime_services"] and meta["bridge_archive"] is None, name
        if meta["native_dict_support"]:
            assert sha(Path(f"{app}.dict.o")) == sha(plain_support), name
        assert not re.search(r"(?:pyr_v1_|pyr_runtime_bridge)", run(["nm", app]).decode()), name
        assert meta["dict_layout"]["size"] == 64 and meta["dict_layout"]["alignment"] == 8
        workload = f"{row['iterations']}\n".encode()
        metrics = counters(app, workload)
        assert metrics["retains"] == metrics["releases"] == 0, (name, metrics)
        if name.startswith("fixed-"):
            assert metrics["allocations"] == 0 and not meta["native_dict_support"], (name, metrics)
        checked[name] = {"elf_sha256": sha(app), "build_commands": commands,
                         "compatibility_services": [], "metrics": metrics}
    if args.contracts:
        overlap = counters(args.contracts.resolve() / "overlap-O2", b"")
        assert overlap["retains"] and overlap["releases"] > overlap["retains"], overlap
        checked["shared-overlapping-owners"] = overlap
    (output / "audit.json").write_text(json.dumps(checked, indent=2) + "\n")
    print(f"{len(checked)} dictionary evidence rows")


if __name__ == "__main__":
    main()
