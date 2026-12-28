// The practical arm uses Stack/Box/Rc and Vec/IndexMap as required by the
// workload. The C-storage arm shares the native descriptor and C growth policy.
use std::cell::{Cell, RefCell, UnsafeCell};
use std::io;
use std::ptr;

#[cfg(not(matched))]
type Owner<T> = std::rc::Rc<T>;
#[cfg(matched)]
use storage::Owner;

#[repr(transparent)]
struct Field<T> {
    #[cfg(not(matched))]
    value: RefCell<Owner<T>>,
    #[cfg(matched)]
    value: UnsafeCell<Owner<T>>,
}

impl<T> Field<T> {
    fn new(value: Owner<T>) -> Self {
        Self { value: value.into() }
    }

    // Callbacks in this suite only inspect the field or change a scalar
    // inside its payload. They do not replace the field during a borrow.
    fn with<R>(&self, f: impl FnOnce(&Owner<T>) -> R) -> R {
        #[cfg(not(matched))]
        { f(&self.value.borrow()) }
        #[cfg(matched)]
        unsafe { f(&*self.value.get()) }
    }

    fn hold(&self) -> Owner<T> {
        self.with(Clone::clone)
    }

    fn replace(&self, value: Owner<T>) {
        #[cfg(not(matched))]
        { drop(self.value.replace(value)); }
        #[cfg(matched)]
        unsafe { drop(self.value.get().replace(value)); }
    }
}

type Child = Cell<i64>;

#[repr(C)]
struct Parent {
    child: Field<Child>,
}

fn parent(child: Owner<Child>) -> Owner<Parent> {
    Owner::new(Parent { child: Field::new(child) })
}

fn create(value: i64) -> Owner<Parent> {
    parent(Owner::new(Child::new(value)))
}

fn identity(parent: &Owner<Parent>) -> &Owner<Parent> {
    parent
}

fn own_child(parent: &Owner<Parent>) -> Owner<Child> {
    parent.child.hold()
}

fn owned_value(parent: Owner<Parent>) -> i64 {
    parent.child.with(|child| child.get())
}

fn replace_with<'a>(parent: &'a Owner<Parent>, child: &Owner<Child>) -> &'a Owner<Parent> {
    parent.child.replace(child.clone());
    parent
}

fn same<T>(a: &Owner<T>, b: &Owner<T>) -> bool {
    ptr::eq::<T>(&**a, &**b)
}

#[cfg(not(matched))]
type Slots<T> = Vec<Owner<T>>;
#[cfg(matched)]
use storage::Slots;

#[cfg(not(matched))]
mod map {
    pub struct Table<K: Eq + std::hash::Hash, T>(indexmap::IndexMap<K, super::Owner<T>>);

    impl<K: Copy + Eq + std::hash::Hash, T> Table<K, T> {
        pub fn new() -> Self { Self(indexmap::IndexMap::new()) }
        pub fn set(&mut self, key: K, value: super::Owner<T>) { self.0.insert(key, value); }
        pub fn delete(&mut self, key: K) { assert!(self.0.shift_remove(&key).is_some()); }
        pub fn get(&self, key: K) -> &super::Owner<T> { self.0.get(&key).unwrap() }

        pub fn for_each(&self, mut consume: impl FnMut(&super::Owner<T>)) {
            for value in self.0.values() {
                consume(value);
            }
        }
    }
}

#[cfg(matched)]
mod storage {
    use super::{Cell, ptr};
    use std::ffi::c_void;
    use std::marker::PhantomData;
    use std::mem::{size_of};
    use std::ops::Deref;

    #[repr(C)]
    struct Header<T> {
        refs: Cell<u64>,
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
    pub struct Dict {
        buckets: *mut u32,
        entries: *mut u8,
        live: *mut u8,
        len: usize,
        entry_len: usize,
        entry_cap: usize,
        bucket_cap: usize,
        bucket_used: usize,
    }

