"""V167 slot and owned-element pilot. The fixed protocol saves all raw pairs."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, rss_probe, run, save, summarize


PROGRAMS = {
    "static": ('"start"', '"ending!"', "first", "second"),
    "static-literals": ('"start"', '"ending!"', '"start"', '"ending!"'),
    "owned": ('"star"', '"ending"', 'first + "t"', 'second + "!"'),
    "shared": ('"star"', '"ending"', "first", "second"),
}
REPEATS = 15
MINIMUM_CPU_NS = 20_000_000


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pilot(compiler, directory):
    folder = directory.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    probe, rust = folder / "peak-rss", folder / "rust-probe"
    source = Path(__file__).resolve().parent
    subprocess.run(["cc", "-O2", source.parent / "peak_rss.c", "-o", probe], check=True)
    subprocess.run(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
                    source / "reference_list_probe.rs", "-o", rust], check=True)
    report = {"compiler_sha256": digest(compiler), "rust_elf_sha256": digest(rust),
              "core": cpu_pin(), "repeats": REPEATS, "minimum_cpu_ns": MINIMUM_CPU_NS,
              "isolated_layouts": {}, "programs": {}}
    for layout in ("40", "32", "24", "8"):
        command = [rust, layout]
        layout_n = 4_000_000
        samples = [rss_probe(probe, command, layout_n) for _ in range(REPEATS)]
        assert all(r["output"].strip() == str(layout_n * 6) for r in samples)
        report["isolated_layouts"][layout] = {
            "n": layout_n, "rss_kib_median": median(r["peak_rss_kib"] for r in samples),
            "samples": samples,
        }
    for name, (first, second, odd, even) in PROGRAMS.items():
        path, elf = folder / f"{name}.py", folder / name
        entry = f"print(kernel(int(input()), {first}, {second}))\n"
        if name == "shared":
            entry = (
                "def share(n: int, prefix: str, suffix: str) -> int:\n"
                '    return kernel(n, prefix + "t", suffix + "!")\n'
                f"print(share(int(input()), {first}, {second}))\n"
            )
        path.write_text(f"""def kernel(n: int, first: str, second: str) -> int:
    xs: list[str] = []
    for i in range(n):
        if i % 2 == 0:
            xs.append({odd})
        else:
            xs.append({even})
    result = 0
    for i in range(len(xs)):
        result += len(xs[i])
    return result
