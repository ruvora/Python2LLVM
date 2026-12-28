#![feature(rustc_private)]
use pyrustc::{frontend::analyze, types::Type};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

#[test]
fn bytes_annotations_literals_indexing_and_codec_results_are_typed() {
    let program = analyze("value: bytes = b'\\x00\\xff'\nfirst: int = value[0]\npart: bytes = value[::-1]\nencoded: bytes = '한'.encode()\ntext: str = b'hello'.decode('utf-8', 'strict')\nprint(len(value), first, part, encoded, text)\n", "bytes.py").unwrap();
    assert_eq!(program.globals["value"], Type::Bytes);
    assert_eq!(program.globals["first"], Type::Int);
    assert_eq!(program.globals["part"], Type::Bytes);
    assert_eq!(program.globals["encoded"], Type::Bytes);
    assert_eq!(program.globals["text"], Type::Str);
}

#[test]
fn unsupported_codec_error_policies_and_mutation_are_explicit_diagnostics() {
    for source in [
        "value: bytes = b'abc'\nvalue[0] = 1\n",
        "value: bytes = 'abc'.encode('latin-1')\n",
        "value: str = b'abc'.decode('utf-8', 'replace')\n",
        "codec: str = 'utf-8'\nvalue: str = b'abc'.decode(codec)\n",
    ] {
        assert!(analyze(source, "bytes.py").is_err(), "{source}");
    }
}

struct Case {
    directory: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-bytes-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("main.py");
        fs::write(&path, source).unwrap();
        Self {
            directory,
            source: path,
        }
    }
    fn both_match_python(&self) {
        let expected = deadline(
            Command::new("py")
                .arg("-3.14")
                .arg(&self.source)
                .env("PYTHONIOENCODING", "utf-8"),
        );
        assert!(
            expected.status.success(),
            "{}",
            String::from_utf8_lossy(&expected.stderr)
        );
        for optimized in [false, true] {
            let executable = self.directory.join(if optimized {
                "optimized.exe"
            } else {
                "debug.exe"
            });
            let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            compiler
                .arg("build")
                .arg(&self.source)
                .arg("-o")
                .arg(&executable);
            if optimized {
                compiler.arg("-O");
            }
            let built = deadline(&mut compiler);
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let output = deadline(
                Command::new(&executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
            );
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stderr, expected.stderr);
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                String::from_utf8(expected.stdout.clone())
                    .unwrap()
                    .replace("\r\n", "\n")
            );
        }
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(45);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= limit {
            let _ = child.kill();
            panic!("bytes native regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn binary_bytes_operations_match_cpython_in_debug_and_optimized_native_programs() {
    Case::new(
        r#"
value: bytes = b'\x00\x7f\x80\xffA\n\'"\\'
alias: bytes = value
print(value, len(value), value[0], value[-1], bool(value), alias is value)
print(value[:], value[::-1], value[1:6:2], value == b'\x00\x7f\x80\xffA\n\'"\\')
text: str = "한🙂\x00é"
encoded: bytes = text.encode("utf-8", "strict")
print(encoded, encoded.decode(), encoded == text.encode(), bool(b''))
total: int = 0
item: int
for item in value:
    total += item
print(total, 255 in value, 42 not in value)
mapping: dict[bytes, int] = {value: 7}
print(mapping[alias])
mixed: int | str | bytes | None = value
print(isinstance(mixed, bytes), isinstance(mixed, str))
if isinstance(mixed, bytes):
    print(mixed[-1], len(mixed))
mixed = 7
print(isinstance(mixed, bytes), isinstance(mixed, int))
try:
    print(value[100])
except IndexError as error:
    print(type(error).__name__)
"#,
    )
    .both_match_python();
}

#[test]
fn strict_utf8_failure_preserves_unicode_exception_payload_and_source_control_flow() {
    Case::new(
        r#"
value: bytes = b'a\xe2\x82'
from typing import Callable
decoder: Callable[[], str] = value.decode
try:
    print("before")
    print(decoder())
except UnicodeDecodeError as error:
    print(type(error).__name__, str(error))
    print(error.encoding, error.object, error.start, error.end, error.reason)
    print(error.args)
    print(getattr(error, "object"), hasattr(error, "reason"))
finally:
    print("cleanup")
print("after")
"#,
    )
    .both_match_python();
}
