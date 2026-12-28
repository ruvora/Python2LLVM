"""Render the completed cross-runtime benchmark evidence with no extra packages."""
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

ROOT = Path(__file__).resolve().parents[1]
ORDER = ["cpython312", "cpython314", "cpython315", "cpython315-jit", "pypy",
         "rustpython", "rustpython-jit", "pyrustc", "rust"]
SHORT = {"cpython312": "CPython 3.12", "cpython314": "CPython 3.14", "cpython315": "CPython 3.15",
         "cpython315-jit": "CPython 3.15 JIT", "pypy": "PyPy", "rustpython": "RustPython",
         "rustpython-jit": "RustPython JIT", "pyrustc": "pyrustc", "rust": "Rust"}
PRIMARY = ["cpython315", "pypy", "rustpython", "pyrustc", "rust"]
COLORS = {"cpython315": "#64748b", "pypy": "#7c3aed", "rustpython": "#ea580c",
          "pyrustc": "#0284c7", "rust": "#059669"}
CASES = ["loop", "list", "function", "string", "shared", "parallel", "dict", "set", "recursion", "matrix"]


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def records(workload):
    return {record["Engine"]: record for record in workload["EngineResults"]}


def validate(data):
    if [w["Name"] for w in data["Workloads"]] != CASES:
        raise ValueError("The completed report must contain all ten workloads in their manifest order")
    if {e["Id"] for e in data["Engines"]} != set(ORDER):
        raise ValueError("The report must contain all nine configured runtime variants")
    protocol = data["Protocol"]
    repetitions = protocol["Repetitions"]
    for work in data["Workloads"]:
        if set(records(work)) != set(ORDER):
            raise ValueError(f"Incomplete engine records for {work['Name']}")
        for rec in work["EngineResults"]:
            if rec["Status"] == "unsupported":
                if rec["Engine"] != "rustpython-jit":
                    raise ValueError(f"Unexpected unsupported runtime: {work['Name']} {rec['Engine']}")
                continue
            if rec["Status"] != "ok":
                raise ValueError(f"Failed benchmark: {work['Name']} {rec['Engine']}: {rec.get('Error')}")
            if len(rec["ColdRuns"]) != repetitions or len(rec["WarmRuns"]) != repetitions:
                raise ValueError(f"Incomplete repetitions: {work['Name']} {rec['Engine']}")
            if len(rec["WarmupRuns"]) < protocol["MinimumWarmupRequests"]:
                raise ValueError("Warmup request minimum was not reached")
            if rec["WarmupSeconds"] < protocol["MinimumWarmupSeconds"]:
                raise ValueError("Warmup duration minimum was not reached")
            for run in rec["ColdRuns"] + rec["WarmRuns"]:
                if run["Result"] != str(work["ExpectedResult"]):
                    raise ValueError("Incorrect checksum in saved evidence")
            if any(run["BatchSize"] != protocol["WarmBatchSize"] for run in rec["WarmRuns"]):
                raise ValueError("Unexpected request batch size")


def milliseconds(work, engine, mode):
    rec = records(work)[engine]
    return rec[mode]["MedianMilliseconds"] if rec["Status"] == "ok" else None


def fmt(value, digits=3):
    return "미지원" if value is None else f"{value:,.{digits}f}"


def table(data, mode, engines, include_count=True):
    header = ["케이스"] + (["입력 N"] if include_count else []) + [SHORT[e] for e in engines]
    lines = ["| " + " | ".join(header) + " |", "|---|" + "---:|" * (len(header) - 1)]
    for work in data["Workloads"]:
        cells = [work["Label"]] + ([f"{work['Count']:,}"] if include_count else [])
        cells += [fmt(milliseconds(work, e, mode)) for e in engines]
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def csv_report(data, path):
    columns = ["Workload", "Label", "Count", "Engine", "EngineLabel", "Status", "ExpectedResult",
               "ColdMedianMs", "ColdMinimumMs", "ColdMaximumMs", "ColdStdDevMs",
               "WarmMedianMs", "WarmMinimumMs", "WarmMaximumMs", "WarmStdDevMs",
               "ColdPeakMiB", "WarmPeakMiB", "NoopMedianMs", "WarmupRequests", "WarmupSeconds", "Error"]
    with path.open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=columns)
        writer.writeheader()
        for work in data["Workloads"]:
            for rec in work["EngineResults"]:
                row = dict(Workload=work["Name"], Label=work["Label"], Count=work["Count"], Engine=rec["Engine"],
                           EngineLabel=SHORT[rec["Engine"]], Status=rec["Status"], ExpectedResult=work["ExpectedResult"],
                           Error=rec.get("Error", ""))
                if rec["Status"] == "ok":
                    for mode in ("Cold", "Warm"):
                        for short, key in (("Median", "MedianMilliseconds"), ("Minimum", "MinimumMilliseconds"),
                                           ("Maximum", "MaximumMilliseconds"), ("StdDev", "StandardDeviationMilliseconds")):
                            row[mode + short + "Ms"] = rec[mode][key]
                    row.update(ColdPeakMiB=rec["ColdPeakWorkingSetBytes"] / 2**20,
                               WarmPeakMiB=rec["WarmPeakWorkingSetBytes"] / 2**20,
                               NoopMedianMs=rec["Noop"]["MedianMilliseconds"], WarmupRequests=len(rec["WarmupRuns"]),
                               WarmupSeconds=rec["WarmupSeconds"])
                writer.writerow(row)


