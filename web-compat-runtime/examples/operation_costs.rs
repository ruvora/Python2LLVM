//! Independent owner-thread CPU timings for the primitives used by sequence access.

use pyrustc_web_compat_runtime::{CallArgs, Heap, ObjectHandle, Value, get_item, length};
use serde_json::{Value as Json, json};
use std::{hint::black_box, time::Instant};

#[cfg(target_os = "linux")]
fn thread_cpu_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) }, 0);
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[cfg(windows)]
fn thread_cpu_ns() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime { low: u32, high: u32 }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn GetThreadTimes(thread: *mut std::ffi::c_void, created: *mut FileTime, exited: *mut FileTime,
                          kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    assert_ne!(unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) }, 0);
    let units = |time: FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
    (units(kernel) + units(user)) * 100
}

#[cfg(not(any(target_os = "linux", windows)))]
fn thread_cpu_ns() -> u64 {
    panic!("this test requires an owner-thread CPU clock")
}

fn repetitions(mut operation: impl FnMut(), count: usize) -> Json {
    for _ in 0..4096 { operation(); }
    let mut rows = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let cpu = thread_cpu_ns();
        for _ in 0..count { operation(); }
        let cpu = thread_cpu_ns() - cpu;
        rows.push(json!({"thread_cpu_ns": cpu, "wall_ns": start.elapsed().as_nanos()}));
    }
    json!(rows)
}

fn main() {
    let mut heap = Heap::new();
    let index = Value::from(13_i64);
    let values: Vec<_> = (0..4096_i64).map(Value::from).collect();
    let list = heap.list(values).unwrap();
    let receiver = Value::Object(list);
    let _root = heap.root(receiver.clone()).unwrap();
    let builtin = heap.lookup_builtin("len").unwrap().unwrap();
    let len = builtin.get().unwrap();
    let globals = heap.module("operation_costs").unwrap();
    let _globals = heap.root(Value::Object(globals)).unwrap();
    let mut arguments = CallArgs::default();
    arguments.positional(receiver.clone());
    let handles = |handle: ObjectHandle| black_box(handle);
    let n = 1_000_000;
    let mut cases = serde_json::Map::new();
    macro_rules! case {
        ($name:literal, $expr:expr) => {
            cases.insert($name.into(), repetitions(|| { black_box($expr); }, n));
        };
    }
    case!("loop", black_box(13_i64));
    case!("value_clone_int", black_box(&index).clone());
    case!("handle_validate", heap.validate(black_box(&receiver)).unwrap());
    case!("handle_kind", heap.kind(handles(list)).unwrap());
    case!("root_scalar", heap.root(black_box(&index).clone()).unwrap());
    case!("root_object", heap.root(black_box(&receiver).clone()).unwrap());
    case!("get_item", get_item(&heap, black_box(&receiver).clone(), black_box(&index).clone()).unwrap());
    case!("length", length(&heap, black_box(&receiver)).unwrap());
    case!("load_global_len", heap.load_global(handles(globals), black_box("len")).unwrap());
    case!("call_builtin_len", heap.call_value(black_box(&len).clone(), black_box(&arguments).clone()).unwrap());
    println!("{}", json!({"iterations": n, "cases": cases}));
}
