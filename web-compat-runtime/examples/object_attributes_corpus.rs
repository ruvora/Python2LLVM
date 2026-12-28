#[allow(dead_code)]
#[path = "../tests/object_attributes.rs"]
mod corpus;
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&corpus::observations()).unwrap()
    );
}
