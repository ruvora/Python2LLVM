# Install, build, and deploy

Use Debian 12 Linux x86-64. The v1.0.0 build CLI uses system Python 3.11 and checks glibc 2.36, GCC 12.2, and GNU ld 2.40. Native HTTP builds also use `opt-19` and `llc-19` from LLVM 19.1.7. The release bundle supplies the compiler and its bundled libraries. [Compatibility](compatibility.md) · [Building the compiler from source](../../tools/README.md)

## Install from the release bundle

Download and extract `python2llvm-v1.0.0-linux-x86_64.tar.gz`. From its `install/native` directory, run the following commands. Use `install/hybrid` for the Hybrid-enabled installation. [GitHub release](https://github.com/ruvora/Python2LLVM/releases/tag/v1.0.0)

```sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
pyrustc --version
```

The installed identifiers are `v180-r1` and `v180-r1-hybrid`. Select `profile = "hybrid"` in the project file to build a Hybrid CLI application.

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

## Try the v1.1.0 candidate service path

Use a matching candidate installer locally. The public v1.0.0 archive follows the installation instructions above. From the repository root, build the candidate's [card catalog fixture](../../benchmarks/fixtures/fastapi/a8a/) with the same public commands.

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

A fresh instance returns `{"size":0}`. The supplied configuration contains `[service]` with `concurrency = "sequential"`, an explicit choice for the catalog's shared-state access. Omit the setting to request the default `preserve` policy. Under that policy, the compiler rejects a service when its analyzed effects cannot preserve the supported concurrency behavior. [Candidate compatibility](compatibility.md#v110-release-candidate)

## Deploy a Native build

Copy the ELF and provide its required system libraries on a compatible Debian 12 x86-64 host. The Native executable runs directly. The compiler, Python used by the CLI, and LLVM build tools belong on the build host. Check system-library dependencies and the service response on the target before switching traffic. The v1.0.0 HTTP listener uses loopback.

## Cache, diagnostics, and rollback

Install `strace` on the build host to use `pyrustc build --cache-dir .pyrustc-cache`. The CLI checks recorded input identities before reuse and preserves the previously built ELF if a new build fails. [Build cache implementation](../../tools/packaging/build_cache.py)

| CLI exit code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Source error or unsupported feature in the selected profile |
| `2` | Command or project configuration error |
| `3` | Build environment, toolchain, linker, or compiler error |

For Native HTTP diagnostics, set `PYRUSTC_HTTP_LOG=1` when starting the service. A status in the server log records the response prepared by the server. Verify client receipt separately.

To restore a compiler version already installed under the same prefix, run `./install.sh --prefix "$HOME/.local" --rollback v180-r1` from an extracted installer directory and confirm with `pyrustc --version`. To roll back a service, redeploy its previous ELF, restart it, and verify a TCP response. The application controls recovery of its persistent state.
