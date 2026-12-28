"""Additional V169 mode, alias and error-edge regressions."""
import json
from pathlib import Path
import sys

from dict_contracts import main, reference
from record_list_contracts import RECORD


PROGRAMS = {name: RECORD + body for name, body in {
    "same_class_borrow_and_shared": """
def returned(items: list[Record]) -> Record:
    return items[0]
local = Record(10)
first: list[Record] = [local, local]
second: list[Record] = [Record(30)]
saved = returned(second)
second[0] = Record(40)
first[1].value = 17
print(local.value)
print(saved.value)
""",
    "different_record_classes": """
class Other:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
def retain_record(items: list[Record]) -> Record:
    return items[0]
shared_items: list[Record] = [Record(100)]
borrowed = Other(2)
borrowed_items: list[Other] = [borrowed]
borrowed_items[0].value = 3
print(retain_record(shared_items).value)
print(borrowed.value)
""",
    "recurrent_instances": """
items: list[Record] = []
last = Record(0)
for i in range(81):
    last = Record(i)
    items.append(last)
first = items.pop(0)
items[0].value = 90
print(first.value)
print(first is not items[0])
print(last is items[-1])
""",
    "list_alias_bool_index": """
def forward(items: list[Record]) -> list[Record]:
    return items
items: list[Record] = [Record(7), Record(9)]
alias = forward(items)
alias[True].value = 12
print(alias is items)
print(items[True].value)
""",
    "iteration_keeps_original_list": """
items: list[Record] = [Record(1), Record(2)]
alias = items
for item in items:
    if item.value == 1:
        items = [Record(4)]
        alias.append(Record(3))
    print(item.value)
print(items[0].value)
""",
    "identity_right_removes": """
def remove(items: list[Record]) -> Record:
    return items.pop()
items: list[Record] = [Record(20)]
print(items[0] is remove(items))
print(len(items))
""",
    "literal_later_expression_replaces_slot": """
def changed(items: list[Record]) -> Record:
    items[0] = Record(40)
    return Record(70)
items: list[Record] = [Record(17)]
pair: list[Record] = [items[0], changed(items)]
print(pair[0].value)
print(items[0].value)
""",
    "substring_owner_transfer": """
def saved() -> Record:
    base: list[Record] = [Record(31)]
    copied = base[:]
    return copied[0]
print(saved().value)
""",
    "empty_pop": "items: list[Record] = []\nitems.pop()\n",
    "first_failure_preserves_earlier_effect": """
def index(items: list[Record]) -> int:
    print(items[0].value)
    items.pop(0)
    return 3
items: list[Record] = [Record(17)]
items[index(items)] = items[0]
print(90)
""",
}.items()}

DIAGNOSTICS = {
    name: f"{PROGRAMS[name].splitlines().index(statement) + 1}: IndexError"
    for name, statement in {
        "empty_pop": "items.pop()",
        "first_failure_preserves_earlier_effect": "items[index(items)] = items[0]",
    }.items()
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        for result in oracle["programs"].values():
            result[1] = result[1].replace("\r\n", "\n")
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n")
    else:
        main(PROGRAMS, {}, DIAGNOSTICS, ("list", "record_list"))
