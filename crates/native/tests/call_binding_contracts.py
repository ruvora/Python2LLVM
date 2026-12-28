"""Check closed direct, method, and constructor call binding at O0 and O2."""

import argparse
import json
from pathlib import Path
import subprocess


PROGRAMS = {
    "ordered-keywords": """\
def observe(n: int) -> int:
    print(n)
    return n

def encode(a: int, /, b: int = 2, *, c: int = 3) -> int:
    return a * 100 + b * 10 + c

print(encode(observe(1), c=observe(4), b=observe(5)))
print(encode(6))
""",
    "method-receiver": """\
class Item:
    value: int

    def __init__(self, value: int = 4) -> None:
        self.value = value

    def combine(self, *, other: int = 2) -> int:
        return self.read() * 10 + other

    def read(self) -> int:
        return self.value

def replace(items: list[Item]) -> int:
    items[0] = Item(9)
    return 5

items: list[Item] = [Item(value=6)]
print(items[0].combine(other=replace(items)))
print(items[0].combine())
print(Item().read())
""",
    "invalid-binding": """\
def observe(value: int) -> int:
    print(value)
    return value

def target(value: int) -> int:
    print(99)
    return value

print(target(observe(1), value=observe(2)))
""",
    "argument-failure": """\
def checked(items: list[int]) -> int:
    return items[5]

def target(value: int) -> int:
    return value

print(target(checked([1]), value=2))
""",
    "invalid-constructor": """\
class Item:
    value: int

    def __init__(self, value: int) -> None:
        self.value = value

item = Item(3, value=4)
print(item.value)
""",
    "definition-time-defaults": """\
def observe(n: int) -> int:
    print(n)
    return n

def scalar(value: int = observe(1), *, later: int = observe(2)) -> int:
    return value * 10 + later

def shared(items: list[int] = []) -> int:
    items.append(7)
    return len(items)

def caller() -> int:
    return shared()

print(scalar())
print(scalar(later=3))
print(caller())
print(shared())
print(shared(items=[1, 2, 3]))
print(caller())
""",
    "method-defaults": """\
def observe(n: int) -> int:
    print(n)
    return n

class Item:
    value: int

    def earlier(self, a: int = observe(1)) -> int:
        return self.later() + a

    def __init__(self, value: int = observe(2)) -> None:
        self.value = value

    def later(self, *, b: int = observe(3)) -> int:
        return self.value + b

print(Item().earlier())
""",
    "inherited-methods": """\
def mark() -> int:
    print(7)
    return 2

class Base:
    value: int

    def __init__(self, value: int = 4) -> None:
        self.value = value

    def run(self, offset: int = mark()) -> int:
        return self.inner() + offset

    def inner(self) -> int:
        return self.value

class Extra(Base):
    extra: int

    def __init__(self, value: int, *, extra: int) -> None:
        self.value = value
        self.extra = extra

    def inner(self) -> int:
        return self.value + self.extra

class Same(Base):
    pass

value = Extra(6, extra=8)
alias = value
print(value.run())
print(alias is value)
print(Same().run())
print(Base().run())
""",
    "raise-through-call": """\
def fail(seed: int) -> list[int]:
    work = [seed]
    work.append(4)
    print(len(work))
    raise ValueError()

def enter() -> int:
    return len(fail(3))

print(enter())
""",
    "stop-iteration-in-body": """\
for item in [7, 8]:
    print(item)
    raise StopIteration
print(99)
""",
    "literal-exception-message": """\
def raise_text() -> int:
    print(31)
    raise ValueError("original %s")

def forward() -> int:
    return raise_text()

print(forward())
""",
    "owned-exception-message": """\
def fail(left: str, right: str) -> int:
    message = left + right
    raise ValueError(message)

def forward() -> int:
    return fail("é\\x00", "한")

print(forward())
""",
    "scalar-handler-and-else": """\
def checked(value: int) -> int:
    return 10 // value

def recover(value: int) -> int:
    try:
        result = checked(value)
    except TypeError:
        return 99
    except ZeroDivisionError:
        return -1
    else:
        return result + 3

print(recover(0))
print(recover(2))
""",
    "nested-handler-and-reraise": """\
def first() -> int:
    raise ValueError()

def run() -> int:
    try:
        return first()
    except ValueError:
        try:
            raise TypeError()
        except TypeError:
            print(1)
        raise

print(run())
""",
    "finally-return": """\
def finish() -> int:
    try:
        return 7
    finally:
        print(5)

def replace() -> int:
    try:
        return 1
    finally:
        return 2

print(finish())
print(replace())
""",
    "finally-pending-error": """\
def run() -> int:
    try:
        raise ValueError()
    finally:
        try:
            raise TypeError()
        except TypeError:
            print(5)

print(run())
""",
    "finally-loop-exit": """\
for item in range(4):
    try:
        if item == 1:
            continue
        if item == 2:
            break
        print(item)
    finally:
        print(item + 10)
print(99)
""",
    "borrowed-receiver-finally": """\
class Item:
    price: int
    def __init__(self, price: int) -> None:
        self.price = price

def quote(item: Item) -> int:
    try:
        return item.price
    finally:
        print("close")

print(quote(Item(9)))
""",
    "borrowed-pending-return": """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

def report(original: Item, replace: bool) -> Item:
    alias = original
    try:
        return alias
    finally:
        print(7)
        if replace:
            return original

item = Item(9)
print(report(item, False) is item)
print(report(item, True).value)
""",
    "owned-pending-return": """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

def create(value: int) -> Item:
    return Item(value)

def report(replace: bool) -> Item:
    try:
        return create(4)
    finally:
        print(1)
        if replace:
            return create(8)

print(report(False).value)
print(report(True).value)
""",
    "owned-pending-return-replaced-by-error": """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Parent:
    item: Item
    def __init__(self, item: Item) -> None:
        self.item = item

def create(value: int) -> Parent:
    return Parent(Item(value))

def report() -> Parent:
    try:
        return create(4)
    finally:
        raise ValueError("cancelled")

print(report().item.value)
""",
    "nested-integer-key-payload": """\
def read(values: dict[int, int], key: int) -> int:
    return values[key]

def report(values: dict[int, int]) -> int:
    try:
        return read(values, 11)
    except KeyError:
        try:
            return read(values, 22)
        except KeyError:
            print(5)
        raise

print(report({0: 7}))
""",
    "nested-static-string-key": """\
def outer(values: dict[str, int]) -> int:
    return values["original"]

def inner(values: dict[str, int]) -> int:
    return values["inner"]

def report(values: dict[str, int]) -> int:
    try:
        return outer(values)
    finally:
        try:
            inner(values)
        except KeyError:
            print("inner handled")

print(report({"present": 7}))
""",
    "nested-owned-messages": """\
def fail(left: str, right: str) -> int:
    raise ValueError(left + right)

def report() -> int:
    try:
        return fail("ori", "ginal")
    finally:
        try:
            fail("in", "ner")
        except ValueError:
            print(8)

print(report())
""",
    "nested-owned-string-key": """\
def read(values: dict[str, int], left: str, right: str) -> int:
    return values[left + right]

def report(values: dict[str, int]) -> int:
    try:
        return read(values, "ori", "ginal")
    finally:
        try:
            read(values, "in", "ner")
        except KeyError:
            print(9)

print(report({"present": 7}))
""",
    "finally-reraises": """\
def fail() -> int:
    try:
        raise OverflowError()
    finally:
        raise

print(fail())
""",
    "finally-without-active-error": """\
try:
    print(1)
finally:
    raise
""",
    "repeated-owned-handler": """\
for item in range(2):
    try:
        raise ValueError("uses an owner")
    except ValueError:
        print(item)
""",
    "for-else-termination": """\
def run(stop: int) -> int:
    for value in range(stop):
        if value == 1:
            break
        continue
    else:
        print(10)
    return stop

print(run(0))
print(run(1))
print(run(2))
for outer in range(2):
    for inner in range(0):
        print(inner)
    else:
        break
else:
    print(99)
print(20)
""",
    "for-else-container-mutations": """\
values: list[int] = [1, 2]
alias = values
for value in values:
    print(value)
    if value == 2:
        alias.append(3)
else:
    print(10)
entries: dict[int, int] = {1: 5, 2: 6}
for key in entries:
    entries[key] = 8
    print(key)
else:
    print(entries[1])
""",
    "for-else-body-stop-iteration": """\
def run() -> int:
    for value in range(3):
        print(value)
        raise StopIteration()
    else:
        print(99)
    return 0

try:
    print(run())
except StopIteration:
    print(33)
""",
    "iterator-alias-and-exhaustion": """\
values: list[int] = [2, 4]
cursor = iter(values)
alias = cursor
print(next(alias))
values.append(6)
for value in cursor:
    print(value)
    break
else:
    print(99)
print(next(alias))
for value in alias:
    print(value)
else:
    print(10)
values.append(8)
print(next(cursor))
""",
    "iterator-separate-generations": """\
values: list[int] = [2, 4]
cursor = iter(values)
first = cursor
cursor = iter(values)
print(next(first))
print(next(cursor))
values = [6, 8]
print(next(first))
fresh = iter(values)
print(next(fresh))
print(next(cursor))
""",
    "dictionary-iterator-keys": """\
entries: dict[int, int] = {1: 2, 3: 4}
cursor = iter(entries)
alias = cursor
print(next(alias))
for key in cursor:
    print(entries[key])
else:
    print(9)
labels: dict[str, int] = {"한": 1, "é": 2}
keys = iter(labels)
print(next(keys))
for label in keys:
    print(label)
print(next(alias))
""",
}

