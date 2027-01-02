import argparse
import json
from pathlib import Path
import shutil

from product import (ENGINE, GENERAL_HTTP_CLIENT_HOST, GENERAL_HTTP_HOST, GENERAL_IO_HOST, GENERAL_POSTGRESQL_TLS_HOST,
                     GENERAL_SERVICE_HOST, GENERAL_SERVICE_MODULES,
                     HYBRID_ENGINE, POSTGRESQL_LINKER, POSTGRESQL_LINKER_LIBRARY, TARGET, VERSION, digest)
from service_bundle import install_service_tools


def hybrid_files(compiler, sysroot):
    yield HYBRID_ENGINE, compiler, 0o755
    profile = compiler.parent
    libraries = sorted(path for directory in ("deps", "build")
                       for path in (profile / directory).rglob("*")
                       if path.is_file() and path.suffix in {".rlib", ".rmeta", ".so", ".a"})
    if not any(path.match("libpyrustc_web_compat_runtime-*.rlib") for path in libraries):
        raise ValueError("Hybrid compiler requires its prebuilt compatibility runtime")
    for library in libraries:
        yield f"hybrid/deps/{library.relative_to(profile).as_posix()}", library, 0o644
    host = sysroot / "lib/rustlib" / TARGET
    if not any((host / "lib").glob("libstd-*.rlib")):
        raise ValueError("Hybrid sysroot requires a prebuilt Linux standard library")
    for library in sorted((sysroot / "lib").glob("*.so*")):
        if library.is_file():
            yield f"hybrid/sysroot/lib/{library.name}", library, 0o644
    for library in sorted(host.rglob("*")):
        if library.is_file():
            relative = library.relative_to(sysroot).as_posix()
            mode = 0o755 if library.stat().st_mode & 0o111 else 0o644
            yield f"hybrid/sysroot/{relative}", library, mode


def approved_hybrid_files(bundle):
    from install import hybrid_file, verify

    payload = (bundle / "payload").resolve()
    names = sorted(name for name in verify(payload)["files"] if hybrid_file(name))
    if HYBRID_ENGINE not in names:
        raise ValueError("the approved bundle requires a Hybrid payload")
    for name in names:
        path = payload / name
        yield name, path, path.stat().st_mode & 0o777


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--llvm", type=Path, required=True)
    parser.add_argument("--version", default="v180-a1-preview")
    parser.add_argument("--hybrid-compiler", type=Path)
    parser.add_argument("--hybrid-sysroot", type=Path)
    parser.add_argument("--hybrid-from-bundle", type=Path)
    parser.add_argument("--service-workspace", type=Path)
    parser.add_argument("--service-hosts", type=Path)
    parser.add_argument("--generalized-service-host", type=Path)
    parser.add_argument("--generalized-http-host", type=Path)
    parser.add_argument("--generalized-io-host", type=Path)
    parser.add_argument("--generalized-http-client-host", type=Path)
    parser.add_argument("--generalized-postgresql-tls-host", type=Path)
    parser.add_argument("--postgresql-linker", type=Path)
    args = parser.parse_args()
    if not VERSION.fullmatch(args.version):
        parser.error("invalid product version")
    if bool(args.hybrid_compiler) != bool(args.hybrid_sysroot):
        parser.error("Hybrid compiler and sysroot must be provided together")
    if args.hybrid_from_bundle and args.hybrid_compiler:
        parser.error("choose one Hybrid payload source")
    if bool(args.service_workspace) != bool(args.service_hosts):
        parser.error("service workspace and prebuilt service hosts must be provided together")
    if (args.generalized_http_host or args.generalized_io_host or args.generalized_postgresql_tls_host) and not args.generalized_service_host:
        parser.error("specialized hosts require the full generalized host")
    if args.postgresql_linker and not all((args.generalized_service_host, args.generalized_http_host,
                                          args.generalized_io_host)):
        parser.error("the PostgreSQL linker requires all three generalized service hosts")
    here = Path(__file__).resolve().parent
    args.out.mkdir()
    payload = args.out / "payload"
    payload.mkdir()
    files = {}
    inputs = [
        ("pyrustc", here / "pyrustc", 0o755),
        ("cli.py", here / "cli.py", 0o644),
        ("lockfile.py", here / "lockfile.py", 0o644),
        ("build_cache.py", here / "build_cache.py", 0o644),
        ("product.py", here / "product.py", 0o644),
        ("service.py", here / "service.py", 0o644),
        ("service_contract.py", here / "service_contract.py", 0o644),
        (ENGINE, args.engine, 0o755),
        ("lib/libLLVM.so.19.1", args.llvm, 0o644),
    ]
    if args.hybrid_from_bundle:
        inputs.extend(approved_hybrid_files(args.hybrid_from_bundle))
    elif args.hybrid_compiler:
        inputs.extend(hybrid_files(args.hybrid_compiler, args.hybrid_sysroot))
    if args.generalized_service_host:
        inputs.append((GENERAL_SERVICE_HOST, args.generalized_service_host, 0o644))
        inputs.extend((f"{module}.py", here / f"{module}.py", 0o644) for module in GENERAL_SERVICE_MODULES)
    if args.generalized_http_host:
        inputs.append((GENERAL_HTTP_HOST, args.generalized_http_host, 0o644))
    if args.generalized_io_host:
        inputs.append((GENERAL_IO_HOST, args.generalized_io_host, 0o644))
    if args.generalized_http_client_host:
        inputs.append((GENERAL_HTTP_CLIENT_HOST, args.generalized_http_client_host, 0o644))
    if args.generalized_postgresql_tls_host:
        inputs.append((GENERAL_POSTGRESQL_TLS_HOST, args.generalized_postgresql_tls_host, 0o644))
    if args.postgresql_linker:
        inputs.extend((name, args.postgresql_linker / Path(name).name, mode)
                      for name, mode in ((POSTGRESQL_LINKER, 0o755), (POSTGRESQL_LINKER_LIBRARY, 0o644)))
    for name, source, mode in inputs:
        destination = payload / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        destination.chmod(mode)
        files[name] = digest(destination)
    if args.service_workspace:
        # The generalized CLI can fall back only to the composed service path.
        for path in install_service_tools(payload, args.service_workspace, args.service_hosts,
                                          here / "service-entry.c",
                                          include_inventory=args.generalized_service_host is None):
            files[path.relative_to(payload).as_posix()] = digest(path)
    (payload / "release.json").write_text(
        json.dumps({"version": args.version, "target": TARGET, "files": files}, indent=2) + "\n",
        encoding="utf-8",
    )
    for name in ("install.sh", "install.py", "product.py"):
        shutil.copyfile(here / name, args.out / name)
    (args.out / "install.sh").chmod(0o755)


if __name__ == "__main__":
    main()
