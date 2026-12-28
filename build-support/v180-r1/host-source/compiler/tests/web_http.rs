#![feature(rustc_private)]
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "pyrustc-http-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn input(&self) -> PathBuf {
        self.0.join("main.py")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if !thread::panicking()
            && self.0.starts_with(std::env::temp_dir())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pyrustc-http-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn optional_http_registration_respects_real_project_modules() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.0.join("pyrustc")).unwrap();
    fs::write(fixture.0.join("pyrustc/__init__.py"), "").unwrap();
    fs::write(
        fixture.0.join("pyrustc/http.py"),
        "def answer() -> int:\n    return 42\n",
    )
    .unwrap();
    fs::write(
        fixture.input(),
        "from pyrustc.http import answer\nprint(answer())\n",
    )
    .unwrap();
    let loaded = pyrustc::modules::load_project(&fixture.input()).unwrap();
    assert!(loaded.sdk.crates.is_empty());
    assert!(loaded.analyze().is_ok());
}

#[test]
fn optional_native_module_keeps_stub_only_project_diagnostics() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("pyrust_sqlite.pyi"),
        "def connect(path: str) -> int: ...\n",
    )
    .unwrap();
    fs::write(
        fixture.input(),
        "from pyrust_sqlite import connect\nprint(connect(\"x\"))\n",
    )
    .unwrap();
    let errors = pyrustc::modules::load_project(&fixture.input()).unwrap_err();
    assert!(
        errors.iter().any(|error| error
            .message
            .contains(".pyi interface but no .py implementation")),
        "{errors:?}"
    );
}
#[test]
fn native_http_import_builds_without_project_sdk_configuration() {
    for optimized in [false, true] {
        let fixture = Fixture::new();
        fs::write(
            fixture.input(),
            r#"from pyrustc.http import Request, Response, Listener, bind
def handler(request: Request) -> Response:
    response: Response = Response(201, request.body())
    return response.with_header("x-native", b"yes")
listener: Listener = bind("127.0.0.1", 0)
print(listener.address())
count: int = listener.serve(handler, 1, 1048576)
print(count)
"#,
        )
        .unwrap();
        let executable = fixture.0.join(if cfg!(windows) {
            "server.exe"
        } else {
            "server"
        });
        let mut build = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        build
            .arg("build")
            .arg(fixture.input())
            .arg("-o")
            .arg(&executable);
        if optimized {
            build.arg("-O");
        }
        let built = build.output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let child = Command::new(&executable)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut server = Server(child);
        let stdout = server.0.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut address = String::new();
            reader.read_line(&mut address).unwrap();
            send.send(address).unwrap();
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            rest
        });
        let address = receive
            .recv_timeout(Duration::from_secs(20))
            .expect("native server did not announce its listener");
        let mut stream = TcpStream::connect(address.trim()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream.write_all(b"POST /binary HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\nConnection: close\r\n\r\n\0\xff\x80").unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert!(bytes.starts_with(b"HTTP/1.1 201"));
        assert!(bytes.ends_with(b"\0\xff\x80"));
        assert!(String::from_utf8_lossy(&bytes).contains("x-native: yes"));
        for _ in 0..200 {
            if server.0.try_wait().unwrap().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(
            server
                .0
                .try_wait()
                .unwrap()
                .expect("native server did not drain")
                .success()
        );
        let mut error = String::new();
        server
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut error)
            .unwrap();
        assert!(error.is_empty(), "{error}");
        assert_eq!(reader.join().unwrap().trim(), "1");
    }
}
