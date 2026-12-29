"""Resolve ordered FastAPI dependency occurrences without invoking application code."""

import ast
from dataclasses import dataclass
from itertools import chain

from http_parameters import parameter_source
from model_schema import DeclarationError, Location, Symbol, TypeRef, element_type
from route_graph import Binding, Parameter, compile_path, yield_sites


@dataclass(frozen=True)
class CallInput:
    parameter: Parameter
    source: str


@dataclass(frozen=True)
class CallSignature:
    symbol: Symbol
    asynchronous: bool
    return_type: TypeRef | None
    inputs: tuple[CallInput, ...]


@dataclass(frozen=True)
class DependencyOccurrence:
    # A route-local path from the endpoint, with children numbered in declaration order.
    path: tuple[int, ...]
    target: Symbol
    source: Location
    argument: str | None
    use_cache: bool
    scope: str = ""


@dataclass(frozen=True)
class DependencyGraph:
    endpoint: Symbol
    signatures: tuple[CallSignature, ...]
    # Children precede their parent. Cache and failure policies are applied later.
    occurrences: tuple[DependencyOccurrence, ...]


def yielded_type(function):
    hint = function.returns
    if hint is not None:
        ty = hint.type_ref
        name = (ty.name or "").rsplit(".", 1)[-1]
        expected = ({"AsyncIterator": 1, "AsyncGenerator": 2}
                    if isinstance(function.node, ast.AsyncFunctionDef) else {"Iterator": 1, "Generator": 3})
        if (ty.kind == "generic" and expected.get(name) == len(ty.arguments)
                and all(argument.kind == "none" for argument in ty.arguments[1:])):
            return ty.arguments[0]
    raise DeclarationError(function.symbol.source, "yield dependency requires a typed iterator annotation")


def declared_dependencies(parameters):
    for parameter in parameters:
        binding = parameter.binding
        if binding is not None and binding.kind == "depends":
            yield parameter.name, binding


def compile_dependency_graph(route, analyzer, *, plan_resources=False):
    path_names = compile_path(route.path)[1]
    signatures, occurrences = {}, []
    endpoint = analyzer.functions[route.endpoint]

    def signature(function, resource=False):
        if function.symbol not in signatures:
            hint = function.returns
            result = yielded_type(function) if resource else (
                element_type(hint.type_ref, hint.fields) if hint is not None else None
            )
            signatures[function.symbol] = CallSignature(
                function.symbol, isinstance(function.node, ast.AsyncFunctionDef),
                result,
                tuple(CallInput(param, parameter_source(param, path_names)) for param in function.parameters),
            )

    def walk(binding: Binding, argument, path, ancestors, *, within_request_scope=False):
        target = binding.target
        if target not in analyzer.functions:
            raise DeclarationError(binding.source, "Depends target has no resolved project function")
        if target in ancestors:
            chain = " -> ".join(symbol.name for symbol in (*ancestors, target))
            raise DeclarationError(binding.source, f"cyclic dependency: {chain}")
        function = analyzer.functions[target]
        resource = any(yield_sites(function.node))
        if function.async_context_manager:
            raise DeclarationError(binding.source, "Depends requires the raw yield function, not a lifespan manager")
        if resource and not plan_resources:
            raise DeclarationError(binding.source, "yield dependencies are outside the compiled service contract")
        scope = (binding.scope or "request") if resource else ""
        if within_request_scope and scope == "function":
            raise DeclarationError(binding.source, "request-scoped yield dependency cannot depend on function scope")
        signature(function, resource)
        for index, (name, child) in enumerate(declared_dependencies(function.parameters)):
            walk(child, name, (*path, index), (*ancestors, target),
                 within_request_scope=within_request_scope or scope == "request")
        occurrences.append(DependencyOccurrence(path, target, binding.source, argument, binding.use_cache, scope))

    if any(yield_sites(endpoint.node)):
        raise DeclarationError(endpoint.symbol.source, "a service endpoint cannot be a yield function")
    signature(endpoint)
    roots = ((None, binding) for binding in route.dependencies)
    try:
        for index, (argument, binding) in enumerate(chain(roots, declared_dependencies(endpoint.parameters))):
            walk(binding, argument, (index,), ())
    except RecursionError as error:
        raise DeclarationError(route.source, "dependency nesting exceeds the compiler recursion limit") from error
    return DependencyGraph(endpoint.symbol, tuple(signatures.values()), tuple(occurrences))
