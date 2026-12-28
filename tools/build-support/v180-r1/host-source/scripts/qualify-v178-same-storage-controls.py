"""Bind a scoped shared-storage control and behavioral evidence to its ELF."""

import argparse
import json
from pathlib import Path
import runpy


HASH = runpy.run_path(str(Path(__file__).with_name("verify-v178-r1-controls.py")))["HASH"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("control", type=Path)
    parser.add_argument("wire", type=Path)
    parser.add_argument("--witness", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    build_file = args.control / "build.json"
    build = json.loads(build_file.read_bytes())
    gate = build["gate"]
    wire = json.loads(args.wire.read_bytes())[gate]
    native = HASH(args.candidate)
    rust = HASH(args.control / "app")
    assert native == build["native_elf"] and rust == build["elf"]
    for arm, digest in (("native", native), ("same_storage", rust)):
        assert wire["arms"][arm]["status"] == "TCP_MATCH"
        assert wire["arms"][arm]["elf"] == digest
        assert wire["arms"][arm]["responses"] == wire["reference"]
    report = {"gate": gate, "status": "QUALIFIED", "native_elf": native, "same_storage_elf": rust,
              "controls": HASH(args.wire), "build": HASH(build_file)}
    if gate == "G05":
        assert all(row["status"] == 422 for row in wire["reference"].values()) and len(wire["reference"]) == 26
    else:
        witness = args.witness / "tcp.json"
        report["witness"] = HASH(witness)
        checked = json.loads(witness.read_bytes())
        if gate == "G01":
            assert checked["elf"] == build["witness"] == HASH(args.control / "witness")
            assert checked["overlap"] and checked["cancel"] and len(checked["responses"]) == 17
            trace = args.witness / "native.log"
            log = trace.read_text().splitlines()
            assert [log.count(f"a3-timer:{state}") for state in ("wait", "resume", "cancel")] == [18, 17, 1]
            report["trace"] = HASH(trace)
        else:
            assert gate == "G06" and checked["elf"] == rust
            assert checked["cpython"] == checked["native"] and [row[0] for row in checked["native"]] == [200, 409]
            assert checked["disconnect_request_cleanup"] == 1
    args.out.write_text(json.dumps(report, indent=2) + "\n")
    print(f"{gate} shared-storage Rust control qualified")


if __name__ == "__main__":
    main()
