"""Report the second optimization round with three independent warm memory peaks."""
from __future__ import annotations

import argparse
import copy
import csv
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import re
import shutil
import statistics

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("prior_optimization_report", ROOT / "scripts/report-optimization.py")
prior = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prior)
MAIN = ["cpython315", "pypy", "rustpython", "pyrustc-before", "pyrustc", "rust"]
LABELS = dict(prior.LABELS, **{"pyrustc-before": "pyrustc 이번 개선 전", "pyrustc": "pyrustc 이번 개선 후"})
MIB = 2**20


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest().upper()


def inspection_evidence(data, path):
    path = Path(path).resolve()
    evidence = read(path)
    require(evidence["CompilerSha256"] == data["Build"]["CompilerSha256"],
            "IR compiler differs from the measured compiler")
    require(evidence["BaselineCompilerSha256"] == data["Baseline"]["CompilerSha256"],
            "IR baseline differs from the preserved compiler")
    expected = {("dict", "Cold"), ("set", "Cold"), ("matrix", "Cold"),
                ("shared", "Cold"), ("shared", "Warm")}
    cases = {(case["Name"], case["Mode"]): case for case in evidence["Cases"]}
    require(len(evidence["Cases"]) == len(expected) and set(cases) == expected,
            "Expected three checksum cases and both shared request modes")
    generated = {case["Name"]: case for case in data["Build"]["GeneratedManifest"]["Workloads"]}
    baseline_path = ROOT / "target/benchmark-specialization/before/inspection/inspection-provenance.json"
    baseline_ir = read(baseline_path)
    require(baseline_ir["CompilerSha256"] == data["Baseline"]["CompilerSha256"],
            "Preserved IR provenance uses another compiler")
    previous = {case["Name"]: case for case in baseline_ir["Cases"]}
    for (name, mode), case in cases.items():
        require(case["SourceSha256"] == generated[name][mode + "PythonSha256"],
                "IR input differs from the measured workload")
        require(digest(case["Source"]) == case["SourceSha256"], "IR source changed")
        for field in ("TypedIR", "LlvmIR"):
            require(digest(ROOT / case[field]) == case[field + "Sha256"], field + " changed")
        if name == "shared":
            loop = case["ReaderLoop"]
            require(digest(ROOT / loop["Excerpt"]) == loop["ExcerptSha256"],
                    "Shared reader-loop excerpt changed")
            require(len(loop["EntryListLockCallSites"]) == 1 and loop["ListLockCallSitesInsideLoop"] == 0,
                    "Joined reader-loop lock evidence differs")
            require(loop["GlobalScalarGetCallSitesInsideLoop"] == 2
                    and loop["GlobalScalarSetCallSitesInsideLoop"] == 2
                    and loop["WorkerListLockCallSites"] > 0 and loop["PrimitiveValueLoad"],
                    "Shared residual-cost evidence differs")
        else:
            require(digest(ROOT / case["PreviousLlvmIR"]) == case["PreviousLlvmIRSha256"]
                    == previous[name]["LlvmIRSha256"], "Preserved baseline IR changed")
            phases = {phase["Phase"]: phase for phase in case["BeforeAfterChecksum"]}
            require(len(case["BeforeAfterChecksum"]) == 2 and set(phases) == {"before", "after"},
                    "Incomplete checksum IR comparison")
            for phase in phases.values():
                require(digest(ROOT / phase["Excerpt"]) == phase["ExcerptSha256"],
                        "Checksum IR excerpt changed")
    lines = ["## 생성 코드에서 확인한 변경", "",
             "측정과 같은 개선 후 compiler, 보존한 ED25 기준 compiler, 입력 소스 5개와 IR·발췌의 SHA256을 대조했다. 아래는 최적화 LLVM 안의 **정적 명령·호출 지점 수**이며 실행 횟수·CPU 시간의 비중·개별 최적화 기여율이 아니다.", "",
             "| 케이스 | 대상 코드의 정적 근거 | 전 → 후 |", "|---|---|---:|"]
    for name in ("dict", "set"):
        phases = {phase["Phase"]: phase for phase in cases[(name, "Cold")]["BeforeAfterChecksum"]}
        lines.append(f"| {name} | checksum의 RandomState::hash_one 호출 지점 | {phases['before']['RandomStateHashOneCallSites']} → {phases['after']['RandomStateHashOneCallSites']} |")
    phases = {phase["Phase"]: phase for phase in cases[("matrix", "Cold")]["BeforeAfterChecksum"]}
    for field, label in (("I128OperationStaticSites", "checksum의 i128 명령"),
                         ("PanicBoundsCallSites", "추가 Rust Vec panic_bounds 호출 지점")):
        lines.append(f"| matrix | {label} | {phases['before'][field]} → {phases['after'][field]} |")
    lines += ["",
              "정수 테이블은 일반 RandomState 해시 호출 대신 정수 혼합 연산을 사용한다. RefCell과 테이블 내부 검사 경로는 남는다. 행렬의 일반 i128 인덱스 보정과 추가 Vec panic 경로가 줄었지만, 필요한 IndexError와 인덱스·원소 계산의 checked 산술은 유지한다.", "",
              "| 공유 읽기 루프 | 루프 진입 전 List 잠금 지점 | 루프 안 List 잠금 지점 | 루프 안 `Global<i64>` get / set 지점 |",
              "|---|---:|---:|---:|"]
    for mode in ("Cold", "Warm"):
        loop = cases[("shared", mode)]["ReaderLoop"]
        lines.append(f"| {mode} | {len(loop['EntryListLockCallSites'])} | {loop['ListLockCallSitesInsideLoop']} | {loop['GlobalScalarGetCallSitesInsideLoop']} / {loop['GlobalScalarSetCallSitesInsideLoop']} |")
    link = "../" + path.relative_to(ROOT).as_posix() if path.is_relative_to(ROOT) else path.as_posix()
    lines += ["",
              "shared의 cold/warm 모두 join 이후 읽기에 전용 iterator를 선택했다. 해당 읽기 루프의 List 잠금은 루프 밖에서 취득하지만 모듈 scalar의 Global get/set과 worker append 잠금은 남는다. 모든 원소별 잠금 비용이 제거됐다는 뜻은 아니다. 이전 shared IR이 없어 이 항목의 전후 IR 지점 수를 비교하지 않았다.", "",
              f"[IR 출처·파일 해시·함수 및 루프 발췌]({link}). 근거 JSON SHA256 `{digest(path)}`.", ""]
    return "\n".join(lines)


