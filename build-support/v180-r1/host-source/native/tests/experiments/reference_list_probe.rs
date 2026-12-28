//! Isolated string slots. Run one layout and one ownership case per process.
use std::hint::black_box;
use std::rc::Rc;

#[repr(C)]
struct View {
    data: *const u8,
    points: usize,
    kind: usize,
    auxiliary: usize,
    owner: usize,
}

#[repr(C)]
struct Slot32 {
    data: *const u8,
    shape: usize,
    bytes: usize,
    owner: usize,
}

#[repr(C)]
struct Slot24 {
    data: *const u8,
    shape: usize,
    owner: usize,
}

trait Slot {
    fn from_ascii(s: &str) -> Self;
    fn points(&self) -> usize;
}
impl Slot for View {
    fn from_ascii(s: &str) -> Self {
        Self {
            data: s.as_ptr(),
            points: s.len(),
            kind: 9,
            auxiliary: s.len(),
            owner: 0,
        }
    }
    fn points(&self) -> usize {
        self.points
    }
}
impl Slot for Slot32 {
    fn from_ascii(s: &str) -> Self {
        Self {
            data: s.as_ptr(),
            shape: (s.len() << 5) | 9,
            bytes: s.len(),
            owner: 0,
        }
    }
    fn points(&self) -> usize {
        self.shape >> 5
    }
}
impl Slot for Slot24 {
    fn from_ascii(s: &str) -> Self {
        Self {
            data: s.as_ptr(),
            shape: (s.len() << 5) | 9,
            owner: 0,
        }
    }
    fn points(&self) -> usize {
        self.shape >> 5
    }
}
const TEXT: [&str; 2] = ["start", "ending!"];

fn slots<T: Slot>(n: usize) -> usize {
    let list: Vec<T> = (0..n).map(|i| T::from_ascii(TEXT[i & 1])).collect();
    scan(&list)
}

fn scan<T: Slot>(list: &[T]) -> usize {
    black_box(list).iter().map(|slot| slot.points()).sum()
}

fn main() {
    let mode = std::env::args().nth(1).expect("layout");
    let n: usize = std::io::stdin()
        .lines()
        .next()
        .unwrap()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let result = match mode.as_str() {
        "40" => slots::<View>(n),
        "32" => slots::<Slot32>(n),
        "24" => slots::<Slot24>(n),
        "8" => {
            let views = TEXT.map(View::from_ascii);
            let list: Vec<&View> = (0..n).map(|i| &views[i & 1]).collect();
            black_box(&list).iter().map(|value| value.points).sum()
        }
        "static" => {
            let mut list = Vec::new();
            for i in 0..n {
                list.push(TEXT[i & 1]);
            }
            black_box(&list).iter().map(|s| s.len()).sum()
        }
        "owned" => {
            let mut list = Vec::new();
            for i in 0..n {
                list.push(String::from(TEXT[i & 1]));
            }
            black_box(&list).iter().map(|s| s.len()).sum()
        }
        "shared" => {
            let roots = TEXT.map(Rc::<str>::from);
            let mut list = Vec::new();
            for i in 0..n {
                list.push(Rc::clone(&roots[i & 1]));
            }
            black_box(&list).iter().map(|s| s.len()).sum()
        }
        #[cfg(matched)]
        mode if mode.starts_with("compact-") => same_storage::compact(&mode[8..], n),
        #[cfg(matched)]
        mode if mode.starts_with("matched-") => same_storage::run(&mode[8..], n),
        _ => panic!("unknown layout"),
    };
    println!("{result}");
}

#[cfg(matched)]
mod same_storage {
    use super::{TEXT, View};
    use std::ffi::c_void;
    use std::ptr::null_mut;

    #[repr(C)]
    struct List {
        data: *const View,
        len: usize,
        capacity: usize,
    }

    #[repr(C)]
    struct Input {
        view: View,
        moved: *mut usize,
        program_static: u64,
    }

    unsafe extern "C" {
        fn pyr_native_list_new(list: *mut *mut List, n: u64, stride: u64, shared: u64) -> i32;
        fn pyr_native_list_reserve_one(list: *mut List, stride: u64) -> i32;
        fn pyr_native_list_drop(list: *mut List);
        fn pyr_native_ref_list_new_layout(list: *mut *mut List, items: *const Input,
                                         n: u64, shared: u64, layout: u64) -> i32;
        fn pyr_native_ref_list_append_layout(list: *mut List, input: *const Input, layout: u64) -> i32;
        fn pyr_native_ref_list_drop_layout(list: *mut List, layout: u64);
        fn pyr_native_ref_list_new(
            list: *mut *mut List,
            items: *const Input,
            n: u64,
            shared: u64,
        ) -> i32;
        fn pyr_native_ref_list_append(list: *mut List, input: *const Input) -> i32;
        fn pyr_native_ref_list_drop(list: *mut List);
        fn pyr_native_ref_owner_drop(owner: *mut c_void);
        fn pyr_native_string_concat_shared(
            out: *mut View,
            a: *const u8,
            al: u64,
            ak: u64,
            ax: u64,
            b: *const u8,
            bl: u64,
            bk: u64,
            bx: u64,
            policy: u32,
        ) -> i32;
        fn pyr_native_string_concat_direct(
            out: *mut View,
            a: *const u8,
            al: u64,
            ax: u64,
            b: *const u8,
            bl: u64,
            bx: u64,
            kind: u64,
        ) -> i32;
    }

