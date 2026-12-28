//! Rust controls built with the same storage support objects as the V173 ELFs.
#![cfg(not(test))]
use std::{cell::Cell, ffi::c_void, mem::{self, MaybeUninit}, ops::Deref, ptr};

#[repr(C)]
struct List {
    data: *mut c_void,
    len: usize,
    cap: usize,
}

#[repr(C)]
struct Row<T> {
    key: T,
    value: i64,
}

#[repr(C)]
struct Table<T> {
    buckets: *mut u32,
    rows: *mut Row<T>,
    live: *mut u8,
    len: usize,
    row_len: usize,
    row_cap: usize,
    bucket_cap: usize,
    bucket_used: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KeyView {
    data: *const u8,
    length: u64,
    kind: u64,
    bytes: u64,
    owner: *mut c_void,
}

#[repr(C)]
struct StoredKey {
    data: *const u8,
    extent: u64,
    owner: *mut c_void,
}

const _: () = {
    assert!(mem::size_of::<List>() == 24);
    assert!(mem::size_of::<Table<i64>>() == 64);
    assert!(mem::size_of::<Row<i64>>() == 16);
    assert!(mem::size_of::<Row<StoredKey>>() == 32);
    assert!(mem::size_of::<KeyView>() == 40);
};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn pyr_native_list_init(list: *mut List, count: u64, stride: u64) -> i32;
    fn pyr_native_list_new(out: *mut *mut List, count: u64, stride: u64, shared: u64) -> i32;
    fn pyr_native_list_reserve_one(list: *mut List, stride: u64) -> i32;
    fn pyr_native_list_drop_buffer(list: *mut List);
    fn pyr_native_list_drop(list: *mut List);
    fn pyr_native_list_release(list: *mut List);
    fn pyr_native_dict_new(out: *mut *mut Table<i64>, count: u64, shared: u64) -> i32;
    fn pyr_native_dict_fill(dict: *mut Table<i64>, key: i64, value: i64);
    fn pyr_native_dict_find(dict: *const Table<i64>, key: i64) -> i64;
    fn pyr_native_dict_next(dict: *const Table<i64>, previous: i64) -> i64;
    fn pyr_native_dict_drop(dict: *mut Table<i64>);
    fn pyr_native_strdict_new(out: *mut *mut Table<StoredKey>, count: u64, shared: u64) -> i32;
    fn pyr_native_strdict_set(dict: *mut Table<StoredKey>, key: *const KeyView, value: i64,
                            static_key: u64, key_move: *mut *mut c_void) -> i32;
    fn pyr_native_strdict_find_parts(dict: *const Table<StoredKey>, data: *const u8, length: u64,
                                   kind: u64, bytes: u64) -> i64;
    fn pyr_native_strdict_delete(dict: *mut Table<StoredKey>, key: *const KeyView) -> i32;
    fn pyr_native_strdict_release(dict: *mut Table<StoredKey>);
}

fn push(list: &mut List, value: i64) {
    if list.len == list.cap {
        assert_eq!(unsafe { pyr_native_list_reserve_one(list, 8) }, 0);
    }
    unsafe { list.data.cast::<i64>().add(list.len).write(value); }
    list.len += 1;
}

fn scalar_at(list: &List, index: usize) -> Option<i64> {
    (index < list.len).then(|| unsafe { *list.data.cast::<i64>().add(index) })
}

struct IntList(*mut List);

impl IntList {
    fn new(values: &[i64]) -> Self {
        let mut list = ptr::null_mut();
        unsafe {
            assert_eq!(pyr_native_list_new(&mut list, values.len() as u64, 8, 0), 0);
            if !values.is_empty() {
                ptr::copy_nonoverlapping(values.as_ptr(), (*list).data.cast(), values.len());
            }
            (*list).len = values.len();
        }
        Self(list)
    }
}

impl Drop for IntList {
    fn drop(&mut self) {
        unsafe { pyr_native_list_drop(self.0); }
    }
}

struct DefaultList(List);

impl DefaultList {
    fn new() -> Self {
        let mut list = MaybeUninit::<List>::uninit();
        unsafe {
            assert_eq!(pyr_native_list_init(list.as_mut_ptr(), 1, 8), 0);
            let mut list = list.assume_init();
            list.data.cast::<i64>().write(1);
            list.len = 1;
            Self(list)
        }
    }
}

impl Drop for DefaultList {
    fn drop(&mut self) {
        unsafe { pyr_native_list_drop_buffer(&mut self.0); }
    }
}

struct IntDict(*mut Table<i64>);

impl IntDict {
    fn new(pairs: &[(i64, i64)]) -> Self {
        let mut dict = ptr::null_mut();
        unsafe {
            assert_eq!(pyr_native_dict_new(&mut dict, pairs.len() as u64, 0), 0);
            for &(key, value) in pairs {
                pyr_native_dict_fill(dict, key, value);
            }
        }
        Self(dict)
    }