EXPECTED = {
    "ordered-keywords": (0, "1\n4\n5\n154\n623\n", None),
    "method-receiver": (0, "65\n92\n4\n", None),
    "invalid-binding": (1, "1\n2\n", "9: TypeError"),
    "argument-failure": (1, "", "2: IndexError"),
    "invalid-constructor": (1, "", "7: TypeError"),
    "definition-time-defaults": (0, "1\n2\n12\n13\n1\n2\n4\n3\n", None),
    "method-defaults": (0, "1\n2\n3\n6\n", None),
    "inherited-methods": (0, "7\n16\nTrue\n6\n6\n", None),
    "raise-through-call": (1, "2\n", "5: ValueError"),
    "stop-iteration-in-body": (1, "7\n", "3: StopIteration"),
    "literal-exception-message": (1, "31\n", "3: ValueError: original %s"),
    "owned-exception-message": (1, "", "3: ValueError: é\x00한"),
    "scalar-handler-and-else": (0, "-1\n8\n", None),
    "nested-handler-and-reraise": (1, "1\n", "2: ValueError"),
    "finally-return": (0, "5\n7\n2\n", None),
    "finally-pending-error": (1, "5\n", "3: ValueError"),
    "finally-loop-exit": (0, "0\n10\n11\n12\n99\n", None),
    "borrowed-receiver-finally": (0, "close\n9\n", None),
    "borrowed-pending-return": (0, "7\nTrue\n7\n9\n", None),
    "owned-pending-return": (0, "1\n4\n1\n8\n", None),
    "owned-pending-return-replaced-by-error": (1, "", "18: ValueError: cancelled"),
    "nested-integer-key-payload": (1, "5\n", "2: KeyError: 11"),
    "nested-static-string-key": (1, "inner handled\n", "2: KeyError: 'original'"),
    "nested-owned-messages": (1, "8\n", "2: ValueError: original"),
    "nested-owned-string-key": (1, "9\n", "2: KeyError: 'original'"),
    "finally-reraises": (1, "", "3: OverflowError"),
    "finally-without-active-error": (1, "1\n", "4: RuntimeError: No active exception to reraise"),
    "repeated-owned-handler": (0, "0\n1\n", None),
    "for-else-termination": (0, "10\n0\n10\n1\n2\n20\n", None),
    "for-else-container-mutations": (0, "1\n2\n3\n10\n1\n2\n8\n", None),
    "for-else-body-stop-iteration": (0, "0\n33\n", None),
    "iterator-alias-and-exhaustion": (1, "2\n4\n6\n10\n", "17: StopIteration"),
    "iterator-separate-generations": (0, "2\n2\n4\n6\n4\n", None),
    "dictionary-iterator-keys": (1, "1\n4\n9\n한\né\n", "14: StopIteration"),
}

