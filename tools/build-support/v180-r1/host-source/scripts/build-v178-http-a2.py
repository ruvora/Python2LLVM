"""Lower the statically bound a2 request cache to typed Native functions."""
import ast
from copy import deepcopy
from dataclasses import dataclass
import keyword
from pathlib import Path
import runpy


ROOT = Path(__file__).resolve().parents[1]
A1 = runpy.run_path(str(ROOT / "scripts/build-v178-http-a1.py"))


def require(condition, reason):
    if not condition:
        raise ValueError(f"E1782 Unsupported a2 dependency declaration: {reason}")


@dataclass(frozen=True)
class Callback:
    slot: str
    increment: int


@dataclass(frozen=True)
class Lookup:
    argument: str
    callback: str
    use_cache: bool


def parse_callback(function):
    args = function.args
    require([ast.unparse(arg) for arg in args.args] == ["request: Request"] and not args.posonlyargs
            and not args.kwonlyargs and not args.vararg and not args.kwarg and not args.defaults
            and not getattr(function, "type_params", ()) and isinstance(function.returns, ast.Name)
            and function.returns.id == "int" and len(function.body) == 2, f"callback signature of {function.name}")
    update, result = function.body
    require(isinstance(update, ast.Assign) and len(update.targets) == 1 and
            isinstance(update.targets[0], ast.Attribute) and isinstance(update.value, ast.BinOp) and
            isinstance(update.value.op, ast.Add), f"request state mutation in {function.name}")
    slot = update.targets[0].attr
    increment = ast.literal_eval(update.value.right)
    require(not slot.startswith("_") and type(increment) is int and 0 <= increment <= (1 << 63) - 1 and
            A1["same"](update, f"request.state.{slot} = getattr(request.state, {slot!r}, 0) + {increment}") and
            A1["same"](result, f"return request.state.{slot}"), f"request state read/write in {function.name}")
    return Callback(slot, increment)


def parse_lookup(argument, callbacks):
    annotation = argument.annotation
    require(isinstance(annotation, ast.Subscript) and ast.unparse(annotation.value) == "Annotated" and
            isinstance(annotation.slice, ast.Tuple) and len(annotation.slice.elts) == 2, "Annotated[int, Depends(...)]")
    typ, dep = annotation.slice.elts
    require(isinstance(typ, ast.Name) and typ.id == "int" and isinstance(dep, ast.Call) and
            ast.unparse(dep.func) == "Depends" and len(dep.args) == 1 and isinstance(dep.args[0], ast.Name),
            "exact integer dependency callback")
    callback = dep.args[0].id
    require(callback in callbacks, f"resolved callback {callback}")
    require(len(dep.keywords) <= 1 and (not dep.keywords or dep.keywords[0].arg == "use_cache"), "request-cache option")
    use_cache = ast.literal_eval(dep.keywords[0].value) if dep.keywords else True
    require(type(use_cache) is bool, "literal use_cache flag")
    return Lookup(argument.arg, callback, use_cache)


def plan_cache(lookups, callbacks):
    cached, slot_totals, steps = {}, {}, []
    for index, lookup in enumerate(lookups):
        hit = cached.get(lookup.callback) if lookup.use_cache else None
        steps.append((lookup, hit))
        if hit is None:
            callback = callbacks[lookup.callback]
            total = slot_totals.get(callback.slot, 0) + callback.increment
            require(total <= (1 << 63) - 1, "checked i64 request state bound")
            slot_totals[callback.slot] = total
            # A bypassed lookup can seed an empty entry, but leaves a prior entry intact.
            cached.setdefault(lookup.callback, index)
    return steps