    #[repr(C)]
    struct KeyView {
        data: *const u8,
        len: u64,
        kind: u64,
        aux: u64,
        owner: *mut c_void,
    }

    const BORROWED: u32 = 0;
    const RESERVE: u64 = if cfg!(b09) { 1 } else { 0 };
    const SHARED: u64 = 1;

    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
        fn pyr_native_list_new(out: *mut *mut List, len: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_reserve_one(list: *mut List, stride: u64) -> i32;
        fn pyr_native_list_release(list: *mut List);
        fn pyr_native_list_drop(list: *mut List);
        fn pyr_native_record_dict_new(out: *mut *mut Dict, reserve: u64, shared: u64) -> i32;
        fn pyr_native_record_dict_set_take(dict: *mut Dict, key: i64, v: *mut c_void, prev: *mut *mut c_void) -> i32;
        fn pyr_native_record_dict_delete_take(dict: *mut Dict, key: i64, prev: *mut *mut c_void) -> i32;
        fn pyr_native_record_dict_find(dict: *const Dict, key: i64) -> i64;
        fn pyr_native_record_dict_next(dict: *const Dict, prev: i64) -> i64;
        fn pyr_native_record_dict_drop(dict: *mut Dict, mode: u32);
        fn pyr_native_strrecord_dict_new(out: *mut *mut Dict, reserve: u64, shared: u64) -> i32;
        fn pyr_native_strrecord_dict_set_take(dict: *mut Dict, key: *const KeyView, v: *mut c_void,
            stable: u64, moved: *mut *mut c_void, prev: *mut *mut c_void) -> i32;
        fn pyr_native_strrecord_dict_delete_take(dict: *mut Dict, key: *const KeyView, prev: *mut *mut c_void) -> i32;
        fn pyr_native_strrecord_dict_find(dict: *const Dict, key: *const KeyView) -> i64;
        fn pyr_native_strrecord_dict_next(dict: *const Dict, prev: i64) -> i64;
        fn pyr_native_strrecord_dict_drop(dict: *mut Dict, mode: u32);
    }

    impl<T> Owner<T> {
        pub fn new(payload: T) -> Self {
            assert_eq!(std::mem::align_of::<T>(), 8);
            unsafe {
                let base = malloc(size_of::<Header<T>>()).cast::<Header<T>>();
                assert!(!base.is_null());
                base.write(Header { refs: Cell::new(1), payload });
                Self(ptr::addr_of_mut!((*base).payload))
            }
        }

        fn header(&self) -> *mut Header<T> {
            unsafe { self.0.cast::<u64>().sub(1).cast() }
        }
    }

    impl<T> Deref for Owner<T> {
        type Target = T;
        fn deref(&self) -> &T { unsafe { &*self.0 } }
    }

    impl<T> Clone for Owner<T> {
        fn clone(&self) -> Self {
            unsafe {
                let refs = &(*self.header()).refs;
                refs.set(refs.get().wrapping_add(1));
            }
            Self(self.0)
        }
    }

    impl<T> Drop for Owner<T> {
        fn drop(&mut self) {
            if self.0.is_null() { return; }
            unsafe {
                let head = self.header();
                let refs = &(*head).refs;
                refs.set(refs.get() - 1);
                if refs.get() == 0 {
                    ptr::drop_in_place(self.0);
                    free(head.cast());
                }
            }
        }
    }

    pub struct Slots<T>(*mut List, PhantomData<T>);

    impl<T> Slots<T> {
        pub fn new() -> Self {
            let mut list = ptr::null_mut();
            unsafe { assert_eq!(pyr_native_list_new(&mut list, RESERVE, 8, SHARED), 0); }
            Self(list, PhantomData)
        }

        fn array(&self) -> *mut Owner<T> { unsafe { (*self.0).data.cast() } }
        pub fn len(&self) -> usize { unsafe { (*self.0).len } }

