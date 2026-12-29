"""Static model types and field metadata for the Native service front end."""

import ast
from dataclasses import dataclass, replace
import math


NATIVE_SCALARS = {"int": "i64", "float": "f64", "bool": "bool", "str": "str"}
SCALAR_LITERAL_TYPES = {"i64": int, "f64": float, "bool": bool, "str": str}
NUMERIC_CONSTRAINTS = frozenset({"ge", "gt", "le", "lt", "multiple_of"})
LENGTH_CONSTRAINTS = frozenset({"min_length", "max_length"})
FIELD_ATTRIBUTES = frozenset({"alias", "validation_alias", "serialization_alias", "exclude"})
FIELD_OPTIONS = FIELD_ATTRIBUTES | NUMERIC_CONSTRAINTS | LENGTH_CONSTRAINTS | {
    "default", "title", "description", "examples",
}
ABSENT = object()


@dataclass(frozen=True)
class Location:
    file: str
    line: int
    column: int

    def __str__(self):
        return f"{self.file}:{self.line}:{self.column}"


class DeclarationError(Exception):
    def __init__(self, location, message):
        super().__init__(f"{location}: {message}")
        self.import_trace = []

    def __str__(self):
        return "\n".join((super().__str__(), *self.import_trace))


@dataclass(frozen=True)
class Symbol:
    name: str
    source: Location


@dataclass(frozen=True)
class Constraint:
    kind: str
    value: int | float
    source: Location


@dataclass(frozen=True)
class TypeRef:
    kind: str
    arguments: tuple["TypeRef", ...] = ()
    declaration: Symbol | None = None
    name: str | None = None
    constraints: tuple[Constraint, ...] = ()

    @property
    def nullable(self):
        return self.kind in {"none", "optional"}

    @property
    def owns_storage(self):
        if self.kind == "optional":
            return self.arguments[0].owns_storage
        return self.kind in {"str", "model", "list"}


@dataclass(frozen=True)
class DefaultValue:
    source: Location
    value: int | float | bool | str | tuple | None


@dataclass(frozen=True)
class FieldSchema:
    name: str
    source: Location
    type_ref: TypeRef
    required: bool
    nullable: bool
    default: DefaultValue | None
    validation_alias: str | None
    serialization_alias: str | None
    alias: str | None
    exclude: bool
    storage: str


@dataclass(frozen=True)
class ModelSchema:
    symbol: Symbol
    fields: tuple[FieldSchema, ...]
    extra: str


@dataclass(frozen=True)
class FieldDeclaration:
    source: Location
    attributes: tuple[tuple[str, str | bool | None], ...]
    constraints: tuple[Constraint, ...]
    default: DefaultValue | None


def union_type(members):
    """Normalize the optional case while keeping other unions distinguishable."""
    flattened = []
    for member in members:
        if member.kind == "optional" and not member.constraints:
            flattened.extend((member.arguments[0], TypeRef("none")))
        elif member.kind == "union" and not member.constraints:
            flattened.extend(member.arguments)
        else:
            flattened.append(member)
    unique = tuple(dict.fromkeys(flattened))
    if len(unique) == 1:
        return unique[0]
    if len(unique) == 2 and TypeRef("none") in unique:
        return TypeRef("optional", tuple(t for t in unique if t.kind != "none"))
    return TypeRef("union", unique)


def static_literal(node, source, label):
    try:
        return ast.literal_eval(node)
    except (ValueError, TypeError, SyntaxError) as error:
        raise DeclarationError(source, f"{label} must be a supported literal") from error


def native_default(value, source):
    if type(value) is list:
        return tuple(native_default(item, source) for item in value)
    if value is None or type(value) in {str, bool}:
        return value
    if type(value) is int and -(1 << 63) <= value < 1 << 63:
        return value
    if type(value) is float and math.isfinite(value):
        return value
    raise DeclarationError(source, "field default must be a Native scalar, null, or a literal list of defaults")


def field_default(node, source):
    value = static_literal(node, source, "field default")
    if value is Ellipsis:
        return None
    return DefaultValue(source, native_default(value, source))


