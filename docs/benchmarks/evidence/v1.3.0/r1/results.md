# v1.3.0-r1 qualification results

Frozen product source `8907f127d9a5e99879a059d9dfe78f99dec94086`.
Counts derive from the completed records. Release approval remains pending.

| Check | Result |
| --- | --- |
| Rust-relative loopback | 44 PASS |
| v1.2.0-relative loopback | 20 PASS |
| External APP01 | cpu PASS, rss PASS, p95 PASS, throughput PASS |
| External APP06 | ERROR |
| External APP07 | ERROR |
| Common ELF audit | 197/197 |
| Offline installer rebuilds | 14/14 |
| Stability | 3,686,400 scheduled requests across 4 services, 0 unexpected |
| Standalone runner | complete |
| Distribution runner | complete |
| Safety runner | complete |
| External runner | error |
| Stability runner | complete |

[Gate decisions and checksums](final-evidence.json).
