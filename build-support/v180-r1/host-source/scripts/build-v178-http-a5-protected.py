"""Lower the reference app's closed OAuth2 dependency and protected action."""

import ast
from hashlib import sha256
import json
from pathlib import Path
import re
import runpy


CONTEXT = runpy.run_path(str(Path(__file__).with_name("build-v178-http-a3-context.py")))
A1 = CONTEXT["A1"]
same, run, json_body = (A1[k] for k in ("same", "run", "json_body"))


def check(ok, detail):
    if not ok:
        raise ValueError(f"E1789 unsupported protected declaration: {detail}")


def error_branch(node, test, with_challenge):
    check(isinstance(node, ast.If) and ast.unparse(node.test) == test and not node.orelse and
          len(node.body) == 1 and isinstance(node.body[0], ast.Raise), "static authorization branch")
    call = node.body[0].exc
    expected = ["status_code", "detail"] + (["headers"] if with_challenge else [])
    check(isinstance(call, ast.Call) and ast.unparse(call.func) == "HTTPException" and
          not call.args and [item.arg for item in call.keywords] == expected and node.body[0].cause is None,
          "HTTP authorization exception")
    status, detail, *headers = [ast.literal_eval(kw.value) for kw in call.keywords]
    check(type(status) is int and 400 <= status < 500 and isinstance(detail, str), "exception fields")
    challenge = ""
    if with_challenge:
        check(headers[0].keys() == {"WWW-Authenticate"}, "challenge field")
        challenge = headers[0]["WWW-Authenticate"]
        check(type(challenge) is str and challenge.isascii() and challenge.isprintable(), "literal challenge")
    return status, json_body({"detail": detail}), challenge


def analyze(source):
    CONTEXT["plan"](source)
    factory = next(n for n in ast.parse(source).body if isinstance(n, ast.FunctionDef) and n.name == "create_app")
    endpoints = [(fn, dec) for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef) for dec in fn.decorator_list
                 if isinstance(dec, ast.Call) and ast.unparse(dec.func) == "app.get"
                 and [ast.unparse(kw.value) for kw in dec.keywords if kw.arg == "operation_id"] == ["'protected'"]]
    check(len(endpoints) == 1, "unique registered endpoint")
    endpoint, decorator = endpoints[0]
    check(len(endpoint.decorator_list) == len(decorator.args) == len(decorator.keywords) == 1
          and endpoint.returns is None and len(endpoint.args.args) == 1 and len(endpoint.body) == 1,
          "single dependency result")
    path = ast.literal_eval(decorator.args[0])
    parameter = endpoint.args.args[0]
    annotation = parameter.annotation
    check(type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path) and
          isinstance(annotation, ast.Subscript) and isinstance(annotation.slice, ast.Tuple)
          and len(annotation.slice.elts) == 2, "exact static dependency annotation")
    security = annotation.slice.elts[1]
    check(isinstance(security, ast.Call) and len(security.args) == len(security.keywords) == 1
          and isinstance(security.args[0], ast.Name), "resolved Security dependency")
    authorizer = security.args[0].id
    required = ast.literal_eval(security.keywords[0].value)
    check(type(required) is list and all(type(value) is str for value in required) and
          same(endpoint, f"@app.get({path!r}, operation_id='protected')\n"
                         f"async def {endpoint.name}({parameter.arg}: Annotated[dict, Security({authorizer}, scopes={required!r})]):\n"
                         f"    return {parameter.arg}"), "protected return and scopes")
    declaration = next(n for n in factory.body if isinstance(n, ast.AsyncFunctionDef) and n.name == authorizer)
    check(ast.unparse(declaration.args) == "scopes: SecurityScopes, token: Annotated[str, Depends(oauth2)]"
          and not declaration.decorator_list and declaration.returns is None and len(declaration.body) == 4,
          "exact authorization call")
    oauth, = [n for n in factory.body if isinstance(n, ast.Assign) and len(n.targets) == 1
              and ast.unparse(n.targets[0]) == "oauth2"]
    check(isinstance(oauth.value, ast.Call) and ast.unparse(oauth.value.func) == "OAuth2PasswordBearer"
          and not oauth.value.args and [kw.arg for kw in oauth.value.keywords] == ["tokenUrl", "scopes"],
          "standard bearer dependency")
    advertised = ast.literal_eval(oauth.value.keywords[1].value)
    check(type(advertised) is dict and set(required) <= advertised.keys(), "registered scopes")
    lookup, missing, limited, result = declaration.body
    check(isinstance(lookup, ast.Assign) and len(lookup.targets) == 1 and ast.unparse(lookup.targets[0]) == "granted"
          and isinstance(lookup.value, ast.Call) and isinstance(lookup.value.func, ast.Attribute)
          and lookup.value.func.attr == "get" and [ast.unparse(arg) for arg in lookup.value.args] == ["token"]
          and not lookup.value.keywords and isinstance(lookup.value.func.value, ast.Dict), "finite source grant map")
    grants = ast.literal_eval(lookup.value.func.value)
    check(grants and len(grants) == len(lookup.value.func.value.keys) and all(type(token) is str and
          type(scopes) is set and scopes <= advertised.keys() for token, scopes in grants.items()), "closed grants")
    check(isinstance(result, ast.Return) and isinstance(result.value, ast.Dict) and
          len(result.value.keys) == 2 and [ast.literal_eval(key) for key in result.value.keys] == ["subject", "scopes"]
          and ast.unparse(result.value.values[1]) == "sorted(granted)", "original identity projection")
    subject = ast.literal_eval(result.value.values[0])
    check(type(subject) is str and authorizer != endpoint.name and not any(
        name.startswith("pyr_auth_") or name == "Token" for name in (authorizer, endpoint.name)), "native declarations")
    rows = [error_branch(missing, "granted is None", True),
            error_branch(limited, "not set(scopes.scopes).issubset(granted)", False)]
    found = []
    for token, scopes in grants.items():
        if set(required) <= scopes:
            found.append((token, len(rows)))
            rows.append((200, json_body({"subject": subject, "scopes": sorted(scopes)}), ""))
        else:
            found.append((token, 1))
    return path, authorizer, endpoint.name, found, rows


