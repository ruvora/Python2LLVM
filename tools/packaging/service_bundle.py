import shutil

from product import HTTP_LOWERERS


def install_service_tools(payload, workspace, hosts, launcher):
    service = payload / "service"
    scripts = service / "scripts"
    scripts.mkdir(parents=True)
    inputs = workspace / "tools/build-support/v180-r1"
    frozen = inputs / "host-source/scripts"
    for name in HTTP_LOWERERS:
        source = inputs if name == "build-v178-http-a4-stream.py" else frozen
        shutil.copyfile(source / name, scripts / name)
    shutil.copyfile(inputs / "composed-shell.py", service / "composed-shell.py")
    for name in ("composed.a", "inventory.a"):
        (service / name).write_bytes((hosts / name).read_bytes())
    (service / "entry.c").write_bytes(launcher.read_bytes())
    return sorted(path for path in service.rglob("*") if path.is_file())
