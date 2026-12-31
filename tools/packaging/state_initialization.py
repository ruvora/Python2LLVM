"""Typed initialization recipes for the bounded service state profile."""

import ast
from dataclasses import dataclass

from model_schema import NATIVE_SCALARS, DeclarationError, ModelSchema, Symbol, TypeRef, native_default
from response_projection import ObjectValue, ResponseValidationFailed, UnsupportedResponse, validate_result
from response_shapes import mapping_value
from route_graph import MISSING, StartupEnvironment


UNKNOWN = TypeRef("unresolved")
STRING = TypeRef("str")


def map_type(value):
    return TypeRef("generic", (STRING, value), name="dict")


def storage_type(type_ref, source):
    if type_ref.kind in {*NATIVE_SCALARS.values(), "model", "none", "unresolved"}:
        return TypeRef(type_ref.kind, declaration=type_ref.declaration)
    if type_ref.kind in {"optional", "list"}:
        return TypeRef(type_ref.kind, (storage_type(type_ref.arguments[0], source),))
    if (value := mapping_value(type_ref)) is not None:
        return map_type(storage_type(value, source))
    raise DeclarationError(source, f"unsupported shared state type {type_ref.name or type_ref.kind!r}")


def merge_types(expected, actual, source):
    if actual == UNKNOWN or expected == actual:
        return expected
    if expected == UNKNOWN:
        return actual
    if expected.kind == "optional" and actual.kind != "optional":
        if actual.kind == "none":
            return expected
        return TypeRef("optional", (merge_types(expected.arguments[0], actual, source),))
    if (expected.kind, expected.name, expected.declaration) == (actual.kind, actual.name, actual.declaration):
        return TypeRef(expected.kind, tuple(merge_types(a, b, source) for a, b in
                                            zip(expected.arguments, actual.arguments, strict=True)),
                       expected.declaration, expected.name)
    raise DeclarationError(source, f"incompatible shared state types {expected.kind!r} and {actual.kind!r}")


def is_resolved(type_ref):
    return type_ref != UNKNOWN and all(is_resolved(argument) for argument in type_ref.arguments)


@dataclass(frozen=True)
class InitialValue:
    kind: str
    value: str | int | float | bool | None = None
    items: tuple["InitialValue", ...] = ()
    fields: tuple[tuple[str, "InitialValue"], ...] = ()
    declaration: Symbol | None = None
    environment: StartupEnvironment | None = None


def component_type(values, source):
    result = UNKNOWN
    for value in values:
        result = merge_types(result, value, source)
    return result


def compile_initial(node, scope, analyzer, require):
    source = scope.location(node)
    if (origin := analyzer.storage_origin(node, scope)) is not None:
        return InitialValue("reference", declaration=origin), require(origin)
    if isinstance(node, ast.Constant) or isinstance(node, ast.UnaryOp):
        try:
            value = ast.literal_eval(node)
        except (SyntaxError, ValueError) as error:
            raise DeclarationError(source, "expected a static state scalar") from error
        value = native_default(value, source)
        if type(value) is str:
            try:
                value.encode("utf-8")
            except UnicodeEncodeError as error:
                raise DeclarationError(source, "state string initializer requires valid UTF-8") from error
        return InitialValue("scalar", value), TypeRef("none" if value is None else NATIVE_SCALARS[type(value).__name__])
    configured = analyzer.configuration(node, scope, allow_startup=True)
    if isinstance(configured, StartupEnvironment):
        return InitialValue("environment", environment=configured), configured.type_ref
    if configured is not MISSING and type(configured) is str:
        return InitialValue("scalar", configured), STRING
    if isinstance(node, ast.List):
        entries = tuple(compile_initial(item, scope, analyzer, require) for item in node.elts)
        return InitialValue("list", items=tuple(value for value, _ in entries)), TypeRef(
            "list", (component_type((type_ref for _, type_ref in entries), source),),
        )
    if isinstance(node, ast.Dict):
        entries = []
        for key, value in zip(node.keys, node.values):
            if not isinstance(key, ast.Constant) or type(key.value) is not str:
                scope.fail(key or node, "state mapping initialization requires literal string keys")
            initial, type_ref = compile_initial(value, scope, analyzer, require)
            entries.append((key.value, initial, type_ref))
        return InitialValue("dict", fields=tuple((key, value) for key, value, _ in entries)), map_type(
            component_type((type_ref for _, _, type_ref in entries), source),
        )
    if isinstance(node, ast.Call):
        model = analyzer.reference(node.func, scope)
        if isinstance(model, ModelSchema) and not node.args and all(k.arg is not None for k in node.keywords):
            fields = tuple((key.arg, compile_initial(key.value, scope, analyzer, require)[0]) for key in node.keywords)
            if len({key for key, _ in fields}) != len(fields):
                scope.fail(node, "duplicate model initializer argument")
            return InitialValue("model", fields=fields, declaration=model.symbol), TypeRef("model", declaration=model.symbol)
    scope.fail(node, "unsupported shared state initializer")


def model_input(value):
    if isinstance(value, dict):
        return ObjectValue(tuple(value), tuple(model_input(item) for item in value.values()))
    if isinstance(value, list):
        return tuple(model_input(item) for item in value)
    return value


def evaluate_initial(initial, live, models):
    kind = initial.kind
    if kind == "scalar":
        return initial.value
    if kind == "environment":
        from os import environ
        env = initial.environment
        value = environ.get(env.key, env.default)
        if env.required and value is None:
            raise ValueError("required Native startup environment value is missing")
        if env.conversion == "int":
            try:
                if value is None or not value.isascii():
                    raise ValueError
                number = int(value)
                if not -(1 << 63) <= number < (1 << 63):
                    raise ValueError
                return number
            except ValueError:
                raise ValueError("invalid Native startup integer") from None
        if env.conversion == "bool":
            return bool(value)
        if value is not None:
            try:
                value.encode("utf-8")
            except UnicodeEncodeError:
                raise ValueError("invalid UTF-8 in Native startup configuration") from None
        return value
    if kind == "reference":
        return live[initial.declaration]
    if kind == "list":
        return [evaluate_initial(item, live, models) for item in initial.items]
    fields = {key: evaluate_initial(value, live, models) for key, value in initial.fields}
    if kind == "dict":
        return fields
    if kind == "model":
        return validate_result(TypeRef("model", declaration=initial.declaration), model_input(fields), models)
    raise ValueError(f"unsupported state initialization operation {kind}")


def materialize_state(plan, models, modules=None, *, evaluate=evaluate_initial):
    """Development evaluator. Commit new module values only after initialization succeeds."""
    if plan.unresolved:
        raise DeclarationError(plan.unresolved[0].source, "shared state type is unresolved")
    shared = {} if modules is None else modules
    live, allocated = {}, {}
    model_table = {model.symbol: model for model in models}
    try:
        for step in plan.initialization:
            if step.lifetime == "module" and step.symbol in shared:
                live[step.symbol] = shared[step.symbol]
                continue
            try:
                value = evaluate(step.initial, live, model_table)
            except (ResponseValidationFailed, UnsupportedResponse) as error:
                raise DeclarationError(step.symbol.source, f"invalid model state initializer: {error}") from error
            live[step.symbol] = value
            if step.lifetime == "module":
                allocated[step.symbol] = value
    except BaseException:
        for symbol in plan.cleanup:
            allocated.pop(symbol, None)
            live.pop(symbol, None)
        raise
    shared.update(allocated)
    return live
