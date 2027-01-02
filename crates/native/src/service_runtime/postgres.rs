//! PostgreSQL sessions and leases on the service's Tokio reactor.
use crate::hir::{Fault, PostgresOperation as Pg, ServiceOperation};
use bytes::BytesMut;
use futures_util::TryStreamExt;
use smallvec::SmallVec;
use std::collections::BTreeMap;
use pyrustc_web_runtime::RequestLife;
use std::{
    error::Error, future::Future, pin::Pin, sync::{Arc, Mutex}, time::Duration,
};
use tokio::{sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError}, task::JoinHandle, time::{Instant, timeout, sleep_until}};
use tokio_postgres::{
    Client, Config, Row,
    config::SslMode,
    types::{FromSql, IsNull, ToSql, Type},
};

use super::operation::Outcome;

#[cfg(not(feature = "service-runtime-tls"))]
type Transport = tokio_postgres::NoTls;
#[cfg(feature = "service-runtime-tls")]
type Transport = tokio_postgres_rustls::MakeRustlsConnect;

#[cfg(not(feature = "service-runtime-tls"))]
fn transport(config: &Config) -> PgResult<Transport> {
    if config.get_ssl_mode() != SslMode::Disable || config.get_hosts().len() + config.get_hostaddrs().len() != 1 {
        return Err(Fault::PostgresConnection);
    }
    Ok(tokio_postgres::NoTls)
}

#[cfg(feature = "service-runtime-tls")]
fn transport(config: &Config) -> PgResult<Transport> {
    use rustls::{ClientConfig, RootCertStore, pki_types::{CertificateDer, pem::PemObject}};
    use std::{fs::File, io::Read};
    use tokio_postgres::config::{Host, SslNegotiation};

    let invalid = Fault::PostgresConnection;
    if config.get_ssl_mode() != SslMode::Require
        || config.get_ssl_negotiation() != SslNegotiation::Postgres
        || !matches!(config.get_hosts(), [Host::Tcp(host)] if !host.is_empty())
        || !config.get_hostaddrs().is_empty()
    {
        return Err(invalid);
    }
    let path = std::env::var_os("PYRUSTC_POSTGRES_CA_FILE").ok_or(invalid)?;
    let ca = File::open(path).map_err(|_| invalid)?;
    if !ca.metadata().map_err(|_| invalid)?.is_file() { return Err(invalid); }
    let mut pem = Vec::new();
    ca.take(ServiceOperation::MAX_BYTES as u64 + 1).read_to_end(&mut pem).map_err(|_| invalid)?;
    if pem.len() > ServiceOperation::MAX_BYTES { return Err(invalid); }
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        roots.add(certificate.map_err(|_| invalid)?).map_err(|_| invalid)?;
    }
    if roots.is_empty() { return Err(invalid); }
    // The TLS host uses the ring provider pinned by its Cargo features.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions().map_err(|_| invalid)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Transport::new(tls))
}

const CLEANUP_BUDGET: Duration = Duration::from_secs(1);
type PgResult<T> = Result<T, Fault>;

#[derive(Debug)]
pub(super) enum Parameter {
    Null,
    Int(i64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
}

fn supported(ty: &Type) -> bool {
    matches!(*ty, Type::INT2 | Type::INT4 | Type::INT8 | Type::BOOL | Type::TEXT | Type::VARCHAR | Type::BYTEA | Type::JSON | Type::JSONB)
}

impl ToSql for Parameter {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Send + Sync>> {
        match (self, ty) {
            (Self::Null, ty) if supported(ty) => Ok(IsNull::Yes),
            (Self::Int(value), &Type::INT2) => i16::try_from(*value)?.to_sql(ty, out),
            (Self::Int(value), &Type::INT4) => i32::try_from(*value)?.to_sql(ty, out),
            (Self::Int(value), &Type::INT8) => value.to_sql(ty, out),
            (Self::Bool(value), &Type::BOOL) => value.to_sql(ty, out),
            (Self::Text(value), &Type::TEXT | &Type::VARCHAR) => value.to_sql(ty, out),
            (Self::Text(value), &Type::JSON | &Type::JSONB) => {
                if *ty == Type::JSONB {
                    out.extend_from_slice(&[JSONB_VERSION]);
                }
                out.extend_from_slice(value.as_bytes());
                Ok(IsNull::No)
            }
            (Self::Bytes(value), &Type::BYTEA) => value.to_sql(ty, out),
            _ => Err("incompatible PostgreSQL parameter type".into()),
        }
    }

