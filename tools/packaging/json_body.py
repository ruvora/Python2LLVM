"""Compile JSON body plans and evaluate the bounded FastAPI reference contract."""

import json
import math
from dataclasses import dataclass, replace
from email.message import Message

from http_parameters import (
    SCALARS, bind_http, boolean, check_numeric, floating, integer, parameter_source,
)
from model_schema import (
    DeclarationError, DefaultValue, FieldDeclaration, Location, ModelSchema, Symbol, TypeRef,
    default_matches, with_constraints,
)
from validation_errors import UNSET, UnsupportedRequestInput, ValidationIssue, fail, render_validation_response


# These limits are the V175 json_syntax_support.c input envelope.
DOCUMENT_LIMIT = 64 * 1024 * 1024
STRING_LIMIT = 16 * 1024 * 1024
DEPTH_LIMIT = 64
NUMBER_LIMIT = 256
MISSING_BODY = object()


@dataclass(frozen=True)
class BodyOptions:
    declaration: FieldDeclaration
    embed: bool = False
    strict: bool = False
    allow_inf_nan: bool | None = None


@dataclass(frozen=True)
class BodyParameter:
    name: str
    key: str
    type_ref: TypeRef
    default: DefaultValue | None
    strict: bool
    allow_inf_nan: bool
    declared_at: Location


@dataclass(frozen=True)
class JsonBodyPlan:
    parameters: tuple[BodyParameter, ...]
    embedded: bool
    models: tuple[ModelSchema, ...]


@dataclass(frozen=True)
class TypedRecord:
    model: Symbol
    fields: tuple


@dataclass(frozen=True)
class BoundRequest:
    values: dict
    issues: tuple[ValidationIssue, ...] = ()
    status: int | None = None
    detail: str | None = None

    def validation_response(self):
        if self.status == 422:
            return render_validation_response(self.issues)
        return None


class UnsupportedJsonBody(UnsupportedRequestInput):
    """An input outside the V175-compatible JSON representation profile."""


class BodyParseError(ValueError):
    def __init__(self, status, *, issue=None, detail=None):
        super().__init__(detail or issue.code)
        self.status, self.issue, self.detail = status, issue, detail


@dataclass(frozen=True)
class ObjectPairs:
    pairs: list


def check_type(type_ref, by_symbol, used, location, *, purpose="JSON body"):
    if type_ref.kind in {"optional", "list"}:
        check_type(type_ref.arguments[0], by_symbol, used, location, purpose=purpose)
    elif type_ref.kind == "model":
        symbol = type_ref.declaration
        if symbol not in by_symbol:
            raise DeclarationError(location, f"{purpose} model declaration was not resolved")
        if symbol not in used:
            model = by_symbol[symbol]
            used[symbol] = model
            for field in model.fields:
                check_type(field.type_ref, by_symbol, used, field.source, purpose=purpose)
    elif type_ref.kind not in SCALARS:
        raise DeclarationError(location, f"unsupported type in a static {purpose}")
    if type_ref.kind == "f64" and any(constraint.kind == "multiple_of" for constraint in type_ref.constraints):
        raise DeclarationError(location, f"float multiple_of is outside the supported {purpose} contract")


def compile_json_plan(route, path_names, models):
    by_symbol = {model.symbol: model for model in models}
    used, parameters, embed = {}, [], False
    for parameter in route.parameters:
        if parameter_source(parameter, path_names) != "body":
            continue
        options = parameter.binding.body if parameter.binding is not None else None
        location = parameter.binding.source if options is not None else parameter.source
        if parameter.name in path_names:
            raise DeclarationError(location, f"{parameter.name!r} is a path parameter")
        type_ref = parameter.type_ref
        if type_ref is None:
            raise DeclarationError(location, "JSON body parameter requires a Native type annotation")
        default = parameter.literal_default
        if parameter.default_at is not None and default is None and not parameter.required_default:
            raise DeclarationError(parameter.default_at, "JSON body defaults must be Native literals")
        aliases = {}
        if options is not None:
            field = options.declaration
            aliases = dict(field.attributes)
            inner = type_ref.arguments[0] if type_ref.kind == "optional" else type_ref
            combined = with_constraints(replace(inner, constraints=()), field.constraints + inner.constraints)
            type_ref = replace(type_ref, arguments=(combined,)) if type_ref.kind == "optional" else combined
            if field.default is not None:
                if parameter.binding.from_annotation or parameter.default_at is not None:
                    raise DeclarationError(field.default.source, "put JSON body defaults in the function signature")
                default = field.default
            embed = embed or options.embed
            if options.allow_inf_nan is not None and inner.kind != "f64":
                raise DeclarationError(location, "allow_inf_nan requires a float body parameter")
            if options.strict and inner.kind == "model":
                raise DeclarationError(location, "strict model instance validation is outside the JSON body contract")
        check_type(type_ref, by_symbol, used, location)
        if default is not None and not default_matches(type_ref, default.value):
            raise DeclarationError(default.source, "JSON body default does not fit its Native type without coercion")
        key = aliases.get("validation_alias") or aliases.get("alias") or parameter.name
        parameters.append(BodyParameter(parameter.name, key, type_ref, default,
                                        options.strict if options is not None else False,
                                        options is None or options.allow_inf_nan is not False, location))
    return JsonBodyPlan(tuple(parameters), embed or len(parameters) > 1, tuple(used.values()))


