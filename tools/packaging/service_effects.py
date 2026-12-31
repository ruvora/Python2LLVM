"""Analyze ordered service effects before lowering to VerifiedMir."""

import ast
from dataclasses import dataclass, replace

from dependency_cache import DependencyCachePlan, compile_dependency_cache, resolve_dependencies
from dependency_graph import compile_dependency_graph
from model_schema import Location, Symbol
from service_state import StatePlan, compile_state_plan
from validation_errors import ValidationIssue


@dataclass(frozen=True)
class Event:
    kind: str
    source: Location
    target: Symbol | None = None
    description: str = ""


@dataclass(frozen=True)
class Branch:
    arms: tuple[tuple["Effect", ...], ...]


@dataclass(frozen=True)
class Loop:
    body: tuple["Effect", ...]


Effect = Event | Branch | Loop


@dataclass(frozen=True)
class FunctionFlow:
    symbol: Symbol
    asynchronous: bool
    body: tuple[Effect, ...]


@dataclass(frozen=True)
class Suspension:
    source: Location
    kind: str
    possibly_committed: tuple[Symbol, ...]


@dataclass(frozen=True)
class FunctionEffects:
    flow: FunctionFlow
    reads: tuple[Symbol, ...]
    writes: tuple[Symbol, ...]
    may_suspend: bool
    may_raise: bool
    obligations: tuple[Event, ...]


@dataclass(frozen=True)
class RouteEffects:
    method: str
    path: str
    cache: DependencyCachePlan
    reads: tuple[Symbol, ...]
    writes: tuple[Symbol, ...]
    uninterrupted_writes: bool | None
    serial_sync: tuple[Symbol, ...]
    suspensions: tuple[Suspension, ...]
    obligations: tuple[Event, ...]


@dataclass(frozen=True)
class ExecutionPlan:
    state: StatePlan
    functions: tuple[FunctionEffects, ...]
    routes: tuple[RouteEffects, ...]


class EffectBuilder:
    def __init__(self, function, indexes):
        self.function = function
        self.indexes = indexes

    def site(self, node):
        return (self.function.symbol, self.function.scope.location(node), (node.end_lineno, node.end_col_offset))

    def event(self, kind, node, target=None, description=""):
        return Event(kind, self.function.scope.location(node), target, description)

    def access(self, node):
        for site in self.indexes[0].get(self.site(node), ()):
            yield Event("read" if site.operation == "read" else "write", site.source, site.storage, site.operation)

    def call(self, node, *, awaited=False):
        yield from self.expression(node.func)
        for argument in node.args:
            yield from self.expression(argument)
        for keyword in node.keywords:
            yield from self.expression(keyword.value)
        sites = self.indexes[1].get(self.site(node), ())
        if len(sites) != 1:
            yield self.event("unknown", node, description="unresolved call target")
        else:
            site, = sites
            if site.kind == "project":
                yield Event("await_call" if awaited else "call", site.source, site.target)
            elif site.kind == "checkpoint" and awaited:
                yield Event("suspend", site.source, description=site.name)
            elif site.kind == "external_io" and awaited:
                yield Event("checked", site.source, description=site.name)
                yield Event("suspend", site.source, description=site.name)
            elif site.kind == "checked" and not awaited:
                yield Event("checked", site.source, description=site.name)
            else:
                description = "blocking call" if site.kind == "blocking" else "unresolved call or await"
                yield Event("unknown", site.source, description=f"{description} {site.name}")
        yield from self.access(node)

    def conditionals(self, expressions):
        if expressions:
            yield from self.expression(expressions[0])
            if len(expressions) > 1:
                yield Branch((tuple(self.conditionals(expressions[1:])), ()))

    def expression(self, node):
        if node is None:
            return
        if isinstance(node, ast.Call):
            yield from self.call(node)
            return
        if isinstance(node, ast.Await):
            if isinstance(node.value, ast.Call):
                yield from self.call(node.value, awaited=True)
            else:
                yield from self.expression(node.value)
                yield self.event("unknown", node, description="unresolved awaitable")
            return
        if isinstance(node, ast.IfExp):
            yield from self.expression(node.test)
            yield Branch((tuple(self.expression(node.body)), tuple(self.expression(node.orelse))))
        elif isinstance(node, ast.BoolOp):
            yield from self.conditionals(node.values)
        elif isinstance(node, ast.Compare):
            yield from self.expression(node.left)
            yield from self.conditionals(node.comparators)
        elif isinstance(node, ast.Dict):
            for key, value in zip(node.keys, node.values, strict=True):
                yield from self.expression(key)
                yield from self.expression(value)
        elif isinstance(node, (ast.Name, ast.Constant, ast.Attribute, ast.List, ast.Tuple, ast.BinOp,
                               ast.UnaryOp, ast.Subscript, ast.Slice)):
            for child in ast.iter_child_nodes(node):
                if isinstance(child, ast.expr):
                    yield from self.expression(child)
        else:
            yield self.event("unknown", node, description=f"unsupported expression {type(node).__name__}")
        if isinstance(node, (ast.BinOp, ast.Subscript, ast.List, ast.Dict)):
            yield self.event("checked", node)
        yield from self.access(node)

    def statements(self, statements):
        for node in statements:
            if isinstance(node, ast.If):
                yield from self.expression(node.test)
                yield Branch((tuple(self.statements(node.body)), tuple(self.statements(node.orelse))))
            elif isinstance(node, ast.For):
                yield from self.expression(node.iter)
                yield Loop(tuple(self.statements(node.body)))
            elif isinstance(node, (ast.Assign, ast.AnnAssign)):
                yield from self.expression(node.value)
                for target in node.targets if isinstance(node, ast.Assign) else (node.target,):
                    yield from self.expression(target)
            elif isinstance(node, (ast.Break, ast.Continue)):
                continue
            elif isinstance(node, ast.Delete):
                for target in node.targets:
                    yield from self.expression(target)
            elif isinstance(node, (ast.Return, ast.Raise)):
                yield from self.expression(node.value if isinstance(node, ast.Return) else node.exc)
                if isinstance(node, ast.Raise):
                    yield from self.expression(node.cause)
                yield self.event("return" if isinstance(node, ast.Return) else "raise", node)
            elif isinstance(node, ast.Expr):
                yield from self.expression(node.value)
            elif not isinstance(node, ast.Pass):
                yield self.event("unknown", node, description=f"unsupported statement {type(node).__name__}")


