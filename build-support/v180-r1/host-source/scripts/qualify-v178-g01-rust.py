"""Bind the G01 timer/cancellation witness to the measured request corpus."""

import argparse
import json
from pathlib import Path
import runpy


CONTROL = runpy.run_path(str(Path(__file__).with_name("verify-v178-r1-controls.py")))
HASH = CONTROL["HASH"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("controls", type=Path)
    parser.add_argument("witness", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    control = json.loads(args.controls.read_bytes())["G01"]
    for arm, elf in (("native", args.native), ("practical", args.rust)):
        assert control["arms"][arm]["status"] == "TCP_MATCH"
        assert control["arms"][arm]["elf"] == HASH(elf)
    cases = args.witness / "tcp.json"
    trace = args.witness / "native.log"
    proved = json.loads(cases.read_bytes())
    assert proved["elf"] == HASH(args.rust)
    assert proved["overlap"] and proved["cancel"] and len(proved["responses"]) == 17
    events = trace.read_text().splitlines()
    assert events.count("a3-timer:wait") == events.count("context:restored") == 18
    assert events.count("a3-timer:resume") == 17 and events.count("a3-timer:cancel") == 1
    result = {"gate": "G01", "status": "QUALIFIED", "controls": HASH(args.controls),
              "native_elf": HASH(args.native), "practical_elf": HASH(args.rust),
              "context_witness": HASH(cases), "restoration_trace": HASH(trace)}
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print("G01 practical Rust qualified: 17 context replies, one cancellation, 18 restorations")


if __name__ == "__main__":
    main()
