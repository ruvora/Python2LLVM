"""Plan request-local dependency slots and evaluate their reference behavior."""

from dataclasses import dataclass

from dependency_graph import CallSignature, DependencyGraph, DependencyOccurrence
from model_schema import Symbol, TypeRef
from validation_errors import ValidationIssue


@dataclass(frozen=True)
class DependencyCacheKey:
    target: Symbol
    # The current profile admits ordinary Depends with implicit scope.
    security_scopes: tuple[str, ...] = ()
    scope: str = ""


@dataclass(frozen=True)
class CacheSlot:
    key: DependencyCacheKey
    return_type: TypeRef | None


@dataclass(frozen=True)
class CacheUse:
    occurrence: DependencyOccurrence
    slot: int


@dataclass(frozen=True)
class DependencyCachePlan:
    endpoint: Symbol
    signatures: tuple[CallSignature, ...]
    slots: tuple[CacheSlot, ...]
    uses: tuple[CacheUse, ...]


def compile_dependency_cache(graph: DependencyGraph) -> DependencyCachePlan:
    signatures = {signature.symbol: signature for signature in graph.signatures}
    slots, indices, uses = [], {}, []
    for occurrence in graph.occurrences:
        key = DependencyCacheKey(occurrence.target)
        index = indices.get(key)
        if index is None:
            index = len(slots)
            indices[key] = index
            slots.append(CacheSlot(key, signatures[key.target].return_type))
        uses.append(CacheUse(occurrence, index))
    return DependencyCachePlan(graph.endpoint, graph.signatures, tuple(slots), tuple(uses))


@dataclass(frozen=True)
class PreparedInputs:
    values: dict
    issues: tuple[ValidationIssue, ...] = ()


@dataclass(frozen=True)
class DependencyValue:
    value: object
    producer: tuple[int, ...]
    # A filled slot owns the result holder. None identifies a temporary holder.
    slot: int | None


@dataclass(frozen=True)
class CacheDecision:
    occurrence: tuple[int, ...]
    slot: int
    outcome: str


@dataclass(frozen=True)
class ResolvedDependencies:
    arguments: dict[str, DependencyValue]
    issues: tuple[ValidationIssue, ...]
    decisions: tuple[CacheDecision, ...]
    cache_owners: tuple[DependencyValue | None, ...] = ()
    temporary_owners: tuple[DependencyValue, ...] = ()


@dataclass
class PendingInputs:
    values: dict[str, DependencyValue]
    issues: list[ValidationIssue]


async def resolve_dependencies(plan: DependencyCachePlan, prepare, invoke) -> ResolvedDependencies:
    """Evaluate the plan with a fresh request frame and caller-supplied binding and call hooks.

    prepare binds a call's own inputs. invoke awaits the resolved callable. A
    raised exception propagates before committing a result from that call.
    """
    slots = [None] * len(plan.slots)
    signatures = {signature.symbol: signature for signature in plan.signatures}
    pending, decisions, temporary_owners = {}, [], []
    for use in plan.uses:
        occurrence = use.occurrence
        path = occurrence.path
        signature = signatures[occurrence.target]
        children = pending.pop(path, PendingInputs({}, []))
        parent = pending.setdefault(path[:-1], PendingInputs({}, []))
        prepared = prepare(signature)
        issues = (*children.issues, *prepared.issues)
        if issues:
            parent.issues.extend(issues)
            decisions.append(CacheDecision(path, use.slot, "invalid"))
            continue

        cached = slots[use.slot]
        if occurrence.use_cache and cached is not None:
            result = cached
            outcome = "hit"
        else:
            inputs = {name: holder.value for name, holder in children.values.items()}
            if inputs.keys() & prepared.values.keys():
                raise ValueError("bound inputs overlap dependency argument destinations")
            value = await invoke(signature, {**prepared.values, **inputs})
            if cached is None:
                result = DependencyValue(value, path, use.slot)
                slots[use.slot] = result
                outcome = "fill"
            else:
                result = DependencyValue(value, path, None)
                if occurrence.argument is not None:
                    temporary_owners.append(result)
                outcome = "bypass"
        decisions.append(CacheDecision(path, use.slot, outcome))
        if occurrence.argument is not None:
            parent.values[occurrence.argument] = result

    endpoint = pending.get((), PendingInputs({}, []))
    if endpoint.issues:
        return ResolvedDependencies({}, tuple(endpoint.issues), tuple(decisions))
    return ResolvedDependencies(endpoint.values, (), tuple(decisions), tuple(slots), tuple(temporary_owners))
