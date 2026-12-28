"""Verify ownership obligations in service planning control flow."""

from collections import deque
from dataclasses import dataclass


@dataclass(frozen=True)
class Action:
    kind: str
    slot: str = ""
    roots: tuple[str, ...] = ()


@dataclass(frozen=True)
class Edge:
    outcome: str
    target: str | None = None
    actions: tuple[Action, ...] = ()


@dataclass(frozen=True)
class Step:
    name: str
    operation: str
    uses: tuple[str, ...]
    edges: tuple[Edge, ...]


@dataclass(frozen=True)
class Flow:
    kind: str
    entry: str
    steps: tuple[Step, ...]


@dataclass(frozen=True)
class LiveSlot:
    kind: str
    roots: tuple[str, ...]


class OwnershipError(ValueError):
    """An invalid service plan, before Native MIR lowering."""


ACQUIRE = frozenset({"own", "borrow", "scope", "value"})
CONSUME = {
    "drop": "own", "adopt": "own", "take_body": "own", "return_owner": "own",
    "end_borrow": "borrow", "end_scope": "scope", "forget": "value",
}
ABI_EFFECTS = {
    "publish_head": {"OK": "publish"},
    "write_body": {"OK": "take_body"},
    "finish_body": {"OK": "finish"},
}
PUBLICATION = frozenset({"publish", "take_body", "finish"})
READY = frozenset({"ready_body", "ready_empty"})
PREPARATION = frozenset({
    "read_body", "request_view", "decode_request", "bind_arguments", "invoke_endpoint",
    "validate_response", "allocate_response", "encode_response", "allocate_error", "encode_error",
})
FAILURE_EXITS = frozenset({"failed", "cancelled", "unsupported"})
OUTCOMES = {
    "read_body": {"OK", "END", "WAIT", "failed", "cancelled"},
    "publish_head": {"OK", "failed", "cancelled"},
    "write_body": {"OK", "WAIT", "failed", "cancelled"},
    "finish_body": {"OK", "failed", "cancelled"},
    "allocate_aggregate": {"OK", "failed", "cancelled"},
    "construct_member": {"owned", "inline", "end", "failed", "cancelled"},
    "commit_member": {"OK", "failed", "cancelled"},
    "return_aggregate": {"OK"},
    "decode_request": {"OK", "parse_error", "syntax_error", "failed", "cancelled", "unsupported"},
    "bind_arguments": {"OK", "invalid", "raised", "failed", "cancelled", "unsupported"},
    "validate_response": {"OK", "invalid", "failed", "cancelled", "unsupported"},
    "allocate_response": {"OK", "failed", "cancelled"},
    "encode_response": {"OK", "failed", "cancelled", "unsupported"},
    "allocate_error": {"OK", "failed", "cancelled"},
    "encode_error": {"OK", "failed", "cancelled"},
}


def verify_flow(flow):
    """Check every reachable edge, including exact states at joins and retries."""
    if flow.kind not in {"request", "aggregate"}:
        raise OwnershipError(f"unknown ownership flow kind {flow.kind}")
    steps = {step.name: step for step in flow.steps}
    if len(steps) != len(flow.steps) or flow.entry not in steps:
        raise OwnershipError("duplicate step or missing entry")
    seen = {flow.entry: ({}, "preparing")}
    pending = deque([flow.entry])
    while pending:
        name = pending.popleft()
        step = steps[name]
        live, phase = seen[name]
        outcomes = {edge.outcome for edge in step.edges}
        if not outcomes or len(outcomes) != len(step.edges):
            raise OwnershipError(f"{name}: missing or duplicate outcomes")
        if step.operation in OUTCOMES and outcomes != OUTCOMES[step.operation]:
            raise OwnershipError(f"{name}: missing or unexpected outcomes for {step.operation}")
        if any(slot not in live for slot in step.uses):
            raise OwnershipError(f"{name}: use of a dead or transferred slot")
        if step.operation in PREPARATION and phase != "preparing":
            raise OwnershipError(f"{name}: response preparation after publication")
        abi_checks = {
            "publish_head": phase in {"ready_body", "ready_empty"},
            "write_body": phase == "published_body" and live.get("response_bytes") == LiveSlot("own", ()),
            "finish_body": phase == "published_empty" and "response_bytes" not in live,
        }
        if not abi_checks.get(step.operation, True):
            raise OwnershipError(f"{name}: {step.operation} in the wrong response phase")

        for edge in step.edges:
            try:
                state = verify_edge(step, edge, live.copy(), phase)
            except OwnershipError as error:
                raise OwnershipError(f"{name}/{edge.outcome}: {error}") from error
            target = edge.target
            if target is None:
                if state[0]:
                    raise OwnershipError(f"{name}/{edge.outcome}: live obligations on exit {sorted(state[0])}")
                if edge.outcome == "OK":
                    if flow.kind == "request" and state[1] != "accepted":
                        raise OwnershipError(f"{name}: successful request exits before accepting end of body")
                    if flow.kind == "aggregate" and step.operation != "return_aggregate":
                        raise OwnershipError(f"{name}: successful construction exits without returning its owner")
                elif edge.outcome not in FAILURE_EXITS:
                    raise OwnershipError(f"{name}/{edge.outcome}: invalid terminal outcome")
            elif target not in steps:
                raise OwnershipError(f"{name}/{edge.outcome}: unknown target {target}")
            elif target in seen:
                if seen[target] != state:
                    raise OwnershipError(f"{target}: incompatible ownership at join or retry")
            else:
                seen[target] = state
                pending.append(target)
    if seen.keys() != steps.keys():
        raise OwnershipError(f"unreachable ownership steps: {sorted(steps.keys() - seen.keys())}")


