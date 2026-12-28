"""Audit completed APP samples and render the V179 baseline review in Korean."""

from argparse import ArgumentParser
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
RUNNER = runpy.run_path(str(HERE / "measure-v179-app-gates.py"))
Q = RUNNER["Q"]
load = RUNNER["load"]
LABELS = {
    "APP01": "A7-A 정상 주문", "APP02": "A7-A 검증 오류", "APP03": "A7-A 인증",
    "APP04": "A7-A 스트리밍", "APP05": "A7-B 조회·예약", "APP06": "A7-B 동시 예약",
    "APP07": "A7-B 혼합 부하", "APP08": "느린 연결·취소", "APP09": "전체 서비스 혼합 부하",
}
METRICS = ("cpu", "rss", "p95", "throughput")


def confirm_arm(phases, protocol, arm):
    assert set(phases) == set(protocol["conditions"]), "phase set"
    for phase, record in phases.items():
        requests, workers, rate = protocol["conditions"][phase]
        assert record["arm"] == arm and record["workload"] == protocol["gate"], phase
        assert (record["requests"], record["workers"], record["rate"]) == (requests, workers, rate), phase
        observations = record["request_samples"]
        assert len(observations) == requests
        if protocol["gate"] == "APP08":
            latencies = observations
            assert record["intentional_cancels"] * 16 == requests
        else:
            latencies = [row["latency_ns"] for row in observations if row["outcome"] == "valid"]
            assert dict(Counter(row["outcome"] for row in observations)) == record["outcomes"]
        assert len(latencies) == record["valid"], phase
        assert RUNNER["P"]["summarize"](latencies) == record["latency"], phase


def audit(path, lock_path, lock, approved):
    proof = load(path / "results.json")
    config_path = path / "protocol.json"
    protocol = load(config_path)
    gate = protocol["gate"]
    assert proof["gate"] == gate == path.name
    assert proof["protocol"] == Q["sha"](config_path) and protocol["lock"] == Q["sha"](lock_path)
    assert protocol["termination_order_requalification"] == approved["sha"]
    assert protocol["elf"] == approved["elf"]
    spec = lock["workloads"][gate]
    assert protocol["stock_fixture"] == spec.get("state")
    assert protocol["conditions"] == {name: list(value) for name, value in RUNNER["conditions"](spec).items()}
    schedule = [["native", "rust"] if order == "native_first" else ["rust", "native"]
                for order in lock["timing"]["order"]]
    assert protocol["schedule"] == schedule and len(schedule) == lock["timing"]["pairs"]
    digest = sha256()
    pairs = []
    with (path / "samples.jsonl").open("rb") as stream:
        for index, order in enumerate(schedule, 1):
            paired = {}
            for arm in order:
                line = next(stream)
                digest.update(line)
                sample = json.loads(line)
                assert sample["round"] == index and sample["arm"] == arm
                confirm_arm(sample["phases"], protocol, arm)
                paired[arm] = RUNNER["score"](sample["phases"], spec)
            pairs.append(paired)
        line = next(stream)
        digest.update(line)
        cp = json.loads(line)
        assert cp["arm"] == "cpython" and cp["classification"] == "informational"
        confirm_arm(cp["phases"], protocol, "cpython")
        assert RUNNER["score"](cp["phases"], spec) == proof["cpython_informational"]
        assert not stream.read(1), "extra measurement rows"
    assert digest.hexdigest() == proof["samples"]
    assert pairs == proof["paired"]
    assert RUNNER["verdicts"](pairs, lock["limits"]) == proof["gates"]
    return proof


def cell(gate):
    bounds = gate["interval"] if "interval" in gate else gate["ci95"]
    if bounds is None:
        return gate["verdict"]
    low, high = bounds
    return f"{low:.2%}~{high:.2%} · {gate['verdict']}"


