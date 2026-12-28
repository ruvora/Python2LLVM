#!/bin/bash
# Stage local review installers and verified source inputs without publishing.
set -euo pipefail

workspace="${1:?expected the release worktree}"
stage="${2:?expected the frozen candidate staging directory}"
source="${3:?expected the compiler source tar with the source/ prefix}"
registry="${4:?expected the offline Cargo registry directory}"
native="${5:?expected the verified Native bundle}"
hybrid="${6:?expected the verified Hybrid bundle}"
review="$stage/candidate-distribution"
mkdir "$review"
mkdir "$review/install"
cp -al "$native" "$review/install/native"
cp -al "$hybrid" "$review/install/hybrid"
cp -a "$workspace/third-party" "$review/third-party"
cp "$workspace/LICENSE" "$review/LICENSE"
archive=$(mktemp "$stage/native-inputs.XXXXXXXX.tar")
trap 'rm -f -- "$archive"' EXIT
cp "$source" "$archive"
tar --append --file "$archive" --transform='s,^,cargo/registry/,' --directory "$registry" index cache
gzip -n -c "$archive" > "$review/third-party/relink/native-v1.1.0-source.tar.gz"
cat > "$review/START-HERE.md" <<'MARKDOWN'
# Python2LLVM v1.1.0-r1 candidate for Debian 12 x86-64

This archive is for local release review. The approved public version remains v1.0.0.

Run from the extracted archive root:

```sh
./install/native/install.sh --prefix "$HOME/.local"
"$HOME/.local/bin/pyrustc" --version
```

Use `./install/hybrid/install.sh` to install the Hybrid-enabled distribution instead. The installed CLI uses `pyrustc.toml` to select the profile and entry point.

- [Installation, build and deployment guide](https://github.com/ruvora/Python2LLVM/blob/release/v1.1.0/docs/guides/getting-started.md)
- [Candidate qualification](https://github.com/ruvora/Python2LLVM/pull/8)
- [MIT license](LICENSE)
- [Third-party notice inventory](third-party/README.md) and [candidate supplement](third-party/v1.1.0/README.md)
- [Relink the Native engine and common HTTP host](third-party/relink/v1.1.0.md)
MARKDOWN
