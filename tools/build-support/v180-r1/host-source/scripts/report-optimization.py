"""Report paired before/after speed and Windows peak-working-set evidence."""
from __future__ import annotations

import argparse
import csv
import hashlib
import html
import json
import math
from pathlib import Path
import re
import shutil
import statistics

ROOT = Path(__file__).resolve().parents[1]
CASES = ["loop", "list", "function", "string", "shared", "parallel", "dict", "set", "recursion", "matrix"]
ORDER = ["pyrustc-before", "pyrustc", "rust", "cpython312", "cpython314", "cpython315", "cpython315-jit",
         "pypy", "rustpython", "rustpython-jit"]
LABELS = {"pyrustc-before": "pyrustc 개선 전", "pyrustc": "pyrustc 개선 후", "rust": "Rust",
          "cpython312": "CPython 3.12", "cpython314": "CPython 3.14", "cpython315": "CPython 3.15",
          "cpython315-jit": "CPython 3.15 JIT", "pypy": "PyPy", "rustpython": "RustPython",
          "rustpython-jit": "RustPython 명시 JIT"}
MIB = 2 ** 20


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest().upper()


def records(work):
    return {r["Engine"]: r for r in work["EngineResults"]}


def pair_directions(data, mode):
    counts = {"before-first": 0, "after-first": 0}
    for work in data["Workloads"]:
        width = sum(r["Status"] == "ok" for r in work["EngineResults"])
        order = work[mode + "ExecutionOrder"]
        for offset in range(0, len(order), width):
            sample = order[offset:offset + width]
            key = "before-first" if sample.index("pyrustc-before") < sample.index("pyrustc") else "after-first"
            counts[key] += 1
    return counts


def validate(data):
    if [w["Name"] for w in data["Workloads"]] != CASES:
        raise ValueError("Report requires all ten completed workloads in manifest order")
    if len(data["Engines"]) != len(ORDER) or {e["Id"] for e in data["Engines"]} != set(ORDER):
        raise ValueError("Report requires the preserved before binary and all nine current execution modes")
    if "Baseline" not in data:
        raise ValueError("Historical independent measurements are not a paired baseline")
    before_sources = {w["Name"]: w for w in data["Baseline"]["Sources"]["Workloads"]}
    generated = {w["Name"]: w for w in data["Build"]["GeneratedManifest"]["Workloads"]}
    protocol = data["Protocol"]
    if protocol["Repetitions"] != 7 or protocol["WarmBatchSize"] != 3:
        raise ValueError("Expected exactly seven samples and three requests per warm sample")
    if protocol["MinimumWarmupRequests"] < 10 or protocol["MinimumWarmupSeconds"] < 2:
        raise ValueError("Expected at least ten warmup requests and two warmup seconds")
    engine_order = [e["Id"] for e in data["Engines"]]
    for wi, work in enumerate(data["Workloads"]):
        if len(work["EngineResults"]) != len(ORDER) or set(records(work)) != set(ORDER):
            raise ValueError(f"Incomplete execution modes for {work['Name']}")
        for field in ("OriginalPythonSha256", "OriginalRustSha256", "ColdPythonSha256", "WarmPythonSha256"):
            if generated[work["Name"]][field] != before_sources[work["Name"]][field]:
                raise ValueError(f"Before/after workload source changed: {work['Name']} {field}")
        for rec in work["EngineResults"]:
            expected_status = "unsupported" if rec["Engine"] == "rustpython-jit" and work["Name"] != "recursion" else "ok"
            if rec["Status"] != expected_status:
                raise ValueError(f"Expected {expected_status}: {work['Name']} {rec['Engine']}, got {rec['Status']}")
            if rec["Status"] == "unsupported":
                if not any(reason in rec.get("Error", "") for reason in ("JitError: function can't be jitted", "Jit requires argument")):
                    raise ValueError("Unsupported JIT entry lacks its explicit JIT rejection evidence")
                if any(rec[key] for key in ("ColdRuns", "WarmRuns", "WarmupRuns", "NoopRuns")):
                    raise ValueError("Expected explicit JIT rejection before successful benchmark requests")
                continue
            if rec["Status"] != "ok":
                raise ValueError(f"Failed benchmark: {work['Name']} {rec['Engine']} {rec.get('Error')}")
            if any(len(rec[key]) != protocol["Repetitions"] for key in ("ColdRuns", "WarmRuns", "NoopRuns")):
                raise ValueError(f"Incomplete samples: {work['Name']} {rec['Engine']}")
            if len(rec["WarmupRuns"]) < protocol["MinimumWarmupRequests"]:
                raise ValueError("Warmup request minimum not reached")
            if rec["WarmupSeconds"] < protocol["MinimumWarmupSeconds"]:
                raise ValueError("Warmup duration minimum not reached")
            oracle = str(work["ExpectedResult"])
            for run in rec["ColdRuns"] + rec["WarmRuns"] + rec["WarmupRuns"]:
                if run["Result"] != oracle:
                    raise ValueError("Incorrect saved checksum")
                if not math.isfinite(run["Seconds"]) or run["Seconds"] <= 0:
                    raise ValueError("Invalid timing")
            if any(run["BatchSize"] != protocol["WarmBatchSize"] for run in rec["WarmRuns"]):
                raise ValueError("Unexpected warm batch size")
            if any(run["ExitCode"] != 0 for run in rec["ColdRuns"]):
                raise ValueError("Nonzero cold-process exit")
            if any(run["Result"] != "0" for run in rec["NoopRuns"]):
                raise ValueError("Incorrect calibration response")
            for mode in ("Cold", "Warm"):
                computed = statistics.median(s["Seconds"] * 1000 for s in rec[mode + "Runs"])
                if not math.isclose(computed, rec[mode]["MedianMilliseconds"], rel_tol=1e-9, abs_tol=1e-6):
                    raise ValueError("Saved statistics do not match raw samples")
            if any(r["PeakWorkingSetBytes"] <= 0 for r in rec["ColdRuns"]) or rec["WarmPeakWorkingSetBytes"] <= 0:
                raise ValueError("Missing peak-memory evidence")
            if max(r["PeakWorkingSetBytes"] for r in rec["ColdRuns"]) != rec["ColdPeakWorkingSetBytes"]:
                raise ValueError("Cold peak maximum differs from raw process peaks")
        expected_order = []
        for iteration in range(protocol["Repetitions"]):
            offset = (wi + iteration) % len(engine_order)
            order = engine_order[offset:] + engine_order[:offset]
            if (wi + iteration) % 2:
                order = order[::-1]
            expected_order.extend(e for e in order if records(work)[e]["Status"] == "ok")
        for mode in ("Cold", "Warm"):
            if work[mode + "ExecutionOrder"] != expected_order:
                raise ValueError(f"Execution order does not match rotation with alternating direction: {work['Name']} {mode}")
    statuses = [r["Status"] for w in data["Workloads"] for r in w["EngineResults"]]
    if statuses.count("ok") != 91 or statuses.count("unsupported") != 9:
        raise ValueError("Expected exactly 91 successful combinations and nine explicit-JIT rejections")
    for mode in ("Cold", "Warm"):
        if pair_directions(data, mode) != {"before-first": 35, "after-first": 35}:
            raise ValueError("Expected balanced before-first and after-first measurement order")
    before_bins = {(b["Workload"], b["Mode"]): b for b in data["Baseline"]["Binaries"]}
    if len(data["Baseline"]["Binaries"]) != 20 or set(before_bins) != {(case, mode) for case in CASES for mode in ("Cold", "Warm")}:
        raise ValueError("Expected twenty preserved before executables")
    engine_before = next(e for e in data["Engines"] if e["Id"] == "pyrustc-before")
    if engine_before["CompilerSha256"] != data["Baseline"]["CompilerSha256"]:
        raise ValueError("Preserved compiler version does not match baseline metadata")


