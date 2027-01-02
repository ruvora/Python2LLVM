//! Decode a publication from a parked Native frame into independently owned work.
use crate::hir::Fault;
use crate::mir::service::handoff::{NativeBody, OperationSlot};
#[cfg(feature = "service-runtime-io")]
use crate::{hir::ServiceOperation, mir::service::handoff::OperationInput};
#[cfg(any(feature = "service-runtime", feature = "service-runtime-http-client"))]
use crate::mir::service::handoff::{SqlArgument, SqlArgumentKind as Kind};
#[cfg(feature = "service-runtime-http-client")]
use super::http_client;
#[cfg(feature = "service-runtime")]
use crate::{
    hir::PostgresOperation as Pg,
};
use pyrustc_web_runtime::RequestLife;
#[cfg(feature = "service-runtime-io")]
use pyrustc_web_runtime::service_io;
use super::postgres;
#[cfg(feature = "service-runtime")]
use super::postgres::{Command, Parameter};
#[cfg(feature = "service-runtime-io")]
use std::{net::{Ipv4Addr, SocketAddrV4}, ptr, slice, str, time::Duration};

pub(super) enum Operation {
    #[cfg(feature = "service-runtime-io")]
    Timer { delay: Duration, budget: Duration },
    #[cfg(feature = "service-runtime-io")]
    Tcp { address: SocketAddrV4, input: Vec<u8>, max_reply: usize, budget: Duration },
    #[cfg(feature = "service-runtime-http-client")]
    Http(http_client::Command),
    #[cfg(feature = "service-runtime")]
    Postgres { command: Command, budget: Duration },
}

pub(super) enum Outcome {
    Unit,
    #[cfg(feature = "service-runtime")]
    Scalar(u64),
    #[cfg(feature = "service-runtime")]
    OptionalScalar(Option<u64>),
    #[cfg(feature = "service-runtime-io")]
    Bytes(Vec<u8>),
    #[cfg(any(feature = "service-runtime", feature = "service-runtime-http-client"))]
    Text(String),
}

impl Outcome {
    pub(super) fn into_mailbox(self) -> Result<(u64, NativeBody, bool), Fault> {
        match self {
            Self::Unit => Ok((0, NativeBody::default(), false)),
            #[cfg(feature = "service-runtime")]
            Self::Scalar(bits) => Ok((bits, NativeBody::default(), false)),
            #[cfg(feature = "service-runtime")]
            Self::OptionalScalar(bits) => Ok((bits.unwrap_or_default(), NativeBody::default(), bits.is_some())),
            #[cfg(feature = "service-runtime-io")]
            Self::Bytes(bytes) => Ok((0, body(bytes)?, true)),
            #[cfg(any(feature = "service-runtime", feature = "service-runtime-http-client"))]
            Self::Text(text) => {
                let count = text.chars().count() as u64;
                let mut body = body(text.into_bytes())?;
                if body.length == 0 { body.data = b"\0".as_ptr(); }
                Ok((count, body, true))
            }
        }
    }
}

#[cfg(feature = "service-runtime-io")]
fn duration(bits: u64, nonpositive_yields: bool) -> Result<Duration, Fault> {
    let seconds = f64::from_bits(bits);
    if !seconds.is_finite() || seconds > ServiceOperation::MAX_SECONDS
        || (!nonpositive_yields && seconds < 0.0)
    {
        return Err(Fault::Value);
    }
    Ok(Duration::from_secs_f64(seconds.max(0.0)))
}

/// Only called while the producing frame is parked and its argument owners
/// are live. No borrowed pointer leaves this call.
#[cfg(feature = "service-runtime-io")]
unsafe fn view(input: &OperationInput, limit: usize) -> Result<&[u8], Fault> {
    if input.length > limit { return Err(Fault::Value); }
    if input.length == 0 { return Ok(&[]); }
    if input.data.is_null() { return Err(Fault::Value); }
    Ok(unsafe { slice::from_raw_parts(input.data, input.length) })
}

