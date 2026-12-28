"""Shared validation issues and the pinned FastAPI 422 wire format."""

from dataclasses import dataclass
from decimal import Decimal
from fractions import Fraction
import json
import math


UNSET = object()

FIXED_MESSAGES = {
    "missing": "Field required",
    "int_type": "Input should be a valid integer",
    "int_parsing": "Input should be a valid integer, unable to parse string as an integer",
    "int_from_float": "Input should be a valid integer, got a number with a fractional part",
    "float_type": "Input should be a valid number",
    "float_parsing": "Input should be a valid number, unable to parse string as a number",
    "finite_number": "Input should be a finite number",
    "bool_type": "Input should be a valid boolean",
    "bool_parsing": "Input should be a valid boolean, unable to interpret input",
    "string_type": "Input should be a valid string",
    "list_type": "Input should be a valid list",
    "model_attributes_type": "Input should be a valid dictionary or object to extract fields from",
    "extra_forbidden": "Extra inputs are not permitted",
    "json_invalid": "JSON decode error",
}
NUMERIC_MESSAGES = {
    "greater_than_equal": ("ge", "greater than or equal to"),
    "greater_than": ("gt", "greater than"),
    "less_than_equal": ("le", "less than or equal to"),
    "less_than": ("lt", "less than"),
    "multiple_of": ("multiple_of", "a multiple of"),
}
LENGTH_MESSAGES = {
    "string_too_short": ("min_length", "at least", "character"),
    "string_too_long": ("max_length", "at most", "character"),
    "too_short": ("min_length", "at least", "item"),
    "too_long": ("max_length", "at most", "item"),
}


class UnsupportedRequestInput(ValueError):
    """Input outside the declared Native contract rather than a validation issue."""


@dataclass(frozen=True)
class ValidationIssue:
    loc: tuple[str | int, ...]
    code: str
    input: object
    ctx: dict | None = None


@dataclass(frozen=True)
class ValidationResponse:
    status: int
    headers: tuple[tuple[bytes, bytes], ...]
    body: bytes


def fail(issues, loc, code, raw, ctx=None):
    issues.append(ValidationIssue(loc, code, raw, ctx))
    return UNSET


def display_number(value):
    if type(value) is int:
        return str(value)
    if type(value) is not float or not math.isfinite(value):
        raise ValueError("validation bounds require a finite Native number")
    magnitude = abs(value)
    shortest = Decimal(repr(magnitude))
    _, digits, exponent = shortest.as_tuple()
    step = Decimal((0, (1,), exponent))
    # Pydantic's Rust formatter chooses the larger magnitude in a shortest
    # decimal tie, where Python repr can choose the even last digit.
    if 2 * (Fraction(magnitude) - Fraction(shortest)) == Fraction(step):
        incremented = str(int("".join(map(str, digits))) + 1)
        neighbor = Decimal((0, tuple(map(int, incremented)), exponent))
        if float(neighbor) == magnitude:
            shortest = neighbor
    text = format(shortest, "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    return "-" + text if math.copysign(1.0, value) < 0 else text


def message(issue):
    if issue.code in FIXED_MESSAGES:
        return FIXED_MESSAGES[issue.code]
    if issue.code in NUMERIC_MESSAGES:
        key, comparison = NUMERIC_MESSAGES[issue.code]
        return f"Input should be {comparison} {display_number(issue.ctx[key])}"
    if issue.code in LENGTH_MESSAGES:
        key, comparison, unit = LENGTH_MESSAGES[issue.code]
        length = issue.ctx[key]
        plural = unit if length == 1 else unit + "s"
        subject = "String" if unit == "character" else issue.ctx["field_type"]
        result = f"{subject} should have {comparison} {length} {plural}"
        if unit == "item":
            actual = issue.ctx["actual_length"]
            result += f" after validation, not {actual if actual is not None else 'more'}"
        return result
    raise ValueError(f"unrecognized validation error code {issue.code!r}")


def json_input(value):
    if isinstance(value, bytes):
        return value.decode("utf-8")
    if isinstance(value, (tuple, list)):
        return [json_input(item) for item in value]
    if isinstance(value, dict):
        return {key: json_input(item) for key, item in value.items()}
    return value


def error_object(issue):
    error = {"type": issue.code, "loc": list(issue.loc), "msg": message(issue), "input": json_input(issue.input)}
    if issue.ctx is not None:
        error["ctx"] = json_input(issue.ctx)
    return error


def render_validation_response(issues):
    detail = [error_object(issue) for issue in issues]
    if not detail:
        raise ValueError("a validation response requires at least one issue")
    data = json.dumps({"detail": detail}, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
    return ValidationResponse(422, ((b"content-length", str(len(data)).encode("ascii")),
                                   (b"content-type", b"application/json")), data)