        pub fn push(&mut self, item: Owner<T>) {
            let len = self.len();
            unsafe {
                if len == (*self.0).cap {
                    assert_eq!(pyr_native_list_reserve_one(self.0, 8), 0);
                }
                self.array().add(len).write(item);
                (*self.0).len = len + 1;
            }
        }

        pub fn pop(&mut self) -> Option<Owner<T>> {
            let next = self.len().checked_sub(1)?;
            unsafe {
                (*self.0).len = next;
                Some(self.array().add(next).read())
            }
        }

        pub fn iter(&self) -> impl Iterator<Item = &Owner<T>> {
            (0..self.len()).map(|index| &self[index])
        }
    }

    impl<T> std::ops::Index<usize> for Slots<T> {
        type Output = Owner<T>;
        fn index(&self, index: usize) -> &Owner<T> {
            assert!(index < self.len());
            unsafe { &*self.array().add(index) }
        }
    }

    impl<T> std::ops::IndexMut<usize> for Slots<T> {
        fn index_mut(&mut self, index: usize) -> &mut Owner<T> {
            assert!(index < self.len());
            unsafe { &mut *self.array().add(index) }
        }
    }

    impl<T> Drop for Slots<T> {
        fn drop(&mut self) {
            unsafe {
                for index in 0..self.len() {
                    ptr::drop_in_place(self.array().add(index));
                }
                pyr_native_list_release(self.0);
            }
        }
    }

    // This interface is private to the two ABI-compatible key types below.
    pub trait Key: Copy {
        const STRIDE: usize;
        unsafe fn create(out: *mut *mut Dict) -> i32;
        unsafe fn destroy(dict: *mut Dict);
        unsafe fn set(self, d: *mut Dict, v: *mut c_void, p: *mut *mut c_void) -> i32;
        unsafe fn delete(self, d: *mut Dict, p: *mut *mut c_void) -> i32;
        unsafe fn find(self, d: *const Dict) -> i64;
        unsafe fn next(d: *const Dict, previous: i64) -> i64;
    }

    impl Key for i64 {
        const STRIDE: usize = 16;
        unsafe fn create(out: *mut *mut Dict) -> i32 {
            unsafe { pyr_native_record_dict_new(out, RESERVE, 0) }
        }
        unsafe fn destroy(dict: *mut Dict) {
            unsafe { pyr_native_record_dict_drop(dict, BORROWED); }
        }
        unsafe fn set(self, d: *mut Dict, v: *mut c_void, p: *mut *mut c_void) -> i32 {
            unsafe { pyr_native_record_dict_set_take(d, self, v, p) }
        }
        unsafe fn delete(self, d: *mut Dict, p: *mut *mut c_void) -> i32 {
            unsafe { pyr_native_record_dict_delete_take(d, self, p) }
        }
        unsafe fn find(self, d: *const Dict) -> i64 {
            unsafe { pyr_native_record_dict_find(d, self) }
        }
        unsafe fn next(d: *const Dict, previous: i64) -> i64 {
            unsafe { pyr_native_record_dict_next(d, previous) }
        }
    }

