"""Exercise direct string fields, exact record teardown, and mixed initialization."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


TEXT = """\
class Text:
    value: str
    def __init__(self, value: str) -> None:
        self.value = value
"""
MIXED = """\
class Mixed:
    label: str
    rows: list[int]
    note: str
    def __init__(self, label: str, rows: list[int], note: str) -> None:
        self.label = label
        self.rows = rows
        self.note = note
"""
WIDE = "abcdef🐍" * 2900
PROGRAMS = {
    "static_field": """\
class Tagged:
    count: int
    label: str
    values: list[int]
    def __init__(self, values: list[int]) -> None:
        self.count = 3
        self.label = "静的🐍"
        self.values = values

t = Tagged([8])
print(t.label)
print(len(t.label))
print(t.count + t.values[0])
t.label = ""
print(len(t.label))
t.label = "é"
print(t.label)
""",
    "unicode_replacement": TEXT + """
def make(a: str, b: str) -> str:
    record = Text(a + b)
    before = record.value
    record.value = b + a
    print(record.value == b + a)
    return before

print(make("café", "🐍한"))
""",
    "dynamic_replacement": TEXT + """
def target(record: Text, label: str) -> Text:
    record.value = label
    return record

def work(a: str, b: str, c: str) -> str:
    record = Text(a + b)
    old = record.value
    target(record, b + c).value = record.value
    print(record.value)
    record.value = record.value
    record.value = c + a
    print(record.value)
    return old

print(work("a", "é", "🐍"))
""",
    "mixed_preparations": MIXED + """
def build(head: str, first: str, second: str, rows: list[int]) -> Mixed:
    left = head + first
    right = head + second
    return Mixed(left[2:6], rows, right[5:8])

rows = [7]
item = build(WIDE, "α", "β", rows)
item.rows.append(11)
print(item.label)
print(item.note)
print(rows[1])
""".replace("WIDE", json.dumps(WIDE, ensure_ascii=False)),
    "return_after_parent": TEXT + """
def take(a: str, b: str) -> str:
    parent = Text(a + b)
    return parent.value

def replace(parent: Text) -> str:
    before = parent.value
    parent.value = "updated"
    return before

parent = Text(take("한", "🐍"))
print(replace(parent))
print(parent.value)
print(take("é", "犬"))
""",
    "repeated_reads": TEXT + """
def count(a: str, b: str) -> int:
    total = 0
    record = Text(a)
    for i in range(15):
        saved = record.value
        record.value = a + b
        total = total + len(saved)
    return total

print(count("ü", "🔥"))
""",
    "strings_in_managed_records": TEXT + """
items: list[Text] = [Text("stable"), Text("one")]
table: dict[str, Text] = {"first": items[0], "second": items[1]}
table["first"].value = table["first"].value + "🐍"
saved = items[0].value
items[0] = Text("changed")
del table["first"]
print(saved)
print(items[0].value)
print(table["second"].value)
""",
    "container_return_move": MIXED + """
def replace(parent: Mixed) -> list[int]:
    previous = parent.rows
    parent.rows = [31]
    return previous

rows = [11]
parent = Mixed("left", rows, "right")
previous = replace(parent)
print(previous is rows)
print(previous[0])
print(parent.rows[0])
""",
}
REJECTS = {
    "wrong_string_field_value": TEXT + "p = Text('value')\np.value = 2\n",
    "unsupported_string_union": TEXT.replace("value: str\n", "value: str | int\n", 1),
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8"
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, {}, kinds=("list", "ref_list", "string", "record_list",
            "strrefdict", "strrecord_dict"), compound_records=True)
        output = Path(sys.argv[2])
        for level in ("O0", "O2"):
            layout = json.loads((output / f"static_field-{level}.json").read_bytes())
            assert layout["record_layouts"][0] == {"size": 56, "alignment": 8, "field_offsets": [0, 8, 48]}
