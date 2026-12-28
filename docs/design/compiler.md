# Compiler pipeline

The public `pyrustc check` and `pyrustc build` commands load the same project configuration. Project-relative inputs are resolved against the folder containing `pyrustc.toml`. The selected profile and kind determine which compiler and build path are used. `check` validates without publishing an executable. `build` publishes the ELF after a successful build and leaves a previously published output intact on failure. [Public CLI implementation](../../tools/packaging/cli.py)

## Native

1. The frontend resolves supported modules, declarations, types, and calls. It shares the RustPython-based parser entry points with the existing compiler.
2. HIR is lowered to MIR with explicit success, failure, and cleanup paths. The backend receives a `VerifiedMir` value after the analysis and validation passes succeed. [Intermediate representation](intermediate-representation.md)
3. The backend emits LLVM IR and object code and links the required native support code. The HTTP path also links the prebuilt host and generates guest objects for supported application operations. [Native runtime](native-runtime.md) · [FastAPI](fastapi.md)

Native app builds use LLVM directly. Building the Rust implementation of the compiler itself requires Cargo. The compiler crate has an independent workspace and lock file. [Native compiler crate](../../crates/native/) · [Developer build instructions](../../tools/README.md)

## Hybrid

The public CLI invokes the compiler and pinned Rust inputs supplied by the Hybrid installation. The driver resolves the supported module graph, generates compatibility code, and links the compatibility runtime into the app. [Hybrid runtime](hybrid-runtime.md)