def verify_edge(step, edge, live, phase):
    expected = ABI_EFFECTS.get(step.operation, {}).get(edge.outcome)
    effects = tuple(action.kind for action in edge.actions if action.kind in PUBLICATION)
    if effects != ((expected,) if expected is not None else ()):
        raise OwnershipError("invalid HTTP host ownership effect for this outcome")
    if step.operation in {"read_body", "write_body"} and edge.outcome == "WAIT":
        if edge.actions or edge.target != step.name:
            raise OwnershipError("HTTP WAIT must preserve ownership for retry")
    if step.operation == "read_body":
        chunk_effects = tuple(action for action in edge.actions if action.slot == "chunk")
        expected_chunk = (Action("own", "chunk"),) if edge.outcome == "OK" else ()
        if chunk_effects != expected_chunk:
            raise OwnershipError("only a successful HTTP read initializes an owned chunk")
    if step.operation == "commit_member":
        adopted = tuple(action for action in edge.actions if action.kind == "adopt")
        if len(adopted) != (1 if edge.outcome == "OK" else 0):
            raise OwnershipError("aggregate move must occur only on successful commit")
    if step.operation == "return_aggregate" and Action("return_owner", "partial") not in edge.actions:
        raise OwnershipError("successful aggregate construction must return its owner")
    for action in edge.actions:
        kind, slot, roots = action.kind, action.slot, action.roots
        if kind in ACQUIRE:
            if not slot or slot in live or any(root not in live for root in roots):
                raise OwnershipError(f"invalid initialization or borrow of {slot}")
            if (kind == "borrow" and not roots) or (kind in {"scope", "value"} and roots):
                raise OwnershipError(f"invalid lifetime roots for {slot}")
            live[slot] = LiveSlot(kind, roots)
        elif kind in CONSUME:
            if slot not in live or live[slot].kind != CONSUME[kind]:
                raise OwnershipError(f"{kind} of a dead or incompatible slot {slot}")
            if any(slot in item.roots for item in live.values()):
                raise OwnershipError(f"{kind} of {slot} with a live dependent borrow")
            if kind == "adopt":
                if (step.operation != "commit_member" or edge.outcome != "OK" or len(roots) != 1
                        or live.get(roots[0]) != LiveSlot("own", ()) or roots[0] == slot
                        or live[slot].roots or slot not in step.uses or roots[0] not in step.uses):
                    raise OwnershipError("aggregate move must transfer an independent owner to a live owner")
            elif roots:
                raise OwnershipError(f"unexpected roots on {kind}")
            if kind in {"return_owner", "take_body"} and live[slot].roots:
                raise OwnershipError(f"transfer of dependent owner {slot}")
            if kind == "return_owner" and (step.operation != "return_aggregate" or edge.outcome != "OK"
                                            or edge.target is not None):
                raise OwnershipError("aggregate owner can only leave on successful return")
            if kind == "take_body":
                if slot != "response_bytes" or phase != "published_body":
                    raise OwnershipError("HTTP body transfer must consume the published response buffer")
                phase = "published_empty"
            del live[slot]
        elif kind in READY:
            if phase != "preparing" or (kind == "ready_body") != ("response_bytes" in live):
                raise OwnershipError("invalid transition to prepared response")
            if kind == "ready_body" and live["response_bytes"] != LiveSlot("own", ()):
                raise OwnershipError("prepared response requires an independent buffer owner")
            phase = kind
        elif kind == "publish":
            phase = {"ready_body": "published_body", "ready_empty": "published_empty"}[phase]
        elif kind == "finish":
            phase = "accepted"
        else:
            raise OwnershipError(f"unknown ownership action {kind}")
    return live, phase
