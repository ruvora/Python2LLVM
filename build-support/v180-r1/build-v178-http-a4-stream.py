"""Lower the original bounded stream and background callbacks behind HTTP ABI v1."""

import ast
from hashlib import sha256
import json
from pathlib import Path
import re
import runpy


CONTEXT = runpy.run_path(str(Path(__file__).with_name("build-v178-http-a3-context.py")))
A1 = CONTEXT["A1"]
same, run, json_body = (A1[key] for key in ("same", "run", "json_body"))


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1787 unsupported stream or background declaration: {detail}")


def bytes_literal(expr):
    if isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Mult):
        unit, count = ast.literal_eval(expr.left), ast.literal_eval(expr.right)
        require(type(unit) is bytes and type(count) is int and 0 <= count <= 1024 * 1024 and
                len(unit) * count <= 1024 * 1024, "bounded repeated bytes")
        return unit * count
    value = ast.literal_eval(expr)
    require(type(value) is bytes, "bytes chunk")
    return value


def analyze(source):
    CONTEXT["plan"](source)
    tree = ast.parse(source)
    factory = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "create_app")
    require(any(same(fn, 'state = {"startup": 0, "shutdown": 0, "resource_startup": 0, "resource_shutdown": 0, "events": [], "websocket_active": 0}')
                for fn in factory.body), "original event state declaration")

    def route(method, name):
        matches = [(fn, decorator) for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef)
                   for decorator in fn.decorator_list if isinstance(decorator, ast.Call)
                   and ast.unparse(decorator.func) == f"app.{method}"
                   and [ast.unparse(kw.value) for kw in decorator.keywords if kw.arg == "operation_id"] == [repr(name)]]
        require(len(matches) == 1, f"resolved {name} registration")
        fn, decorator = matches[0]
        require(len(fn.decorator_list) == 1 and len(decorator.args) == 1 and fn.returns is None, f"static {name} route")
        path = ast.literal_eval(decorator.args[0])
        require(type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path), "literal path")
        keywords = {kw.arg: ast.literal_eval(kw.value) for kw in decorator.keywords}
        require(len(keywords) == len(decorator.keywords), "unique route options")
        return fn, path, keywords

    stream, stream_path, stream_options = route("get", "stream")
    require(stream_options == {"operation_id": "stream"} and ast.unparse(stream.args) == "" and len(stream.body) == 2,
            "stream signature")
    producer, response = stream.body
    require(isinstance(producer, ast.AsyncFunctionDef) and ast.unparse(producer.args) == "" and
            not producer.decorator_list and len(producer.body) == 1 and
            same(response, f'return StreamingResponse({producer.name}(), media_type="text/plain")'),
            "owned generator and response")
    guarded = producer.body[0]
    require(isinstance(guarded, ast.Try) and len(guarded.body) == 1 and len(guarded.finalbody) == 1
            and not guarded.handlers and not guarded.orelse, "generator finally")
    loop = guarded.body[0]
    require(isinstance(loop, ast.For) and isinstance(loop.target, ast.Name) and
            isinstance(loop.iter, ast.Tuple) and len(loop.body) == 3 and not loop.orelse, "finite generator loop")
    effect, yielded, handoff = loop.body
    require(isinstance(yielded, ast.Expr) and same(yielded, f"yield {loop.target.id}") and
            same(handoff, "await anyio.sleep(0)"), "yield and suspension")

    def event(stmt):
        require(isinstance(stmt, ast.Expr) and isinstance(stmt.value, ast.Call) and len(stmt.value.args) == 1,
                "literal event append")
        label = ast.literal_eval(stmt.value.args[0])
        require(type(label) is str and label.isprintable() and same(stmt, f"state['events'].append({label!r})"),
                "original event mutation")
        return label

    chunk_event, close_event = event(effect), event(guarded.finalbody[0])
    chunks = [bytes_literal(expr) for expr in loop.iter.elts]
    require(0 < len(chunks) <= 64 and sum(map(len, chunks)) <= 1024 * 1024 and all(chunks),
            "bounded nonempty stream")

    background, background_path, bg_options = route("post", "background")
    status = bg_options.get("status_code")
    require(bg_options == {"operation_id": "background", "status_code": status} and type(status) is int
            and 200 <= status <= 299 and status != 204 and ast.unparse(background.args) == "tasks: BackgroundTasks",
            "background registration")
    callback, *registered, returned = background.body
    require(isinstance(callback, ast.AsyncFunctionDef) and ast.unparse(callback.args) == "name"
            and not callback.decorator_list and callback.returns is None and len(callback.body) in (1, 2),
            "direct bounded background callback")
    invoke = callback.body[0]
    require(isinstance(invoke, ast.Expr) and isinstance(invoke.value, ast.Call) and len(invoke.value.args) == 1
            and isinstance(invoke.value.args[0], ast.BinOp), "observable background effect")
    prefix = ast.literal_eval(invoke.value.args[0].left)
    require(type(prefix) is str and prefix.isprintable()
            and same(invoke, f"state['events'].append({prefix!r} + name)"), "original callback effect")
    failure = None
    if len(callback.body) == 2:
        conditional = callback.body[1]
        require(isinstance(conditional, ast.If) and isinstance(conditional.test, ast.Compare)
                and len(conditional.test.comparators) == 1, "callback error edge")
        failure = ast.literal_eval(conditional.test.comparators[0])
        require(type(failure) is str and same(conditional, f"if name == {failure!r}:\n    raise ValueError()"),
                "original user exception")
    names = []
    for reg in registered:
        require(isinstance(reg, ast.Expr) and isinstance(reg.value, ast.Call) and len(reg.value.args) == 2,
                "callback registration")
        name = ast.literal_eval(reg.value.args[1])
        require(type(name) is str and name.isprintable() and
                same(reg, f"tasks.add_task({callback.name}, {name!r})"), "static callback order")
        names.append(name)
    require(0 < len(names) <= 64 and isinstance(returned, ast.Return), "bounded callback list and result")
    return (stream_path, background_path, status, json_body(ast.literal_eval(returned.value)),
            chunks, chunk_event, close_event, callback.name, prefix, names, failure)


