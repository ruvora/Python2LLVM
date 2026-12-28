# Architecture

The Native compiler turns a statically understood part of a Python program into a Linux executable. FastAPI compilation uses the app's declared routes, supported data model, and user functions to build a request execution plan. The runtime performs request I/O through a prebuilt host and executes the compiled callbacks.

```mermaid
flowchart LR
    Source[Python and project configuration] --> HIR[HIR and type analysis]
    HIR --> MIR[MIR control flow]
    MIR --> Verified[VerifiedMir]
    Verified --> LLVM[LLVM IR and object code]
    LLVM --> ELF[Native executable]
    Host[HTTP transport host] --> ELF
```

## What the compiler checks

HIR resolves the program's typed operations and supported calls. MIR makes control flow, value representations, and cleanup edges explicit. VerifiedMir checks the relationships that the backend relies on for types, ownership, lifetimes, and storage. For supported async code, the compiler preserves values across suspension and generates their cleanup paths.

The Native service build emits guest objects directly with LLVM and links them against the HTTP host. The ABI lets the host and guest coordinate request state, response publication, cancellation, and buffer ownership. [FastAPI request execution design and host ABI](architecture-design-v178/00-end-to-end-fastapi-execution.md)

## Source map

| Path | Role |
| --- | --- |
| [`crates/native/src/hir.rs`](../../crates/native/src/hir.rs) | Type and semantic analysis |
| [`crates/native/src/mir/`](../../crates/native/src/mir/) | MIR, ownership, verification, and storage analysis |
| [`crates/native/src/backend/`](../../crates/native/src/backend/) | LLVM code generation and native support routines |
| [`crates/web-runtime/native-http/`](../../crates/web-runtime/native-http/) | HTTP transport host and ABI |
| [`tools/packaging/`](../../tools/packaging/) | CLI and installer implementation |
| [`crates/compiler/`](../../crates/compiler/) and [`crates/runtime/`](../../crates/runtime/) | The legacy compilation and compatibility path used by Hybrid |

Hybrid uses the existing Rust driver and compatibility runtime for workloads that need supported dynamic Python behavior. It has its own execution profile and support contract. [Compatibility](../guides/compatibility.md)

The V181 review bundle carries its candidate source in `candidate-source/`. The storage change selects 8-byte whole-string slots when the analysis proves every reachable write fits that representation. [V181 results and status](../benchmarks/README.md#v181-streaming-candidate)

See the [v1.0.0 white paper](../whitepaper/README.md) for the release design and the [V169-era README](../../archive/pre-1.0.0/design/legacy-readme-v169.md) for the earlier compiler design.
