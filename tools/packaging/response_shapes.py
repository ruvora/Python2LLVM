"""Static return-edge shapes for response planning, without executing an endpoint."""

import ast
from dataclasses import dataclass, replace

from model_schema import NATIVE_SCALARS, Location, ModelSchema, TypeRef
from route_graph import MISSING, OPAQUE, External, Function, LocalModule


@dataclass(frozen=True)
class ObjectShape:
    fields: tuple[tuple[str, "ReturnShape | None"], ...]


@dataclass(frozen=True)
class ListShape:
    element: "ReturnShape | None"
    empty: bool = False


ReturnShape = TypeRef | ObjectShape | ListShape
NULL = TypeRef("none")


@dataclass(frozen=True)
class ReturnAlternative:
    source: Location
    shape: ReturnShape | None
    implicit: bool = False


def collection_element(shape):
    if isinstance(shape, ListShape):
        return shape.element
    if isinstance(shape, TypeRef) and shape.kind == "list":
        return shape.arguments[0]
    return None


def mapping_value(shape):
    if (isinstance(shape, TypeRef) and shape.kind == "generic"
            and shape.name in {"dict", "typing.Dict"} and len(shape.arguments) == 2
            and shape.arguments[0] == TypeRef("str")):
        return shape.arguments[1]
    return None


def merge_bindings(left, right):
    return {name: left[name] if name in left and name in right and left[name] == right[name] else None
            for name in left.keys() | right.keys()}


def local_writes(statements):
    return {node.id for statement in statements for node in ast.walk(statement)
            if isinstance(node, ast.Name) and isinstance(node.ctx, (ast.Store, ast.Del))}


def has_item_write(statements):
    return any(isinstance(node, ast.Subscript) and isinstance(node.ctx, (ast.Store, ast.Del))
               for statement in statements for node in ast.walk(statement))


def may_alias_collection(shape):
    if isinstance(shape, TypeRef) and shape.kind in {"optional", "union"}:
        return any(may_alias_collection(member) for member in shape.arguments)
    return isinstance(shape, (ListShape, ObjectShape)) or (
        isinstance(shape, TypeRef) and shape.kind in {"model", "list", "generic"}
    )


def forget_collection_shapes(scope, bindings):
    # Without an alias proof, an item write can affect any visible aggregate.
    # Hide mutable module initializers too, so a later read cannot recover a stale shape.
    for name, shape in bindings.items():
        if may_alias_collection(shape):
            bindings[name] = None
    enclosing = scope
    while enclosing is not None:
        for name in enclosing.initializers:
            if scope.lookup(name) is OPAQUE:
                bindings.setdefault(name, None)
        enclosing = enclosing.outer


