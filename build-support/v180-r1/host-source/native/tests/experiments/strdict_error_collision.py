"""Paired collision, missing payload, and diagnostic output probes on the measured storage."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from benchmark import cpu_pin, summarize
from benchmark_strdict import SIP_INDEXMAP


C_DRIVER = r"""
#define _POSIX_C_SOURCE 200809L
#include "strdict_support.h"
#include "siphash.h"
#include <assert.h>
#include <string.h>
#include <time.h>

uint64_t probe_seed[2];
ssize_t __wrap_getrandom(void *out, size_t count, unsigned flags) {
    assert(!flags && count == sizeof(probe_seed));
    memcpy(out, probe_seed, count);
    return (ssize_t)count;
}

uint64_t probe_clock(void) {
    struct timespec t;
    assert(clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) == 0);
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + (uint64_t)t.tv_nsec;
}

uint64_t probe_native(PyrStringDict *dict, PyrKeyView *keys, uint64_t n, int mode) {
    uint64_t result = 0;
    for (uint64_t i = 0; i < n; ++i) {
        PyrKeyView *key = &keys[i & (mode == 0 ? 63 : 1)];
        if (mode == 2) pyr_native_strdict_key_error("probe.py", 7, key);
        else {
            int64_t row = pyr_native_strdict_find(dict, key);
            if (mode == 0) {
                assert(row >= 0);
                result += dict->entries[row].value;
            } else {
                assert(row < 0);
                result += key->length;
            }
        }
    }
    return result;
}
"""

RUST_DRIVER = r"""
use indexmap::IndexMap;
use std::ffi::c_void;
use std::io::Write;
use std::ptr::null_mut;

