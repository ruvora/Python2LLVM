#[path = "../tests/support_slots.rs"]
mod support_slots;
fn main() {
    println!(
        "{}",
        serde_json::json!({"abi_fingerprint":pyrustc_web_compat_runtime::ABI_FINGERPRINT,"observed":support_slots::run()})
    );
}