def peak_median(rec):
    return statistics.median(r["PeakWorkingSetBytes"] for r in rec["ColdRuns"]) / MIB


def ms(rec, mode):
    return rec[mode]["MedianMilliseconds"]


def change(before, after):
    return (after / before - 1) * 100


def pairs(data):
    for work in data["Workloads"]:
        recs = records(work)
        yield work, recs["pyrustc-before"], recs["pyrustc"]


def all_table(data, mode):
    header = ["케이스"] + [LABELS[e] for e in ORDER]
    lines = ["| " + " | ".join(header) + " |", "|---|" + "---:|" * len(ORDER)]
    for work in data["Workloads"]:
        recs = records(work)
        values = [f"{ms(recs[e], mode):.3f}" if recs[e]["Status"] == "ok" else "미지원" for e in ORDER]
        lines.append("| " + " | ".join([work["Label"]] + values) + " |")
    return "\n".join(lines)


def all_memory_table(data, mode):
    header = ["케이스"] + [LABELS[e] for e in ORDER]
    lines = ["| " + " | ".join(header) + " |", "|---|" + "---:|" * len(ORDER)]
    for work in data["Workloads"]:
        recs = records(work)
        values = []
        for eid in ORDER:
            rec = recs[eid]
            if rec["Status"] != "ok":
                values.append("미지원")
            else:
                value = peak_median(rec) if mode == "Cold" else rec["WarmPeakWorkingSetBytes"] / MIB
                values.append(f"{value:.3f}")
        lines.append("| " + " | ".join([work["Label"]] + values) + " |")
    return "\n".join(lines)


def write_csv(data, path):
    columns = ["Workload", "Label", "Count", "Engine", "EngineLabel", "Status", "ExpectedResult",
               "ColdMedianMs", "ColdMinimumMs", "ColdMaximumMs", "ColdStdDevMs", "WarmMedianMs",
               "WarmMinimumMs", "WarmMaximumMs", "WarmStdDevMs", "ColdProcessPeakMedianMiB",
               "ColdProcessPeakMinimumMiB", "ColdProcessPeakMaximumMiB", "ColdPeakWorkingSetBytes",
               "WarmLifetimePeakMiB", "WarmPeakWorkingSetBytes",
               "NoopMedianMs", "WarmupRequests", "WarmupSeconds", "CompilerSha256", "Error"]
    with path.open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for work in data["Workloads"]:
            for rec in work["EngineResults"]:
                eid = rec["Engine"]
                row = dict(Workload=work["Name"], Label=work["Label"], Count=work["Count"], Engine=eid,
                           EngineLabel=LABELS[eid], Status=rec["Status"], ExpectedResult=work["ExpectedResult"], Error=rec.get("Error", ""))
                if eid == "pyrustc-before":
                    row["CompilerSha256"] = data["Baseline"]["CompilerSha256"]
                elif eid == "pyrustc":
                    row["CompilerSha256"] = data["Build"]["CompilerSha256"]
                if rec["Status"] == "ok":
                    for mode in ("Cold", "Warm"):
                        for short, field in (("Median", "MedianMilliseconds"), ("Minimum", "MinimumMilliseconds"),
                                             ("Maximum", "MaximumMilliseconds"), ("StdDev", "StandardDeviationMilliseconds")):
                            row[mode + short + "Ms"] = rec[mode][field]
                    row.update(ColdProcessPeakMedianMiB=peak_median(rec),
                               ColdProcessPeakMinimumMiB=min(r["PeakWorkingSetBytes"] for r in rec["ColdRuns"]) / MIB,
                               ColdProcessPeakMaximumMiB=rec["ColdPeakWorkingSetBytes"] / MIB,
                               ColdPeakWorkingSetBytes=rec["ColdPeakWorkingSetBytes"],
                               WarmLifetimePeakMiB=rec["WarmPeakWorkingSetBytes"] / MIB,
                               WarmPeakWorkingSetBytes=rec["WarmPeakWorkingSetBytes"],
                               NoopMedianMs=rec["Noop"]["MedianMilliseconds"], WarmupRequests=len(rec["WarmupRuns"]),
                               WarmupSeconds=rec["WarmupSeconds"])
                writer.writerow(row)


