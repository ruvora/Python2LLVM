"""Rebuild all 151 V170-approved ELF cases and bind to the official archive."""

import json
from hashlib import file_digest, sha256
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from zipfile import ZipFile

from benchmark import save
from benchmark_record_dict_release import missing_elf


def sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def build(candidate, source, output):
    output.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([candidate, "build", source, "-O2", "-o", output],
                   check=True, stdout=subprocess.DEVNULL)


def main():
    compiler, older, output = map(lambda value: Path(value).resolve(), sys.argv[1:])
    root = Path.cwd().resolve()
    result = json.loads((older / "elf-audit.json").read_bytes())
    assert result["compiler_sha256"] == sha(compiler)
    baseline = json.loads((root / "dist/pyrustc-native-baseline.json").read_bytes())
    archive_path = root / "dist" / baseline["archive"]
    assert (baseline["release"], baseline["candidate"]) == ("V170", "r6")
    assert sha(archive_path) == baseline["archive_sha256"]
    output.mkdir(parents=True, exist_ok=True)
    rows = {}
    with tempfile.TemporaryDirectory(dir="/tmp") as dest, tarfile.open(archive_path, "r|gz") as archive:
        archive_root = baseline["release_manifest_member"].partition("/")[0]
        prefix = archive_root + "/"
        release = None
        review = Path(dest) / "review.zip"
        paths = {}
        # The archive is authenticated first and only the expected regular files
        # are copied. Iterate once, independent of tar member ordering.
        for member in archive:
            if not member.isfile():
                continue
            key = member.name.removeprefix(prefix)
            if member.name == baseline["release_manifest_member"]:
                release = json.load(archive.extractfile(member))
            elif key == "evidence/pyrustc-v170-r6-final-measured-review.zip":
                with review.open("xb") as sink:
                    shutil.copyfileobj(archive.extractfile(member), sink)
            elif key.startswith(("evidence/v168-approved-elf/", "evidence/v169-approved-elf/")):
                with archive.extractfile(member) as stream:
                    magic = stream.read(4)
                    if magic == b"\x7fELF":
                        paths[key] = sha256(magic + stream.read()).hexdigest()
        assert release and release["compiler_sha256"] == baseline["compiler_sha256"]
        assert sha(review) == release["review_sha256"]
        save(output / "baseline-manifest.json", release)
        assert len(release["regression"]) == 123 and len(release["new"]) == 28
        assert len(result["cases"]) == 107
        earlier = root / "target/native-v169/resolution-s16s18/new-r15/protocol.json"
        v169 = json.loads(earlier.read_bytes())["cases"]
        for name, spec in release["regression"].items():
            approved = spec["sha256"]
            assert paths.get(spec["elf"]) == approved, (name, spec["elf"])
            new_source = name.startswith("v169/")
            if new_source:
                case = name.split("/", 1)[1]
                source = Path(v169[case]["source"])
                assert sha(source) == v169[case]["source_sha256"]
                assert v169[case]["elfs"]["native"] == approved
                binary = output / name / "native"
                build(compiler, source, binary)
            else:
                audit = result["cases"][name]
                assert audit["approved_sha256"] == approved
                binary = Path(audit["candidate"])
                assert sha(binary) == audit["candidate_sha256"]
            rows[name] = bind(binary, approved)
        with ZipFile(review) as zipped:
            built = json.loads(zipped.read("suite/built.json"))
            assert built["compiler_sha256"] == baseline["compiler_sha256"]
            with zipped.open("suite/rust-controls.tar.xz") as packed, tarfile.open(fileobj=packed, mode="r|xz") as controls:
                rust_hashes = {member.name: file_digest(controls.extractfile(member), "sha256").hexdigest()
                               for member in controls if member.isfile()}
            for name, spec in release["new"].items():
                assert built["cases"][name] == spec
                source = root / "target/native-v170/stabilization/r5/suite" / name / "source.py"
                assert sha(source) == spec["source_sha256"]
                directory = output / "v170" / name
                binary = directory / "native"
                missing = name.endswith("-missing")
                build(compiler, source, directory / "diagnostic" if missing else binary)
                if missing:
                    missing_elf(directory, directory / "diagnostic", name.split("-")[0])
                for arm, expected in spec["elfs"].items():
                    if arm == "native":
                        with zipped.open(f"suite/{name}/{arm}") as stream:
                            assert file_digest(stream, "sha256").hexdigest() == expected
                    else:
                        assert rust_hashes[f"{name}/{arm}"] == expected
                rows[f"v170/{name}"] = bind(binary, spec["elfs"]["native"])
        assert len(rows) == 151
    save(output / "audit.json", {"compiler_sha256": sha(compiler),
                                "baseline_archive_sha256": baseline["archive_sha256"],
                                "cases": rows})
    print(f"{sum(row['identical'] for row in rows.values())}/151 approved ELFs byte-identical")


def bind(binary, approved):
    actual = sha(binary)
    print(binary.parent.name, "same" if actual == approved else "different", flush=True)
    return {"candidate": str(binary), "candidate_sha256": actual,
            "approved_sha256": approved, "identical": actual == approved}


if __name__ == "__main__":
    main()
