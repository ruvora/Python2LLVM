"""Paired release measurements for V166 string dictionaries."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
from textwrap import indent

from benchmark import cpu_pin, rss_probe, run, save, summarize

CASES = [
  [
    "fixed-read",
    220000000,
    "d: dict[str, int] = {\"id\": 5, \"score\": 11}\ns = 0\nfor i in range(n):\n    if s < i:\n        s += d[\"id\"]\n    else:\n        s += d[\"score\"]\nreturn s",
    "let d = [5, 11]; let mut s = 0;\nfor i in 0..n { s += if s < i { d[0] } else { d[1] }; } s"
  ],
  [
    "fixed-update",
    180000000,
    "d: dict[str, int] = {\"id\": 7, \"score\": 89}\nfor i in range(n):\n    if d[\"id\"] < i:\n        d[\"id\"] = d[\"id\"] + 17\n    else:\n        d[\"id\"] = d[\"id\"] - 19\nreturn d[\"id\"]",
    "let mut d = [7, 89];\nfor i in 0..n { d[0] = if d[0] < i { d[0] + 17 } else { d[0] - 19 }; } d[0]"
  ],
  [
    "ascii",
    6000000,
    "d: dict[str, int] = {}\nd[\"xalpha\"] = 5\nd[\"ybeta\"] = 11\nv = 0\nfor i in range(n):\n    if i % 2 == 0:\n        v += d[\"xalpha\"]\n    else:\n        v += d[\"ybeta\"]\nreturn v",
    "let mut d = Map::new(); d.put(\"xalpha\".into(), 5); d.put(\"ybeta\".into(), 11); let mut v=0;\nfor i in 0..n { v += d.get(if i % 2 == 0 { \"xalpha\" } else { \"ybeta\" }); } v"
  ],
  [
    "unicode",
    4200000,
    "d: dict[str, int] = {}\nd[\"éÿ\"] = 5\nd[\"안녕하세요\"] = 11\nd[\"😀🙂\"] = 17\nv = 0\nfor i in range(n):\n    k = i % 3\n    if k == 0:\n        v += d[\"éÿ\"]\n    elif k == 1:\n        v += d[\"안녕하세요\"]\n    else:\n        v += d[\"😀🙂\"]\nreturn v",
    "let mut d=Map::new(); for (k,v) in [(\"éÿ\",5),(\"안녕하세요\",11),(\"😀🙂\",17)] {d.put(k.into(),v);}\nlet mut v=0; for i in 0..n {v += d.get([\"éÿ\",\"안녕하세요\",\"😀🙂\"][(i%3) as usize]);} v"
  ],
  [
    "cross-width",
    6500000,
    "d: dict[str, int] = {}\nd[\"é\"] = 5\nroot = \"some ascii text with a unicode marker 😀é\"\nk = root[-1:]\nv = 0\nfor i in range(n):\n    v += d[k]\nreturn v",
    "let mut d=Map::new(); d.put(\"é\".into(),5);\nlet root = \"some ascii text with a unicode marker 😀é\";\nlet k = &root[root.len() - 2..]; let mut v=0;\nfor _ in 0..n { v += d.get(k); } v"
  ],
  [
    "short-keys",
    750000,
    "d: dict[str, int] = {}\nfor i in range(n):\n    d[letters(i)] = i\nreturn len(d)",
    "let mut d=Map::new(); for i in 0..n { d.put(letters(i),i); } d.len()"
  ],
  [
    "long-lookups",
    600000,
    "d: dict[str, int] = {}\nd[long_key()] = 19\nk = long_key()\nv = 0\nfor i in range(n):\n    v += d[k]\nreturn v",
    "let mut d=Map::new(); d.put(long_key(),19); let k=long_key(); let mut v=0;\nfor _ in 0..n {v += d.get(&k);} v"
  ],
  [
    "dynamic-move",
    550000,
    "d: dict[str, int] = {}\nfor i in range(n):\n    d[letters(i) + \"!\"] = i\nreturn len(d)",
    "let mut d=Map::new(); for i in 0..n { let mut k=letters(i); k.push('!'); d.put(k,i); } d.len()"
  ],
  [
    "duplicate",
    1200000,
    "d: dict[str, int] = {}\nfor i in range(n):\n    d[letters(i % 64)] = i\nreturn len(d)",
    "let mut d=Map::new(); for i in 0..n { d.put(letters(i%64),i); } d.len()"
  ],
  [
    "slice-key",
    800000,
    "d: dict[str, int] = {}\ns = long_key()\nfor i in range(n):\n    k = s[i % 127:i % 127 + 8]\n    d[k] = i\nreturn len(d)",
    "let mut d=Map::new(); let s=long_key();\nfor i in 0..n { let start=(i%127) as usize; d.put(s[start..start+8].into(),i); } d.len()"
  ],
  [
    "delete-reinsert",
    800000,
    "d: dict[str, int] = {}\nfor i in range(128):\n    d[letters(i)] = i\nfor i in range(n):\n    k = letters(i % 128)\n    del d[k]\n    d[k] = i\nv = 0\nfor k in d:\n    v = (v * 7 + d[k]) % 10000019\nreturn v",
    "let mut d=Map::new();\nfor i in 0..128 { d.put(letters(i),i); }\nfor i in 0..n {let k=letters(i%128);d.erase(&k);d.put(k,i);}\nlet mut v=0;d.for_values(|x| {v=(v*7+x)%10000019;}); v"
  ],
  [
    "rehash",
    800000,
    "d: dict[str, int] = {}\nfor i in range(n):\n    d[letters(i) + \"-한😀\"] = i\nv = 0\nfor k in d:\n    v += d[k]\nreturn v",
    "let mut d=Map::new();\nfor i in 0..n {let mut k=letters(i);k.push_str(\"-한😀\");d.put(k,i);}\nlet mut v=0;d.for_values(|x|v+=x);v"
  ],
  [
    "retained",
    600000,
    "v = 0\nfor i in range(n):\n    d: dict[str, int] = {}\n    k = letters(i % 1024)\n    d[k] = i\n    saved = \"\"\n    for current in d:\n        saved = current\n    del d[k]\n    v += len(saved)\nreturn v",
    "let mut v=0; for i in 0..n { let mut d=Map::new();let k=letters(i%1024);d.put(k.clone(),i);\nlet saved=d.first();d.erase(&k);v+=saved.chars().count() as i64;} v"
  ],
  [
    "float",
    4200000,
    "d: dict[str, float] = {}\nd[\"한😀\"] = 0.0\nfor i in range(n):\n    d[\"한😀\"] = d[\"한😀\"] + 0.25\nif d[\"한😀\"] > 1.0:\n    return len(d)\nreturn 0",
    "let mut d=Map::new();d.put(\"한😀\".into(),0.0_f64.to_bits() as i64);\nfor _ in 0..n {let x=f64::from_bits(d.get(\"한😀\") as u64)+0.25;d.put(\"한😀\".into(),x.to_bits() as i64);}\nif f64::from_bits(d.get(\"한😀\") as u64)>1.0 {d.len()} else {0}"
  ],
  [
    "many-live",
    180000,
    "a: dict[str, int] = {}\nb: dict[str, int] = {}\nc: dict[str, int] = {}\nd: dict[str, int] = {}\nfor i in range(n):\n    k = letters(i)\n    a[k + \"a\"] = i\n    b[k + \"b\"] = i\n    c[k + \"c\"] = i\n    d[k + \"d\"] = i\nreturn len(a) + len(b) + len(c) + len(d)",
    "let mut maps=[Map::new(),Map::new(),Map::new(),Map::new()];\nfor i in 0..n {let k=letters(i);for (m, suffix) in maps.iter_mut().zip(['a','b','c','d']) {\nlet mut x=k.clone(); x.push(suffix);m.put(x,i);}}\nmaps.iter().map(Map::len).sum()"
  ],
  [
    "ordered-update",
    5500000,
    "d: dict[str, int] = {}\nfor i in range(128):\n    d[letters(i)] = i\nfor j in range(n // 128):\n    for k in d:\n        d[k] = d[k] + 1\nreturn d[letters(13)]",
    "let mut d=Map::new(); for i in 0..128 {d.put(letters(i),i);}\nfor _ in 0..(n/128) {d.increment();} d.get(&letters(13))"
  ]
]

ALPHABET = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_+"
LONG_ASCII = "the quick brown fox " * 96
LONG_POOL = ALPHABET * 32
LONG_CASES = [
    ["long-independent-invocations", 180000,
     "v = 0\nfor i in range(n):\n    v += long_once(3 + i % 2)\nreturn v",
     "let mut v=0; for i in 0..n {v+=long_once(3+i%2);} v"],
    ["long-random", 160000,
     "s = long_pool()\nd: dict[str, int] = {}\n"
     "for i in range(64):\n    d[s[i:i + 1920]] = i\nv = 0\nstate = 7\nfor i in range(n):\n"
     "    state = (state * 1103515245 + 12345) % 2147483648\n"
     "    k = state // 33554432\n    v += d[s[k:k + 1920]]\nreturn v",
     "let s=long_pool();let mut d=Map::new();for i in 0..64 {d.put(s[i..i+1920].into(),i as i64);}"
     "let mut v=0;let mut state=7_i64;for _ in 0..n{state=(state*1103515245+12345)%2147483648;"
     "let k=(state/33554432) as usize;v+=d.get(&s[k..k+1920]);} v"],
    ["long-invariant-groups", 500000,
     "s = long_pool()\na = s[:1920]\nb = s[1:1921]\nd: dict[str, int] = {}\nd[a] = 19\nd[b] = 23\nv = 0\n"
     "for i in range(n):\n    if i % 2 == 0:\n        key = a\n    else:\n        key = b\n"
     "    for j in range(64):\n        v += d[key]\nreturn v",
     "let s=long_pool(); let a=&s[..1920];let b=&s[1..1921];let mut d=Map::new();"
     "d.put(a.into(),19);d.put(b.into(),23);let mut v=0;"
     "for i in 0..n {let k=if i%2==0{a}else{b};let value=d.get(k); for _ in 0..64{v+=value;}} v"],
    *[
        [name, 160000,
         "s = long_pool()\nd: dict[str, int] = {}\n"
         "for i in range(64):\n    d[s[i:i + 1920]] = i\nv = 0\nfor i in range(n):\n"
         f"    k = {pyr_index}\n    v += d[s[k:k + 1920]]\nreturn v",
         "let s=long_pool();let mut d=Map::new();for i in 0..64 {d.put(s[i..i+1920].into(),i as i64);}"
         f"let mut v=0;for i in 0..n{{let k=({rust_index}) as usize;v+=d.get(&s[k..k+1920]);}} v"]
        for name, pyr_index, rust_index in (
            ("long-sequential", "i % 64", "i % 64"),
            ("long-permuted", "(i * 37 + i // 64) % 64", "(i * 37 + i / 64) % 64"),
        )
    ],
]
PY_HELPER = f"""def letters(x: int) -> str:
    alphabet = {ALPHABET!r}
    return alphabet[x % 64] + alphabet[(x // 64) % 64] + alphabet[(x // 4096) % 64] + alphabet[(x // 262144) % 64]

def long_key() -> str:
    return {LONG_ASCII!r}

def long_pool() -> str:
    return {LONG_POOL!r}

"""
RUST_HELPER = f"""fn letters(x: i64) -> String {{
    let a = b"{ALPHABET}";
    String::from_utf8(vec![a[(x%64) as usize],a[((x/64)%64) as usize],
        a[((x/4096)%64) as usize],a[((x/262144)%64) as usize]]).unwrap()
}}
fn long_key() -> String {{ "{LONG_ASCII}".to_owned() }}
fn long_pool() -> &'static str {{ "{LONG_POOL}" }}
"""
LONG_PY_HELPER = """def long_once(repetitions: int) -> int:
    d: dict[str, int] = {}
    d[long_key()] = 19
    key = long_key()
    total = 0
    for i in range(repetitions):
        total += d[key]
    return total

"""
LONG_RUST_HELPER = """
fn long_once(repetitions:i64)->i64 {
    let mut d=Map::new(); d.put(long_key(),19); let key=long_key();
    let mut total=0; for _ in 0..repetitions {total+=d.get(&key);} total
}
"""
PRACTICAL = """
use indexmap::IndexMap;
struct Map(IndexMap<String,i64>);
impl Map {
    fn new()->Self {Self(IndexMap::new())}
    fn len(&self)->i64 {self.0.len() as i64}
    fn put(&mut self,k:String,v:i64) {self.0.insert(k,v);}
    fn erase(&mut self,k:&str) {self.0.shift_remove(k).unwrap();}
    fn get(&self,k:&str)->i64 {self.0[k]}
    fn for_values(&self,mut f:impl FnMut(i64)) {for &v in self.0.values() {f(v);}}
    fn first(&self)->String {self.0.get_index(0).unwrap().0.clone()}
    fn increment(&mut self) {for v in self.0.values_mut() {*v+=1;}}
}
"""
SIP_INDEXMAP = """
#![allow(deprecated)]
use std::hash::{BuildHasherDefault, Hash, Hasher, SipHasher};
use std::io::Read;
use std::sync::OnceLock;

struct CanonicalSip(SipHasher);
impl Default for CanonicalSip {
    fn default() -> Self {
        static SEED: OnceLock<[u8; 16]> = OnceLock::new();
        let seed=SEED.get_or_init(|| {
            let mut seed=[0;16];
            std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut seed).unwrap();
            seed
        });
        Self(SipHasher::new_with_keys(u64::from_le_bytes(seed[..8].try_into().unwrap()),
                                     u64::from_le_bytes(seed[8..].try_into().unwrap())))
    }
}
impl Hasher for CanonicalSip {
    fn finish(&self)->u64 {self.0.finish()}
    fn write(&mut self, bytes:&[u8]) {self.0.write(bytes);}
    // The only hashed key type is str. Its prefix-free marker is not one of
    // the bytes in the canonical UTF-8 stream used by the native table.
    fn write_u8(&mut self, byte:u8) {assert_eq!(byte,0xff);}
}
fn verify_sip() {
    let key0=0x0706050403020100;
    let key1=0x0f0e0d0c0b0a0908;
    for (i,expected) in [0x726fdb47dd0e0e31,0x74f839c593dc67fd,
                          0x0d6c8009d9a94f5a,0x85676696d7fb7e2d].iter().enumerate() {
        let data=[0,1,2];
        let mut hash=CanonicalSip(SipHasher::new_with_keys(key0,key1));
        std::str::from_utf8(&data[..i]).unwrap().hash(&mut hash);
        assert_eq!(hash.finish(),*expected);
    }
}
"""
MATCHED = """
use std::ffi::c_void;
use std::ptr::{null_mut,NonNull};
#[repr(C)] struct View {data:*const u8,points:u64,kind:u64,aux:u64,owner:*mut c_void}
#[repr(C)] struct Entry {data:*const u8,extent:u64,owner:*mut c_void,value:i64}
#[repr(C)] struct Dict {buckets:*mut u32,entries:*mut Entry,live:*mut u8,len:u64,
    entry_len:u64,entry_cap:u64,bucket_cap:u64,bucket_used:u64}
