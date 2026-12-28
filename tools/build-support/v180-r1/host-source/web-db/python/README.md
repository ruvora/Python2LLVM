# Native SQLite foundation

`pyrust_sqlite` is the explicit SDK used to verify native database storage and
ownership. It is **not** a replacement `sqlite3` module, a complete DB-API driver,
or evidence that Django's ORM runs natively. It uses bundled SQLite through
`rusqlite` 0.44.0 without CPython, libpython, or Python extension modules.

The SDK schema describes Rust-owned connection and buffered-cursor handles.
Copy the manifest into a project's root and resolve its Cargo/stub paths relative
to that root, as for the existing SDK example. Its `.pyi` contains declarations;
there is no Python implementation pretending to provide native behavior.

```python
from pyrust_sqlite import Database, BufferedCursor

database: Database = Database("articles.sqlite3")
database.execute("CREATE TABLE IF NOT EXISTS articles (title TEXT)", [])
database.begin()
database.execute("INSERT INTO articles VALUES (?)", ["한글"])
database.commit()
cursor: BufferedCursor = database.query("SELECT title FROM articles", [])
print(cursor.columns(), cursor.fetchall())
database.close()
```

Values are a finite `int | float | None | str | bytes` union. Parameters are
bound through SQLite rather than interpolated into SQL. SQL text must be one
statement. TEXT is UTF-8, including embedded NUL, and BLOB is binary, including
non-UTF-8 bytes. Native integers retain the existing i64 range. SQLite's own
numeric conversion rules apply, including its handling of NaN.

Transactions are explicit: operations otherwise use SQLite autocommit. `begin`,
`commit`, `rollback`, `savepoint`, `rollback_to`, and `release` operate on the
actual connection. Savepoint identifiers are quoted separately from values.
Commit/rollback outside a transaction are no-ops. Closing a connection rolls
back its unfinished transaction, invalidates all aliases and outstanding
cursors, and can be repeated. Failed low-level close retains the connection so
the failure does not silently lose the owner.

Queries currently buffer all rows and column names before returning. Cursor
aliases share a fetch position. `fetchone` returns `None` at exhaustion;
`fetchmany(0)` is empty and negative sizes raise `ValueError`. Cursor close
invalidates its aliases. These are owned snapshots, not streaming statements,
and the entire result's memory is used until it is released or closed.

Connections and cursors are local in SDK metadata, reject runtime transfer,
and verify the creating OS thread on operations. Every SQLite operation uses a
nonblocking lock acquisition that fails on reentrant use. `for_each` releases
both cursor and connection locks before invoking a language callback, which may
query or mutate the original database. Callback errors propagate; the delivered
row has already been consumed. The native handles retain no language objects or
callbacks, so their graph tracers have no language-managed ownership edges.

The current error bridge uses built-in errors: SQLite constraints and malformed
parameter counts map to `ValueError`, selected file errors to `OSError`, and
other database/closed/thread errors to `RuntimeError`. These are not Django's
database exception hierarchy. Tests must preserve that distinction.

Remaining adapter work includes Python DB-API compatibility/default transaction
rules, Django exceptions/features/introspection/schema editor integration,
complete cursor metadata, executemany, named parameters, callback SQL functions
and aggregates, converters/adapters, Django ORM/migrations on this native driver,
PostgreSQL and other backends, cancellation, streaming cursors, and resource
limits. The original CPython Django corpus remains the reference for those gates.
The bundled SQLite C source also requires an appropriate C compiler during the
builder stage; runtime images do not need that compiler.

Official API/source references:

- https://docs.rs/rusqlite/latest/rusqlite/struct.Connection.html
- https://raw.githubusercontent.com/rusqlite/rusqlite/v0.44.0/Cargo.toml
- https://docs.djangoproject.com/en/6.1/ref/databases/
