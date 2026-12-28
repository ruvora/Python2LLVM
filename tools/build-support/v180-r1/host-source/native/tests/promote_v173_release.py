"""Promote V173 S01 after independent restore validation has completed."""

import hashlib
from pathlib import Path
import shutil
import sys
import tarfile

from package_v173_release import APPROVED, ARCHIVE, read, sha, write


def promote(dist, receipts):
    link = dist / "pyrustc-native-baseline.json"
    prior = read(link)
    if (prior["release"], prior["candidate"]) == ("V173", "S01"):
        assert sha(dist / ARCHIVE) == prior["archive_sha256"]
        return prior
    assert (prior["release"], prior["candidate"]) == ("V172", "p09")
    restore = read(receipts / "restore.json")
    assert restore["result"] == "PASS" and restore["network"] == "loopback only; no external routes"
    assert restore["release"] == "V173" and restore["candidate"] == "S01"
    assert restore["approved_compiler_sha256"] == APPROVED
    assert (restore["unit_verified_mir"], restore["inherited_elf_byte_identical"],
            restore["new_elf"], restore["new_executions_equal"], restore["bridge_abi"],
            restore["i64_round_trips"]) == (90, 177, 24, 120, 1, 16)
    for name, metric in (("regression.json", "inherited_elf_audit_sha256"),
                         ("new-elf.json", "new_elf_audit_sha256"), ("rebuild.log", "rebuild_log_sha256")):
        assert sha(receipts / name) == restore[metric], name
    archive = dist / ARCHIVE
    digest = sha(archive)
    assert digest == restore["archive_sha256"] == (dist / (ARCHIVE + ".sha256")).read_text().split()[0]
    member = "pyrustc-v173/RELEASE-BASELINE.json"
    with tarfile.open(archive) as tar:
        manifest_bytes = tar.extractfile(member).read()
    assert hashlib.sha256(manifest_bytes).hexdigest() == restore["release_manifest_sha256"]
    manifest = read(receipts / "manifest.json")
    assert manifest["compiler_sha256"] == APPROVED
    assert manifest["parent_archive_sha256"] == prior["archive_sha256"]
    assert manifest["gates"] == {"new_quantitative": 48, "relative_cpu": 169,
                                 "relative_rss": 170, "approved_elf": 177, "total": 564}
    assert manifest["verdicts"] == {"PASS": 49, "EQUIVALENT": 338, "ELF_AUDIT": 177,
                                    "exceptions": 0, "unresolved": 0}
    restore_file = "pyrustc-v173-linux-x86_64.restore.json"
    shutil.copyfile(receipts / "restore.json", dist / restore_file)
    shutil.copyfile(receipts / "rebuild.log", dist / "pyrustc-v173-linux-x86_64.restore.log")
    link_data = {
        "release": "V173", "candidate": "S01", "status": "official",
        "compiler_version": manifest["compiler_version"], "target": manifest["target"],
        "supersedes": "V172 p09", "archive": ARCHIVE, "archive_sha256": digest,
        "compiler_sha256": APPROVED, "compiler_member": "pyrustc-v173/bin/pyrustc-native",
        "release_manifest_member": member, "release_manifest_sha256": restore["release_manifest_sha256"],
        "offline_verification": restore_file, "offline_verification_sha256": sha(dist / restore_file),
        "release_record": "docs/architecture-design-v173/04-official-release.md",
        "approved_gates": manifest["gates"], "verdicts": manifest["verdicts"],
        "performance_exceptions": [],
    }
    temporary = link.with_suffix(".tmp")
    write(temporary, link_data)
    temporary.replace(link)
    return link_data


if __name__ == "__main__":
    print(promote(*map(Path, sys.argv[1:])))