    // All keys in these cases are immutable static ASCII. The C stored key
    // carries a view of this same literal, with no value ownership conflation.
    #[derive(Clone, Copy)]
    pub struct Text(pub(crate) &'static str);

    impl Text {
        fn view(self) -> KeyView {
            KeyView { data: self.0.as_ptr(), len: self.0.len() as u64, kind: 9,
                      aux: self.0.len() as u64, owner: ptr::null_mut() }
        }
    }

    impl Key for Text {
        const STRIDE: usize = 32;
        unsafe fn create(out: *mut *mut Dict) -> i32 {
            unsafe { pyr_native_strrecord_dict_new(out, RESERVE, 0) }
        }
        unsafe fn destroy(dict: *mut Dict) {
            unsafe { pyr_native_strrecord_dict_drop(dict, BORROWED); }
        }
        unsafe fn set(self, d: *mut Dict, v: *mut c_void, p: *mut *mut c_void) -> i32 {
            unsafe { pyr_native_strrecord_dict_set_take(d, &self.view(), v, u64::from(cfg!(b09)), ptr::null_mut(), p) }
        }
        unsafe fn delete(self, d: *mut Dict, p: *mut *mut c_void) -> i32 {
            unsafe { pyr_native_strrecord_dict_delete_take(d, &self.view(), p) }
        }
        unsafe fn find(self, d: *const Dict) -> i64 {
            unsafe { pyr_native_strrecord_dict_find(d, &self.view()) }
        }
        unsafe fn next(d: *const Dict, previous: i64) -> i64 {
            unsafe { pyr_native_strrecord_dict_next(d, previous) }
        }

    }

    #[cfg(b12)]
    pub struct KeySlots(*mut List);

    #[cfg(b12)]
    impl KeySlots {
        pub fn new(keys: &'static [&'static str]) -> Self {
            let mut list = ptr::null_mut();
            unsafe {
                assert_eq!(pyr_native_list_new(&mut list, keys.len() as u64, 8, 0), 0);
                let slots = (*list).data.cast::<&'static &'static str>();
                for (index, key) in keys.iter().enumerate() {
                    slots.add(index).write(key);
                }
                (*list).len = keys.len();
            }
            Self(list)
        }

        pub fn get(&self, index: usize) -> Text {
            unsafe {
                assert!(index < (*self.0).len);
                Text(*(*self.0).data.cast::<&'static &'static str>().add(index).read())
            }
        }
    }

    #[cfg(b12)]
    impl Drop for KeySlots {
        fn drop(&mut self) {
            unsafe { pyr_native_list_drop(self.0); }
        }
    }

    pub struct Table<K: Key, T>(*mut Dict, PhantomData<(K, T)>);

    impl<K: Key, T> Table<K, T> {
        pub fn new() -> Self {
            let mut dict = ptr::null_mut();
            unsafe { assert_eq!(K::create(&mut dict), 0); }
            Self(dict, PhantomData)
        }

        fn slot(&self, row: i64) -> *mut Owner<T> {
            assert!(row >= 0);
            unsafe { (*self.0).entries.add((row as usize + 1) * K::STRIDE - 8).cast() }
        }

        pub fn set(&mut self, key: K, item: Owner<T>) {
            let mut removed = ptr::null_mut();
            unsafe { assert_eq!(key.set(self.0, item.0.cast(), &mut removed), 0); }
            drop(Owner::<T>(removed.cast()));
        }

        pub fn delete(&mut self, key: K) {
            let mut removed = ptr::null_mut();
            unsafe { assert_eq!(key.delete(self.0, &mut removed), 0); }
            drop(Owner::<T>(removed.cast()));
        }

        pub fn get(&self, key: K) -> &Owner<T> {
            unsafe { &*self.slot(key.find(self.0)) }
        }

        pub fn for_each(&self, mut consume: impl FnMut(&Owner<T>)) {
            unsafe {
                let mut row = K::next(self.0, -1);
                while row >= 0 {
                    consume(&*self.slot(row));
                    row = K::next(self.0, row);
                }
            }
        }
    }