    fn accepts(ty: &Type) -> bool { supported(ty) }

    tokio_postgres::types::to_sql_checked!();
}

struct NullProbe;

impl<'a> FromSql<'a> for NullProbe {
    fn from_sql(_: &Type, _: &'a [u8]) -> Result<Self, Box<dyn Error + Send + Sync>> { Ok(Self) }
    fn accepts(ty: &Type) -> bool { supported(ty) }
}

pub(super) enum Command {
    Open { environment: String, capacity: u32 },
    OpenLiteral { dsn: String, capacity: u32 },
    Rows { operation: Pg, id: u64, index: usize, column: String },
    Close,
    Acquire,
    Release,
    Begin,
    Commit,
    Rollback,
    Query { operation: Pg, sql: String, parameters: Vec<Parameter> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope { Request, Startup, Shutdown }

#[derive(Default)]
pub(super) struct Database(Mutex<Option<Arc<Pool>>>);

pub(super) struct Frame {
    scope: Scope,
    lease: Option<Lease>,
    rows: BTreeMap<u64, ResultRows>,
    next_rows: u64,
}

struct Session {
    client: Option<Client>,
    driver: JoinHandle<()>,
}

type ConnectionFuture<'a> = std::pin::Pin<Box<dyn Future<Output = PgResult<Session>> + Send + 'a>>;

impl Session {
    // Startup and replacement connections need the handshake state. Keep
    // that state out of the steady-state lease future and its request frame.
    #[inline(never)]
    fn connect<'a>(config: &'a Config, transport: &Transport) -> ConnectionFuture<'a> {
        let transport = transport.clone();
        Box::pin(async move {
            let (client, connection) = config.connect(transport).await.map_err(|_| Fault::PostgresConnection)?;
            let driver = tokio::spawn(async move { let _ = connection.await; });
            Ok(Self { client: Some(client), driver })
        })
    }

    fn client(&self) -> &Client { self.client.as_ref().expect("live PostgreSQL session") }

    async fn close(mut self, deadline: Instant) {
        drop(self.client.take());
        if tokio::time::timeout_at(deadline, &mut self.driver).await.is_err() {
            self.driver.abort();
            let _ = (&mut self.driver).await;
        }
    }

    async fn discard(mut self) {
        self.driver.abort();
        let _ = (&mut self.driver).await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Also covers a host future being dropped before it can join the driver.
        self.driver.abort();
    }
}

struct Pool {
    config: Config,
    transport: Transport,
    capacity: u32,
    permits: Arc<Semaphore>,
    sessions: Mutex<Vec<Session>>,
}

impl Pool {
    fn sessions(&self) -> std::sync::MutexGuard<'_, Vec<Session>> {
        self.sessions.lock().unwrap_or_else(|error| error.into_inner())
    }

    async fn acquire(self: &Arc<Self>, life: &RequestLife, end: Instant) -> PgResult<Lease> {
        if life.is_disconnected() { return Err(Fault::ServiceCancelled); }
        if Instant::now() >= end { return Err(Fault::ServiceTimeout); }
        let permit = match self.permits.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(TryAcquireError::Closed) => return Err(Fault::PostgresState),
            Err(TryAcquireError::NoPermits) => deadline(life, end, async {
                self.permits.clone().acquire_owned().await.map_err(|_| Fault::PostgresState)
            }).await?,
        };
        let previous = self.sessions().pop();
        let session = match previous {
            Some(session) if !session.client().is_closed() => session,
            previous => {
                // Retire and join the old task before entering the cancellable
                // connection handshake, which has no running driver to join.
                if let Some(session) = previous { session.discard().await; }
                deadline(life, end, Session::connect(&self.config, &self.transport)).await?
            }
        };
        Ok(Lease { pool: self.clone(), session: Some(session), _permit: permit, transaction: Transaction::Idle })
    }