def lower(authorizer, endpoint, found, rows):
    leaf = [
        "class Token:", "    token: str", "    def __init__(self, token: str) -> None:", "        self.token = token",
        "", f"def {authorizer}(token: str) -> int:",
    ]
    for token, row in found:
        leaf += [f"    if token == {token!r}:", f"        return {row}"]
    leaf += ["    return 0", "", f"def {endpoint}(user: int) -> int:", "    return user",
             "", "def pyr_auth_select(raw: bytes) -> int:", "    input = __pyrustc_json_decode(Token, raw)",
             f"    result = {authorizer}(input.token)", "    if result < 2:", "        return result",
             f"    return {endpoint}(result)", "", "def pyr_auth_encode(row: int) -> bytes:"]
    for index, (_, payload, _) in enumerate(rows):
        leaf += [f"    if row == {index}:", f"        return {A1['owned_literal'](payload)}"]
    leaf += ["    raise ValueError()", "", """pyr_auth_select(b'{"token":""}')""", "pyr_auth_encode(0)", ""]
    return "\n".join(leaf)


def adapt(llvm, path, rows):
    llvm, count = re.subn(r"^define i32 @main\(", "define internal i32 @main(", llvm, flags=re.M)
    bytes_type = "{ ptr, i64, ptr }"
    int_result = "{ i64, i32, i32 }"
    bytes_result = f"{{ {bytes_type}, i32, i32 }}"
    select = re.search(rf"^define internal {re.escape(int_result)} @(pyr_fn_\d+_pyr_auth_select)\("
                       rf"{re.escape(bytes_type)} %\w+\)", llvm, re.M)
    encode = re.search(rf"^define internal {re.escape(bytes_result)} @(pyr_fn_\d+_pyr_auth_encode)\(i64 %\w+\)", llvm, re.M)
    check(count == 1 and select and encode, "verified result ABI")
    data = []
    span = "{ ptr, i64 }"

    def constant(text):
        raw = text.encode("ascii")
        index = len(data)
        literal = "".join(f"\\{byte:02X}" for byte in raw)
        data.append(f'@.pyr_auth_{index} = private constant [{len(raw)} x i8] c"{literal}"')
        return f"{span} {{ ptr @.pyr_auth_{index}, i64 {len(raw)} }}"

    route = constant(path)
    challenges = ", ".join(constant(row[2]) for row in rows)
    codes = ", ".join(f"i16 {row[0]}" for row in rows)
    return "\n".join([llvm, *data, f"@pyr_auth_path = constant {route}",
                      f"@pyr_auth_count = constant i64 {len(rows)}",
                      f"@pyr_auth_challenges = constant [{len(rows)} x {span}] [{challenges}]",
                      f"@pyr_auth_codes = constant [{len(rows)} x i16] [{codes}]", f"""
define i64 @pyr_auth_eval(ptr %data, i64 %length, ptr %out) {{
  %value = insertvalue {bytes_type} zeroinitializer, ptr %data, 0
  %args = insertvalue {bytes_type} %value, i64 %length, 1
  %binding = call {int_result} @{select[1]}({bytes_type} %args)
  %fault = extractvalue {int_result} %binding, 1
  %ok = icmp eq i32 %fault, 0
  br i1 %ok, label %selected, label %failed
selected:
  %row = extractvalue {int_result} %binding, 0
  %result = call {bytes_result} @{encode[1]}(i64 %row)
  %bytes = extractvalue {bytes_result} %result, 0
  store {bytes_type} %bytes, ptr %out, align 8
  %encoding = extractvalue {bytes_result} %result, 1
  %encoded = icmp eq i32 %encoding, 0
  %status = select i1 %encoded, i64 %row, i64 -1
  ret i64 %status
failed:
  ret i64 -1
}}
"""])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    path, authorizer, endpoint, found, rows = analyze(source.decode())
    args.out.mkdir(parents=True, exist_ok=False)
    leaf = args.out / "verified-leaf.py"
    leaf.write_text(lower(authorizer, endpoint, found, rows), encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", leaf.name, "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    code = adapt((args.out / "leaf.ll").read_text(), path, rows)
    if args.sanitize_host:
        code = re.sub(r"^(define .+) \{$", r"\1 sanitize_address {", code, flags=re.M)
    ir.write_text(code, encoding="utf-8", newline="\n")
    run("opt-19", "-passes=verify", "-disable-output", ir)
    flags = []
    if args.sanitize_host:
        output = args.out / "app-asan.ll"
        run("opt-19", "-passes=asan", "-S", ir, "-o", output)
        ir = output
        flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"]
    obj = args.out / "app-http.o"
    run("llc-19", f"-O{args.llvm_opt}", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj)
    run("cc", *flags, obj, *sorted(args.out.glob("leaf.*.o")), args.host, "-ldl", "-lpthread", "-lm", "-o", args.out / "app")
    (args.out / "build.json").write_text(json.dumps({"source": sha256(source).hexdigest(), "path": path,
        "compiler": sha256(args.compiler.read_bytes()).hexdigest(), "host": sha256(args.host.read_bytes()).hexdigest(),
        "elf": sha256((args.out / "app").read_bytes()).hexdigest()}, indent=2) + "\n")


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError, StopIteration) as error:
        raise SystemExit(str(error)) from None
