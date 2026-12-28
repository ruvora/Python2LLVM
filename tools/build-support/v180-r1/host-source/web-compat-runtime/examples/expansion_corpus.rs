#[allow(dead_code)]
#[path = "../tests/expansion.rs"]
mod corpus;
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"call":corpus::observations(),"dictionary":corpus::dictionary_observations()})).unwrap()
    );
}
