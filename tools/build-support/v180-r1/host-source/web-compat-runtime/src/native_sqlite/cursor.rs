use super::*;
use crate::iterators::iter_value;
use rusqlite::{Connection, Statement};
use std::collections::VecDeque;

#[derive(Debug)]
pub(crate) struct CursorState {
    connection: ObjectHandle,
    closed: bool,
    busy: bool,
    row_factory: Value,
    arraysize: usize,
    rowcount: i64,
    lastrowid: Option<i64>,
    result: Option<ResultSet>,
}

#[derive(Debug)]
struct Column {
    name: String,
    converter: Option<Value>,
}

#[derive(Debug)]
struct ResultSet {
    columns: Vec<Column>,
    description: ObjectHandle,
    rows: VecDeque<Vec<values::Cell>>,
}

#[derive(Debug)]
pub(crate) struct RowState {
    pub(super) values: ObjectHandle,
    names: Vec<String>,
}

impl CursorState {
    pub(super) fn edges(&self) -> Vec<Value> {
        let mut edges = vec![Value::Object(self.connection), self.row_factory.clone()];
        if let Some(result) = &self.result {
            edges.push(Value::Object(result.description));
            edges.extend(
                result
                    .columns
                    .iter()
                    .filter_map(|column| column.converter.clone()),
            );
        }
        edges
    }
}

fn state(data: &SqliteObject) -> &RefCell<CursorState> {
    match data {
        SqliteObject::Cursor(cursor) => cursor,
        _ => unreachable!("validated SQLite Cursor receiver"),
    }
}

fn get(heap: &Heap, cursor: ObjectHandle) -> RuntimeResult<Rc<SqliteObject>> {
    let data = payload(heap, cursor)?;
    if matches!(*data, SqliteObject::Cursor(_)) {
        Ok(data)
    } else {
        Err(RuntimeError::TypeError("expected SQLite Cursor".into()))
    }
}

struct Use<'a>(&'a RefCell<CursorState>);

impl<'a> Use<'a> {
    fn begin(heap: &Heap, data: &'a SqliteObject) -> RuntimeResult<Self> {
        let state = state(data);
        let (closed, busy) = {
            let s = state.borrow();
            (s.closed, s.busy)
        };
        if closed {
            return Err(error(
                heap,
                "sqlite3.ProgrammingError",
                "Cannot operate on a closed cursor.",
            )?);
        }
        if busy {
            return Err(error(
                heap,
                "sqlite3.ProgrammingError",
                "Recursive use of cursors not allowed.",
            )?);
        }
        state.borrow_mut().busy = true;
        Ok(Self(state))
    }
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().busy = false;
    }
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    let call = bind(
        call,
        vec![Parameter::required(
            "connection",
            ParameterKind::PositionalOrKeyword,
        )],
    )?;
    let connection =
        call.get("connection").unwrap().object().ok_or_else(|| {
            RuntimeError::TypeError("connection must be sqlite3.Connection".into())
        })?;
    let data = connection::get(heap, connection)?;
    connection::engine(heap, &data)?;
    attach(
        heap,
        instance,
        SqliteObject::Cursor(RefCell::new(CursorState {
            connection,
            closed: false,
            busy: false,
            row_factory: connection::row_factory(&data),
            arraysize: 1,
            rowcount: -1,
            lastrowid: None,
            result: None,
        })),
    )?;
    Ok(Value::None)
}

fn is_dml(mut sql: &str) -> bool {
    loop {
        sql = sql.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(comment) = sql.strip_prefix("--") {
            sql = comment.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(comment) = sql.strip_prefix("/*") {
            sql = comment.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return ["insert", "update", "delete", "replace"]
                .iter()
                .any(|verb| {
                    sql.get(..verb.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(verb))
                });
        }
    }
}

fn prepare<'a>(
    heap: &Heap,
    engine: &'a Connection,
    sql: &str,
) -> RuntimeResult<Option<Statement<'a>>> {
    if sql.contains('\0') {
        return Err(error(
            heap,
            "sqlite3.ProgrammingError",
            "the query contains a null character",
        )?);
    }
    match engine.prepare(sql) {
        Ok(stmt) => Ok(Some(stmt)),
        Err(rusqlite::Error::Empty) => Ok(None),
        Err(err) => Err(sqlite_error(heap, err)),
    }
}

