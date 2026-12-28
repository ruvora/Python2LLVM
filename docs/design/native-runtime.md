# Native runtime

The Native backend uses typed machine values and explicit runtime support for operations that need storage, a system call, or another helper. The executable links the support objects required by its verified program. Examples include strings and bytes, lists and dictionaries, records, JSON operations, and supported asynchronous I/O. [Backend](../../crates/native/src/backend.rs) · [Support code](../../crates/native/src/backend/)

## Storage and ownership

- Verified types determine the value layout and the native calling boundary.
- The IR distinguishes owners from borrowed uses and represents transfers and cleanup on supported exits. An independently retained value must keep a valid owner for its lifetime.
- Container representations use analysis of the values that can reach them. A compact representation is selected only where its assumptions are established. [Representation and verification](intermediate-representation.md)

## Deployment and services

The supported Native ELF runs without CPython. Its remaining system-library requirements depend on the executable and target. Verify those dependencies in the deployment environment. The Native service ELF links the prebuilt HTTP host in addition to the compiled application objects. Socket scheduling and response delivery belong to the host. [Deployment guide](../guides/getting-started.md#deploy-a-native-build) · [Transport ABI](http-transport.md)
