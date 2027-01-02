//! Execute the verified, bounded HTTP middleware plan around Native dispatch.

use super::{Reply, RequestRef, TransportResult, web};
use crate::hir::service::middleware::{Cors, Guard, Handler, HeaderMutation, Layer, MiddlewarePlan,
                                      Operand, Origin, Response, Selector};
use std::collections::BTreeSet;

const ALL_METHODS: [&str; 8] = ["DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT", "QUERY"];
const VARY_PREFLIGHT: &[u8] = b"Origin, Access-Control-Request-Method, Access-Control-Request-Headers, Access-Control-Request-Private-Network";
const TEXT: &[u8] = b"text/plain; charset=utf-8";

pub(super) struct Pipeline {
    layers: Vec<Stage>,
    handlers: Vec<Handler>,
}

enum Stage {
    Cors(CorsStage),
    Http { guards: Vec<Guard>, headers: Vec<HeaderMutation> },
}

pub(super) enum Entrance {
    Continue,
    ShortCircuit(usize, TransportResult<Reply>),
    ServerFailure,
}

#[derive(Clone, Copy)]
pub(super) enum Failure {
    FrameworkHttp(u16),
    EndpointHttp(u16),
    Validation,
    Server,
}

pub(super) struct Boundary<'a> {
    pipeline: &'a Pipeline,
    pub(super) unhandled: bool,
}

impl<'a> Boundary<'a> {
    pub(super) fn new(pipeline: &'a Pipeline) -> Self {
        Self { pipeline, unhandled: false }
    }

    pub(super) fn handle(&mut self, failure: Failure) -> Option<TransportResult<Reply>> {
        self.unhandled = matches!(failure, Failure::Server);
        let find = |selector| self.pipeline.handlers.iter().find(|handler| handler.selector == selector);
        let status_handler = |status| (status != 500).then(|| find(Selector::Status(status))).flatten();
        let handler = match failure {
            Failure::FrameworkHttp(status) => status_handler(status).or_else(|| find(Selector::StarletteHttp)),
            Failure::EndpointHttp(status) => status_handler(status)
                .or_else(|| find(Selector::Http)).or_else(|| find(Selector::StarletteHttp)),
            Failure::Validation => find(Selector::Validation),
            Failure::Server => self.pipeline.handlers.iter().rev()
                .find(|handler| matches!(handler.selector, Selector::Server | Selector::Status(500))),
        };
        handler.map(|handler| render(&handler.response))
    }
}

impl Pipeline {
    pub(super) fn new(plan: MiddlewarePlan) -> Result<Self, String> {
        let layers = plan.layers.into_iter().rev().map(|layer| match layer {
            Layer::Cors(cors) => CorsStage::new(cors).map(Stage::Cors),
            Layer::Http { guards, headers } => Ok(Stage::Http { guards, headers }),
        }).collect::<Result<_, _>>()?;
        let mut handlers: Vec<Handler> = Vec::new();
        for handler in plan.handlers {
            if let Some(existing) = handlers.iter_mut().find(|current| current.selector == handler.selector) {
                *existing = handler;
            } else {
                handlers.push(handler);
            }
        }
        Ok(Self { layers, handlers })
    }

    pub(super) fn enter(&self, request: RequestRef<'_>) -> Entrance {
        for (index, stage) in self.layers.iter().enumerate() {
            match stage {
                Stage::Cors(cors) if request.method() == "OPTIONS" => {
                    if let (Some(origin), Some(method)) = (
                        request.header("origin"), request.header("access-control-request-method")
                    ) {
                        return Entrance::ShortCircuit(index, cors.preflight(request, origin, method));
                    }
                }
                Stage::Http { guards, .. } => {
                    for guard in guards {
                        let expected = match &guard.test.expected {
                            None => None,
                            Some(Operand::Literal(value)) => Some(value.clone()),
                            Some(Operand::RequiredEnvironment(key)) => match std::env::var(key) {
                                Ok(value) => Some(value),
                                Err(_) => return Entrance::ServerFailure,
                            },
                        };
                        let actual = request.header(&guard.test.header).map(latin1_string);
                        if (actual == expected) != guard.test.negated {
                            return Entrance::ShortCircuit(index, render(&guard.response));
                        }
                    }
                }
                Stage::Cors(_) => {}
            }
        }
        Entrance::Continue
    }

    pub(super) fn leave(
        &self,
        request: RequestRef<'_>,
        reply: TransportResult<Reply>,
        active: Option<usize>,
    ) -> TransportResult<Reply> {
        let mut reply = reply?;
        for stage in self.layers[..active.unwrap_or(self.layers.len())].iter().rev() {
            match stage {
                Stage::Cors(cors) => cors.simple(request, &mut reply)?,
                Stage::Http { headers, .. } => {
                    for change in headers {
                        reply.set_buffered_header(&change.name, &latin1_bytes(&change.value), change.append)?;
                    }
                }
            }
        }
        Ok(reply)
    }

    pub(super) fn server_failure(&self) -> TransportResult<Reply> {
        Boundary::new(self).handle(Failure::Server).unwrap_or_else(|| {
            web::buffered_transport_response(500, b"Internal Server Error".to_vec(), &[("content-type", TEXT)])
        })
    }
}

fn latin1_string(value: &[u8]) -> String {
    value.iter().copied().map(char::from).collect()
}

