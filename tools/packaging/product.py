import hashlib
import os
from pathlib import Path
import platform
import re
import subprocess


TARGET = "x86_64-unknown-linux-gnu"
VERSION = re.compile(r"[a-z0-9][a-z0-9.-]{0,63}")
ENGINE = "bin/pyrustc-native"
HYBRID_ENGINE = "hybrid/bin/pyrustc"
HTTP_LOWERERS = (
    "build-v178-http-a1.py", "build-v178-http-a2.py", "build-v178-http-a3-context.py",
    "build-v178-http-a3-order.py", "build-v178-http-a3-stock.py", "build-v178-http-a4-headers.py",
    "build-v178-http-a4-stream.py", "build-v178-http-a5-lifetime.py", "build-v178-http-a5-lookups.py",
    "build-v178-http-a5-protected.py", "link-v178-http-a5.py",
)
COMPOSED_SERVICE_FILES = frozenset({
    "service/composed-shell.py", "service/composed.a", "service/entry.c",
    *(f"service/scripts/{name}" for name in HTTP_LOWERERS),
})
SERVICE_FILES = COMPOSED_SERVICE_FILES | {"service/inventory.a"}
V110_GENERAL_SERVICE_MODULES = (
    "dependency_cache", "dependency_graph", "http_parameters", "json_body", "model_schema",
    "ownership_flow", "request_ownership", "response_projection", "response_shapes",
    "route_graph", "service_effects", "service_ir", "service_state", "state_initialization",
    "validation_errors",
)
GENERAL_SERVICE_MODULES = (*V110_GENERAL_SERVICE_MODULES, "resource_lifetimes", "asyncpg_compat", "middleware_plan", "httpx_compat")
GENERAL_SERVICE_HOST = "service/generalized.a"
GENERAL_HTTP_HOST = "service/generalized-http.a"
GENERAL_IO_HOST = "service/generalized-io.a"
GENERAL_HTTP_CLIENT_HOST = "service/generalized-http-client.a"
GENERAL_POSTGRESQL_TLS_HOST = "service/generalized-postgresql-tls.a"
POSTGRESQL_LINKER = "service/linker/ld.lld"
POSTGRESQL_LINKER_LIBRARY = "service/lib/libLLVM.so.23.1-rust-1.102.0-nightly"
POSTGRESQL_LINKER_FILES = frozenset({POSTGRESQL_LINKER, POSTGRESQL_LINKER_LIBRARY})


class SourceError(Exception):
    pass


def syntax_diagnostic(error):
    return SourceError(f"{error.filename}:{error.lineno}:{error.offset}: SyntaxError: {error.msg}")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def local_file(root, name):
    relative = Path(name)
    if relative.is_absolute() or not relative.parts or ".." in relative.parts:
        raise ValueError("expected a relative file path inside the project")
    path = (root / relative).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError("file must resolve inside the project")
    return path


def run(root, *args, cwd=None, hybrid=False):
    env = {
        "PATH": "/usr/bin:/bin",
        "LD_LIBRARY_PATH": str(root / "lib"),
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
    }
    if "TMPDIR" in os.environ:
        env["TMPDIR"] = os.environ["TMPDIR"]
    engine = ENGINE
    if hybrid:
        engine = HYBRID_ENGINE
        sysroot = root / "hybrid/sysroot"
        env.update(
            LD_LIBRARY_PATH=str(sysroot / "lib"),
            PYRUSTC_SYSROOT=str(sysroot),
            PYRUSTC_LIB_DIR=str(root / "hybrid/deps"),
            PYRUSTC_PREBUILT_ONLY="1",
        )
    return subprocess.run(
        [root / engine, *args], cwd=cwd, env=env,
        capture_output=True, encoding="utf-8", errors="replace", check=False,
    )


def build_platform(*, http=False):
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise ValueError("build host must be Linux x86-64")
    os_release = platform.freedesktop_os_release()
    if os_release.get("ID") != "debian" or os_release.get("VERSION_ID") != "12":
        raise ValueError("this preview requires the Debian 12 build environment")
    probes = (
        (["/usr/bin/getconf", "GNU_LIBC_VERSION"], "glibc 2.36"),
        (["/usr/bin/cc", "-dumpfullversion"], "12.2.0"),
        (["/usr/bin/ld", "--version"], "GNU ld (GNU Binutils for Debian) 2.40"),
    )
    if http:
        probes += tuple(([f"/usr/bin/{tool}", "--version"], "Debian LLVM version 19.1.7")
                        for tool in ("opt-19", "llc-19"))
    for command, expected in probes:
        tool = Path(command[0]).name
        try:
            result = subprocess.run(
                command, capture_output=True, text=True, check=False,
                env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
            )
        except FileNotFoundError as error:
            raise ValueError(f"required build tool missing: {tool} ({command[0]})") from error
        if result.returncode or result.stdout.splitlines()[:1] != [expected]:
            raise ValueError(f"required build tool {tool}: expected {expected}")