""" + entry)
        subprocess.run([compiler, "build", path, "-O2", "-o", elf], check=True,
                       stdout=subprocess.DEVNULL, env={"PATH": "/usr/bin:/bin"})
        if name == "shared":
            ir = elf.with_suffix(".ll").read_text()
            assert "@pyr_native_string_concat_shared" in ir or "%shared.owner" in ir
        commands = {"native": [elf], "rust": [rust, "static" if name == "static-literals" else name]}
        n = 2_000_000 if name == "owned" else 4_000_000
        pairs = []
        for i in range(REPEATS):
            order = tuple(commands) if i % 2 == 0 else tuple(reversed(commands))
            pairs.append({mode: {"idle": run(commands[mode], 0), "loaded": run(commands[mode], n),
                                 "rss": rss_probe(probe, commands[mode], n)} for mode in order})
        def cpu(sample):
            return sample["loaded"]["cpu_ns"] - sample["idle"]["cpu_ns"]

        assert all(row[mode]["loaded"]["output"].strip() == row[mode]["rss"]["output"].strip() == str(n * 6)
                   and row[mode]["loaded"]["status"] == 0
                   for row in pairs for mode in commands)
        duration_valid = min(cpu(row[mode]) for row in pairs for mode in commands) >= MINIMUM_CPU_NS
        report["programs"][name] = {
            "n": n, "native_elf_sha256": digest(elf),
            "cpu_ns": {mode: median(cpu(row[mode]) for row in pairs) for mode in commands},
            "rss_kib": {mode: median(row[mode]["rss"]["peak_rss_kib"] for row in pairs)
                        for mode in commands},
            "cpu": (summarize([cpu(row["rust"]) / cpu(row["native"]) for row in pairs], 0.90, True)
                    if duration_valid else {"verdict": "MEASUREMENT_UNRESOLVED"}),
            "rss": summarize([row["native"]["rss"]["peak_rss_kib"] /
                              row["rust"]["rss"]["peak_rss_kib"] for row in pairs], 1.20, False),
            "pairs": pairs,
        }
        save(folder / "results.json", report)


def matched(directory):
    folder = directory.resolve()
    approved_inputs = json.loads((folder / "results.json").read_text())
    probe, rust = folder / "peak-rss", folder / "rust-matched"
    source = Path(__file__).with_name("reference_list_probe.rs").resolve()
    objects = [folder / f"shared.{kind}.o" for kind in ("ref_list", "list", "string")]
    subprocess.run(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes", "--cfg", "matched",
                    source, "-o", rust, *[f"-Clink-arg={obj}" for obj in objects]], check=True)
    report = {"compiler_sha256": approved_inputs["compiler_sha256"], "rust_elf_sha256": digest(rust),
              "core": cpu_pin(), "repeats": REPEATS, "minimum_cpu_ns": MINIMUM_CPU_NS,
              "storage": {obj.name: digest(obj) for obj in objects}, "cases": {}}
    for name in ("static", "owned", "shared"):
        original = approved_inputs["programs"][name]
        app = folder / name
        assert digest(app) == original["native_elf_sha256"]
        n = original["n"]
        commands = {"native": [app], "matched": [rust, f"matched-{name}"]}
        pairs = []
        for i in range(REPEATS):
            order = tuple(commands) if i % 2 == 0 else tuple(reversed(commands))
            pairs.append({mode: {"idle": run(commands[mode], 0), "loaded": run(commands[mode], n),
                                 "rss": rss_probe(probe, commands[mode], n)} for mode in order})
        elapsed = [{mode: row[mode]["loaded"]["cpu_ns"] - row[mode]["idle"]["cpu_ns"]
                    for mode in commands} for row in pairs]
        assert all(row[mode]["loaded"]["output"].strip() == row[mode]["rss"]["output"].strip() == str(n * 6)
                   and row[mode]["loaded"]["status"] == 0 for row in pairs for mode in commands)
        cpu = (summarize([row["matched"] / row["native"] for row in elapsed], 0.90, True)
               if min(min(row.values()) for row in elapsed) >= MINIMUM_CPU_NS
               else {"verdict": "MEASUREMENT_UNRESOLVED"})
        rss = summarize([row["native"]["rss"]["peak_rss_kib"] /
                         row["matched"]["rss"]["peak_rss_kib"] for row in pairs], 1.20, False)
        report["cases"][name] = {"n": n, "native_elf_sha256": digest(app), "cpu": cpu, "rss": rss, "pairs": pairs}
        save(folder / "matched-results.json", report)


def verify(compiler, directory):
    folder = directory.resolve()
    practical = json.loads((folder / "results.json").read_text())
    same_storage = json.loads((folder / "matched-results.json").read_text())
    assert digest(folder / "rust-probe") == practical["rust_elf_sha256"]
    assert digest(folder / "rust-matched") == same_storage["rust_elf_sha256"]
    for name, checksum in same_storage["storage"].items():
        assert digest(folder / name) == checksum, name
    output = folder / "verified"
    output.mkdir(exist_ok=True)
    report = {"compiler_sha256": digest(compiler),
              "measured_compiler_sha256": practical["compiler_sha256"], "cases": {}}
    for name, measured in practical["programs"].items():
        app = output / name
        subprocess.run([compiler, "build", folder / f"{name}.py", "-O2", "-o", app],
                       check=True, stdout=subprocess.DEVNULL, env={"PATH": "/usr/bin:/bin"})
        checksum = digest(app)
        assert checksum == measured["native_elf_sha256"] == digest(folder / name), name
        if name in same_storage["cases"]:
            assert checksum == same_storage["cases"][name]["native_elf_sha256"], name
        report["cases"][name] = {"elf_sha256": checksum}
    save(output / "identities.json", report)
    print(f"{len(report['cases'])} measured ELFs match the candidate")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("directory", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--matched", action="store_true")
    mode.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    if args.matched:
        matched(args.directory)
    elif args.verify:
        verify(args.compiler.resolve(), args.directory)
    else:
        pilot(args.compiler.resolve(), args.directory)