fn result_columns(
    heap: &mut Heap,
    statement: &Statement<'_>,
    flags: i64,
) -> RuntimeResult<Vec<Column>> {
    statement
        .columns()
        .map(|column| {
            let mut name = column.name();
            let mut converter = None;
            if flags & PARSE_COLNAMES != 0 {
                if let Some((label, annotation)) = name.split_once('[') {
                    if let Some((kind, _)) = annotation.split_once(']') {
                        converter = values::converter(heap, kind)?;
                        name = label.strip_suffix(' ').unwrap_or(label);
                    }
                }
            }
            if converter.is_none() && flags & PARSE_DECLTYPES != 0 {
                if let Some(kind) = column.decl_type() {
                    let base = kind.split([' ', '(']).next().unwrap_or(kind);
                    converter = values::converter(heap, base)?;
                }
            }
            Ok(Column {
                name: name.to_owned(),
                converter,
            })
        })
        .collect()
}

fn description(heap: &Heap, columns: &[Column]) -> RuntimeResult<ObjectHandle> {
    let columns = columns
        .iter()
        .map(|column| {
            let mut fields = vec![Value::None; 7];
            fields[0] = Value::from(column.name.as_str());
            Ok(Value::Object(heap.tuple(fields)?))
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    heap.tuple(columns)
}

fn step(
    heap: &Heap,
    statement: &mut Statement<'_>,
    retain_rows: bool,
) -> RuntimeResult<VecDeque<Vec<values::Cell>>> {
    callbacks::with_heap(heap, || step_with_callbacks(heap, statement, retain_rows))
}

fn step_with_callbacks(
    heap: &Heap,
    statement: &mut Statement<'_>,
    retain_rows: bool,
) -> RuntimeResult<VecDeque<Vec<values::Cell>>> {
    let width = statement.column_count();
    let mut rows = statement.raw_query();
    let mut result = VecDeque::new();
    while let Some(row) = rows.next().map_err(|err| sqlite_error(heap, err))? {
        if retain_rows {
            let row = (0..width)
                .map(|index| {
                    row.get_ref(index)
                        .map(values::Cell::from)
                        .map_err(|err| sqlite_error(heap, err))
                })
                .collect::<RuntimeResult<Vec<_>>>()?;
            result.push_back(row);
        }
    }
    Ok(result)
}

fn execute(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let cursor = receiver(heap, env)?;
    let params = call.varargs.get(1).cloned();
    let call = bind(
        call,
        vec![
            Parameter::required("sql", ParameterKind::PositionalOnly),
            Parameter::defaulted("parameters", ParameterKind::PositionalOnly, Value::None),
        ],
    )?;
    let sql = values::text(heap, call.get("sql").unwrap(), "sql")?;
    let data = get(heap, cursor)?;
    let _state = Use::begin(heap, &data)?;
    let connection = connection::get(heap, state(&data).borrow().connection)?;
    let engine = connection::engine(heap, &connection)?;
    {
        let mut cursor = state(&data).borrow_mut();
        cursor.result = None;
        cursor.rowcount = -1;
    }
    let Some(mut statement) = prepare(heap, &engine, &sql)? else {
        state(&data).borrow_mut().lastrowid = Some(engine.last_insert_rowid());
        return Ok(Value::Object(cursor));
    };
    let dml = is_dml(&sql);
    connection::begin_if_needed(heap, &connection, &engine, dml)?;
    values::bind_parameters(heap, &mut statement, params.as_ref())?;
    let rows = step(heap, &mut statement, true)?;
    let columns = result_columns(heap, &statement, connection::detect_types(&connection))?;
    let result = if columns.is_empty() {
        None
    } else {
        Some(ResultSet {
            description: description(heap, &columns)?,
            columns,
            rows,
        })
    };
    let mut state = state(&data).borrow_mut();
    state.rowcount = if dml { engine.changes() as i64 } else { -1 };
    state.lastrowid = Some(engine.last_insert_rowid());
    state.result = result;
    Ok(Value::Object(cursor))
}

fn executemany(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    use ParameterKind::PositionalOnly;
    let cursor = receiver(heap, env)?;
    let call = bind(
        call,
        vec![
            Parameter::required("sql", PositionalOnly),
            Parameter::required("parameters", PositionalOnly),
        ],
    )?;
    let sql = values::text(heap, call.get("sql").unwrap(), "sql")?;
    let data = get(heap, cursor)?;
    let _state = Use::begin(heap, &data)?;
    let connection = connection::get(heap, state(&data).borrow().connection)?;
    let engine = connection::engine(heap, &connection)?;
    {
        let mut cursor = state(&data).borrow_mut();
        cursor.result = None;
        cursor.rowcount = -1;
    }
    let params = iter_value(heap, call.get("parameters").unwrap())?;
    let statement = prepare(heap, &engine, &sql)?;
    let mut statement = match statement {
        Some(statement) if !statement.readonly() => statement,
        _ => {
            return Err(error(
                heap,
                "sqlite3.ProgrammingError",
                "executemany() can only execute DML statements.",
            )?);
        }
    };
    let dml = is_dml(&sql);
    connection::begin_if_needed(heap, &connection, &engine, dml)?;
    let mut changed = 0i64;
    while let Some(params) = iterator_next(heap, &params.get()?)? {
        values::bind_parameters(heap, &mut statement, Some(&params.get()?))?;
        step(heap, &mut statement, false)?;
        if dml {
            changed += engine.changes() as i64;
        }
    }
    state(&data).borrow_mut().rowcount = if dml { changed } else { -1 };
    Ok(Value::Object(cursor))
}

fn executescript(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let cursor = receiver(heap, env)?;
    let call = bind(
        call,
        vec![Parameter::required(
            "sql_script",
            ParameterKind::PositionalOnly,
        )],
    )?;
    let sql = values::text(heap, call.get("sql_script").unwrap(), "sql_script")?;
    let data = get(heap, cursor)?;
    let _state = Use::begin(heap, &data)?;
    let connection = connection::get(heap, state(&data).borrow().connection)?;
    let engine = connection::engine(heap, &connection)?;
    connection::script(heap, &connection, &engine, &sql)?;
    state(&data).borrow_mut().result = None;
    Ok(Value::Object(cursor))
}

fn next_row(
    heap: &mut Heap,
    cursor: ObjectHandle,
    data: &SqliteObject,
) -> RuntimeResult<Option<Value>> {
    let _active = Use::begin(heap, data)?;
    let connection = connection::get(heap, state(data).borrow().connection)?;
    connection::engine(heap, &connection)?;
    let (cells, columns, factory) = {
        let mut state = state(data).borrow_mut();
        let factory = state.row_factory.clone();
        let Some(result) = state.result.as_mut() else {
            return Ok(None);
        };
        let Some(cells) = result.rows.pop_front() else {
            return Ok(None);
        };
        let columns = result
            .columns
            .iter()
            .map(|column| (column.name.clone(), column.converter.clone()))
            .collect::<Vec<_>>();
        (cells, columns, factory)
    };
    let text_factory = connection::text_factory(&connection);
    let _factory_root = heap.root(factory.clone())?;
    let _text_factory_root = heap.root(text_factory.clone())?;
    let converted = cells
        .into_iter()
        .zip(&columns)
        .map(|(cell, (name, converter))| {
            let value = values::materialize(heap, cell, converter.as_ref(), &text_factory, name)?;
            heap.root(value)
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    let values = converted
        .iter()
        .map(RootGuard::get)
        .collect::<RuntimeResult<Vec<_>>>()?;
    let tuple = Value::Object(heap.tuple(values)?);
    if matches!(factory, Value::None) {
        Ok(Some(tuple))
    } else {
        Ok(Some(
            heap.call_value(factory, positional_call([Value::Object(cursor), tuple]))?
                .get()?,
        ))
    }
}

fn fetchone(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let cursor = receiver(heap, env)?;
    let data = get(heap, cursor)?;
    Ok(next_row(heap, cursor, &data)?.unwrap_or(Value::None))
}

fn fetchmany(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let cursor = receiver(heap, env)?;
    let data = get(heap, cursor)?;
    let default = state(&data).borrow().arraysize;
    let call = bind(
        call,
        vec![Parameter::defaulted(
            "size",
            ParameterKind::PositionalOrKeyword,
            Value::Int(default.into()),
        )],
    )?;
    let size = usize::try_from(values::integer(heap, call.get("size").unwrap())?)
        .map_err(|_| RuntimeError::ValueError("size must be a non-negative integer".into()))?;
    fetch_rows(heap, cursor, &data, Some(size))
}

fn fetchall(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let cursor = receiver(heap, env)?;
    let data = get(heap, cursor)?;
    fetch_rows(heap, cursor, &data, None)
}

fn fetch_rows(
    heap: &mut Heap,
    cursor: ObjectHandle,
    data: &SqliteObject,
    size: Option<usize>,
) -> RuntimeResult<Value> {
    let rows = heap.list(Vec::new())?;
    let _rows_root = heap.root(Value::Object(rows))?;
    let mut count = 0;
    while size.is_none_or(|size| size == 0 || count < size) {
        let Some(row) = next_row(heap, cursor, data)? else {
            break;
        };
        heap.list_append(rows, row)?;
        count += 1;
    }
    Ok(Value::Object(rows))
}

fn iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    Ok(Value::Object(receiver(heap, env)?))
}

fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let cursor = receiver(heap, env)?;
    let data = get(heap, cursor)?;
    match next_row(heap, cursor, &data)? {
        Some(row) => Ok(row),
        None => {
            Err(heap.raise(heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?)?)
        }
    }
}

fn close(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let data = get(heap, receiver(heap, env)?)?;
    if state(&data).borrow().closed {
        return Ok(Value::None);
    }
    let _active = Use::begin(heap, &data)?;
    let connection = connection::get(heap, state(&data).borrow().connection)?;
    connection::engine(heap, &connection)?;
    let mut state = state(&data).borrow_mut();
    state.closed = true;
    state.result = None;
    Ok(Value::None)
}

fn get_description(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(state(&data)
        .borrow()
        .result
        .as_ref()
        .map_or(Value::None, |r| Value::Object(r.description)))
}

fn get_connection(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(Value::Object(state(&data).borrow().connection))
}

fn get_rowcount(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(Value::from(state(&data).borrow().rowcount))
}

fn get_lastrowid(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(state(&data)
        .borrow()
        .lastrowid
        .map_or(Value::None, Value::from))
}

fn get_arraysize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(Value::Int(state(&data).borrow().arraysize.into()))
}

fn set_arraysize(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let size = usize::try_from(values::integer(
        heap,
        connection::assigned(&call, "arraysize")?,
    )?)
    .map_err(|_| RuntimeError::ValueError("arraysize must be a non-negative integer".into()))?;
    let data = get(heap, receiver(heap, env)?)?;
    state(&data).borrow_mut().arraysize = size;
    Ok(Value::None)
}

fn get_row_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    Ok(state(&data).borrow().row_factory.clone())
}

