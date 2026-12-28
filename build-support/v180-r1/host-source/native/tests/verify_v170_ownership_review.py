"""Verify a V170 ownership review snapshot from its original samples."""
from collections import Counter
import hashlib
import json
from pathlib import Path
import random
from statistics import median
import tarfile


def read(path):
    return json.loads(path.read_bytes())


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def confirmed_gates(built, focused, remaining, relative, confirmations):
    def totals(verdicts):
        counts = Counter(verdicts)
        keys = ("PASS", "MEASUREMENT_UNRESOLVED", "PERFORMANCE_FAIL")
        assert counts.keys() <= set(keys)
        return {key: counts[key] for key in keys}

    assert focused.keys().isdisjoint(remaining)
    measured = focused | remaining
    assert measured.keys() <= built["cases"].keys()
    cpu = {name: row["cpu"]["verdict"] for name, row in relative.items() if "cpu" in row}
    assert confirmations.keys() <= cpu.keys()
    cpu.update({name: row["verdict"] for name, row in confirmations.items()})
    result = {arm: totals(row["cpu"][arm]["verdict"] for row in measured.values())
              for arm in ("practical", "same_c_storage")}
    for arm in result.values():
        arm["NOT_MEASURED"] = len(built["cases"]) - len(measured)
    return {"new_cpu": result, "relative_cpu": totals(cpu.values())}


def decision(values, threshold, higher):
    rng = random.Random(160)
    samples = sorted(median(rng.choices(values, k=len(values))) for _ in range(4000))
    low, high = samples[100], samples[3899]
    if (higher and low >= threshold) or (not higher and high <= threshold):
        verdict = "PASS"
    elif (higher and high < threshold) or (not higher and low > threshold):
        verdict = "PERFORMANCE_FAIL"
    else:
        verdict = "MEASUREMENT_UNRESOLVED"
    return {"median": median(values), "ci95": [low, high], "verdict": verdict}


def environment_ok(before, after, cpu):
    def throttled(row):
        return dict(line.split() for line in row["cpu_stat"].splitlines())["nr_throttled"]

    return (before["affinity"] == after["affinity"] == [cpu]
            and before["cpu_max"] == after["cpu_max"]
            and before["cpu_max"].split()[0] == "max"
            and throttled(before) == throttled(after))


def verify_exploration(root, built_path):
    built = read(built_path)
    report = read(root / "results.json")
    assert report["built_sha256"] == sha(built_path)
    assert len(report["cases"]) == 28 and report["cases"].keys() == built["cases"].keys()
    assert report["classification"] == "exploratory" and report["pairs"] == 5
    for name, row in report["cases"].items():
        path = root / f"{name}.json"
        assert sha(path) == row["raw_sha256"]
        trials = read(path)
        assert len(trials) == report["pairs"]
        count = str(built["cases"][name]["input"])
        for trial in trials:
            for n in ("0", count):
                assert len({arm[n]["output"] for arm in trial["cpu"].values()}) == 1
                assert all(arm[n]["status"] == 0 for arm in trial["cpu"].values())
            assert len({arm["output"] for arm in trial["rss"].values()}) == 1
        for arm in row["median_net_cpu_ns"]:
            durations = [trial["cpu"][arm][count]["cpu_ns"] - trial["cpu"][arm]["0"]["cpu_ns"]
                         for trial in trials]
            native = [trial["cpu"]["native"][count]["cpu_ns"] - trial["cpu"]["native"]["0"]["cpu_ns"]
                      for trial in trials]
            assert row["median_net_cpu_ns"][arm] == median(durations)
            assert row["median_peak_rss_kib"][arm] == median(trial["rss"][arm]["peak_rss_kib"] for trial in trials)
            if arm != "native":
                assert row[arm]["median_cpu_efficiency"] == (
                    median(a / b for a, b in zip(durations, native)) if min(native) > 0 else None)
                assert row[arm]["median_rss_ratio"] == median(
                    trial["rss"]["native"]["peak_rss_kib"] / trial["rss"][arm]["peak_rss_kib"]
                    for trial in trials)
    return report


