"""Paired Linux pilot for the three record-list storage contracts."""

import argparse
import hashlib
from pathlib import Path
import subprocess

from benchmark import cpu_pin, rss_probe, run, save, summarize
from record_list_contracts import RECORD


LOOPS = {
    "borrowed": """
a = Record(13)
b = Record(19)
for i in range(n):
    if i % 2 == 0:
        xs.append(a)
    else:
        xs.append(b)
""",
    "owned": """
for i in range(n):
    xs.append(Record(i % 31))
""",
    "shared": """
a = Record(13)
b = Record(19)
for i in range(n):
    if i % 2 == 0:
        append_to(xs, a)
    else:
        append_to(xs, b)
""",
}


def source(kind):
    helper = ("def append_to(xs: list[Record], item: Record) -> None:\n    xs.append(item)\n"
              if kind == "shared" else "")
    return RECORD + helper + "n = int(input())\nxs: list[Record] = []\n" + LOOPS[kind] + """
total = 0
for i in range(n):
    total += xs[(i * 17) % n].value
print(total)
"""


RUST = r"""
use std::io;
#[repr(C)]
struct Record { value: i64 }

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    let n: usize = input.trim().parse().unwrap();
    println!("{}", exercise(n));
}

#[cfg(not(matched))]
fn exercise(n: usize) -> i64 {
    #[cfg(borrowed)]
    let roots = [Record { value: 13 }, Record { value: 19 }];
    #[cfg(shared)]
    let roots = [std::rc::Rc::new(Record { value: 13 }), std::rc::Rc::new(Record { value: 19 })];
    let mut slots = Vec::new();
    for i in 0..n {
        #[cfg(borrowed)]
        slots.push(&roots[i % 2]);
        #[cfg(owned)]
        slots.push(Box::new(Record { value: (i % 31) as i64 }));
        #[cfg(shared)]
        slots.push(roots[i % 2].clone());
    }
    (0..n).map(|i| slots[(i * 17) % n].value).sum()
}

#[cfg(matched)]
fn exercise(n: usize) -> i64 {
    use std::ffi::c_void;
    use std::ptr;
    #[repr(C)]
    struct List { data: *mut *mut Record, len: u64, cap: u64 }
    extern "C" {
        fn pyr_native_list_new(out: *mut *mut List, count: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_reserve_one(list: *mut List, stride: u64) -> i32;
        fn pyr_native_list_drop(list: *mut List);
        fn pyr_native_record_list_drop(list: *mut List, shared_elements: u64, shared_list: u64);
        fn malloc(size: usize) -> *mut c_void;
    }
    unsafe {
        let mut list = ptr::null_mut();
        assert_eq!(pyr_native_list_new(&mut list, 0, 8, cfg!(shared) as u64), 0);
        #[cfg(borrowed)]
        let mut roots = [Record { value: 13 }, Record { value: 19 }];
        #[cfg(shared)]
        let roots = [13, 19].map(|value| {
            let region = malloc(16).cast::<u64>();
            assert!(!region.is_null());
            region.write(1);
            region.add(1).cast::<Record>().write(Record { value });
            region
        });
        for i in 0..n {
            #[cfg(borrowed)]
            let record = &mut roots[i % 2] as *mut Record;
            #[cfg(owned)]
            let record = {
                let data = malloc(8).cast::<Record>();
                assert!(!data.is_null());
                data.write(Record { value: (i % 31) as i64 });
                data
            };
            #[cfg(shared)]
            let record = {
                let region = roots[i % 2];
                region.write(region.read() + 1);
                region.add(1).cast::<Record>()
            };
            if (*list).len == (*list).cap {
                assert_eq!(pyr_native_list_reserve_one(list, 8), 0);
            }
            (*list).data.add(i).write(record);
            (*list).len += 1;
        }
        let total = (0..n).map(|i| (**(*list).data.add((i * 17) % n)).value).sum();
        #[cfg(borrowed)]
        pyr_native_list_drop(list);
        #[cfg(owned)]
        pyr_native_record_list_drop(list, 0, 0);
        #[cfg(shared)]
        {
            pyr_native_record_list_drop(list, 1, 1);
            extern "C" { fn free(address: *mut c_void); }
            for root in roots {
                assert_eq!(root.read(), 1);
                free(root.cast());
            }
        }
        total
    }
}
"""


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("rss_probe", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    support = Path(__file__).resolve().parents[1] / "src/backend"
    objects = []
    for kind in ("list", "record_list"):
        obj = args.output / f"{kind}.o"
        subprocess.run(["cc", "-O2", "-c", support / f"{kind}_support.c", "-o", obj], check=True)
        objects.extend(["-C", f"link-arg={obj}"])
    rust = args.output / "control.rs"
    rust.write_text(RUST)
    protocol = {
        "cpu": cpu_pin(), "samples": 15, "minimum_net_cpu_ns": 20_000_000,
        "input": {"borrowed": 4_000_000, "owned": 1_500_000, "shared": 4_000_000},
        "controls": ["practical", "same_c_storage"], "rss_probe_sha256": sha(args.rss_probe),
        "started_candidate_sha256": sha(args.compiler), "sequence": "alternating forward and reverse",
        "cpu_net": "cpu(n) minus cpu(0) per executable and pair",
    }
    save(args.output / "protocol.json", protocol)
    evidence = {"protocol": protocol, "cases": {}}
    for kind, count in protocol["input"].items():
        native_source = args.output / f"{kind}.py"
        native_source.write_text(source(kind))
        arms = {key: args.output / f"{kind}-{key}" for key in ("native", "practical", "same_c_storage")}
        subprocess.run([args.compiler, "build", native_source, "-O2", "-o", arms["native"]], check=True)
        for key in protocol["controls"]:
            flags = ["--cfg", "matched", *objects] if key == "same_c_storage" else []
            subprocess.run(["rustc", "-Awarnings", "-Copt-level=2", "-Coverflow-checks=yes",
                            "--cfg", kind, *flags, rust, "-o", arms[key]], check=True)
        samples, peaks = [], []
        for sample in range(protocol["samples"]):
            order = list(arms) if sample % 2 == 0 else list(reversed(arms))
            pair = {key: [run([arms[key]], n) for n in (0, count)] for key in order}
            assert all(len({(rows[i]["status"], rows[i]["output"]) for rows in pair.values()}) == 1
                       and pair["native"][i]["status"] == 0 for i in range(2)), pair
            peak = {key: rss_probe(args.rss_probe, [arms[key]], count) for key in order}
            assert all(row["output"] == pair["native"][1]["output"] for row in peak.values()), peak
            samples.append(pair)
            peaks.append(peak)
        net = {key: [row[key][1]["cpu_ns"] - row[key][0]["cpu_ns"] for row in samples] for key in arms}
        floor = min(min(values) for values in net.values())
        cpu = {key: (summarize([control / native for control, native in zip(net[key], net["native"])], .90, True)
                     if floor >= protocol["minimum_net_cpu_ns"] else {"verdict": "MEASUREMENT_UNRESOLVED"})
               for key in protocol["controls"]}
        rss = {key: summarize([row["native"]["peak_rss_kib"] / row[key]["peak_rss_kib"] for row in peaks], 1.20, False)
               for key in protocol["controls"]}
        evidence["cases"][kind] = {"elfs": {key: sha(path) for key, path in arms.items()}, "samples": samples,
                                    "peaks": peaks, "minimum_cpu_ns": floor, "cpu": cpu, "rss": rss}
        save(args.output / "results.json", evidence)
        print(kind, cpu, rss, flush=True)


if __name__ == "__main__":
    main()
