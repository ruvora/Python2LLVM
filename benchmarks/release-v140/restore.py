"""Verify both installers, cache reuse, rollback, and an offline source rebuild."""
from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory

from check_installation import assert_build, run
from harness import digest, dump, load
from install import verify


def check(root, previous, rebuilt):
    assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
    freeze = load(root / "candidate/freeze.json")
    fixture = Path("/build/v110-r1/apps")
    pg = root / "postgresql-app"
    products = {}
    for name, data in freeze["product"].items():
        actual = digest(rebuilt / "candidate/native/payload" / name)
        assert actual == data["candidate"], (name, actual, data["candidate"])
        products[name] = actual
    inventory = rebuilt / "legacy/inventory.a"
    assert digest(inventory) == freeze["legacy_inventory_archive_sha256"]
    for app, data in freeze["elf"].items():
        for leaf, checksum in data["project"].items():
            assert digest(fixture / app / leaf) == checksum
        for flavor in ("native", "hybrid"):
            assert digest(rebuilt / "candidate" / f"{app}-{flavor}") == data["programs"]["native"]["sha256"]
    for leaf, checksum in freeze["postgresql"]["project"].items():
        assert digest(pg / leaf) == checksum
    for flavor in ("native", "hybrid"):
        assert digest(rebuilt / "candidate" / f"postgresql-{flavor}") == freeze["postgresql"]["program"]["sha256"]

    profiles = {}
    with TemporaryDirectory(dir=root) as folder:
        folder = Path(folder)
        for profile in ("native", "hybrid"):
            candidate = root / "candidate" / profile
            approved = previous / "install" / profile
            suffix = "-hybrid" if profile == "hybrid" else ""
            for bundle, release in ((candidate, "v1.4.0"), (approved, "v1.3.0")):
                assert verify(bundle / "payload")["version"] == release + suffix
            prefix = folder / profile
            cli = prefix / "bin/pyrustc"
            run(approved / "install.sh", "--prefix", prefix)
            run(candidate / "install.sh", "--prefix", prefix)
            target = folder / f"{profile}.elf"
            elfs = {}
            for app, spec in freeze["elf"].items():
                assert_build(cli, fixture / app, target)
                elfs[app] = digest(target)
                assert elfs[app] == spec["programs"]["native"]["sha256"]
            assert_build(cli, pg, target)
            elfs["postgresql"] = digest(target)
            assert elfs["postgresql"] == freeze["postgresql"]["program"]["sha256"]
            cache = folder / f"{profile}-cache"
            for status in ("miss", "hit"):
                log = run(cli, "build", "--project", pg / "pyrustc.toml", "-o", target, "--cache-dir", cache)
                assert f"build cache {status}" in log.splitlines()
                assert digest(target) == elfs["postgresql"]
            run(candidate / "install.sh", "--prefix", prefix, "--rollback", "v1.3.0" + suffix)
            assert "v1.3.0" + suffix + " " in run(cli, "--version").splitlines()[0]
            assert_build(cli, fixture / "a7a", target)
            old = digest(target)
            assert old == freeze["elf"]["a7a"]["programs"]["approved"]["sha256"]
            profiles[profile] = {"elf": elfs, "cold_rollback_elf": old,
                                 "manifest": digest(candidate / "payload/release.json")}
    return {"network": "none", "candidate_receipt": digest(root / "candidate/freeze.json"),
            "source_rebuilt": products, "legacy_inventory": digest(inventory), "profiles": profiles}


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for argument in ("root", "previous", "rebuilt", "receipt"):
        parser.add_argument(argument, type=Path)
    args = parser.parse_args()
    dump(args.receipt, check(args.root, args.previous, args.rebuilt))
