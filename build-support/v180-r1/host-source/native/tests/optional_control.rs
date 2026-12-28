use super::Owner;

#[cfg(matched)]
#[repr(C)]
#[derive(Clone, Copy)]
struct Tagged<T> {
    present: u8,
    value: T,
}

#[cfg(matched)]
impl<T: Copy + Default> Tagged<T> {
    fn new(value: Option<T>) -> Self {
        Self { present: u8::from(value.is_some()), value: value.unwrap_or_default() }
    }

    fn get(self) -> Option<T> {
        (self.present != 0).then_some(self.value)
    }
}

#[cfg(c11)]
pub fn work(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        let value = (i % 2 == 0).then_some(i);
        let enabled = (i % 7 != 0).then_some(true);
        #[cfg(matched)]
        let (value, enabled) = (Tagged::new(value).get(), Tagged::new(enabled).get());
        total += match (value, enabled) {
            (None, _) => 3,
            (Some(value), Some(true)) => value % 503,
            _ => 5,
        };
    }
    total
}

#[cfg(c12)]
use std::cell::Cell;

#[cfg(all(c12, not(matched)))]
type OptionalRef<T> = Option<Owner<T>>;

#[cfg(all(c12, matched))]
#[repr(transparent)]
struct OptionalRef<T>(Option<std::ptr::NonNull<T>>);

#[cfg(all(c12, matched))]
impl<T> OptionalRef<T> {
    fn new(owner: Option<Owner<T>>) -> Self {
        Self(owner.map(|owner| {
            let pointer = std::ptr::NonNull::new(owner.raw_pointer()).unwrap();
            std::mem::forget(owner);
            pointer
        }))
    }

    fn get(&self) -> Option<Owner<T>> {
        self.0.map(|pointer| unsafe {
            let borrowed = std::mem::ManuallyDrop::new(Owner::from_pointer(pointer.as_ptr()));
            Owner::clone(&borrowed)
        })
    }

    fn take(&mut self) -> Option<Owner<T>> {
        self.0.take().map(|pointer| unsafe { Owner::from_pointer(pointer.as_ptr()) })
    }
}

#[cfg(all(c12, matched))]
impl<T> Drop for OptionalRef<T> {
    fn drop(&mut self) {
        if let Some(pointer) = self.0 {
            unsafe { drop(Owner::from_pointer(pointer.as_ptr())); }
        }
    }
}

#[cfg(c12)]
#[repr(C)]
struct BoxedEntry {
    value: OptionalRef<Cell<i64>>,
}

#[cfg(all(c12, not(matched)))]
fn protect(existing: &Owner<Cell<i64>>) -> OptionalRef<Cell<i64>> {
    let mut parent = Owner::new(BoxedEntry { value: Some(existing.clone()) });
    let saved = parent.value.clone();
    Owner::get_mut(&mut parent).unwrap().value = None;
    Owner::get_mut(&mut parent).unwrap().value = Some(Owner::new(Cell::new(23)));
    saved
}

#[cfg(all(c12, matched))]
fn protect(existing: &Owner<Cell<i64>>) -> OptionalRef<Cell<i64>> {
    let mut parent = Owner::new(BoxedEntry { value: OptionalRef::new(Some(existing.clone())) });
    let saved = parent.value.get();
    parent.exclusive().value = OptionalRef::new(None);
    parent.exclusive().value = OptionalRef::new(Some(Owner::new(Cell::new(23))));
    OptionalRef::new(saved)
}

#[cfg(c12)]
pub fn work(n: i64) -> i64 {
    let source = Owner::new(Cell::new(5));
    let mut total = 0;
    for i in 0..n {
        source.set(i % 17);
        let saved = protect(&source);
        #[cfg(matched)]
        let saved = { let mut saved = saved; saved.take() };
        if let Some(value) = saved {
            total += value.get();
        }
    }
    total
}

#[cfg(all(c13, matched))]
mod quantities {
    use super::super::field_string::View;
    use std::{ffi::c_void, ptr};

