"""Lower initialization and stream bodies for the proven V177 reference profile."""
import ast
from hashlib import sha256
import json
from pathlib import Path
import sys


def digest(data):
    return sha256(data).hexdigest()


def reject(reason):
    raise SystemExit(f"E1771 Native profile: {reason}. Select Hybrid for this application.")


def same(node, statement):
    return ast.dump(node) == ast.dump(ast.parse(statement).body[0])


def nested_function(factory, name):
    functions = [node for node in factory.body if isinstance(node, ast.AsyncFunctionDef) and node.name == name]
    if len(functions) != 1:
        reject(f"missing original function {name}")
    return functions[0]


def ascii_string(value):
    if not isinstance(value, str) or not value.isascii() or any(ord(char) < 32 and char not in "\n\r\t" for char in value):
        reject("unsupported string in the initialization plan")
    return json.dumps(value)


def statements(name, nodes, state):
    lines = [f"fn {name}(state: &mut AppState) {{"]
    for node in nodes:
        match node:
            case ast.AugAssign(target=ast.Subscript(value=ast.Name(id="state"), slice=ast.Constant(value=field)),
                               op=ast.Add(), value=ast.Constant(value=value)) if type(state.get(field)) is int and type(value) is int:
                lines.append(f"    state.{field} += {value};")
            case ast.Expr(value=ast.Call(func=ast.Attribute(
                value=ast.Subscript(value=ast.Name(id="state"), slice=ast.Constant(value="events")), attr="append"),
                args=[ast.Constant(value=value)], keywords=[])):
                lines.append(f"    state.events.push({ascii_string(value)});")
            case _:
                reject(f"unsupported effect in {name}")
    return lines + ["}"]


def route(fn):
    (decorator,) = fn.decorator_list
    match decorator:
        case ast.Call(func=ast.Attribute(value=ast.Name(id="app"), attr="get"), args=[ast.Constant(value=path)]):
            if isinstance(path, str) and path.startswith("/") and "{" not in path:
                return "GET", path
    reject(f"unsupported registration for {fn.name}")


root = Path(__file__).resolve().parent.parent
stage = Path(sys.argv[1])
revision = sys.argv[2]
leaf_revision = sys.argv[3] if len(sys.argv) > 3 else revision
source = (root / "compat/web/apps/fastapi_reference/app.py").read_bytes()
source_hash = digest(source)
leaf = (stage / f"{leaf_revision}-leaf.rs").read_bytes()
request_plan = json.loads((stage / f"{leaf_revision}-native-plan.json").read_bytes())
registry = json.loads((stage / "r177-s04-request-plan.json").read_bytes())
if (source_hash != "6dfb18a8c26180f3a960dd807110949e9353f7aef20f0c860601c12307c05704"
        or registry["source_sha256"] != source_hash or registry["path"] != request_plan["route"]
        or request_plan["app_sha256"] != source_hash or request_plan["native_source_sha256"] != digest(leaf)):
    reject("application or verified request plan changed")

tree = ast.parse(source)
factory = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "create_app")
state_init = factory.body[0]
if (not isinstance(state_init, ast.Assign) or len(state_init.targets) != 1
        or not isinstance(state_init.targets[0], ast.Name) or state_init.targets[0].id != "state"):
    reject("missing original application state")
state = ast.literal_eval(state_init.value)
if (not isinstance(state, dict) or state.get("events") != []
        or any(not field.isascii() or not field.isidentifier() or (type(value) is not int and field != "events")
               for field, value in state.items())
        or not any(same(node, 'app.state.reference = state') for node in factory.body)
        or not any(same(node, 'app = FastAPI(title="pyrustc original FastAPI reference", version="1.0.0", lifespan=lifespan)')
                   for node in factory.body)):
    reject("unproven application state or binding")

lifespan = nested_function(factory, "lifespan")
if ([ast.unparse(value) for value in lifespan.decorator_list] != ["asynccontextmanager"]
        or len(lifespan.body) != 5 or not same(lifespan.body[2], "yield")):
    reject("unsupported lifespan")

resource = nested_function(factory, "shared_resource")
lifespan_dependencies = [node for node in ast.walk(factory) if isinstance(node, ast.Call)
                         and isinstance(node.func, ast.Name) and node.func.id == "Depends"
                         and any(keyword.arg == "scope" and isinstance(keyword.value, ast.Constant)
                                 and keyword.value.value == "lifespan" for keyword in node.keywords)]
if ([ast.unparse(node) for node in lifespan_dependencies] != ["Depends(shared_resource, scope='lifespan')"]
        or resource.args.args or len(resource.body) != 5
        or not same(resource.body[2], 'yield {"generation": state["resource_startup"]}')):
    reject("unproven lifespan dependency")
