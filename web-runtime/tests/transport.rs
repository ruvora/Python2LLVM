use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::*;
use std::{
    io::{Read, Write},
    net::TcpStream,
    thread,
    time::Duration,
};

fn client(address: String, method: &str) -> thread::JoinHandle<Vec<u8>> {
    let request = format!(
        "{method} /binary?q=1 HTTP/1.1\r\nHost: local\r\nX-Dup: a\r\nX-Dup: b\r\nConnection: close\r\n\r\n"
    );
    thread::spawn(move || {
        let mut socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        socket.write_all(request.as_bytes()).unwrap();
        let mut output = vec![];
        socket.read_to_end(&mut output).unwrap();
        output
    })
}
fn reactor(
    method: &str,
) -> (
    StreamSender,
    thread::JoinHandle<Vec<u8>>,
    thread::JoinHandle<i64>,
    Request,
) {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let address = listener_address(listener.clone()).unwrap();
    let (jobs, received) = std::sync::mpsc::channel();
    let owner = thread::current().id();
    let server = thread::spawn(move || {
        serve_transport(
            listener,
            TransportHandler::new(move |request| {
                assert_ne!(thread::current().id(), owner);
                let (head, reply) = tokio::sync::oneshot::channel();
                jobs.send((request, head)).unwrap();
                async move { reply.await.map_err(|_| TransportError::Closed)? }
            }),
            1,
            1024,
        )
        .unwrap()
    });
    let client = client(address, method);
    let (request, head) = received.recv_timeout(Duration::from_secs(10)).unwrap();
    let headers = vec![
        ("content-length".into(), Bytes::from_slice(b"3")),
        ("set-cookie".into(), Bytes::from_slice(b"a=1")),
        ("set-cookie".into(), Bytes::from_slice(b"b=2")),
    ];
    let (sender, reply) = streaming_response(201, headers, 1024).unwrap();
    assert!(head.send(Ok(reply)).is_ok());
    (sender, client, server, request)
}
#[test]
fn independent_reactor_acknowledges_sync_write_and_async_send_without_moving_callbacks() {
    let (sender, client, server, request) = reactor("GET");
    assert_eq!(request_http_version(&request), "1.1");
    assert_eq!(request_raw_path(&request), b"/binary");
    assert_eq!(request_query_string(&request), b"q=1");
    assert_eq!(request_client(&request).ip().to_string(), "127.0.0.1");
    let values = request_header_values(request.clone(), "x-dup".into())
        .unwrap()
        .iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        values.iter().map(|v| v.as_slice()).collect::<Vec<_>>(),
        vec![b"a".as_slice(), b"b".as_slice()]
    );
    sender.write_blocking(Bytes::from_slice(b"\0\xff")).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(sender.send(Bytes::from_slice(b"\x80"), true))
        .unwrap();
    let output = client.join().unwrap();
    assert!(output.starts_with(b"HTTP/1.1 201"));
    assert!(output.ends_with(b"\0\xff\x80"));
    let headers = String::from_utf8_lossy(&output);
    assert!(headers.contains("set-cookie: a=1"));
    assert!(headers.contains("set-cookie: b=2"));
    assert_eq!(server.join().unwrap(), 1);
    assert!(request_life(&request).is_disconnected());
}
#[test]
fn head_drains_and_acknowledges_application_bytes_without_sending_them() {
    let (sender, client, server, _) = reactor("HEAD");
    sender.write_blocking(Bytes::from_slice(b"abc")).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(sender.send(Bytes::default(), true))
        .unwrap();
    let output = client.join().unwrap();
    assert!(output.ends_with(b"\r\n\r\n"));
    assert!(!output.ends_with(b"abc"));
    assert!(String::from_utf8_lossy(&output).contains("content-length: 3"));
    assert_eq!(server.join().unwrap(), 1);
}
#[test]
fn declared_length_does_not_cancel_the_final_empty_application_body() {
    let (sender, client, server, _) = reactor("GET");
    sender.write_blocking(Bytes::from_slice(b"abc")).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(sender.send(Bytes::default(), true))
        .unwrap();
    assert!(client.join().unwrap().ends_with(b"abc"));
    assert_eq!(server.join().unwrap(), 1);
}
#[test]
fn disconnect_before_response_head_wakes_request_lifetime_and_finishes_admission() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let address = listener_address(listener.clone()).unwrap();
    let (jobs, received) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        serve_transport(
            listener,
            TransportHandler::new(move |request| {
                let (tx, rx) = tokio::sync::oneshot::channel::<TransportResult<Reply>>();
                jobs.send((request, tx)).unwrap();
                async move { rx.await.map_err(|_| TransportError::Closed)? }
            }),
            1,
            1024,
        )
        .unwrap()
    });
    let mut socket = TcpStream::connect(address).unwrap();
    socket
        .write_all(b"GET / HTTP/1.1\r\nHost: local\r\n\r\n")
        .unwrap();
    let (request, _head) = received.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(socket);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(5),
            request_life(&request).disconnected(),
        )
        .await
        .unwrap();
    });
    assert_eq!(server.join().unwrap(), 1);
}
