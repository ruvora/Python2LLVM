"""Replay the released V177 Native TCP corpus against the V178 integrated ELF."""

import argparse
from contextlib import closing
from hashlib import file_digest
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
CONTEXT = runpy.run_path(str(HERE / "verify-v178-http-a3-context.py"))
SOURCE = ROOT / "compat/web/apps/fastapi_reference/app.py"


def hash_file(path):
    with path.open("rb") as file:
        return file_digest(file, "sha256").hexdigest()


def request(port, path, body):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        headers = {"Host": "reference.local", "Connection": "close"}
        if body is not None:
            headers["Content-Type"] = "application/json"
            body = body.encode()
        client.request("GET" if body is None else "POST", path, body, headers)
        reply = client.getresponse()
        return {"status": reply.status, "content-type": reply.getheader("Content-Type"),
                "allow": reply.getheader("Allow"), "middleware": reply.getheader("x-reference-framework"),
                "body": reply.read().decode()}


def main():
    if sys.argv[1:2] == ["--serve"]:
        CONTEXT["serve"](SOURCE, int(sys.argv[2]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("approved_elf", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    released = ROOT / "dist"
    manifest = json.loads((released / "pyrustc-v177-linux-x86_64.manifest.json").read_bytes())
    receipt = json.loads((released / "r177-s18-restored-profile-validation.json").read_bytes())
    corpus_path = ROOT / "target/native-v177/r177-s10-exploration.json"
    corpus = json.loads(corpus_path.read_bytes())
    assert hash_file(args.approved_elf) == manifest["profiles"]["fastapi-native"]
    assert hash_file(SOURCE) == corpus["app"]
    cases = {key: (case["path"], case["body"]) for key, case in corpus["cases"].items()}
    cases.update(health=("/health", None), stream=("/stream", None), normal_404=("/not-found", None),
                 normal_405=("/v1/items/7", None), missing_body_422=("/v1/items/7", ""),
                 array_trailing_422=("/v1/items/7", '["e한",]'))
    approved = receipt["supported_tcp"]
    assert len(approved) == len(set(approved)) == 21
    outputs = {}
    for label, command in (("cpython", [sys.executable, __file__, "--serve"]),
                           ("v177", [str(args.approved_elf.resolve()), "native"]),
                           ("v178", [str(args.candidate.resolve())])):
        with CONTEXT["SERVER"](command, args.out / f"{label}.log") as port:
            outputs[label] = {name: request(port, *cases[name]) for name in approved}
    failed = [name for name in approved if not (
        outputs["cpython"][name] == outputs["v177"][name] == outputs["v178"][name]
    )]
    (args.out / "tcp.json").write_text(json.dumps({
        "approved_elf": hash_file(args.approved_elf), "candidate_elf": hash_file(args.candidate),
        "original": hash_file(SOURCE), "corpus": hash_file(corpus_path), "failed": failed, "results": outputs,
    }, indent=2) + "\n")
    assert not failed, [(name, {arm: outputs[arm][name] for arm in outputs}) for name in failed]
    print("21/21 V177 approved TCP replies match CPython and V178")


if __name__ == "__main__":
    main()
