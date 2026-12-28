#!/usr/bin/env bash
# Run each phase in a clean, network-disabled container using only the extracted archive.
set -euo pipefail
mode=${1:?usage: restore-r1.sh native|web|apps RELEASE OUTPUT}
release=$(realpath "${2:?provide the verified extraction}")
out=$(realpath "${3:?provide the restoration results directory}")
test "$(ls /sys/class/net)" = lo
mkdir /repo
cp -a "$release/sources/repo/." /repo/

case $mode in
native)
    mkdir -p /tmp/v179-cargo /repo/target/native-v179/a3/s03-compiler-01
    cp -a /repo/target/native-v178/r178-release/pyrustc-v178/build-deps/cargo/native/registry /tmp/v179-cargo/
    cp -a /repo/target/native-v179/r1/frozen-inputs/{compiler,native} /repo/target/native-v179/a3/s03-compiler-01/
    cd /repo/target/native-v179/a3/s03-compiler-01/native
    export CARGO_HOME=/tmp/v179-cargo CARGO_TARGET_DIR=/tmp/v179-native-target
    cargo build --offline --locked --release --bin pyrustc-native > "$out/native-build.log" 2>&1
    cargo test --offline --locked --release --lib > "$out/native-tests.log" 2>&1
    grep -F '92 passed; 0 failed' "$out/native-tests.log"
    cmp /tmp/v179-native-target/release/pyrustc-native "$release/install/native/payload/bin/pyrustc-native"
    cp /tmp/v179-native-target/release/pyrustc-native "$out/native-compiler"
    printf 'Native compiler identical; 92/92 unit tests\n'
    ;;
web)
    export RUSTUP_TOOLCHAIN=nightly-2026-12-03-x86_64-unknown-linux-gnu
    export PYRUSTC_V180_HOST_STAGE=/tmp/tmp.czJirZYyIj CARGO_TARGET_DIR=/work/a3-host-target
    bash /repo/scripts/v180/build-service-hosts.sh "$out/hosts" > "$out/host-build.log" 2>&1
    for name in composed.a inventory.a; do
        cmp "$out/hosts/$name" "$release/install/hybrid/payload/service/$name"
    done
    printf 'Native host archives identical 2/2\n'
    export CARGO_HOME=/work/cargo CARGO_TARGET_DIR=/work/compat
    mkdir -p "$CARGO_HOME"
    cp -a /repo/target/native-v178/r178-release/pyrustc-v178/build-deps/cargo/web/registry "$CARGO_HOME/"
    bash /repo/scripts/v180/build-hybrid-compiler.sh > "$out/hybrid-build.log" 2>&1
    sysroot=$(rustc --print sysroot)
    python3 -B - "$release" "$out" "$sysroot" <<'PY'
from pathlib import Path
import filecmp
import runpy
import shutil
import sys

release, out, sysroot = map(Path, sys.argv[1:])
sys.path.insert(0, "/repo/scripts/v180")
files = runpy.run_path("/repo/scripts/v180/make-bundle.py")["hybrid_files"]
entries = list(files(Path("/work/compat/debug/pyrustc"), sysroot))
assert len(entries) == 721
payload = release / "install/hybrid/payload"
for path, source, mode in entries:
    assert filecmp.cmp(source, payload / path, shallow=False), path
    if path == "hybrid/bin/pyrustc":
        relative = "compiler/pyrustc"
    elif path.startswith("hybrid/deps/"):
        relative = "compiler/" + path.removeprefix("hybrid/deps/")
    else:
        relative = path.removeprefix("hybrid/")
    target = out / "rebuilt" / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    target.chmod(mode)
print(f"Restored Hybrid compiler and dependencies byte match {len(entries)}/{len(entries)}")
PY
    ;;
apps)
    test -f "$out/native-compiler" && test -f "$out/rebuilt/compiler/pyrustc"
    root=/work/a3-final
    build=$root/r1-hybrid-prep
    projects=$root/a4-clean-validation
    mkdir -p "$build" "$projects"
    cp -a "$release/projects/." "$projects/"
    chown -R 65534:65534 "$root"
    export REVIEW_RELEASE=$release REVIEW_OUT=$out REVIEW_BUILD=$build REVIEW_PROJECTS=$projects
    export REVIEW_HYBRID_VERSION
    REVIEW_HYBRID_VERSION=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' \
        "$release/install/hybrid/payload/release.json")
    setpriv --reuid=65534 --regid=65534 --clear-groups bash -se <<'USER'
