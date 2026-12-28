"""Bind completed V168 measurements to an updated compiler by ELF identity."""

import argparse
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_reference_dicts import digest
from measure_v166_relative import read
import stabilize_reference_dicts


def bind_to_final(measured, final, long_cross, small_range):
    compiler = final / "pyrustc-native"
    report = {"compiler_sha256": digest(compiler), "cases": {}}
    groups = {label: measured / label for label in ("core", "new", "cross", "error")}
    if (measured / "error-prebuilt" / "results.json").exists():
        groups["error-prebuilt"] = measured / "error-prebuilt"
    resolution = long_cross.resolve() if long_cross else final / "long-cross-resolution"
    if (resolution / "results.json").exists():
        groups["long-cross-resolution"] = resolution
    if small_range:
        groups["small-range"] = small_range.resolve()
    for label, folder in groups.items():
        evidence = folder / "results.json"
        for name, row in read(evidence)["cases"].items():
            if small_range and (label, name) == ("new", "small-range"):
                continue
            error_case = label.startswith("error")
            source_name = "source" if error_case else name
            former = evidence.parent / source_name
            out = final / "measurement-elfs" / label / name
            out.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run([compiler, "build", f"{former}.py", "-O2", "-o", out],
                           check=True, stdout=subprocess.DEVNULL)
            measured_elf = former.parent / "native" if error_case else former
            if "apps" in row:
                assert all(digest(Path(app[0])) == row["elfs"][arm] for arm, app in row["apps"].items())
            assert digest(measured_elf) == row["elfs"]["native"]
            same = digest(former) == digest(out)
            wrapper_inputs = {}
            if error_case:
                # Only the compiler-generated inputs are replaced. The
                # independently linked driver and error consumer are unchanged.
                for original in [Path(f"{former}.ll"), *sorted(former.parent.glob("source.*.o"))]:
                    suffix = original.name.removeprefix(former.name)
                    wrapper_inputs[suffix] = digest(original) == digest(Path(f"{out}{suffix}"))
                same &= all(wrapper_inputs.values())
            report["cases"][f"{label}/{name}"] = {
                "measured_elf_sha256": row["elfs"]["native"],
                "rebuilt_source_elf_sha256": digest(out),
                "identical": same,
                "wrapper_inputs_identical": wrapper_inputs,
                "results": str(evidence),
            }
    save(final / "measurement-bindings.json", report)
    assert all(row["identical"] for row in report["cases"].values()), report
    print(f"{len(report['cases'])} measurement artifacts bound")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stabilization", type=Path)
    parser.add_argument("--final", type=Path)
    parser.add_argument("--long-cross", type=Path)
    parser.add_argument("--small-range", type=Path)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    if args.final:
        bind_to_final(root, args.final.resolve(), args.long_cross, args.small_range)
        return
    refined = root / "refined"
    compiler = refined / "pyrustc-native"
    report = {"compiler_sha256": digest(compiler), "new": {}}
    out = refined / "measurement-elfs"
    out.mkdir(exist_ok=True)
    for group in ("new", "core-new", "error"):
        results = read(root / group / "results.json")
        for name, row in results["cases"].items():
            source_name = "source" if group == "error" else name
            former = root / group / source_name
            candidate = out / name
            subprocess.run([compiler, "build", f"{former}.py", "-O2", "-o", candidate], check=True,
                           stdout=subprocess.DEVNULL)
            previous = digest(former)
            rebuilt = digest(candidate)
            if group == "error":
                # The benchmark wrapper is linked to the kernel's unoptimized
                # IR. Verify every input to that wrapper before reusing it.
                ir_identical = digest(Path(f"{former}.ll")) == digest(Path(f"{candidate}.ll"))
                companions = sorted(former.parent.glob(f"{former.name}.*.o"))
                supports_identical = all(
                    digest(path) == digest(out / (candidate.name + path.name.removeprefix(former.name)))
                    for path in companions)
                measured = Path(row["apps"]["native"][0])
                assert digest(measured) == row["elfs"]["native"]
                same = rebuilt == previous and ir_identical and supports_identical
            else:
                assert previous == row["elfs"]["native"]
                same = rebuilt == previous
            report["new"][name] = {
                "measured_elf_sha256": row["elfs"]["native"], "rebuilt_source_elf_sha256": rebuilt,
                "identical": same, "original_results": str(root / group / "results.json"),
            }
    save(refined / "measurement-bindings.json", report)

    protocol = read(refined / "new/protocol.json")
    retry = refined / "confirm"
    retry.mkdir(exist_ok=True)
    (retry / "peak-rss").write_bytes((refined / "new/peak-rss").read_bytes())
    (retry / "peak-rss").chmod(0o755)
    selected = {name: entry for name, entry in protocol["cases"].items()
                if name == "long-cross" or not report["new"][name]["identical"]}
    # Initial long-cross invocations were too short on both generated and
    # practical Rust ELFs. Keep their input fixed and batch 16 invocations.
    selected["long-cross"]["groups"] = 16
    protocol["cases"] = selected
    protocol["harness_sha256"] = digest(Path(stabilize_reference_dicts.__file__))
    save(retry / "protocol.json", protocol)
    print({name: row["identical"] for name, row in report["new"].items()})
    print("confirmation", list(selected))


if __name__ == "__main__":
    main()
