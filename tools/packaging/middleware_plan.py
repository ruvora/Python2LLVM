"""Lower the statically supported FastAPI middleware and exception declarations."""

import ast
from http.cookies import CookieError, SimpleCookie
import json
import re


HEADER_NAME = re.compile(r"[!#$%&'*+.^_`|~0-9A-Za-z-]+")
FRAMING = {"content-length", "transfer-encoding", "connection", "upgrade", "trailer"}


def keyword_args(call, positional, allowed, scope):
    if len(call.args) > len(positional) or any(isinstance(arg, ast.Starred) for arg in call.args):
        scope.fail(call, "unsupported positional middleware or response argument")
    result = dict(zip(positional, call.args))
    for item in call.keywords:
        if item.arg not in allowed or item.arg in result:
            scope.fail(item, "unsupported or repeated middleware or response option")
        result[item.arg] = item.value
    return result


def literal(node, scope):
    try:
        return ast.literal_eval(node)
    except (ValueError, SyntaxError):
        scope.fail(node, "expected a literal middleware value")


def name(node, expected):
    return isinstance(node, ast.Name) and node.id == expected


def attribute(node, base, field):
    return isinstance(node, ast.Attribute) and name(node.value, base) and node.attr == field


def header_name(value, scope, node):
    if not isinstance(value, str) or not HEADER_NAME.fullmatch(value) or value.lower() in FRAMING:
        scope.fail(node, "invalid or transport-owned HTTP header")
    return value.lower()


def wire_text(value, scope, node):
    if not isinstance(value, str) or any(ord(ch) > 255 or ord(ch) == 127 or ord(ch) < 32 and ch != "\t" for ch in value):
        scope.fail(node, "expected a valid Latin-1 HTTP header value")
    return value


def collection(node, analyzer, scope):
    symbol = analyzer.storage_origin(node, scope)
    source = analyzer.state_sources.get(symbol)
    if source is not None:
        node, scope = source.expression, source.scope
    if not isinstance(node, (ast.List, ast.Tuple)):
        scope.fail(node, "CORS options require a static list or tuple")
    return node.elts, scope, symbol


def cors(call, analyzer, scope):
    from route_graph import StartupEnvironment

    allowed = {"allow_origins", "allow_methods", "allow_headers", "allow_credentials",
               "allow_origin_regex", "allow_private_network", "expose_headers", "max_age"}
    options = keyword_args(call, ("middleware_class",), allowed | {"middleware_class"}, scope)
    if "allow_origin_regex" in options and literal(options["allow_origin_regex"], scope) is not None:
        scope.fail(options["allow_origin_regex"], "CORS origin regex is unsupported")

    result = {}
    for key, default in (("allow_origins", []), ("allow_methods", ["GET"]),
                         ("allow_headers", []), ("expose_headers", [])):
        if key not in options:
            result[key] = default
            continue
        entries, owner, storage = collection(options[key], analyzer, scope)
        result[key] = []
        for item in entries:
            value = analyzer.value(item, owner)
            if key == "allow_origins":
                if value is None:
                    continue
                if isinstance(value, StartupEnvironment) and value.conversion == "text":
                    result[key].append({"key": value.key, "default": value.default, "required": value.required})
                    continue
            result[key].append(wire_text(value, owner, item))
        if storage is not None:
            analyzer.middleware_collections.add(storage)
    for key in ("allow_credentials", "allow_private_network"):
        value = literal(options[key], scope) if key in options else False
        if type(value) is not bool:
            scope.fail(options[key], "expected a boolean CORS option")
        result[key] = value
    age = literal(options["max_age"], scope) if "max_age" in options else 600
    if type(age) is not int or not 0 <= age <= 2**32 - 1:
        scope.fail(options["max_age"], "expected a nonnegative CORS max_age")
    result["max_age"] = age
    return {"kind": "cors", **result}


def signature(function):
    args = function.node.args
    if (len(args.args) != 2 or args.posonlyargs or args.kwonlyargs or args.defaults or args.vararg
            or args.kwarg or len(function.node.decorator_list) > 1):
        function.scope.fail(function.node, "expected a middleware or exception callable with two positional parameters")
    return tuple(arg.arg for arg in args.args)


def instance(node, analyzer, scope):
    from route_graph import External

    if type(node) is not ast.Call:
        scope.fail(node, "expected a supported response constructor")
    value = analyzer.reference(node.func, scope)
    if value not in {External("fastapi.responses.JSONResponse"), External("fastapi.responses.PlainTextResponse"),
                     External("fastapi.Response")}:
        scope.fail(node, "expected a static JSONResponse, PlainTextResponse or Response")
    return value.name


