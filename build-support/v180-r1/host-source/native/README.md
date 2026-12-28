# pyrustc-native

`pyrustc-native` compiles a bounded Python 3.14 subset to Linux x86-64 ELF through its own HIR and verified MIR. It emits LLVM IR with LLVM 19.1.7 and links objects using the system C driver. The compiler and the optional V159 bridge archive are built in Rust. Compiling a Python application requires the compiler, LLVM, and the C linker. Running a pure application requires the Linux C runtime.

V169 r15 is the official baseline for new development. See the [release and offline restore record](../docs/architecture-design-v169/07-offline-restore.md). Earlier baselines remain in their release records. V161 introduced control-flow, loop, and interprocedural range analysis. Verified native loop backedges still carry a 64-byte LLVM loop-alignment hint in optimized builds.

V162 adds native record return and ownership analysis. LLVM's runtime unroller can now consider loops with checked early exits. Its implementation and stabilization results are recorded in `docs/architecture-design-v162/02-implementation-results.md` and `docs/architecture-design-v162/03-stabilization-report.md`.

The V163 development build adds immutable native strings and checked variable-size storage. Its implementation, benchmark results, and release status are recorded in `docs/architecture-design-v163/03-implementation-results.md`.

V163 selects ASCII, fixed-width, UTF-8, or indexed UTF-8 in verified MIR. Direct function signatures use a representation-specific view when the caller and callee agree. Dynamic joins carry a representation tag. The string representation and validation are recorded in `docs/architecture-design-v163/07-representation-stabilization-report.md`.

V164 adds homogeneous `list[int]`, `list[float]`, and `list[bool]`. It supports indexed reads and writes, append and pop, iteration, identity, unit-step slicing, and checked scalar subscript updates. A stable list descriptor preserves aliases when its element buffer moves. The design contract and validation are recorded in `docs/architecture-design-v164/04-implementation-and-validation.md`.

## Build and run on Linux

Build the compiler from the repository root on Debian Bookworm with LLVM 19.1.7, the C build tools, and Rust 1.100.1. `native/Dockerfile.toolchain` provides that environment.

```sh
export LLVM_SYS_191_PREFIX=/usr/lib/llvm-19
export CARGO_TARGET_DIR=target/native-v160/build
cargo +1.100.1 build --locked --release --manifest-path native/Cargo.toml
target/native-v160/build/release/pyrustc-native build native/examples/smoke.py -o target/native-v160/smoke
printf '40\n' | target/native-v160/smoke
```

The example prints `42`. The CLI also exposes `check` and `inspect --emit=hir|mir`. A successful build writes `.hir`, `.mir`, `.ll`, `.opt.ll`, `.s`, `.o`, `.map`, and `.json` alongside the ELF. `-O0` retains the unoptimized control-flow shape for investigation. `-O2` is the default.

`stage_wall_us` in the JSON records parsing and HIR analysis, MIR lowering and verification, LLVM code generation, and linking. File reads and artifact publication are outside those four timers.

The build JSON also records `analysis` counters for visited blocks and functions, widenings, proved representation obligations, and removed checks. The MIR dump includes the record effects and alias classifications used to review a build.

## Language contracts

`--language=native` is the default. Integer values are signed 64-bit. An out-of-range literal, input, or arithmetic intermediate raises `NativeIntegerRange` at the failing operation. The runtime input form is `int(input())` using ASCII decimal with an optional sign. `--language=python-subset` preserves supported Python behavior when the compiler proves that operations fit the native representation. V161 can use bounds from control flow, loops, and earlier-declared direct functions in the same file. Wide integers, recursive and dynamic call analysis, and general input in Python Subset are outside the current implementation.

