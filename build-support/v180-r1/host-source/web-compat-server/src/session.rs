use crate::*;
use pyrustc_web_compat_runtime::*;
use pyrustc_web_runtime as web;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Notify, oneshot};

pub(crate) type HeadPort = oneshot::Sender<web::TransportResult<web::Reply>>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Http,
    Lifespan,
    Wsgi,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Starting,
    Running,
    Stopping,
    Complete,
    Failed,
}
pub(crate) enum Inbound {
    Body(Vec<u8>),
    Disconnect,
    Startup,
    Shutdown,
}
pub(crate) struct Head {
    pub status: i64,
    pub headers: Vec<(String, pyrustc_runtime::Bytes)>,
}
pub(crate) struct State {
    pub retired: bool,
    pub disconnecting: bool,
    pub track_transport_closed: bool,
    pub body_read: bool,
    pub incoming: VecDeque<Inbound>,
    pub phase: Phase,
    pub lifespan_error: Option<String>,
    pub head: Option<Head>,
    pub head_port: Option<HeadPort>,
    pub stream: Option<web::StreamSender>,
    pub committed: bool,
    pub final_body: bool,
    final_send: Option<ObjectHandle>,
    transport_closed: HashMap<ObjectHandle, RootGuard>,
    pub start_called: bool,
    pending: HashMap<ObjectHandle, (Pending, RootGuard)>,
}
pub(crate) struct Session {
    pub heap: Heap,
    pub id: u64,
    pub module: ObjectHandle,
    pub scope: ObjectHandle,
    pub context: ObjectHandle,
    pub receive: ObjectHandle,
    pub send: ObjectHandle,
    pub config: ServerConfig,
    pub kind: Kind,
    pub request: Option<web::Request>,
    pub changed: Arc<Notify>,
    pub state: RefCell<State>,
    _roots: Vec<RootGuard>,
}
thread_local! {static SESSIONS:RefCell<HashMap<(u64,u64),Weak<Session>>>=RefCell::new(HashMap::new());}
enum Pending {
    Receive,
    Send {
        sender: web::StreamSender,
        body: Vec<u8>,
        last: bool,
    },
}
pub(crate) enum ParsedSend {
    Start(Head),
    Body {
        body: Vec<u8>,
        last: bool,
    },
    Life {
        event: String,
        message: Option<String>,
    },
}