    async fn close(&self, deadline: Instant) -> PgResult<()> {
        self.permits.close();
        let idle = std::mem::take(&mut *self.sessions());
        for connection in idle {
            connection.close(deadline).await;
        }
        // HTTP requests have drained by the time the lifespan reaches shutdown.
        if self.permits.available_permits() != self.capacity as usize {
            return Err(Fault::PostgresState);
        }
        Ok(())
    }
}

struct Lease {
    pool: Arc<Pool>,
    session: Option<Session>,
    _permit: OwnedSemaphorePermit,
    transaction: Transaction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transaction { Idle, Active, Failed }

impl Lease {
    async fn release(mut self, deadline: Instant) -> PgResult<()> {
        let Some(session) = self.session.take() else { return Ok(()) };
        let reset = async {
            if self.transaction != Transaction::Idle {
                session.client().batch_execute("ROLLBACK").await?;
            }
            // Wait for reset completion before publishing a clean idle session.
            session.client().batch_execute("DISCARD ALL").await
        };
        match tokio::time::timeout_at(deadline, reset).await {
            Ok(Ok(())) if !session.client().is_closed() && !self.pool.permits.is_closed() => {
                self.pool.sessions().push(session);
                Ok(())
            }
            result => {
                session.discard().await;
                match result {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(classify(&error)),
                    Err(_) => Err(Fault::ServiceTimeout),
                }
            }
        }
    }

    async fn retire(&mut self) {
        if let Some(session) = self.session.take() { session.discard().await; }
    }

    async fn execute(
        &mut self, command: Command, life: &RequestLife, deadline: Instant,
    ) -> PgResult<QueryOutcome> {
        let session = self.session.as_ref().ok_or(Fault::PostgresState)?;
        let client = session.client();
        let (operation, sql) = match command {
            Command::Begin if self.transaction == Transaction::Idle => (Pg::Begin, "BEGIN"),
            Command::Commit if self.transaction == Transaction::Active => (Pg::Commit, "COMMIT"),
            Command::Rollback if self.transaction != Transaction::Idle => (Pg::Rollback, "ROLLBACK"),
            Command::Query { operation, sql, parameters } if self.transaction != Transaction::Failed => {
                let pending = run_query(client, life, deadline, operation, &sql, &parameters);
                let result = wait(life, deadline, client, &self.pool.transport, pending).await;
                return self.settle(operation, result).await?;
            }
            _ => return Err(Fault::PostgresState),
        };
        let result = wait(life, deadline, client, &self.pool.transport, client.batch_execute(sql)).await;
        self.settle(operation, result).await?;
        self.transaction = if operation == Pg::Begin { Transaction::Active } else { Transaction::Idle };
        Ok(QueryOutcome::Value(Outcome::Unit))
    }

