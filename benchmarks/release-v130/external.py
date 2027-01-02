"""Qualify the candidate over the preserved V181 external-IPv4 test path."""

from argparse import ArgumentParser
import gzip
from hashlib import sha256
import json
from pathlib import Path
import runpy
from shutil import copyfile
from types import SimpleNamespace


IMAGE = "sha256:535ececde9153ebd2c546e251baec1f5675f012e136150ffb631438860da3d0a"
SERVER_IMAGE = "sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e"
BUILD = "python2llvm-a4-llvm-cargo"
CONTROLS = "pyrustc-v181-a1-dev"
PARTITION = "pyrustc-env07-app03"
NETWORK = "python2llvm-v130-r1-external"
GROUPS = ("APP01", "APP06", "APP07")
BAND = (1 / 1.2, 1.2)


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def save(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def qualified(row):
    return (row["valid"] == row["requests"] and set(row["outcomes"]) == {"valid"}
            and set(row["warmup"]["outcomes"]) == {"valid"}
            and (row["stock"] is None or row["stock"]["valid"]))


def prepare(history, out, freeze_path):
    scripts = history / "scripts/v181"
    original = history / "target/native-v181/a2/protocol-ten-hour.json"
    prior = history / "target/native-v181/a2/environment-ten-hour.json"
    old = read(prior)
    assert old["protocol"] == digest(original)
    plan = read(original)
    freeze = read(freeze_path)
    config = plan["v181"]
    assert (config["server_cpu"], config["client_cpu"], config["warmup_requests"]) == (4, 6, 16384)
    groups = config["groups"]
    config["groups"] = {}
    for name in GROUPS:
        order = [[arm for arm in row if arm in {"native", "rust"}] for row in groups[name]["order"]]
        assert len(order) == 32 and order.count(["native", "rust"]) == 16
        config["groups"][name] = {**groups[name], "arms": ("native", "rust"), "order": order}
    plan["workloads"] = {name: plan["workloads"][name] for name in GROUPS}
    drivers = {name: digest(scripts / name) for name in ("run-bench.py", "bench-client.py", "report-bench.py")}
    assert all(old["harness"][name] == checksum for name, checksum in drivers.items()), drivers
    receipts = {}
    for group in GROUPS:
        initial = plan["workloads"][group].get("state", {}).get("initial_stock")
        name = f"stock-{initial}" if initial else "a7a"
        path = "a7b" if initial else "a7a"
        receipts[group] = {
            "native": [f"/work/v130-r1/candidate/{name}-native",
                       freeze["elf"][name]["programs"]["native"]["sha256"]],
            "rust": [f"/release/rust-controls/{path}", old["artifacts"][f"/work/rust-controls/{path}"]],
        }
    plan["qualification"] = {
        "candidate": digest(freeze_path), "drivers": drivers, "protocol_reused_sha256": digest(original),
        "prior_environment_sha256": digest(prior), "binaries": receipts,
        "kernel": "6.6.87.2-microsoft-standard-WSL2",
        "network": NETWORK, "partition": "4-7", "server_image": SERVER_IMAGE, "client_image": IMAGE,
        "p95_aa": {"pairs": 8, "interval": BAND, "minimum_inside": 6},
        "scored_pairs": 32, "warmup": config["warmup_requests"],
    }
    out.mkdir()
    save(out / "plan.json", plan)


def run(history, out, workloads=GROUPS, source_plan=None, smoke=False, *, plan_sha256=None):
    scripts = history / "scripts/v181"
    plan_path = source_plan or out / "plan.json"
    root = Path(__file__).resolve().parents[2]
    checked = root / "docs/benchmarks/evidence/v1.3.0/r1/external-lock.json"
    assert digest(plan_path) == (plan_sha256 or read(checked)["full_plan_sha256"])
    plan = read(plan_path)
    if source_plan is not None:
        out.mkdir()
        plan_path = out / "plan.json"
        copyfile(source_plan, plan_path)
    if (out / "batch.json").exists() or (out / "results.json").exists():
        raise FileExistsError(f"External measurement output already exists in {out}")
    save(out / "batch.json", {"mode": "smoke" if smoke else "scored", "workloads": workloads,
                              "plan_sha256": digest(plan_path)})
    identity = plan["qualification"]
    network = identity["network"]
    for name, checksum in identity["drivers"].items():
        assert digest(scripts / name) == checksum
    api = runpy.run_path(str(scripts / "run-bench.py"))
    docker = api["docker"]
    assert docker("info", "--format", "{{.KernelVersion}}") == identity["kernel"]
    for group in workloads:
        for filename, expected in identity["binaries"][group].values():
            result = docker("run", "--rm", "--network", "none", "-v", f"{BUILD}:/work:ro",
                            "-v", f"{CONTROLS}:/release:ro", SERVER_IMAGE, "sha256sum", filename)
            assert result.split()[0] == expected, filename

    def isolated_docker(*args, limit=45):
        if args[:2] != ("run", "-d"):
            return docker(*args, limit=limit)
        config = ("--cgroupns=host", f"--cgroup-parent=/{PARTITION}", "--memory=4g")
        container = docker(*args[:2], *config, *args[2:], limit=limit)
        cpus = args[args.index("--cpuset-cpus") + 1]
        preflight = """
group="/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)"
test "$(cat "$group/cpuset.cpus.effective")" = "$1"
test "$(cat "$group/../cpuset.cpus.partition")" = isolated
test "$(cat "$group/cpu.max")" = "max 100000"
"""
        try:
            docker("exec", container, "sh", "-ec", preflight, "preflight", cpus)
        except Exception:
            docker("rm", "-f", container)
            raise
        return container

    def server(arm, group, state):
        path = identity["binaries"][group][arm][0]
        port = str(api["PORT"])
        if arm == "native":
            return {}, [path, "--listen", f"0.0.0.0:{port}"]
        env = {"PYR_A7B_BENCHMARK_INITIAL": str(state["initial_stock"])} if state else {}
        return env, [path, port, "0.0.0.0"]

    api["run_phase"].__globals__.update(
        docker=isolated_docker, NETWORK=network, VOLUME=BUILD, ARCHIVE_VOLUME=CONTROLS,
        IMAGES={"native": SERVER_IMAGE, "rust": SERVER_IMAGE}, CLIENT_IMAGE=IMAGE, server_command=server,
    )
    partition = (
        "run", "--rm", "--privileged", "--network", "none", "--cgroupns=host", "--pid=host",
        "--volume", "/sys/fs/cgroup:/cg:rw", "--volume", f"{BUILD}:/build", IMAGE,
        "python", "-B", "/build/v110-r1/wsl-isolation-02/partition.py",
    )
    client = f"{network}-client"
    listener = f"{network}-server"
    guard = f"{network}-preflight"
    docker(*partition, "create", PARTITION, "4-7")
    network_created = client_started = False
    try:
        docker("network", "create", "--internal", network)
        network_created = True
        api["create_client"](client, network, 6)
        client_started = True
        isolated_docker("run", "-d", "--name", guard, "--network", "none", "--cpuset-cpus", "4,6",
                        SERVER_IMAGE, "sleep", "infinity")
        try:
            guard_pid = docker("inspect", "--format", "{{.State.Pid}}", guard)
            unrelated_pid = docker("inspect", "--format", "{{.State.Pid}}", "open-webui")
            isolation = json.loads(docker(*partition, "verify", PARTITION, "4-7", guard_pid, unrelated_pid))
            save(out / "isolation.json", isolation)
        finally:
            docker("rm", "-f", guard)
        results = {}
        for key in workloads:
            try:
                results[key] = run_group(api, plan, plan_path, out, key, listener, client, smoke=smoke)
            except (OSError, RuntimeError, ValueError, AssertionError) as error:
                results[key] = {"status": "ERROR", "reason": str(error), "type": type(error).__name__}
                print(f"External {key}: {error}", flush=True)
            save(out / "results.json", results)
        if any(row.get("status") == "ERROR" for row in results.values()):
            raise RuntimeError("One or more external groups did not finish")
    finally:
        try:
            if client_started:
                docker("rm", "-f", client)
            if network_created:
                docker("network", "rm", network)
        finally:
            save(out / "restored.json", json.loads(docker(*partition, "remove", PARTITION, "4-7")))


def run_group(api, plan, plan_path, out, key, listener, client, smoke=False):
    args = SimpleNamespace(plan=plan_path, group=key)
    group = plan["v181"]["groups"][key]
    spec = plan["workloads"][key]
    conditions = api["phases"](spec, key)
    folder = out / key
    folder.mkdir()

    markers = []

    def sample(arm, phase, condition, label):
        marker = folder / f"{label}-{phase}.start"
        record = api["run_phase"](args, plan, group, spec, arm, condition, marker, listener, client)
        if smoke:
            rows = record.values() if isinstance(condition, dict) else (record,)
            assert all(qualified(row) for row in rows), marker
            assert marker.is_file() and marker.with_suffix(".go").is_file(), marker
            markers.append(marker.name)
        if isinstance(condition, dict):
            for name, phase_record in record.items():
                with gzip.open(folder / f"{label}-{name}.json.gz", "xt", encoding="utf-8") as stream:
                    json.dump(phase_record, stream)
            return record
        with gzip.open(folder / f"{label}-{phase}.json.gz", "xt", encoding="utf-8") as stream:
            json.dump(record, stream)
        return record

    if not smoke:
        ratios = []
        for index in range(8):
            scores = {}
            for arm in (("a", "b") if index % 2 == 0 else ("b", "a")):
                row = sample("rust", "latency", conditions["latency"], f"aa-{index + 1:02}-{arm}")
                scores[arm] = (row["latency"] or {}).get("p95_ns") if qualified(row) else None
            ratios.append(scores["a"] / scores["b"] if all(scores.values()) else None)
            print(f"External {key} p95 A/A {index + 1}/8", flush=True)
        inside = sum(ratio is not None and BAND[0] <= ratio <= BAND[1] for ratio in ratios)
        aa = {"eligible": None not in ratios and inside >= 6, "inside": inside, "pairs": 8, "ratios": ratios}
        save(folder / "eligibility.json", aa)
        if not aa["eligible"]:
            return {"status": "NOT_RUN", "reason": "p95 A/A ineligible", "aa": aa}

    schedule = list(api["phase_schedule"](conditions))
    order_by_pair = group["order"][:1] if smoke else group["order"]
    for index, order in enumerate(order_by_pair, 1):
        for arm in order:
            label = f"{index:02}-{arm}"
            shared = group.get("shared_warmup", False)
            if shared:
                unique = {name: condition for name, condition, reuse in schedule if reuse is None}
                unique = {"cpu_rss": unique.pop("cpu_rss"), **unique}
                sample(arm, "shared", unique, label)
            for name, condition, reuse in schedule:
                if reuse:
                    with gzip.open(folder / f"{label}-{name}.json.gz", "xt", encoding="utf-8") as stream:
                        json.dump({"reuse_phase": reuse}, stream)
                elif not shared:
                    sample(arm, name, condition, label)
        mode = "smoke" if smoke else "scored"
        print(f"External {key} {mode} {index}/{len(order_by_pair)}", flush=True)
    if smoke:
        phases = 1 if group.get("shared_warmup") else sum(reuse is None for _, _, reuse in schedule)
        assert len(markers) == len(set(markers)) == phases * len(order_by_pair[0])
        return {"status": "PASS", "mode": "non_scoring_smoke", "completed_phases": len(markers),
                "startup_markers": markers}

    report = json.loads(api["docker"]("exec", client, "python", "-B",
                                     "/workspace/scripts/v181/report-bench.py",
                                     api["inside"](plan_path), key, api["inside"](folder), limit=90))
    assert report["completed_rounds"] == report["planned_rounds"] == 32
    result = {"aa": aa, "pairs": report["completed_rounds"], "rust": report["official_rust_gates"]}
    save(folder / "results.json", result)
    return result


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--freeze", type=Path)
    parser.add_argument("--plan", type=Path, help="Use a frozen plan with a new output directory")
    parser.add_argument("--workload", nargs="+", choices=GROUPS)
    parser.add_argument("--smoke", action="store_true", help="Verify the first pair's phases without scoring")
    args = parser.parse_args()
    if args.freeze:
        if args.plan or args.workload or args.smoke:
            parser.error("--freeze cannot be combined with run options")
        prepare(args.history.resolve(), args.out.resolve(), args.freeze)
    else:
        workloads = tuple(args.workload) if args.workload else GROUPS
        if len(set(workloads)) != len(workloads):
            parser.error("each workload may be selected once")
        run(args.history.resolve(), args.out.resolve(), workloads,
            args.plan.resolve() if args.plan else None, args.smoke)
