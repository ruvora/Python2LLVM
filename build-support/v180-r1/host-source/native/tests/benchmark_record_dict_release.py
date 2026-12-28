"""Build V170's 28 workload triples, then measure from a frozen protocol."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from statistics import median
from textwrap import indent

from benchmark import rss_probe, run, save, summarize
from benchmark_record_dict_ownership import sha
from benchmark_strdict import ALPHABET, PY_HELPER
from confirm_v169_r12 import condition, phase
from measure_v168_missing import DRIVER, WRAPPER
from record_list_contracts import RECORD


TABLE = {
    "fixed": (100_000_000, "",
        """a = Record(13)
b = Record(19)
total = 0
for i in range(n):
    d: dict[$K, Record] = {$A: a, $B: b}
    d[$A].value = i % 31
    total += d[$A].value + d[$B].value
return total""",
        """let a = Record::new(13);
let b = Record::new(19);
let mut total = 0;
for i in 0..n {
    // The Python projection proves both non-escaping keys and emits the same
    // two record-pointer slots. Neither control builds a dynamic map here.
    let slots = [&a, &b];
    slots[0].set(i % 31);
    total += slots[0].get() + slots[1].get();
}
total"""),
    "external": (5_000_000, "",
        """a = Record(13)
b = Record(19)
d: dict[$K, Record] = {$A: a, $B: b}
total = 0
for i in range(n):
    k = $A
    if i % 2 == 1:
        k = $B
    total += d[k].value
return total""",
        """let a = Record::new(13);
let b = Record::new(19);
let mut d = Table::new();
d.put($A, &a);
d.put($B, &b);
let mut total = 0;
for i in 0..n { total += d.get(if i % 2 == 0 { $QA } else { $QB }).get(); }
total"""),
    "unique": (160_000, "",
        """d: dict[$K, Record] = {}
for i in range(n):
    d[$KEY] = Record(i % 31)
total = 0
for k in d:
    total += d[k].value
return total""",
        """let mut d = Table::new();
for i in 0..n { d.put(key(i), Owned::new(Record::new(i % 31))); }
d.sum()"""),
    "repeated-share": (160_000, """def put(d: dict[$K, Record], k: $K, r: Record) -> None:
    d[k] = r
""",
        """a = Record(13)
d: dict[$K, Record] = {}
for i in range(n):
    put(d, $KEY, a)
return len(d) + a.value""",
        """let a = Shared::new(Record::new(13));
let mut d = Table::new();
for i in 0..n { d.put(key(i), a.clone()); }
d.len() + a.get()"""),
    "distinct-share": (150_000, "",
        """a: dict[$K, Record] = {}
b: dict[$K, Record] = {}
for i in range(n):
    r = Record(i % 17)
    k = $KEY
    a[k] = r
    b[k] = r
return len(a) + len(b)""",
        """let mut a = Table::new();
let mut b = Table::new();
for i in 0..n {
    let r = Shared::new(Record::new(i % 17));
    let k = key(i);
    a.put(k.clone(), r.clone());
    b.put(k, r);
}
a.len() + b.len()"""),
    "sequential": (3_000_000, "", None, None),
    "random": (3_000_000, "", None, None),
    "replace": (2_000_000, "",
        """a = Record(13)
b = Record(19)
d: dict[$K, Record] = {$A: a, $B: b}
total = 0
for i in range(n):
    d[$B] = d[$B]
    if i % 2 == 0:
        d[$A] = a
    else:
        d[$A] = b
    d[$A].value = (d[$A].value + total % 13 + i % 7) % 91
    total += d[$A].value
return total""",
        """let a = Record::new(13);
let b = Record::new(19);
let mut d = Table::new();
d.put($A, &a);
d.put($B, &b);
let mut total = 0;
for i in 0..n {
    // The independently established 'b' entry is unmodified by the self assignment.
    d.put($A, if i % 2 == 0 { &a } else { &b });
    let value = d.get($QA);
    value.set((value.get() + total % 13 + i % 7) % 91);
    total += value.get();
}
total"""),
    "alias-iterate": (280_000, "",
        """a = Record(13)
b = Record(19)
d: dict[$K, Record] = {$A: a, $B: a}
for i in range(n):
    for k in d:
        d[k].value += 1
        d[k] = b
return a.value + b.value""",
        """let a = Record::new(13);
let b = Record::new(19);
let mut d = Table::new();
d.put($A, &a);
d.put($B, &a);
for _ in 0..n { d.replace_all(&&b); }
a.get() + b.get()"""),
    "retained-return": (250_000, """def saved(i: int) -> Record:
    d: dict[$K, Record] = {$A: Record(i % 31)}
    old = d[$A]
    del d[$A]
    return old