impl Session {
    /// Enter only while executing synchronous source/native callbacks. No
    /// context guard crosses a transport await or a LocalSet scheduling point.
    pub fn heap_step<T>(
        &self,
        action: impl FnOnce(&mut Heap) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        self.heap_step_in(self.context, action)
    }
    pub fn heap_step_in<T>(
        &self,
        context: ObjectHandle,
        action: impl FnOnce(&mut Heap) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        self.heap
            .context_scope(context, |heap| heap.native_host_scope(action))
    }
    pub fn has_pending_io(&self) -> bool {
        !self.state.borrow().pending.is_empty()
    }
    pub fn is_transport_closed(&self, error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::Raised(exception)
            if self.state.borrow().transport_closed.contains_key(exception))
    }

    fn request_transport_error(&self, error: web::TransportError) -> RuntimeError {
        let closed = matches!(error, web::TransportError::Closed);
        let error = transport_error(&self.heap, error);
        let track = self.state.borrow().track_transport_closed;
        if closed && track && let RuntimeError::Raised(exception) = &error
            && let Ok(root) = self.heap.root(Value::Object(*exception))
        {
            self.state.borrow_mut().transport_closed.insert(*exception, root);
        }
        error
    }
    pub fn new(
        heap: &Heap,
        module: ObjectHandle,
        scope: RootGuard,
        context: RootGuard,
        kind: Kind,
        request: Option<web::Request>,
        head_port: Option<HeadPort>,
        config: ServerConfig,
    ) -> RuntimeResult<Rc<Self>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                id.checked_add(1).filter(|next| *next <= i64::MAX as u64)
            })
            .map_err(|_| protocol_error("native HTTP session identity exhausted"))?;
        let created = heap.native_host_scope(|heap| {
            let scope_handle = scope
                .get()?
                .object()
                .ok_or_else(|| protocol_error("HTTP scope must be dict"))?;
            let env = heap.dict()?;
            let env_root = heap.root(Value::Object(env))?;
            heap.dict_set(
                env,
                Value::from("\0session"),
                Value::from(
                    id.to_string()
                        .parse::<i64>()
                        .map_err(|_| protocol_error("session identity exceeds native range"))?,
                ),
            )?;
            let context_handle = context
                .get()?
                .object()
                .ok_or_else(|| protocol_error("HTTP context must be Context"))?;
            let mut roots = vec![scope, env_root, context];
            let mut make = |name: &str,
                            code: NativeCode,
                            parameters: Vec<Parameter>|
             -> RuntimeResult<ObjectHandle> {
                let function = heap.builtin_function(NativeFunction {
                    code,
                    environment: Some(env),
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("pyrustc_web.{name}"),
                        module: "pyrustc_web".into(),
                        signature: Signature {
                            parameters,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                roots.push(heap.root(Value::Object(function))?);
                Ok(function)
            };
            let (receive, send) = if kind == Kind::Wsgi {
                (
                    make(
                        "start_response",
                        crate::wsgi::start_response,
                        vec![
                            Parameter::required("status", ParameterKind::PositionalOnly),
                            Parameter::required("response_headers", ParameterKind::PositionalOnly),
                            Parameter::defaulted(
                                "exc_info",
                                ParameterKind::PositionalOnly,
                                Value::None,
                            ),
                        ],
                    )?,
                    make(
                        "write",
                        crate::wsgi::write,
                        vec![Parameter::required("data", ParameterKind::PositionalOnly)],
                    )?,
                )
            } else {
                (
                    make("receive", receive, vec![])?,
                    make(
                        "send",
                        send,
                        vec![Parameter::required(
                            "message",
                            ParameterKind::PositionalOrKeyword,
                        )],
                    )?,
                )
            };
            Ok((scope_handle, receive, send, roots, context_handle))
        })?;
        let mut incoming = VecDeque::new();
        if kind == Kind::Lifespan {
            incoming.push_back(Inbound::Startup);
        }
        let session = Rc::new(Self {
            heap: heap.clone(),
            id,
            module,
            scope: created.0,
            context: created.4,
            receive: created.1,
            send: created.2,
            config,
            kind,
            request,
            changed: Arc::new(Notify::new()),
            state: RefCell::new(State {
                retired: false,
                disconnecting: false,
                track_transport_closed: false,
                body_read: false,
                incoming,
                phase: Phase::Starting,
                lifespan_error: None,
                head: None,
                head_port,
                stream: None,
                committed: false,
                final_body: false,
                final_send: None,
                transport_closed: HashMap::new(),
                start_called: false,
                pending: HashMap::new(),
            }),
            _roots: created.3,
        });
        SESSIONS.with(|sessions| {
            sessions
                .borrow_mut()
                .insert((heap.id(), id), Rc::downgrade(&session));
        });
        Ok(session)
    }
    pub fn retire(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.retired = true;
            state.pending.clear();
            state.transport_closed.clear();
            state.final_send = None;
            state.head_port.take();
            state.stream.take();
        }
        SESSIONS.with(|sessions| {
            sessions.borrow_mut().remove(&(self.heap.id(), self.id));
        });
        self.changed.notify_waiters();
    }
    pub fn disconnect(&self) {
        self.state.borrow_mut().disconnecting = true;
        self.changed.notify_waiters();
    }
    pub fn shutdown_lifespan(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.phase = Phase::Stopping;
            state.incoming.push_back(Inbound::Shutdown);
        }
        self.changed.notify_waiters();
    }
    fn inbound(&self) -> RuntimeResult<Option<Inbound>> {
        {
            let mut state = self.state.borrow_mut();
            if state.retired {
                return Err(protocol_error("native HTTP session has ended"));
            }
            if let Some(event) = state.incoming.pop_front() {
                return Ok(Some(event));
            }
            if self.kind == Kind::Lifespan {
                return Ok(None);
            }
            if !state.body_read {
                state.body_read = true;
                drop(state);
                let request = self
                    .request
                    .as_ref()
                    .ok_or_else(|| protocol_error("HTTP session has no request"))?;
                return web::request_body(request.clone())
                    .map(|body| Some(Inbound::Body(body.as_slice().to_vec())))
                    .map_err(py_error);
            }
            if state.disconnecting || state.final_body {
                return Ok(Some(Inbound::Disconnect));
            }
        }
        if self
            .request
            .as_ref()
            .is_some_and(|request| web::request_life(request).is_disconnected())
        {
            Ok(Some(Inbound::Disconnect))
        } else {
            Ok(None)
        }
    }
    fn pending(
        &self,
        heap: &Heap,
        owner: ObjectHandle,
        pending: Pending,
    ) -> RuntimeResult<ResumeOutcome> {
        let token = heap.list(vec![])?;
        let root = heap.root(Value::Object(token))?;
        heap.resumable_set_temp(owner, 2, Value::Object(token))?;
        heap.resumable_set_pc(owner, 1)?;
        let mut state = self.state.borrow_mut();
        if matches!(&pending, Pending::Send { last: true, .. }) {
            state.final_send = Some(token);
        }
        state.pending.insert(token, (pending, root));
        Ok(ResumeOutcome::AwaitYield(Value::Object(token)))
    }
    fn take_pending(&self, token: ObjectHandle) -> Option<(Pending, RootGuard)> {
        let mut state = self.state.borrow_mut();
        let pending = state.pending.remove(&token);
        if state.final_send == Some(token) {
            state.final_send = None;
        }
        pending
    }
    pub fn discard_pending(&self, token: ObjectHandle) {
        drop(self.take_pending(token));
    }
    pub async fn resolve(&self, token: ObjectHandle, context: ObjectHandle) -> RuntimeResult<RootGuard> {
        let pending=self.take_pending(token).ok_or(RuntimeError::Unsupported("ASGI application yielded an external scheduling value; only native receive/send I/O is supported"))?;
        let result = match pending.0 {
            Pending::Send { sender, body, last } => {
                let acknowledgement = sender.begin_send_owned(body, last)
                    .map_err(|error| self.request_transport_error(error))?;
                if last {
                    // This frame already belongs to the transport. A later
                    // cancellation may stop waiting, but cannot unsend it.
                    self.state.borrow_mut().final_body = true;
                    self.changed.notify_waiters();
                }
                acknowledgement.await.map(|_| InboundResult::Sent)
                    .map_err(|error| self.request_transport_error(error))
            }
            Pending::Receive => loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(event) = self.inbound()? {
                    break Ok(InboundResult::Event(event));
                }
                if let Some(request) = &self.request {
                    let life = web::request_life(request);
                    tokio::select! {_=&mut changed=>{},_=life.disconnected()=>{}}
                } else {
                    changed.await;
                }
            },
        };
        self.heap_step_in(context, |heap| match result? {
            InboundResult::Sent => heap.root(Value::None),
            InboundResult::Event(event) => heap.root(event_value(heap, event)?),
        })
    }
    fn send_message(
        &self,
        heap: &Heap,
        owner: ObjectHandle,
        message: Value,
    ) -> RuntimeResult<ResumeOutcome> {
        let message = crate::asgi::parse_send(heap, message, self.kind)?;
        match message {
            ParsedSend::Life { event, message } => {
                let result = {
                    let mut state = self.state.borrow_mut();
                    match (event.as_str(), state.phase) {
                        ("lifespan.startup.complete", Phase::Starting) => {
                            state.phase = Phase::Running;
                            Ok(())
                        }
                        ("lifespan.shutdown.complete", Phase::Stopping) => {
                            state.phase = Phase::Complete;
                            Ok(())
                        }
                        ("lifespan.startup.failed", Phase::Starting)
                        | ("lifespan.shutdown.failed", Phase::Stopping) => {
                            state.phase = Phase::Failed;
                            state.lifespan_error = message;
                            Ok(())
                        }
                        _ => Err(protocol_error("unexpected ASGI lifespan message")),
                    }
                };
                result?;
                self.changed.notify_waiters();
                Ok(ResumeOutcome::Return(Value::None))
            }
            ParsedSend::Start(head) => {
                let mut state = self.state.borrow_mut();
                if state.head.is_some() || state.committed {
                    return Err(protocol_error(
                        "ASGI response start was sent more than once",
                    ));
                }
                state.head = Some(head);
                Ok(ResumeOutcome::Return(Value::None))
            }
            ParsedSend::Body { body, last } => {
                let sender = self.ensure_stream()?;
                {
                    let state = self.state.borrow();
                    if state.final_body || state.final_send.is_some() {
                        return Err(protocol_error("ASGI response body is already complete"));
                    }
                }
                self.pending(heap, owner, Pending::Send { sender, body, last })
            }
        }
    }
    pub fn ensure_stream(&self) -> RuntimeResult<web::StreamSender> {
        let mut state = self.state.borrow_mut();
        if state.retired {
            return Err(protocol_error("native HTTP session has ended"));
        }
        if let Some(sender) = &state.stream {
            return Ok(sender.clone());
        }
        let head = state
            .head
            .take()
            .ok_or_else(|| protocol_error("response body was sent before response start"))?;
        let (sender, reply) = match web::streaming_response(
            head.status,
            head.headers,
            self.config.max_response_bytes,
        ) {
            Ok(value) => value,
            Err(error) => {
                drop(state);
                return Err(transport_error(&self.heap, error));
            }
        };
        let port = state
            .head_port
            .take()
            .ok_or_else(|| protocol_error("HTTP response head is unavailable"))?;
        if port.send(Ok(reply)).is_err() {
            drop(state);
            return Err(self.request_transport_error(web::TransportError::Closed));
        }
        state.committed = true;
        state.stream = Some(sender.clone());
        Ok(sender)
    }
    pub fn abort(&self, message: String) {
        let mut state = self.state.borrow_mut();
        if let Some(sender) = &state.stream {
            sender.abort(message);
        } else if let Some(port) = state.head_port.take() {
            let response = web::response_new(
                500,
                pyrustc_runtime::Bytes::from_slice(b"Internal Server Error"),
            );
            let reply = response
                .map(web::Reply::Buffered)
                .map_err(|e| web::TransportError::Protocol(e.to_string()));
            let _ = port.send(reply);
        }
    }
}
enum InboundResult {
    Sent,
    Event(Inbound),
}