def ordered(symbols):
    return tuple(sorted(symbols, key=lambda item: (item.name, item.source.file, item.source.line, item.source.column)))


def state_aliases(state):
    groups = {step.symbol: {step.symbol} for step in state.initialization}
    for step in state.initialization:
        pending = [step.initial]
        while pending:
            value = pending.pop()
            if value.kind == "reference":
                members = groups[step.symbol] | groups[value.declaration]
                for member in members:
                    groups[member] = members
            pending.extend(value.items)
            pending.extend(child for _, child in value.fields)
    return {symbol: frozenset(members) for symbol, members in groups.items()}


@dataclass(frozen=True)
class History:
    observed: frozenset[Symbol] = frozenset()
    interrupted: frozenset[Symbol] = frozenset()
    committed: frozenset[Symbol] = frozenset()


def join(left, right):
    if left is None or right is None:
        return right if left is None else left
    return History(left.observed | right.observed, left.interrupted | right.interrupted, left.committed | right.committed)


class EffectAnalysis:
    def __init__(self, flows, aliases, *, workers=True):
        self.flows = flows
        self.aliases = aliases
        self.workers = workers
        self.reads, self.writes, self.obligations, self.suspensions = set(), set(), {}, {}
        self.may_raise = False

    def suspend(self, event, history):
        self.suspensions.setdefault((event.source, event.kind), set()).update(history.committed)
        return replace(history, interrupted=history.interrupted | history.observed)

    def unknown(self, event, history):
        self.obligations[event] = None
        self.may_raise = True
        return self.suspend(event, history)

    def function(self, event, history):
        flow = self.flows.get(event.target)
        if flow is None:
            return self.unknown(replace(event, kind="unknown", description="unresolved function body"), history)
        if event.kind != "scheduled" and flow.asynchronous != (event.kind == "await_call"):
            return self.unknown(replace(event, kind="unknown", description="unproven coroutine call"), history)
        worker = self.workers and event.kind == "scheduled" and not flow.asynchronous
        if worker:
            history = self.suspend(replace(event, kind="worker_enter"), history)
        continuing, returned = self.sequence(flow.body, history)
        result = join(continuing, returned)
        if worker and result is not None:
            return self.suspend(replace(event, kind="worker_exit"), result)
        return result

    def sequence(self, operations, history):
        returns = None
        for operation in operations:
            if history is None:
                break
            if isinstance(operation, Branch):
                successor, branch_returns = None, None
                for arm in operation.arms:
                    end, returned = self.sequence(arm, history)
                    successor, branch_returns = join(successor, end), join(branch_returns, returned)
                history, returns = successor, join(returns, branch_returns)
            elif isinstance(operation, Loop):
                head = history
                while True:
                    end, returned = self.sequence(operation.body, head)
                    returns = join(returns, returned)
                    successor = join(history, end)
                    if successor == head:
                        break
                    head = successor
                history = head
            elif operation.kind == "return":
                returns, history = join(returns, history), None
            elif operation.kind == "raise":
                self.may_raise, history = True, None
            else:
                history = self.apply(operation, history)
        return history, returns

    def apply(self, event, history):
        kind, target = event.kind, event.target
        if kind == "read":
            self.reads.add(target)
            return replace(history, observed=history.observed | self.aliases[target])
        if kind == "write":
            self.writes.add(target)
            if target in history.interrupted:
                self.obligations[replace(event, kind="interrupted_write",
                                         description="shared state update may follow a suspension after access")] = None
            return replace(history, observed=history.observed | self.aliases[target], committed=history.committed | {target})
        if kind in {"call", "await_call", "scheduled"}:
            return self.function(event, history)
        if kind == "suspend":
            return self.suspend(event, history)
        if kind == "unknown":
            return self.unknown(event, history)
        if kind == "checked":
            self.may_raise = True
        return history


