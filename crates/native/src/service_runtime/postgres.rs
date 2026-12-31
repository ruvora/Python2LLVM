//! PostgreSQL sessions and leases on the service's Tokio reactor.
use crate::hir::{Fault, PostgresOperation as Pg, ServiceOperation};
use bytes::BytesMut;
use pyrustc_web_runtime::RequestLife;
use std::{
    error::Error, future::Future, sync::{Arc, Mutex}, time::Duration,
};
use tokio::{sync::{OwnedSemaphorePermit, Semaphore}, task::JoinHandle, time::{Instant, timeout, sleep_until}};
use tokio_postgres::{
    Client, Config, NoTls, Row,
    config::SslMode,
    types::{FromSql, IsNull, ToSql, Type},
};

use super::operation::Outcome;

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
    matches!(*ty, Type::INT2 | Type::INT4 | Type::INT8 | Type::BOOL | Type::TEXT | Type::VARCHAR | Type::BYTEA)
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
}

struct Session {
    client: Option<Client>,
    driver: JoinHandle<()>,
}

impl Session {
    async fn connect(config: &Config) -> PgResult<Self> {
        let (client, connection) = config.connect(NoTls).await.map_err(|_| Fault::PostgresConnection)?;
        let driver = tokio::spawn(async move { let _ = connection.await; });
        Ok(Self { client: Some(client), driver })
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
    capacity: u32,
    permits: Arc<Semaphore>,
    sessions: Mutex<Vec<Session>>,
}

impl Pool {
    fn sessions(&self) -> std::sync::MutexGuard<'_, Vec<Session>> {
        self.sessions.lock().unwrap_or_else(|error| error.into_inner())
    }

