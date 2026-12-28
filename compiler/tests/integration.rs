#![feature(rustc_private)]
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn compile_and_run(optimize: bool, mode: i32) -> String {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("examples/integration/main.py");
    let directory = std::env::temp_dir().join(format!(
        "pyrustc-integration-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&directory).unwrap();
    let binary: PathBuf = directory.join("app.exe");
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
    compiler.arg("build").arg(source).arg("-o").arg(&binary);
    if optimize {
        compiler.arg("-O");
    }
    let result = compiler.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut command = Command::new(&binary);
    command
        .env_clear()
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env("PATH", "");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{mode}\n").as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(directory).unwrap();
    String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn all_language_layers_and_native_sdk_preserve_results_and_cleanup() {
    let expected = "thread 6 [6] True\nstream 1 7\nreturn 9\nclosure 7 9\nasync [6, 6] 11.0\nevents ['enter', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']\n";
    assert_eq!(compile_and_run(false, 0), expected);
    assert_eq!(compile_and_run(true, 0), expected);
}

#[test]
fn native_error_and_cancellation_keep_resource_cleanup_order() {
    let expected = "thread 6 [6] True\nstream 1 7\nreturn 9\nclosure 7 9\nasync [6, 6] 11.0\nevents ['enter', 'native-error', 'throw', 'generator-finally', 'exit', 'async-enter', 'cancel-clean', 'cancel', 'async-exit']\n";
    assert_eq!(compile_and_run(false, 1), expected);
    assert_eq!(compile_and_run(true, 1), expected);
}
