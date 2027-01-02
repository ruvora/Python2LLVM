#!/bin/bash
# Assemble the review artifacts from the verified installers and frozen sources.
set -euo pipefail
root=${1:?qualification root}
source=${2:?frozen source tar with the source/ prefix}
archive=${3:?approved v1.3.0 installer archive}
out=${4:?new distribution directory}
release=python2llvm-v1.4.0-linux-x86_64
previous=python2llvm-v1.3.0-linux-x86_64
relink=third-party/relink

approved=$(python3 -B -c 'import json; print(json.load(open("archive/releases/v1.3.0/RELEASE-BASELINE.json"))["installer_asset"]["sha256"])')
printf '%s  %s\n' "$approved" "$archive" | sha256sum --check --quiet
mkdir "$out"
stage=$(mktemp -d "$out/.staging.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
tar -xzf "$archive" -C "$stage" "$previous/third-party"
bundle="$stage/$release"
mkdir -p "$bundle/install" "$stage/cargo/registry"
cp -al "$root/candidate"/{native,hybrid} "$bundle/install/"
cp -a "$stage/$previous/third-party" "$bundle/"
cp LICENSE "$bundle/"
cp third-party/NOTICES.md "$bundle/third-party/"
cp "$relink"/{relink_native_v110.py,v1.4.0.md} "$bundle/$relink/"
rm -- "$bundle/$relink/native-v1.3.0-source.tar.gz"

cp -a "${CARGO_HOME:-$HOME/.cargo}"/registry/{cache,index} "$stage/cargo/registry/"
cp "$source" "$stage/native-source.tar"
tar -rf "$stage/native-source.tar" -C "$stage" cargo/registry
gzip -n -2 -c "$stage/native-source.tar" > "$bundle/$relink/native-v1.4.0-source.tar.gz"

cat > "$bundle/START-HERE.md" <<'MARKDOWN'
# Python2LLVM v1.4.0

Install on Debian 12 Linux x86-64.

```sh
./install/native/install.sh --prefix "$HOME/.local"
"$HOME/.local/bin/pyrustc" --version
```

Use `install/hybrid/install.sh` for the Hybrid-enabled installer. PostgreSQL
ELFs use packed relative relocations and require a glibc loader that provides
`GLIBC_ABI_DT_RELR`. Both profiles include the toolchain pieces needed to link
these ELFs offline.

- [MIT license](LICENSE)
- [Third-party notices](third-party/NOTICES.md)
- [Offline relink procedure](third-party/relink/v1.4.0.md)
MARKDOWN

tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --hard-dereference \
    -cf - -C "$stage" "$release" | gzip -n -2 > "$out/$release.tar.gz"
gzip -n -2 -c "$source" > "$out/python2llvm-v1.4.0-source.tar.gz"
(cd "$out"; sha256sum "$release.tar.gz" python2llvm-v1.4.0-source.tar.gz > SHA256SUMS; sha256sum -c SHA256SUMS)
