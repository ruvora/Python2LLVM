import shutil

from product import HTTP_LOWERERS


def install_service_tools(payload, workspace, hosts, launcher, *, include_inventory=True):
    service = payload / "service"
    scripts = service / "scripts"
    scripts.mkdir(parents=True)
    inputs = workspace / "tools/build-support/v180-r1"
    frozen = inputs / "host-source/scripts"
    for name in HTTP_LOWERERS:
        source = inputs if name == "build-v178-http-a4-stream.py" else frozen
        shutil.copyfile(source / name, scripts / name)
    shutil.copyfile(inputs / "composed-shell.py", service / "composed-shell.py")
    shutil.copyfile(hosts / "composed.a", service / "composed.a")
    if include_inventory:
        shutil.copyfile(hosts / "inventory.a", service / "inventory.a")
    (service / "entry.c").write_bytes(launcher.read_bytes())
    return sorted(path for path in service.rglob("*") if path.is_file())
