"""Compile V166 string-dictionary programs against the CPython oracle."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference

STATIC_ROOT = "0123456789abcdefghijklmnopqrstuvwxyz" * 3

PROGRAMS = {
    "fixed": "def f(n: int) -> int:\n    d: dict[str, int] = {\"id\": n, \"score\": 2, \"id\": n + 1}\n    d[\"score\"] = 3\n    return d[\"id\"] + d[\"score\"]\nprint(f(7))\n",
    "dynamic_order": "def key(s: str) -> str:\n    return s + \"😀\"\ndef update(d: dict[str, int], text: str) -> None:\n    d[key(text)] = 20\n\nd: dict[str, int] = {}\nd[\"a😀\"] = 10\nd[\"été\"] = 3\nupdate(d, \"a\")\nd[\"한글\"] = 4\ndel d[\"a😀\"]\nupdate(d, \"a\")\nfor k in d:\n    d[k] = d[k] + 1\n    print(k)\n    print(d[k])\n",
    "move": "def make(d: dict[str, int], s: str) -> None:\n    d[s + \"\\x00é\"] = 82\ndef verify(d: dict[str, int], key: str) -> int:\n    return d[key]\nd: dict[str, int] = {}\nmake(d, \"foo\")\nprint(verify(d, \"foo\\x00é\"))\nprint(\"foo\" not in d)\n",
    "retained": "def build(name: str) -> dict[str, int]:\n    data: dict[str, int] = {}\n    data[name + \"😀\"] = 1\n    return data\nd = build(\"keep\")\nsaved = \"\"\nfor k in d:\n    saved = k\ndel d[\"keep😀\"]\nprint(saved)\nprint(len(d))\n",
    "retained_across_rehash": "def insert(d: dict[str, int], marker: str) -> None:\n    key = marker\n    for i in range(42):\n        key = key + \"x\"\n        d[key] = i\n\ndef seed(d: dict[str, int], marker: str) -> None:\n    d[marker + \"!\"] = 9\ndata: dict[str, int] = {}\nseed(data,\"save\")\nsaved = \"\"\nfor key in data:\n    saved = key\ninsert(data, \"row\")\ndel data[\"save!\"]\nprint(saved)\nprint(len(data))\n",
    "float": "def add(d: dict[str, float], key: str) -> None:\n    d[key] = d[key] + 0.25\n\nd: dict[str, float] = {\"한\": -0.0, \"😀\": float(\"nan\")}\nadd(d, \"한\")\nprint(d[\"한\"] == 0.25)\nprint(d[\"😀\"] != d[\"😀\"])\n",
    "slice": "def get_window(root: str) -> str:\n    return root[1:4]\ndef place(d: dict[str, int], root: str) -> None:\n    d[get_window(root)] = 19\n\nd: dict[str, int] = {}\nplace(d, \"A한😀éZ\")\nprint(d[\"한😀é\"])\nprint(\"한😀\" not in d)\n",
    "scalars": "def add(d: dict[str, int], x: str, y: str) -> None:\n    d[x] = 5\n    d[y] = 6\nd: dict[str, int] = {}\nadd(d, \"é\", \"e\\u0301\")\nprint(len(d))\nprint(d[\"é\"])\nprint(d[\"e\\u0301\"])\n",
    "returned_alias": "def hold(d: dict[str, int]) -> dict[str, int]:\n    return d\nd = hold({\"kept\": 22})\nview = hold(d)\nview[\"also\"] = 41\nprint(view is d)\nprint(d[\"also\"])\n",
    "overlapping_owners": "def make(label: str, n: int) -> dict[str, int]:\n    d: dict[str, int] = {}\n    d[label + \"!\"] = n\n    return d\nd = make(\"slot\", 0)\nolder = d\nfor i in range(40):\n    older = d\n    d = make(\"slot\", i)\nprint(older[\"slot!\"])\nprint(d[\"slot!\"])\nprint(older is d)\n",
    "short_concat_chain": "def key(i: int) -> str:\n    text = \"abcdef\"\n    return text[i] + text[(i + 1) % 6] + text[(i + 2) % 6]\nd: dict[str, int] = {}\nfor i in range(30):\n    d[key(i % 6)] = i\nfor k in d:\n    print(k)\n    print(d[k])\n",
    "update_invalidated_by_call": "def replace(d: dict[str, int]) -> int:\n    del d[\"a\"]\n    d[\"a\"] = 20\n    return 5\nd: dict[str, int] = {}\nd[\"a\"] = 10\nd[\"b\"] = 30\nd[\"a\"] = d[\"a\"] + replace(d)\nfor key in d:\n    print(key)\n    print(d[key])\n",
    "borrow_after_insert_and_delete": "def make(s: str) -> str:\n    return s + \"!\"\nd: dict[str, int] = {}\nk = make(\"keep\")\nalias = k\nd[k] = 9\ndel d[k]\nprint(alias)\n",
    "zero_trip_lookup": "def query(d: dict[str, int], n: int) -> int:\n    s = 0\n    for k in range(n):\n        s += d[\"missing\"]\n    return s\nd: dict[str, int] = {}\nprint(query(d, 0))\n",
    "static_lookup_range": f"""root = {STATIC_ROOT!r}
