"""Compare scalar container fields with CPython and check descriptor layouts."""
import json
from pathlib import Path
import sys

from dict_contracts import main, reference


BAG = """\
class Bag:
    items: list[int]
    def __init__(self, items: list[int]) -> None:
        self.items = items
"""

TABLES = """\
class Tables:
    flags: list[bool]
    prices: dict[int, float]
    counts: dict[str, int]
    def __init__(self, flags: list[bool], prices: dict[int, float], counts: dict[str, int]) -> None:
        self.flags = flags
        self.prices = prices
        self.counts = counts
"""

PROGRAMS = {
    "list_alias": BAG + """
items = [10, 20]
bag = Bag(items)
bag.items.append(30)
print(bag.items is items)
saved = bag.items
bag.items = bag.items
bag.items = [7]
print(saved is items)
print(saved[2])
print(bag.items[0])
""",
    "detached_return": BAG + """
def make(seed: int) -> list[int]:
    bag = Bag([seed])
    return bag.items

first = make(10)
second = make(20)
first.append(30)
print(first is second)
print(first[1])
print(second[0])
""",
    "shared_fields": TABLES + """
prices = {1: 2.5}
counts: dict[str, int] = {"old": 3}
tables = Tables([True], prices, counts)
tables.prices[1] = 4.5
tables.counts["new"] = 7
print(prices[1] == 4.5)
print(counts["new"])
print(tables.prices is prices)
print(tables.counts is counts)
print(tables.flags[0])
""",
    "dict_return": TABLES + """
def detach(table: Tables) -> dict[str, int]:
    previous = table.counts
    table.counts = {"next": 17}
    return previous

old: dict[str, int] = {"first": 13}
tables = Tables([False], {1: 1.0}, old)
saved = detach(tables)
print(saved is old)
print(saved["first"])
print(tables.counts["next"])
empty = Tables([], {1: 1.0}, {})
print(len(empty.flags) + len(empty.counts))
""",
    "remaining_scalar_layouts": """\
class Fields:
    samples: list[float]
    amounts: dict[int, int]
    estimates: dict[str, float]
    def __init__(self, samples: list[float], amounts: dict[int, int], estimates: dict[str, float]) -> None:
        self.samples = samples
        self.amounts = amounts
        self.estimates = estimates

estimates: dict[str, float] = {"x": 3.5}
fields = Fields([5.5], {1: 7}, estimates)
print(fields.samples[0] == 5.5)
print(fields.amounts[1])
print(fields.estimates["x"] == 3.5)
print(fields.estimates is estimates)
""",
    "rhs_before_receiver": BAG + """
def change(bag: Bag) -> Bag:
    bag.items = [99]
    return bag

items = [25]
bag = Bag(items)
change(bag).items = bag.items
print(bag.items is items)
print(bag.items[0])
""",
    "repeated_replacement": BAG + """
bag = Bag([5])
saved = bag.items
for i in range(7):
    bag.items = [i]
    bag.items.append(i + 10)
print(saved[0])
print(bag.items[0])
print(bag.items[1])
""",
    "error_after_field_read": BAG + """
def invalid(bag: Bag, index: int) -> int:
    return bag.items[index]

print(invalid(Bag([9]), 2))
""",
}

REJECTS = {
    "different_element_type": BAG + "bag = Bag([True])\nprint(0)\n",
    "recursive_container_type": "class Node:\n    children: list[Node]\n"
                                "    def __init__(self, children: list[Node]) -> None:\n"
                                "        self.children = children\n",
    "unsupported_nested_container": "class NotYet:\n    items: list[list[float]]\n"
                                 "    def __init__(self, items: list[list[float]]) -> None:\n"
                                 "        self.items = items\n",
    "iterating_across_alias_mutation": TABLES + """
def change(table: Tables) -> None:
    table.counts["new"] = 2

counts: dict[str, int] = {"old": 1}
table = Tables([False], {1: 1.0}, counts)
for key in counts:
    change(table)
""",
}

ERRORS = {"error_after_field_read":
          f"{PROGRAMS['error_after_field_read'].splitlines().index('    return bag.items[index]') + 1}: IndexError"}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8"
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, ERRORS, kinds=("list", "dict", "strdict", "string"))
        output = Path(sys.argv[2])
        for level in ("O0", "O2"):
            observed = json.loads((output / f"shared_fields-{level}.json").read_bytes())
            assert observed["record_layouts"][0] == {"size": 24, "alignment": 8, "field_offsets": [0, 8, 16]}
            assert observed["list_layout"]["size"] == 24 and observed["dict_layout"]["size"] == 64
            assert all(not (output / name).exists() for name in REJECTS)
