"""CPython and sanitizer checks for exact-class reference dictionaries."""
from dict_contracts import main
from record_list_contracts import RECORD


LONG_KEY = "native_reference_" * 8
PROGRAMS = {name: RECORD + source for name, source in {
    "same_object_in_three_containers": """
item = Record(5)
numbers: dict[int, Record] = {3: item}
names: dict[str, Record] = {"item": item}
items: list[Record] = [item]
numbers[3].value = 9
print(names["item"].value)
print(items[0] is names["item"])
del numbers[3]
names["item"] = Record(40)
print(items[0] is item)
print(item.value)
print(names["item"].value)
""",
    "key_evaluation_removes_rhs": """
def key(d: dict[str, Record]) -> str:
    del d["old"]
    return "dest"
d: dict[str, Record] = {"old": Record(4)}
d[key(d)] = d["old"]
print(d["dest"].value)
print("old" in d)
""",
    "arguments_and_identity_keep_prior_read": """
def erase(d: dict[int, Record]) -> Record:
    result = d[3]
    del d[3]
    return result
def same(a: Record, b: Record) -> bool:
    return a is b
d: dict[int, Record] = {3: Record(13)}
print(same(d[3], erase(d)))
d[3] = Record(17)
print(d[3] is erase(d))
""",
    "dictionary_and_record_returns": """
def new(n: int) -> dict[int, Record]:
    return {9: Record(n)}
def alias(d: dict[int, Record]) -> dict[int, Record]:
    return d
def read(d: dict[int, Record]) -> Record:
    return d[9]
d = new(27)
same = alias(d)
print(same is d)
saved = read(same)
same[9] = Record(8)
print(saved.value)
print(d[9].value)
print(read(new(51)).value)
""",
    "list_pop_enters_dictionary": """
def move(xs: list[Record], d: dict[int, Record]) -> None:
    d[4] = xs.pop()
r = Record(33)
ls: list[Record] = [r]
d: dict[int, Record] = {}
move(ls, d)
print(len(ls))
print(d[4] is r)
ls.append(d[4])
del d[4]
print(ls[0].value)
""",
    "literal_keeps_earlier_values": """
def take(d: dict[str, Record]) -> Record:
    r = d["a"]
    del d["a"]
    return r
source: dict[str, Record] = {"a": Record(2)}
dest: dict[str, Record] = {"before": source["a"], "after": take(source)}
print(dest["before"] is dest["after"])
for k in dest:
    print(k)
""",
    "replacement_preserves_order": """
old = Record(11)
new = Record(88)
d: dict[int, Record] = {2: old, 3: old, 2: new}
d[2] = d[2]
for key in d:
    print(key)
    d[key] = new
    d[key].value += 1
del d[2]
d[2] = old
for key in d:
    print(key)
    print(d[key].value)
""",
    "growth_compaction_and_retention": """
d: dict[int, Record] = {}
for i in range(96):
    d[i] = Record(i)
saved = d[3]
for i in range(80):
    del d[i]
for i in range(64):
    d[i + 96] = Record(i + 96)
print(saved.value)
print(len(d))
total = 0
for key in d:
    total += d[key].value
print(total)
""",
    "unique_pop_moves_into_dict": """
d: dict[int, Record] = {}
for i in range(80):
    xs: list[Record] = [Record(i)]
    d[i] = xs.pop()
del d[7]
print(d[9].value)
print(len(d))
""",
    "shared_pop_replaces_same_pointer": """
def make() -> Record:
    return Record(54)
item = make()
xs = [item]
d: dict[str, Record] = {"a": item}
d["a"] = xs.pop()
print(d["a"] is item)
print(len(xs))
""",
    "unique_pop_move_with_failing_key": """
def fail(n: int) -> int:
    return n // n
d: dict[int, Record] = {}
for i in range(4):
    xs = [Record(i)]
    d[fail(i)] = xs.pop()
""",
    "unicode_keys_and_string_iteration": """
def key(s: str) -> str:
    return s + "é"
old = Record(23)
d: dict[str, Record] = {key("résum"): old, "한글": Record(0)}
print(d["résumé"] is old)
for k in d:
    d[k] = Record(d[k].value + 1)
    print(k)
    print(d[k].value)
print(old.value)
""",
    "long_static_key_uses_hash_memo": f"""
key = {LONG_KEY!r}
table: dict[str, Record] = {{key: Record(75)}}
print(table[key].value)
""",
    "dynamic_key_with_nul": """
def lookup(part: str, d: dict[str, Record]) -> Record:
    key = part + '\\x00tail'
    return d[key]
d: dict[str, Record] = {"name\\x00tail": Record(79)}
print(lookup("name", d).value)
""",
    "missing_integer": """
d: dict[int, Record] = {10: Record(0)}
print(d[10].value)
del d[-17]
""",
    "missing_key_after_both_containers_acquire": """
def missing(name: str, d: dict[str, Record]) -> Record:
    key = name + "_missing"
    return d[key]
r = Record(8)
xs: list[Record] = [r]
d: dict[str, Record] = {"present": r}
print(xs[0].value)
print(missing("é", d).value)
""",
    "local_dynamic_key_list_lookup": """
def lookup(s: str, d: dict[str, Record]) -> int:
    keys: list[str] = []
    keys.append(s + "é")
    keys.append(s + "!")
    total = 0
    for i in range(20):
        total += d[keys[(i % 2) - 2]].value
    return total
d: dict[str, Record] = {"wordé": Record(3), "word!": Record(5)}
print(lookup("word", d))
""",
    "local_dynamic_key_survives_unwind": """
def miss(part: str, d: dict[str, Record]) -> int:
    keys: list[str] = []
    text = part + "é"
    keys.append(text)
    keys.append(text)
    keys.append(part + "!")
    return d[keys[-2]].value
def caller(d: dict[str, Record]) -> int:
    return miss("missing", d)
d: dict[str, Record] = {"present": Record(1)}
print(caller(d))
""",
    "external_dynamic_key_uses_owned_fallback": """
def lookup(keys: list[str], d: dict[str, Record]) -> int:
    return d[keys[0]].value
def key(s: str) -> str:
    return s + "é"
keys: list[str] = []
keys.append(key("outside"))
d: dict[str, Record] = {"present": Record(1)}
print(lookup(keys, d))
""",
    "joined_short_static_key": """
def select(flag: bool) -> str:
    key = "é"
    if flag:
        key = "another"
    return key
d: dict[str, Record] = {"é": Record(5), "another": Record(7)}
print(d[select(False)].value)
print(d[select(True)].value)
""",
}.items()}

