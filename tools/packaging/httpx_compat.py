"""Lower finite HTTPX contexts into compiler-owned Native HTTP calls."""

import ast
from copy import copy
import json
from urllib.parse import urlsplit

from asyncpg_compat import bindings
from model_schema import DeclarationError, Location


PREFIX = "__pyr_http_"
MODULE = "pyrustc_http"
OPERATIONS = frozenset({"open", "get", "post", "close", "json", "raise_response", "environment", "environment_optional"})


def name(node):
    return node.id if isinstance(node, ast.Name) else None


def target(statement):
    return name(statement.targets[0]) if isinstance(statement, ast.Assign) and len(statement.targets) == 1 else None


def fail(file, node, message):
    raise DeclarationError(Location(file, node.lineno, node.col_offset + 1), message)


def call_text(node):
    return ast.unparse(node)


def await_call(operation, *arguments):
    return f"await {PREFIX}{operation}({', '.join(arguments)})"


def startup_settings(tree):
    imported = {}
    declared = {}
    for node in tree.body:
        if isinstance(node, ast.Import):
            imported.update({(alias.asname or "os"): alias for alias in node.names if alias.name == "os"})
        elif isinstance(node, (ast.Assign, ast.AnnAssign)):
            variable = node.target if isinstance(node, ast.AnnAssign) else (
                node.targets[0] if len(node.targets) == 1 else None)
            value = node.value
            if name(variable) is None:
                continue
            if (isinstance(value, ast.Subscript)
                    and isinstance(value.value, ast.Attribute) and value.value.attr == "environ"):
                module, key, optional = name(value.value.value), value.slice, False
            elif (isinstance(value, ast.Call) and isinstance(value.func, ast.Attribute)
                  and value.func.attr == "getenv" and len(value.args) == 1 and not value.keywords):
                module, key, optional = name(value.func.value), value.args[0], True
            else:
                continue
            if module in imported and isinstance(key, ast.Constant) and type(key.value) is str:
                declared[name(variable)] = (variable, module, key.value, optional)
    for identifier, node in bindings(tree):
        if identifier in imported and node is not imported[identifier]:
            del imported[identifier]
        if identifier in declared and node is not declared[identifier][0]:
            del declared[identifier]
    return {label: (key, optional) for label, (_, module, key, optional) in declared.items() if module in imported}


def own_settings(function, body, settings, file):
    # Leave lexical locals alone, even when their declarations never execute.
    locals_ = {identifier for identifier, _ in bindings(function)}
    for statement in ast.walk(function):
        if isinstance(statement, (ast.Global, ast.Nonlocal)) and set(statement.names) & settings.keys():
            fail(file, statement, "Native HTTPX does not support scope declarations for captured settings")
    visible = settings.keys() - locals_
    reads = sorted({node.id for statement in body for node in ast.walk(statement)
                    if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load) and node.id in visible})
    if not reads:
        return body
    aliases = {label: f"{PREFIX}setting_{index}" for index, label in enumerate(reads)}

    class Settings(ast.NodeTransformer):
        def visit_Name(self, node):
            if isinstance(node.ctx, ast.Load) and node.id in aliases:
                return ast.copy_location(ast.Name(id=aliases[node.id], ctx=ast.Load()), node)
            return node

    transformer = Settings()
    optional_names = {alias for label, alias in aliases.items() if settings[label][1]}
    rewritten = []
    for statement in body:
        statement = transformer.visit(statement)
        # A terminal guard composed solely of local string tests can make
        # absence explicit before testing for empty text. Both take the
        # same original exit, and these local reads have no side effects.
        if (isinstance(statement, ast.If) and not statement.orelse and len(statement.body) == 1
                and isinstance(statement.body[0], (ast.Raise, ast.Return))):
            tests = (statement.test.values if isinstance(statement.test, ast.BoolOp)
                     and isinstance(statement.test.op, ast.Or) else [statement.test])
            if all(isinstance(test, ast.UnaryOp) and isinstance(test.op, ast.Not)
                   and isinstance(test.operand, ast.Name) for test in tests):
                for test in tests:
                    if test.operand.id in optional_names:
                        missing = copy(statement)
                        missing.test = ast.parse(f"{test.operand.id} is None", mode="eval").body
                        rewritten.append(missing)
        rewritten.append(statement)
    preamble = []
    for label, alias in aliases.items():
        key, optional = settings[label]
        operation = "environment_optional" if optional else "environment"
        read = await_call(operation, repr(key))
        preamble.extend(Scope.parse(function, f"{alias} = {read}"))
    return preamble + rewritten


