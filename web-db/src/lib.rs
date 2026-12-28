//! Native SQLite foundation, not a replacement Django or complete DB-API driver.
//!
//! SQLite is bundled and no Python interpreter/C API is used. Connections use
//! explicit transactions and autocommit otherwise. Result cursors own eagerly
//! buffered SQLite values, not borrowed statements. Language callbacks execute
//! only after all connection/cursor locks have been released.
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::{self, ThreadId};
use std::time::Duration;

use pyrustc_runtime::{
    Bytes, Callable, ErrorKind, GraphId, List, PyDisplay, PyEq, PyError, PyGraph, PyIdentity,
    PyResult, PyTransfer, PyTruth, Union2,
};
use rusqlite::{Connection, params_from_iter, types::Value};

/// Matches the compiler's sorted, right-nested `int | float | None | str | bytes`.
pub type SqlValue = Union2<i64, Union2<f64, Union2<(), Union2<String, Bytes>>>>;
pub type OptionalRow = Union2<(), List<SqlValue>>;

struct DatabaseCore {
    owner: ThreadId,
    connection: Mutex<Option<Connection>>,
}

#[derive(Clone)]
pub struct Database {
    core: Arc<DatabaseCore>,
}

struct CursorState {
    rows: Vec<Vec<Value>>,
    columns: Vec<String>,
    offset: usize,
    closed: bool,
}

/// Results are buffered eagerly. Streaming cursors are a later adapter gate.
#[derive(Clone)]
pub struct BufferedCursor {
    database: Database,
    state: Arc<Mutex<CursorState>>,
}

fn sqlite_error(error: rusqlite::Error) -> PyError {
    let kind = match &error {
        rusqlite::Error::SqliteFailure(failure, _) => match failure.code {
            rusqlite::ErrorCode::ConstraintViolation => ErrorKind::ValueError,
            rusqlite::ErrorCode::CannotOpen
            | rusqlite::ErrorCode::ReadOnly
            | rusqlite::ErrorCode::SystemIoFailure => ErrorKind::IOError,
            _ => ErrorKind::RuntimeError,
        },
        rusqlite::Error::InvalidParameterCount(_, _)
        | rusqlite::Error::InvalidParameterName(_)
        | rusqlite::Error::MultipleStatement => ErrorKind::ValueError,
        _ => ErrorKind::RuntimeError,
    };
    PyError::new(kind, format!("SQLite: {error}"))
}

fn try_lock<'a, T>(lock: &'a Mutex<T>, resource: &str) -> PyResult<MutexGuard<'a, T>> {
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => {
            PyError::runtime(format!("SQLite {resource} is already in use"))
        }
        TryLockError::Poisoned(_) => {
            PyError::runtime(format!("SQLite {resource} lock was poisoned"))
        }
    })
}

impl Database {
    fn check_thread(&self) -> PyResult<()> {
        if self.core.owner != thread::current().id() {
            return Err(PyError::runtime(
                "SQLite handle may only be used by the thread that created it",
            ));
        }
        Ok(())
    }

    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&Connection) -> PyResult<T>,
    ) -> PyResult<T> {
        self.check_thread()?;
        let guard = try_lock(&self.core.connection, "connection")?;
        let connection = guard
            .as_ref()
            .ok_or_else(|| PyError::runtime("SQLite connection is closed"))?;
        operation(connection)
    }
}

fn owned_parameters(parameters: List<SqlValue>) -> PyResult<Vec<Value>> {
    // Snapshot language storage before acquiring the SQLite connection lock.
    parameters
        .iter()
        .map(|value| {
            Ok(match value? {
                Union2::A(value) => Value::Integer(value),
                Union2::B(Union2::A(value)) => Value::Real(value),
                Union2::B(Union2::B(Union2::A(()))) => Value::Null,
                Union2::B(Union2::B(Union2::B(Union2::A(value)))) => Value::Text(value),
                Union2::B(Union2::B(Union2::B(Union2::B(value)))) => {
                    Value::Blob(value.as_bytes().to_vec())
                }
            })
        })
        .collect()
}

fn language_value(value: Value) -> PyResult<SqlValue> {
    Ok(match value {
        Value::Integer(value) => Union2::A(value),
        Value::Real(value) => Union2::B(Union2::A(pyrustc_runtime::fresh_float(value)?)),
        Value::Null => Union2::B(Union2::B(Union2::A(()))),
        Value::Text(value) => Union2::B(Union2::B(Union2::B(Union2::A(value)))),
        Value::Blob(value) => Union2::B(Union2::B(Union2::B(Union2::B(Bytes::from_vec(value))))),
    })
}

