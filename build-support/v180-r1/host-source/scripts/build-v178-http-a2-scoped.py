"""Compile supported FastAPI dependency scopes to VerifiedMir and HTTP ABI v1."""

import ast
from hashlib import sha256
import json
import re
import runpy
from pathlib import Path


A1 = runpy.run_path(str(Path(__file__).with_name("build-v178-http-a1.py")))
same = A1["same"]
run = A1["run"]
json_body = A1["json_body"]


def require(condition, reason):
    if not condition:
        raise ValueError(f"E1782 Unsupported scoped FastAPI declaration: {reason}")


def analyze(source):
    context, annotated, fastapi, responses, imports, decoder, *rest = ast.parse(source).body
    require(same(context, "from contextlib import asynccontextmanager") and
            same(annotated, "from typing import Annotated") and
            same(fastapi, "from fastapi import Depends, FastAPI, Request") and
            same(responses, "from fastapi.responses import JSONResponse") and
            same(imports, "from .fastapi_a2_resources import Resource, check_endpoint, check_startup, enter, leave"),
            "framework and resource imports")
    require(same(decoder, """def get_mode(request: Request) -> int:
    value = request.headers.get("x-a2-mode", "0")
    return int(value) if value in ("1", "2", "3", "4") else 0
"""), "request input")
    request, function, *handlers, factory = rest
    for scope, kind in (("request", 1), ("function", 2)):
        require(same(request if kind == 1 else function, f"""async def {scope}_scope(request: Request):
    mode = get_mode(request)
    token = Resource({kind})
    try:
        enter(token, mode)
        yield token
    finally:
        leave(token, mode)
"""), f"{scope} acquisition and cleanup")
    require(isinstance(factory, ast.FunctionDef) and factory.name == "create_app" and not factory.decorator_list,
            "application factory")
    lifetime, opening, *registrations, route, closing = factory.body
    expected = ast.parse("def create_app(startup_mode: int = 0): pass").body[0]
    require(ast.dump(factory.args) == ast.dump(expected.args) and factory.returns is None and
            same(opening, "app = FastAPI(lifespan=lifespan)") and same(closing, "return app"), "application setup")
    require(same(lifetime, """@asynccontextmanager
async def lifespan(app):
    outer = Resource(0)
    inner = Resource(3)
    try:
        enter(outer, startup_mode)
        try:
            enter(inner, startup_mode)
            check_startup(startup_mode)
            yield
            print("app:shutdown")
        finally:
            leave(inner, startup_mode)
    finally:
        leave(outer, startup_mode)
"""), "lifespan acquisition and cleanup")
    replies = {}
    for handler in handlers:
        require(isinstance(handler, ast.AsyncFunctionDef) and len(handler.body) == 1 and
                isinstance(handler.body[0], ast.Return) and isinstance(handler.body[0].value, ast.Call),
                "registered exception handler")
        response = handler.body[0].value
        require([kw.arg for kw in response.keywords] == ["status_code", "content"], "exception response parameters")
        status, content = (ast.literal_eval(kw.value) for kw in response.keywords)
        reserved = {"Resource", "enter", "leave", "get_mode", "create_app", "check_startup", "check_endpoint",
                    "request_scope", "function_scope", "FastAPI", "JSONResponse", "ValueError", "MemoryError",
                    "IndexError", "asynccontextmanager", "Annotated", "Depends", "Request", "int", "print"}
        require(type(status) is int and 400 <= status <= 599 and status != 405 and isinstance(content, dict) and
                handler.name not in replies and handler.name not in reserved,
                "exception response literals and distinct handler")
        require(same(handler, f"async def {handler.name}(request, error):\n"
                     f"    return JSONResponse(status_code={status}, content={content!r})"), "exception response body")
        replies[handler.name] = (status, json_body(content))
    errors = {}
    for node in registrations:
        match = re.fullmatch(r"app\.add_exception_handler\((ValueError|MemoryError|IndexError), (\w+)\)", ast.unparse(node))
        require(match is not None, "static exception registration")
        error, name = match.groups()
        require(error not in errors and name in replies, "distinct registered exception")
        errors[error] = replies[name]
    require(set(errors) == {"ValueError", "MemoryError", "IndexError"} and len(replies) == 3,
            "modeled exception coverage")
    require(isinstance(route, ast.AsyncFunctionDef) and len(route.decorator_list) == 1 and len(route.body) == 2 and
            isinstance(route.body[-1], ast.Return), "scoped endpoint")
    decorator = route.decorator_list[0]
    require(isinstance(decorator, ast.Call) and len(decorator.args) == 1, "static GET declaration")
    path = ast.literal_eval(decorator.args[0])
    success = ast.literal_eval(route.body[-1].value)
    require(isinstance(path, str) and re.fullmatch(r"/[A-Za-z0-9/_-]+", path) and isinstance(success, dict),
            "static path and success response")
    require(same(route, f"""@app.get({path!r})
async def {route.name}(request: Request,
                      held: Annotated[Resource, Depends(request_scope)],
                      local: Annotated[Resource, Depends(function_scope, scope="function")]):
    check_endpoint(get_mode(request))
    return {success!r}
"""), "endpoint and dependency order")
    return path, [(200, json_body(success)), *errors.values()], list(errors)


