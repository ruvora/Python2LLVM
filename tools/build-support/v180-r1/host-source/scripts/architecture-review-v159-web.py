"""Measure the original FastAPI POST controls under one configuration."""

import argparse
import json
from pathlib import Path
import runpy
from statistics import median
from types import SimpleNamespace
from uuid import uuid4


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_DRIVER = ROOT / "target/fastapi-request-phases/measure.py"
MIXED = "pyrustc-original-fastapi-projected-original-http-semantic-ir-v159:local"
COMPAT = "pyrustc-fastapi-v159-review-compat:local"


def summarize(runs):
    result = {}
    for run in runs:
        engine = run["mode"].rsplit("-", 1)[0]
        for trial in run["trials"]:
            result.setdefault(engine, {}).setdefault(trial["case"], []).append(trial["load"])
    for cases in result.values():
        for case, trials in cases.items():
            cases[case] = {
                "requests": sum(t["completed_requests"] for t in trials),
                "server_cpu_ms_per_req_median": median(t["server"]["cpu_usage_usec"] / (1000 * t["completed_requests"]) for t in trials),
                "p95_ms_trial_median": median(t["latency_ms"]["p95"] for t in trials),
                "peak_rss_kib_max": max(t["server"]["peak_rss_kib"] for t in trials),
            }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--driver", type=Path, default=DEFAULT_DRIVER)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=6)
    parser.add_argument("--rate", type=int, default=8)
    parser.add_argument("--compat-image", default=COMPAT)
    parser.add_argument("--without-compat", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    driver = runpy.run_path(str(args.driver))
    controls = driver["DRIVER"]["CAPACITY"]["IMAGES"]
    images = {"mixed": MIXED, "cpython": controls["cpython"], "rust": controls["rust"]}
    if not args.without_compat:
        images["compat"] = args.compat_image
    token = "pyrustc-v159-review-" + uuid4().hex[:8]
    network = token + "-net"
    docker = driver["docker"]
    options = SimpleNamespace(output=args.output, rate=args.rate, seconds=args.seconds)
    result = {"rate_rps": args.rate, "seconds_per_trial": args.seconds, "server_cpu_quota": 1,
              "runs": [], "passed": False, "images": images}

    def save():
        result["summary"] = summarize(result["runs"])
        (args.output / "results.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")

    try:
        docker("network", "create", "--internal", network)
        order = tuple(images)
        for round_number, engines in enumerate((order, order[::-1]), 1):
            for engine in engines:
                reference = engine in controls
                result["runs"].append(driver["run"](f"{engine}-{round_number}", 1, options, token, network,
                                      image=images[engine], trace=False, prefix_arguments=("fastapi",) if reference else (),
                                      allowed_exit_codes=(0, 143) if reference else (0,)))
                save()
        result["passed"] = True
    finally:
        save()
        docker("network", "rm", network, check=False)


if __name__ == "__main__":
    main()
