"""V167 list-and-string lifetime contracts with a CPython oracle."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


PROGRAMS = {
    "static_descriptor_survives_target_effect": """
def change(items: list[str]) -> int:
    items.pop(0)
    items.append("new")
    return -1
items: list[str] = ["last kept", "next"]
items[change(items)] = items[0]
items[-1] = items[-1]
print(items[0])
print(items[1])
""",
    "range_layout_return": """
def fill(prefix: str) -> list[str]:
    root = prefix + "한é😀abc"
    anchor: list[str] = []
    anchor.append(root)
    slots: list[str] = [root[1:5], root[2:7][1:4]]
    slots.append(root[:0])
    print(len(anchor))
    return slots
def exercise(prefix: str) -> None:
    slots = fill(prefix)
    copy = slots[:]
    print(copy.pop())
    print(copy.pop(0))
    print(copy.pop())
    print(slots.pop(0))
exercise("A")
""",
    "compact_layout_calls": """
def create(prefix: str) -> list[str]:
    return [prefix + "한"]
def replace(items: list[str], at: int, value: str) -> None:
    items[at] = value
def use(prefix: str, flag: bool) -> None:
    static: list[str] = ["one", "two"]
    dynamic = create(prefix)
    if flag:
        selected = static
    else:
        selected = dynamic
    replace(selected, -1, prefix + "😀")
    print(selected.pop())
    print(static[0])
use("mixed", True)
use("other", False)
""",
    "compact_shared_and_ranges": """
def key(d: dict[str, int], value: str) -> int:
    return d[value]
def extract(items: list[str]) -> str:
    return items.pop()
def exercise(prefix: str) -> None:
    root = prefix + "한é😀abc"
    whole: list[str] = ["tag", root]
    whole.append(root)
    ranges: list[str] = [root[1:5], root[2:7][1:4]]
    ranges.append(root[:0])
    copy = ranges[:]
    print(extract(copy))
    print(copy.pop(0))
    print(extract(copy))
    print(extract(whole))
    print(extract(whole))
    print(extract(whole))
    saved = ranges.pop(0)
    d: dict[str, int] = {}
    d[saved] = 11
    print(key(d, saved))
exercise("A")
""",
    "compact_owned_growth": """
def run(prefix: str, count: int) -> None:
    items: list[str] = []
    for i in range(count):
        items.append(prefix + "😀")
    for i in range(count):
        if i % 3 == 0:
            items[i] = prefix + "한é"
    print(items.pop(0))
    print(items.pop())
    print(len(items))
run("abc", 257)
""",
    "selected_static_parameter": """
def append_to(xs: list[str], value: str) -> None:
    xs.append(value)
def choose(flag: bool) -> str:
    if flag:
        return "alice"
    return "한글"
def forward(xs: list[str], flag: bool) -> None:
    append_to(xs, choose(flag))
xs: list[str] = []
forward(xs, True)
forward(xs, False)
print(xs.pop(0))
print(xs.pop())
""",
    "mixed_call_origins": """
def append_to(xs: list[str], value: str) -> None:
    xs.append(value)
def forward(xs: list[str], value: str) -> None:
    append_to(xs, value)
def dynamic(xs: list[str], value: str) -> None:
    forward(xs, value + "😀")
xs: list[str] = []
forward(xs, "static")
dynamic(xs, "heap")
print(xs.pop(0))
print(xs.pop())
""",
    "literal_indirect": """
def set_item(xs: list[str]) -> None:
    xs[0] = "바꿈"
    xs.append("tail")
xs: list[str] = ["ASCII", "한é😀"]
ys = xs[:]
set_item(xs)
print(xs.pop(0))
print(xs.pop())
print(xs[0])
print(ys[0])
print(ys is not xs)
""",
    "scalar_access": """
xs: list[str] = ["ascii", "é한😀"]
print(len(xs[False]))
print(xs[True])
print(xs[-2])
xs[True] = ""
xs.append("새")
print(xs.pop())
print(xs.pop(0))
print(len(xs))
""",
    "evaluation_order": """
def index(xs: list[str]) -> int:
    xs[0] = "changed"
    return 1
def case(prefix: str, suffix: str) -> None:
    xs: list[str] = [prefix + suffix, "other"]
    xs[index(xs)] = xs[0]
    print(xs[0])
    print(xs[1])
case("hé", "😀")
""",
    "argument_lifetime": """
def change(xs: list[str]) -> str:
    xs[0] = "replacement"
    return "after"
