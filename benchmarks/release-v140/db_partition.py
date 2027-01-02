"""Manage the dedicated PostgreSQL release-measurement partition."""
from argparse import ArgumentParser
import errno
import json
from pathlib import Path
import time

ROOT = Path("/cg")
PARTITION = ROOT / "pyrustc-v140-postgresql"
CPUS = set(range(4, 10))


def read(path):
    return path.read_text().strip()


def mask(specification):
    result = set()
    for chunk in filter(None, specification.split(",")):
        first, _, last = chunk.partition("-")
        result.update(range(int(first), int(last or first) + 1))
    return result


def verify_partition():
    assert read(PARTITION / "cpuset.cpus.partition") == "isolated"
    assert mask(read(PARTITION / "cpuset.cpus.effective")) == CPUS
    for sibling in ROOT.iterdir():
        effective = sibling / "cpuset.cpus.effective"
        if sibling != PARTITION and effective.is_file():
            assert mask(read(effective)).isdisjoint(CPUS), sibling


def create():
    online = mask(read(Path("/sys/devices/system/cpu/online")))
    assert CPUS <= online and mask(read(ROOT / "cpuset.cpus.effective")) == online
    for cpu, sibling in ((4, 5), (6, 7), (8, 9)):
        path = Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
        assert mask(read(path)) == {cpu, sibling}, path
    PARTITION.mkdir()
    try:
        (PARTITION / "cpuset.mems").write_text(read(ROOT / "cpuset.mems.effective"))
        (PARTITION / "cpuset.cpus").write_text("4-9")
        if (PARTITION / "cpuset.cpus.exclusive").is_file():
            (PARTITION / "cpuset.cpus.exclusive").write_text("4-9")
        (PARTITION / "cpuset.cpus.partition").write_text("isolated")
        (PARTITION / "cgroup.subtree_control").write_text("+cpuset +cpu +memory +pids +io")
        verify_partition()
    except BaseException:
        PARTITION.rmdir()
        raise


def verify(app_pid, database_pid, other_pid):
    verify_partition()
    checks = {}
    for role, pid, expected in (("app_client", app_pid, {4, 6}), ("postgresql", database_pid, {8}),
                                ("other", other_pid, None)):
        process = Path(f"/proc/{pid}")
        path = ROOT / read(process / "cgroup").partition("0::/")[2]
        cpus = mask(read(path / "cpuset.cpus.effective"))
        if expected is None:
            assert not path.is_relative_to(PARTITION) and cpus.isdisjoint(CPUS)
        else:
            assert path.is_relative_to(PARTITION) and cpus == expected
            assert read(path / "cpu.max") == "max 100000"
            assert read(path / "memory.max") == "4294967296"
        checks[role] = {"path": str(path), "cpus": sorted(cpus)}
    print(json.dumps({"partition": sorted(CPUS), "groups": checks}, indent=2))


def remove():
    online_path = Path("/sys/devices/system/cpu/online")
    docker_effective = ROOT / "docker/cpuset.cpus.effective"
    deadline = time.monotonic() + 5
    while True:
        try:
            PARTITION.rmdir()
        except FileNotFoundError:
            pass
        except OSError as error:
            if error.errno not in {errno.EBUSY, errno.ENOTEMPTY}:
                raise
        online = mask(read(online_path))
        root = mask(read(ROOT / "cpuset.cpus.effective"))
        docker = mask(read(docker_effective))
        if not PARTITION.exists() and root == docker == online:
            print(json.dumps({"restored": True, "root_cpus": sorted(root), "docker_cpus": sorted(docker)}))
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"CPU restoration did not settle: root={sorted(root)}, docker={sorted(docker)}")
        time.sleep(.1)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("create", "verify", "remove"))
    parser.add_argument("pids", nargs="*", type=int)
    args = parser.parse_args()
    {"create": create, "verify": verify, "remove": remove}[args.action](*args.pids)
