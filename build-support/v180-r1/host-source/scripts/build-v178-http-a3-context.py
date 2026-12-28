"""Compile the original A7-A context and health slice with a checked HTTP timer."""

import ast
from decimal import Decimal
from hashlib import sha256
import json
import keyword
from pathlib import Path
import re
import runpy
import subprocess


ROOT = Path(__file__).resolve().parents[1]
A1 = runpy.run_path(str(ROOT / "scripts/build-v178-http-a1.py"))
same, run, json_body = (A1[name] for name in ("same", "run", "json_body"))


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1784 unsupported context route: {detail}")


def plan(source):
    module = ast.parse(source)
    imports = [ast.unparse(node) for node in module.body if isinstance(node, (ast.Import, ast.ImportFrom))]
    require("import anyio" in imports and "from contextvars import ContextVar" in imports, "resolved framework calls")
    factory = next(node for node in module.body if isinstance(node, ast.FunctionDef) and node.name == "create_app")
    middleware = [fn for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef) and
                  any(ast.unparse(dec) == "app.middleware('http')" for dec in fn.decorator_list)]
    require(len(middleware) == 1 and [ast.unparse(arg) for arg in middleware[0].args.args] ==
            ["request: Request", "call_next"], "single context middleware signature")
    setup, cleanup = middleware[0].body
    require(isinstance(setup, ast.Assign) and isinstance(setup.value, ast.Call) and
            isinstance(setup.value.func, ast.Attribute) and isinstance(setup.value.func.value, ast.Name),
            "context setup")
    context_var = setup.value.func.value.id
    require(any(same(node, f'{context_var} = ContextVar("web_reference_request", default="")') for node in module.body),
            "default request context")
    require(same(setup, f'token = {context_var}.set(request.headers.get("x-request-id", ""))') and
            same(cleanup, f"""try:
    response = await call_next(request)
    response.headers["x-reference-framework"] = "fastapi"
    return response
finally:
    {context_var}.reset(token)
"""), "middleware effects and reset")

    def endpoint(operation):
        matches = []
        for fn in factory.body:
            if not isinstance(fn, ast.AsyncFunctionDef) or len(fn.decorator_list) != 1:
                continue
            decorator = fn.decorator_list[0]
            if (isinstance(decorator, ast.Call) and ast.unparse(decorator.func) == "app.get" and
                any(kw.arg == "operation_id" and isinstance(kw.value, ast.Constant) and kw.value.value == operation
                    for kw in decorator.keywords)):
                matches.append((fn, decorator))
        require(len(matches) == 1, f"statically resolved {operation} endpoint")
        fn, decorator = matches[0]
        require(ast.unparse(fn.args) == "" and fn.returns is None and len(decorator.args) == 1 and
                len(decorator.keywords) == 1, "endpoint invocation and route")
        path = ast.literal_eval(decorator.args[0])
        require(type(path) is str and re.fullmatch(r"/[a-zA-Z0-9/_-]+", path), "static route")
        return path, fn

    path, function = endpoint("context")
    health_path, health = endpoint("health")
    require(path != health_path and len(health.body) == 1 and isinstance(health.body[0], ast.Return),
            "static health endpoint")
    health_reply = json_body(ast.literal_eval(health.body[0].value))
    binding, suspended, returned = function.body
    require(isinstance(binding, ast.Assign) and len(binding.targets) == 1 and
            isinstance(binding.targets[0], ast.Name) and
            ast.unparse(binding.value) == f"{context_var}.get()", "captured request context")
    local = binding.targets[0].id
    require(isinstance(suspended, ast.Expr) and isinstance(suspended.value, ast.Await) and
            isinstance(suspended.value.value, ast.Call), "original await")
    await_call = suspended.value.value
    require(ast.unparse(await_call.func) == "anyio.sleep" and len(await_call.args) == 1 and not await_call.keywords,
            "literal AnyIO timer")
    value = ast.literal_eval(await_call.args[0])
    require(type(value) in (int, float) and 0 <= value <= 60, "bounded timer")
    micros = Decimal(str(value)) * 1_000_000
    require(micros == int(micros), "microsecond timer precision")
    require(isinstance(returned, ast.Return) and isinstance(returned.value, ast.Dict), "context response fields")
    fields = {}
    for field, expr in zip(returned.value.keys, returned.value.values):
        name = ast.literal_eval(field)
        require(type(name) is str and name.isascii() and name.isidentifier() and
                not name.startswith("_") and name != "self" and not keyword.iskeyword(name) and name not in fields,
                "exact response field")
        if ast.unparse(expr) in (local, f"{context_var}.get()"):
            fields[name] = "envelope.token"
        else:
            value = ast.literal_eval(expr)
            require(type(value) is str, "context read or string literal")
            fields[name] = repr(value)
    require(bool(fields), "nonempty context response")
    return path, health_path, health_reply, fields, int(micros), function.name


