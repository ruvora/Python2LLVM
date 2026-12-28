"""CPython and sanitizer evidence for native Optional and the A1 order."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


ORDER = """\
class Item:
    name: str
    price: int
    def __init__(self, name: str, price: int) -> None:
        self.name = name
        self.price = price

class Order:
    items: list[Item]
    quantities: dict[str, int]
    discount: int | None
    def __init__(self, items: list[Item], quantities: dict[str, int], discount: int | None) -> None:
        self.items = items
        self.quantities = quantities
        self.discount = discount

def total(order: Order) -> int:
    result = 0
    for item in order.items:
        result = result + item.price * order.quantities[item.name]
    if order.discount is not None:
        result = result - order.discount
    return result
"""

TEXT = """\
class Text:
    value: str | None
    def __init__(self, value: str | None) -> None:
        self.value = value
"""

PROGRAMS = {
    "scalar_options": """\
class Settings:
    count: int | None
    factor: float | None
    flag: bool | None
    def __init__(self, count: int | None, factor: float | None, flag: bool | None) -> None:
        self.count = count
        self.factor = factor
        self.flag = flag

def score(number: int | None, factor: float | None, flag: bool | None) -> int:
    if None is number:
        return 5
    if factor is not None:
        print(factor == 0.0)
    if flag is not None:
        print(flag)
    return number

s = Settings(-9223372036854775808, -0.0, False)
print(score(s.count, s.factor, s.flag))
s.count = None
print(score(s.count, None, None))
s.count = 9223372036854775807
print(score(s.count, None, True))
""",
    "literal_defaults": """\
class Defaults:
    number: int | None
    name: str | None
    data: list[int] | None
    def __init__(self) -> None:
        self.number = 0
        self.name = "é🐍"
        self.data = None

default = Defaults()
if default.number is not None:
    print(default.number + 1)
if default.name is not None:
    print(len(default.name))
print(default.data is None)
default.data = []
if default.data is not None:
    print(len(default.data))

class Widened:
    title: str | None
    size: int | None
    data: list[int] | None
    def __init__(self, title: str, size: int, data: list[int]) -> None:
        self.title = title
        self.size = size
        self.data = data

widened = Widened("widened", 4, [9])
if widened.title is not None:
    print(widened.title)
if widened.data is not None:
    print(widened.data[0])
""",
    "optional_text_replacement": TEXT + """
def take(a: str, b: str) -> None | str:
    local = Text(a + b)
    saved = local.value
    local.value = None
    local.value = b + a
    return saved

box = Text(take("길", "🐍"))
alias = box
saved = box.value
alias.value = "different"
if saved is not None:
    print(saved)
if box.value is not None:
    print(box.value)
alias.value = None
print(box.value is None)
""",
    "reference_options": ORDER + """
class Holder:
    chosen: Item | None
    items: list[Item] | None
    lookup: dict[str, list[Item]] | None
    def __init__(self, chosen: Item | None, items: list[Item] | None, lookup: dict[str, list[Item]] | None) -> None:
        self.chosen = chosen
        self.items = items
        self.lookup = lookup

def take(item: Item) -> Item | None:
    parent = Holder(None, None, None)
    parent.chosen = item
    out = parent.chosen
    parent.chosen = None
    return out

first = Item("same", 9)
items = [first]
lookup: dict[str, list[Item]] = {"a": items}
p = Holder(first, items, lookup)
saved = take(first)
mapping = p.lookup
selected = p.items
p.chosen = None
p.items = None
p.lookup = None
if mapping is not None:
    mapping["a"][0].price = 20
if selected is not None:
    print(selected is items)
if saved is not None:
    print(saved is first)
    print(saved.price)
print(p.chosen is None)
""",
    "branch_and_rebind": TEXT + """
def clear(owner: Text) -> None:
    owner.value = None

def size(value: str | None, owner: Text) -> int:
    if value is None:
        return 0
    clear(owner)
    return len(value)

owner = Text("keep")
saved = owner.value
print(size(saved, owner))
print(owner.value is None)
if saved is not None:
    saved = None
    print(saved is None)
""",
    "optional_mixed_failures": ORDER + TEXT + """
class Pair:
    first: str | None
    other: str | None
    order: Order | None
    def __init__(self, first: str | None, other: str | None, order: Order | None) -> None:
        self.first = first
        self.other = other
        self.order = order

def run(a: str, b: str) -> str | None:
    item = Item(a + b, 8)
    quantities: dict[str, int] = {item.name: 2}
    order = Order([item], quantities, 3)
    pair = Pair(b + a, a + b, order)
    kept = pair.first
    pair.first = a + b
    pair.other = None
    pair.order = None
    return kept

x = run("é", "🐍")
if x is not None:
    print(x)
""",
    "order_a1": ORDER + """
def retain(order: Order) -> list[Item]:
    return order.items

def exercise() -> list[Item]:
    item = Item("사과", 7)
    other = Item("bread", 11)
    items = [item, other]
    quantities: dict[str, int] = {"사과": 2, "bread": 3}
    order = Order(items, quantities, None)
    alias = order
    print(total(order))
    alias.discount = 5
    quantities["사과"] = 4
    items[0].price = 10
    print(total(order))
    saved = retain(order)
    order.items = [other]
    order.discount = None
    print(total(order))
    print(saved[0] is item)
    return saved

retained = exercise()
print(retained[0].name)
print(retained[0].price)
""",
    "nested_lookup_after_mutation": ORDER + """
def switch(outer: list[dict[str, Item]], fresh: dict[str, Item]) -> str:
    outer[0] = fresh
    return "value"

a: dict[str, Item] = {"value": Item("old", 7)}
b: dict[str, Item] = {"value": Item("new", 19)}
outer: list[dict[str, Item]] = [a]
print(outer[0][switch(outer, b)].price)
print(outer[0]["value"].price)
""",
}

REJECTS = {
    "arbitrary_union": "value: int | str = 1\n",
    "unguarded_payload": "value: int | None = None\nprint(value + 1)\n",
    "stale_field_alias": TEXT + """
box = Text("present")
alias = box
if box.value is not None:
    alias.value = None
    print(len(box.value))
""",
    "stale_field_call": TEXT + """
def clear(owner: Text) -> None:
    owner.value = None
box = Text("present")
if box.value is not None:
    clear(box)
    print(len(box.value))
""",
    "recursive_optional": """\
class Loop:
    child: Loop | None
    def __init__(self, child: Loop | None) -> None:
        self.child = child
""",
    "uninitialized_optional": """\
def fail(ok: bool) -> int:
    if ok:
        value: int | None = None
    if value is None:
        return 3
    return 7
print(fail(False))
""",
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        path = Path(sys.argv[2])
        path.write_text(json.dumps(reference(sys.executable, PROGRAMS), indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, {}, kinds=("list", "ref_list", "string", "record_list",
             "dict", "strdict", "strrefdict", "strrecord_dict"), compound_records=True)
