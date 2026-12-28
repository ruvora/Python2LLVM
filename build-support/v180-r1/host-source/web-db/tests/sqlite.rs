use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use pyrustc_runtime::{
    Bytes, Callable, ErrorKind, List, PyDisplay, PyIdentity, PyTransfer, Union2,
};
use pyrustc_web_db::*;

fn parameters(values: Vec<SqlValue>) -> List<SqlValue> {
    List::from_vec(values)
}
fn empty() -> List<SqlValue> {
    List::new()
}
fn integer(value: i64) -> SqlValue {
    Union2::A(value)
}
fn text(value: &str) -> SqlValue {
    Union2::B(Union2::B(Union2::B(Union2::A(value.into()))))
}
fn blob(value: &[u8]) -> SqlValue {
    Union2::B(Union2::B(Union2::B(Union2::B(Bytes::from_slice(value)))))
}
fn null() -> SqlValue {
    Union2::B(Union2::B(Union2::A(())))
}
fn real(value: f64) -> SqlValue {
    Union2::B(Union2::A(value))
}

fn count(database: &Database) -> i64 {
    let cursor = database_query(
        database.clone(),
        "SELECT COUNT(*) FROM items".into(),
        empty(),
    )
    .unwrap();
    cursor_fetchone(cursor)
        .unwrap()
        .as_b()
        .unwrap()
        .get(0)
        .unwrap()
        .as_a()
        .unwrap()
}

fn memory() -> Database {
    let database = database_open(":memory:".into()).unwrap();
    database_execute(database.clone(), "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT UNIQUE, weight REAL, payload BLOB, optional TEXT)".into(), empty()).unwrap();
    database
}

#[test]
fn real_sqlite_round_trips_null_extreme_numbers_unicode_nul_and_binary() {
    let database = memory();
    let values = parameters(vec![
        integer(i64::MIN),
        text("한글\0SQL injection '); DROP TABLE items;--"),
        real(1.25),
        blob(&[0, 255, 128, 10]),
        null(),
    ]);
    assert_eq!(
        database_execute(
            database.clone(),
            "INSERT INTO items VALUES (?, ?, ?, ?, ?)".into(),
            values
        )
        .unwrap(),
        1
    );
    assert_eq!(database_lastrowid(database.clone()).unwrap(), i64::MIN);
    let cursor = database_query(
        database.clone(),
        "SELECT id, name, weight, payload, optional FROM items WHERE id = ?".into(),
        parameters(vec![integer(i64::MIN)]),
    )
    .unwrap();
    assert_eq!(
        cursor_columns(cursor.clone()).unwrap().py_repr().unwrap(),
        "['id', 'name', 'weight', 'payload', 'optional']"
    );
    let row = cursor_fetchone(cursor.clone()).unwrap().as_b().unwrap();
    assert_eq!(row.get(0).unwrap().as_a().unwrap(), i64::MIN);
    assert_eq!(
        row.get(1)
            .unwrap()
            .as_b()
            .unwrap()
            .as_b()
            .unwrap()
            .as_b()
            .unwrap()
            .as_a()
            .unwrap(),
        "한글\0SQL injection '); DROP TABLE items;--"
    );
    assert_eq!(row.get(2).unwrap().as_b().unwrap().as_a().unwrap(), 1.25);
    assert_eq!(
        row.get(3)
            .unwrap()
            .as_b()
            .unwrap()
            .as_b()
            .unwrap()
            .as_b()
            .unwrap()
            .as_b()
            .unwrap()
            .as_bytes(),
        &[0, 255, 128, 10]
    );
    assert!(row.get(4).unwrap().as_b().unwrap().as_b().unwrap().is_a());
    assert!(cursor_fetchone(cursor).unwrap().is_a());
    database_execute(
        database.clone(),
        "INSERT INTO items(id, name) VALUES (?, ?)".into(),
        parameters(vec![integer(i64::MAX), text("max")]),
    )
    .unwrap();
    assert_eq!(count(&database), 2);
}

