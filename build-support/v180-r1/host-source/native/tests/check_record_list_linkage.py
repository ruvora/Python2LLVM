"""Verify native linkage against the exact timed V169 workload ELFs."""
import argparse
import os
from pathlib import Path
import re
import subprocess

from benchmark import save
from measure_v166_relative import read, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("bench", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--original-sources", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    protocol = read(args.bench / "protocol.json")
    assert protocol["compiler_sha256"] == sha(args.compiler)
    results = {"compiler_sha256": sha(args.compiler), "cases": {}}
    for name, spec in protocol["cases"].items():
        source = (args.original_sources or args.bench) / name / "source.py"
        assert sha(source) == spec["source_sha256"]
        directory = args.output / name
        directory.mkdir()
        trace, app = directory / "execve", directory / "app"
        subprocess.run(["strace", "-qq", "-f", "-e", "trace=execve", "-s", "1024", "-o", trace,
                        args.compiler, "build", source, "-O2", "-o", app],
                       env={**os.environ, "PATH": "/usr/bin:/bin"}, check=True)
        segments = subprocess.check_output(["readelf", "-lW", app], text=True)
        symbols = subprocess.check_output(["nm", app], text=True)
        (directory / "segments.txt").write_text(segments)
        (directory / "symbols.txt").write_text(symbols)
        metadata = read(Path(f"{app}.json"))
        rust_executions = re.findall(r'execve\("[^"]*/(?:cargo|rustc)"', trace.read_text())
        assert not rust_executions and not list(directory.rglob("*.rs"))
        assert not metadata["runtime_services"] and metadata["bridge_archive"] is None
        assert "pyr_v1_" not in symbols and not re.search(r"^\s*TLS\s", segments, re.M)
        assert sha(app) == spec["elfs"]["native"] and sha(args.bench / name / "native") == sha(app)
        results["cases"][name] = {"elf_sha256": sha(app), "trace_sha256": sha(trace), "rustc_cargo": 0,
                                  "rust_sources": 0, "compat_services": 0, "tls_bytes": 0}
        save(args.output / "results.json", results)


if __name__ == "__main__":
    main()
