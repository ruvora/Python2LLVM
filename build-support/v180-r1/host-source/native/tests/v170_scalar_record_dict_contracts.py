"""CPython and sanitizer cases for projected record dictionaries and borrowed keys."""
import json
import os
from pathlib import Path
import sys

from dict_contracts import main, reference
from record_list_contracts import RECORD


PROGRAMS = {name: RECORD + source for name, source in {
    "singleton_record_return": """
def take(value: int) -> Record:
    table: dict[str, Record] = {"take": Record(value)}
    result = table["take"]
    del table["take"]
    return result
a = take(31)
b = take(37)
print(a is b)
a.value = 41
print(a.value)
print(b.value)
""",
    "singleton_retained_alias": """
def take(record: Record) -> Record:
    table: dict[str, Record] = {"take": record}
    result = table["take"]
    del table["take"]
    return result
original = Record(31)
saved = take(original)
saved.value = 37
print(saved is original)
print(original.value)
""",
    "singleton_runtime_hits": """
def integer(flag: bool) -> int:
    record = Record(31)
    table: dict[int, Record] = {7: record}
    key = 19
    if flag:
        key = 7
    return table[key].value
def string(prefix: str) -> int:
    record = Record(37)
    table: dict[str, Record] = {"wordé": record}
    return table[(prefix + "wordé")[1:]].value
print(integer(True))
print(string("😀"))
""",
    "singleton_runtime_integer_miss": """
def number(flag: bool) -> int:
    record = Record(31)
    table: dict[int, Record] = {7: record}
    key = 7
    if flag:
        key = -19
    print(13)
    return table[key].value
print(number(True))
""",
    "singleton_runtime_string_miss": """
def record_value(prefix: str) -> int:
    record = Record(31)
    table: dict[str, Record] = {"present": record}
    key = prefix + "é"
    print(13)
    return table[key].value
print(record_value("missing"))
""",
    "singleton_constructor_error": """
def value(divisor: int, key: int) -> int:
    print(13)
    record = Record(31 // divisor)
    table: dict[int, Record] = {7: record}
    return table[key].value
print(value(0, -19))
""",
    "singleton_deleted_then_read": """
def value() -> int:
    table: dict[str, Record] = {"take": Record(31)}
    result = table["take"]
    del table["take"]
    print(result.value)
    return table["take"].value
print(value())
""",
    "deleted_and_reinserted_key_order": """
def run(prefix: str) -> None:
    first = Record(3)
    second = Record(7)
    keys: list[str] = []
    keys.append(prefix + "é")
    keys.append(prefix + "字")
    table: dict[str, Record] = {}
    table[keys[0]] = first
    table[keys[1]] = second
    key = keys[0]
    del table[key]
    table[key] = second
    for item in table:
        print(item)
        print(table[item] is second)
run("x")
""",
    "stored_key_outlasts_list_element": """
def alter(keys: list[str]) -> None:
    keys[0] = "changed"
def run(prefix: str) -> int:
    first = Record(31)
    keys: list[str] = []
    keys.append(prefix + "é")
    table: dict[str, Record] = {}
    key = keys[0]
    table[key] = first
    alter(keys)
    return table[key].value
print(run("keep"))
""",
    "delete_missing_key_from_local_list": """
def run(prefix: str) -> None:
    record = Record(31)
    keys: list[str] = []
    keys.append(prefix + "é")
    table: dict[str, Record] = {"present": record}
    key = keys[-1]
    del table[key]
    table[key] = record
run("absent")
""",
    "list_growth_keeps_key_storage": """
def run(prefix: str) -> int:
    record = Record(31)
    keys: list[str] = []
    keys.append(prefix + "é")
    table: dict[str, Record] = {}
    key = keys[0]
    table[key] = record
    for i in range(32):
        keys.append(prefix + "字")
    del table[key]
    table[key] = record
    return table[key].value
print(run("keep"))
""",
}.items()}


def line(name, statement):
    return PROGRAMS[name].splitlines().index(statement) + 1


ERRORS = {
    "singleton_runtime_integer_miss": (
        line("singleton_runtime_integer_miss", "    return table[key].value"), "-19"),
    "singleton_runtime_string_miss": (
        line("singleton_runtime_string_miss", "    return table[key].value"), "'missingé'"),
    "singleton_constructor_error": (
        f"{line('singleton_constructor_error', '    record = Record(31 // divisor)')}: ZeroDivisionError"),
    "singleton_deleted_then_read": (
        line("singleton_deleted_then_read", '    return table["take"].value'), "'take'"),
    "delete_missing_key_from_local_list": (
        line("delete_missing_key_from_local_list", "    del table[key]"), "'absenté'"),
}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        os.environ["PYTHONIOENCODING"] = "utf-8"
        data = reference(sys.executable, PROGRAMS)
        for result in data["programs"].values():
            result[1] = result[1].replace("\r\n", "\n")
        Path(sys.argv[2]).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, {}, ERRORS, ("string", "list", "ref_list", "record_list", "record_dict", "strrecord_dict"))
