"""Checks for the V173 source module linker and A2 integration."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

MODEL = """\
class Item:
    name: str
    price: int

    def __init__(self, name: str, price: int) -> None:
        self.name = name
        self.price = price


class Order:
    items: list[Item]
    quantities: dict[str, int]

    def __init__(self, items: list[Item], quantities: dict[str, int]) -> None:
        self.items = items
        self.quantities = quantities

    def total(self, /, *, surcharge: int = 0) -> int:
        result = surcharge
        for item in self.items:
            result += item.price * self.quantities[item.name]
        return result
"""
SERVICE = """\
from model import Order


def quote(order: Order, surcharge: int = 0) -> int:
    try:
        return order.total(surcharge=surcharge)
    except KeyError:
        return -1
    finally:
        print("close")
"""
ORDER = """\
from model import Item, Order
from service import quote

item = Item("tea", price=10)
order = Order([item], {"tea": 2})
print(quote(order, surcharge=3))
del order.quantities["tea"]
print(quote(order))
"""
RECORD = """\
class Entry:
    value: int

    def __init__(self, value: int) -> None:
        self.value = value
"""

PROGRAMS = {
    "a2-order": ({"main.py": ORDER, "model.py": MODEL, "service.py": SERVICE},
        0, "close\n23\nclose\n-1\n", None),
    "a2-init-once": ({
        "main.py": ORDER + "import model as m\nimport model as m\nprint(m.Item('same', 7).price)\n",
        "model.py": 'print("model")\n' + MODEL, "service.py": SERVICE,
    }, 0, "model\nclose\n23\nclose\n-1\n7\n", None),
    "shared-module-root": ({
        "main.py": "from root import values\nfrom interface import values as external\n"
                   "external.append(4)\nprint(values is external)\nprint(values[1])\n",
        "root.py": "print(1)\nvalues: list[int] = [3]\n",
        "interface.py": "from root import values\n",
    }, 0, "1\nTrue\n4\n", None),
    "default-and-local-shadow": ({
        "main.py": "import lib\nprint(lib.count())\nprint(lib.count())\n",
        "lib.py": "def load() -> list[int]:\n    print(1)\n    return [5]\n"
                  "def count(values: list[int] = load()) -> int:\n"
                  "    load = 3\n    values.append(load)\n    return len(values)\n",
    }, 0, "1\n2\n3\n", None),
    "initialization-error": ({
        "main.py": "print(1)\nimport lib\nprint(9)\n",
        "lib.py": "def setup(left: str, right: str) -> str:\n    return left + right\n"
                  "message = setup('pre', 'pared')\nvalues: list[str] = [message]\n"
                  "print(len(values))\nraise ValueError('first fault')\n",
    }, 1, "1\n1\n", "lib.py:6: ValueError: first fault"),
}

REJECTIONS = {
    "cycle": ({"main.py": "import lib\n", "lib.py": "import main\n"}, "cyclic source imports"),
    "different-class-id": ({
        "main.py": "import left\nimport right\n"
                   "def accept(value: left.Entry) -> int:\n    return value.value\n"
                   "print(accept(right.Entry(3)))\n",
        "left.py": RECORD, "right.py": RECORD,
    }, "RepresentationConflict"),
    "used-before-import": ({
        "main.py": "print(lib.entries())\nimport lib\n",
        "lib.py": "def entries() -> int:\n    return 1\n",
    }, "no proven local binding"),
    "conditional-module-export": ({
        "main.py": "from lib import value\n",
        "lib.py": "if False:\n    value = 1\n",
    }, "no proven initialized binding"),
    "rebound-import": ({
        "main.py": "import lib\nlib = 1\n", "lib.py": "",
    }, "alias cannot be rebound"),
    "local-import": ({
        "main.py": "import lib\ndef read() -> int:\n    import lib\n    return 0\n",
        "lib.py": "",
    }, "must execute at module top level"),
}


def fixture(directory, files):
    directory.mkdir(parents=True, exist_ok=True)
    for name, source in files.items():
        (directory / name).write_bytes(source.encode("utf-8"))
    return directory / "main.py"


def run(args):
    return subprocess.run(args, text=True, encoding="utf-8", capture_output=True, timeout=60)


def verify(compiler, output, python):
    records = []
    for name, (files, status, stdout, diagnostic) in PROGRAMS.items():
        source = fixture(output / name, files)
        if python:
            reference = run([python, "-B", source])
            assert (reference.returncode, reference.stdout) == (status, stdout), reference
        if not compiler:
            continue
        for level in ("O0", "O2"):
            app = source.with_name(level)
            build = run([compiler, "build", source, f"-{level}", "-o", app])
            assert build.returncode == 0, (name, level, build.stderr)
            result = run([app])
            expected_error = str(source.parent / diagnostic) + "\n" if diagnostic else ""
            assert (result.returncode, result.stdout, result.stderr) == (status, stdout, expected_error), (
                name, level, result,
            )
            manifest = json.loads(app.with_suffix(".json").read_bytes())["project_sources"]
            assert len(manifest) == len(files)
            for entry in manifest:
                path = Path(entry["path"])
                assert entry["sha256"] == hashlib.sha256(path.read_bytes()).hexdigest(), entry
            records.append({"name": name, "level": level, "exit": status, "stdout": stdout,
                            "stderr": expected_error, "sources": manifest})
    if compiler:
        for name, (files, expected) in REJECTIONS.items():
            source = fixture(output / name, files)
            app = source.with_name("rejected")
            result = run([compiler, "build", source, "-o", app])
            assert result.returncode != 0 and expected in result.stderr and not app.exists(), (name, result)
            records.append({"name": name, "compile_error": result.stderr})
    (output / "project-results.json").write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
    print(f"{len(PROGRAMS)} program cases, {len(records)} native execution and diagnostic checks")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--python", type=Path)
    args = parser.parse_args()
    verify(args.compiler and args.compiler.resolve(), args.output.resolve(), args.python)
