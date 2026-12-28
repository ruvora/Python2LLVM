"""Compose a2 binding, response and ownership contracts for a3 and a4."""

from dataclasses import dataclass

from http_parameters import HttpPlan, parameter_source
from json_body import JsonBodyPlan
from model_schema import Location, Symbol, TypeRef
from ownership_flow import Action, Edge, Flow, Step, verify_flow
from response_projection import ResponsePlan, compile_response_plan
from response_shapes import ListShape, ObjectShape
from route_graph import Binding, compile_path


@dataclass(frozen=True)
class ArgumentSlot:
    name: str
    source: str
    type_ref: TypeRef | None
    declared_at: Location
    storage: str
    dependency: Binding | None


@dataclass(frozen=True)
class ReturnSlot:
    alternative: int
    source: Location
    modes: tuple[str, ...]
    unresolved: tuple[tuple[str | None, ...], ...]


@dataclass(frozen=True)
class ServiceBoundary:
    endpoint: Symbol
    http: HttpPlan
    body: JsonBodyPlan
    response: ResponsePlan
    arguments: tuple[ArgumentSlot, ...]
    dependencies: tuple[Binding, ...]
    returns: tuple[ReturnSlot, ...]
    borrow_roots: tuple[str, ...]
    construction: Flow
    request: Flow


def effect(kind, slot="", *roots):
    return Action(kind, slot, roots)


def finish(outcome, *actions):
    return Edge(outcome, actions=actions)


def go(outcome, target, *actions):
    return Edge(outcome, target, actions)


def step(name, operation, uses, *edges):
    return Step(name, operation, uses, edges)


def aggregate_flow():
    """Apply to ordered record/argument slots and to a list's initialized prefix."""
    return Flow("aggregate", "begin", (
        step("begin", "allocate_aggregate", (),
             go("OK", "member", effect("own", "partial")), finish("failed"), finish("cancelled")),
        step("member", "construct_member", ("partial",),
             go("owned", "commit", effect("own", "child")),
             go("inline", "member"), go("end", "complete"),
             finish("failed", effect("drop", "partial")), finish("cancelled", effect("drop", "partial"))),
        step("commit", "commit_member", ("partial", "child"),
             go("OK", "member", effect("adopt", "child", "partial")),
             finish("failed", effect("drop", "child"), effect("drop", "partial")),
             finish("cancelled", effect("drop", "child"), effect("drop", "partial"))),
        step("complete", "return_aggregate", ("partial",),
             finish("OK", effect("return_owner", "partial"))),
    ))


RESULT_ACTIONS = {
    "inline": ("value", "forget"),
    "owned": ("own", "drop"),
    "borrowed": ("borrow", "end_borrow"),
    "composite": ("own", "drop"),
}
BORROW_ROOTS = ("request_view", "arguments", "app_state")
BODY = "response_bytes"
CLOSE = (effect("end_scope", "request"), effect("end_scope", "app_state"))


def forwarding_error(name, inputs, cleanup):
    """An independent error encoder; it cannot retry with a second error."""
    encode = f"encode_{name}"
    return (
        step(name, "allocate_error", inputs,
             go("OK", encode, effect("own", BODY)),
             finish("failed", *cleanup, *CLOSE), finish("cancelled", *cleanup, *CLOSE)),
        step(encode, "encode_error", (BODY, *inputs),
             go("OK", "publish_body", *cleanup, effect("ready_body")),
             finish("failed", effect("drop", BODY), *cleanup, *CLOSE),
             finish("cancelled", effect("drop", BODY), *cleanup, *CLOSE)),
    )


