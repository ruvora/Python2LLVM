#[path = "../tests/support/mod.rs"]
mod support;
fn main() {
    println!(
        "{}",
        serde_json::json!({"abi_fingerprint":pyrustc_web_compat_runtime::ABI_FINGERPRINT,"observed":support::run()})
    );
}
