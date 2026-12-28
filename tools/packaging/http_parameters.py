"""Compile static HTTP parameter declarations and evaluate their binding contract."""

from dataclasses import dataclass, replace
from http.cookies import _unquote as unquote_cookie
import math
import re
from urllib.parse import parse_qsl

from model_schema import (
    DeclarationError, DefaultValue, FieldDeclaration, Location, NATIVE_SCALARS, TypeRef,
    default_matches, with_constraints,
)
from validation_errors import UNSET, UnsupportedRequestInput, ValidationIssue, fail


HTTP_SOURCES = ("path", "query", "header", "cookie")
SCALARS = frozenset(NATIVE_SCALARS.values())
TRUE = frozenset({"1", "on", "t", "true", "y", "yes"})
FALSE = frozenset({"0", "off", "f", "false", "n", "no"})
NUMERIC_SPACE = (
    "\t\n\v\f\r \x85\xa0\u1680"
    "\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a"
    "\u2028\u2029\u202f\u205f\u3000"
)
INT_DIGITS = re.compile(r"[0-9]+(?:_[0-9]+)*")
I64_MIN, I64_MAX = -(1 << 63), (1 << 63) - 1
CONSTRAINT_ERRORS = {
    "ge": "greater_than_equal", "gt": "greater_than", "le": "less_than_equal",
    "lt": "less_than", "multiple_of": "multiple_of",
}


@dataclass(frozen=True)
class HttpOptions:
    declaration: FieldDeclaration
    convert_underscores: bool = True
    strict: bool = False
    allow_inf_nan: bool | None = None


@dataclass(frozen=True)
class HttpParameter:
    name: str
    source: str
    key: str
    type_ref: TypeRef
    default: DefaultValue | None
    repeated: bool
    strict: bool
    allow_inf_nan: bool
    declared_at: Location


@dataclass(frozen=True)
class HttpPlan:
    parameters: tuple[HttpParameter, ...]
    deferred: tuple[str, ...]


@dataclass(frozen=True)
class BoundHttpParameters:
    values: dict
    issues: tuple[ValidationIssue, ...]


class UnsupportedParameterValue(UnsupportedRequestInput):
    """A valid reference value outside the declared Native input domain."""

    def __init__(self, loc, domain):
        self.loc = loc
        self.domain = domain
        super().__init__(f"{'.'.join(map(str, loc))}: value is outside the Native {domain} domain")


def check_http_type(type_ref, location, *, repeatable, optional=True):
    if type_ref.kind == "optional" and optional:
        return check_http_type(type_ref.arguments[0], location, repeatable=repeatable, optional=False)
    if type_ref.kind == "list" and repeatable:
        check_http_type(type_ref.arguments[0], location, repeatable=False)
        return True
    if type_ref.kind not in SCALARS:
        raise DeclarationError(location, "expected a supported Native HTTP scalar or a query/header scalar list")
    if type_ref.kind == "f64" and any(c.kind == "multiple_of" for c in type_ref.constraints):
        raise DeclarationError(location, "float multiple_of is outside the supported HTTP parameter contract")
    return False


def parameter_source(parameter, path_names):
    if parameter.binding is not None:
        return parameter.binding.kind
    type_ref = parameter.type_ref
    if type_ref is not None and type_ref.kind == "named" and type_ref.name in {"fastapi.Request", "fastapi.Response"}:
        return "context"
    if parameter.name in path_names:
        return "path"
    if type_ref is not None:
        payload = type_ref.arguments[0] if type_ref.kind == "optional" else type_ref
        if payload.kind in {"model", "list", "generic"}:
            return "body"
    return "query"


