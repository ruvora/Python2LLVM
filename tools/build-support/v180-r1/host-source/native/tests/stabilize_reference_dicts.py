"""Freeze the additional V168 workloads and measure paired CPU and RSS."""

import argparse
import os
from pathlib import Path
import subprocess
from textwrap import dedent, indent

from benchmark import rss_probe, run, save, summarize
from benchmark_reference_dicts import digest
from benchmark_strdict import PY_HELPER
from measure_v166_relative import read


LONG = "é한😀" + "long-ascii-field-" * 24
BODY = "x" * 8192
CASES = {
    "long-cross": (750_000, 16, """\
        d: dict[str, str] = {LONG: "é😀"}
        framed = FRAME
        checksum = 0
        for i in range(n):
            k = LONG
            if i % 2 == 0:
                k = framed[1:]
            checksum += len(d[k])
        return checksum
    """),
    "fixed-key": (12_000_000, 2, """\
        d: dict[str, str] = {"a": "one", "bb": "seven"}
        s = 0
        for i in range(n):
            if (i + s) % 5 < 2:
                s += len(d["a"])
            else:
                s += len(d["bb"])
        return s
    """),
    "self-assign": (5_000_000, 2, """\
        d: dict[str, str] = {"a": "one", "bb": "seven"}
        s = 0
        for i in range(n):
            k = "bb"
            if (s + i) % 5 == 0:
                k = "a"
            d[k] = d[k]
            s += len(d[k])
        return s
    """),
    "delete-iterate-update": (1_600_000, 1, """\
        d: dict[str, str] = {"a": "one", "bb": "seven", "ccc": "four"}
        s = 0
        for i in range(n):
            if i % 3 == 0:
                del d["a"]
                d["a"] = "one"
            v = "eight"
            if i % 2 == 0:
                v = "two"
            for k in d:
                s += len(d[k])
                d[k] = v
        score = 0
        for k in d:
            score = score * 7 + len(k)
        return s + score
    """),
    "function-return-duplicate": (900_000, 2, """\
        total = 0
        for i in range(n):
            v = "eight"
            if i % 2 == 0:
                v = "one"
            total += len(returned(created(v)))
        return total
    """),
    "shared-retained": (740_000, 1, """\
        d: dict[str, str] = {}
        total = 0
        for i in range(n):
            text = letters(i) + "!"
            d["a"] = text
            d["b"] = text
            saved = d["a"]
            d["a"] = "new"
            total += len(saved) + len(d["b"])
        return total
    """),
    "many-live": (225_000, 1, """\
        a: dict[str, str] = {}
        b: dict[str, str] = {}
        c: dict[str, str] = {}
        for i in range(n):
            k = letters(i)
            a[k] = "body"
            b[k] = "body"
            c[k] = "body"
        return len(a) + len(b) + len(c)
    """),
    "small-range": (220_000, 2, """\
        d: dict[str, str] = {}
        for i in range(n):
            k = letters(i)
            root = k + BODY
            d[k] = root[:2]
        return len(d)
    """),
    "compaction": (1_600_000, 1, """\
        d: dict[str, str] = {}
        for i in range(n):
            j = i % 64
            k = letters(j)
            d[k] = "text"
            if j < 48:
                del d[k]
        return len(d)
    """),
}
CROSS = {"cross-view": (5_000_000, 2, """\
    d: dict[str, str] = {}
    narrow = "éééé"
    for i in range(4):
        d[narrow[i:i + 1]] = "five"
    source = "x😀éééé"
    total = 0
    for i in range(n):
        start = 2 + i % 4
        total += len(d[source[start:start + 1]])
    return total
""")}
HELPERS = '''
def created(v: str) -> dict[str, str]:
    return {"value": v, "value": v}

def returned(d: dict[str, str]) -> str:
    return d["value"]

'''