    #[repr(C)]
    struct Row {
        data: *const u8,
        extent: u64,
        owner: *mut c_void,
        value: i64,
    }

    #[repr(C)]
    struct Raw {
        buckets: *mut u32,
        entries: *mut Row,
    }

    unsafe extern "C" {
        fn pyr_native_strdict_new(out: *mut *mut Raw, reserve: u64, shared: u64) -> i32;
        fn pyr_native_strdict_set(dict: *mut Raw, key: *const View, value: i64,
            static_key: u64, key_move: *mut *mut c_void) -> i32;
        fn pyr_native_strdict_find_parts(dict: *const Raw, data: *const u8, points: u64,
            kind: u64, bytes: u64) -> i64;
        fn pyr_native_strdict_release(dict: *mut Raw);
    }

    #[repr(transparent)]
    pub(super) struct Table(*mut Raw);

    impl Table {
        pub(super) fn new(items: [(View, i64); 2]) -> Self {
            unsafe {
                let mut table = ptr::null_mut();
                assert_eq!(pyr_native_strdict_new(&mut table, items.len() as u64, 1), 0);
                let table = Self(table);
                for (key, value) in items {
                    assert_eq!(pyr_native_strdict_set(table.0, &key, value, 1, ptr::null_mut()), 0);
                }
                table
            }
        }

        pub(super) fn get(&self, key: View) -> i64 {
            let (data, points, kind, bytes) = key.parts();
            unsafe {
                let index = pyr_native_strdict_find_parts(self.0, data, points, kind, bytes);
                assert!(index >= 0);
                (*(*self.0).entries.add(index as usize)).value
            }
        }
    }

    impl Drop for Table {
        fn drop(&mut self) {
            unsafe { pyr_native_strdict_release(self.0); }
        }
    }
}

#[cfg(c13)]
#[repr(C)]
struct Item<T> {
    name: T,
    price: i64,
}

#[cfg(c13)]
#[repr(C)]
struct Order<I, Q, D> {
    items: I,
    quantities: Q,
    discount: D,
}

#[cfg(all(c13, not(matched)))]
pub fn work(n: i64) -> i64 {
    let apple = Owner::new(Item { name: "apple", price: 7 });
    let bread = Owner::new(Item { name: "bread", price: 11 });
    let mut order = Owner::new(Order {
        items: Owner::new(vec![apple, bread]),
        quantities: Owner::new(indexmap::IndexMap::from([("apple", 2), ("bread", 3)])),
        discount: None,
    });
    let mut result = 0;
    for i in 0..n {
        Owner::get_mut(&mut order).unwrap().discount = (i % 2 == 0).then_some(3);
        let mut amount = 0;
        for item in order.items.iter() {
            amount += item.price * order.quantities[item.name];
        }
        result += amount - order.discount.unwrap_or(0);
    }
    let saved = order.items.clone();
    result + saved[0].price
}

#[cfg(all(c13, matched))]
pub fn work(n: i64) -> i64 {
    use super::{field_string::View, nested_control::storage::List};
    let apple = View::literal("apple", 5);
    let bread = View::literal("bread", 5);
    let items = List::new();
    items.push(Owner::new(Item { name: apple, price: 7 }));
    items.push(Owner::new(Item { name: bread, price: 11 }));
    let mut order = Owner::new(Order {
        items,
        quantities: quantities::Table::new([(apple, 2), (bread, 3)]),
        discount: Tagged::new(None::<i64>),
    });
    let mut result = 0;
    for i in 0..n {
        order.exclusive().discount = Tagged::new((i % 2 == 0).then_some(3));
        let mut amount = 0;
        for index in 0..order.items.len() {
            // The list and its slots are read-only throughout the loop.
            let item = unsafe { order.items.borrow_unchanged(index) };
            amount += item.price * order.quantities.get(item.name);
        }
        result += amount - order.discount.get().unwrap_or(0);
    }
    let saved = order.items.clone();
    result + unsafe { saved.borrow_unchanged(0) }.price
}
