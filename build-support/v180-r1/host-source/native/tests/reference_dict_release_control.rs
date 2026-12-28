#[cfg(not(matched))]
use indexmap::IndexMap;
#[cfg(not(matched))]
use std::rc::Rc;

#[cfg(matched)]
mod storage {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    #[repr(C)]
    pub struct View {
        data: *const u8,
        length: u64,
        kind: u64,
        extent: u64,
        owner: *mut c_void,
    }

    impl View {
        pub fn new(value: &str) -> Self {
            let bytes = value.len() as u64;
            let (kind, points) = if value.is_ascii() {
                (9, bytes)
            } else {
                (16, value.chars().count() as u64)
            };
            Self { data: value.as_ptr(), length: points, kind, extent: bytes, owner: null_mut() }
        }
        pub fn length(&self) -> u64 { self.length }
        pub fn latin1(value: &[u8]) -> Self {
            let len = value.len() as u64;
            Self { data: value.as_ptr(), length: len, kind: 1, extent: len, owner: null_mut() }
        }
        pub fn text(&self) -> &str {
            // The fixture supplies either ASCII or a UTF-8 source to the C map.
            unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.data, self.extent as usize))
            }
        }
    }

    unsafe extern "C" {
        fn pyr_native_strrefdict_new(out: *mut *mut c_void, capacity: u64, shared: u64) -> i32;
        fn pyr_native_strrefdict_drop(dict: *mut c_void);
        fn pyr_native_strrefdict_set(dict: *mut c_void, key: *const View, value: *const View,
            static_key: u64, static_value: u64, key_move: *mut *mut c_void, value_move: *mut *mut c_void) -> i32;
        fn pyr_native_strrefdict_replace(dict: *mut c_void, row: u64, value: *const View,
            static_value: u64, value_move: *mut *mut c_void) -> i32;
        fn pyr_native_strrefdict_find_static_parts(dict: *const c_void, data: *const u8,
            length: u64, kind: u64, extent: u64) -> i64;
        #[cfg(memo_window)]
        fn pyr_native_strrefdict_find_static_window(dict: *const c_void, data: *const u8,
            length: u64, kind: u64, extent: u64) -> i64;
        fn pyr_native_strrefdict_value(out: *mut View, dict: *const c_void, row: u64, borrow: u64) -> i32;
        fn pyr_native_strrefdict_delete(dict: *mut c_void, key: *const View) -> i32;
        fn pyr_native_strrefdict_key(out: *mut View, dict: *const c_void, row: u64) -> i32;
        fn pyr_native_strrefdict_next(dict: *const c_void, previous: i64) -> i64;
        fn pyr_native_ref_acquire(out: *mut View, value: *const View, program_static: i32) -> i32;
        fn pyr_native_ref_owner_drop(owner: *mut c_void);
    }

    pub struct Owned(pub View);
    impl Owned {
        pub fn new(value: &str) -> Self {
            let view = View::new(value);
            let mut out = View::new("");
            assert_eq!(unsafe { pyr_native_ref_acquire(&mut out, &view, 0) }, 0);
            Self(out)
        }
        pub fn length(&self) -> u64 { self.0.length() }
    }
    impl Drop for Owned {
        fn drop(&mut self) { unsafe { pyr_native_ref_owner_drop(self.0.owner) } }
    }

    pub struct Map(*mut c_void);
    impl Map {
        pub fn new(capacity: usize) -> Self {
            let mut dict = null_mut();
            assert_eq!(unsafe { pyr_native_strrefdict_new(&mut dict, capacity as u64, 0) }, 0);
            Self(dict)
        }
        pub fn set(&mut self, key: &'static str, value: &'static str) {
            self.put(&View::new(key), &View::new(value), 2, 1);
        }
        pub fn set_shared(&mut self, key: &'static str, value: &Owned) {
            self.put(&View::new(key), &value.0, 2, 0);
        }
        pub fn set_range(&mut self, key: &str, value: &str) {
            self.put(&View::new(key), &View::new(value), 0, 0);
        }
        pub fn set_static_value(&mut self, key: &str, value: &'static str) {
            self.put(&View::new(key), &View::new(value), 0, 1);
        }
        pub fn set_latin1(&mut self, key: &'static [u8], value: &'static str) {
            self.put(&View::latin1(key), &View::new(value), 2, 1);
        }
        fn put(&mut self, key: &View, value: &View, static_key: u64, static_value: u64) {
            assert_eq!(unsafe {
                pyr_native_strrefdict_set(self.0, key, value, static_key, static_value, null_mut(), null_mut())
            }, 0);
        }
        fn find_static(&self, key: &'static str) -> i64 {
            let key = View::new(key);
            unsafe { pyr_native_strrefdict_find_static_parts(self.0, key.data, key.length, key.kind, key.extent) }
        }
        pub fn get_len(&self, key: &'static str) -> u64 {
            self.value(self.find_static(key), true).length()
        }
        pub fn get_view_len(&self, key: &View) -> u64 {
            let row = unsafe {
                pyr_native_strrefdict_find_static_parts(self.0, key.data, key.length, key.kind, key.extent)
            };
            self.value(row, true).length()
        }
        pub fn get_window_len(&self, key: &View) -> u64 {
            #[cfg(memo_window)]
            {
                let row = unsafe {
                    pyr_native_strrefdict_find_static_window(self.0, key.data, key.length, key.kind, key.extent)
                };
                self.value(row, true).length()
            }
            #[cfg(not(memo_window))]
            self.get_view_len(key)
        }
        fn value(&self, row: i64, borrow: bool) -> View {
            assert!(row >= 0);
            let mut out = View::new("");
            assert_eq!(unsafe { pyr_native_strrefdict_value(&mut out, self.0, row as u64, borrow as u64) }, 0);
            out
        }
        pub fn owned(&self, key: &'static str) -> Owned {
            Owned(self.value(self.find_static(key), false))
        }
        pub fn delete(&mut self, key: &str) {
            assert_eq!(unsafe { pyr_native_strrefdict_delete(self.0, &View::new(key)) }, 0);
        }
        pub fn len(&self) -> u64 { unsafe { *self.0.cast::<u64>().add(3) } }
        pub fn update_all(&mut self, value: &'static str) -> u64 {
            let mut previous = -1;
            let mut total = 0;
            loop {
                let row = unsafe { pyr_native_strrefdict_next(self.0, previous) };
                if row < 0 { return total }
                total += self.value(row, true).length();
                assert_eq!(unsafe { pyr_native_strrefdict_replace(self.0, row as u64, &View::new(value), 1, null_mut()) }, 0);
                previous = row;
            }
        }
        pub fn ordered_key_score(&self) -> u64 {
            let mut previous = -1;
            let mut total = 0u64;
            loop {
                let row = unsafe { pyr_native_strrefdict_next(self.0, previous) };
                if row < 0 { return total }
                let mut key = View::new("");
                assert_eq!(unsafe { pyr_native_strrefdict_key(&mut key, self.0, row as u64) }, 0);
                let key = Owned(key);
                total = total * 7 + key.0.text().len() as u64;
                previous = row;
            }
        }
    }
    impl Drop for Map {
        fn drop(&mut self) { unsafe { pyr_native_strrefdict_drop(self.0) } }
    }
}

