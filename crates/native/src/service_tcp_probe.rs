//! Exercise the generated app with the existing buffered HTTP transport.

use super::{LinkedRoutes, OsString, Service};
use crate::mir::service::binding::{PathValue, RequestView};
use pyrustc_web_runtime as web;
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use web::fastapi_routes::{RouteSpec, Routes, Selection};
use web::{Reply, Request, TransportError, TransportHandler, TransportResult};

struct Route {
    path: String,
    method: String,
}

struct Router {
    routes: Vec<Route>,
    redirect_slashes: bool,
}

impl Router {
    fn with_routes<T>(
        &self,
        action: impl FnOnce(Routes<'_>) -> TransportResult<T>,
    ) -> TransportResult<T> {
        let methods: Vec<_> = self
            .routes
            .iter()
            .map(|route| [route.method.as_str()])
            .collect();
        let specs: Vec<_> = self
            .routes
            .iter()
            .zip(&methods)
            .map(|(route, methods)| RouteSpec {
                id: &route.path,
                path: &route.path,
                methods,
            })
            .collect();
        let routes = Routes::new(&specs, self.redirect_slashes).ok_or_else(|| {
            TransportError::Protocol("route has no Native HTTP transport pattern".into())
        })?;
        action(routes)
    }

    fn handle(
        &self,
        request: &Request,
        app: &Mutex<Option<LinkedRoutes>>,
    ) -> TransportResult<Reply> {
        self.with_routes(|routes| match routes.select(request) {
            Selection::Route { index, params } => {
                let path = params
                    .into_iter()
                    .map(|(name, value)| (name.into(), PathValue::Text(value)))
                    .collect();
                let headers = web::request_header_items(request)
                    .map(|(name, value)| (name.to_vec(), value.to_vec()))
                    .collect::<Vec<_>>();
                let mut app = app.lock().map_err(|_| {
                    TransportError::Protocol("Native application executor is poisoned".into())
                })?;
                let (_, response) = app
                    .as_mut()
                    .ok_or_else(|| TransportError::Protocol("Native application shut down".into()))?
                    .invoke(
                        index,
                        RequestView {
                            path: &path,
                            headers: &headers,
                            query: web::request_query_string(request),
                            body: web::request_body_ref(request),
                        },
                    )
                    .map_err(TransportError::Protocol)?;
                let response = response.ok_or_else(|| {
                    TransportError::Protocol("request outside Native profile".into())
                })?;
                let content_type = response
                    .content_type
                    .map(|value| ("content-type", value.as_bytes()));
                web::buffered_transport_response(
                    response.status,
                    response.body,
                    content_type.as_slice(),
                )
            }
            Selection::MethodNotAllowed { index } => {
                let allow = routes.route(index).methods.join(", ");
                web::buffered_transport_response(
                    405,
                    br#"{"detail":"Method Not Allowed"}"#.to_vec(),
                    &[
                        ("content-type", b"application/json"),
                        ("allow", allow.as_bytes()),
                    ],
                )
            }
            Selection::NotFound => web::buffered_transport_response(
                404,
                br#"{"detail":"Not Found"}"#.to_vec(),
                &[("content-type", b"application/json")],
            ),
            Selection::Redirect => {
                let address = web::request_server(request).to_string();
                let authority = web::request_header_values_ref(request, "host")
                    .next()
                    .unwrap_or(address.as_bytes());
                let mut location = b"http://".to_vec();
                location.extend_from_slice(authority);
                let path = web::request_raw_path(request);
                if path.ends_with(b"/") {
                    let end = path
                        .iter()
                        .rposition(|byte| *byte != b'/')
                        .map_or(0, |end| end + 1);
                    location.extend_from_slice(&path[..end]);
                } else {
                    location.extend_from_slice(path);
                    location.push(b'/');
                }
                let query = web::request_query_string(request);
                if !query.is_empty() {
                    location.push(b'?');
                    location.extend_from_slice(query);
                }
                web::buffered_transport_response(307, Vec::new(), &[("location", &location)])
            }
        })
    }
}

pub(in crate::service_probe) fn run_tcp_impl(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(), String> {
    let usage = "usage: pyrustc-native service-tcp-probe PORT REQUESTS";
    let port = args
        .next()
        .and_then(|value| value.to_str()?.parse::<u16>().ok())
        .ok_or(usage)?;
    let requests = args
        .next()
        .and_then(|value| value.to_str()?.parse::<i64>().ok())
        .filter(|count| *count > 0)
        .ok_or(usage)?;
    if args.next().is_some() {
        return Err(usage.into());
    }
    let mut input = serde_json::Deserializer::from_reader(std::io::stdin().lock());
    let service = Service::deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())?;
    service.check_references()?;
    if !service.root_path.is_empty() {
        return Err("TCP probe requires an empty FastAPI root path".into());
    }
    let linked = LinkedRoutes::new(&service, 0..service.routes.len())?;
    let routes = service
        .routes
        .into_iter()
        .map(|route| Route {
            path: route.path,
            method: route.method,
        })
        .collect();
    let router = Router {
        routes,
        redirect_slashes: service.redirect_slashes,
    };
    router
        .with_routes(|_| Ok(()))
        .map_err(|error| error.to_string())?;
    let app = Arc::new(Mutex::new(Some(linked)));
    let handler_app = Arc::clone(&app);
    let handler = TransportHandler::new(move |request| {
        // The application call runs to completion under the executor lock.
        // Only the response crosses the async transport boundary.
        std::future::ready(router.handle(&request, &handler_app))
    });
    let listener = web::bind_transport("127.0.0.1", port).map_err(|error| error.to_string())?;
    eprintln!(
        "service TCP probe listening {}",
        web::listener_address(listener.clone()).map_err(|error| error.to_string())?
    );
    let result = web::serve_fastapi_transport(listener, handler, requests, 1 << 20);
    let linked = app
        .lock()
        .map_err(|_| "Native application executor is poisoned")?
        .take()
        .ok_or("Native application shut down early")?;
    linked.shutdown()?;
    result.map(|_| ()).map_err(|error| error.to_string())
}
