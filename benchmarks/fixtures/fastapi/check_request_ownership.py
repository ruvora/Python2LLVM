"""Verify a2 request lifetime obligations without executing Native code."""

import argparse
from dataclasses import replace
import json
from pathlib import Path
import sys
import tempfile
import unittest

from check_route_graph import FIXTURES, REPO, run_inspector, write
from ownership_flow import Action, OwnershipError, verify_flow
from request_ownership import compile_service_boundary
from route_graph import service_analyzer


APP = """\
from typing import Annotated

from fastapi import Depends, FastAPI, Header, Request
from pydantic import BaseModel, Field

app = FastAPI(openapi_url=None)

class Entry(BaseModel):
    label: str

class Packet(BaseModel):
    entries: list[Entry]
    tag: str | None = None

def default_count() -> int:
    return 1

@app.post("/packets/{number}", response_model=Packet, dependencies=[Depends(default_count)])
def save(number: int, packet: Packet, current: Annotated[int, Depends(default_count)],
         trace: Annotated[str, Header()]):
    return {"entries": packet.entries, "tag": packet.tag}

@app.get("/state", response_model=Packet)
def read(request: Request):
    return request.app.state.packet

@app.delete("/packets/{number}", status_code=204)
def delete(number: int) -> None:
    pass
"""


def build(root, module="main", entry="app"):
    analyzer, graph = service_analyzer(root, module, entry)
    return {(route.method, route.path): compile_service_boundary(route, analyzer) for route in graph.routes}


def find(flow, name, outcome):
    block, = (step for step in flow.steps if step.name == name)
    edge, = (edge for edge in block.edges if edge.outcome == outcome)
    return edge


def replace_step(flow, name, change):
    return replace(flow, steps=tuple(change(step) if step.name == name else step for step in flow.steps))


def edit_edge(flow, name, outcome, change):
    return replace_step(flow, name, lambda step: replace(step, edges=tuple(
        change(edge) if edge.outcome == outcome else edge for edge in step.edges
    )))


def path(flow, *outcomes):
    """List the explicit transfers and cleanup effects on one test trace."""
    actions, name = [], flow.entry
    for outcome in outcomes:
        edge = find(flow, name, outcome)
        actions.extend(edge.actions)
        name = edge.target
    assert name is None, name
    return actions


class OwnershipTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        write(self.root, {"main.py": APP})
        self.boundaries = build(self.root)
        self.service = self.boundaries["DELETE", "/packets/{number}"]
        self.upload = self.boundaries["POST", "/packets/{number}"]

    def test_a3_a4_interface_and_return_obligations(self):
        upload = self.upload
        self.assertEqual([(arg.name, arg.source, arg.storage) for arg in upload.arguments], [
            ("number", "path", "inline"), ("packet", "body", "owned"),
            ("current", "depends", "deferred"), ("trace", "header", "owned"),
        ])
        packet, entry = upload.body.models
        self.assertEqual(packet.fields[0].type_ref.arguments[0].declaration, entry.symbol)
        self.assertEqual(packet.fields[1].type_ref.kind, "optional")
        self.assertEqual(packet.fields[1].storage, "owned")
        self.assertEqual(upload.response.schema.declaration, packet.symbol)
        self.assertEqual(upload.returns[0].modes, ("owned", "borrowed", "composite"))
        self.assertEqual(upload.arguments[2].dependency.target, upload.dependencies[0].target)
        state = self.boundaries["GET", "/state"]
        self.assertEqual(state.returns[0].unresolved, ((),))
        self.assertEqual(state.returns[0].modes, ("inline", "owned", "borrowed", "composite"))
        self.assertEqual(self.service.returns[0].modes, ("inline",))
        inspected = run_inspector(self.root, "main:app", emit="ownership")
        self.assertEqual(inspected.returncode, 0, inspected.stderr)
        self.assertEqual(json.loads(inspected.stdout)["boundaries"][0]["response"]["status"], 200)

    def test_partial_record_list_and_outer_aggregate_cleanup(self):
        construction = self.upload.construction
        # A nested aggregate returned one complete child, then allocation
        # failed in the next child. The earlier initialized prefix has moved.
        child = path(construction, "OK", "owned", "OK", "failed")
        self.assertEqual(child, [
            Action("own", "partial"), Action("own", "child"), Action("adopt", "child", ("partial",)),
            Action("drop", "partial"),
        ])
        # If the child succeeded but insertion failed, the parent still owns
        # only its previous prefix and must also release the uncommitted child.
        parent = path(construction, "OK", "owned", "OK", "owned", "cancelled")
        self.assertEqual(parent[-2:], [Action("drop", "child"), Action("drop", "partial")])
        empty = path(construction, "OK", "inline", "end", "OK")
        self.assertEqual(empty, [Action("own", "partial"), Action("return_owner", "partial")])
        self.assertEqual(path(construction, "failed"), [])

    def test_input_and_borrowed_result_lifetimes(self):
        flow = self.upload.request
        self.assertEqual(find(flow, "borrow_request", "OK").actions,
                         (Action("borrow", "request_view", ("request", "request_body")),))
        self.assertEqual(find(flow, "invoke", "borrowed").actions,
                         (Action("borrow", "result", self.upload.borrow_roots),))
        self.assertEqual(find(flow, "invoke", "owned").actions, (Action("own", "result"),))
        self.assertEqual(find(flow, "invoke", "composite").actions,
                         (Action("own", "result", self.upload.borrow_roots),))
        actions = path(flow, "OK", "WAIT", "OK", "OK", "END", "OK", "OK", "OK",
                       "borrowed", "OK", "OK", "OK", "OK", "WAIT", "OK", "failed")
        result_cleanup = actions.index(Action("end_borrow", "result"))
        self.assertLess(result_cleanup, actions.index(Action("drop", "arguments")))
        self.assertLess(actions.index(Action("end_borrow", "request_view")), actions.index(Action("drop", "request_body")))
        self.assertEqual(actions.count(Action("take_body", "response_bytes")), 1)
        self.assertNotIn(Action("drop", "response_bytes"), actions)

    def test_error_buffer_is_independent_and_unpublished_on_failure(self):
        flow = self.upload.request
        progress = ("OK", "END", "OK", "OK", "OK", "owned")
        failed_validation = path(flow, *progress, "invalid", "failed")
        self.assertIn(Action("drop", "result"), failed_validation)
        self.assertNotIn(Action("ready_body"), failed_validation)
        self.assertNotIn(Action("own", "response_bytes"), failed_validation)
        failed_projection = path(flow, *progress, "OK", "OK", "failed", "OK", "failed")
        self.assertEqual(failed_projection.count(Action("own", "response_bytes")), 2)
        self.assertEqual(failed_projection.count(Action("drop", "response_bytes")), 2)
        self.assertNotIn(Action("publish"), failed_projection)
        for fault in ("parse_error", "syntax_error"):
            actions = path(flow, "OK", "END", "OK", fault, "OK", "cancelled")
            self.assertLess(actions.index(Action("end_borrow", "diagnostic")),
                            actions.index(Action("end_borrow", "request_view")))
            self.assertNotIn(Action("publish"), actions)

    def test_204_and_host_rejection_paths(self):
        empty = path(self.service.request, "OK", "OK", "OK", "inline", "OK", "OK", "OK")
        self.assertIn(Action("ready_empty"), empty)
        self.assertIn(Action("finish"), empty)
        self.assertNotIn(Action("own", "response_bytes"), empty)
        flow = self.upload.request
        progress = ("OK", "END", "OK", "OK", "OK", "owned", "OK", "OK", "OK")
        for outcome in ("failed", "cancelled"):
            before_head = path(flow, *progress, outcome)
            after_head = path(flow, *progress, "OK", "WAIT", outcome)
            for actions in (before_head, after_head):
                self.assertEqual(actions.count(Action("drop", "response_bytes")), 1)
                self.assertNotIn(Action("take_body", "response_bytes"), actions)
            self.assertNotIn(Action("publish"), before_head)
            self.assertIn(Action("publish"), after_head)

    def test_verifier_rejects_double_drop_and_leak(self):
        flow = self.upload.request
        double = edit_edge(flow, "write", "failed",
                           lambda edge: replace(edge, actions=(edge.actions[0], *edge.actions)))
        with self.assertRaisesRegex(OwnershipError, "drop of a dead"):
            verify_flow(double)
        leak = edit_edge(flow, "write", "cancelled", lambda edge: replace(edge, actions=edge.actions[1:]))
        with self.assertRaisesRegex(OwnershipError, "live obligations.*response_bytes"):
            verify_flow(leak)

    def test_verifier_rejects_use_after_transfer_and_invalid_borrows(self):
        flow = self.upload.request
        moved = replace_step(flow, "finish", lambda step: replace(step, uses=("response_bytes",)))
        with self.assertRaisesRegex(OwnershipError, "use of a dead or transferred slot"):
            verify_flow(moved)
        invalid = edit_edge(flow, "invoke", "borrowed",
                            lambda edge: replace(edge, actions=(Action("borrow", "result", ("dead",)),)))
        with self.assertRaisesRegex(OwnershipError, "invalid initialization or borrow"):
            verify_flow(invalid)
        early = edit_edge(flow, "validate_borrowed", "invalid",
                          lambda edge: replace(edge, actions=(Action("drop", "arguments"), *edge.actions)))
        with self.assertRaisesRegex(OwnershipError, "live dependent borrow"):
            verify_flow(early)

    def test_verifier_rejects_bad_host_transitions_and_missing_outcomes(self):
        flow = self.upload.request
        wrong_wait = edit_edge(flow, "write", "WAIT",
                               lambda edge: replace(edge, actions=(Action("take_body", "response_bytes"),)))
        with self.assertRaisesRegex(OwnershipError, "invalid HTTP host ownership effect"):
            verify_flow(wrong_wait)
        late_error = edit_edge(flow, "write", "failed",
                               lambda edge: replace(edge, target="internal_error", actions=edge.actions[:1]))
        with self.assertRaisesRegex(OwnershipError, "incompatible ownership|preparation after publication"):
            verify_flow(late_error)
        missing = replace_step(flow, "write", lambda step: replace(
            step, edges=tuple(edge for edge in step.edges if edge.outcome != "cancelled"),
        ))
        with self.assertRaisesRegex(OwnershipError, "missing or unexpected outcomes"):
            verify_flow(missing)

    def test_successful_exit_requires_finish_body_on_every_path(self):
        # The 204 keeps finish reachable even if the buffered error path skips it.
        flow = self.service.request
        close = find(flow, "finish", "OK").actions[1:]
        for source in ("write", "publish_empty"):
            shortened = edit_edge(flow, source, "OK", lambda edge: replace(
                edge, target=None, actions=(*edge.actions, *close),
            ))
            with self.subTest(source=source), self.assertRaisesRegex(OwnershipError, "before accepting end of body"):
                verify_flow(shortened)

    def test_verifier_rejects_invalid_aggregate_move_and_read(self):
        bad_child = edit_edge(self.upload.construction, "commit", "failed", lambda edge: replace(
            edge, actions=(Action("adopt", "child", ("partial",)), Action("drop", "partial")),
        ))
        with self.assertRaisesRegex(OwnershipError, "aggregate move"):
            verify_flow(bad_child)
        bad_read = edit_edge(self.upload.request, "read", "END", lambda edge: replace(
            edge, actions=(Action("own", "chunk"),),
        ))
        with self.assertRaisesRegex(OwnershipError, "successful HTTP read"):
            verify_flow(bad_read)


def verify_app(root, module, entry):
    analyzer, graph = service_analyzer(root, module, entry)
    return [compile_service_boundary(route, analyzer) for route in graph.routes]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(OwnershipTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        return 1
    inventory = verify_app(REPO / "examples/inventory-service", "app", "create_app")
    cards = verify_app(FIXTURES / "a8a", "main", "create_catalog")
    counts = [f"A7-B {len(inventory)}/{len(inventory)}", f"A8-A {len(cards)}/{len(cards)}"]
    if args.external is not None:
        products = verify_app(args.external, "main", "app")
        counts.append(f"A8-B {len(products)}/{len(products)}")
    print("Verified original application ownership plans: " + ", ".join(counts) + ".")
    return 0


if __name__ == "__main__":
    sys.exit(main())
