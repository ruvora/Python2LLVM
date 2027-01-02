"""Compile response projections and evaluate their bounded FastAPI contract."""

from dataclasses import dataclass
import json
import math

from http_parameters import I64_MAX, I64_MIN
from json_body import TypedRecord, check_type, convert_json
from model_schema import DeclarationError, ModelSchema, Symbol, TypeRef
from response_shapes import ListShape, ObjectShape, ReturnAlternative, ReturnAnalysis, mapping_value
from validation_errors import UNSET, UnsupportedRequestInput


@dataclass(frozen=True)
class ResponsePlan:
    endpoint: Symbol
    status: int
    selection: str
    schema: TypeRef | None
    by_alias: bool
    alternatives: tuple[ReturnAlternative, ...]
    models: tuple[ModelSchema, ...]


@dataclass(frozen=True)
class ObjectValue:
    """Slots for a string-keyed JSON object, in its source field order."""
    keys: tuple[str, ...]
    values: tuple

    def __post_init__(self):
        if (len(self.keys) != len(self.values) or any(type(key) is not str for key in self.keys)
                or len(set(self.keys)) != len(self.keys)):
            raise UnsupportedResponse("invalid response object slots")

    def items(self):
        return zip(self.keys, self.values, strict=True)


@dataclass(frozen=True)
class ProjectedResponse:
    status: int
    headers: tuple[tuple[bytes, bytes], ...]
    body: bytes


class UnsupportedResponse(ValueError):
    """The endpoint result is outside the planned Native representation."""


class ResponseValidationFailed(ValueError):
    """The selected response schema rejected the endpoint result."""


def check_response_type(type_ref, models, used, location):
    mapped = mapping_value(type_ref)
    if mapped is not None:
        if mapped.kind == "union":
            raise DeclarationError(location, "heterogeneous response mappings require fixed return fields")
        check_response_type(mapped, models, used, location)
    elif type_ref.kind in {"list", "optional"}:
        check_response_type(type_ref.arguments[0], models, used, location)
    elif type_ref.kind != "none":
        check_type(type_ref, models, used, location, purpose="JSON response")


def check_return_shape(shape, models, used, location, *, has_schema):
    if shape is None:
        if not has_schema:
            raise DeclarationError(location, "cannot resolve a static JSON return shape")
    elif isinstance(shape, ObjectShape):
        for _, field in shape.fields:
            check_return_shape(field, models, used, location, has_schema=has_schema)
    elif isinstance(shape, ListShape):
        if not shape.empty:
            check_return_shape(shape.element, models, used, location, has_schema=has_schema)
    else:
        check_response_type(shape, models, used, location)


def compile_response_plan(route, analyzer):
    """Record source return edges and the effective response schema, independently."""
    explicit = route.response_type
    if explicit is not None:
        selection, schema = ("disabled", None) if explicit.kind == "none" else ("explicit", explicit)
    elif route.return_type is not None and route.return_type.kind != "none":
        selection, schema = "annotation", route.return_type
    else:
        selection, schema = "inferred", None
    status = route.status_code or 200
    if status not in {200, 201, 204} or (status == 204 and schema is not None):
        raise DeclarationError(route.source, "unsupported status and JSON response schema combination")
    models, used = analyzer.models, {}
    if schema is not None:
        check_response_type(schema, models, used, route.source)
    alternatives = ReturnAnalysis(analyzer, analyzer.functions[route.endpoint]).edges()
    for alternative in alternatives:
        if alternative.shape == TypeRef("http_json"):
            if schema is not None or status == 204:
                raise DeclarationError(alternative.source, "dynamic HTTP JSON requires an unmodeled response with a body")
            continue
        check_return_shape(alternative.shape, models, used, alternative.source, has_schema=schema is not None)
    if any(alternative.shape == TypeRef("http_json") for alternative in alternatives) and any(
            alternative.shape != TypeRef("http_json") for alternative in alternatives):
        raise DeclarationError(route.source, "dynamic HTTP JSON cannot be mixed with another response shape")
    return ResponsePlan(route.endpoint, status, selection, schema,
                        route.response_by_alias if schema is not None else True, alternatives, tuple(used.values()))


def record_pairs(value, models):
    if value.model not in models:
        raise UnsupportedResponse("unknown response model declaration")
    names = (field.name for field in models[value.model].fields)
    yield from zip(names, value.fields, strict=True)


def validate_result(schema, value, models):
    kind = schema.kind
    if kind == "optional":
        return None if value is None else validate_result(schema.arguments[0], value, models)
    if kind == "model":
        model = models[schema.declaration]
        if isinstance(value, TypedRecord) and value.model == model.symbol:
            # Pinned Pydantic accepts an existing instance of the same model.
            return value
        if isinstance(value, ObjectValue):
            pairs = tuple(value.items())
        elif isinstance(value, TypedRecord):
            pairs = tuple(record_pairs(value, models))
        else:
            raise ResponseValidationFailed("expected a model or a fixed-field object")
        result, names = [], set()
        for field in model.fields:
            name = field.validation_alias if field.validation_alias is not None else field.name
            raw = next((item for key, item in pairs if key == name), UNSET)
            if raw is UNSET:
                if field.required:
                    raise ResponseValidationFailed(f"missing response field {name!r}")
                result.append(field.default.value)
            else:
                names.add(name)
                result.append(validate_result(field.type_ref, raw, models))
        if model.extra == "forbid" and isinstance(value, ObjectValue) and any(key not in names for key, _ in pairs):
            raise ResponseValidationFailed("extra response field")
        return TypedRecord(model.symbol, tuple(result))
    if kind == "list":
        if type(value) is not tuple:
            raise ResponseValidationFailed("expected a response list")
        bounds = {constraint.kind: constraint.value for constraint in schema.constraints}
        if not bounds.get("min_length", 0) <= len(value) <= bounds.get("max_length", len(value)):
            raise ResponseValidationFailed("response list length is out of bounds")
        return tuple(validate_result(schema.arguments[0], item, models) for item in value)
    mapped = mapping_value(schema)
    if mapped is not None:
        if not isinstance(value, ObjectValue):
            raise ResponseValidationFailed("expected a string-keyed response object")
        return ObjectValue(value.keys, tuple(validate_result(mapped, item, models) for item in value.values))
    if kind == "none":
        if value is not None:
            raise ResponseValidationFailed("expected a null response")
        return None
    try:
        result = convert_json(schema, models, value, ("response",), [], allow_inf_nan=False)
    except UnsupportedRequestInput as error:
        raise UnsupportedResponse(str(error)) from error
    if result is UNSET:
        raise ResponseValidationFailed("invalid response scalar")
    return result


