//! V170 controls. The practical table preserves insertion order on deletion.
use std::cell::Cell;
use std::io;
use std::ops::Deref;

#[repr(transparent)]
struct Record(Cell<i64>);

impl Record {
    fn new(value: i64) -> Self { Self(Cell::new(value)) }
    fn get(&self) -> i64 { self.0.get() }
    fn set(&self, value: i64) { self.0.set(value); }
}

#[cfg(key_str)]
type Key = std::borrow::Cow<'static, str>;
#[cfg(key_str)]
type Query = str;
#[cfg(not(key_str))]
type Key = i64;
#[cfg(not(key_str))]
type Query = i64;

fn query(key: &Key) -> &Query { key }

#[cfg(key_str)]
fn key(i: i64) -> Key {
    let a = ALPHABET.as_bytes();
    String::from_utf8(vec![a[(i % 64) as usize], a[(i / 64 % 64) as usize],
        a[(i / 4096 % 64) as usize], a[(i / 262144 % 64) as usize]]).unwrap().into()
}
#[cfg(not(key_str))]
fn key(i: i64) -> Key { i - 10 }

#[cfg(not(matched))]
mod table {
    use super::*;
    use indexmap::IndexMap;

    pub(super) type Owned = Box<Record>;
    pub(super) type Shared = std::rc::Rc<Record>;

    pub(super) struct Table<V>(IndexMap<Key, V>);

    impl<V: Deref<Target = Record>> Table<V> {
        pub(super) fn new() -> Self { Self(IndexMap::new()) }
        pub(super) fn put(&mut self, key: Key, value: V) { self.0.insert(key, value); }
        pub(super) fn get(&self, key: &Query) -> &Record { self.0[key].deref() }
        pub(super) fn delete(&mut self, key: &Query) { assert!(self.0.shift_remove(key).is_some()); }
        pub(super) fn len(&self) -> i64 { self.0.len() as i64 }
        pub(super) fn sum(&self) -> i64 { self.0.values().map(|v| v.get()).sum() }
        pub(super) fn ordered_sum(&self) -> i64 {
            self.0.values().fold(0, |acc, v| (acc * 31 + v.get()) % 65521)
        }
        pub(super) fn replace_all(&mut self, value: &V) where V: Clone {
            for previous in self.0.values_mut() {
                previous.set(previous.get() + 1);
                *previous = value.clone();
            }
        }
    }

    impl Table<Shared> {
        pub(super) fn saved(&self, key: &Query) -> Shared { self.0[key].clone() }
    }

    impl Table<&Record> {
        pub(super) fn missing<'a>(&self, key: &'a Query) -> Result<(), &'a Query> {
            if self.0.contains_key(key) { Ok(()) } else { Err(key) }
        }
    }

    pub(super) type Holders = Vec<Shared>;
    pub(super) fn push(holders: &mut Holders, item: &Shared) { holders.push(item.clone()); }
    pub(super) fn holders() -> Holders { Vec::new() }
    pub(super) fn holder_len(holders: &Holders) -> i64 { holders.len() as i64 }
}

#[cfg(matched)]
mod table {
    use super::*;
    use std::ffi::c_void;
    use std::marker::PhantomData;
    use std::ptr;

    #[global_allocator]
    static ALLOCATOR: std::alloc::System = std::alloc::System;

    const BORROWED: u32 = 0;
    const OWNED: u32 = 1;
    const SHARED: u32 = 2;

    #[repr(C)]
    struct Row {
        #[cfg(not(key_str))]
        key: i64,
        #[cfg(key_str)]
        key: [u64; 3],
        value: *mut Record,
    }

    #[repr(C)]
    struct Descriptor {
        buckets: *mut u32, rows: *mut Row, live: *mut u8,
        len: u64, row_len: u64, entry_cap: u64, bucket_cap: u64, bucket_used: u64,
    }

    #[cfg(key_str)]
    #[repr(C)]
    struct View { data: *const u8, length: u64, kind: u64, auxiliary: u64, owner: *mut c_void }

