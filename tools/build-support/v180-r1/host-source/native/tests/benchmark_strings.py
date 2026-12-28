"""Measure native str against fixed-width and UTF-8 Rust controls."""
import argparse
import json
import statistics
import subprocess
from pathlib import Path
from textwrap import dedent

from benchmark import cpu_pin, rss_probe, run, save, summarize
from memory_paths import WRAPPER


CASES = [
    ("ascii-concat", "abcdefgh" * 8, "end", "concat", 100_000),
    ("latin1-concat", "áÆÓéøÿÞè" * 8, "èñ", "concat", 100_000),
    ("hangul-concat", "한글문자열길이연" * 8, "결합", "concat", 100_000),
    ("emoji-concat", "🙂😀🦀🧪📐🎈🔩🔑" * 8, "🙂", "concat", 100_000),
    ("random-index-compare", "abcd한글🙂é" * 32, "🙂", "index", 25_600_000),
    ("short-returned-slice", "한글🙂abcde" * 128, "🙂", "slice", 100_000),
    ("borrowed-slice-length", "éa🙂한BCxy" * 64, "🙂", "length", 200_000),
    ("utf8-output", "A한🙂\0Zé" * 32, "!", "output", 16_384),
    ("mixed-many-live", "A" * 1024, "🙂", "live", 11),
]

RUST_MAIN = dedent('''\
    use std::{hint::black_box, io::{self, BufRead, Write}};
    fn add(a: i64, b: i64) -> i64 { a.checked_add(b).expect("NativeIntegerRange") }
    fn main() -> io::Result<()> {
        let input = io::stdin().lock().lines().next().unwrap()?;
        let n: i64 = input.parse().unwrap();
        let mut total = 0i64;
    ''')

PYTHON = {
    "concat": '''\
def join(s: str, suffix: str) -> str:
    return s + suffix
total = 0
for i in range(n):
    item = join(base[(i % 8):], tail)
    total += len(item)
    if item[-1] == tail[-1]:
        total += 1
print(total)
''',
    "index": '''\
total = 0
for i in range(n):
    if base[(i * 17) % len(base)] == tail:
        total += 1
print(total)
''',
    "slice": '''\
def take(s: str, suffix: str) -> str:
    value = s + suffix
    return value[1:3]
total = 0
for i in range(n):
    item = take(base[(i % 8):], tail)
    total += len(item)
    if item[-1] == tail:
        total += 1
print(total)
''',
    "length": '''\
def tail_view(s: str, position: int) -> str:
    return s[position:]
total = 0
for i in range(n):
    total += len(tail_view(base, i % 8))
print(total)
''',
    "output": '''\
for i in range(n):
    print(base[(i % 4):])
''',
}

FIXED_HELPERS = dedent('''\
    #[inline(never)]
    fn join<T: Copy>(a: &[T], b: &[T]) -> Vec<T> {
        let mut result = Vec::with_capacity(a.len().checked_add(b.len()).expect("OverflowError"));
        result.extend_from_slice(a);
        result.extend_from_slice(b);
        result
    }
    #[inline(never)]
    fn take<T: Copy>(a: &[T], b: &[T]) -> Vec<T> {
        join(a, b)[1..3].to_vec()
    }
    fn encode(mut out: impl Write, data: impl Iterator<Item=u32>) -> io::Result<()> {
        let mut chunk = [0u8; 1024];
        let mut used = 0;
        for cp in data {
            used += char::from_u32(cp).unwrap().encode_utf8(&mut chunk[used..]).len();
            if used > chunk.len() - 4 { out.write_all(&chunk[..used])?; used = 0; }
        }
        out.write_all(&chunk[..used])?;
        out.write_all(b"\n")?;
        out.flush()
    }
    ''')

UTF8_HELPERS = dedent('''\
    #[inline(never)]
    fn join(a: &str, b: &str) -> String {
        let mut result = String::with_capacity(a.len().checked_add(b.len()).expect("OverflowError"));
        result.push_str(a);
        result.push_str(b);
        result
    }
    fn offset(text: &str, index: usize) -> usize {
        text.char_indices().nth(index).map_or(text.len(), |(i,_)| i)
    }
    #[inline(never)]
    fn take(a: &str, b: &str) -> String {
        let joined = join(a, b);
        joined[offset(&joined,1)..offset(&joined,3)].to_owned()
    }
    ''')


