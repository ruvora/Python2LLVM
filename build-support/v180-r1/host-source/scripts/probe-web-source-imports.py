"""Record native compiler diagnostics for locked framework source imports.

This runs compile checks, not the applications, and never reports framework
runtime support from a successful check. CPython is only this build-time driver.
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, default=ROOT / "target/debug/pyrustc.exe")
    parser.add_argument("--lib-dir", type=Path, help="Matching Cargo profile directory for an archived compiler")
    parser.add_argument("--inventory", type=Path, default=ROOT / "target/web-compat/package-sources/inventory.json")
    parser.add_argument("--timeout", type=int, default=60)
    parser.add_argument("--mode", choices=("typed-sources", "compat-native", "all"), default="all")
    parser.add_argument("--framework", choices=("fastapi", "django", "all"), default="all")
    parser.add_argument("--out", type=Path, default=ROOT / "target/web-compat/source-import-probe")
    args = parser.parse_args()
    compiler, inventory, out = args.compiler.resolve(), args.inventory.resolve(), args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    # Keep app roots separate, so neither accidental project modules nor a
    # framework source tree in this checkout can change canonical imports.
    cases = {
        "fastapi": "from fastapi import FastAPI\napp = FastAPI()\n",
        "django": "import django\nprint(django.get_version())\n",
    }
    result = {
        "SchemaVersion": 1,
        "CreatedUtc": datetime.now(timezone.utc).isoformat(),
        "Scope": "native compile-check diagnostics only; no framework application executed",
        "NativeFrameworkSupportDemonstrated": False,
        "Compiler": {"Path": str(compiler), "Sha256": sha(compiler)},
        "Inventory": {"Path": str(inventory), "Sha256": sha(inventory)},
        "CargoLockSha256": sha(ROOT / "Cargo.lock"),
        "Checks": [],
    }
    env = dict(os.environ)
    if args.lib_dir is not None:
        library_directory = args.lib_dir.resolve(strict=True)
        if not library_directory.is_dir():
            raise SystemExit("--lib-dir must be an existing Cargo profile directory")
        env["PYRUSTC_LIB_DIR"] = str(library_directory)
    result["RuntimeLibraryDirectory"] = env.get("PYRUSTC_LIB_DIR")
    env.pop("PYTHONPATH", None)
    env.pop("PYTHONHOME", None)
    if os.name == "nt":
        # The compiler uses rustc_private DLLs at build time. Native generated
        # applications are checked separately without this developer tool PATH.
        rustup_home = Path(env.get("RUSTUP_HOME", str(Path.home() / ".rustup")))
        pinned = rustup_home / "toolchains/nightly-2026-12-03-x86_64-pc-windows-gnu"
        bins = [pinned / "bin", pinned / "lib/rustlib/x86_64-pc-windows-gnu/bin"]
        if all(path.is_dir() for path in bins):
            env["PATH"] = os.pathsep.join([*(str(path) for path in bins), env.get("PATH", "")])
    for framework, source in cases.items():
        if args.framework != "all" and framework != args.framework:
            continue
        app = out / framework / "main.py"
        app.parent.mkdir(parents=True, exist_ok=True)
        app.write_text(source, encoding="utf-8")
        modes = ("typed-sources", "compat-native") if args.mode == "all" else (args.mode,)
        for mode in modes:
            command = [str(compiler), "check", str(app)]
            command += ["--package-sources", str(inventory)]
            if mode == "compat-native":
                command += ["--compat-native"]
            log = out / f"{framework}-{mode}.log"
            timed_out = False
            with log.open("wb") as output:
                try:
                    checked = subprocess.run(command, cwd=ROOT, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=args.timeout, check=False)
                    exit_code = checked.returncode
                except subprocess.TimeoutExpired:
                    timed_out, exit_code = True, None
            text = log.read_text(encoding="utf-8", errors="replace")
            result["Checks"].append({
                "Framework": framework, "Mode": mode, "Command": command,
                "InputSha256": sha(app), "ExitCode": exit_code, "TimedOut": timed_out,
                "CompileCheckPassed": exit_code == 0 and not timed_out,
                "DiagnosticPreview": text[:4000], "Log": str(log), "LogSha256": sha(log),
                "ApplicationExecuted": False,
            })
    destination = out / "result.json"
    destination.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"evidence": str(destination), "checks": [{k: row[k] for k in ("Framework", "Mode", "ExitCode", "TimedOut", "CompileCheckPassed")} for row in result["Checks"]]}, ensure_ascii=False))


if __name__ == "__main__":
    main()