def write_pairs_csv(data, path):
    columns = ["Workload", "Label", "Count", "ColdBeforeMs", "ColdAfterMs", "ColdElapsedChangePercent",
               "WarmBeforeMs", "WarmAfterMs", "WarmElapsedChangePercent", "WarmSpeedup",
               "ColdProcessPeakMedianBeforeMiB", "ColdProcessPeakMedianAfterMiB", "ColdPeakMedianChangeMiB",
               "ColdProcessPeakMaximumBeforeMiB", "ColdProcessPeakMaximumAfterMiB", "WarmLifetimePeakBeforeMiB",
               "WarmLifetimePeakAfterMiB", "WarmLifetimePeakChangeMiB"]
    with path.open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for work, before, after in pairs(data):
            writer.writerow(dict(Workload=work["Name"], Label=work["Label"], Count=work["Count"],
                ColdBeforeMs=ms(before, "Cold"), ColdAfterMs=ms(after, "Cold"),
                ColdElapsedChangePercent=change(ms(before, "Cold"), ms(after, "Cold")),
                WarmBeforeMs=ms(before, "Warm"), WarmAfterMs=ms(after, "Warm"),
                WarmElapsedChangePercent=change(ms(before, "Warm"), ms(after, "Warm")),
                WarmSpeedup=ms(before, "Warm") / ms(after, "Warm"),
                ColdProcessPeakMedianBeforeMiB=peak_median(before), ColdProcessPeakMedianAfterMiB=peak_median(after),
                ColdPeakMedianChangeMiB=peak_median(after) - peak_median(before),
                ColdProcessPeakMaximumBeforeMiB=before["ColdPeakWorkingSetBytes"] / MIB,
                ColdProcessPeakMaximumAfterMiB=after["ColdPeakWorkingSetBytes"] / MIB,
                WarmLifetimePeakBeforeMiB=before["WarmPeakWorkingSetBytes"] / MIB,
                WarmLifetimePeakAfterMiB=after["WarmPeakWorkingSetBytes"] / MIB,
                WarmLifetimePeakChangeMiB=(after["WarmPeakWorkingSetBytes"] - before["WarmPeakWorkingSetBytes"]) / MIB))


def speed_svg(data, path):
    values = [math.log2(ms(before, mode) / ms(after, mode)) for _, before, after in pairs(data) for mode in ("Cold", "Warm")]
    lo, hi = min(-1, math.floor(min(values))), max(1, math.ceil(max(values)))
    left, right, top, row = 240, 1010, 125, 62
    scale = lambda x: left + (x - lo) * (right - left) / (hi - lo)
    zero = scale(0)
    text = ['<svg xmlns="http://www.w3.org/2000/svg" width="1120" height="820" viewBox="0 0 1120 820" role="img" aria-labelledby="title desc">',
            '<title id="title">Before and after optimization: runtime speed</title>',
            '<desc id="desc">Log base two speedup of the optimized binary over the preserved original binary, measured in the same rotation. Right of one is faster, left is slower.</desc>',
            '<rect width="100%" height="100%" fill="white"/>',
            '<style>text{font-family:Segoe UI,Arial,sans-serif;fill:#172033} .small{font-size:12px} .label{font-size:14px;font-weight:600}</style>',
            '<text x="28" y="32" font-size="23" font-weight="700">Optimization: paired runtime comparison</text>',
            '<text x="28" y="56" class="small">Speedup = before median / after median. Right of 1x is faster; left is slower.</text>',
            '<rect x="28" y="77" width="12" height="12" fill="#64748b"/><text x="48" y="88" class="small">Fresh process</text>',
            '<rect x="220" y="77" width="12" height="12" fill="#0284c7"/><text x="240" y="88" class="small">Warm requests (IPC included)</text>']
    for tick in range(lo, hi + 1):
        x = scale(tick)
        text += [f'<line x1="{x:.2f}" x2="{x:.2f}" y1="102" y2="753" stroke="{"#64748b" if tick == 0 else "#e2e8f0"}"/>',
                 f'<text x="{x:.2f}" y="117" text-anchor="middle" class="small">{2**tick:g}x</text>']
    for index, (work, before, after) in enumerate(pairs(data)):
        y = top + index * row
        text += [f'<text x="28" y="{y+18}" class="label">{html.escape(work["Name"])}</text>',
                 f'<text x="28" y="{y+36}" class="small">N = {work["Count"]:,}</text>']
        for mi, mode in enumerate(("Cold", "Warm")):
            ratio = ms(before, mode) / ms(after, mode)
            x, by = scale(math.log2(ratio)), y + 9 + mi * 18
            color = "#64748b" if mode == "Cold" else "#0284c7"
            title = html.escape(f"{work['Name']} {mode}: {ms(before,mode):.6f} to {ms(after,mode):.6f} ms; {ratio:.5f}x")
            text.append(f'<g><title>{title}</title><rect x="{min(zero,x):.2f}" y="{by}" width="{max(1,abs(x-zero)):.2f}" height="10" rx="2" fill="{color}"/><circle cx="{x:.2f}" cy="{by+5}" r="3" fill="{color}"/><text x="{x+6 if ratio>=1 else x-6:.2f}" y="{by+9}" font-size="11" text-anchor="{"start" if ratio>=1 else "end"}">{ratio:.2f}x</text></g>')
    text += ['<text x="28" y="784" class="small">Same ten algorithms, source hashes and input counts. Seven samples; preserved and optimized binaries interleaved.</text>', '</svg>']
    path.write_text("\n".join(text) + "\n", encoding="utf-8")