def read_field_declaration(call, locate, *, extra_options=()):
    source = locate(call)
    if len(call.args) > 1:
        raise DeclarationError(source, "Field accepts at most one positional default")
    default = ABSENT
    if call.args:
        default = field_default(call.args[0], locate(call.args[0]))
    attributes, constraints, seen = {}, [], set()
    for keyword in call.keywords:
        name, node = keyword.arg, keyword.value
        value_source = locate(node)
        if (name not in FIELD_OPTIONS and name not in extra_options) or name in seen:
            raise DeclarationError(locate(keyword), f"unsupported or repeated Field option {name or '**'}")
        seen.add(name)
        if name == "default":
            if default is not ABSENT:
                raise DeclarationError(value_source, "Field default was supplied twice")
            default = field_default(node, value_source)
            continue
        value = static_literal(node, value_source, f"Field {name}")
        if name in FIELD_ATTRIBUTES:
            expected = bool if name == "exclude" else str
            if value is not None and type(value) is not expected:
                raise DeclarationError(value_source, f"Field {name} must be {expected.__name__} or None")
            attributes[name] = value
        elif name in NUMERIC_CONSTRAINTS or name in LENGTH_CONSTRAINTS:
            if value is not None:
                constraints.append(read_constraint(name, value, value_source))
        # title, description and examples are literal schema documentation.
    if attributes.get("validation_alias") is None:
        if "alias" in attributes:
            attributes["validation_alias"] = attributes["alias"]
        else:
            attributes.pop("validation_alias", None)
    if attributes.get("serialization_alias") is None and isinstance(attributes.get("alias"), str):
        attributes["serialization_alias"] = attributes["alias"]
    return FieldDeclaration(source, tuple(attributes.items()), tuple(constraints),
                            None if default is ABSENT else default)


def read_constraint(name, value, source):
    if name in LENGTH_CONSTRAINTS:
        if type(value) is not int or not 0 <= value < 1 << 63:
            raise DeclarationError(source, f"Field {name} must be a nonnegative i64")
    elif not ((type(value) is int and -(1 << 63) <= value < 1 << 63)
              or (type(value) is float and math.isfinite(value))):
        raise DeclarationError(source, f"Field {name} must be a finite Native number")
    if name == "multiple_of" and value <= 0:
        raise DeclarationError(source, "Field multiple_of must be positive")
    return Constraint(name, value, source)


def checked_model_type(type_ref, source):
    if type_ref.kind in {"list", "optional"}:
        checked_model_type(type_ref.arguments[0], source)
    elif type_ref.kind not in {*NATIVE_SCALARS.values(), "model"}:
        raise DeclarationError(source, f"unsupported model field type {type_ref.name or type_ref.kind!r}")


def with_constraints(type_ref, constraints):
    if not constraints:
        return type_ref
    target = type_ref.arguments[0] if type_ref.kind == "optional" else type_ref
    merged = {constraint.kind: constraint for constraint in target.constraints}
    for constraint in constraints:
        if constraint.kind in NUMERIC_CONSTRAINTS:
            if target.kind not in {"f64", "i64"}:
                raise DeclarationError(constraint.source, f"Field {constraint.kind} requires a numeric type")
            if target.kind == "i64" and type(constraint.value) is not int:
                raise DeclarationError(constraint.source, f"Field {constraint.kind} requires an i64 bound")
        elif target.kind not in {"str", "list"}:
            raise DeclarationError(constraint.source, f"Field {constraint.kind} requires str or list")
        merged[constraint.kind] = constraint
    result = replace(target, constraints=tuple(merged.values()))
    return replace(type_ref, arguments=(result,)) if type_ref.kind == "optional" else result


def element_type(type_ref, declarations):
    for declaration in declarations:
        if declaration.attributes or declaration.default is not None:
            raise DeclarationError(declaration.source, "aliases, exclusions and defaults require a model field")
    return with_constraints(type_ref, [c for declaration in declarations for c in declaration.constraints])


def default_matches(type_ref, value):
    if type_ref.kind == "optional":
        return value is None or default_matches(type_ref.arguments[0], value)
    if type_ref.kind == "list":
        return type(value) is tuple and all(default_matches(type_ref.arguments[0], item) for item in value)
    return type(value) is SCALAR_LITERAL_TYPES.get(type_ref.kind)


def make_field(name, source, type_ref, annotations, assigned, literal_default):
    checked_model_type(type_ref, source)
    declarations = (*annotations, assigned) if assigned is not None else annotations
    attributes, default = {}, None
    for declaration in declarations:
        attributes.update(declaration.attributes)
        if declaration.default is not None:
            default = declaration.default
    if literal_default is not ABSENT:
        default = literal_default
    # In Pydantic v2 the assigned Field contributes constraint metadata first.
    constraints = list(assigned.constraints) if assigned is not None else []
    constraints.extend(c for declaration in annotations for c in declaration.constraints)
    type_ref = with_constraints(type_ref, constraints)
    if default is not None and not default_matches(type_ref, default.value):
        raise DeclarationError(default.source, "field default does not fit its Native type without coercion")
    return FieldSchema(name, source, type_ref, default is None, type_ref.nullable, default,
                       attributes.get("validation_alias"), attributes.get("serialization_alias"),
                       attributes.get("alias"), attributes.get("exclude") is True,
                       "owned" if type_ref.owns_storage else "value")
