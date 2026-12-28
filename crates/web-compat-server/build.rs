use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
fn sources(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read native server sources") {
        let path = entry.expect("native server source entry").path();
        if path.is_dir() {
            sources(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}
fn main() {
    println!("cargo:rustc-check-cfg=cfg(pyrustc_reference_leaf)");
    println!("cargo:rerun-if-env-changed=PYRUSTC_REFERENCE_LEAF");
    println!("cargo:rerun-if-env-changed=PYRUSTC_REFERENCE_JSON");
    if let Some(plan) = env::var_os("PYRUSTC_REFERENCE_LEAF") {
        let json = PathBuf::from(env::var_os("PYRUSTC_REFERENCE_JSON").expect("V175 scalar runtime source"));
        let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
        let plan = PathBuf::from(plan);
        for input in [plan.as_path(), json.as_path()] {
            println!("cargo:rerun-if-changed={}", input.display());
        }
        fs::copy(plan, out.join("reference_leaf.rs")).expect("copy verified request body");
        let object = out.join("reference_json.o");
        let archive = out.join("libpyrustc_reference_json.a");
        let source = json.join("json_syntax_support.c");
        assert!(Command::new("cc").args(["-O2", "-fPIC", "-c"]).arg(source)
            .arg("-o").arg(&object).status().expect("compile V175 parser").success());
        assert!(Command::new("ar").arg("crs").arg(&archive).arg(&object)
            .status().expect("archive V175 parser").success());
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=pyrustc_reference_json");
        println!("cargo:rustc-cfg=pyrustc_reference_leaf");
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    let workspace = root.ancestors().nth(2).expect("workspace");
    let mut files = vec![
        root.join("Cargo.toml"),
        root.join("build.rs"),
        workspace.join("Cargo.lock"),
    ];
    for name in [
        "web-compat-server",
        "web-compat-runtime",
        "web-runtime",
        "runtime",
    ] {
        let directory = workspace.join("crates").join(name);
        println!("cargo:rerun-if-changed={}", directory.join("src").display());
        files.push(directory.join("Cargo.toml"));
        sources(&directory.join("src"), &mut files);
        if directory.join("build.rs").exists() {
            files.push(directory.join("build.rs"));
        }
    }
    files.sort();
    files.dedup();
    let mut hash = 0x6c62272e07bb014262b821756295c58du128;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u128::from(*byte);
            hash = hash.wrapping_mul(0x1000000000000000000013b);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x1000000000000000000013b);
    };
    let rustc = Command::new(env::var_os("RUSTC").expect("rustc"))
        .arg("-vV")
        .output()
        .expect("rustc identity");
    assert!(rustc.status.success());
    feed(&rustc.stdout);
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        feed(
            file.strip_prefix(workspace)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
                .as_bytes(),
        );
        feed(
            fs::read_to_string(file)
                .expect("server ABI input")
                .replace("\r\n", "\n")
                .as_bytes(),
        );
    }
    println!("cargo:rustc-env=PYRUSTC_COMPAT_SERVER_ABI={hash:032x}");
    println!(
        "cargo:rustc-env=PYRUSTC_COMPAT_SERVER_TARGET={}",
        env::var("TARGET").expect("target")
    );
}
