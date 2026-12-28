"""Frozen A7-A order and A7-B malformed-body TCP differential inputs."""

import argparse
from contextlib import closing
from http.client import HTTPConnection
from importlib.metadata import version
import json
from pathlib import Path
import platform
import runpy
import sys


SCRIPTS = Path(__file__).resolve().parent
CONTEXT = runpy.run_path(str(SCRIPTS / "verify-v178-http-a3-context.py"))
STOCK = runpy.run_path(str(SCRIPTS / "verify-v178-http-a3-stock.py"))

# The same malformed requests are sent to both supported entry points. A bad
# item_id on the order route confirms syntax errors precede path validation.
SYNTAX = [
    ("whitespace", b" \n \t"),
    ("property", b'{one:1}'),
    ("missing_colon", b'{"one" 1}'),
    ("missing_value", b'{"one":'),
    ("object_comma", '{"title":"한글🙂",}'.encode()),
    ("array_comma", '["한글", ]'.encode()),
    ("object_delimiter", b'{"x":1 "y":2}'),
    ("array_delimiter", b'[1 2]'),
    ("escape", b'{"x":"\\q"}'),
    ("unicode_escape", b'{"x":"\\u12x4"}'),
    ("unterminated_string", b'{"x":"unterminated'),
    ("control_character", b'{"x":"some\x01text"}'),
    ("extra_data", '{"x":"é"} !'.encode()),
    ("bad_exponent", b'{"x":1e-}'),
]

GOOD = [
    ("alias_decimal", "/7", '{"title":" Pencil ","price":"12.345"}'),
    ("name_default", "/8", '{"name":"Book","price":4}'),
    ("decimal_number", "/7", '{"title":"Coffee","price":0.1,"quantity":2}'),
    ("zero_signed", "/7", '{"title":"Paper","price":"-0.00"}'),
    ("exponent", "/7", '{"title":"Paper","price":"1.235e1"}'),
    ("nested_label", "/7?q=%65xample", '{"title":"한글","price":"6.00","details":{"labels":["é","🙂"],"note":"memo"}}'),
    ("last_key", "/%37?q=a+b&q=%2531", '{"title":0,"title":"Book","price":8}'),
    ("negative_path", "/-11?q=", '{"title":"Pen","price":2,"quantity":3,"details":{"labels":[],"note":null}}'),
]

MODEL_ERRORS = [
    ("empty", "/7", ""),
    ("missing", "/7", "{}"),
    ("missing_and_path", "/bad", ""),
    ("blank_and_range", "/bad", '{"title":" \t","price":1,"quantity":0}'),
    ("empty_name", "/7", '{"name":"","price":3}'),
    ("bad_types", "/bad", '{"title":7,"price":true,"quantity":"a"}'),
    ("decimal_parsing", "/7", '{"title":"Paper","price":"bad"}'),
    ("negative_price", "/7", '{"title":"Paper","price":"-1"}'),
    ("nested_multiple", "/bad",
     '{"title":"Pen","price":1,"details":{"labels":["ok",3,null],"note":4,"z":9,"a":1},"extra":2}'),
    ("alias_extra", "/7", '{"title":"Book","price":1,"name":"Other"}'),
    ("not_object", "/7", "[]"),
    ("null", "/7", "null"),
]


def request(port, path, raw):
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request("POST", path, raw, {"Content-Type": "application/json", "Connection": "close"})
        reply = client.getresponse()
        body = reply.read().decode()
        return [reply.status, reply.getheader("Content-Type"), reply.getheader("x-reference-framework"),
                json.loads(body)], body


def collect(port, prefix, stock_only):
    selected = [] if stock_only else [(name, prefix + path, raw.encode(), status) for
        cases, status in ((GOOD, 200), (MODEL_ERRORS, 422)) for name, path, raw in cases]
    selected.extend((name, prefix if stock_only else prefix + "/bad", raw, 422) for name, raw in SYNTAX)
    results = {}
    for name, path, raw, expected in selected:
        value, wire = request(port, path, raw)
        assert value[0] == expected, (name, value)
        assert value[1] == "application/json", (name, value)
        results[name] = {"decoded": value, "wire": wire}
    return results


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        (STOCK if sys.argv[2] == "stock" else CONTEXT)["serve"](Path(sys.argv[3]), int(sys.argv[4]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--prefix", default="/v1/items")
    parser.add_argument("--stock", action="store_true")
    args = parser.parse_args()
    assert platform.python_version() == "3.14.8" and version("fastapi") == "0.167.0"
    args.out.mkdir(parents=True)
    profiles = {}
    for label, command in (
        ("cpython", [sys.executable, "-u", __file__, "--serve", "stock" if args.stock else "order", str(args.source)]),
        ("native", [str(args.native.resolve())]),
    ):
        log = args.out / f"{label}.log"
        with CONTEXT["SERVER"](command, log) as port:
            profiles[label] = collect(port, args.prefix, args.stock)
        assert not any(marker in log.read_text() for marker in (
            "AddressSanitizer", "LeakSanitizer", "UndefinedBehaviorSanitizer", "runtime error:",
        )), log.read_text()
    (args.out / "tcp.json").write_text(json.dumps(profiles, ensure_ascii=False, indent=2) + "\n")
    for name, reference in profiles["cpython"].items():
        native = profiles["native"][name]
        assert reference["decoded"] == native["decoded"], (name, reference, native)
        if reference["decoded"][0] == 200:
            assert reference["wire"] == native["wire"], (name, reference, native)
    print(f"{len(profiles['native'])} differential TCP replies passed")


if __name__ == "__main__":
    main()
