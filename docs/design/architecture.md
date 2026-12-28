# Architecture

Python2LLVM compiles supported Python programs ahead of time. Native uses static type and ownership information for direct LLVM lowering. Hybrid uses a Rust-based compiler driver and a compatibility runtime for selected CLI workloads. The public `pyrustc` command selects the profile from `pyrustc.toml`. [Compiler entry points](compiler.md) · [Supported projects](../guides/compatibility.md)

```mermaid
flowchart LR
    Source[Python source and project configuration] --> Profile{Build profile}
    Profile -->|Native| HIR[Typed HIR]
    HIR --> MIR[MIR and verification]
    MIR --> LLVM[LLVM IR and object code]
    LLVM --> Native[Native ELF]
    Host[Prebuilt HTTP host for services] --> Native
    Profile -->|Hybrid| Driver[Rust compiler driver]
    Driver --> Hybrid[Hybrid ELF with compatibility runtime]
```

| Component | Responsibility |
| --- | --- |
| [`tools/packaging/`](../../tools/packaging/) | Read project and lock files, validate the selected profile, package the build tools, and publish successful build outputs. |
| [`crates/native/`](../../crates/native/) | Analyze typed source, lower and verify MIR, emit LLVM code, and select the native support objects. |
| [`crates/compiler/`](../../crates/compiler/) | Resolve modules and compile the supported Hybrid program through the Rust driver. |
| [`crates/web-compat-runtime/`](../../crates/web-compat-runtime/) | Supply dynamic value, call, exception, and object behavior for the Hybrid path. |
| [`crates/web-runtime/native-http/`](../../crates/web-runtime/native-http/) | Define the service ABI and bridge compiled callbacks to the prebuilt HTTP host. |

The verified product environment is Debian 12 Linux x86-64. Native application executables use the system runtime libraries on the deployment target. The compiler installation, LLVM tools, and Python used by the build CLI belong to the build environment. [Installation and deployment](../guides/getting-started.md)

Follow the [design index](README.md) for the IR, language, runtime, and HTTP contracts. The [versioned white paper](../whitepaper/README.md) ties those decisions to the release evidence.