def own_source(text, tail, mode, fixed):
    if fixed:
        maximum = max(map(ord, text + tail))
        unit = "u8" if maximum <= 255 else "u16" if maximum <= 65535 else "u32"
        values = lambda s: ",".join(str(ord(c)) for c in s)
        prefix = f"let base: &[{unit}] = black_box(&[{values(text)}]); let tail: &[{unit}] = black_box(&[{values(tail)}]);\n"
        view, last, length = "&base[i as usize % 8..]", "item.last() == tail.last()", "item.len()"
        index = "base[(i * 17) as usize % base.len()] == tail[0]"
        output = "encode(io::stdout().lock(), base[i as usize % 4..].iter().map(|&cp| cp as u32))?;"
    else:
        prefix = f"let base = black_box({json.dumps(text, ensure_ascii=False)}); let tail = black_box({json.dumps(tail, ensure_ascii=False)});\n"
        # JSON’s escape for NUL is not accepted in Rust source as written.
        prefix = prefix.replace(r"\u0000", r"\0")
        view, last, length = "&base[offset(base,i as usize % 8)..]", "item.chars().next_back() == tail.chars().next_back()", "item.chars().count()"
        index = "base.chars().nth((i * 17) as usize % base_len).unwrap() == tail.chars().next().unwrap()"
        output = "{ let mut stdout = io::stdout().lock(); stdout.write_all(base[offset(base,i as usize % 4)..].as_bytes())?; stdout.write_all(b\"\\n\")?; stdout.flush()?; }"
    if mode == "live":
        body = "let mut live = Vec::with_capacity(12); for _ in 0..12 { let mut value = join(base, tail); for _ in 0..n { value = join(&value, &value); } live.push(value); } for item in &live { total = add(total, " + length + " as i64); }\n"
    elif mode in ("concat", "slice"):
        maker = "join" if mode == "concat" else "take"
        body = f"for i in 0..n {{ let item = {maker}({view},tail); total = add(total, {length} as i64); if {last} {{ total = add(total,1); }} }}\n"
    elif mode == "index":
        body = f"let base_len = {len(text)}; for i in 0..n {{ if {index} {{ total = add(total,1); }} }}\n"
    elif mode == "length":
        # The consumer observes only the logical length. Both controls can use
        # the known code-point count without keeping the backing view live.
        body = f"let base_len = {len(text)}; for i in 0..n {{ total = add(total, (base_len - i as usize % 8) as i64); }}\n"
    else:
        body = f"for i in 0..n {{ {output} }}\n"
    footer = 'println!("{total}");\n' if mode != "output" else ""
    return RUST_MAIN.replace("fn main()", (FIXED_HELPERS if fixed else UTF8_HELPERS) + "fn main()") + prefix + body + footer + "Ok(())\n}\n"


def python_source(text, tail, mode):
    prefix = f"base = {text!r}\ntail = {tail!r}\nn = int(input())\n"
    if mode != "live":
        return prefix + PYTHON[mode]
    grow = "def grow(a: str, b: str, count: int) -> str:\n    value = a + b\n    for i in range(count):\n        value += value\n    return value\n"
    return grow + prefix + "".join(f"item{i} = grow(base, tail, n)\n" for i in range(12)) + "total = 0\n" + "".join(f"total += len(item{i})\n" for i in range(12)) + "print(total)\n"