    impl<K: Key, T> Drop for Table<K, T> {
        fn drop(&mut self) {
            unsafe {
                let mut row = K::next(self.0, -1);
                while row >= 0 {
                    ptr::drop_in_place(self.slot(row));
                    row = K::next(self.0, row);
                }
                K::destroy(self.0);
            }
        }
    }
}

#[cfg(not(matched))]
use map::Table;
#[cfg(matched)]
use storage::Table;

#[cfg(not(matched))]
fn text(key: &'static str) -> &'static str { key }
#[cfg(matched)]
fn text(key: &'static str) -> storage::Text { storage::Text(key) }

#[repr(C)]
struct StackParent<'a> {
    child: &'a Child,
}

#[cfg(b01)]
fn workload(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        #[cfg(any(not(matched), stack_fields))]
        {
            let child = Child::new(i % 1024);
            let parent = StackParent { child: &child };
            total = total + parent.child.get() + parent.child.get();
        }
        #[cfg(all(matched, not(stack_fields)))]
        {
            let child = Owner::new(Child::new(i % 1024));
            let parent = parent(child.clone());
            total = parent.child.with(|c| total + c.get() + c.get());
        }
    }
    total
}

#[cfg(b02)]
fn workload(n: i64) -> i64 {
    let mut total = 0;
    #[cfg(not(matched))]
    {
        let left = Child::new(n % 1051);
        let right = Child::new(n % 1031 + 1);
        let a = (&left,);
        let b = (&right,);
        for i in 0..n {
            let item = if i % 3 == 0 { a.0 } else { b.0 };
            total += item.get() + i64::from(!ptr::eq(item, &left));
        }
    }
    #[cfg(matched)]
    {
        let left = Owner::new(Child::new(n % 1051));
        let a = parent(left.clone());
        let b = create(n % 1031 + 1);
        for i in 0..n {
            let chosen = if i % 3 == 0 { &a } else { &b };
            total += chosen.child.with(|item| item.get() + i64::from(!same(item, &left)));
        }
    }
    total
}

#[cfg(b03)]
fn workload(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        #[cfg(not(matched))]
        {
            struct UniqueParent(Box<Child>);
            fn consume(parent: UniqueParent) -> i64 { parent.0.get() }
            total += consume(UniqueParent(Box::new(Child::new(i % 1024))));
        }
        #[cfg(all(matched, stack_fields))]
        {
            fn consume(parent: StackParent<'_>) -> i64 { parent.child.get() }
            let child = Child::new(i % 1024);
            total += consume(StackParent { child: &child });
        }
        #[cfg(all(matched, not(stack_fields)))]
        { total += owned_value(create(i % 1024)); }
    }
    total
}

#[cfg(b04)]
fn workload(n: i64) -> i64 {
    #[cfg(any(not(matched), stack_fields))]
    {
        let child = Child::new(0);
        let mut total = 0;
        for i in 0..n {
            let left = StackParent { child: &child };
            let right = StackParent { child: &child };
            left.child.set(i % 1024);
            if ptr::eq(left.child, right.child) {
                total += right.child.get();
            }
        }
        total
    }
    #[cfg(all(matched, not(stack_fields)))]
    {
        let child = Owner::new(Child::new(0));
        let mut total = 0;
        for i in 0..n {
            let left = parent(child.clone());
            let right = parent(child.clone());
            left.child.with(|c| c.set(i % 1024));
            total += right.child.with(|r| left.child.with(|l| if same(l, r) { r.get() } else { 0 }));
        }
        total
    }
}

#[cfg(b05)]
fn workload(n: i64) -> i64 {
    let mut parents = Slots::new();
    for i in 0..n {
        let child = Owner::new(Child::new(i % 1024));
        parents.push(parent(child.clone()));
        parents.push(parent(child));
    }
    parents.iter().fold(0, |total, parent| total + parent.child.with(|child| child.get()))
}

#[cfg(b06)]
fn workload(n: i64) -> i64 {
    let first = Owner::new(Child::new(10));
    let second = Owner::new(Child::new(20));
    let parent = parent(first.clone());
    let mut total = 0;
    for i in 0..n {
        // Self-assignment evaluates the old field. The reference it denotes is
        // already in the slot and causes no visible replacement.
        parent.child.with(|_| ());
        let saved = parent.child.hold();
        parent.child.replace(second.clone());
        parent.child.with(|child| child.set(i % 1024));
        replace_with(&parent, &first).child.replace(saved.clone());
        total = total + saved.get() + parent.child.with(|child| child.get()) + second.get();
    }
    total
}

#[cfg(b07)]
fn workload(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        let p = create(i % 1024);
        let alias = identity(&p);
        let child = own_child(alias);
        if same(alias, &p) {
            total += child.get();
        }
    }
    total
}