""",
        """total = 0
for i in range(n):
    total += saved(i).value
return total""",
        """fn saved(i: i64) -> Shared {
    let mut d = Table::new();
    d.put($A, Shared::new(Record::new(i % 31)));
    let old = d.saved($QA);
    d.delete($QA);
    old
}
(0..n).map(|i| saved(i).get()).sum()"""),
    "delete-reinsert": (500_000, "",
        """a = Record(13)
b = Record(19)
d: dict[$K, Record] = {}
keys: list[$K] = []
for i in range(16):
    keys.append($KEY)
    d[keys[i]] = a
for i in range(n):
    k = keys[i % 16]
    del d[k]
    if i % 2 == 0:
        d[k] = a
    else:
        d[k] = b
total = 0
for k in d:
    total = (total * 31 + d[k].value) % 65521
return total""",
        """let a = Record::new(13);
let b = Record::new(19);
let mut d = Table::new();
let keys: Vec<_> = (0..16).map(key).collect();
for k in &keys { d.put(k.clone(), &a); }
for i in 0..n {
    let k = &keys[i as usize % 16];
    d.delete(query(k));
    d.put(k.clone(), if i % 2 == 0 { &a } else { &b });
}
d.ordered_sum()"""),
    "growth-compact": (180_000, "",
        """d: dict[$K, Record] = {}
for i in range(n):
    d[$KEY] = Record(i % 17)
