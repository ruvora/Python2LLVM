"""Rebuild the seven services from each packaged installer, then cold-build after rollback."""

from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory

from check_installation import assert_build, run
from harness import digest, dump, load
from install import verify


def check(extracted, approved, projects, freeze):
    assert set(Path("/sys/class/net").iterdir()) == {Path("/sys/class/net/lo")}
    assert len(freeze["elf"]) == 7
    for name, spec in freeze["elf"].items():
        for member, expected in spec["project"].items():
            assert digest(projects / name / member) == expected, (name, member)
    baseline = "v1.2.0"
    results = {}
    for flavor in ("native", "hybrid"):
        suffix = "-hybrid" if flavor == "hybrid" else ""
        bundle = extracted / "install" / flavor
        previous = approved / "install" / flavor
        current = verify(bundle / "payload")
        old = verify(previous / "payload")
        for member, record in freeze["product"].items():
            assert current["files"][member] == record["candidate"], (flavor, member)
            assert old["files"][member] == record["baseline"], (flavor, member)
        manifest = digest(bundle / "payload/release.json")
        assert current["version"] == "v1.3.0" + suffix and manifest == freeze["installer_payloads"][flavor]
        if suffix:
            hybrid_files = lambda files: {key: sha for key, sha in files.items() if key.startswith("hybrid/")}
            assert hybrid_files(current["files"]) == hybrid_files(old["files"])
        with TemporaryDirectory(prefix=f"restore-{flavor}-", dir=extracted.parent) as folder:
            directory = Path(folder)
            prefix = directory / "installed"
            cli = prefix / "bin/pyrustc"
            run(previous / "install.sh", "--prefix", prefix)
            run(bundle / "install.sh", "--prefix", prefix)
            assert f"v1.3.0{suffix} " in run(cli, "--version").splitlines()[0]
            rebuilt = {}
            for name, spec in freeze["elf"].items():
                target = directory / f"{name}.elf"
                assert_build(cli, projects / name, target)
                rebuilt[name] = digest(target)
                assert rebuilt[name] == spec["programs"]["native"]["sha256"], (flavor, name)
            run(bundle / "install.sh", "--prefix", prefix, "--rollback", baseline + suffix)
            assert f"{baseline}{suffix} " in run(cli, "--version").splitlines()[0]
            target = directory / "rollback.elf"
            assert_build(cli, projects / "a7a", target)
            cold = digest(target)
            assert cold == freeze["elf"]["a7a"]["programs"]["approved"]["sha256"]
            results[flavor] = {"manifest_sha256": manifest, "rebuilt_elf_sha256": rebuilt,
                               "rollback_cold_build_sha256": cold}
    return results


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for key in ("extracted", "approved", "projects", "freeze", "receipt"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    profiles = check(args.extracted, args.approved, args.projects, load(args.freeze))
    dump(args.receipt, {"offline": True, "candidate_receipt_sha256": digest(args.freeze), "profiles": profiles})
