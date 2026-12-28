"""Bind the G06 lifetime and interrupted-response witness to the measured ELFs."""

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
    control = json.loads(args.controls.read_bytes())["G06"]
    for arm, elf in (("native", args.native), ("practical", args.rust)):
        assert control["arms"][arm]["status"] == "TCP_MATCH"
        assert control["arms"][arm]["elf"] == HASH(elf)
    trace = args.witness / "tcp.json"
    proved = json.loads(trace.read_bytes())
    assert proved["elf"] == HASH(args.rust)
    assert proved["cpython"] == proved["native"] and len(proved["native"]) == 2
    assert [row[0] for row in proved["native"]] == [200, 409]
    assert proved["disconnect_request_cleanup"] == 1
    result = {"gate": "G06", "status": "QUALIFIED", "controls": HASH(args.controls),
              "native_elf": HASH(args.native), "practical_elf": HASH(args.rust),
              "lifetime_witness": HASH(trace)}
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print("G06 practical Rust qualified: normal and error response, ordered cleanup, one disconnect release")


if __name__ == "__main__":
    main()