def json_float(value, *, pydantic_format):
    if not math.isfinite(value):
        raise UnsupportedResponse("nonfinite response float")
    text = repr(value)
    if not pydantic_format or "e" not in text:
        return text
    coefficient, exponent = text.split("e")
    exponent = int(exponent)
    if exponent == -5:
        sign = "-" if coefficient.startswith("-") else ""
        return sign + "0.0000" + coefficient.lstrip("-").replace(".", "")
    return f"{coefficient}e{exponent:+d}"


def json_scalar(shape, value, *, pydantic_format):
    kind = shape.kind
    if kind == "f64" and type(value) is float:
        return json_float(value, pydantic_format=pydantic_format)
    if kind == "i64" and type(value) is int and I64_MIN <= value <= I64_MAX:
        return str(value)
    if kind == "none" and value is None:
        return "null"
    if (kind == "bool" and type(value) is bool) or (kind == "str" and type(value) is str):
        return json.dumps(value, ensure_ascii=False)
    raise UnsupportedResponse(f"result does not fit the Native {kind} return slot")


def json_chunks(shape, value, models, *, by_alias, pydantic_format):
    def emit(child_shape, child):
        return json_chunks(child_shape, child, models, by_alias=by_alias, pydantic_format=pydantic_format)

    if isinstance(shape, TypeRef) and shape.kind == "optional":
        if value is None:
            yield "null"
        else:
            yield from emit(shape.arguments[0], value)
        return
    if isinstance(shape, ListShape) or (isinstance(shape, TypeRef) and shape.kind == "list"):
        if type(value) is not tuple or (isinstance(shape, ListShape) and shape.empty and value):
            raise UnsupportedResponse("result does not fit the Native list return slot")
        item_shape = shape.element if isinstance(shape, ListShape) else shape.arguments[0]
        yield "["
        for index, item in enumerate(value):
            if index:
                yield ","
            yield from emit(item_shape, item)
        yield "]"
        return

    if isinstance(shape, ObjectShape):
        if not isinstance(value, ObjectValue) or value.keys != tuple(key for key, _ in shape.fields):
            raise UnsupportedResponse("result does not fit the return edge's fixed JSON fields")
        fields = ((key, child_shape, item) for (key, child_shape), item in zip(shape.fields, value.values, strict=True))
    elif (mapped := mapping_value(shape)) is not None:
        if not isinstance(value, ObjectValue):
            raise UnsupportedResponse("result does not fit the string-keyed mapping return slot")
        fields = ((key, mapped, item) for key, item in value.items())
    elif shape.kind == "model":
        if not isinstance(value, TypedRecord) or value.model != shape.declaration:
            raise UnsupportedResponse("result does not fit the Native record return slot")
        model = models[shape.declaration]
        fields = (
            (field.serialization_alias if by_alias and field.serialization_alias is not None else field.name,
             field.type_ref, item)
            for field, item in zip(model.fields, value.fields, strict=True) if not field.exclude
        )
        if not pydantic_format:
            # jsonable_encoder builds a dictionary, so duplicate aliases use
            # the last value without moving the key.
            unique = {key: (child_shape, item) for key, child_shape, item in fields}
            fields = ((key, *slot) for key, slot in unique.items())
    else:
        yield json_scalar(shape, value, pydantic_format=pydantic_format)
        return
    yield "{"
    for index, (key, child_shape, item) in enumerate(fields):
        if index:
            yield ","
        yield json.dumps(key, ensure_ascii=False)
        yield ":"
        yield from emit(child_shape, item)
    yield "}"


def render_response(plan, alternative, value):
    """Produce a complete response from one already-evaluated return edge."""
    if type(alternative) is not int or not 0 <= alternative < len(plan.alternatives):
        raise UnsupportedResponse("unknown return edge")
    models = {model.symbol: model for model in plan.models}
    if plan.schema is not None:
        try:
            value = validate_result(plan.schema, value, models)
        except ResponseValidationFailed:
            body = b"Internal Server Error"
            return ProjectedResponse(500, ((b"content-length", str(len(body)).encode("ascii")),
                                           (b"content-type", b"text/plain; charset=utf-8")), body)
    shape = plan.schema if plan.schema is not None else plan.alternatives[alternative].shape
    try:
        body = "".join(json_chunks(shape, value, models, by_alias=plan.by_alias,
                                   pydantic_format=plan.schema is not None)).encode("utf-8")
    except UnicodeEncodeError as error:
        raise UnsupportedResponse("unpaired Unicode surrogate in response") from error
    json_header = (b"content-type", b"application/json")
    if plan.status == 204:
        return ProjectedResponse(204, (json_header,), b"")
    return ProjectedResponse(plan.status, ((b"content-length", str(len(body)).encode("ascii")), json_header), body)
