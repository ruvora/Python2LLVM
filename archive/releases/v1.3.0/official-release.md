# Python2LLVM v1.3.0

Python2LLVM v1.3.0 expands Native compilation for existing FastAPI projects and supports opt-in IPv4 deployment for both Native HTTP hosts. The release targets Debian 12 Linux x86-64.

- Static service analysis resolves eligible locked pure-Python dependencies and their transitive imports. Supported additions include mixed integer and floating-point comparisons, `AsyncContextManager` aliases and `base64.b64encode(bytes)`.
- Statically resolved nested async functions can suspend and resume at multiple supported checkpoints. Qualification covers cancellation, cleanup and allocation failures.
- Native service launchers default to IPv4 loopback. Use `--listen IPV4:PORT` to bind an assigned IPv4 address or `0.0.0.0` to listen on all IPv4 interfaces.
- Adoption checks cover the pinned FastAPI Calculator and hello-fastapi projects, the multi-module fixture, and offline installation and rollback.

## Qualification

| Check | Result |
| --- | --- |
| Rust-relative loopback performance | 44/44 passed |
| Rust-relative external IPv4 performance | 12/12 passed |
| Relative to v1.2.0 | 20/20 passed |
| Performance exceptions | 0 |
| Common ELF regression | 197/197 matched |
| Offline Native and Hybrid ELF rebuilds | 14/14 matched |
| Four 30-minute service runs | 3,686,400 requests, zero unexpected errors |
| Failure injection, sanitizers, rollback and offline relink | Passed |

APP06 and APP07 completed 32 pairs each in the external IPv4 retry. Their p95 upper confidence bounds were 101.33% and 100.38% of practical Rust, respectively. [Final qualification](https://github.com/ruvora/Python2LLVM/blob/v1.3.0/docs/benchmarks/v1.3.0-r1.md) · [Release baseline](https://github.com/ruvora/Python2LLVM/blob/v1.3.0/archive/releases/v1.3.0/RELEASE-BASELINE.json)

## Downloads

- `python2llvm-v1.3.0-linux-x86_64.tar.gz` contains both installers, licenses, third-party notices and the offline relinking kit.
- `python2llvm-v1.3.0-source.tar.gz` preserves the frozen product source at `8907f127d9a5e99879a059d9dfe78f99dec94086`. The v1.3.0 Git tag also records qualification and release documentation.
- Run `sha256sum -c SHA256SUMS` from the download directory to verify the two assets.

[Install and deploy](https://github.com/ruvora/Python2LLVM/blob/v1.3.0/docs/guides/getting-started.md) · [Compatibility](https://github.com/ruvora/Python2LLVM/blob/v1.3.0/docs/guides/compatibility.md) · [Offline relinking](https://github.com/ruvora/Python2LLVM/blob/v1.3.0/third-party/relink/v1.3.0.md)

v1.3.0 development is closed. [Approval PR](https://github.com/ruvora/Python2LLVM/pull/20) · [Approval CI](https://github.com/ruvora/Python2LLVM/actions/runs/52900250996)
