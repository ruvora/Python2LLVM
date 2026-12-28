#![feature(rustc_private)]
#![cfg(any(windows, target_os = "linux"))]

mod support_compat_reference;

use std::{
    fs,
    process::{Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn run(command: &mut Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(180);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= end {
            let _ = child.kill();
            panic!("FileIO process exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn real_file_io_matches_python_with_descriptor_ownership_and_binary_buffers() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch =
        std::env::temp_dir().join(format!("pyrustc-file-io-{}-{nonce}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let project = scratch.join("project");
    fs::create_dir(&project).unwrap();
    let source = project.join("main.py");
    let data = scratch.join("file.bin");
    fs::write(&source, include_str!("fixtures/native_file_io.py")).unwrap();

    let expected = concat!(
        "True True True\n",
        "rb+ True False True True True\n",
        "7 7\n",
        "0 b'A\\x00' 2\n",
        "3 [0, 65, 0, 66, 0] b'\\r\\n\\xc3\\xa9'\n",
        "0 b'A' False\n",
        "True 7\n",
        "True\n",
        "OSError 9\n",
        "ValueError I/O operation on closed file\n",
        "ab+ 7 1\n",
        "b'A\\x00B\\r\\n\\xc3\\xa9!'\n",
        "UnsupportedOperation File not open for writing\n",
    );
    let python = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
    let reference = || {
        let mut command =
            Command::new(python.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
        if cfg!(windows) && python.is_none() {
            command.arg("-3.14");
        }
        command
    };
    if support_compat_reference::available(&mut reference()) {
        assert_eq!(stdout(run(reference().arg(&source).arg(&data))), expected);
    } else {
        assert!(python.is_none(), "explicit reference Python unavailable");
    }
    let binaries = [
        (if cfg!(windows) { "raw.exe" } else { "raw" }, false),
        (
            if cfg!(windows) {
                "optimized.exe"
            } else {
                "optimized"
            },
            true,
        ),
    ]
    .map(|(name, optimized)| {
        let binary = scratch.join(name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg("build")
            .arg(&source)
            .arg("--compat-native")
            .arg("-o")
            .arg(&binary);
        if optimized {
            command.arg("-O");
        }
        assert!(stdout(run(&mut command)).contains("built "));
        binary
    });
    fs::rename(project, scratch.join("hidden-source")).unwrap();
    for binary in binaries {
        let output = run(Command::new(binary)
            .arg(&data)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH"));
        assert_eq!(stdout(output), expected);
        assert_eq!(fs::read(&data).unwrap(), b"A\0B\r\n\xC3\xA9!");
    }
    fs::remove_dir_all(&scratch).unwrap();
}