def validate(data):
    prior.validate(data)
    protocol = data["Protocol"]
    require(protocol["WarmMemoryProcesses"] == 3, "Expected three independent warm memory processes")
    engine_order = [e["Id"] for e in data["Engines"]]
    for wi, work in enumerate(data["Workloads"]):
        supported = {r["Engine"] for r in work["EngineResults"] if r["Status"] == "ok"}
        expected_order = []
        for mi in range(3):
            offset = (wi + mi) % len(engine_order)
            order = engine_order[offset:] + engine_order[:offset]
            if (wi + mi) % 2:
                order = order[::-1]
            expected_order.extend(dict(Process=mi + 1, Engine=e) for e in order if e in supported)
        require(work["MemoryExecutionOrder"] == expected_order, "Memory process order differs")
        for rec in work["EngineResults"]:
            if rec["Status"] != "ok":
                continue
            runs = rec["WarmMemoryRuns"]
            require(len(runs) == 3, "Incomplete memory samples")
            require(runs[0]["PrimaryTimingProcess"] and not any(r["PrimaryTimingProcess"] for r in runs[1:]),
                    "Memory sampling must retain the primary timing process")
            require(runs[0]["PeakWorkingSetBytes"] == rec["WarmPeakWorkingSetBytes"], "Primary peak differs")
            require(runs[0]["WarmupRequests"] == len(rec["WarmupRuns"])
                    and runs[0]["WarmupSeconds"] == rec["WarmupSeconds"], "Primary memory warmup differs")
            for run in runs:
                require(run["PeakWorkingSetBytes"] > 0, "Missing working-set peak")
                require(run["WarmupRequests"] >= protocol["MinimumWarmupRequests"], "Insufficient memory warmup")
                require(run["WarmupSeconds"] >= protocol["MinimumWarmupSeconds"], "Insufficient memory warmup time")
                if run["PrimaryTimingProcess"]:
                    continue
                require(len(run["WarmupRuns"]) == run["WarmupRequests"], "Missing memory warmup evidence")
                require(len(run["WarmRuns"]) == len(run["NoopRuns"]) == protocol["Repetitions"], "Incomplete memory requests")
                require(math.isclose(sum(r["BatchSeconds"] for r in run["WarmupRuns"]), run["WarmupSeconds"], rel_tol=1e-9),
                        "Memory warmup duration mismatch")
                for sample in run["WarmupRuns"] + run["WarmRuns"]:
                    require(sample["Result"] == str(work["ExpectedResult"]), "Memory process checksum mismatch")
                    require(math.isfinite(sample["Seconds"]) and sample["Seconds"] > 0, "Invalid memory request timing")
                require(all(s["Result"] == "0" for s in run["NoopRuns"]), "Memory noop mismatch")
                require(all(s["BatchSize"] == protocol["WarmBatchSize"] for s in run["WarmRuns"] + run["NoopRuns"]),
                        "Memory request batch differs")
            peaks = [r["PeakWorkingSetBytes"] for r in runs]
            require(statistics.median(peaks) == rec["WarmMemoryPeakMedianBytes"], "Warm peak median mismatch")
            require(max(peaks) == rec["WarmMemoryPeakMaximumBytes"], "Warm peak maximum mismatch")