def build(compiler, out, cpu, selected):
    assert not (out / "protocol.json").exists(), "create a new protocol directory for a different build"
    for name, (_, _, body) in selected.items():
        path = out / f"{name}.py"
        expr = dedent(body).strip().replace("LONG", repr(LONG)).replace("FRAME", repr("!" + LONG))
        expr = expr.replace("BODY", repr(BODY))
        path.write_text(PY_HELPER + HELPERS + "def kernel(n: int) -> int:\n" +
                        indent(expr, "    ") + "\nprint(kernel(int(input())))\n")
        subprocess.run([compiler, "build", path, "-O2", "-o", out / name], check=True)
    crate = out / "control"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    (crate / "Cargo.toml").write_text(
        '[package]\nname="v168-reference-control"\nversion="0.1.0"\nedition="2024"\n'
        '[workspace]\n[dependencies]\nindexmap="=2.15.0"\n'
        '[lints.rust]\nunexpected_cfgs = { level = "warn", check-cfg = ["cfg(matched)", "cfg(memo_window)"] }\n'
        '[profile.release]\nopt-level=2\noverflow-checks=true\n')
    source = crate / "src/main.rs"
    source.write_bytes(Path(__file__).with_name("reference_dict_release_control.rs").read_bytes())
    (source.parent / "long-key.txt").write_text(LONG)
    (source.parent / "large-body.txt").write_text(BODY)
    subprocess.run(["cargo", "build", "--offline", "--release", "--target-dir", crate / "target"],
                   cwd=crate, check=True)
    subprocess.run(["cc", "-O2", Path(__file__).with_name("peak_rss.c"), "-o", out / "peak-rss"],
                   check=True)
    practical = crate / "target/release/v168-reference-control"
    report = {"pairs": 15, "net_cpu_floor_ns": 20_000_000, "compiler_sha256": digest(compiler),
              "harness_sha256": digest(Path(__file__)), "cpu": cpu, "cases": {}}
    for name, (count, groups, _) in selected.items():
        objects = sorted(out.glob(f"{name}.*.o"))
        matched = out / f"{name}-matched"
        window_mode = ["--cfg", "memo_window"] if name == "cross-view" and (
            "@pyr_native_strrefdict_find_static_window" in (out / f"{name}.ll").read_text()
        ) else []
        subprocess.run(["rustc", "--edition=2024", "--cfg", "matched", "-Copt-level=2", "-Coverflow-checks=yes",
                        *window_mode,
                        "-Clink-arg=-Wl,--gc-sections", *[f"-Clink-arg={obj}" for obj in objects],
                        source, "-o", matched], check=True)
        apps = {"native": [out / name], "indexmap": [practical, name], "matched": [matched, name]}
        for n in (0, 16, 64):
            checks = [run(app, n) for app in apps.values()]
            assert all(c["status"] == 0 and c["output"] == checks[0]["output"] for c in checks), (name, checks)
        report["cases"][name] = {"count": count, "groups": groups,
                                 "entry_stride": read(out / f"{name}.json")["native_reference_dict_entry_stride"],
                                 "apps": {arm: list(map(str, app)) for arm, app in apps.items()},
                                 "elfs": {arm: digest(app[0]) for arm, app in apps.items()}}
    save(out / "protocol.json", report)


def measure(out, compiler, cpu):
    plan = read(out / "protocol.json")
    assert plan["compiler_sha256"] == digest(compiler) and plan["cpu"] == cpu
    assert plan["harness_sha256"] == digest(Path(__file__))
    report = {**plan, "protocol_sha256": digest(out / "protocol.json"), "cases": {}}
    os.sched_setaffinity(0, {cpu})
    for name, spec in plan["cases"].items():
        apps = spec["apps"]
        assert {arm: digest(Path(app[0])) for arm, app in apps.items()} == spec["elfs"]
        count, groups = spec["count"], spec["groups"]
        rows = []
        for i in range(plan["pairs"]):
            sample = {"cpu": [], "rss": {}}
            for group in range(groups):
                arms = tuple(apps)
                if (i + group) % 2:
                    arms = arms[::-1]
                shift = (i + group) % 3
                order = arms[shift:] + arms[:shift]
                inputs = (0, count) if (i + group) % 2 else (count, 0)
                timings = {arm: {n: run(apps[arm], n) for n in inputs} for arm in order}
                for n in inputs:
                    assert all(values[n]["status"] == 0 for values in timings.values()), (name, timings)
                    assert len({values[n]["output"] for values in timings.values()}) == 1, (name, timings)
                sample["cpu"].append(timings)
            sample["rss"] = {arm: rss_probe(out / "peak-rss", apps[arm], count, timeout=90) for arm in order}
            assert len({value["output"] for value in sample["rss"].values()}) == 1, (name, sample)
            rows.append(sample)
        record = {**spec, "samples": rows}
        for arm in ("indexmap", "matched"):
            times = [[sum(item[key][count]["cpu_ns"] - item[key][0]["cpu_ns"]
                          for item in row["cpu"]) for key in ("native", arm)] for row in rows]
            cpu_result = {"verdict": "MEASUREMENT_UNRESOLVED"}
            if min(min(t) for t in times) >= plan["net_cpu_floor_ns"]:
                cpu_result = summarize([rust / native for native, rust in times], 0.90, True)
            rss = [row["rss"]["native"]["peak_rss_kib"] / row["rss"][arm]["peak_rss_kib"] for row in rows]
            record[arm] = {"cpu": cpu_result, "rss": summarize(rss, 1.20, False)}
        report["cases"][name] = record
        save(out / "results.json", report)
        print(name, {arm: record[arm] for arm in ("indexmap", "matched")}, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("prepare", "measure"))
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=5)
    parser.add_argument("--cross-view", action="store_true")
    parser.add_argument("--long-cross-resolution", action="store_true")
    parser.add_argument("--small-range-only", action="store_true")
    parser.add_argument("--churn-only", action="store_true")
    parser.add_argument("--without-churn", action="store_true")
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.phase == "prepare":
        selected = CROSS if args.cross_view else CASES
        if args.long_cross_resolution:
            count, _, body = CASES["long-cross"]
            # The singleton candidate's sixteen independent calls stayed
            # below the floor. Keep each input fixed and double the batch.
            selected = {"long-cross": (count, 32, body)}
        if args.small_range_only:
            selected = {"small-range": CASES["small-range"]}
        if args.churn_only:
            selected = {"delete-iterate-update": CASES["delete-iterate-update"]}
        if args.without_churn:
            selected = {name: spec for name, spec in selected.items() if name != "delete-iterate-update"}
        build(args.compiler.resolve(), out, args.cpu, selected)
    else:
        measure(out, args.compiler.resolve(), args.cpu)


if __name__ == "__main__":
    main()