def memory_svg(data, path):
    left, right, top, row = 250, 1000, 130, 80
    maximum = max(max(peak_median(before), peak_median(after), before["WarmPeakWorkingSetBytes"] / MIB,
                      after["WarmPeakWorkingSetBytes"] / MIB) for _, before, after in pairs(data))
    maximum = math.ceil(maximum * 1.1)
    scale = lambda value: left + value / maximum * (right - left)
    text = ['<svg xmlns="http://www.w3.org/2000/svg" width="1120" height="1010" viewBox="0 0 1120 1010" role="img" aria-labelledby="title desc">',
            '<title id="title">Before and after optimization: peak working set</title>',
            '<desc id="desc">Cold is the median of seven per-process peak working sets. Warm is the lifetime peak of one persistent process including startup, warmups, measured requests and no-op calibration. Units are MiB; lower is smaller.</desc>',
            '<rect width="100%" height="100%" fill="white"/>',
            '<style>text{font-family:Segoe UI,Arial,sans-serif;fill:#172033} .small{font-size:12px} .label{font-size:14px;font-weight:600}</style>',
            '<text x="28" y="32" font-size="23" font-weight="700">Optimization: Windows peak working set</text>',
            '<text x="28" y="56" class="small">Cold = median of per-process peaks. Warm = persistent lifetime peak, including warmups and allocator caches.</text>',
            '<rect x="28" y="77" width="12" height="12" fill="#94a3b8"/><text x="48" y="88" class="small">Before</text>',
            '<rect x="150" y="77" width="12" height="12" fill="#0284c7"/><text x="170" y="88" class="small">After</text>']
    for tick in range(6):
        value = maximum * tick / 5
        x = scale(value)
        text += [f'<line x1="{x:.2f}" x2="{x:.2f}" y1="103" y2="930" stroke="#e2e8f0"/>',
                 f'<text x="{x:.2f}" y="119" text-anchor="middle" class="small">{value:.1f} MiB</text>']
    for index, (work, before, after) in enumerate(pairs(data)):
        y = top + index * row
        text += [f'<text x="28" y="{y+23}" class="label">{html.escape(work["Name"])}</text>']
        for mi, mode in enumerate(("Cold", "Warm")):
            text.append(f'<text x="185" y="{y+14+mi*31}" class="small">{mode}</text>')
            for ri, rec in enumerate((before, after)):
                value = peak_median(rec) if mode == "Cold" else rec["WarmPeakWorkingSetBytes"] / MIB
                x, by = scale(value), y + 3 + mi * 31 + ri * 12
                title = html.escape(f"{work['Name']} {mode} {'before' if ri == 0 else 'after'}: {value:.6f} MiB")
                text.append(f'<g><title>{title}</title><rect x="{left}" y="{by}" width="{x-left:.2f}" height="9" rx="2" fill="{"#94a3b8" if ri == 0 else "#0284c7"}"/><text x="{x+5:.2f}" y="{by+9}" font-size="10">{value:.2f}</text></g>')
    text += ['<text x="28" y="962" class="small">Peak working set is not allocated heap or live data size. Differences of 0.1 MiB or less may be noise.</text>',
             '<text x="28" y="983" class="small">Warm has one lifetime observation per mode. Warmup counts and caches may affect peaks; the cause is unproven.</text>', '</svg>']
    path.write_text("\n".join(text) + "\n", encoding="utf-8")


def validation_text(path):
    if path is None:
        return "언어 의미 회귀 검증은 프로젝트의 최종 검사 기록과 함께 확인한다. 아래 벤치마크 검증은 checksum·측정 표본·소스/실행 파일 식별에 대한 것이다."
    content = Path(path).read_text(encoding="utf-8-sig", errors="replace")
    if re.search(r"test result: FAILED|error: test failed", content):
        raise ValueError("Selected regression log contains a failed suite")
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed;", content)
    if not summaries or any(failed != "0" for _, failed in summaries):
        raise ValueError("No successful regression test summaries in the requested log")
    return f"기능 회귀 검사 {sum(int(passed) for passed, _ in summaries):,}개 통과 기록을 확인했다. 로그: `{Path(path)}`. 테스트 통과는 모든 가능한 Python 프로그램의 동등성 증명과 구분한다."


def audit_text(data, tests_log):
    audit = data.get("Audit")
    if not audit or not data.get("CompletedAtUtc"):
        raise ValueError("Run audit-optimization.py after the completed measurement before generating the final report")
    for field in ("ProductionSourcesUnchangedDuringMeasurement", "BaselineAndBuiltBinariesVerified",
                  "RuntimeExecutablesUnchanged", "HarnessUnchanged"):
        if audit[field] is not True:
            raise ValueError(f"Final audit did not verify {field}")
    if tests_log is None or digest(tests_log) != audit["TestLogSha256"]:
        raise ValueError("Final regression log differs from the audited log")
    summaries = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed;",
                           Path(tests_log).read_text(encoding="utf-8-sig", errors="replace"))
    if (sum(int(passed) for passed, _ in summaries) != 457 or audit["RegressionTestsPassed"] != 457
            or audit["RegressionSuites"] != len(summaries) or any(failed != "0" for _, failed in summaries)):
        raise ValueError("Final report requires the audited 457 passing regression tests")
    fingerprint = hashlib.sha256("\n".join(f"{e['Path']} {e['Sha256']}" for e in audit["ProductionSourceRecords"]).encode()).hexdigest().upper()
    if fingerprint != audit["ProductionSourceFingerprint"]:
        raise ValueError("Audited source fingerprint differs from its source records")
    return (f"최종 감사 완료 UTC `{data['CompletedAtUtc']}`. 프로덕션 소스 {len(audit['ProductionSourceRecords'])}개, "
            f"개선 전·후 실행 파일, 비교 런타임 실행 파일과 하네스의 불변성, 입력값, {audit['RegressionSuites']}개 suite의 회귀 검사 457개 통과를 확인한 `Audit`를 원본 JSON에 보존했다. "
            "보고서는 이 기록과 현재 검사 로그의 해시 일치를 확인한 뒤 생성했다.\n\n"
            f"프로덕션 소스 fingerprint: `{fingerprint}`.\n\n"
            f"MSVC 배포 ZIP SHA256: `{audit['MsvcPackageSha256']}`. 감사 스크립트 SHA256: `{audit['AuditorSha256']}`.")