impl Operation {
    #[cfg(not(feature = "service-runtime-io"))]
    pub(super) unsafe fn decode(_: &OperationSlot) -> Result<Self, Fault> { Err(Fault::Value) }

    #[cfg(feature = "service-runtime-io")]
    pub(super) unsafe fn decode(slot: &OperationSlot) -> Result<Self, Fault> {
        let [first, second, third] = slot.scalars;
        match slot.kind {
            value if value == ServiceOperation::Timer.tag() => Ok(Self::Timer {
                delay: duration(first, true)?, budget: duration(second, false)?,
            }),
            value if value == ServiceOperation::TcpExchange.tag() => {
                let [host, payload] = &slot.inputs;
                let host = str::from_utf8(unsafe { view(host, 15)? }).map_err(|_| Fault::Value)?;
                let address = host.parse::<Ipv4Addr>().map_err(|_| Fault::Value)?;
                let port = u16::try_from(first).ok().filter(|port| *port != 0).ok_or(Fault::Value)?;
                let maximum = ServiceOperation::MAX_BYTES;
                let max_reply = usize::try_from(second).ok().filter(|n| *n <= maximum).ok_or(Fault::Value)?;
                let budget = duration(third, false)?;
                let bytes = unsafe { view(payload, maximum)? };
                let mut input = Vec::new();
                input.try_reserve_exact(bytes.len()).map_err(|_| Fault::Memory)?;
                input.extend_from_slice(bytes);
                Ok(Self::Tcp { address: SocketAddrV4::new(address, port), input, max_reply, budget })
            }
            #[cfg(feature = "service-runtime-http-client")]
            value if crate::hir::HttpOperation::from_tag(value).is_some() => {
                let count = usize::try_from(first).map_err(|_| Fault::Value)?;
                let args = slot.arguments.get(..count).ok_or(Fault::Value)?;
                let command = unsafe { http_client::Command::decode(value, args) }?;
                Ok(Self::Http(command))
            }
            #[cfg(feature = "service-runtime")]
            tag => unsafe { decode_postgres(tag, first, &slot.arguments) },
            #[cfg(not(feature = "service-runtime"))]
            _ => Err(Fault::Value),
        }
    }

    #[cfg(not(feature = "service-runtime-io"))]
    pub(super) async fn run(
        self, _: &RequestLife, _: Option<&postgres::Database>, _: &mut postgres::Frame,
    ) -> Result<Outcome, Fault> {
        match self {}
    }

    #[cfg(feature = "service-runtime-io")]
    pub(super) async fn run(
        self, life: &RequestLife, database: Option<&postgres::Database>, frame: &mut postgres::Frame,
        #[cfg(feature = "service-runtime-http-client")] http: &mut http_client::Frame,
    ) -> Result<Outcome, Fault> {
        #[cfg(not(feature = "service-runtime"))]
        let _ = (database, frame);
        match self {
            Self::Timer { delay, budget } => service_io::timer(life, delay, budget).await.map(|()| Outcome::Unit),
            Self::Tcp { address, input, max_reply, budget } => {
                let exchange = service_io::tcp_exchange(life, budget, address, input, max_reply);
                // The TCP receive buffer would otherwise occupy the shared
                // operation future even when the request only uses PostgreSQL.
                #[cfg(feature = "service-runtime")]
                let exchange = Box::pin(exchange);
                exchange.await.map(Outcome::Bytes)
            }
            #[cfg(feature = "service-runtime-http-client")]
            Self::Http(command) => return Box::pin(http.run(life, command)).await,
            #[cfg(feature = "service-runtime")]
            Self::Postgres { command, budget } => {
                let database = database.ok_or(Fault::PostgresState)?;
                return frame.run(database, life, command, budget).await;
            }
        }.map_err(operation_fault)
    }
}