def core(fields, state):
    names = list(fields)
    types = "\n".join(f"    {name}: str" for name in names)
    params = ", ".join(f"{name}: str" for name in names)
    body = "\n".join(f"        self.{name} = {name}" for name in names)
    values = ", ".join(fields.values())
    state_fields = "\n".join(f"    {name}: str" for name in state)
    state_params = ", ".join(f"{name}: str" for name in state)
    state_store = "\n".join(f"        self.{name} = {name}" for name in state)
    sample = json_body(dict.fromkeys(state, "reference"))
    return f"""class State:
{state_fields}
    def __init__(self, {state_params}) -> None:
{state_store}

class ContextReply:
{types}
    def __init__(self, {params}) -> None:
{body}

def pyr_context_result(saved: bytes) -> bytes:
    envelope = __pyrustc_json_decode(State, saved)
    return __pyrustc_json_encode(ContextReply({values}))

pyr_context_result({sample!r} + b"")
"""


def adapt(ir, path, health_path, health_reply, headers):
    ir, main = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    outcome = "{ { ptr, i64, ptr }, i32, i32 }"
    payload = "{ ptr, i64, ptr }"
    match = re.search(rf"^define internal {re.escape(outcome)} @(pyr_fn_\d+_pyr_context_result)\("
                      rf"{re.escape(payload)} %\w+\)", ir, re.MULTILINE)
    require(match is not None and main == 1, "native body ABI")
    globals = []
    for name, value in (("context_path", path.encode()), ("health_path", health_path.encode()),
                        ("health_reply", health_reply), *headers):
        literal = "".join(f"\\{byte:02X}" for byte in value)
        globals += [f'@.pyr_{name} = private constant [{len(value)} x i8] c"{literal}"',
                    f"@pyr_{name} = constant {{ ptr, i64 }} {{ ptr @.pyr_{name}, i64 {len(value)} }}"]
    return "\n".join([ir, *globals, f"""
define i32 @pyr_http_a3_context_reply(ptr %data, i64 %len, ptr %out) {{
  %view = insertvalue {payload} zeroinitializer, ptr %data, 0
  %input = insertvalue {payload} %view, i64 %len, 1
  %value = call {outcome} @{match[1]}({payload} %input)
  %bytes = extractvalue {outcome} %value, 0
  store {payload} %bytes, ptr %out, align 8
  %fault = extractvalue {outcome} %value, 1
  ret i32 %fault
}}
"""])


def build(args, source, resolved, timer_source, state=("token",), headers=()):
    path, health, health_reply, fields, delay, _ = resolved
    args.out.mkdir(parents=True, exist_ok=False)
    timer = args.out / "verified-timer.py"
    timer.write_text(timer_source, encoding="utf-8", newline="\n")
    compiler = args.compiler.resolve()
    for mode, filename in (("mir", "timer.mir"), ("suspension", "timer.suspension"), ("http-timer", "timer.ll")):
        with (args.out / filename).open("wb") as output:
            subprocess.run([compiler, "inspect", timer.name, f"--emit={mode}"], cwd=args.out, stdout=output, check=True)
    (args.out / "verified-leaf.py").write_text(core(fields, state), encoding="utf-8", newline="\n")
    run(compiler, "build", "verified-leaf.py", "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    ir.write_text(adapt((args.out / "leaf.ll").read_text(), path, health, health_reply, headers),
                  encoding="utf-8", newline="\n")
    flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"] if args.sanitize_host else []
    for path in [ir, args.out / "timer.ll"]:
        run("opt-19", "-passes=verify", "-disable-output", path)
        if args.sanitize_host:
            instrumented = path.with_suffix(".asan.ll")
            code = re.sub(r"^(define .+) \{$", r"\1 sanitize_address {", path.read_text(), flags=re.MULTILINE)
            instrumented.write_text(code, encoding="utf-8", newline="\n")
            run("opt-19", "-passes=asan", "-S", instrumented, "-o", instrumented)
            llvm = instrumented
        else:
            llvm = path
        run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", llvm, "-o", path.with_suffix(".o"))
    run("cc", *flags, args.out / "app.o", args.out / "timer.o", *sorted(args.out.glob("leaf.*.o")), args.host,
        "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    report = {"source": sha256(source).hexdigest(), "compiler": sha256(args.compiler.read_bytes()).hexdigest(),
              "host": sha256(args.host.read_bytes()).hexdigest(), "elf": sha256((args.out / "app").read_bytes()).hexdigest(),
              "delay_us": delay}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    resolved = plan(source.decode())
    delay, function = resolved[-2:]
    build(args, source, resolved, f'''async def {function}(payload: bytes) -> bytes:
    owned = payload + b""
    await __pyrustc_http_sleep({delay})
    return owned
''')


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError, IndexError, StopIteration) as error:
        raise SystemExit(str(error)) from None
