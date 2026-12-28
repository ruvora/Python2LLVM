"""Connect final V167 ELFs to their timed samples and to the V166 CPU/RSS gates."""

import argparse
from pathlib import Path
import subprocess

from benchmark import save
from benchmark_reference_list_product import independent
from measure_v166_relative import read, sha


def rebuild(compiler, measured, destination):
    source = read(Path(f"{measured}.json"))["source"]
    subprocess.run([compiler, "build", source, "-O2", "-o", destination], check=True,
                   stdout=subprocess.DEVNULL)


def audit_product(compiler, old, final, replacement, report):
    for suite, count in (("benchmark", 13), ("matched", 4), ("independent", 2)):
        source = old / suite / "results.json"
        previous = read(source)
        assert len(previous["cases"]) == count
        destination = final / suite
        destination.mkdir(exist_ok=True)
        evidence = {"compiler_sha256": sha(compiler), "cases": {}}
        for name, row in previous["cases"].items():
            sample = source
            measured = old / suite / name
            target = destination / name
            if suite == "benchmark" and name in replacement["cases"]:
                row = replacement["cases"][name]
                sample = final / "replace-self-duration/results.json"
                measured = final / "replace-self" / name
            elif suite == "benchmark" and name == "owned":
                sample = old / "confirmation/results.json"
                row = read(sample)["cases"][name]
            assert sha(measured if suite != "independent" else measured.with_name(f"{name}-independent") / "native") == row["elf_sha256"]
            rebuild(compiler, measured, target)
            restored = target
            if suite == "independent":
                wrapper = destination / f"{name}-independent"
                wrapper.mkdir(exist_ok=True)
                restored, _ = independent(target, old / suite / f"{name}.rs", wrapper)
            assert sha(restored) == row["elf_sha256"], (suite, name)
            evidence["cases"][name] = {**row, "measurement": str(sample)}
            report["product"][f"{suite}/{name}"] = {"elf_sha256": row["elf_sha256"], "measurement": str(sample),
                                                    "cpu": row["cpu"], "rss": row["rss"]}
        save(destination / "results.json", evidence)


def audit_v166(final, prior, report):
    old = read(prior)["cases"]
    audit = read(final / "v166-elf/regression.json")["cases"]
    paired = read(final / "v166-ab/results.json")["cases"]
    assert len(audit) == 71 and all(row["elf_identical"] for row in audit.values())
    for name, row in old.items():
        value = paired.get(name, row)
        measured = row["v167_sha256"]
        if name == "independent-final/long-lookups":
            assert sha(final / "v166-ab/independent") == measured
        else:
            assert audit[name]["candidate_elf_sha256"] == measured
        if name in paired:
            assert value["a_sha256"] == row["v166_sha256"] and value["b_sha256"] == measured
        report["v166"][name] = {"elf_sha256": measured, **({"cpu": value["cpu"]} if "cpu" in value else {}),
                                **({"rss": row["rss"]} if "rss" in row else {})}


def gates(report):
    product = report["product"]
    practical = {name.split("/", 1)[1]: row for name, row in product.items() if name.startswith("benchmark/")}
    practical.update({name.split("/", 1)[1]: row for name, row in product.items() if name.startswith("independent/")})
    matched = {name: row for name, row in product.items() if name.startswith("matched/")}
    return {name: {metric: {"passed": sum(row[metric]["verdict"] == "PASS" for row in cases.values() if metric in row),
                            "total": sum(metric in row for row in cases.values())} for metric in ("cpu", "rss")}
            for name, cases in (("practical", practical), ("same_c_storage", matched), ("v166", report["v166"]))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old_product", type=Path)
    parser.add_argument("prior_v166", type=Path)
    parser.add_argument("final", type=Path)
    args = parser.parse_args()
    old, final = args.old_product.resolve(), args.final.resolve()
    compiler = final / "pyrustc-native"
    replacement = read(final / "replace-self-duration/results.json")
    assert replacement["compiler_sha256"] == sha(compiler)
    report = {"compiler_sha256": sha(compiler), "product": {}, "v166": {}}
    audit_product(compiler, old, final, replacement, report)
    audit_v166(final, args.prior_v166, report)
    report["gates"] = gates(report)
    save(final / "release-evidence.json", report)
    print(f"{len(report['product'])} timed product ELFs and {len(report['v166'])} V166 cases linked to the final candidate")


if __name__ == "__main__":
    main()