#[cfg(b08)]
fn workload(n: i64) -> i64 {
    fn detach(value: i64) -> Owner<Child> {
        let mut p = create(value);
        let result = p.child.hold();
        p = create(value + 1);
        drop(p);
        result
    }
    (0..n).fold(0, |total, i| total + detach(i % 1024).get())
}

#[cfg(b09)]
fn workload(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        let child = Owner::new(Child::new(i % 1024));
        let p = parent(child.clone());
        let mut list = Slots::new();
        list.push(child.clone());
        let mut numeric = Table::new();
        numeric.set(1_i64, child.clone());
        let mut names = Table::new();
        names.set(text("child"), child.clone());
        p.child.with(|c| c.set(child.get() + 1));
        if same(&list[0], numeric.get(1)) && p.child.with(|c| same(names.get(text("child")), c)) {
            total = total + list[0].get() + numeric.get(1).get() + names.get(text("child")).get();
        }
    }
    total
}

#[cfg(b10)]
fn workload(n: i64) -> i64 {
    let mut values = Slots::new();
    for i in 0..n {
        values.push(create(i % 1024));
    }
    let mut total = 0;
    for i in 0..n {
        if i % 4 == 0 {
            values[i as usize] = create(i % 1024 + 1);
        }
        total += values[i as usize].child.with(|child| child.get());
    }
    for _ in 0..n / 2 {
        total += values.pop().unwrap().child.with(|child| child.get());
    }
    total
}

#[cfg(any(b11, b12))]
fn workload(n: i64) -> i64 {
    #[cfg(b11)]
    let key = |num: i64| num;
    #[cfg(all(b12, not(matched)))]
    let key = |num: i64| text(KEYS[num as usize]);
    #[cfg(all(b12, matched))]
    let keys = storage::KeySlots::new(&KEYS);
    #[cfg(all(b12, matched))]
    let key = |num: i64| keys.get(num as usize);
    let mut total = 0;
    for i in 0..n {
        let mut table = Table::new();
        for j in 0..72 {
            table.set(key(j), create((i + j) % 1024));
        }
        for j in 0..64 {
            table.delete(key(j));
        }
        for j in 0..8 {
            table.set(key(64 + j), create((i + j + 1) % 1024));
        }
        for j in 0..64 {
            table.set(key(72 + j), create((i + j + 2) % 1024));
        }
        table.for_each(|p| total += p.child.with(|child| child.get()));
    }
    total
}

#[cfg(b13)]
fn workload(n: i64) -> i64 {
    #[cfg(any(not(matched), stack_fields))]
    {
        #[repr(C)]
        struct Wide<'a> { first: &'a Child, second: &'a Child, third: &'a Child, fourth: &'a Child }
        #[repr(C)]
        struct Root<'a> { left: &'a Wide<'a>, right: &'a Wide<'a> }
        let mut total = 0;
        for i in 0..n {
            let child = Child::new(i % 1024);
            let parent = Wide { first: &child, second: &child, third: &child, fourth: &child };
            let root = Root { left: &parent, right: &parent };
            if ptr::eq(root.left.first, root.right.fourth) {
                total += root.right.second.get();
            }
        }
        total
    }
    #[cfg(all(matched, not(stack_fields)))]
    {
        #[repr(C)]
        struct Wide { first: Owner<Child>, second: Owner<Child>, third: Owner<Child>, fourth: Owner<Child> }
        #[repr(C)]
        struct Root { left: Owner<Wide>, right: Owner<Wide> }
        let mut total = 0;
        for i in 0..n {
            let child = Owner::new(Child::new(i % 1024));
            let parent = Owner::new(Wide {
                first: child.clone(), second: child.clone(), third: child.clone(), fourth: child
            });
            let root = Owner::new(Root { left: parent.clone(), right: parent });
            if same(&root.left.first, &root.right.fourth) {
                total += root.right.second.get();
            }
        }
        total
    }
}

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    let n: i64 = input.trim().parse().unwrap();
    println!("{}", workload(n));
}
