"""Qualify the G04 shared-storage control before collecting timing samples."""

import argparse
import json
import os
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
CONTROL = runpy.run_path(str(HERE / "verify-v178-r1-controls.py"))
HASH = CONTROL["HASH"]


def verify_receipt(benchmark, controls):
    built = json.loads((benchmark / "build.json").read_bytes())
    control = json.loads(controls.read_bytes())["G04"]
    native = control["arms"]["native"]
    rust = control["arms"]["same_storage"]
    assert native["status"] == rust["status"] == "TCP_MATCH"
    assert native["elf"] == built["native_elf"]
    assert rust["elf"] == built["elf"] == HASH(benchmark / "app")
    assert native["matched"] == rust["matched"] == len(control["input"])
    return built, control


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("benchmark", type=Path)
    parser.add_argument("witness", type=Path)
    parser.add_argument("controls", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {4, 6}
    os.sched_setaffinity(0, {6})
    built, control = verify_receipt(args.benchmark, args.controls)
    witness = json.loads((args.witness / "build.json").read_bytes())
    assert witness["source"] == built["source"]
    assert witness["rust_source"] == built["rust_source"]
    assert witness["elf"] == HASH(args.witness / "app")
    assert witness["native_witness_elf"] == HASH(args.witness / "native")
    args.out.mkdir(parents=True)
    cases = {key: (method, path, bytes.fromhex(body), headers)
             for key, (method, path, body, headers) in control["input"].items()}
    responses = {}
    os.environ["ASAN_OPTIONS"] = "detect_leaks=1:abort_on_error=1"
    os.environ["UBSAN_OPTIONS"] = "halt_on_error=1"
    for phase, expected in (("normal", 200), ("allocation_failure", 500)):
        if phase == "allocation_failure":
            os.environ["PYR_G04_FAIL_RESULT_ALLOC"] = "1"
        else:
            os.environ.pop("PYR_G04_FAIL_RESULT_ALLOC", None)
        responses[phase] = {}
        for arm, executable in (("native", "native"), ("rust", "app")):
            log = args.out / f"{phase}-{arm}.log"
            with CONTROL["SERVER"]([str((args.witness / executable).resolve())], log) as port:
                observed = {name: CONTROL["request"](port, case) for name, case in cases.items()}
                assert all(response["status"] == expected for response in observed.values()), observed
                assert CONTROL["request"](port, ("GET", "/health", None, {}))["status"] == 200
                responses[phase][arm] = observed
            assert all(marker not in log.read_text(errors="replace") for marker in
                       ("AddressSanitizer", "LeakSanitizer", "runtime error:")), log
        assert responses[phase]["native"] == responses[phase]["rust"], responses[phase]
    assert responses["normal"]["rust"] == control["reference"]
    report = {"gate": "G04", "status": "QUALIFIED", "controls": HASH(args.controls), "native_elf": built["native_elf"],
              "same_storage_elf": built["elf"], "normal_cases": len(cases), "allocation_failure_cases": len(cases),
              "witness": HASH(args.witness / "build.json"), "responses": responses}
    (args.out / "qualification.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"G04 same storage qualified: {len(cases)}/{len(cases)} wire + {len(cases)}/{len(cases)} allocation failure")


if __name__ == "__main__":
    main()