    async fn settle<T>(&mut self, operation: Pg, result: Wait<T>) -> PgResult<T> {
        let committing = operation == Pg::Commit;
        match result {
            Wait::Completed(Ok(value)) => Ok(value),
            Wait::Completed(Err(error)) => {
                let outcome = classify(&error);
                if committing && error.as_db_error().is_none() {
                    self.retire().await;
                    return Err(Fault::PostgresCommitUnknown);
                }
                if outcome == Fault::PostgresConnection {
                    self.retire().await;
                    return Err(outcome);
                }
                if self.transaction == Transaction::Active {
                    self.transaction = Transaction::Failed;
                }
                Err(outcome)
            }
            Wait::Interrupted { cause, terminal, submitted } => {
                if submitted { self.retire().await; }
                if committing {
                    // Cancellation is advisory. A known COMMIT reply remains
                    // authoritative, including a reply that arrives during drain.
                    return match terminal {
                        Some(Ok(value)) => Ok(value),
                        Some(Err(error)) if error.as_db_error().is_some() => Err(classify(&error)),
                        _ if submitted => Err(Fault::PostgresCommitUnknown),
                        _ => Err(cause),
                    };
                }
                Err(cause)
            }
        }
    }
}

enum QueryOutcome {
    Value(Outcome),
    Rows(ResultRows, bool),
}

async fn run_query(client: &Client, life: &RequestLife, deadline: Instant, operation: Pg,
    sql: &str, parameters: &[Parameter]) -> Result<PgResult<QueryOutcome>, tokio_postgres::Error>
{
    let statement = client.prepare(sql).await?;
    // A successful preparation must not submit SQL if the request finished
    // waiting in the same poll that delivered the preparation result.
    if life.is_disconnected() { return Ok(Err(Fault::ServiceCancelled)); }
    if Instant::now() >= deadline { return Ok(Err(Fault::ServiceTimeout)); }
    if statement.params().len() != parameters.len() { return Ok(Err(Fault::Value)); }
    let values: SmallVec<[&(dyn ToSql + Sync); 2]> =
        parameters.iter().map(|value| value as &(dyn ToSql + Sync)).collect();
    match operation {
        Pg::Execute | Pg::ExecuteSchema => {
            let count = client.execute(&statement, &values).await?;
            Ok(i64::try_from(count).map_err(|_| Fault::Overflow)
                .map(|count| QueryOutcome::Value(Outcome::Scalar(count as u64))))
        }
        Pg::FetchValueInt | Pg::FetchValueBool | Pg::FetchValueText => {
            let stream = client.query_raw(&statement, values.into_iter()).await?;
            tokio::pin!(stream);
            let first = stream.try_next().await?;
            if first.is_some() {
                while stream.try_next().await?.is_some() {}
            }
            Ok(fetch_value(operation, first.as_ref()).map(QueryOutcome::Value))
        }
        Pg::FetchRows | Pg::FetchRow => {
            let stream = client.query_raw(&statement, values.into_iter()).await?;
            tokio::pin!(stream);
            let mut rows = ResultRows::default();
            let mut bytes = 0;
            let mut failure = None;
            while let Some(row) = stream.try_next().await? {
                if failure.is_none() && (operation == Pg::FetchRows || rows.values.is_empty()) {
                    failure = rows.push(&row, &mut bytes).err();
                }
            }
            Ok(failure.map_or(Ok(QueryOutcome::Rows(rows, operation == Pg::FetchRow)), Err))
        }
        _ => {
            let row = client.query_one(&statement, &values).await?;
            Ok(scalar(operation, &row).map(QueryOutcome::Value))
        }
    }
}

#[derive(Default)]
struct ResultRows {
    columns: Vec<String>,
    values: Vec<Vec<Cell>>,
}

enum Cell {
    Int(i64),
    Text(String),
    Other,
}

fn copy_text(text: &str) -> PgResult<String> {
    let mut owned = String::new();
    owned.try_reserve_exact(text.len()).map_err(|_| Fault::Memory)?;
    owned.push_str(text);
    Ok(owned)
}

impl ResultRows {
    fn push(&mut self, row: &Row, bytes: &mut usize) -> PgResult<()> {
        // Driver rows retain their prepared statement. Keep only decoded
        // values after this operation, including when a lease is returned
        // before its result is consumed by the generated frame.
        if row.len() > 64 || self.values.len() == 1024 { return Err(Fault::Value); }
        if self.values.is_empty() {
            self.columns.try_reserve_exact(row.len()).map_err(|_| Fault::Memory)?;
            for column in row.columns() {
                self.columns.push(copy_text(column.name())?);
            }
        }
        let mut values = Vec::new();
        values.try_reserve_exact(row.len()).map_err(|_| Fault::Memory)?;
        let decode = |error| classify(&error);
        for (index, column) in row.columns().iter().enumerate() {
            let (number, text, payload) = match *column.type_() {
                Type::INT2 => (row.try_get::<_, Option<i16>>(index).map_err(decode)?.map(i64::from), None, 0),
                Type::INT4 => (row.try_get::<_, Option<i32>>(index).map_err(decode)?.map(i64::from), None, 0),
                Type::INT8 => (row.try_get::<_, Option<i64>>(index).map_err(decode)?, None, 0),
                Type::TEXT | Type::VARCHAR => {
                    let value = row.try_get::<_, Option<&str>>(index).map_err(decode)?;
                    (None, value, value.map_or(0, str::len))
                }
                Type::BYTEA => {
                    let value = row.try_get::<_, Option<&[u8]>>(index).map_err(decode)?;
                    (None, None, value.map_or(0, <[u8]>::len))
                }
                Type::BOOL => (None, None, 0),
                _ => return Err(Fault::Value),
            };
            let size = std::mem::size_of::<Cell>() + payload;
            if size > ServiceOperation::MAX_BYTES - *bytes { return Err(Fault::Value); }
            *bytes += size;
            values.push(match (number, text) {
                (Some(number), _) => Cell::Int(number),
                (_, Some(value)) => Cell::Text(copy_text(value)?),
                _ => Cell::Other,
            });
        }
        self.values.try_reserve(1).map_err(|_| Fault::Memory)?;
        self.values.push(values);
        Ok(())
    }