#[test]
fn explicit_transactions_savepoints_and_close_rollback_preserve_real_files() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path: PathBuf = std::env::temp_dir().join(format!(
        "pyrustc-sqlite-{}-{}.db",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let database = database_open(path.to_string_lossy().into()).unwrap();
    database_execute(
        database.clone(),
        "CREATE TABLE items(id INTEGER PRIMARY KEY)".into(),
        empty(),
    )
    .unwrap();
    database_commit(database.clone()).unwrap();
    assert!(!database_in_transaction(database.clone()).unwrap());
    database_begin(database.clone()).unwrap();
    database_execute(
        database.clone(),
        "INSERT INTO items VALUES (1)".into(),
        empty(),
    )
    .unwrap();
    let name = "quoted\"; DROP TABLE items;--".to_owned();
    database_savepoint(database.clone(), name.clone()).unwrap();
    database_execute(
        database.clone(),
        "INSERT INTO items VALUES (2)".into(),
        empty(),
    )
    .unwrap();
    database_rollback_to(database.clone(), name.clone()).unwrap();
    database_release(database.clone(), name).unwrap();
    database_commit(database.clone()).unwrap();
    assert_eq!(count(&database), 1);
    database_begin(database.clone()).unwrap();
    database_execute(
        database.clone(),
        "INSERT INTO items VALUES (3)".into(),
        empty(),
    )
    .unwrap();
    database_rollback(database.clone()).unwrap();
    assert_eq!(count(&database), 1);
    database_begin(database.clone()).unwrap();
    database_execute(
        database.clone(),
        "INSERT INTO items VALUES (4)".into(),
        empty(),
    )
    .unwrap();
    database_close(database.clone()).unwrap();
    database_close(database).unwrap();
    let reopened = database_open(path.to_string_lossy().into()).unwrap();
    assert_eq!(count(&reopened), 1);
    database_close(reopened).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn cursor_aliases_share_position_and_fail_after_close() {
    let database = memory();
    let cursor = database_query(
        database.clone(),
        "SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3".into(),
        empty(),
    )
    .unwrap();
    let alias = cursor.clone();
    assert!(cursor.py_is(&alias).unwrap());
    assert_eq!(
        cursor_fetchmany(alias, 2).unwrap().py_repr().unwrap(),
        "[[1], [2]]"
    );
    assert_eq!(
        cursor_fetchall(cursor.clone()).unwrap().py_repr().unwrap(),
        "[[3]]"
    );
    assert!(cursor_fetchone(cursor.clone()).unwrap().is_a());
    assert_eq!(
        cursor_fetchmany(cursor.clone(), -1).unwrap_err().kind,
        ErrorKind::ValueError
    );
    cursor_close(cursor.clone()).unwrap();
    cursor_close(cursor.clone()).unwrap();
    assert_eq!(
        cursor_fetchone(cursor).unwrap_err().kind,
        ErrorKind::RuntimeError
    );
    let pending = database_query(database.clone(), "SELECT 1".into(), empty()).unwrap();
    database_close(database.clone()).unwrap();
    assert_eq!(
        cursor_fetchone(pending).unwrap_err().kind,
        ErrorKind::RuntimeError
    );
    assert!(database_query(database, "SELECT 1".into(), empty()).is_err());
}

#[test]
fn bad_parameters_constraints_and_multiple_statements_are_errors_without_corruption() {
    let database = memory();
    database_execute(
        database.clone(),
        "INSERT INTO items(name) VALUES (?)".into(),
        parameters(vec![text("first")]),
    )
    .unwrap();
    let duplicate = database_execute(
        database.clone(),
        "INSERT INTO items(name) VALUES (?)".into(),
        parameters(vec![text("first")]),
    )
    .unwrap_err();
    assert_eq!(duplicate.kind, ErrorKind::ValueError);
    assert!(
        database_execute(
            database.clone(),
            "INSERT INTO items(name) VALUES (?)".into(),
            empty()
        )
        .is_err()
    );
    assert!(
        database_execute(
            database.clone(),
            "INSERT INTO items(name) VALUES ('wrong'); DELETE FROM items".into(),
            empty()
        )
        .is_err()
    );
    assert!(database_query(database.clone(), "SELECT 1; SELECT 2".into(), empty()).is_err());
    assert!(database_query(database.clone(), "DELETE FROM items".into(), empty()).is_err());
    assert!(database_savepoint(database.clone(), "\0".into()).is_err());
    assert_eq!(count(&database), 1);
}

#[test]
fn owner_thread_and_language_transfer_contracts_reject_foreign_use() {
    let database = memory();
    assert_eq!(
        database.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
    let cursor = database_query(database.clone(), "SELECT 1".into(), empty()).unwrap();
    assert_eq!(
        cursor.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
    let foreign = database.clone();
    let observed = std::thread::spawn(move || {
        database_query(foreign, "SELECT 1".into(), empty())
            .err()
            .unwrap()
            .kind
    })
    .join()
    .unwrap();
    assert_eq!(observed, ErrorKind::RuntimeError);
    assert_eq!(
        std::thread::spawn(move || cursor_fetchone(cursor).unwrap_err().kind)
            .join()
            .unwrap(),
        ErrorKind::RuntimeError
    );
    assert_eq!(count(&database), 0);
}

#[test]
fn row_callbacks_can_reenter_database_and_propagate_errors_without_locks() {
    let database = memory();
    database_execute(
        database.clone(),
        "INSERT INTO items(name) VALUES ('a'), ('b')".into(),
        empty(),
    )
    .unwrap();
    let cursor = database_query(
        database.clone(),
        "SELECT id FROM items ORDER BY id".into(),
        empty(),
    )
    .unwrap();
    let captured = database.clone();
    let callback = Callable::new(move |(row,): (List<SqlValue>,)| {
        let id = row.get(0)?.as_a()?;
        database_execute(
            captured.clone(),
            "UPDATE items SET weight = ? WHERE id = ?".into(),
            parameters(vec![real(2.5), integer(id)]),
        )?;
        let nested = database_query(
            captured.clone(),
            "SELECT COUNT(*) FROM items".into(),
            empty(),
        )?;
        assert_eq!(cursor_fetchone(nested)?.as_b()?.get(0)?.as_a()?, 2);
        Ok(())
    });
    assert_eq!(cursor_for_each(cursor, callback).unwrap(), 2);
    let failing = database_query(
        database.clone(),
        "SELECT id FROM items ORDER BY id".into(),
        empty(),
    )
    .unwrap();
    let callback = Callable::new(|(_,): (List<SqlValue>,)| {
        Err(pyrustc_runtime::PyError::new(
            ErrorKind::ValueError,
            "callback error",
        ))
    });
    assert_eq!(
        cursor_for_each(failing.clone(), callback)
            .unwrap_err()
            .message()
            .unwrap(),
        "callback error"
    );
    assert_eq!(
        cursor_fetchone(failing)
            .unwrap()
            .as_b()
            .unwrap()
            .get(0)
            .unwrap()
            .as_a()
            .unwrap(),
        2
    );
    assert_eq!(count(&database), 2);
}
