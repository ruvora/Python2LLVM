#[path = "../tests/unicode_methods.rs"]
mod fixture;
fn main() {
    println!(
        "{}",
        serde_json::json!({"abi_fingerprint":pyrustc_web_compat_runtime::ABI_FINGERPRINT,"observed":fixture::observations(),"callbacks":fixture::callback_observations()})
    );
}
