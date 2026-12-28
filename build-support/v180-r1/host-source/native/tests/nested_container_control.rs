//! Reference controls for the V172-a3 nested container benchmarks.
use super::Owner;
use std::cell::Cell;

type Item = Owner<Cell<i64>>;

#[cfg(not(matched))]
mod storage {
    use super::Owner;
    use indexmap::IndexMap;
    use std::cell::RefCell;

    pub struct List<T>(Owner<RefCell<Vec<T>>>);
    impl<T> Clone for List<T> {
        fn clone(&self) -> Self { Self(self.0.clone()) }
    }
    impl<T: Clone> List<T> {
        pub fn new() -> Self { Self(Owner::new(RefCell::new(Vec::new()))) }
        pub fn len(&self) -> usize { self.0.borrow().len() }
        pub fn get(&self, index: usize) -> T { self.0.borrow()[index].clone() }
        pub fn put(&self, index: usize, value: T) { self.0.borrow_mut()[index] = value; }
        pub fn push(&self, value: T) { self.0.borrow_mut().push(value); }
        pub fn pop(&self) -> T { self.0.borrow_mut().pop().unwrap() }
        pub fn slice(&self) -> Self { Self(Owner::new(RefCell::new(self.0.borrow().clone()))) }
    }

    pub struct Table<T>(Owner<RefCell<IndexMap<&'static str, T>>>);
    impl<T> Clone for Table<T> {
        fn clone(&self) -> Self { Self(self.0.clone()) }
    }
    impl<T: Clone> Table<T> {
        pub fn new() -> Self { Self(Owner::new(RefCell::new(IndexMap::new()))) }
        pub fn len(&self) -> usize { self.0.borrow().len() }
        pub fn set(&self, key: &'static str, value: &T) { self.0.borrow_mut().insert(key, value.clone()); }
        pub fn delete(&self, key: &str) { self.0.borrow_mut().shift_remove(key).unwrap(); }
        pub fn get(&self, key: &str) -> T { self.0.borrow()[key].clone() }
        pub fn fold(&self, mut visit: impl FnMut(T)) {
            for value in self.0.borrow().values() { visit(value.clone()); }
        }
    }
}

#[cfg(matched)]
pub(super) mod storage {
    use super::Owner;
    use std::{ffi::c_void, marker::PhantomData, mem, ptr};

    #[repr(C)]
    struct RawList {
        data: *mut u8,
        length: usize,
        capacity: usize,
    }

    #[repr(C)]
    struct Key {
        data: *const u8,
        points: u64,
        kind: u64,
        bytes: u64,
        owner: *mut c_void,
    }

    #[repr(C)]
    struct Row {
        data: *const u8,
        extent: u64,
        key_owner: *mut c_void,
        value: *mut c_void,
    }

    #[repr(C)]
    struct RawTable {
        buckets: *mut u32,
        entries: *mut Row,
        live: *mut u8,
        length: usize,
    }

    unsafe extern "C" {
        fn pyr_native_list_new(out: *mut *mut RawList, count: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_retain(list: *mut RawList);
        fn pyr_native_list_release(list: *mut RawList);
        fn pyr_native_list_last_owner(list: *const RawList) -> i32;
        fn pyr_native_list_reserve_one(list: *mut RawList, stride: u64) -> i32;
        fn pyr_native_list_slice(out: *mut *mut RawList, list: *const RawList,
            lower: i64, upper: i64, stride: u64, step: u64, shared: u64) -> i32;
        fn pyr_native_strrecord_dict_new(out: *mut *mut RawTable, count: u64, shared: u64) -> i32;
        fn pyr_native_strrecord_dict_retain(dict: *mut RawTable);
        fn pyr_native_strrecord_dict_release(dict: *mut RawTable, mode: u32);
        fn pyr_native_strrecord_dict_set_take(dict: *mut RawTable, key: *const Key, value: *mut c_void,
            static_key: u64, key_move: *mut *mut c_void, removed: *mut *mut c_void) -> i32;
        fn pyr_native_strrecord_dict_delete_take(dict: *mut RawTable, key: *const Key, removed: *mut *mut c_void) -> i32;
        fn pyr_native_strrecord_dict_find_parts(dict: *const RawTable, data: *const u8, points: u64,
            kind: u64, bytes: u64) -> i64;
        fn pyr_native_strrecord_dict_next(dict: *const RawTable, previous: i64) -> i64;
    }

    // Each handle targets an existing C/LLVM intrusive owner header. A borrowed
    // slot may be cloned while its container retains the original obligation.
    pub trait Handle: Clone {
        fn raw(&self) -> *mut c_void;
        unsafe fn from_raw(raw: *mut c_void) -> Self;
    }

    impl<T> Handle for Owner<T> {
        fn raw(&self) -> *mut c_void { self.raw_pointer().cast() }
        unsafe fn from_raw(raw: *mut c_void) -> Self { unsafe { Self::from_pointer(raw.cast()) } }
    }

    #[repr(transparent)]
    pub struct List<T>(*mut RawList, PhantomData<T>);
    impl<T> Clone for List<T> {
        fn clone(&self) -> Self {
            unsafe { pyr_native_list_retain(self.0); }
            Self(self.0, PhantomData)
        }
    }
    impl<T> Handle for List<T> {
        fn raw(&self) -> *mut c_void { self.0.cast() }
        unsafe fn from_raw(raw: *mut c_void) -> Self { Self(raw.cast(), PhantomData) }
    }

    impl<T: Clone> List<T> {
        pub fn new() -> Self {
            assert_eq!(mem::size_of::<T>(), 8);
            let mut list = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_list_new(&mut list, 0, 8, 1), 0); }
            Self(list, PhantomData)
        }
        pub fn len(&self) -> usize { unsafe { (*self.0).length } }
        pub fn get(&self, index: usize) -> T {
            assert!(index < self.len());
            unsafe { (&*(*self.0).data.cast::<T>().add(index)).clone() }
        }
        /// No alias may mutate the list for the duration of the returned borrow.
        #[cfg(c13)]
        pub unsafe fn borrow_unchanged(&self, index: usize) -> &T {
            assert!(index < self.len());
            unsafe { &*(*self.0).data.cast::<T>().add(index) }
        }
        pub fn put(&self, index: usize, value: T) {
            assert!(index < self.len());
            unsafe { drop(ptr::replace((*self.0).data.cast::<T>().add(index), value)); }
        }
        pub fn push(&self, value: T) {
            unsafe {
                let list = self.0;
                if (*list).length == (*list).capacity {
                    assert_eq!(pyr_native_list_reserve_one(list, 8), 0);
                }
                (*list).data.cast::<T>().add((*list).length).write(value);
                (*list).length += 1;
            }
        }
        pub fn pop(&self) -> T {
            unsafe {
                assert_ne!((*self.0).length, 0);
                (*self.0).length -= 1;
                (*self.0).data.cast::<T>().add((*self.0).length).read()
            }
        }
        pub fn slice(&self) -> Self {
            let mut copy = ptr::null_mut();
            unsafe {
                assert_eq!(pyr_native_list_slice(&mut copy, self.0, 0, i64::MAX, 8, 1, 1), 0);
                for i in 0..(*copy).length {
                    let slot = (*copy).data.cast::<T>().add(i);
                    let retained: T = (&*slot).clone();
                    mem::forget(retained);
                }
            }
            Self(copy, PhantomData)
        }
    }

    impl<T> Drop for List<T> {
        fn drop(&mut self) {
            unsafe {
                if pyr_native_list_last_owner(self.0) != 0 && mem::needs_drop::<T>() {
                    for i in 0..(*self.0).length {
                        ptr::drop_in_place((*self.0).data.cast::<T>().add(i));
                    }
                }
                pyr_native_list_release(self.0);
            }
        }
    }

    #[repr(transparent)]
    pub struct Table<T: Handle>(*mut RawTable, PhantomData<T>);
    impl<T: Handle> Clone for Table<T> {
        fn clone(&self) -> Self {
            unsafe { pyr_native_strrecord_dict_retain(self.0); }
            Self(self.0, PhantomData)
        }
    }
    impl<T: Handle> Table<T> {
        pub fn new() -> Self {
            let mut table = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_strrecord_dict_new(&mut table, 0, 1), 0); }
            Self(table, PhantomData)
        }
        pub fn len(&self) -> usize { unsafe { (*self.0).length } }
        pub fn set(&self, key: &str, value: &T) {
            let mut old = ptr::null_mut();
            let view = Key { data: key.as_ptr(), points: key.len() as u64, kind: 9,
                             bytes: key.len() as u64, owner: ptr::null_mut() };
            unsafe {
                assert_eq!(pyr_native_strrecord_dict_set_take(self.0, &view, value.raw(), 0,
                    ptr::null_mut(), &mut old), 0);
                if !old.is_null() { drop(T::from_raw(old)); }
            }
        }
        pub fn delete(&self, key: &str) {
            let mut old = ptr::null_mut();
            let view = Key { data: key.as_ptr(), points: key.len() as u64, kind: 9,
                             bytes: key.len() as u64, owner: ptr::null_mut() };
            unsafe {
                assert_eq!(pyr_native_strrecord_dict_delete_take(self.0, &view, &mut old), 0);
                drop(T::from_raw(old));
            }
        }
        pub fn get(&self, key: &str) -> T {
            unsafe {
                let row = pyr_native_strrecord_dict_find_parts(self.0, key.as_ptr(), key.len() as u64,
                    9, key.len() as u64);
                assert!(row >= 0);
                self.clone_row(row)
            }
        }
        unsafe fn clone_row(&self, row: i64) -> T {
            let value = unsafe { (*(*self.0).entries.offset(row as isize)).value };
            let borrowed = mem::ManuallyDrop::new(unsafe { T::from_raw(value) });
            (*borrowed).clone()
        }
        pub fn fold(&self, mut visit: impl FnMut(T)) {
            let mut row = -1;
            loop {
                row = unsafe { pyr_native_strrecord_dict_next(self.0, row) };
                if row < 0 { break; }
                visit(unsafe { self.clone_row(row) });
            }
        }
    }

    impl<T: Handle> Handle for Table<T> {
        fn raw(&self) -> *mut c_void { self.0.cast() }
        unsafe fn from_raw(raw: *mut c_void) -> Self { Self(raw.cast(), PhantomData) }
    }

    impl<T: Handle> Drop for Table<T> {
        fn drop(&mut self) {
            unsafe {
                if *self.0.cast::<u64>().sub(1) == 1 {
                    let mut row = -1;
                    loop {
                        row = pyr_native_strrecord_dict_next(self.0, row);
                        if row < 0 { break; }
                        drop(T::from_raw((*(*self.0).entries.offset(row as isize)).value));
                    }
                }
                pyr_native_strrecord_dict_release(self.0, 0);
            }
        }
    }
}

