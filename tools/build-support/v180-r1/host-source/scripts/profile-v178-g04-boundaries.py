"""Attribute checked order work to the common JSON codec and host callbacks."""

import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
HARNESS = runpy.run_path(str(HERE / "measure-v178-v177-service.py"))
HASH = HARNESS["hash_file"]
WRAPPED = ("pyr_http_order_app", "pyr_http_a3_order_bind", "pyr_order_eval", "pyr_http_project_json",
           "pyr_native_json_bind_record", "pyr_native_json_materialize_string", "pyr_native_json_write_layout")


def capture(binary, out, workload):
    log = out / f"{binary.name}.log"
    labels = workload["groups"]["mixed"]
    with HARNESS["server"](binary, [], log, cpu=8) as (port, _pid):
        for index in range(4096):
            HARNESS["exchange"](port, labels[index % len(labels)], workload)
    raw = {}
    for line in log.read_text().splitlines():
        parts = line.split()
        if parts and parts[0] == "v178stage":
            _, status, name, calls, cpu, size = parts
            raw.setdefault(status, {})[name] = {"calls": int(calls), "cpu_ns": int(cpu), "bytes": int(size)}
    assert raw["200"]["request"]["calls"] + raw["422"]["request"]["calls"] == 4096
    return raw


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("same_storage", type=Path)
    parser.add_argument("host", type=Path)
    parser.add_argument("codec_headers", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {8, 10}
    assert sorted(os.listdir("/sys/class/net")) == ["lo"]
    os.sched_setaffinity(0, {10})
    args.out.mkdir(parents=True)
    native = json.loads((args.native / "build.json").read_bytes())
    same = json.loads((args.same_storage / "build.json").read_bytes())
    assert HASH(args.native / "app") == native["elf"] == same["native_elf"]
    assert HASH(args.same_storage / "app") == same["elf"]
    assert HASH(args.host) == native["host"] == same["host"]
    objects = [Path(path) for path in native["objects"]]
    order, = [path for path in objects if path.name == "app-http.o" and path.parent.name == "order"]
    assert all(HASH(path) == native["objects"][str(path)] for path in objects)
    payload = ROOT / "target/native-v177/r177-s10-exploration.json"
    workload = json.loads(payload.read_bytes())
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        wrapper = work / "probe.o"
        subprocess.run(["cc", "-O2", "-Wall", "-Werror", "-I", ROOT / "web-runtime/native-http",
                        "-I", args.codec_headers, "-c", ROOT / "benchmarks/web/v178_order_stage_probe.c",
                        "-o", wrapper], check=True)
        records = {}
        for arm in ("native", "same_storage"):
            linked = objects
            if arm == "same_storage":
                guest = args.same_storage / "order.o"
                rust = args.same_storage / "rust.o"
                assert HASH(guest) == same["rust_order_object"] and HASH(rust) == same["rust_object"]
                linked = [guest if path == order else path for path in objects] + [rust]
            binary = work / arm
            subprocess.run(["cc", "-Wl,--gc-sections", wrapper, *linked, args.host,
                            *[f"-Wl,--wrap={name}" for name in WRAPPED],
                            "-ldl", "-lpthread", "-lm", "-o", binary], check=True)
            records[arm] = capture(binary, args.out, workload)
    result = {"classification": "instrumented, no performance verdict", "corpus": HASH(payload),
              "native_elf": native["elf"], "same_storage_elf": same["elf"], "raw": records}
    (args.out / "stages.json").write_text(json.dumps(result, indent=2) + "\n")
    for arm, raw in records.items():
        for status in ("200", "422"):
            n = raw[status]["request"]["calls"]
            print(arm, status, n, {stage: round(row["cpu_ns"] / n / 1000, 3)
                                  for stage, row in raw[status].items()})


if __name__ == "__main__":
    main()