unsafe extern "C" {
    fn pyr_native_strdict_new(out:*mut *mut Dict,capacity:u64,shared:u64)->i32;
    fn pyr_native_strdict_drop(d:*mut Dict);
    fn pyr_native_strdict_find(d:*const Dict,k:*const View)->i64;
    fn pyr_native_strdict_set(d:*mut Dict,k:*const View,v:i64,is_static:u64,owner:*mut *mut c_void)->i32;
    fn pyr_native_strdict_delete(d:*mut Dict,k:*const View)->i32;
    fn pyr_native_strdict_next(d:*const Dict,previous:i64)->i64;
    fn free(p:*mut c_void);
    fn pyr_native_strdict_key(out:*mut View,d:*const Dict,index:u64)->i32;
}
fn view(k:&str)->View {
    View {data:k.as_ptr(),points:if k.is_empty(){0}else{1},kind:16,aux:k.len() as u64,owner:null_mut()}
}
struct Map(NonNull<Dict>);
impl Drop for Map { fn drop(&mut self) { unsafe { pyr_native_strdict_drop(self.0.as_ptr()) } } }
impl Map {
    fn new()->Self {
        let mut out=null_mut();
        assert_eq!(unsafe{pyr_native_strdict_new(&mut out,0,0)},0);
        Self(NonNull::new(out).unwrap())
    }
    fn len(&self)->i64 {unsafe{self.0.as_ref().len as i64}}
    fn put(&mut self,k:String,v:i64) {
        assert_eq!(unsafe{pyr_native_strdict_set(self.0.as_ptr(),&view(&k),v,0,null_mut())},0);
    }
    fn erase(&mut self,k:&str) {assert_eq!(unsafe {pyr_native_strdict_delete(self.0.as_ptr(),&view(k))},0);}
    fn get(&self,k:&str)->i64 {
        let row=unsafe{pyr_native_strdict_find(self.0.as_ptr(),&view(k))};
        assert!(row>=0);unsafe{(*self.0.as_ref().entries.add(row as usize)).value}
    }
    fn for_values(&self,mut f:impl FnMut(i64)) {
        let d=unsafe{self.0.as_ref()};
        let mut row=-1;
        loop {row=unsafe{pyr_native_strdict_next(d,row)};if row<0{break}
            f(unsafe{(*d.entries.add(row as usize)).value});}
    }
    fn first(&self)->String {
        let mut out=std::mem::MaybeUninit::<View>::uninit();
        unsafe {
            assert_eq!(pyr_native_strdict_key(out.as_mut_ptr(),self.0.as_ptr(),0),0);
            let k=out.assume_init();
            assert_eq!(k.kind,16);
            let owned=std::str::from_utf8(std::slice::from_raw_parts(k.data,k.aux as usize)).unwrap().to_owned();
            free(k.owner);owned
        }
    }
    fn increment(&mut self) {
        let d=unsafe{self.0.as_ref()};
        let mut row=-1;
        loop{row=unsafe{pyr_native_strdict_next(d,row)};if row<0{break}
            unsafe{(*d.entries.add(row as usize)).value+=1;}}
    }
}
"""


def check(args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def build(folder, compiler, selected, sip_indexmap=False, control_cases=CASES, source_directory=None):
    supplemental = control_cases is LONG_CASES
    py_helpers = PY_HELPER + (LONG_PY_HELPER if supplemental else "")
    rust_helpers = RUST_HELPER + (LONG_RUST_HELPER if supplemental else "")
    for name, _, py, _ in selected:
        src = (source_directory or folder) / f"{name}.py"
        if source_directory is None:
            src.write_text(py_helpers + "def kernel(n: int) -> int:\n" + indent(py, "    ")
                           + "\nprint(kernel(int(input())))\n")
        check([compiler, "build", src, "-O2", "-o", folder / name])
    bodies = "\n".join(f"fn f_{name.replace('-', '_')}(n:i64)->i64 {{\n{rust}\n}}"
                        for name, _, _, rust in control_cases)
    branches = "\n".join(f'"{name}" => f_{name.replace("-", "_")}(n),' for name, *rest in control_cases)
    entry = """