def json_content_type(content_type):
    if not content_type:
        return False
    message = Message()
    message["content-type"] = content_type
    return (message.get_content_maintype() == "application"
            and (message.get_content_subtype() == "json" or message.get_content_subtype().endswith("+json")))


def checked_text(text):
    try:
        size = len(text.encode("utf-8"))
    except UnicodeEncodeError as error:
        raise UnsupportedJsonBody("unpaired Unicode surrogate") from error
    if size > STRING_LIMIT:
        raise UnsupportedJsonBody("JSON string exceeds the V175 UTF-8 size limit")
    return text


def prepare_value(raw, depth=0):
    if isinstance(raw, (ObjectPairs, list)) and depth >= DEPTH_LIMIT:
        raise UnsupportedJsonBody("JSON nesting exceeds the V175 depth limit")
    if isinstance(raw, ObjectPairs):
        # Preserve the first key position and the last value, even for escaped duplicate keys.
        return {checked_text(key): prepare_value(value, depth + 1) for key, value in raw.pairs}
    if isinstance(raw, list):
        return [prepare_value(item, depth + 1) for item in raw]
    if type(raw) is str:
        return checked_text(raw)
    if type(raw) is float and not math.isfinite(raw):
        raise UnsupportedJsonBody("nonfinite JSON number")
    return raw


def decode_body(plan, body, content_type):
    if not plan.parameters or not body:
        return MISSING_BODY
    if len(body) > DOCUMENT_LIMIT:
        raise UnsupportedJsonBody("JSON body exceeds the V175 document limit")
    if not json_content_type(content_type):
        try:
            body.decode("utf-8")
        except UnicodeDecodeError as error:
            raise UnsupportedJsonBody("non-UTF-8 raw body") from error
        return body

    oversized_number = False

    def parse_number(token, parse):
        nonlocal oversized_number
        if len(token) > NUMBER_LIMIT:
            oversized_number = True
            return 0
        return parse(token)

    try:
        raw = json.loads(body, object_pairs_hook=ObjectPairs,
                         parse_int=lambda token: parse_number(token, int),
                         parse_float=lambda token: parse_number(token, float))
    except json.JSONDecodeError as error:
        issue = ValidationIssue(("body", error.pos), "json_invalid", {}, {"error": error.msg})
        raise BodyParseError(422, issue=issue) from error
    except UnicodeDecodeError as error:
        raise BodyParseError(400, detail="There was an error parsing the body") from error
    except RecursionError as error:
        raise UnsupportedJsonBody("JSON nesting exceeds the V175 depth limit") from error
    if json.detect_encoding(body) not in {"utf-8", "utf-8-sig"}:
        raise UnsupportedJsonBody("JSON encodings other than UTF-8 are outside the Native body profile")
    if oversized_number:
        raise UnsupportedJsonBody("JSON numeric token exceeds the V175 number limit")
    return prepare_value(raw)


def model_value(model, by_symbol, raw, loc, issues):
    if not isinstance(raw, dict):
        return fail(issues, loc, "model_attributes_type", raw)
    chosen, values = set(), []
    start = len(issues)
    for field in model.fields:
        key = field.validation_alias if field.validation_alias is not None else field.name
        field_loc = (*loc, key)
        if key in raw:
            chosen.add(key)
            values.append(convert_json(field.type_ref, by_symbol, raw[key], field_loc, issues))
        elif field.required:
            fail(issues, field_loc, "missing", raw)
        else:
            values.append(field.default.value)
    if model.extra == "forbid":
        for key, value in raw.items():
            if key not in chosen:
                fail(issues, (*loc, key), "extra_forbidden", value)
    return TypedRecord(model.symbol, tuple(values)) if len(issues) == start else UNSET