ERRORS = {
    name: (PROGRAMS[name].splitlines().index(statement) + 1, key)
    for name, (statement, key) in {
        "missing_integer": ("del d[-17]", "-17"),
        "missing_key_after_both_containers_acquire": ("    return d[key]", "'é_missing'"),
        "local_dynamic_key_survives_unwind": ("    return d[keys[-2]].value", "'missingé'"),
        "external_dynamic_key_uses_owned_fallback": ("    return d[keys[0]].value", "'outsideé'"),
    }.items()
}
fail_source = PROGRAMS["unique_pop_move_with_failing_key"]
ERRORS["unique_pop_move_with_failing_key"] = f"{fail_source.splitlines().index('    return n // n') + 1}: ZeroDivisionError"

REJECTS = {
    "wrong_record_class": RECORD + """
class Other:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
d: dict[int, Record] = {1: Other(5)}
""",
    "bool_is_not_an_int_key": RECORD + """
d: dict[int, Record] = {}
d[True] = Record(1)
""",
    "key_mutation_while_iterating": RECORD + """
d: dict[str, Record] = {"a": Record(1)}
for key in d:
    del d[key]
""",
}

if __name__ == "__main__":
    main(PROGRAMS, REJECTS, ERRORS, ("string", "list", "ref_list", "record_list", "record_dict", "strrecord_dict"))