fn set_row_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let data = get(heap, receiver(heap, env)?)?;
    state(&data).borrow_mut().row_factory = connection::assigned(&call, "row_factory")?.clone();
    Ok(Value::None)
}

fn init_row(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    use ParameterKind::PositionalOnly;
    let call = bind(
        call,
        vec![
            Parameter::required("cursor", PositionalOnly),
            Parameter::required("data", PositionalOnly),
        ],
    )?;
    let cursor = call
        .get("cursor")
        .unwrap()
        .object()
        .ok_or_else(|| RuntimeError::TypeError("Row requires a cursor".into()))?;
    let values = call
        .get("data")
        .unwrap()
        .object()
        .filter(|value| heap.kind(*value) == Ok(ObjectKind::Tuple))
        .ok_or_else(|| RuntimeError::TypeError("Row data must be a tuple".into()))?;
    let data = get(heap, cursor)?;
    let names = state(&data)
        .borrow()
        .result
        .as_ref()
        .ok_or_else(|| RuntimeError::TypeError("Row cursor has no description".into()))?
        .columns
        .iter()
        .map(|column| column.name.clone())
        .collect();
    attach(
        heap,
        receiver(heap, env)?,
        SqliteObject::Row(RowState { values, names }),
    )?;
    Ok(Value::None)
}

