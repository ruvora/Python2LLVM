# v1.4.0 final integration evidence

The integrated release candidate satisfies **80/80 quantitative gates** with
zero performance exceptions. The official baseline is v1.3.0 pending final
release approval.

| Scope | Measured PASS | EQUIVALENT | Satisfied |
| --- | ---: | ---: | ---: |
| Rust-relative loopback | 20 | 24 | 44/44 |
| v1.3.0-relative loopback | 6 | 14 | 20/20 |
| External IPv4 | 8 | 4 | 12/12 |
| PostgreSQL | 4 | 0 | 4/4 |
| Total | 38 | 42 | 80/80 |

[Final gate table](gate-results.json) · [Paired ratios](paired-ratios.json) ·
[Impact audit](final-impact.json) · [Original r1 record](../gate-results.json)

## PostgreSQL confirmation

| App metric against practical Rust | Accepted 95% interval | Result |
| --- | ---: | --- |
| CPU efficiency | 93.63–94.93% | PASS |
| Peak RSS | 114.81–119.23% | PASS |
| p95 latency | 101.21–102.42% | PASS |
| Valid throughput | 98.45–99.22% | PASS |

The first batch supplied CPU, p95 and throughput. Its RSS interval was
116.95–121.15% and remains on record as UNRESOLVED. The independent RSS batch
cleared A/A at 8/8 for CPU and p95, ran 30 pairs, and passed the 120% upper
bound. The raw files and paired ratios for each batch retain their separate
identities. The published ratios reproduced all 38 newly measured intervals
and decisions using the frozen bootstrap.

[First batch](postgresql-first-score.json) ·
[Confirmation batch](postgresql-confirmation-score.json) ·
[Independent RSS reconstruction](postgresql-rss-recalculation.json) ·
[Frozen measurement plan](postgresql-plan.json)

The [raw confirmation archive manifest](raw-confirmation-archive.json) gives
the hash of the retained archive and the
[member checksum list](raw-confirmation-samples.sha256) identifies each
compressed sample. The archive contains the original APP05 and APP07 loopback
confirmation samples and both compact PostgreSQL batches. The earlier r1
sample indices, eligibility failures and performance failures remain in the
[initial evidence](../results.md).

## Installer and ELF identity

The [candidate freeze](candidate-freeze.json) records the Native and Hybrid
installer manifests and the eight application ELFs. Both installers reproduce
PostgreSQL as
`5b08e653785501641d0513eeb902e358483761f0e3e7dd6fcd2647adc274af89`.
All seven prior service ELFs match their measured binaries for both installer
profiles. The compiler, LLVM 19 library, Legacy host and plain HTTP host also
match the previously tested bytes. The compiler digest matches the
[197/197 common ELF audit](common-elf-regression.json). The specialized I/O
host was checked on the installed TCP and lifespan paths.

The [PostgreSQL build freeze](postgresql-build-freeze.json) contains the training
profile, source and toolchain hashes. The installer packages the pinned LLD and
matching LLVM library for PostgreSQL builds. Generated PostgreSQL ELFs use
`DT_RELR` and require a loader that exposes `GLIBC_ABI_DT_RELR`. Validation
covers Debian 12 x86-64 with glibc 2.36, including execution on a minimal image
with no CPython or build tools.

The byte-for-byte source rebuild mounts the checkout at `/source` and the
offline Cargo registry at `/usr/local/cargo/registry`. Rust retains source
paths from that registry in the resulting ELF.

## Offline restoration and safety

The [offline restoration receipt](installer-verification.json) verifies a
clean source rebuild and **16/16 matching installed ELFs** across Native and
Hybrid. Both profiles passed the cold v1.3.0 rollback and the PostgreSQL cache
miss and hit checks. The [relink receipt](relink-verification.txt) records a
separate build from the extracted source kit using its offline registry seed.
The staged package and source archive have public
[distribution checksums](distribution-SHA256SUMS).

The original PostgreSQL application passed
[9/9 TCP responses and the final database state](final-adoption.json). The
[runtime suite](final-sdk.log) passed 14/14 TCP comparisons, cancellation,
connection recovery, transaction cleanup, and acknowledged or lost COMMIT
response cases. The [adoption sanitizer](final-adoption-asan.log) and
[SDK sanitizer](final-sdk-asan.log) passed with allocation failure injection.
The [installed asynchronous I/O suite](final-async-io.log) passed 8/8
comparisons and confirmed the lifespan and TCP readiness boundary.

The [PostgreSQL soak](postgresql-soak.json) used the approved ELF and the
frozen plan at 512 requests per second. It verified all 921,600 responses
and the final database state over 30 minutes, with zero unexpected errors.
The peak application RSS was 3,968 KiB. The
[restoration record](postgresql-restored.json) confirms removal of the
temporary CPU partition.

[Evidence checksums](receipts.sha256)