def memory_recheck_text(data, path):
    evidence = read(path)
    runs = evidence["Runs"]
    expected = {(iteration, engine) for iteration in range(1, 4) for engine in ("pyrustc-before", "pyrustc")}
    if (evidence["Case"] != "loop" or len(runs) != 6
            or {(r["Iteration"], r["Engine"]) for r in runs} != expected):
        raise ValueError("Expected three fresh loop persistent-process pairs in the supplemental memory evidence")
    if any(r["PeakWorkingSetBytes"] <= 0 or r["WarmupRequests"] < 10 or r["WarmupSeconds"] < 2 for r in runs):
        raise ValueError("Invalid supplemental memory evidence or incomplete warmup")
    lines = ["## 보조 측정: loop의 warm 메모리 재확인", "",
        "공식 10종 표본과 별도로, 같은 loop 입력 500,000에서 매번 새 지속 프로세스를 만든 전후 3쌍을 확인했다. 전후 순서를 교대하고 최소 준비 10회·2초, 본 요청 7×3회와 빈 요청 측정을 사용했다. 각 값은 한 프로세스의 전체 생애 peak working set이다.", "",
        "| 쌍 | 실행 순서 | 개선 전 MiB | 개선 후 MiB | 차이 MiB | 준비 요청 전 / 후 |", "|---|---|---:|---:|---:|---:|"]
    changes = []
    for iteration in range(1, 4):
        group = [r for r in runs if r["Iteration"] == iteration]
        order = [r["Engine"] for r in group]
        expected_order = ["pyrustc-before", "pyrustc"] if iteration % 2 else ["pyrustc", "pyrustc-before"]
        if order != expected_order:
            raise ValueError("Supplemental process pairs did not alternate before/after order")
        recs = {r["Engine"]: r for r in group}
        before, after = recs["pyrustc-before"], recs["pyrustc"]
        old, new = before["PeakWorkingSetBytes"] / MIB, after["PeakWorkingSetBytes"] / MIB
        changes.append(new - old)
        label = "전 → 후" if iteration % 2 else "후 → 전"
        lines.append(f"| {iteration} | {label} | {old:.3f} | {new:.3f} | {new-old:+.3f} | {before['WarmupRequests']:,} / {after['WarmupRequests']:,} |")
    loop = next(w for w in data["Workloads"] if w["Name"] == "loop")
    recs = records(loop)
    official_delta = (recs["pyrustc"]["WarmPeakWorkingSetBytes"] - recs["pyrustc-before"]["WarmPeakWorkingSetBytes"]) / MIB
    if official_delta > 0.1 and all(abs(value) <= 0.1 for value in changes):
        lines += ["", f"공식 loop의 warm peak 증가 {official_delta:+.3f} MiB와 같은 크기의 증가는 이 3쌍에서 재현되지 않았다. 보조 차이는 {min(changes):+.3f}~{max(changes):+.3f} MiB다."]
    lines += ["", "**공식 10종 값은 교체하지 않았다.** 좋은 표본만 골라 합산하지 않으며, 보조 3쌍을 공식 전체 런타임 결과나 10종 결과로 일반화하지 않는다. 메모리 개선은 확인되지 않았고 공식 warm 증가의 지속성과 원인은 확정하지 못했다.", "",
        f"[보조 원본 JSON 사본](optimization-memory-recheck.json)은 입력 보조 파일의 바이트와 같다. SHA256: `{digest(path)}`.", ""]
    return "\n".join(lines)


def inspection_text(data, path):
    provenance = read(path)
    if provenance["CompilerSha256"] != data["Build"]["CompilerSha256"]:
        raise ValueError("IR inspection compiler differs from the final measured compiler")
    inspected = {case["Name"]: case for case in provenance["Cases"]}
    if len(provenance["Cases"]) != 6 or set(inspected) != {"dict", "set", "function", "matrix", "string", "loop"}:
        raise ValueError("Expected final IR provenance for all six inspected cases")
    generated = {work["Name"]: work for work in data["Build"]["GeneratedManifest"]["Workloads"]}
    for name, case in inspected.items():
        if case["SourceSha256"] != generated[name]["ColdPythonSha256"]:
            raise ValueError(f"Inspected source differs from the final measured source: {name}")
        for field in ("TypedIR", "LlvmIR"):
            if digest(ROOT / case[field]) != case[field + "Sha256"]:
                raise ValueError(f"Inspected artifact changed after inspection: {name} {field}")
    def sites(name, field):
        phases = {entry["Phase"]: entry for entry in inspected[name]["BeforeAfterChecksum"]}
        return f"{phases['before'][field]} → {phases['after'][field]}"
    lines = [
        "## 생성 코드에서 확인한 근거", "",
        "최종 compiler SHA256과 6종의 cold Python 소스 해시가 실제 측정 빌드와 일치하는 IR을 검사했다. 아래 수는 해당 `checksum` 함수의 최적화된 LLVM IR 안에 남은 **정적 명령·호출 지점 수**다. 실행 횟수나 개별 최적화의 속도 기여율이 아니며, 인라인된 코드와 불투명한 런타임 선언의 차이도 고려해야 한다.", "",
        "| 케이스 | 해당 checksum 함수의 정적 근거 | 전 → 후 |", "|---|---|---:|",
        f"| dict | atomicrmw 명령 | {sites('dict', 'AtomicRmwStaticSites')} |",
        f"| set | atomicrmw 명령 | {sites('set', 'AtomicRmwStaticSites')} |",
        f"| function | ensure_function_defined 호출 지점 | {sites('function', 'NamedFunctionGuardStaticSites')} |",
        f"| matrix | atomicrmw 명령 | {sites('matrix', 'AtomicRmwStaticSites')} |",
        f"| string | str_strip 호출 지점 | {sites('string', 'StrStripStaticSites')} |",
        f"| string | String::clone 호출 지점 | {sites('string', 'StringCloneStaticSites')} |",
        f"| string | str_slice 호출 지점 | {sites('string', 'StringSliceStaticSites')} |", "",
        "matrix는 결과 저장소에 OwnedList를 선택했다. N³ 루프의 left/right get은 인라인되었지만 result.set과 마지막 N² 합산 get 호출 지점은 각각 1개 남는다. string의 to_lowercase 호출 지점도 1개 유지된다. 모든 비용이 사라졌다는 의미가 아니다.", "",
        "loop는 현재 `sum_squares` 함수에서 인덱스 증가가 `add nuw nsw ... 1`, 종료가 `icmp eq`로 나타나며 인덱스 증가의 overflow/select 경로가 없다. 실제 곱셈과 누적 덧셈의 overflow intrinsic은 각각 1개 유지된다. 이전 loop IR이 없으므로 전후 IR 차이나 제거된 지점 수를 단정하지 않는다.", "",
        "[IR 출처·해시](../target/benchmark-optimization/inspection/inspection-provenance.json) · [함수별 정적 근거](../target/benchmark-optimization/inspection/checksum-evidence.json). 원래 개선 전 IR과 최종 IR을 비교하며, 첫 개선 버전의 IR은 별도 firstpass 디렉터리에 보존했다.", "",
        f"IR 출처 JSON SHA256: `{digest(path)}`.", ""]
    return "\n".join(lines)