def plan(source):
    module = ast.parse(source)
    require(len(module.body) == 5, "module imports and app factory")
    context_import, type_import, fastapi_import, context, factory = module.body
    require(A1["same"](type_import, "from typing import Annotated") and
            A1["same"](fastapi_import, "from fastapi import Depends, FastAPI, Request") and
            isinstance(factory, ast.FunctionDef), "frozen imports and factory")
    opening, middleware, *decls, closing = factory.body
    callbacks, sources = {}, []
    require(isinstance(context, ast.Assign) and len(context.targets) == 1 and isinstance(context.targets[0], ast.Name) and
            isinstance(middleware, ast.AsyncFunctionDef), "context declaration and middleware")
    names = {factory.name, middleware.name, context.targets[0].id,
             "app", "Depends", "Annotated", "Request", "FastAPI", "getattr", "int", "ContextVar"}
    for decl in decls:
        require(isinstance(decl, (ast.FunctionDef, ast.AsyncFunctionDef)) and decl.name not in names,
                "unique statically declared callback or route")
        names.add(decl.name)
        if decl.decorator_list:
            sources.append(decl)
        else:
            callbacks[decl.name] = parse_callback(decl)
    require(bool(callbacks) and bool(sources), "dependency callbacks and HTTP routes")

    routes, shells = [], []
    for source_route in sources:
        require(isinstance(source_route, ast.AsyncFunctionDef) and len(source_route.body) == 1,
                "async route returning a flat response")
        args = source_route.args
        require(not args.posonlyargs and not args.kwonlyargs and not args.vararg and not args.kwarg and
                not args.defaults and not getattr(source_route, "type_params", ()) and source_route.returns is None,
                "exact dependency parameters")
        lookups = [parse_lookup(arg, callbacks) for arg in args.args]
        result = source_route.body[0]
        require(isinstance(result, ast.Return) and isinstance(result.value, ast.Dict), "flat response field mapping")
        fields = []
        allowed = {lookup.argument for lookup in lookups}
        for key, value in zip(result.value.keys, result.value.values):
            name = ast.literal_eval(key)
            require(isinstance(name, str) and name.isascii() and name.isidentifier() and not keyword.iskeyword(name)
                    and name != "self" and not name.startswith("__") and isinstance(value, ast.Name) and value.id in allowed,
                    "response field named from an exact dependency value")
            fields.append((name, value.id))
        require(bool(fields) and len(set(name for name, _ in fields)) == len(fields), "distinct response fields")
        routes.append((plan_cache(lookups, callbacks), fields))
        shell = deepcopy(source_route)
        shell.args.args = []
        shell.body = [ast.parse("return {}").body[0]]
        shells.append(shell)

    projection = deepcopy(factory)
    projection.decorator_list = factory.decorator_list
    projection.body = [opening, middleware, *shells, closing]
    shell_import = ast.parse("from fastapi import FastAPI, HTTPException, Request").body[0]
    shell_source = ast.unparse(ast.Module(body=[context_import, shell_import, context, projection], type_ignores=[]))
    transport, spans = A1["analyze"](shell_source)
    return transport, spans, callbacks, routes


def native_source(transport, callbacks, routes):
    leaf = A1["native_source"](transport)
    status, body = leaf.split("def http_a1_body", 1)
    _, tail = body.split(f"    if route == {len(routes)}:", 1)
    helpers, branches = [], []
    parameters = {name: f"dependency_{index}" for index, name in enumerate(callbacks)}
    for name, callback in callbacks.items():
        helpers.extend([f"def {parameters[name]}(value: int) -> int:",
                        f"    return value + {callback.increment}", ""])

    for index, (steps, fields) in enumerate(routes):
        class_name = f"HttpCacheReply{index}"
        helpers.append(f"class {class_name}:")
        helpers.extend(f"    {name}: int" for name, _ in fields)
        formals = ", ".join(f"field_{i}: int" for i in range(len(fields)))
        helpers.append(f"    def __init__(self, {formals}) -> None:")
        helpers.extend(f"        self.{name} = field_{i}" for i, (name, _) in enumerate(fields))
        helpers.extend(["", f"def cache_route_{index}() -> bytes:"])
        slots = dict.fromkeys(callbacks[item.callback].slot for item, _ in steps)
        slots = {slot: f"request_slot_{i}" for i, slot in enumerate(slots)}
        helpers.extend(f"    {binding} = 0" for binding in slots.values())
        arguments = {}
        for call_index, (lookup, hit) in enumerate(steps):
            name = f"value_{call_index}"
            if hit is not None:
                helpers.append(f"    {name} = value_{hit}")
            else:
                binding = slots[callbacks[lookup.callback].slot]
                helpers.extend([f"    {name} = {parameters[lookup.callback]}({binding})", f"    {binding} = {name}"])
            arguments[lookup.argument] = name
        returned = ", ".join(arguments[value] for _, value in fields)
        helpers.extend([f"    return __pyrustc_json_encode({class_name}({returned}))", ""])
        branches.extend([f"    if route == {index}:", f"        return cache_route_{index}()"])
    return "\n".join([*helpers, status.rstrip(), "", "def http_a1_body(route: int, predicate: bool) -> bytes:",
                      *branches, f"    if route == {len(routes)}:", tail])


def main():
    args = A1["build_arguments"](__doc__)
    source = args.source.read_bytes()
    transport, spans, callbacks, routes = plan(source.decode("utf-8"))
    lowered = native_source(transport, callbacks, routes)
    A1["build"](args, source, transport, spans, lowered, relative_leaf_path=True)


if __name__ == "__main__":
    try:
        main()
    except (SyntaxError, ValueError, TypeError) as error:
        raise SystemExit(str(error)) from None