def native_source(resources):
    members = ast.parse(resources).body
    require([getattr(node, "name", None) for node in members] ==
            ["Resource", "enter", "leave", "check_startup", "check_endpoint"] and
            isinstance(members[0], ast.ClassDef) and all(isinstance(node, ast.FunctionDef) for node in members[1:]),
            "typed dependency resource module")
    return resources + """

def scope_prepare(mode: int) -> Resource:
    request_owner = Resource(1)
    delivered = False
    try:
        enter(request_owner, mode)
        function_owner = Resource(2)
        try:
            enter(function_owner, mode)
            check_endpoint(mode)
        finally:
            leave(function_owner, mode)
        delivered = True
    finally:
        if not delivered:
            leave(request_owner, mode)
    return request_owner


def scope_finish(request_owner: Resource, mode: int) -> int:
    leave(request_owner, mode)
    return 0


class AppOwners:
    outer: Resource
    inner: Resource

    def __init__(self, outer: Resource, inner: Resource) -> None:
        self.outer = outer
        self.inner = inner


def scope_open_app(mode: int) -> AppOwners:
    outer = Resource(0)
    inner = Resource(3)
    owners = AppOwners(outer, inner)
    opened = False
    try:
        enter(outer, mode)
        try:
            enter(inner, mode)
            check_startup(mode)
            opened = True
        finally:
            if not opened:
                leave(inner, mode)
    finally:
        if not opened:
            leave(outer, mode)
    return owners


def scope_shutdown() -> int:
    print("app:shutdown")
    return 0


def scope_close_inner(owners: AppOwners, mode: int) -> int:
    leave(owners.inner, mode)
    return 0


def scope_close_outer(owners: AppOwners, mode: int) -> int:
    leave(owners.outer, mode)
    return 0


held = scope_prepare(0)
scope_finish(held, 0)
app_owners = scope_open_app(0)
scope_shutdown()
scope_close_inner(app_owners, 0)
scope_close_outer(app_owners, 0)
"""


