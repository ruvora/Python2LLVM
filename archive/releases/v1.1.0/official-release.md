# Python2LLVM v1.1.0

v1.1.0 adds a common Native compilation path for supported multi-module and packaged FastAPI services. The compiler analyzes routes, typed request and response models, dependencies, and shared state. It lowers the application through VerifiedMir to LLVM and links it with the prebuilt HTTP host. The existing order service uses its approved path.

The release targets Debian 12 Linux x86-64 and serves HTTP/1.1 over IPv4 loopback. The default concurrency policy is `preserve`. Projects can explicitly choose `sequential` for serialized application-state access. See the [installation guide](https://github.com/ruvora/Python2LLVM/blob/v1.1.0/docs/guides/getting-started.md), [compatibility guide](https://github.com/ruvora/Python2LLVM/blob/v1.1.0/docs/guides/compatibility.md), and [third-party notices](https://github.com/ruvora/Python2LLVM/blob/v1.1.0/third-party/NOTICES.md).

## Qualification

| Check | Result |
| --- | --- |
| Existing APP performance gates | 36/36 passed |
| Full Rust-relative matrix | 42/44 passed, two unresolved with release exceptions |
| Relative to v1.0.0 | 20/20 passed |
| Common ELF regression | 197/197 passed |
| Offline restoration | Compiler and common host matched, and 7/7 service ELFs matched byte for byte |
| Final 30-minute runs | 2,764,800 requests across A7-B, A8-A and A8-B, with zero unexpected errors or timeouts |

The release owner approved the following exceptions based on the submitted qualification evidence. Each gate retains its original result.

| Gate | CPU efficiency 95% confidence interval | Required lower bound | Qualification result |
| --- | --- | --- | --- |
| A8-A CPU vs practical Rust | 87.86–94.90% | ≥90% | `UNRESOLVED` |
| A8-B CPU vs practical Rust | 86.66–92.17% | ≥90% | `UNRESOLVED` |

These exceptions apply only to v1.1.0. The 90% CPU efficiency threshold stays in force. The original observations and verdicts are preserved, and neither exception is eligible as `EQUIVALENT` evidence in a later release.

[Final qualification and evidence](https://github.com/ruvora/Python2LLVM/blob/v1.1.0/docs/benchmarks/v1.1.0-r1-cpu-follow-up.md) · [Frozen asset identities](https://github.com/ruvora/Python2LLVM/blob/v1.1.0/archive/releases/v1.1.0/RELEASE-BASELINE.json)

## Downloads

- `python2llvm-v1.1.0-linux-x86_64.tar.gz` contains the Native and Hybrid-enabled installers, licenses, notices, and offline Native relinking inputs.
- `python2llvm-v1.1.0-source.zip` contains the tagged source tree.
- `SHA256SUMS` verifies both archives. Run `sha256sum -c SHA256SUMS` in the download directory.
