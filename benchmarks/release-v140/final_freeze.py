"""Bind the final installers to the measured ELFs before reusing the results."""

from argparse import ArgumentParser
from pathlib import Path

from harness import digest, dump, load


LINKER_FILES = {
    "service/linker/ld.lld": "lld",
    "service/lib/libLLVM.so.23.1-rust-1.102.0-nightly": "lld_llvm",
}


def equal(path, checksum):
    actual = digest(path)
    if actual != checksum:
        raise ValueError(f"{path}: expected {checksum}, got {actual}")
    return actual


def freeze(root, http_receipt, pg_receipt, revision):
    frozen = load(http_receipt)
    pg = load(pg_receipt)
    candidate = root / "candidate"
    for name, data in frozen["elf"].items():
        expected = data["programs"]["native"]["sha256"]
        for profile in ("native", "hybrid"):
            equal(candidate / f"{name}-{profile}", expected)
        data["programs"]["native"]["path"] = str(candidate / f"{name}-native")
    postgres = pg["assets"]["postgresql-native"]["sha256"]
    for profile in ("native", "hybrid"):
        equal(candidate / f"postgresql-{profile}", postgres)
    frozen["postgresql"]["program"] = {"path": str(candidate / "postgresql-native"), "sha256": postgres}

    for name, data in frozen["product"].items():
        checksum = digest(candidate / "native/payload" / name)
        equal(candidate / "hybrid/payload" / name, checksum)
        data["candidate"] = checksum
        data["identical"] = checksum == data["baseline"]
    equal(candidate / "native/payload/service/generalized.a", pg["assets"]["generalized.a"]["sha256"])
    for name, asset in LINKER_FILES.items():
        expected = pg["build"][asset]["sha256"]
        for profile in ("native", "hybrid"):
            equal(candidate / profile / "payload" / name, expected)
        frozen["product"][name] = {"candidate": expected, "baseline": None, "identical": False}
    frozen["source_revision"] = revision
    frozen["installer_payloads"] = {
        profile: digest(candidate / profile / "payload/release.json") for profile in ("native", "hybrid")
    }
    frozen["qualification_receipts"] = {"http": digest(http_receipt), "postgresql": digest(pg_receipt)}
    equal(root / "legacy/inventory.a", frozen["legacy_inventory_archive_sha256"])
    dump(candidate / "freeze.json", frozen)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for name in ("root", "http_receipt", "pg_receipt"):
        parser.add_argument(name, type=Path)
    parser.add_argument("revision")
    args = parser.parse_args()
    freeze(args.root, args.http_receipt, args.pg_receipt, args.revision)