    #[cfg(key_str)]
    impl View {
        fn new(s: &str) -> Self {
            let ascii = s.is_ascii();
            Self { data: s.as_ptr(), length: if ascii { s.len() } else { s.chars().count() } as u64,
                   kind: if ascii { 9 } else { 16 }, auxiliary: s.len() as u64, owner: ptr::null_mut() }
        }
    }

    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn free(p: *mut c_void);
        #[cfg_attr(key_str, link_name = "pyr_native_strrecord_dict_new")]
        #[cfg_attr(not(key_str), link_name = "pyr_native_record_dict_new")]
        fn table_new(out: *mut *mut Descriptor, reserve: u64, shared: u64) -> i32;
        #[cfg_attr(key_str, link_name = "pyr_native_strrecord_dict_drop")]
        #[cfg_attr(not(key_str), link_name = "pyr_native_record_dict_drop")]
        fn table_drop(out: *mut Descriptor, mode: u32);
        #[cfg_attr(key_str, link_name = "pyr_native_strrecord_dict_next")]
        #[cfg_attr(not(key_str), link_name = "pyr_native_record_dict_next")]
        fn table_next(out: *const Descriptor, prior: i64) -> i64;
        #[cfg_attr(key_str, link_name = "pyr_native_strrecord_dict_replace")]
        #[cfg_attr(not(key_str), link_name = "pyr_native_record_dict_replace")]
        fn table_replace(out: *mut Descriptor, row: u64, value: *mut Record,
                         mode: u32, donor: *mut *mut Record) -> i32;
        #[cfg(key_str)]
        fn pyr_native_strrecord_dict_find(out: *const Descriptor, key: *const View) -> i64;
        #[cfg(key_str)]
        fn pyr_native_strrecord_dict_set(out: *mut Descriptor, key: *const View, value: *mut Record,
                                        static_key: u64, key_move: *mut *mut c_void,
                                        mode: u32, donor: *mut *mut Record) -> i32;
        #[cfg(key_str)]
        fn pyr_native_strrecord_dict_delete(out: *mut Descriptor, key: *const View, mode: u32) -> i32;
        #[cfg(not(key_str))]
        fn pyr_native_record_dict_find(out: *const Descriptor, key: i64) -> i64;
        #[cfg(not(key_str))]
        fn pyr_native_record_dict_set(out: *mut Descriptor, key: i64, value: *mut Record,
                                     mode: u32, donor: *mut *mut Record) -> i32;
        #[cfg(not(key_str))]
        fn pyr_native_record_dict_delete(out: *mut Descriptor, key: i64, mode: u32) -> i32;
    }

    pub(super) trait Value: Deref<Target = Record> {
        const MODE: u32;
        fn donor(&mut self) -> *mut *mut Record { ptr::null_mut() }
        fn pointer(&self) -> *mut Record { ptr::from_ref(self.deref()).cast_mut() }
    }

    impl Value for &Record { const MODE: u32 = BORROWED; }

    pub(super) struct Owned(*mut Record);
    impl Owned {
        pub(super) fn new(value: Record) -> Self {
            unsafe {
                let p = malloc(size_of::<Record>()).cast::<Record>();
                assert!(!p.is_null());
                p.write(value);
                Self(p)
            }
        }
    }
    impl Deref for Owned {
        type Target = Record;
        fn deref(&self) -> &Record { unsafe { &*self.0 } }
    }
    impl Value for Owned {
        const MODE: u32 = OWNED;
        fn donor(&mut self) -> *mut *mut Record { &mut self.0 }
    }
    impl Drop for Owned {
        fn drop(&mut self) { unsafe { free(self.0.cast()); } }
    }

    #[repr(C)]
    struct Header { references: Cell<u64>, record: Record }
    pub(super) struct Shared(*mut Record);
    impl Shared {
        pub(super) fn new(value: Record) -> Self {
            unsafe {
                let p = malloc(size_of::<Header>()).cast::<Header>();
                assert!(!p.is_null());
                p.write(Header { references: Cell::new(1), record: value });
                Self(ptr::addr_of_mut!((*p).record))
            }
        }
        fn header(&self) -> *mut Header {
            unsafe { self.0.cast::<u8>().sub(std::mem::offset_of!(Header, record)).cast() }
        }
        unsafe fn acquire(p: *mut Record) -> Self {
            let handle = Self(p);
            unsafe {
                let count = &(*handle.header()).references;
                count.set(count.get() + 1);
            }
            handle
        }
    }
    impl Clone for Shared {
        fn clone(&self) -> Self { unsafe { Self::acquire(self.0) } }
    }
    impl Deref for Shared {
        type Target = Record;
        fn deref(&self) -> &Record { unsafe { &*self.0 } }
    }
    impl Drop for Shared {
        fn drop(&mut self) {
            if self.0.is_null() { return; }
            unsafe {
                let h = self.header();
                let count = (*h).references.get() - 1;
                if count == 0 { free(h.cast()); } else { (*h).references.set(count); }
            }
        }
    }
    impl Value for Shared {
        const MODE: u32 = SHARED;
        fn donor(&mut self) -> *mut *mut Record { &mut self.0 }
    }

    pub(super) struct Table<V: Value>(*mut Descriptor, PhantomData<V>);
    impl<V: Value> Table<V> {
        pub(super) fn new() -> Self {
            let mut out = ptr::null_mut();
            assert_eq!(unsafe { table_new(&mut out, 0, 0) }, 0);
            Self(out, PhantomData)
        }
        pub(super) fn put(&mut self, key: Key, mut value: V) {
            let data = value.pointer();
            let donor = value.donor();
            #[cfg(key_str)]
            let status = match key {
                std::borrow::Cow::Borrowed(key) => unsafe {
                    pyr_native_strrecord_dict_set(self.0, &View::new(key), data, 2, ptr::null_mut(), V::MODE, donor)
                },
                std::borrow::Cow::Owned(key) => {
                    let mut view = View::new(&key);
                    let (buffer, length, capacity) = key.into_bytes().into_raw_parts();
                    let mut owner = buffer.cast::<c_void>();
                    view.owner = owner;
                    let result = unsafe {
                        pyr_native_strrecord_dict_set(self.0, &view, data, 0, &mut owner, V::MODE, donor)
                    };
                    if !owner.is_null() {
                        drop(unsafe { Vec::from_raw_parts(buffer, length, capacity) });
                    }
                    result
                }
            };
            #[cfg(not(key_str))]
            let status = unsafe { pyr_native_record_dict_set(self.0, key, data, V::MODE, donor) };
            assert_eq!(status, 0);
        }
        fn find(&self, key: &Query) -> i64 {
            #[cfg(key_str)]
            unsafe { pyr_native_strrecord_dict_find(self.0, &View::new(key)) }
            #[cfg(not(key_str))]
            unsafe { pyr_native_record_dict_find(self.0, *key) }
        }
        fn at(&self, row: i64) -> *mut Record {
            assert!(row >= 0);
            unsafe { (*(*self.0).rows.add(row as usize)).value }
        }
        pub(super) fn get(&self, key: &Query) -> &Record { unsafe { &*self.at(self.find(key)) } }
        pub(super) fn delete(&mut self, key: &Query) {
            #[cfg(key_str)]
            let status = unsafe { pyr_native_strrecord_dict_delete(self.0, &View::new(key), V::MODE) };
            #[cfg(not(key_str))]
            let status = unsafe { pyr_native_record_dict_delete(self.0, *key, V::MODE) };
            assert_eq!(status, 0);
        }
        pub(super) fn len(&self) -> i64 { unsafe { (*self.0).len as i64 } }
        fn rows(&self) -> impl Iterator<Item = i64> {
            let desc = unsafe { &*self.0 };
            let mut row = -1;
            std::iter::from_fn(move || {
                row = if desc.row_len == desc.len { row + 1 } else { unsafe { table_next(self.0, row) } };
                (row >= 0 && row < desc.row_len as i64).then_some(row)
            })
        }
        pub(super) fn sum(&self) -> i64 {
            self.rows().map(|row| unsafe { (*self.at(row)).get() }).sum()
        }
        pub(super) fn ordered_sum(&self) -> i64 {
            self.rows().fold(0, |acc, row| (acc * 31 + unsafe { (*self.at(row)).get() }) % 65521)
        }
        pub(super) fn replace_all(&mut self, value: &V) where V: Clone {
            for row in self.rows() {
                unsafe {
                    let previous = &*self.at(row);
                    previous.set(previous.get() + 1);
                    let mut next = value.clone();
                    let p = next.pointer();
                    assert_eq!(table_replace(self.0, row as u64, p, V::MODE, next.donor()), 0);
                }
            }
        }
    }
    impl<V: Value> Drop for Table<V> {
        fn drop(&mut self) { unsafe { table_drop(self.0, V::MODE); } }
    }
    impl Table<Shared> {
        pub(super) fn saved(&self, key: &Query) -> Shared { unsafe { Shared::acquire(self.at(self.find(key))) } }
    }
    impl Table<&Record> {
        pub(super) fn missing<'a>(&self, key: &'a Query) -> Result<(), &'a Query> {
            if self.find(key) >= 0 { Ok(()) } else { Err(key) }
        }
    }

    #[repr(C)]
    pub(super) struct List { data: *mut *mut Record, len: u64, cap: u64 }
    unsafe extern "C" {
        fn pyr_native_list_new(out: *mut *mut List, count: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_reserve_one(list: *mut List, stride: u64) -> i32;
        fn pyr_native_record_list_drop(list: *mut List, shared_values: u64, shared_list: u64);
    }
    pub(super) struct Holders(*mut List);
    pub(super) fn holders() -> Holders {
        let mut list = ptr::null_mut();
        assert_eq!(unsafe { pyr_native_list_new(&mut list, 0, 8, 0) }, 0);
        Holders(list)
    }
    pub(super) fn push(holders: &mut Holders, item: &Shared) {
        unsafe {
            let list = holders.0;
            if (*list).len == (*list).cap {
                assert_eq!(pyr_native_list_reserve_one(list, 8), 0);
            }
            let mut value = item.clone();
            (*list).data.add((*list).len as usize).write(value.0);
            (*list).len += 1;
            value.0 = ptr::null_mut();
        }
    }
    pub(super) fn holder_len(holders: &Holders) -> i64 { unsafe { (*holders.0).len as i64 } }
    impl Drop for Holders {
        fn drop(&mut self) { unsafe { pyr_native_record_list_drop(self.0, 1, 0); } }
    }
}

use table::{Table, Owned, Shared, holders, holder_len, push};

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    println!("{}", workload(input.trim().parse().unwrap()));
}
