# Contributing

Start with the [architecture](../docs/design/architecture.md) and [compatibility guide](../docs/guides/compatibility.md). Compiler changes are easier to review with a minimal typed Python program and a clear description of what the program should do.

For a compiler issue, include the source or a small project, `pyrustc.toml`, compiler version, build profile, exact command, and observed result. For an HTTP issue, include the request, expected response or state change, and observed response. Remove production data and credentials from examples.

For a change to Native code, use the relevant tests under [`crates/native/tests/`](../crates/native/tests/) or a verified example. For a CLI or documentation change, run the applicable `check`, `build`, and example command from the [user guide](../docs/guides/getting-started.md). If a change affects benchmark interpretation, record the workload, binary, comparator, and conditions with the result.

Keep a contribution scoped to a behavior or document change. Describe any support boundary it changes. See [security reporting](SECURITY.md) for sensitive reports.