    fn get(&self, index: usize, column: &str) -> PgResult<&Cell> {
        let row = self.values.get(index).ok_or(Fault::Index)?;
        let mut matching = self.columns.iter().enumerate().filter(|(_, name)| *name == column);
        let (offset, _) = matching.next().ok_or(Fault::Key)?;
        if matching.next().is_some() { return Err(Fault::PostgresSql); }
        Ok(&row[offset])
    }
}

enum Wait<T> {
    Completed(Result<T, tokio_postgres::Error>),
    Interrupted { cause: Fault, terminal: Option<Result<T, tokio_postgres::Error>>, submitted: bool },
}

async fn wait<T: Send>(
    life: &RequestLife, deadline: Instant, client: &Client, transport: &Transport,
    query: impl Future<Output = Result<T, tokio_postgres::Error>> + Send,
) -> Wait<T> {
    tokio::pin!(query);
    let mut submitted = false;
    let cause = tokio::select! {
        biased;
        _ = life.disconnected() => Fault::ServiceCancelled,
        _ = sleep_until(deadline) => Fault::ServiceTimeout,
        result = async { submitted = true; query.as_mut().await } => return Wait::Completed(result),
    };
    let terminal = if submitted {
        cancel_and_drain(client, transport, query.as_mut()).await
    } else {
        None
    };
    Wait::Interrupted { cause, terminal, submitted }
}

#[cold]
#[inline(never)]
fn cancel_and_drain<'a, T: Send + 'a>(client: &'a Client, transport: &'a Transport,
    query: Pin<&'a mut (dyn Future<Output = Result<T, tokio_postgres::Error>> + Send)>,
) -> Pin<Box<dyn Future<Output = Option<Result<T, tokio_postgres::Error>>> + Send + 'a>> {
    Box::pin(async move {
        let cancel = client.cancel_token();
        let (_, outcome) = tokio::join!(
            timeout(CLEANUP_BUDGET, cancel.cancel_query(transport.clone())),
            timeout(CLEANUP_BUDGET, query),
        );
        outcome.ok()
    })
}

#[cold]
fn classify(error: &tokio_postgres::Error) -> Fault {
    match error.as_db_error() {
        Some(error) if error.code().code().starts_with("23") => Fault::PostgresConstraint,
        Some(_) => Fault::PostgresSql,
        None if error.is_closed() => Fault::PostgresConnection,
        None => Fault::PostgresSql,
    }
}

// PostgreSQL's binary JSON payload contains the original text. JSONB
// adds one version byte before the server's normalized text.
const JSONB_VERSION: u8 = 1;

struct JsonText<'a>(&'a str);

impl<'a> FromSql<'a> for JsonText<'a> {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let raw = if *ty == Type::JSONB {
            raw.strip_prefix(&[JSONB_VERSION]).ok_or("unsupported PostgreSQL JSONB encoding")?
        } else {
            raw
        };
        Ok(Self(std::str::from_utf8(raw)?))
    }

    fn accepts(ty: &Type) -> bool { matches!(*ty, Type::JSON | Type::JSONB) }
}

