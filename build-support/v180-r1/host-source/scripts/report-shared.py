"""Report shared-list improvements with verified CPython 3.15 JIT enabled."""
from __future__ import annotations

import argparse
import copy
import csv
import importlib.util
import json
from pathlib import Path
import re
import shutil

ROOT = Path(__file__).resolve().parents[1]
BASELINE = "FFD8DA44BC8A8CC383E89CE9B255B1217BC1FCD41E52E04679AB08528CD0136D"
spec = importlib.util.spec_from_file_location("shared_prior_report", ROOT / "scripts/report-specialization.py")
round2 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(round2)
prior = round2.prior
require, read, digest, peak = round2.require, round2.read, round2.digest, round2.peak
MAIN = ["cpython315-jit", "pypy", "rustpython", "pyrustc-before", "pyrustc", "rust"]
LABELS = dict(round2.LABELS, **{"cpython315-jit": "CPython 3.15 JIT 활성"})
MIB = 2**20


def validate(data):
    round2.validate(data)
    require(data["Baseline"]["CompilerSha256"] == BASELINE, "Expected preserved FFD8 baseline")
    engines = {e["Id"]: e for e in data["Engines"]}
    jit = engines["cpython315-jit"]
    require(jit["Environment"].get("PYTHON_JIT") == "1", "CPython JIT environment was not enabled")
    require(jit["Info"].get("Implementation") == "CPython"
            and jit["Info"].get("JITAvailable") is True
            and jit["Info"].get("JITEnabled") is True, "CPython did not confirm JIT availability and enablement")
    control = engines["cpython315"]
    require(jit["Executable"] == control["Executable"] and jit["BinarySha256"] == control["BinarySha256"],
            "CPython enabled and disabled controls use different executables")
    require(control["Environment"].get("PYTHON_JIT") == "0" and control["Info"].get("JITEnabled") is False,
            "Keep the separately labelled CPython JIT-disabled control")


def table(data, mode, memory=False, order=MAIN):
    lines = ["| 케이스·입력 | " + " | ".join(LABELS[e] for e in order) + " |",
             "|---|" + "---:|" * len(order)]
    for work in data["Workloads"]:
        records = prior.records(work)
        values = []
        for eid in order:
            rec = records[eid]
            values.append("미지원" if rec["Status"] != "ok" else f"{peak(rec, mode) if memory else prior.ms(rec, mode):.3f}")
        lines.append(f"| {work['Label']} · {work['Count']:,} | " + " | ".join(values) + " |")
    return "\n".join(lines)


