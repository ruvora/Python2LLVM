//! Rust controls for the V172 composite type benchmarks.
use std::{cell::Cell, io};

#[cfg(not(matched))]
use std::rc::Rc as Owner;
#[cfg(matched)]
use matched::Owner;

#[cfg(not(matched))]
type Values<T> = Owner<Vec<T>>;
#[cfg(matched)]
use matched::Values;

#[cfg(any(c08, c09, c10, all(matched, c13)))]
#[path = "nested_container_control.rs"]
mod nested_control;
#[cfg(any(c08, c09, c10))]
use nested_control::work;

#[cfg(any(c11, c12, c13))]
#[path = "optional_control.rs"]
mod optional_control;
#[cfg(any(c11, c12, c13))]
use optional_control::work;

#[cfg(not(matched))]
fn values<T, const N: usize>(items: [T; N]) -> Values<T> {
    Owner::new(Vec::from(items))
}
#[cfg(matched)]
fn values<T: matched::Slot, const N: usize>(items: [T; N]) -> Values<T> {
    Values::new(items)
}

#[repr(C)]
struct Field<T> {
    values: T,
}

#[cfg(c01)]
fn work(n: i64) -> i64 {
    let parent = Owner::new(Field { values: values([3_i64, 5, 7, 11]) });
    let mut total = 0;
    for i in 0..n {
        let index = (i % 4) as usize;
        total += parent.values[index];
    }
    total
}

#[cfg(c02)]
fn work(n: i64) -> i64 {
    let entries = [(0, 3), (1, 5), (2, 7), (3, 11)];
    #[cfg(not(matched))]
    let table = Owner::new(indexmap::IndexMap::from(entries));
    #[cfg(matched)]
    let table = matched::IntDict::new(entries);
    let parent = Owner::new(Field { values: table });
    let mut total = 0;
    for i in 0..n {
        let key = i % 4;
        total += parent.values[&key];
    }
    total
}

#[cfg(c03)]
fn work(n: i64) -> i64 {
    fn replace(value: i64) -> Values<i64> {
        let mut parent = Owner::new(Field { values: values([value]) });
        let saved = parent.values.clone();
        #[cfg(not(matched))]
        let field = Owner::get_mut(&mut parent).unwrap();
        #[cfg(matched)]
        let field = parent.exclusive();
        field.values = values([31]);
        saved
    }
    let mut total = 0;
    for i in 0..n {
        total += replace(i % 17)[0];
    }
    total
}

#[cfg(c04)]
fn work(n: i64) -> i64 {
    fn shared(items: &Values<Owner<Cell<i64>>>, value: i64) -> i64 {
        let left = Owner::new(Field { values: items.clone() });
        let right = Owner::new(Field { values: items.clone() });
        left.values[0].set(value);
        right.values[0].get()
    }
    let items = values([Owner::new(Cell::new(7_i64))]);
    let mut total = 0;
    for i in 0..n {
        total += shared(&items, i % 17);
    }
    total
}

#[cfg(c05)]
fn work(n: i64) -> i64 {
    #[cfg(not(matched))]
    let label = "é🐍";
    #[cfg(matched)]
    let label = field_string::View::literal("é🐍", 2);
    let parent = Owner::new((label, values([3_i64, 5, 7, 11])));
    let mut total = 0;
    for i in 0..n {
        #[cfg(not(matched))]
        let len = parent.0.chars().count() as i64;
        #[cfg(matched)]
        let len = parent.0.length as i64;
        total += len + parent.1[(i % 4) as usize];
    }
    total
}

#[cfg(c06)]
fn work(n: i64) -> i64 {
    #[cfg(not(matched))]
    fn score(a: &str, b: &str) -> i64 {
        let make = |x: &str, y: &str| {
            let mut value = String::with_capacity(x.len() + y.len());
            value.push_str(x);
            value.push_str(y);
            Owner::<str>::from(value)
        };
        let mut parent = Owner::new((make(a, b), 4));
        let saved = parent.0.clone();
        Owner::get_mut(&mut parent).unwrap().0 = make(b, a);
        saved.chars().count() as i64 + parent.0.chars().count() as i64 + parent.1
            + i64::from(saved.as_ref() == "café🐍")
    }
    #[cfg(matched)]
    fn score(a: &str, b: &str) -> i64 {
        use field_string::{Owned, View};
        let left = View::literal(a, a.chars().count());
        let right = View::literal(b, b.chars().count());
        let original = Owned::concat(left, right);
        let mut parent = Owner::new((original.0.acquire(true), 4));
        let saved = parent.0.0.acquire(false);
        let replacement = Owned::concat(right, left);
        parent.exclusive().0 = replacement.0.acquire(true);
        saved.0.length as i64 + parent.0.0.length as i64 + parent.1
            + i64::from(saved.0.equals("café🐍", 5))
    }
    let mut total = 0;
    for i in 0..n {
        total += if i % 2 == 0 { score("café", "🐍") } else { score("한", "éé") };
    }
    total
}

