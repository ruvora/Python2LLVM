//! Native DB-API extension used by the original Python sqlite3 package.
use crate::*;
use rusqlite::ffi;
use std::cell::RefCell;
use std::rc::Rc;

mod callbacks;
mod connection;
mod cursor;
mod values;

use connection::ConnectionState;
use cursor::{CursorState, RowState};

const MODULE: &str = "_sqlite3";
const PARSE_DECLTYPES: i64 = 1;
const PARSE_COLNAMES: i64 = 2;

#[derive(Debug)]
pub(crate) enum SqliteObject {
    Connection(RefCell<ConnectionState>),
    Cursor(RefCell<CursorState>),
    Row(RowState),
}

impl SqliteObject {
    pub(crate) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Connection(state) => state.borrow().edges(),
            Self::Cursor(state) => state.borrow().edges(),
            Self::Row(state) => vec![Value::Object(state.values)],
        }
    }
}

fn payload(heap: &Heap, instance: ObjectHandle) -> RuntimeResult<Rc<SqliteObject>> {
    match heap.native_instance_payload(instance)? {
        Some(NativeInstancePayload::Sqlite(data)) => Ok(data),
        _ => Err(error(
            heap,
            "sqlite3.ProgrammingError",
            "Base SQLite object __init__ not called.",
        )?),
    }
}

fn attach(heap: &Heap, instance: ObjectHandle, data: SqliteObject) -> RuntimeResult<()> {
    heap.set_native_instance_payload(instance, NativeInstancePayload::Sqlite(Rc::new(data)))
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("invalid SQLite receiver".into()))
}

fn native_class(heap: &Heap, key: &'static str) -> RuntimeResult<ObjectHandle> {
    heap.cached_native_class(key)?
        .ok_or_else(|| RuntimeError::RuntimeError(format!("uninitialized native class {key}")))
}

fn error(
    heap: &Heap,
    class: &'static str,
    message: impl Into<String>,
) -> RuntimeResult<RuntimeError> {
    let instance = heap.exception_of(
        native_class(heap, class)?,
        vec![Value::from(message.into())],
        None,
    )?;
    heap.raise(instance)
}

fn sqlite_error(heap: &Heap, err: rusqlite::Error) -> RuntimeError {
    use rusqlite::{Error, ErrorCode};
    let (class, message) = match &err {
        Error::SqliteFailure(code, message) => {
            let class = match code.code {
                ErrorCode::ConstraintViolation => "sqlite3.IntegrityError",
                ErrorCode::TypeMismatch => "sqlite3.IntegrityError",
                ErrorCode::TooBig => "sqlite3.DataError",
                ErrorCode::InternalMalfunction | ErrorCode::NotFound => "sqlite3.InternalError",
                ErrorCode::ApiMisuse | ErrorCode::ParameterOutOfRange => "sqlite3.ProgrammingError",
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => "sqlite3.DatabaseError",
                _ => "sqlite3.OperationalError",
            };
            let message = message
                .clone()
                .unwrap_or_else(|| ffi::code_to_str(code.extended_code.get()).to_string());
            (class, message)
        }
        Error::MultipleStatement => (
            "sqlite3.ProgrammingError",
            "You can only execute one statement at a time.".into(),
        ),
        Error::InvalidParameterName(_) | Error::InvalidParameterCount(_, _) => {
            ("sqlite3.ProgrammingError", err.to_string())
        }
        _ => ("sqlite3.OperationalError", err.to_string()),
    };
    let raised = (|| {
        let exception =
            heap.exception_of(native_class(heap, class)?, vec![Value::from(message)], None)?;
        if let Error::SqliteFailure(code, _) = err {
            heap.set_attr(
                exception,
                "sqlite_errorcode",
                Value::from(i64::from(code.extended_code.get())),
            )?;
            if let Some(name) = error_name(code.extended_code.get()) {
                heap.set_attr(exception, "sqlite_errorname", Value::from(name))?;
            }
        }
        heap.raise(exception)
    })();
    raised.unwrap_or_else(|error| error)
}

fn error_name(code: i32) -> Option<&'static str> {
    let name = match code {
        ffi::SQLITE_ERROR => "SQLITE_ERROR",
        ffi::SQLITE_BUSY => "SQLITE_BUSY",
        ffi::SQLITE_LOCKED => "SQLITE_LOCKED",
        ffi::SQLITE_READONLY => "SQLITE_READONLY",
        ffi::SQLITE_INTERRUPT => "SQLITE_INTERRUPT",
        ffi::SQLITE_FULL => "SQLITE_FULL",
        ffi::SQLITE_CANTOPEN => "SQLITE_CANTOPEN",
        ffi::SQLITE_CORRUPT => "SQLITE_CORRUPT",
        ffi::SQLITE_NOTADB => "SQLITE_NOTADB",
        ffi::SQLITE_CONSTRAINT => "SQLITE_CONSTRAINT",
        ffi::SQLITE_CONSTRAINT_CHECK => "SQLITE_CONSTRAINT_CHECK",
        ffi::SQLITE_CONSTRAINT_FOREIGNKEY => "SQLITE_CONSTRAINT_FOREIGNKEY",
        ffi::SQLITE_CONSTRAINT_NOTNULL => "SQLITE_CONSTRAINT_NOTNULL",
        ffi::SQLITE_CONSTRAINT_PRIMARYKEY => "SQLITE_CONSTRAINT_PRIMARYKEY",
        ffi::SQLITE_CONSTRAINT_UNIQUE => "SQLITE_CONSTRAINT_UNIQUE",
        ffi::SQLITE_CONSTRAINT_TRIGGER => "SQLITE_CONSTRAINT_TRIGGER",
        _ => return None,
    };
    Some(name)
}