class ReturnAnalysis:
    def __init__(self, analyzer, function):
        self.analyzer = analyzer
        self.function = function
        self.alternatives = []

    def symbol(self, node, scope, bindings):
        if isinstance(node, ast.Name) and node.id not in bindings:
            return scope.lookup(node.id)
        if isinstance(node, ast.Attribute):
            base = self.symbol(node.value, scope, bindings)
            if isinstance(base, LocalModule):
                return base.scope.lookup(node.attr)
        return None

    def infer(self, node, scope, bindings, active=frozenset()):
        if node is None:
            return NULL
        if isinstance(node, ast.Constant):
            if node.value is None:
                return NULL
            kind = NATIVE_SCALARS.get(type(node.value).__name__)
            return TypeRef(kind) if kind else None
        if isinstance(node, ast.Name):
            if node.id in bindings:
                return bindings[node.id]
            while scope is not None:
                if node.id in scope.names or node.id in scope.locals:
                    key = scope.file, scope.namespace, node.id
                    initializer = scope.initializers.get(node.id)
                    if initializer is not None and key not in active:
                        return self.infer(initializer, scope, {}, active | {key})
                    return None
                scope = scope.outer
        if isinstance(node, ast.Dict):
            fields = {}
            for key, value in zip(node.keys, node.values):
                if not isinstance(key, ast.Constant) or type(key.value) is not str:
                    return None
                fields[key.value] = self.infer(value, scope, bindings, active)
            return ObjectShape(tuple(fields.items()))
        if isinstance(node, ast.List):
            items = {self.infer(item, scope, bindings, active) for item in node.elts}
            return ListShape(items.pop() if len(items) == 1 else None, empty=not node.elts)
        if isinstance(node, ast.Call):
            target = self.symbol(node.func, scope, bindings)
            if isinstance(target, ModelSchema):
                return TypeRef("model", declaration=target.symbol)
            if (isinstance(target, Function) and target.returns is not None
                    and isinstance(target.node, ast.FunctionDef)):
                return target.returns.type_ref
            if isinstance(node.func, ast.Name) and node.func.id == "len" and node.func.id not in bindings:
                if target is MISSING:
                    return TypeRef("i64")
        if isinstance(node, ast.Await) and isinstance(node.value, ast.Call):
            target = self.symbol(node.value.func, scope, bindings)
            if target == External("pyrustc_http.json"):
                return TypeRef("http_json")
            if (isinstance(target, Function) and target.returns is not None
                    and isinstance(target.node, ast.AsyncFunctionDef)):
                return target.returns.type_ref
        if isinstance(node, ast.Attribute):
            base = self.infer(node.value, scope, bindings, active)
            if isinstance(base, TypeRef) and base.kind == "model":
                model = self.analyzer.models[base.declaration]
                return next((field.type_ref for field in model.fields if field.name == node.attr), None)
        if isinstance(node, ast.Subscript):
            target = self.infer(node.value, scope, bindings, active)
            if isinstance(node.slice, ast.Slice):
                if isinstance(target, ListShape):
                    return target
                if isinstance(target, TypeRef) and target.kind == "list":
                    return replace(target, constraints=())
                return None
            return collection_element(target) or mapping_value(target)
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
            item = self.infer(node.operand, scope, bindings, active)
            if isinstance(item, TypeRef) and item.kind in {"i64", "f64"}:
                return TypeRef(item.kind)
        return None

    def walk(self, statements, scope, bindings):
        """Track local shapes on paths that can still reach the following statement."""
        for node in statements:
            if isinstance(node, ast.Return):
                self.alternatives.append(ReturnAlternative(scope.location(node), self.infer(node.value, scope, bindings)))
                return None
            if isinstance(node, ast.Raise):
                return None
            if isinstance(node, ast.If):
                left = self.walk(node.body, scope, bindings.copy())
                right = self.walk(node.orelse, scope, bindings.copy())
                bindings = right if left is None else left if right is None else merge_bindings(left, right)
                if bindings is None:
                    return None
            elif isinstance(node, ast.For) and isinstance(node.target, ast.Name) and not node.orelse:
                # A loop may execute zero times or update locals before a later
                # iteration returns. Forget assigned local shapes on loop entry.
                loop = {**bindings, **dict.fromkeys(local_writes(node.body))}
                if has_item_write(node.body):
                    forget_collection_shapes(scope, loop)
                loop[node.target.id] = collection_element(self.infer(node.iter, scope, loop))
                after = self.walk(node.body, scope, loop)
                bindings = bindings if after is None else merge_bindings(bindings, after)
            elif isinstance(node, (ast.Assign, ast.AnnAssign)):
                targets = node.targets if isinstance(node, ast.Assign) else (node.target,)
                shape = self.infer(node.value, scope, bindings) if node.value is not None else None
                for target in targets:
                    if isinstance(target, ast.Name):
                        bindings[target.id] = shape
                    elif isinstance(target, ast.Subscript):
                        forget_collection_shapes(scope, bindings)
                        if may_alias_collection(shape):
                            shape = None
                    else:
                        scope.fail(target, "unsupported assignment in response shape analysis")
            elif isinstance(node, ast.AugAssign):
                if isinstance(node.target, ast.Name):
                    if may_alias_collection(bindings.get(node.target.id)):
                        forget_collection_shapes(scope, bindings)
                    bindings[node.target.id] = None
                elif isinstance(node.target, ast.Subscript):
                    forget_collection_shapes(scope, bindings)
                else:
                    scope.fail(node.target, "unsupported assignment in response shape analysis")
            elif isinstance(node, ast.Delete):
                bindings.update(dict.fromkeys(local_writes((node,))))
                if has_item_write((node,)):
                    forget_collection_shapes(scope, bindings)
            elif not isinstance(node, (ast.Expr, ast.Pass)):
                scope.fail(node, "unsupported control flow in response shape analysis")
        return bindings

    def edges(self):
        function = self.function
        bindings = dict.fromkeys(local_writes(function.node.body))
        bindings.update({parameter.name: parameter.type_ref for parameter in function.parameters})
        if self.walk(function.node.body, function.scope, bindings) is not None:
            self.alternatives.append(ReturnAlternative(function.scope.location(function.node), NULL, implicit=True))
        return tuple(self.alternatives)