fn language_row(row: Vec<Value>) -> PyResult<List<SqlValue>> {
    row.into_iter()
        .map(language_value)
        .collect::<PyResult<Vec<_>>>()
        .map(List::from_vec)
}

pub fn database_open(path: String) -> PyResult<Database> {
    let connection = Connection::open(path).map_err(sqlite_error)?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "foreign_keys", true)
        .map_err(sqlite_error)?;
    Ok(Database {
        core: Arc::new(DatabaseCore {
            owner: thread::current().id(),
            connection: Mutex::new(Some(connection)),
        }),
    })
}

pub fn database_execute(
    database: Database,
    sql: String,
    parameters: List<SqlValue>,
) -> PyResult<i64> {
    let parameters = owned_parameters(parameters)?;
    database.with_connection(|connection| {
        let changed = connection
            .execute(&sql, params_from_iter(parameters))
            .map_err(sqlite_error)?;
        i64::try_from(changed).map_err(|_| PyError::overflow())
    })
}

pub fn database_query(
    database: Database,
    sql: String,
    parameters: List<SqlValue>,
) -> PyResult<BufferedCursor> {
    let parameters = owned_parameters(parameters)?;
    let (columns, rows) = database.with_connection(|connection| {
        let mut statement = connection.prepare(&sql).map_err(sqlite_error)?;
        if statement.column_count() == 0 {
            return Err(PyError::new(
                ErrorKind::ValueError,
                "SQLite query requires result columns; use execute for non-query statements",
            ));
        }
        let columns = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut reader = statement
            .query(params_from_iter(parameters))
            .map_err(sqlite_error)?;
        let mut rows = Vec::new();
        while let Some(row) = reader.next().map_err(sqlite_error)? {
            let mut values = Vec::with_capacity(columns.len());
            for index in 0..columns.len() {
                values.push(row.get::<_, Value>(index).map_err(sqlite_error)?);
            }
            rows.push(values);
        }
        Ok((columns, rows))
    })?;
    Ok(BufferedCursor {
        database,
        state: Arc::new(Mutex::new(CursorState {
            rows,
            columns,
            offset: 0,
            closed: false,
        })),
    })
}

pub fn database_begin(database: Database) -> PyResult<()> {
    database.with_connection(|connection| {
        connection
            .execute_batch("BEGIN DEFERRED")
            .map_err(sqlite_error)
    })
}

pub fn database_commit(database: Database) -> PyResult<()> {
    database.with_connection(|connection| {
        if connection.is_autocommit() {
            Ok(())
        } else {
            connection.execute_batch("COMMIT").map_err(sqlite_error)
        }
    })
}

pub fn database_rollback(database: Database) -> PyResult<()> {
    database.with_connection(|connection| {
        if connection.is_autocommit() {
            Ok(())
        } else {
            connection.execute_batch("ROLLBACK").map_err(sqlite_error)
        }
    })
}

pub fn database_in_transaction(database: Database) -> PyResult<bool> {
    database.with_connection(|connection| Ok(!connection.is_autocommit()))
}

fn quoted_name(name: &str) -> PyResult<String> {
    if name.is_empty() || name.contains('\0') {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "SQLite savepoint name must be nonempty and contain no NUL",
        ));
    }
    Ok(format!("\"{}\"", name.replace('"', "\"\"")))
}

fn savepoint_operation(database: Database, operation: &str, name: String) -> PyResult<()> {
    let quoted = quoted_name(&name)?;
    database.with_connection(|connection| {
        connection
            .execute_batch(&format!("{operation} {quoted}"))
            .map_err(sqlite_error)
    })
}

pub fn database_savepoint(database: Database, name: String) -> PyResult<()> {
    savepoint_operation(database, "SAVEPOINT", name)
}

pub fn database_rollback_to(database: Database, name: String) -> PyResult<()> {
    savepoint_operation(database, "ROLLBACK TO SAVEPOINT", name)
}

pub fn database_release(database: Database, name: String) -> PyResult<()> {
    savepoint_operation(database, "RELEASE SAVEPOINT", name)
}

pub fn database_lastrowid(database: Database) -> PyResult<i64> {
    database.with_connection(|connection| Ok(connection.last_insert_rowid()))
}