fn bind(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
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
    Ok(Signature {
        parameters,
        ..Default::default()
    }
    .bind(&CallArgs { arguments })?)
}

fn positional_call(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}

fn export_function(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<()> {
    let function = heap.builtin_function(NativeFunction {
        code,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: MODULE.into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, Value::Object(module))?;
    heap.set_attr(module, name, Value::Object(function))
}

fn make_class(
    heap: &Heap,
    module: ObjectHandle,
    key: &'static str,
    base: ObjectHandle,
) -> RuntimeResult<ObjectHandle> {
    let name = key
        .strip_prefix("sqlite3.")
        .expect("SQLite class qualified name");
    let class = if let Some(class) = heap.cached_native_class(key)? {
        class
    } else {
        let class = heap.type_object(TypeMetadata {
            name: name.into(),
            module: "sqlite3".into(),
            bases: vec![base],
        })?;
        heap.cache_native_class(key, class)?;
        class
    };
    heap.set_attr(module, name, Value::Object(class))?;
    Ok(class)
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("missing native SQLite module".into()))?;
    let object = heap.builtin_type(BuiltinType::Object)?;
    let exception = heap.builtin_type(BuiltinType::Exception)?;
    let error_class = make_class(heap, module, "sqlite3.Error", exception)?;
    let database_error = make_class(heap, module, "sqlite3.DatabaseError", error_class)?;
    make_class(heap, module, "sqlite3.Warning", exception)?;
    make_class(heap, module, "sqlite3.InterfaceError", error_class)?;
    for name in [
        "sqlite3.DataError",
        "sqlite3.OperationalError",
        "sqlite3.IntegrityError",
        "sqlite3.InternalError",
        "sqlite3.ProgrammingError",
        "sqlite3.NotSupportedError",
    ] {
        make_class(heap, module, name, database_error)?;
    }
    let connection_class = make_class(heap, module, "sqlite3.Connection", object)?;
    let cursor_class = make_class(heap, module, "sqlite3.Cursor", object)?;
    let row_class = make_class(heap, module, "sqlite3.Row", object)?;
    let protocol = make_class(heap, module, "sqlite3.PrepareProtocol", object)?;
    for class in [connection_class, cursor_class, row_class, protocol] {
        let mut layout = heap.type_slot_layout(class)?;
        layout.dictionary = false;
        layout.weakrefs = class == cursor_class;
        layout.solid_base = Some(class);
        heap.store_type_slot_layout(class, layout)?;
    }
    connection::install(heap, connection_class)?;
    cursor::install(heap, cursor_class, row_class)?;
    for name in ["adapters", "converters"] {
        heap.set_attr(module, name, Value::Object(heap.dict()?))?;
    }
    for (name, code) in [
        ("connect", connection::connect as NativeCode),
        ("register_adapter", values::register_adapter),
        ("register_converter", values::register_converter),
        ("adapt", values::adapt_function),
        ("complete_statement", complete_statement),
    ] {
        export_function(heap, module, name, code)?;
    }
    heap.set_attr(module, "sqlite_version", Value::from(rusqlite::version()))?;
    // sqlite3_threadsafe takes no pointers and reports the bundled build flag.
    let threadsafety = match unsafe { ffi::sqlite3_threadsafe() } {
        0 => 0,
        2 => 1,
        _ => 3,
    };
    for (name, number) in [
        ("threadsafety", threadsafety),
        ("PARSE_DECLTYPES", PARSE_DECLTYPES),
        ("PARSE_COLNAMES", PARSE_COLNAMES),
        ("LEGACY_TRANSACTION_CONTROL", -1),
        (
            "SQLITE_LIMIT_VARIABLE_NUMBER",
            i64::from(ffi::SQLITE_LIMIT_VARIABLE_NUMBER),
        ),
        (
            "SQLITE_LIMIT_SQL_LENGTH",
            i64::from(ffi::SQLITE_LIMIT_SQL_LENGTH),
        ),
        ("SQLITE_LIMIT_LENGTH", i64::from(ffi::SQLITE_LIMIT_LENGTH)),
    ] {
        heap.set_attr(module, name, Value::from(number))?;
    }
    Ok(Value::None)
}

fn complete_statement(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![Parameter::required(
            "statement",
            ParameterKind::PositionalOnly,
        )],
    )?;
    let source = values::text(heap, call.get("statement").unwrap(), "statement")?;
    let source = std::ffi::CString::new(source.as_bytes())
        .map_err(|_| RuntimeError::ValueError("embedded null character".into()))?;
    // SQLite reads the NUL-terminated buffer only during this call.
    Ok(Value::from(unsafe {
        ffi::sqlite3_complete(source.as_ptr()) != 0
    }))
}

pub(crate) fn definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}
