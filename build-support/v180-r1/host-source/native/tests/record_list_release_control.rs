//! Rust workloads for V169. The matched arm uses the native descriptor and C
//! growth policy. Both arms perform the same logical operations and share the
//! workload bodies below.
use std::cell::Cell;
use std::io;

type Record = Cell<i64>;

#[cfg(not(matched))]
type Owner = std::rc::Rc<Record>;

#[cfg(matched)]
mod matched {
    use super::Record;
    use std::ffi::c_void;
    use std::marker::PhantomData;
    use std::ops::Deref;
    use std::ptr;

    #[repr(C)]
    struct Header { owners: CellCount, record: Record }
    type CellCount = std::cell::Cell<u64>;

    #[repr(C)]
    struct Descriptor { data: *mut u8, len: u64, cap: u64 }
    extern "C" {
        fn pyr_native_list_new(out: *mut *mut Descriptor, count: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_reserve_one(list: *mut Descriptor, stride: u64) -> i32;
        fn pyr_native_list_drop(list: *mut Descriptor);
        fn pyr_native_record_list_drop(list: *mut Descriptor, shared_elements: u64, shared_list: u64);
        fn pyr_native_record_list_slice(out: *mut *mut Descriptor, source: *const Descriptor,
            lower: i64, upper: i64, step: u64, shared_list: u64) -> i32;
        fn malloc(size: usize) -> *mut c_void;
        fn free(value: *mut c_void);
    }

    pub struct Owner(*mut Record);

    impl Owner {
        pub fn new(record: Record) -> Self {
            unsafe {
                let value = malloc(size_of::<Header>()).cast::<Header>();
                assert!(!value.is_null());
                value.write(Header { owners: CellCount::new(1), record });
                Self(&mut (*value).record)
            }
        }
        fn header(&self) -> *mut Header { unsafe { self.0.cast::<u64>().sub(1).cast() } }
    }

    impl Deref for Owner {
        type Target = Record;
        fn deref(&self) -> &Record { unsafe { &*self.0 } }
    }

    impl Clone for Owner {
        fn clone(&self) -> Self {
            let owners = unsafe { &(*self.header()).owners };
            owners.set(owners.get() + 1);
            Self(self.0)
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe {
                let owners = &(*self.header()).owners;
                owners.set(owners.get() - 1);
                if owners.get() == 0 { free(self.header().cast()); }
            }
        }
    }

    pub struct Slots<T> { desc: *mut Descriptor, item: PhantomData<T> }
    const SHARED_LIST: bool = cfg!(any(replacement, pop_last, pop_middle, slice, retained, calls, distinct, many));

    impl<T> Slots<T> {
        pub fn new(capacity: usize) -> Self {
            assert_eq!(size_of::<T>(), 8);
            let mut desc = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_list_new(&mut desc, capacity as u64, 8, SHARED_LIST as u64), 0); }
            Self { desc, item: PhantomData }
        }
        pub fn len(&self) -> usize { unsafe { (*self.desc).len as usize } }
        fn pointer(&self) -> *mut T { unsafe { (*self.desc).data.cast() } }
        pub fn push(&mut self, value: T) {
            unsafe {
                let len = (*self.desc).len;
                if len == (*self.desc).cap {
                    assert_eq!(pyr_native_list_reserve_one(self.desc, 8), 0);
                }
                self.pointer().add(len as usize).write(value);
                (*self.desc).len = len + 1;
            }
        }
        pub fn remove(&mut self, index: usize) -> T {
            let len = self.len();
            assert!(index < len);
            unsafe {
                let slot = self.pointer().add(index);
                let value = slot.read();
                ptr::copy(slot.add(1), slot, len - index - 1);
                (*self.desc).len -= 1;
                value
            }
        }
        pub fn pop(&mut self) -> T { self.remove(self.len() - 1) }
        pub fn get(&self, index: usize) -> &T {
            assert!(index < self.len());
            unsafe { &*self.pointer().add(index) }
        }
        pub fn set(&mut self, index: usize, value: T) {
            assert!(index < self.len());
            unsafe { drop(self.pointer().add(index).replace(value)); }
        }
        pub fn copy(&self, start: usize, stop: usize) -> Self where T: Clone {
            assert!(SHARED_LIST);
            let mut desc = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_record_list_slice(&mut desc, self.desc, start as i64, stop as i64, 1, 1), 0); }
            Self { desc, item: PhantomData }
        }
    }

    impl<T> Drop for Slots<T> {
        fn drop(&mut self) {
            unsafe {
                if SHARED_LIST { pyr_native_record_list_drop(self.desc, 1, 1); }
                else { pyr_native_list_drop(self.desc); }
            }
        }
    }
}

#[cfg(matched)]
use matched::{Owner, Slots};

#[cfg(not(matched))]
struct Slots<T>(Vec<T>);

#[cfg(not(matched))]
impl<T> Slots<T> {
    fn new(capacity: usize) -> Self { Self(Vec::with_capacity(capacity)) }
    fn len(&self) -> usize { self.0.len() }
    fn push(&mut self, value: T) { self.0.push(value); }
    fn remove(&mut self, index: usize) -> T { self.0.remove(index) }
    fn pop(&mut self) -> T { self.0.pop().unwrap() }
    fn get(&self, index: usize) -> &T { &self.0[index] }
    fn set(&mut self, index: usize, value: T) { self.0[index] = value; }
    fn copy(&self, start: usize, stop: usize) -> Self where T: Clone { Self(self.0[start..stop].to_vec()) }
}

