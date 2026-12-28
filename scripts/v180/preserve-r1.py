"""Preserve a V180 review candidate with the inputs required for offline restore."""

from argparse import ArgumentParser
from hashlib import file_digest, sha256
from io import BytesIO
import json
from pathlib import Path, PurePosixPath
import shutil
import stat
import tarfile


ROOT = Path(__file__).resolve().parents[2]
R1 = ROOT / "target/native-v180/r1"
V179 = ROOT / "target/native-v179/r1"
PARENT = ROOT / "target/native-v178/r178-release/pyrustc-v178"
LABEL = "pyrustc-v180-r1-review"
INVENTORY = f"{LABEL}/inventory.json"


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def load(path):
    return json.loads(path.read_bytes())


def dump(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8")


class Tracked:
    def __init__(self, stream):
        self.stream = stream
        self.digest = sha256()

    def read(self, size=-1):
        contents = self.stream.read(size)
        self.digest.update(contents)
        return contents


def entries(stage):
    items = {}

    def add(source, destination):
        assert source.exists() and not source.is_symlink(), source
        candidates = sorted(source.rglob("*")) if source.is_dir() else [source]
        for file in candidates:
            if not file.is_file() or "__pycache__" in file.parts or ".pytest_cache" in file.parts:
                continue
            assert not file.is_symlink(), file
            suffix = "" if source == file else "/" + file.relative_to(source).as_posix()
            member = f"{LABEL}/{destination}{suffix}"
            assert member not in items, member
            items[member] = file

    basic = stage / "a4-clean-validation"
    native = stage / "a4-product-inputs/native"
    hybrid = stage / "r1-hybrid-prep/bundle"
    final = load(R1 / "final-audit.json")
    previous = load(ROOT / "dist/pyrustc-native-baseline.json")
    assert (previous["release"], previous["candidate"], previous["status"]) == ("V179", "r1", "official")
    assert final["counts"] == {"PASS": 36} and final["common"]["elf"] == 197
    assert final["common"]["counts"] == {"cpu": {"EQUIVALENT": 189}, "rss": {"EQUIVALENT": 190}}
    assert all(row["verdict"] == "PASS" for row in final["relative"].values())
    assert load(hybrid / "payload/release.json") == load(R1 / "frozen/product-manifest.json")
    for mode, bundle in (("native", native), ("hybrid", hybrid)):
        add(bundle, f"install/{mode}")
    for app in ("fastapi_reference", "stock_reservation"):
        for source in sorted((basic / app).glob("*.py")):
            add(source, f"projects/{app}/{source.name}")
        add(basic / app / "pyrustc.toml", f"projects/{app}/pyrustc.toml")
    for name in ("examples", "filetype", "locked-stdlib", "pyrustc.lock", "pyrustc.toml", "sources.json", "tests"):
        add(basic / "filetype" / name, f"projects/filetype/{name}")
    filetype = stage / "a4-product-inputs/filetype-1.2.0"
    for name in ("LICENSE", "PKG-INFO"):
        add(filetype / name, f"projects/filetype/{name}")
    for stock in ("stock-4096", "stock-2048"):
        fixture = basic / "gate-inputs" / stock
        add(fixture / "stock_reservation", f"projects/{stock}")
        add(fixture / "native", f"bin/{stock}")
    for app in ("a7a", "a7b", "filetype"):
        add(R1 / "frozen" / app, f"bin/{app}")
    add(ROOT / "target/native-v180/filetype-1.2.0.tar.gz", "sources/filetype-1.2.0.tar.gz")
    for name in ("final-audit.json", "common-audit", "bridge-and-legacy/results.json",
                 "frozen/filetype-qualification.json", "frozen/hybrid-source-restore.json"):
        add(R1 / name, f"evidence/{name}")
    add(R1.parent / "a4", "evidence/a4")
    add(stage / "r1-measurements", "evidence/r1-measurements")
    for name in ("fastapi_reference.exec", "stock_reservation.exec"):
        add(stage / name, f"evidence/a4/{name}")
    for name in ("measurement-lock.json", "qualification.json", "app08-fixture.json"):
        add(V179 / "frozen/evidence" / name, f"evidence/prior/{name}")
    add(V179.parent / "a3/s03-s04-qualification-01/cpython-wire.json", "evidence/prior/cpython-wire.json")
    add(V179.parent / "a3/s03-s04-qualification-01/corpus.json", "evidence/prior/corpus.json")
    add(V179 / "relative-service-01/protocol.json", "evidence/prior/v179-relative-protocol.json")
    add(V179 / "final-review-evidence", "evidence/prior/final-review")
    add(V179.parent / "a3/b10-01", "evidence/prior/b10")
    add(ROOT / "dist/pyrustc-native-baseline.json", "evidence/prior/official-baseline.json")
    add(ROOT / "dist/pyrustc-v179-linux-x86_64.restore.json", "evidence/prior/v179-restore.json")
    add(ROOT / "target/native-v172/r1/p09/linux-v159.log", "evidence/prior/linux-v159.log")
    for name in ("compiler", "runtime", "sdk-example", "web-runtime", "web-db", "web-compat-core",
                 "web-compat-runtime", "web-compat-server", "Cargo.toml", "Cargo.lock", ".cargo", "rust-toolchain.toml"):
        add(ROOT / name, f"sources/repo/{name}")
    for source in (PARENT / "app/host-source", PARENT / "app/s09-aot-inputs.tar.gz",
                   PARENT / "build-deps", V179 / "frozen-inputs/native", V179 / "frozen-inputs/compiler",
                   V179 / "frozen-inputs/native_http_stream.rs", V179 / "frozen-inputs/build-v178-http-a4-stream.py"):
        add(source, f"sources/repo/{source.relative_to(ROOT).as_posix()}")
    add(ROOT / "scripts/v180", "sources/repo/scripts/v180")
    scripts = (
        "build-v178-http-host.sh", "audit-v177-frozen-regression.py",
        "report-v179-app-gates.py", "measure-v179-app-gates.py", "measure-v179-v178-service.py",
        "measure-v178-v177-service.py", "pilot-v179-service.py", "qualify-v179-a1.py",
        "profile-v179-stream-retention.py", "soak-v179-app09.py", "verify-v179-r1-release.py",
        "v179-journal-release-witness.c", "verify-v178-v177-tcp-regression.py",
        "verify-v178-r1-controls.py", "verify-v178-http-a1.py", "verify-v178-http-a3-context.py",
        "verify-v178-http-a3-order.py", "verify-v178-http-a3-stock.py",
        "verify-v178-http-a4-stream.py", "verify-v178-http-a5-protected.py",
    )
    for name in scripts:
        add(ROOT / "scripts" / name, f"sources/repo/scripts/{name}")
    add(ROOT / "docs/architecture-design-v180", "docs")
    for name in ("lib/libpyrustc_native_bridge.a", "bin/fastapi-hybrid-v177"):
        source = V179 / "official-release/pyrustc-v179" / name
        assert digest(source) == digest(PARENT / name)
        add(source, f"legacy/{name}")
    for name in ("r177-s18-restored-hybrid-mvp-tcp.json", "pyrustc-v177-linux-x86_64.restore.json"):
        add(ROOT / "dist" / name, f"evidence/prior/{name}")
    return items


def pack(stage, archive):
    inputs = entries(stage)
    inventory = {}
    with tarfile.open(archive, "x:gz", compresslevel=1) as package:
        for index, (name, source) in enumerate(sorted(inputs.items()), 1):
            # Hard links in build caches must each be independently inventoried.
            mode = stat.S_IMODE(source.stat().st_mode)
            info = tarfile.TarInfo(name)
            info.size = source.stat().st_size
            info.mode = 0o755 if mode & 0o111 else 0o644
            with source.open("rb") as raw:
                tracked = Tracked(raw)
                package.addfile(info, tracked)
            inventory[name] = {"bytes": info.size, "mode": info.mode, "digest": tracked.digest.hexdigest()}
            if index % 1000 == 0:
                print(f"Packed {index}/{len(inputs)} files", flush=True)
        raw = json.dumps({"status": "review candidate", "members": inventory}, sort_keys=True).encode() + b"\n"
        info = tarfile.TarInfo(INVENTORY)
        info.size = len(raw)
        info.mode = 0o644
        package.addfile(info, BytesIO(raw))
    print(f"Closed the preservation archive with {len(inputs)} payload files", flush=True)


def verify(archive, directory, receipt):
    directory.mkdir()
    seen = {}
    inventory = None
    with tarfile.open(archive, "r|gz") as package:
        for member in package:
            name = PurePosixPath(member.name)
            assert name.parts[0] == LABEL and not name.is_absolute() and ".." not in name.parts
            assert name.as_posix() == member.name and member.isfile()
            stream = package.extractfile(member)
            assert stream is not None
            assert inventory is None and member.name not in seen
            destination = directory / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            with stream, destination.open("xb") as output:
                tracked = Tracked(stream)
                shutil.copyfileobj(tracked, output, length=1024 * 1024)
            destination.chmod(member.mode)
            if member.name == INVENTORY:
                inventory = load(destination)
            else:
                seen[member.name] = {"bytes": destination.stat().st_size, "mode": member.mode,
                                     "digest": tracked.digest.hexdigest()}
    assert inventory and inventory["status"] == "review candidate" and seen == inventory["members"]
    dump(receipt, {"verified_payload_files": len(seen), "archive_digest": digest(archive),
                   "archive_bytes": archive.stat().st_size, "result": "PASS"})
    print(f"Verified and extracted {len(seen)}/{len(seen)} payload files", flush=True)


def main():
    parser = ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    packaging = sub.add_parser("pack")
    packaging.add_argument("stage", type=Path)
    packaging.add_argument("archive", type=Path)
    verification = sub.add_parser("verify")
    verification.add_argument("archive", type=Path)
    verification.add_argument("directory", type=Path)
    verification.add_argument("receipt", type=Path)
    args = parser.parse_args()
    if args.action == "pack":
        pack(args.stage, args.archive)
    else:
        verify(args.archive, args.directory, args.receipt)


if __name__ == "__main__":
    main()