#[cfg(feature = "service-runtime-io")]
pub(super) fn operation_fault(error: service_io::OperationError) -> Fault {
    match error {
        service_io::OperationError::Cancelled => Fault::ServiceCancelled,
        service_io::OperationError::Timeout => Fault::ServiceTimeout,
        service_io::OperationError::Io => Fault::Io,
        service_io::OperationError::Limit => Fault::Value,
        service_io::OperationError::Memory => Fault::Memory,
    }
}

#[cfg(feature = "service-runtime-io")]
pub(super) fn body(bytes: Vec<u8>) -> Result<NativeBody, Fault> {
    if bytes.is_empty() { return Ok(NativeBody::default()); }
    // VerifiedMir's existing owned bytes representation releases with free.
    let length = bytes.len();
    let owner = unsafe { libc::malloc(length) };
    if owner.is_null() { return Err(Fault::Memory); }
    let data = owner.cast::<u8>();
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), data, length) };
    Ok(NativeBody { data, length, owner })
}

/// These views are used only during mailbox decoding. The owner remains parked
/// while the runtime copies the complete typed argument into owned storage.
#[cfg(any(feature = "service-runtime", feature = "service-runtime-http-client"))]
pub(super) unsafe fn text(argument: &SqlArgument, limit: usize) -> Result<String, Fault> {
    if argument.kind != Kind::Text as u64 { return Err(Fault::Value); }
    if argument.length > limit { return Err(Fault::Value); }
    if argument.length == 0 { return Ok(String::new()); }
    if argument.data.is_null() { return Err(Fault::Value); }
    let mut out = String::new();
    match argument.representation {
        9 | 16 if argument.auxiliary <= limit => {
            let data = unsafe { slice::from_raw_parts(argument.data, argument.auxiliary) };
            let input = str::from_utf8(data).map_err(|_| Fault::Value)?;
            out.try_reserve_exact(input.len()).map_err(|_| Fault::Memory)?;
            out.push_str(input);
        }
        width @ (1 | 2 | 4) => {
            let width = width as usize;
            let data = unsafe { slice::from_raw_parts(argument.data, argument.length * width) };
            for unit in data.chunks_exact(width) {
                let scalar = match unit {
                    [a] => u32::from(*a),
                    [a, b] => u32::from(u16::from_ne_bytes([*a, *b])),
                    [a, b, c, d] => u32::from_ne_bytes([*a, *b, *c, *d]),
                    _ => unreachable!(),
                };
                let character = char::from_u32(scalar).ok_or(Fault::Value)?;
                if character.len_utf8() > limit - out.len() { return Err(Fault::Value); }
                out.try_reserve(character.len_utf8()).map_err(|_| Fault::Memory)?;
                out.push(character);
            }
        }
        _ => return Err(Fault::Value),
    }
    Ok(out)
}

#[cfg(feature = "service-runtime")]
unsafe fn parameter(argument: &SqlArgument) -> Result<Parameter, Fault> {
    match argument.kind {
        kind if kind == Kind::Null as u64 => Ok(Parameter::Null),
        kind if kind == Kind::Int as u64 => Ok(Parameter::Int(argument.bits as i64)),
        kind if kind == Kind::Bool as u64 => Ok(Parameter::Bool(argument.bits != 0)),
        kind if kind == Kind::Text as u64 => unsafe { text(argument, ServiceOperation::MAX_BYTES).map(Parameter::Text) },
        kind if kind == Kind::Bytes as u64 => {
            let input = OperationInput { data: argument.data, length: argument.length };
            let borrowed = unsafe { view(&input, ServiceOperation::MAX_BYTES)? };
            let mut data = Vec::new();
            data.try_reserve_exact(borrowed.len()).map_err(|_| Fault::Memory)?;
            data.extend_from_slice(borrowed);
            Ok(Parameter::Bytes(data))
        }
        _ => Err(Fault::Value),
    }
}