fn main() {
    let mut input=String::new();std::io::stdin().read_line(&mut input).unwrap();
    let n=input.trim().parse().unwrap(); let case=std::env::args().nth(1).unwrap();
    let value=match case.as_str(){""" + branches + """_=>unreachable!()};println!("{value}");
}
"""
    crate = folder / "control"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    (crate / "Cargo.toml").write_text("""[package]
name="strdict-control"
version="0.1.0"
edition="2024"
[workspace]
[dependencies]
indexmap="=2.15.0"
[profile.release]
opt-level=2
overflow-checks=true
""")
    (crate / "src/main.rs").write_text(PRACTICAL + rust_helpers + bodies + entry)
    if sip_indexmap:
        source = crate / "src/bin/indexmap-sip.rs"
        source.parent.mkdir(exist_ok=True)
        engine = PRACTICAL.replace("IndexMap<String,i64>", "IndexMap<String,i64,BuildHasherDefault<CanonicalSip>>")
        engine = engine.replace("IndexMap::new()", "IndexMap::default()")
        source.write_text(SIP_INDEXMAP + engine + rust_helpers + bodies +
                          entry.replace("fn main() {", "fn main() {\n    verify_sip();"))
    check(["cargo","build","--offline","--release","--target-dir",crate/"target"], cwd=crate)
    objects = [folder/f"{name}.strdict.o" for name, *_ in selected if (folder/f"{name}.strdict.o").exists()]
    if not objects:
        source = folder/"support-probe.py"
        source.write_text('d: dict[str, int] = {}\nd["key"] = int(input())\nprint(len(d))\n')
        check([compiler, "build", source, "-O2", "-o", folder/"support-probe"])
        objects = [folder/"support-probe.strdict.o"]
    support = objects[0]
    support_digest = hashlib.sha256(support.read_bytes()).hexdigest()
    assert all(hashlib.sha256(obj.read_bytes()).hexdigest() == support_digest for obj in objects)
    source = folder / "matched.rs"
    source.write_text(MATCHED + rust_helpers + bodies + entry)
    matched = folder / "matched"
    check(["rustc","--edition=2024","-Copt-level=2","-Coverflow-checks=yes",
           f"-Clink-arg={support}",source,"-o",matched])
    controls = {"indexmap": crate / "target/release/strdict-control", "matched": matched}
    if sip_indexmap:
        controls["indexmap-sip"] = crate / "target/release/indexmap-sip"
    return controls, support_digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--samples", type=int, default=15)
    parser.add_argument("--only", action="append")
    parser.add_argument("--iterations", action="append", default=[], metavar="CASE=COUNT")
    parser.add_argument("--quick", action="store_true")
    parser.add_argument("--cpu-only", action="store_true", help="repeat CPU without repeating the archived RSS run")
    parser.add_argument("--source-directory", type=Path, help="reuse the archived absolute source paths")
    parser.add_argument("--long-suite", action="store_true", help="measure supplemental long-key cases")
    parser.add_argument("--sip-indexmap", action="store_true")
    opts=parser.parse_args()
    folder=opts.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    control_cases = LONG_CASES if opts.long_suite else CASES
    selected=[row for row in control_cases if not opts.only or row[0] in opts.only]
    assert selected
    iterations = {}
    for override in opts.iterations:
        name, sep, count = override.partition("=")
        if not sep or name not in {row[0] for row in selected} or not count.isdecimal() or int(count) <= 0:
            parser.error(f"expected a selected case and a positive iteration count: {override}")
        iterations[name] = int(count)
    source_directory = opts.source_directory.resolve() if opts.source_directory else None
    controls, support_digest = build(folder,opts.compiler.resolve(),selected,opts.sip_indexmap,control_cases,source_directory)
    probe=folder/"peak-rss"
    if not opts.cpu_only:
        check(["cc","-O2",Path(__file__).with_name("peak_rss.c"),"-o",probe])
    report={"cpu":cpu_pin(),"samples":opts.samples,"storage_sha256":support_digest,
            "compiler_sha256":hashlib.sha256(opts.compiler.read_bytes()).hexdigest(),"cases":{}}
    for name,n,_,_ in selected:
        n = iterations.get(name, n)
        if opts.quick:
            n=max(1024,n//20)
        bins={"native":[folder/name], **{key: [app, name] for key, app in controls.items()}}
        trials,peaks=[],[]
        for i in range(opts.samples):
            order=tuple(bins) if i%2==0 else tuple(reversed(bins))
            pair={key:[run(bins[key],size) for size in (0,n)] for key in order}
            for index in range(2):
                outcome={(row[index]["status"],row[index]["output"]) for row in pair.values()}
                assert len(outcome)==1 and next(iter(outcome))[0]==0, (name,pair)
            trials.append(pair)
            if not opts.cpu_only:
                peaks.append({key:rss_probe(probe,bins[key],n) for key in order})
        times={key:[row[key][1]["cpu_ns"]-row[key][0]["cpu_ns"] for row in trials] for key in bins}
        rss={key:[row[key]["peak_rss_kib"] for row in peaks] for key in bins}
        metrics={}
        for key in controls:
            cpu=summarize([a/b for a,b in zip(times[key],times["native"])],.90,True) \
                if min(times[key]+times["native"])>=20_000_000 else {"verdict":"MEASUREMENT_UNRESOLVED"}
            metrics[key]={"cpu":cpu}
            if peaks:
                metrics[key]["rss"]=summarize([a/b for a,b in zip(rss["native"],rss[key])],1.20,False)
        report["cases"][name]={"n":n,"cpu":trials,"rss":peaks,"metrics":metrics,
                               "cpu_median_ns":{key:statistics.median(v) for key,v in times.items()},
                               "elf_sha256":hashlib.sha256((folder/name).read_bytes()).hexdigest()}
        save(folder/"results.json",report)
        print(name,json.dumps(metrics),flush=True)


if __name__ == "__main__":
    main()