def lower(plan):
    _, _, _, response, chunks, chunk_event, close_event, callback, prefix, names, failure = plan
    require(callback not in {"State", "effect"} and not callback.startswith("pyr_s_"), "unshadowed callback")

    def record_literal(event):
        # Keep the literal's static provenance visible at the list insertion.
        return f"    state.events.append({event!r})\n    if state.trace:\n        print({event!r})\n"

    base = f"""class State:
    events: list[str]
    trace: bool

    def __init__(self, events: list[str], trace: bool) -> None:
        self.events = events
        self.trace = trace

def pyr_s_open(trace: bool) -> State:
    return State([], trace)

def effect(state: State, event: str) -> None:
    state.events.append(event)
    if state.trace:
        print(event)

def pyr_s_chunk(state: State, index: int) -> bytes:
"""
    base += record_literal(chunk_event)
    for index, chunk in enumerate(chunks):
        base += f"    if index == {index}:\n        return {A1['owned_literal'](chunk)}\n"
    base += f"""    raise IndexError()

def pyr_s_close(state: State) -> int:
{record_literal(close_event).rstrip()}
    return 0

def {callback}(state: State, name: str) -> None:
    effect(state, {prefix!r} + name)
"""
    if failure is not None:
        base += f"    if name == {failure!r}:\n        raise ValueError()\n"
    base += f"""
def pyr_s_reply() -> bytes:
    return {A1['owned_literal'](response)}

def pyr_s_work(state: State, step: int) -> int:
"""
    for index, name in enumerate(names):
        base += f"    if step == {index}:\n        {callback}(state, {name!r})\n        return 0\n"
    return base + """    raise IndexError()

state = pyr_s_open(False)
pyr_s_chunk(state, 0)
pyr_s_close(state)
pyr_s_reply()
pyr_s_work(state, 0)
"""