def write_report(args, lock, proofs, incomplete):
    counts = Counter(gate["verdict"] for result in proofs.values() for gate in result["gates"].values())
    b10_path = ROOT / "target/native-v179/a3/b10-01/results.json"
    b10 = load(b10_path)["cpu"]
    native = lock["inputs"]["elf"]["native"]
    status = "동결 후보 정식 APP 비교 종료" if args.exit_code == 0 and len(proofs) == 9 else "동결 후보 정식 APP 비교 일부 완료"
    lines = [
        "# V179 S09 기준 후보 서비스 정량 검증 보고", "",
        f"**{status}.** 원표본을 재계산한 워크로드는 {len(proofs)}/9개다. "
        f"36개 정량 항목은 PASS {counts['PASS']}건, FAIL {counts['FAIL']}건, "
        f"UNRESOLVED {counts['UNRESOLVED']}건, 원표본 검증 미완료 {36 - sum(counts.values())}건이다.",
        "공식 개발 기준선은 V178 S09다. 이 문서는 a2 동결 후보의 APP 비교 결과를 보고한다.", "",
        "## 1. 정식 측정과 개별 판정", "",
        f"측정 프로세스 종료 코드 {args.exit_code}. 워크로드별 Native·실용 Rust {lock['timing']['pairs']}쌍을 "
        "사전 확정 순서로 실행했다. 고정 도착률은 512req/s이며, 유효 처리량의 포화 동시성은 1·4·16이다. "
        "정상 응답과 기대한 오류는 응답 계약 일치 시 유효로 집계한다. CPython은 의미론 기준이며 성능은 참고로 기록했다.", "",
        "CPU와 유효 처리량은 95% 신뢰구간 하한 ≥90%, 최대 RSS와 p95 지연은 상한 ≤120%를 적용한다. "
        "CPU 효율은 Rust/Native 순 CPU 시간, 나머지 지표는 Native/Rust 비율이다.", "",
        "| 워크로드 | CPU 효율 | 최대 RSS | p95 지연 | 유효 처리량 |",
        "| --- | --- | --- | --- | --- |",
    ]
    for gate, label in LABELS.items():
        result = proofs.get(gate)
        values = [cell(result["gates"][name]) for name in METRICS] if result else ["검증 미완료"] * 4
        lines.append(f"| {gate} {label} | " + " | ".join(values) + " |")
    if incomplete:
        lines.extend(["", "미완료 또는 검증 불일치", ""])
        lines.extend(f"- {gate} — {message}" for gate, message in incomplete.items())
    misses = [f"{name} {metric} {row['gates'][metric]['verdict']}"
              for name, row in proofs.items() for metric in METRICS if row["gates"][metric]["verdict"] != "PASS"]
    lines.extend(["", "## 2. 결과 해석과 릴리스 상태", ""])
    if misses:
        lines.append("실측 후속 검토 항목은 " + ", ".join(misses) + "이다.")
    lines.extend([
        f"B10의 같은 저장소 Rust 대비 CPU 효율은 {cell(b10)}이다. "
        "승인 입력 100만 건, 30쌍 기록을 연결했고 기존 V171 예외는 보존한다.", "",
        "APP08 진단은 요청별 T0~T5를 직접 기록했다. 긴 꼬리 표본은 전송 시작과 서버 처리 시작 사이에서 두드러졌다. "
        "공식 p95는 예정 요청부터 수신 완료까지의 지연으로 판정한다.", "",
        "APP09의 별도 스트림 2,048건 진단에서는 세 실행군이 이벤트 8,192개의 내용과 순서를 보존했다. "
        "Native 이벤트 슬롯 버퍼 485,520B와 이벤트 소유 문자열 493,568B를 확인했다. "
        "최대 RSS에는 앱 수명 상태를 포함한다.", "",
        "최종 후보의 30분 안정성, 변경 영향 회귀, 오프라인 복원 및 공식 릴리스는 별도 판정 대상이다.", "",
        "## 3. 증거 체크섬", "",
        f"- a1 측정 규약 `{Q['sha'](args.lock)}`",
        f"- 재자격 검증 기록 `{Q['sha'](args.qualification / 'qualification.json')}`",
        f"- V178 S09 A7-A ELF `{native['a7a']}`",
        f"- V178 S09 A7-B ELF `{native['a7b']}`",
        f"- B10 재측정 `{Q['sha'](b10_path)}`", "",
        "| 워크로드 | 실행 규약 SHA-256 | 원표본 SHA-256 |",
        "| --- | --- | --- |",
    ])
    lines.extend(f"| {gate} | `{result['protocol']}` | `{result['samples']}` |" for gate, result in proofs.items())
    args.output.parent.mkdir(parents=True, exist_ok=True)
    temporary = args.output.with_suffix(".md.tmp")
    temporary.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    temporary.replace(args.output)
    return counts


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("lock", type=Path)
    parser.add_argument("qualification", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--exit-code", type=int, required=True)
    args = parser.parse_args()
    lock = load(args.lock)
    qualification = args.qualification / "qualification.json"
    approved = {"sha": Q["sha"](qualification), "elf": load(qualification)["elf"]}
    proofs = {}
    incomplete = {}
    for gate in LABELS:
        path = args.run / gate
        if not (path / "results.json").is_file():
            incomplete[gate] = "완료 결과 파일 없음"
            continue
        try:
            proofs[gate] = audit(path, args.lock, lock, approved)
        except (AssertionError, KeyError, ValueError, OSError, StopIteration) as error:
            incomplete[gate] = f"원표본 대조 오류 ({error or type(error).__name__})"
    if args.exit_code != 0:
        log = args.run / "worker-exit.log"
        if log.exists():
            last = next((line for line in reversed(log.read_text(encoding="utf-8", errors="replace").splitlines())
                         if line.strip()), "").replace(chr(96), "'")
            incomplete["측정 프로세스"] = f"종료 코드 {args.exit_code}. 마지막 로그 {last[:200]}"
    counts = write_report(args, lock, proofs, incomplete)
    print(json.dumps({"replayed": len(proofs), "counts": counts, "incomplete": incomplete,
                      "report_sha256": Q["sha"](args.output)}, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