def link_ir(ir, path, replies, errors):
    signatures = re.findall(r"^define internal ([^@\n]+) @(pyr_fn_\d+_scope_(\w+))\(([^\n]*)\) \{",
                            ir, re.MULTILINE)
    functions = {name: (result.strip(), symbol, [arg.strip().split()[0] for arg in params.split(",") if arg])
                 for result, symbol, name, params in signatures}
    checked_scalar = "{ i64, i32, i32 }"
    checked_owner = "{ ptr, i32, i32 }"
    expected = {"prepare": (checked_owner, ["i64"]), "finish": (checked_scalar, ["ptr", "i64"]),
                "open_app": (checked_owner, ["i64"]), "shutdown": (checked_scalar, []),
                "close_inner": (checked_scalar, ["ptr", "i64"]), "close_outer": (checked_scalar, ["ptr", "i64"])}
    require({name: (result, params) for name, (result, _, params) in functions.items()} == expected and
            "define internal void @pyr_native_record_fields_release_1(ptr " in ir and
            "define internal void @pyr_native_release(ptr " in ir, "native scope entry points")
    function = {name: symbol for name, (_, symbol, _) in functions.items()}
    # The baseline checked ABI uses the Fault tags in native hir.rs. These
    # identify exception classes, and the source handlers define the replies.
    faults = {"ValueError": (10, 18), "MemoryError": (8,), "IndexError": (5,)}
    switches = " ".join(f"i32 {code}, label %reply{row}" for row, name in enumerate(errors, 1) for code in faults[name])
    labels = "\n".join(f"reply{row}:\n  ret i64 {row}" for row in range(1, len(errors) + 1))
    wrappers = f"""
define i64 @pyr_a2_prepare(ptr %out, i64 %mode) {{
  %call = call {checked_owner} @{function['prepare']}(i64 %mode)
  %fault = extractvalue {checked_owner} %call, 1
  switch i32 %fault, label %unhandled [ i32 0, label %ready {switches} ]
ready:
  %owner = extractvalue {checked_owner} %call, 0
  store ptr %owner, ptr %out, align 8
  ret i64 0
{labels}
unhandled:
  ret i64 -1
}}

define i64 @pyr_a2_finish(ptr %owner, i64 %mode) {{
  %call = call {checked_scalar} @{function['finish']}(ptr %owner, i64 %mode)
  call void @pyr_native_release(ptr %owner)
  %fault = extractvalue {checked_scalar} %call, 1
  %result = zext i32 %fault to i64
  ret i64 %result
}}

define ptr @pyr_a2_open_app(i64 %mode) {{
  %call = call {checked_owner} @{function['open_app']}(i64 %mode)
  %owner = extractvalue {checked_owner} %call, 0
  %fault = extractvalue {checked_owner} %call, 1
  %ok = icmp eq i32 %fault, 0
  %result = select i1 %ok, ptr %owner, ptr null
  ret ptr %result
}}

define i64 @pyr_a2_close_app(ptr %owner, i64 %mode) {{
  %shutdown = call {checked_scalar} @{function['shutdown']}()
  %inner = call {checked_scalar} @{function['close_inner']}(ptr %owner, i64 %mode)
  %outer = call {checked_scalar} @{function['close_outer']}(ptr %owner, i64 %mode)
  call void @pyr_native_record_fields_release_1(ptr %owner)
  %shutdown_fault = extractvalue {checked_scalar} %shutdown, 1
  %inner_fault = extractvalue {checked_scalar} %inner, 1
  %outer_fault = extractvalue {checked_scalar} %outer, 1
  %inner_ok = icmp eq i32 %inner_fault, 0
  %outer_ok = icmp eq i32 %outer_fault, 0
  %previous = select i1 %inner_ok, i32 %shutdown_fault, i32 %inner_fault
  %selected = select i1 %outer_ok, i32 %previous, i32 %outer_fault
  %result = zext i32 %selected to i64
  ret i64 %result
}}
"""
    ir, entry_count = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    require(entry_count == 1, "generated module entry point")
    data = []
    span_type = "{ ptr, i64 }"
    row_type = f"{{ {span_type}, i64 }}"

    def span(value):
        symbol = f"@pyr_a2_bytes_{len(data)}"
        literal = "".join(f"\\{byte:02X}" for byte in value + b"\x00")
        data.append(f'{symbol} = private constant [{len(value) + 1} x i8] c"{literal}"')
        return f"{{ ptr {symbol}, i64 {len(value)} }}"

    path_value = span(path.encode())
    rows = ", ".join(f"{row_type} {{ {span_type} {span(payload)}, i64 {status} }}" for status, payload in replies)
    return "\n".join([ir, *data, f"@pyr_a2_path = constant {span_type} {path_value}",
                      f"@pyr_a2_reply_count = constant i64 {len(replies)}",
                      f"@pyr_a2_replies = constant [{len(replies)} x {row_type}] [{rows}]", wrappers])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    resources = args.source.with_name("fastapi_a2_resources.py").read_bytes()
    path, replies, errors = analyze(source.decode())
    lowered = native_source(resources.decode())
    args.out.mkdir(parents=True, exist_ok=False)
    leaf = args.out / "verified-leaf.py"
    leaf.write_text(lowered, encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", leaf.name, "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    layouts = json.loads((args.out / "leaf.json").read_text(encoding="utf-8"))["record_layouts"]
    require(layouts == [{"alignment": 8, "field_offsets": [0, 8], "size": 16}] * 2, "guest ABI record layout")
    native = link_ir((args.out / "leaf.ll").read_text(encoding="utf-8"), path, replies, errors)
    if args.sanitize_host:
        native = re.sub(r"^(define .+) \{$", r"\1 sanitize_address {", native, flags=re.MULTILINE)
    ir.write_text(native, encoding="utf-8", newline="\n")
    run("opt-19", "-passes=verify", "-disable-output", ir)
    sanitizer = []
    if args.sanitize_host:
        instrumented = args.out / "app-asan.ll"
        run("opt-19", "-passes=asan", "-S", ir, "-o", instrumented)
        ir = instrumented
        sanitizer = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"]
    obj = args.out / "app-http.o"
    run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj)
    run("cc", *sanitizer, obj, *sorted(args.out.glob("leaf.*.o")), args.host,
        "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    report = {"path": path, "response_statuses": [status for status, _ in replies],
              "source_sha256": sha256(source).hexdigest(), "resources_sha256": sha256(resources).hexdigest(),
              "compiler_sha256": sha256(args.compiler.read_bytes()).hexdigest(),
              "host_sha256": sha256(args.host.read_bytes()).hexdigest(),
              "elf_sha256": sha256((args.out / "app").read_bytes()).hexdigest(),
              "guest_asan": args.sanitize_host}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError, IndexError) as error:
        raise SystemExit(str(error)) from None
