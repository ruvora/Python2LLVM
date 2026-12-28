# V181 FastAPI development experiments

The four-runtime APP01 and APP09 comparisons used the V181 development candidate before the 8-byte string-list slot change. V180-r1 remains the v1.0.0 release baseline.

The order and inventory examples exercise HTTP, routing, models, async calls, errors, shared state, and response transmission. A practical Rust service provides a comparison for the same request and state contracts. CPython and PyPy run the original application where the response contract matches.

## Four-runtime comparison for normal orders (APP01)

The workload sends valid order requests to `POST /v1/items/{item_id}` in the A7-A reference application. It exercises HTTP handling, request validation, the original endpoint, and response serialization. Values are medians from 32 rounds.

![APP01: request CPU time, peak RSS, p95 latency, and valid throughput across CPython, PyPy, Python2LLVM, and Rust](../../../docs/assets/benchmark-app01.png)

| Execution environment | CPU time / request (ms) ↓ | Peak RSS (MiB) ↓ | p95 latency (ms) ↓ | Valid throughput (req/s) ↑ |
| --- | ---: | ---: | ---: | ---: |
| CPython 3.14 | 0.987 | 52.38 | 615.567 | 769 |
| PyPy (Python 3.11) | 0.686 | 178.91 | 1,000.105 | 682 |
| **Python2LLVM (Native)** | **0.107** | **3.25** | **0.602** | **3,211** |
| Rust | 0.111 | 2.88 | 0.604 | 3,220 |

In this workload, Native used approximately 89% less CPU time per request than CPython and 84% less than PyPy. Its median valid throughput was approximately 4.2× CPython's and 4.7× PyPy's, and close to that of the Rust reference.

The p95 measurements include queueing from scheduled request time to response completion at a fixed offered load of 512 requests per second. Valid throughput is measured separately under saturation; the large p95 differences should not be interpreted as isolated endpoint execution speedups.

## Four-runtime comparison for mixed load (APP09)

This APP09 run used a **V181 development candidate before the 8-byte slot change**. Each runtime processed 172,800 requests during 30 minutes at 96 req/s over the external container network. CPU time includes request drain. Peak RSS includes the event state retained by the app.

![APP09 equal-workload comparison for CPython, PyPy, Python2LLVM Native, and practical Rust.](../../../docs/assets/benchmark-app09.png)

| Runtime | CPU per request | Peak RSS | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| CPython 3.14 | 2.230 ms | 53.93 MiB | 6.749 ms | 20.794 ms |
| PyPy 3.11 | 1.852 ms | 280.96 MiB | 5.018 ms | 26.879 ms |
| pyrustc Native | 0.245 ms | 7.75 MiB | 1.146 ms | 2.450 ms |
| Practical Rust | 0.254 ms | 5.88 MiB | 1.151 ms | 2.374 ms |

CPython used about 9.1 times as much CPU per completed request. pyrustc used 85.6% less peak RSS than CPython. These measurements are for the stated workload and offered rate. Eligible throughput comes from separate saturation runs. The four-runtime set has its own compatibility rules, including a three-runtime comparison for the full APP02 error corpus. [V181 measurement design](../design/architecture-design-v181/00-ipv4-and-comparison.md)

## V180-r1 approved baseline

The official Debian 12 x86-64 baseline passed all **36** service gates across APP01–APP09. The table shows the weakest relevant 95% confidence bound across those workloads.

| Metric | Bound | Gate |
| --- | ---: | ---: |
| CPU efficiency, lower | 93.00% | ≥90% |
| Peak RSS ratio, upper | 118.52% | ≤120% |
| p95 ratio, upper | 108.53% | ≤120% |
| Valid throughput ratio, lower | 98.96% | ≥90% |

The official V180 mixed-load run completed 921,600 requests at 512 req/s in 30 minutes, with zero response mismatches or timeouts. [Approved release record](../../releases/v1.0.0/official-release.md)

## V181 streaming candidate

The 8-byte-slot candidate was measured for APP04, APP08, and APP09. Each workload used 32 paired Native and Rust rounds. The 12 affected gates all passed. The APP04 peak RSS ratio upper bound moved from 125.00% to 89.04%.

Each cell below is a paired 95% confidence interval, in percent. CPU efficiency is Rust CPU time per request divided by pyrustc CPU time per request. RSS, p95, and throughput ratios divide pyrustc by Rust. Pass thresholds use the lower bound for CPU and throughput and the upper bound for RSS and p95.

| Workload | Evidence | Pairs | CPU efficiency ≥90% | Peak RSS ≤120% | p95 ≤120% | Valid throughput ≥90% |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| APP01 Normal orders | Previous candidate | 32 | 100.87–105.72 | 113.04–113.04 | 92.74–111.14 | 98.85–103.47 |
| APP02 Validation errors | Previous candidate | 30 | 98.48–101.41 | 112.50–112.50 | 70.35–103.10 | 97.65–100.43 |
| APP03 Authentication | Previous candidate | 32 | 97.64–102.15 | 113.04–117.39 | 96.47–114.48 | 98.73–101.26 |
| APP04 Streaming | 8-byte candidate | 32 | 95.93–103.07 | 86.66–89.04 | 93.07–103.17 | 95.95–100.69 |
| APP05 Stock and reservation | Previous candidate | 32 | 93.11–105.06 | 108.70–109.09 | 33.88–107.36 | 99.22–102.89 |
| APP06 Concurrent reservations | Previous candidate | 32 | 92.31–101.01 | 108.70–108.70 | **52.72–221.98 · unresolved** | 97.80–100.05 |
| APP07 Mixed inventory traffic | Previous candidate | 32 | 95.30–100.86 | 108.70–109.09 | **60.02–183.89 · unresolved** | 98.88–101.56 |
| APP08 Slow connection and cancellation | 8-byte candidate | 32 | 102.58–103.15 | 104.35–108.89 | 96.94–100.14 | 99.52–101.45 |
| APP09 Mixed service traffic | 8-byte candidate | 32 | 99.93–103.83 | 103.57–107.41 | 90.42–112.07 | 97.31–101.58 |

The 12 current-candidate passes and the 22 previous-candidate passes retain separate evidence status. Final carry-forward review for the 22 was pending when development ended. APP06 and APP07 p95 values come from the prior confirmation batch. The later same-binary A/A trials did not meet the prespecified stability condition, so no final p95 comparison followed. The four-runtime 30-minute test predates the slot change. V181's official release is on hold.

## Inspect or reproduce the result analysis

The V181 review bundle's `03-benchmark.zip` preserves the `review/APP-gates.csv` evidence index, the original candidate samples, and the frozen procedure. `04-artifacts.zip` contains the candidate and comparator ELF files and the V180-r1 baseline records. See `START-HERE.md` in each review archive for the included evidence. Historical request-level data outside the selected review files is kept with the full review archive.

The following command records the original V181 review procedure. Use it with that review archive and its matching source checkout, which supplies `scripts/v181/report-bench.py`.

```sh
case_dir=target/native-v181/a4/s08-s09-01/stream-regressions/APP04
python3 scripts/v181/report-bench.py "$case_dir/plan.json" APP04 "$case_dir"
```

The official comparison matches request inputs, arrival and connection settings, and expected responses and state transitions. The saturation procedure counts responses that meet the workload contract. Independent comparison batches preserve their own sample counts and confidence intervals. [V179 workload definitions](../design/architecture-design-v179/00-service-performance.md) · [V181 external-network protocol](../design/architecture-design-v181/00-ipv4-and-comparison.md)