def inspection_evidence(data, path):
    path = Path(path).resolve()
    evidence = read(path)
    require(evidence["CompilerSha256"] == data["Build"]["CompilerSha256"], "IR compiler differs from measurement")
    require(evidence["BaselineCompilerSha256"] == BASELINE, "IR baseline differs from FFD8")
    cases = {(c["Name"], c["Mode"]): c for c in evidence["Cases"]}
    require(len(evidence["Cases"]) == 2 and set(cases) == {("shared", "Cold"), ("shared", "Warm")},
            "Expected shared cold and warm IR evidence")
    old = read(ROOT / "target/benchmark-shared/before/inspection/provenance.json")
    require(old["CompilerSha256"] == BASELINE, "Preserved IR provenance is not FFD8")
    previous = {(c["Name"], c["Mode"]): c for c in old["Cases"]}
    baseline_ir_directory = ROOT / "target/benchmark-shared/before/inspection"
    generated = next(w for w in data["Build"]["GeneratedManifest"]["Workloads"] if w["Name"] == "shared")
    for key, case in cases.items():
        mode = case["Mode"]
        require(case["SourceSha256"] == generated[mode + "PythonSha256"], "IR source differs from measured input")
        require(digest(case["Source"]) == case["SourceSha256"], "IR source changed")
        for field in ("TypedIR", "LlvmIR"):
            require(digest(ROOT / case[field]) == case[field + "Sha256"], field + " changed")
            require(digest(baseline_ir_directory / Path(previous[key][field]).name) == previous[key][field + "Sha256"],
                    "Preserved FFD8 " + field + " changed")
        if "PreviousLlvmIR" in case:
            require(digest(ROOT / case["PreviousLlvmIR"]) == case["PreviousLlvmIRSha256"] == previous[key]["LlvmIRSha256"],
                    "Explicit baseline IR reference differs")
        for excerpt in case.get("Excerpts", []):
            require(digest(ROOT / excerpt["Path"]) == excerpt["Sha256"], "IR excerpt changed")
    lines = ["## 공유 리스트 생성 코드 근거", "",
        "같은 측정 compiler와 보존한 FFD8 기준 compiler, 동일한 shared cold/warm 소스와 최적화 IR 해시를 대조했다. 정적 IR의 호출 지점 수는 실제 실행 횟수나 개별 비용의 성능 기여율이 아니다.", ""]
    for mode in ("Cold", "Warm"):
        case = cases[("shared", mode)]
        before_link = (baseline_ir_directory / Path(previous[("shared", mode)]["LlvmIR"]).name).relative_to(ROOT).as_posix()
        lines.append(f"- {mode}: [현재 typed IR](../{Path(case['TypedIR']).as_posix()}) · [현재 LLVM](../{Path(case['LlvmIR']).as_posix()}) · [FFD8 LLVM](../{before_link})")
        for observation in case.get("Observations", []):
            require(isinstance(observation, str), "IR observation must be text")
            lines.append("  - " + observation)
    for observation in evidence.get("Observations", []):
        require(isinstance(observation, str), "IR observation must be text")
        lines.append("- " + observation)
    lines += ["", "증명하지 못한 별칭·외부 관측·callback·변경 중 순회·중단 경로는 기존 경로를 유지한다. 소스의 필요한 오류·오버플로 검사와 평가 순서를 보존한다. 남은 비용의 기여율은 별도 프로파일 없이는 확정하지 않는다.", "",
        f"[IR 출처·해시·관찰 기록](../{path.relative_to(ROOT).as_posix()}). JSON SHA256 `{digest(path)}`.", ""]
    return "\n".join(lines)


