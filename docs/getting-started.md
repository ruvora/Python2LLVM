# Install, build, and deploy

The supported V180-r1 build and runtime platform is Debian 12 x86-64. The build environment uses system Python 3.11, glibc 2.36, GCC 12.2, and GNU ld 2.40. Native HTTP builds also need `opt-19` and `llc-19`. The installer supplies the pyrustc compiler, its LLVM library, and the packaged link inputs. [Platform and toolchain details](architecture-design-v180/01-user-guide.md)

## Install from the release bundle

Unpack `python2llvm-v1.0.0-linux-x86_64.tar.gz`, which contains the approved V180-r1 installer. Run these commands from its `install/native` directory.

```sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
pyrustc --version
```

For a Hybrid project, use the installer in `install/hybrid` and select `profile = "hybrid"` in `pyrustc.toml`. The installed bundle versions are `v180-r1` and `v180-r1-hybrid`.

## Build the examples

From the source repository root, try the [hello](../examples/hello/) CLI.

```sh
cd examples/hello
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o hello
./hello
```

The output is `42`. The `pyrustc.toml` file resolves project-relative paths and selects the entry point, profile, and target.

Return to the repository root and build the [order service](../examples/order-service/).

```sh
cd examples/order-service
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o order-service
./order-service --listen 127.0.0.1:8000
```

In a second terminal, check `curl -fsS http://127.0.0.1:8000/health`. For a multi-module example with shared state, build [inventory-service](../examples/inventory-service/) from its own configuration. Its entry point uses an app factory. With the inventory service listening on port 8000, `curl -fsS http://127.0.0.1:8000/stock/notebook` returns `{"sku":"notebook","available":5}` on a fresh start.

## Deploy a Native build

Copy the ELF to a compatible Debian 12 x86-64 host with its required system libraries. The target runs the ELF directly. Use the [full deployment guide](architecture-design-v180/01-user-guide.md) for the cache option, dependency locks, request logs, and installation and application rollback procedures.