fn row(data: &SqliteObject) -> &RowState {
    match data {
        SqliteObject::Row(row) => row,
        _ => unreachable!("validated SQLite Row receiver"),
    }
}

fn row_get_item(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![Parameter::required("key", ParameterKind::PositionalOnly)],
    )?;
    let data = payload(heap, receiver(heap, env)?)?;
    let row = row(&data);
    let key = call.get("key").unwrap();
    if let Some(name) = heap.native_unicode(key)? {
        let index = row
            .names
            .iter()
            .position(|column| column == &*name || column.eq_ignore_ascii_case(&name))
            .ok_or_else(|| RuntimeError::IndexError("No item with that key".into()))?;
        get_item(heap, Value::Object(row.values), Value::Int(index.into()))
    } else {
        get_item(heap, Value::Object(row.values), key.clone())
    }
}

fn row_len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let data = payload(heap, receiver(heap, env)?)?;
    Ok(Value::Int(
        heap.tuple_len(row(&data).values)?.into(),
    ))
}

fn row_iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let data = payload(heap, receiver(heap, env)?)?;
    iter_value(heap, &Value::Object(row(&data).values))?.get()
}

fn row_keys(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let data = payload(heap, receiver(heap, env)?)?;
    Ok(Value::Object(
        heap.list(
            row(&data)
                .names
                .iter()
                .map(|key| Value::from(key.as_str()))
                .collect(),
        )?,
    ))
}