fn fetch_value(operation: Pg, row: Option<&Row>) -> PgResult<Outcome> {
    let Some(row) = row else { return Ok(Outcome::Unit); };
    if row.is_empty() { return Err(Fault::Value); }
    let ty = row.columns()[0].type_();
    let checked = |error: tokio_postgres::Error| classify(&error);
    Ok(match operation {
        Pg::FetchValueInt => {
            let value = match *ty {
                Type::INT2 => row.try_get::<_, Option<i16>>(0).map_err(checked)?.map(i64::from),
                Type::INT4 => row.try_get::<_, Option<i32>>(0).map_err(checked)?.map(i64::from),
                Type::INT8 => row.try_get::<_, Option<i64>>(0).map_err(checked)?,
                _ => return Err(Fault::Value),
            };
            Outcome::OptionalScalar(value.map(|value| value as u64))
        }
        Pg::FetchValueBool => Outcome::OptionalScalar(row.try_get::<_, Option<bool>>(0).map_err(checked)?.map(u64::from)),
        Pg::FetchValueText => {
            // asyncpg's default JSON and JSONB codecs expose serialized JSON as str.
            let text = match *ty {
                Type::JSON | Type::JSONB => row.try_get::<_, Option<JsonText<'_>>>(0).map_err(checked)?
                    .map(|JsonText(text)| text),
                _ => row.try_get::<_, Option<&str>>(0).map_err(checked)?,
            };
            match text {
                None => Outcome::Unit,
                Some(text) => owned_text(text)?,
            }
        }
        _ => return Err(Fault::Value),
    })
}

fn owned_text(text: &str) -> PgResult<Outcome> {
    if text.len() > ServiceOperation::MAX_BYTES { return Err(Fault::Value); }
    let mut owned = String::new();
    owned.try_reserve_exact(text.len()).map_err(|_| Fault::Memory)?;
    owned.push_str(text);
    Ok(Outcome::Text(owned))
}

fn owned_bytes(bytes: &[u8]) -> PgResult<Outcome> {
    if bytes.len() > ServiceOperation::MAX_BYTES { return Err(Fault::Value); }
    let mut owned = Vec::new();
    owned.try_reserve_exact(bytes.len()).map_err(|_| Fault::Memory)?;
    owned.extend_from_slice(bytes);
    Ok(Outcome::Bytes(owned))
}

fn scalar(operation: Pg, row: &Row) -> PgResult<Outcome> {
    if row.len() != 1 { return Err(Fault::Value); }
    let ty = row.columns()[0].type_();
    let checked = |error: tokio_postgres::Error| classify(&error);
    let value = match operation {
        Pg::FetchInt => {
            let number = match *ty {
                Type::INT2 => i64::from(row.try_get::<_, i16>(0).map_err(checked)?),
                Type::INT4 => i64::from(row.try_get::<_, i32>(0).map_err(checked)?),
                Type::INT8 => row.try_get::<_, i64>(0).map_err(checked)?,
                _ => return Err(Fault::Value),
            };
            Outcome::Scalar(number as u64)
        }
        Pg::FetchBool => Outcome::Scalar(u64::from(row.try_get::<_, bool>(0).map_err(checked)?)),
        Pg::FetchText => owned_text(row.try_get(0).map_err(checked)?)?,
        Pg::FetchBytes => owned_bytes(row.try_get(0).map_err(checked)?)?,
        Pg::FetchIsNull => Outcome::Scalar(u64::from(row.try_get::<_, Option<NullProbe>>(0).map_err(checked)?.is_none())),
        _ => return Err(Fault::Value),
    };
    Ok(value)
}

async fn deadline<T>(life: &RequestLife, end: Instant, work: impl Future<Output = PgResult<T>>) -> PgResult<T> {
    tokio::select! {
        biased;
        _ = life.disconnected() => Err(Fault::ServiceCancelled),
        _ = sleep_until(end) => Err(Fault::ServiceTimeout),
        value = work => value,
    }
}