# The frozen FastAPI registry enters lifespan-scoped dependencies before the
# app lifespan and unwinds them in reverse order, even without a route call.
startup = [*resource.body[:2], *lifespan.body[:2]]
shutdown = [*lifespan.body[3:], *resource.body[3:]]

health = nested_function(factory, "health")
if len(health.body) != 1 or not isinstance(health.body[0], ast.Return):
    reject("unsupported health function")
health_body = json.dumps(ast.literal_eval(health.body[0].value), separators=(",", ":"))

stream = nested_function(factory, "stream")
child = nested_function(stream, "chunks")
if len(stream.body) != 2 or not same(stream.body[1], 'return StreamingResponse(chunks(), media_type="text/plain")'):
    reject("unsupported streaming response")
match child.body:
    case [ast.Try(body=[ast.For(target=ast.Name(id="chunk"), iter=values, body=ops, orelse=[])],
                  handlers=[], orelse=[], finalbody=cleanup)]:
        if len(ops) != 3 or not same(ops[1], "yield chunk") or not same(ops[2], "await anyio.sleep(0)"):
            reject("unsupported stream suspension")
    case _:
        reject("unsupported stream child")
chunks = ast.literal_eval(values)
if not isinstance(chunks, tuple) or any(not isinstance(chunk, bytes) for chunk in chunks):
    reject("unsupported stream values")
chunks = [chunk.decode("ascii") for chunk in chunks]

methods = dict(zip(("health", "stream"), (route(health), route(stream))))
contract = {
    "app_sha256": source_hash,
    "request_proof": request_plan["proof"],
    "profile": "native",
    "routes": [methods["health"], (request_plan["method"], request_plan["route"]), methods["stream"]],
    "unsupported_status": 501,
    "startup_effects": [ast.unparse(node) for node in startup],
    "shutdown_effects": [ast.unparse(node) for node in shutdown],
    "stream_yields": len(chunks),
}
init_proof = digest(json.dumps(contract, sort_keys=True).encode())
constants = {
    "INIT_PROOF": init_proof,
    "REQUEST_PROOF": contract["request_proof"],
    "HEALTH_METHOD": methods["health"][0],
    "HEALTH_PATH": methods["health"][1],
    "HEALTH_BODY": health_body,
    "ORDER_ROUTE": request_plan["route"],
    "STREAM_METHOD": methods["stream"][0],
    "STREAM_PATH": methods["stream"][1],
    "STREAM_CONTENT_TYPE": "text/plain; charset=utf-8",
}
generated = [f"const {name}: &str = {ascii_string(value)};" for name, value in constants.items()]
generated.append("const HTTP_REGISTRATIONS: &[web::fastapi_routes::RouteSpec<'static>] = &[")
for path, methods in registry["registrations"]:
    if methods:
        arguments = ", ".join(map(ascii_string, methods))
        generated.append(f"    web::fastapi_routes::RouteSpec {{ id: \"\", path: {ascii_string(path)}, methods: &[{arguments}] }},")
generated.append("];")
generated += ["struct AppState {"]
field_types = {"events": "Vec<&'static str>"}
generated += [f"    {field}: {field_types.get(field, 'i64')}," for field in state]
generated += ["}", "fn compiled_factory() -> AppState {", "    AppState {"]
generated += [f"        {field}: {'Vec::new()' if field == 'events' else value}," for field, value in state.items()]
generated += ["    }", "}", "fn compiled_snapshot(state: &AppState) -> serde_json::Value {", "    serde_json::json!({"]
generated += [f'        "{field}": state.{field},' for field in state]
generated += ["    })", "}"]
for name, effects in (("compiled_startup", startup), ("compiled_shutdown", shutdown),
                      ("compiled_stream_enter", ops[:1]), ("compiled_stream_close", cleanup)):
    generated += statements(name, effects, state)
init = stage / f"{revision}-init.rs"
init.write_text("\n".join(generated) + "\n", newline="\n")
http_source = [
    "async def http_read_child() -> bytes:",
    "    return await __pyrustc_http_read()",
    "",
    "async def http_order() -> bytes:",
    "    return await http_read_child()",
    "",
    "async def http_write_child(chunk: bytes) -> bytes:",
    "    return await __pyrustc_http_write(chunk)",
    "",
    "async def http_stream() -> bytes:",
]
http_source.extend(f"    chunk_{i} = {chunk.encode('ascii')!r}" for i, chunk in enumerate(chunks))
http_source.extend(f"    await http_write_child(chunk_{i})" for i in range(len(chunks)))
http_source.append("    return b''")
http = stage / f"{revision}-http.py"
http.write_text("\n".join(http_source) + "\n", newline="\n")
contract.update(init_proof=init_proof, generated_sha256=digest(init.read_bytes()),
                normalized_http_sha256=digest(http.read_bytes()))
(stage / f"{revision}-profile-contract.json").write_text(json.dumps(contract, indent=2) + "\n", newline="\n")
print(json.dumps(contract))
