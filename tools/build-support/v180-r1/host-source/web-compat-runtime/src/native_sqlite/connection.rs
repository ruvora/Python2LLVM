use super::*;
use num_traits::ToPrimitive;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Autocommit {
    Legacy,
    On,
    Off,
}

#[derive(Debug)]
pub(crate) struct ConnectionState {
    engine: Option<Rc<Connection>>,
    isolation: Option<String>,
    autocommit: Autocommit,
    detect_types: i64,
    row_factory: Value,
    text_factory: Value,
    callbacks: HashMap<(String, i32), Value>,
}

impl ConnectionState {
    pub(super) fn edges(&self) -> Vec<Value> {
        [self.row_factory.clone(), self.text_factory.clone()]
            .into_iter()
            .chain(self.callbacks.values().cloned())
            .collect()
    }
}

pub(super) fn state(data: &SqliteObject) -> &RefCell<ConnectionState> {
    match data {
        SqliteObject::Connection(connection) => connection,
        _ => unreachable!("validated SQLite Connection receiver"),
    }
}

pub(super) fn get(heap: &Heap, instance: ObjectHandle) -> RuntimeResult<Rc<SqliteObject>> {
    let data = payload(heap, instance)?;
    if matches!(*data, SqliteObject::Connection(_)) {
        Ok(data)
    } else {
        Err(RuntimeError::TypeError("expected SQLite Connection".into()))
    }
}

pub(super) fn engine(heap: &Heap, data: &SqliteObject) -> RuntimeResult<Rc<Connection>> {
    if let Some(engine) = state(data).borrow().engine.clone() {
        Ok(engine)
    } else {
        Err(error(
            heap,
            "sqlite3.ProgrammingError",
            "Cannot operate on a closed database.",
        )?)
    }
}

pub(super) fn text_factory(data: &SqliteObject) -> Value {
    state(data).borrow().text_factory.clone()
}

pub(super) fn row_factory(data: &SqliteObject) -> Value {
    state(data).borrow().row_factory.clone()
}

pub(super) fn detect_types(data: &SqliteObject) -> i64 {
    state(data).borrow().detect_types
}

pub(super) fn remember_callback(data: &SqliteObject, key: (String, i32), value: Value) {
    state(data).borrow_mut().callbacks.insert(key, value);
}

pub(super) fn discard_callback(data: &SqliteObject, key: &(String, i32)) {
    state(data).borrow_mut().callbacks.remove(key);
}

fn execute_batch(heap: &Heap, connection: &Connection, sql: &str) -> RuntimeResult<()> {
    callbacks::with_heap(heap, || connection.execute_batch(sql))
        .map_err(|err| sqlite_error(heap, err))
}

pub(super) fn begin_if_needed(
    heap: &Heap,
    data: &SqliteObject,
    engine: &Connection,
    dml: bool,
) -> RuntimeResult<()> {
    let state = state(data).borrow();
    let begin = if dml && state.autocommit == Autocommit::Legacy && engine.is_autocommit() {
        state
            .isolation
            .as_ref()
            .map(|level| format!("BEGIN {level}"))
    } else {
        None
    };
    drop(state);
    if let Some(begin) = begin {
        execute_batch(heap, engine, &begin)?;
    }
    Ok(())
}

fn connection_parameters() -> Vec<Parameter> {
    use ParameterKind::*;
    vec![
        Parameter::required("database", PositionalOrKeyword),
        Parameter::defaulted("timeout", PositionalOrKeyword, Value::Float(5.0)),
        Parameter::defaulted("detect_types", PositionalOrKeyword, Value::from(0i64)),
        Parameter::defaulted("isolation_level", PositionalOrKeyword, Value::from("")),
        Parameter::defaulted("check_same_thread", PositionalOrKeyword, Value::Bool(true)),
        Parameter::defaulted("factory", PositionalOrKeyword, Value::None),
        Parameter::defaulted(
            "cached_statements",
            PositionalOrKeyword,
            Value::from(128i64),
        ),
        Parameter::defaulted("uri", PositionalOrKeyword, Value::Bool(false)),
        Parameter::defaulted("autocommit", KeywordOnly, Value::from(-1i64)),
    ]
}