def list_value(type_ref, by_symbol, raw, loc, issues, allow_inf_nan):
    if not isinstance(raw, list):
        return fail(issues, loc, "list_type", raw)
    bounds = {constraint.kind: constraint.value for constraint in type_ref.constraints}
    if len(raw) > bounds.get("max_length", len(raw)):
        return fail(issues, loc, "too_long", raw, {
            "field_type": "List", "max_length": bounds["max_length"], "actual_length": len(raw),
        })
    start = len(issues)
    values = tuple(convert_json(type_ref.arguments[0], by_symbol, item, (*loc, index), issues,
                                allow_inf_nan=allow_inf_nan) for index, item in enumerate(raw))
    if len(issues) != start:
        return UNSET
    if len(values) < bounds.get("min_length", 0):
        return fail(issues, loc, "too_short", raw, {
            "field_type": "List", "min_length": bounds["min_length"], "actual_length": len(values),
        })
    return values


def convert_json(type_ref, by_symbol, raw, loc, issues, *, strict=False, allow_inf_nan=True):
    kind = type_ref.kind
    if kind == "optional":
        if raw is None:
            return None
        return convert_json(type_ref.arguments[0], by_symbol, raw, loc, issues,
                            strict=strict, allow_inf_nan=allow_inf_nan)
    if kind == "model":
        return model_value(by_symbol[type_ref.declaration], by_symbol, raw, loc, issues)
    if kind == "list":
        return list_value(type_ref, by_symbol, raw, loc, issues, allow_inf_nan)
    value = raw.decode("utf-8") if type(raw) is bytes and not strict else raw
    bounds = {constraint.kind: constraint.value for constraint in type_ref.constraints}
    if kind == "str":
        if type(value) is not str:
            return fail(issues, loc, "string_type", raw)
        if len(value) < bounds.get("min_length", 0):
            return fail(issues, loc, "string_too_short", raw, {"min_length": bounds["min_length"]})
        if len(value) > bounds.get("max_length", len(value)):
            return fail(issues, loc, "string_too_long", raw, {"max_length": bounds["max_length"]})
        return value
    if kind == "bool":
        if type(value) is bool:
            return value
        if type(value) is float and not strict and value.is_integer():
            value = int(value)
        if type(value) not in {str, int}:
            return fail(issues, loc, "bool_type", raw)
        result = boolean(value, loc, strict, issues)
    elif kind == "i64":
        if type(value) is float and not strict:
            if not value.is_integer():
                return fail(issues, loc, "int_from_float", raw)
            value = int(value)
        if type(value) is bool and not strict:
            value = int(value)
        if type(value) not in {str, int}:
            return fail(issues, loc, "int_type", raw)
        result = integer(value, loc, strict, issues)
    else:
        bounds = {name: float(bound) for name, bound in bounds.items()}
        if type(value) is bool and not strict:
            value = int(value)
        if type(value) is float:
            result = value
        elif type(value) in {str, int}:
            result = floating(value, loc, strict, allow_inf_nan, issues)
        else:
            return fail(issues, loc, "float_type", raw)
    if result is UNSET:
        if value is not raw:
            issues[-1] = replace(issues[-1], input=raw)
        return UNSET
    return check_numeric(result, raw, bounds, loc, issues)


def bind_json(plan, raw):
    by_symbol = {model.symbol: model for model in plan.models}
    values, issues = {}, []
    for parameter in plan.parameters:
        loc = ("body", parameter.key) if plan.embedded else ("body",)
        if plan.embedded and raw is not MISSING_BODY and not isinstance(raw, (dict, bytes)):
            fail(issues, loc, "missing", None)
            continue
        selected = ((raw.get(parameter.key, MISSING_BODY) if isinstance(raw, dict) else MISSING_BODY)
                    if plan.embedded else raw)
        if selected is MISSING_BODY:
            if parameter.default is None:
                fail(issues, loc, "missing", None)
            else:
                values[parameter.name] = parameter.default.value
            continue
        value = convert_json(parameter.type_ref, by_symbol, selected, loc, issues,
                             strict=parameter.strict, allow_inf_nan=parameter.allow_inf_nan)
        if value is not UNSET:
            values[parameter.name] = value
    return BoundRequest({} if issues else values, tuple(issues), 422 if issues else None)


def bind_request(http_plan, json_plan, path, query, headers, body):
    """Evaluate declarations in FastAPI order without executing a user endpoint."""
    headers = tuple(headers)
    content_type = next((value.decode("latin-1") for key, value in headers if key.lower() == b"content-type"), None)
    try:
        parsed = decode_body(json_plan, body, content_type)
    except BodyParseError as error:
        issues = (error.issue,) if error.issue is not None else ()
        return BoundRequest({}, issues, error.status, error.detail)
    http = bind_http(http_plan, path, query, headers)
    body_result = bind_json(json_plan, parsed)
    issues = http.issues + body_result.issues
    return BoundRequest({} if issues else {**http.values, **body_result.values}, issues, 422 if issues else None)
