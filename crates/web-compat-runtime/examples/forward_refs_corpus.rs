#[allow(dead_code)]
#[path = "../tests/forward_refs.rs"]
mod corpus;
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&corpus::observations()).unwrap()
    );
}