def svg_report(data, mode, path):
    ratios = []
    for work in data["Workloads"]:
        base = milliseconds(work, "cpython315", mode)
        ratios += [math.log2(base / value) for e in PRIMARY if (value := milliseconds(work, e, mode))]
    lo = min(-1, math.floor(min(ratios)))
    hi = max(1, math.ceil(max(ratios)))
    width, height = 1120, 1010
    left, right, top, row_height = 245, 1040, 150, 77
    scale = lambda value: left + (value - lo) * (right - left) / (hi - lo)
    zero = scale(0)
    elements = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="title desc">',
                f'<title id="title">{mode}: speed relative to CPython 3.15</title>',
                '<desc id="desc">Each group is one workload. The horizontal axis is logarithmic base two. A value above one to the right is faster than CPython 3.15. Values include the documented process or IPC costs.</desc>',
                '<rect width="100%" height="100%" fill="#ffffff"/>',
                '<style>text{font-family:Segoe UI,Arial,sans-serif;fill:#172033} .small{font-size:12px} .label{font-size:14px;font-weight:600}</style>',
                f'<text x="28" y="34" font-size="23" font-weight="700">{mode} runtime comparison</text>',
                '<text x="28" y="58" class="small">Speed = CPython 3.15 median / runtime median. Right of 1x is faster; left is slower.</text>',
                '<text x="28" y="77" class="small">Cold: fresh-process wall time. Warm: repeated request latency including IPC, formatting and host queue handling.</text>']
    for index, engine in enumerate(PRIMARY):
        x = 28 + index * 205
        elements += [f'<rect x="{x}" y="94" width="12" height="12" rx="2" fill="{COLORS[engine]}"/>',
                     f'<text x="{x+19}" y="105" class="small">{html.escape(SHORT[engine])}</text>']
    for tick in range(lo, hi + 1):
        x = scale(tick)
        ratio = 2**tick
        label = f"{ratio:g}x"
        elements += [f'<line x1="{x:.2f}" x2="{x:.2f}" y1="126" y2="{top + len(CASES)*row_height - 9}" stroke="{"#64748b" if tick == 0 else "#e2e8f0"}"/>',
                     f'<text x="{x:.2f}" y="141" text-anchor="middle" class="small">{label}</text>']
    for wi, work in enumerate(data["Workloads"]):
        y = top + wi * row_height
        if wi % 2 == 0:
            elements.append(f'<rect x="10" y="{y-1}" width="1100" height="{row_height-2}" fill="#f8fafc" fill-opacity="0.65"/>')
        elements += [f'<text x="28" y="{y+27}" class="label">{html.escape(work["Name"])}</text>',
                     f'<text x="28" y="{y+46}" class="small">N = {work["Count"]:,}</text>']
        baseline = milliseconds(work, "cpython315", mode)
        for ei, engine in enumerate(PRIMARY):
            value = milliseconds(work, engine, mode)
            if value is None:
                continue
            ratio = baseline / value
            x = scale(math.log2(ratio))
            bar_y = y + 6 + ei * 13
            tooltip = html.escape(f'{work["Name"]} / {SHORT[engine]}: {value:.6f} ms; {ratio:.4f}x CPython 3.15 speed')
            elements += [f'<g><title>{tooltip}</title><rect x="{min(zero,x):.2f}" y="{bar_y}" width="{max(1,abs(x-zero)):.2f}" height="8" rx="2" fill="{COLORS[engine]}"/>',
                         f'<circle cx="{x:.2f}" cy="{bar_y+4}" r="3" fill="{COLORS[engine]}"/>',
                         f'<text x="{x + (6 if ratio >= 1 else -6):.2f}" y="{bar_y+8}" text-anchor="{"start" if ratio >= 1 else "end"}" font-size="10">{ratio:.2f}x</text></g>']
    elements += ['<text x="28" y="962" class="small">Seven samples per mode. Warm samples share one process after at least 10 requests and 2 seconds of warmup.</text>',
                 '<text x="28" y="982" class="small">Algorithms and input counts match across runtimes. This is a microbenchmark suite, not an overall language ranking.</text>', '</svg>']
    path.write_text("\n".join(elements) + "\n", encoding="utf-8")


