#!/usr/bin/env python3
"""Rebuild the release Native engine and HTTP host with editable Malachite."""

from argparse import ArgumentParser
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from relink import CRATES, TOOLCHAINS, checksum, locked_identities, make_patch_config, unpack


TOOLCHAIN, COMMIT = TOOLCHAINS["hybrid"]
NATIVE_PATH = "bin/pyrustc-native"
HOST_PATH = "service/generalized.a"
SPECIALIZED_HOST_PATHS = ("service/generalized-http.a", "service/generalized-io.a")
POSTGRESQL_LINKER_PATHS = ("service/linker/ld.lld", "service/lib/libLLVM.so.23.1-rust-1.102.0-nightly")
SPLIT_HOST_SOURCE = "native-v1.4.0-source.tar.gz"
SOURCE_ARCHIVES = {
    "native-v1.1.0-source.tar.gz": None,
    "native-v1.2.0-source.tar.gz": "thin",
    "native-v1.3.0-source.tar.gz": "thin",
    SPLIT_HOST_SOURCE: "thin",
}


def prepare(kit, work, source_archive):
    work.mkdir()
    unpack(kit / source_archive, work)
    lock = work / "source/crates/native/Cargo.lock"
    expected = {(row["name"], row["version"]): row["checksum"]
                for row in tomllib.loads(lock.read_text())["package"] if "checksum" in row}
    for name, version in CRATES.items():
        archive = kit.parent / "corresponding-library-sources" / f"{name}-{version}.crate"
        if checksum(archive) != expected[name, version]:
            raise ValueError(f"{archive.name} does not match the Native lock file")
        unpack(archive, work / "libraries")
    if host_lto := SOURCE_ARCHIVES[source_archive]:
        (work / "host-lto.txt").write_text(host_lto + "\n", encoding="utf-8")
    if source_archive == SPLIT_HOST_SOURCE:
        (work / "split-hosts").touch()


def build(work):
    source = work / "source"
    target = work / "native-target"
    lock = source / "crates/native/Cargo.lock"
    original = lock.read_bytes()
    expected = locked_identities(lock)
    rustc = subprocess.check_output(["rustc", f"+{TOOLCHAIN}", "-Vv"], text=True).splitlines()
    if f"commit-hash: {COMMIT}" not in rustc or "host: x86_64-unknown-linux-gnu" not in rustc:
        raise ValueError("expected the pinned x86-64 Linux Rust nightly")
    environment = {"PATH": os.environ["PATH"], "CARGO_HOME": str(work / "cargo"),
                   "CARGO_NET_OFFLINE": "true", "LLVM_SYS_191_PREFIX": "/usr/lib/llvm-19"}
    for key in ("HOME", "RUSTUP_HOME"):
        if key in os.environ:
            environment[key] = os.environ[key]
    host_environment = environment.copy()
    host_profile = work / "host-lto.txt"
    if host_profile.is_file():
        host_lto = host_profile.read_text(encoding="utf-8").strip()
        if host_lto != "thin":
            raise ValueError("unsupported common HTTP host LTO profile")
        host_environment["CARGO_PROFILE_RELEASE_LTO"] = host_lto
        print(f"Rebuilding the common HTTP host with release LTO={host_lto}", flush=True)
    patch = make_patch_config(work)
    options = ["--offline", "--release", "--manifest-path", "crates/native/Cargo.toml",
               "--target-dir", str(target), "--config", str(patch)]
    try:
        subprocess.run(["cargo", f"+{TOOLCHAIN}", "build", *options, "--bin", "pyrustc-native"],
                       cwd=source, env=environment, check=True)
        if (work / "split-hosts").is_file():
            host_environment["PYRUSTC_PG_RELEASE"] = "1"
            subprocess.run(["bash", "tools/build/build-generalized-hosts.sh", str(work / "hosts"), str(target),
                            "--config", str(patch)],
                           cwd=source, env=host_environment, check=True)
        else:
            subprocess.run(["cargo", f"+{TOOLCHAIN}", "rustc", *options, "--no-default-features",
                            "--features", "service-runtime", "--lib", "--crate-type", "staticlib"],
                           cwd=source, env=host_environment, check=True)
        rows = {row["name"]: row for row in tomllib.loads(lock.read_text())["package"] if row["name"] in CRATES}
        if locked_identities(lock) != expected or rows.keys() != CRATES.keys() or any(
            row.get("source") for row in rows.values()
        ):
            raise ValueError("the relink changed inputs outside the selected Malachite crates")
    finally:
        lock.write_bytes(original)