for j in range(n // 2 + n // 4):
    i = n - j - 1
    del d[$KEY]
for j in range(n // 2):
    i = n + j
    d[$KEY] = Record(i % 23)
return len(d)""",
        """let mut d = Table::new();
for i in 0..n { d.put(key(i), Owned::new(Record::new(i % 17))); }
for j in 0..(n / 2 + n / 4) { d.delete(query(&key(n - j - 1))); }
for j in 0..n / 2 { let i = n + j; d.put(key(i), Owned::new(Record::new(i % 23))); }
d.len()"""),
    "concurrent-tables": (120_000, "",
        """a: dict[$K, Record] = {}
b: dict[$K, Record] = {}
items: list[Record] = []
for i in range(n):
    r = Record(i % 31)
    k = $KEY
    a[k] = r
    b[k] = r
    items.append(r)
return len(a) + len(b) + len(items)""",
        """let mut a = Table::new();
let mut b = Table::new();
let mut items = holders();
for i in 0..n {
    let r = Shared::new(Record::new(i % 31));
    let k = key(i);
    a.put(k.clone(), r.clone());
    b.put(k, r.clone());
    push(&mut items, &r);
}
a.len() + b.len() + holder_len(&items)"""),
    "missing": (220_000, "", None, None),
}

SEQUENCE = """d: dict[$K, Record] = {}
keys: list[$K] = []
for i in range(1024):
    keys.append($KEY)
    d[keys[i]] = Record(i % 31)
total = 0
state = 17
for i in range(n):
    $STEP
    total += d[keys[$INDEX]].value
return total"""
RUST_SEQUENCE = """let mut d = Table::new();
let keys: Vec<Key> = (0..1024).map(key).collect();
for (i, k) in keys.iter().enumerate() { d.put(k.clone(), Owned::new(Record::new(i as i64 % 31))); }
let mut total = 0;
let mut state = 17i64;
for i in 0..n {
    $STEP
    total += d.get(query(&keys[($INDEX) as usize])).get();
}
total"""


def render(name, key_type, entry):
    _, helpers, python, rust = entry
    is_str = key_type == "str"
    a, b, c, d = (("present", "second", "absent", "absent-second") if is_str else (11, 9223372036854775807, -19, -37))
    if name in ("sequential", "random"):
        step = "state = (state * 48271) % 2147483647" if name == "random" else "pass"
        index = "state % 1024" if name == "random" else "i % 1024"
        python = SEQUENCE.replace("$STEP", step).replace("$INDEX", index)
        rust = RUST_SEQUENCE.replace("$STEP", (step + ";") if name == "random" else "").replace("$INDEX", index)
        if is_str and name == "random":
            python = python.replace("keys.append($KEY)", 'keys.append("é" + $KEY)')
            rust = rust.replace(".map(key)", '.map(|i| format!("é{}", key(i)).into())')

    def convert(source, practical=False):
        for tag, value in (("A", a), ("B", b), ("C", c), ("D", d)):
            raw = json.dumps(value)
            expression = f"std::borrow::Cow::Borrowed({raw})" if practical and is_str else raw
            source = re.sub(rf"\${tag}\b", lambda _: expression, source)
            if practical:
                source = re.sub(rf"\$Q{tag}\b", lambda _: raw if is_str else f"&{raw}", source)
        return re.sub(r"\$K\b", key_type, source).replace("$KEY", "letters(i)" if is_str else "i - 10")

    intro = RECORD + ("\n" + PY_HELPER if is_str else "\n")
    if name == "missing":
        native = intro + convert("""\ndef missing(flag: bool) -> int:
    r = Record(13)
    table: dict[$K, Record] = {$A: r}
    k = $C
    if flag:
        k = $D
    return table[k].value

print(missing(True))
""")
        line = next(i for i, text in enumerate(native.splitlines(), 1) if "return table[k].value" in text)
        checksum = "payload.len() as i64 + i64::from(*payload.as_bytes().last().unwrap())" if is_str else "payload.abs()"
        rust = convert(f"""fn missing(flag: bool) -> i64 {{
    let r = Record::new(13);
    let mut table = Table::new();
    table.put($A, &r);
    let payload = table.missing(if flag {{ $QD }} else {{ $QC }}).unwrap_err();
    {line} + {checksum}
}}
(0..n).map(|i| missing(i % 2 == 1)).sum()""", True)
        return native, rust
    return (intro + "\n" + convert(helpers) + "\ndef kernel(n: int) -> int:\n" +
            indent(convert(python), "    ") + "\nprint(kernel(int(input())))\n",
            convert(rust, True))


def checked(*args, **options):
    return subprocess.run(args, text=True, check=True, **options)


def missing_elf(directory, app, key_type):
    raw = Path(f"{app}.ll").read_text()
    [kernel] = re.findall(r"define internal \{ i64, i32, i32 \} @(\w+_missing)\(i1\b", raw)
    wrapper = WRAPPER
    if key_type == "int":
        wrapper = """define i64 @bench_missing(i64 %i) {
  %flag = trunc i64 %i to i1
  %slot = alloca i64, align 8
  %call = call { i64, i32, i32 } @KERNEL(i1 %flag, ptr %slot)
  %status = extractvalue { i64, i32, i32 } %call, 1
  %match = icmp eq i32 %status, 12
  br i1 %match, label %ok, label %bad
ok:
  %line = extractvalue { i64, i32, i32 } %call, 2
  %line64 = zext i32 %line to i64
  %key = load i64, ptr %slot
  %absolute = sub i64 0, %key
  %checksum = add i64 %line64, %absolute
  ret i64 %checksum
bad:
  ret i64 0
}
"""
    diagnostic = subprocess.run([app], text=True, capture_output=True)
    assert diagnostic.returncode == 1 and "KeyError:" in diagnostic.stderr
    (directory / "diagnostic.txt").write_text(diagnostic.stderr)
    ir = directory / "error.ll"
    ir.write_text(raw.replace("define i32 @main()", "define internal i32 @main()") + wrapper.replace("KERNEL", kernel))
    driver = directory / "driver.c"
    driver.write_text(DRIVER + "\nint main(void) { return bench_run(); }\n")
    obj = directory / "error.o"
    output = directory / "native"
    checked("opt-19", "-passes=default<O2>", ir, "-o", directory / "error.bc")
    checked("llc-19", "-filetype=obj", "-relocation-model=pic", directory / "error.bc", "-o", obj)
    checked("cc", "-O2", "-Wl,--gc-sections", driver, obj, *sorted(directory.glob("diagnostic.*.o")), "-o", output)


def compile_storage(output, root, key_type):
    flags = ["-O2", "-fPIC", "-ffunction-sections", "-c"]
    c = root / "native/src/backend"
    variant, unit = ("PYR_STRDICT_RECORD_VALUES", "strdict") if key_type == "str" else ("PYR_DICT_RECORD_VALUES", "dict")
    objects = []
    for name, extras in ((unit, [f"-D{variant}"]), ("list", []), ("record_list", [])):
        obj = output / f"{key_type}-{name}.o"
        checked("cc", *flags, *extras, c / f"{name}_support.c", "-o", obj)
        objects.append(obj)
    return objects


def build(root, output, compiler, probe):
    output = output.resolve()
    compiler = compiler.resolve()
    output.mkdir()
    dep = output / "cargo"
    (dep / "src").mkdir(parents=True)
    (dep / "src/main.rs").write_text(
        "fn main() { std::hint::black_box(indexmap::IndexMap::<u64, u64>::new()); }\n")
    (dep / "Cargo.toml").write_text("""[package]
name = "reference-dict-control"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
indexmap = "=2.15.0"
[profile.release]
opt-level = 2
overflow-checks = true
""")
    shutil.copyfile(root / "target/native-v168/final-stabilization/release-review/core/control/Cargo.lock", dep / "Cargo.lock")
    messages = checked("cargo", "build", "--offline", "--locked", "--release",
                       "--manifest-path", dep / "Cargo.toml", "--target-dir", dep / "target",
                       "--message-format=json", stdout=subprocess.PIPE).stdout
    (dep / "artifacts.jsonl").write_text(messages)
    libraries = {Path(name) for line in messages.splitlines() for name in json.loads(line).get("filenames", ())
                 if name.endswith(".rlib")}
    [indexmap] = [path for path in libraries if path.name.startswith("libindexmap-")]
    search_paths = [f"-Ldependency={path}" for path in sorted({library.parent for library in libraries})]
    control = root / "native/tests/record_dict_control.rs"
    protocol = {"compiler_sha256": sha(compiler), "rss_probe_sha256": sha(probe),
                "control_sha256": sha(control), "runner_sha256": sha(Path(__file__)),
                "cases": {}}
    for key_type in ("int", "str"):
        objects = compile_storage(output, root, key_type)
        for name, entry in TABLE.items():
            label = f"{key_type}-{name}"
            directory = output / label
            directory.mkdir()
            py, rust = render(name, key_type, entry)
            source = directory / "source.py"
            source.write_text(py)
            code = directory / "control.rs"
            code.write_text(control.read_text() + f"\nconst ALPHABET: &str = {json.dumps(ALPHABET)};\n"
                            + "\nfn workload(n: i64) -> i64 {\n" + rust + "\n}\n")
            original = directory / ("diagnostic" if name == "missing" else "native")
            checked(compiler, "build", source, "-O2", "-o", original,
                    env={**os.environ, "PATH": "/usr/bin:/bin"}, stdout=subprocess.DEVNULL)
            if name == "missing":
                missing_elf(directory, original, key_type)
            for arm in ("practical", "same_c_storage"):
                flags = ["--cfg=key_str"] if key_type == "str" else []
                flags += (["--cfg=matched", *(f"-Clink-arg={obj}" for obj in objects)] if arm == "same_c_storage"
                          else [f"--extern=indexmap={indexmap}", *search_paths])
                checked("rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
                        "-Ctarget-cpu=x86-64", "-Awarnings", *flags,
                        "--emit", f"link={directory / arm},llvm-ir={directory / (arm + '.ll')}", code,
                        cwd=directory)
            arms = ("native", "practical", "same_c_storage")
            for trial in (0, 37, entry[0]):
                results = {arm: run([directory / arm], trial) for arm in arms}
                assert all(row["status"] == 0 for row in results.values()), (label, results)
                assert len({row["output"] for row in results.values()}) == 1, (label, results)
            protocol["cases"][label] = {"input": entry[0], "source_sha256": sha(source),
                                        "control_sha256": sha(code),
                                        "elfs": {arm: sha(directory / arm) for arm in arms}}
            save(output / "built.json", protocol)
            print(label, "smoke matched", flush=True)
    assert len(protocol["cases"]) == 28


def measure(output, probe, cpu):
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max", "requires an unthrottled measurement container"
    built = json.loads((output / "built.json").read_bytes())
    assert sha(probe) == built["rss_probe_sha256"] and sha(Path(__file__)) == built["runner_sha256"]
    protocol = {**built, "cpu": cpu, "pairs_per_phase": 30, "rss_pairs": 15,
                "floor_ns_per_arm": 1_000_000_000, "target_ns_per_arm": 1_400_000_000}
    target = protocol["target_ns_per_arm"]
    for name, spec in protocol["cases"].items():
        folder = output / name
        calibration = {}
        for arm in spec["elfs"]:
            assert sha(folder / arm) == spec["elfs"][arm]
            calibration[arm] = [run([folder / arm], spec["input"])["cpu_ns"] - run([folder / arm], 0)["cpu_ns"]
                                for _ in range(3)]
        shortest = min(median(times) for times in calibration.values())
        assert shortest > 100_000
        spec["groups"] = max(12, math.ceil(target / shortest / 12) * 12)
        spec["calibration_ns"] = calibration
    save(output / "protocol.json", protocol)
    results = {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for name, spec in protocol["cases"].items():
        folder = output / name
        with tempfile.TemporaryDirectory(dir="/measure") as scratch:
            paths = {arm: Path(scratch) / arm for arm in spec["elfs"]}
            for arm, path in paths.items():
                shutil.copy2(folder / arm, path)
                assert sha(path) == spec["elfs"][arm]
            row = phase(paths, spec, protocol, folder / "cpu.jsonl", "pop")
            peaks = []
            arms = tuple(paths)
            for pair in range(protocol["rss_pairs"]):
                order = arms[pair % 3:] + arms[:pair % 3]
                if pair % 2:
                    order = order[::-1]
                values = {arm: rss_probe(probe, [paths[arm]], spec["input"], timeout=120) for arm in order}
                assert len({item["output"] for item in values.values()}) == 1
                peaks.append(values)
            save(folder / "rss.json", peaks)
            row["rss_sha256"] = sha(folder / "rss.json")
            row["rss"] = {arm: summarize([trial["native"]["peak_rss_kib"] / trial[arm]["peak_rss_kib"]
                                          for trial in peaks], 1.20, False)
                          for arm in arms if arm != "native"}
            assert all(sha(paths[arm]) == digest for arm, digest in spec["elfs"].items())
        results["cases"][name] = row
        save(output / "results.json", results)
        print(name, row["cpu"], row["rss"], flush=True)


def screen(output, probe, cpu):
    os.sched_setaffinity(0, {cpu})
    assert condition(cpu)["cpu_max"].split()[0] == "max"
    built = json.loads((output / "built.json").read_bytes())
    assert sha(probe) == built["rss_probe_sha256"] and sha(Path(__file__)) == built["runner_sha256"]
    screen_dir = output / "exploratory"
    screen_dir.mkdir()
    report = {"classification": "exploratory", "pairs": 5, "cpu": cpu,
              "built_sha256": sha(output / "built.json"), "before": condition(cpu), "cases": {}}
    for name, spec in built["cases"].items():
        folder = output / name
        apps = {arm: folder / arm for arm in spec["elfs"]}
        for arm, app in apps.items():
            assert sha(app) == spec["elfs"][arm]
        runs = []
        arms = tuple(apps)
        count = spec["input"]
        for pair in range(report["pairs"]):
            order = arms[pair % 3:] + arms[:pair % 3]
            if pair % 2:
                order = order[::-1]
            inputs = (0, count) if pair % 2 == 0 else (count, 0)
            usage = {arm: {n: run([apps[arm]], n) for n in inputs} for arm in order}
            rss = {arm: rss_probe(probe, [apps[arm]], count, timeout=120) for arm in order}
            for n in inputs:
                assert all(row[n]["status"] == 0 for row in usage.values()), (name, usage)
                assert len({row[n]["output"] for row in usage.values()}) == 1, (name, usage)
            assert len({row["output"] for row in rss.values()}) == 1, (name, rss)
            runs.append({"order": order, "inputs": inputs, "cpu": usage, "rss": rss})
        raw = screen_dir / f"{name}.json"
        save(raw, runs)
        net = [{arm: trial["cpu"][arm][count]["cpu_ns"] - trial["cpu"][arm][0]["cpu_ns"]
                for arm in arms} for trial in runs]
        row = {"raw_sha256": sha(raw),
               "median_net_cpu_ns": {arm: median(trial[arm] for trial in net) for arm in arms},
               "median_peak_rss_kib": {arm: median(trial["rss"][arm]["peak_rss_kib"] for trial in runs)
                                       for arm in arms}}
        for comparator in ("practical", "same_c_storage"):
            row[comparator] = {
                "median_cpu_efficiency": median(trial[comparator] / trial["native"] for trial in net)
                if all(trial["native"] > 0 for trial in net) else None,
                "median_rss_ratio": median(trial["rss"]["native"]["peak_rss_kib"] /
                                           trial["rss"][comparator]["peak_rss_kib"] for trial in runs),
            }
        report["cases"][name] = row
        save(screen_dir / "results.json", report)
        print(name, row["practical"], row["same_c_storage"], flush=True)
    report["after"] = condition(cpu)
    save(screen_dir / "results.json", report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("build", "measure", "screen"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--cpu", type=int)
    args = parser.parse_args()
    root = Path.cwd()
    probe = root / "target/native-v160/stabilized-bench/peak-rss"
    if args.stage == "build":
        assert args.compiler
        build(root, args.output, args.compiler, probe)
    elif args.stage == "measure":
        assert args.cpu is not None
        measure(args.output, probe, args.cpu)
    else:
        assert args.cpu is not None
        screen(args.output, probe, args.cpu)


if __name__ == "__main__":
    main()
