"""Rebuild V168's archived ELF cases at the original source paths."""
import argparse
import os
from pathlib import Path
import runpy
import shutil

from benchmark import save
from measure_v166_relative import read, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    checkout, archive, candidate, output = (Path.cwd(), args.archive.resolve(),
                                            args.candidate.resolve(), args.output.resolve())
    os.chdir(archive)
    replay = runpy.run_path(str(archive / "verify/replay.py"))
    receipt = read(archive / "RELEASE-BASELINE.json")
    assert sha(archive / "bin/pyrustc-native") == receipt["compiler_sha256"]
    report = {"compiler_sha256": sha(candidate), "baseline_sha256": receipt["compiler_sha256"], "cases": {}}

    def rebuild(label, case):
        source = Path(case["source_path_at_build"])
        local = source if source.is_absolute() else checkout / source
        assert local.is_relative_to(checkout) and sha(local) == sha(archive / case["source"]), local
        dest = output / label / "app"
        dest.parent.mkdir(parents=True, exist_ok=True)
        # Some old programs deliberately embed the relative spelling of the source path.
        os.chdir(checkout)
        try:
            replay["success"]([candidate, "build", source, "-O2", "-o", dest], env=os.environ)
        finally:
            os.chdir(archive)
        app = dest
        if "allocator_barrier" in case:
            replay["success"](["cc", "-no-pie", f"{dest}.o", archive / case["allocator_barrier"],
                               "-Wl,--wrap=malloc", "-o", dest])
        if "rust_source" in case:
            wrapper = dest.parent / "driver"
            wrapper.mkdir(exist_ok=True)
            app, _ = replay["independent"](dest, archive / case["rust_source"], wrapper)
        if "wrapper" in case:
            original = archive / case["elf"]
            inputs_equal = [sha(Path(f"{dest}.ll")) == sha(original.parent / "source.ll")]
            inputs_equal.extend(sha(path) == sha(original.parent / path.name.replace("app.", "source.", 1))
                                for path in sorted(dest.parent.glob("app.*.o")))
            app = replay["rebuild_error"]({**case, "source": str(local)}, dest)
            # The original wrapper consumed exactly the same IR and support objects.
            # Its separately named linker object files may affect the symbol table.
            report["cases"].setdefault(label, {})["wrapper_inputs_equal"] = all(inputs_equal)
        bind(label, case, app)

    def bind(label, case, app):
        original = archive / case["elf"]
        assert sha(original) == case["sha256"], original
        measured = sha(app)
        report["cases"].setdefault(label, {}).update(
            baseline=str(original), candidate=str(app), approved_sha256=case["sha256"],
            candidate_sha256=measured, identical=measured == case["sha256"])
        save(output / "elf-audit.json", report)
        print(label, "same" if measured == case["sha256"] else "different", flush=True)

    for label, case in receipt["regression"].items():
        rebuild(f"regression/{label}", case)
    for label, case in receipt["measured"].items():
        rebuild(f"measured/{label}", case)
    rebuild("approved/compaction", receipt["compaction"]["approved"])
    case = receipt["independent"]
    driver = output / "approved/independent"
    driver.mkdir(parents=True, exist_ok=True)
    for name in ("driver.c", "main.c"):
        shutil.copy2(archive / case[name], driver / name)
    replay["success"](["cc", "-O2", "-c", driver / "driver.c", "-o", driver / "driver.o"])
    independent = replay["rebuild_independent"](driver, output / "regression/independent-final/original/app", driver)
    bind("approved/independent", case, independent)
    report["v168_compaction_fresh_cpu"] = receipt["compaction"]["fresh_cpu"]
    report["v168_compaction_previous_cpu"] = receipt["compaction"]["previous_cpu"]
    save(output / "elf-audit.json", report)


if __name__ == "__main__":
    main()