#[cfg(c07)]
fn work(n: i64) -> i64 {
    const LARGE: &[u8; 32768] = &[b'a'; 32768];
    #[cfg(not(matched))]
    fn take(head: &str, tail: &str) -> Owner<str> {
        let mut root = String::with_capacity(head.len() + tail.len());
        root.push_str(head);
        root.push_str(tail);
        let parent = Owner::new(Field { values: Owner::<str>::from(&root[2..5]) });
        parent.values.clone()
    }
    #[cfg(matched)]
    fn take(head: field_string::View, tail: field_string::View) -> field_string::Owned {
        let root = field_string::Owned::concat(head, tail);
        let parent = Owner::new(Field { values: root.0.window(2, 3).acquire(true) });
        parent.values.0.acquire(false)
    }
    let large = std::str::from_utf8(LARGE).unwrap();
    #[cfg(matched)]
    let large = field_string::View::literal(large, LARGE.len());
    let mut total = 0;
    for i in 0..n {
        let tail = if i % 2 == 0 { "x" } else { "yy" };
        #[cfg(not(matched))]
        {
            let saved = take(large, tail);
            total += saved.len() as i64 + i64::from(saved.as_ref() == "aaa");
        }
        #[cfg(matched)]
        {
            let saved = take(large, field_string::View::literal(tail, tail.len()));
            total += saved.0.length as i64 + i64::from(saved.0.equals("aaa", 3));
        }
    }
    total
}

#[cfg(all(matched, any(c05, c06, c07, c13)))]
mod field_string {
    use std::{ffi::c_void, mem::MaybeUninit, ptr};

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct View {
        data: *const u8,
        pub length: u64,
        kind: u64,
        bytes: u64,
        owner: *mut c_void,
    }

    #[repr(transparent)]
    pub struct Owned(pub View);

    unsafe extern "C" {
        fn pyr_native_string_concat_shared(out: *mut View, a: *const u8, al: u64, ak: u64, ax: u64,
            b: *const u8, bl: u64, bk: u64, bx: u64, policy: u32) -> i32;
        fn pyr_native_string_range_view(out: *mut View, whole: *const View, start: u64, length: u64);
        fn pyr_native_string_compare(a: *const u8, al: u64, ak: u64, ax: u64,
            b: *const u8, bl: u64, bk: u64, bx: u64) -> i32;
        fn pyr_native_ref_acquire(out: *mut View, input: *const View, program_static: i32) -> i32;
        fn pyr_native_ref_acquire_storage(out: *mut View, input: *const View, program_static: i32) -> i32;
        fn pyr_native_ref_owner_drop(owner: *mut c_void);
    }

    impl View {
        pub fn literal(text: &str, points: usize) -> Self {
            Self { data: text.as_ptr(), length: points as u64,
                   kind: if points == text.len() { 9 } else { 16 },
                   bytes: text.len() as u64, owner: ptr::null_mut() }
        }

        #[cfg(c13)]
        pub fn parts(self) -> (*const u8, u64, u64, u64) {
            (self.data, self.length, self.kind, self.bytes)
        }

        pub fn acquire(self, storage: bool) -> Owned {
            let mut out = MaybeUninit::uninit();
            let program_static = i32::from(self.owner.is_null());
            unsafe {
                let acquire = if storage { pyr_native_ref_acquire_storage } else { pyr_native_ref_acquire };
                assert_eq!(acquire(out.as_mut_ptr(), &self, program_static), 0);
                Owned(out.assume_init())
            }
        }

        pub fn window(self, start: u64, length: u64) -> Self {
            let mut out = MaybeUninit::uninit();
            unsafe {
                pyr_native_string_range_view(out.as_mut_ptr(), &self, start, length);
                out.assume_init()
            }
        }

        pub fn equals(self, text: &str, points: usize) -> bool {
            let b = Self::literal(text, points);
            unsafe {
                pyr_native_string_compare(self.data, self.length, self.kind, self.bytes,
                    b.data, b.length, b.kind, b.bytes) == 0
            }
        }
    }

    impl Owned {
        pub fn concat(a: View, b: View) -> Self {
            let mut out = MaybeUninit::uninit();
            unsafe {
                assert_eq!(pyr_native_string_concat_shared(out.as_mut_ptr(), a.data, a.length, a.kind, a.bytes,
                    b.data, b.length, b.kind, b.bytes, 0), 0);
                Self(out.assume_init())
            }
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.owner.is_null() {
                unsafe { pyr_native_ref_owner_drop(self.0.owner); }
            }
        }
    }
}

#[cfg(matched)]
mod matched {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::marker::PhantomData;
    use std::ops::{Deref, Index};
    use std::{mem, ptr};

    #[repr(C)]
    struct Header<T> {
        count: Cell<u64>,
        payload: T,
    }

    #[repr(transparent)]
    pub struct Owner<T>(*mut T);

    #[repr(C)]
    struct List {
        data: *mut c_void,
        len: usize,
        cap: usize,
    }