fn record(value: i64) -> Owner { Owner::new(Cell::new(value)) }

fn replace(list: &mut Slots<Owner>, index: usize, source: &Owner) {
    if !std::ptr::eq(&**list.get(index), &**source) { list.set(index, source.clone()); }
}

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    println!("{}", exercise(input.trim().parse().unwrap()));
}

#[cfg(fixed)]
fn exercise(n: usize) -> i64 {
    let mut state = 7_i64;
    for i in 0..n as i64 {
        let a = Cell::new(i % 17);
        let b = Cell::new(state % 31);
        let slots = [&a, &b];
        slots[0].set(slots[1].get() + 1);
        state = (state * 17 + slots[0].get() + i % 13) % 251;
    }
    state
}

#[cfg(any(sequential, random_read))]
fn exercise(n: usize) -> i64 {
    let roots = [Cell::new(13), Cell::new(19)];
    let mut list = Slots::new(0);
    for i in 0..n { list.push(&roots[i % 2]); }
    let mut state = 17_i64;
    (0..n).map(|i| {
        let index = if cfg!(random_read) {
            state = (state * 48271) % 2147483647;
            state as usize % n
        } else { i };
        list.get(index).get()
    }).sum()
}

#[cfg(alias)]
fn exercise(n: usize) -> i64 {
    fn bump(xs: &Slots<&Record>, alias: &Record, i: usize) -> i64 {
        let item = xs.get(i % 2);
        item.set(item.get() + 1);
        alias.get()
    }
    let a = Cell::new(13);
    let b = Cell::new(19);
    let mut xs = Slots::new(2);
    xs.push(&a);
    xs.push(&b);
    (0..n).map(|i| bump(&xs, &a, i)).sum()
}

#[cfg(replacement)]
fn exercise(n: usize) -> i64 {
    let a = record(13);
    let b = record(19);
    let mut xs = Slots::new(2);
    xs.push(a.clone());
    xs.push(b.clone());
    let mut total = 0;
    for i in 0..n {
        let source = if i % 2 == 0 { &a } else { &b };
        // The self-assignment at index one has identical source and destination.
        replace(&mut xs, 0, source);
        total += xs.get(0).get();
    }
    total
}

#[cfg(any(pop_last, pop_middle))]
fn exercise(n: usize) -> i64 {
    let a = record(13);
    let b = record(19);
    let mut xs = Slots::new(0);
    for i in 0..16 { xs.push(if i % 2 == 0 { a.clone() } else { b.clone() }); }
    let mut total = 0;
    for i in 0..n {
        let saved = if cfg!(pop_middle) { xs.remove(5) } else { xs.pop() };
        xs.push(if i % 2 == 0 { a.clone() } else { b.clone() });
        total += saved.get();
    }
    total
}

#[cfg(slice)]
fn exercise(n: usize) -> i64 {
    let a = record(13);
    let b = record(19);
    let mut xs = Slots::new(0);
    for i in 0..64 { xs.push(if i % 2 == 0 { a.clone() } else { b.clone() }); }
    let mut total = 0;
    for i in 0..n {
        let start = i % 32;
        let mut copied = xs.copy(start, start + 8);
        replace(&mut copied, 0, &b);
        total += copied.get(0).get() + xs.get(start).get();
    }
    total
}

#[cfg(iteration)]
fn exercise(n: usize) -> i64 {
    let records = [13, 19, 23, 29].map(Cell::new);
    let mut total = 0;
    for _ in 0..n {
        let mut xs = Slots::new(3);
        for item in &records[..3] { xs.push(item); }
        let mut i = 0;
        while i < xs.len() {
            let item = *xs.get(i);
            if std::ptr::eq(item, &records[0]) {
                xs.remove(0);
                xs.push(&records[3]);
            }
            total += item.get();
            i += 1;
        }
    }
    total
}

#[cfg(retained)]
fn exercise(n: usize) -> i64 {
    let mut total = 0;
    for i in 0..n {
        let saved = {
            let mut xs = Slots::new(2);
            xs.push(record(i as i64 % 31));
            xs.push(record(23));
            xs.get(i % 2).clone()
        };
        total += saved.get();
    }
    total
}

#[cfg(calls)]
fn exercise(n: usize) -> i64 {
    fn forward(xs: &Slots<Owner>) -> &Slots<Owner> { xs }
    fn selected(xs: &Slots<Owner>, i: usize) -> Owner { xs.get(i).clone() }
    let mut xs = Slots::new(2);
    xs.push(record(13));
    xs.push(record(19));
    (0..n).map(|i| selected(forward(&xs), i % 2).get()).sum()
}

#[cfg(any(distinct, many))]
fn exercise(n: usize) -> i64 {
    let mut a = Slots::new(0);
    let mut b = Slots::new(0);
    let mut c = Slots::new(0);
    let mut d = Slots::new(0);
    for i in 0..n {
        let item = record(i as i64 % 31);
        a.push(item.clone());
        b.push(item.clone());
        if cfg!(many) {
            c.push(item.clone());
            d.push(record(i as i64 % 17));
        }
    }
    (0..n).map(|i| {
        let value = a.get(i).get() + b.get(n - i - 1).get();
        if cfg!(many) { value + c.get(i).get() + d.get(i).get() } else { value }
    }).sum()
}