def compile_http_plan(route, path_names):
    parameters, deferred = [], []
    for parameter in route.parameters:
        binding, type_ref = parameter.binding, parameter.type_ref
        source = parameter_source(parameter, path_names)
        if source not in HTTP_SOURCES:
            deferred.append(parameter.name)
            continue
        if type_ref is not None and type_ref.kind == "named" and type_ref.name in {
            "fastapi.Request", "fastapi.Response",
        }:
            if binding is not None:
                raise DeclarationError(binding.source, "request context parameters do not accept HTTP binding metadata")
        location = binding.source if binding is not None else parameter.source
        if parameter.name in path_names and source != "path":
            raise DeclarationError(location, f"{parameter.name!r} is a path parameter")
        if type_ref is None:
            raise DeclarationError(location, f"HTTP parameter {parameter.name!r} needs a Native type annotation")
        options = binding.http if binding is not None else None
        field = options.declaration if options is not None else None
        attributes = dict(field.attributes) if field is not None else {}
        alias = attributes.get("validation_alias") or attributes.get("alias")
        key = alias or parameter.name
        if not alias and source == "header" and (options is None or options.convert_underscores):
            key = key.replace("_", "-")
        if source == "header" and not key.isascii():
            raise DeclarationError(location, "HTTP header aliases must be ASCII")
        default = parameter.literal_default
        if parameter.default_at is not None and default is None and not parameter.required_default:
            raise DeclarationError(parameter.default_at, "HTTP parameter defaults must be Native literals")
        if field is not None and field.default is not None:
            if source == "path" or parameter.default_at is not None or binding.from_annotation:
                raise DeclarationError(field.default.source, "put HTTP parameter defaults in the function signature")
            default = field.default
        if source == "path":
            if binding is not None and parameter.default_at is not None:
                raise DeclarationError(parameter.default_at, "Path parameters cannot have explicit defaults")
            default = None
        if field is not None:
            # Annotated constraints follow the assigned parameter metadata in Pydantic.
            underlying = type_ref.arguments[0] if type_ref.kind == "optional" else type_ref
            combined = with_constraints(replace(underlying, constraints=()), field.constraints + underlying.constraints)
            type_ref = replace(type_ref, arguments=(combined,)) if type_ref.kind == "optional" else combined
        repeated = check_http_type(type_ref, location, repeatable=source in {"query", "header"})
        underlying = type_ref.arguments[0] if type_ref.kind == "optional" else type_ref
        if options is not None and options.allow_inf_nan is not None and underlying.kind != "f64":
            raise DeclarationError(location, "allow_inf_nan requires a float HTTP parameter")
        if default is not None and not default_matches(type_ref, default.value):
            raise DeclarationError(default.source, "HTTP default does not fit its Native type without coercion")
        parameters.append(HttpParameter(parameter.name, source, key, type_ref, default, repeated,
                                        options.strict and not repeated if options is not None else False,
                                        options is None or options.allow_inf_nan is not False, location))
    return HttpPlan(tuple(parameters), tuple(deferred))


def raw_values(query, headers):
    query_values, header_values, cookies = {}, {}, {}
    for key, value in parse_qsl(query.decode("latin-1"), keep_blank_values=True):
        query_values.setdefault(key, []).append(value)
    for raw_key, raw_value in headers:
        key, value = raw_key.decode("latin-1").lower(), raw_value.decode("latin-1")
        header_values.setdefault(key, []).append(value)
        if key == "cookie":
            for segment in value.split(";"):
                name, separator, content = segment.partition("=")
                if not separator:
                    name, content = "", name
                name, content = name.strip(), content.strip()
                if name or content:
                    cookies[name] = unquote_cookie(content)
    return query_values, header_values, cookies


def bind_http(plan, path, query, headers):
    """Evaluate a plan against decoded path captures and raw query/header bytes."""
    query_values, header_values, cookies = raw_values(query, headers)
    values, issues = {}, []
    sources = {"path": path, "query": query_values, "header": header_values, "cookie": cookies}
    for source in HTTP_SOURCES:
        for parameter in plan.parameters:
            if parameter.source != source:
                continue
            key = parameter.key.lower() if source == "header" else parameter.key
            raw = sources[source].get(key, UNSET)
            loc = (source, parameter.key)
            if raw is UNSET:
                if parameter.default is None:
                    issues.append(ValidationIssue(loc, "missing", None))
                else:
                    values[parameter.name] = parameter.default.value
                continue
            if source in {"query", "header"}:
                raw = tuple(raw) if parameter.repeated else raw[-1] if source == "query" else raw[0]
            value = convert(parameter.type_ref, raw, loc, parameter.strict, parameter.allow_inf_nan, issues)
            if value is not UNSET:
                values[parameter.name] = value
    ordered = {} if issues else {parameter.name: values[parameter.name] for parameter in plan.parameters}
    return BoundHttpParameters(ordered, tuple(issues))