    async fn acquire(self: &Arc<Self>, life: &RequestLife, end: Instant) -> PgResult<Lease> {
        let permit = deadline(life, end, async {
            self.permits.clone().acquire_owned().await.map_err(|_| Fault::PostgresState)
        }).await?;
        let previous = self.sessions().pop();
        let session = match previous {
            Some(session) if !session.client().is_closed() => session,
            previous => {
                // Retire and join the old task before entering the cancellable
                // connection handshake, which has no running driver to join.
                if let Some(session) = previous { session.discard().await; }
                deadline(life, end, Session::connect(&self.config)).await?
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

    async fn execute(&mut self, command: Command, life: &RequestLife, deadline: Instant) -> PgResult<Outcome> {
        let session = self.session.as_ref().ok_or(Fault::PostgresState)?;
        let client = session.client();
        let (operation, sql) = match command {
            Command::Begin if self.transaction == Transaction::Idle => (Pg::Begin, "BEGIN"),
            Command::Commit if self.transaction == Transaction::Active => (Pg::Commit, "COMMIT"),
            Command::Rollback if self.transaction != Transaction::Idle => (Pg::Rollback, "ROLLBACK"),
            Command::Query { operation, sql, parameters } if self.transaction != Transaction::Failed => {
                // Preparation is a separate wait. If it is interrupted the actual
                // statement is never submitted by this operation.
                let prepared = wait(life, deadline, client, client.prepare(&sql)).await;
                let statement = self.settle(Pg::Execute, prepared).await?;
                let client = self.session.as_ref().ok_or(Fault::PostgresState)?.client();
                let values: Vec<&(dyn ToSql + Sync)> = parameters.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
                if statement.params().len() != values.len() { return Err(Fault::Value); }
                let completed = if operation == Pg::Execute {
                    let result = wait(life, deadline, client, client.execute(&statement, &values)).await;
                    self.settle(operation, result).await
                        .and_then(|count| i64::try_from(count).map_err(|_| Fault::Overflow))
                        .map(|count| Outcome::Scalar(count as u64))
                } else {
                    let result = wait(life, deadline, client, client.query_one(&statement, &values)).await;
                    self.settle(operation, result).await.and_then(|row| scalar(operation, &row))
                };
                return completed;
            }
            _ => return Err(Fault::PostgresState),
        };
        let result = wait(life, deadline, client, client.batch_execute(sql)).await;
        self.settle(operation, result).await?;
        self.transaction = if operation == Pg::Begin { Transaction::Active } else { Transaction::Idle };
        Ok(Outcome::Unit)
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

enum Wait<T> {
    Completed(Result<T, tokio_postgres::Error>),
    Interrupted { cause: Fault, terminal: Option<Result<T, tokio_postgres::Error>>, submitted: bool },
}

async fn wait<T>(
    life: &RequestLife, deadline: Instant, client: &Client,
    query: impl Future<Output = Result<T, tokio_postgres::Error>>,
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
        let cancel = client.cancel_token();
        let (_, outcome) = tokio::join!(
            timeout(CLEANUP_BUDGET, cancel.cancel_query(NoTls)),
            timeout(CLEANUP_BUDGET, query),
        );
        outcome.ok()
    } else {
        None
    };
    Wait::Interrupted { cause, terminal, submitted }
}

fn classify(error: &tokio_postgres::Error) -> Fault {
    match error.as_db_error() {
        Some(error) if error.code().code().starts_with("23") => Fault::PostgresConstraint,
        Some(_) => Fault::PostgresSql,
        None if error.is_closed() => Fault::PostgresConnection,
        None => Fault::PostgresSql,
    }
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
        Pg::FetchText => {
            let text: &str = row.try_get(0).map_err(checked)?;
            if text.len() > ServiceOperation::MAX_BYTES { return Err(Fault::Value); }
            let mut owned = String::new();
            owned.try_reserve_exact(text.len()).map_err(|_| Fault::Memory)?;
            owned.push_str(text);
            Outcome::Text(owned)
        }
        Pg::FetchBytes => {
            let bytes: &[u8] = row.try_get(0).map_err(checked)?;
            if bytes.len() > ServiceOperation::MAX_BYTES { return Err(Fault::Value); }
            let mut owned = Vec::new();
            owned.try_reserve_exact(bytes.len()).map_err(|_| Fault::Memory)?;
            owned.extend_from_slice(bytes);
            Outcome::Bytes(owned)
        }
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
        let config: Config = settings.parse().map_err(|_| Fault::PostgresConnection)?;
        // Require a declared transport policy. DB credentials and driver error
        // strings are never included in compilation output or diagnostics.
        if config.get_ssl_mode() != SslMode::Disable || config.get_hosts().len() + config.get_hostaddrs().len() != 1 {
            return Err(Fault::PostgresConnection);
        }
        let mut sessions = Vec::new();
        sessions.try_reserve_exact(capacity as usize).map_err(|_| Fault::Memory)?;
        sessions.push(deadline(life, end, Session::connect(&config)).await?);
        *self.pool() = Some(Arc::new(Pool {
            config, capacity, sessions: Mutex::new(sessions), permits: Arc::new(Semaphore::new(capacity as usize)),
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
        Self { scope, lease: None }
    }

    pub(super) async fn finish(mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = lease.release(Instant::now() + CLEANUP_BUDGET).await;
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
            Command::Close if self.scope == Scope::Shutdown => database.close(end).await?,
            Command::Open { .. } | Command::Close => return Err(Fault::PostgresState),
            Command::Acquire if self.lease.is_none() => {
                let pool = database.pool().clone().ok_or(Fault::PostgresState)?;
                self.lease = Some(pool.acquire(life, end).await?);
            }
            Command::Release => {
                let lease = self.lease.take().ok_or(Fault::PostgresState)?;
                lease.release(end.min(Instant::now() + CLEANUP_BUDGET)).await?;
            }
            command => {
                return self.lease.as_mut().ok_or(Fault::PostgresState)?.execute(command, life, end).await;
            }
        }
        Ok(Outcome::Unit)
    }
}
