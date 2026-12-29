"""Check the review archives, package payloads and shared compiler identity."""

from argparse import ArgumentParser
from hashlib import file_digest
import json
from pathlib import Path, PurePosixPath
import tarfile
from zipfile import ZipFile

from harness import digest, dump


def safe_path(name, root):
    destination = PurePosixPath(name)
    assert destination.parts[0] == root and ".." not in destination.parts, name


def check_payload(manifest, actual, profile):
    expected = f"v1.1.0-r1{'-hybrid' if profile == 'hybrid' else ''}"
    assert manifest["version"] == expected and manifest["target"] == "x86_64-unknown-linux-gnu"
    assert manifest["files"] == actual
    assert "service/composed.a" in actual
    assert "service/generalized.a" in actual
    assert "service/inventory.a" not in actual
    assert ("hybrid/bin/pyrustc" in actual) == (profile == "hybrid")


def scan_installer(install, license, lock):
    root = install.name.removesuffix(".tar.gz")
    observed = {"native": {}, "hybrid": {}}
    manifests = {}
    matched_lock = False
    paths = set()
    with tarfile.open(install, "r|gz") as archive:
        for member in archive:
            safe_path(member.name, root)
            assert member.isfile() or member.isdir(), member.name
            assert member.name not in paths, member.name
            paths.add(member.name)
            name = member.name.removeprefix(f"{root}/")
            if member.isfile() and name.startswith("install/") and "/payload/" in name:
                _, profile, _, relative = name.split("/", 3)
                with archive.extractfile(member) as file:
                    if relative == "release.json":
                        manifests[profile] = json.load(file)
                    else:
                        observed[profile][relative] = file_digest(file, "sha256").hexdigest()
            elif name == "LICENSE":
                assert archive.extractfile(member).read() == license
            elif name == "third-party/relink/native-v1.1.0-source.tar.gz":
                with archive.extractfile(member) as tar_stream:
                    with tarfile.open(fileobj=tar_stream, mode="r|gz") as inner:
                        for item in inner:
                            if item.name == "source/crates/native/Cargo.lock":
                                assert inner.extractfile(item).read() == lock
                                matched_lock = True
                                break
    assert matched_lock
    for name in ("LICENSE", "START-HERE.md", "third-party/v1.1.0/inventory.json",
                 "third-party/relink/v1.1.0.md"):
        assert f"{root}/{name}" in paths
    for profile, manifest in manifests.items():
        check_payload(manifest, observed[profile], profile)
    shared = {name: sha for name, sha in observed["hybrid"].items() if not name.startswith("hybrid/")}
    assert observed["native"] == shared and set(manifests) == {"native", "hybrid"}
    return observed


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("commit")
    args = parser.parse_args()
    directory = args.directory
    source = directory / "python2llvm-v1.1.0-r1-source.zip"
    install = directory / "python2llvm-v1.1.0-r1-linux-x86_64.tar.gz"
    checks = dict(row.split("  ", 1)[::-1] for row in (directory / "SHA256SUMS").read_text().splitlines())
    assert checks == {file.name: digest(file) for file in (source, install)}
    with ZipFile(source) as zipfile:
        assert zipfile.comment.decode().strip() == args.commit
        for name in zipfile.namelist():
            safe_path(name, "Python2LLVM-v1.1.0-r1")
        assert zipfile.testzip() is None
        license = zipfile.read("Python2LLVM-v1.1.0-r1/LICENSE")
        lock = zipfile.read("Python2LLVM-v1.1.0-r1/crates/native/Cargo.lock")
    observed = scan_installer(install, license, lock)
    dump(directory / "archive-verification.json", {"source_commit": args.commit, "outer_checksums": checks,
                                                  "native_payload_files": len(observed["native"]),
                                                  "hybrid_payload_files": len(observed["hybrid"]),
                                                  "native_payload_identical": True,
                                                  "native_source_lock_identical": True})


if __name__ == "__main__":
    main()
