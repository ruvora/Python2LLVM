use pyrustc_runtime::{Bytes, Callable, ErrorKind, PyError};
use pyrustc_web_runtime::*;
use std::{
    cell::RefCell,
    io::{Read, Write},
    net::TcpStream,
    rc::Rc,
    thread,
    time::Duration,
};

fn client(address: String, input: Vec<u8>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(&input).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        bytes
    })
}
#[test]
fn actual_http_preserves_binary_duplicate_headers_and_local_callback_thread() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let input=b"POST /binary?q=1 HTTP/1.1\r\nHost: local\r\nX-Value: first\r\nX-Value: second\r\nContent-Length: 3\r\nConnection: close\r\n\r\n\0\xff\x80".to_vec();
    let connection = client(listener_address(listener.clone()).unwrap(), input);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let events = observed.clone();
    let owner = thread::current().id();
    let callback = Callable::new(move |(request,): (Request,)| {
        assert_eq!(thread::current().id(), owner);
        assert_eq!(request_method(request.clone())?, "POST");
        assert_eq!(request_target(request.clone())?, "/binary?q=1");
        let headers = request_header_values(request.clone(), "X-Value".into())?
            .iter()
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            headers.iter().map(|v| v.as_slice()).collect::<Vec<_>>(),
            vec![b"first".as_slice(), b"second".as_slice()]
        );
        let body = request_body(request)?;
        assert_eq!(body.as_slice(), b"\0\xff\x80");
        events.borrow_mut().push(1);
        let response = response_new(201, body)?;
        let response =
            response_with_header(response, "set-cookie".into(), Bytes::from_slice(b"a=1"))?;
        response_with_header(response, "set-cookie".into(), Bytes::from_slice(b"b=2"))
    });
    assert_eq!(serve(listener, callback, 1, 1024).unwrap(), 1);
    let output = connection.join().unwrap();
    assert!(output.starts_with(b"HTTP/1.1 201"));
    assert!(output.ends_with(b"\0\xff\x80"));
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("set-cookie: a=1"));
    assert!(text.contains("set-cookie: b=2"));
    assert_eq!(*observed.borrow(), vec![1]);
}
#[test]
fn a_connection_keeps_its_typed_weak_callback_alive_between_requests() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let connection = client(
        listener_address(listener.clone()).unwrap(),
        b"GET / HTTP/1.1\r\nHost: local\r\n\r\nGET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n".to_vec(),
    );
    let owner = Rc::new(RefCell::new(None));
    let release = Rc::clone(&owner);
    let callback = Callable::new(move |_| {
        drop(release.borrow_mut().take());
        response_new(200, Bytes::from_slice(b"ok"))
    });
    let weak = callback.weak_view();
    *owner.borrow_mut() = Some(callback);

    assert_eq!(serve(listener, weak, 2, 16).unwrap(), 2);
    let bytes = connection.join().unwrap();
    let response = String::from_utf8(bytes).unwrap();
    assert_eq!(response.matches("HTTP/1.1 200 OK").count(), 2, "{response}");
    assert!(owner.borrow().is_none());
}

#[test]
fn body_limit_rejects_before_callback_and_drains_response() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let connection = client(
        listener_address(listener.clone()).unwrap(),
        b"POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345"
            .to_vec(),
    );
    let callback = Callable::new(|_| panic!("oversized body reached callback"));
    assert_eq!(serve(listener, callback, 1, 4).unwrap(), 1);
    assert!(connection.join().unwrap().starts_with(b"HTTP/1.1 413"));
}
#[test]
fn callback_error_is_a_http_500_and_the_original_python_error() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let connection = client(
        listener_address(listener.clone()).unwrap(),
        b"GET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n".to_vec(),
    );
    let callback = Callable::new(|_| Err(PyError::new(ErrorKind::ValueError, "callback failure")));
    let error = serve(listener, callback, 1, 16).unwrap_err();
    assert_eq!(error.kind, ErrorKind::ValueError);
    assert_eq!(error.message().unwrap(), "callback failure");
    assert!(connection.join().unwrap().starts_with(b"HTTP/1.1 500"));
}
#[test]
fn headers_reject_crlf_injection_and_transport_framing_overrides() {
    let response = response_new(200, Bytes::default()).unwrap();
    for (name, value) in [
        ("x-name", b"x\r\nInjected: y".as_slice()),
        ("content-length", b"1"),
        ("transfer-encoding", b"chunked"),
    ] {
        assert!(
            response_with_header(response.clone(), name.into(), Bytes::from_slice(value)).is_err()
        );
    }
    assert!(bind("127.0.0.1".into(), -1).is_err());
    for code in [99, 100, 101, 103, 199, 600] {
        assert!(response_new(code, Bytes::default()).is_err());
    }
}

#[test]
fn finite_request_limit_waits_for_admitted_slow_body_before_shutdown() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let address = listener_address(listener.clone()).unwrap();
    let mut slow = TcpStream::connect(&address).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    slow.write_all(
        b"POST /slow HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
    )
    .unwrap();
    let sender = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        let mut other = TcpStream::connect(address).unwrap();
        other
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        other
            .write_all(b"GET /extra HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut rejected = Vec::new();
        other.read_to_end(&mut rejected).unwrap();
        assert!(rejected.starts_with(b"HTTP/1.1 503"));
        thread::sleep(Duration::from_secs(6));
        slow.write_all(b"abc").unwrap();
        let mut result = Vec::new();
        slow.read_to_end(&mut result).unwrap();
        result
    });
    let callback =
        Callable::new(|(request,): (Request,)| response_new(200, request_body(request)?));
    assert_eq!(serve(listener, callback, 1, 8).unwrap(), 1);
    let result = sender.join().unwrap();
    assert!(result.starts_with(b"HTTP/1.1 200"));
    assert!(result.ends_with(b"abc"));
}