pub(super) fn connect(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let parameters = bind(call.clone(), connection_parameters())?;
    let factory = match parameters.get("factory").unwrap() {
        Value::None
            if !call.varkw.iter().any(|(name, _)| name == "factory") && call.varargs.len() < 6 =>
        {
            Value::Object(native_class(heap, "sqlite3.Connection")?)
        }
        value => value.clone(),
    };
    let arguments = call
        .varargs
        .into_iter()
        .map(Argument::Positional)
        .chain(
            call.varkw
                .into_iter()
                .map(|(name, value)| Argument::Keyword(name, value)),
        )
        .collect();
    heap.call_value(factory, CallArgs { arguments })?.get()
}

fn file_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    let path = if heap.native_unicode(value)?.is_none() && !matches!(value, Value::Bytes(_)) {
        invoke_special(heap, value, "__fspath__", &[])?
            .ok_or_else(|| {
                RuntimeError::TypeError("expected str, bytes or os.PathLike object".into())
            })?
            .get()?
    } else {
        value.clone()
    };
    if let Value::Bytes(data) = &path {
        return String::from_utf8(data.to_vec())
            .map_err(|_| RuntimeError::ValueError("database path is not UTF-8".into()));
    }
    values::text(heap, &path, "database")
}

fn isolation(heap: &Heap, value: &Value) -> RuntimeResult<Option<String>> {
    if matches!(value, Value::None) {
        return Ok(None);
    }
    let level = values::text(heap, value, "isolation_level")?.to_ascii_uppercase();
    if !matches!(level.as_str(), "" | "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE") {
        return Err(RuntimeError::ValueError(
            "isolation_level string must be '', 'DEFERRED', 'IMMEDIATE', or 'EXCLUSIVE'".into(),
        ));
    }
    Ok(Some(level))
}

fn autocommit_mode(value: &Value) -> RuntimeResult<Autocommit> {
    match value {
        Value::Bool(true) => Ok(Autocommit::On),
        Value::Bool(false) => Ok(Autocommit::Off),
        Value::Int(number) if number.to_i64() == Some(-1) => Ok(Autocommit::Legacy),
        _ => Err(RuntimeError::ValueError(
            "autocommit must be True, False, or sqlite3.LEGACY_TRANSACTION_CONTROL".into(),
        )),
    }
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    let parameters = bind(call, connection_parameters())?;
    let path = file_name(heap, parameters.get("database").unwrap())?;
    if path.contains('\0') {
        return Err(RuntimeError::ValueError("embedded null byte".into()));
    }
    let isolation = isolation(heap, parameters.get("isolation_level").unwrap())?;
    let autocommit = autocommit_mode(parameters.get("autocommit").unwrap())?;
    let _check_same_thread = truthy(heap, parameters.get("check_same_thread").unwrap())?;
    // Both thread-check settings use the enclosing heap's owner-thread invariant.
    let detect_types = values::integer(heap, parameters.get("detect_types").unwrap())?;
    let timeout = match parameters.get("timeout").unwrap() {
        Value::Float(value) => *value,
        value => heap
            .native_integer(value)?
            .and_then(|number| number.to_f64())
            .ok_or_else(|| RuntimeError::TypeError("timeout must be a real number".into()))?,
    };
    let milliseconds = (timeout * 1000.0).clamp(0.0, f64::from(i32::MAX)) as u64;
    let _cached_statements = values::integer(heap, parameters.get("cached_statements").unwrap())?;
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if truthy(heap, parameters.get("uri").unwrap())? {
        flags |= OpenFlags::SQLITE_OPEN_URI;
    }
    let connection =
        Connection::open_with_flags(path, flags).map_err(|err| sqlite_error(heap, err))?;
    connection
        .busy_timeout(Duration::from_millis(milliseconds))
        .map_err(|err| sqlite_error(heap, err))?;
    // rusqlite's bundled build enables this by default. CPython's default
    // connection leaves foreign-key enforcement to application PRAGMAs.
    execute_batch(heap, &connection, "PRAGMA foreign_keys = OFF")?;
    if autocommit == Autocommit::Off {
        execute_batch(heap, &connection, "BEGIN")?;
    }
    attach(
        heap,
        instance,
        SqliteObject::Connection(RefCell::new(ConnectionState {
            engine: Some(Rc::new(connection)),
            isolation,
            autocommit,
            detect_types,
            row_factory: Value::None,
            text_factory: Value::Object(heap.builtin_type(BuiltinType::Str)?),
            callbacks: HashMap::new(),
        })),
    )?;
    Ok(Value::None)
}