#[repr(C)] struct View {data:*const u8, points:u64, kind:u64, bytes:u64, owner:*mut c_void}
#[repr(C)] struct Entry {data:*const u8, extent:u64, owner:*mut c_void, value:u64}
#[repr(C)] struct Dict {buckets:*mut u32, entries:*mut Entry}
unsafe extern "C" {
    static mut probe_seed:[u64;2];
    fn probe_clock()->u64;
    fn probe_native(dict:*mut Dict, keys:*mut View, n:u64, mode:i32)->u64;
    fn pyr_native_strdict_new(out:*mut *mut Dict, capacity:u64, shared:u64)->i32;
    fn pyr_native_strdict_set(d:*mut Dict, k:*const View, value:u64, stable:u64, moved:*mut *mut c_void)->i32;
    fn pyr_native_strdict_find(d:*const Dict, k:*const View)->i64;
    fn pyr_native_strdict_drop(d:*mut Dict);
    fn pyr_native_strdict_key_error(file:*const u8, line:u32, view:*mut View);
}
fn view(key:&str)->View {
    View {data:key.as_ptr(),points:key.chars().count() as u64,kind:16,bytes:key.len() as u64,owner:null_mut()}
}
fn display(key:&str) {
    let mut out=std::io::stderr().lock();
    out.write_all(b"probe.py:7: KeyError: '").unwrap();
    for cp in key.chars() {
        match cp {
            '\''|'\\' => {write!(out,"\\{cp}").unwrap();}
            c if c as u32 <= 31 || c as u32 == 127 => {write!(out,"\\x{:02x}",c as u32).unwrap();}
            c => {write!(out,"{c}").unwrap();}
        }
    }
    out.write_all(b"'\n").unwrap();
}
fn main() {
    verify_sip();
    let mut args=std::env::args().skip(1);
    let engine=args.next().unwrap();
    let mode:i32=args.next().unwrap().parse().unwrap();
    let n:u64=args.next().unwrap().parse().unwrap();
    let seed:u64=args.next().unwrap().parse().unwrap();
    let keys=[0xbb88721142231219 ^ seed,0x17aa7868751c4ff1u64.wrapping_add(seed)];
    unsafe {probe_seed=keys;}
    let hash=|| CanonicalSip(SipHasher::new_with_keys(keys[0],keys[1]));
    let mut corpus=Vec::new();
    for i in 0..100_000 {
        let key=format!("fixture-{i}");
        let mut h=hash();
        key.hash(&mut h);
        if mode!=0 || h.finish() & 127 == 0 {corpus.push(key);}
        if corpus.len()==64 {break;}
    }
    assert_eq!(corpus.len(),64);
    let queries=["absent\0é","'absent\\😀"];
    let mut views:Vec<_> = if mode==0 { corpus.iter().map(|k|view(k)).collect() }
                            else { queries.iter().map(|k|view(k)).collect() };
    let mut result=0;
    let elapsed;
    if engine=="indexmap-sip" {
        let mut map=IndexMap::with_capacity_and_hasher(64,Fixed(keys));
        for (i,k) in corpus.iter().enumerate(){map.insert(k.as_str(),i as u64);}
        let start=unsafe{probe_clock()};
        for i in 0..n as usize {
            if mode==0 {result+=map[corpus[i&63].as_str()];}
            else if mode==2 {display(queries[i&1]);}
            else {
                let key=queries[i&1];let missing=map.get(key).ok_or(key);
                assert!(missing.is_err());
                result+=views[i&1].points;
            }
        }
        elapsed=unsafe{probe_clock()}-start;
    } else { unsafe {
        let mut dict=null_mut();
        assert_eq!(pyr_native_strdict_new(&mut dict,64,0),0);
        for (i,k) in corpus.iter().enumerate(){
            assert_eq!(pyr_native_strdict_set(dict,&view(k),i as u64,1,null_mut()),0);
        }
        let start=probe_clock();
        if engine=="native" {result=probe_native(dict,views.as_mut_ptr(),n,mode);}
        else {
            for i in 0..n as usize {
                if mode==2 {pyr_native_strdict_key_error(c"probe.py".as_ptr().cast(),7,&mut views[i&1]);}
                else if mode==0 {
                    let row=pyr_native_strdict_find(dict,&views[i&63]);
                    assert!(row>=0);
                    result+=(*(*dict).entries.add(row as usize)).value;
                } else {
                    assert!(pyr_native_strdict_find(dict,&views[i&1])<0);
                    result+=views[i&1].points;
                }
            }
        }
        elapsed=probe_clock()-start;
        pyr_native_strdict_drop(dict);
    }}
    println!("{result} {elapsed}");
}
struct Fixed([u64;2]);
impl std::hash::BuildHasher for Fixed {
    type Hasher=CanonicalSip;
    fn build_hasher(&self)->Self::Hasher{
        CanonicalSip(SipHasher::new_with_keys(self.0[0],self.0[1]))
    }
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("storage", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--only", choices=("collision", "missing-payload", "diagnostic-output"))
    parser.add_argument("--samples", type=int, default=15)
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    (folder/"src").mkdir(exist_ok=True)
    back = Path(__file__).resolve().parents[2]/"src/backend"
    source = folder/"driver.c"
    source.write_text('#include <sys/types.h>\n' + C_DRIVER)
    subprocess.run(["cc","-D_POSIX_C_SOURCE=200809L","-std=c11","-O2","-I",back,
                    "-c",source,"-o",folder/"driver.o"], check=True)
    (folder/"Cargo.toml").write_text("""[package]
name="strdict-collision-oracle"
version="0.1.0"
edition="2024"
[workspace]
[dependencies]
indexmap="=2.15.0"
[profile.release]
opt-level=2
""")
    (folder/"src/main.rs").write_text(SIP_INDEXMAP + RUST_DRIVER)
    (folder/"build.rs").write_text("\n".join(["fn main() {",
        *[f'println!("cargo:rustc-link-arg={arg}");'
          for arg in (folder/"driver.o", args.storage.resolve(), "-Wl,--wrap=getrandom")], "}"]))
    subprocess.run(["cargo","build","--offline","--release","--target-dir",folder/"target"], cwd=folder, check=True)
    program = folder/"target/release/strdict-collision-oracle"
    engines = ("native", "matched", "indexmap-sip")
    result = {}
    cpu_pin()
    for mode, name, n in ((0, "collision", 4_000_000), (1, "missing-payload", 4_000_000),
                          (2, "diagnostic-output", 160_000)):
        if args.only and args.only != name:
            continue
        smoke = [subprocess.run([program, engine, str(mode),"3","0"], capture_output=True, check=True)
                 for engine in engines]
        assert len({(row.stdout.split()[0], row.stderr) for row in smoke}) == 1
        samples = []
        for trial in range(args.samples):
            order = engines if trial % 2 == 0 else tuple(reversed(engines))
            pair = {engine: list(map(int,subprocess.check_output(
                [program,engine,str(mode),str(n),str(trial%5)],stderr=subprocess.DEVNULL).split()))
                    for engine in order}
            assert len({value[0] for value in pair.values()}) == 1
            samples.append(pair)
        comparisons = {engine:summarize([p[engine][1]/p["native"][1] for p in samples],.90,True)
                       for engine in engines[1:]}
        result[name] = {"iterations":n,"phases":samples,"cpu":comparisons}
        (folder/"results.json").write_text(json.dumps(result,indent=2)+"\n")
        print(name, comparisons, flush=True)


if __name__ == "__main__":
    main()
