"""Host-side Docker verification of a frozen native compatibility checkpoint.

This verifies the language subset image, not original FastAPI/Django support.
Python is this host-side test driver and is absent from the runtime image.
"""
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import subprocess
import uuid

ROOT = Path(__file__).resolve().parents[1]


def docker(*arguments):
    result = subprocess.run(["docker", *map(str, arguments)], capture_output=True, check=False, timeout=120)
    if result.returncode:
        raise RuntimeError(f"docker {arguments[0]} failed: {result.stderr.decode('utf8', 'replace')}")
    return result.stdout


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", default="pyrustc-compat-smoke:local")
    parser.add_argument("--checkpoint", type=Path, default=ROOT / "target/compat-linux-checkpoint")
    parser.add_argument("--fixture", default="basics")
    parser.add_argument("--build-log", type=Path, default=ROOT / "target/compat-linux-build.log")
    args = parser.parse_args()
    checkpoint = args.checkpoint.resolve()
    run_id = "pyrustc-compat-" + uuid.uuid4().hex[:12]
    output = checkpoint / run_id
    output.mkdir(parents=True)
    image = json.loads(docker("image", "inspect", args.image))[0]
    image_id = image["Id"]
    assert image["Os"] == "linux" and image["Architecture"] == "amd64"
    assert image["Config"]["User"] == "65532:65532"
    assert "PATH=/nonexistent" in image["Config"]["Env"]
    fixture = json.loads((checkpoint / "context/compiler/tests/fixtures/compat_formatting-python314.json").read_text(encoding="utf8"))
    expected = next(row for row in fixture["cases"] if row["name"] == args.fixture)
    source_relative = f"compiler/tests/fixtures/compat_formatting/{args.fixture}.py"
    source = checkpoint / "context" / source_relative
    assert source.resolve().is_relative_to((checkpoint / "context/compiler/tests/fixtures/compat_formatting").resolve())
    assert hashlib.sha256(source.read_text(encoding="utf8").replace("\r\n", "\n").encode()).hexdigest() == expected["source_sha256"]
    stdout = docker("run", "--rm", "--name", run_id + "-run", image_id)
    (output / "stdout.bin").write_bytes(stdout)
    assert stdout == expected["stdout"].encode("utf8"), "native runtime output differs from the CPython 3.14 golden"
    uid = docker("run", "--rm", "--entrypoint", "/usr/bin/id", image_id, "-u").decode().strip()
    assert uid == "65532"
    check_absent = "for p in /usr/bin/python /usr/bin/python3 /usr/local/bin/python /usr/local/bin/python3 /usr/bin/pypy /usr/bin/pypy3; do test ! -e \"$p\" || exit 1; done; test \"$PATH\" = /nonexistent; printf 'absent\\n'"
    assert docker("run", "--rm", "--entrypoint", "/bin/sh", image_id, "-c", check_absent) == b"absent\n"
    container = docker("create", "--name", run_id + "-extract", image_id).decode().strip()
    assert re.fullmatch(r"[0-9a-f]{64}", container)
    extracted = output / "extracted"
    extracted.mkdir()
    try:
        docker("cp", container + ":/app/.", extracted)
    finally:
        docker("rm", "-f", container)
    binary = extracted / "app"
    assert binary.read_bytes()[:4] == b"\x7fELF"
    dependencies = (extracted / "evidence/dependencies.txt").read_text()
    assert not any(word in dependencies for word in ("libpython", "rustc_driver", "not found"))
    records = {}
    for line in (extracted / "evidence/artifacts.sha256").read_text().splitlines():
        digest, filename = line.split("  ", 1)
        records[filename] = digest
    assert records["/compat-verification/app"] == sha(binary)
    assert records[source_relative] == sha(source)
    licenses = extracted / "licenses"
    manifest = json.loads((licenses / "manifest.json").read_text())
    notices = [notice for package in manifest["packages"] for notice in package["notices"]]
    notices += [notice for data in manifest.get("generated_data", []) for notice in data["notices"]]
    notices += [manifest["rust_distribution_notice"]]
    if manifest["ca_certificates_notice"]:
        notices.append(manifest["ca_certificates_notice"])
    for notice in notices:
        path = (licenses / notice["path"]).resolve()
        assert path.is_relative_to(licenses.resolve())
        assert path.stat().st_size == notice["bytes"] and sha(path) == notice["sha256"]
    build_log = args.build_log.resolve()
    counts = re.findall(r"test result: ok\. (\d+) passed", build_log.read_text(encoding="utf-8-sig"))
    result = {
        "CreatedUtc": datetime.now(timezone.utc).isoformat(), "Scope": "frozen native language compatibility checkpoint",
        "NativeFrameworkSupportDemonstrated": False, "OriginalFrameworksExecuted": False,
        "ImageId": image_id, "ImageSizeBytes": image["Size"], "Target": image["Os"] + "/" + image["Architecture"],
        "NativeRuntimeExitCode": 0, "Uid": int(uid), "Path": "/nonexistent", "CommonPythonInterpreterPathsAbsent": True,
        "OutputMatchesCpython314Golden": True, "SourceSha256": sha(source), "BinarySha256": sha(binary),
        "Fixture": args.fixture,
        "RustTestsPassed": sum(map(int, counts)), "RustTestSuites": len(counts),
        "LicensePackages": len(manifest["packages"]), "LicenseNoticeFilesVerified": len(notices),
        "BuildLogSha256": sha(build_log), "Dependencies": dependencies, "Directory": str(output),
    }
    (output / "result.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    checkpoint_result = checkpoint / "result.json"
    combined = json.loads(checkpoint_result.read_text(encoding="utf-8-sig"))
    combined["Status"] = "verified-native-subset"
    combined["Linux"] = result
    checkpoint_result.write_text(json.dumps(combined, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