def observe(first: str, second: str) -> None:
    print(first)
    print(second)
def build(prefix: str) -> None:
    xs: list[str] = [prefix + "!", "tail"]
    observe(xs[0], change(xs))
    xs[0] = prefix + "?"
    other: list[str] = [xs[0], change(xs)]
    print(other[0])
    xs.append(change(xs))
    print(xs[-1])
build("first")
""",
    "slice_sharing": """
def build(prefix: str) -> list[str]:
    xs: list[str] = [prefix + "😀", "b", "c"]
    return xs
def alias(xs: list[str]) -> list[str]:
    return xs
def extract(xs: list[str]) -> str:
    return xs.pop(-1)
xs = alias(build("first"))
same = alias(xs)
ys = xs[0:2]
print(ys is not xs)
print(xs is same)
same[0] = "changed"
print(extract(ys))
print(extract(ys))
print(xs[0])
""",
    "iteration_growth": """
def add(xs: list[str], item: str) -> None:
    xs.append(item)
def work(prefix: str) -> None:
    xs: list[str] = [prefix + "!", "tail"]
    for item in xs:
        if len(xs) == 2:
            add(xs, "extra")
            xs[0] = "changed"
        print(item)
work("grow")
""",
    "iteration_rebind": """
xs: list[str] = ["one", "two"]
for item in xs:
    xs = ["other"]
    print(item)
print(xs[0])
""",
    "middle_pop_reallocate": """
def run(prefix: str) -> None:
    xs: list[str] = []
    for i in range(30):
        xs.append(prefix + "😀")
    held = xs[2]
    gone = xs.pop(2)
    xs[2] = "changed"
    print(held)
    print(gone)
    print(len(xs))
run("keep")
""",
    "pop_to_dictionary": """
def pop(xs: list[str]) -> str:
    return xs.pop()
def build(prefix: str) -> None:
    xs: list[str] = [prefix + "😀"]
    snapshot = xs[:]
    key = pop(xs)
    d: dict[str, int] = {}
    d[key] = 12
    print(d[pop(snapshot)])
    print(key)
build("dict")
""",
    "shared_key_error": """def lookup(d: dict[str, int], key: str) -> int:
    return d[key]
def extract(xs: list[str]) -> str:
    return xs.pop()
def fail(prefix: str) -> None:
    xs: list[str] = [prefix + "😀"]
    snapshot = xs[:]
    key = extract(xs)
    duplicate = extract(snapshot)
    print(key == duplicate)
    d: dict[str, int] = {}
    print(lookup(d, key))
fail("missing")
""",
    "range_key_error": """def lookup(d: dict[str, int], key: str) -> int:
    return d[key[1:4]]
def fail(prefix: str) -> None:
    xs: list[str] = [prefix + "😀tail"]
    d: dict[str, int] = {}
    print(lookup(d, xs.pop()))
fail("a한")
""",
    "roots_and_empty_slices": """
def run(text: str) -> None:
    xs: list[str] = [text[:4], text[2:6], text[:0]]
    xs[0] = xs[1]
    ys = xs[:0]
    print(ys is not xs)
    print(len(ys))
    print(xs.pop(False))
    print(xs.pop(True))
    print(xs[0])
run("A한😀éXYZ")
""",
    "large_literal": """def run(item: str) -> None:
    xs: list[str] = [""" + ", ".join(["item"] * 66) + """]
    print(len(xs))
    print(xs[-1])
run("한" + "😀")
""",
    "stack_static_slice_with_writes": """def run() -> None:
    originals: list[str] = ["a", "한글", "😀", "b"]
    for i in range(3):
        part = originals[1:3]
        part[0] = "copy"
        originals[2] = "original"
        print(part.pop(False))
        print(part.pop())
    print(originals[1])
    print(originals[2])
run()
""",
}

REJECTS = {
    "mixed_values": 'xs: list[str] = ["a", 1]\n',
    "wrong_append": 'xs: list[str] = ["a"]\nxs.append(1)\n',
    "record_or_nested": 'xs: list[list[str]] = [["a"]]\n',
}

ERRORS = {
    "shared_key_error": (2, "'missing😀'"),
    "range_key_error": (2, "'한😀t'"),
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        Path(sys.argv[2]).write_text(json.dumps(reference(sys.executable, PROGRAMS), indent=2) + "\n")
    else:
        main(PROGRAMS, REJECTS, ERRORS, ("list", "string", "ref_list", "strdict"))