    fn get(&self, key: i64) -> Result<i64, i64> {
        unsafe {
            let index = pyr_native_dict_find(self.0, key);
            if index < 0 { Err(key) } else { Ok((*(*self.0).rows.add(index as usize)).value) }
        }
    }
}

impl Drop for IntDict {
    fn drop(&mut self) {
        unsafe { pyr_native_dict_drop(self.0); }
    }
}

#[repr(C)]
struct Header<T> {
    count: Cell<u64>,
    value: T,
}

#[repr(transparent)]
struct Owner<T>(*mut Header<T>);

impl<T> Owner<T> {
    fn new(value: T) -> Self {
        assert_eq!(mem::offset_of!(Header<T>, value), 8);
        unsafe {
            let base = malloc(mem::size_of::<Header<T>>()).cast::<Header<T>>();
            assert!(!base.is_null());
            base.write(Header { count: Cell::new(1), value });
            Self(base)
        }
    }

    fn into_payload(self) -> *mut T {
        let base = self.0;
        mem::forget(self);
        unsafe { ptr::addr_of_mut!((*base).value) }
    }

    unsafe fn from_payload(value: *mut T) -> Self {
        let byte_offset = mem::offset_of!(Header<T>, value);
        unsafe { Self(value.cast::<u8>().sub(byte_offset).cast()) }
    }
}

impl<T> Deref for Owner<T> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { &(*self.0).value }
    }
}

impl<T> Clone for Owner<T> {
    fn clone(&self) -> Self {
        let count = unsafe { &(*self.0).count };
        count.set(count.get() + 1);
        Self(self.0)
    }
}

impl<T> Drop for Owner<T> {
    fn drop(&mut self) {
        unsafe {
            let count = &(*self.0).count;
            let remaining = count.get() - 1;
            count.set(remaining);
            if remaining == 0 {
                ptr::drop_in_place(self.0);
                free(self.0.cast());
            }
        }
    }
}

#[cfg(d02)]
pub fn exercise(count: i64) {
    fn arg(trace: &mut List, value: i64) -> i64 {
        push(trace, value);
        value
    }
    fn route(left: i64, right: i64, tail: i64, shared: &mut List) -> i64 {
        push(shared, left);
        100 * left + 10 * right + tail + i64::try_from(shared.len).unwrap()
    }
    let mut shared = DefaultList::new();
    let trace = IntList::new(&[]);
    let trace = unsafe { &mut *trace.0 };
    let mut total = 0;
    for index in 0..count {
        let left = arg(trace, index % 5);
        let tail = arg(trace, 3);
        let right = arg(trace, 2);
        total += route(left, right, tail, &mut shared.0);
        total += route(0, 2, 3, &mut shared.0);
    }
    let mut sequence = 0;
    for index in 0..trace.len {
        sequence = (sequence * 7 + scalar_at(trace, index).unwrap()) % 8191;
    }
    println!("{total}\n{sequence}");
}

#[cfg(d03)]
pub fn exercise(count: i64) {
    #[repr(C)]
    struct Record { value: i64 }
    #[repr(C)]
    struct Parent { item: *mut Record }
    impl Drop for Parent {
        fn drop(&mut self) {
            drop(unsafe { Owner::from_payload(self.item) });
        }
    }
    fn read_box(value: i64) -> i64 {
        let parent = Owner::new(Parent { item: Owner::new(Record { value }).into_payload() });
        unsafe { (*parent.item).value }
    }
    let mut total = 0;
    for index in 0..count {
        total += read_box(index % 127);
    }
    println!("{total}");
}

#[cfg(d05)]
pub fn exercise(count: i64) {
    fn lookup(entries: &IntDict, key: i64) -> Result<i64, i64> {
        entries.get(key)
    }
    fn propagate(entries: &IntDict, key: i64) -> Result<i64, i64> {
        let value = lookup(entries, key)?;
        Ok(value)
    }
    let entries = IntDict::new(&[(0, 6)]);
    let mut total = 0;
    for index in 0..count {
        total += propagate(&entries, index % 2).unwrap_or(-1);
    }
    println!("{total}");
}

#[cfg(d07)]
pub fn exercise(count: i64) {
    fn visit(values: IntList) -> i64 {
        let list = unsafe { &mut *values.0 };
        let mut total = 0;
        let mut index = 0;
        while let Some(value) = scalar_at(list, index) {
            total += value;
            if value == 3 {
                push(list, 5);
            }
            index += 1;
        }
        total
    }
    let mut total = 0;
    for _ in 0..count {
        total += visit(IntList::new(&[2, 3]));
    }
    println!("{total}");
}

