#!/bin/bash
# Assemble and verify the release installers and offline relinking inputs.
set -euo pipefail

approved=${1:?extracted and verified v1.1.0 distribution}
candidate=${2:?frozen v1.2.0 Native bundle}
hybrid=${3:?qualified v1.2.0 Hybrid bundle}
source=${4:?frozen v1.2.0 git archive with a source prefix}
out=${5:?new output directory}
projects=${6:-}

release=python2llvm-v1.2.0-linux-x86_64
mkdir "$out"
stage=$(mktemp -d "$out/.staging.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
distribution="$stage/$release"
relink=third-party/relink
mkdir -p "$distribution/install"
cp -al "$candidate" "$distribution/install/native"
cp -al "$hybrid" "$distribution/install/hybrid"
cp -a "$approved/third-party" "$distribution/third-party"
cp LICENSE "$distribution/"
cp third-party/NOTICES.md "$distribution/third-party/"
cp "$relink"/{relink_native_v110.py,v1.2.0.md} "$distribution/$relink/"

# The frozen source archive and the old registry seed are both needed. Reuse
# the seed only when the Native lock matches the prior relinking inputs.
old_kit="$approved/$relink/native-v1.1.0-source.tar.gz"
tar -xzf "$old_kit" -C "$stage" --wildcards source/crates/native/Cargo.lock "cargo/registry/*"
tar -xOf "$source" source/crates/native/Cargo.lock | cmp - "$stage/source/crates/native/Cargo.lock"
cp "$source" "$stage/native-source.tar"
tar -rf "$stage/native-source.tar" -C "$stage" cargo/registry
gzip -n -2 -c "$stage/native-source.tar" > "$distribution/$relink/native-v1.2.0-source.tar.gz"
rm -- "$distribution/$relink/native-v1.1.0-source.tar.gz"

cat > "$distribution/START-HERE.md" <<'MARKDOWN'
# Python2LLVM v1.2.0

Install Python2LLVM on Debian 12 Linux x86-64.

```sh
./install/native/install.sh --prefix "$HOME/.local"
"$HOME/.local/bin/pyrustc" --version
```

Use `install/hybrid/install.sh` for the Hybrid-enabled installer. The installer checks the files listed in its payload manifest against their recorded digests.

- [Release notes](https://github.com/ruvora/Python2LLVM/releases/tag/v1.2.0)
- [MIT license](LICENSE)
- [Third-party notices](third-party/NOTICES.md)
- [Relink with modified Malachite](third-party/relink/v1.2.0.md)
MARKDOWN

tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --hard-dereference \
    -cf - -C "$stage" "$release" | gzip -n -2 > "$out/$release.tar.gz"
(cd "$out"; sha256sum "$release.tar.gz" > installer.sha256; sha256sum -c installer.sha256)

# Read the published shape from the actual archive rather than the staging
# directory and recheck the packaged Native and Hybrid manifests.
mkdir "$stage/extracted"
tar -xzf "$out/$release.tar.gz" -C "$stage/extracted"
tested="$stage/extracted/$release"
PYTHONPATH=tools/packaging python3 -B - "$tested" <<'PY'
from pathlib import Path
import sys

from install import verify

root = Path(sys.argv[1])
native = verify(root / "install/native/payload")
hybrid = verify(root / "install/hybrid/payload")
assert native["version"] == "v1.2.0"
assert hybrid["version"] == "v1.2.0-hybrid"
assert native["files"] == {name: sha for name, sha in hybrid["files"].items()
                           if not name.startswith("hybrid/")}
assert (root / "third-party/relink/v1.2.0.md").is_file()
print("Packaged Native and Hybrid manifests match the qualified payload")
PY
python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" \
    prepare --source-archive native-v1.2.0-source.tar.gz
if [[ -n "$projects" ]]; then
    PYTHONPATH=tools/packaging:benchmarks/release-v110 python3 -B benchmarks/release-v120/verify_release_installers.py \
        "$tested" "$approved" "$projects" "$out/installer-verification.json"

    python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" build
    python3 -B "$tested/$relink/relink_native_v110.py" "$out/relink-work" bundle native "$stage/relinked"
    "$stage/relinked/install.sh" --prefix "$stage/relinked-prefix"
    "$stage/relinked-prefix/bin/pyrustc" build --project examples/hello/pyrustc.toml -o "$stage/relinked-hello"
    test "$("$stage/relinked-hello")" = 42
    printf '%s\n' 'ThinLTO relink, installation and offline CLI build passed' > "$out/relink-verification.txt"
fi
