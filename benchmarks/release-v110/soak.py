"""Thirty-minute mixed-service stability run with live process resource samples."""

from argparse import ArgumentParser
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
from pathlib import Path
from threading import Event, Lock, Thread
import time

from catalogs import CARD_ROOT, CLOSE, Case, cards_cycle, error, product_epoch
from harness import digest, dump, pin_pair, server


def resources(pid):
    path = Path(f"/proc/{pid}")
    points = {line.split()[0].rstrip(":"): int(line.split()[1])
              for line in (path / "status").read_text().splitlines()
              if line.startswith(("VmRSS:", "VmHWM:", "RssAnon:"))}
    return {"fd": len(list((path / "fd").iterdir())), **points}


def stock(port, path, payload):
    connection = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        connection.request("POST" if payload else "GET", path, body=payload, headers=CLOSE)
        reply = connection.getresponse()
        assert reply.getheader("Content-Type") == "application/json"
        return reply.status, json.loads(reply.read())
    finally:
        connection.close()


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--app", choices=("a7b", "a8a", "a8b"), required=True)
    parser.add_argument("--server-cpu", type=int, required=True)
    parser.add_argument("--load-cpu", type=int, required=True)
    parser.add_argument("--seconds", type=int, default=1800)
    args = parser.parse_args()
    assert args.seconds > 0
    pin_pair(args.server_cpu, args.load_cpu)
    args.out.mkdir()
    binary = args.stage / ("stock-4096" if args.app == "a7b" else args.app)
    rate = 512
    count = args.seconds * rate
    lanes = 8
    stop = Event()
    lock = Lock()
    outcomes = Counter()
    residues = []
    errors = []
    usage = []

    with server([binary, "--listen", "127.0.0.1:{port}"], args.out / "server.log", args.server_cpu) as (port, pid):
        time.sleep(.15)
        idle = resources(pid)
        started = time.perf_counter_ns()

        def monitor():
            while not stop.wait(15):
                usage.append({"seconds": (time.perf_counter_ns() - started) / 1e9, **resources(pid)})

        observer = Thread(target=monitor)
        observer.start()

        def send(index, operation):
            due = started + index * 1_000_000_000 // rate
            delay = due - time.perf_counter_ns()
            if delay > 0:
                time.sleep(delay / 1e9)
            try:
                status = operation()
            except (ValueError, AssertionError, OSError) as exc:
                with lock:
                    outcomes["unexpected"] += 1
                    if len(errors) < 20:
                        errors.append({"index": index, "message": str(exc)})
            else:
                with lock:
                    outcomes[str(status)] += 1

        def run_case(index, case):
            def execute():
                case.run(port)
                return case.status
            send(index, execute)

        def reserve():
            status, value = stock(port, "/reservations", b'{"sku":"notebook","units":1}')
            if status == 201:
                assert value == {"sku": "notebook", "reserved": 1,
                                 "remaining": value["remaining"], "visits": [1, 1, 2]}
                with lock:
                    residues.append(value["remaining"])
            else:
                assert status == 409 and value == {"detail": "insufficient stock"}
            return status

        def lookup():
            status, value = stock(port, "/stock/notebook", None)
            assert status == 200 and value["sku"] == "notebook" and 0 <= value["available"] <= 4096
            return status

        def cards_lane(lane):
            for index in range(lane, count // 8, lanes):
                for offset, case in enumerate(cards_cycle(f"lane-{lane}")):
                    run_case(index * 8 + offset, case)

        invalid_stock = Case("POST", "/reservations", 422, {"detail": [
            error("greater_than_equal", ["body", "units"], "Input should be greater than or equal to 1",
                  0, {"ge": 1}),
        ]}, b'{"sku":"notebook","units":0}')

        def run_inventory(index):
            offset = index % 8
            if offset == 0:
                send(index, reserve)
            elif offset == 2:
                run_case(index, invalid_stock)
            else:
                send(index, lookup)

        try:
            with ThreadPoolExecutor(max_workers=lanes) as workers:
                if args.app == "a7b":
                    for start in range(0, count, 512):
                        list(workers.map(run_inventory, range(start, start + 512)))
                    assert sorted(residues) == list(range(4096 - len(residues), 4096))
                    status, value = stock(port, "/stock/notebook", None)
                    assert (status, value) == (200, {"sku": "notebook", "available": 4096 - len(residues)})
                    final_state = value
                elif args.app == "a8a":
                    list(workers.map(cards_lane, range(lanes)))
                    Case("GET", f"{CARD_ROOT}/summary", 200, {"size": 0}).run(port)
                    final_state = {"size": 0}
                else:
                    for epoch in range(count // 512):
                        append, rest, final_state = product_epoch(epoch)
                        base = epoch * 512
                        run_case(base, append)
                        run_case(base + 1, Case("GET", "/products/", 200, final_state))
                        remainder = [case for case in rest[:6] if case.path != "/products/"]
                        list(workers.map(lambda i: run_case(base + i, remainder[i % len(remainder)]),
                                         range(2, 512)))
                    Case("GET", "/products/", 200, final_state).run(port)
                    final_state = {"items": len(final_state)}
            duration = (time.perf_counter_ns() - started) / 1e9
            usage.append({"seconds": duration, **resources(pid)})
            finish = resources(pid)
            limit = time.monotonic() + 5
            while finish["fd"] != idle["fd"] and time.monotonic() < limit:
                time.sleep(.05)
                finish = resources(pid)
        finally:
            stop.set()
            observer.join()
    result = {"app": args.app, "binary": digest(binary), "duration_s": duration, "rate": rate,
              "requests": count, "outcomes": outcomes, "errors": errors, "idle": idle,
              "drained": finish, "resource_samples": usage, "state": final_state}
    dump(args.out / "result.json", result)
    print(json.dumps({k: v for k, v in result.items() if k != "resource_samples"}), flush=True)
    assert sum(outcomes.values()) == count and not errors and finish["fd"] == idle["fd"], result


if __name__ == "__main__":
    main()
