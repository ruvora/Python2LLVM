# Rebuilding Python2LLVM v1.0.0 with modified Malachite

This kit ships with the V180-r1 Native and Hybrid installer payloads. It contains the exact locked Malachite sources, the approved compiler sources, Cargo manifests and locks, the frozen registry inputs, and the build and local installation procedure. The five Malachite crates use LGPL-3.0-only. [Malachite notice and license locations](../NOTICE-MALACHITE.md)

## Build environment

Use Debian 12 Linux x86-64, Python 3.11 or newer, GCC 12.2, GNU binutils 2.40, LLVM 19.1.7 development files, and the pinned Rust toolchains below. Native uses Rust 1.100.1. Hybrid uses `nightly-2026-12-03` with `rustc-dev` and `llvm-tools-preview`. `Dockerfile` prepares these tools. Obtain the tools first. The compiler rebuild then runs with Cargo offline and can run in a container with networking disabled.

Run from the extracted installer directory. On a Linux Docker host, the following starts a shell with the package mounted read-only and a named volume for editable sources and build results.

```sh
docker build --platform linux/amd64 -t python2llvm-v180-relink third-party/relink
docker run --rm -it --network none \
  --mount "type=bind,source=$PWD,target=/release,readonly" \
  --mount type=volume,source=python2llvm-v180-relink,target=/work \
  -w /release python2llvm-v180-relink bash
```

## Replace the library and rebuild

1. Extract the approved source and frozen inputs into a new work directory.

   ```sh
   python3 third-party/relink/relink.py /work/build prepare
   ```

2. Edit the Rust source of the desired crate in `/work/build/libraries/`. Keep the Cargo package names and versions intact and preserve the interfaces used by the compiler. For example, `malachite-bigint-0.2.3/src/bigint.rs` contains integer parsing. Cargo builds from the editable copies through a local `[patch.crates-io]` configuration. The script checks that the remaining locked dependency identities are preserved.

3. Rebuild and link the compiler. Build Native for either installer profile. Also build Hybrid when preparing the Hybrid installer.

   ```sh
   python3 third-party/relink/relink.py /work/build build native
   python3 third-party/relink/relink.py /work/build build hybrid
   ```

   `build PROFILE --pristine` builds with the original locked crates in a separate output directory when a control build is useful.

## Install a local modified build

The next commands prepare a separate installer and prefix. The script verifies the original payload, replaces the compiler and, for Hybrid, its matching build libraries, and writes a local release manifest. Use either or both profiles as needed.

```sh
python3 third-party/relink/relink.py /work/build bundle native /work/native-bundle
/work/native-bundle/install.sh --prefix /work/native-install
/work/native-install/bin/pyrustc --version

python3 third-party/relink/relink.py /work/build bundle hybrid /work/hybrid-bundle
/work/hybrid-bundle/install.sh --prefix /work/hybrid-install
/work/hybrid-install/bin/pyrustc --version
```

Use the selected prefix's `bin/pyrustc` with `build --project pyrustc.toml -o dist/program`, then run the generated ELF. The local version name ends in `-malachite-local`. The original archive and any existing installation remain available for comparison. See `docs/01-user-guide.md` at the root of the original installer for project configuration and deployment examples.

The bundled `.rlib` files are build outputs. Rebuilding through the source patch allows Rust to regenerate the dependent metadata and recompile affected crates. The separate HTTP transport archives use their approved bytes.

[Debian 12 relinking verification](VERIFICATION.md)
