"""Exercise the proven nonfinal release and both conservative fallbacks."""
from pathlib import Path
import sys

from dict_contracts import main
from record_list_contracts import RECORD


TAKE = """
def take(items: list[Record]) -> Record:
    return items.pop()
def put(items: list[Record], value: Record) -> None:
    items.append(value)
"""

PROGRAMS = {name: RECORD + TAKE + body for name, body in {
    "nonfinal_alias_and_mutation": """
first = Record(13)
second = Record(19)
items = [first]
old = first
for i in range(10):
    saved = take(items)
    if i % 2 == 0:
        put(items, second)
    else:
        put(items, first)
    print(saved is old)
    saved.value = saved.value + 1
    old = items[0]
    print(saved is second)
print(first.value)
print(second.value)
""",
    "nonfinal_first_error_still_cleans_previous_owner": """
root = Record(13)
items = [root]
for i in range(2):
    saved = take(items)
    print(saved.value)
print(90)
""",
    "recurrent_constructor_fallback": """
items = [Record(13)]
for i in range(10):
    saved = take(items)
    put(items, Record(i))
    print(saved.value)
    print(saved is items[0])
""",
    "callee_constructor_fallback": """
def create(n: int) -> Record:
    return Record(n)
items = [Record(13)]
for i in range(10):
    saved = take(items)
    put(items, create(i))
    print(saved.value)
    print(saved is items[0])
""",
}.items()}

ERROR = "nonfinal_first_error_still_cleans_previous_owner"
DIAGNOSTICS = {ERROR: f"{PROGRAMS[ERROR].splitlines().index('    return items.pop()') + 1}: IndexError"}


if __name__ == "__main__":
    main(PROGRAMS, {}, DIAGNOSTICS, ("list", "record_list"))
    output = Path(sys.argv[2])
    for name in PROGRAMS:
        ir = (output / f"{name}-O0.ll").read_text()
        calls = ir.count("call void @pyr_native_release_nonfinal_record")
        assert bool(calls) == name.startswith("nonfinal_"), (name, calls)
