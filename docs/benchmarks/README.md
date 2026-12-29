# Service benchmarks

[v1.1.0 qualification](../../archive/releases/v1.1.0/official-release.md) records 42/44 Rust-relative gates and two release-only CPU exceptions. [Final measurements](v1.1.0-r1-cpu-follow-up.md) preserve the original verdicts.

## v1.0.0 approved baseline

The V180-r1 baseline on Debian 12 x86-64 passed **36/36** service performance gates across APP01–APP09. The comparison uses practical Rust services with equivalent request and state contracts. CPython provides the behavioral reference for the original FastAPI applications.

| Metric | Worst 95% confidence bound | Passing threshold |
| --- | ---: | ---: |
| CPU efficiency, Rust CPU time ÷ Native CPU time | Lower 93.00% | ≥90% |
| Peak RSS ratio, Native ÷ Rust | Upper 118.52% | ≤120% |
| p95 latency ratio, Native ÷ Rust | Upper 108.53% | ≤120% |
| Valid throughput ratio, Native ÷ Rust | Lower 98.96% | ≥90% |

A separate 30-minute mixed-load run completed 921,600 requests at 512 requests per second, with zero response mismatches or timeouts. The measurements describe the validated service workloads and their recorded test conditions. [Release decision](../../archive/releases/v1.0.0/official-release.md) · [Release audit](../../archive/releases/v1.0.0/evidence/final-audit.json) · [Workload and measurement design](../../archive/pre-1.0.0/design/architecture-design-v179/00-service-performance.md)

## v1.1.0 release candidate

The [v1.1.0-r1 qualification record](v1.1.0-r1.md) documents the candidate, comparison inputs, and status of each measurement. The approved v1.0.0 results above remain the release reference during qualification.

The [stabilization record](v1.1.0-r1-stabilization.md) covers the independent confirmation batches and tracks which results apply to each executable set.

The [isolated confirmation](v1.1.0-r1-isolated-confirmation.md) records the first isolated candidate. The [CPU follow-up and final checks](v1.1.0-r1-cpu-follow-up.md) cover the subsequent frozen candidate and its release decision.

## Development experiments

The [V181 evaluation](../../archive/pre-1.0.0/experiments/v181-service-benchmarks.md) contains the four-runtime comparisons, streaming representation results, and unresolved latency results. It records candidate measurements separately from the v1.0.0 release evidence.