def write_csv(data, output):
    columns = ["Workload", "Count", "Engine", "Status", "ColdMedianMs", "ColdMinMs", "ColdMaxMs", "ColdStdDevMs",
               "WarmMedianMs", "WarmMinMs", "WarmMaxMs", "WarmStdDevMs", "ColdPeakMedianMiB", "ColdPeakMaxMiB",
               "WarmPeakMedianMiB", "WarmPeakMaxMiB", "PrimaryWarmPeakMiB", "WarmProcessPeaksMiB", "Error"]
    with (output / "shared-times.csv").open("w", encoding="utf-8-sig", newline="") as stream:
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
    with (output / "shared-pairs.csv").open("w", encoding="utf-8-sig", newline="") as stream:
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
    test_text = Path(tests_log).read_text(encoding="utf-8-sig", errors="replace")
    require(not re.search(r"test result: FAILED|error: test failed", test_text), "Failed regression suite")
    passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed;", test_text)))
    require(passed == audit["RegressionTestsPassed"] and passed > 475, "Regression count mismatch")
    cpu = data["Environment"]["Processors"]
    cpu = cpu[0] if isinstance(cpu, list) else cpu
    engines = {e["Id"]: e for e in data["Engines"]}
    info = engines["cpython315-jit"]["Info"]
    shared = next(w for w in data["Workloads"] if w["Name"] == "shared")
    shared_recs = prior.records(shared)
    before, after = shared_recs["pyrustc-before"], shared_recs["pyrustc"]
    ratios = [(prior.ms(b, "Warm") / prior.ms(a, "Warm"), w["Label"]) for w, b, a in prior.pairs(data)]
    slower = [name for ratio, name in ratios if ratio < 1]
    warm_increases = [f"{w['Label']} +{(prior.ms(a,'Warm')/prior.ms(b,'Warm')-1)*100:.2f}%"
                      for w, b, a in prior.pairs(data) if prior.ms(a, "Warm") > prior.ms(b, "Warm")]
    recursion = prior.records(next(w for w in data["Workloads"] if w["Name"] == "recursion"))
    recursion_before, recursion_after = recursion["pyrustc-before"]["Warm"], recursion["pyrustc"]["Warm"]
    recursion_ranges = (f"재귀 Fibonacci의 7개 표본 범위는 이전 {recursion_before['MinimumMilliseconds']:.4f}–{recursion_before['MaximumMilliseconds']:.4f} ms, "
                        f"이후 {recursion_after['MinimumMilliseconds']:.4f}–{recursion_after['MaximumMilliseconds']:.4f} ms다.")
    if recursion_after["MinimumMilliseconds"] > recursion_before["MaximumMilliseconds"]:
        recursion_ranges += " 두 범위는 겹치지 않았다."
    cold_slower = [w["Label"] for w, b, a in prior.pairs(data) if prior.ms(a, "Cold") > prior.ms(b, "Cold")]
    successes = [r for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "ok"]
    lines = ["# 공유 리스트 최적화와 CPython JIT 활성 비교", "",
        "직전 FFD8 버전의 20개 실행 파일을 보존해 새 버전과 같은 실행에서 재측정했다. 같은 10종 알고리즘·입력·Python/Rust 소스 해시를 유지했다. 이전 날짜의 독립 결과를 개선율의 분모로 사용하지 않는다.", "",
        f"기능 회귀 검사 **{passed:,}개 통과**. 공유 리스트 warm 중앙값은 **{prior.ms(before,'Warm'):.3f} → {prior.ms(after,'Warm'):.3f} ms, {prior.ms(before,'Warm')/prior.ms(after,'Warm'):.2f}x**다.", "",
        f"CPython의 `PYTHON_JIT=1`, `sys._jit.is_available()={info['JITAvailable']}`, `sys._jit.is_enabled()={info['JITEnabled']}`를 실제 실행 메타데이터로 확인했다. 이 값은 JIT 활성 상태를 뜻하며 모든 코드가 JIT되거나 안정상태에 도달했다는 증명은 아니다.", "",
        f"환경: {cpu['Name'].strip()}, {cpu['NumberOfCores']}코어/{cpu['NumberOfLogicalProcessors']}스레드; `{data['Environment']['OS']}`. 시작 UTC `{data['GeneratedAtUtc']}`, 감사 완료 `{data['CompletedAtUtc']}`.",
        f"CPython 상세 버전: `{info['Version'].replace(chr(10),' ')}`. GIL 활성 메타데이터: `{info.get('GILEnabled')}`.", "",
        f"개선 전 compiler SHA256 `{data['Baseline']['CompilerSha256']}`; 개선 후 `{data['Build']['CompilerSha256']}`.", "",
        "## 준비 실행 후 속도 비교 — ms", "",
        "최소 10회·2초 준비 후 같은 프로세스에서 7개 표본을 측정했다. 각 표본은 3개 요청의 평균이며 표는 그 중앙값이다. stdin 요청부터 checksum 수신까지의 IPC·호스트 큐·포맷 비용을 포함한다.", "", table(data, "Warm"), "",
        "주 CPython 열은 JIT 활성 모드다. JIT 비활성 CPython은 전체 모드 표에 별도 표시했다. PyPy는 기본 JIT, RustPython 기본 열은 bytecode 모드다.", "",
        "## 이번 개선의 전후", "",
        "| 케이스 | Cold 전 → 후 ms | Warm 전 → 후 ms | Warm 배율 |", "|---|---:|---:|---:|"]
    for w, b, a in prior.pairs(data):
        lines.append(f"| {w['Label']} | {prior.ms(b,'Cold'):.3f} → {prior.ms(a,'Cold'):.3f} | {prior.ms(b,'Warm'):.3f} → {prior.ms(a,'Warm'):.3f} | {prior.ms(b,'Warm')/prior.ms(a,'Warm'):.2f}x |")
    lines += ["", f"Warm 중앙값은 {sum(r > 1 for r, _ in ratios)}/10종에서 감소했다. Warm 증가: " + (", ".join(slower) if slower else "없음") + ". Cold 증가: " + (", ".join(cold_slower) if cold_slower else "없음") + ". 작은 차이는 호스트·스케줄 변동과 함께 해석한다.", "",
        "이번 실행에서 관측한 Warm 중앙값 증가율은 " + (", ".join(warm_increases) if warm_increases else "증가 항목 없음") + ". " + recursion_ranges + " 관측한 증가를 모두 단순한 측정 잡음으로 단정하지 않으며, 개별 원인은 분리 측정하지 않았다.", "",
        "![전후 시간](shared-speed.svg)", "", "## 메모리 전후 — MiB", "",
        "Cold는 새 프로세스 7개의 lifetime peak working set 중앙값이다. Warm은 독립 프로세스 3개의 lifetime peak 중앙값이다. 첫 프로세스는 주 시간 측정에 사용하고, 추가 두 프로세스는 같은 준비·7×3 요청·noop·종료를 수행한다. 추가 프로세스의 시간은 주 속도 표본에 섞지 않는다.", "",
        "| 케이스 | Cold 전 → 후 | Cold 차이 | Warm 전 → 후 | Warm 차이 |", "|---|---:|---:|---:|---:|"]
    for w, b, a in prior.pairs(data):
        lines.append(f"| {w['Label']} | {peak(b,'Cold'):.3f} → {peak(a,'Cold'):.3f} | {peak(a,'Cold')-peak(b,'Cold'):+.3f} | {peak(b,'Warm'):.3f} → {peak(a,'Warm'):.3f} | {peak(a,'Warm')-peak(b,'Warm'):+.3f} |")
    lines += ["", "Peak working set은 살아 있는 heap 크기나 총 할당량이 아니다. 모든 peak와 최대값은 JSON/CSV에 보존했다. 0.1 MiB 이내의 작은 차이를 의미 있는 절감으로 단정하지 않는다. 같은 최소 준비 시간에 빠른 버전은 더 많은 요청을 처리하며 allocator·GC·JIT·OS 페이지 변동도 영향을 줄 수 있다.", "",
        "![전후 메모리](shared-memory.svg)", "", "## 런타임별 Cold 메모리 — 7개 peak 중앙값 MiB", "", table(data, "Cold", True), "",
        "## 런타임별 Warm 메모리 — 3개 peak 중앙값 MiB", "", table(data, "Warm", True), "",
        inspection_evidence(data, inspection_provenance),
        "## 전체 실행 모드의 Warm 시간 — ms", "", table(data, "Warm", order=prior.ORDER), "",
        "## 전체 실행 모드의 Cold 시간 — ms", "", table(data, "Cold", order=prior.ORDER), "",
        "## 측정 조건과 검증", "",
        f"성공 조합 {len(successes)}개, cold 프로세스 {sum(len(r['ColdRuns']) for r in successes):,}회, 주 warm 요청 {sum(sum(x['BatchSize'] for x in r['WarmRuns']) for r in successes):,}회, warm 메모리 프로세스 {sum(len(r['WarmMemoryRuns']) for r in successes):,}개를 검증했다. RustPython 명시 JIT 미지원 9개는 bytecode로 대체하지 않았다.",
        "실행 순서는 회전하고 방향을 교대했다. 모든 checksum과 소스·바이너리·런타임·하네스 SHA256을 보존하며, noop 비용은 측정 후 감산하지 않았다.",
        "CPU affinity·고정 주파수·완전한 호스트 격리·파일 캐시 비우기는 하지 않았다. 측정 중 이 작업의 빌드·테스트를 실행하지 않았다. 최소 준비 시간은 JIT 안정상태의 증명이 아니다.",
        "2스레드 작업은 매 요청 실제 worker 생성·join을 포함한다. Python의 GIL, 이전 pyrustc와 Rust 기준의 원소별 Mutex, 개선 pyrustc의 증명된 worker별 잠금은 동기화 구조가 다르다. 이 한 케이스는 멀티코어 확장률이 아니다.",
        "네이티브는 검사된 i64, Python은 임의 정밀도 정수다. 입력과 중간 계산은 i64 범위 안이며 언어 전체의 의미 일치를 뜻하지 않는다. 개별 비용의 기여율을 더해 개선율로 계산하거나 10개 입력을 언어 전체 점수로 일반화하지 않는다.", "",
        f"프로덕션 source fingerprint `{audit['ProductionSourceFingerprint']}`. 검사 로그 SHA256 `{audit['TestLogSha256']}`.",
        f"하네스 SHA256 `{data['HarnessSha256']}`. 원자료 SHA256 `{digest(source)}`. 보고서 생성기 SHA256 `{digest(__file__)}`.", "",
        "## 원자료와 재현", "",
        "[전체 JSON](shared-latest.json) · [전체 모드 CSV](shared-times.csv) · [전후 CSV](shared-pairs.csv) · [직전 특화 기록](SPECIALIZATION.md)", "",
        "```powershell", "py -3.15 scripts/compare-benchmarks.py build",
        "py -3.15 scripts/compare-benchmarks.py measure --baseline-manifest target/benchmark-shared/before/manifest.json --memory-repetitions 3 --result shared-results.json",
        f"py -3.15 scripts/audit-shared.py --expected-tests {passed}", "py -3.15 scripts/report-shared.py", "```", "",
        "보존한 FFD8 실행 파일을 다시 빌드해 덮어쓰지 않는다. runtime build identity가 바뀌면 compiler와 SDK를 함께 재빌드한다. 기존 입력 생성·툴체인 설치는 [비교 문서](COMPARISON.md)를 따른다.", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/shared-results.json")
    parser.add_argument("--output", type=Path, default=ROOT / "benchmarks")
    parser.add_argument("--tests-log", type=Path, default=ROOT / "target/shared-workspace-tests.log")
    parser.add_argument("--inspection-provenance", type=Path, default=ROOT / "target/benchmark-shared/inspection/provenance.json")
    args = parser.parse_args()
    data = read(args.input)
    validate(data)
    require("Audit" in data and "CompletedAtUtc" in data, "Audit the completed run before reporting")
    report = markdown(data, args.input, args.tests_log, args.inspection_provenance)
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "SHARED_OPTIMIZATION.md").write_text(report, encoding="utf-8")
    shutil.copyfile(args.input, args.output / "shared-latest.json")
    require(digest(args.input) == digest(args.output / "shared-latest.json"), "Evidence copy mismatch")
    write_csv(data, args.output)
    prior.speed_svg(data, args.output / "shared-speed.svg")
    visual = copy.deepcopy(data)
    for work in visual["Workloads"]:
        for rec in work["EngineResults"]:
            if rec["Status"] == "ok":
                rec["WarmPeakWorkingSetBytes"] = rec["WarmMemoryPeakMedianBytes"]
    svg = args.output / "shared-memory.svg"
    prior.memory_svg(visual, svg)
    text = svg.read_text(encoding="utf-8")
    text = text.replace("Warm is the lifetime peak of one persistent process", "Warm is the median lifetime peak of three independent processes")
    text = text.replace("Warm = persistent lifetime peak, including warmups and allocator caches.", "Warm = median of three independent lifetime peaks, including warmup requests.")
    text = text.replace("Warm has one lifetime observation per mode. Warmup counts and caches may affect peaks; the cause is unproven.",
                        "Warm bars are medians of three process lifetime peaks. Warmup counts and caches may affect peaks.")
    svg.write_text(text, encoding="utf-8")
    print("Wrote", args.output / "SHARED_OPTIMIZATION.md")
    print("Evidence SHA256", digest(args.input))


if __name__ == "__main__":
    main()