class Scope:
    def __init__(self, file, client, session, exceptions):
        self.file = file
        self.client = client
        self.session = str(session)
        self.exceptions = exceptions
        self.responses = set()
        self.uses = set()

    def options(self, call, allowed):
        result = {}
        for word in call.keywords:
            if word.arg not in allowed or word.arg in result:
                fail(self.file, word, "unsupported or repeated Native HTTPX keyword")
            result[word.arg] = word.value
        return result

    def reply(self, expression):
        if (isinstance(expression, ast.Call) and isinstance(expression.func, ast.Attribute)
                and name(expression.func.value) in self.responses and expression.func.attr == "json"):
            if expression.args or expression.keywords:
                fail(self.file, expression, "Native HTTPX response.json() takes no options")
            self.uses.add(expression.func.value)
            return await_call("json", name(expression.func.value))
        return None

    def status(self, expression):
        if (isinstance(expression, ast.Attribute) and name(expression.value) in self.responses
                and expression.attr == "status_code"):
            self.uses.add(expression.value)
            response = name(expression.value)
            return f"({response}[0] * 256 + {response}[1])"
        return None

    def request(self, statement, call, parameters):
        result = target(statement)
        if result is None or result in self.responses or len(call.args) != 1 or call.func.attr not in {"get", "post"}:
            fail(self.file, statement, "Native HTTPX requires a fresh response variable and one GET or POST URL")
        options = self.options(call, {"params", "headers", "content", "json"})
        if isinstance(call.args[0], ast.Constant) and type(call.args[0].value) is str:
            try:
                url = urlsplit(call.args[0].value)
            except ValueError:
                fail(self.file, call.args[0], "Native HTTPX requires a valid absolute HTTP(S) URL")
            if url.scheme not in {"http", "https"} or url.hostname is None or url.username or url.password:
                fail(self.file, call.args[0], "Native HTTPX requires an absolute HTTP(S) URL without credentials")
        query = options.get("params")
        values = []
        keys = []
        if isinstance(query, ast.Name) and query.id in parameters:
            self.uses.add(query)
            keys, values = parameters[query.id]
        elif query is not None:
            keys, nodes = self.mapping(query)
            values = [call_text(node) for node in nodes]
        headers = []
        if "headers" in options:
            names, nodes = self.mapping(options["headers"])
            for header, node in zip(names, nodes, strict=True):
                if header.lower() in {"authorization", "proxy-authorization", "cookie", "x-api-key"}:
                    fail(self.file, node, "credential headers are outside the static Native HTTPX header profile")
                if not isinstance(node, ast.Constant) or type(node.value) is not str:
                    fail(self.file, node, "Native HTTPX headers require literal text values")
                headers.append((header, node.value))
        arguments = [self.session, call_text(call.args[0]), repr(json.dumps(keys if query is not None else None)),
                     repr(json.dumps(headers))]
        if call.func.attr == "post":
            if "content" in options and "json" in options:
                fail(self.file, call, "Native HTTPX POST accepts one body form")
            content = call_text(options["content"]) if "content" in options else repr("")
            if "json" in options:
                try:
                    json_value = ast.literal_eval(options["json"])
                    if json_value is not None:
                        content = repr(json.dumps(json_value, ensure_ascii=False,
                                                  allow_nan=False, separators=(",", ":")))
                except (ValueError, TypeError, SyntaxError):
                    fail(self.file, options["json"], "Native HTTPX requires a static JSON request body")
                if json_value is not None and not any(key.lower() == "content-type" for key, _ in headers):
                    headers.append(("content-type", "application/json"))
                    arguments[3] = repr(json.dumps(headers))
            arguments.append(content)
        elif "content" in options or "json" in options:
            fail(self.file, call, "Native HTTPX GET has no request body")
        if len(arguments) + len(values) > 10:
            fail(self.file, call, "too many Native HTTPX query arguments")
        self.responses.add(result)
        self.uses.update((call.func.value, statement.targets[0]))
        return self.parse(statement, f"{result} = {await_call(call.func.attr, *arguments, *values)}")

    def mapping(self, node):
        if not isinstance(node, ast.Dict):
            fail(self.file, node, "Native HTTPX requires a statically keyed mapping")
        keys = []
        for key in node.keys:
            if not isinstance(key, ast.Constant) or type(key.value) is not str or key.value in keys:
                fail(self.file, node, "Native HTTPX mapping keys must be distinct literal strings")
            keys.append(key.value)
        return keys, node.values

    @staticmethod
    def parse(origin, code):
        return [ast.copy_location(node, origin) for node in ast.parse(code).body]

    def suite(self, statements, parameters, allow_requests=True):
        result = []
        for statement in statements:
            if isinstance(statement, ast.Assign) and isinstance(statement.value, ast.Await):
                call = statement.value.value
                if isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute) and name(call.func.value) == self.client:
                    if not allow_requests:
                        fail(self.file, call, "Native HTTPX response declarations must have one unconditional scope")
                    result.extend(self.request(statement, call, parameters))
                    continue
            if isinstance(statement, ast.If):
                if isinstance(statement.test, ast.Compare):
                    test = statement.test
                    if status := self.status(test.left):
                        test.left = ast.parse(status, mode="eval").body
                statement.body = self.suite(statement.body, parameters, allow_requests=False)
                statement.orelse = self.suite(statement.orelse, parameters, allow_requests=False)
            if isinstance(statement, ast.Return):
                value = self.reply(statement.value)
                if value is not None:
                    local = f"{PREFIX}return_{statement.lineno}_{statement.col_offset}"
                    result.extend(self.parse(statement, f"{local} = {value}"))
                    statement.value = ast.Name(id=local, ctx=ast.Load())
                result.extend(self.parse(statement, await_call("close", self.session)))
            if (isinstance(statement, ast.Raise) and isinstance(statement.exc, ast.Call)
                    and call_text(statement.exc.func) in self.exceptions):
                call = statement.exc
                options = {item.arg: item.value for item in call.keywords}
                status, detail = self.status(options.get("status_code")), self.reply(options.get("detail"))
                if status is not None or detail is not None:
                    if status is None or detail is None or call.args or len(call.keywords) != 2 or statement.cause:
                        fail(self.file, statement, "expected Native HTTPX response status and JSON exception detail")
                    result.extend(self.parse(statement, await_call("raise_response", status, detail)))
                    # The typed operation always fails. Keep a terminator for
                    # ordinary reachability and response shape analysis.
                    result.extend(self.parse(statement, "raise ValueError"))
                    continue
            result.append(statement)
        return result


