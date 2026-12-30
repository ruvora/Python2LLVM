#!/bin/bash
# Assemble release-shaped files privately and verify them without networking.
set -euo pipefail
root=${1:?qualification directory}
source=${2:?frozen product source tar with a source prefix}
archive=${3:?approved v1.2.0 installer archive}
out=${4:?new output directory}
projects=${5:?locked service projects}
export PYTHONPATH=tools/packaging:benchmarks/release-v110
release=python2llvm-v1.3.0-linux-x86_64
previous=python2llvm-v1.2.0-linux-x86_64
relink=third-party/relink
mkdir "$out"
scratch=$(mktemp -d "$out/.staging.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT

approved_hash=$(python3 -B -c 'import json; print(json.load(open("archive/releases/v1.2.0/RELEASE-BASELINE.json"))["installer_asset"]["sha256"])')
printf '%s  %s\n' "$approved_hash" "$archive" | sha256sum -c -
tar -xzf "$archive" -C "$scratch" "$previous/third-party"
mkdir "$scratch/$release"
manifest="$scratch/$release"
mkdir "$manifest/install"
cp -al "$root/candidate"/{native,hybrid} "$manifest/install/"
cp -a "$scratch/$previous/third-party" "$manifest/"
cp LICENSE "$manifest/"
cp third-party/NOTICES.md "$manifest/third-party/"
cp "$relink"/{relink_native_v110.py,v1.3.0.md} "$manifest/$relink/"
previous_kit="$manifest/$relink/native-v1.2.0-source.tar.gz"
tar -xzf "$previous_kit" -C "$scratch" --wildcards source/crates/native/Cargo.lock "cargo/registry/*"
tar -xOf "$source" source/crates/native/Cargo.lock | cmp - "$scratch/source/crates/native/Cargo.lock"
cp "$source" "$scratch/native-source.tar"
tar -rf "$scratch/native-source.tar" -C "$scratch" cargo/registry
gzip -n -2 -c "$scratch/native-source.tar" > "$manifest/$relink/native-v1.3.0-source.tar.gz"
rm -- "$previous_kit"

cat > "$manifest/START-HERE.md" <<'MARKDOWN'
# Python2LLVM v1.3.0

Install on Debian 12 Linux x86-64.

```sh
./install/native/install.sh --prefix "$HOME/.local"
"$HOME/.local/bin/pyrustc" --version
```

Use `install/hybrid/install.sh` for the Hybrid-enabled installer.
The installer verifies the files listed in its payload manifest.

- [MIT license](LICENSE)
- [Third-party notices](third-party/NOTICES.md)
- [Relink with modified Malachite](third-party/relink/v1.3.0.md)
MARKDOWN

tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --hard-dereference \
    -cf - -C "$scratch" "$release" | gzip -n -2 > "$out/$release.tar.gz"
gzip -n -2 -c "$source" > "$out/python2llvm-v1.3.0-source.tar.gz"
(cd "$out"; sha256sum "$release.tar.gz" python2llvm-v1.3.0-source.tar.gz > SHA256SUMS; sha256sum -c SHA256SUMS)

mkdir "$scratch/extracted"
tar -xzf "$out/$release.tar.gz" -C "$scratch/extracted"
tested="$scratch/extracted/$release"
python3 -B benchmarks/release-v130/verify_installers.py "$tested" \
    /build/v130-a4/python2llvm-v1.2.0-linux-x86_64 "$projects" "$root/candidate/freeze.json" \
    "$out/installer-verification.json"
python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" prepare \
    --source-archive native-v1.3.0-source.tar.gz
python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" build
python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" bundle native "$scratch/relinked"
"$scratch/relinked/install.sh" --prefix "$scratch/relinked-prefix"
"$scratch/relinked-prefix/bin/pyrustc" build --project examples/hello/pyrustc.toml -o "$scratch/hello"
test "$("$scratch/hello")" = 42
printf '%s\n' 'ThinLTO relink, installation and offline CLI build passed' > "$out/relink-verification.txt"