use storage::{List, Table};

#[cfg(c08)]
pub fn work(n: i64) -> i64 {
    if n == 0 { return 0; }
    let inner = List::new();
    inner.push(7_i64);
    let outer = List::new();
    for _ in 0..n { outer.push(inner.clone()); }
    let copy = outer.slice();
    let replacement = List::new();
    replacement.push(11);
    outer.put(0, replacement);
    inner.put(0, 19);
    let saved = outer.pop();
    (copy.len() + outer.len()) as i64 + copy.get(0).get(0) + saved.get(0)
}

#[cfg(c09)]
pub fn work(n: i64) -> i64 {
    fn make(item: &Item, n: i64) -> Table<Item> {
        let mapping = Table::new();
        mapping.set("value", item);
        let outer = List::new();
        for _ in 0..n { outer.push(mapping.clone()); }
        for i in 0..n {
            let current = outer.get(i as usize).get("value");
            current.set(current.get() + 1);
        }
        outer.get(0)
    }
    if n == 0 { return 0; }
    let item = Item::new(Cell::new(3));
    let saved = make(&item, n);
    saved.get("value").get() + item.get()
}

#[cfg(c10)]
pub fn work(n: i64) -> i64 {
    const KEYS: [&str; 100] = [
        "k000", "k001", "k002", "k003", "k004", "k005", "k006", "k007", "k008", "k009",
        "k010", "k011", "k012", "k013", "k014", "k015", "k016", "k017", "k018", "k019",
        "k020", "k021", "k022", "k023", "k024", "k025", "k026", "k027", "k028", "k029",
        "k030", "k031", "k032", "k033", "k034", "k035", "k036", "k037", "k038", "k039",
        "k040", "k041", "k042", "k043", "k044", "k045", "k046", "k047", "k048", "k049",
        "k050", "k051", "k052", "k053", "k054", "k055", "k056", "k057", "k058", "k059",
        "k060", "k061", "k062", "k063", "k064", "k065", "k066", "k067", "k068", "k069",
        "k070", "k071", "k072", "k073", "k074", "k075", "k076", "k077", "k078", "k079",
        "k080", "k081", "k082", "k083", "k084", "k085", "k086", "k087", "k088", "k089",
        "k090", "k091", "k092", "k093", "k094", "k095", "k096", "k097", "k098", "k099",
    ];
    if n == 0 { return 0; }
    let shared = List::new();
    shared.push(Item::new(Cell::new(7)));
    let alternate = List::new();
    alternate.push(Item::new(Cell::new(11)));
    let outer = Table::new();
    for _ in 0..n {
        for key in KEYS { outer.set(key, &shared); }
        for key in &KEYS[..80] { outer.delete(key); }
        for key in &KEYS[..70] { outer.set(key, &alternate); }
    }
    let mut total = outer.len() as i64;
    outer.fold(|value| total = (total * 3 + value.get(0).get()) % 97);
    total
}

