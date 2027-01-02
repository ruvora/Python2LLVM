"""Statically lower the bounded asyncpg service forms to Native PG awaits.

The original modules are the inputs. These transformations produce in-memory
compiler sources and never import application code.
"""
import ast
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
from urllib.parse import urlsplit

from model_schema import DeclarationError, Location
from product import syntax_diagnostic


PREFIX = "__pyr_pg_"
OPS = (
    "acquire", "release", "begin", "commit", "open_literal",
    "close_pool", "execute", "execute_schema", "fetch_rows", "fetch_row",
    "row_count", "row_int", "row_text", "drop_rows",
    "fetchval_int", "fetchval_bool", "fetchval_text",
)


def expr(text):
    return ast.parse(text, mode="eval").body


def text(node):
    return ast.unparse(node)


def name(node):
    return node.id if isinstance(node, ast.Name) else None


def plain_parameters(function, count):
    args = function.args
    return (len(args.args) == count and not args.posonlyargs and not args.defaults
            and not args.kwonlyargs and args.vararg is None and args.kwarg is None
            and all(arg.annotation is None or name(arg.annotation) == "str" for arg in args.args))


def reserved_names(file, tree):
    for identifier, node in bindings(tree):
        if identifier.startswith(PREFIX):
            fail(file, node, "reserved Native PostgreSQL identifier")
    for node in ast.walk(tree):
        if isinstance(node, ast.Name) and node.id.startswith(PREFIX):
            fail(file, node, "reserved Native PostgreSQL identifier")


def assigned(node):
    return name(node.targets[0]) if isinstance(node, ast.Assign) and len(node.targets) == 1 else None