REJECTS = {
    "before-definition": (
        "print(target())\ndef target(value: int = 1) -> int:\n    return value\n",
        "previously bound direct function",
    ),
    "early-receiver-read": (
        "class Item:\n    value: int\n    def __init__(self) -> None:\n"
        "        self.value = self.read()\n    def read(self) -> int:\n        return self.value\n",
        "constructor value must",
    ),
    "recursive-methods": (
        "class Item:\n    value: int\n    def __init__(self, value: int) -> None:\n"
        "        self.value = value\n    def first(self) -> int:\n        return self.second()\n"
        "    def second(self) -> int:\n        return self.first()\n",
        "recursive native calls",
    ),
    "uninitialized-derived-field": (
        "class Base:\n    value: int\n    def __init__(self, value: int) -> None:\n"
        "        self.value = value\nclass Derived(Base):\n    other: int\n",
        "inherited constructor cannot initialize new fields",
    ),
    "unverified-dynamic-string-key": (
        "def read(values: dict[str, int], key: str) -> int:\n    return values[key]\n\n"
        "def run(values: dict[str, int], key: str) -> int:\n"
        "    try:\n        return read(values, key)\n    except KeyError:\n        return -1\n\n"
        'print(run({"present": 1}, "missing"))\n',
        "local handling of a nonstatic string KeyError",
    ),
    "iterators-in-repeated-construction": (
        "values: list[int] = [1]\nfor index in range(2):\n    cursor = iter(values)\n",
        "require an unconditional local assignment",
    ),
    "dictionary-iterator-structure-change": (
        "values: dict[int, int] = {1: 3}\ncursor = iter(values)\n"
        "alias = values\ndel alias[1]\nalias[2] = 4\nprint(next(cursor))\n",
        "explicit dictionary iterator's keys remain unchanged",
    ),
}