def response(node, analyzer, scope):
    from route_graph import External, HTTP_STATUS

    ctor = instance(node, analyzer, scope)
    fields = keyword_args(node, ("content", "status_code"), {"content", "status_code", "headers", "media_type"}, scope)
    status = analyzer.value(fields["status_code"], scope) if "status_code" in fields else 200
    if isinstance(status, External) and status.name.startswith("fastapi.status.HTTP_"):
        status = HTTP_STATUS.get(status.name.removeprefix("fastapi.status.HTTP_"))
    if type(status) is not int or not 200 <= status <= 599:
        scope.fail(node, "expected a static final HTTP status")
    if ctor.endswith(".JSONResponse") and "content" not in fields:
        scope.fail(node, "JSONResponse requires an explicit content argument")
    data = literal(fields["content"], scope) if "content" in fields else None
    if ctor.endswith(".JSONResponse"):
        try:
            data = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        except (TypeError, ValueError, UnicodeError):
            scope.fail(node, "response content must be a finite static JSON value")
        media = "application/json"
    else:
        if data is None:
            data = ""
        if type(data) is not str:
            scope.fail(node, "expected a static text response")
        media = "text/plain" if ctor.endswith(".PlainTextResponse") else None
    if "media_type" in fields:
        override = literal(fields["media_type"], scope)
        if override is not None:
            media = override
    if media is not None:
        media = wire_text(media, scope, node)
        if media.startswith("text/") and "charset=" not in media.lower():
            media += "; charset=utf-8"
    headers = literal(fields["headers"], scope) if "headers" in fields else {}
    if type(headers) is not dict:
        scope.fail(node, "expected a static response header mapping")
    headers = [[header_name(k, scope, node), wire_text(v, scope, node)] for k, v in headers.items()]
    if media is not None and all(k != "content-type" for k, _ in headers):
        headers.append(["content-type", media])
    if status in {204, 304} and data:
        scope.fail(node, "bodyless response statuses require empty content")
    try:
        data.encode("utf-8")
    except UnicodeEncodeError:
        scope.fail(node, "response content must encode as UTF-8")
    return {"status": status, "body": data, "headers": headers}


def request_test(expr, request, analyzer, scope):
    from route_graph import External

    if not isinstance(expr, ast.Compare) or len(expr.ops) != 1:
        scope.fail(expr, "middleware guard requires a single request header comparison")
    left, right = expr.left, expr.comparators[0]
    if (not isinstance(left, ast.Call) or not isinstance(left.func, ast.Attribute)
            or left.func.attr != "get" or not attribute(left.func.value, request, "headers")
            or len(left.args) != 1 or left.keywords):
        scope.fail(left, "middleware guard expects request.headers.get with one static header")
    key = header_name(literal(left.args[0], scope), scope, left)
    op = expr.ops[0]
    target = None
    if isinstance(right, ast.Subscript) and analyzer.reference(right.value, scope) == External("os.environ"):
        env = literal(right.slice, scope)
        if not isinstance(env, str) or not env or "=" in env or "\0" in env:
            scope.fail(right, "middleware environment keys must be static and nonempty")
        target = {"kind": "required_environment", "value": env}
    else:
        expected = literal(right, scope)
        if expected is not None:
            if key in {"authorization", "proxy-authorization"}:
                scope.fail(right, "middleware credentials must be read from the execution environment")
            target = {"kind": "literal", "value": wire_text(expected, scope, right)}
    if not (isinstance(op, (ast.Eq, ast.NotEq)) or target is None and isinstance(op, (ast.Is, ast.IsNot))):
        scope.fail(expr, "unsupported request header comparison")
    return {"header": key, "negated": isinstance(op, (ast.NotEq, ast.IsNot)), "expected": target}


def cookie(call, scope):
    fields = keyword_args(call, ("key", "value"), {
        "key", "value", "max_age", "path", "domain", "secure", "httponly", "samesite",
    }, scope)
    if "key" not in fields:
        scope.fail(call, "set_cookie requires a static cookie name")
    options = {key: literal(value, scope) for key, value in fields.items()}
    key, value = options["key"], options.get("value", "")
    if type(key) is not str or type(value) is not str:
        scope.fail(call, "expected a static cookie name and value")
    for option in ("secure", "httponly"):
        if option in options and type(options[option]) is not bool:
            scope.fail(fields[option], "expected a boolean cookie flag")
    for option in ("path", "domain", "samesite"):
        if option in options and options[option] is not None and type(options[option]) is not str:
            scope.fail(fields[option], "expected a string or None")
    if "max_age" in options and options["max_age"] is not None and type(options["max_age"]) is not int:
        scope.fail(fields["max_age"], "expected a static integer cookie age")
    jar = SimpleCookie()
    try:
        jar[key] = value
    except (CookieError, ValueError, TypeError):
        scope.fail(call, "invalid cookie name or value")
    entry = jar[key]
    same_site = options.get("samesite", "lax")
    if same_site is not None and same_site.lower() not in {"lax", "strict", "none"}:
        scope.fail(call, "unsupported cookie same-site policy")
    for argument, attr, default in (("path", "path", "/"), ("domain", "domain", None),
                                    ("max_age", "max-age", None), ("secure", "secure", False),
                                    ("httponly", "httponly", False), ("samesite", "samesite", "lax")):
        option = options.get(argument, default)
        if option is not None:
            entry[attr] = option
    return {"name": "set-cookie", "value": wire_text(entry.OutputString(), scope, call), "append": True}