d: dict[str, int] = {{}}
for offset in range(2):
    size = 70 + offset
    d[root[:size]] = size
print(d[root[:70]])
print(d[root[:71]])
print(root[1:71] not in d)
del d[root[:70]]
print(root[:70] not in d)
d[root[:70]] = 100
for key in d:
    print(d[key])
""",
    "static_lookup_error": f"""root = {STATIC_ROOT!r}
d: dict[str, int] = {{}}
d[root[:70]] = 19
print(7)
print(d[root[:71]])
""",
    "literal_order": "def observe(label: str, n: int) -> int:\n    print(label)\n    return n\nd: dict[str, int] = {\"한\": observe(\"first\", 21), \"é\": observe(\"second\", 7), \"한\": observe(\"last\", 15)}\nfor key in d:\n    print(key)\n    print(d[key])\n",
    "function_key_error": "def lookup(d: dict[str, int], key: str) -> int:\n    return d[key]\ndef outer(d: dict[str, int], value: str) -> int:\n    key = value + \"\\x00한😀\"\n    return lookup(d, key)\nd: dict[str, int] = {\"shown\": 1}\nprint(7)\nprint(outer(d, \"absent\"))\n",
    "delete_error": "def remove(d: dict[str, int], value: str) -> None:\n    del d[value + \"!\"]\nd: dict[str, int] = {}\nremove(d, \"missing\")\n",
    "slice_error": "def lookup(d: dict[str, int], key: str) -> int:\n    return d[key[1:4]]\ndef outer(d: dict[str, int], a: str) -> int:\n    key = a + \"😀z!\"\n    return lookup(d, key)\nd: dict[str, int] = {}\nprint(outer(d, \"a한\"))\n",
    "mixed_errors": "def missing(d: dict[str, int], i: dict[int, int], s: str, flag: bool) -> int:\n    if flag:\n        return d[s + \"!\"]\n    return i[99]\ns: dict[str, int] = {}\ni: dict[int, int] = {}\nprint(missing(s, i, \"hi\", False))\n"
}
REJECTS = {
    "wrong_key": "d: dict[str, int] = {}\nd[1] = 10\n",
    "wrong_value": "d: dict[str, int] = {\"a\": 0.5}\n",
    "active_delete": "d: dict[str, int] = {\"a\": 1}\na = d\nfor k in d:\n    del a[k]\n",
    "nested_list_value": "d: dict[str, list[str]] = {\"a\": [\"b\"]}\n",
}
ERRORS = {
    "static_lookup_error": [5, repr(STATIC_ROOT[:71])],
    "function_key_error": [
        2,
        "'absent\\x00한😀'"
    ],
    "delete_error": [
        2,
        "'missing!'"
    ],
    "slice_error": [
        2,
        "'한😀z'"
    ],
    "mixed_errors": [
        4,
        99
    ]
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        Path(sys.argv[2]).write_text(json.dumps(reference(sys.executable, PROGRAMS), indent=2) + "\n")
    else:
        main(PROGRAMS, REJECTS, ERRORS, ("dict", "strdict", "string"))