fn latin1_bytes(value: &str) -> Vec<u8> {
    value.chars().map(|c| c as u8).collect()
}

fn render(response: &Response) -> TransportResult<Reply> {
    let fields = response.headers.iter().map(|(name, value)| (name.as_str(), latin1_bytes(value))).collect::<Vec<_>>();
    let headers = fields.iter().map(|(name, value)| (*name, value.as_slice())).collect::<Vec<_>>();
    web::buffered_transport_response(response.status, response.body.as_bytes().to_vec(), &headers)
}

struct CorsStage {
    origins: Vec<String>,
    methods: Vec<String>,
    headers: Vec<String>,
    allow_credentials: bool,
    allow_private_network: bool,
    all_origins: bool,
    all_headers: bool,
    preflight: Vec<(&'static str, Vec<u8>)>,
    simple: Vec<(&'static str, Vec<u8>)>,
}

impl CorsStage {
    fn new(cors: Cors) -> Result<Self, String> {
        let mut origins = Vec::new();
        for origin in cors.allow_origins {
            match origin {
                Origin::Literal(value) => origins.push(value),
                Origin::Environment { key, default, required } => match std::env::var(&key) {
                    Ok(value) => origins.push(value),
                    Err(std::env::VarError::NotPresent) if !required => origins.extend(default),
                    Err(_) => return Err("Native CORS origin environment setting could not be read".into()),
                },
            }
        }
        let all_origins = origins.iter().any(|value| value == "*");
        let all_headers = cors.allow_headers.iter().any(|value| value == "*");
        let methods = if cors.allow_methods.iter().any(|value| value == "*") {
            ALL_METHODS.into_iter().map(str::to_owned).collect()
        } else {
            cors.allow_methods
        };
        let allowed: BTreeSet<_> = ["Accept", "Accept-Language", "Content-Language", "Content-Type"]
            .into_iter().map(str::to_owned).chain(cors.allow_headers).collect();
        let allowed = allowed.into_iter().collect::<Vec<_>>();
        let mut preflight = vec![("vary", VARY_PREFLIGHT.to_vec())];
        let mut simple = Vec::new();
        if all_origins {
            if !cors.allow_credentials { preflight.push(("access-control-allow-origin", b"*".to_vec())); }
            simple.push(("access-control-allow-origin", b"*".to_vec()));
        }
        preflight.push(("access-control-allow-methods", latin1_bytes(&methods.join(", "))));
        preflight.push(("access-control-max-age", cors.max_age.to_string().into_bytes()));
        if !all_headers {
            preflight.push(("access-control-allow-headers", latin1_bytes(&allowed.join(", "))));
        }
        if cors.allow_credentials {
            preflight.push(("access-control-allow-credentials", b"true".to_vec()));
            simple.push(("access-control-allow-credentials", b"true".to_vec()));
        }
        if !cors.expose_headers.is_empty() {
            simple.push(("access-control-expose-headers", latin1_bytes(&cors.expose_headers.join(", "))));
        }
        let headers = allowed.iter().map(|value| value.to_lowercase()).collect();
        Ok(Self { origins, methods, headers, all_origins, all_headers, preflight, simple,
                  allow_credentials: cors.allow_credentials, allow_private_network: cors.allow_private_network })
    }

    fn allows(&self, origin: &[u8]) -> bool {
        self.all_origins || self.origins.contains(&latin1_string(origin))
    }

    fn preflight(&self, request: RequestRef<'_>, origin: &[u8], method: &[u8]) -> TransportResult<Reply> {
        let mut headers = self.preflight.iter().map(|(key, value)| (*key, value.as_slice())).collect::<Vec<_>>();
        let mut failures = Vec::new();
        if self.allows(origin) {
            if !self.all_origins || self.allow_credentials { headers.push(("access-control-allow-origin", origin)); }
        } else {
            failures.push("origin");
        }
        if !self.methods.contains(&latin1_string(method)) { failures.push("method"); }
        if let Some(requested) = request.header("access-control-request-headers") {
            if self.all_headers {
                headers.push(("access-control-allow-headers", requested));
            } else if latin1_string(requested).to_lowercase().split(',').any(|header| {
                !self.headers.iter().any(|allowed| allowed == header.trim())
            }) {
                failures.push("headers");
            }
        }
        if request.header("access-control-request-private-network").is_some() {
            if self.allow_private_network {
                headers.push(("access-control-allow-private-network", b"true"));
            } else {
                failures.push("private-network");
            }
        }
        headers.push(("content-type", TEXT));
        if failures.is_empty() {
            web::buffered_transport_response(200, b"OK".to_vec(), &headers)
        } else {
            web::buffered_transport_response(400, format!("Disallowed CORS {}", failures.join(", ")).into_bytes(), &headers)
        }
    }

    fn simple(&self, request: RequestRef<'_>, reply: &mut Reply) -> TransportResult<()> {
        if let Some(origin) = request.header("origin") {
            for (name, value) in &self.simple {
                reply.set_buffered_header(name, value, false)?;
            }
            if self.all_origins && self.allow_credentials || !self.all_origins && self.allows(origin) {
                reply.set_buffered_header("access-control-allow-origin", origin, false)?;
            }
        }
        reply.add_buffered_vary(b"Origin")
    }
}