pub(crate) fn lookup(heap: &Heap, env: ObjectHandle) -> RuntimeResult<Rc<Session>> {
    let id = heap
        .dict_get(env, &Value::from("\0session"))?
        .ok_or_else(|| protocol_error("invalid native HTTP callback environment"))?;
    let id = integer(&id, "session identity")? as u64;
    SESSIONS
        .with(|sessions| {
            sessions
                .borrow()
                .get(&(heap.id(), id))
                .and_then(Weak::upgrade)
        })
        .ok_or_else(|| protocol_error("native receive/send callable outlived its session"))
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = SESSIONS.try_with(|sessions| {
            sessions.borrow_mut().remove(&(self.heap.id(), self.id));
        });
    }
}
fn operation(heap: &Heap, env: ObjectHandle, role: &str, message: Value) -> RuntimeResult<Value> {
    let session = lookup(heap, env)?;
    let locals = heap.locals_storage(vec![])?;
    let mut metadata = NativeCodeMetadata::new(
        "<native:pyrustc_web>",
        role,
        &format!("pyrustc_web.{role}"),
        1,
    );
    metadata.flags = 131;
    metadata.native_key = format!("pyrustc_web::{role}");
    let coroutine =
        heap.coroutine_new_resumable(operation_resume, metadata, session.module, locals, 0, 3)?;
    heap.resumable_set_temp(coroutine, 0, Value::Object(env))?;
    heap.resumable_set_temp(coroutine, 1, Value::from(role))?;
    heap.resumable_set_temp(coroutine, 2, message)?;
    Ok(Value::Object(coroutine))
}
fn receive(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(RequestPhase::AsgiReceive);
    operation(
        heap,
        env.ok_or_else(|| protocol_error("receive has no session"))?,
        "receive",
        Value::None,
    )
}
fn send(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(RequestPhase::AsgiSend);
    operation(
        heap,
        env.ok_or_else(|| protocol_error("send has no session"))?,
        "send",
        args.get("message")
            .ok_or_else(|| protocol_error("send requires a message"))?
            .clone(),
    )
}
fn operation_resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let value = resume_input_value(heap, input)?;
    if heap.resumable_pc(owner)? == 1 {
        return Ok(ResumeOutcome::Return(value));
    }
    let env = heap
        .resumable_get_temp(owner, 0)?
        .object()
        .ok_or_else(|| protocol_error("operation has no session"))?;
    let session = lookup(heap, env)?;
    let role = unicode(&heap.resumable_get_temp(owner, 1)?, "operation role")?;
    if role == "receive" {
        match session.inbound()? {
            Some(event) => Ok(ResumeOutcome::Return(event_value(heap, event)?)),
            None => session.pending(heap, owner, Pending::Receive),
        }
    } else {
        session.send_message(heap, owner, heap.resumable_get_temp(owner, 2)?)
    }
}
fn event_value(heap: &Heap, event: Inbound) -> RuntimeResult<Value> {
    let _phase = heap.request_phase(RequestPhase::AsgiReceive);
    let dictionary = heap.dict()?;
    let kind = match &event {
        Inbound::Body(_) => "http.request",
        Inbound::Disconnect => "http.disconnect",
        Inbound::Startup => "lifespan.startup",
        Inbound::Shutdown => "lifespan.shutdown",
    };
    heap.dict_set(dictionary, Value::from("type"), Value::from(kind))?;
    if let Inbound::Body(body) = event {
        heap.dict_set(dictionary, Value::from("body"), Value::from(body))?;
        heap.dict_set(dictionary, Value::from("more_body"), Value::Bool(false))?;
    }
    Ok(Value::Object(dictionary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::Future, task::{Context, Poll, Waker}};

    fn queue_final(session: &Session, body: &[u8]) -> RuntimeResult<ObjectHandle> {
        session.heap_step(|heap| {
            let message = heap.dict()?;
            let _message = heap.root(Value::Object(message))?;
            heap.dict_set(message, Value::from("type"), Value::from("http.response.body"))?;
            heap.dict_set(message, Value::from("body"), Value::from(body.to_vec()))?;
            let mut arguments = CallArgs::default();
            arguments.positional(Value::Object(message));
            let coroutine = heap.call(session.send, arguments)?;
            let iterator = get_await_iterator(heap, coroutine.get()?)?;
            match resume_await_step(heap, &iterator.get()?, ResumeInput::Send(Value::None))? {
                AwaitStep::Yield(Value::Object(token)) => Ok(token),
                _ => Err(protocol_error("expected an ASGI response body token")),
            }
        })
    }

    #[test]
    fn terminal_body_tracks_enqueue_across_cancellation_and_retry() {
        let heap = Heap::new();
        let module = heap.module("pyrustc_web").unwrap();
        let _module = heap.root(Value::Object(module)).unwrap();
        let scope = heap.root(Value::Object(heap.dict().unwrap())).unwrap();
        // Keeping the reply receiver alive leaves the transport acknowledgement
        // pending, so dropping a resolver can simulate cancellation after enqueue.
        let (head_port, _reply) = oneshot::channel();
        let session = Session::new(
            &heap, module, scope, heap.copy_context().unwrap(), Kind::Http,
            None, Some(head_port), ServerConfig::default(),
        ).unwrap();
        session.state.borrow_mut().head = Some(Head {
            status: 200,
            headers: vec![("content-length".into(), pyrustc_runtime::Bytes::from_slice(b"3"))],
        });

        let cancelled = queue_final(&session, b"abc").unwrap();
        assert!(!session.state.borrow().final_body);
        assert!(queue_final(&session, b"abc").is_err());
        session.discard_pending(cancelled);
        assert!(!session.has_pending_io());
        assert!(!session.state.borrow().final_body);

        let mut task_context = Context::from_waker(Waker::noop());
        let rejected = queue_final(&session, b"a").unwrap();
        let mut resolving = Box::pin(session.resolve(rejected, session.context));
        assert!(matches!(resolving.as_mut().poll(&mut task_context),
            Poll::Ready(Err(error)) if error.to_string().contains("content-length")));
        assert!(!session.state.borrow().final_body);

        let accepted = queue_final(&session, b"abc").unwrap();
        let mut resolving = Box::pin(session.resolve(accepted, session.context));
        assert!(resolving.as_mut().poll(&mut task_context).is_pending());
        assert!(session.state.borrow().final_body);
        drop(resolving);
        session.discard_pending(accepted);
        assert!(session.state.borrow().final_body);
        assert!(queue_final(&session, b"abc").is_err());
    }

    #[test]
    fn closed_response_is_identified_by_the_exception_it_raised() {
        let heap = Heap::new();
        let module = heap.module("pyrustc_web").unwrap();
        let _module = heap.root(Value::Object(module)).unwrap();
        let scope = heap.root(Value::Object(heap.dict().unwrap())).unwrap();
        let (head_port, reply) = oneshot::channel();
        let session = Session::new(
            &heap, module, scope, heap.copy_context().unwrap(), Kind::Http,
            None, Some(head_port), ServerConfig::default(),
        ).unwrap();
        {
            let mut state = session.state.borrow_mut();
            state.track_transport_closed = true;
            state.head = Some(Head { status: 200, headers: vec![] });
        }
        drop(reply);
        let closed = match session.ensure_stream() {
            Ok(_) => panic!("a dropped response receiver must reject the stream"),
            Err(error) => error,
        };
        let unrelated = transport_error(&heap, web::TransportError::Closed);
        assert!(session.is_transport_closed(&closed));
        assert!(!session.is_transport_closed(&unrelated));
        session.retire();
        assert!(!session.is_transport_closed(&closed));
    }
}
