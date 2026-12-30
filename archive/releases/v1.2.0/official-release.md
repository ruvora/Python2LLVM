# Python2LLVM v1.2.0

Python2LLVM v1.2.0 extends Native FastAPI compilation to supported local namespace packages, bounded application lifespan, and statically resolved async single-yield dependencies with function and request scope. The common Native HTTP host uses ThinLTO.

The release targets Debian 12 Linux x86-64. Native services accept HTTP/1.1 over IPv4 loopback. See the [installation guide](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/docs/guides/getting-started.md) and [compatibility guide](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/docs/guides/compatibility.md) for verified runtime and application patterns.

## Qualification

| Check | Result |
| --- | --- |
| Existing APP performance gates | 36/36 passed |
| Full Rust-relative matrix | 44/44 passed, zero performance exceptions |
| Relative to v1.1.0 | 20/20 passed |
| Common ELF regression | 197/197 equivalent |
| Final 30-minute runs | 2,764,800 requests, zero unexpected errors |
| Published installer identity | Both profiles contain the approved ThinLTO host. Seven offline service builds per profile matched the approved ELF digests. |

A8-A CPU efficiency passed at 90.97–91.63% and A8-B passed at 94.06–94.57%, using 95% paired confidence intervals and the 90% lower-bound requirement. [S01 report](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/docs/benchmarks/v1.2.0-r1-s01.md) · [Release baseline](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/archive/releases/v1.2.0/RELEASE-BASELINE.json)

## Downloads

- `python2llvm-v1.2.0-linux-x86_64.tar.gz` contains the Native and Hybrid-enabled installers, licenses, notices, and the offline Native relinking kit.
- `python2llvm-v1.2.0-source.zip` contains the tagged source tree.
- `SHA256SUMS` verifies both archives. Run `sha256sum -c SHA256SUMS` in the download directory.

[Third-party notices](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/third-party/NOTICES.md) · [Offline relinking instructions](https://github.com/ruvora/Python2LLVM/blob/v1.2.0/third-party/relink/v1.2.0.md)
