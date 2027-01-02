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

The current release is v1.4.0. The validated platform is Debian 12 on Linux x86-64. The approved installer uses `pyrustc` as the command and `pyrustc.toml` as the project configuration filename.

### Generalized FastAPI compilation

v1.1.0 extends Native FastAPI compilation to supported application structures across modules and packages. It compiles route declarations, typed request and response models, dependencies, and shared state into an application object that links against a common HTTP host. It preserves the approved v1.0.0 order service path. [Supported patterns](docs/guides/compatibility.md#generalized-native-services) · [Release qualification](archive/releases/v1.1.0/official-release.md)

v1.4.0 adds bounded asynchronous timers, IPv4 TCP exchanges, and PostgreSQL access for supported Native services. The Native runtime owns in-flight I/O and drains or retires PostgreSQL sessions on cancellation. The pinned `fastapi-asyncpg-demo` builds from the original sources with a project manifest. PostgreSQL transport is explicitly non-TLS on a trusted network, and the generated PostgreSQL ELF requires a loader that provides `GLIBC_ABI_DT_RELR`. [Support and deployment requirements](docs/guides/compatibility.md#v140)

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

See the [end-to-end FastAPI execution design](docs/design/fastapi.md) for service-plan construction, the transport ABI, and validation scope.

## Repository structure

| Directory | Contents |
| --- | --- |
| [`crates/`](crates/) | Native and Hybrid compilers, runtimes, HTTP transport, and web compatibility. |
| [`examples/`](examples/) | Example programs and supported usage cases. |
| [`benchmarks/`](benchmarks/) | Benchmark workloads and reference implementations. |
| [`tools/`](tools/) | Build, installation, packaging, smoke checks, and fixed build inputs. |
| [`docs/`](docs/) | User guides, language and architecture design, the white paper, and benchmark reports. |
| [`third-party/`](third-party/) | Dependency notices, license texts, and release relinking materials. |
| [`archive/`](archive/) | Historical designs, experiments, audits, and release evidence. |

## Getting started

The validated build and deployment environment is Debian 12, Linux x86-64. The build environment requires the documented system toolchain; the resulting Native executable does not require CPython, rustc, or LLVM on the deployment target.

Follow the [installation and deployment guide](docs/guides/getting-started.md) for prerequisites and release-bundle layout.

From the extracted `python2llvm-v1.4.0-linux-x86_64.tar.gz` archive, enter the `install/native` directory and install under your home directory:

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

This configuration is not a general-purpose FastAPI adapter. The service compiler checks supported route declarations, models, initialization patterns, and handler bodies. See the [FastAPI execution design](docs/design/fastapi.md) before attempting to compile an existing application.

## Performance

Performance is evaluated on executable applications, with CPython serving as the behavioral reference and functionally equivalent Rust services serving as a Native performance reference.

### v1.4.0 qualification

v1.4.0 passed all 80 quantitative gates with zero performance exceptions. The installed PostgreSQL ELF passed a 30-minute run of 921,600 requests with zero unexpected errors. Native and Hybrid offline restoration reproduced all 16 service ELFs. [Final qualification](docs/benchmarks/evidence/v1.4.0/r1/final/README.md)

### v1.3.0 qualification

v1.3.0 passed all 76 gates with zero performance exceptions, including 44 Rust-relative loopback gates, 12 Rust-relative external IPv4 gates, and 20 regressions against v1.2.0. Four 30-minute runs processed 3,686,400 requests with zero unexpected errors. [Release qualification](docs/benchmarks/v1.3.0-r1.md)

### v1.2.0 qualification

v1.2.0 passed 44/44 Rust-relative performance gates with zero exceptions, 36/36 existing APP gates, and 20/20 regressions against v1.1.0. A8-A CPU efficiency measured 90.97–91.63% and A8-B measured 94.06–94.57% at 95% confidence. The three 30-minute service runs processed 2,764,800 requests with zero unexpected errors. [Release qualification](docs/benchmarks/v1.2.0-r1-s01.md)

### v1.1.0 qualification

The release passed 36/36 existing APP gates and 20/20 relative regression gates against v1.0.0. It passed 42/44 gates against practical Rust. CPU efficiency for A8-A (87.86–94.90%) and A8-B (86.66–92.17%) remained `UNRESOLVED` at the 90% lower confidence bound requirement. Both have v1.1.0-only release exceptions. [Measurements and release decision](archive/releases/v1.1.0/official-release.md)

### v1.0.0 (V180-r1) results

The V180-r1 baseline passed 36 of 36 service-performance gates across nine workloads. Each gate uses a predefined bound on a 95% confidence interval for paired measurements against the corresponding practical Rust implementation.

| Metric | Worst approved interval bound | Acceptance criterion |
| --- | ---: | ---: |
| CPU efficiency (Rust / Native) | 93.00% | ≥ 90% |
| Peak RSS (Native / Rust) | 118.52% | ≤ 120% |
| p95 latency (Native / Rust) | 108.53% | ≤ 120% |
| Valid throughput (Native / Rust) | 98.96% | ≥ 90% |

A separate 30-minute mixed-service run completed 921,600 requests at 512 requests per second without response mismatches or timeouts. These results apply to the validated applications and the recorded test conditions.

See the [service benchmark design](docs/benchmarks/README.md) and [V180 release record](archive/releases/v1.0.0/official-release.md) for the workload definitions, acceptance criteria, and reproducibility records.

The [V181 development record](archive/pre-1.0.0/experiments/v181-service-benchmarks.md) contains the CPython, PyPy, Native, and Rust comparisons as well as the candidate gate results.

## Limitations

Python2LLVM does not aim to treat every valid Python program as a statically compilable program.

- Native requires supported types and constructs, and uses signed 64-bit integers rather than CPython's arbitrary-precision integer semantics.
- Dynamic language features, general CPython C API compatibility, and arbitrary third-party packages are not universally supported. Hybrid provides selected compatibility behavior, not automatic full Python compatibility.
- Native FastAPI support is limited to the application structures and behaviors covered by the current compiler and transport contracts.
- The approved deployment target is Debian 12 on Linux x86-64. Native HTTP/1.1 services default to IPv4 loopback and accept explicit IPv4 binding. [IPv4 listener guide](docs/guides/getting-started.md#bind-a-service-to-ipv4)
- Internal verification and differential tests provide evidence for the supported paths, not a guarantee of security or correctness for every input.

The [language contract](docs/design/language-spec.md) describes intended semantics. It is not, by itself, a declaration that every described feature is implemented in the current Native profile.

### Release status

The official development baseline is v1.4.0. It covers bounded asynchronous I/O and PostgreSQL integration for Native services. [GitHub release](https://github.com/ruvora/Python2LLVM/releases/tag/v1.4.0) · [Compatibility](docs/guides/compatibility.md#v140) · [Release baseline](archive/releases/v1.4.0/RELEASE-BASELINE.json) · [Roadmap](docs/ROADMAP.md)

## Open questions

The following areas remain of interest for future development:

- Generalizing the compile-time service contract to a broader range of real FastAPI applications.
- Extending Native language coverage while maintaining predictable ownership and storage representations.
- Reducing the compatibility runtime's memory and dispatch overhead.
- Improving portability beyond the current Linux x86-64 target.
- Refining reproducible measurements and exposing useful compiler diagnostics to application developers.

## Documentation

- [Installation, build, and deployment](docs/guides/getting-started.md)
- [Technical white paper](docs/whitepaper/README.md)
- [Language contract](docs/design/language-spec.md)
- [Compiler, runtime, and transport design](docs/design/README.md)
- [End-to-end FastAPI execution](docs/design/fastapi.md)
- [Service performance methodology](docs/benchmarks/README.md)
- [v1.4.0 release record](archive/releases/v1.4.0/official-release.md)
- [v1.3.0 release record](archive/releases/v1.3.0/official-release.md)
- [v1.2.0 release record](archive/releases/v1.2.0/official-release.md)
- [v1.1.0 release record](archive/releases/v1.1.0/official-release.md)
- [Approved V180-r1 release record](archive/releases/v1.0.0/official-release.md)
- [Development roadmap](docs/ROADMAP.md)

## Contributing

Issues and contributions are welcome. For compiler or runtime problems, include a minimal reproducible Python program, the build profile and command, the platform, and the expected versus observed behavior. For performance reports, include the workload and measurement conditions.

Changes should preserve the documented semantics of supported programs. Where applicable, attach a targeted differential case or another reproducible test demonstrating the behavior of the change.

## License and notices

Python2LLVM's original code, documentation, and examples are available under the [MIT License](LICENSE), copyright © 2026 shinYEB. Bundled third-party material retains its own terms. [Third-party notices](third-party/NOTICES.md) · [Release licensing record](archive/releases/v1.0.0/licensing.md)