def integer(raw, loc, strict, issues):
    if type(raw) is int:
        result = raw
    elif strict:
        return fail(issues, loc, "int_type", raw)
    else:
        token = raw.strip(NUMERIC_SPACE)
        negative = token.startswith("-")
        digits = token[1:] if token.startswith(("+", "-")) else token
        integer_part, dot, fraction = digits.partition(".")
        if not integer_part or integer_part.endswith("_") or (dot and (not fraction or fraction.strip("0"))):
            return fail(issues, loc, "int_parsing", raw)
        if integer_part.startswith("0"):
            integer_part = integer_part.lstrip("0_") or "0"
            # The pinned parser can still accept a minus following the
            # stripped positive zero prefix, but rejects another zero prefix.
            if not negative and integer_part.startswith("-"):
                negative = True
                integer_part = integer_part[1:].removeprefix("_")
                if integer_part.startswith("0") and integer_part != "0":
                    return fail(issues, loc, "int_parsing", raw)
        if INT_DIGITS.fullmatch(integer_part) is None:
            return fail(issues, loc, "int_parsing", raw)
        significant = integer_part.replace("_", "")
        if len(significant) > 19:
            raise UnsupportedParameterValue(loc, "i64")
        magnitude = int(significant or "0")
        result = -magnitude if negative else magnitude
    if not I64_MIN <= result <= I64_MAX:
        raise UnsupportedParameterValue(loc, "i64")
    return result


def floating(raw, loc, strict, allow_inf_nan, issues):
    if type(raw) is int:
        try:
            result = float(raw)
        except OverflowError as error:
            raise UnsupportedParameterValue(loc, "finite f64") from error
    elif strict:
        return fail(issues, loc, "float_type", raw)
    else:
        token = raw.strip(NUMERIC_SPACE)
        # The pinned underscore fallback parses the original, untrimmed spelling.
        if (not token.isascii() or token.startswith("_") or token.endswith("_") or "__" in token
                or ("_" in token and token != raw)):
            return fail(issues, loc, "float_parsing", raw)
        try:
            result = float(token.replace("_", ""))
        except ValueError:
            return fail(issues, loc, "float_parsing", raw)
    if not math.isfinite(result):
        if not allow_inf_nan:
            return fail(issues, loc, "finite_number", raw)
        raise UnsupportedParameterValue(loc, "finite f64")
    return result


def boolean(raw, loc, strict, issues):
    if strict:
        return fail(issues, loc, "bool_type", raw)
    text = str(raw).lower()
    if text in TRUE:
        return True
    if text in FALSE:
        return False
    return fail(issues, loc, "bool_parsing", raw)


def check_numeric(value, raw, bounds, loc, issues):
    failures = (
        ("multiple_of", lambda bound: value % bound != 0),
        ("le", lambda bound: value > bound),
        ("lt", lambda bound: value >= bound),
        ("ge", lambda bound: value < bound),
        ("gt", lambda bound: value <= bound),
    )
    for kind, test in failures:
        if kind in bounds and test(bounds[kind]):
            return fail(issues, loc, CONSTRAINT_ERRORS[kind], raw, {kind: bounds[kind]})
    return value


def convert(type_ref, raw, loc, strict, allow_inf_nan, issues):
    if type_ref.kind == "optional":
        return convert(type_ref.arguments[0], raw, loc, strict, allow_inf_nan, issues)
    bounds = {constraint.kind: constraint.value for constraint in type_ref.constraints}
    if type_ref.kind == "list":
        if len(raw) > bounds.get("max_length", len(raw)):
            return fail(issues, loc, "too_long", raw, {
                "field_type": "List", "max_length": bounds["max_length"], "actual_length": len(raw),
            })
        start = len(issues)
        items = tuple(convert(type_ref.arguments[0], item, (*loc, index), strict, allow_inf_nan, issues)
                      for index, item in enumerate(raw))
        if len(issues) != start:
            return UNSET
        if len(items) < bounds.get("min_length", 0):
            return fail(issues, loc, "too_short", raw, {
                "field_type": "List", "min_length": bounds["min_length"], "actual_length": len(items),
            })
        return items
    if type_ref.kind == "str":
        if type(raw) is not str:
            return fail(issues, loc, "string_type", raw)
        if len(raw) < bounds.get("min_length", 0):
            return fail(issues, loc, "string_too_short", raw, {"min_length": bounds["min_length"]})
        if len(raw) > bounds.get("max_length", len(raw)):
            return fail(issues, loc, "string_too_long", raw, {"max_length": bounds["max_length"]})
        return raw
    if type_ref.kind == "bool":
        return boolean(raw, loc, strict, issues)
    value = (integer(raw, loc, strict, issues) if type_ref.kind == "i64"
             else floating(raw, loc, strict, allow_inf_nan, issues))
    if type_ref.kind == "f64":
        bounds = {name: float(bound) for name, bound in bounds.items()}
    return value if value is UNSET else check_numeric(value, raw, bounds, loc, issues)
