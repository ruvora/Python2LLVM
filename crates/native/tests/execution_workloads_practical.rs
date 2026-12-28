//! Practical Rust semantic controls for the V173 execution workload preflight.
#![cfg(not(test))]
use std::io;

#[cfg(all(matched, any(d02, d03, d05, d07, d08, d09, d12)))]
#[path = "execution_workloads_storage.rs"]
mod storage;
#[cfg(all(matched, any(d02, d03, d05, d07, d08, d09, d12)))]
use storage::exercise;

#[cfg(d01)]
fn exercise(count: i64) {
    #[repr(C)]
    struct Record {
        value: i64,
    }
    impl Record {
        fn step(&mut self, delta: i64) -> i64 {
            self.value += delta;
            self.value
        }
    }
    fn increment(value: i64) -> i64 {
        value + 1
    }
    let mut record = Record { value: 0 };
    for index in 0..count {
        record.step(increment(index % 7));
    }
    println!("{}", record.value);
}

#[cfg(all(d02, not(matched)))]
fn exercise(count: i64) {
    fn record(trace: &mut Vec<i64>, value: i64) -> i64 {
        trace.push(value);
        value
    }
    fn route(left: i64, right: i64, tail: i64, shared: &mut Vec<i64>) -> i64 {
        shared.push(left);
        100 * left + 10 * right + tail + i64::try_from(shared.len()).unwrap()
    }
    let mut trace = Vec::new();
    let mut shared = vec![1];
    let mut total = 0;
    for index in 0..count {
        let left = record(&mut trace, index % 5);
        let tail = record(&mut trace, 3);
        let right = record(&mut trace, 2);
        total += route(left, right, tail, &mut shared);
        total += route(0, 2, 3, &mut shared);
    }
    let sequence = trace.into_iter().fold(0, |prev, value| (prev * 7 + value) % 8191);
    println!("{total}\n{sequence}");
}

#[cfg(all(d03, not(matched)))]
fn exercise(count: i64) {
    struct Record {
        value: i64,
    }
    struct Parent {
        item: Box<Record>,
    }
    fn read_box(value: i64) -> i64 {
        let parent = Parent { item: Box::new(Record { value }) };
        parent.item.value
    }
    let mut total = 0;
    for index in 0..count {
        total += read_box(index % 127);
    }
    println!("{total}");
}

#[cfg(d04)]
fn exercise(count: i64) {
    use std::cell::Cell;
    trait Step {
        fn step(&self, delta: i64);
        fn dispatch(&self, delta: i64) {
            self.step(delta);
        }
    }
    #[repr(transparent)]
    struct Base(Cell<i64>);
    #[repr(transparent)]
    struct Derived(Cell<i64>);
    impl Step for Base {
        fn step(&self, delta: i64) {
            self.0.set(self.0.get() + delta);
        }
    }
    impl Step for Derived {
        fn step(&self, delta: i64) {
            self.0.set(self.0.get() + 2 * delta);
        }
    }
    let base = Base(Cell::new(1));
    let derived = Derived(Cell::new(2));
    let alias = &derived;
    for index in 0..count {
        base.dispatch(index % 5);
        derived.dispatch(index % 5);
    }
    println!("{}\n{}\n{}", python_bool(std::ptr::eq(alias, &derived)), base.0.get(), alias.0.get());
}

#[cfg(all(d05, not(matched)))]
fn exercise(count: i64) {
    use std::collections::HashMap;
    fn lookup(entries: &HashMap<i64, i64>, key: i64) -> Result<i64, i64> {
        entries.get(&key).copied().ok_or(key)
    }
    fn propagate(entries: &HashMap<i64, i64>, key: i64) -> Result<i64, i64> {
        let value = lookup(entries, key)?;
        Ok(value)
    }
    let entries = HashMap::from([(0, 6)]);
    let mut total = 0;
    for index in 0..count {
        total += propagate(&entries, index % 2).unwrap_or(-1);
    }
    println!("{total}");
}

#[cfg(d06)]
fn exercise(count: i64) {
    fn evaluate(field: &mut i64, value: i64) -> Result<i64, ()> {
        let pending = if value % 3 == 2 { Err(()) } else { Ok(value) };
        *field += 1;
        pending
    }
    let mut field = 0;
    let mut total = 0;
    for index in 0..count {
        total += evaluate(&mut field, index % 97).unwrap_or(-2);
    }
    println!("{total}\n{field}");
}

