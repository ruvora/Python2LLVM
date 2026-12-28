#![feature(rustc_private)]

use std::{fs, path::PathBuf, process::Command};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packages/gcd-0.1.0")
}

#[test]
fn third_party_sources_change_only_by_explicit_type_annotations() {
    let fixture = fixture();
    let original = fs::read_to_string(fixture.join("original/gcd/gcd.py"))
        .unwrap()
        .replace("\r\n", "\n");
    let typed = fs::read_to_string(fixture.join("typed/gcd/gcd.py"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        original.replace("def gcd(a, b):", "def gcd(a: int, b: int) -> int:"),
        typed
    );
    let original = fs::read_to_string(fixture.join("original/gcd/__init__.py"))
        .unwrap()
        .replace("\r\n", "\n");
    let typed = fs::read_to_string(fixture.join("typed/gcd/__init__.py"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        original
            .replace("__author__ =", "__author__: str =")
            .replace("__email__ =", "__email__: str =")
            .replace("__version__ =", "__version__: str ="),
        typed
    );
}

#[test]
fn original_pypi_algorithm_matches_native_typed_multi_module_package() {
    let fixture = fixture();
    let reference=Command::new("py").args(["-3.14","-c","import sys; sys.path.insert(0, sys.argv[1]); from gcd.gcd import gcd\nfor a in range(-12,13):\n for b in range(-12,13):\n  print((a,b,gcd(a,b)))"]).arg(fixture.join("original")).output().expect("CPython 3.14 reference is required for this differential check");
    assert!(
        reference.status.success(),
        "{}",
        String::from_utf8_lossy(&reference.stderr)
    );
    let output = std::env::temp_dir().join(format!("pyrustc-package-{}.exe", std::process::id()));
    let compiled = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("build")
        .arg(fixture.join("typed/main.py"))
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let native = Command::new(&output)
        .env("PATH", "")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .output()
        .unwrap();
    assert!(
        native.status.success(),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    assert_eq!(
        String::from_utf8(native.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        String::from_utf8(reference.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    );
    fs::remove_file(output).unwrap();
}
