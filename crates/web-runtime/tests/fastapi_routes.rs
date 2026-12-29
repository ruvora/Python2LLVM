use pyrustc_web_runtime::fastapi_routes::{PathParameter, RouteSpec, Routes, Selection};
use pyrustc_web_runtime::{
    TransportHandler, bind, buffered_transport_response, listener_address, listener_close,
    request_body, request_body_ref, serve_fastapi_transport,
};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

const ROUTES: &[RouteSpec<'static>] = &[
    RouteSpec { id: "health", path: "/health", methods: &["GET"] },
    RouteSpec { id: "create_item", path: "/v1/items/{item_id}", methods: &["POST"] },
    RouteSpec { id: "lookup", path: "/v1/lookup/{item_id}", methods: &["GET"] },
];

#[test]
fn original_route_contract_keeps_matching_separate_from_type_validation() {
    let routes = Routes::new(ROUTES, true).unwrap();
    assert!(matches!(routes.select_parts("HEAD", b"/health"), Selection::MethodNotAllowed { index: 0 }));
    assert!(matches!(routes.select_parts("GET", b"/v1/items/7"), Selection::MethodNotAllowed { index: 1 }));
    assert!(matches!(routes.select_parts("GET", b"/health/"), Selection::Redirect));
    assert!(matches!(routes.select_parts("GET", b"/v1/does-not-exist"), Selection::NotFound));
    for (raw, expected) in [(b"/v1/lookup/%37".as_slice(), "7"),
                            (b"/v1/lookup/%2537", "%37"), (b"/v1/lookup/no-int", "no-int")] {
        let Selection::Route { index, params } = routes.select_parts("GET", raw) else { panic!() };
        assert_eq!(routes.route(index).id, "lookup");
        assert_eq!(params, vec![("item_id", PathParameter::Text(expected.to_string()))]);
    }
}

#[test]
fn full_match_is_preferred_and_unsupported_patterns_are_rejected() {
    let registrations = [RouteSpec { id: "first", path: "/{item}", methods: &["POST"] },
                         RouteSpec { id: "second", path: "/literal", methods: &["GET"] }];
    let routes = Routes::new(&registrations, true).unwrap();
    assert!(matches!(routes.select_parts("GET", b"/literal"), Selection::Route { index: 1, .. }));
    assert!(matches!(routes.select_parts("HEAD", b"/literal"), Selection::MethodNotAllowed { index: 0 }));
    let unsupported = [RouteSpec { id: "path", path: "/{rest:path}", methods: &["GET"] }];
    assert!(Routes::new(&unsupported, true).is_none());
}

#[test]
fn fastapi_ingress_assembles_body_and_rejects_over_limit_before_application() {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let address = listener_address(listener.clone()).unwrap();
    let client = std::thread::spawn(move || {
        let cases: &[(&[&[u8]], u16)] = &[
            (&[b"POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nContent-Len", b"gth: 3\r\nConnection: close\r\n\r\na", b"bc"], 200),
            (&[b"POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345"], 413),
            (&[b"POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n"], 400),
        ];
        for (chunks, status) in cases {
            let mut socket = TcpStream::connect(&address).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            for chunk in *chunks {
                socket.write_all(chunk).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut response = Vec::new();
            socket.read_to_end(&mut response).unwrap();
            let actual = std::str::from_utf8(&response[9..12]).unwrap().parse::<u16>().unwrap();
            assert_eq!(actual, *status);
        }
    });
    let handler = TransportHandler::new(|request| async move {
        let routes = Routes::new(ROUTES, true).unwrap();
        assert!(matches!(routes.select(&request), Selection::Route { index: 1, .. }));
        assert_eq!(request_body_ref(&request), b"abc");
        assert_eq!(request_body(request).unwrap().as_slice(), b"abc");
        buffered_transport_response(200, b"ok".to_vec(), &[("content-type", b"text/plain")])
    }).with_shared_request_body().without_request_checkpoints();
    assert_eq!(serve_fastapi_transport(listener, handler, 3, 4).unwrap(), 3);
    client.join().unwrap();
}

#[test]
fn incomplete_body_does_not_enter_the_application() {
    rejects_before_application(b"POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nContent-Length: 3\r\n\r\na");
}

#[test]
fn inconsistent_length_headers_do_not_enter_the_application() {
    rejects_before_application(b"POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nContent-Length: 0\r\nContent-Length: 1\r\n\r\n");
}

fn rejects_before_application(wire: &'static [u8]) {
    let listener = bind("127.0.0.1".into(), 0).unwrap();
    let address = listener_address(listener.clone()).unwrap();
    let control = listener.clone();
    let client = std::thread::spawn(move || {
        let result = (|| -> std::io::Result<Vec<u8>> {
            let mut socket = TcpStream::connect(address)?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            socket.write_all(wire)?;
            socket.shutdown(Shutdown::Write)?;
            let mut output = Vec::new();
            socket.read_to_end(&mut output)?;
            Ok(output)
        })();
        listener_close(control).unwrap();
        let output = result.unwrap();
        assert!(output.is_empty() || output.starts_with(b"HTTP/1.1 400"));
    });
    let handler = TransportHandler::new(|_| async { panic!("invalid request reached the application") });
    assert!(serve_fastapi_transport(listener, handler, 0, 4).is_ok());
    client.join().unwrap();
}
