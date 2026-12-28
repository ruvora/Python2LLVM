# V180-r1 Malachite relinking verification

The test ran on Debian 12 Linux x86-64 in a container configured with `--network none`, with Cargo offline. It used the packaged compiler source and frozen dependency inputs, Native Rust 1.100.1, Hybrid Rust nightly 2026-12-03, and Debian LLVM 19.1.7. Both profiles selected all five editable Malachite crates while preserving the other locked dependency identities.

The test edited `malachite-bigint-0.2.3/src/bigint.rs` in the working copy. The modification passed `314159266` to the existing parser when `BigInt::from_str_radix` received the input string `314159265`. Each profile was rebuilt and packaged into a local installer with a new version identifier. For each profile, the original and the modified installed public CLI built a small Python program that printed the integer literal `314159265`. The generated ELFs were then run.

| Profile | Original CLI output from generated ELF | Relinked CLI output from generated ELF | Result |
| --- | ---: | ---: | --- |
| Native | `314159265` | `314159266` | PASS |
| Hybrid | `314159265` | `314159266` | PASS |

`nm --defined-only` found no Malachite or RustPython parser symbols in either of the approved HTTP transport archives, `composed.a` or `inventory.a`. The test used the unmodified archives.

The demonstration patch was confined to the test working copy. The reviewed installer contains the exact approved V180-r1 payload and the unmodified library sources. The relinking check covered installation and execution with the replacement library. It is separate from the V180-r1 performance and offline restoration gates.
