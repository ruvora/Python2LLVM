use indexmap::{IndexMap, map::raw_entry_v1::RawEntryApiV1};
use std::collections::hash_map::RandomState;
use std::ffi::c_void;
use std::hash::BuildHasher;
use std::hint::black_box;
use std::ptr::null_mut;

const KEYS: usize = 64;
const MAX_LEN: usize = 1920;
const LOOKUPS: usize = 64_000;
const ASCII: u64 = 9;
const INDEXED: u64 = 17;

struct FixedSip(u64, u64);

impl BuildHasher for FixedSip {
    type Hasher = CanonicalSip;

    fn build_hasher(&self) -> Self::Hasher {
        CanonicalSip(SipHasher::new_with_keys(self.0, self.1))
    }
}

#[repr(C)]
struct View {
    data: *const u8,
    points: u64,
    kind: u64,
    auxiliary: u64,
    owner: *mut c_void,
}

#[repr(C)]
struct IndexedRoot {
    body: *const u8,
    offsets: *const u32,
    points: u64,
    bytes: u64,
    offset_width: u64,
}

unsafe extern "C" {
    fn phase_clock() -> u64;
    fn pyr_native_strdict_new(out: *mut *mut c_void, reserve: u64, shared: u64) -> i32;
    fn pyr_native_strdict_drop(dict: *mut c_void);
    fn pyr_native_strdict_set(
        dict: *mut c_void,
        view: *const View,
        value: u64,
        stable: u64,
        owner: *mut *mut c_void,
    ) -> i32;
    fn pyr_native_strdict_find(dict: *const c_void, view: *const View) -> i64;
    fn pyr_native_strdict_find_parts(
        dict: *const c_void,
        data: *const u8,
        points: u64,
        kind: u64,
        auxiliary: u64,
    ) -> i64;
    fn pyr_native_strdict_find_static_parts(
        dict: *const c_void,
        data: *const u8,
        points: u64,
        kind: u64,
        auxiliary: u64,
    ) -> i64;
}

fn clock() -> u64 {
    unsafe { phase_clock() }
}

fn timed(
    trial: usize,
    phase_count: usize,
    mut operation: impl FnMut(usize, usize) -> u64,
) -> Vec<u64> {
    let mut times = vec![0; phase_count];
    for round in 0..phase_count {
        let phase = (round + trial) % phase_count;
        let start = clock();
        let mut result = 0_u64;
        for i in 0..LOOKUPS {
            let key = (i * 37 + i / KEYS) % KEYS;
            result = result.wrapping_add(operation(phase, key));
        }
        times[phase] = clock() - start;
        black_box(result);
    }
    times
}

fn map_phases<S: BuildHasher>(engine: &str, trial: usize, keys: &[&str], hasher: S) {
    let mut map = IndexMap::with_capacity_and_hasher(KEYS, hasher);
    for (i, &key) in keys.iter().enumerate() {
        map.insert(key, i as u64);
    }
    let copies: Vec<_> = keys.iter().map(|key| key.to_string()).collect();
    let hashes: Vec<_> = keys.iter().map(|k| map.hasher().hash_one(k)).collect();
    let times = timed(trial, 4, |phase, i| {
        let key = keys[i];
        match phase {
            0 => map.hasher().hash_one(key),
            1 => {
                *map.raw_entry_v1()
                    .from_hash(hashes[i], |k| *k == key)
                    .unwrap()
                    .1
            }
            2 => (black_box(key) == black_box(copies[i].as_str())) as u64,
            3 => map[key],
            _ => unreachable!(),
        }
    });
    assert_eq!(map.len(), KEYS);
    println!(
        "{engine},{},{trial},{},{},{},{}",
        keys[0].len(),
        times[0],
        times[1],
        times[2],
        times[3]
    );
}

fn abi_phases(trial: usize, keys: &[&'static str], body: &'static str) {
    let offsets: Vec<u32> = (0..body.len() as u32).step_by(64).collect();
    let root = IndexedRoot {
        body: body.as_ptr(),
        offsets: offsets.as_ptr(),
        points: body.len() as u64,
        bytes: body.len() as u64,
        offset_width: 4,
    };
    let views: Vec<_> = keys
        .iter()
        .map(|key| View {
            data: key.as_ptr(),
            points: key.len() as u64,
            kind: ASCII,
            auxiliary: key.len() as u64,
            owner: null_mut(),
        })
        .collect();
    let mut dict = null_mut();
    unsafe {
        assert_eq!(pyr_native_strdict_new(&mut dict, KEYS as u64, 0), 0);
        for (i, view) in views.iter().enumerate() {
            assert_eq!(
                pyr_native_strdict_set(dict, view, i as u64, 2, null_mut()),
                0
            );
            assert_eq!(
                pyr_native_strdict_find_parts(
                    dict,
                    std::ptr::from_ref(&root).cast(),
                    view.points,
                    INDEXED,
                    i as u64,
                ),
                i as i64
            );
        }
        let times = timed(trial, 4, |phase, i| {
            let view = &views[i];
            let row = match phase {
                0 => pyr_native_strdict_find(dict, view),
                1 => pyr_native_strdict_find_parts(
                    dict,
                    view.data,
                    view.points,
                    view.kind,
                    view.auxiliary,
                ),
                2 => pyr_native_strdict_find_parts(
                    dict,
                    std::ptr::from_ref(&root).cast(),
                    view.points,
                    INDEXED,
                    i as u64,
                ),
                3 => pyr_native_strdict_find_static_parts(
                    dict,
                    view.data,
                    view.points,
                    view.kind,
                    view.auxiliary,
                ),
                _ => unreachable!(),
            };
            row as u64
        });
        println!(
            "abi,{},{trial},{},{},{},{}",
            keys[0].len(),
            times[0],
            times[1],
            times[2],
            times[3]
        );
        pyr_native_strdict_drop(dict);
    }
}

fn main() {
    verify_sip();
    let body: String = (0..MAX_LEN + KEYS)
        .map(|i| (b' ' + (i % 81) as u8) as char)
        .collect();
    // The FFI memo is allowed to outlive any individual table.
    let body: &'static str = Box::leak(body.into_boxed_str());
    println!(
        "engine,bytes,seed_or_trial,hash_or_carrier_ns,prehashed_or_direct_ns,equal_or_indexed_ns,full_or_memo_ns"
    );
    for trial in 0..7 {
        for length in [4, 192, MAX_LEN] {
            let keys: Vec<_> = (0..KEYS).map(|i| &body[i..i + length]).collect();
            map_phases("indexmap", trial, &keys, RandomState::new());
            map_phases(
                "indexmap-sip",
                trial,
                &keys,
                FixedSip(
                    0x74b2a0c3d3a8110d + trial as u64,
                    0x2a55833528fe1cd7 - trial as u64,
                ),
            );
            abi_phases(trial, &keys, &body);
        }
    }
}
