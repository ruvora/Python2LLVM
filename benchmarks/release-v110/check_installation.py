"""Check the candidate installers using published Hybrid payload inputs."""

from argparse import ArgumentParser
import json
from pathlib import Path
import shutil
import subprocess
import sys

from harness import digest, dump, load


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/packaging"))
from install import verify
from product import HYBRID_ENGINE


def run(*args, cwd=None):
    command = subprocess.run(args, check=True, text=True, stdout=subprocess.PIPE, cwd=cwd)
    print(command.stdout, end="", flush=True)
    return command.stdout


def combine(native, approved, target):
    original = verify(approved / "payload")
    current = verify(native / "payload")
    hybrid = {name: sha for name, sha in original["files"].items() if name.startswith("hybrid/")}
    assert HYBRID_ENGINE in hybrid
    shutil.copytree(native, target)
    shutil.copytree(approved / "payload/hybrid", target / "payload/hybrid")
    current["version"] += "-hybrid"
    current["files"].update(hybrid)
    dump(target / "payload/release.json", current)
    assert verify(target / "payload") == current
    return len(hybrid)


def assert_build(compiler, project, output, *options):
    return run(compiler, "build", "--project", project / "pyrustc.toml", "-o", output, *options)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", required=True, type=Path)
    parser.add_argument("--approved", required=True, type=Path)
    parser.add_argument("--native-bundle", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    assert sorted(Path("/sys/class/net").iterdir()) == [Path("/sys/class/net/lo")]
    out = args.out.resolve()
    out.mkdir()
    native = args.native_bundle or args.stage / "bundle"
    version = load(native / "payload/release.json")["version"]
    candidate_hybrid = out / "hybrid"
    approved_hybrid = args.approved / "install/hybrid"
    identity = combine(native, approved_hybrid, candidate_hybrid)
    native_prefix = out / "native-prefix"
    hybrid_prefix = out / "hybrid-prefix"
    for bundle, prefix in ((native, native_prefix), (candidate_hybrid, hybrid_prefix)):
        run(bundle / "install.sh", "--prefix", prefix)
    native_cli = native_prefix / "bin/pyrustc"
    hybrid_cli = hybrid_prefix / "bin/pyrustc"
    assert f"{version} " in run(native_cli, "--version")
    assert f"{version}-hybrid " in run(hybrid_cli, "--version")

    builds = out / "deployment"
    builds.mkdir()
    assert_build(native_cli, ROOT / "examples/hello", builds / "hello.elf")
    assert run(builds / "hello.elf").strip() == "42"
    checked = {}
    for name in ("a7a", "a7b", "a8a", "a8b", "parcel"):
        project = args.stage / "apps" / name
        artifact = "parcel-ledger" if name == "parcel" else name
        app = builds / f"{artifact}.elf"
        run(native_cli, "check", "--project", project / "pyrustc.toml")
        assert_build(native_cli, project, app)
        checked[name] = {"matches_frozen": digest(app) == digest(args.stage / name), "bytes": app.stat().st_size}

    copied = out / "cache-input"
    shutil.copytree(args.stage / "apps/a8a", copied)
    cached = out / "cached.elf"
    options = ("--cache-dir", out / "cache")
    assert "build cache miss" in assert_build(native_cli, copied, cached, *options)
    cold = digest(cached)
    assert cold == digest(builds / "a8a.elf")
    assert "build cache hit" in assert_build(native_cli, copied, cached, *options)
    assert digest(cached) == cold
    imported = copied / "routes.py"
    contents = imported.read_text(encoding="utf-8")
    # Change a path in an imported module so the executable must change.
    assert '"/summary"' in contents
    imported.write_text(contents.replace('"/summary"', '"/totals"'), encoding="utf-8")
    assert "build cache miss" in assert_build(native_cli, copied, cached, *options)
    assert digest(cached) != cold

    filetype = args.stage / "v180/pyrustc-v180/projects/filetype"
    assert_build(hybrid_cli, filetype, builds / "filetype.elf")
    example = run(builds / "filetype.elf", cwd=filetype)
    assert "image/jpeg" in example, example

    approved_native = args.approved / "install/native"
    approved_version = load(approved_native / "payload/release.json")["version"]
    run(approved_native / "install.sh", "--prefix", native_prefix)
    assert approved_version in run(native_cli, "--version")
    run(native / "install.sh", "--prefix", native_prefix, "--rollback", version)
    assert f"{version} " in run(native_cli, "--version")
    summary = {"offline": True, "hybrid_inputs_preserved": identity, "rebuilt_apps": checked,
               "cache": {"cold_miss": True, "repeat_hit": True, "imported_source_invalidated": True},
               "rollback": True, "native_bundle_bytes": sum(p.stat().st_size for p in native.rglob("*") if p.is_file()),
               "hybrid_bundle_bytes": sum(p.stat().st_size for p in candidate_hybrid.rglob("*") if p.is_file())}
    dump(out / "installation.json", summary)
    assert all(row["matches_frozen"] for row in checked.values()), summary


if __name__ == "__main__":
    main()