#[cfg(all(d07, not(matched)))]
fn exercise(count: i64) {
    fn visit(mut values: Vec<i64>) -> i64 {
        let mut index = 0;
        let mut total = 0;
        while let Some(&value) = values.get(index) {
            total += value;
            if value == 3 {
                values.push(5);
            }
            index += 1;
        }
        total
    }
    let mut total = 0;
    for _ in 0..count {
        total += visit(vec![2, 3]);
    }
    println!("{total}");
}

#[cfg(all(d08, not(matched)))]
fn exercise(count: i64) {
    use std::collections::HashMap;
    fn visit(entries: &mut HashMap<i64, i64>, keys: &[i64], value: i64) -> i64 {
        let mut result = 0;
        for &key in keys {
            result = 10 * result + key;
            *entries.get_mut(&key).unwrap() = value + key;
        }
        result + entries[&1]
    }
    let mut entries = HashMap::from([(2, 0), (1, 0), (4, 0)]);
    let keys = [2, 1, 4];
    let mut total = 0;
    for index in 0..count {
        total += visit(&mut entries, &keys, index % 97);
    }
    println!("{total}");
}

#[cfg(all(d09, not(matched)))]
fn exercise(count: i64) {
    fn visit(values: &[i64]) -> i64 {
        let mut cursor = values.iter().copied().fuse();
        let mut total = (&mut cursor).next().unwrap();
        for value in cursor.by_ref().take(1) {
            total += value;
        }
        total += (&mut cursor).next().unwrap();
        total += cursor.by_ref().sum::<i64>() + 7;
        (&mut cursor).next().unwrap_or(total)
    }
    let values = vec![1, 2, 3];
    let mut total = 0;
    for _ in 0..count {
        total += visit(&values);
    }
    println!("{total}");
}

#[cfg(d10)]
mod initialization {
    pub fn run(count: i64) -> i64 {
        let mut total = 0;
        for index in 0..count {
            total += index % 97;
        }
        println!("1");
        total
    }
}
#[cfg(d10)]
fn exercise(count: i64) {
    let initialized = initialization::run(count);
    let imported = &initialized;
    println!("{initialized}\n{imported}");
}

#[cfg(d11)]
mod record_model {
    #[repr(transparent)]
    pub struct Record(pub std::cell::Cell<i64>);
}
#[cfg(d11)]
mod record_service {
    use super::record_model::Record;
    pub fn alias(record: &Record, delta: i64) -> &Record {
        record.0.set(record.0.get() + delta);
        record
    }
}
#[cfg(d11)]
fn exercise(count: i64) {
    let record = record_model::Record(std::cell::Cell::new(0));
    let mut alias = &record;
    for _ in 0..count {
        alias = record_service::alias(&record, 1);
    }
    println!("{}\n{}", python_bool(std::ptr::eq(alias, &record)), alias.0.get());
}

#[cfg(all(d12, not(matched)))]
mod order_model {
    use std::collections::HashMap;
    pub struct Item {
        pub name: String,
        pub price: i64,
    }
    pub struct Order {
        pub items: Vec<Item>,
        pub quantities: HashMap<String, i64>,
    }
    impl Order {
        pub fn total(&self, surcharge: i64) -> Result<i64, &str> {
            let mut total = surcharge;
            for item in &self.items {
                let amount = self.quantities.get(&item.name).ok_or(item.name.as_str())?;
                total += item.price * amount;
            }
            Ok(total)
        }
    }
}
#[cfg(all(d12, not(matched)))]
mod order_service {
    pub fn quote(order: &super::order_model::Order, surcharge: i64) -> i64 {
        let result = order.total(surcharge).unwrap_or(-1);
        println!("close");
        result
    }
}
#[cfg(all(d12, not(matched)))]
fn exercise(count: i64) {
    use order_model::{Item, Order};
    use std::collections::HashMap;
    let mut total = 0;
    for _ in 0..count {
        let mut order = Order {
            items: vec![Item { name: String::from("tea"), price: 10 }],
            quantities: HashMap::from([(String::from("tea"), 2)]),
        };
        total += order_service::quote(&order, 3);
        order.quantities.remove("tea").unwrap();
        total += order_service::quote(&order, 0);
    }
    println!("{total}");
}

#[cfg(any(d04, d11))]
fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn main() {
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    exercise(line.trim().parse().unwrap());
}
