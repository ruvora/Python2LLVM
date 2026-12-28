# Language contract

This page describes the public compilation profiles and the constraints used to decide whether a program is eligible. Use the repository examples and [compatibility guide](../guides/compatibility.md) to check specific combinations of syntax, types, and application structure.

## Native

| Area | Contract |
| --- | --- |
| Types and calls | The compiler resolves the types and supported call targets needed for code generation. Use explicit annotations at program boundaries. |
| Numbers | Native integers use checked signed 64-bit storage. The parser can read a larger integer literal before semantic analysis checks whether it fits. |
| Strings, bytes, and containers | Storage selection depends on the verified operations, element types, aliasing, and lifetime. Lists, dictionaries, records, tuples, and optional values are supported where their concrete use can be lowered. |
| Effects and errors | Supported evaluation order, state changes, and failure behavior are part of the application contract. Native lowering tracks the cleanup obligations for each supported exit. |
| Async and HTTP | The compiler handles the await operations and handler patterns used by the supported service path. [FastAPI scope](fastapi.md) · [HTTP transport](http-transport.md) |

Compile-time eligibility depends on both syntax and its use in the program. A parsed construct can still receive a type or lowering diagnostic. The public `pyrustc check` command reports whether the selected project fits the implemented profile. [Native semantic types and diagnostics](../../crates/native/src/lib.rs)

## Hybrid

Hybrid supports selected Python-style dynamic values, module graphs, calls, and exception behavior. A project explicitly chooses Hybrid. Compile-time and runtime support vary by feature and package. The validated external example is the original file identification entry point of `filetype` 1.2.0. [Hybrid implementation boundaries](hybrid-runtime.md)

The [historical language specification](../../archive/pre-1.0.0/design/legacy-language-spec.md) records earlier compiler contracts and tests. The [SDK example](../../examples/sdk/README.md) describes the Rust SDK binding format and its ownership contract.
