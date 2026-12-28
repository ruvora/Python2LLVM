#![feature(rustc_private)]
//! Native SQLite SDK proofs. These do not claim Django framework compatibility.
use pyrustc::sdk::Registry;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-web-db-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let mut metadata: Value =
            serde_json::from_str(include_str!("../../web-db/pyrustc-sdk.json")).unwrap();
        metadata["crates"][0]["manifest"] = workspace
            .join("web-db/Cargo.toml")
            .to_string_lossy()
            .to_string()
            .into();
        metadata["modules"][0]["stub"] = workspace
            .join("web-db/python/pyrust_sqlite.pyi")
            .to_string_lossy()
            .to_string()
            .into();
        fs::write(
            root.join("pyrustc-sdk.json"),
            serde_json::to_vec_pretty(&metadata).unwrap(),
        )
        .unwrap();
        Self { root }
    }
    fn run(&self, source: &str, optimize: bool) -> String {
        let input = self.root.join("main.py");
        fs::write(&input, source).unwrap();
        let executable = self.root.join(if optimize {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command.arg("build").arg(&input).arg("-o").arg(&executable);
        if optimize {
            command.arg("-O");
        }
        let compiled = command.output().unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let output = Command::new(executable)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}

#[test]
fn sqlite_metadata_has_real_finite_values_and_local_handle_contracts() {
    let fixture = Fixture::new();
    let registry = Registry::load_project(&fixture.root).unwrap();
    let database = &registry.types["pyrust_sqlite.Database"];
    assert!(!database.send && !database.sync);
    assert_eq!(database.methods.len(), 11);
    assert!(!registry.types["pyrust_sqlite.BufferedCursor"].send);
    let source = fixture.root.join("thread.py");
    fs::write(&source, "from pyrust_sqlite import Database\nfrom pyrustc.concurrent import spawn, Thread\ndef worker(database: Database) -> None:\n    database.close()\ndatabase: Database = Database(':memory:')\nthread: Thread[None] = spawn(worker, database)\nthread.join()\n").unwrap();
    let diagnostics = pyrustc::modules::load_project(&source)
        .unwrap()
        .analyze()
        .unwrap_err();
    assert!(
        diagnostics.iter().any(|error| error
            .message
            .contains("cannot cross a native thread boundary")),
        "{diagnostics:?}"
    );
}

#[test]
fn native_sqlite_binds_real_binary_values_and_reopens_without_python() {
    for optimize in [false, true] {
        let fixture = Fixture::new();
        let path =
            serde_json::to_string(&fixture.root.join("persistent.sqlite3").to_string_lossy())
                .unwrap();
        let source = format!(
            r#"
from pyrust_sqlite import Database, BufferedCursor
database: Database = Database({path})
alias: Database = database
print(database is alias)
print(database.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT UNIQUE, payload BLOB, weight REAL, optional TEXT)", []))
print(alias.execute("INSERT INTO items VALUES (?, ?, ?, ?, ?)", [1, "한글", b"\x00\xff\x80", 1.25, None]))
print(database.lastrowid())
cursor: BufferedCursor = database.query("SELECT id, name, payload, weight, optional FROM items", [])
print(cursor.columns(), cursor.fetchall(), cursor.fetchone())
database.begin()
database.savepoint("inner")
database.execute("INSERT INTO items(id, name) VALUES (?, ?)", [2, "rollback"])
database.rollback_to("inner")
database.release("inner")
database.commit()
try:
    database.execute("INSERT INTO items(id, name) VALUES (?, ?)", [3, "한글"])
except ValueError:
    print("constraint")
database.close()
try:
    alias.query("SELECT 1", [])
except RuntimeError:
    print("closed")
reopened: Database = Database({path})
print(reopened.query("SELECT COUNT(*) FROM items", []).fetchall())
reopened.close()
"#
        );
        assert_eq!(
            fixture.run(&source, optimize),
            "True\n0\n1\n1\n['id', 'name', 'payload', 'weight', 'optional'] [[1, '한글', b'\\x00\\xff\\x80', 1.25, None]] None\nconstraint\nclosed\n[[1]]\n"
        );
    }
}

#[test]
fn sqlite_callbacks_reenter_without_connection_or_cursor_locks() {
    let fixture = Fixture::new();
    let source = r#"
from pyrust_sqlite import Database, BufferedCursor, for_each
database: Database = Database(":memory:")
database.execute("CREATE TABLE items (value INTEGER)", [])
database.execute("INSERT INTO items VALUES (1), (2)", [])
def visit(row: list[int | float | None | str | bytes]) -> None:
    print(row, database.query("SELECT COUNT(*) FROM items", []).fetchall())
    database.execute("UPDATE items SET value = value + 1", [])
cursor: BufferedCursor = database.query("SELECT value FROM items ORDER BY value", [])
print(for_each(cursor, visit))
print(database.query("SELECT value FROM items ORDER BY value", []).fetchall())
def fail(row: list[int | float | None | str | bytes]) -> None:
    raise ValueError("row callback")
cursor = database.query("SELECT value FROM items ORDER BY value", [])
try:
    for_each(cursor, fail)
except ValueError as error:
    print(str(error))
print(cursor.fetchall())
database.close()
"#;
    assert_eq!(
        fixture.run(source, false),
        "[1] [[2]]\n[2] [[2]]\n2\n[[3], [4]]\nrow callback\n[[4]]\n"
    );
}
