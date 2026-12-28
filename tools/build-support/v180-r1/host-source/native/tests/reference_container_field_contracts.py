"""Check shared descriptors and element cleanup against CPython 3.14.8."""
import json
from pathlib import Path
import sys

from dict_contracts import main, reference


RECORDS = """\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Item:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
"""

PAIRS = """\
class Pair:
    first: list[Item]
    second: list[Item]
    def __init__(self, first: list[Item], second: list[Item]) -> None:
        self.first = first
        self.second = second
"""

TABLES = """\
class Tables:
    ints: dict[int, Item]
    strs: dict[str, Item]
    def __init__(self, ints: dict[int, Item], strs: dict[str, Item]) -> None:
        self.ints = ints
        self.strs = strs
"""

TEXTS = """\
class Texts:
    labels: list[str]
    names: dict[str, str]
    def __init__(self, labels: list[str], names: dict[str, str]) -> None:
        self.labels = labels
        self.names = names
"""

KEYS = ', '.join(f'"k{i:03d}"' for i in range(100))
GROWTH = """
ints: dict[int, Item] = {}
strs: dict[str, Item] = {}
tables = Tables(ints, strs)
keys: list[str] = [KEYS]
for i in range(100):
    record = Item(Child(i))
    tables.ints[i] = record
    tables.strs[keys[i]] = record
saved = tables.ints[90]
for i in range(70):
    del tables.ints[i]
    del tables.strs[keys[i]]
tables.ints[100] = saved
tables.strs["again"] = saved
print(ints is tables.ints)
print(strs is tables.strs)
print(len(ints))
print(len(strs))
print(ints[100] is strs["again"])
print(saved.child.value)
""".replace("KEYS", KEYS)

PROGRAMS = {
    "shared_descriptor": RECORDS + PAIRS + """
def visit(view: list[Item]) -> None:
    temporary = Pair(view, view)
    temporary.first.append(Item(Child(40)))
    print(temporary.first is temporary.second)

items = [Item(Child(10))]
owner = Pair(items, items)
visit(owner.first)
print(owner.first is items)
print(owner.second[1].child.value)
print(items[0] is owner.first[0])
""",
    "record_replace_and_slice": RECORDS + PAIRS + """
def previous(parent: Pair) -> list[Item]:
    saved = parent.first
    parent.first = [Item(Child(20))]
    return saved

item = Item(Child(10))
items = [item, item]
parent = Pair(items, items)
saved = previous(parent)
copy = saved[:]
saved[0] = Item(Child(12))
print(copy[0] is item)
print(saved is parent.second)
print(copy is saved)
print(saved[0].child.value)
print(parent.first[0].child.value)
""",
    "record_table_resize": RECORDS + TABLES + GROWTH,
    "string_alias_and_return": TEXTS + """
def detach(parent: Texts) -> list[str]:
    out = parent.labels
    parent.labels = ["changed"]
    return out

left = "é🐍"
right = " 다음"
labels: list[str] = [left + right]
names: dict[str, str] = {"old": left + right}
a = Texts(labels, names)
b = Texts(labels, names)
a.labels.append(right + left)
a.names["new"] = labels[1]
saved = detach(a)
print(saved is b.labels)
print(names is b.names)
print(b.labels[1])
print(b.names["new"])
print(saved[0])
""",
    "string_dict_return": TEXTS + """
def create(head: str, tail: str) -> dict[str, str]:
    texts = Texts([head + tail], {"note": tail + head})
    return texts.names

saved = create("가", "ü")
print(saved["note"])
saved["note"] = "변경"
print(saved["note"])
""",
    "mixed_parent_allocation": RECORDS + PAIRS + TEXTS + """
def replace(a: Pair, b: Texts, one: str, two: str) -> Texts:
    a.first = [Item(Child(90))]
    return Texts(b.labels, {"made": one + two})

items = [Item(Child(10))]
pair = Pair(items, items)
texts = Texts(["old"], {"old": "input"})
created = replace(pair, texts, "신", "규")
print(created.labels is texts.labels)
print(created.names["made"])
print(items[0].child.value)
print(pair.first[0].child.value)
""",
}

REJECTS = {
    "wrong_exact_element_class": RECORDS + PAIRS + "items = [Child(1)]\nPair(items, items)\n",
    "recursive_through_container": "class Loop:\n    items: list[Loop]\n"
                                   "    def __init__(self, items: list[Loop]) -> None:\n"
                                   "        self.items = items\n",
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8"
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, {}, kinds=("list", "ref_list", "record_list", "string",
            "dict", "record_dict", "strdict", "strrefdict", "strrecord_dict"), compound_records=True)
        output = Path(sys.argv[2])
        for level in ("O0", "O2"):
            layout = json.loads((output / f"string_alias_and_return-{level}.json").read_bytes())
            assert layout["record_layouts"][0] == {"size": 16, "alignment": 8, "field_offsets": [0, 8]}
            assert layout["list_layout"]["size"] == 24 and layout["dict_layout"]["size"] == 64
            assert layout["native_reference_dict_entry_stride"] == 64
            assert all(not (output / name).exists() for name in REJECTS)
