"""Discover shared state and its initialization from resolved service declarations."""

import ast
from dataclasses import dataclass, replace
from functools import reduce

from dependency_graph import compile_dependency_graph
from model_schema import DeclarationError, Location, ModelSchema, NATIVE_SCALARS, Symbol, TypeRef
from response_shapes import local_writes, mapping_value
from route_graph import EXTERNAL_MEMBERS, MISSING, External, Function, LocalModule, Router
from state_initialization import (
    InitialValue, STRING, UNKNOWN, compile_initial, is_resolved, map_type, merge_types, storage_type,
)


@dataclass(frozen=True)
class StateAccess:
    function: Symbol
    storage: Symbol
    operation: str
    source: Location
    syntax_end: tuple[int, int]
    origin: bool = False


@dataclass(frozen=True)
class StateCall:
    function: Symbol
    source: Location
    syntax_end: tuple[int, int]
    kind: str
    target: Symbol | None = None
    name: str = ""


@dataclass(frozen=True)
class StateInitialization:
    symbol: Symbol
    lifetime: str
    type_ref: TypeRef | None
    initial: InitialValue


@dataclass(frozen=True)
class StateAlias:
    module: str
    name: str
    storage: Symbol


@dataclass(frozen=True)
class ApplicationStateField:
    name: str
    symbol: Symbol
    storage: Symbol


@dataclass(frozen=True)
class StatePlan:
    application: Symbol
    members: tuple[ApplicationStateField, ...]
    module_aliases: tuple[StateAlias, ...]
    initialization: tuple[StateInitialization, ...]
    accesses: tuple[StateAccess, ...]
    calls: tuple[StateCall, ...]
    unresolved: tuple[Symbol, ...]
    # Startup rollback applies only to values acquired by this initialization.
    cleanup: tuple[Symbol, ...]
    application_shutdown: tuple[Symbol, ...]
    module_shutdown: tuple[Symbol, ...]


@dataclass(frozen=True)
class Value:
    type_ref: TypeRef = UNKNOWN
    owner: Symbol | None = None
    member: bool = False
    context: str = ""


def carries_alias(value):
    type_ref = value.type_ref
    while type_ref.kind == "optional":
        type_ref = type_ref.arguments[0]
    inline = type_ref.kind in NATIVE_SCALARS.values() or type_ref.kind == "none"
    return bool(value.context) or (value.owner is not None and not inline)


def join_values(left, right):
    type_ref = left.type_ref if left.type_ref == right.type_ref else UNKNOWN
    if (left.owner, left.member, left.context) == (right.owner, right.member, right.context):
        return replace(left, type_ref=type_ref)
    if carries_alias(left) or carries_alias(right):
        return Value(type_ref, context="ambiguous")
    return Value(type_ref)


