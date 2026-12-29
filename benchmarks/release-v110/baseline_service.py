"""Run APP01–09 with the original V180 request counts and measurement phases."""

from argparse import ArgumentParser
import gzip
import json
from pathlib import Path
import runpy
from types import SimpleNamespace

from harness import digest, dump, load, pin_pair, server


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--history", type=Path, required=True)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--mode", choices=("pilot", "paired"), required=True)
    parser.add_argument("--app", choices=tuple(f"APP{number:02}" for number in range(1, 10)), nargs="+", required=True)
    args = parser.parse_args()
    legacy = runpy.run_path(str(args.history / "scripts/measure-v179-app-gates.py"))
    measure = legacy["P"]["measure"]
    reference = args.history / "target/native-v179/a3/s03-s04-qualification-01/cpython-wire.json"
    baseline = args.stage / "v180/pyrustc-v180"
    lock_file = baseline / "evidence/prior/measurement-lock.json"
    lock = load(lock_file)
    qualification = load(baseline / "evidence/prior/qualification.json")
    assert digest(reference) == qualification["wire"]["cpython"]
    assert digest(args.stage / "rust-stock") == qualification["elf"]["rust"]["a7b"]
    rust_a7a = args.history / "target/native-v179/a1/controls-v3/a7a"
    assert digest(rust_a7a) == qualification["elf"]["rust"]["a7a"]
    hold = None
    if "APP08" in args.app:
        hold = args.history / "target/native-v179/a3/s04-host-01/matched-hold/a7a"
        hold_spec = load(args.history / "target/native-v179/r1/frozen/evidence/app08-fixture.json")
        assert digest(hold) == hold_spec["matched_rust"] and hold_spec["hold_before_first_and_later_chunks_ms"] == 300
    wire = load(reference)
    server_cpu, client_cpu = lock["timing"]["cpus"]
    pin_pair(server_cpu, client_cpu)

    def serve_arm(arm, _workload, options, log, cpu):
        binary = options["binaries"][arm]
        if arm == "rust":
            command = [binary, "{port}"]
        elif options["initial"] is not None and arm == "approved":
            command = [binary, "{port}"]
        else:
            command = [binary, "--listen", "127.0.0.1:{port}"]
        return server(command, log, cpu)

    measure.__globals__["arm_server"] = serve_arm
    args.out.mkdir(exist_ok=False)
    for gate in args.app:
        work = args.out / gate
        work.mkdir()
        spec = lock["workloads"][gate]
        initial = spec.get("state", {}).get("initial_stock")
        schedules = legacy["conditions"](spec)
        locked_order = [("native", "rust") if row == "native_first" else ("rust", "native")
                        for row in lock["timing"]["order"]]
        order = [
            ("approved", "rust", "native") if arms[0] == "rust" else ("native", "rust", "approved")
            for arms in locked_order
        ] if args.mode == "paired" else locked_order[:1]
        app = f"stock-{initial}" if initial is not None else "a7a"
        control = args.stage / "rust-stock" if initial is not None else hold if gate == "APP08" else rust_a7a
        binaries = {"native": args.stage / app, "rust": control, "approved": baseline / "bin" / app}
        options = {"initial": initial, "binaries": binaries}
        identity = {name: digest(path) for name, path in binaries.items()}
        dump(work / "protocol.json", {
            "mode": args.mode, "gate": gate, "locked_protocol": digest(lock_file),
            "qualified_wire": digest(reference), "binaries": identity, "conditions": schedules,
            "cpus": [server_cpu, client_cpu], "order": order, "APP06_cpu_resets": 2 if gate == "APP06" else 1,
            "relative_order": "approved runs before or after Native according to the locked order",
        })
        pairs = []
        with gzip.open(work / "samples.jsonl.gz", "xt", encoding="utf-8") as raw:
            for index, arms in enumerate(order, 1):
                pair = {}
                for arm in arms:
                    full = args.mode == "paired" and arm != "approved"
                    phases = schedules if full else {"cpu_rss": schedules["cpu_rss"]}
                    measured = legacy["sample"](arm, SimpleNamespace(out=work), gate, spec, wire, phases,
                                                options, server_cpu, f"{index:02d}")
                    main = measured["cpu_rss"]
                    batches = [main]
                    if gate == "APP06" and args.mode == "paired":
                        reset = measure(arm, gate, options, wire, schedules["cpu_rss"],
                                        work / f"{index:02d}-{arm}-reset.log", server_cpu, retain_requests=True)
                        batches.append(reset)
                        measured["cpu_reset"] = reset
                    if args.mode == "paired":
                        cpu = sum(batch["cpu_ns"] for batch in batches)
                        count = sum(batch["requests"] for batch in batches)
                        valid = all(batch["valid"] == batch["requests"] for batch in batches)
                        pair[arm] = legacy["score"](measured, spec) if full else {}
                        pair[arm].update(cpu_per_request=cpu / count, peak_rss_kib=main["rss_kib"],
                                         cpu_ok=valid and cpu >= spec["cpu_rss"]["minimum_process_cpu_ns"],
                                         rss_ok=valid)
                    raw.write(json.dumps({"round": index, "arm": arm, "phases": measured}) + "\n")
                    raw.flush()
                    if args.mode == "pilot":
                        print(f"{gate} {arm} pilot: {main['cpu_ns']/main['requests']/1000:.2f} us/req, "
                              f"{main['rss_kib']} KiB, {main['valid']}/{main['requests']}", flush=True)
                pairs.append(pair)
                print(f"{gate} {args.mode} {index}/{len(order)}", flush=True)
        assert identity == {name: digest(path) for name, path in binaries.items()}
        if args.mode == "paired":
            relative = {}
            for name, field, ok in (("cpu", "cpu_per_request", "cpu_ok"), ("rss", "peak_rss_kib", "rss_ok")):
                limit = lock["limits"][f"relative_{name}_ratio_upper"]
                bounds = None
                if all(pair["native"][ok] and pair["approved"][ok] for pair in pairs):
                    data = [pair["native"][field] / pair["approved"][field] for pair in pairs]
                    bounds = legacy["STATS"]["upper_interval"](data)
                verdict = ("PASS" if bounds[1] <= limit else "FAIL" if bounds[0] > limit else "UNRESOLVED"
                           ) if bounds else "UNRESOLVED"
                relative[name] = {"interval": bounds, "limit": limit, "verdict": verdict}
            rust_pairs = [{arm: pair[arm] for arm in ("native", "rust")} for pair in pairs]
            summary = {"against_rust": legacy["verdicts"](rust_pairs, lock["limits"]), "against_v180": relative,
                       "samples": digest(work / "samples.jsonl.gz")}
            dump(work / "results.json", summary)
            print(json.dumps(summary), flush=True)


if __name__ == "__main__":
    main()
