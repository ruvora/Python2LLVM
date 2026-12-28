"""Independent slot probes and unchanged V167 product A/B cases."""

import argparse
import hashlib
import json
from pathlib import Path
from statistics import median
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, rss_probe, run, save, summarize


SOURCE = Path(__file__).resolve().parent
BACKEND = SOURCE.parents[1] / "src" / "backend"
LAYOUTS = (8, 16, 24, 32, 40)
COUNTS = {"static": 2_000_000, "owned": 750_000, "shared": 2_000_000,
          "windows": 500_000, "windows-detach": 500_000}
REPEATS = 15
PRODUCT_MINIMUM_NS = 20_000_000


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def checked(command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def rss_executable(directory):
    probe = directory / "peak-rss"
    checked(["cc", "-O2", SOURCE.parent / "peak_rss.c", "-o", probe])
    return probe


def rust_sizes(directory):
    source = directory / "rust-layouts.rs"
    source.write_text("""use std::{mem::{size_of, align_of}, rc::Rc};
fn main() {
    println!("{} {}", size_of::<&str>(), align_of::<&str>());
    println!("{} {}", size_of::<String>(), align_of::<String>());
    println!("{} {}", size_of::<Rc<str>>(), align_of::<Rc<str>>());
    println!("{} {}", size_of::<(Rc<str>, usize, usize)>(), align_of::<(Rc<str>, usize, usize)>());
    println!("{} {}", size_of::<Vec<String>>(), align_of::<Vec<String>>());
}
""")
    executable = directory / "rust-layouts"
    checked(["rustc", "--edition=2024", source, "-o", executable])
    output = subprocess.check_output([executable], text=True)
    return {name: dict(zip(("size", "alignment"), map(int, line.split())))
            for name, line in zip(("&str", "String", "Rc<str>", "shared_range", "Vec"), output.splitlines())}


def independent(directory):
    probe = rss_executable(directory)
    executables = {}
    source = SOURCE / "reference_list_layouts.c"
    for width in LAYOUTS:
        executable = directory / f"layout-{width}"
        compile_args = ["-std=c11", "-Wall", "-Wextra", "-Werror", f"-DSLOT_BYTES={width}",
                        source, BACKEND / "list_support.c"]
        checked(["cc", "-O2", *compile_args, "-o", executable])
        checked([executable, "self-test"])
        sanitized = directory / f"layout-{width}-sanitized"
        checked(["cc", "-O1", "-g", "-fsanitize=address,undefined", "-no-pie",
                 *compile_args, "-o", sanitized])
        checked([sanitized, "self-test"])
        for mode in COUNTS:
            result = run([sanitized, mode, "--trace"], 17)
            if result["status"] != 0:
                raise RuntimeError(result["output"])
            json.loads(result["output"])
        executables[width] = executable

    report = {"core": cpu_pin(), "count_by_mode": COUNTS, "repeats": REPEATS,
              "probe_source_sha256": sha(source), "rust_layouts": rust_sizes(directory),
              "elf_sha256": {width: sha(app) for width, app in executables.items()}, "cases": {}}
    for mode, count in COUNTS.items():
        raw = {width: {"cpu": [], "rss": []} for width in LAYOUTS}
        traces = {}
        for width, app in executables.items():
            trace = run([app, mode, "--trace"], count)
            assert trace["status"] == 0, trace
            traces[width] = json.loads(trace["output"])
        for i in range(REPEATS):
            for width in LAYOUTS[i % len(LAYOUTS):] + LAYOUTS[:i % len(LAYOUTS)]:
                command = [executables[width], mode]
                cpu, rss = run(command, count), rss_probe(probe, command, count)
                assert cpu["status"] == 0, cpu
                for sample in (cpu, rss):
                    sample["phases"] = json.loads(sample.pop("output"))
                    assert sample["phases"]["checksum"] == traces[40]["checksum"], (mode, width)
                raw[width]["cpu"].append(cpu)
                raw[width]["rss"].append(rss)
        report["cases"][mode] = {}
        for width, samples in raw.items():
            phases = {key: median(row["phases"][key] for row in samples["cpu"])
                      for key in ("prepare_ns", "build_ns", "scan_ns", "random_ns", "pop_and_drop_ns")}
            report["cases"][mode][width] = {
                "cpu_ns_median": median(row["cpu_ns"] for row in samples["cpu"]),
                "rss_kib_median": median(row["peak_rss_kib"] for row in samples["rss"]),
                "phases_ns_median": phases, "trace": traces[width], "samples": samples,
            }
        assert len({row["checksum"] for row in traces.values()}) == 1, mode
        save(directory / "independent-layouts.json", report)


def trace_product(app, count, directory, *, object_path=None, expected=None):
    obj = directory / "allocator.o"
    if not obj.exists():
        checked(["cc", "-O2", "-DPYR_TRACE_REF_ELEMENTS", "-c",
                 SOURCE.parent / "list_allocator_trace.c", "-o", obj])
    support = [Path(f"{app}.list.o")]
    for kind, source, flags in (
        ("ref_list", "ref_list_support.c", ["-DPYR_TRACE_REF_ELEMENTS"]),
        ("string", "string_support.c", ["-DPYR_REFERENCE_LIST_STRINGS", "-DPYR_STRING_COPY_TRACE"]),
    ):
        if Path(f"{app}.{kind}.o").exists():
            replacement = directory / f"{kind}-traced.o"
            if not replacement.exists():
                checked(["cc", "-O2", "-fPIC", "-ffunction-sections", *flags,
                         "-c", BACKEND / source, "-o", replacement])
            support.append(replacement)
    traced = (directory if object_path else app.parent) / f"{app.name}-traced"
    checked(["cc", "-pie", "-Wl,--gc-sections,--wrap=malloc,--wrap=free,--wrap=realloc",
             object_path or f"{app}.o", obj, *[path for path in support if path.exists()], "-o", traced])
    result = checked([traced], input=f"{count}\n", text=True, capture_output=True)
    assert result.stdout.strip() == (str(count * 6) if expected is None else expected.strip())
    return json.loads(result.stderr)


def compare_product(directory, compiler, previous, evidence):
    probe = rss_executable(directory)
    old = json.loads((evidence / "results.json").read_text())
    rust = evidence / "rust-probe"
    assert sha(rust) == old["rust_elf_sha256"]
    report = {"core": cpu_pin(), "repeats": REPEATS, "minimum_cpu_ns": PRODUCT_MINIMUM_NS,
              "compiler_sha256": sha(compiler), "previous_sha256": sha(previous),
              "rust_elf_sha256": sha(rust), "cases": {}}
    for case, measured in old["programs"].items():
        count = measured["n"]
        source = evidence / f"{case}.py"
        binaries = {}
        notes = {}
        for group, tool in [("before", previous), ("after", compiler)]:
            folder = directory / group
            folder.mkdir(exist_ok=True)
            app = folder / case
            checked([tool, "build", source, "-O2", "-o", app],
                    env={"PATH": "/usr/bin:/bin"}, stdout=subprocess.DEVNULL)
            binaries[group] = [app]
            notes[group] = {"elf_sha256": sha(app),
                            "stride": json.loads(Path(f"{app}.json").read_text())["native_reference_list_element_stride"],
                            "allocator_trace_512": trace_product(app, 512, directory)}
        assert notes["before"]["elf_sha256"] == measured["native_elf_sha256"], case
        binaries["practical"] = [rust, "static" if case == "static-literals" else case]
        pairs = []
        for index in range(REPEATS):
            order = tuple(binaries) if index % 2 == 0 else tuple(reversed(binaries))
            pair = {mode: {"idle": run(binaries[mode], 0), "loaded": run(binaries[mode], count),
                           "rss": rss_probe(probe, binaries[mode], count)} for mode in order}
            for row in pair.values():
                assert row["idle"]["status"] == row["loaded"]["status"] == 0, row
                assert row["loaded"]["output"].strip() == row["rss"]["output"].strip() == str(count * 6)
            pairs.append(pair)
        net = [{mode: row["loaded"]["cpu_ns"] - row["idle"]["cpu_ns"]
                for mode, row in pair.items()} for pair in pairs]
        metrics = {"cpu_ns_median": {mode: median(p[mode] for p in net) for mode in binaries},
                   "rss_kib_median": {mode: median(p[mode]["rss"]["peak_rss_kib"] for p in pairs) for mode in binaries}}
        for mode in ("before", "after"):
            duration = min(min(p[mode], p["practical"]) for p in net)
            metrics[mode] = {
                "cpu": (summarize([p["practical"] / p[mode] for p in net], .90, True)
                        if duration >= PRODUCT_MINIMUM_NS else {"verdict": "MEASUREMENT_UNRESOLVED"}),
                "rss": summarize([p[mode]["rss"]["peak_rss_kib"] / p["practical"]["rss"]["peak_rss_kib"]
                                  for p in pairs], 1.20, False),
            }
        report["cases"][case] = {"source_sha256": sha(source), "count": count,
                                  "binaries": notes, "metrics": metrics, "pairs": pairs}
        save(directory / "product-origin-ab.json", report)


def compare_static_storage(directory):
    """Compare the fixed product path with its exact C borrowing operation."""
    product = json.loads((directory / "product-origin-ab.json").read_text())
    record = product["cases"]["static"]
    app = directory / "after" / "static"
    assert sha(app) == record["binaries"]["after"]["elf_sha256"]
    probe = directory / "peak-rss"
    rust = directory / "rust-static-matched"
    objects = [Path(f"{app}.{kind}.o") for kind in ("ref_list", "list", "string")]
    checked(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes", "--cfg", "matched",
             SOURCE / "reference_list_probe.rs", "-o", rust, *[f"-Clink-arg={obj}" for obj in objects]])
    count = record["count"]
    commands = {"native": [app], "matched": [rust, "matched-static-borrowed"]}
    core = cpu_pin()
    pairs = []
    for index in range(REPEATS):
        order = tuple(commands) if index % 2 == 0 else tuple(reversed(commands))
        rows = {name: {"idle": run(commands[name], 0), "loaded": run(commands[name], count),
                       "rss": rss_probe(probe, commands[name], count)} for name in order}
        assert all(row["idle"]["status"] == row["loaded"]["status"] == 0
                   and row["loaded"]["output"].strip() == row["rss"]["output"].strip() == str(count * 6)
                   for row in rows.values())
        pairs.append(rows)
    net = [{name: row["loaded"]["cpu_ns"] - row["idle"]["cpu_ns"] for name, row in pair.items()}
           for pair in pairs]
    cpu = (summarize([row["matched"] / row["native"] for row in net], .90, True)
           if min(min(row.values()) for row in net) >= PRODUCT_MINIMUM_NS
           else {"verdict": "MEASUREMENT_UNRESOLVED"})
    rss = summarize([pair["native"]["rss"]["peak_rss_kib"] / pair["matched"]["rss"]["peak_rss_kib"]
                     for pair in pairs], 1.20, False)
    save(directory / "matched-static-borrowing.json", {
        "core": core, "count": count, "compiler_sha256": product["compiler_sha256"],
        "product_elf_sha256": sha(app), "rust_elf_sha256": sha(rust),
        "linked_objects": {obj.name: sha(obj) for obj in objects}, "cpu": cpu, "rss": rss, "pairs": pairs,
    })


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--product", nargs=3, type=Path, metavar=("NEW", "OLD", "OLD_EVIDENCE"))
    mode.add_argument("--matched-static", action="store_true")
    args = parser.parse_args()
    output = args.directory.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.product:
        compare_product(output, *(path.resolve() for path in args.product))
    elif args.matched_static:
        compare_static_storage(output)
    else:
        independent(output)
