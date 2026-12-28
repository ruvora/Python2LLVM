# Changelog

## v1.0.0 publication package

- Prepared the Python2LLVM release package from V180-r1, including a bilingual introduction, a runnable CLI example, and the validated order and inventory service examples.
- Added separate guides for installation, compatibility, architecture, and benchmark evidence.

## V181 development candidate

- Added external IPv4 binding in the candidate transport host while preserving the loopback configuration.
- Compared the service workloads across CPython, PyPy, pyrustc, and practical Rust where the request contracts matched.
- Added the verified 8-byte whole-string slot selection. APP04, APP08, and APP09 passed their 12 affected performance gates.
- Development ended with APP06 and APP07 p95 unresolved and the official release on hold. [Candidate results](docs/benchmarks.md#v181-streaming-candidate)

## V180-r1 approved baseline

- Provided the Linux x86-64 installer, public `check` and `build` commands, project configuration, diagnostics, cache reuse, and rollback.
- Validated both Native and Hybrid profiles and the public Native builds of the order and inventory services.
- Passed 36 service performance gates and the approved release and restoration checks. [Release record](docs/architecture-design-v180/02-official-release.md)