#[cfg(matched)]
use storage::Map as Static;
#[cfg(not(matched))]
struct Static(IndexMap<&'static str, &'static str>);
#[cfg(not(matched))]
impl Static {
    fn new(capacity: usize) -> Self { Self(IndexMap::with_capacity(capacity)) }
    fn set(&mut self, key: &'static str, value: &'static str) { self.0.insert(key, value); }
    fn get_len(&self, key: &'static str) -> u64 { self.0[key].chars().count() as u64 }
    fn delete(&mut self, key: &str) { assert!(self.0.shift_remove(key).is_some()); }
    fn update_all(&mut self, value: &'static str) -> u64 {
        let mut total = 0;
        for item in self.0.values_mut() {
            total += item.len() as u64;
            *item = value;
        }
        total
    }
    fn ordered_key_score(&self) -> u64 {
        self.0.keys().fold(0, |total, key| total * 7 + key.len() as u64)
    }
}

fn key(i: usize) -> [u8; 4] {
    let a = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_+";
    [a[i&63], a[(i>>6)&63], a[(i>>12)&63], a[(i>>18)&63]]
}

fn long_cross(n: usize) -> u64 {
    static DATA: &str = include_str!("long-key.txt");
    static FRAME: &str = concat!("!", include_str!("long-key.txt"));
    let mut map = Static::new(1);
    map.set(DATA, "é😀");
    let mut result = 0;
    #[cfg(matched)]
    let views = [storage::View::new(&FRAME[1..]), storage::View::new(DATA)];
    for i in 0..n {
        #[cfg(matched)]
        { result += map.get_view_len(&views[i & 1]); }
        #[cfg(not(matched))]
        {
            let k = if i & 1 == 0 { &FRAME[1..] } else { DATA };
            result += map.0[k].chars().count() as u64;
        }
    }
    result
}

fn cross_view(n: usize) -> u64 {
    let mut map = Static::new(0);
    #[cfg(matched)]
    for _ in 0..4 { map.set_latin1(&[0xe9], "five"); }
    #[cfg(not(matched))]
    for _ in 0..4 { map.set("é", "five"); }
    let source = "x😀éééé";
    let mut total = 0;
    for i in 0..n {
        let offset = 5 + 2 * (i & 3);
        let slice = &source[offset..offset + 2];
        #[cfg(matched)]
        { total += map.get_window_len(&storage::View::new(slice)); }
        #[cfg(not(matched))]
        { total += map.get_len(slice); }
    }
    total
}

fn fixed(n: usize) -> u64 {
    let mut map = Static::new(2);
    map.set("a", "one");
    map.set("bb", "seven");
    let mut sum = 0;
    for i in 0..n as u64 {
        sum += if (i + sum) % 5 < 2 { map.get_len("a") } else { map.get_len("bb") };
    }
    sum
}

fn replace(n: usize) -> u64 {
    let mut map = Static::new(3);
    map.set("a", "one");
    map.set("bb", "seven");
    map.set("ccc", "four");
    let mut result = 0;
    for i in 0..n {
        if i % 3 == 0 {
            map.delete("a");
            map.set("a", "one");
        }
        result += map.update_all(if i & 1 == 0 { "two" } else { "eight" });
    }
    result + map.ordered_key_score()
}

fn self_assign(n: usize) -> u64 {
    let mut map = Static::new(2);
    map.set("a", "one");
    map.set("bb", "seven");
    let mut total = 0;
    for i in 0..n {
        let key = if (total + i as u64) % 5 == 0 { "a" } else { "bb" };
        // Both loads remain observable on a missing key. For a known
        // successful lookup, an identical replacement has no effect.
        total += map.get_len(key);
    }
    total
}

fn created(value: &'static str) -> Static {
    let mut map = Static::new(2);
    map.set("value", value);
    map.set("value", value);
    map
}

fn returned(n: usize) -> u64 {
    let mut result = 0;
    for i in 0..n {
        let map = created(if i & 1 == 0 { "one" } else { "eight" });
        #[cfg(matched)]
        let value = map.owned("value");
        #[cfg(not(matched))]
        let value = map.0["value"];
        drop(map);
        #[cfg(matched)]
        { result += value.length(); }
        #[cfg(not(matched))]
        { result += value.len() as u64; }
    }
    result
}

fn shared(n: usize) -> u64 {
    let mut total = 0;
    #[cfg(matched)]
    let mut map = storage::Map::new(2);
    #[cfg(not(matched))]
    let mut map = IndexMap::with_capacity(2);
    for i in 0..n {
        let raw = key(i);
        let prefix = std::str::from_utf8(&raw).unwrap();
        let mut text = String::with_capacity(5);
        text.push_str(prefix);
        text.push('!');
        #[cfg(matched)]
        {
            let owned = storage::Owned::new(&text);
            map.set_shared("a", &owned);
            map.set_shared("b", &owned);
            let saved = map.owned("a");
            map.set("a", "new");
            total += saved.length() + map.get_len("b");
        }
        #[cfg(not(matched))]
        {
            let owned = Rc::<str>::from(text);
            map.insert("a", Rc::clone(&owned));
            map.insert("b", owned);
            let saved = Rc::clone(&map["a"]);
            map.insert("a", Rc::from("new"));
            total += (saved.len() + map["b"].len()) as u64;
        }
    }
    total
}

fn stores(n: usize, ranges: bool) -> u64 {
    if ranges {
        return small_range(n);
    }
    #[cfg(matched)]
    let mut maps = std::array::from_fn::<_, 3, _>(|_| storage::Map::new(0));
    #[cfg(not(matched))]
    let mut maps = std::array::from_fn::<_, 3, _>(|_| IndexMap::<String, &'static str>::new());
    for i in 0..n {
        let raw = key(i);
        let k = std::str::from_utf8(&raw).unwrap();
        for map in &mut maps {
            #[cfg(matched)]
            map.set_static_value(k, "body");
            #[cfg(not(matched))]
            map.insert(k.to_owned(), "body");
        }
    }
    maps.iter().map(|m| m.len() as u64).sum()
}

fn small_range(n: usize) -> u64 {
    #[cfg(matched)]
    let mut map = storage::Map::new(0);
    #[cfg(not(matched))]
    let mut map = IndexMap::<String, String>::new();
    for i in 0..n {
        let raw = key(i);
        let k = std::str::from_utf8(&raw).unwrap();
        let mut root = String::with_capacity(8196);
        root.push_str(k);
        root.push_str(include_str!("large-body.txt"));
        let root = std::hint::black_box(root);
        let range = &root[..2];
        #[cfg(matched)]
        map.set_range(k, range);
        #[cfg(not(matched))]
        map.insert(k.to_owned(), range.to_owned());
    }
    map.len() as u64
}

fn churn(n: usize) -> u64 {
    #[cfg(matched)]
    let mut map = storage::Map::new(0);
    #[cfg(not(matched))]
    let mut map = IndexMap::<String, &'static str>::new();
    for i in 0..n {
        let raw = key(i % 64);
        let k = std::str::from_utf8(&raw).unwrap();
        #[cfg(matched)]
        {
            map.set_static_value(k, "text");
            if i % 64 < 48 { map.delete(k); }
        }
        #[cfg(not(matched))]
        {
            map.insert(k.to_owned(), "text");
            if i % 64 < 48 { map.shift_remove(k); }
        }
    }
    map.len() as u64
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap();
    let n = input.trim().parse().unwrap();
    let name = std::env::args().nth(1).unwrap();
    let result = match name.as_str() {
        "long-cross" => long_cross(n),
        "cross-view" => cross_view(n),
        "fixed-key" => fixed(n),
        "self-assign" => self_assign(n),
        "delete-iterate-update" => replace(n),
        "function-return-duplicate" => returned(n),
        "shared-retained" => shared(n),
        "many-live" => stores(n, false),
        "small-range" => stores(n, true),
        "compaction" => churn(n),
        _ => unreachable!(),
    };
    println!("{result}");
}
