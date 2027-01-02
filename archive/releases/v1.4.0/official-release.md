# Python2LLVM v1.4.0

Python2LLVM v1.4.0 adds asynchronous I/O and PostgreSQL integration for
Native services on Debian 12 Linux x86-64.

- The Native host owns bounded timer and IPv4 TCP operations, enforces
  deadlines, and resumes or cancels the verified application frame.
- The PostgreSQL SDK supports typed prepared statements, pooled leases and
  transaction cleanup. The bounded static asyncpg integration builds the
  pinned upstream users service and preserves its supported startup migrations.
- PostgreSQL deployments use explicit non-TLS transport on a trusted or
  isolated network. Generated PostgreSQL ELFs use `DT_RELR` and require a
  glibc loader exposing `GLIBC_ABI_DT_RELR`. The validated loader is glibc 2.36
  on Debian 12 x86-64.

## Qualification

| Check | Result |
| --- | --- |
| Rust-relative loopback | 44/44 passed |
| v1.3.0-relative regression | 20/20 passed |
| External IPv4 | 12/12 passed |
| PostgreSQL | 4/4 passed |
| Total quantitative gates | 80/80, with 38 measured passes and 42 equivalent results |
| Performance exceptions | 0 |
| Common ELF regression | 197/197 |
| Offline Native and Hybrid ELF rebuilds | 16/16 |
| PostgreSQL 30-minute stability | 921,600 requests and zero unexpected errors |
| Approved PR and release-branch CI | 6/6 passed |
| Post-merge main CI | 3/3 passed |

The PostgreSQL peak application RSS was 114.81–119.23% of practical Rust
at 95% confidence. The accepted upper bound is 120%. The initial unresolved
batch and the independent confirmation remain separately recorded.

[Final qualification](https://github.com/ruvora/Python2LLVM/blob/v1.4.0/docs/benchmarks/evidence/v1.4.0/r1/final/README.md) ·
[Release baseline](https://github.com/ruvora/Python2LLVM/blob/v1.4.0/archive/releases/v1.4.0/RELEASE-BASELINE.json)

## Downloads

- `python2llvm-v1.4.0-linux-x86_64.tar.gz` contains both installers, the pinned
  PostgreSQL link tools, and the offline relink kit.
- `python2llvm-v1.4.0-source.tar.gz` preserves the frozen product source at
  `a5591e2e3fb4a793141ef542db5dcfc7603776dc`. The v1.4.0 tag includes the
  qualification and publication records.
- Run `sha256sum -c SHA256SUMS` in the download directory to check both
  archives.

[Install and deploy](https://github.com/ruvora/Python2LLVM/blob/v1.4.0/docs/guides/getting-started.md) ·
[Supported features](https://github.com/ruvora/Python2LLVM/blob/v1.4.0/docs/guides/compatibility.md#v140) ·
[Offline relinking](https://github.com/ruvora/Python2LLVM/blob/v1.4.0/third-party/relink/v1.4.0.md)

v1.4.0 development is closed. [Approval PR](https://github.com/ruvora/Python2LLVM/pull/26) ·
[Post-merge CI](https://github.com/ruvora/Python2LLVM/actions/runs/53240295195)