def verify_pilot(root):
    protocol = read(root / "protocol.json")
    report = read(root / "results.json")
    assert len(report) == 6 and protocol["pairs"] == 7 and report.keys() == protocol["cases"].keys()
    for name, spec in protocol["cases"].items():
        case = root / name
        assert sha(case / "source.py") == spec["source_sha256"]
        trials = read(case / "samples.json")
        assert len(trials) == protocol["pairs"]
        for arm, digest in spec["elf_sha256"].items():
            assert sha(case / arm) == digest
            assert report[name][arm]["median_net_cpu_ns"] == median(
                trial["rows"][arm][str(spec["n"])]["cpu_ns"] - trial["rows"][arm]["0"]["cpu_ns"]
                for trial in trials)
            assert report[name][arm]["median_rss_kib"] == median(trial["rss"][arm]["peak_rss_kib"] for trial in trials)
    return report


def verify_relative(root):
    protocol_file = root / "protocol.json"
    protocol = read(protocol_file)
    report_dir = root / "shard-0-of-1"
    report = read(report_dir / "results.json")
    assert report["protocol_sha256"] == sha(protocol_file)
    assert set(report["planned"]) == protocol["cases"].keys()
    assert report["cases"].keys() <= protocol["cases"].keys()
    for name, row in report["cases"].items():
        sample = report_dir / name / "samples.json"
        assert sha(sample) == row["samples_sha256"]
        spec, raw = protocol["cases"][name], read(sample)
        env = environment_ok(row["before"], row["after"], protocol["cpu"])
        if "cpu" in row:
            assert len(raw["cpu"]) == spec["pairs"]
            count = str(spec["input"])
            net = [{arm: [group[arm][count]["cpu_ns"] - group[arm]["0"]["cpu_ns"] for group in pair]
                    for arm in ("baseline", "candidate")} for pair in raw["cpu"]]
            minimum = min(sum(arm) if spec["whole_group_floor"] else min(arm)
                          for pair in net for arm in pair.values())
            result = decision([sum(x["candidate"]) / sum(x["baseline"]) for x in net], 1.05, False)
            if not env or minimum < spec["floor"]:
                result["verdict"] = "MEASUREMENT_UNRESOLVED"
            assert row["minimum_ns"] == minimum and row["cpu"] == result
        if "rss" in row:
            assert len(raw["rss"]) == min(spec["pairs"], 15)
            result = decision([pair["candidate"]["peak_rss_kib"] / pair["baseline"]["peak_rss_kib"]
                               for pair in raw["rss"]], 1.10, False)
            if not env:
                result["verdict"] = "MEASUREMENT_UNRESOLVED"
            assert row["rss"] == result
    return report, protocol


def verify_critical(root):
    protocol_file = root / "protocol.json"
    protocol = read(protocol_file)
    report = read(root / "results.json")
    assert report["protocol_sha256"] == sha(protocol_file)
    for name, row in report["cases"].items():
        spec = protocol["cases"][name]
        raw = root / f"{name}.jsonl"
        assert sha(raw) == row["sha256"]
        with raw.open(encoding="utf-8") as stream:
            pairs = []
            for line in stream:
                trial = json.loads(line)
                totals = dict.fromkeys(spec["elfs"], 0)
                seen = {}
                assert len(trial["runs"]) == 2 * spec["groups"] * len(totals)
                for run in trial["runs"]:
                    assert run["status"] == 0
                    signal = run["input"]
                    assert seen.setdefault(signal, run["output_sha256"]) == run["output_sha256"]
                    totals[run["arm"]] += run["cpu_ns"] if signal else -run["cpu_ns"]
                assert totals == trial["net_cpu_ns"]
                pairs.append(totals)
        assert len(pairs) == protocol["pairs_per_phase"]
        minimum = min(min(x.values()) for x in pairs)
        assert row["minimum_net_ns"] == minimum
        assert row["environment_ok"] == environment_ok(row["before"], row["after"], protocol["cpu"])
        for arm in ("practical", "same_c_storage"):
            result = decision([x[arm] / x["native"] for x in pairs], .90, True) if minimum > 0 else {}
            if not row["environment_ok"] or minimum < protocol["floor_ns_per_arm"]:
                result["verdict"] = "MEASUREMENT_UNRESOLVED"
            assert row["cpu"][arm] == result
    return report