class StateAnalysis:
    def __init__(self, analyzer, resources=None):
        self.analyzer = analyzer
        self.app = analyzer.selected_app
        self.resources = resources or {}
        self.types, self.recipes, self.accesses, self.calls = {}, {}, {}, {}
        self.initializing, self.walking = set(), set()
        self.annotations = {}
        for symbol, type_ref, source in analyzer.state_annotations:
            self.annotations.setdefault(symbol, []).append((type_ref, source))
        for member in self.app.state.values():
            if member.annotation is not None:
                self.annotations.setdefault(member.storage, []).append((member.annotation, member.symbol.source))
        for symbol, source in analyzer.state_sources.items():
            # CORS collections are lowered into the HTTP plan. If a route or
            # another initializer needs the Python value it still calls require.
            if symbol in analyzer.middleware_collections and not source.startup:
                continue
            if source.startup or (source.scope.outer is None and source.application in {None, self.app.instance}):
                self.require(symbol)
        for member in self.app.state.values():
            self.require(member.storage)

    def constrain(self, symbol, type_ref, source):
        self.types[symbol] = merge_types(self.types[symbol], storage_type(type_ref, source), source)

    def require(self, symbol):
        if symbol in self.initializing:
            raise DeclarationError(symbol.source, "cyclic shared state initialization")
        if symbol not in self.recipes:
            declaration = self.analyzer.state_sources[symbol]
            self.initializing.add(symbol)
            try:
                self.types[symbol] = UNKNOWN
                for hint, location in self.annotations.get(symbol, ()):
                    self.constrain(symbol, hint, location)
                initial, inferred = compile_initial(declaration.expression, declaration.scope, self.analyzer, self.require)
                self.constrain(symbol, inferred, declaration.scope.location(declaration.expression))
                self.recipes[symbol] = initial
            finally:
                self.initializing.remove(symbol)
        return self.types[symbol]

    def record_access(self, symbol, fn, node, operation, *, origin=False):
        if operation != "read" and symbol in self.analyzer.middleware_collections:
            fn.scope.fail(node, "cannot mutate a CORS configuration collection")
        access = StateAccess(fn.symbol, symbol, operation, fn.scope.location(node),
                             (node.end_lineno, node.end_col_offset), origin)
        self.accesses[access] = None

    def use(self, symbol, fn, node, operation="read"):
        type_ref = self.require(symbol)
        self.record_access(symbol, fn, node, operation, origin=operation == "read")
        return Value(type_ref, symbol)

    def record_call(self, fn, node, kind, target=None, name=""):
        call = StateCall(fn.symbol, fn.scope.location(node), (node.end_lineno, node.end_col_offset), kind, target, name)
        self.calls[call] = None

    def resolved_name(self, node, fn, env):
        if isinstance(node, ast.Name):
            return None if node.id in env else fn.scope.lookup(node.id)
        if isinstance(node, ast.Attribute):
            module = self.resolved_name(node.value, fn, env)
            if isinstance(module, LocalModule):
                return module.scope.lookup(node.attr)
            if isinstance(module, External) and node.attr in EXTERNAL_MEMBERS.get(module.name, ()):
                return External(f"{module.name}.{node.attr}")
        return None

    def refreshed(self, value):
        if value.owner is not None and not value.member:
            return replace(value, type_ref=self.types[value.owner])
        return value

    def expression(self, node, fn, env):
        if node is None:
            return Value(TypeRef("none"))
        if isinstance(node, ast.Name) and node.id in env:
            value = env[node.id]
            if value.context == "ambiguous":
                fn.scope.fail(node, "ambiguous shared state alias")
            if value.owner is not None:
                self.record_access(value.owner, fn, node, "read")
            return self.refreshed(value)
        if (isinstance(node, ast.Name) or isinstance(node, ast.Attribute) and
                isinstance(self.resolved_name(node.value, fn, env), LocalModule)):
            if (symbol := self.analyzer.storage_origin(node, fn.scope)) is not None:
                return self.use(symbol, fn, node)
        if isinstance(node, ast.Constant):
            if type(node.value) is bytes:
                return Value(TypeRef("bytes"))
            kind = "none" if node.value is None else NATIVE_SCALARS.get(type(node.value).__name__)
            return Value(TypeRef(kind)) if kind else Value()
        target = self.resolved_name(node, fn, env)
        if isinstance(target, Router) and target.is_app:
            return Value(context="app" if target is self.app else "other_app")
        if isinstance(node, ast.Attribute):
            base = self.expression(node.value, fn, env)
            if base.context == "composite":
                fn.scope.fail(node, "indirect access through a composite shared state alias")
            if (base.context, node.attr) == ("request", "app"):
                return Value(context="app")
            if node.attr == "state" and base.context in {"app", "request", "other_app"}:
                if base.context == "other_app":
                    fn.scope.fail(node, "state of another app instance is unsupported")
                return Value(context=f"{base.context}_state")
            if base.context == "app_state":
                member = self.app.state.get(node.attr)
                if member is None:
                    fn.scope.fail(node, "undeclared application state field")
                return self.use(member.storage, fn, node)
            if base.type_ref.kind == "model":
                schema = self.analyzer.models[base.type_ref.declaration]
                result = next((field.type_ref for field in schema.fields if field.name == node.attr), UNKNOWN)
                return Value(result, base.owner, member=True)
            return Value(UNKNOWN, base.owner, member=True)
        if isinstance(node, ast.Subscript):
            container = self.expression(node.value, fn, env)
            if container.context == "composite":
                fn.scope.fail(node, "indirect access through a composite shared state alias")
            if container.context == "app_state":
                fn.scope.fail(node, "dynamic application state key")
            if isinstance(node.slice, ast.Slice):
                return Value(UNKNOWN, container.owner, member=True)
            key = self.expression(node.slice, fn, env)
            return self.item(container, key, fn, node)
        if isinstance(node, ast.Call):
            return self.call(node, fn, env)
        if isinstance(node, ast.Await):
            return self.expression(node.value, fn, env)
        if isinstance(node, (ast.IfExp, ast.BoolOp)):
            if isinstance(node, ast.IfExp):
                self.expression(node.test, fn, env)
                alternatives = (node.body, node.orelse)
            else:
                alternatives = node.values
            value = reduce(join_values, (self.expression(alternative, fn, env) for alternative in alternatives))
            if value.context == "ambiguous":
                fn.scope.fail(node, "ambiguous shared state alias in conditional expression")
            return value
        if isinstance(node, ast.BinOp):
            operands = (self.expression(node.left, fn, env), self.expression(node.right, fn, env))
            left, right = (value.type_ref for value in operands)
            left = left.arguments[0] if left.kind == "optional" else left
            right = right.arguments[0] if right.kind == "optional" else right
            if isinstance(node.op, (ast.Add, ast.Sub, ast.Mult)) and {left.kind, right.kind} <= {"i64", "f64"}:
                return Value(TypeRef("f64" if "f64" in {left.kind, right.kind} else "i64"))
            return Value(context="composite") if any(map(carries_alias, operands)) else Value()
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
            value = self.expression(node.operand, fn, env)
            return Value(value.type_ref) if value.type_ref.kind in {"i64", "f64"} else Value()
        if isinstance(node, (ast.Dict, ast.List, ast.Tuple)):
            values = [self.expression(child.value if isinstance(child, ast.Starred) else child, fn, env)
                      for child in ast.iter_child_nodes(node)]
            if any(map(carries_alias, values)):
                return Value(context="composite")
            return Value()
        for child in ast.iter_child_nodes(node):
            if isinstance(child, ast.expr):
                self.expression(child, fn, env)
        return Value()

    def item(self, base, key, fn, node):
        type_ref = base.type_ref
        expected = TypeRef("i64") if type_ref.kind == "list" else STRING
        result = type_ref.arguments[0] if type_ref.kind == "list" else mapping_value(type_ref)
        if base.owner is not None:
            if result is None:
                fn.scope.fail(node, "shared state indexing requires a list or string-keyed mapping")
            if key.type_ref == UNKNOWN or storage_type(key.type_ref, fn.scope.location(node)) != expected:
                fn.scope.fail(node, "shared state index type is not proven")
        return Value(result or UNKNOWN, base.owner, member=True)

    def mutate(self, base, type_ref, fn, node, operation):
        if base.member:
            fn.scope.fail(node, "nested shared state mutation is outside the supported profile")
        self.constrain(base.owner, type_ref, fn.scope.location(node))
        self.use(base.owner, fn, node, operation)

    def call(self, node, fn, env):
        arguments = [self.expression(arg, fn, env) for arg in node.args]
        keywords = {kw.arg: self.expression(kw.value, fn, env) for kw in node.keywords}
        if isinstance(node.func, ast.Attribute):
            base = self.expression(node.func.value, fn, env)
            if base.context == "composite":
                fn.scope.fail(node, "indirect access through a composite shared state alias")
            if base.owner is not None:
                if node.func.attr == "get" and mapping_value(base.type_ref) is not None and len(arguments) == 1 and not keywords:
                    member = self.item(base, arguments[0], fn, node)
                    self.record_access(base.owner, fn, node, "read")
                    self.record_call(fn, node, "checked", name="dict.get")
                    return Value(TypeRef("optional", (member.type_ref,)), base.owner, member=True)
                if node.func.attr == "append" and base.type_ref.kind == "list" and len(arguments) == 1 and not keywords:
                    if carries_alias(arguments[0]):
                        fn.scope.fail(node, "cannot append an untracked shared state alias")
                    if arguments[0].type_ref == UNKNOWN:
                        fn.scope.fail(node, "shared state append value type is not proven")
                    self.mutate(base, TypeRef("list", (arguments[0].type_ref,)), fn, node, "append")
                    self.record_call(fn, node, "checked", name="list.append")
                    return Value(TypeRef("none"))
                fn.scope.fail(node, "unsupported method on shared state")
            if (base.type_ref.kind == "list" and node.func.attr == "append"
                    and len(arguments) == 1 and not keywords and not carries_alias(arguments[0])):
                self.record_call(fn, node, "checked", name="list.append")
                return Value(TypeRef("none"))
        target = self.resolved_name(node.func, fn, env)
        if target == External("base64.b64encode"):
            if len(arguments) != 1 or node.keywords or isinstance(node.args[0], ast.Starred):
                fn.scope.fail(node, "Native base64.b64encode requires one positional bytes argument")
            if arguments[0].type_ref not in {UNKNOWN, TypeRef("bytes")}:
                fn.scope.fail(node.args[0], "Native base64.b64encode requires bytes")
            self.record_call(fn, node, "checked", name=target.name)
            return Value(TypeRef("bytes"))
        if isinstance(target, ModelSchema):
            self.record_call(fn, node, "checked", target.symbol, name="model constructor")
            context = "composite" if any(map(carries_alias, (*arguments, *keywords.values()))) else ""
            return Value(TypeRef("model", declaration=target.symbol), context=context)
        if isinstance(target, Function):
            self.record_call(fn, node, "project", target.symbol)
            params = tuple(param.name for param in target.parameters)
            if None in keywords or len(arguments) > len(params):
                fn.scope.fail(node, "unsupported arguments in shared state helper analysis")
            provided = dict(zip(params, arguments))
            provided.update(keywords)
            return self.return_value(target, provided)
        if (isinstance(node.func, ast.Name) and node.func.id in {"len", "range"} and target is MISSING
                and len(arguments) == 1 and not keywords):
            self.record_call(fn, node, "checked", name="len")
            return Value(TypeRef("i64"))
        if any(value.context in {"request", "app", "app_state", "composite"}
               for value in (*arguments, *keywords.values())):
            fn.scope.fail(node, "dynamic application state key or state object escape")
        if any(value.owner is not None and carries_alias(value) for value in (*arguments, *keywords.values())):
            fn.scope.fail(node, "unresolved call with shared state argument")
        if isinstance(target, External) and target.name == "fastapi.HTTPException":
            self.record_call(fn, node, "checked", name=target.name)
        elif (isinstance(target, External) and target.name == "asyncio.sleep" and len(node.args) == 1
              and isinstance(node.args[0], ast.Constant) and type(node.args[0].value) is int
              and node.args[0].value == 0 and not node.keywords):
            self.record_call(fn, node, "checkpoint", name=target.name)
        elif target in (External("asyncio.sleep"), External("pyrustc_io.sleep"),
                        External("pyrustc_io.tcp_exchange")):
            expected, result = {
                "asyncio.sleep": (1, "none"),
                "pyrustc_io.sleep": (2, "none"),
                "pyrustc_io.tcp_exchange": (5, "bytes"),
            }[target.name]
            if len(arguments) != expected or node.keywords or any(isinstance(arg, ast.Starred) for arg in node.args):
                fn.scope.fail(node, f"{target.name} requires {expected} positional arguments")
            self.record_call(fn, node, "external_io", name=target.name)
            return Value(TypeRef(result))
        elif isinstance(target, External) and target.name.startswith("pyrustc_http."):
            operation = target.name.removeprefix("pyrustc_http.")
            if node.keywords or any(isinstance(arg, ast.Starred) for arg in node.args):
                fn.scope.fail(node, "Native HTTP operations require positional arguments")
            self.record_call(fn, node, "external_io", name=target.name)
            if operation == "environment_optional":
                return Value(TypeRef("optional", (STRING,)))
            return Value(TypeRef({"get": "bytes", "post": "bytes", "json": "bytes", "environment": "str"}.get(operation, "none")))
        elif isinstance(target, External) and target.name.startswith("pyrustc_pg."):
            name = target.name.removeprefix("pyrustc_pg.")
            result = {
                "execute": "i64", "fetch_int": "i64", "fetch_bool": "bool",
                "fetch_text": "str", "fetch_bytes": "bytes", "fetch_is_null": "bool",
                "fetch_rows": "i64", "fetch_row": "i64", "row_count": "i64",
                "row_int": "i64", "row_text": "str", "execute_schema": "i64",
            }.get(name, "none")
            if node.keywords or any(isinstance(arg, ast.Starred) for arg in node.args):
                fn.scope.fail(node, "PostgreSQL operations require positional typed arguments")
            self.record_call(fn, node, "external_io", name=target.name)
            scalar = {"fetchval_int": "i64", "fetchval_bool": "bool", "fetchval_text": "str"}.get(name)
            return Value(TypeRef("optional", (TypeRef(scalar),)) if scalar else TypeRef(result))
        elif (isinstance(node.func, ast.Name) and node.func.id == "getattr" and target is MISSING
              and len(arguments) == 3 and arguments[0].context == "request_state"
              and isinstance(node.args[1], ast.Constant) and type(node.args[1].value) is str and not keywords):
            self.record_call(fn, node, "checked", name="request state getattr")
        else:
            name = node.func.id if isinstance(node.func, ast.Name) else ast.unparse(node.func)
            blocking = target is MISSING and name in {"open", "input", "print"}
            self.record_call(fn, node, "blocking" if blocking else "unknown", name=name)
        return Value()

    def write(self, target, value, fn, env, *, delete=False):
        if isinstance(target, ast.Name):
            env[target.id] = Value() if delete else value
            return
        if carries_alias(value):
            fn.scope.fail(target, "cannot store an untracked shared state alias in a container or field")
        if isinstance(target, ast.Subscript):
            base = self.expression(target.value, fn, env)
            if base.context == "composite":
                fn.scope.fail(target, "indirect access through a composite shared state alias")
            if base.context == "app_state":
                fn.scope.fail(target, "dynamic application state key")
            if base.owner is not None:
                if base.member:
                    fn.scope.fail(target, "nested shared state mutation is outside the supported profile")
                if isinstance(target.slice, ast.Slice):
                    fn.scope.fail(target, "shared state slice mutation is unsupported")
                self.item(base, self.expression(target.slice, fn, env), fn, target)
                if delete:
                    self.use(base.owner, fn, target, "delete")
                    return
                if value.type_ref == UNKNOWN:
                    fn.scope.fail(target, "shared state write value type is not proven")
                shape = TypeRef("list", (value.type_ref,)) if base.type_ref.kind == "list" else map_type(value.type_ref)
                self.mutate(base, shape, fn, target, "write")
            return
        if isinstance(target, ast.Attribute):
            base = self.expression(target.value, fn, env)
            module = self.resolved_name(target.value, fn, env)
            if (base.context in {"app_state", "composite"} or base.owner is not None
                    or isinstance(module, LocalModule) and target.attr in module.scope.storage):
                fn.scope.fail(target, "whole-slot or record field replacement of shared state is unsupported")
            return
        fn.scope.fail(target, "unsupported shared state assignment target")

    def statements(self, statements, fn, env, returned):
        for node in statements:
            if isinstance(node, ast.Return):
                returned.append(self.expression(node.value, fn, env))
                return False
            if isinstance(node, ast.Raise):
                self.expression(node.exc, fn, env)
                return False
            if isinstance(node, (ast.Assign, ast.AnnAssign)):
                value = self.expression(node.value, fn, env)
                if isinstance(node, ast.AnnAssign) and value.owner is not None and not value.member:
                    self.constrain(value.owner, self.analyzer.hint(node.annotation, fn.scope).type_ref,
                                   fn.scope.location(node.annotation))
                if (isinstance(node, ast.AnnAssign) and isinstance(node.value, ast.List)
                        and not node.value.elts and isinstance(node.target, ast.Name)):
                    annotation = self.analyzer.hint(node.annotation, fn.scope).type_ref
                    if annotation.kind == "list":
                        value = Value(annotation)
                for target in node.targets if isinstance(node, ast.Assign) else (node.target,):
                    self.write(target, value, fn, env)
            elif isinstance(node, ast.If):
                self.expression(node.test, fn, env)
                left, right = env.copy(), env.copy()
                left_reaches_next = self.statements(node.body, fn, left, returned)
                right_reaches_next = self.statements(node.orelse, fn, right, returned)
                if left_reaches_next and right_reaches_next:
                    env.update({name: join_values(left.get(name, Value()), right.get(name, Value()))
                                for name in left.keys() | right.keys()})
                elif left_reaches_next or right_reaches_next:
                    env.update(left if left_reaches_next else right)
                else:
                    return False
            elif isinstance(node, ast.For) and isinstance(node.target, ast.Name) and not node.orelse:
                container = self.expression(node.iter, fn, env)
                if container.owner is not None and container.type_ref.kind != "list":
                    fn.scope.fail(node, "shared state iteration requires a list")
                element = container.type_ref.arguments[0] if container.type_ref.kind == "list" else UNKNOWN
                loop = env.copy()
                loop[node.target.id] = Value(element, container.owner, member=True)
                if self.statements(node.body, fn, loop, returned):
                    for name, before in env.items():
                        after = loop.get(name, Value())
                        if name != node.target.id and (before.owner, before.member) != (after.owner, after.member):
                            if before.owner is not None or after.owner is not None:
                                fn.scope.fail(node, "ambiguous shared state alias across iterations")
                    env.update({name: join_values(env.get(name, Value()), after) for name, after in loop.items()})
            elif isinstance(node, (ast.Break, ast.Continue)):
                return False
            elif isinstance(node, ast.Delete):
                for target in node.targets:
                    self.write(target, Value(), fn, env, delete=True)
            elif isinstance(node, ast.Expr):
                self.expression(node.value, fn, env)
            elif not isinstance(node, ast.Pass):
                fn.scope.fail(node, "unsupported statement in shared state analysis")
        return True

    def scan(self, fn, supplied):
        if fn.symbol in self.walking:
            raise DeclarationError(fn.symbol.source, "recursive shared state analysis is unsupported")
        self.walking.add(fn.symbol)
        try:
            env = dict.fromkeys(local_writes(fn.node.body), Value())
            if fn.application_parameter is not None:
                env[fn.application_parameter] = Value(context="app")
            for parameter in fn.parameters:
                type_ref = parameter.type_ref or UNKNOWN
                if type_ref.name == "fastapi.Request":
                    env[parameter.name] = Value(context="request")
                else:
                    env[parameter.name] = Value(type_ref)
                if parameter.name in supplied:
                    value = supplied[parameter.name]
                    if value.owner is not None and not value.member and type_ref != UNKNOWN:
                        self.constrain(value.owner, type_ref, parameter.source)
                    env[parameter.name] = value
            returned = []
            if fn.symbol in self.resources:
                from resource_lifetimes import resource_body

                acquire, yielded, cleanup = resource_body(fn)
                if self.statements(acquire, fn, env, returned):
                    returned.append(self.expression(yielded.value, fn, env))
                    self.statements(cleanup, fn, env, [])
                return returned
            if self.statements(fn.node.body, fn, env, returned):
                returned.append(Value(TypeRef("none")))
            return returned
        finally:
            self.walking.remove(fn.symbol)

    def return_value(self, fn, supplied):
        values = [self.refreshed(value) for value in self.scan(fn, supplied)]
        if not values:
            return Value()
        result = reduce(join_values, values)
        if result.context == "ambiguous":
            raise DeclarationError(fn.symbol.source, "ambiguous shared state return alias")
        if fn.returns is None:
            return result
        type_ref = (self.resources[fn.symbol].value_type if fn.symbol in self.resources
                    else fn.returns.type_ref)
        if type_ref.name == "fastapi.Request" and result.context != "request":
            raise DeclarationError(fn.symbol.source, "unproven Request context in function return")
        if type_ref.name == "fastapi.FastAPI" and result.context not in {"app", "other_app"}:
            raise DeclarationError(fn.symbol.source, "unproven App context in function return")
        if result.owner is not None and not result.member:
            self.constrain(result.owner, type_ref, fn.symbol.source)
            return self.refreshed(result)
        return replace(result, type_ref=type_ref)

    def route(self, route):
        graph = compile_dependency_graph(route, self.analyzer, plan_resources=bool(self.resources))
        pending = {}
        for occurrence in graph.occurrences:
            supplied = pending.pop(occurrence.path, {})
            value = self.return_value(self.analyzer.functions[occurrence.target], supplied)
            if occurrence.argument is not None:
                pending.setdefault(occurrence.path[:-1], {})[occurrence.argument] = value
        self.scan(self.analyzer.functions[route.endpoint], pending.get((), {}))

    def plan(self):
        owned_members = {member.symbol for member in self.app.state.values()}
        initialization = []
        application_startup = False
        for symbol, source in self.analyzer.state_sources.items():
            if symbol not in self.recipes:
                continue
            lifetime = "application" if source.scope.outer is not None or symbol in owned_members else "module"
            if source.startup:
                if lifetime == "module" and application_startup:
                    raise DeclarationError(symbol.source, "startup environment reads would cross module and application initialization order")
                application_startup |= lifetime == "application"
            type_ref = self.types[symbol]
            initialization.append(StateInitialization(
                symbol, lifetime, type_ref if is_resolved(type_ref) else None, self.recipes[symbol],
            ))
        module_aliases = tuple(
            StateAlias(module.scope.module, name, canonical)
            for module in self.analyzer.modules.values() for name, canonical in module.scope.storage.items()
            if canonical in self.recipes and self.analyzer.state_sources[canonical].scope.outer is None
            and canonical not in owned_members
        )
        return StatePlan(
            self.app.instance, tuple(ApplicationStateField(key, member.symbol, member.storage)
                                     for key, member in self.app.state.items()),
            module_aliases, tuple(initialization), tuple(self.accesses), tuple(self.calls),
            tuple(step.symbol for step in initialization if step.type_ref is None),
            tuple(step.symbol for step in reversed(initialization)),
            tuple(step.symbol for step in reversed(initialization) if step.lifetime == "application"),
            tuple(step.symbol for step in reversed(initialization) if step.lifetime == "module"),
        )


def compile_state_plan(graph, analyzer, *, resources=None):
    analysis = StateAnalysis(analyzer, resources)
    for route in graph.routes:
        analysis.route(route)
    return analysis.plan()
