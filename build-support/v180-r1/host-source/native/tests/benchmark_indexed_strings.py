"""Compare product indexed UTF-8 with direct Rust controls and allocation layouts."""
import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess

from benchmark import cpu_pin, rss_probe, run, save, summarize
from memory_paths import WRAPPER


SEED = "abc🙂한def" * 512
PYTHON = '''\
n = int(input())
base = {seed!r}
suffix = "🙂"
value = base + suffix
hits = 0
for i in range(n):
    if value[(i * 73 + 17) % len(value)] == "🙂":
        hits += 1
print(hits)
'''

RUST = '''\
use std::{{hint::black_box, io}};
fn main() {{
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    let n: usize = input.trim().parse().unwrap();
    let seed = black_box({seed});
    let mut value = String::with_capacity(seed.len() + "🙂".len());
    value.push_str(seed);
    value.push_str("🙂");
    let length = black_box({length});
    {setup}
    let mut hits = 0i64;
    for i in 0..n {{
        let position = (i * 73 + 17) % length;
        if {character} == '🙂' {{ hits = hits.checked_add(1).unwrap(); }}
    }}
    println!("{{hits}}");
}}
'''


def abi_program(merged):
    text = "abca" * 32
    other = f'{("🙂" + text)!r}[1:]' if merged else repr(text)
    return f'''\
def choose(flag: bool) -> str:
    if flag:
        return {text!r}
    return {other}
n = int(input())
s = choose(n % 2 == 0)
total = 0
for i in range(n):
    if s[(i * 17) % len(s)] == "a":
        total += 1
print(total)
'''


def paired(commands, n, pairs, peak=None):
    engines = tuple(commands)
    readings, memory = [], []
    for i in range(pairs):
        shift = i // 2 % len(engines)
        order = engines[shift:] + engines[:shift]
        if i % 2:
            order = order[::-1]
        measurements = {engine: [run(commands[engine], count) for count in (0, n)] for engine in order}
        assert all(len({row[j]["output"] for row in measurements.values()}) == 1 for j in (0, 1))
        assert all(row[0]["status"] == row[1]["status"] == 0 for row in measurements.values())
        readings.append(measurements)
        if peak:
            memory.append({engine: rss_probe(peak, commands[engine], n) for engine in order})
    cpu = {engine: [row[engine][1]["cpu_ns"] - row[engine][0]["cpu_ns"] for row in readings] for engine in engines}
    result = dict(iterations=n, cpu_ns={k: statistics.median(v) for k, v in cpu.items()},
                  cpu_pairs=readings, rss_pairs=memory)
    if memory:
        rss = {engine: [row[engine]["peak_rss_kib"] for row in memory] for engine in engines}
        result["rss_kib"] = {k: statistics.median(v) for k, v in rss.items()}
        center = engines[0]
        result["comparisons"] = {}
        for k in engines[1:]:
            efficiency = summarize([ref / sample for ref, sample in zip(cpu[k], cpu[center])], .90, True)
            if min(min(cpu[k]), min(cpu[center])) < 20_000_000:
                efficiency["verdict"] = "MEASUREMENT_UNRESOLVED"
            result["comparisons"][k] = dict(cpu=efficiency,
                rss=summarize([sample / ref for sample, ref in zip(rss[center], rss[k])], 1.20, False))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("peak_rss", type=Path)
    args = parser.parse_args()
    output = args.directory.resolve()
    output.mkdir(parents=True, exist_ok=True)
    cpu = cpu_pin()
    n = 2_000_000
    source = output / "indexed.py"
    source.write_text(PYTHON.format(seed=SEED), encoding="utf-8")
    exe = output / "indexed-pyrustc"
    subprocess.run([args.compiler.resolve(), "build", source, "-O2", "-o", exe], check=True)
    assert re.search(r"build_index: \{\s*BlockId", Path(f"{exe}.mir").read_text())
    commands = {"pyrustc-indexed": [exe]}
    variants = {
        "rust-indexed": (
            "let index: Vec<u32> = value.char_indices().step_by(64).map(|(byte, _)| byte as u32).collect();",
            "value[index[position / 64] as usize..].chars().nth(position % 64).unwrap()",
        ),
        "rust-utf8": ("", "value.chars().nth(position).unwrap()"),
        "rust-fixed": ("let points: Vec<_> = value.chars().collect();", "points[position]"),
    }
    for name, (setup, character) in variants.items():
        source = output / f"{name}.rs"
        source.write_text(RUST.format(seed=json.dumps(SEED, ensure_ascii=False), length=len(SEED) + 1,
                                      setup=setup, character=character), encoding="utf-8")
        path = output / name
        subprocess.run(["rustc", "-O", "--crate-name", "index_bench", source, "-o", path], check=True)
        commands[name] = [path]
    result = {"cpu": cpu, "pairs": 15, "indexed_lookup": paired(commands, n, 15, args.peak_rss.resolve())}
    save(output / "results.json", result)
    print("indexed lookup", result["indexed_lookup"]["cpu_ns"], flush=True)

    probe = Path(__file__).with_name("index_allocation_probe.c")
    binary, tracked = output / "allocation-layout", output / "allocation-layout-tracked"
    subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", probe, "-o", binary], check=True)
    wrapper = output / "allocator.c"
    wrapper.write_text(WRAPPER)
    subprocess.run(["cc", "-O2", probe, wrapper, "-Wl,--wrap=malloc,--wrap=free", "-o", tracked], check=True)
    modes = ("packed", "split")
    result["allocation_layout"] = paired({mode: [binary, mode] for mode in modes}, 25_000, 15, args.peak_rss.resolve())
    for mode in modes:
        track = subprocess.run([tracked, mode], input="4096\n", check=True, capture_output=True, text=True)
        counts = {row.split()[0]: list(map(int, row.split()[1:])) for row in track.stderr.splitlines()}
        assert counts["memory"][1] == counts["memory"][2] and counts["memory"][3] == 0
        result.setdefault("allocation_counts", {})[mode] = counts
    save(output / "results.json", result)
    print("allocation layout", result["allocation_layout"]["cpu_ns"], result["allocation_counts"], flush=True)

    variants = {}
    for name in ("direct", "merged"):
        source = output / f"abi-{name}.py"
        source.write_text(abi_program(name == "merged"), encoding="utf-8")
        executable = output / f"abi-{name}"
        subprocess.run([args.compiler.resolve(), "build", source, "-O2", "-o", executable], check=True)
        variants[name] = [executable]
    result["representation_join"] = paired(variants, 2_000_000, 15)
    save(output / "results.json", result)
    print("representation join", result["representation_join"]["cpu_ns"], flush=True)


if __name__ == "__main__":
    main()