def read_payload(bundle):
    payload = bundle / "payload"
    manifest = json.loads((payload / "release.json").read_text())
    for name, expected in manifest["files"].items():
        path = payload / name
        if path.resolve() != path or not path.is_file() or checksum(path) != expected:
            raise ValueError(f"payload integrity check failed for {name}")
    return manifest


def publish(work, original, result, replacement_hybrid):
    manifest = read_payload(original)
    if replacement_hybrid:
        hybrid = read_payload(replacement_hybrid)
        names = {name for name in hybrid["files"] if name.startswith("hybrid/")}
        original_hybrid = {name for name in manifest["files"] if name.startswith("hybrid/")}
        if "hybrid/bin/pyrustc" not in names or not original_hybrid:
            raise ValueError("expected a relinked V180 Hybrid payload and a Hybrid candidate")
    if result.exists():
        raise FileExistsError(result)
    with TemporaryDirectory(dir=result.parent) as directory:
        staged = Path(directory) / "bundle"
        shutil.copytree(original, staged)
        payload = staged / "payload"
        if replacement_hybrid:
            assert (payload / "hybrid").is_dir()
            shutil.copytree(replacement_hybrid / "payload/hybrid", payload / "hybrid", dirs_exist_ok=True)
            for name in original_hybrid - names:
                (payload / name).unlink()
                del manifest["files"][name]
            manifest["files"].update({name: hybrid["files"][name] for name in names})
        target = work / "native-target/release"
        files = {NATIVE_PATH: target / "pyrustc-native"}
        if (work / "split-hosts").is_file():
            files.update({name: work / "hosts" / Path(name).name
                          for name in (HOST_PATH, *SPECIALIZED_HOST_PATHS) if name in manifest["files"]})
            files.update({name: work / "hosts/relr-linker" / Path(name).name
                          for name in POSTGRESQL_LINKER_PATHS if name in manifest["files"]})
        else:
            files[HOST_PATH] = target / "libpyrustc_native.a"
        installed_hosts = {name for name in (HOST_PATH, *SPECIALIZED_HOST_PATHS) if name in manifest["files"]}
        if HOST_PATH not in files or not installed_hosts <= files.keys():
            raise ValueError("relink sources do not match the installed HTTP host profiles")
        for name, file in files.items():
            if name not in manifest["files"]:
                raise ValueError(f"candidate payload does not contain {name}")
            shutil.copyfile(file, payload / name)
            manifest["files"][name] = checksum(payload / name)
        manifest["version"] += "-malachite-local"
        (payload / "release.json").write_text(json.dumps(manifest, indent=2) + "\n")
        assert read_payload(staged) == manifest
        staged.rename(result)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    preparation = commands.add_parser("prepare")
    preparation.add_argument("--source-archive", default="native-v1.1.0-source.tar.gz",
                             choices=SOURCE_ARCHIVES)
    commands.add_parser("build")
    bundler = commands.add_parser("bundle")
    bundler.add_argument("profile", choices=("native", "hybrid"))
    bundler.add_argument("output", type=Path)
    bundler.add_argument("--replacement-hybrid", type=Path)
    args = parser.parse_args()
    kit = Path(__file__).resolve().parent
    work = args.work.resolve()
    if args.command == "prepare":
        prepare(kit, work, args.source_archive)
    elif args.command == "build":
        build(work)
    else:
        if bool(args.replacement_hybrid) != (args.profile == "hybrid"):
            bundler.error("the Hybrid candidate requires the separately relinked V180 Hybrid payload")
        hybrid = args.replacement_hybrid.resolve() if args.replacement_hybrid else None
        publish(work, kit.parents[1] / "install" / args.profile, args.output.resolve(), hybrid)


if __name__ == "__main__":
    main()