def markdown(data, evidence_sha, tests_log, inspection_path, recheck_path):
    p = data["Protocol"]
    cpu = data["Environment"]["Processors"]
    cpu = cpu[0] if isinstance(cpu, list) else cpu
    successful = [r for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "ok"]
    unsupported = [r for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "unsupported"]
    faster = [w["Label"] for w, b, a in pairs(data) if ms(a,"Warm") < ms(b,"Warm")]
    slower = [w["Label"] for w, b, a in pairs(data) if ms(a,"Warm") > ms(b,"Warm")]
    ratios = [(ms(b,"Warm") / ms(a,"Warm"), w["Label"]) for w,b,a in pairs(data)]
    best, worst = max(ratios), min(ratios)
    cold_deltas = [peak_median(a) - peak_median(b) for _, b, a in pairs(data)]
    warm_deltas = [(a["WarmPeakWorkingSetBytes"] - b["WarmPeakWorkingSetBytes"]) / MIB for _, b, a in pairs(data)]
    lines = ["# 병목 최적화 전후: 같은 10종의 속도·메모리", "",
        f"Warm 시간 중앙값은 {len(faster)}/10종에서 줄었다. **메모리 절감은 확인되지 않았다.** Cold 프로세스 peak 중앙값의 변화는 {min(cold_deltas):+.3f}~{max(cold_deltas):+.3f} MiB로 작았고, warm lifetime peak는 {sum(v > 0 for v in warm_deltas)}/10종에서 {min(warm_deltas):+.3f}~{max(warm_deltas):+.3f} MiB 늘었다. 추가 loop 3쌍의 보조 측정을 분리해 보고하며, warm 증가의 지속성과 원인은 확정하지 못했다.", "",
        "보존한 개선 전 실행 파일과 새 실행 파일을 **같은 측정 실행에서 순서를 회전하고 방향을 교대하며** 비교했다. 과거 날짜의 독립 측정값과 새 측정값의 차이를 개선율로 계산하지 않는다. 알고리즘·입력·Python 소스 해시가 같은지 확인했다.", "",
        f"환경: {cpu['Name'].strip()}, {cpu['NumberOfCores']}코어/{cpu['NumberOfLogicalProcessors']}스레드; `{data['Environment']['OS']}`. 시작 UTC `{data['GeneratedAtUtc']}`.", "",
        f"개선 전 compiler SHA256: `{data['Baseline']['CompilerSha256']}`. 개선 후: `{data['Build']['CompilerSha256']}`.", "",
        validation_text(tests_log), "",
        f"{len(successful)}개 성공 조합에서 cold 프로세스 {sum(len(r['ColdRuns']) for r in successful):,}회, warm 표본 {sum(len(r['WarmRuns']) for r in successful):,}개·요청 {sum(sum(v['BatchSize'] for v in r['WarmRuns']) for r in successful):,}회, 준비 요청 {sum(len(r['WarmupRuns']) for r in successful):,}회를 checksum 검증했다. RustPython 명시적 JIT {len(unsupported)}개 미지원은 bytecode로 대체하지 않았다.", "",
        "## 속도: 같은 프로세스에서 준비 실행 후", "",
        "단위 ms, 중앙값이다. warm은 stdin 요청부터 checksum 수신까지로 입출력·호스트 큐 비용을 포함한다. 변화율은 `(후 / 전 - 1) × 100`이며 음수면 실행 시간이 줄었다. 배율은 `전 / 후`다.", "",
        "| 케이스 | 입력 N | 개선 전 ms | 개선 후 ms | 시간 변화 | 배율 |", "|---|---:|---:|---:|---:|---:|"]
    for w,b,a in pairs(data):
        old,new = ms(b,"Warm"),ms(a,"Warm")
        lines.append(f"| {w['Label']} | {w['Count']:,} | {old:.3f} | {new:.3f} | {change(old,new):+.1f}% | {old/new:.2f}x |")
    lines += ["",f"관측한 warm 중앙값은 {len(faster)}/10종에서 줄었고 {len(slower)}/10종에서 늘었다. 가장 큰 배율은 {best[1]} {best[0]:.2f}x, 가장 작은 배율은 {worst[1]} {worst[0]:.2f}x다. 입력별 관측치이며 언어 전체의 평균 속도 점수로 일반화하지 않는다.",
              "느려진 케이스: " + (", ".join(slower) if slower else "이번 실행에서는 없음") + ".", "",
              "![전후 실행 시간](optimization-speed.svg)", "", "## 메모리: Windows peak working set", "",
              "Cold는 7개 새 프로세스에서 각각 측정한 peak의 **중앙값**이다. Warm은 시작·준비 실행·측정 요청·빈 요청 측정을 포함한 한 프로세스의 **전체 생애 peak**다. 개별 요청 7개의 peak 평균이나 중앙값이 아니다. 단위 MiB이며 값이 작을수록 작다. 이는 할당된 heap이나 살아 있는 데이터의 크기가 아니다.", "",
              "| 케이스 | Cold 전 → 후 MiB | Cold 차이 MiB | Warm 전 → 후 MiB | Warm 차이 MiB |", "|---|---:|---:|---:|---:|"]
    for w,b,a in pairs(data):
        cold_b,cold_a=peak_median(b),peak_median(a)
        warm_b,warm_a=b['WarmPeakWorkingSetBytes']/MIB,a['WarmPeakWorkingSetBytes']/MIB
        lines.append(f"| {w['Label']} | {cold_b:.3f} → {cold_a:.3f} | {cold_a-cold_b:+.3f} | {warm_b:.3f} → {warm_a:.3f} | {warm_a-warm_b:+.3f} |")
    larger_cold=[w['Label'] for w,b,a in pairs(data) if peak_median(a)-peak_median(b)>0.1]
    larger_warm=[w['Label'] for w,b,a in pairs(data) if (a['WarmPeakWorkingSetBytes']-b['WarmPeakWorkingSetBytes'])/MIB>0.1]
    lines += ["", "0.1 MiB 이하의 차이는 페이지 단위·프로세스 시작·allocator·스케줄 변동일 수 있어 의미 있는 메모리 절감으로 단정하지 않는다. Cold 중앙값과 최대값은 CSV에 모두 보존했다.",
        "Warm peak는 실행 모드당 한 지속 프로세스의 전체 수명에서 얻은 관측치 1개다. 7개 peak의 분포가 아니다. 빠른 버전은 같은 최소 준비 시간 동안 더 많은 요청을 처리할 수 있고 경로·측정 시점·준비 횟수·allocator/JIT/GC 캐시 등이 영향을 줄 수 있지만, 이번 증가의 원인을 분리해 확인하지 않았다. Firstpass와 별도 분리 실험의 peak는 경로·시점 등 조건에 따라 달라질 수 있어 최종 표본의 대체값이나 증가 원인의 증거로 합치지 않았다.",
        "0.1 MiB를 넘는 증가를 관측한 케이스 — Cold: " + (", ".join(larger_cold) if larger_cold else "없음") + "; Warm: " + (", ".join(larger_warm) if larger_warm else "없음") + ". 증가도 원본 값 그대로 보고한다.", "",
        "![전후 peak working set](optimization-memory.svg)", "", memory_recheck_text(data, recheck_path), "## 시작 포함 시간", "",
        "새 프로세스의 생성·import·초기 JIT·종료까지 포함한다. AOT 앱 빌드 시간은 포함하지 않는다.", "",
        "| 케이스 | 개선 전 ms | 개선 후 ms | 시간 변화 |", "|---|---:|---:|---:|"]
    for w,b,a in pairs(data):
        old,new=ms(b,"Cold"),ms(a,"Cold")
        lines.append(f"| {w['Label']} | {old:.3f} | {new:.3f} | {change(old,new):+.1f}% |")
    lines += ["", "## 적용 범위와 의미 유지", "",
        "- 비탈출 scalar dict/set에는 공유 핸들·잠금 대신 전용 저장 표현을 선택한다. 별칭·반환·캡처·first-class view 등 분석이 보장하지 못하는 경우 기존 공유 경로로 돌아간다.",
        "- 내장 키는 canonical 표현을 테이블의 keyed hasher에 한 번 전달한다. 숫자 동등 키·NaN 별칭·tuple 규칙과 외부 SDK의 기존 PyKey 구현 fallback을 유지한다.",
        "- 오류 객체의 공유 상태와 클래스 메타데이터를 유지하면서 작은 반환 표현을 사용한다. 오류가 없는 경로를 인라인하고 드문 오류 처리를 분리한다.",
        "- 정적으로 불변인 leading 함수 정의, 안전한 local receiver 대여, range 정보 전파, 인덱스 helper 인라인, 반복 list 초기화의 private 선택을 적용한다. 일반적인 동적 호출·공유·예외 검사를 일괄 제거하는 방식이 아니다.",
        "- 초기 전체 측정에서 loop의 회귀를 확인해, `step == 1`인 range iterator의 `current < stop` 불변식으로 덧셈 overflow가 불가능한 증가 경로를 추가로 단순화했다. 다른 step의 검사 경로를 유지한다. 별도 3버전 분리 실험으로 채택 여부를 확인한 뒤 전체 앱을 다시 빌드하고 이 보고서의 10종을 재측정했다. 중간 측정값과 분리 실험값은 본문의 최종 7회 결과에 섞지 않았다.",
        "- 문자열 단일 대입의 마지막 저장·builtin 리터럴 대여·비탈출 strip/lower 체인·양수 상수 slice의 길이 계산에서 복사와 중간 할당을 줄인다. 평가 순서·Unicode·callback·중단 상태가 보장되지 않으면 기존 경로를 사용한다.", "",
        "개별 최적화 기여율은 분리하지 않았다. 전후 차이는 이 변경 묶음 전체와 후속 LLVM 최적화가 함께 만든 관측치다. 원인 조사 단계의 모델 A/B 숫자를 실제 전후 개선율에 더하지 않는다.", "",
        inspection_text(data, inspection_path),
        "## 측정 조건", "",
        audit_text(data, tests_log), "",
        f"- cold {p['Repetitions']}개는 서로 다른 프로세스다. warm {p['Repetitions']}개는 같은 프로세스의 연속 표본이며 각 표본은 {p['WarmBatchSize']}개 요청의 평균이다. 독립성은 다르다.",
        f"- 모든 실행 모드에 최소 {p['MinimumWarmupRequests']}회이면서 누적 {p['MinimumWarmupSeconds']:g}초 이상 준비 실행한다. JIT 안정상태 자체를 증명하지는 않는다.",
        "- 입력·checksum·실행 파일 SHA256·생성 Python/Rust 소스 해시를 보존했다. 전후와 참고 런타임의 cold/warm 순서를 회전하고 `(케이스 인덱스 + 반복 인덱스)`가 홀수이면 그 순서를 뒤집었다. Cold와 warm 각각 전체 70개 표본 순서에서 개선 전 우선 35회·개선 후 우선 35회를 검증했다. 정답 검증은 시간 구간 밖에서 수행한다.",
        "- 빈 요청 비용은 별도로 보존하고 감산하지 않았다. 짧은 작업은 IPC 비용의 비중이 커질 수 있다.",
        "- 모든 입력과 중간 계산은 i64 범위 안이다. 네이티브는 검사된 i64이며 Python은 임의 정밀도 정수이므로 전체 언어 의미의 일치를 뜻하지 않는다.",
        "- CPU affinity·고정 주파수·완전한 호스트 격리·파일 시스템 캐시 비우기를 수행하지 않았다. 각 Python 배포판의 기본 site 설정을 유지했다.",
        "- CPython과 PyPy의 Python minor/micro, RustPython pre-release의 호환성 조건은 같지 않다. 명시 JIT 미지원과 오답/timeout 실패는 구분한다.",
        "- two-thread 케이스는 매 요청 두 worker를 생성·join하는 같은 알고리즘이다. 1스레드 대비 확장률로 해석하지 않는다.", "",
        "## 참고 런타임: 이번 같은 실행의 warm 결과 ms", "", all_table(data,"Warm"), "",
        "## 참고 런타임: 이번 같은 실행의 cold 결과 ms", "", all_table(data,"Cold"), "",
        "## 참고 런타임: cold 프로세스 peak 중앙값 MiB", "",
        "각 셀은 새 프로세스 7개의 peak working set 중앙값이다. 서로 다른 런타임의 시작·JIT·기본 site 설정도 포함하므로 heap 크기나 동일한 언어 구현 비용만을 비교하는 값이 아니다.", "",
        all_memory_table(data,"Cold"), "",
        "## 참고 런타임: warm lifetime peak MiB", "",
        "각 셀은 시작·준비 실행·측정 요청·빈 요청 측정을 포함한 단일 지속 프로세스의 전체 생애 peak working set이다. Cold 중앙값과 구분하며, 요청별 평균·중앙값이나 live heap을 뜻하지 않는다. 더 빠른 실행 모드의 많은 준비 요청과 allocator/JIT/GC 캐시도 영향을 줄 수 있다.", "",
        all_memory_table(data,"Warm"), "",
        "## 원본·CSV·재현", "",
        "[원본 JSON 사본](optimization-latest.json)은 입력 측정 파일의 바이트를 그대로 보존한다. [전체 실행 모드 CSV](optimization-times.csv)는 100개 조합의 시간 분포·cold peak 중앙값/최대값·warm peak·noop·준비 횟수를 담고, [전후 쌍 CSV](optimization-pairs.csv)는 10종의 전후 값을 정리한다.", "",
        "```powershell", "py -3.15 scripts/compare-benchmarks.py build",
        "py -3.15 scripts/compare-benchmarks.py measure --baseline-manifest target/benchmark-optimization/before/manifest.json --result optimized-results.json",
        "py -3.15 scripts/audit-optimization.py",
        "py -3.15 scripts/report-optimization.py --tests-log target/optimization-final-range-tests.log", "```", "",
        "개선 전 실행 파일은 개선 전 compiler/source로 만들어 보존한 20개 바이너리다. 다시 빌드해 덮어쓰지 않는다. 예전 독립 측정 파일은 기록용일 뿐, 이 보고서의 개선율 분모로 사용하지 않는다. 입력 생성·툴체인 준비는 기존 벤치마크 문서를 따른다.", "",
        f"측정 JSON SHA256: `{evidence_sha}`. 보고서 생성기 SHA256: `{digest(__file__)}`.",
        f"측정 하네스 SHA256: `{data['HarnessSha256']}`.", "",
        "[기존 10종 비교](COMPARISON.md) · [병목 원인 조사](PERFORMANCE_ANALYSIS.md) · [실행 환경 출처](runtime-provenance.json)", ""]
    return "\n".join(lines)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=ROOT/"target/benchmark-comparison/optimized-results.json")
    parser.add_argument("--output", type=Path, default=ROOT/"benchmarks")
    parser.add_argument("--tests-log", type=Path, default=ROOT/"target/optimization-final-range-tests.log")
    parser.add_argument("--inspection-provenance", type=Path,
                        default=ROOT/"target/benchmark-optimization/inspection/inspection-provenance.json")
    parser.add_argument("--memory-recheck", type=Path,
                        default=ROOT/"target/benchmark-optimization/warm-memory-recheck.json")
    args=parser.parse_args()
    data=read(args.input)
    validate(data)
    evidence_sha=digest(args.input)
    args.output.mkdir(parents=True,exist_ok=True)
    # Validate the full dataset before creating any report claiming completion.
    report=markdown(data,evidence_sha,args.tests_log,args.inspection_provenance,args.memory_recheck)
    (args.output/"OPTIMIZATION.md").write_text(report,encoding="utf-8")
    shutil.copyfile(args.input,args.output/"optimization-latest.json")
    if digest(args.output/"optimization-latest.json")!=evidence_sha:
        raise RuntimeError("Evidence copy differs from measured bytes")
    shutil.copyfile(args.memory_recheck,args.output/"optimization-memory-recheck.json")
    if digest(args.output/"optimization-memory-recheck.json")!=digest(args.memory_recheck):
        raise RuntimeError("Supplemental memory evidence copy differs from measured bytes")
    write_csv(data,args.output/"optimization-times.csv")
    write_pairs_csv(data,args.output/"optimization-pairs.csv")
    speed_svg(data,args.output/"optimization-speed.svg")
    memory_svg(data,args.output/"optimization-memory.svg")
    print(f"Wrote paired optimization report: {args.output/'OPTIMIZATION.md'}")
    print(f"Evidence SHA256: {evidence_sha}")


if __name__=="__main__":
    main()
