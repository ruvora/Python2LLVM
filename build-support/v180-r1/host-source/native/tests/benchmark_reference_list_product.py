"""Paired V167 product checks using the archived controls and practical Rust."""

import argparse
import hashlib
import json
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
from textwrap import dedent, indent

from benchmark import cpu_pin, rss_probe, run, save, summarize


CASES = {
    "sequence-random": (32_000_000, "", """
        items: list[str] = ["one", "four", "한😀", "other"]
        result = 0
        row = 0
        for i in range(n):
            row = (row * 17 + len(items[i % 4])) % 4096
            result += len(items[row % 4])
        return result
    """, """
        let items = vec!["one", "four", "한😀", "other"];
        let mut result = 0i64;
        let mut row = 0usize;
        for i in 0..n as usize {
            row = (row * 17 + items[i % 4].chars().count()) % 4096;
            result += items[row % 4].chars().count() as i64;
        }
        result
    """),
    "replace-self": (16_000_000, "", """
        items: list[str] = ["one", "four", "other"]
        result = 0
        for i in range(n):
            j = i % 3
            items[j] = items[j]
            items[(j + 1) % 3] = items[j]
            if i % 11 == 0:
                items[j] = "one"
            result += len(items[j])
        return result
    """, """
        let mut items = vec!["one", "four", "other"];
        let mut result = 0;
        for i in 0..n as usize {
            let j = i % 3;
            items[j] = items[j];
            items[(j + 1) % 3] = items[j];
            if i % 11 == 0 { items[j] = "one"; }
            result += items[j].len() as i64;
        }
        result
    """),
    "pop-middle-tail": (4_000_000, """
        def pop_pair(flag: bool) -> int:
            chosen = "one"
            if flag:
                chosen = "other"
            items: list[str] = ["head", chosen, "tail"]
            first = items.pop(-2)
            return len(first) + len(items.pop())
    """, """
        result = 0
        for i in range(n):
            result += pop_pair(i % 2 == 0)
        return result
    """, """
        let mut result = 0;
        for i in 0..n {
            let selected = if i % 2 == 0 { "other" } else { "one" };
            let mut items = vec!["head", selected, "tail"];
            let first = items.remove(items.len() - 2);
            result += (first.len() + items.pop().unwrap().len()) as i64;
        }
        result
    """),
    "slice-isolation": (4_000_000, "", """
        items: list[str] = ["one", "four", "other", "tail"]
        result = 0
        for i in range(n):
            copy = items[1:3]
            copy[0] = "changed"
            if i % 2 == 0:
                items[2] = "original"
            else:
                items[2] = "tail"
            result += len(copy[0]) + len(copy[1]) + len(items[2])
        return result
    """, """
        let mut items = vec!["one", "four", "other", "tail"];
        let mut result = 0;
        for i in 0..n {
            let mut copy = items[1..3].to_vec();
            copy[0] = "changed";
            items[2] = if i % 2 == 0 { "original" } else { "tail" };
            result += (copy[0].len() + copy[1].len() + items[2].len()) as i64;
        }
        result
    """),
    "iteration-mutation": (1_400_000, """
        def step(flag: bool) -> int:
            names: list[str] = ["one", "two", "other"]
            alias = names
            total = 0
            for item in names:
                if len(alias) == 3:
                    alias.append("done")
                    if flag:
                        alias[1] = "changed"
                total += len(item)
            return total
    """, """
        total = 0
        for i in range(n):
            total += step(i % 2 == 0)
        return total
    """, """
        let mut result = 0;
        for i in 0..n {
            let mut items = vec!["one", "two", "other"];
            let mut at = 0;
            while at < items.len() {
                let item = items[at];
                if items.len() == 3 {
                    items.push("done");
                    if i % 2 == 0 { items[1] = "changed"; }
                }
                result += item.len() as i64;
                at += 1;
            }
        }
        result
    """),
    "element-return": (600_000, """
        def take(prefix: str, flag: bool) -> str:
            text = prefix + "!"
            rows: list[str] = [prefix, text]
            if flag:
                return rows.pop()
            return rows.pop(0)
    """, """
        total = 0
        for i in range(n):
            value = take("prefix", i % 2 == 0)
            total += len(value)
        return total
    """, """
        fn take(prefix: &str, flag: bool) -> std::rc::Rc<str> {
            let mut text = String::from(prefix);
            text.push('!');
            let mut rows = vec![std::rc::Rc::<str>::from(prefix), std::rc::Rc::<str>::from(text)];
            if flag { rows.pop().unwrap() } else { rows.remove(0) }
        }
        let mut total = 0;
        for i in 0..n {
            total += take("prefix", i % 2 == 0).len() as i64;
        }
        total
    """),
    "range-shared": (2_000_000, """
        def collect(prefix: str, n: int) -> list[str]:
            root = prefix + "abcdefghijklmnopqrstuvwxyz012345"
            anchor: list[str] = [root]
            result: list[str] = []
            for i in range(n):
                start = i % 24
                result.append(root[start:start + 3])
            if len(anchor) != 1:
                result.append(root)
            return result
    """, """
        slots = collect("head", n)
        total = 0
        for i in range(len(slots)):
            total += len(slots[i])
        return total
    """, """
        let mut text = String::from("head");
        text.push_str("abcdefghijklmnopqrstuvwxyz012345");
        let root = std::rc::Rc::<str>::from(text);
        let anchor = vec![root.clone()];
        let mut items = Vec::new();
        for i in 0..n as usize {
            let start = i % 24;
            items.push((root.clone(), start, start + 3));
        }
        if anchor.len() != 1 { items.push((root.clone(), 0, root.len())); }
        items.iter().map(|(text, start, end)| text[*start..*end].len() as i64).sum()
    """),
    "merged-multiple": (2_000_000, """
        def put(items: list[str], text: str) -> None:
            items.append(text)
        def fill(prefix: str, n: int) -> int:
            root = prefix + "!"
            first: list[str] = []
            second: list[str] = []
            for i in range(n):
                put(first, "static")
                put(second, root)
            total = 0
            for i in range(len(first)):
                total += len(first[i]) + len(second[i])
            return total
    """, """
        return fill("share", n)
    """, """
        let mut text = String::from("share");
        text.push('!');
        let root = std::rc::Rc::<str>::from(text);
        let mut first = Vec::new();
        let mut second = Vec::new();
        for _ in 0..n {
            first.push("static");
            second.push(root.clone());
        }
        first.iter().zip(&second).map(|(a,b)| (a.len()+b.len()) as i64).sum()
    """),
    "sparse-root": (128, """
        def sample(prefix: str) -> list[str]:
            root = prefix
            for i in range(17):
                root = root + root
            return [root[1:4], root[3:8]]
    """, """
        saved: list[str] = []
        for i in range(n):
            slots = sample("01234567")
            saved.append(slots.pop(0))
            saved.append(slots.pop(0))
        total = 0
        for item in saved:
            total += len(item)
        return total
    """, """
        let mut saved = Vec::new();
        for _ in 0..n {
            let mut root = String::from("01234567");
            for _ in 0..17 {
                let mut next = String::with_capacity(root.len() * 2);
                next.push_str(&root);
                next.push_str(&root);
                root = next;
            }
            let mut slots = vec![root[1..4].to_owned(), root[3..8].to_owned()];
            saved.push(slots.remove(0));
            saved.push(slots.remove(0));
        }
        saved.iter().map(|s| s.len() as i64).sum()
    """),
}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def measure(commands, n, probe, samples, previous=None):
    pairs = list(previous["pairs"]) if previous else []
    peaks = list(previous["peaks"]) if previous else []
    for sample in range(len(pairs), len(pairs) + samples):
        order = tuple(commands) if sample % 2 == 0 else tuple(reversed(commands))
        pair = {key: [run(commands[key], count) for count in (0, n)] for key in order}
        for index in (0, 1):
            outcomes = {(rows[index]["status"], rows[index]["output"]) for rows in pair.values()}
            if len(outcomes) != 1 or next(iter(outcomes))[0] != 0:
                raise RuntimeError(pair)
        pairs.append(pair)
        peak = {key: rss_probe(probe, commands[key], n) for key in order}
        assert all(row["output"] == pair[key][1]["output"] for key, row in peak.items())
        peaks.append(peak)
    times = {key: [row[key][1]["cpu_ns"] - row[key][0]["cpu_ns"] for row in pairs]
             for key in commands}
    rss = {key: [row[key]["peak_rss_kib"] for row in peaks] for key in commands}
    cpu = {"verdict": "MEASUREMENT_UNRESOLVED"}
    if min(times["native"] + times["rust"]) >= 20_000_000:
        cpu = summarize([other / native for native, other in zip(times["native"], times["rust"])], .90, True)
    memory = summarize([native / other for native, other in zip(rss["native"], rss["rust"])], 1.20, False)
    return {"cpu": cpu, "rss": memory, "pairs": pairs, "peaks": peaks,
            "cpu_median_ns": {key: median(row) for key, row in times.items()},
            "rss_median_kib": {key: median(row) for key, row in rss.items()}}


