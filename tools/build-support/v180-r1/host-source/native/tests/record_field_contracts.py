"""CPython comparison and sanitizer contracts for local record reference fields."""

import json
from pathlib import Path
import sys

from dict_contracts import main, reference


CLASSES = """class Child:
    value: int

    def __init__(self, value: int) -> None:
        self.value = value

class Parent:
    child: Child

    def __init__(self, child: Child) -> None:
        self.child = child

class Root:
    parent: Parent

    def __init__(self, parent: Parent) -> None:
        self.parent = parent
"""


def deep_records(depth):
    return CLASSES + "".join(
        f"\nclass Level{i}:\n"
        f"    below: {prior}\n\n"
        f"    def __init__(self, below: {prior}) -> None:\n"
        "        self.below = below\n"
        for i in range(1, depth + 1)
        for prior in ("Child" if i == 1 else f"Level{i - 1}",)
    )


PROGRAMS = {name: CLASSES + "\n" + source.lstrip() for name, source in {
    "field_identity": """
child = Child(10)
parent = Parent(child)
parent.child.value = 20
print(child.value)
print(parent.child is child)
""",
    "field_replace": """
parent = Parent(Child(10))
saved = parent.child
parent.child = Child(30)
print(saved is parent.child)
print(saved.value)
print(parent.child.value)
""",
    "field_self_assignment": """
parent = Parent(Child(10))
saved = parent.child
parent.child = parent.child
print(parent.child is saved)
""",
    "two_fields_one_child": """
class Pair:
    marker: int
    left: Child
    right: Child

    def __init__(self, child: Child) -> None:
        self.right = child
        self.marker = 42
        self.left = child

child = Child(7)
pair = Pair(child)
pair.right.value = 17
print(pair.left is pair.right)
print(pair.left.value)
pair.left = Child(30)
print(pair.right is child)
print(pair.marker)
""",
    "two_parents_one_child": """
def inspect(left: Parent, right: Parent) -> int:
    left.child.value = 81
    print(left.child is right.child)
    return right.child.value

child = Child(5)
left = Parent(child)
right = Parent(child)
print(inspect(left, right))
""",
    "assignment_evaluation": """
def replace(root: Root, incoming: Parent) -> int:
    root.parent = incoming
    return 73

old = Parent(Child(1))
incoming = Parent(Child(2))
root = Root(old)
root.parent.child.value = replace(root, incoming)
print(old.child.value)
print(incoming.child.value)
""",
    "saved_argument_across_replacement": """
def install(root: Root, value: int) -> None:
    root.parent = Parent(Child(value))

def replace(root: Root) -> int:
    root.parent = Parent(Child(90))
    return 99

def observe(saved: Child, marker: int) -> None:
    print(saved.value)
    print(marker)

root = Root(Parent(Child(1)))
install(root, 31)
observe(root.parent.child, replace(root))
print(root.parent.child.value)
""",
    "right_argument_mutates_child": """
def retarget(root: Root, incoming: Parent) -> int:
    root.parent = incoming
    return root.parent.child.value

def observe(parent: Parent, current: int) -> None:
    print(parent.child.value)
    print(current)

old = Parent(Child(1))
new = Parent(Child(2))
root = Root(old)
observe(root.parent, retarget(root, new))
print(root.parent is new)
""",
    "initialize_then_error": """
def fail(parent: Parent, divisor: int) -> int:
    parent.child.value = 19
    return parent.child.value // divisor

parent = Parent(Child(10))
print(fail(parent, 0))
parent.child = Child(99)
""",
    "branch_owners": """
def run(left: bool) -> int:
    if left:
        parent = Parent(Child(10))
    else:
        parent = Parent(Child(20))
    saved = parent.child
    parent.child = Child(30)
    return saved.value

print(run(True))
print(run(False))
""",
    "replace_for_allocation_probe": """
parent = Parent(Child(10))
parent.child = Child(30)
print(parent.child.value)
""",
    "distinct_child_initialization": """
class Pair:
    left: Child
    right: Child

    def __init__(self, left: Child, right: Child) -> None:
        self.left = left
        self.right = right

pair = Pair(
    Child(10),
    Child(20),
)
print(pair.left.value)
print(pair.right.value)
""",
    "shared_dag_cleanup": """
class PairOfParents:
    left: Parent
    right: Parent

    def __init__(self, left: Parent, right: Parent) -> None:
        self.left = left
        self.right = right

child = Child(7)
root = PairOfParents(Parent(child), Parent(child))
print(13)
""",
    "intermediate_replacement_cascade": """
def install(root: Root, value: int) -> None:
    root.parent = Parent(Child(value))

root = Root(Parent(Child(1)))
install(root, 31)
install(root, 90)
print(90)
""",
    "fresh_parent_return": """
def create_parent(value: int) -> Parent:
    child = Child(value)
    return Parent(child)

parent = create_parent(10)
parent.child.value = 20
print(parent.child.value)
""",
    "borrowed_parent_return": """
def identity(parent: Parent) -> Parent:
    return parent

parent = Parent(Child(10))
alias = identity(parent)
alias.child.value = 41
print(alias is parent)
print(parent.child.value)
""",
    "input_parent_child_return": """
def get_child(parent: Parent) -> Child:
    return parent.child

child = Child(10)
parent = Parent(child)
saved = get_child(parent)
parent.child = Child(20)
print(saved is child)
print(saved.value)
""",
    "local_parent_child_return": """
def create_child() -> Child:
    parent = Parent(Child(30))
    return parent.child

saved = create_child()
print(saved.value)
""",
    "temporary_parent_child_return": """
def temporary_child(child: Child) -> Child:
    return Parent(child).child

original = Child(32)
saved = temporary_child(original)
print(saved is original)
saved.value = 33
print(original.value)
""",
    "forwarded_child_return": """
def inner() -> Child:
    return Root(Parent(Child(37))).parent.child

def outer() -> Child:
    return inner()

print(outer().value)
""",
    "shared_return_chooses_argument": """
def choose(left: Parent, right: Parent, first: bool) -> Parent:
    if first:
        return left
    return right

left = Parent(Child(4))
right = Parent(Child(8))
saved = choose(left, right, False)
print(saved is right)
saved.child.value = 13
print(right.child.value)
""",
    "shared_return_chooses_fresh_or_argument": """
def choose(parent: Parent, fresh: bool) -> Parent:
    if fresh:
        return Parent(Child(80))
    return parent

parent = Parent(Child(20))
alias = choose(parent, False)
fresh = choose(parent, True)
print(alias is parent)
print(fresh is parent)
print(fresh.child.value)
""",
    "return_on_assignment_target": """
def redirect(source: Parent, target: Parent, replacement: Child) -> Parent:
    source.child = replacement
    return target

source = Parent(Child(15))
target = Parent(Child(30))
original = source.child
redirect(source, target, Child(90)).child = source.child
print(target.child is original)
print(target.child.value)
print(source.child.value)
""",
    "error_before_parent_return": """
def fail(value: int, divisor: int) -> Parent:
    parent = Parent(Child(value))
    print(parent.child.value // divisor)
    return parent

parent = fail(21, 0)
print(parent.child.value)
""",
    "caller_error_after_child_return": """
def create_child() -> Child:
    return Parent(Child(41)).child

def fail(child: Child, divisor: int) -> int:
    return child.value // divisor

saved = create_child()
print(fail(saved, 0))
another = Child(99)
""",
    "caller_allocation_after_child_return": """
def create_child() -> Child:
    return Parent(Child(51)).child

saved = create_child()
another = Child(90)
print(saved.value + another.value)
""",
}.items()}