def bindings(node):
    for item in ast.walk(node):
        if isinstance(item, ast.Name) and isinstance(item.ctx, (ast.Store, ast.Del)):
            yield item.id, item
        elif isinstance(item, ast.arg):
            yield item.arg, item
        elif isinstance(item, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            yield item.name, item
        elif isinstance(item, ast.alias):
            yield item.asname or item.name.split(".")[0], item
        elif isinstance(item, (ast.ExceptHandler, ast.MatchAs, ast.MatchStar)) and item.name is not None:
            yield item.name, item
        elif isinstance(item, ast.MatchMapping) and item.rest is not None:
            yield item.rest, item


def unshadowed(file, tree, names, allowed):
    for bound, site in bindings(tree):
        if bound in names and site not in allowed:
            fail(file, site, f"cannot rebind PostgreSQL compatibility name {bound!r}")


def call(node, callee=None):
    if isinstance(node, ast.Call) and (callee is None or text(node.func) == callee):
        return node
    return None


def await_call(node):
    return call(node.value) if isinstance(node, ast.Await) else None


def receiver(node):
    return name(node.func.value) if isinstance(node.func, ast.Attribute) else None


def const(node, kind):
    return node.value if isinstance(node, ast.Constant) and type(node.value) is kind else None


def await_op(operation, *arguments):
    return f"await {PREFIX}{operation}({', '.join(arguments)})"


def fail(file, node, why):
    raise DeclarationError(Location(file, getattr(node, "lineno", 1), getattr(node, "col_offset", 0) + 1), why)


@dataclass
class Facade:
    module: str
    instance: str
    declaration: ast.ClassDef
    construction: ast.Assign
    pool: str
    acquire: str
    close: str
    dsn: str


class Compatibility:
    def __init__(self, root, entry, locked, *, verified_tls=False):
        self.verified_tls = verified_tls
        self.root = root
        self.inputs = {}
        self.facades = {}
        self.locked = locked
        self.discover(entry, set())

    def locate(self, module):
        stem = self.root.joinpath(*module.split("."))
        paths = [stem / "__init__.py", stem.with_suffix(".py")]
        return next((path for path in paths if path.is_file() and path.resolve().is_relative_to(self.root)), None)

    def discover(self, module, visited):
        if module in visited:
            return
        visited.add(module)
        path = self.locate(module)
        if path is None:
            return
        source = path.read_bytes()
        self.inputs[path] = sha256(source).hexdigest()
        file = path.relative_to(self.root).as_posix()
        try:
            tree = ast.parse(source, filename=file)
        except SyntaxError as error:
            raise syntax_diagnostic(error) from error
        reserved_names(file, tree)
        self.find_facade(module, tree, file)
        package = module if path.name == "__init__.py" else module.rpartition(".")[0]
        if package:
            self.discover(package, visited)
        for statement in tree.body:
            if isinstance(statement, ast.Import):
                for part in statement.names:
                    self.discover(part.name, visited)
            if isinstance(statement, ast.ImportFrom):
                if statement.level:
                    scope = package.split(".")
                    if statement.level > len(scope):
                        continue
                    parent = ".".join(scope[:len(scope) - statement.level + 1])
                    target = f"{parent}.{statement.module}" if statement.module else parent
                else:
                    target = statement.module
                if target:
                    self.discover(target, visited)
                    for part in statement.names:
                        self.discover(f"{target}.{part.name}", visited)

    def find_facade(self, module, tree, file):
        imports = [part for stmt in tree.body if isinstance(stmt, ast.Import)
                   for part in stmt.names if part.name == "asyncpg"]
        if not imports:
            return
        aliases = {part.asname or part.name for part in imports}
        unshadowed(file, tree, aliases, set(imports))
        for root in (self.root, *(self.locked.native_roots if self.locked else ())):
            for reserved in ("asyncpg", "pyrustc_pg"):
                candidate = root / reserved
                if candidate.exists() or candidate.with_suffix(".py").exists():
                    fail(file, tree, "local module shadows the Native PostgreSQL compatibility interface")
        constants = {assigned(stmt): stmt for stmt in tree.body if assigned(stmt)}
        for cls in (item for item in tree.body if isinstance(item, ast.ClassDef)):
            methods = {method.name: method for method in cls.body if isinstance(method, (ast.FunctionDef, ast.AsyncFunctionDef))}
            constructor = methods.get("__init__")
            if (not isinstance(constructor, ast.FunctionDef) or constructor.decorator_list or constructor.returns
                    or cls.bases or cls.keywords or cls.decorator_list):
                continue
            if not plain_parameters(constructor, 2) or len(constructor.body) != 1:
                continue
            self_arg, dsn_arg = (arg.arg for arg in constructor.args.args)
            [assignment] = constructor.body
            if not isinstance(assignment, ast.Assign) or len(assignment.targets) != 1 or name(assignment.value) != dsn_arg:
                continue
            field = assignment.targets[0]
            if not isinstance(field, ast.Attribute) or name(field.value) != self_arg:
                continue
            opens, closes = [], []
            for method in methods.values():
                if (not isinstance(method, ast.AsyncFunctionDef) or method.decorator_list or method.returns
                        or not plain_parameters(method, 1) or len(method.body) != 1):
                    continue
                obj = method.args.args[0].arg
                stmt = method.body[0]
                if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1:
                    target = stmt.targets[0]
                    create = await_call(stmt.value)
                    if (isinstance(target, ast.Attribute) and name(target.value) == obj and create
                            and isinstance(create.func, ast.Attribute) and name(create.func.value) in aliases
                            and create.func.attr == "create_pool" and not create.keywords
                            and [text(arg) for arg in create.args] == [f"{obj}.{field.attr}"]):
                        opens.append((method.name, target.attr))
                if isinstance(stmt, ast.Expr) and isinstance(stmt.value, ast.Call) and isinstance(stmt.value.func, ast.Attribute):
                    method_call = stmt.value
                    pool = method_call.func.value
                    if (isinstance(pool, ast.Attribute) and name(pool.value) == obj and
                            method_call.func.attr == "terminate" and not method_call.args and not method_call.keywords):
                        closes.append((method.name, pool.attr))
            if len(opens) != 1 or len(closes) != 1 or opens[0][1] != closes[0][1] or len(methods) != 3 or len(cls.body) != 3:
                continue
            for stmt in tree.body:
                if not assigned(stmt):
                    continue
                invoke = call(stmt.value, cls.name)
                if invoke is None or len(invoke.args) != 1 or invoke.keywords:
                    continue
                dsn = const(invoke.args[0], str)
                source = constants.get(name(invoke.args[0]))
                if source is not None and source.lineno < stmt.lineno:
                    unshadowed(file, tree, {assigned(source)}, set(source.targets))
                    dsn = const(source.value, str)
                if not dsn or cls.lineno >= stmt.lineno:
                    fail(file, stmt, "PostgreSQL singleton requires a static passwordless DSN")
                try:
                    parsed = urlsplit(dsn)
                except ValueError:
                    fail(file, stmt, "invalid PostgreSQL singleton URL")
                if parsed.scheme not in {"postgresql", "postgres"} or parsed.password is not None or parsed.query or not parsed.hostname:
                    fail(file, stmt, "PostgreSQL singleton requires a passwordless PostgreSQL URL with one endpoint")
                key = (module, assigned(stmt))
                if self.facades:
                    fail(file, stmt, "this Native asyncpg profile supports one application pool")
                self.facades[key] = Facade(module, key[1], cls, stmt, opens[0][1], opens[0][0], closes[0][0], dsn)

    def read(self, module, filename, tree, source):
        reserved_names(filename, tree)
        if not self.facades:
            return source
        resolved = {}
        declarations = set()
        rewritten = []
        is_facade = any(owner == module for owner, _ in self.facades)
        if is_facade:
            facade = next(value for (owner, _), value in self.facades.items() if owner == module)
            mode = "require" if self.verified_tls else "disable"
            rewritten.extend(ast.parse(
                f"async def {PREFIX}connect() -> None:\n    "
                f"{await_op('open_literal', repr(facade.dsn + '?sslmode=' + mode), '10', '10.0')}\n"
                f"async def {PREFIX}disconnect() -> None:\n    {await_op('close_pool', '3.0')}"
            ).body)
            resolved[facade.instance] = facade, PREFIX + "connect", PREFIX + "disconnect"
            definitions = {item for item in tree.body if isinstance(item, ast.ClassDef)
                           and item.name == facade.declaration.name and item.lineno == facade.declaration.lineno}
            constructions = [item for item in tree.body if assigned(item) == facade.instance
                             and item.lineno == facade.construction.lineno and item.col_offset == facade.construction.col_offset]
            if len(definitions) != 1 or len(constructions) != 1:
                fail(filename, tree, "PostgreSQL singleton source changed during analysis")
            declarations.update(constructions[0].targets)
            unshadowed(filename, tree, {facade.declaration.name}, definitions)
        for stmt in tree.body:
            if is_facade and (
                isinstance(stmt, ast.ClassDef) and stmt.name == facade.declaration.name or assigned(stmt) == facade.instance
            ):
                continue
            if isinstance(stmt, ast.If) and text(stmt.test) in {"__name__ == '__main__'", "'__main__' == __name__"}:
                rewritten.extend(stmt.orelse)
                continue
            if isinstance(stmt, ast.ImportFrom) and not stmt.level:
                keep = []
                for part in stmt.names:
                    imported = self.facades.get((stmt.module, part.name))
                    if imported is None:
                        keep.append(part)
                        continue
                    local = part.asname or part.name
                    declarations.add(part)
                    if local in resolved:
                        fail(filename, stmt, f"ambiguous PostgreSQL singleton name {local!r}")
                    opening = PREFIX + local + "_open"
                    closing = PREFIX + local + "_close"
                    resolved[local] = imported, opening, closing
                    rewritten.extend(ast.parse(
                        f"from {stmt.module} import {PREFIX}connect as {opening}, {PREFIX}disconnect as {closing}"
                    ).body)
                if keep:
                    stmt.names = keep
                    rewritten.append(stmt)
                continue
            rewritten.append(stmt)
        unshadowed(filename, tree, resolved.keys(), declarations)
        migration_paths = {part.asname or part.name for item in tree.body
                           if isinstance(item, ast.ImportFrom) and item.module == "pathlib" and not item.level
                           for part in item.names if part.name == "Path" and part not in declarations}
        migration_paths.update(f"{part.asname or part.name}.Path" for item in tree.body
                               if isinstance(item, ast.Import) for part in item.names if part.name == "pathlib")
        norm = Normalize(self, filename, resolved, migration_paths)
        rewritten = norm.module(rewritten)
        result = ast.Module(body=rewritten, type_ignores=tree.type_ignores)
        used = {node.id for node in ast.walk(result) if isinstance(node, ast.Name)}
        for stmt in list(rewritten):
            if isinstance(stmt, ast.Import):
                stmt.names = [part for part in stmt.names if part.name not in {"uvicorn", "asyncpg"}
                              or (part.asname or part.name) in used]
                if not stmt.names:
                    rewritten.remove(stmt)
        operations = [f"{op} as {PREFIX}{op}" for op in OPS if PREFIX + op in used]
        if operations:
            insert = int(ast.get_docstring(result, clean=False) is not None)
            while insert < len(rewritten) and isinstance(rewritten[insert], ast.ImportFrom) and rewritten[insert].module == "__future__":
                insert += 1
            rewritten[insert:insert] = ast.parse("from pyrustc_pg import " + ", ".join(operations)).body
        return ast.unparse(ast.fix_missing_locations(result)) + "\n"


class Normalize:
    def __init__(self, project, filename, facades, migration_paths):
        self.project = project
        self.filename = filename
        self.facades = facades
        self.migration_paths = migration_paths
        self.migrations = {}

    def module(self, declarations):
        self.declarations = ast.Module(body=declarations, type_ignores=[])
        fastapi = {part.asname or part.name for item in declarations
                   if isinstance(item, ast.ImportFrom) and item.module == "fastapi" and not item.level
                   for part in item.names if part.name == "FastAPI"}
        self.lifespans = {name(keyword.value) for item in declarations if assigned(item)
                          if (constructor := call(item.value)) and name(constructor.func) in fastapi
                          for keyword in constructor.keywords if keyword.arg == "lifespan"}
        for item in declarations:
            if isinstance(item, ast.AsyncFunctionDef):
                self.read_migrations(item)
        result = []
        for item in declarations:
            if isinstance(item, ast.AsyncFunctionDef):
                if item.name in self.migrations:
                    record, body = self.migrations[item.name]
                    result.append(record)
                    item.body = body
                self.function(item)
            result.append(item)
        if self.migrations:
            result.insert(0, ast.parse(f"from pydantic import BaseModel as {PREFIX}Base").body[0])
        return result

    def function(self, node):
        if node.returns is None and not any(isinstance(n, ast.Return) and n.value is not None for n in ast.walk(node)):
            node.returns = expr("None")
        # A query parameter with a concrete default has no wire representation
        # for Python None. Preserve its validated scalar layout through calls.
        if node.decorator_list and any(isinstance(x, ast.Call) for x in node.decorator_list):
            for arg, default in zip(node.args.args[len(node.args.args) - len(node.args.defaults):], node.args.defaults):
                annotation = arg.annotation
                if (isinstance(annotation, ast.Subscript) and text(annotation.value) in {"Optional", "typing.Optional"}
                        and text(annotation.slice) == "int" and const(default, int) is not None):
                    arg.annotation = expr("int")
        if node.name in self.lifespans and len(node.body) >= 2:
            # The host owns the application's pool. Only its terminal
            # disconnect can be normalized into the lifespan cleanup edge.
            yielded, shutdown = node.body[-2:]
            close = await_call(shutdown.value) if isinstance(shutdown, ast.Expr) else None
            pool = self.facades.get(receiver(close)) if close else None
            if (pool and close.func.attr == pool[0].close and not close.args and not close.keywords
                    and isinstance(yielded, ast.Expr) and isinstance(yielded.value, ast.Yield)
                    and yielded.value.value is None):
                node.body[-2:] = [ast.copy_location(
                    ast.Try(body=[yielded], handlers=[], orelse=[], finalbody=[shutdown]), yielded)]
        original_names = [item for item in ast.walk(node) if isinstance(item, ast.Name)]
        self.row_uses = set()
        self.rows = {}
        self.batches = {}
        self.batch_names = set()
        self.batch_uses = set()
        self.sql = {}
        self.record_lists = {}
        self.connections = set()
        self.transaction = False
        node.body = self.suite(node.body)
        if self.batches:
            fail(self.filename, next(iter(self.batches.values())), "unused or escaping asyncpg batch")
        for item in original_names:
            if item.id in self.batch_names and item not in self.batch_uses:
                fail(self.filename, item, "PostgreSQL batch escapes its executemany call")
        if node.name not in self.migrations:
            for item in original_names:
                if item.id in self.rows and item not in self.row_uses:
                    fail(self.filename, item, "PostgreSQL result escapes its typed row operation")

    def origin(self, statement, code):
        return [ast.copy_location(node, statement) for node in ast.parse(code).body]

    def suite(self, statements):
        output = []
        for index, stmt in enumerate(statements):
            target = assigned(stmt)
            if target and isinstance(stmt.value, ast.ListComp) and isinstance(stmt.value.elt, ast.Tuple):
                following = statements[index + 1] if index + 1 < len(statements) else None
                batch = (await_call(following.body[0].value)
                         if isinstance(following, ast.AsyncWith) and len(following.body) == 1
                         and isinstance(following.body[0], ast.Expr) else None)
                if (batch is None or not isinstance(batch.func, ast.Attribute)
                        or batch.func.attr != "executemany" or len(batch.args) != 2
                        or name(batch.args[1]) != target):
                    fail(self.filename, stmt, "batch projection must directly precede its PostgreSQL lease")
            output.extend(self.statement(stmt))
        return output

    def pool(self, function):
        if not isinstance(function, ast.Attribute) or function.attr != "acquire":
            return False
        base = function.value
        return (isinstance(base, ast.Attribute) and name(base.value) in self.facades and
                self.facades[name(base.value)][0].pool == base.attr)

    def context(self, stmt):
        if len(stmt.items) != 1 or not (manager := call(stmt.items[0].context_expr)) or manager.args or manager.keywords:
            fail(self.filename, stmt, "unsupported asyncpg context manager")
        local = name(stmt.items[0].optional_vars)
        if self.pool(manager.func) and local and not self.connections:
            if any(isinstance(node, (ast.Break, ast.Continue, ast.Try, ast.TryStar)) for node in ast.walk(stmt)):
                fail(self.filename, stmt, "unsupported control flow inside an asyncpg lease")
            body_tree = ast.Module(body=stmt.body, type_ignores=[])
            unshadowed(self.filename, body_tree, {local}, set())
            receivers = {node.func.value for node in ast.walk(body_tree)
                         if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
                         and node.func.attr in {"transaction", "execute", "fetch", "fetchrow", "fetchval", "executemany"}}
            for item in ast.walk(body_tree):
                if isinstance(item, ast.Name) and item.id == local and item not in receivers:
                    fail(self.filename, item, "PostgreSQL connection escapes its lease")
            self.connections.add(local)
            body = self.suite(stmt.body)
            self.connections.remove(local)
            return self.origin(stmt, await_op("acquire", "10.0")) + self.release_before_return(stmt, body)
        if (receiver(manager) in self.connections and manager.func.attr == "transaction" and
                not local and stmt.items[0].optional_vars is None and not self.transaction):
            if any(isinstance(item, (ast.Return, ast.Break, ast.Continue)) for item in ast.walk(stmt)):
                fail(self.filename, stmt, "transaction exits require an explicit terminal control path")
            self.transaction = True
            body = self.suite(stmt.body)
            self.transaction = False
            return self.transaction_scope(stmt, body)
        fail(self.filename, stmt, "unresolved asyncpg lease or transaction")

    def release_before_return(self, stmt, body, *, release_at_end=True):
        release = await_op("release", "3.0")
        result, exits = [], False
        for item in body:
            if isinstance(item, ast.For) and any(isinstance(node, ast.Return) for node in ast.walk(item)):
                fail(self.filename, item, "return inside a leased SQL loop is unsupported")
            if isinstance(item, ast.If):
                for key in ("body", "orelse"):
                    setattr(item, key, self.release_before_return(stmt, getattr(item, key), release_at_end=False))
                # Branches without return still hold the lease.
            if isinstance(item, ast.Return):
                if item.value is not None and not (isinstance(item.value, ast.Constant) and item.value.value is None):
                    temporary = PREFIX + "return"
                    result.extend(self.origin(item, f"{temporary} = {text(item.value)}"))
                    item.value = expr(temporary)
                result.extend(self.origin(item, release))
                exits = True
            result.append(item)
        return result if exits or not release_at_end else result + self.origin(stmt, release)

    def transaction_scope(self, stmt, body):
        # SQL failure and cancellation leave the lease with the terminal
        # request/lifespan cleanup. The host drains or retires it before the
        # Native frame is released. Normal exits explicitly commit.
        return (self.origin(stmt, await_op("begin", "10.0")) + body
                + self.origin(stmt, await_op("commit", "10.0")))

    def statement(self, stmt):
        if isinstance(stmt, ast.AsyncWith):
            return self.context(stmt)
        local = assigned(stmt)
        value = stmt.value if isinstance(stmt, (ast.Expr, ast.Assign)) else None
        operation = await_call(stmt.value if isinstance(stmt, ast.AnnAssign) else value)
        if isinstance(stmt, ast.AnnAssign) and operation and receiver(operation) in self.connections:
            if operation.func.attr != "fetchval":
                fail(self.filename, stmt, "only asyncpg fetchval supports an annotated assignment")
            return self.query(stmt, operation, name(stmt.target))
        if operation is not None:
            base = receiver(operation)
            if base in self.facades:
                facade, opening, closing = self.facades[base]
                if operation.args or operation.keywords or local:
                    fail(self.filename, stmt, "PostgreSQL singleton lifecycle methods take no arguments")
                chosen = {facade.acquire: opening, facade.close: closing}.get(operation.func.attr)
                if chosen is None:
                    fail(self.filename, stmt, "unsupported PostgreSQL singleton method")
                return self.origin(stmt, f"await {chosen}()")
            if base in self.connections:
                return self.query(stmt, operation, local)
        if local and isinstance(value, ast.ListComp):
            if isinstance(value.elt, ast.Tuple):
                self.batches[local] = value
                self.batch_names.add(local)
                self.batch_uses.add(stmt.targets[0])
                return []
            return self.project_rows(stmt, local, value)
        if local and isinstance(value, ast.Constant) and isinstance(value.value, str):
            self.sql[local] = value.value
        if local and operation and isinstance(operation.func, ast.Name) and operation.func.id in self.migrations:
            self.record_lists[local] = self.migrations[operation.func.id][0].name
        if isinstance(stmt, ast.If):
            test = stmt.test
            if (isinstance(test, ast.Compare) and name(test.left) in self.rows and self.rows[name(test.left)] == "one"
                    and len(test.ops) == 1 and len(test.comparators) == 1 and isinstance(test.comparators[0], ast.Constant)
                    and test.comparators[0].value is None and isinstance(test.ops[0], (ast.Is, ast.IsNot))):
                self.row_uses.add(test.left)
                stmt.test = expr(f"{name(test.left)} {'==' if isinstance(test.ops[0], ast.Is) else '!='} 0")
            stmt.body, stmt.orelse = self.suite(stmt.body), self.suite(stmt.orelse)
        elif isinstance(stmt, ast.Try):
            if any(isinstance(sub, ast.AsyncWith) for sub in ast.walk(stmt)):
                fail(self.filename, stmt, "exception recovery around a PostgreSQL lease is unsupported")
            stmt.body, stmt.orelse, stmt.finalbody = map(self.suite, (stmt.body, stmt.orelse, stmt.finalbody))
            for handler in stmt.handlers:
                handler.body = self.suite(handler.body)
        elif isinstance(stmt, ast.For):
            if name(stmt.iter) in self.record_lists:
                for node in ast.walk(ast.Module(body=stmt.body, type_ignores=[])):
                    if (isinstance(node, ast.Subscript) and name(node.value) == name(stmt.target)
                            and const(node.slice, str) is not None):
                        # Migration records are compiler-typed fixed-field values.
                        node._pyr_record = const(node.slice, str)
            stmt.body, stmt.orelse = self.suite(stmt.body), self.suite(stmt.orelse)
        return [self.row_fields(stmt)]

    def query(self, stmt, invoke, target):
        if invoke.keywords or not invoke.args or any(isinstance(arg, ast.Starred) for arg in invoke.args):
            fail(self.filename, invoke, "Native asyncpg operations require positional SQL and values")
        sql, *args = invoke.args
        args = [self.row_fields(arg) for arg in args]
        method = invoke.func.attr
        if method == "executemany" and target is None and len(args) == 1 and name(args[0]) in self.batches:
            batch = self.batches.pop(name(args[0]))
            if len(batch.generators) != 1:
                fail(self.filename, batch, "executemany requires a single closed row comprehension")
            row = batch.generators[0]
            if row.is_async or row.ifs or not name(row.target) or not all(
                isinstance(field, ast.Attribute) and name(field.value) == name(row.target) for field in batch.elt.elts
            ):
                fail(self.filename, batch, "executemany rows must select validated model fields")
            self.batch_uses.update((invoke.args[1], row.target))
            self.batch_uses.update(field.value for field in batch.elt.elts)
            # The comprehension binds only its projection. Keep its iterable
            # and the SQL expression in the surrounding Python scope.
            item = f"{PREFIX}batch_row_{batch.lineno}_{batch.col_offset}"
            values = [f"{item}.{field.attr}" for field in batch.elt.elts]
            body = self.origin(stmt, f"for {item} in {text(row.iter)}:\n    " +
                               await_op("execute", text(sql), "10.0", *values))
            return body if self.transaction else self.transaction_scope(stmt, body)
        if method == "execute":
            if target is not None:
                fail(self.filename, stmt, "asyncpg command tags are unsupported")
            sql = self.row_fields(sql)
            value = const(sql, str) or self.sql.get(name(sql), "")
            first = value.upper().split()[:2]
            schema = (not args and (first == ["CREATE", "TABLE"]
                        or isinstance(sql, ast.Attribute) and getattr(sql, "_pyr_sql", False)))
            return self.origin(stmt, (f"{target} = " if target else "") +
                               await_op("execute_schema" if schema else "execute", text(sql), "10.0", *map(text, args)))
        if method == "fetchval":
            annotation = stmt.annotation if isinstance(stmt, ast.AnnAssign) else None
            if isinstance(annotation, ast.BinOp) and isinstance(annotation.op, ast.BitOr):
                left, right = annotation.left, annotation.right
                if isinstance(left, ast.Constant) and left.value is None:
                    left, right = right, left
                if isinstance(right, ast.Constant) and right.value is None:
                    kind = {"int": "int", "bool": "bool", "str": "text"}.get(name(left))
                    if kind and target:
                        stmt.value = ast.copy_location(
                            expr(await_op(f"fetchval_{kind}", text(self.row_fields(sql)), "10.0", *map(text, args))),
                            invoke,
                        )
                        return [stmt]
            fail(self.filename, stmt, "asyncpg fetchval requires an annotated local of type int | None, bool | None or str | None")
        if method in {"fetch", "fetchrow"} and target:
            if target in self.rows:
                fail(self.filename, stmt, "cannot rebind an existing PostgreSQL result")
            self.rows[target] = "one" if method == "fetchrow" else "many"
            self.row_uses.add(stmt.targets[0])
            return self.origin(stmt, f"{target} = " + await_op(
                "fetch_row" if method == "fetchrow" else "fetch_rows", text(sql), "10.0", *map(text, args)))
        fail(self.filename, invoke, f"unsupported asyncpg operation {method}")

    def row_fields(self, tree):
        enclosing = self
        class Fields(ast.NodeTransformer):
            def visit_Subscript(self, node):
                key = const(node.slice, str)
                source = name(node.value)
                if key is not None and hasattr(node, "_pyr_record"):
                    attr = ast.Attribute(value=node.value, attr=key, ctx=node.ctx)
                    attr._pyr_sql = True
                    return ast.copy_location(attr, node)
                if key is not None and enclosing.rows.get(source) == "one" and isinstance(node.ctx, ast.Load):
                    enclosing.row_uses.add(node.value)
                    return ast.copy_location(expr(await_op("row_text", source, "0", repr(key))), node)
                return self.generic_visit(node)
        return Fields().visit(tree)

    def project_rows(self, stmt, variable, comp):
        if len(comp.generators) != 1 or not isinstance(comp.elt, ast.Call):
            fail(self.filename, stmt, "Native result comprehension requires one direct model constructor")
        generator = comp.generators[0]
        source = name(generator.iter)
        if source not in self.rows or generator.ifs or generator.is_async or not name(generator.target):
            fail(self.filename, comp, "unsupported PostgreSQL row iteration")
        self.row_uses.add(generator.iter)
        row = name(generator.target)
        index = PREFIX + "index"
        class Fields(ast.NodeTransformer):
            def visit_Subscript(self, node):
                key = const(node.slice, str)
                if name(node.value) == row and key is not None:
                    return expr(await_op("row_text", source, index, repr(key)))
                return self.generic_visit(node)
        item = Fields().visit(comp.elt)
        return self.origin(stmt, f"{variable}: list[{text(item.func)}] = []\n"
                           f"for {index} in range({await_op('row_count', source)}):\n"
                           f"    {variable}.append({text(item)})\n{await_op('drop_rows', source)}")

    def read_migrations(self, function):
        # A directory-backed migration selection can be specialized only when
        # every file operation and subsequent sort/filter is statically known.
        shape = function.body
        candidates = [stmt for stmt in shape if isinstance(stmt, ast.For)
                      and isinstance(stmt.iter, ast.Call) and isinstance(stmt.iter.func, ast.Attribute)
                      and stmt.iter.func.attr == "iterdir"]
        if not candidates:
            return
        if len(candidates) != 1 or len(shape) != 7:
            fail(self.filename, candidates[0], "unsupported static migration selection")
        init, loop, sql, context, selected, ordered, result = shape
        if not isinstance(context, ast.AsyncWith) or len(context.body) != 2:
            fail(self.filename, context, "expected a fetch and version projection inside the migration lease")
        fetch, applied = context.body
        context.body = [fetch]
        entries, path_var = assigned(init), name(loop.target) if isinstance(loop, ast.For) else None
        directory = call(loop.iter.func.value) if loop is candidates[0] else None
        if not (entries and path_var and isinstance(init.value, ast.List) and not init.value.elts
                and directory and text(directory.func) in self.migration_paths and len(directory.args) == 1
                and not directory.keywords and not loop.iter.args and not loop.iter.keywords and not loop.orelse
                and isinstance(context, ast.AsyncWith) and isinstance(result, ast.Return) and name(result.value) == entries):
            fail(self.filename, loop, "migration files require a deterministic relative Path scan")
        paths = {text(directory.func).split(".")[0]}
        allowed = {part for item in self.declarations.body if isinstance(item, (ast.Import, ast.ImportFrom))
                   and (isinstance(item, ast.Import) or item.module == "pathlib" and not item.level)
                   for part in item.names if part.name in {"pathlib", "Path"}}
        unshadowed(self.filename, self.declarations, paths | {"int", "sorted"}, allowed)
        folder = const(directory.args[0], str)
        if not folder or Path(folder).is_absolute() or ".." in Path(folder).parts:
            fail(self.filename, directory, "migration directory must be inside the project")
        root = self.project.root / folder
        if not root.is_dir() or not root.resolve().is_relative_to(self.project.root):
            fail(self.filename, directory, "migration directory is unavailable")
        if len(loop.body) < 4:
            fail(self.filename, loop, "unsupported migration file collection")
        check, row_init, *writes, append = loop.body
        row = assigned(row_init)
        original_append = call(append.value, f"{entries}.append") if isinstance(append, ast.Expr) else None
        if not (isinstance(check, ast.If) and text(check.test) == f"not {path_var}.is_file()"
                and len(check.body) == 1 and isinstance(check.body[0], ast.Continue) and not check.orelse
                and row and isinstance(row_init.value, ast.Dict) and not row_init.value.keys
                and original_append and len(original_append.args) == 1 and name(original_append.args[0]) == row
                and not original_append.keywords):
            fail(self.filename, loop, "unsupported migration file collection body")
        fields = {}
        for write in writes:
            target = write.targets[0] if isinstance(write, ast.Assign) and len(write.targets) == 1 else None
            key = const(target.slice, str) if isinstance(target, ast.Subscript) and name(target.value) == row else None
            if not key or not key.isidentifier() or key in fields:
                fail(self.filename, write, "migration metadata requires unique literal field names")
            field = text(write.value)
            if field == f"{path_var}.name":
                fields[key] = "name"
            elif field == f"{path_var}.read_text()":
                fields[key] = "sql"
            elif field == f"int({path_var}.name.split('_')[0])":
                fields[key] = "version"
            else:
                fail(self.filename, write, "unsupported static migration metadata expression")
        if sorted(fields.values()) != ["name", "sql", "version"]:
            fail(self.filename, loop, "migration requires a name, SQL text and a numeric version")
        version = next(key for key, role in fields.items() if role == "version")
        if not (assigned(applied) and isinstance(applied.value, ast.ListComp) and len(applied.value.generators) == 1
                and isinstance(applied.value.elt, ast.Subscript) and const(applied.value.elt.slice, str) is not None
                and assigned(selected) == entries and isinstance(selected.value, ast.ListComp)
                and len(selected.value.generators) == 1 and assigned(ordered) == entries):
            fail(self.filename, applied, "unsupported applied migration query and filter")
        observed, filter_ = applied.value.generators[0], selected.value.generators[0]
        sorting = call(ordered.value, "sorted")
        filter_item = name(filter_.target)
        if (not name(observed.target) or name(applied.value.elt.value) != name(observed.target)
                or observed.ifs or observed.is_async or not assigned(fetch) or name(observed.iter) != assigned(fetch)
                or filter_.is_async or name(filter_.iter) != entries or name(selected.value.elt) != filter_item
                or len(filter_.ifs) != 1 or text(filter_.ifs[0]) != f"{filter_item}[{version!r}] not in {assigned(applied)}"
                or sorting is None or [name(arg) for arg in sorting.args] != [entries]
                or len(sorting.keywords) != 1 or sorting.keywords[0].arg != "key"):
            fail(self.filename, selected, "migration filter and sort must use its numeric version")
        key = sorting.keywords[0].value
        if (not isinstance(key, ast.Lambda) or len(key.args.args) != 1
                or text(key.body) != f"{key.args.args[0].arg}[{version!r}]"):
            fail(self.filename, ordered, "migration sort must use its numeric version")
        rows, versions = [], set()
        for path in root.iterdir():
            if not path.is_file():
                continue
            if path.is_symlink() or path.suffix != ".sql":
                fail(self.filename, loop, "migration scan requires regular SQL files")
            data = path.read_bytes()
            if len(data) > 65536 or len(rows) >= 128:
                fail(self.filename, loop, "too many migrations or SQL file exceeds 64 KiB")
            try:
                number = int(path.name.split("_")[0])
                content = data.decode().replace("\r\n", "\n").replace("\r", "\n")
            except (UnicodeError, ValueError) as error:
                fail(self.filename, loop, f"invalid migration {path.name!r}: {error}")
            if number in versions or not 0 <= number <= 2147483647:
                fail(self.filename, loop, "migration version must be unique and fit PostgreSQL integer")
            versions.add(number)
            self.project.inputs[path] = sha256(data).hexdigest()
            values = {"version": number, "name": path.name, "sql": content}
            rows.append((number, [values[role] for role in fields.values()]))
        class_name = PREFIX + function.name + "_entry"
        record = ast.parse(f"class {class_name}({PREFIX}Base):\n" +
                           "\n".join(f"    {key}: {'int' if role == 'version' else 'str'}" for key, role in fields.items())).body[0]
        column = const(applied.value.elt.slice, str)
        database_rows = name(observed.iter)
        record_values = [f"{class_name}(" + ", ".join(f"{k}={v!r}" for k,v in zip(fields, values, strict=True)) + ")"
                         for _, values in sorted(rows)]
        init = ast.parse(f"{PREFIX}files: list[{class_name}] = [{', '.join(record_values)}]\n"
                         f"{entries}: list[{class_name}] = []").body
        native = ast.parse(f"""
for {PREFIX}file in {PREFIX}files:
    {PREFIX}pending = True
    for {PREFIX}i in range({await_op('row_count', database_rows)}):
        {PREFIX}version = {await_op('row_int', database_rows, PREFIX+'i', repr(column))}
        if {PREFIX}version == {PREFIX}file.{version}:
            {PREFIX}pending = False
            break
    if {PREFIX}pending:
        {entries}.append({PREFIX}file)
{await_op('drop_rows', database_rows)}
return {entries}
""").body
        function.returns = expr(f"list[{class_name}]")
        self.migrations[function.name] = (record, [*init, sql, context, *native])