def verify_relative_confirmation(root, protocol, report, evidence):
    assert report["protocol_sha256"] == sha(root / "protocol.json")
    assert report["cases"] == evidence
    for name, row in report["cases"].items():
        spec = protocol["cases"][name]
        summary = {"verdict": "MEASUREMENT_UNRESOLVED"}
        for stage in ("aa", "ab"):
            if stage not in row:
                continue
            measurement = row[stage]
            raw = root / name / (stage + ".jsonl")
            assert sha(raw) == measurement["sha256"]
            totals = []
            with raw.open(encoding="utf-8") as stream:
                for line in stream:
                    trial = json.loads(line)
                    net = dict.fromkeys(("baseline", "candidate"), 0)
                    assert len(trial["runs"]) == spec["groups"] * 4
                    outputs = {}
                    for run in trial["runs"]:
                        assert run["status"] == 0
                        signal = run["input"]
                        assert signal in (0, spec["input"])
                        assert outputs.setdefault(signal, run["output_sha256"]) == run["output_sha256"]
                        net[run["arm"]] += run["cpu_ns"] if signal else -run["cpu_ns"]
                    assert net == trial["net_cpu_ns"]
                    totals.append(net)
            assert len(totals) == protocol["pairs_per_phase"]
            minimum = min(min(pair.values()) for pair in totals)
            env = environment_ok(measurement["before"], measurement["after"], protocol["cpu"])
            assert minimum == measurement["minimum_net_ns"] and env == measurement["environment_ok"]
            result = decision([pair["candidate"] / pair["baseline"] for pair in totals], 1.05, False) if minimum > 0 else {}
            if not env or minimum < protocol["floor_ns_per_arm"] or (
                stage == "aa" and result.get("ci95", [0])[0] < protocol["aa_floor"]
            ):
                result["verdict"] = "MEASUREMENT_UNRESOLVED"
            assert measurement["cpu"]["candidate"] == result
            if stage == "aa":
                assert ("ab" in row) == (result["verdict"] == "PASS")
            else:
                summary = result
        assert row["verdict"] == summary["verdict"]


def verify_new_rss(root, suite, source, evidence):
    protocol = read(root / "protocol.json")
    report = read(root / "results.json")
    assert protocol["runner_sha256"] == sha(source / "measure_v170_record_rss.py")
    assert protocol["suite_sha256"] == sha(suite / "built.json")
    assert protocol["pairs"] == 15 and protocol["rss_ci_upper_limit"] == 1.20
    assert report["protocol_sha256"] == sha(root / "protocol.json") and report["cases"] == evidence
    for name, row in report["cases"].items():
        raw = root / (name + ".json")
        assert sha(raw) == row["raw_sha256"]
        trials = read(raw)
        assert len(trials) == protocol["pairs"]
        for arm in ("practical", "same_c_storage"):
            assert all(len({v["output"] for v in trial.values()}) == 1 for trial in trials)
            stats = decision([trial["native"]["peak_rss_kib"] / trial[arm]["peak_rss_kib"]
                              for trial in trials], protocol["rss_ci_upper_limit"], False)
            if not environment_ok(row["before"], row["after"], protocol["cpu"]):
                stats["verdict"] = "MEASUREMENT_UNRESOLVED"
            assert stats == row["rss"][arm]


