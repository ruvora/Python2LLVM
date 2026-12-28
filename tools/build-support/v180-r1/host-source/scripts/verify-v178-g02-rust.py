"""Preflight actual dependency invocations and request scope for G02."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import runpy


CONTROL = runpy.run_path(str(Path(__file__).with_name("verify-v178-r1-controls.py")))
HASH = CONTROL["HASH"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("controls", type=Path)
    parser.add_argument("--same-storage-build", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {4, 6}
    os.sched_setaffinity(0, {6})
    control = json.loads(args.controls.read_bytes())["G02"]
    comparator = "same_storage" if args.same_storage_build else "practical"
    witness = args.rust
    if args.same_storage_build:
        built = json.loads((args.same_storage_build / "build.json").read_bytes())
        witness = args.same_storage_build / "witness"
        assert HASH(witness) == built["witness"]
        assert HASH(args.rust) == built["elf"] and HASH(args.native) == built["native_elf"]
    for arm, path in (("native", args.native), (comparator, args.rust)):
        assert control["arms"][arm]["status"] == "TCP_MATCH"
        assert control["arms"][arm]["elf"] == HASH(path)
    args.out.mkdir(parents=True)
    case = ("GET", "/dependencies", None, {})
    expected = control["reference"]["first"]
    assert json.loads(bytes.fromhex(expected["body_hex"])) == {"first": 1, "second": 1, "third": 2}
    os.environ["PYR_HTTP_A3_TRACE"] = "1"
    for arm, path in (("native", args.native), (comparator, witness)):
        log = args.out / f"{arm}.log"
        with CONTROL["SERVER"]([str(path.resolve())], log) as port, ThreadPoolExecutor(max_workers=8) as workers:
            parallel = list(workers.map(lambda _: CONTROL["request"](port, case), range(16)))
            final = CONTROL["request"](port, case)
        assert all(row == expected for row in [*parallel, final]), (arm, parallel, final)
        if arm == "practical":
            lines = [line for line in log.read_text().splitlines() if line.startswith("dependencies:visits:")]
            assert lines == ["dependencies:visits:2"] * 17, lines
        if arm == comparator:
            assert log.read_text().splitlines().count("dependencies:callback") == 34
    report = {"gate": "G02", "status": "QUALIFIED", "controls": HASH(args.controls),
              "native_elf": HASH(args.native), f"{comparator}_elf": HASH(args.rust),
              "witness_elf": HASH(witness),
              "concurrent_requests": 16, "new_request": 1, "visits_per_request": 2}
    (args.out / "qualification.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"G02 {comparator} Rust qualified: 16 concurrent requests, one fresh request, two callbacks each")


if __name__ == "__main__":
    main()