def allocation_probe(folder, executable, n):
    target = folder / f"{executable.name}-counted"
    support = Path(f"{executable}.string.o")
    traced = folder / "support-traced.o"
    wrapper = folder / "wrapper.c"
    wrapper.write_text(WRAPPER)
    if support.exists() and not traced.exists():
        source = Path(__file__).parents[1] / "src/backend/string_support.c"
        subprocess.run(["cc", "-O2", "-DPYR_STRING_COPY_TRACE", "-c", source, "-o", traced], check=True)
    dependencies = [traced] if support.is_file() else []
    subprocess.run(["cc", "-no-pie", f"{executable}.o", *dependencies, wrapper,
                    "-Wl,--wrap=malloc,--wrap=free", "-o", target], check=True)
    run = subprocess.run([target], input=f"{n}\n", capture_output=True, text=True, check=True)
    rows = {line.split()[0]: list(map(int, line.split()[1:])) for line in run.stderr.splitlines()}
    attempts, allocations, releases, live, peak, requested = rows["memory"]
    assert allocations == releases and live == 0, rows
    return dict(iterations=n, attempts=attempts, allocations=allocations, releases=releases,
                maximum_live_buffers=peak, requested_bytes=requested, peak_requested_bytes=rows["requested"][1],
                peak_usable_bytes=rows["usable"][1], copy_read_bytes=rows["copied"][0], copy_written_bytes=rows["copied"][1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("probe", type=Path)
    parser.add_argument("--case", choices=[case[0] for case in CASES])
    parser.add_argument("--min-iterations", type=int, default=0)
    parser.add_argument("--override", metavar="CASE=ITERATIONS", action="append", default=[])
    options = parser.parse_args()
    if options.min_iterations and not options.case:
        parser.error("--min-iterations requires --case")
    overrides = {}
    for item in options.override:
        name, _, count = item.partition("=")
        if name not in {case[0] for case in CASES} or not count.isdecimal() or int(count) < 1:
            parser.error(f"invalid iteration override {item!r}")
        overrides[name] = int(count)
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    results = {"cpu": cpu_pin(), "pairs": 15, "cases": {}}
    engines = ("v163", "rust-fixed", "rust-utf8")
    for name, seed, tail, mode, start in CASES:
        if options.case and options.case != name:
            continue
        source = folder / f"{name}.py"
        source.write_text(python_source(seed, tail, mode), encoding="utf-8")
        commands = {engine: [folder / f"{name}-{engine}"] for engine in engines}
        subprocess.run([options.compiler.resolve(), "build", source, "-O2", "-o", commands["v163"][0]], check=True)
        for engine in engines[1:]:
            rs = folder / f"{name}-{engine}.rs"
            rs.write_text(own_source(seed, tail, mode, engine == "rust-fixed"), encoding="utf-8")
            subprocess.run(["rustc", "-Awarnings", "-O", "--crate-name", "string_bench", rs, "-o", commands[engine][0]], check=True)
        n = overrides.get(name, max(start, options.min_iterations))
        for _ in range(8 if mode not in ("live", "output") else 1):
            times = [run(command, n)["cpu_ns"] for command in commands.values()]
            if min(times) >= 70_000_000 or max(times) > 280_000_000 or mode in ("live", "output"):
                break
            n *= 2
        pairs, peaks = [], []
        for sample in range(15):
            order = engines[sample // 2 % 3:] + engines[:sample // 2 % 3]
            if sample % 2:
                order = order[::-1]
            times = {engine: [run(commands[engine], count) for count in (0, n)] for engine in order}
            for index in range(2):
                outputs = {(row[index]["status"], row[index]["output"]) for row in times.values()}
                assert len(outputs) == 1 and next(iter(outputs))[0] == 0, (name, outputs)
            pairs.append({k: v[1]["cpu_ns"] - v[0]["cpu_ns"] for k, v in times.items()})
            peaks.append({engine: rss_probe(options.probe.resolve(), commands[engine], n)["peak_rss_kib"] for engine in order})
        row = dict(iterations=n, cpu_ns={k: statistics.median(p[k] for p in pairs) for k in engines},
                   rss_kib={k: statistics.median(p[k] for p in peaks) for k in engines}, cpu_pairs=pairs, rss_pairs=peaks)
        row["allocation_probe"] = allocation_probe(folder, commands["v163"][0], n if mode == "live" else 128)
        for engine in engines[1:]:
            score = summarize([p[engine] / p["v163"] for p in pairs], .90, True)
            if min(min(p[engine], p["v163"]) for p in pairs) < 20_000_000:
                score["verdict"] = "MEASUREMENT_UNRESOLVED"
            row[engine] = {"cpu": score, "rss": summarize([p["v163"] / p[engine] for p in peaks], 1.20, False)}
        results["cases"][name] = row
        save(folder / "strings.json", results)
        print(name, n, row["cpu_ns"], row["rss_kib"], row["rust-fixed"], row["rust-utf8"], flush=True)


if __name__ == "__main__":
    main()
