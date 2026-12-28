"""Resolve ordered FastAPI dependency occurrences without invoking application code."""

import ast
from dataclasses import dataclass
from itertools import chain

from http_parameters import parameter_source
from model_schema import DeclarationError, Location, Symbol, TypeRef, element_type
from route_graph import Binding, Parameter, compile_path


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


@dataclass(frozen=True)
class DependencyGraph:
    endpoint: Symbol
    signatures: tuple[CallSignature, ...]
    # Children precede their parent. Cache and failure policies are applied later.
    occurrences: tuple[DependencyOccurrence, ...]


def is_generator(function):
    pending = list(function.body)
    while pending:
        node = pending.pop()
        if isinstance(node, (ast.Yield, ast.YieldFrom)):
            return True
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda, ast.ClassDef)):
            pending.extend(ast.iter_child_nodes(node))
    return False


def declared_dependencies(parameters):
    for parameter in parameters:
        binding = parameter.binding
        if binding is not None and binding.kind == "depends":
            yield parameter.name, binding


def compile_dependency_graph(route, analyzer):
    path_names = compile_path(route.path)[1]
    signatures, occurrences, checked_targets = {}, [], set()
    endpoint = analyzer.functions[route.endpoint]

    def signature(function):
        if function.symbol not in signatures:
            hint = function.returns
            signatures[function.symbol] = CallSignature(
                function.symbol, isinstance(function.node, ast.AsyncFunctionDef),
                element_type(hint.type_ref, hint.fields) if hint is not None else None,
                tuple(CallInput(param, parameter_source(param, path_names)) for param in function.parameters),
            )

    def walk(binding: Binding, argument, path, ancestors):
        target = binding.target
        if target not in analyzer.functions:
            raise DeclarationError(binding.source, "Depends target has no resolved project function")
        if target in ancestors:
            chain = " -> ".join(symbol.name for symbol in (*ancestors, target))
            raise DeclarationError(binding.source, f"cyclic dependency: {chain}")
        function = analyzer.functions[target]
        if target not in checked_targets:
            if is_generator(function.node):
                raise DeclarationError(binding.source, "yield dependencies are outside the compiled service contract")
            checked_targets.add(target)
        signature(function)
        for index, (name, child) in enumerate(declared_dependencies(function.parameters)):
            walk(child, name, (*path, index), (*ancestors, target))
        occurrences.append(DependencyOccurrence(path, target, binding.source, argument, binding.use_cache))

    signature(endpoint)
    roots = ((None, binding) for binding in route.dependencies)
    try:
        for index, (argument, binding) in enumerate(chain(roots, declared_dependencies(endpoint.parameters))):
            walk(binding, argument, (index,), ())
    except RecursionError as error:
        raise DeclarationError(route.source, "dependency nesting exceeds the compiler recursion limit") from error
    return DependencyGraph(endpoint.symbol, tuple(signatures.values()), tuple(occurrences))