def adapt(ir, plan):
    stream, background, status, _, chunks, _, _, _, _, tasks, _ = plan
    ir, entry = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    matches = re.findall(r"^define internal ([^@\n]+) @(pyr_fn_\d+_pyr_s_(\w+))\(([^\n]*)\) \{",
                         ir, re.MULTILINE)
    functions = {kind: (result.strip(), symbol, [p.split()[0] for p in params.split(",") if p.strip()])
                 for result, symbol, kind, params in matches}
    require(set(functions) == {"open", "chunk", "close", "reply", "work"} and entry == 1
            and "define internal void @pyr_native_record_fields_release_0(ptr " in ir, "checked stream ABI")
    definitions = []
    for name, value in (("stream_path", stream.encode()), ("background_path", background.encode())):
        literal = "".join(f"\\{byte:02X}" for byte in value)
        definitions += [f'@.pyr_{name} = private constant [{len(value)} x i8] c"{literal}"',
                        f"@pyr_{name} = constant {{ ptr, i64 }} {{ ptr @.pyr_{name}, i64 {len(value)} }}"]
    definitions += [f"@pyr_stream_count = constant i64 {len(chunks)}",
                    f"@pyr_background_count = constant i64 {len(tasks)}",
                    f"@pyr_background_status = constant i16 {status}"]
    payload = "{ ptr, i64, ptr }"
    for name in ("chunk", "reply", "close", "work"):
        result, symbol, types = functions[name]
        args = {"chunk": "ptr %state, i64 %step", "reply": "", "close": "ptr %state",
                "work": "ptr %state, i64 %step"}[name]
        require(types == [part.split()[0] for part in args.split(",") if part.strip()], "native stream parameters")
        output = name in ("chunk", "reply")
        require(result == f"{{ {payload if output else 'i64'}, i32, i32 }}", "checked native stream result")
        params = ", ".join(filter(None, (args, "ptr %out" if output else "")))
        store = f"  %value = extractvalue {result} %call, 0\n  store {payload} %value, ptr %out, align 8\n" if output else ""
        definitions.append(f"""
define i32 @pyr_a4_{name}({params}) {{
  %call = call {result} @{symbol}({args})
{store}  %fault = extractvalue {result} %call, 1
  ret i32 %fault
}}
""")
    result, symbol, types = functions["open"]
    require(result == "{ ptr, i32, i32 }" and types == ["i1"], "application event-state layout")
    definitions.append(f"""
define ptr @pyr_a4_open(i32 %trace) {{
  %enabled = icmp ne i32 %trace, 0
  %result = call {result} @{symbol}(i1 %enabled)
  %owner = extractvalue {result} %result, 0
  %fault = extractvalue {result} %result, 1
  %success = icmp eq i32 %fault, 0
  %value = select i1 %success, ptr %owner, ptr null
  ret ptr %value
}}

define void @pyr_a4_drop(ptr %state) {{
  call void @pyr_native_record_fields_release_0(ptr %state)
  ret void
}}
""")
    return "\n".join([ir, *definitions])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    plan = analyze(source.decode())
    args.out.mkdir(parents=True, exist_ok=False)
    (args.out / "verified-leaf.py").write_text(lower(plan), encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", "verified-leaf.py", "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    code = adapt((args.out / "leaf.ll").read_text(), plan)
    if args.sanitize_host:
        code = re.sub(r"^(define .+) \{$", r"\1 sanitize_address {", code, flags=re.MULTILINE)
    ir.write_text(code, encoding="utf-8", newline="\n")
    run("opt-19", "-passes=verify", "-disable-output", ir)
    flags = []
    if args.sanitize_host:
        instrumented = args.out / "app-asan.ll"
        run("opt-19", "-passes=asan", "-S", ir, "-o", instrumented)
        ir = instrumented
        flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"]
    obj = args.out / "app-http.o"
    run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj)
    run("cc", *flags, obj, *sorted(args.out.glob("leaf.*.o")), args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    report = {"source": sha256(source).hexdigest(), "host": sha256(args.host.read_bytes()).hexdigest(),
              "compiler": sha256(args.compiler.read_bytes()).hexdigest(),
              "elf": sha256((args.out / "app").read_bytes()).hexdigest()}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError) as error:
        raise SystemExit(str(error)) from None
