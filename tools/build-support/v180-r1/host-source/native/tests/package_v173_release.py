"""Preserve the frozen V173 S01 release and both generations of evidence."""

import hashlib
import json
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile


APPROVED = "51a8dada042545868a1b782e1002bef765b7e079e64a341f90c99845cba56cef"
ARCHIVE = "pyrustc-v173-linux-x86_64.tar.gz"


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def write(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def package(repo, dist, root):
    stage = repo / "target/native-v173"
    inherited = read(dist / "pyrustc-native-baseline.json")
    parent = dist / inherited["archive"]
    assert inherited["release"] == "V172" and inherited["candidate"] == "p09"
    assert sha(parent) == inherited["archive_sha256"]
    review = read(stage / "s01-release-review.json")
    assert review["compiler_sha256"] == sha(stage / "pyrustc-native-s01") == APPROVED
    for name, digest in review["evidence_sha256"].items():
        assert sha(stage / name) == digest, name
    assert review["new_quantitative"] == {"pass": 48, "required": 48}
    assert review["relative"] == {"cpu": {"EQUIVALENT": 168, "PASS": 1},
                                  "rss": {"EQUIVALENT": 170}}
    audit = read(stage / "s01-official-v172-elf-audit.json")
    assert len(audit["cases"]) == audit["byte_identical_to_archive"] == audit["functional_outputs_equal"] == 177
    linked = read(stage / "s01-relative-evidence.json")
    with tarfile.open(parent) as tar:
        manifest_bytes = tar.extractfile(inherited["release_manifest_member"]).read()
        baseline_manifest = json.loads(manifest_bytes)
        assert audit["baseline_manifest_sha256"] == hashlib.sha256(manifest_bytes).hexdigest()
        assert linked["v172_review_sha256"] == baseline_manifest["review_sha256"]
        bridge_member = tar.getmember("pyrustc-v172/lib/libpyrustc_native_bridge.a")
        (root / "lib").mkdir(parents=True)
        with tar.extractfile(bridge_member) as stream:
            (root / "lib/libpyrustc_native_bridge.a").write_bytes(stream.read())
    assert sha(root / "lib/libpyrustc_native_bridge.a") == "49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188"
    parents = root / "parent"
    parents.mkdir()
    shutil.copyfile(parent, parents / parent.name)
    write(parents / "pyrustc-native-baseline.json", inherited)
    source = root / "source"
    shutil.copytree(stage / "s01-worktree", source)
    source_hash = {p.relative_to(source).as_posix(): sha(p) for p in source.rglob("*")
                   if p.is_file() and p != source / "SHA256SUMS"}
    prior = read(stage / "integration-candidate-freeze.json")["source_sha256"]
    assert len(source_hash) == 643 and set(prior) - set(source_hash) == {"SHA256SUMS"}
    assert sha(source / "SHA256SUMS") == prior["SHA256SUMS"]
    assert set(source_hash) - set(prior) == {"native/src/mir/memory/bounded_list_call.rs"}
    assert {name for name in source_hash.keys() & prior.keys() if source_hash[name] != prior[name]} == {
        "native/src/mir/memory.rs", "native/src/backend/lists.rs"
    }
    write(root / "source-sha256.json", source_hash)
    (root / "bin").mkdir()
    shutil.copyfile(stage / "pyrustc-native-s01", root / "bin/pyrustc-native")
    (root / "bin/pyrustc-native").chmod(0o755)
    evidence = root / "evidence"
    evidence.mkdir()
    for directory in ("d-workload-preflight", "quantitative-run", "quantitative-resolution",
                      "common-execution-preflight", "common-execution-measure", "s01-d07",
                      "s01-d07-confirmed", "s01-relative-v169-slice", "s01-d-program-elf"):
        shutil.copytree(stage / directory, evidence / directory)
    for file in (*stage.glob("*.py"), *stage.glob("*.json"), *stage.glob("*.c"), *stage.glob("*.rs"),
                 *stage.glob("*.patch"), *stage.glob("*.log")):
        shutil.copyfile(file, evidence / file.name)
    workloads = root / "workloads"
    rows = read(stage / "s01-d-program-elf/results.json")
    for case in sorted({key.split("/")[0] for key in rows}):
        current = workloads / case
        current.mkdir(parents=True)
        for source_file in (stage / "d-workload-preflight" / case).glob("*.py"):
            shutil.copyfile(source_file, current / source_file.name)
        for level in ("O0", "O2"):
            binary = stage / "s01-d-program-elf" / case / level
            assert sha(binary) == rows[f"{case}/{level}"]["candidate"]
            shutil.copyfile(binary, current / level)
            (current / level).chmod(0o755)
        for name in ("practical", "same-c-storage"):
            shutil.copyfile(stage / "d-workload-preflight" / case / name, current / name)
            (current / name).chmod(0o755)
    verification = root / "verify"
    verification.mkdir()
    for name in ("restore_v173_release.py", "package_v173_release.py"):
        shutil.copyfile(repo / "native/tests" / name, verification / name)
    findings = {"release": "V173", "candidate": "S01", "compiler_version": "0.173.0",
                "target": "x86_64-unknown-linux-gnu", "supersedes": "V172 p09",
                "compiler_sha256": APPROVED, "source_manifest_sha256": sha(root / "source-sha256.json"),
                "bridge_sha256": sha(root / "lib/libpyrustc_native_bridge.a"),
                "toolchain_image": baseline_manifest["toolchain_image"],
                "parent_archive": parent.name, "parent_archive_sha256": sha(parents / parent.name),
                "release_review_sha256": sha(evidence / "s01-release-review.json"),
                "gates": {"new_quantitative": 48, "relative_cpu": 169, "relative_rss": 170,
                          "approved_elf": 177, "total": 564},
                "verdicts": {"PASS": 49, "EQUIVALENT": 338, "ELF_AUDIT": 177,
                             "exceptions": 0, "unresolved": 0}}
    write(root / "RELEASE-BASELINE.json", findings)
    inventory = sorted(p for p in root.rglob("*") if p.is_file())
    (root / "SHA256SUMS").write_text("".join(f"{sha(p)}  {p.relative_to(root).as_posix()}\n" for p in inventory))
    temporary = dist / (ARCHIVE + ".partial")
    with tarfile.open(temporary, "w:gz", compresslevel=1) as tar:
        tar.add(root, arcname="pyrustc-v173")
    temporary.replace(dist / ARCHIVE)
    (dist / (ARCHIVE + ".sha256")).write_text(f"{sha(dist / ARCHIVE)}  {ARCHIVE}\n")
    print(f"Archived {len(inventory)} files in {ARCHIVE}", flush=True)


if __name__ == "__main__":
    repo, dist = map(Path, sys.argv[1:])
    with tempfile.TemporaryDirectory() as directory:
        package(repo, dist, Path(directory) / "pyrustc-v173")