def independent(app, reference, out):
    sys.path.insert(0, str(Path(__file__).with_name("experiments")))
    from strdict_independent_calls import DRIVER, RUST_WRAPPER

    driver = out / "driver.c"
    driver.write_text(DRIVER)
    driver_obj = out / "driver.o"
    main = out / "main.c"
    main.write_text("int bench_run(void); int main(void) { return bench_run(); }\n")
    subprocess.run(["cc", "-O2", "-c", driver, "-o", driver_obj], check=True)
    # Export only a thin wrapper from the same input IR. The harness object is
    # compiled separately, so neither side can fold those external calls away.
    ir = Path(f"{app}.ll").read_text()
    [kernel] = re.findall(r"^define internal \{ i64, i32, i32 \} @(\w+_work)\(i64 ", ir, re.M)
    wrapper = f"""
define i32 @bench_kernel(i64 %input, ptr %output) {{
  %result = call {{ i64, i32, i32 }} @{kernel}(i64 %input)
  %value = extractvalue {{ i64, i32, i32 }} %result, 0
  %status = extractvalue {{ i64, i32, i32 }} %result, 1
  store i64 %value, ptr %output, align 8
  ret i32 %status
}}
"""
    native_ir = out / "native.ll"
    native_ir.write_text(ir.replace("define i32 @main()", "define internal i32 @main()") + wrapper)
    opt = out / "native.opt.ll"
    native_obj = out / "native.o"
    subprocess.run(["opt-19", "-S", "-passes=default<O2>", native_ir, "-o", opt], check=True)
    subprocess.run(["llc-19", "-filetype=obj", "-relocation-model=pic", opt, "-o", native_obj], check=True)
    native = out / "native"
    supports = [p for p in app.parent.glob(f"{app.name}.*.o")]
    subprocess.run(["cc", "-O2", main, driver_obj, native_obj, *supports, "-o", native], check=True)
    rust = out / "rust"
    rust_source = out / "rust.rs"
    kernel_source = reference.read_text().split("fn main()", 1)[0].replace("fn work(", "fn original(", 1)
    rust_source.write_text(kernel_source + RUST_WRAPPER.replace("SELF_TEST", ""))
    subprocess.run(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes", rust_source,
                    "-o", rust, f"-Clink-arg={driver_obj}"], check=True)
    assert re.search(r"\bcall\b.*<bench_kernel>", subprocess.check_output(["objdump", "-d", native], text=True))
    assert re.search(r"\bcall\b.*<bench_kernel>", subprocess.check_output(["objdump", "-d", rust], text=True))
    return native, rust


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--suite", choices=("original", "additional", "all"), default="all")
    parser.add_argument("--only", action="append")
    parser.add_argument("--smoke", action="store_true")
    parser.add_argument("--same-storage", action="store_true")
    parser.add_argument("--independent", action="store_true")
    parser.add_argument("--confirm-from", type=Path)
    parser.add_argument("--candidate-from", type=Path)
    parser.add_argument("--duration-from", type=Path)
    args = parser.parse_args()
    compiler = args.compiler.resolve()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    approved = Path("target/native-v167/layout-evidence").resolve()
    stored = json.loads((approved / "results.json").read_text())
    rust_original = approved / "rust-probe"
    assert sha(rust_original) == stored["rust_elf_sha256"]
    probe = folder / "peak-rss"
    subprocess.run(["cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", probe], check=True)
    result = {"compiler_sha256": sha(compiler), "cpu": cpu_pin(), "samples": 1 if args.smoke else 15,
              "minimum_cpu_ns": 20_000_000, "same_storage": args.same_storage, "cases": {}}
    if args.duration_from:
        previous = json.loads(args.duration_from.read_text())
        assert not (args.confirm_from or args.candidate_from or args.same_storage or previous["same_storage"] or args.independent)
        assert previous["compiler_sha256"] == result["compiler_sha256"] and result["samples"] == previous["samples"] == 15
        result["duration_from_sha256"] = sha(args.duration_from)
        for name, row in previous["cases"].items():
            if args.only and name not in args.only:
                continue
            assert "ci95" not in row["cpu"] and row["cpu"]["verdict"] == "MEASUREMENT_UNRESOLVED"
            app = args.duration_from.resolve().parent / name
            if name in stored["programs"]:
                rust = [rust_original, "static" if name == "static-literals" else name]
            else:
                rust = [app.with_name(f"{name}-rust")]
            assert sha(app) == row["elf_sha256"] and sha(rust[0]) == row["rust_sha256"]
            n = row["n"] * 2
            measured = measure({"native": [app], "rust": rust}, n, probe, 15)
            result["cases"][name] = {**row, **measured, "n": n, "original_n": row["n"]}
            save(folder / "results.json", result)
            print(name, measured["cpu"]["verdict"], measured["rss"]["verdict"], flush=True)
        return
    if args.candidate_from:
        previous = json.loads(args.candidate_from.read_text())
        assert not (args.confirm_from or args.same_storage or previous["same_storage"] or args.independent)
        result["prior_benchmark_sha256"] = sha(args.candidate_from)
        for name, row in previous["cases"].items():
            if args.only and name not in args.only:
                continue
            old = args.candidate_from.resolve().parent / name
            assert sha(old) == row["elf_sha256"]
            source = Path(json.loads(Path(f"{old}.json").read_text())["source"])
            app = folder / name
            if name in stored["programs"]:
                rust = [rust_original, "static" if name == "static-literals" else name]
            else:
                control = old.with_name(f"{name}-rust")
                copied = folder / control.name
                subprocess.run(["cp", control, copied], check=True)
                rust = [copied]
            assert sha(rust[0]) == row["rust_sha256"]
            subprocess.run([compiler, "build", source, "-O2", "-o", app], check=True)
            digest = sha(app)
            assert digest != row["elf_sha256"], f"{name}: candidate ELF has no change"
            n = min(row["n"], 64) if args.smoke else row["n"]
            measured = measure({"native": [app], "rust": rust}, n, probe, result["samples"])
            metadata = json.loads(Path(f"{app}.json").read_text())
            result["cases"][name] = {**measured, "n": n, "elf_sha256": digest, "rust_sha256": sha(rust[0]),
                                     "layouts": metadata["native_reference_list_layouts"]}
            save(folder / "results.json", result)
            print(name, measured["cpu"]["verdict"], measured["rss"]["verdict"], flush=True)
        return
    if args.confirm_from:
        previous = json.loads(args.confirm_from.read_text())
        assert previous["compiler_sha256"] == result["compiler_sha256"]
        assert previous["samples"] == result["samples"] == 15
        assert not (args.same_storage or previous["same_storage"] or args.independent)
        result["confirmed_from"] = str(args.confirm_from)
        result["samples"] = 30
        for name, row in previous["cases"].items():
            if row["cpu"]["verdict"] != "MEASUREMENT_UNRESOLVED" or "ci95" not in row["cpu"]:
                continue
            app = args.confirm_from.resolve().parent / name
            if name in stored["programs"]:
                rust = [rust_original, "static" if name == "static-literals" else name]
            else:
                rust = [app.with_name(f"{name}-rust")]
            assert sha(app) == row["elf_sha256"] and sha(rust[0]) == row["rust_sha256"]
            measured = measure({"native": [app], "rust": rust}, row["n"], probe, 15, row)
            result["cases"][name] = {**row, **measured}
            save(folder / "results.json", result)
            print(name, measured["cpu"]["verdict"], measured["rss"]["verdict"], flush=True)
        return
    if args.same_storage and args.suite != "original":
        parser.error("the same-storage control is defined for the original suite")
    if args.independent and (args.suite != "additional" or not args.only
                             or set(args.only) - {"pop-middle-tail", "slice-isolation"}):
        parser.error("independent calls require selecting the additional pop or slice case")
    cases = {}
    if args.suite in ("all", "original"):
        for name in stored["programs"]:
            cases[name] = (stored["programs"][name]["n"], None)
    if args.suite in ("all", "additional"):
        cases.update({name: (case[0], case[1:]) for name, case in CASES.items()})
    for name, (n, source) in cases.items():
        if args.only and name not in args.only:
            continue
        app = folder / name
        if source is None:
            path = approved / f"{name}.py"
            rust = [rust_original, "static" if name == "static-literals" else name]
        else:
            definitions, py, rs = source
            path = folder / f"{name}.py"
            path.write_text(dedent(definitions) + "\ndef work(n: int) -> int:\n"
                            + indent(dedent(py).strip(), "    ") + "\nprint(work(int(input())))\n")
            rust_source = folder / f"{name}.rs"
            rust_source.write_text("fn work(n: i64) -> i64 {\n" + dedent(rs) + "\n}\n"
                                   'fn main() { let mut s=String::new(); std::io::stdin().read_line(&mut s).unwrap(); '
                                   'println!("{}", work(s.trim().parse().unwrap())); }\n')
            rust = [folder / f"{name}-rust"]
            subprocess.run(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
                            rust_source, "-o", rust[0]], check=True)
        subprocess.run([compiler, "build", path, "-O2", "-o", app], check=True)
        metadata = json.loads(Path(f"{app}.json").read_text())
        if args.same_storage:
            matched = folder / "rust-product-storage"
            if not matched.exists():
                support = Path(__file__).resolve().parents[1] / "src/backend"
                objects = []
                for name_c in ("ref_list_support", "list_support", "string_support"):
                    storage = folder / f"{name_c}.o"
                    subprocess.run(["cc", "-O2", "-fPIC", "-DPYR_REFERENCE_LIST_STRINGS", "-c",
                                    support / f"{name_c}.c", "-o", storage], check=True)
                    objects.append(storage)
                subprocess.run(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes", "--cfg", "matched",
                                Path(__file__).with_name("experiments") / "reference_list_probe.rs",
                                "-o", matched, *(f"-Clink-arg={obj}" for obj in objects)], check=True)
                result["storage_sha256"] = {obj.name: sha(obj) for obj in objects}
            rust = [matched, f"compact-{name}"]
        if args.independent:
            wrapped = folder / f"{name}-independent"
            wrapped.mkdir(exist_ok=True)
            app, rust_app = independent(app, rust_source, wrapped)
            rust = [rust_app]
            n = 12_000_000
        n = min(n, 64) if args.smoke else n
        row = measure({"native": [app], "rust": rust}, n, probe, result["samples"])
        result["cases"][name] = {**row, "n": n, "elf_sha256": sha(app), "rust_sha256": sha(rust[0]),
                                 "layouts": metadata["native_reference_list_layouts"]}
        save(folder / "results.json", result)
        print(name, row["cpu"]["verdict"], row["rss"]["verdict"], flush=True)


if __name__ == "__main__":
    main()
