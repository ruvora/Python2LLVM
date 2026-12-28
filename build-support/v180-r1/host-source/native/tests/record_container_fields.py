"""Stage 5 differential and sanitizer cases for compound record containers."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference
from record_field_contracts import CLASSES

PROGRAMS = {name: CLASSES + source for name, source in {
    "cross_container_identity": """
child = Child(10)
parent = Parent(child)
parents: list[Parent] = [parent]
children: dict[str, Child] = {"child": child}
indexed: dict[int, Parent] = {1: parent, 2: parent}
parents[0].child.value = 20
print(children["child"].value)
print(parents[0].child is children["child"])
indexed[1] = Parent(Child(30))
del indexed[2]
print(parents.pop() is parent)
print(indexed[1].child.value)
""",
    "child_survives_container": """
def child_from_table() -> Child:
    table: dict[str, Parent] = {"key": Parent(Child(10))}
    saved = table["key"].child
    del table["key"]
    return saved

print(child_from_table().value)
""",
    "slice_independent": """
def copy_items(items: list[Parent]) -> list[Parent]:
    return items[:]

items: list[Parent] = [Parent(Child(11)), Parent(Child(22)), Parent(Child(33))]
other = copy_items(items)
removed = items.pop(1)
items[0] = Parent(Child(44))
del items[-1]
other[1].child.value = 55
print(other[0].child.value)
print(removed is other[1])
print(removed.child.value)
print(items[0].child.value)
""",
    "shared_descriptor": """
def collect(parent: Parent) -> dict[int, Parent]:
    table: dict[int, Parent] = {1: parent}
    return table

parent = Parent(Child(61))
table = collect(parent)
alias = table
table = collect(Parent(Child(70)))
print(alias[1] is parent)
print(alias[1].child.value)
print(table[1].child.value)
""",
    "two_tables_and_late_release": """
def fill(parent: Parent, tail: str) -> dict[str, Parent]:
    key = "owned-" + tail
    result: dict[str, Parent] = {key: parent}
    result["other"] = parent
    return result

root = Parent(Child(4))
text = fill(root, "é")
integers: dict[int, Parent] = {0: text["owned-é"]}
text["owned-é"] = Parent(Child(7))
del text["other"]
print(integers[0].child.value)
print(text["owned-é"].child.value)
""",
    "repeating_growth_and_compaction": """
items: list[Parent] = []
table: dict[int, Parent] = {}
strings: dict[str, Parent] = {}
for i in range(70):
    parent = Parent(Child(i))
    items.append(parent)
    table[i] = parent
    strings["latest"] = parent
for i in range(65):
    del table[i]
table[100] = Parent(Child(100))
print(items[0].child.value)
print(items[69] is strings["latest"])
print(table[65] is items[65])
for key in table:
    print(key)
""",
    "repeating_string_compaction": """
def replace(tail: str) -> None:
    key = "key-" + tail
    values: dict[str, Parent] = {key: Parent(Child(1))}
    before = values[key]
    for i in range(70):
        before = values[key]
        del values[key]
        values[key] = Parent(Child(i))
    print(before.child.value)
    print(values[key].child.value)

replace("비")
""",
    "repeating_call_and_field": """
def get(parent: Parent) -> Child:
    return parent.child

items: list[Child] = []
parent = Parent(Child(8))
for i in range(4):
    child = get(parent)
    items.append(child)
    parent.child = Child(i)
print(items[0].value)
print(items[1].value)
print(items[0] is items[1])
""",
    "repeating_list_read_and_pop": """
items: list[Parent] = [Parent(Child(1)), Parent(Child(2)), Parent(Child(3))]
saved: list[Parent] = []
for i in range(2):
    saved.append(items[0])
    found = items.pop(0)
    print(found is saved[i])
print(items[0].child.value)
print(saved[0].child.value)
print(saved[1].child.value)
""",
    "repeating_break_continue": """
items: list[Parent] = []
for i in range(10):
    parent = Parent(Child(i))
    if i == 2:
        continue
    items.append(parent)
    if i == 4:
        break
print(len(items))
print(items[2].child.value)
print(items[3].child.value)
""",
    "insertion_failure_probe": """
def exercise(tail: str) -> None:
    items: list[Parent] = []
    ints: dict[int, Parent] = {}
    text: dict[str, Parent] = {}
    key = "stored-" + tail
    for i in range(4):
        parent = Parent(Child(i))
        items.append(parent)
        ints[i] = parent
        text[key] = parent
    print(items[0].child.value)
    print(ints[3] is text[key])

exercise("é")
""",
    "failure_in_later_iteration": """
def run(divisor: int) -> None:
    items: list[Parent] = []
    for i in range(3):
        parent = Parent(Child(i))
        items.append(parent)
        print(parent.child.value // (divisor - i))

run(1)
""",
}.items()}
ERRORS = {
    "failure_in_later_iteration":
        f"{PROGRAMS['failure_in_later_iteration'].splitlines().index('        print(parent.child.value // (divisor - i))') + 1}: ZeroDivisionError",
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8", oracle["python"]
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, {}, ERRORS, kinds=("list", "record_list", "record_dict", "strrecord_dict", "string"),
             compound_records=True)