def project_result(mode, status, cleanup):
    name, allocate, encode = (f"{phase}_{mode}" for phase in ("validate", "allocate", "encode"))
    release = (effect(RESULT_ACTIONS[mode][1], "result"), *cleanup)
    if status == 204:
        valid = go("OK", "publish_empty", *release, effect("ready_empty"))
    else:
        valid = go("OK", allocate, effect("own", "projection", "result"))
    yield step(name, "validate_response", ("result",),
               valid, go("invalid", "internal_error", *release), go("failed", "internal_error", *release),
               finish("unsupported", *release, *CLOSE), finish("cancelled", *release, *CLOSE))
    if status != 204:
        release = (effect("drop", "projection"), *release)
        yield step(allocate, "allocate_response", ("projection",),
                   go("OK", encode, effect("own", BODY)),
                   go("failed", "internal_error", *release), finish("cancelled", *release, *CLOSE))
        yield step(encode, "encode_response", ("projection", BODY),
                   go("OK", "publish_body", *release, effect("ready_body")),
                   go("failed", "internal_error", effect("drop", BODY), *release),
                   finish("unsupported", effect("drop", BODY), *release, *CLOSE),
                   finish("cancelled", effect("drop", BODY), *release, *CLOSE))


def request_flow(read_body, status, modes):
    body_roots = ("request_body",) if read_body else ()
    drop_input = (effect("drop", "request_body"),) if read_body else ()
    drop_view = (effect("end_borrow", "request_view"), *drop_input)
    drop_args = (effect("drop", "arguments"), *drop_view)
    steps = [
        step("begin", "open_request_scope", (),
             go("OK", "read" if read_body else "borrow_request", effect("scope", "app_state"),
                effect("scope", "request"), *(effect("own", root) for root in body_roots))),
    ]
    if read_body:
        steps.extend((
            step("read", "read_body", ("request", *body_roots),
                 go("OK", "append_chunk", effect("own", "chunk")), go("WAIT", "read"),
                 go("END", "borrow_request"), finish("failed", *drop_input, *CLOSE),
                 finish("cancelled", *drop_input, *CLOSE)),
            step("append_chunk", "commit_member", ("request_body", "chunk"),
                 go("OK", "read", effect("adopt", "chunk", "request_body")),
                 finish("failed", effect("drop", "chunk"), *drop_input, *CLOSE),
                 finish("cancelled", effect("drop", "chunk"), *drop_input, *CLOSE)),
        ))
    steps.append(step("borrow_request", "request_view", ("request", *body_roots),
                      go("OK", "decode" if read_body else "bind",
                         effect("borrow", "request_view", "request", *body_roots)),
                      finish("failed", *drop_input, *CLOSE), finish("cancelled", *drop_input, *CLOSE)))
    if read_body:
        steps.extend((
            step("decode", "decode_request", ("request_view",),
                 go("OK", "bind"), go("parse_error", "bad_body", effect("borrow", "diagnostic", "request_view")),
                 go("syntax_error", "bad_body", effect("borrow", "diagnostic", "request_view")),
                 finish("unsupported", *drop_view, *CLOSE), finish("cancelled", *drop_view, *CLOSE),
                 go("failed", "internal_error", *drop_view)),
            *forwarding_error("bad_body", ("diagnostic",), (effect("end_borrow", "diagnostic"), *drop_view)),
        ))
    steps.extend((
        step("bind", "bind_arguments", ("request_view",),
             go("OK", "invoke", effect("own", "arguments")),
             go("invalid", "validation_error", effect("own", "diagnostic", "request_view")),
             go("raised", "dependency_error", effect("own", "diagnostic", "request_view", "app_state")),
             go("failed", "internal_error", *drop_view), finish("unsupported", *drop_view, *CLOSE),
             finish("cancelled", *drop_view, *CLOSE)),
        step("invoke", "invoke_endpoint", ("arguments", "request_view", "app_state"),
             *(go(mode, f"validate_{mode}", effect(RESULT_ACTIONS[mode][0], "result",
                   *(BORROW_ROOTS if mode in {"borrowed", "composite"} else ()))) for mode in modes),
             go("raised", "endpoint_error", effect("own", "diagnostic", *BORROW_ROOTS)),
             go("failed", "internal_error", *drop_args), finish("cancelled", *drop_args, *CLOSE)),
        *forwarding_error("validation_error", ("diagnostic",), (effect("drop", "diagnostic"), *drop_view)),
        *forwarding_error("dependency_error", ("diagnostic",), (effect("drop", "diagnostic"), *drop_view)),
        *forwarding_error("endpoint_error", ("diagnostic",), (effect("drop", "diagnostic"), *drop_args)),
        *forwarding_error("internal_error", (), ()),
    ))
    for mode in modes:
        steps.extend(project_result(mode, status, drop_args))

    steps.extend((
        step("publish_body", "publish_head", (BODY,),
             go("OK", "write", effect("publish")),
             finish("failed", effect("drop", BODY), *CLOSE),
             finish("cancelled", effect("drop", BODY), *CLOSE)),
        step("write", "write_body", (BODY,),
             go("OK", "finish", effect("take_body", BODY)), go("WAIT", "write"),
             finish("failed", effect("drop", BODY), *CLOSE),
             finish("cancelled", effect("drop", BODY), *CLOSE)),
        step("finish", "finish_body", (),
             finish("OK", effect("finish"), *CLOSE), finish("failed", *CLOSE), finish("cancelled", *CLOSE)),
    ))
    if status == 204 and modes:
        steps.append(step("publish_empty", "publish_head", (),
                          go("OK", "finish", effect("publish")), finish("failed", *CLOSE),
                          finish("cancelled", *CLOSE)))
    return Flow("request", "begin", tuple(steps))


