# Python2LLVM

Python2LLVM is an ahead-of-time (AOT) compiler for a statically typed subset of Python. It compiles supported Python programs and selected FastAPI applications into native Linux executables that run without CPython.

The project is motivated by a simple question: how much of the cost of running a Python application can be moved from runtime to compile time? Python2LLVM analyzes types, calls, storage representations, and object lifetimes before generating executable code. The intention is to retain Python as a practical way to write applications while approaching the execution efficiency of equivalent Rust programs.

- [Getting started](#getting-started)
- [Architecture](#architecture)
- [Performance](#performance)
- [Limitations](#limitations)
- [Documentation](#documentation)

## Goals

- **Native execution.** Generate executable machine code for supported Python programs rather than requiring a Python interpreter on the deployment target.
- **Semantic preservation.** Preserve the behavior of supported programs, including evaluation order, exceptions, shared state, and resource cleanup, within the documented language contract.
- **Efficient representations.** Use compile-time information about types, ownership, and lifetimes to reduce dynamic dispatch, allocation, copying, and memory overhead.
- **Practical applications.** Support real application workloads, including typed data processing, multi-module CLI programs, and selected FastAPI services.

## Overview

Python2LLVM provides two explicitly selected compilation profiles. Both produce Linux executables; they differ in the program representations and runtime support they use.

```mermaid
flowchart TD
    Source["Python source + project configuration"] --> Profile{"Build profile"}
    Profile -->|Native| Native["Static analysis and VerifiedMir"]
    Profile -->|Hybrid| Hybrid["Compatibility compiler driver"]
    Native --> LLVM["Direct LLVM code generation"]
    Hybrid --> Compat["Compatibility code and runtime"]
    LLVM --> NativeELF["Native ELF"]
    Compat --> HybridELF["Hybrid ELF"]
```

| Profile | Description |
| --- | --- |
| Native | A statically analyzed compilation path that lowers verified intermediate representation directly to LLVM. Unsupported constructs produce a diagnostic rather than silently falling back to a Python interpreter. |
| Hybrid | A separate, explicitly selected compatibility path using a Rust-based compiler driver and compatibility runtime. It supports selected Python workloads beyond the Native profile. |

Native FastAPI compilation incorporates supported routes and user functions into the generated application code. A prebuilt HTTP transport host provides the network and request-execution boundary. The compiler preserves the supported application's request binding, response contracts, and lifetime behavior.

The `v1.0.0` release package is based on the approved V180-r1 build, with Native compiler engine 0.176.0. The validated platform is Debian 12 on Linux x86-64. The approved installer uses `pyrustc` as the command and `pyrustc.toml` as the project configuration filename.

## Architecture

### Native compilation pipeline

The Native compilation path separates source analysis, representation and lifetime decisions, and machine-code generation. The verifier is the boundary between compiler analysis and LLVM lowering.

```mermaid
flowchart TD
    subgraph Frontend["Source analysis"]
        Source["Python modules and project configuration"] --> HIR["HIR: typed program operations"]
    end
    subgraph Middle["Program analysis"]
        HIR --> MIR["MIR: control flow, calls and value representations"]
        MIR --> Analysis["Storage, ownership and lifetime analysis"]
        Analysis --> Verify["VerifiedMir: check lowering invariants"]
    end
    Verify -->|Accepted| LLVM["LLVM IR"]
    Verify -->|Rejected| Diagnostic["Compiler diagnostic"]
    subgraph Backend["Code generation and linking"]
        LLVM --> Object["LLVM optimization and object code"]
        Object --> Link["Native linker"]
        Runtime["Native runtime support"] --> Link
        Host["Prebuilt HTTP host for services"] --> Link
        Link --> ELF["Linux ELF executable"]
    end
```

| Stage | Responsibility |
| --- | --- |
| HIR (high-level intermediate representation) | Represent typed program operations and supported source constructs. |
| MIR (mid-level intermediate representation) | Make control flow, calls, storage, and value operations explicit. |
| Analysis and VerifiedMir | Select and check value representations, ownership, lifetime, and supported suspension and cleanup paths. |
| LLVM backend | Lower verified operations directly to LLVM IR and generate object code. |
| Linker | Combine generated objects with the required runtime support and, for services, the prebuilt HTTP host. |

For a small typed function, the important transformation is not just Python syntax into LLVM syntax. A supported Python integer argument can be represented as a native signed 64-bit value, and a statically resolved call can use a direct native calling convention rather than a general interpreter dispatch.

```mermaid
flowchart LR
    A["Python: return value + 2"] --> B["Typed IR: signed i64 input and result"]
    B --> C["Verified native operations and error semantics"]
    C --> D["LLVM lowering and machine code"]
```

This diagram illustrates the representation change in the Getting started example below, rather than reproducing a particular compiler dump. The compiler must still enforce the supported integer and error semantics.

The Native backend does not generate Rust source or invoke rustc or Cargo for each application. The use of VerifiedMir is an internal compiler verification mechanism; it does not constitute a formal, end-to-end proof of compiler correctness or memory safety for arbitrary Python programs.

### FastAPI execution architecture

For supported FastAPI applications, route and model declarations, dependencies, endpoint bodies, and response contracts are analyzed at build time. The generated application code is linked to a prebuilt HTTP transport host through a versioned ABI. The deployment target runs the resulting ELF, not a CPython-hosted FastAPI interpreter.

```mermaid
flowchart TD
    subgraph Host["HTTP transport host"]
        Socket["Incoming HTTP request"] --> Input["Framing and request access"]
        Output["Response queue and socket writes"]
    end
    subgraph Guest["Compiled application"]
        Input --> Plan["Compiled route and middleware execution"]
        Plan --> Bind["Input binding, validation and dependencies"]
        Bind --> Endpoint["Direct calls to supported endpoint functions"]
        Endpoint --> Response["Response model and serialization"]
        Response --> Publish["Publish response"]
        Bind --> Error["Unwind acquired resources and map error"]
        Endpoint --> Error
        Error --> Publish
    end
    Publish -->|Response ownership transfer| Output
    Output --> Client["HTTP client"]
    Output -.->|Body handoff or cancellation| Cleanup["Request cleanup"]
    Bind -.->|Cancellation| Cleanup
    Endpoint -.->|Cancellation| Cleanup
```

The diagram shows the logical execution path, not a fixed ordering for every middleware or dependency. Function-scoped cleanup, request-scoped cleanup, background work, and application lifespan effects follow their supported contracts. Response publication and socket completion are separate events. Once a response has been published, a later transmission failure does not produce a replacement response.

Supported asynchronous operations retain live values in generated coroutine frames. The transport host resumes or cancels those frames and manages partial I/O and backpressure; the generated code performs the corresponding verified cleanup. This allows supported slow or interrupted connections to coexist with other requests without retaining a Python interpreter stack for each request.

See the [end-to-end FastAPI execution design](docs/architecture-design-v178/00-end-to-end-fastapi-execution.md) for service-plan construction, the transport ABI, and validation scope.

## Repository structure

| Directory | Contents |
| --- | --- |
| [`native/`](native/) | Native compiler: HIR, MIR, verification, storage analysis, LLVM backend. |
| [`compiler/`](compiler/) | Original compiler driver and compatibility compilation paths. |
| [`runtime/`](runtime/) | Runtime support for the existing compiler paths. |
| [`web-runtime/`](web-runtime/) | HTTP runtime and Native transport-host interfaces. |
| [`web-compat-runtime/`](web-compat-runtime/) | Compatibility runtime for web-oriented workloads. |
| [`examples/`](examples/) | Example programs and supported usage cases. |
| [`benchmarks/`](benchmarks/) | Benchmark workloads and reference implementations. |
| [`scripts/`](scripts/) | Build, installation, packaging, and experimental tooling. |
| [`docs/`](docs/) | Architecture, language contracts, validation records, and development plans. |

## Getting started

The validated build and deployment environment is Debian 12, Linux x86-64. The build environment requires the documented system toolchain; the resulting Native executable does not require CPython, rustc, or LLVM on the deployment target.

Follow the [installation and deployment guide](docs/architecture-design-v180/01-user-guide.md) for prerequisites and release-bundle layout.

From the extracted `python2llvm-v1.0.0-linux-x86_64.tar.gz` archive, enter the `install/native` directory and install under your home directory:

```sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
pyrustc --version
```

Create a project in a separate directory with the following files.

**`helpers.py`**

```python
def add_two(value: int) -> int:
    return value + 2
```

**`main.py`**

```python
from helpers import add_two

print(add_two(40))
```

**`pyrustc.toml`**

```toml
schema_version = 1

[project]
name = "first-project"
kind = "cli"
entry = "main.py"

[build]
profile = "native"
target = "x86_64-unknown-linux-gnu"
```

Check, compile, and run the project:

```sh
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o dist/program
./dist/program
```

Expected output:

```text
42
```

### FastAPI applications

Build the [order service example](examples/order-service/) from the extracted source archive. Its `pyrustc.toml` already declares a Native service with the `app:app` entry point.

```sh
cd examples/order-service
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o dist/service
./dist/service --listen 127.0.0.1:8000
```

The validated reference applications exercise order processing, inventory and reservations, model validation, authentication, middleware, request-scoped dependencies, streaming responses, and cancellation.

This configuration is not a general-purpose FastAPI adapter. The service compiler checks supported route declarations, models, initialization patterns, and handler bodies. See the [FastAPI execution design](docs/architecture-design-v178/00-end-to-end-fastapi-execution.md) before attempting to compile an existing application.

External IPv4 binding is implemented in the V181 development candidate; the commands above use the V180-r1 loopback binding contract.

## Performance

Performance is evaluated on executable applications, with CPython serving as the behavioral reference and functionally equivalent Rust services serving as a Native performance reference.

### V180-r1: approved baseline

The V180-r1 baseline passed 36 of 36 service-performance gates across nine workloads. Each gate uses a predefined bound on a 95% confidence interval for paired measurements against the corresponding practical Rust implementation.

| Metric | Worst approved interval bound | Acceptance criterion |
| --- | ---: | ---: |
| CPU efficiency (Rust / Native) | 93.00% | ≥ 90% |
| Peak RSS (Native / Rust) | 118.52% | ≤ 120% |
| p95 latency (Native / Rust) | 108.53% | ≤ 120% |
| Valid throughput (Native / Rust) | 98.96% | ≥ 90% |

A separate 30-minute mixed-service run completed 921,600 requests at 512 requests per second without response mismatches or timeouts. These results apply to the validated applications and the recorded test conditions.

See the [service benchmark design](docs/architecture-design-v179/00-service-performance.md) and [V180 release record](docs/architecture-design-v180/02-official-release.md) for the workload definitions, acceptance criteria, and reproducibility records.

### Comparative benchmarks (V181 development candidate)

The following two examples compare the original FastAPI application running under CPython and PyPy, Python2LLVM in the Native profile, and a functionally equivalent Rust service. They are recorded V181 experiments **before the final 8-byte string-list slot optimization**, not V180-r1 release measurements or results for the final V181 executable.

#### Example 1 — Normal order requests (APP01)

The workload sends valid order requests to `POST /v1/items/{item_id}` in the A7-A reference application. It exercises HTTP handling, request validation, the original endpoint, and response serialization. Values are medians from 32 rounds.

![APP01: request CPU time, peak RSS, p95 latency, and valid throughput across CPython, PyPy, Python2LLVM, and Rust](docs/assets/benchmark-app01.png)

| Execution environment | CPU time / request (ms) ↓ | Peak RSS (MiB) ↓ | p95 latency (ms) ↓ | Valid throughput (req/s) ↑ |
| --- | ---: | ---: | ---: | ---: |
| CPython 3.14 | 0.987 | 52.38 | 615.567 | 769 |
| PyPy (Python 3.11) | 0.686 | 178.91 | 1,000.105 | 682 |
| **Python2LLVM (Native)** | **0.107** | **3.25** | **0.602** | **3,211** |
| Rust | 0.111 | 2.88 | 0.604 | 3,220 |

In this workload, Native used approximately 89% less CPU time per request than CPython and 84% less than PyPy. Its median valid throughput was approximately 4.2× CPython's and 4.7× PyPy's, and close to that of the Rust reference.

The p95 measurements include queueing from scheduled request time to response completion at a fixed offered load of 512 requests per second. Valid throughput is measured separately under saturation; the large p95 differences should not be interpreted as isolated endpoint execution speedups.

#### Example 2 — 30-minute mixed service load (APP09)

The A7-A mixed workload exercises multiple supported request types in one service, including order handling, validation errors, authentication, and streaming. Each execution environment completed **172,800 requests in 30 minutes** at a common offered load of 96 requests per second, with concurrency set to four. There were no response mismatches, timeouts, or unsent requests.

![APP09: CPU time, peak RSS, p95 and p99 latency in the equal-workload 30-minute comparison](docs/assets/benchmark-app09.png)

| Execution environment | CPU time / request (ms) ↓ | Peak RSS (MiB) ↓ | p95 latency (ms) ↓ | p99 latency (ms) ↓ |
| --- | ---: | ---: | ---: | ---: |
| CPython 3.14 | 2.230 | 53.93 | 6.749 | 20.794 |
| PyPy (Python 3.11) | 1.852 | 280.96 | 5.018 | 26.879 |
| **Python2LLVM (Native)** | **0.245** | **7.75** | **1.146** | **2.450** |
| Rust | 0.254 | 5.88 | 1.151 | 2.374 |

At the same completed request count, Native used approximately 89% less CPU time and 86% less peak RSS than CPython, and 87% less CPU time and 97% less peak RSS than PyPy. Native's peak RSS was about 32% higher than the Rust reference in this experiment. Peak RSS includes the application state retained during the run; it is not an isolated measure of runtime allocation or memory leaks.

These are workload-specific observations, not universal speedups for Python applications. CPython and PyPy use different Python language versions in these comparisons. The [V181 experiment design](docs/architecture-design-v181/00-ipv4-and-comparison.md) describes the comparison protocol and environment. V181's official release status remains unchanged.

## Limitations

Python2LLVM does not aim to treat every valid Python program as a statically compilable program.

- Native requires supported types and constructs, and uses signed 64-bit integers rather than CPython's arbitrary-precision integer semantics.
- Dynamic language features, general CPython C API compatibility, and arbitrary third-party packages are not universally supported. Hybrid provides selected compatibility behavior, not automatic full Python compatibility.
- Native FastAPI support is limited to the application structures and behaviors covered by the current compiler and transport contracts.
- The approved deployment target is Debian 12 on Linux x86-64. V180-r1 supports loopback binding for HTTP/1.1 services.
- Internal verification and differential tests provide evidence for the supported paths, not a guarantee of security or correctness for every input.

The [language contract](LANGUAGE_SPEC.md) describes intended semantics. It is not, by itself, a declaration that every described feature is implemented in the current Native profile.

### Release status

V180-r1 remains the approved development baseline. V181 development has ended without promotion to an official release. The final V181 candidate includes external IPv4 binding and an optimized string-list representation. Its record contains 12 passing gates measured on the final candidate, 22 passing results from earlier candidates pending carry-forward audit, and two unresolved p95 latency gates. The unresolved gates are not counted as passes.

## Open questions

The following areas remain of interest for future development:

- Generalizing the compile-time service contract to a broader range of real FastAPI applications.
- Extending Native language coverage while maintaining predictable ownership and storage representations.
- Reducing the compatibility runtime's memory and dispatch overhead.
- Improving portability beyond the current Linux x86-64 target.
- Refining reproducible measurements and exposing useful compiler diagnostics to application developers.

## Documentation

- [Installation, build, and deployment](docs/getting-started.md)
- [Technical white paper](docs/WHITEPAPER.md)
- [Language contract](LANGUAGE_SPEC.md)
- [Native compiler architecture](docs/architecture-design-v160/01-compiler-architecture.md)
- [End-to-end FastAPI execution](docs/architecture-design-v178/00-end-to-end-fastapi-execution.md)
- [Service performance methodology](docs/architecture-design-v179/00-service-performance.md)
- [Approved V180-r1 release record](docs/architecture-design-v180/02-official-release.md)
- [V181 IPv4 and runtime comparison design](docs/architecture-design-v181/00-ipv4-and-comparison.md)
- [Development roadmap](ROADMAP.md)

## Contributing

Issues and contributions are welcome. For compiler or runtime problems, include a minimal reproducible Python program, the build profile and command, the platform, and the expected versus observed behavior. For performance reports, include the workload and measurement conditions.

Changes should preserve the documented semantics of supported programs. Where applicable, attach a targeted differential case or another reproducible test demonstrating the behavior of the change.

## License and notices

Python2LLVM's original code, documentation, and examples are available under the [MIT License](LICENSE), copyright © 2026 shinYEB. Bundled third-party material retains its own terms. [Third-party notices](THIRD_PARTY_NOTICES.md) · [Release licensing record](docs/release-1.0.0/licensing.md)
