use std::{cell::Cell, io, ptr};

#[repr(C)]
struct Parent<'a> {
    child: &'a Cell<i64>,
}

// Fixed dictionaries in this storage mode only materialize the values.
// A lookup compares against the key known at the allocation site.
#[inline]
fn fixed_get<K: Eq, T>(rows: &[T; 1], stored: K, query: K) -> &T {
    assert!(stored == query);
    &rows[0]
}

fn main() {
    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();
    let n: i64 = input.trim().parse().unwrap();
    let mut total = 0;
    for i in 0..n {
        let child = Cell::new(i % 1024);
        let parent = Parent { child: &child };
        let list = [&child];
        let numeric = [&child];
        let names = [&child];
        parent.child.set(child.get() + 1);
        if ptr::eq(list[0], *fixed_get(&numeric, 1_i64, 1_i64))
            && ptr::eq(*fixed_get(&names, "child", "child"), parent.child)
        {
            total = total + list[0].get() + fixed_get(&numeric, 1_i64, 1_i64).get()
                + fixed_get(&names, "child", "child").get();
        }
    }
    println!("{total}");
}