def compile_execution_plan(graph, analyzer, *, concurrency="preserve", resources=None):
    if concurrency not in {"preserve", "sequential"}:
        raise ValueError(f"unknown service concurrency policy {concurrency!r}")
    sequential = concurrency == "sequential"
    state = compile_state_plan(graph, analyzer, resources=resources)
    aliases = state_aliases(state)
    indexes = ({}, {})
    functions = set()
    caches = []
    for route in graph.routes:
        cache = compile_dependency_cache(compile_dependency_graph(route, analyzer, plan_resources=bool(resources)))
        functions.update(signature.symbol for signature in cache.signatures)
        caches.append((route, cache))
    for index, sites in zip(indexes, (state.accesses, state.calls), strict=True):
        for site in sites:
            index.setdefault((site.function, site.source, site.syntax_end), []).append(site)
            functions.add(site.function)
    functions.update(call.target for call in state.calls if call.kind == "project")
    flows = {}
    for symbol in ordered(functions):
        function = analyzer.functions[symbol]
        builder = EffectBuilder(function, indexes)
        if resources and symbol in resources:
            from resource_lifetimes import resource_body

            acquire, yielded, cleanup = resource_body(function)
            body = (*builder.statements(acquire), *builder.expression(yielded.value),
                    *builder.statements(cleanup))
        else:
            body = tuple(builder.statements(function.node.body))
        flows[symbol] = FunctionFlow(symbol, isinstance(function.node, ast.AsyncFunctionDef), body)
    summaries = {}
    for symbol, flow in flows.items():
        analysis = EffectAnalysis(flows, aliases)
        analysis.sequence(flow.body, History())
        summaries[symbol] = FunctionEffects(
            flow, ordered(analysis.reads), ordered(analysis.writes), bool(analysis.suspensions),
            analysis.may_raise, tuple(analysis.obligations),
        )
    mutable = {alias for summary in summaries.values() for slot in summary.writes for alias in aliases[slot]}
    sync_writes = {alias for _, cache in caches
                   for signature in cache.signatures if not signature.asynchronous
                   for slot in summaries[signature.symbol].writes for alias in aliases[slot]}
    routes = []
    for route, cache in caches:
        analysis = EffectAnalysis(flows, aliases, workers=not sequential)
        operations, serial, seen_slots = [], [], set()
        for use in cache.uses:
            occurrence = use.occurrence
            call = Event("scheduled", occurrence.source, occurrence.target)
            operations.append(Branch(((call,), ())) if occurrence.use_cache and use.slot in seen_slots else call)
            seen_slots.add(use.slot)
        operations.append(Event("scheduled", route.source, route.endpoint))
        analysis.sequence(operations, History())
        for signature in cache.signatures:
            summary = summaries[signature.symbol]
            if signature.asynchronous:
                continue
            if (not summary.may_suspend and not summary.obligations
                    and (sequential or mutable.isdisjoint(summary.reads + summary.writes))):
                serial.append(signature.symbol)
            else:
                analysis.obligations[Event("sync_equivalence", signature.symbol.source, signature.symbol,
                                           "serial execution equivalence requires proof")] = None
        if not sequential:
            for slot in ordered(analysis.writes & sync_writes):
                analysis.obligations[Event("threaded_writer", route.source, slot,
                                           "original worker-thread writer may overlap this update")] = None
        for slot in ordered((analysis.reads | analysis.writes).intersection(state.unresolved)):
            analysis.obligations[Event("unresolved_state", route.source, slot, "shared storage type requires proof")] = None
        unsafe = any(event.kind in {"interrupted_write", "unknown", "unresolved_state"}
                     for event in analysis.obligations)
        routes.append(RouteEffects(
            route.method, route.path, cache, ordered(analysis.reads), ordered(analysis.writes),
            (not unsafe) if analysis.writes else None, tuple(serial),
            tuple(Suspension(location, kind, ordered(writes)) for (location, kind), writes in analysis.suspensions.items()),
            tuple(analysis.obligations),
        ))
    return ExecutionPlan(state, tuple(summaries.values()), tuple(routes))


@dataclass(frozen=True)
class ExecutionResult:
    value: object
    issues: tuple[ValidationIssue, ...] = ()


async def execute_reference(route, prepare, invoke):
    """Reference invocation boundary after HTTP input preflight."""
    dependencies = await resolve_dependencies(route.cache, prepare, invoke)
    signature = next(signature for signature in route.cache.signatures if signature.symbol == route.cache.endpoint)
    inputs = prepare(signature)
    issues = (*dependencies.issues, *inputs.issues)
    if issues:
        return ExecutionResult(None, issues)
    arguments = {name: holder.value for name, holder in dependencies.arguments.items()}
    if inputs.values.keys() & arguments.keys():
        raise ValueError("bound inputs overlap endpoint dependency arguments")
    return ExecutionResult(await invoke(signature, {**inputs.values, **arguments}))