def verify_lookup_study(root, prior_built_path):
    protocol = read(root / "protocol.json")
    report = read(root / "results.json")
    prior = read(prior_built_path)
    assert protocol["suite_sha256"] == sha(prior_built_path)
    assert report["protocol_sha256"] == sha(root / "protocol.json")
    assert sha(root / "profile") == protocol["profile_sha256"]
    for name, digest in protocol["variants"].items():
        assert sha(root / f"{name}.o") == digest
    phases = {}
    for line in (root / "phase-samples.txt").read_text(encoding="utf-8").splitlines():
        _, name, time, _ = line.split()
        phases.setdefault(name, []).append(int(time))
    assert len(phases) == 7 and all(len(values) == 9 for values in phases.values())
    assert report["phase_median_ns"] == {name: median(times) for name, times in phases.items()}
    for name, row in report["cases"].items():
        spec = protocol["cases"][name]
        n = str(spec["input"])
        folder = root / name
        raw = folder / "samples.json"
        assert sha(raw) == row["raw_sha256"]
        for arm, digest in spec["arms"].items():
            assert sha(folder / arm) == digest
            if arm in ("native", "practical"):
                assert prior["cases"][name]["elfs"][arm] == digest
        trials = read(raw)
        assert len(trials) == protocol["pairs"]
        nets = [{arm: trial["runs"][arm][n]["cpu_ns"] - trial["runs"][arm]["0"]["cpu_ns"]
                 for arm in spec["arms"]} for trial in trials]
        assert row["median_cpu_ns"] == {arm: median(trial[arm] for trial in nets) for arm in spec["arms"]}
        assert row["native_time_ratio"] == {
            arm: decision([trial[arm] / trial["native"] for trial in nets], 1, False)
            for arm in protocol["variants"]
        }
        assert row["practical_efficiency"] == {
            arm: decision([trial["practical"] / trial[arm] for trial in nets], .90, True)
            for arm in ("native", *protocol["variants"])
        }


def control_hashes(path):
    controls = {}
    with tarfile.open(path, "r|xz") as archive:
        for member in archive:
            assert member.isfile() and member.name not in controls
            with archive.extractfile(member) as stream:
                controls[member.name] = hashlib.file_digest(stream, "sha256").hexdigest()
    assert len(controls) == 56
    return controls