def lower(file, tree, original, *, system_os=True):
    constructors = set()
    exceptions = set()
    imports = set()
    import_sites = set()
    exception_sites = set()
    for node in tree.body:
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name == "httpx":
                    constructors.add(f"{alias.asname or alias.name}.AsyncClient")
                    import_sites.add(alias)
                    imports.add(node)
                if alias.name == "fastapi":
                    exceptions.add(f"{alias.asname or alias.name}.HTTPException")
                    exception_sites.add(alias)
        elif isinstance(node, ast.ImportFrom) and not node.level:
            if node.module == "httpx":
                if len(node.names) != 1 or node.names[0].name != "AsyncClient":
                    fail(file, node, "Native HTTPX supports importing AsyncClient")
                alias = node.names[0]
                constructors.add(alias.asname or alias.name)
                import_sites.add(alias)
                imports.add(node)
            elif node.module == "fastapi":
                for alias in node.names:
                    if alias.name == "HTTPException":
                        exceptions.add(alias.asname or alias.name)
                        exception_sites.add(alias)
    for identifier, node in bindings(tree):
        if identifier.startswith(PREFIX):
            fail(file, node, "reserved Native HTTPX identifier")
    if not constructors:
        return original, False
    references = {ctor.split(".")[0] for ctor in constructors}
    exception_references = {label.split(".")[0] for label in exceptions}
    for identifier, node in bindings(tree):
        if identifier in references and node not in import_sites:
            fail(file, node, f"cannot rebind a Native HTTPX import {identifier!r}")
        if identifier in exception_references and node not in exception_sites:
            fail(file, node, f"cannot rebind a Native HTTPX exception import {identifier!r}")
    for node in imports:
        if isinstance(node, ast.Import) and len(node.names) != 1:
            fail(file, node, "import HTTPX on its own line for Native lowering")
    original_nodes = tuple(ast.walk(tree))
    settings = startup_settings(tree) if system_os else {}
    accepted = set()
    count = 0
    for function in tree.body:
        if not isinstance(function, ast.AsyncFunctionDef):
            continue
        output = []
        saved = {}
        function_nodes = tuple(ast.walk(function))
        used_locals = set()
        first_context = count
        for statement in function.body:
            local = target(statement)
            if local and isinstance(statement.value, ast.Dict):
                saved[local] = statement
            elif local:
                saved.pop(local, None)
            if not isinstance(statement, ast.AsyncWith) or len(statement.items) != 1:
                output.append(statement)
                continue
            item = statement.items[0]
            manager = item.context_expr
            if not isinstance(manager, ast.Call) or call_text(manager.func) not in constructors:
                output.append(statement)
                continue
            if manager.args or name(item.optional_vars) is None or count == 16:
                fail(file, statement, "expected one bounded Native HTTPX context with a local client")
            if any(isinstance(node, (ast.For, ast.While, ast.Try, ast.TryStar, ast.AsyncWith, ast.With,
                                    ast.AsyncFunctionDef, ast.FunctionDef, ast.Lambda)) for root in statement.body for node in ast.walk(root)):
                fail(file, statement, "unsupported nested control flow inside a Native HTTPX context")
            count += 1
            scope = Scope(file, name(item.optional_vars), count - 1, exceptions)
            options = scope.options(manager, {"timeout", "trust_env", "follow_redirects", "verify"})
            timeout = options.get("timeout", ast.Constant(5.0))
            if not isinstance(timeout, ast.Constant) or type(timeout.value) not in {int, float} or not 0 < timeout.value <= 300:
                fail(file, manager, "Native HTTPX timeout requires a literal in (0, 300]")
            static = {}
            for option, default in (("trust_env", True), ("follow_redirects", False), ("verify", True)):
                value = options.get(option, ast.Constant(default))
                if not isinstance(value, ast.Constant) or type(value.value) is not bool or (option == "verify" and not value.value):
                    fail(file, manager, "Native HTTPX requires verified TLS and literal boolean client options")
                static[option] = value.value
            params = {}
            for root in statement.body:
                for node in ast.walk(root):
                    if isinstance(node, ast.keyword) and node.arg == "params" and name(node.value) in saved:
                        if name(node.value) in params:
                            continue
                        original_assignment = saved[name(node.value)]
                        if not output or output[-1] is not original_assignment:
                            fail(file, node, "declare the Native HTTPX query mapping immediately before its context")
                        keys, values = scope.mapping(original_assignment.value)
                        variables = [f"{PREFIX}param_{count}_{original_assignment.lineno}_{i}" for i in range(len(keys))]
                        replacement = []
                        for variable, value in zip(variables, values, strict=True):
                            replacement.extend(scope.parse(original_assignment, f"{variable} = {call_text(value)}"))
                        if original_assignment in output:
                            index = output.index(original_assignment)
                            output[index:index + 1] = replacement
                            accepted.add(original_assignment.targets[0])
                        params[name(node.value)] = (keys, variables)
            original_body = [node for root in statement.body for node in ast.walk(root)]
            output.extend(scope.parse(statement, await_call("open", scope.session, repr(timeout.value),
                                                              repr(static["trust_env"]), repr(static["follow_redirects"]))))
            output.extend(scope.suite(statement.body, params))
            if not isinstance(statement.body[-1], (ast.Return, ast.Raise)):
                output.extend(scope.parse(statement, await_call("close", scope.session)))
            for node in original_body:
                if isinstance(node, ast.Name) and node.id in ({scope.client} | scope.responses | params.keys()) and node not in scope.uses:
                    fail(file, node, "Native HTTPX client, query mapping or response escapes its supported operation")
            accepted.update(scope.uses)
            accepted.update((item.optional_vars, manager.func))
            used_locals.update({scope.client} | scope.responses | params.keys())
            if isinstance(manager.func, ast.Attribute):
                accepted.add(manager.func.value)
            for parameter in params:
                del saved[parameter]
        for node in function_nodes:
            if isinstance(node, ast.Name) and node.id in used_locals and node not in accepted:
                fail(file, node, "Native HTTPX client, query mapping or response escapes its supported operation")
        # The original declarations still run at startup. Transformed request
        # code reads process settings into owned locals instead of keeping a
        # borrowed module record through the I/O suspension.
        function.body = own_settings(function, output, settings, file) if count != first_context else output
    for node in original_nodes:
        if isinstance(node, ast.Name) and node.id in references and node not in accepted:
            fail(file, node, "HTTPX is supported through a statically resolved async client context")
    if not count:
        fail(file, next(iter(imports)), "expected a Native HTTPX async client context")
    used = {node.id.removeprefix(PREFIX) for node in ast.walk(tree)
            if isinstance(node, ast.Name) and node.id.startswith(PREFIX)} & OPERATIONS
    imported = ast.parse(f"from {MODULE} import " + ", ".join(f"{op} as {PREFIX}{op}" for op in sorted(used))).body[0]
    tree.body = [imported if node == min(imports, key=lambda node: node.lineno) else node
                 for node in tree.body if node not in imports or node == min(imports, key=lambda node: node.lineno)]
    return ast.unparse(ast.fix_missing_locations(tree)) + "\n", True
