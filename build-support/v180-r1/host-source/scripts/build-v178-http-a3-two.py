"""Compile an original HTTP function with two verified suspending child calls."""

import ast
from decimal import Decimal
import keyword
from pathlib import Path
import re
import runpy


CONTEXT = runpy.run_path(str(Path(__file__).with_name("build-v178-http-a3-context.py")))
same, require, json_body = (CONTEXT.get(name) for name in ("same", "require", "json_body"))


def plan(source):
    module = ast.parse(source)
    library, imports, child, factory = module.body[1:] if ast.get_docstring(module) is not None else module.body
    require(same(library, "import anyio") and same(imports, "from fastapi import FastAPI, Request"),
            "timer and request imports")
    require(isinstance(child, ast.AsyncFunctionDef) and ast.unparse(child.args) == "value: str" and
            ast.unparse(child.returns) == "str" and not child.decorator_list and len(child.body) == 2 and
            same(child.body[1], "return value"), "user child signature and return")
    await_node = child.body[0]
    require(isinstance(await_node, ast.Expr) and isinstance(await_node.value, ast.Await) and
            isinstance(await_node.value.value, ast.Call), "single child timer")
    call = await_node.value.value
    require(ast.unparse(call.func) == "anyio.sleep" and len(call.args) == 1 and not call.keywords, "AnyIO timer")
    time = ast.literal_eval(call.args[0])
    require(type(time) in (int, float) and 0 <= time <= 60, "literal timer duration")
    micros = Decimal(str(time)) * 1_000_000
    require(micros == int(micros), "microsecond timer precision")
    require(isinstance(factory, ast.FunctionDef) and factory.name == "create_app"
            and ast.unparse(factory.args) == "" and ast.unparse(factory.returns) == "FastAPI"
            and not factory.decorator_list, "application factory")
    start, endpoint, health, finish = factory.body
    require(same(start, "app = FastAPI()") and same(finish, "return app"), "static route registration")

    def path_of(fn):
        require(isinstance(fn, ast.AsyncFunctionDef) and len(fn.decorator_list) == 1 and fn.returns is None,
                "direct async endpoint")
        decorator = fn.decorator_list[0]
        require(isinstance(decorator, ast.Call) and ast.unparse(decorator.func) == "app.get"
                and len(decorator.args) == 1 and not decorator.keywords, "GET registration")
        path = ast.literal_eval(decorator.args[0])
        require(type(path) is str and re.fullmatch(r"/[A-Za-z0-9/_-]+", path), "static route")
        return path

    path, health_path = path_of(endpoint), path_of(health)
    require(path != health_path and ast.unparse(endpoint.args) == "request: Request" and ast.unparse(health.args) == ""
            and len(health.body) == 1 and isinstance(health.body[0], ast.Return), "exact route arguments")
    health_reply = json_body(ast.literal_eval(health.body[0].value))
    require(len(endpoint.body) == 3 and child.name != endpoint.name, "two distinct child call sites")
    names, headers = [], []
    for stmt in endpoint.body[:2]:
        require(isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name)
                and isinstance(stmt.value, ast.Await) and isinstance(stmt.value.value, ast.Call), "bound awaited call")
        call = stmt.value.value
        require(ast.unparse(call.func) == child.name and len(call.args) == 1 and not call.keywords
                and isinstance(call.args[0], ast.Call) and len(call.args[0].args) == 2, "resolved child")
        header = ast.literal_eval(call.args[0].args[0])
        name = stmt.targets[0].id
        require(isinstance(header, str) and re.fullmatch(r"[a-z0-9-]+", header)
                and same(stmt, f'{name} = await {child.name}(request.headers.get({header!r}, ""))')
                and name not in names, "distinct request-local values")
        names.append(name)
        headers.append(header.encode())
    terminal = endpoint.body[-1]
    require(isinstance(terminal, ast.Return) and isinstance(terminal.value, ast.Dict), "both results returned")
    fields = {}
    for key, value in zip(terminal.value.keys, terminal.value.values):
        label = ast.literal_eval(key)
        require(type(label) is str and label.isascii() and label.isidentifier() and
                label not in fields and label != "self" and not keyword.iskeyword(label)
                and isinstance(value, ast.Name) and value.id in names, "source result mapping")
        fields[label] = f"envelope.{['first', 'second'][names.index(value.id)]}"
    require(set(fields.values()) == {"envelope.first", "envelope.second"}, "both results observed")
    timer_source = f'''async def {child.name}(payload: bytes) -> bytes:
    saved = payload + b""
    await __pyrustc_http_sleep({int(micros)})
    return saved

async def {endpoint.name}(left: bytes, right: bytes) -> bytes:
    first = await {child.name}(left)
    second = await {child.name}(right)
    return first + second
'''
    return (path, health_path, health_reply, fields, int(micros), endpoint.name), timer_source, headers


def main():
    args = CONTEXT["A1"]["build_arguments"](__doc__)
    source = args.source.read_bytes()
    resolved, timer, headers = plan(source.decode())
    CONTEXT["build"](args, source, resolved, timer, ("first", "second"),
                     zip(("first_header", "second_header"), headers))


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, TypeError, ValueError, IndexError) as error:
        raise SystemExit(str(error)) from None