set -euo pipefail
cd "$REVIEW_BUILD"
python3 -B /repo/scripts/v180/make-bundle.py --out restored-bundle --version "$REVIEW_HYBRID_VERSION" \
    --engine "$REVIEW_OUT/native-compiler" \
    --llvm "$REVIEW_RELEASE/install/hybrid/payload/lib/libLLVM.so.19.1" \
    --service-workspace /repo --service-hosts "$REVIEW_OUT/hosts" \
    --hybrid-compiler "$REVIEW_OUT/rebuilt/compiler/pyrustc" \
    --hybrid-sysroot "$REVIEW_OUT/rebuilt/sysroot"
cmp restored-bundle/payload/release.json "$REVIEW_RELEASE/install/hybrid/payload/release.json"
./restored-bundle/install.sh --prefix "$PWD/install"
cli="$PWD/install/bin/pyrustc"
mkdir "$REVIEW_PROJECTS/dist"
rebuild() {
    local project=$1 output=$2 approved=$3
    "$cli" check --project "$REVIEW_PROJECTS/$project/pyrustc.toml"
    strace -f -e execve -o "$PWD/$project.exec" "$cli" build --project "$REVIEW_PROJECTS/$project/pyrustc.toml" -o "$output"
    cmp "$output" "$REVIEW_RELEASE/bin/$approved"
    printf 'Restored %s ELF identical\n' "$approved"
}
rebuild fastapi_reference "$REVIEW_PROJECTS/dist/fastapi_reference" a7a
rebuild stock_reservation "$REVIEW_PROJECTS/dist/stock_reservation" a7b
rebuild stock-4096 "$REVIEW_PROJECTS/dist/stock-4096" stock-4096
rebuild stock-2048 "$REVIEW_PROJECTS/dist/stock-2048" stock-2048
if grep -Eq 'execve\("([^"]*/)?(rustc|cargo)(-[^"/]*)?",.*\) += 0$' fastapi_reference.exec stock_reservation.exec stock-*.exec; then
    exit 1
fi
rebuild filetype "$PWD/filetype" filetype
(cd "$REVIEW_PROJECTS/filetype" && "$REVIEW_BUILD/filetype" | grep -F 'File MIME type: image/jpeg')
"$REVIEW_RELEASE/install/native/install.sh" --prefix "$PWD/install"
"$cli" --version
"$cli" build --project "$REVIEW_PROJECTS/fastapi_reference/pyrustc.toml" -o "$PWD/native-only-service"
cmp "$PWD/native-only-service" "$REVIEW_RELEASE/bin/a7a"
"$REVIEW_RELEASE/install/native/install.sh" --prefix "$PWD/install" --rollback "$REVIEW_HYBRID_VERSION"
"$cli" --version | grep -F "pyrustc $REVIEW_HYBRID_VERSION"
ulimit -s 8192
python3 -B - "$REVIEW_PROJECTS/dist" <<'PY'
from http.client import HTTPConnection
import json
from pathlib import Path
import socket
import subprocess
import sys
import time

dist = Path(sys.argv[1])
for app, route in (("fastapi_reference", "/health"), ("stock_reservation", "/stock/notebook")):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    with subprocess.Popen([dist / app, "--listen", f"127.0.0.1:{port}"], stderr=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 5
            while True:
                conn = HTTPConnection("127.0.0.1", port, timeout=2)
                try:
                    conn.request("GET", route, headers={"Connection": "close"})
                    reply = conn.getresponse()
                    assert reply.status == 200
                    body = json.loads(reply.read())
                    if app == "stock_reservation":
                        assert body == {"sku": "notebook", "available": 5}
                    break
                except ConnectionRefusedError:
                    assert proc.poll() is None and time.monotonic() < deadline
                    time.sleep(.02)
                finally:
                    conn.close()
        finally:
            proc.terminate()
            assert proc.wait(timeout=8) == 0
print("Restored native service TCP 2/2; default 8 MiB stack")
PY
USER
    printf 'Archive-only product restoration complete\n'
    ;;
*) exit 2 ;;
esac
