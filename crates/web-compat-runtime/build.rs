use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn sources(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read compat runtime sources") {
        let path = entry.expect("compat runtime source entry").path();
        if path.is_dir() {
            sources(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    let mut files = vec![root.join("Cargo.toml"), root.join("build.rs")];
    sources(&root.join("src"), &mut files);
    files.sort();
    let mut hash = 0x6c62272e07bb014262b821756295c58du128;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u128::from(*byte);
            hash = hash.wrapping_mul(0x1000000000000000000013b);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x1000000000000000000013b);
    };
    let rustc = Command::new(env::var_os("RUSTC").expect("rustc path"))
        .arg("-vV")
        .output()
        .expect("query rustc identity");
    assert!(rustc.status.success(), "query rustc identity failed");
    feed(&rustc.stdout);
    for file in files {
        feed(
            file.strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
                .as_bytes(),
        );
        feed(
            fs::read_to_string(file)
                .expect("compat runtime source")
                .replace("\r\n", "\n")
                .as_bytes(),
        );
    }
    if let Some(workspace) = root.ancestors().nth(2) {
        let lock = workspace.join("Cargo.lock");
        if lock.is_file() {
            println!("cargo:rerun-if-changed={}", lock.display());
            feed(b"workspace/Cargo.lock");
            feed(
                fs::read_to_string(lock)
                    .expect("workspace lock")
                    .replace("\r\n", "\n")
                    .as_bytes(),
            );
        }
    }
    println!("cargo:rustc-env=PYRUSTC_COMPAT_ABI={hash:032x}");
    println!(
        "cargo:rustc-env=PYRUSTC_COMPAT_TARGET={}",
        env::var("TARGET").expect("target triple")
    );
}
