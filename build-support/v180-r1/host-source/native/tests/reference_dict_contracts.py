"""CPython differential and sanitizer cases for reference-valued dictionaries."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference

PROGRAMS = {
    "snapshot_after_update": """\
def make(seed: str) -> str:
    return seed + "한😀"
d: dict[str, str] = {"key": make("original")}
previous = d["key"]
d["key"] = "updated"
print(previous)
print(d["key"])
print("key" in d)
print("missing" not in d)
""",
    "rhs_survives_key_evaluation": """\
def target(d: dict[str, str]) -> str:
    del d["old"]
    d["old"] = "changed"
    return "new"
d: dict[str, str] = {}
d["old"] = ("a한😀"[0] + "original")
d[target(d)] = d["old"]
print(d["new"])
print(d["old"])
""",
    "return_after_drop": """\
def take(name: str) -> str:
    d: dict[str, str] = {"key": name + "é"}
    return d["key"]
print(take("retained"))
""",
    "two_live_dictionary_owners": """\
def make(seed: str) -> dict[str, str]:
    return {"a": seed + "!"}
current = make("first")
old = current
for i in range(20):
    old = current
    current = make(old["a"])
print(len(old["a"]))
print(len(current["a"]))
print(current is old)
""",
    "shared_key_value_and_self_assignment": """\
def put(d: dict[str, str], seed: str) -> str:
    s = seed + "😀"
    d[s] = s
    d[s] = d[s]
    d["window"] = s[1:3]
    return s
d: dict[str, str] = {}
s = put(d, "ab")
old = d[s]
del d[s]
print(s)
print(old)
print(d["window"])
""",
    "literal_order": """\
def observe(x: str) -> str:
    print(x)
    return x
d: dict[str, str] = {observe("a"): observe("first"), observe("b"): observe(""), observe("a"): observe("last")}
for k in d:
    print(k)
    print(d[k])
""",
    "replace_during_iteration": """\
def suffix(s: str) -> str:
    return s + "!"
d: dict[str, str] = {"a": "first", "b": "second"}
for k in d:
    d[k] = suffix(d[k])
    print(k)
    print(d[k])
""",
    "growth_compaction_and_order": """\
def fill(d: dict[str, str], seed: str) -> None:
    key = seed
    for i in range(75):
        key = key + "x"
        d[key] = key + "한"
    key = seed
    for i in range(60):
        key = key + "x"
        del d[key]
    key = seed
    for i in range(61):
        key = key + "x"
        d[key] = "updated"
d: dict[str, str] = {}
d["snapshot"] = "before"
saved = d["snapshot"]
fill(d, "x")
del d["snapshot"]
print(saved)
print(len(d))
for key in d:
    print(len(key))
    print(len(d[key]))
""",
    "dictionary_alias_and_borrow_return": """\
def borrow(d: dict[str, str]) -> dict[str, str]:
    return d
d = borrow({"a": "first"})
alias = borrow(d)
alias["b"] = "second"
print(alias is d)
print(d["b"])
""",
    "list_value_and_scalar_dict": """\
def put(data: dict[str, str], start: str) -> None:
    values: list[str] = []
    values.append(start + "😀")
    value = values.pop()
    data[value] = value
d: dict[str, str] = {}
put(d, "root")
version: dict[str, int] = {"key": 9}
print(version["key"])
print(d["root😀"])
""",
    "read_missing": """\
def lookup(d: dict[str, str], key: str) -> str:
    return d[key]
def test(d: dict[str, str], text: str) -> str:
    return lookup(d, text + "\\x00한😀")
print(test({}, "absent"))
""",
    "missing_after_capture": """\
def missing(d: dict[str, str], name: str) -> str:
    d["seed"] = name + "한"
    value = d["seed"]
    del d["seed"]
    return d[value]
print(missing({}, "dynamic"))
""",
    "delete_missing": """\
d: dict[str, str] = {"kept": "value"}
del d["missing"]
""",
}

REJECTS = {
    "int_key_str_value": "d: dict[int, str] = {1: 'value'}\n",
    "mixed_value": "d: dict[str, str] = {'a': 1}\n",
    "delete_during_iteration": "d: dict[str, str] = {'a': 'b'}\nfor k in d:\n    del d[k]\n",
}

PROGRAMS["missing_self_assignment"] = (
    'd: dict[str, str] = {}\nprint("before")\nd["missing"] = d["missing"]\n'
)
PROGRAMS["current_row_value_outlives_replacement"] = """\
def make(prefix: str) -> str:
    return prefix + "😀"
d: dict[str, str] = {"a": make("é")}
saved = ""
for key in d:
    saved = d[key]
    d[key] = "updated"
print(saved)
print(d["a"])
"""

PROGRAMS["detached_concat_value_preserves_contents_and_root"] = """\
def store(d: dict[str, str], prefix: str) -> None:
    root = prefix + "한😀tail"
    d[prefix] = root[:3]
def store_and_read(d: dict[str, str], prefix: str) -> None:
    root = prefix + "한😀tail"
    d[prefix] = root[:3]
    print(root)
d: dict[str, str] = {}
store(d, "")
store(d, "é")
store_and_read(d, "x")
print(d[""])
print(d["é"])
print(d["x"])
"""

PROGRAMS["local_reference_lookup"] = """\
def lookup(prefix: str) -> str:
    d: dict[str, str] = {"ékey": "first", "ékey": "final"}
    alias = d
    key = prefix + "key"
    if key in alias:
        return d[key]
    return "miss"
print(lookup("é"))
print(lookup("e"))
"""

PROGRAMS["local_reference_lookup_error"] = """\
def lookup(prefix: str) -> str:
    d: dict[str, str] = {"key": "value"}
    key = prefix + "한"
    return d[key]
print(lookup("missing"))
"""

PROGRAMS["adjacent_literal_reinsertion"] = """\
def update(d: dict[str, str]) -> None:
    del d["a"]
    d["a"] = "new한"
d: dict[str, str] = {"a": "old", "b": "middle"}
alias = d
update(alias)
update(alias)
for key in d:
    print(key)
    print(d[key])
"""

PROGRAMS["adjacent_literal_reinsertion_missing"] = """\
d: dict[str, str] = {"b": "old"}
del d["a"]
d["a"] = "new"
print(d["a"])
"""

ERRORS = {
    "missing_self_assignment": (3, "'missing'"),
    "read_missing": (2, "'absent\\x00한😀'"),
    "missing_after_capture": (5, "'dynamic한'"),
    "delete_missing": (2, "'missing'"),
    "local_reference_lookup_error": (4, "'missing한'"),
    "adjacent_literal_reinsertion_missing": (2, "'a'"),
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        Path(sys.argv[2]).write_text(json.dumps(reference(sys.executable, PROGRAMS), indent=2) + "\n")
    else:
        main(PROGRAMS, REJECTS, ERRORS, ("dict", "strdict", "strrefdict", "string", "list", "ref_list"))
