"""Compile the original binary Response and ordered literal cookies to LLVM."""

import ast
from hashlib import sha256
from http.cookies import SimpleCookie
import json
from pathlib import Path
import re
import runpy


CONTEXT = runpy.run_path(str(Path(__file__).with_name("build-v178-http-a3-context.py")))
A1 = CONTEXT["A1"]
same, run = A1["same"], A1["run"]


def require(condition, detail):
    if not condition:
        raise ValueError(f"E1786 unsupported binary response: {detail}")


def analyze(source):
    CONTEXT["plan"](source)
    factory = next(node for node in ast.parse(source).body if isinstance(node, ast.FunctionDef)
                   and node.name == "create_app")
    matches = [(node, decorator) for node in factory.body if isinstance(node, ast.AsyncFunctionDef)
               for decorator in node.decorator_list if isinstance(decorator, ast.Call)
               and ast.unparse(decorator.func) == "app.get"
               and [ast.unparse(kw.value) for kw in decorator.keywords if kw.arg == "operation_id"] == ["'headers'"]]
    endpoint, decorator = matches[0]
    require(len(matches) == 1 and len(decorator.args) == 1 and len(decorator.keywords) == 1 and
            len(endpoint.decorator_list) == 1 and ast.unparse(endpoint.args) == ""
            and endpoint.returns is None, "static GET")
    path = ast.literal_eval(decorator.args[0])
    require(type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path), "literal path")
    imported, response, *cookies, returned = endpoint.body
    require(same(imported, "from fastapi import Response") and same(returned, "return response")
            and isinstance(response, ast.Assign) and isinstance(response.value, ast.Call)
            and [kw.arg for kw in response.value.keywords] == ["content", "media_type"], "raw Response")
    body, media = (ast.literal_eval(kw.value) for kw in response.value.keywords)
    require(type(body) is bytes and len(body) <= 1024 * 1024 and media == "application/octet-stream"
            and same(response, f"response = Response(content={body!r}, media_type={media!r})"),
            "bounded octet-stream")
    headers = [(b"content-type", media.encode()), (b"x-reference-framework", b"fastapi")]
    require(len(cookies) <= 60, "header bound")
    for stmt in cookies:
        require(isinstance(stmt, ast.Expr) and isinstance(stmt.value, ast.Call) and len(stmt.value.args) == 2,
                "literal cookie")
        name, value = map(ast.literal_eval, stmt.value.args)
        require(type(name) is str and type(value) is str and name.isascii() and value.isascii()
                and name.isprintable() and value.isprintable() and
                same(stmt, f"response.set_cookie({name!r}, {value!r})"), "Starlette default cookie attributes")
        cookie = SimpleCookie()
        cookie[name] = value
        cookie[name]["path"] = "/"
        cookie[name]["samesite"] = "lax"
        headers.append((b"set-cookie", cookie[name].OutputString().encode("ascii")))
    return path, body, headers


def adapt(ir, path, headers):
    ir, entry = re.subn(r"^define i32 @main\(", "define internal i32 @main(", ir, flags=re.MULTILINE)
    span = "{ ptr, i64 }"
    payload = "{ ptr, i64, ptr }"
    outcome = f"{{ {payload}, i32, i32 }}"
    function = re.search(rf"^define internal {re.escape(outcome)} @(pyr_fn_\d+_pyr_raw_response)\(\)", ir, re.M)
    require(entry == 1 and function is not None, "checked owned response ABI")
    data = []

    def make_span(value):
        symbol = f"@.pyr_raw_{len(data)}"
        literal = "".join(f"\\{byte:02X}" for byte in value)
        data.append(f'{symbol} = private constant [{len(value)} x i8] c"{literal}"')
        return f"{span} {{ ptr {symbol}, i64 {len(value)} }}"

    route = make_span(path.encode())
    header = f"{{ {span}, {span} }}"
    rows = ", ".join(f"{header} {{ {make_span(name)}, {make_span(value)} }}" for name, value in headers)
    return "\n".join([ir, *data, f"@pyr_raw_path = constant {route}",
                      f"@pyr_raw_headers = constant [{len(headers)} x {header}] [{rows}]",
                      f"@pyr_raw_count = constant i64 {len(headers)}", f"""
define i32 @pyr_raw_body(ptr %out) {{
  %reply = call {outcome} @{function[1]}()
  %value = extractvalue {outcome} %reply, 0
  %fault = extractvalue {outcome} %reply, 1
  store {payload} %value, ptr %out, align 8
  ret i32 %fault
}}
"""])


def build(args, source, path, headers, text, adapter=adapt):
    args.out.mkdir(parents=True, exist_ok=False)
    (args.out / "verified-leaf.py").write_text(text, encoding="utf-8", newline="\n")
    run(args.compiler.resolve(), "build", "verified-leaf.py", "-O0", "-o", "leaf", cwd=args.out)
    ir = args.out / "app.ll"
    code = adapter((args.out / "leaf.ll").read_text(), path, headers)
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
    report = {"source": sha256(source).hexdigest(), "compiler": sha256(args.compiler.read_bytes()).hexdigest(),
              "host": sha256(args.host.read_bytes()).hexdigest(),
              "elf": sha256((args.out / "app").read_bytes()).hexdigest()}
    (args.out / "build.json").write_text(json.dumps(report, indent=2) + "\n")


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    path, body, headers = analyze(source.decode())
    owned = A1["owned_literal"](body)
    text = f"def pyr_raw_response() -> bytes:\n    return {owned}\n\npyr_raw_response()\n"
    build(args, source, path, headers, text)


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError) as error:
        raise SystemExit(str(error)) from None
