"""Build the V171 B01-B13 workload and control ELFs from frozen sources."""

from hashlib import file_digest
import json
import re
import shutil
from pathlib import Path
import subprocess
import sys
from textwrap import dedent, indent

from benchmark import run, save

CLASSES = """\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
"""

# Input is the number of iterations, parents, or table batches, as applicable.
SIZES = (5000000, 8000000, 4000000, 4000000, 1200000, 4000000, 4000000,
         4000000, 1000000, 1000000, 50000, 50000, 3000000)

BODIES = {
    "B01": """
        total = 0
        for i in range(n):
            child = Child(i % 1024)
            parent = Parent(child)
            total = total + parent.child.value + parent.child.value
        return total
    """,
    "B02": """
        left = Child(n % 1051)
        right = Child(n % 1031 + 1)
        a = Parent(left)
        b = Parent(right)
        total = 0
        for i in range(n):
            if i % 3 == 0:
                item = a.child
            else:
                item = b.child
            if item is left:
                total = total + item.value
            else:
                total = total + item.value + 1
        return total
    """,
    "B03": """
        total = 0
        for i in range(n):
            parent = Parent(Child(i % 1024))
            total = total + owned_value(parent)
        return total
    """,
    "B04": """
        total = 0
        child = Child(0)
        for i in range(n):
            left = Parent(child)
            right = Parent(child)
            left.child.value = i % 1024
            if left.child is right.child:
                total = total + right.child.value
        return total
    """,
    "B05": """
        parents: list[Parent] = []
        for i in range(n):
            child = Child(i % 1024)
            parents.append(Parent(child))
            parents.append(Parent(child))
        total = 0
        for parent in parents:
            total = total + parent.child.value
        return total
    """,
    "B06": """
        first = Child(10)
        second = Child(20)
        parent = Parent(first)
        total = 0
        for i in range(n):
            parent.child = parent.child
            saved = parent.child
            parent.child = second
            parent.child.value = i % 1024
            replace_with(parent, first).child = saved
            total = total + saved.value + parent.child.value + second.value
        return total
    """,
    "B07": """
        total = 0
        for i in range(n):
            parent = create(i % 1024)
            alias = identity(parent)
            child = own_child(alias)
            if alias is parent:
                total = total + child.value
        return total
    """,
    "B08": """
        total = 0
        for i in range(n):
            child = detach(i % 1024)
            total = total + child.value
        return total
    """,
    "B09": """
        total = 0
        for i in range(n):
            child = Child(i % 1024)
            parent = Parent(child)
            values: list[Child] = [child]
            numeric: dict[int, Child] = {1: child}
            text: dict[str, Child] = {"child": child}
            parent.child.value = child.value + 1
            if values[0] is numeric[1] and text["child"] is parent.child:
                total = total + values[0].value + numeric[1].value + text["child"].value
        return total
    """,
    "B10": """
        values: list[Parent] = []
        for i in range(n):
            values.append(Parent(Child(i % 1024)))
        total = 0
        for i in range(n):
            if i % 4 == 0:
                values[i] = Parent(Child(i % 1024 + 1))
            total = total + values[i].child.value
        for i in range(n // 2):
            total = total + values.pop().child.value
        return total
    """,
    "B13": """
        total = 0
        for i in range(n):
            child = Child(i % 1024)
            parent = Wide(child)
            root = Root(parent, parent)
            if root.left.first is root.right.fourth:
                total = total + root.right.second.value
        return total
    """,
}

TABLE = """
    total = 0
    for i in range(n):
        table: dict[KEYTYPE, Parent] = {}
        for j in range(72):
            table[KEY(j)] = Parent(Child((i + j) % 1024))
        for j in range(64):
            del table[KEY(j)]
        for j in range(8):
            table[KEY(64 + j)] = Parent(Child((i + j + 1) % 1024))
        for j in range(64):
            table[KEY(72 + j)] = Parent(Child((i + j + 2) % 1024))
        for key in table:
            total = total + table[key].child.value
    return total
"""

HELPERS = {
    "B03": '''def owned_value(parent: Parent) -> int:
    return parent.child.value
''',
    "B06": '''def replace_with(parent: Parent, child: Child) -> Parent:
    parent.child = child
    return parent
''',
    "B07": '''def create(value: int) -> Parent:
    return Parent(Child(value))

def identity(parent: Parent) -> Parent:
    return parent

def own_child(parent: Parent) -> Child:
    return parent.child
''',
    "B08": '''def detach(value: int) -> Child:
    parent = Parent(Child(value))
    result = parent.child
    parent = Parent(Child(value + 1))
    return result
''',
    "B13": '''class Wide:
    first: Child
    second: Child
    third: Child
    fourth: Child
    def __init__(self, child: Child) -> None:
        self.first = child
        self.second = child
        self.third = child
        self.fourth = child

class Root:
    left: Wide
    right: Wide
    def __init__(self, left: Wide, right: Wide) -> None:
        self.left = left
        self.right = right
''',
}


def source(case):
    before = ""
    body = dedent(BODIES[case]) if case in BODIES else dedent(TABLE)
    if case == "B11":
        body = body.replace("KEYTYPE", "int").replace("KEY(", "(")
    if case == "B12":
        before = '    keys: list[str] = [' + ", ".join(f'"k{i:03d}"' for i in range(136)) + "]\n"
        body = re.sub(r"KEY\(([^)]+)\)", r"keys[\1]", body.replace("KEYTYPE", "str"))
    return (CLASSES + "\n" + HELPERS.get(case, "") + "\ndef kernel(n: int) -> int:\n"
            + before + indent(body, "    ") + "\nprint(kernel(int(input())))\n")


def sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def checked(args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def native_build(compiler, output):
    rows = {}
    for index, size in enumerate(SIZES, 1):
        case = f"B{index:02d}"
        folder = output / case
        folder.mkdir(parents=True, exist_ok=True)
        py = folder / "source.py"
        py.write_text(source(case), encoding="utf-8")
        out = folder / "native"
        stderr = folder / "native-build.stderr"
        with stderr.open("wb") as log:
            proc = subprocess.run([compiler, "build", py, "-O2", "-o", out],
                                  stdout=subprocess.DEVNULL, stderr=log)
        rows[case] = dict(input=size, source_sha256=sha(py), status=proc.returncode)
        if proc.returncode == 0:
            rows[case]["elfs"] = {"native": sha(out)}
            results = [run([out], count) for count in (0, 3, 37)]
            assert all(result["status"] == 0 for result in results), (case, results)
            rows[case]["smoke"] = [r["output"] for r in results]
        print(case, "built" if proc.returncode == 0 else stderr.read_text().strip(), flush=True)
    save(output / "native-build.json", {"compiler_sha256": sha(compiler), "cases": rows})


def controls(compiler, output):
    root = Path(__file__).resolve().parents[2]
    manifest = json.loads((output / "native-build.json").read_bytes())
    assert manifest["compiler_sha256"] == sha(compiler)
    assert all(spec["status"] == 0 for spec in manifest["cases"].values())
    dep = output / "cargo"
    (dep / "src").mkdir(parents=True, exist_ok=True)
    dep.joinpath("src/main.rs").write_text(
        "fn main() { std::hint::black_box(indexmap::IndexMap::<u64, u64>::new()); }\n")
    original_dep = root / "target/native-v170/stabilization/r5/suite/cargo"
    for file in ("Cargo.toml", "Cargo.lock"):
        shutil.copyfile(original_dep / file, dep / file)
    messages = checked(["cargo", "build", "--offline", "--locked", "--release",
                        "--manifest-path", dep / "Cargo.toml", "--target-dir", dep / "target",
                        "--message-format=json"], stdout=subprocess.PIPE).stdout
    dep.joinpath("artifacts.jsonl").write_bytes(messages)
    libraries = {Path(path) for line in messages.splitlines() for path in json.loads(line).get("filenames", ())
                 if path.endswith(".rlib")}
    [indexmap] = [path for path in libraries if path.name.startswith("libindexmap-")]
    deps = [f"-Ldependency={path}" for path in sorted({path.parent for path in libraries})]
    storage = root / "native/src/backend"
    objects = []
    for unit, flags in {
        "list": [],
        "dict": ["-DPYR_DICT_RECORD_VALUES", "-DPYR_DICT_COMPOUND_VALUES"],
        "strdict": ["-DPYR_STRDICT_RECORD_VALUES", "-DPYR_STRDICT_NO_STATIC_HASH"],
    }.items():
        dest = output / f"{unit}-control.o"
        checked(["cc", "-O2", "-fPIC", "-ffunction-sections", *flags, "-c",
                 storage / f"{unit}_support.c", "-o", dest])
        objects.append(dest)

    rust = Path(__file__).with_name("record_field_release_control.rs")
    template = rust.read_text()
    for case, row in manifest["cases"].items():
        folder = output / case
        control = folder / "control.rs"
        keys = ["k%03d" % i for i in range(136)]
        control.write_text(template + "\nstatic KEYS: [&str; 136] = " + json.dumps(keys) + ";\n")
        row["control_sha256"] = sha(control)
        mir = (folder / "native.mir").read_text()
        stack = bool(re.search(r"stack_field_places:\s*\{\s*PlaceId", mir))
        row["native_stack_records"] = stack
        assert not stack or case in {"B01", "B03", "B04", "B09", "B13"}, case
        for arm in ("practical", "same_c_storage"):
            arm_control = control
            flags = (["--cfg=matched", *(f"-Clink-arg={obj}" for obj in objects)]
                     if arm == "same_c_storage" else [f"--extern=indexmap={indexmap}", *deps])
            if stack and arm == "same_c_storage":
                if case == "B09":
                    arm_control = folder / "stack-collection-control.rs"
                    shutil.copyfile(rust.with_name("record_field_stack_collection_control.rs"), arm_control)
                    row["matched_control_sha256"] = sha(arm_control)
                else:
                    flags.append("--cfg=stack_fields")
            dest = folder / arm
            checked(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
                     "-Ctarget-cpu=x86-64", "-Awarnings", f"--cfg={case.lower()}", *flags,
                     "--emit", f"link={dest},llvm-ir={dest}.ll", arm_control], cwd=folder)
            row["elfs"][arm] = sha(dest)
        for count in (0, 3, 37, row["input"]):
            outputs = {arm: run([folder / arm], count) for arm in row["elfs"]}
            assert all(item["status"] == 0 for item in outputs.values()), (case, outputs)
            assert len({item["output"] for item in outputs.values()}) == 1, (case, outputs)
            row.setdefault("output_by_input", {})[count] = outputs["native"]["output"]
        print(case, "all three outputs match", flush=True)
    manifest.update(control_sha256=sha(rust), runner_sha256=sha(Path(__file__)),
                    rustc=checked(["rustc", "-vV"], stdout=subprocess.PIPE, text=True).stdout)
    save(output / "built.json", manifest)


if __name__ == "__main__":
    compiler, output = (Path(part).resolve() for part in sys.argv[1:3])
    (controls if sys.argv[3:] == ["controls"] else native_build)(compiler, output)