def main():
    root = Path(__file__).resolve().parent
    manifest = {}
    for line in (root / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        digest, name = line.split("  ", 1)
        assert name not in manifest
        manifest[name] = digest
    actual = {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_file()}
    assert actual - {"SHA256SUMS"} == manifest.keys()
    for name, expected in manifest.items():
        assert sha(root / name) == expected, name
    evidence = read(root / "stabilization-evidence.json")
    suite = root / "new"
    built = read(suite / "built.json")
    assert sha(root / "candidate/pyrustc-native") == built["compiler_sha256"] == evidence["candidate_sha256"]
    assert sha(root / "candidate/peak-rss") == built["rss_probe_sha256"]
    sources = root / "source/native/tests"
    assert sha(sources / "benchmark_record_dict_release.py") == built["runner_sha256"]
    assert sha(sources / "record_dict_control.rs") == built["control_sha256"]
    baseline = read(root / "approved/pyrustc-native-baseline.json")
    assert baseline["release"] == "V169" and baseline["candidate"] == "r15"
    audit = read(root / "approved/elf-audit.json")
    assert audit["baseline_compiler_sha256"] == baseline["compiler_sha256"]
    assert audit["baseline_archive_sha256"] == baseline["archive_sha256"]
    assert audit["candidate_sha256"] == evidence["candidate_sha256"]
    assert sum(len(audit[group]) for group in ("older", "v169")) == 123
    for group in ("older", "v169"):
        for case, row in audit[group].items():
            assert row["approved_sha256"] == row["candidate_sha256"] and row["identical"]
            assert sha(root / "approved/elfs" / group / case) == row["approved_sha256"]
    controls = control_hashes(root / "new/rust-controls.tar.xz")
    for name, spec in built["cases"].items():
        assert sha(suite / name / "source.py") == spec["source_sha256"]
        assert sha(suite / name / "control.rs") == spec["control_sha256"]
        assert sha(suite / name / "native") == spec["elfs"]["native"]
        for arm in ("practical", "same_c_storage"):
            assert controls[f"{name}/{arm}"] == spec["elfs"][arm]
    pilot = verify_pilot(root / "4-ownership-pilot")
    exploration = verify_exploration(suite / "exploratory", suite / "built.json")
    relative, protocol = verify_relative(root / "relative")
    relative_audit = audit
    if protocol["compiler_sha256"] != audit["candidate_sha256"]:
        relative_audit = read(root / "approved/r3-elf-audit.json")
        assert all(relative_audit[group] == audit[group] for group in ("older", "v169"))
        assert all(relative_audit[field] == audit[field] for field in
                   ("baseline_compiler_sha256", "baseline_archive_sha256"))
    assert protocol["compiler_sha256"] == relative_audit["candidate_sha256"]
    assert protocol["runner_sha256"] == sha(sources / "measure_v170_relative.py")
    assert protocol["counts"] == {"cpu": 115, "rss": 116}
    approved_digests = {row["approved_sha256"] for group in ("older", "v169") for row in audit[group].values()}
    assert all(spec["elf"]["approved_sha256"] == spec["elf"]["candidate_sha256"]
               and spec["elf"]["approved_sha256"] in approved_digests
               for spec in protocol["cases"].values())
    confirmation = read(root / "relative-confirm/protocol.json")
    assert confirmation["runner_sha256"] == sha(sources / "confirm_v170_relative.py")
    assert confirmation["original_protocol_sha256"] == sha(root / "relative/protocol.json")
    assert confirmation["initial_reports"]["shard-0-of-1"] == sha(root / "relative/shard-0-of-1/results.json")
    assert confirmation["cases"].keys() == {
        name for name, row in relative["cases"].items()
        if row.get("cpu", {}).get("verdict", "PASS") != "PASS" and row["baseline_invocation_median_ns"] > 0
    }
    if evidence["relative"]["confirmations"]:
        verify_relative_confirmation(root / "relative-confirm", confirmation,
                                     read(root / "relative-confirm/results.json"), evidence["relative"]["confirmations"])
    if evidence["new_rss"]:
        verify_new_rss(root / "new-rss", suite, sources, evidence["new_rss"])
    assert exploration["cases"] == evidence["exploratory_new"]
    assert relative["cases"] == evidence["relative"]["cases"]
    assert pilot == evidence["ownership_pilot"]
    contract = read(root / "tests/contracts/contracts.json")
    assert contract["compiler_sha256"] == evidence["candidate_sha256"] and contract["sanitizer"]
    assert len(contract["passed"]) == evidence["safety"]["differential_sanitized_executions"]
    assert all((root / "tests/contracts" / name).is_file() for name in contract["passed"])
    trace = root / "tests/lookup-trace"
    traces = read(trace / "results.json")
    assert traces == evidence["lookup_key_trace"] and traces["suite_sha256"] == sha(suite / "built.json")
    for name, row in traces["cases"].items():
        assert sha(trace / name) == row["instrumented_sha256"]
        assert sha(suite / name / "native") == row["original_sha256"]
        assert sha(suite / name / "native.o") == row["original_llvm_object_sha256"]
        assert row["difference"] == {key: after - row["inputs"]["0"][key]
                                     for key, after in row["inputs"]["4096"].items()}
    if evidence["critical_cpu"]:
        critical = root / "critical"
        critical_plan = read(critical / "protocol.json")
        assert critical_plan["runner_sha256"] == sha(sources / "confirm_v170_record_dict.py")
        assert critical_plan["built_sha256"] == sha(suite / "built.json")
        assert all(spec["elfs"] == built["cases"][name]["elfs"] and spec["input"] == built["cases"][name]["input"]
                   for name, spec in critical_plan["cases"].items())
        assert verify_critical(critical)["cases"] == evidence["critical_cpu"]
        remaining = root / "remaining-cpu"
        if remaining.exists():
            remaining_plan = read(remaining / "protocol.json")
            assert remaining_plan["runner_sha256"] == sha(sources / "confirm_v170_record_dict.py")
            assert remaining_plan["built_sha256"] == critical_plan["built_sha256"]
            assert set(remaining_plan["cases"]).isdisjoint(critical_plan["cases"])
            assert remaining_plan["cases"].keys() | critical_plan["cases"].keys() == built["cases"].keys()
            if evidence["remaining_cpu"]:
                assert verify_critical(remaining)["cases"] == evidence["remaining_cpu"]
        shards = root / "remaining-cpu-shards"
        if shards.exists():
            assert not remaining.exists()
            plan = read(shards / "plan.json")
            assert plan["compiler_sha256"] == evidence["candidate_sha256"]
            assert plan["built_sha256"] == critical_plan["built_sha256"]
            assert plan["focused_protocol_sha256"] == sha(critical / "protocol.json")
            assert plan["runner_sha256"] == critical_plan["runner_sha256"]
            scheduled = set(critical_plan["cases"])
            measured = {}
            for cpu, names in plan["shards"].items():
                assert len(names) == len(set(names)) and scheduled.isdisjoint(names)
                scheduled.update(names)
                worker = shards / f"cpu-{cpu}"
                worker_plan = read(worker / "protocol.json")
                assert worker_plan["cpu"] == int(cpu) and list(worker_plan["cases"]) == names
                for field in ("compiler_sha256", "built_sha256", "runner_sha256", "pairs_per_phase",
                              "floor_ns_per_arm", "target_ns_per_arm"):
                    assert worker_plan[field] == plan[field] == critical_plan[field]
                for name, claim in worker_plan["cases"].items():
                    assert all(claim[field] == built["cases"][name][field] for field in built["cases"][name])
                if (worker / "results.json").exists():
                    measured.update(verify_critical(worker)["cases"])
            assert scheduled == built["cases"].keys() and measured == evidence["remaining_cpu"]
    if "confirmed_gates" in evidence:
        assert evidence["confirmed_gates"] == confirmed_gates(
            built, evidence["critical_cpu"], evidence["remaining_cpu"], relative["cases"],
            evidence["relative"]["confirmations"],
        )
    for name, row in evidence.get("lifetime_traces", {}).items():
        case = root / "lifetime-traces" / name
        assert read(case / "results.json") == row
        result = evidence["remaining_cpu"][name]
        assert result["sha256"] == row["confirmed_cpu_raw_sha256"]
        assert any(arm["verdict"] == "PERFORMANCE_FAIL" for arm in result["cpu"].values())
        assert sha(suite / name / "native") == row["original_elf_sha256"]
        object_name = "error.o" if name.endswith("-missing") else "native.o"
        assert sha(suite / name / object_name) == row["generated_object_sha256"]
        runtime = "strdict_support.c" if name.startswith("str-") else "dict_support.c"
        assert sha(root / "source/native/src/backend" / runtime) == row["runtime_source_sha256"]
        assert sha(case / "instrumented") == row["instrumented_elf_sha256"]
        assert row["inputs"].keys() == {"0", "10000"}
    frozen = root / "source/product-sha256.json"
    if frozen.exists():
        source = root / "source/native/src"
        source_manifest = read(frozen)
        assert source_manifest["compiler_sha256"] == evidence["candidate_sha256"]
        assert source_manifest["files"] == {
            file.relative_to(source).as_posix(): sha(file)
            for file in source.rglob("*") if file.is_file()
        }
    for claim in root.glob("lifetime-batched-*/results.json"):
        fixture = claim.parent
        phases = read(claim)
        name = phases["name"]
        assert name in ("str-retained-return", "str-missing", "int-missing", "str-delete-reinsert")
        assert evidence["remaining_cpu"][name]["sha256"] == phases["confirmed_cpu_raw_sha256"]
        assert sha(suite / name / "native") == phases["original_elf_sha256"]
        runtime = {"str-retained-return": "native.strrecord_dict.o", "str-missing": "diagnostic.strrecord_dict.o",
                   "int-missing": "diagnostic.record_dict.o", "str-delete-reinsert": "native.strrecord_dict.o"}[name]
        assert sha(suite / name / runtime) == phases["runtime_object_sha256"]
        auxiliary = phases.get("auxiliary_objects", {})
        expected_auxiliary = {"native.ref_list.o", "native.list.o", "native.string.o"}
        assert auxiliary.keys() == (expected_auxiliary if name == "str-delete-reinsert" else set())
        assert all(sha(suite / name / member) == digest for member, digest in auxiliary.items())
        assert sha(fixture / "batched-lifecycle") == phases["elf_sha256"]
        raw = fixture / "batched-lifecycle-samples.txt"
        assert sha(raw) == phases["samples_sha256"]
        grouped = {}
        checksums = set()
        for line in raw.read_text(encoding="utf-8").splitlines():
            _, phase, duration, checksum = line.split()
            grouped.setdefault(phase, []).append(int(duration))
            checksums.add(int(checksum))
        expected_phases = 9 if name == "str-retained-return" else 5
        assert len(checksums) == 1 and len(grouped) == expected_phases and all(len(times) == 9 for times in grouped.values())
        assert {phase: median(times) for phase, times in grouped.items()} == phases["phase_median_ns"]
    paths = root / "tests/path-validation"
    if paths.exists():
        probes = read(paths / "results.json")
        assert probes["compiler_sha256"] == evidence["candidate_sha256"]
        for name, row in probes["tls"].items():
            assert sha(paths / name) == row["elf_sha256"]
        assert sha(paths / "missing-no-allocation") == probes["missing_key"]["instrumented_sha256"]
        storage = root / "tests/record-storage-trace"
        if storage.exists():
            report = read(storage / "results.json")
            assert report["suite_sha256"] == sha(suite / "built.json")
            for name, row in report["cases"].items():
                assert sha(storage / name) == row["instrumented_sha256"]
                assert sha(suite / name / "native.o") == row["generated_object_sha256"]
                assert row["difference"] == {key: after - row["inputs"]["0"][key]
                                             for key, after in row["inputs"]["10000"].items()}
    oracle = root / "cpython314"
    if oracle.exists():
        raw = read(oracle / "cpython314-reference.json")
        expected = read(oracle / "cpython314-linux-expected.json")
        earlier = read(oracle / "r4-contracts.json")
        assert raw["python"] == expected["python"] == earlier["python"] == contract["python"] == "Python 3.14.8"
        assert raw["source_sha256"] == expected["source_sha256"]
        assert raw["oracle_sha256"] == expected["oracle_sha256"]
        assert expected["programs"] == {name: [status, text.replace("\r\n", "\n")]
                                        for name, (status, text) in raw["programs"].items()}
        for name, digest in expected["source_sha256"].items():
            assert sha(root / "tests/contracts" / f"{name}.py") == digest
        r4 = root / "r4-cpu"
        r4_built = read(r4 / "built.json")
        assert earlier["compiler_sha256"] == r4_built["compiler_sha256"]
        prior_controls = control_hashes(r4 / "rust-controls.tar.xz")
        for name, spec in r4_built["cases"].items():
            assert sha(r4 / "elfs" / name) == spec["elfs"]["native"]
            for arm in ("practical", "same_c_storage"):
                assert prior_controls[f"{name}/{arm}"] == spec["elfs"][arm]
        for prior_case in ("critical-confirm", "remaining-cpu"):
            folder = r4 / prior_case
            plan = read(folder / "protocol.json")
            assert plan["built_sha256"] == sha(r4 / "built.json")
            for name, claim in plan["cases"].items():
                assert claim["elfs"] == r4_built["cases"][name]["elfs"]
            if (folder / "results.json").exists():
                verify_critical(folder)
        verify_lookup_study(root / "lookup-cost-study", r4 / "built.json")
    print(f"{len(manifest)} files verified; 123 baseline and 84 new ELFs verified")
    print(f"Recalculated {len(pilot)} pilot, {len(exploration['cases'])} exploratory, "
          f"{len(relative['cases'])} relative and {len(evidence['critical_cpu'])} focused CPU cases")
    if evidence["new_rss"]:
        print(f"Recalculated {len(evidence['new_rss']) * 2} new RSS comparisons "
              f"and {len(evidence['relative']['confirmations'])} relative CPU confirmations")
    if evidence["remaining_cpu"]:
        print(f"Recalculated {len(evidence['remaining_cpu'])} additional candidate CPU cases")


if __name__ == "__main__":
    main()
