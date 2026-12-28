use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    if env::var_os("CARGO_FEATURE_REFERENCE_NATIVE_PROFILE").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
    for (input, name) in [
        ("PYRUSTC_REFERENCE_LEAF", "reference_leaf.rs"),
        ("PYRUSTC_REFERENCE_INIT", "reference_init.rs"),
        ("PYRUSTC_REFERENCE_HTTP", "reference_http.rs"),
    ] {
        println!("cargo:rerun-if-env-changed={input}");
        let source = PathBuf::from(env::var_os(input).unwrap_or_else(|| panic!("missing {input}")));
        println!("cargo:rerun-if-changed={}", source.display());
        fs::copy(source, out.join(name)).expect("copy verified application source");
    }
    println!("cargo:rerun-if-env-changed=PYRUSTC_REFERENCE_JSON");
    let source = PathBuf::from(env::var_os("PYRUSTC_REFERENCE_JSON").expect("V175 runtime sources"))
        .join("json_syntax_support.c");
    println!("cargo:rerun-if-changed={}", source.display());
    let object = out.join("reference_json.o");
    let archive = out.join("libpyrustc_reference_json.a");
    println!("cargo:rerun-if-env-changed=PYRUSTC_REFERENCE_SANITIZE");
    let mut cc = Command::new("cc");
    cc.args(["-O2", "-fPIC", "-c"]);
    if env::var_os("PYRUSTC_REFERENCE_SANITIZE").is_some() {
        cc.args(["-fsanitize=address,undefined", "-fno-omit-frame-pointer"]);
    }
    assert!(cc.arg(source).arg("-o").arg(&object).status().expect("compile V175 parser").success());
    assert!(Command::new("ar").arg("crs").arg(archive).arg(object)
        .status().expect("archive V175 parser").success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=pyrustc_reference_json");
}