impl Database {
    fn pool(&self) -> std::sync::MutexGuard<'_, Option<Arc<Pool>>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    async fn open(&self, environment: &str, capacity: u32, life: &RequestLife, end: Instant) -> PgResult<()> {
        if self.pool().is_some() { return Err(Fault::PostgresState); }
        let settings = std::env::var(environment).map_err(|_| Fault::PostgresConnection)?;
        let config = settings.parse().map_err(|_| Fault::PostgresConnection)?;
        self.open_config(config, capacity, life, end).await
    }

    async fn open_literal(&self, dsn: &str, capacity: u32, life: &RequestLife, end: Instant) -> PgResult<()> {
        let config: Config = dsn.parse().map_err(|_| Fault::PostgresConnection)?;
        if config.get_password().is_some() {
            return Err(Fault::PostgresConnection);
        }
        #[cfg(feature = "service-runtime-tls")]
        let config = {
            let mut config = config;
            if let Some(password) = std::env::var_os("PGPASSWORD") {
                config.password(password.as_encoded_bytes());
            }
            config
        };
        self.open_config(config, capacity, life, end).await
    }

    async fn open_config(&self, config: Config, capacity: u32, life: &RequestLife, end: Instant) -> PgResult<()> {
        if self.pool().is_some() { return Err(Fault::PostgresState); }
        // Require a declared transport policy. DB credentials and driver error
        // strings are never included in compilation output or diagnostics.
        let transport = transport(&config)?;
        let mut sessions = Vec::new();
        sessions.try_reserve_exact(capacity as usize).map_err(|_| Fault::Memory)?;
        sessions.push(deadline(life, end, Session::connect(&config, &transport)).await?);
        *self.pool() = Some(Arc::new(Pool {
            config, transport, capacity, sessions: Mutex::new(sessions), permits: Arc::new(Semaphore::new(capacity as usize)),
        }));
        Ok(())
    }

    pub(super) async fn close(&self, deadline: Instant) -> PgResult<()> {
        let pool = self.pool().take();
        if let Some(pool) = pool {
            pool.close(deadline.min(Instant::now() + CLEANUP_BUDGET)).await?;
        }
        Ok(())
    }
}

impl Frame {
    pub(super) fn new(scope: Scope) -> Self {
        Self { scope, lease: None, rows: BTreeMap::new(), next_rows: 1 }
    }

    pub(super) async fn finish(mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = lease.release(Instant::now() + CLEANUP_BUDGET).await;
        }
    }

    fn read_rows(&mut self, operation: Pg, id: u64, index: usize, column: &str) -> PgResult<Outcome> {
        if operation == Pg::DropRows {
            self.rows.remove(&id).ok_or(Fault::PostgresState)?;
            return Ok(Outcome::Unit);
        }
        let rows = self.rows.get(&id).ok_or(Fault::PostgresState)?;
        if operation == Pg::RowCount {
            return Ok(Outcome::Scalar(rows.values.len() as u64));
        }
        match (operation, rows.get(index, column)?) {
            (Pg::RowInt, Cell::Int(value)) => Ok(Outcome::Scalar(*value as u64)),
            (Pg::RowText, Cell::Text(value)) => Ok(Outcome::Text(copy_text(value)?)),
            _ => Err(Fault::Value),
        }
    }

    pub(super) async fn run(
        &mut self, database: &Database, life: &RequestLife, command: Command, budget: Duration,
    ) -> PgResult<Outcome> {
        let end = Instant::now() + budget;
        match command {
            Command::Open { environment, capacity } if self.scope == Scope::Startup => {
                database.open(&environment, capacity, life, end).await?;
            }
            Command::OpenLiteral { dsn, capacity } if self.scope == Scope::Startup => {
                database.open_literal(&dsn, capacity, life, end).await?;
            }
            Command::Rows { operation, id, index, column } => return self.read_rows(operation, id, index, &column),
            Command::Query { operation: Pg::ExecuteSchema, .. } if self.scope != Scope::Startup =>
                return Err(Fault::PostgresState),
            Command::Close if self.scope == Scope::Shutdown => database.close(end).await?,
            Command::Open { .. } | Command::OpenLiteral { .. } | Command::Close => return Err(Fault::PostgresState),
            Command::Acquire if self.lease.is_none() => {
                let pool = database.pool().clone().ok_or(Fault::PostgresState)?;
                self.lease = Some(pool.acquire(life, end).await?);
            }
            Command::Release => {
                let lease = self.lease.take().ok_or(Fault::PostgresState)?;
                lease.release(end.min(Instant::now() + CLEANUP_BUDGET)).await?;
            }
            command => {
                return match self.lease.as_mut().ok_or(Fault::PostgresState)?.execute(command, life, end).await? {
                    QueryOutcome::Value(value) => Ok(value),
                    QueryOutcome::Rows(rows, optional) => {
                        if optional && rows.values.is_empty() { return Ok(Outcome::Scalar(0)); }
                        if self.rows.len() == 16 || self.next_rows > i64::MAX as u64 { return Err(Fault::Value); }
                        let id = self.next_rows;
                        self.next_rows += 1;
                        self.rows.insert(id, rows);
                        Ok(Outcome::Scalar(id))
                    }
                };
            }
        }
        Ok(Outcome::Unit)
    }
}
