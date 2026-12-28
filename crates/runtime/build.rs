use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read runtime sources") {
        let path = entry.expect("read runtime source entry").path();
        if path.is_dir() {
            source_files(&path, files);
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
    source_files(&root.join("src"), &mut files);
    files.sort();
    // A reproducible build identity, not a security digest. Include the pinned
    // rustc identity since its private metadata format is part of this contract.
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
                .expect("relative source path")
                .to_string_lossy()
                .replace('\\', "/")
                .as_bytes(),
        );
        // Git newline conversion must not change the build identity.
        let source = fs::read_to_string(&file)
            .expect("read runtime source")
            .replace("\r\n", "\n");
        feed(source.as_bytes());
    }
    println!("cargo:rustc-env=PYRUSTC_RUNTIME_ABI={hash:032x}");
    println!(
        "cargo:rustc-env=PYRUSTC_RUNTIME_TARGET={}",
        env::var("TARGET").expect("target triple")
    );
}