fn create_cursor(
    heap: &mut Heap,
    instance: ObjectHandle,
    factory: Option<Value>,
) -> RuntimeResult<Value> {
    let data = get(heap, instance)?;
    engine(heap, &data)?;
    let class = native_class(heap, "sqlite3.Cursor")?;
    let factory = factory.unwrap_or(Value::Object(class));
    let cursor = heap
        .call_value(factory, positional_call([Value::Object(instance)]))?
        .get()?;
    if !heap.is_subclass(heap.type_of(&cursor)?, class)? {
        return Err(RuntimeError::TypeError(
            "factory must return a cursor".into(),
        ));
    }
    Ok(cursor)
}

fn cursor(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![Parameter::defaulted(
            "factory",
            ParameterKind::PositionalOrKeyword,
            Value::Object(native_class(heap, "sqlite3.Cursor")?),
        )],
    )?;
    create_cursor(heap, receiver(heap, env)?, call.get("factory").cloned())
}

fn dispatch_cursor(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
) -> RuntimeResult<Value> {
    let cursor = create_cursor(heap, receiver(heap, env)?, None)?;
    let method = heap.get_attribute(cursor, name)?.get()?;
    let arguments = call
        .varargs
        .into_iter()
        .map(Argument::Positional)
        .chain(
            call.varkw
                .into_iter()
                .map(|(name, value)| Argument::Keyword(name, value)),
        )
        .collect();
    heap.call_value(method, CallArgs { arguments })?.get()
}

fn execute(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    dispatch_cursor(heap, env, call, "execute")
}

fn executemany(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    dispatch_cursor(heap, env, call, "executemany")
}

fn executescript(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    dispatch_cursor(heap, env, call, "executescript")
}

pub(super) fn script(
    heap: &Heap,
    data: &SqliteObject,
    engine: &Connection,
    sql: &str,
) -> RuntimeResult<()> {
    if state(data).borrow().autocommit == Autocommit::Legacy && !engine.is_autocommit() {
        execute_batch(heap, engine, "COMMIT")?;
    }
    execute_batch(heap, engine, sql)
}

fn close(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let data = get(heap, receiver(heap, env)?)?;
    let engine = state(&data).borrow().engine.clone();
    if let Some(engine) = engine {
        if !engine.is_autocommit() {
            execute_batch(heap, &engine, "ROLLBACK")?;
        }
        let mut inner = state(&data).borrow_mut();
        inner.engine.take();
        inner.callbacks.clear();
    }
    Ok(Value::None)
}

fn end_transaction(heap: &Heap, env: Option<ObjectHandle>, sql: &str) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    let engine = engine(heap, &data)?;
    let mode = state(&data).borrow().autocommit;
    if mode != Autocommit::On && !engine.is_autocommit() {
        execute_batch(heap, &engine, sql)?;
        if mode == Autocommit::Off {
            execute_batch(heap, &engine, "BEGIN")?;
        }
    }
    Ok(Value::None)
}

fn commit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    end_transaction(heap, env, "COMMIT")
}

fn rollback(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    end_transaction(heap, env, "ROLLBACK")
}

fn enter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let instance = receiver(heap, env)?;
    engine(heap, get(heap, instance)?.as_ref())?;
    Ok(Value::Object(instance))
}

fn exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    use ParameterKind::PositionalOnly;
    let call = bind(
        call,
        ["exc_type", "exc_value", "traceback"]
            .into_iter()
            .map(|name| Parameter::required(name, PositionalOnly))
            .collect(),
    )?;
    if matches!(call.get("exc_type"), Some(Value::None)) {
        if let Err(commit_error) = end_transaction(heap, env, "COMMIT") {
            if let Err(rollback_error) = end_transaction(heap, env, "ROLLBACK") {
                return Err(rollback_error);
            }
            return Err(commit_error);
        }
    } else {
        end_transaction(heap, env, "ROLLBACK")?;
    }
    Ok(Value::Bool(false))
}

fn get_isolation(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(state(&data)
        .borrow()
        .isolation
        .as_ref()
        .map_or(Value::None, |value| Value::from(value.as_str())))
}

