"""Rebuild the approved services from each extracted release installer."""

from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory

from check_installation import assert_build, run
from harness import digest, dump, load
from install import verify


ROOT = Path(__file__).resolve().parents[2]
FREEZE = ROOT / "docs/benchmarks/evidence/v1.2.0/s01/candidate-freeze.json"
CORE = {
    "bin/pyrustc-native": "compiler",
    "service/generalized.a": "common_host",
    "service/composed.a": "legacy_host",
    "lib/libLLVM.so.19.1": "llvm",
}


def check_profile(root, profile, projects, frozen):
    bundle = root / "install" / profile
    payload = bundle / "payload"
    manifest = verify(payload)
    files = manifest["files"]
    for path, key in CORE.items():
        if files[path] != frozen[key]:
            raise ValueError(f"{profile} {path} differs from the approved S01 payload")
    if profile == "native" and digest(payload / "release.json") != frozen["bundle_manifest"]:
        raise ValueError("Native manifest differs from the approved S01 manifest")

    rebuilt = {}
    with TemporaryDirectory(prefix=f"verify-{profile}-", dir=root.parent) as temporary:
        trial = Path(temporary)
        prefix = trial / "prefix"
        run(bundle / "install.sh", "--prefix", prefix)
        cli = prefix / "bin/pyrustc"
        version = "v1.2.0" if profile == "native" else "v1.2.0-hybrid"
        assert f"{version} " in run(cli, "--version").splitlines()[0]
        for name, approved in frozen["binaries"].items():
            output = trial / f"{name}.elf"
            assert_build(cli, projects / name, output)
            actual = digest(output)
            if actual != approved["sha256"]:
                raise ValueError(f"{profile} build of {name} differs from the approved ELF")
            rebuilt[name] = actual
    return {
        "version": version,
        "manifest_sha256": digest(payload / "release.json"),
        "host_sha256": files["service/generalized.a"],
        "rebuilt_elf_sha256": rebuilt,
    }


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("extracted", type=Path)
    parser.add_argument("approved_v110", type=Path)
    parser.add_argument("projects", type=Path)
    parser.add_argument("receipt", type=Path)
    args = parser.parse_args()
    assert sorted(path.name for path in Path("/sys/class/net").iterdir()) == ["lo"]
    frozen = load(FREEZE)
    assert len(frozen["binaries"]) == 7
    for name, entry in frozen["binaries"].items():
        for path, sha in entry["project"].items():
            if digest(args.projects / name / path) != sha:
                raise ValueError(f"{name}/{path} differs from the frozen service source")

    def hybrid_files(root):
        files = verify(root / "install/hybrid/payload")["files"]
        return {key: sha for key, sha in files.items() if key.startswith("hybrid/")}

    assert hybrid_files(args.extracted) == hybrid_files(args.approved_v110)
    profiles = {profile: check_profile(args.extracted, profile, args.projects, frozen)
                for profile in ("native", "hybrid")}
    dump(args.receipt, {
        "offline": True,
        "approved_source_revision": frozen["source_revision"],
        "frozen_candidate_receipt_sha256": digest(FREEZE),
        "hybrid_files_match_v1_1_0": True,
        "profiles": profiles,
    })
    print("Approved ThinLTO host verified in both installers. All 14 offline ELF rebuilds matched.")


if __name__ == "__main__":
    main()
