#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
struct Case {
    directory: PathBuf,
    source: PathBuf,
    stdout: String,
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|state| state.is_none()) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
impl Case {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-native-http-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("main.py");
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compat_server");
        let text = fs::read_to_string(fixtures.join(format!("{name}.py")))
            .unwrap()
            .replace("\r\n", "\n");
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_server-python314.json")).unwrap();
        let expected = golden["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        assert_eq!(
            expected["source_sha256"],
            pyrustc::package_sources::sha256(text.as_bytes())
        );
        let explicit = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(explicit.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && explicit.is_none() {
                command.arg("-3.14");
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if explicit.is_some() {
            assert!(available, "explicit CPython 3.14 reference unavailable");
        }
        if available {
            let result = deadline(
                reference()
                    .arg("-B")
                    .arg(fixtures.join("reference.py"))
                    .arg(name)
                    .env("PYTHONIOENCODING", "utf-8")
                    .spawn_piped(),
            );
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let actual: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(&actual["cases"][0], expected);
        }
        fs::write(&source, text).unwrap();
        Self {
            directory,
            source,
            stdout: expected["stdout"].as_str().unwrap().into(),
        }
    }
    fn build(&self, optimize: bool) -> PathBuf {
        let binary = self.directory.join(if cfg!(windows) {
            if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            }
        } else if optimize {
            "optimized"
        } else {
            "debug"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg("build")
            .arg(&self.source)
            .arg("--compat-native")
            .arg("-o")
            .arg(&binary);
        if optimize {
            command.arg("-O");
        }
        let result = deadline(command.spawn_piped());
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        binary
    }
    fn each(&self, mut action: impl FnMut(&mut Child, u16, &str)) {
        let binaries = [self.build(false), self.build(true)];
        fs::rename(&self.source, self.directory.join("hidden-source.py")).unwrap();
        for binary in binaries {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            let mut child = Process(
                Command::new(binary)
                    .arg(port.to_string())
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH")
                    .spawn_piped(),
            );
            action(&mut child.0, port, &self.stdout);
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
trait SpawnPiped {
    fn spawn_piped(&mut self) -> Child;
}
impl SpawnPiped for Command {
    fn spawn_piped(&mut self) -> Child {
        self.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
}
fn deadline(mut child: Child) -> Output {
    let end = Instant::now() + Duration::from_secs(150);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() > end {
            let _ = child.kill();
            let result = child.wait_with_output().unwrap();
            panic!(
                "native HTTP deadline: {} {}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn connect(child: &mut Child, port: u16) -> TcpStream {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(socket) => {
                socket
                    .set_read_timeout(Some(Duration::from_secs(15)))
                    .unwrap();
                return socket;
            }
            Err(_) => {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "native HTTP exited before admission"
                );
                assert!(
                    Instant::now() < end,
                    "native HTTP never admitted a connection"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
fn request(child: &mut Child, port: u16, method: &str, path: &str) -> Vec<u8> {
    let mut socket = connect(child, port);
    socket.write_all(format!("{method} {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Length: 3\r\nX-Dup: a\r\nX-Dup: b\r\n\r\n").as_bytes()).unwrap();
    socket.write_all(b"\x00\xff\x80").unwrap();
    let mut result = vec![];
    socket.read_to_end(&mut result).unwrap();
    result
}
fn success(response: &[u8], body: &[u8]) {
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let head = String::from_utf8_lossy(&response[..split]).to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 201"), "{head}");
    assert!(head.contains("set-cookie: a=1"));
    assert!(head.contains("set-cookie: b=2"));
    assert_eq!(&response[split..], body);
}
fn take_output(child: &mut Child) -> Output {
    let end = Instant::now() + Duration::from_secs(15);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            panic!("native HTTP shutdown timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut stdout = vec![];
    let mut stderr = vec![];
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    Output {
        status: child.try_wait().unwrap().unwrap(),
        stdout,
        stderr,
    }
}
#[test]
fn actual_asgi_source_lifespan_binary_headers_disconnect_and_body_completion() {
    Case::new("asgi").each(|child, port, expected| {
        success(
            &request(child, port, "POST", "/echo?q=%FF"),
            b"\x00\xff\x80",
        );
        success(&request(child, port, "HEAD", "/head"), b"");
        success(&request(child, port, "GET", "/zero"), b"");
        success(&request(child, port, "GET", "/after"), b"\x00\xff\x80");
        let mut socket = connect(child, port);
        socket
            .write_all(b"GET /disconnect HTTP/1.1\r\nHost: local\r\n\r\n")
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(socket);
        let result = take_output(child);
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
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    });
}
#[test]
fn actual_wsgi_source_binary_input_write_iterable_close_and_head() {
    Case::new("wsgi").each(|child, port, expected| {
        success(
            &request(child, port, "POST", "/echo?q=%FF"),
            b"\x00\xff\x80",
        );
        success(&request(child, port, "HEAD", "/echo?q=%FF"), b"");
        let result = take_output(child);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stderr.is_empty());
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    });
}
#[test]
fn uncommitted_start_is_replaced_by_500_and_original_exception_survives() {
    Case::new("error").each(|child, port, _| {
        let response = request(child, port, "GET", "/");
        assert!(response.starts_with(b"HTTP/1.1 500"));
        assert!(response.ends_with(b"Internal Server Error"));
        let result = take_output(child);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("ValueError: original failure before first body")
        );
    });
}
#[test]
fn wsgi_exc_info_replacement_before_output_and_close_reraise_identity() {
    Case::new("wsgi_errors").each(|child, port, expected| {
        success(&request(child, port, "POST", "/"), b"abc");
        let result = take_output(child);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stderr.is_empty());
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    });
}

#[test]
fn actual_asgi_contexts_are_isolated_across_pending_receive_and_lifespan() {
    Case::new("context_asgi").each(|child, port, expected| {
        let mut slow = connect(child, port);
        slow.write_all(b"GET /slow HTTP/1.1\r\nHost: local\r\n\r\n")
            .unwrap();
        let mut ready = vec![];
        while !ready
            .windows(b"slow-is-pending".len())
            .any(|part| part == b"slow-is-pending")
        {
            let mut buffer = [0; 1024];
            let read = slow.read(&mut buffer).unwrap();
            assert_ne!(read, 0, "slow request ended before waiting for disconnect");
            ready.extend_from_slice(&buffer[..read]);
        }
        let fast = request(child, port, "GET", "/fast");
        assert!(fast.starts_with(b"HTTP/1.1 200"));
        assert!(fast.windows(2).any(|part| part == b"ok"));
        drop(slow);
        let result = take_output(child);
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
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    });
}
#[test]
fn actual_wsgi_context_covers_each_iterable_and_close_without_leaking_to_next_request() {
    Case::new("context_wsgi").each(|child, port, expected| {
        for path in ["/first", "/second"] {
            let response = request(child, port, "GET", path);
            assert!(response.starts_with(b"HTTP/1.1 200"));
            assert!(response.ends_with(b"ok"));
        }
        let result = take_output(child);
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
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    });
}
