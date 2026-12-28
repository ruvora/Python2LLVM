# Intermediate representation

The Native pipeline uses three boundaries from source analysis to code generation.

| Boundary | What it represents |
| --- | --- |
| HIR | Typed expressions and statements, resolved call targets, declared records, and source spans used for diagnostics. |
| MIR | Functions, blocks, values and places, storage modes, calls, and control-flow edges. Fallible operations carry explicit continuation and cleanup paths. |
| `VerifiedMir` | The lowered program together with checked runtime services, representation selections, and analysis results consumed by the backend. |

MIR analysis considers which values own allocations, which uses borrow or transfer them, how aliases affect storage, and which values must survive a suspension. An optimization that changes a representation must preserve the assumptions used by the verifier and by every producer and consumer of that value. For a supported HTTP await, lowering uses the verified suspension sites to construct the host-facing state. [MIR and lowering](../../crates/native/src/mir.rs) · [Verification](../../crates/native/src/mir/verify.rs) · [HTTP suspension lowering](../../crates/native/src/mir/http_host.rs)

The verifier checks internal compiler invariants. Observable behavior is checked separately through unit tests and differential execution of supported cases. [Language contract](language-spec.md) · [Release evidence](../../archive/releases/v1.0.0/README.md)