def unresolved_shapes(shape, path=()):
    if shape is None:
        yield path
    elif isinstance(shape, ObjectShape):
        for field, child in shape.fields:
            yield from unresolved_shapes(child, (*path, field))
    elif isinstance(shape, ListShape) and not shape.empty:
        yield from unresolved_shapes(shape.element, (*path, None))


def result_modes(shape):
    if shape is None:
        return tuple(RESULT_ACTIONS)
    if isinstance(shape, TypeRef) and shape.kind == "optional":
        return tuple(dict.fromkeys(("inline", *result_modes(shape.arguments[0]))))
    if isinstance(shape, TypeRef):
        if shape.kind in {"none", "bool", "i64", "f64"}:
            return ("inline",)
        if shape.kind == "str":
            return ("owned", "borrowed")
    return ("owned", "borrowed", "composite")


def return_slot(index, alternative):
    shape = alternative.shape
    return ReturnSlot(index, alternative.source, result_modes(shape), tuple(unresolved_shapes(shape)))


def compile_service_boundary(route, analyzer):
    models = tuple(analyzer.models.values())
    http, body = route.http_plan(), route.json_plan(models)
    response = compile_response_plan(route, analyzer)
    path_names = compile_path(route.path)[1]
    concrete = {parameter.name: parameter.type_ref for parameter in (*http.parameters, *body.parameters)}
    arguments = []
    for parameter in route.parameters:
        type_ref = concrete.get(parameter.name, parameter.type_ref)
        source = parameter_source(parameter, path_names)
        if parameter.name not in concrete:
            storage = "deferred"
        else:
            storage = "owned" if type_ref.owns_storage else "inline"
        dependency = parameter.binding if source == "depends" else None
        arguments.append(ArgumentSlot(parameter.name, source, type_ref, parameter.source, storage, dependency))
    returns = tuple(return_slot(index, alternative) for index, alternative in enumerate(response.alternatives))
    modes = tuple(mode for mode in RESULT_ACTIONS if any(mode in slot.modes for slot in returns))
    construction, request = aggregate_flow(), request_flow(bool(body.parameters), response.status, modes)
    verify_flow(construction)
    verify_flow(request)
    return ServiceBoundary(route.endpoint, http, body, response, tuple(arguments), route.dependencies, returns,
                           BORROW_ROOTS, construction, request)
