"""Check the service front end against the Rust lowering boundary."""

import argparse
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import tempfile

from check_route_graph import FIXTURES, REPO, run_inspector, write
from route_graph import service_analyzer
from service_ir import compiler_input


def invoke(compiler, plan, *args):
    return subprocess.run(
        [str(compiler), "inspect-service", *args], input=json.dumps(plan),
        capture_output=True, encoding="utf-8", check=False,
    )


def lower(compiler, plan, *args):
    result = invoke(compiler, plan, *args)
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def reject(compiler, plan, expected, *args):
    result = invoke(compiler, plan, *args)
    assert result.returncode != 0 and expected in result.stderr, result
    assert result.stdout == "", result.stdout


def input_for(root, module, entry):
    analyzer, graph = service_analyzer(root, module, entry)
    return json.loads(json.dumps(compiler_input(graph, analyzer)))


def check_app(compiler, root, module, entry):
    plan = input_for(root, module, entry)
    lowered = lower(compiler, plan)
    hir = lowered["hir"]
    assert hir["models"] == plan["models"]
    assert hir["state"] == plan["state"]
    assert hir["functions"] == plan["functions"]
    assert lowered["verified_leaf"] is None
    assert "sources" not in hir
    routes = lowered["control_flow"]["routes"]
    assert len(routes) == len(plan["routes"]) > 0
    for declared, route in zip(plan["routes"], routes, strict=True):
        symbols = [function["flow"]["symbol"] for function in hir["functions"]]
        assert symbols[route["endpoint"]] == declared["boundary"]["endpoint"]
        assert [symbols[slot] for slot in route["dependency_slots"]] == [
            slot["key"]["target"] for slot in declared["effects"]["cache"]["slots"]
        ]
        for name in ("request", "construction"):
            flow = route[name]
            steps = declared["boundary"][name]["steps"]
            indices = {step["name"]: index for index, step in enumerate(steps)}
            assert flow["entry"] == indices[declared["boundary"][name]["entry"]]
            for block, step in zip(flow["blocks"], steps, strict=True):
                assert block["operation"] == step["operation"]
                assert block["uses"] == step["uses"]
                assert block["callee"] == (route["endpoint"] if step["operation"] == "invoke_endpoint" else None)
                assert block["edges"] == [
                    {**edge, "target": indices.get(edge["target"])} for edge in step["edges"]
                ]
    state = subprocess.run(
        [str(compiler), "inspect-service-state"], input=json.dumps(plan),
        capture_output=True, encoding="utf-8", check=False,
    )
    assert state.returncode == 0, state.stderr
    verified_state = json.loads(state.stdout)
    for scope in ("module", "application"):
        has_storage = any(slot["lifetime"] == scope for slot in plan["state"]["initialization"])
        assert (verified_state[f"{scope}_class"] is not None) == has_storage
        assert (f"<service-{scope}-state>" in verified_state["verified"]) == has_storage
    return len(routes)


def check_scalar(compiler):
    source = '''\
from fastapi import FastAPI
app = FastAPI(openapi_url=None, root_path="/edge", redirect_slashes=False)

# 원본 파일의 UTF-8 주석
@app.get("/amount/{value}")
def calculate(value: int, extra: int) -> int:
    return value + extra + 17
'''
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        write(root, {"main.py": source})
        inspector = run_inspector(root, "main:app", emit="service-plan")
        assert inspector.returncode == 0, inspector.stderr
        plan = json.loads(inspector.stdout)
        lowered = lower(compiler, plan, "--leaf", "0")
        assert lowered["hir"]["root_path"] == "/edge"
        assert not lowered["hir"]["redirect_slashes"]
        proof = lowered["verified_leaf"]
        assert "VerifiedMir" in proof and "<service:calculate>" in proof and "operation: Call(" in proof and "17" in proof
        assert "Raise(CallBinding)" not in proof
        changed = source.replace("calculate", "renamed").replace("17", "87").replace("/amount/", "/total/")
        write(root, {"main.py": changed})
        modified = lower(compiler, input_for(root, "main", "app"), "--leaf", "0")
        assert modified["hir"]["routes"][0]["path"] == "/total/{value}"
        assert "<service:renamed>" in modified["verified_leaf"] and "87" in modified["verified_leaf"]

    broken = deepcopy(plan)
    broken["version"] = 2
    reject(compiler, broken, "unsupported service IR input version")
    broken = deepcopy(plan)
    broken["sources"]["main.py"] = changed
    reject(compiler, broken, "matching top-level source function", "--leaf", "0")
    broken = deepcopy(plan)
    broken["routes"][0]["boundary"]["arguments"].reverse()
    reject(compiler, broken, "parameters disagree", "--leaf", "0")
    broken = deepcopy(plan)
    broken["routes"][0]["effects"]["cache"]["endpoint"]["name"] = "main:wrong"
    reject(compiler, broken, "inconsistent service route identity")
    broken = deepcopy(plan)
    request = broken["routes"][0]["boundary"]["request"]
    request["entry"] = "invoke"
    reject(compiler, broken, "requires newly bound arguments")
    broken = deepcopy(plan)
    request = broken["routes"][0]["boundary"]["request"]
    next(step for step in request["steps"] if step["name"] == "finish")["operation"] = "publish_head"
    reject(compiler, broken, "before its completion block")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--external", type=Path)
    args = parser.parse_args()
    compiler = args.compiler.resolve()
    cases = [
        ("A7-B", REPO / "examples/inventory-service", "app", "create_app"),
        ("A8-A", FIXTURES / "a8a", "main", "create_catalog"),
    ]
    if args.external is not None:
        cases.append(("A8-B", args.external.resolve(), "main", "app"))
    for name, *case in cases:
        print(f"{name}: lowered {check_app(compiler, *case)} routes")
    check_scalar(compiler)
    print("VerifiedMir: 2 original scalar handlers and 6 rejected plan mutations")


if __name__ == "__main__":
    main()