def body_scope(function, *names):
    from route_graph import Scope

    enclosing = function.scope
    return Scope(enclosing.file, enclosing.module, enclosing.package, enclosing.namespace,
                 outer=enclosing, locals=frozenset(names), lines=enclosing.lines)


def http_layer(function, analyzer):
    request, continuation = signature(function)
    scope = function.scope
    statements = list(function.node.body)
    if isinstance(statements[0], ast.Expr) and isinstance(statements[0].value, ast.Constant) and isinstance(statements[0].value.value, str):
        statements.pop(0)
    guards = []
    while statements and isinstance(statements[0], ast.If):
        guard = statements.pop(0)
        if guard.orelse or len(guard.body) != 1 or not isinstance(guard.body[0], ast.Return):
            scope.fail(guard, "middleware guard must return a static response")
        guards.append(guard)
    assignment = statements.pop(0) if statements else None
    if (not isinstance(function.node, ast.AsyncFunctionDef) or not isinstance(assignment, ast.Assign)
            or len(assignment.targets) != 1 or not isinstance(assignment.targets[0], ast.Name)
            or not isinstance(assignment.value, ast.Await) or not isinstance(assignment.value.value, ast.Call)):
        scope.fail(function.node, "HTTP middleware must bind the result of await call_next(request)")
    call = assignment.value.value
    output = assignment.targets[0].id
    if (output in {request, continuation} or not name(call.func, continuation)
            or len(call.args) != 1 or not name(call.args[0], request) or call.keywords):
        scope.fail(assignment, "HTTP middleware must call its continuation once with the original request")
    if not statements or not isinstance(statements[-1], ast.Return) or not name(statements[-1].value, output):
        scope.fail(function.node, "HTTP middleware must return the continuation response")
    guard_scope = body_scope(function, request, continuation, output)
    lowered_guards = [
        {"test": request_test(guard.test, request, analyzer, guard_scope),
         "response": response(guard.body[0].value, analyzer, guard_scope)}
        for guard in guards
    ]
    mutations = []
    for statement in statements[:-1]:
        if isinstance(statement, ast.Assign) and len(statement.targets) == 1:
            target = statement.targets[0]
            if isinstance(target, ast.Subscript) and attribute(target.value, output, "headers"):
                mutations.append({"name": header_name(literal(target.slice, scope), scope, statement),
                                  "value": wire_text(literal(statement.value, scope), scope, statement),
                                  "append": False})
                continue
        call = statement.value if isinstance(statement, ast.Expr) else None
        if isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute):
            if call.func.attr == "append" and attribute(call.func.value, output, "headers") and len(call.args) == 2 and not call.keywords:
                mutations.append({"name": header_name(literal(call.args[0], scope), scope, call),
                                  "value": wire_text(literal(call.args[1], scope), scope, call), "append": True})
                continue
            if call.func.attr == "set_cookie" and name(call.func.value, output):
                mutations.append(cookie(call, scope))
                continue
        scope.fail(statement, "unsupported HTTP middleware response mutation")
    return {"kind": "http", "guards": lowered_guards, "headers": mutations}


def exception_handler(function, selector, analyzer):
    from route_graph import External

    names = signature(function)
    scope = function.scope
    selected = analyzer.value(selector, scope)
    if type(selected) is int and 200 <= selected <= 599:
        kind = {"kind": "status", "code": selected}
    elif selected == External("fastapi.HTTPException"):
        kind = {"kind": "http"}
    elif selected == External("starlette.exceptions.HTTPException"):
        kind = {"kind": "starlette_http"}
    elif selected == External("fastapi.exceptions.RequestValidationError"):
        kind = {"kind": "validation"}
    elif selected == External("Exception"):
        kind = {"kind": "server"}
    else:
        scope.fail(selector, "unsupported exception handler selector")
    body = function.node.body
    if (len(body) != 1 or not isinstance(body[0], ast.Return)):
        scope.fail(function.node, "exception handler must return a supported static response")
    return {"selector": kind, "response": response(body[0].value, analyzer, body_scope(function, *names))}