def engine_table(data):
    result = ["| 실행 모드 | 실제 버전 | JIT 설정 | GIL API 결과 |", "|---|---|---|---|"]
    for engine in data["Engines"]:
        eid = engine["Id"]
        info = engine.get("Info", {})
        full_version = info.get("Version", data["Build"].get("RustVersion", ""))
        version = full_version.splitlines()[0]
        if eid in ("rustpython", "rustpython-jit", "pypy"):
            own_version = re.search(r"(RustPython|PyPy) ([^ ]+)", full_version)
            if own_version:
                version = own_version.group(0) + " / Python " + version
        if eid == "pyrustc":
            version = "프로젝트 pyrustc 0.1.0 / 고정 Rust nightly"
        mode = {"pypy": "기본 트레이싱 JIT", "rustpython": "기본 bytecode", "rustpython-jit": "함수별 명시적 `__jit__()`",
                "pyrustc": "AOT `-O`", "rust": "AOT `-O`, overflow checks"}.get(eid,
                      "`PYTHON_JIT=" + engine.get("Environment", {}).get("PYTHON_JIT", "미설정") + "`")
        gil = info.get("GILEnabled")
        gil_label = "미노출/해당 없음" if gil is None else str(gil).lower()
        result.append(f"| {SHORT[eid]} | {version.replace('|', '/')} | {mode} | {gil_label} |")
    return "\n".join(result)


def observations(data):
    ratios = [(milliseconds(w, "cpython315", "Warm") / milliseconds(w, "pyrustc", "Warm"), w)
              for w in data["Workloads"]]
    fastest = max(ratios, key=lambda pair: pair[0])
    slowest = min(ratios, key=lambda pair: pair[0])
    wins = sum(ratio > 1 for ratio, _ in ratios)
    pypy_wins = sum(milliseconds(w, "pypy", "Warm") < milliseconds(w, "pyrustc", "Warm") for w in data["Workloads"])
    jit_wins = sum(milliseconds(w, "cpython315-jit", "Warm") < milliseconds(w, "cpython315", "Warm") for w in data["Workloads"])
    return (f"이번 10종의 warm 요청 중앙값에서 pyrustc는 CPython 3.15 JIT-off보다 {wins}종에서 낮았다. "
            f"CPython/pyrustc 비율은 {slowest[0]:.2f}배({slowest[1]['Label']})부터 "
            f"{fastest[0]:.2f}배({fastest[1]['Label']})다. 비율 1보다 크면 pyrustc의 시간이 짧다는 뜻이다. "
            f"PyPy가 pyrustc보다 낮은 케이스는 {pypy_wins}종, CPython 3.15 JIT-on이 같은 바이너리의 JIT-off보다 낮은 케이스는 {jit_wins}종이었다. "
            "이 개수는 이 입력·알고리즘에서 관찰한 결과이며 다른 프로그램의 우열이나 가중 평균 점수로 사용하지 않는다.")


