"""Boundary cases for V172 string field borrows and ownership transfers."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


ORDER = """\
class Item:
    name: str
    value: int
    def __init__(self, name: str, value: int) -> None:
        self.name = name
        self.value = value

class Order:
    items: list[Item]
    quantities: dict[str, int]
    def __init__(self, items: list[Item], quantities: dict[str, int]) -> None:
        self.items = items
        self.quantities = quantities

def total(order: Order) -> int:
    result = 0
    for item in order.items:
        result = result + item.value * order.quantities[item.name]
    return result
"""

MISSING = ORDER + """
def run(prefix: str, suffix: str) -> int:
    item = Item(prefix + suffix, 3)
    order = Order([item], {"elsewhere": 11})
    return total(order)

print(run("missing", "é"))
"""

PROGRAMS = {
    "field_key_missing": MISSING,
    "field_key_hit": ORDER + """
def run(prefix: str, suffix: str) -> int:
    item = Item(prefix + suffix, 3)
    order = Order([item, item], {"café": 11, "other": 14})
    result = total(order)
    item.name = "other"
    return result + total(order)

print(run("caf", "é"))
""",
    "static_field_key_tables": ORDER + """
first = Item("apple", 3)
second = Item("bread", 4)
unicode_item = Item("é", 5)
empty = Item("", 6)
small = Order([first, second], {"bread": 6, "apple": 7})
print(total(small))
mixed = Order([unicode_item, empty], {"é": 8, "": 9})
print(total(mixed))
history: dict[str, int] = {"older": 19, "apple": 7, "bread": 6}
del history["older"]
print(total(Order([first, second], history)))
""",
    "iteration_mutation": ORDER + """
def custom(order: Order) -> int:
    result = 0
    for item in order.items:
        order.items.pop()
        result = result + order.quantities[item.name]
    return result

order = Order([Item("a", 1), Item("b", 2)], {"a": 11, "b": 14})
print(custom(order))
print(len(order.items))
""",
    "string_snapshot": """
class Text:
    title: str
    def __init__(self, title: str) -> None:
        self.title = title

def length(a: str, b: str) -> int:
    parent = Text(a + b)
    old = parent.title
    parent.title = b + a
    if old == "é🐍":
        return len(old) + len(parent.title)
    return len(parent.title)

def materialized(a: str, b: str) -> str:
    parent = Text(a + b)
    old = parent.title
    parent.title = b + a
    if old == "é🐍":
        return parent.title
    return old

print(length("é", "🐍"))
print(length("", "é"))
print(materialized("é", "🐍"))
""",
    "optional_field_transfer": """
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Box:
    item: Item | None
    def __init__(self, item: Item | None) -> None:
        self.item = item

def extract(value: Item) -> Item | None:
    parent = Box(value)
    old = parent.item
    parent.item = None
    parent.item = Item(9)
    return old

def observable(parent: Box) -> Item | None:
    old = parent.item
    parent.item = None
    return old

source = Item(17)
previous = extract(source)
if previous is not None:
    print(previous is source)
    print(previous.value)
parent = Box(source)
alias = parent
next_item = observable(parent)
print(alias.item is None)
if next_item is not None:
    print(next_item is source)
""",
    "repeated_return_binding": """
class Box:
    values: list[int]
    def __init__(self, values: list[int]) -> None:
        self.values = values

def replace(value: int) -> list[int]:
    parent = Box([value])
    saved = parent.values
    parent.values = [31]
    return saved

def consume(n: int) -> int:
    total = 0
    for i in range(n):
        saved = replace(i)
        total = total + saved[0]
    return total

print(consume(17))
previous = replace(41)
for i in range(3):
    current = replace(i)
    print(previous[0] + current[0])
    previous = current
""",
}

ERRORS = {"field_key_missing": (
    next(line for line, source in enumerate(MISSING.splitlines(), 1) if "order.quantities[" in source),
    "'missingé'",
)}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        Path(sys.argv[2]).write_text(json.dumps(reference(sys.executable, PROGRAMS), indent=2) + "\n")
    else:
        main(PROGRAMS, {}, ERRORS, kinds=("list", "ref_list", "string", "record_list",
             "dict", "strdict", "strrefdict", "strrecord_dict"), compound_records=True)