pub(super) fn install(heap: &Heap, class: ObjectHandle, row: ObjectHandle) -> RuntimeResult<()> {
    for (owner, methods) in [
        (
            class,
            [
                ("__init__", initialize as NativeCode),
                ("execute", execute),
                ("executemany", executemany),
                ("executescript", executescript),
                ("fetchone", fetchone),
                ("fetchmany", fetchmany),
                ("fetchall", fetchall),
                ("__iter__", iter),
                ("__next__", next),
                ("close", close),
            ]
            .as_slice(),
        ),
        (
            row,
            [
                ("__init__", init_row as NativeCode),
                ("__getitem__", row_get_item),
                ("__len__", row_len),
                ("__iter__", row_iter),
                ("keys", row_keys),
            ]
            .as_slice(),
        ),
    ] {
        for (name, code) in methods {
            let descriptor = if name.starts_with("__") {
                heap.slot_wrapper_descriptor(owner, name, None, *code)?
            } else {
                heap.method_descriptor(owner, name, None, *code)?
            };
            heap.set_attr(owner, *name, Value::Object(descriptor))?;
        }
    }
    for (name, getter, setter) in [
        ("description", get_description as NativeCode, None),
        ("connection", get_connection, None),
        ("rowcount", get_rowcount, None),
        ("lastrowid", get_lastrowid, None),
        (
            "arraysize",
            get_arraysize,
            Some(set_arraysize as NativeCode),
        ),
        ("row_factory", get_row_factory, Some(set_row_factory)),
    ] {
        let descriptor = heap.getset_descriptor(class, name, None, Some(getter), setter)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}