def markdown(data, evidence_sha):
    protocol = data["Protocol"]
    successful = [(w, r) for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "ok"]
    unsupported = [(w, r) for w in data["Workloads"] for r in w["EngineResults"] if r["Status"] == "unsupported"]
    cold_runs = sum(len(r["ColdRuns"]) for _, r in successful)
    warm_samples = sum(len(r["WarmRuns"]) for _, r in successful)
    warm_requests = sum(sum(run["BatchSize"] for run in r["WarmRuns"]) for _, r in successful)
    warmups = sum(len(r["WarmupRuns"]) for _, r in successful)
    processors = data["Environment"]["Processors"]
    if isinstance(processors, list):
        processors = processors[0]
    processor_name = processors["Name"].strip()
    lines = ["# 10종 알고리즘의 Python 실행 환경·Rust 비교", "",
             "같은 알고리즘과 같은 입력으로 CPython, PyPy, RustPython, 프로젝트 pyrustc, Rust를 실제 실행했다. 아래 시간의 단위는 **ms**, 수치는 중앙값이며 낮을수록 빠르다. 일반적인 언어 전체의 속도 순위를 뜻하지 않는다.", "",
             f"환경: {processor_name}, {processors['NumberOfCores']}코어/{processors['NumberOfLogicalProcessors']}스레드; `{data['Environment']['OS']}`. 측정 시작(UTC): `{data['GeneratedAtUtc']}`.", "",
             f"성공한 실행 모드/케이스 조합 {len(successful)}개에서 새 프로세스 {cold_runs}회, warm 표본 {warm_samples}개({warm_requests}개 요청), 준비 요청 {warmups:,}개를 검증했다. 명시적 RustPython JIT 미지원은 {len(unsupported)}개이며 bytecode 결과로 대체하지 않았다.", "",
             "## 반복 실행의 주요 결과", "",
             "같은 프로세스에서 준비 실행 후 측정한 요청당 시간이다. stdin 전달·checksum 출력·호스트 큐 처리 비용을 포함하며, 순수 계산 시간이나 JIT 안정상태가 증명된 값은 아니다.", "",
             table(data, "Warm", PRIMARY), "", observations(data), "", "![Warm 요청 시간의 상대 비교](comparison-warm.svg)", "",
             "## 전체 실행 모드: 시작 포함", "",
             "매번 새 프로세스를 시작하고 종료까지 측정했다. 프로세스 시작, import, 초기 JIT 비용과 종료를 포함한다. 파일 시스템 캐시를 비운 측정은 아니다.", "",
             table(data, "Cold", ORDER), "", "![새 프로세스 실행 시간의 상대 비교](comparison-cold.svg)", "",
             "## 전체 실행 모드: 반복 요청", "", table(data, "Warm", ORDER), "",
             "## 측정 규칙과 해석", "",
             f"- 각 성공 조합에서 cold는 서로 다른 프로세스 {protocol['Repetitions']}회다. warm은 하나의 프로세스에서 연속 {protocol['Repetitions']}개 표본이며 각 표본은 {protocol['WarmBatchSize']}개 동일 요청의 평균이다. 두 표본 집합의 독립성은 다르다.",
             f"- 모든 모드에 최소 {protocol['MinimumWarmupRequests']}개 요청이면서 누적 {protocol['MinimumWarmupSeconds']:g}초 이상의 준비 실행을 적용했다. 실제 횟수·시간과 전체 표본은 JSON/CSV에 남긴다. 고정 준비 기준은 안정상태 자체를 보증하지 않는다.",
             "- cold와 warm 모두 실행 순서를 회전한다. 정답 검증은 측정 구간 밖에서 수행한다. 10종 checksum은 독립적인 정수 공식·반복 Fibonacci·O(N²) 행렬 분해와 대조한다.",
             "- 모든 입력·중간 계산·checksum은 signed i64 범위 안에 있다. 네이티브 구현은 검사된 고정 폭 i64 연산을 사용하고 Python 구현은 임의 정밀도 정수를 사용하므로, 이 결과를 전체 Python 수치 의미의 동등성으로 확대하지 않는다.",
             "- pyrustc·Rust의 AOT 앱 빌드 시간은 실행 시간 표에 넣지 않고 별도 표에 공개했다. RustPython의 명시적 JIT 컴파일은 cold 실행에 포함되며, warm은 최초 setup·준비 실행 이후의 요청 시간이다.",
             "- 새 프로세스 실행에서도 파일 시스템 캐시를 비우지 않았다. 각 배포판의 기본 site 설정을 유지했다. CPython 3.12는 embeddable 배포판이고 3.14·3.15는 일반 설치 배포판이므로 시작 경로에도 차이가 있다.",
             "- CPU affinity 지정, 고정 주파수 설정, 완전한 호스트 격리는 수행하지 않았다. 같은 Windows 호스트에서 순서를 회전해 얻은 관측치다.",
             "- warm은 입력으로 받은 런타임 값을 매번 계산한다. Rust는 `black_box` 입력을 사용한다. 모든 구현이 checksum을 출력하므로 계산 결과를 관찰한다.",
             "- 빈 요청(-2 → 0)도 같은 프로세스에서 측정했다. 그 비용을 결과에서 빼지 않았다. 빠른 네이티브 작업에서는 이 IPC·호스트 처리 비용의 비중을 함께 봐야 한다.",
             "- cold peak working set은 개별 실행들의 최대값이다. warm peak는 JIT 코드·반복 할당·GC·준비 실행까지 포함한 프로세스 전체 최대값이므로 cold와 같은 수치로 해석하지 않는다.",
             "- CPython 3.12.10과 PyPy의 Python 3.12.15는 minor만 일치하고 micro는 다르다. RustPython은 Python 3.15 alpha 구현의 공식 pre-release이며 버전·호환성 조건까지 동일한 비교는 아니다.",
             "- CPython 3.15의 기본 JIT-off와 JIT-on은 같은 바이너리에서 `PYTHON_JIT=0/1`로 구분했고 `sys._jit.is_enabled()`를 확인했다. PyPy는 기본 트레이싱 JIT, RustPython의 JIT는 함수별 명시적 호출이다.",
             "- 두 스레드 케이스는 Python 쪽에 같은 `threading.Thread` 어댑터를 사용한다. 매 요청에서 두 worker를 만들고 합류하는 알고리즘을 유지한다. 이 결과를 1스레드 대비 병렬 확장률로 해석하지 않는다.",
             "- 딕셔너리·집합의 내부 해시/저장공간은 구현별로 다르다. Rust는 표준 HashMap/HashSet이며 딕셔너리 checksum은 순회 순서에 무관하다. 행렬 곱은 모두 같은 3중 반복이며 NumPy·BLAS를 쓰지 않는다.",
             "- 기존 6종 snapshot과 입력 크기·반복 driver가 다르다. 이전 수치와의 차이를 컴파일러 개선율로 계산하지 않는다. 빌드·설치 작업과 정식 측정은 겹치지 않았다.", "",
             "## 버전과 실행 모드", "", engine_table(data), "",
             "## 메모리·변동·빈 요청", "",
             "[CSV](comparison-times.csv)는 모든 모드의 중앙값·최솟값·최댓값·표준편차, cold/warm peak MiB, 빈 요청 중앙값과 실제 준비 실행 횟수/시간을 제공한다. [원본 JSON](comparison-latest.json)은 모든 실행값·순서·버전·환경·소스 및 실행 파일 SHA256·빌드 명령을 보존한다.", "",
             "| 케이스 | pyrustc cold/warm MiB | Rust cold/warm MiB | CPython 3.15 cold/warm MiB | PyPy cold/warm MiB | RustPython cold/warm MiB |", "|---|---:|---:|---:|---:|---:|"]
    for work in data["Workloads"]:
        recs = records(work)
        cells = []
        for eid in ("pyrustc", "rust", "cpython315", "pypy", "rustpython"):
            rec = recs[eid]
            cells.append(f"{rec['ColdPeakWorkingSetBytes']/2**20:.2f} / {rec['WarmPeakWorkingSetBytes']/2**20:.2f}" if rec["Status"] == "ok" else "미지원")
        lines.append("| " + work["Label"] + " | " + " | ".join(cells) + " |")
    lines += ["", "빈 요청 중앙값은 케이스별 프로세스에서 관측한 범위를 아래에 정리했다. `warm/noop`가 작을수록 IPC·호스트 비용의 영향을 특히 주의해야 한다. 빈 요청의 코드 경로·출력 길이는 kernel 요청과 완전히 같지 않으므로 오버헤드의 정확한 분해나 감산 근거로 사용하지 않는다.", "",
              "| 실행 모드 | noop 중앙값의 최소~최대 ms | 가장 작은 warm/noop | 해당 케이스 |", "|---|---:|---:|---|"]
    for eid in ORDER:
        values = [(w, records(w)[eid]) for w in data["Workloads"] if records(w)[eid]["Status"] == "ok"]
        if not values:
            continue
        noops = [rec["Noop"]["MedianMilliseconds"] for _, rec in values]
        nearest = min(values, key=lambda pair: pair[1]["Warm"]["MedianMilliseconds"] / pair[1]["Noop"]["MedianMilliseconds"])
        ratio = nearest[1]["Warm"]["MedianMilliseconds"] / nearest[1]["Noop"]["MedianMilliseconds"]
        lines.append(f"| {SHORT[eid]} | {min(noops):.3f} ~ {max(noops):.3f} | {ratio:.2f} | {nearest[0]['Label']} |")
    lines += ["", "## 네이티브 프로그램 빌드 시간", "",
              "아래는 기존 툴체인·의존성 캐시가 있는 상태에서 각 앱을 다시 컴파일한 초 단위 관측치다. compiler 전체 clean build 시간이 아니다.", "",
              f"컴파일러 준비 명령: {data['Build']['CompilerPreparationSeconds']:.3f}초. 같은 pyrustc 바이너리 SHA256: `{data['Build']['CompilerSha256']}`.", "",
              "| 케이스 | pyrustc cold 앱 s | Rust cold 앱 s | pyrustc warm 앱 s | Rust warm 앱 s |", "|---|---:|---:|---:|---:|"]
    builds = {(b["Workload"], b["Engine"], b["Mode"]): b for b in data["Build"]["Builds"]}
    for work in data["Workloads"]:
        cells = [f"{builds[(work['Name'], eid, mode)]['Seconds']:.3f}" for mode in ("Cold", "Warm") for eid in ("pyrustc", "rust")]
        lines.append("| " + work["Label"] + " | " + " | ".join(cells) + " |")
    lines += ["", "## RustPython 명시적 JIT의 미지원", "",
              "전체 kernel의 모든 선언 함수에 `__jit__()`를 요청했다. 컴파일 비지원은 아래처럼 그대로 남겼다. `function.contribution`만 컴파일되는 부분 성공을 전체 함수 호출 케이스의 JIT 성공으로 계산하지 않는다.", "",
              "| 케이스 | 상태/이유 |", "|---|---|"]
    for work in data["Workloads"]:
        rec = records(work)["rustpython-jit"]
        if rec["Status"] == "ok":
            reason = f"실행·checksum 검증 성공; warm {milliseconds(work, 'rustpython-jit', 'Warm'):.3f} ms"
        else:
            error = rec.get("Error", "")
            reason = next((line.strip() for line in error.splitlines() if "JitError:" in line), error.splitlines()[-1] if error else "미지원")
        lines.append(f"| {work['Label']} | {reason.replace('|', '/')} |")
    provenance = data.get("RuntimeProvenance", {})
    lines += ["", "## 재현", "", "```powershell", "pwsh -NoProfile -File scripts/setup-benchmark-runtimes.ps1",
              "py -3.15 scripts/compare-benchmarks.py all", "py -3.15 scripts/report-benchmark-comparison.py", "```", "",
              "설치는 프로젝트 `target/toolchain/bench-runtimes`에만 압축을 푼다. 기존 CPython 3.14·3.15 실행 파일은 Python launcher로 찾으며, 고정 Rust 툴체인 준비는 프로젝트 README를 따른다. 일반 사용자 PATH와 시스템 설치를 변경하지 않는다.", "",
              "- [실행 환경 출처·다운로드 검증](runtime-provenance.json)",
              "- [신규 4종 알고리즘·독립 검증식](workload-contracts.json)",
              "- [PyPy 공식 성능·준비 실행 안내](https://pypy.org/performance.html)",
              "- [CPython JIT 환경 변수](https://docs.python.org/3/using/cmdline.html#envvar-PYTHON_JIT)",
              f"- [RustPython 고정 pre-release](https://github.com/RustPython/RustPython/releases/tag/2026-12-07-main-111)",
              f"- [RustPython JIT API 소스]({provenance.get('RustPythonJitApiSource', 'https://github.com/RustPython/RustPython')})", "",
              f"원본 결과 JSON SHA256: `{evidence_sha}`. 측정 하네스 SHA256: `{data['HarnessSha256']}`.", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=ROOT / "target/benchmark-comparison/results.json")
    parser.add_argument("--output", type=Path, default=ROOT / "benchmarks")
    args = parser.parse_args()
    data = load(args.input)
    validate(data)
    args.output.mkdir(parents=True, exist_ok=True)
    evidence_sha = hashlib.sha256(args.input.read_bytes()).hexdigest().upper()
    shutil.copyfile(args.input, args.output / "comparison-latest.json")
    csv_report(data, args.output / "comparison-times.csv")
    for mode in ("Cold", "Warm"):
        svg_report(data, mode, args.output / f"comparison-{mode.lower()}.svg")
    (args.output / "COMPARISON.md").write_text(markdown(data, evidence_sha), encoding="utf-8")
    print(f"Generated report, CSV, two SVG charts and exact JSON copy in {args.output}")


if __name__ == "__main__":
    main()