PROGRAMS["maximum_local_cleanup_depth"] = deep_records(32) + "\n" + "\n".join(
    ["level0 = Child(57)"]
    + [f"level{i} = Level{i}(level{i - 1})" for i in range(1, 33)]
    + ["print(level32" + ".below" * 32 + ".value)", ""]
)
PROGRAMS["deep_cleanup_chain"] = deep_records(32) + "\n" + "\n".join(
    ["level0 = Child(57)"]
    + [f"level{i} = Level{i}(level{i - 1})" for i in range(1, 33)]
    + ["print(57)", ""]
)
PROGRAMS["wide_shared_fields"] = CLASSES + "\nclass Wide:\n" + "".join(
    f"    field{i}: Child\n" for i in range(24)
) + "\n    def __init__(self, child: Child) -> None:\n" + "".join(
    f"        self.field{i} = child\n" for i in range(24)
) + "\nwide = Wide(Child(5))\nprint(64)\n"

PROGRAMS.update({
    "stack_repeated_records": CLASSES + """
total = 0
for i in range(5):
    child = Child(i)
    current = Parent(child)
    total = total + current.child.value
print(total)
""",
    "prior_parent_keeps_distinct_child": CLASSES + """
previous = Parent(Child(100))
for i in range(5):
    current = Parent(Child(i))
    print(current.child is previous.child)
    print(previous.child.value)
    previous = current
print(previous.child.value)
""",
    "repeated_field_read": CLASSES + "\nparent = Parent(Child(1))\nfor i in range(2):\n    print(parent.child.value)\n",
    "repeated_composite_construction": CLASSES + "\nfor i in range(2):\n    parent = Parent(Child(i))\n    print(parent.child.value)\n",
    "repeated_owned_field_result": CLASSES + """
def take(parent: Parent) -> Child:
    return parent.child

parent = Parent(Child(1))
for i in range(2):
    print(take(parent).value)
""",
})

REJECTS = {
    "cleanup_depth_limit": deep_records(33) + "\nprint(1)\n",
}

ERRORS = {
    name: f"{PROGRAMS[name].splitlines().index(statement) + 1}: ZeroDivisionError"
    for name, statement in (
        ("initialize_then_error", "    return parent.child.value // divisor"),
        ("error_before_parent_return", "    print(parent.child.value // divisor)"),
        ("caller_error_after_child_return", "    return child.value // divisor"),
    )
}

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "reference":
        oracle = reference(sys.executable, PROGRAMS)
        assert oracle["python"] == "Python 3.14.8", oracle["python"]
        Path(sys.argv[2]).write_text(json.dumps(oracle, indent=2) + "\n", encoding="utf-8")
    else:
        main(PROGRAMS, REJECTS, ERRORS, kinds=())
        evidence = json.loads((Path(sys.argv[2]) / "contracts.json").read_bytes())
        assert evidence["python"] == "Python 3.14.8"
        assert len(evidence["diagnostics"]) == len(REJECTS)
        assert all("E1710 RecordFieldLifetimePending" in row["stderr"] for row in evidence["diagnostics"])
        for level in ("O0", "O2"):
            folder = Path(sys.argv[2])
            small = json.loads((folder / f"field_identity-{level}.json").read_bytes())
            mixed = json.loads((folder / f"two_fields_one_child-{level}.json").read_bytes())
            assert small["record_layouts"][1] == {"alignment": 8, "field_offsets": [0], "size": 8}
            assert mixed["record_layouts"][3] == {"alignment": 8, "field_offsets": [0, 8, 16], "size": 24}
            assert "{ i64, ptr, ptr }" in (folder / f"two_fields_one_child-{level}.ll").read_text()