#[cfg(any(feature = "service-runtime", feature = "service-runtime-http-client"))]
pub(super) fn timeout(argument: &SqlArgument) -> Result<Duration, Fault> {
    if argument.kind != Kind::Float as u64 { return Err(Fault::Value); }
    let budget = duration(argument.bits, false)?;
    if budget.is_zero() { return Err(Fault::ServiceTimeout); }
    Ok(budget)
}

#[cfg(feature = "service-runtime")]
fn supported_sql(sql: &str) -> bool {
    let keyword = sql.trim_start().split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("");
    ["SELECT", "INSERT", "UPDATE", "DELETE"].iter().any(|verb| keyword.eq_ignore_ascii_case(verb))
}

#[cfg(feature = "service-runtime")]
fn schema_sql(sql: &str) -> bool {
    let mut words = sql.split_ascii_whitespace();
    matches!((words.next(), words.next()),
        (Some(verb), Some(object)) if verb.eq_ignore_ascii_case("CREATE") && object.eq_ignore_ascii_case("TABLE"))
}

#[cfg(feature = "service-runtime")]
unsafe fn decode_postgres(tag: u32, count: u64, arguments: &[SqlArgument]) -> Result<Operation, Fault> {
    let pg = Pg::from_tag(tag).ok_or(Fault::Value)?;
    let count = usize::try_from(count).map_err(|_| Fault::Value)?;
    let args = arguments.get(..count).ok_or(Fault::Value)?;
    let (command, budget) = match (pg, args) {
        (Pg::Open, [key, capacity, budget]) if capacity.kind == Kind::Int as u64 => {
            let environment = unsafe { text(key, 128)? };
            let valid = !environment.is_empty() && environment.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !valid { return Err(Fault::Value); }
            let capacity = u32::try_from(capacity.bits).ok().filter(|n| (1..=64).contains(n)).ok_or(Fault::Value)?;
            (Command::Open { environment, capacity }, timeout(budget)?)
        }
        (Pg::OpenLiteral, [dsn, capacity, budget]) if capacity.kind == Kind::Int as u64 => {
            let dsn = unsafe { text(dsn, 4096)? };
            let capacity = u32::try_from(capacity.bits).ok().filter(|n| (1..=64).contains(n)).ok_or(Fault::Value)?;
            (Command::OpenLiteral { dsn, capacity }, timeout(budget)?)
        }
        (Pg::RowCount | Pg::DropRows, [rows]) if rows.kind == Kind::Int as u64 => {
            (Command::Rows { operation: pg, id: rows.bits, index: 0, column: String::new() }, Duration::ZERO)
        }
        (Pg::RowInt | Pg::RowText, [rows, index, name])
            if rows.kind == Kind::Int as u64 && index.kind == Kind::Int as u64 =>
        {
            let index = usize::try_from(index.bits).map_err(|_| Fault::Value)?;
            let column = unsafe { text(name, 128)? };
            (Command::Rows { operation: pg, id: rows.bits, index, column }, Duration::ZERO)
        }
        (operation, [sql, budget, values @ ..]) if operation.query() => {
            let sql = unsafe { text(sql, 64 * 1024)? };
            let schema = operation == Pg::ExecuteSchema;
            if sql.contains('\0') || if schema { !schema_sql(&sql) || !values.is_empty() } else { !supported_sql(&sql) } {
                return Err(Fault::Value);
            }
            let budget = timeout(budget)?;
            let parameters = values.iter().map(|value| unsafe { parameter(value) }).collect::<Result<Vec<_>, _>>()?;
            (Command::Query { operation, sql, parameters }, budget)
        }
        (operation, [budget]) => {
            let command = match operation {
                Pg::Close => Command::Close,
                Pg::Acquire => Command::Acquire,
                Pg::Release => Command::Release,
                Pg::Begin => Command::Begin,
                Pg::Commit => Command::Commit,
                Pg::Rollback => Command::Rollback,
                _ => return Err(Fault::Value),
            };
            (command, timeout(budget)?)
        }
        _ => return Err(Fault::Value),
    };
    Ok(Operation::Postgres { command, budget })
}