    fn parts(text: &str) -> (&str, &str) {
        text.split_at(text.len() - 1)
    }

    fn joined(text: &str, shared: bool) -> View {
        use super::Slot;
        let (a, b) = parts(text);
        let al = a.len() as u64;
        let mut out = View::from_ascii("");
        let status = unsafe {
            if shared {
                pyr_native_string_concat_shared(
                    &mut out,
                    a.as_ptr(),
                    al,
                    9,
                    al,
                    b.as_ptr(),
                    1,
                    9,
                    1,
                    0,
                )
            } else {
                pyr_native_string_concat_direct(&mut out, a.as_ptr(), al, al, b.as_ptr(), 1, 1, 9)
            }
        };
        assert_eq!(status, 0);
        out
    }

    pub fn compact(mode: &str, n: usize) -> usize {
        use super::Slot;
        const WHOLE: u64 = 2;
        const PACKED: u64 = 4;
        let mut list: *mut List = null_mut();
        if mode == "static" || mode == "static-literals" {
            let views = TEXT.map(View::from_ascii);
            unsafe {
                assert_eq!(pyr_native_list_new(&mut list, 0, 8, 0), 0);
                for i in 0..n {
                    if (*list).len == (*list).capacity {
                        assert_eq!(pyr_native_list_reserve_one(list, 8), 0);
                    }
                    (*list).data.cast_mut().cast::<&View>().add(i).write(&views[i & 1]);
                    (*list).len += 1;
                }
                let total = (0..n).map(|i| (**(*list).data.cast::<&View>().add(i)).points).sum();
                pyr_native_list_drop(list);
                return total;
            }
        }
        let (layout, roots) = if mode == "shared" {
            (WHOLE, TEXT.map(|text| joined(text, true)))
        } else {
            assert_eq!(mode, "owned");
            (PACKED, TEXT.map(View::from_ascii))
        };
        unsafe {
            assert_eq!(pyr_native_ref_list_new_layout(&mut list, std::ptr::null(), 0, 0, layout), 0);
            for i in 0..n {
                let root = &roots[i & 1];
                let view = if layout == PACKED {
                    joined(TEXT[i & 1], false)
                } else {
                    View { data: root.data, points: root.points, kind: root.kind,
                           auxiliary: root.auxiliary, owner: root.owner }
                };
                let mut owner = view.owner;
                let moved = if layout == PACKED { &mut owner } else { null_mut() };
                let input = Input { view, moved, program_static: 0 };
                assert_eq!(pyr_native_ref_list_append_layout(list, &input, layout), 0);
            }
            let words = (*list).data.cast::<usize>();
            let total = if layout == WHOLE {
                (0..n).map(|i| {
                    // Every slot holds a tagged shared root with a view after the count.
                    let root = (*words.add(i) & !1) as *const usize;
                    (*root.add(1).cast::<View>()).points
                }).sum()
            } else {
                (0..n).map(|i| (*words.add(i * 3 + 2) >> 5) & ((1 << 29) - 1)).sum()
            };
            pyr_native_ref_list_drop_layout(list, layout);
            for root in roots {
                pyr_native_ref_owner_drop(root.owner as *mut c_void);
            }
            total
        }
    }

    pub fn run(mode: &str, n: usize) -> usize {
        use super::Slot;
        let roots = if mode == "shared" {
            TEXT.map(|s| joined(s, true))
        } else {
            TEXT.map(View::from_ascii)
        };
        let mut list = null_mut();
        // Both implementations receive the same storage and ownership contract.
        assert_eq!(
            unsafe { pyr_native_ref_list_new(&mut list, std::ptr::null(), 0, 0) },
            0
        );
        for i in 0..n {
            let root = &roots[i & 1];
            let view = if mode == "owned" {
                joined(TEXT[i & 1], false)
            } else {
                View {
                    data: root.data,
                    points: root.points,
                    kind: root.kind,
                    auxiliary: root.auxiliary,
                    owner: root.owner,
                }
            };
            let mut owner = view.owner;
            let input = Input {
                view,
                moved: if mode == "owned" {
                    &mut owner
                } else {
                    null_mut()
                },
                program_static: u64::from(mode == "static-borrowed"),
            };
            assert_eq!(unsafe { pyr_native_ref_list_append(list, &input) }, 0);
            if mode == "owned" {
                assert_eq!(owner, 0);
            }
        }
        let result = if n == 0 {
            0
        } else {
            let list = unsafe { &*list };
            assert_eq!(list.len, n);
            unsafe { std::slice::from_raw_parts(list.data, list.len) }
                .iter()
                .map(|view| view.points)
                .sum()
        };
        unsafe {
            pyr_native_ref_list_drop(list);
            for root in roots {
                pyr_native_ref_owner_drop(root.owner as *mut c_void);
            }
        }
        result
    }
}
