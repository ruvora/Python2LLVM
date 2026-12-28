use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PYRUSTC_SYSROOT");
    let host = env::var("HOST").expect("Cargo host triple");
    println!("cargo:rustc-env=PYRUSTC_HOST={host}");
    let output = Command::new(env::var_os("RUSTC").expect("rustc executable"))
        .args(["--print", "sysroot"])
        .output()
        .expect("query compiler sysroot");
    assert!(output.status.success(), "query compiler sysroot failed");
    let sysroot = PathBuf::from(
        String::from_utf8(output.stdout)
            .expect("sysroot UTF-8")
            .trim(),
    );
    println!(
        "cargo:rustc-env=PYRUSTC_BUILD_SYSROOT={}",
        sysroot.display()
    );
    if host == "x86_64-unknown-linux-gnu" {
        // These are development dependencies of the compiler, not dependencies
        // of generated applications. Direct CLI execution must find rustc_driver.
        println!(
            "cargo:rustc-link-arg=-Wl,-rpath,{}",
            sysroot.join("lib").display()
        );
        println!(
            "cargo:rustc-link-arg=-Wl,-rpath,{}",
            sysroot
                .join("lib/rustlib")
                .join(&host)
                .join("lib")
                .display()
        );
    }
}
