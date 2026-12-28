"""Verify the three exact V172-a3 nested container contracts against CPython."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


ITEM = """\
class Item:
    label: str
    value: int
    def __init__(self, label: str, value: int) -> None:
        self.label = label
        self.value = value
"""


def mixed_depth(layers):
    source = ITEM + """
class Seed:
    items: list[dict[str, Item]]
    def __init__(self, items: list[dict[str, Item]]) -> None:
        self.items = items
"""
    for level in range(layers):
        previous = "Seed" if level == 0 else f"Layer{level - 1}"
        source += f"""\
class Layer{level}:
    child: {previous}
    def __init__(self, child: {previous}) -> None:
        self.child = child
"""
    source += 'seed = Seed([{"leaf": Item("deep", 32)}])\n'
    for level in range(layers):
        previous = "seed" if level == 0 else f"depth{level - 1}"
        source += f"depth{level} = Layer{level}({previous})\n"
    return source + f'print(depth{layers - 1}{".child" * layers}.items[0]["leaf"].value)\n'


PROGRAMS = {
    "mixed_depth_32": mixed_depth(28),
    "shallow_slice": """\
inner = [10, 20]
outer: list[list[int]] = [inner, [], inner]
copy = outer[:]
outer[-1].append(30)
outer[0] = [41]
del outer[1]
print(len(copy))
print(copy[0] is copy[-1])
print(copy[0][2])
print(outer[0][0])
print(outer.pop() is inner)
print(copy is outer)
""",
    "list_growth_and_return": """\
def take() -> list[int]:
    original = [5]
    outer: list[list[int]] = [original]
    for i in range(80):
        outer.append([i])
    saved = outer[0]
    for i in range(25):
        del outer[0]
    saved.append(17)
    return saved

result = take()
print(result[0])
print(result[1])
""",
    "record_dictionary_slice": ITEM + """
def take(original: Item) -> dict[str, Item]:
    mapping: dict[str, Item] = {"start": original}
    outer: list[dict[str, Item]] = [mapping, {}]
    duplicate = outer[:]
    outer.append(mapping)
    outer[0] = outer[1]
    saved = duplicate[0]
    saved["other"] = original
    saved["start"].value = 51
    print(outer.pop() is saved)
    return saved

record = Item("é🐍", 7)
mapping = take(record)
print(mapping["other"] is record)
print(record.value)
print(mapping["start"].label)
""",
    "ordered_compaction": ITEM + """
record = Item("shared", 3)
inner = [record]
outer: dict[str, list[Item]] = {}
keys: list[str] = [KEYS]
for i in range(100):
    outer[keys[i]] = inner
saved = outer[keys[80]]
for i in range(70):
    del outer[keys[i]]
outer["reinserted"] = inner
outer[keys[90]] = [Item("different", 42)]
saved[0].value = 99
for key in outer:
    if key == "reinserted":
        outer[key] = inner
    print(key)
print(saved is outer["reinserted"])
print(outer[keys[90]][0].value)
print(outer[keys[80]][0] is record)
print(record.value)
""".replace("KEYS", ", ".join(f'"unié{i:03d}"' for i in range(100))),
    "mixed_dag": ITEM + """
class Bundle:
    copies: list[dict[str, Item]]
    lookup: dict[str, list[Item]]
    label: str
    def __init__(self, copies: list[dict[str, Item]], lookup: dict[str, list[Item]], label: str) -> None:
        self.copies = copies
        self.lookup = lookup
        self.label = label

def detach(item: Item, text: str) -> list[Item]:
    flat: list[Item] = [item]
    lookup: dict[str, list[Item]] = {"main": flat, "also": flat}
    mapping: dict[str, Item] = {"item": item}
    copies: list[dict[str, Item]] = [mapping, mapping]
    bundle = Bundle(copies, lookup, text + "🐍")
    bundle.copies[0]["item"].value = 90
    print(bundle.lookup["main"] is bundle.lookup["also"])
    print(bundle.label)
    return bundle.lookup["also"]

item = Item("original", 5)
out = detach(item, "label")
print(out[0] is item)
print(out[0].value)
""",
    "nested_faults": ITEM + """
def exercise(label: str) -> int:
    left = Item(label + "x", 15)
    right = Item(label + "y", 20)
    mapping: dict[str, Item] = {"old": left}
    copies: list[dict[str, Item]] = [mapping]
    copies.append(mapping)
    first = copies[:]
    items: list[Item] = [right]
    table: dict[str, list[Item]] = {label: items}
    table[label + "new"] = [left, right]
    table[label] = items
    del table[label + "new"]
    mapping["old"] = right
    return first[0]["old"].value + table[label][0].value

print(exercise("dynamicé"))
""",
}

REJECTS = {
    "mixed_depth_33": mixed_depth(29),
    "mixed_inner_type": "wrong: list[list[int]] = [[1], [True]]\n",
    "unsupported_depth": "wrong: list[list[list[int]]] = []\n",
    "unsupported_dict_key": ITEM + "wrong: dict[int, list[Item]] = {}\n",
    "cycle_through_nested": 'class Node:\n    nodes: list[dict[str, Node]]\n'
                            '    def __init__(self, nodes: list[dict[str, Node]]) -> None:\n'
                            '        self.nodes = nodes\n',
    "nested_dictionary_alias_mutation": ITEM + """
item = Item("shared", 3)
mapping: dict[str, Item] = {"first": item}
outer: list[dict[str, Item]] = [mapping]
for key in mapping:
    del outer[0][key]
""",
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8"
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, {}, kinds=("list", "ref_list", "string", "record_list",
            "dict", "strdict", "strrefdict", "strrecord_dict"), compound_records=True)