#[cfg(d08)]
pub fn exercise(count: i64) {
    fn visit(entries: &mut IntDict, value: i64) -> i64 {
        let dict = entries.0;
        let mut result = 0;
        unsafe {
            let mut row = pyr_native_dict_next(dict, -1);
            while row >= 0 {
                let entry = &mut *(*dict).rows.add(row as usize);
                result = 10 * result + entry.key;
                entry.value = value + entry.key;
                row = pyr_native_dict_next(dict, row);
            }
        }
        result + entries.get(1).unwrap()
    }
    let mut entries = IntDict::new(&[(2, 0), (1, 0), (4, 0)]);
    let mut total = 0;
    for index in 0..count {
        total += visit(&mut entries, index % 97);
    }
    println!("{total}");
}

#[cfg(d09)]
pub fn exercise(count: i64) {
    fn next(list: &List, cursor: &mut i64) -> Option<i64> {
        if *cursor < 0 { return None; }
        if let Some(value) = scalar_at(list, *cursor as usize) {
            *cursor += 1;
            Some(value)
        } else {
            *cursor = -1;
            None
        }
    }
    let mut values = [1i64, 2, 3];
    let list = List { data: values.as_mut_ptr().cast(), len: values.len(), cap: values.len() };
    let mut total = 0;
    for _ in 0..count {
        let mut cursor = 0;
        let mut amount = next(&list, &mut cursor).unwrap();
        if let Some(value) = next(&list, &mut cursor) {
            amount += value;
        }
        amount += next(&list, &mut cursor).unwrap();
        while let Some(value) = next(&list, &mut cursor) {
            amount += value;
        }
        total += next(&list, &mut cursor).unwrap_or(amount + 7);
    }
    println!("{total}");
}

#[cfg(d12)]
mod order {
    use super::*;

    #[repr(C)]
    struct Item { name: KeyView, price: i64 }

    #[repr(transparent)]
    struct Items(*mut List);
    impl Items {
        fn one(item: Owner<Item>) -> Self {
            let mut list = ptr::null_mut();
            unsafe {
                assert_eq!(pyr_native_list_new(&mut list, 1, 8, 1), 0);
                (*list).data.cast::<*mut Item>().write(item.into_payload());
                (*list).len = 1;
            }
            Self(list)
        }
    }
    impl Drop for Items {
        fn drop(&mut self) {
            // This workload moves the sole list obligation into its parent.
            unsafe {
                for index in 0..(*self.0).len {
                    drop(Owner::from_payload(*(*self.0).data.cast::<*mut Item>().add(index)));
                }
                pyr_native_list_release(self.0);
            }
        }
    }

    #[repr(transparent)]
    struct Quantities(*mut Table<StoredKey>);
    impl Drop for Quantities {
        fn drop(&mut self) {
            unsafe { pyr_native_strdict_release(self.0); }
        }
    }

    #[repr(C)]
    struct Order { items: Items, quantities: Quantities }

    impl Order {
        fn total(&self, mut surcharge: i64) -> Result<i64, KeyView> {
            let list = self.items.0;
            for index in 0..unsafe { (*list).len } {
                let item = unsafe { &**(*list).data.cast::<*mut Item>().add(index) };
                let key = item.name;
                let table = self.quantities.0;
                let row = unsafe { pyr_native_strdict_find_parts(table, key.data, key.length, key.kind, key.bytes) };
                if row < 0 {
                    return Err(key);
                }
                let count = unsafe { (*(*table).rows.add(row as usize)).value };
                surcharge += count * item.price;
            }
            Ok(surcharge)
        }
    }

    fn quote(order: &Order, surcharge: i64) -> i64 {
        let total = order.total(surcharge).unwrap_or(-1);
        println!("close");
        total
    }

    pub(super) fn exercise(count: i64) {
        let tea = KeyView { data: b"tea".as_ptr(), length: 3, kind: 9, bytes: 3, owner: ptr::null_mut() };
        let mut total = 0;
        for _ in 0..count {
            let item = Owner::new(Item { name: tea, price: 10 });
            let items = Items::one(item.clone());
            let mut table = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_strdict_new(&mut table, 1, 1), 0); }
            let quantities = Quantities(table);
            unsafe { assert_eq!(pyr_native_strdict_set(table, &tea, 2, 2, ptr::null_mut()), 0); }
            let order = Owner::new(Order { items, quantities });
            total += quote(&order, 3);
            unsafe { assert_eq!(pyr_native_strdict_delete(order.quantities.0, &tea), 0); }
            total += quote(&order, 0);
        }
        println!("{total}");
    }
}

#[cfg(d12)]
pub fn exercise(count: i64) {
    order::exercise(count);
}
