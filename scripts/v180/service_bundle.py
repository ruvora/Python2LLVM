import tarfile

from product import HTTP_LOWERERS


def install_service_tools(payload, workspace, hosts, launcher):
    service = payload / "service"
    scripts = service / "scripts"
    scripts.mkdir(parents=True)
    baseline = workspace / "target/native-v179/r1"
    frozen = baseline / "frozen-inputs"
    revision = workspace / "target/native-v178/r178-release/pyrustc-v178"
    with tarfile.open(revision / "app/s09-aot-inputs.tar.gz", "r:gz") as source:
        def member(name):
            with source.extractfile(f"./{name}") as content:
                return content.read()

        for name in HTTP_LOWERERS:
            content = ((frozen / name).read_bytes() if name == "build-v178-http-a4-stream.py"
                       else member(f"scripts/{name}"))
            (scripts / name).write_bytes(content)
        (service / "composed-shell.py").write_bytes(member("compat/web/apps/fastapi_reference/app.py"))
    for name in ("composed.a", "inventory.a"):
        (service / name).write_bytes((hosts / name).read_bytes())
    (service / "entry.c").write_bytes(launcher.read_bytes())
    return sorted(path for path in service.rglob("*") if path.is_file())