- Supported control flow includes `if`, `while`, `for name in range(stop)`, `break`, and `continue`. Function calls are direct positional calls to previously declared functions in the same source file.
- Supported native data includes `int`, `float`, `bool`, `None`, tuples of supported value types, closed records with scalar fields, and fixed-key local projections. A record can be returned fresh or as an alias of one designated argument. Closed records support `is` and `is not`. The compiler chooses a verified stack, caller slot, uniquely owned heap, or single-threaded shared heap layout. Unsupported lifetime or storage combinations produce a compile-time diagnostic.
- A closed record declares typed scalar fields and a restricted `__init__` that initializes each field once from a resolved parameter or scalar literal. Native tuple indexing requires a constant index. Fixed projections support known keys and reject operations that expose a dynamic mapping.
- In V163, supported `str` values contain Unicode scalar values. Active surrogate escapes receive a diagnostic. Supported operations include `len`, truth testing, concatenation, comparisons, indexing and unit-step slicing. Direct functions can return a static view, a view borrowed from one parameter, an owned buffer, or a static-or-owned result. Mixed borrowed and owned returns, string identity, and aliases of an earlier loop allocation that must survive slot reuse receive diagnostics.
- `print` accepts a single integer, Boolean, `None`, or string. String output uses UTF-8, preserves embedded NUL bytes, and reports failures at the print site. Recursion, imports, async, general exceptions and handlers, arbitrary classes, dynamic mutation of bindings, and FastAPI through this backend are outside the current contract. The existing compiler remains available for its supported programs.

## Optional V159 runtime bridge

The C ABI header is `native/bridge/pyrustc_rt_v1.h`. Build the archive in a separate Cargo target directory before building a bridge application.

```sh
CARGO_TARGET_DIR=target/native-v160/bridge-build \
  cargo +1.100.1 build --locked --release --manifest-path native/bridge/Cargo.toml
target/native-v160/build/release/pyrustc-native build native/examples/bridge-probe.py \
  --test-runtime-bridge target/native-v160/bridge-build/release/libpyrustc_native_bridge.a \
  -o target/native-v160/bridge-smoke
printf '73\n' | target/native-v160/bridge-smoke
```

The explicit test facility verifies a boxed integer, root ownership, garbage collection, unboxing, release and error propagation through the real V159 heap. It does not enable general dynamic Python in the new backend. Pure builds have an empty `runtime_services` list in the build metadata and do not link the archive.

## Reproduce the release comparison

Run `native/tests/contracts.py` first in CPython 3.14.8 to store reference outputs, then pass `--compiler` and `--archive` in the Linux toolchain environment to check the generated applications. Run `native/tests/benchmark.py prepare`, `build`, and `gate` with the same output directory. `build --native` also builds the matching direct Rust controls. `build --legacy` takes the V159 compiler path. `cross` can compare CPython, the three V159 modes, V160, and Rust at the same small input size.

Use `native/tests/peak_rss.c` for ELF memory sampling. The helper runs the child under `ptrace` and samples after `exec`. The performance gate is run separately with an untraced child. See `docs/architecture-design-v160/10-implementation-report.md` for the release criteria and results.

`native/tests/compare_v161.py` uses the archived V160 and Rust executables for the paired V161 gate. Its short comparison also requires CPython 3.14.8. The gate applies both the Rust targets and the bounds against V160, then records individual verdicts in `gate.json`.

Use `compare_v161.py --current 162` with the archived V161 and Rust controls to check the V162 regression gate. `native/tests/benchmark_memory.py` measures the additional object-storage cases. `native/tests/memory_paths.py` records allocations, balanced cleanup, and shared-reference operations with deterministic allocator failures.

`native/tests/loop_errors.py` checks iteration counts and first-error behavior across unrolled loop groups. `native/tests/stress_memory.py` tests simultaneous native records, repeated shared allocation, and cleanup after injected failures with and without sanitizers.

Run `contracts.py` again with `--asan` after the regular contract run to instrument the emitted O0 and O2 IR with LLVM AddressSanitizer. Pass the same `--archive` to include bridge ELFs. The bridge archive remains a prebuilt dependency during this check.