fn set_isolation(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let level = isolation(heap, assigned(&call, "isolation_level")?)?;
    let data = get(heap, receiver(heap, env)?)?;
    engine(heap, &data)?;
    state(&data).borrow_mut().isolation = level.clone();
    if level.is_none() {
        end_transaction(heap, env, "COMMIT")?;
    }
    Ok(Value::None)
}

fn get_autocommit(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    engine(heap, &data)?;
    let mode = state(&data).borrow().autocommit;
    Ok(match mode {
        Autocommit::Legacy => Value::from(-1i64),
        Autocommit::On => Value::Bool(true),
        Autocommit::Off => Value::Bool(false),
    })
}

fn set_autocommit(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let mode = autocommit_mode(assigned(&call, "autocommit")?)?;
    let data = get(heap, receiver(heap, env)?)?;
    let engine = engine(heap, &data)?;
    match (mode, engine.is_autocommit()) {
        (Autocommit::On, false) => execute_batch(heap, &engine, "COMMIT")?,
        (Autocommit::Off, true) => execute_batch(heap, &engine, "BEGIN")?,
        _ => (),
    }
    state(&data).borrow_mut().autocommit = mode;
    Ok(Value::None)
}

fn in_transaction(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(Value::Bool(!engine(heap, &data)?.is_autocommit()))
}

fn total_changes(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(Value::Int(engine(heap, &data)?.total_changes().into()))
}

pub(super) fn assigned<'a>(call: &'a BoundCall, name: &str) -> RuntimeResult<&'a Value> {
    call.varargs
        .first()
        .ok_or_else(|| RuntimeError::TypeError(format!("cannot delete {name}")))
}

fn get_row_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(row_factory(get(heap, receiver(heap, env)?)?.as_ref()))
}

fn set_row_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    state(get(heap, receiver(heap, env)?)?.as_ref())
        .borrow_mut()
        .row_factory = assigned(&call, "row_factory")?.clone();
    Ok(Value::None)
}

fn get_text_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(text_factory(get(heap, receiver(heap, env)?)?.as_ref()))
}

fn set_text_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    state(get(heap, receiver(heap, env)?)?.as_ref())
        .borrow_mut()
        .text_factory = assigned(&call, "text_factory")?.clone();
    Ok(Value::None)
}

fn get_limit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![Parameter::required(
            "category",
            ParameterKind::PositionalOnly,
        )],
    )?;
    let category = i32::try_from(values::integer(heap, call.get("category").unwrap())?)
        .map_err(|_| RuntimeError::OverflowError("SQLite limit category out of range".into()))?;
    let data = get(heap, receiver(heap, env)?)?;
    let engine = engine(heap, &data)?;
    // The open Rc<Connection> owns the SQLite pointer; -1 leaves its limit untouched.
    let result = unsafe { ffi::sqlite3_limit(engine.handle(), category, -1) };
    if result < 0 {
        Err(error(
            heap,
            "sqlite3.ProgrammingError",
            "unsupported limit category",
        )?)
    } else {
        Ok(Value::from(i64::from(result)))
    }
}

pub(super) fn install(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    for (name, code) in [
        ("__init__", initialize as NativeCode),
        ("cursor", cursor),
        ("execute", execute),
        ("executemany", executemany),
        ("executescript", executescript),
        ("close", close),
        ("commit", commit),
        ("rollback", rollback),
        ("__enter__", enter),
        ("__exit__", exit),
        ("getlimit", get_limit),
        ("create_function", callbacks::create_function),
        ("create_aggregate", callbacks::create_aggregate),
    ] {
        let descriptor = if name == "__init__" {
            heap.slot_wrapper_descriptor(class, name, None, code)?
        } else {
            heap.method_descriptor(class, name, None, code)?
        };
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    for (name, getter, setter) in [
        (
            "isolation_level",
            get_isolation as NativeCode,
            Some(set_isolation as NativeCode),
        ),
        ("autocommit", get_autocommit, Some(set_autocommit)),
        ("in_transaction", in_transaction, None),
        ("total_changes", total_changes, None),
        ("row_factory", get_row_factory, Some(set_row_factory)),
        ("text_factory", get_text_factory, Some(set_text_factory)),
    ] {
        let descriptor = heap.getset_descriptor(class, name, None, Some(getter), setter)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}
