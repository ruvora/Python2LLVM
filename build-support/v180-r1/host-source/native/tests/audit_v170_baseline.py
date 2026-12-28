"""Bind the candidate's legacy audit and V169 replays to the official V169 archive."""
import argparse
import json
from hashlib import file_digest
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
from zipfile import ZipFile

from benchmark import save


def sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("v168_audit", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    root = Path.cwd().resolve()
    candidate = args.candidate.resolve()
    digest = sha(candidate)
    previous = json.loads(args.v168_audit.read_bytes())
    assert previous["compiler_sha256"] == digest
    baseline = json.loads((root / "dist/pyrustc-native-baseline.json").read_bytes())
    assert (baseline["release"], baseline["candidate"], baseline["status"]) == ("V169", "r15", "official")
    archive_path = root / "dist" / baseline["archive"]
    assert sha(archive_path) == baseline["archive_sha256"]
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="v170-baseline-") as scratch, tarfile.open(archive_path) as archive:
        release = json.load(archive.extractfile(baseline["release_manifest_member"]))
        assert release["compiler_sha256"] == baseline["compiler_sha256"]
        assert set(previous["cases"]) == set(release["regression"]) and len(previous["cases"]) == 107
        for name, row in previous["cases"].items():
            assert row["approved_sha256"] == release["regression"][name]["sha256"], name
            assert sha(Path(row["candidate"])) == row["candidate_sha256"], name
        review_path = Path(scratch) / "r15.zip"
        with archive.extractfile("pyrustc-v169/" + release["review_zip"]) as source, review_path.open("xb") as out:
            shutil.copyfileobj(source, out)
        assert sha(review_path) == release["review_sha256"]
        with ZipFile(review_path) as review:
            protocol = json.loads(review.read("new-r15/protocol.json"))
            assert set(protocol["cases"]) == set(release["new"]) and len(protocol["cases"]) == 16
            products = {}
            for name, spec in protocol["cases"].items():
                original = Path(spec["source"])
                source = original.resolve()
                assert source.is_relative_to(root)
                assert sha(source) == spec["source_sha256"] == release["new"][name]["source_sha256"], name
                folder = release["new"][name]["path_in_review_zip"]
                for arm, expected in spec["elfs"].items():
                    with review.open(f"{folder}/{arm}") as elf:
                        assert file_digest(elf, "sha256").hexdigest() == expected == release["new"][name]["elfs"][arm]
                output = args.output / name / "native"
                output.parent.mkdir(parents=True, exist_ok=True)
                subprocess.run([candidate, "build", original, "-O2", "-o", output], check=True)
                result = sha(output)
                products[name] = {"source_sha256": spec["source_sha256"], "approved_sha256": spec["elfs"]["native"],
                                  "candidate_sha256": result, "identical": result == spec["elfs"]["native"]}

    report = {"candidate_sha256": digest, "baseline_compiler_sha256": baseline["compiler_sha256"],
              "baseline_archive_sha256": baseline["archive_sha256"],
              "v168_audit_sha256": sha(args.v168_audit),
              "older": {name: {key: row[key] for key in ("approved_sha256", "candidate_sha256", "identical")}
                        for name, row in previous["cases"].items()},
              "v169": products}
    save(args.output / "elf-audit.json", report)
    older_identical = sum(row["identical"] for row in report["older"].values())
    new_identical = sum(row["identical"] for row in products.values())
    print(f"Archived legacy ELF matches {older_identical}/107; V169 ELF matches {new_identical}/16")
    if older_identical != 107 or new_identical != 16:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