    #[repr(C)]
    struct Entry {
        key: i64,
        value: i64,
    }

    #[repr(C)]
    struct Dict {
        buckets: *mut u32,
        entries: *mut Entry,
    }

    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
        fn pyr_native_list_new(out: *mut *mut List, count: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_retain(list: *mut List);
        fn pyr_native_list_release(list: *mut List);
        fn pyr_native_record_list_drop(list: *mut List, shared_elements: u64, shared_list: u64);
        fn pyr_native_dict_new(out: *mut *mut Dict, count: u64, shared: u64) -> i32;
        fn pyr_native_dict_find(dict: *const Dict, key: i64) -> i64;
        fn pyr_native_dict_fill(dict: *mut Dict, key: i64, value: i64);
        fn pyr_native_dict_release(dict: *mut Dict);
    }

    impl<T> Owner<T> {
        pub(super) fn raw_pointer(&self) -> *mut T { self.0 }

        pub(super) unsafe fn from_pointer(pointer: *mut T) -> Self { Self(pointer) }

        pub fn new(payload: T) -> Self {
            assert_eq!(mem::offset_of!(Header<T>, payload), 8);
            unsafe {
                let base = malloc(mem::size_of::<Header<T>>()).cast::<Header<T>>();
                assert!(!base.is_null());
                base.write(Header { count: Cell::new(1), payload });
                Self(ptr::addr_of_mut!((*base).payload))
            }
        }

        fn base(&self) -> *mut Header<T> {
            unsafe { self.0.cast::<u64>().sub(1).cast() }
        }

        pub fn exclusive(&mut self) -> &mut T {
            unsafe {
                assert_eq!((*self.base()).count.get(), 1);
                &mut *self.0
            }
        }
    }

    impl<T> Deref for Owner<T> {
        type Target = T;
        fn deref(&self) -> &T { unsafe { &*self.0 } }
    }

    impl<T> Clone for Owner<T> {
        fn clone(&self) -> Self {
            unsafe {
                let count = &(*self.base()).count;
                count.set(count.get() + 1);
            }
            Self(self.0)
        }
    }

    impl<T> Drop for Owner<T> {
        fn drop(&mut self) {
            unsafe {
                let base = self.base();
                let remaining = (*base).count.get() - 1;
                (*base).count.set(remaining);
                if remaining == 0 {
                    ptr::drop_in_place(self.0);
                    free(base.cast());
                }
            }
        }
    }

    pub trait Slot {
        const RECORD: bool;
    }
    impl Slot for i64 { const RECORD: bool = false; }
    impl Slot for Owner<Cell<i64>> { const RECORD: bool = true; }

    #[repr(transparent)]
    pub struct Values<T: Slot>(*mut List, PhantomData<T>);

    impl<T: Slot> Values<T> {
        pub fn new<const N: usize>(items: [T; N]) -> Self {
            assert_eq!(mem::size_of::<T>(), 8);
            let mut list = ptr::null_mut();
            unsafe {
                assert_eq!(pyr_native_list_new(&mut list, N as u64, 8, 1), 0);
                let slots = (*list).data.cast::<T>();
                for (index, item) in items.into_iter().enumerate() {
                    slots.add(index).write(item);
                }
                (*list).len = N;
            }
            Self(list, PhantomData)
        }
    }

    impl<T: Slot> Clone for Values<T> {
        fn clone(&self) -> Self {
            unsafe { pyr_native_list_retain(self.0); }
            Self(self.0, PhantomData)
        }
    }

    impl<T: Slot> Index<usize> for Values<T> {
        type Output = T;
        fn index(&self, index: usize) -> &T {
            unsafe {
                assert!(index < (*self.0).len);
                &*(*self.0).data.cast::<T>().add(index)
            }
        }
    }

    impl<T: Slot> Drop for Values<T> {
        fn drop(&mut self) {
            unsafe {
                if T::RECORD {
                    pyr_native_record_list_drop(self.0, 1, 1);
                } else {
                    pyr_native_list_release(self.0);
                }
            }
        }
    }

    #[repr(transparent)]
    pub struct IntDict(*mut Dict);

    impl IntDict {
        pub fn new<const N: usize>(pairs: [(i64, i64); N]) -> Self {
            let mut table = ptr::null_mut();
            unsafe {
                assert_eq!(pyr_native_dict_new(&mut table, N as u64, 1), 0);
                for (key, value) in pairs {
                    pyr_native_dict_fill(table, key, value);
                }
            }
            Self(table)
        }
    }

    impl Index<&i64> for IntDict {
        type Output = i64;
        fn index(&self, key: &i64) -> &i64 {
            unsafe {
                let row = pyr_native_dict_find(self.0, *key);
                assert!(row >= 0);
                &(*(*self.0).entries.add(row as usize)).value
            }
        }
    }

    impl Drop for IntDict {
        fn drop(&mut self) { unsafe { pyr_native_dict_release(self.0); } }
    }
}

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    println!("{}", work(input.trim().parse().unwrap()));
}
