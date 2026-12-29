# Current design

These pages describe the implementation in `main` and the public behavior verified in Python2LLVM v1.0.0 (V180-r1). Use the [compatibility guide](../guides/compatibility.md) when evaluating a project for compilation.

| Topic | Start here |
| --- | --- |
| Compilation profiles and component boundaries | [Architecture](architecture.md) |
| Project resolution, code generation, and linking | [Compiler](compiler.md) |
| HIR, MIR, and verification | [Intermediate representation](intermediate-representation.md) |
| Supported source behavior | [Language contract](language-spec.md) |
| Native support routines and ownership | [Native runtime](native-runtime.md) |
| Compatibility compiler and runtime | [Hybrid runtime](hybrid-runtime.md) |
| FastAPI build and request execution | [FastAPI](fastapi.md) |
| Request frames, buffers, and socket I/O | [HTTP transport](http-transport.md) |

Version-specific design decisions and experimental results are indexed in the [development archive](../../archive/README.md). The [v1.0.0 release record](../../archive/releases/v1.0.0/README.md) identifies the exact verified artifacts.

The [v1.1.0 service compiler design](service-compiler.md) records the a0 audit
and the planned FastAPI generalization.

The [v1.2.0 design plan](v1.2.0-plan.md) records the application audit, CPU profiles, and proposed stage acceptance criteria.
