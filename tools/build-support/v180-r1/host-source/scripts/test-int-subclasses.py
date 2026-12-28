"""Native Int-subclass differential with matching native ABI/source receipts.
The CPython reference runs separately. Native programs run after their staged
source is hidden, with empty PATH and no PYTHONHOME/PYTHONPATH.
"""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(command, env=None, cwd=None):
    result = subprocess.run(
        [str(x) for x in command], capture_output=True, text=True,
        encoding="utf8", errors="replace", timeout=180, env=env, cwd=cwd,
    )
    return {"Command": [str(x) for x in command], "ExitCode": result.returncode,
            "Stdout": result.stdout.replace("\r\n", "\n"),
            "Stderr": result.stderr.replace("\r\n", "\n")}


def source_receipt():
    paths = [ROOT / "Cargo.toml", ROOT / "Cargo.lock", Path(__file__).resolve(),
             ROOT / "scripts/test-type-parameters.py"]
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
    for member in workspace["members"]:
        directory = ROOT / member
        paths += [directory / "Cargo.toml", directory / "build.rs"]
        paths += list((directory / "src").rglob("*.rs"))
    paths += list((ROOT / "compiler/tests/fixtures/compat_int_subclasses").rglob("*.py"))
    paths += [ROOT / "web-compat-runtime/tests/int_subclasses.rs",
              ROOT / "compiler/tests/compat_int_subclasses.rs",
              ROOT / "compiler/tests/fixtures/compat_int_subclasses-python314.json"]
    return {p.relative_to(ROOT).as_posix(): sha(p) for p in sorted(set(paths), key=lambda p: p.parts) if p.is_file()}


def abi_function():
    spec = importlib.util.spec_from_file_location("native_abi_receipt", ROOT / "scripts/test-type-parameters.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.current_abi


def markers(path):
    return sorted(set(m.decode("ascii") for m in re.findall(
        rb"pyrustc-compat-abi/[0-9a-f]{32}/target/[a-zA-Z0-9_-]+/end", path.read_bytes())))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/int-subclasses-source")
    parser.add_argument("--case", action="append")
    parser.add_argument("--rustc", type=Path, default=Path.home() / ".rustup/toolchains/nightly-2026-12-03-x86_64-pc-windows-gnu/bin/rustc.exe")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 14)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    assert not (output / "result.json").exists(), "Use a fresh output directory to preserve previous evidence"
    compiler = args.compiler.resolve()
    before = source_receipt()
    current_abi = abi_function()
    abi_before = current_abi(args.rustc)
    compiler_sha = sha(compiler)
    compiler_markers = markers(compiler)
    compiler_coherent = any(f"/{abi_before}/target/" in m for m in compiler_markers)
    cases = []
    build_env = dict(os.environ)
    if os.name == "nt":
        toolchain = Path.home() / ".rustup/toolchains/nightly-2026-12-03-x86_64-pc-windows-gnu"
        build_env["PATH"] = os.pathsep.join(str(p) for p in [
            toolchain / "bin", toolchain / "lib/rustlib/x86_64-pc-windows-gnu/bin",
            ROOT / "target/toolchain"]) + os.pathsep + build_env.get("PATH", "")
    for name in args.case or ["basic"]:
        source = ROOT / f"compiler/tests/fixtures/compat_int_subclasses/{name}/main.py"
        case = output / name
        case.mkdir(exist_ok=True)
        stage = case / "project/main.py"
        hidden = case / "hidden-project"
        assert not hidden.exists(), "Use a fresh output directory"
        shutil.copytree(source.parent, stage.parent)
        reference = run([sys.executable, "-I", "-S", "-c",
                         "import runpy,sys;sys.path.insert(0,sys.argv[1]);runpy.run_path(sys.argv[2],run_name='__main__')",
                         stage.parent, stage])
        assert reference["ExitCode"] == 0, reference
        builds = []
        for optimize in (False, True):
            executable = case / ("optimized.exe" if optimize else "debug.exe")
            build = run([compiler, "build", stage, "--compat-native", "-o", executable]
                        + (["-O"] if optimize else []), build_env)
            build["Binary"] = str(executable)
            builds.append(build)
        stage.parent.rename(hidden)
        environment = dict(os.environ, PATH="")
        environment.pop("PYTHONHOME", None)
        environment.pop("PYTHONPATH", None)
        runs = []
        for build in builds:
            if build["ExitCode"] != 0:
                runs.append({"Matched": False, "BuildFailed": True})
                continue
            executable = Path(build["Binary"])
            native_markers = markers(executable)
            abi_matched = compiler_coherent and any(f"/{abi_before}/target/" in m for m in native_markers)
            observed = run([executable], environment, case)
            observed.update(BinarySha256=sha(executable), SourceHidden=not stage.exists(),
                            EmptyPath=True, PythonSettingsRemoved=True,
                            NativeAbiMarkers=native_markers, MatchingAbi=abi_matched,
                            Matched=abi_matched and observed["ExitCode"] == 0
                            and observed["Stdout"] == reference["Stdout"] and not observed["Stderr"])
            runs.append(observed)
        cases.append({"Name": name, "SourceSha256": sha(source), "Reference": reference,
                      "Builds": builds, "Runs": runs})
    abi_after = current_abi(args.rustc)
    after = source_receipt()
    changed = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
    coherent = not changed and abi_before == abi_after and compiler_sha == sha(compiler) and compiler_coherent
    passed = sum(all(r["Matched"] for r in c["Runs"]) for c in cases)
    result = {"SchemaVersion": 2, "GeneratedAtUtc": datetime.now(timezone.utc).isoformat(),
              "Python": sys.version, "ReferenceExecutable": sys.executable,
              "ReferenceExecutableSha256": sha(Path(sys.executable)), "Platform": sys.platform,
              "CompilerSha256": compiler_sha, "CompilerAbiMarkers": compiler_markers,
              "SourceAbiBefore": abi_before, "SourceAbiAfter": abi_after,
              "SourceSha256": before, "ChangedSourceFiles": changed, "Coherent": coherent,
              "Cases": cases, "Passed": passed, "Failed": len(cases) - passed,
              "NativeFrameworkExecutionDemonstrated": False}
    (output / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    print(f"Int-subclass source: {passed}/{len(cases)} passed; coherent={coherent}")
    for case in cases:
        if not all(r["Matched"] for r in case["Runs"]):
            print(json.dumps(case))
    if changed:
        print("Changed source files:", changed)
    raise SystemExit(bool(result["Failed"]) or not coherent)


if __name__ == "__main__":
    main()
