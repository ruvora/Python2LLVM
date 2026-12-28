#[allow(dead_code)]
#[path = "../tests/platform.rs"]
mod fixture;
fn main() {
    let path = std::env::args_os().nth(1).unwrap();
    println!(
        "{}",
        serde_json::json!({"abi_fingerprint":pyrustc_web_compat_runtime::ABI_FINGERPRINT,"observed":fixture::observations(std::path::Path::new(&path))})
    );
}