def check(compiler, output):
    output.mkdir(parents=True, exist_ok=True)
    checks = []
    for name, text in PROGRAMS.items():
        source = output / f"{name}.py"
        source.write_text(text, encoding="utf-8")
        for optimization in ("O0", "O2"):
            executable = output / f"{name}-{optimization}"
            subprocess.run(
                [compiler, "build", source, f"-{optimization}", "-o", executable],
                check=True, capture_output=True, text=True, timeout=45,
            )
            run = subprocess.run([executable], capture_output=True, text=True, timeout=10)
            status, stdout, diagnostic = EXPECTED[name]
            stderr = f"{source}:{diagnostic}\n" if diagnostic else ""
            assert (run.returncode, run.stdout, run.stderr) == (status, stdout, stderr), (name, optimization, run)
            if name == "inherited-methods":
                metadata = json.loads(executable.with_suffix(".json").read_bytes())
                assert any(layout["field_offsets"] == [0, 8] for layout in metadata["record_layouts"]), metadata
            checks.append({"name": name, "optimization": optimization, "exit": status, "stdout": stdout, "stderr": stderr})
    (output / "results.json").write_text(json.dumps(checks, indent=2) + "\n", encoding="utf-8")
    diagnostics = []
    for name, (text, expected) in REJECTS.items():
        source = output / f"{name}.py"
        result = output / name
        source.write_text(text, encoding="utf-8")
        run = subprocess.run([compiler, "build", source, "-o", result], capture_output=True, text=True, timeout=45)
        assert run.returncode != 0 and expected in run.stderr and not result.exists(), (name, run)
        diagnostics.append({"name": name, "stderr": run.stderr})
    (output / "diagnostics.json").write_text(json.dumps(diagnostics, indent=2) + "\n", encoding="utf-8")
    print(f"{len(checks)} native execution checks and {len(diagnostics)} compile rejections verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    check(options.compiler.resolve(), options.output.resolve())
