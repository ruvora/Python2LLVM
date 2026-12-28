"""Exercise exact record identity, field mutation and element lifetimes."""
import json
from pathlib import Path
import sys

from dict_contracts import main, reference

RECORD = """\
class Record:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
"""

PROGRAMS = {name: RECORD + source for name, source in {
    "borrowed_fields": """
record = Record(10)
items: list[Record] = [record, record]
print(items[0].value)
record.value = 20
print(items[True].value)
items[False].value = 30
print(items[-1] is record)
print(record.value)
other = Record(30)
print(items[0] is not other)
""",
    "unique_growth_and_pop": """
items: list[Record] = []
for i in range(257):
    items.append(Record(i))
items[0] = Record(10)
print(items.pop(1).value)
print(items.pop().value)
print(items[0].value)
print(len(items))
""",
    "side_effect_during_index": """
def replace(items: list[Record]) -> int:
    items[0] = Record(99)
    return 1
def use() -> None:
    items: list[Record] = [Record(10), Record(20)]
    items[replace(items)] = items[0]
    print(items[0].value)
    print(items[1].value)
    items[1] = items[1]
    print(items[1].value)
use()
""",
    "earlier_argument_survives": """
def replaced(items: list[Record]) -> int:
    items[0] = Record(99)
    return 1
def inspect(record: Record, offset: int) -> int:
    return record.value + offset
items: list[Record] = [Record(10)]
print(inspect(items[0], replaced(items)))
print(items[0].value)
""",
    "independent_slice_and_result": """
def filled() -> list[Record]:
    return [Record(10), Record(20)]
def extract(items: list[Record]) -> Record:
    return items.pop(0)
def run() -> Record:
    items = filled()
    copy = items[:]
    copy[0].value = 30
    print(items[0].value)
    copy[0] = Record(40)
    print(items[0].value)
    items = items[:0]
    return extract(copy)
print(run().value)
print(extract(filled()).value)
""",
    "read_after_replace_and_list_drop": """
def first(items: list[Record]) -> Record:
    return items[0]
def get() -> Record:
    items: list[Record] = [Record(11)]
    saved = first(items)
    items[0] = Record(20)
    return saved
print(get().value)
""",
    "distinct_loop_instances": """
items: list[Record] = []
for i in range(257):
    items.append(Record(i % 2))
print(items[0] is not items[2])
first = items[0]
items[0].value = 42
print(first.value)
print(items[2].value)
""",
    "rebound_record_keeps_earlier_instances": """
items: list[Record] = []
current = Record(-1)
for i in range(19):
    current = Record(i)
    items.append(current)
print(items[0].value)
print(items[0] is not current)
print(items[-1] is current)
""",
    "mutating_iteration": """
def change(items: list[Record]) -> None:
    items.pop(0)
    items.append(Record(4))
items: list[Record] = [Record(1), Record(2), Record(3)]
for item in items:
    if item.value == 1:
        change(items)
    print(item.value)
""",
    "same_reference_multiple_arguments": """
def update(a: Record, b: Record) -> int:
    a.value = 87
    return b.value
def run(items: list[Record]) -> int:
    return update(items[0], items[1])
record = Record(7)
items: list[Record] = [record, record]
print(run(items))
print(record.value)
""",
}.items()}

REJECTS = {
    "different_record_class": RECORD + """
class Other:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
items: list[Record] = []
items.append(Other(1))
""",
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        for result in oracle["programs"].values():
            result[1] = result[1].replace("\r\n", "\n")
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n")
    else:
        main(PROGRAMS, REJECTS, {}, ("list", "record_list"))