def peak(rec, mode):
    return prior.peak_median(rec) if mode == "Cold" else rec["WarmMemoryPeakMedianBytes"] / MIB


def table(data, mode, memory=False, order=MAIN):
    lines = ["| 케이스·입력 | " + " | ".join(LABELS[e] for e in order) + " |",
             "|---|" + "---:|" * len(order)]
    for work in data["Workloads"]:
        recs = prior.records(work)
        values = []
        for eid in order:
            rec = recs[eid]
            values.append("미지원" if rec["Status"] != "ok" else f"{peak(rec, mode) if memory else prior.ms(rec, mode):.3f}")
        lines.append(f"| {work['Label']} · {work['Count']:,} | " + " | ".join(values) + " |")
    return "\n".join(lines)


def write_csv(data, output):
    columns = ["Workload", "Count", "Engine", "Status", "ColdMedianMs", "ColdMinMs", "ColdMaxMs", "ColdStdDevMs",
               "WarmMedianMs", "WarmMinMs", "WarmMaxMs", "WarmStdDevMs", "ColdPeakMedianMiB", "ColdPeakMaxMiB",
               "WarmPeakMedianMiB", "WarmPeakMaxMiB", "PrimaryWarmPeakMiB", "WarmProcessPeaksMiB", "Error"]
    with (output / "specialization-times.csv").open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for work in data["Workloads"]:
            for rec in work["EngineResults"]:
                row = dict(Workload=work["Name"], Count=work["Count"], Engine=rec["Engine"], Status=rec["Status"], Error=rec.get("Error", ""))
                if rec["Status"] == "ok":
                    for mode in ("Cold", "Warm"):
                        for short, field in (("Median", "MedianMilliseconds"), ("Min", "MinimumMilliseconds"),
                                             ("Max", "MaximumMilliseconds"), ("StdDev", "StandardDeviationMilliseconds")):
                            row[mode + short + "Ms"] = rec[mode][field]
                    row.update(ColdPeakMedianMiB=peak(rec, "Cold"), ColdPeakMaxMiB=rec["ColdPeakWorkingSetBytes"] / MIB,
                               WarmPeakMedianMiB=peak(rec, "Warm"), WarmPeakMaxMiB=rec["WarmMemoryPeakMaximumBytes"] / MIB,
                               PrimaryWarmPeakMiB=rec["WarmPeakWorkingSetBytes"] / MIB,
                               WarmProcessPeaksMiB=json.dumps([r["PeakWorkingSetBytes"] / MIB for r in rec["WarmMemoryRuns"]]))
                writer.writerow(row)
    pair_columns = ["Workload", "Count", "ColdBeforeMs", "ColdAfterMs", "WarmBeforeMs", "WarmAfterMs", "WarmSpeedup",
                    "ColdPeakBeforeMiB", "ColdPeakAfterMiB", "WarmPeakBeforeMiB", "WarmPeakAfterMiB"]
    with (output / "specialization-pairs.csv").open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=pair_columns)
        writer.writeheader()
        for work, before, after in prior.pairs(data):
            writer.writerow(dict(Workload=work["Name"], Count=work["Count"], ColdBeforeMs=prior.ms(before, "Cold"),
                ColdAfterMs=prior.ms(after, "Cold"), WarmBeforeMs=prior.ms(before, "Warm"), WarmAfterMs=prior.ms(after, "Warm"),
                WarmSpeedup=prior.ms(before, "Warm") / prior.ms(after, "Warm"), ColdPeakBeforeMiB=peak(before, "Cold"),
                ColdPeakAfterMiB=peak(after, "Cold"), WarmPeakBeforeMiB=peak(before, "Warm"), WarmPeakAfterMiB=peak(after, "Warm")))


