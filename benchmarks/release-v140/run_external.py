"""Run the changed external IPv4 groups from the frozen v1.4.0 audit."""
from argparse import ArgumentParser
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "release-v130"))
from external import read, run

if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    for argument in ("history", "output", "plan", "audit"):
        parser.add_argument(argument, type=Path)
    args = parser.parse_args()
    audit = read(args.audit)
    selected = tuple(audit["external_workloads"])
    if selected:
        run(args.history.resolve(), args.output.resolve(), selected, args.plan.resolve(),
            plan_sha256=audit["external_plan_sha256"])
