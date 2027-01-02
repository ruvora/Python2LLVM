# Install, build, and deploy

Use Debian 12 Linux x86-64. The v1.4.0 build CLI uses system Python 3.11 and checks glibc 2.36, GCC 12.2, and GNU ld 2.40. Native HTTP builds also use `opt-19` and `llc-19` from LLVM 19.1.7. The release bundle supplies the compiler and the linker used for PostgreSQL services. [Compatibility](compatibility.md) · [Building the compiler from source](../../tools/README.md)

## Install from the release bundle

Download and extract `python2llvm-v1.4.0-linux-x86_64.tar.gz`. From its `install/native` directory, run the following commands. Use `install/hybrid` for the Hybrid-enabled installation. [GitHub release](https://github.com/ruvora/Python2LLVM/releases/tag/v1.4.0)

```sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
pyrustc --version
```

The Native launcher's installed version is `v1.4.0`. Select `profile = "hybrid"` in the project file to build a Hybrid CLI application with the Hybrid-enabled installer.

## Build a CLI example

From the repository root or the extracted source archive, run the [hello example](../../examples/hello/).

```sh
cd examples/hello
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o hello
./hello
```

The output is `42`.

## Project configuration

`pyrustc.toml` selects the project kind, entry point, profile, and target. Paths are relative to the configuration file. This is the Native CLI configuration for a project with `main.py` at its root.

```toml
schema_version = 1

[project]
name = "hello"
kind = "cli"
entry = "main.py"

[build]
profile = "native"
target = "x86_64-unknown-linux-gnu"
```

Service projects use `kind = "service"`, a `module:object` entry, and the Native profile. Supported Hybrid CLI projects can use a `module:function` console entry. For locked local dependencies, configure `dependencies.lockfile`. The CLI checks the referenced files and any declared digests. A locked source inventory requires Hybrid. See the [project loader](../../tools/packaging/cli.py) and [dependency lock reader](../../tools/packaging/lockfile.py) for accepted fields.

## Build a FastAPI service

From the repository root, build the [order service](../../examples/order-service/) using its supplied project file.

```sh
cd examples/order-service
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o order-service
./order-service --listen 127.0.0.1:8000
```

In a second terminal, send `curl -fsS http://127.0.0.1:8000/health`. The [inventory service](../../examples/inventory-service/) demonstrates an app factory and shared state. With that service running on port 8000, `curl -fsS http://127.0.0.1:8000/stock/notebook` returns `{"sku":"notebook","available":5}` on a fresh start. [Supported service patterns](../design/fastapi.md)

<a id="try-the-v110-candidate-service-path"></a>

## Build a multi-module service

From the v1.4.0 source checkout, build the [card catalog fixture](../../benchmarks/fixtures/fastapi/a8a/) with the same public commands.

```sh
cd benchmarks/fixtures/fastapi/a8a
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o cards
./cards --listen 127.0.0.1:8000
```

In a second terminal, run:

```sh
curl -fsS http://127.0.0.1:8000/api/v1/cards/summary
```

A fresh instance returns `{"size":0}`. The supplied configuration contains `[service]` with `concurrency = "sequential"`, an explicit choice for the catalog's shared-state access. Omit the setting to request the default `preserve` policy. Under that policy, the compiler rejects a service when its analyzed effects cannot preserve the supported concurrency behavior. [Compatibility](compatibility.md#generalized-native-services)

## Bind a service to IPv4

In v1.3.0, both Native service hosts default to `127.0.0.1:8000`. A single positional port also binds to loopback. Use `--listen` for an explicit IPv4 address.

```bash
./service --listen 127.0.0.1:8000
./service --listen 172.18.0.2:8000
./service --listen 0.0.0.0:8000
```

Use an address assigned to the service's network interface to listen on that interface. `0.0.0.0` listens on all IPv4 interfaces. Clients connect to an address reachable from their own network. Port `0` asks the kernel to select a port, which the launcher reports when it starts listening.

Malformed addresses and ports exit with code `2`. If the kernel refuses the bind, the launcher prints the requested socket address and OS error, then exits with code `1`.

## Deploy a Native build

Copy the ELF and provide its required system libraries on a compatible Debian 12 x86-64 host. The Native executable runs directly. The compiler, Python used by the CLI, and LLVM build tools belong on the build host. Check system-library dependencies and the service response on the target before switching traffic. Use the [IPv4 listener options](#bind-a-service-to-ipv4) to select the address for deployment.

PostgreSQL-enabled ELFs require a glibc loader that provides `GLIBC_ABI_DT_RELR`. Run these services on the validated Debian 12 x86-64 target and configure the explicit non-TLS PostgreSQL transport on a trusted or isolated network. [PostgreSQL deployment scope](compatibility.md#v140)

The v1.2.0 adoption fixture includes a project manifest for the pinned upstream `hello-fastapi` app. Place that manifest next to upstream `main.py` and use the Native service commands above. A request to the root of the resulting service returns `{"Hello":"World"}`. [Pinned app, manifest, and requests](../../benchmarks/fixtures/fastapi/v120-a0/)

## Cache, diagnostics, and rollback

Install `strace` on the build host to use `pyrustc build --cache-dir .pyrustc-cache`. The CLI checks recorded input identities before reuse and preserves the previously built ELF if a new build fails. [Build cache implementation](../../tools/packaging/build_cache.py)

| CLI exit code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Source error or unsupported feature in the selected profile |
| `2` | Command or project configuration error |
| `3` | Build environment, toolchain, linker, or compiler error |

For Native HTTP diagnostics, set `PYRUSTC_HTTP_LOG=1` when starting the service. A status in the server log records the response prepared by the server. Verify client receipt separately.

To restore the Native v1.3.0 compiler already installed under the same prefix, run `./install.sh --prefix "$HOME/.local" --rollback v1.3.0` from an extracted installer directory and confirm with `pyrustc --version`. To roll back a service, redeploy its previous ELF, restart it, and verify a TCP response. The application controls recovery of its persistent state. [Offline installation and rollback evidence](../benchmarks/evidence/v1.4.0/r1/final/installer-verification.json)
