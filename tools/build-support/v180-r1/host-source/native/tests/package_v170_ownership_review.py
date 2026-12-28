"""Package a portable V170 stabilization review and its original samples."""
import argparse
import json
from pathlib import Path
import shutil
import tarfile
import zipfile

from verify_v170_ownership_review import confirmed_gates, read, sha


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def copy(source, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, dest)


def copy_tree(source, dest, include):
    for path in sorted(source.rglob("*")):
        if path.is_file() and include(path):
            copy(path, dest / path.relative_to(source))


def controls_tar(suite, output):
    cases = read(suite / "built.json")["cases"]
    with tarfile.open(output, "x:xz", preset=5) as archive:
        for arm in ("practical", "same_c_storage"):
            for name, spec in cases.items():
                path = suite / name / arm
                assert sha(path) == spec["elfs"][arm]
                info = archive.gettarinfo(str(path), arcname=f"{name}/{arm}")
                info.mode, info.mtime, info.uid, info.gid = 0o755, 0, 0, 0
                info.uname = info.gname = ""
                with path.open("rb") as stream:
                    archive.addfile(info, stream)


def label(row):
    return {key: row.get(key, 0) for key in ("PASS", "MEASUREMENT_UNRESOLVED", "PERFORMANCE_FAIL")}


def package(root, stage, staging, output, controls):
    suite = stage / "suite"
    built = read(suite / "built.json")
    assert len(built["cases"]) == 28 and built["compiler_sha256"] == sha(stage / "pyrustc-native")
    staging.mkdir()
    for name in ("pyrustc-native",):
        copy(stage / name, staging / "candidate" / name)
    copy(root / "target/native-v160/stabilized-bench/peak-rss", staging / "candidate/peak-rss")
    copy(root / "dist/pyrustc-native-baseline.json", staging / "approved/pyrustc-native-baseline.json")
    copy(stage / "elf-audit/elf-audit.json", staging / "approved/elf-audit.json")
    copy(stage / "v168/elf-audit.json", staging / "approved/inherited-elf-audit.json")
    audit = read(stage / "elf-audit/elf-audit.json")
    inherited = read(stage / "v168/elf-audit.json")
    for name, row in inherited["cases"].items():
        path = stage / "v168" / Path(row["candidate"]).relative_to("/src/" + stage.relative_to(root).as_posix() + "/v168")
        assert sha(path) == audit["older"][name]["approved_sha256"]
        copy(path, staging / "approved/elfs/older" / name)
    for name, row in audit["v169"].items():
        path = stage / "elf-audit" / name / "native"
        assert sha(path) == row["approved_sha256"]
        copy(path, staging / "approved/elfs/v169" / name)

    copy(suite / "built.json", staging / "new/built.json")
    for name in built["cases"]:
        directory = suite / name
        for file in directory.iterdir():
            if file.is_file() and (file.suffix in (".py", ".rs", ".hir", ".mir", ".ll", ".s", ".map", ".json")
                                   or file.name in ("native", "diagnostic", "native.o", "error.o", "driver.c",
                                                    "diagnostic.txt", "native.strrecord_dict.o", "native.ref_list.o",
                                                    "native.list.o", "native.string.o",
                                                    "diagnostic.strrecord_dict.o", "diagnostic.record_dict.o")):
                copy(file, staging / "new" / name / file.name)
    for name in ("Cargo.toml", "Cargo.lock", "artifacts.jsonl"):
        copy(suite / "cargo" / name, staging / "new/cargo" / name)
    copy_tree(suite / "exploratory", staging / "new/exploratory", lambda _: True)
    copy(controls, staging / "new/rust-controls.tar.xz")
    previous = stage.parent / "r2"
    copy_tree(previous / "ownership-paired", staging / "4-ownership-pilot",
              lambda path: path.suffix in (".json", ".ll", ".mir", ".hir", ".s", ".py")
              or path.name in ("initial_shared", "candidate"))
    copy(previous / "screen.log", staging / "previous-exploration/screen.log")
    copy_tree(previous / "suite/exploratory", staging / "previous-exploration/partial", lambda _: True)
    copy(previous / "suite/built.json", staging / "previous-exploration/built.json")

    for name in ("unit.log", "build.log", "suite-build.log", "contracts.log", "audit.log", "bridge.log",
                 "screen.log", "storage-verified.log", "linkage.log"):
        copy(stage / name, staging / "tests" / name)
    copy_tree(stage / "contracts", staging / "tests/contracts",
              lambda path: path.suffix in (".json", ".py", ".asan") or path.suffix == "")
    copy_tree(stage / "storage", staging / "tests/storage", lambda _: True)
    for name in ("bridge", "bridge.ll", "bridge.s"):
        copy(stage / "bridge" / name, staging / "tests/bridge" / name)
    copy_tree(stage / "lookup-trace", staging / "tests/lookup-trace", lambda _: True)
    readonly_lookup = stage.name == "r5"
    followup = stage.name in ("r4", "r5")
    relative_stage = stage.parent / "r3" if followup else stage
    if followup:
        traces = ("path-validation", "lookup-allocation-trace", "r3-allocation-trace", "record-storage-trace")
        if readonly_lookup:
            traces = ("path-validation",)
        for name in traces:
            copy_tree(stage / name, staging / "tests" / name, lambda _: True)
        prior = read(relative_stage / "elf-audit/elf-audit.json")
        for group in ("older", "v169"):
            assert prior[group] == audit[group]
        copy(relative_stage / "elf-audit/elf-audit.json", staging / "approved/r3-elf-audit.json")
    if readonly_lookup:
        prior_stage = stage.parent / "r4"
        for name in ("cpython314-reference.json", "cpython314-linux-expected.json", "contracts-314-confirmed.log"):
            copy(prior_stage / name, staging / "cpython314" / name)
        copy(prior_stage / "contracts-314-confirmed/contracts.json", staging / "cpython314/r4-contracts.json")
        copy(prior_stage / "suite/built.json", staging / "r4-cpu/built.json")
        copy(prior_stage / "rust-controls.tar.xz", staging / "r4-cpu/rust-controls.tar.xz")
        prior_cases = read(staging / "r4-cpu/built.json")["cases"]
        for name in prior_cases:
            copy(prior_stage / "suite" / name / "native", staging / "r4-cpu/elfs" / name)
        for name in ("critical-confirm", "remaining-cpu"):
            old = prior_stage / name
            dest = staging / "r4-cpu" / name
            copy(old / "protocol.json", dest / "protocol.json")
            if (old / "results.json").exists():
                copy(old / "results.json", dest / "results.json")
                for case, row in read(dest / "results.json")["cases"].items():
                    sample = dest / f"{case}.jsonl"
                    copy(old / sample.name, sample)
                    assert sha(sample) == row["sha256"]
        copy_tree(prior_stage / "lookup-cost-study-built", staging / "lookup-cost-study", lambda _: True)
    copy_tree(root / "docs/architecture-design-v170", staging / "documents", lambda path: path.suffix == ".md")
    frozen_source = stage / "frozen-product-source"
    if frozen_source.is_dir():
        manifest = read(frozen_source / "manifest.json")
        assert manifest["compiler_sha256"] == built["compiler_sha256"]
        source = frozen_source / "native/src"
        assert manifest["files"] == {
            path.relative_to(source).as_posix(): sha(path)
            for path in source.rglob("*") if path.is_file()
        }
        copy(frozen_source / "manifest.json", staging / "source/product-sha256.json")
    else:
        source = root / "native/src"
    copy_tree(source, staging / "source/native/src", lambda _: True)
    for name in ("Cargo.toml", "Cargo.lock", "native/Cargo.toml", "native/Cargo.lock", "native/build.rs"):
        copy(root / name, staging / "source" / name)
    for name in (
        "benchmark.py", "benchmark_strdict.py", "benchmark_record_dict_release.py", "benchmark_record_dict_ownership.py",
        "record_dict_control.rs", "record_dict_contracts.py", "record_dict_storage.c", "record_list_contracts.py",
        "measure_v170_relative.py", "measure_v169_relative.py", "measure_v168_missing.py",
        "measure_v167_resolution.py", "measure_v166_relative.py", "regress_v164.py",
        "confirm_v169_r12.py", "confirm_v170_relative.py", "confirm_v170_record_dict.py", "trace_v170_lookup_keys.py",
        "verify_v170_stability_paths.py", "trace_v170_record_storage.py", "measure_v170_record_rss.py",
    ):
        copy(root / "native/tests" / name, staging / "source/native/tests" / name)
    if readonly_lookup:
        for name in ("profile_v170_random_lookup.py", "profile_v170_random_lookup.c", "v170_lookup_variants.inc",
                     "v170_lifetime_trace.c", "trace_v170_confirmed_lifetimes.py",
                     "profile_v170_retained_lifecycle.c", "profile_v170_missing_table.c", "profile_v170_reinsert.c"):
            copy(root / "native/tests/experiments" / name, staging / "source/native/tests/experiments" / name)

    relative = relative_stage / "relative"
    report_dir = relative / "shard-0-of-1"
    rel_target = staging / "relative/shard-0-of-1"
    copy(relative / "protocol.json", staging / "relative/protocol.json")
    copy(report_dir / "results.json", rel_target / "results.json")
    report = read(rel_target / "results.json")
    for name, row in report["cases"].items():
        dest = rel_target / name / "samples.json"
        copy(report_dir / name / "samples.json", dest)
        assert sha(dest) == row["samples_sha256"]
    confirmation = relative_stage / "relative-confirm"
    copy(confirmation / "protocol.json", staging / "relative-confirm/protocol.json")
    confirmation_rows = {}
    if (confirmation / "results.json").exists():
        move_completed(confirmation, staging / "relative-confirm", ("aa", "ab"))
        confirmation_rows = read(staging / "relative-confirm/results.json")["cases"]
    cpu = {"PASS": 0, "MEASUREMENT_UNRESOLVED": 0, "PERFORMANCE_FAIL": 0}
    rss = cpu.copy()
    for row in report["cases"].values():
        for metric, summary in (("cpu", cpu), ("rss", rss)):
            if metric in row:
                summary[row[metric]["verdict"]] += 1

    critical = {}
    critical_run = stage / "critical-confirm"
    if (critical_run / "results.json").exists():
        critical = read(critical_run / "results.json")
        critical_target = staging / "critical"
        copy(critical_run / "protocol.json", critical_target / "protocol.json")
        copy(critical_run / "results.json", critical_target / "results.json")
        for name, row in critical["cases"].items():
            dest = critical_target / f"{name}.jsonl"
            copy(critical_run / f"{name}.jsonl", dest)
            assert sha(dest) == row["sha256"]
    remaining = {}
    pending_cpu = stage / "remaining-cpu"
    shards = stage / "remaining-cpu-shards"
    if (shards / "plan.json").exists():
        dest = staging / shards.name
        copy(shards / "plan.json", dest / "plan.json")
        for core in read(dest / "plan.json")["shards"]:
            worker = f"cpu-{core}"
            completed = snapshot_cpu(shards / worker, dest / worker)
            assert remaining.keys().isdisjoint(completed)
            remaining.update(completed)
    elif (pending_cpu / "protocol.json").exists():
        dest = staging / "remaining-cpu"
        remaining = snapshot_cpu(pending_cpu, dest)
    lifetime_traces = {}
    for claim in sorted((stage / "lifetime-traces").glob("*/results.json")):
        name = claim.parent.name
        row = read(claim)
        assert row["confirmed_cpu_raw_sha256"] == remaining[name]["sha256"]
        assert any(arm["verdict"] == "PERFORMANCE_FAIL" for arm in remaining[name]["cpu"].values())
        dest = staging / "lifetime-traces" / name
        copy_tree(claim.parent, dest, lambda path: path.suffix != ".o")
        lifetime_traces[name] = row
    for claim in sorted(stage.glob("lifetime-batched-*/results.json")):
        row = read(claim)
        assert row["confirmed_cpu_raw_sha256"] == remaining[row["name"]]["sha256"]
        copy_tree(claim.parent, staging / claim.parent.name, lambda _: True)

    explore = read(suite / "exploratory/results.json")["cases"]
    trace = read(stage / "lookup-trace/results.json")
    new_rss = {}
    if (stage / "new-rss/results.json").exists():
        copy(stage / "new-rss/protocol.json", staging / "new-rss/protocol.json")
        copy(stage / "new-rss/results.json", staging / "new-rss/results.json")
        new_rss = read(staging / "new-rss/results.json")["cases"]
        for name, row in new_rss.items():
            sample = staging / "new-rss" / f"{name}.json"
            copy(stage / "new-rss" / f"{name}.json", sample)
            assert sha(sample) == row["raw_sha256"]
    safety = read(stage / "contracts/contracts.json")
    unit_log = (stage / "unit.log").read_text(encoding="utf-8")
    unit_count = next(int(line.split()[3]) for line in unit_log.splitlines() if line.startswith("test result: ok."))
    focused = critical.get("cases", {})
    new_cpu = focused | remaining
    gates = confirmed_gates(built, focused, remaining, report["cases"], confirmation_rows)
    evidence = {
        "classification": "V170 stabilization snapshot; no release approval requested",
        "candidate": stage.name, "candidate_sha256": built["compiler_sha256"], "official_baseline": "V169 r15",
        "ownership_pilot": read(previous / "ownership-paired/results.json"),
        "exploratory_new": explore, "critical_cpu": critical.get("cases", {}), "lookup_key_trace": trace,
        "relative": {"planned": {"cpu": 115, "rss": 116}, "cases": report["cases"],
                     "cpu": label(cpu), "rss": label(rss), "identical_elfs": 123,
                     "confirmations": confirmation_rows},
        "new_rss": new_rss, "remaining_cpu": remaining, "lifetime_traces": lifetime_traces,
        "confirmed_gates": gates,
        "safety": {"unit_mir": unit_count, "differential_sanitized_executions": len(safety["passed"]),
                   "diagnostics": len(safety["diagnostics"]),
                   "storage_sanitized_failure_injection_variants": 3, "v159_bridge_i64": 4},
    }
    save(staging / "stabilization-evidence.json", evidence)
    save(staging / "release-evidence.json", evidence)
    doc_name = {"r4": "04-lookup-stabilization.md", "r5": "05-readonly-lookup-stabilization.md"}.get(
        stage.name, "03-ownership-stabilization.md")
    if shards.exists() and (staging / "documents/06-r5-confirmation.md").exists():
        doc_name = "06-r5-confirmation.md"
    docs = (staging / "documents" / doc_name).read_text(encoding="utf-8")
    lines = [
        docs, "", "## 원자료 위치", "",
        "- 설계·계획·검증 보고서 `documents/`",
        "- 개별 판정과 원표본 `stabilization-evidence.json`, `new/exploratory/`, `relative/`, `critical/`",
        "- 생성 코드와 체크섬 `new/`, `approved/elf-audit.json`, `SHA256SUMS`",
        "- 실패 주입·sanitizer·브리지 `tests/`",
        "- ZIP을 풀고 Python 3.11 이상에서 `python verify-review.py`로 재계산",
        "", "## 신규 28종 예비 개별 결과", "",
        "값은 5쌍 중앙값이며 CPU·RSS 정량 게이트 판정에 합산하지 않는다.", "",
        "| 워크로드 | 실용 Rust CPU | 동일 C CPU | 실용 Rust RSS | 동일 C RSS |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for name, row in explore.items():
        results = [row[arm][metric] for metric in ("median_cpu_efficiency", "median_rss_ratio")
                   for arm in ("practical", "same_c_storage")]
        pct = " | ".join(f"{value:.2%}" if value is not None else "미확정" for value in results)
        lines.append(f"| {name} | {pct} |")
    lines.extend(("", "## 상대 회귀 스냅샷", "",
                  f"- CPU 115건 중 {sum(cpu.values())}건 측정, 통과 {cpu['PASS']}건",
                  f"- RSS 116건 중 {sum(rss.values())}건 측정, 통과 {rss['PASS']}건"))
    for metric in ("practical", "same_c_storage"):
        passed = sum(row["rss"][metric]["verdict"] == "PASS" for row in new_rss.values())
        lines.append(f"- 신규 RSS {metric} {len(new_rss)}/28건 측정, 통과 {passed}건")
    confirmed = sum(row["verdict"] == "PASS" for row in confirmation_rows.values())
    lines.append(f"- CPU 미확정 확인 {len(confirmation_rows)}/42건 완료, A/B 통과 {confirmed}건")
    lines.append(f"- 신규 CPU {len(new_cpu)}/28건 확인, 실용 Rust {gates['new_cpu']['practical']['PASS']}건 통과, "
                 f"동일 C 저장소 Rust {gates['new_cpu']['same_c_storage']['PASS']}건 통과")
    lines.append(f"- V169 상대 CPU 최초 판정과 확인을 연결한 결과 {gates['relative_cpu']['PASS']}/115건 통과")
    for name, row in evidence["critical_cpu"].items():
        for arm in ("practical", "same_c_storage"):
            low, high = row["cpu"][arm].get("ci95", [0, 0])
            lines.append(f"- {name} {arm} CPU 95% 신뢰구간 {low:.2%}~{high:.2%}, {row['cpu'][arm]['verdict']}")
    if remaining:
        lines.extend(("", "## r5 추가 CPU 확인 스냅샷", "",
                      "| 워크로드 | 실용 Rust 95% 신뢰구간 | 동일 C 저장소 95% 신뢰구간 |",
                      "| --- | ---: | ---: |"))
        for name, row in remaining.items():
            columns = []
            for arm in ("practical", "same_c_storage"):
                stats = row["cpu"][arm]
                interval = "~".join(f"{point:.2%}" for point in stats.get("ci95", []))
                columns.append(f"{interval} {stats['verdict']}".strip())
            lines.append(f"| {name} | {' | '.join(columns)} |")
    if lifetime_traces:
        lines.extend(("", "## 확정 CPU 미달 항목의 비용 계측", "",
                      "기존 생성 오브젝트를 재링크했다. 아래 항목의 실행별 계측은 성능 판정 표본과 분리했다.", ""))
        for name in lifetime_traces:
            lines.append(f"- {name} 계측 `lifetime-traces/{name}/results.json`")
    if readonly_lookup:
        lines.extend(("", "## r4 신규 CPU 확인 스냅샷", "",
                      "이 결과에는 r5 계측을 합산하지 않았다.", "",
                      "| 워크로드 | 실용 Rust 95% 신뢰구간 | 동일 C 저장소 95% 신뢰구간 |",
                      "| --- | ---: | ---: |"))
        for directory in ("critical-confirm", "remaining-cpu"):
            old = staging / "r4-cpu" / directory / "results.json"
            if not old.exists():
                continue
            for name, row in read(old)["cases"].items():
                columns = []
                for arm in ("practical", "same_c_storage"):
                    stats = row["cpu"][arm]
                    interval = "~".join(f"{point:.2%}" for point in stats.get("ci95", []))
                    columns.append(f"{interval} {stats['verdict']}".strip())
                lines.append(f"| {name} | {' | '.join(columns)} |")
    (staging / "REVIEW.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    copy(Path(__file__).with_name("verify_v170_ownership_review.py"), staging / "verify-review.py")

    files = sorted(path for path in staging.rglob("*") if path.is_file())
    names = [f"{sha(path)}  {path.relative_to(staging).as_posix()}" for path in files]
    sums = staging / "SHA256SUMS"
    sums.write_text("\n".join(names) + "\n", encoding="utf-8")
    output.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=3) as archive:
        for path in [*files, sums]:
            info = zipfile.ZipInfo(path.relative_to(staging).as_posix(), (2026, 1, 1, 0, 0, 0))
            with path.open("rb") as stream:
                elf = stream.read(4) == b"\x7fELF"
                stream.seek(0)
                info.create_system = 3
                info.external_attr = (0o100755 if elf else 0o100644) << 16
                info.compress_type = (zipfile.ZIP_STORED if path.suffix == ".xz" else zipfile.ZIP_DEFLATED)
                with archive.open(info, "w") as member:
                    shutil.copyfileobj(stream, member)
    print(f"{sha(output)}  {output}  ({output.stat().st_size} bytes)")


def snapshot_cpu(source, dest):
    copy(source / "protocol.json", dest / "protocol.json")
    if not (source / "results.json").exists():
        return {}
    copy(source / "results.json", dest / "results.json")
    rows = read(dest / "results.json")["cases"]
    for name, row in rows.items():
        sample = dest / f"{name}.jsonl"
        copy(source / sample.name, sample)
        assert sha(sample) == row["sha256"]
    return rows


def move_completed(source, dest, arms):
    copy(source / "results.json", dest / "results.json")
    rows = read(dest / "results.json")["cases"]
    for name, row in rows.items():
        for arm in arms:
            if arm in row:
                raw = dest / name / f"{arm}.jsonl"
                copy(source / name / f"{arm}.jsonl", raw)
                assert sha(raw) == row[arm]["sha256"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("controls", type=Path)
    parser.add_argument("--staging", type=Path)
    parser.add_argument("--zip", type=Path)
    args = parser.parse_args()
    stage = args.stage.resolve()
    if args.zip:
        assert args.staging
        package(Path.cwd(), stage, args.staging, args.zip, args.controls)
    else:
        controls_tar(stage / "suite", args.controls)


if __name__ == "__main__":
    main()
