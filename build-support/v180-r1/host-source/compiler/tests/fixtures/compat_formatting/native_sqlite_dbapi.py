import _sqlite3 as db


class Path:
    def __fspath__(self):
        return ":memory:"


class WrappedCursor(db.Cursor):
    def execute(self, sql, parameters=None):
        if parameters is None:
            return super().execute(sql)
        return super().execute(sql, parameters)


class Measurement:
    def __init__(self, value):
        self.value = value


class Totals:
    def __init__(self):
        self.value = 0

    def step(self, value):
        self.value += value

    def finalize(self):
        return self.value


db.register_adapter(Measurement, lambda item: item.value)
db.register_converter("flag", b"1".__eq__)
db.register_converter("decoded", lambda raw: raw.decode())
conn = db.connect(Path(), detect_types=db.PARSE_DECLTYPES | db.PARSE_COLNAMES)
assert isinstance(conn, db.Connection)
print(db.complete_statement("select 1;"), db.complete_statement("select 1"))
print(conn.autocommit, conn.isolation_level == "", conn.in_transaction)
print(conn.execute("pragma foreign_keys").fetchone())
conn.executescript("create table items(id integer primary key, name text unique, enabled flag);")
cur = conn.cursor(factory=WrappedCursor)
assert isinstance(cur, db.Cursor)
assert cur.execute("insert into items(name, enabled) values(:name, :enabled)", {"name": "x", "enabled": Measurement(1)}) is cur
print(cur.lastrowid, cur.rowcount, conn.in_transaction)
cur.executemany("insert into items(name, enabled) values(?, ?)", [("y", 0), ("z", 1)])
print(cur.lastrowid, cur.rowcount, conn.total_changes)
conn.commit()
print(conn.in_transaction)

cur.execute("select id, name, enabled, enabled as 'activated [flag]' from items order by id")
print(cur.description)
cur.arraysize = 2
print(cur.fetchmany(), cur.fetchone(), cur.fetchone())
try:
    cur.execute("insert into items(name, enabled) values (?, ?)", ("x", 0))
except db.IntegrityError as duplicate:
    print(duplicate.sqlite_errorname, duplicate.sqlite_errorcode)
conn.rollback()
try:
    cur.execute("select 1; select 2")
except db.ProgrammingError as extra:
    print(str(extra))
try:
    cur.execute("select ?", {})
except db.ProgrammingError as unnamed:
    print(str(unnamed))

conn.create_function("double", 1, lambda number: number * 2, deterministic=True)
conn.create_aggregate("totals", 1, Totals)
print(conn.execute("select totals(double(id)) from items").fetchone())
print(conn.execute("select totals(id) from items where id < 0").fetchone())

print(conn.execute("select ?, ?, ?, ?, ?", (None, 2.5, "한글", b"\0\xff", 9223372036854775807)).fetchone())
print(conn.execute("select '한글' as 'value [decoded]'").fetchone())
print(b"\xef\xbb\xbfUTF-8".decode("utf-8-sig"), b"\xff".decode("latin1"), b"a\xffb".decode(errors="ignore"))
conn.row_factory = db.Row
record = conn.execute("select name as Name, enabled from items where id = 2").fetchone()
print(record.keys(), record["name"], record[-1], list(record))
conn.row_factory = None
conn.text_factory = bytes
print(conn.execute("select '한글'").fetchone())
conn.text_factory = str

conn.isolation_level = None
print(conn.in_transaction, conn.isolation_level)
conn.autocommit = False
print(conn.in_transaction)
conn.rollback()
assert conn.in_transaction
conn.autocommit = True
print(conn.in_transaction)

cur.close()
try:
    cur.fetchone()
except db.ProgrammingError as closed_cursor:
    print(str(closed_cursor))
conn.close()
conn.close()
try:
    conn.execute("select 1")
except db.ProgrammingError as closed_database:
    print(str(closed_database))