def markdown(data, source, tests_log, inspection_provenance):
    audit = data["Audit"]
    require(audit["TestLogSha256"] == digest(tests_log), "Regression log changed")
    text = Path(tests_log).read_text(encoding="utf-8-sig", errors="replace")
    require(not re.search(r"test result: FAILED|error: test failed", text), "Failed regression suite")
    passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed;", text)))
    require(passed == audit["RegressionTestsPassed"], "Regression count mismatch")
    cpu = data["Environment"]["Processors"]
    cpu = cpu[0] if isinstance(cpu, list) else cpu
    successes = [r for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "ok"]
    ratios = [(prior.ms(b, "Warm") / prior.ms(a, "Warm"), w["Label"]) for w, b, a in prior.pairs(data)]
    cold_worse = [w["Label"] for w, b, a in prior.pairs(data) if prior.ms(a, "Cold") > prior.ms(b, "Cold")]
    lines = ["# 정수 테이블·인덱스·join 이후 읽기 최적화 비교", "",
        "직전 최적화 버전(ED25CF18…)의 20개 실행 파일을 보존하고 이번 버전과 같은 실행에서 다시 측정했다. 과거 독립 측정값을 개선율의 분모로 사용하지 않는다. 같은 10종 알고리즘·입력·Python/Rust 소스 해시를 유지했다.", "",
        f"기능 회귀 검사 **{passed:,}개 통과**. Warm 중앙값은 {sum(r > 1 for r, _ in ratios)}/10종 감소했다. 감소·증가 표본을 모두 보존한다.", "",
        f"환경: {cpu['Name'].strip()}, {cpu['NumberOfCores']}코어/{cpu['NumberOfLogicalProcessors']}스레드; `{data['Environment']['OS']}`. 측정 시작 UTC `{data['GeneratedAtUtc']}`, 감사 완료 `{data['CompletedAtUtc']}`.", "",
        f"개선 전 compiler SHA256 `{data['Baseline']['CompilerSha256']}`; 개선 후 `{data['Build']['CompilerSha256']}`.", "",
        "## 준비 실행 후 속도 비교 — ms", "",
        "동일 프로세스에서 최소 10회·2초 준비 후 7개 표본을 측정했다. 각 표본은 3개 stdin 요청부터 checksum 수신까지의 평균이고, 표는 그 중앙값이다. IPC·호스트 큐·포맷 비용을 포함한다.", "", table(data, "Warm"), "",
        "CPython 3.15는 JIT 비활성화 모드, RustPython은 bytecode 모드다. PyPy는 기본 JIT 실행이다. 추가 CPython 버전·JIT와 RustPython 명시 JIT는 전체 CSV와 아래 보조 표에 별도로 담았다.", "",
        "## 이번 변경의 전후 시간", "",
        "| 케이스 | Cold 전 → 후 ms | Warm 전 → 후 ms | Warm 배율 |", "|---|---:|---:|---:|"]
    for w, b, a in prior.pairs(data):
        lines.append(f"| {w['Label']} | {prior.ms(b,'Cold'):.3f} → {prior.ms(a,'Cold'):.3f} | {prior.ms(b,'Warm'):.3f} → {prior.ms(a,'Warm'):.3f} | {prior.ms(b,'Warm')/prior.ms(a,'Warm'):.2f}x |")
    lines += ["", "Cold 중앙값 증가 케이스: " + (", ".join(cold_worse) if cold_worse else "없음") + ". 작은 차이는 호스트·스케줄 변동을 고려해야 하며 입력 밖으로 일반화하지 않는다.", "",
        "![전후 시간](specialization-speed.svg)", "", "## 메모리 전후 — MiB", "",
        "Cold는 7개 새 프로세스에서 측정한 lifetime peak working set의 중앙값이다. Warm은 각각 준비·요청·noop·종료를 수행한 **독립 프로세스 3개 lifetime peak의 중앙값**이다. 3개 중 첫 프로세스가 주 시간 측정에 사용된다. 추가 프로세스 시간은 주 속도 표본에 섞지 않는다.", "",
        "| 케이스 | Cold 전 → 후 | Cold 차이 | Warm 전 → 후 | Warm 차이 |", "|---|---:|---:|---:|---:|"]
    for w, b, a in prior.pairs(data):
        lines.append(f"| {w['Label']} | {peak(b,'Cold'):.3f} → {peak(a,'Cold'):.3f} | {peak(a,'Cold')-peak(b,'Cold'):+.3f} | {peak(b,'Warm'):.3f} → {peak(a,'Warm'):.3f} | {peak(a,'Warm')-peak(b,'Warm'):+.3f} |")
    lines += ["", "Peak working set은 살아 있는 heap의 크기나 총 할당량이 아니다. 모든 process peak와 최대값을 JSON/CSV에 보존했다. 0.1 MiB 이내의 작은 차이를 의미 있는 절감으로 단정하지 않는다. 같은 최소 준비 시간에 빠른 버전은 더 많은 요청을 처리할 수 있으며 allocator·GC·JIT·OS 페이지 변동도 영향을 준다.", "",
        "![전후 메모리](specialization-memory.svg)", "", "## 런타임별 Cold 메모리 — 7개 peak 중앙값 MiB", "", table(data, "Cold", True), "",
        "## 런타임별 Warm 메모리 — 3개 peak 중앙값 MiB", "", table(data, "Warm", True), "",
        "## 적용 범위와 의미 검증", "",
        "- 정수 키만 사용하는 비탈출 dict/set에 전용 정수 해시·테이블 경로를 선택한다. 숫자 union·float·bool·SDK 키의 기존 해시 및 일반 경로 계약을 유지한다.",
        "- 증명 가능한 비음수 인덱스에 일반 음수 보정을 줄이는 접근 경로를 선택한다. 인덱스 계산과 원소 연산의 필요한 overflow 검사·IndexError·평가 순서를 유지하며, 증명이 부족한 경우 일반 경로를 사용한다.",
        "- writer의 종료와 읽기 구간의 비변경을 증명한 경우 join 이후 원소별 잠금을 줄인다. 별칭·외부 writer·callback·변경 중 순회 등 증명이 부족한 경우 기존 공유 경로를 유지한다.",
        "- 각 최적화의 선택·비선택, 오류와 경계, 별칭·재진입·스레드 동작은 회귀 검사로 검증했다. 통과는 모든 가능한 프로그램의 동등성 증명을 뜻하지 않는다.", "",
        "개별 비용의 기여율을 더해 개선율로 계산하지 않는다. 전후 수치는 변경 묶음 전체와 후속 LLVM 최적화의 결과다. 입력별 관측치이며 언어 전체의 평균 속도 점수가 아니다.", "",
        inspection_evidence(data, inspection_provenance),
        "## 전체 실행 모드의 Warm 시간 — ms", "", table(data, "Warm", order=prior.ORDER), "",
        "## 전체 실행 모드의 Cold 시간 — ms", "", table(data, "Cold", order=prior.ORDER), "",
        "## 측정 조건과 근거", "",
        f"성공 조합 {len(successes)}개에서 cold {sum(len(r['ColdRuns']) for r in successes):,}회, 주 warm 요청 {sum(sum(x['BatchSize'] for x in r['WarmRuns']) for r in successes):,}회, warm memory 프로세스 {sum(len(r['WarmMemoryRuns']) for r in successes):,}개를 검증했다. RustPython 명시 JIT의 9개 미지원은 bytecode로 대체하지 않았다.",
        "Cold/warm 실행 순서는 회전하고 방향을 교대한다. 빈 요청 비용은 별도 측정하며 감산하지 않는다. 모든 checksum을 검증하고 소스·실행 파일·런타임·하네스 SHA256 및 모든 표본을 보존한다.",
        "CPU affinity·고정 주파수·완전한 호스트 격리·파일 캐시 비우기는 수행하지 않았다. 측정 중 이 작업의 빌드·테스트를 실행하지 않았다. 2스레드 케이스는 매 요청 worker 생성·join을 포함하며 1스레드 대비 확장률이 아니다.",
        "네이티브는 검사된 i64, Python은 임의 정밀도 정수다. 이 입력과 중간 계산은 i64 범위 안이며 전체 언어 의미의 일치를 뜻하지 않는다.", "",
        f"프로덕션 소스 fingerprint `{audit['ProductionSourceFingerprint']}`. 회귀 로그 SHA256 `{audit['TestLogSha256']}`.",
        f"측정 하네스 SHA256 `{data['HarnessSha256']}`. 원본 JSON SHA256 `{digest(source)}`.",
        f"보고서 생성기 SHA256 `{digest(__file__)}`.", "",
        "## 원자료와 재현", "",
        "[전체 JSON](specialization-latest.json) · [전체 모드 CSV](specialization-times.csv) · [전후 CSV](specialization-pairs.csv) · [직전 개선 기록](OPTIMIZATION.md)", "",
        "```powershell", "py -3.15 scripts/compare-benchmarks.py build",
        "py -3.15 scripts/compare-benchmarks.py measure --baseline-manifest target/benchmark-specialization/before/manifest.json --memory-repetitions 3 --result specialization-results.json",
        f"py -3.15 scripts/audit-specialization.py --expected-tests {passed}",
        "py -3.15 scripts/report-specialization.py", "```", "",
        "직전 바이너리를 소스로 재빌드해 덮어쓰지 않는다. SDK는 변경된 runtime build identity에 맞춰 함께 재빌드한다. 기존 10종의 생성·툴체인 설치는 [비교 문서](COMPARISON.md)를 따른다.", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/specialization-results.json")
    parser.add_argument("--output", type=Path, default=ROOT / "benchmarks")
    parser.add_argument("--tests-log", type=Path, default=ROOT / "target/specialization-workspace-tests.log")
    parser.add_argument("--inspection-provenance", type=Path,
                        default=ROOT / "target/benchmark-specialization/inspection/provenance.json")
    args = parser.parse_args()
    data = read(args.input)
    validate(data)
    require("Audit" in data and "CompletedAtUtc" in data, "Audit the completed measurement first")
    report = markdown(data, args.input, args.tests_log, args.inspection_provenance)
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "SPECIALIZATION.md").write_text(report, encoding="utf-8")
    shutil.copyfile(args.input, args.output / "specialization-latest.json")
    require(digest(args.input) == digest(args.output / "specialization-latest.json"), "Evidence copy mismatch")
    write_csv(data, args.output)
    prior.speed_svg(data, args.output / "specialization-speed.svg")
    visual = copy.deepcopy(data)
    for work in visual["Workloads"]:
        for rec in work["EngineResults"]:
            if rec["Status"] == "ok":
                rec["WarmPeakWorkingSetBytes"] = rec["WarmMemoryPeakMedianBytes"]
    svg = args.output / "specialization-memory.svg"
    prior.memory_svg(visual, svg)
    svg_text = svg.read_text(encoding="utf-8")
    svg_text = svg_text.replace("Warm is the lifetime peak of one persistent process", "Warm is the median lifetime peak of three independent processes")
    svg_text = svg_text.replace("Warm = persistent lifetime peak, including warmups and allocator caches.", "Warm = median of three independent lifetime peaks, including warmup requests.")
    svg_text = svg_text.replace("caches affect warm peaks.", "warm bars show the median of three process lifetime peaks.")
    svg_text = svg_text.replace("Warm has one lifetime observation per mode. Warmup counts and caches may affect peaks; the cause is unproven.",
                                "Warm bars are medians of three process lifetime peaks. Warmup counts and caches may affect peaks.")
    svg.write_text(svg_text, encoding="utf-8")
    print("Wrote", args.output / "SPECIALIZATION.md")
    print("Evidence SHA256", digest(args.input))


if __name__ == "__main__":
    main()
