use pyrustc_runtime::{Dict, OwnedDict, PyResult};
use std::{
    hint::black_box,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Local = OwnedDict<String, i64>;

fn owned(key: &String, other: &String, value: i64) -> PyResult<Local> {
    let dict = Local::new();
    dict.set(key.clone(), value)?;
    dict.set(other.clone(), -value)?;
    Ok(dict)
}

fn timed<F>(count: i64, mut operation: F) -> (Duration, i64)
where
    F: FnMut(&String, &String, i64) -> PyResult<i64>,
{
    let key = black_box(String::from("cost"));
    let other = black_box(String::from("available"));
    let start = Instant::now();
    let mut checksum = 0;
    for input in 1..=count {
        checksum += black_box(operation(&key, &other, black_box(input)).unwrap());
    }
    (start.elapsed(), black_box(checksum))
}

fn main() {
    let count = std::env::args().nth(1).map(|arg| arg.parse().unwrap()).unwrap_or(200_000);
    let operations: [(&str, fn(&String, &String, i64) -> PyResult<i64>); 6] = [
        ("owned", |key, other, value| {
            let dict = owned(key, other, value)?;
            Ok(dict.get(key)? - dict.get(other)?)
        }),
        ("owned_arc", |key, other, value| {
            let owner = Arc::new(owned(key, other, value)?);
            let alias = black_box(Arc::clone(&owner));
            Ok(alias.get(key)? - alias.get(other)?)
        }),
        ("owned_arc_mutex", |key, other, value| {
            let owner = Arc::new(Mutex::new(owned(key, other, value)?));
            let alias = black_box(Arc::clone(&owner));
            let first = alias.lock().unwrap().get(key)?;
            let second = alias.lock().unwrap().get(other)?;
            Ok(first - second)
        }),
        ("shared_fresh", |key, other, value| {
            let dict = Dict::from_scalar_literal([(key.clone(), value), (other.clone(), -value)])?;
            Ok(dict.get(key)? - dict.get(other)?)
        }),
        ("shared_fresh_graph_checks", |key, other, value| {
            let dict = Dict::from_scalar_literal([(key.clone(), value), (other.clone(), -value)])?;
            let dict = pyrustc_runtime::graph_checked(dict)?;
            let dict = pyrustc_runtime::graph_checked(dict)?;
            Ok(dict.get(key)? - dict.get(other)?)
        }),
        ("shared_incremental", |key, other, value| {
            let dict = Dict::new();
            dict.set(key.clone(), value)?;
            dict.set(other.clone(), -value)?;
            let dict = pyrustc_runtime::graph_checked(dict)?;
            let dict = pyrustc_runtime::graph_checked(dict)?;
            Ok(dict.get(key)? - dict.get(other)?)
        }),
    ];
    let mut samples = [const { Vec::new() }; 6];
    for repetition in 0..9 {
        for offset in 0..operations.len() {
            let index = (offset + repetition) % operations.len();
            let (elapsed, result) = timed(count, operations[index].1);
            assert_eq!(result, count * (count + 1));
            samples[index].push(elapsed.as_secs_f64() * 1_000.0);
        }
    }
    for ((name, _), mut samples) in operations.into_iter().zip(samples) {
        samples.sort_by(f64::total_cmp);
        println!("{name} {:.4} ms, samples {samples:?}", samples[samples.len() / 2]);
    }
}