/// Idempotent close invalidates all aliases and cursors. SQLite rolls back an
/// uncommitted transaction on close. A failed SQLite close preserves the handle.
pub fn database_close(database: Database) -> PyResult<()> {
    database.check_thread()?;
    let mut guard = try_lock(&database.core.connection, "connection")?;
    if let Some(connection) = guard.take() {
        if let Err((connection, error)) = connection.close() {
            *guard = Some(connection);
            return Err(sqlite_error(error));
        }
    }
    Ok(())
}

impl BufferedCursor {
    fn with_state<T>(
        &self,
        operation: impl FnOnce(&mut CursorState) -> PyResult<T>,
    ) -> PyResult<T> {
        self.database.with_connection(|_| Ok(()))?;
        let mut guard = try_lock(&self.state, "cursor")?;
        if guard.closed {
            return Err(PyError::runtime("SQLite cursor is closed"));
        }
        operation(&mut guard)
    }
}

pub fn cursor_fetchone(cursor: BufferedCursor) -> PyResult<OptionalRow> {
    let row = cursor.with_state(|state| {
        let row = state.rows.get(state.offset).cloned();
        if row.is_some() {
            state.offset += 1;
        }
        Ok(row)
    })?;
    match row {
        Some(row) => language_row(row).map(Union2::B),
        None => Ok(Union2::A(())),
    }
}

pub fn cursor_fetchmany(cursor: BufferedCursor, size: i64) -> PyResult<List<List<SqlValue>>> {
    let size = usize::try_from(size).map_err(|_| {
        PyError::new(
            ErrorKind::ValueError,
            "SQLite fetch size must be nonnegative",
        )
    })?;
    let rows = cursor.with_state(|state| {
        let end = state.offset.saturating_add(size).min(state.rows.len());
        let rows = state.rows[state.offset..end].to_vec();
        state.offset = end;
        Ok(rows)
    })?;
    rows.into_iter()
        .map(language_row)
        .collect::<PyResult<Vec<_>>>()
        .map(List::from_vec)
}

pub fn cursor_fetchall(cursor: BufferedCursor) -> PyResult<List<List<SqlValue>>> {
    cursor_fetchmany(cursor, i64::MAX)
}

pub fn cursor_columns(cursor: BufferedCursor) -> PyResult<List<String>> {
    cursor.with_state(|state| Ok(List::from_vec(state.columns.clone())))
}

pub fn cursor_close(cursor: BufferedCursor) -> PyResult<()> {
    cursor.database.check_thread()?;
    let mut state = try_lock(&cursor.state, "cursor")?;
    state.closed = true;
    state.rows.clear();
    Ok(())
}

pub fn cursor_for_each(
    cursor: BufferedCursor,
    callback: Callable<(List<SqlValue>,), ()>,
) -> PyResult<i64> {
    let mut count = 0_i64;
    while let Union2::B(row) = cursor_fetchone(cursor.clone())? {
        callback.call((row,))?;
        count = count.checked_add(1).ok_or_else(PyError::overflow)?;
    }
    Ok(count)
}

macro_rules! handle_traits {
    ($ty:ty, $label:literal, $identity:expr) => {
        impl PyDisplay for $ty {
            fn py_repr(&self) -> PyResult<String> {
                Ok(concat!("<", $label, ">").into())
            }
        }
        impl PyTruth for $ty {
            fn truthy(&self) -> PyResult<bool> {
                Ok(true)
            }
        }
        impl PyEq for $ty {
            fn py_eq(&self, other: &Self) -> PyResult<bool> {
                Ok(($identity)(self, other))
            }
        }
        impl PyIdentity for $ty {
            fn py_is(&self, other: &Self) -> PyResult<bool> {
                Ok(($identity)(self, other))
            }
        }
        impl PyGraph for $ty {
            const MAY_REACH: bool = false;
            fn reaches(&self, _: GraphId) -> PyResult<bool> {
                Ok(false)
            }
        }
        impl PyTransfer for $ty {
            fn ensure_transferable(&self) -> PyResult<()> {
                Err(PyError::new(
                    ErrorKind::TypeError,
                    concat!($label, " cannot cross a native thread boundary"),
                ))
            }
        }
    };
}
handle_traits!(Database, "SQLite database", |a: &Database, b: &Database| {
    Arc::ptr_eq(&a.core, &b.core)
});
handle_traits!(
    BufferedCursor,
    "SQLite buffered cursor",
    |a: &BufferedCursor, b: &BufferedCursor| Arc::ptr_eq(&a.state, &b.state)
);
